#!/usr/bin/env python3
"""Owned actual CLI/PTY acceptance with a loopback-only provider protocol fixture."""
import argparse
import fcntl
import http.client
import json
import os
from pathlib import Path
import pty
import re
import select
import shutil
import signal
import socket
import sqlite3
import struct
import subprocess
import tempfile
import termios
import time

from fixture_ports import managed_loopback_port
from fixture_process import report_cleanup_errors, stop_child
from tests.cli_provider_fixture import check_runs, check_thinking


def stop_fixture_daemons(data, daemon, env, errors):
    # Readiness might have failed before the private socket existed. CWD is
    # only a filter: the launch environment identifies the fixture instance.
    command = [os.fsencode(daemon), b'--managed-daemon', b'']
    required_env = {os.fsencode(f'{key}={env[key]}')
                    for key in ('KANTO_DATA_DIR', 'KANTO_DAEMON_PORT')}
    for entry in Path('/proc').iterdir():
        if not entry.name.isdecimal():
            continue
        try:
            if entry.stat().st_uid != os.getuid() or Path(os.readlink(entry / 'cwd')) != data:
                continue
            pidfd = os.pidfd_open(int(entry.name))
        except (FileNotFoundError, PermissionError, ProcessLookupError):
            continue
        except OSError as error:
            errors.append(error)
            continue
        try:
            try:
                if (Path(os.readlink(entry / 'cwd')) != data
                        or (entry / 'cmdline').read_bytes().split(b'\0') != command
                        or not required_env.issubset((entry / 'environ').read_bytes().split(b'\0'))):
                    continue
            except OSError:
                # Missing or unreadable evidence is not proof of ownership.
                continue
            # Use the pinned process handle for both signals and exit detection,
            # including the case where the CLI that spawned it is already gone.
            poll = select.poll()
            poll.register(pidfd, select.POLLIN)
            signal.pidfd_send_signal(pidfd, signal.SIGTERM)
            if not poll.poll(10_000):
                signal.pidfd_send_signal(pidfd, signal.SIGKILL)
                if not poll.poll(5_000):
                    errors.append(TimeoutError(f'Fixture daemon {entry.name} did not exit'))
        except (FileNotFoundError, ProcessLookupError):
            pass
        except OSError as error:
            errors.append(error)
        finally:
            os.close(pidfd)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('client', type=Path)
    parser.add_argument('daemon', type=Path)
    parser.add_argument('--checks', choices=['all', 'thinking'], default='all',
                        help='all runs every CLI/daemon check; thinking runs only the reasoning roundtrip')
    args = parser.parse_args()
    try:
        pidfd = os.pidfd_open(os.getpid())
        try:
            signal.pidfd_send_signal(pidfd, 0)
        finally:
            os.close(pidfd)
    except (AttributeError, OSError) as error:
        parser.error(f'CLI fixture needs working pidfds to clean up its detached daemon: {error}')
    port = managed_loopback_port()
    root = Path(tempfile.mkdtemp(prefix='kanto-cli-daemon-')).resolve()
    print(f'CLI evidence: {root}', flush=True)
    env = {k: v for k, v in os.environ.items() if k in ('PATH', 'LANG', 'SSL_CERT_FILE', 'NIX_SSL_CERT_FILE')}
    for key in ['HOME', 'XDG_CONFIG_HOME', 'XDG_DATA_HOME', 'XDG_CACHE_HOME', 'XDG_RUNTIME_DIR']:
        path = root / key.lower()
        path.mkdir(mode=0o700)
        env[key] = str(path)
    data = root / 'data'
    data.mkdir(mode=0o700)
    (root / 'workspace').mkdir(mode=0o700)
    daemon = args.daemon.resolve(strict=True)
    env.update(KANTO_DATA_DIR=str(data), KANTO_DAEMON_EXE=str(daemon), KANTO_DAEMON_PORT=str(port),
               KANTO_WORKSPACE_ROOT=str(root / 'workspace'), TERM='xterm-256color', NO_COLOR='1')
    client = root / 'kanto'
    shutil.copy2(args.client.resolve(strict=True), client)
    owned = []
    password = 'private CLI fixture password'

    def run(*arguments, success=True, override=None):
        # Ordinary probes get no terminal, so login reports that it needs one.
        result = subprocess.run([str(client), *arguments], env=override or env, cwd=root / 'workspace',
                                stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=40)
        assert (result.returncode == 0) == success, (arguments, result.returncode, result.stderr)
        assert password not in result.stdout + result.stderr
        return result

    def post(route, payload, cookie=None, native=False):
        conn = http.client.HTTPConnection('localhost', port, timeout=10)
        if native:
            stream = socket.socket(socket.AF_UNIX)
            stream.connect(str(data / 'daemon.sock'))
            conn.sock = stream
        headers = {'Content-Type': 'application/json', 'Origin': f'http://localhost:{port}'}
        if cookie:
            headers['Authorization' if native else 'Cookie'] = ('Bearer ' if native else '') + cookie
        conn.request('POST', route, json.dumps(payload), headers)
        response = conn.getresponse()
        body = response.read()
        result = response.status, body, response.getheader('Set-Cookie')
        conn.close()
        return result

    def terminal(arguments):
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 32, 110, 0, 0))
        before = termios.tcgetattr(slave)
        process = subprocess.Popen([str(client), *arguments], stdin=slave, stdout=slave, stderr=slave,
                                   env=env, cwd=root / 'workspace', start_new_session=True)
        owned.append(process)
        return process, master, slave, before

    def answer_cursor_queries(master, part):
        # crossterm asks where the cursor is (ESC [ 6 n) and gives up after two seconds
        # without a reply, so answer like a real terminal would.
        for _ in range(part.count(b'\x1b[6n')):
            os.write(master, b'\x1b[1;1R')

    def receive(master, needle, timeout=20):
        result = bytearray()
        deadline = time.monotonic() + timeout
        while needle not in result and time.monotonic() < deadline:
            if select.select([master], [], [], 0.1)[0]:
                try:
                    part = os.read(master, 65536)
                except OSError:
                    break
                if not part:
                    break
                answer_cursor_queries(master, part)
                result.extend(part)
        assert needle in result, (needle, bytes(result)[-2000:])
        assert password.encode() not in result
        return bytes(result)

    try:
        missing = dict(env, KANTO_DAEMON_EXE=str(root / 'missing-daemon'))
        assert 'Install kanto-daemon' in run('--headless', success=False, override=missing).stderr
        for _ in range(6):
            owned.append(subprocess.Popen([str(client), '--headless'], env=env, cwd=root / 'workspace', stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True))
        starts = []
        for process in owned:
            stdout, stderr = process.communicate(timeout=40)
            assert process.returncode == 0, stderr
            starts.append(stdout)
        assert len(set(starts)) == 1, starts
        with socket.socket(socket.AF_UNIX) as channel:
            channel.connect(str(data / 'daemon.sock'))
            pid, uid, _ = struct.unpack('3i', channel.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
        assert uid == os.getuid() and Path(os.readlink(f'/proc/{pid}/cwd')) == data
        # The first local attach created this computer's owner: no setup step, no
        # initialization token and no password are involved, and nothing asks to log in.
        assert not (data / 'initialization-token').exists()
        assert 'needs a terminal' in run('login', 'fixture', success=False).stderr
        assert (data / 'native-session.json').stat().st_mode & 0o777 == 0o600
        saved = json.loads((data / 'native-session.json').read_text())
        if args.checks == 'all':
            # The CLI and every native client authenticate with the protected
            # Bearer token. Cookie callers additionally require runtime/session/
            # principal binding headers, which this owned fixture does not
            # impersonate; use the native transport for authenticated reads.
            native_probe = post('/api/conversations/goal/create', {'value': 'diagnostic probe'},
                                saved['token'], native=True)
            with sqlite3.connect(data / 'kanto.sqlite3') as db:
                runs_before_goal = db.execute('select count(*) from agent_runs').fetchone()[0]
            # Account-free goal: the goal itself commits, but the required follow-up
            # read-only planning run is not admitted without an enabled account. The
            # CLI reports the confirmed save plus the unconfirmed admission and
            # exits nonzero; it must never claim the goal failed or was "not
            # submitted", and it must not retry into a fabricated run.
            try:
                goal_result = run('goal', 'Shared CLI goal', success=False)
            except AssertionError as error:
                raise AssertionError(
                    f'{error}; native goal/create probe HTTP {native_probe[0]}: {native_probe[1][:400]!r}'
                ) from None
            assert 'Shared CLI goal' in goal_result.stdout, goal_result.stdout
            chat = int(re.search(r'chat (\d+)', goal_result.stdout).group(1))
            assert 'goal saved to chat' in goal_result.stderr, goal_result.stderr
            assert 'could not confirm' in goal_result.stderr, goal_result.stderr
            assert 'not submitted' not in goal_result.stderr.lower(), goal_result.stderr
            with sqlite3.connect(data / 'kanto.sqlite3') as db:
                goals = db.execute('select count(*) from chat_goals where value=?',
                                   ('Shared CLI goal',)).fetchone()[0]
                assert goals == 1, 'account-free goal was not committed'
                assert db.execute('select count(*) from agent_runs').fetchone()[0] == runs_before_goal, \
                    'rejected planning admission created a durable run'
            assert post('/api/conversations/goal', {'chat_id': chat}, saved['token'], native=True)[0] == 200
            assert str(chat) in run('sessions').stdout
            process, master, slave, before = terminal([])
            try:
                # The TUI has no fixed "Ready" text; entering its alternate screen
                # means raw mode is on and the first frame is about to be drawn.
                transcript = receive(master, b'\x1b[?1049h')
                os.write(master, b'/goal TUI created this goal\r')
                # Ratatui emits cell diffs, not contiguous sentences. Observe the
                # keyboard operation's real durable result while draining its PTY;
                # raw ANSI is retained, not claimed as a terminal paint emulator.
                found = None
                deadline = time.monotonic() + 20
                while time.monotonic() < deadline:
                    if select.select([master], [], [], 0.1)[0]:
                        part = os.read(master, 65536)
                        answer_cursor_queries(master, part)
                        transcript += part
                    with sqlite3.connect(data / 'kanto.sqlite3') as db:
                        found = db.execute('select chat_id from chat_goals where value=?', ('TUI created this goal',)).fetchone()
                    if found:
                        break
                assert found, ('actual TUI keyboard submission did not persist its goal',
                               re.sub(rb'\x1b\[[0-9;?]*[ -/]*[@-~]', b' ', transcript)[-3000:])
                assert password.encode() not in transcript
                (root / 'tui.txt').write_bytes(transcript)
                # Esc quits only when no draft or running work is left. Clear any text
                # still in the composer and ask again until the goal change settles.
                deadline = time.monotonic() + 20
                while process.poll() is None and time.monotonic() < deadline:
                    os.write(master, b'\x7f' * 64 + b'\x1b')
                    settle = time.monotonic() + 0.5
                    while process.poll() is None and time.monotonic() < settle:
                        if select.select([master], [], [], 0.1)[0]:
                            try:
                                answer_cursor_queries(master, os.read(master, 65536))
                            except OSError:
                                break
                assert process.wait(timeout=20) == 0
                assert termios.tcgetattr(slave) == before
            finally:
                os.close(master)
                os.close(slave)
            assert 'TUI created this goal' in run('goal', '--chat', str(chat + 1)).stdout
            assert Path(f'/proc/{pid}').exists(), 'TUI exit killed the daemon'
            # An account-free installation must fail before provider inference and
            # before durable admission. A terminal run_failed event requires a run
            # that actually started, so this boundary asserts the honest rejection
            # instead: nonzero exit, no fabricated run_event envelope and no new
            # agent_runs row.
            with sqlite3.connect(data / 'kanto.sqlite3') as db:
                assert db.execute('select count(*) from provider_accounts').fetchone()[0] == 0
                runs_before_rejection = db.execute('select count(*) from agent_runs').fetchone()[0]
            rejected = run('--run', 'fixture with no configured provider', '--json', success=False)
            assert 'run_failed' not in rejected.stdout + rejected.stderr
            events = [json.loads(line) for line in rejected.stdout.splitlines()
                      if line.strip().startswith('{')]
            assert not any(event.get('type') == 'run_event' for event in events), rejected.stdout
            (root / 'rejected-run.json').write_text(json.dumps({
                'exit': rejected.returncode, 'stdout': rejected.stdout, 'stderr': rejected.stderr,
            }, indent=2))
            with sqlite3.connect(data / 'kanto.sqlite3') as db:
                assert db.execute('select count(*) from agent_runs').fetchone()[0] == runs_before_rejection, \
                    'pre-admission rejection created a durable run'
            check_runs(client, env, root, post, saved['token'], run, owned)
        check_thinking(client, env, root, post, saved['token'], run, owned)
        saved = json.loads((data / 'native-session.json').read_text())
        assert post('/api/auth/logout', {}, saved['token'], native=True)[0] == 200
        # The revoked session is replaced on the next local start, without a login.
        run('sessions')
        resigned = json.loads((data / 'native-session.json').read_text())
        assert resigned['token'] != saved['token'], 'the revoked local session was replaced'
        saved = resigned
        assert post('/api/daemon/shutdown', {}, saved['token'], native=True)[0] == 200
        deadline = time.monotonic() + 20
        while (data / 'daemon.sock').exists() and time.monotonic() < deadline:
            time.sleep(0.05)
        assert not (data / 'daemon.sock').exists()
        with socket.socket() as foreign:
            foreign.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            foreign.bind(('127.0.0.1', port))
            foreign.listen()
            foreign.settimeout(0.2)
            assert 'Port is occupied' in run('sessions', success=False).stderr
            try:
                unexpected, _ = foreign.accept()
            except socket.timeout:
                pass
            else:
                unexpected.close()
                raise AssertionError('CLI contacted a foreign TCP listener')
        assert not (data / 'sessions').exists(), 'CLI created an independent session database'
        summary = {
            'checks': args.checks,
            'concurrent_starters': 6, 'shared_instance': True,
            'password_echo': False, 'terminal_restored': True,
            'revocation': True, 'foreign_port_no_contact': True,
            'synthetic_provider_accounts': 2 if args.checks == 'all' else 1,
            'real_provider_inference_tested': False,
            'loopback_completion_and_tool_write': args.checks == 'all',
            'loopback_ctrl_c_cancellation': args.checks == 'all',
            'account_free_goal_saved_with_unconfirmed_planning': args.checks == 'all',
            'account_free_run_rejected_before_durable_admission': args.checks == 'all',
            'loopback_planned_goal_completed': args.checks == 'all',
            'native_gui_executed': False,
            'thinking_stream_exact': True, 'thinking_stored_exact': True,
            'thinking_reload_after_restart_exact': True, 'thinking_markers_unicode': True,
            'passed': True,
        }
        if args.checks == 'all':
            summary.update(real_default_tui=True, shared_goals=True)
        (root / 'summary.json').write_text(json.dumps(summary, indent=2))
        if args.checks == 'all':
            print('PASS: real CLI local sign-in/default TUI/shared goals/revocation; account-free failure plus loopback protocol completion/tool write/Ctrl+C cancellation; long streamed Unicode reasoning exact through stream, SQLite transcript and authenticated reload after daemon restart. No paid inference or desktop acceptance.')
        else:
            print('PASS: real CLI local sign-in and long streamed Unicode reasoning exact through stream, SQLite transcript and authenticated reload after daemon restart (--checks thinking). No paid inference or desktop acceptance.')
    finally:
        errors = []
        try:
            for process in owned:
                try:
                    stop_child(process)
                except (OSError, subprocess.TimeoutExpired) as error:
                    errors.append(error)
        finally:
            try:
                stop_fixture_daemons(data, daemon, env, errors)
            except OSError as error:
                errors.append(error)
            report_cleanup_errors(errors)


if __name__ == '__main__':
    main()
