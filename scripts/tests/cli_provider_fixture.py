"""Real registered custom-provider adapter against an owned loopback protocol peer.

Not a production agent adapter. All completions are deterministic test responses;
the daemon still discovers/persists the account and executes its real tool/run path.
"""
import http.server
import json
import os
from pathlib import Path
import select
import signal
import sqlite3
import subprocess
import threading
import time

from tests.thinking_fixture import (
    ANSWER,
    MARKER_FIRST,
    assert_reasoning_exact,
    reasoning_sse,
    reasoning_text,
)


def check_runs(client, env, root, post, token, run, owned):
    release = threading.Event()
    requests = []

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            assert self.path == '/models'
            assert self.headers.get('Authorization') == 'Bearer fixture-only-token'
            body = json.dumps({'data': [{
                'id': 'fixture-model', 'name': 'Owned protocol fixture',
                'limit': {'context': 100000, 'input': 90000, 'output': 1000},
                'modalities': {'input': ['text'], 'output': ['text']},
                'reasoning': False,
            }]}).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_POST(self):
            assert self.path == '/chat/completions'
            assert self.headers.get('Authorization') == 'Bearer fixture-only-token'
            size = int(self.headers['Content-Length'])
            assert 0 < size <= 4 * 1024 * 1024
            body = json.loads(self.rfile.read(size))
            assert body['model'] == 'fixture-model' and body['stream'] is True
            messages = body['messages']
            cancel = 'cancel fixture' in json.dumps(messages)
            tool_result = any(message['role'] == 'tool' for message in messages)
            tool_names = [tool['function']['name'] for tool in body.get('tools', [])]
            plan = not cancel and not tool_result and 'file_patch' not in tool_names
            requests.append({'model': body['model'], 'cancel': cancel,
                             'tool_result': tool_result, 'plan': plan})
            if cancel:
                delta, finish = {'content': 'fixture partial'}, 'stop'
            elif tool_result:
                delta, finish = {'content': 'Fixture final answer'}, 'stop'
            elif plan:
                # Read-only planning declares only PLAN_TOOLS; the fixture answers
                # without side effects so the goal's planning run can complete.
                assert 'propose_plan' in tool_names, tool_names
                delta, finish = {'content': 'Fixture plan acknowledgement'}, 'stop'
            else:
                assert 'file_patch' in tool_names, tool_names
                delta, finish = {'tool_calls': [{
                    'index': 0, 'id': 'fixture-write', 'type': 'function',
                    'function': {'name': 'file_patch', 'arguments': json.dumps({
                        'patch': '*** Begin Patch\n*** Add File: proof.txt\n'
                                 '+written by the daemon fixture\n*** End Patch',
                    })},
                }]}, 'tool_calls'
            chunks = [
                {'choices': [{'index': 0, 'delta': delta, 'finish_reason': None}]},
                {'choices': [{'index': 0, 'delta': {}, 'finish_reason': finish}]},
            ]
            first = ('data: ' + json.dumps(chunks[0]) + '\n\n').encode()
            last = ('data: ' + json.dumps(chunks[1]) + '\n\ndata: [DONE]\n\n').encode()
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.send_header('Content-Length', str(len(first) + len(last)))
            self.end_headers()
            try:
                self.wfile.write(first)
                self.wfile.flush()
                if cancel:
                    release.wait(30)
                self.wfile.write(last)
            except (BrokenPipeError, ConnectionResetError):
                # The real daemon cancels/drops this outstanding model reader.
                pass

    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        base = f'http://127.0.0.1:{server.server_port}'
        credential = json.dumps({'api_key': 'fixture-only-token', 'models_url': base + '/models',
                                 'inference_url': base + '/chat/completions'})
        status, body, _ = post('/api/provider/accounts/connect', {'request': {
            'operation_id': 'fixture-connect', 'expected_revision': None, 'id': '',
            'provider_id': 'custom', 'label': 'Owned fixture', 'credential': credential,
        }}, token, native=True)
        assert status == 200, (status, body[:400])
        status, agents, _ = post('/api/app/agents', {}, token, native=True)
        assert status == 200
        agent = next(agent for agent in json.loads(agents) if agent['is_main_agent'])
        # A new chat named by explicit provider and model, then continued the same way.
        # Plan-mode runs answer without tool calls, so these two stay on the plan path.
        first = run('run', '--provider', 'custom', '--model', 'fixture-model', '/plan first fixture')
        assert first.stdout.strip() == 'Fixture plan acknowledgement', first.stdout
        with sqlite3.connect(root / 'data/kanto.sqlite3') as db:
            chat = db.execute('select max(id) from chats').fetchone()[0]
        continued = run('run', '--chat', str(chat), '--provider', 'custom', '--model', 'fixture-model',
                        '/plan continue fixture')
        assert continued.stdout.strip() == 'Fixture plan acknowledgement', continued.stdout
        # The per-field runtime save is a deliberate 428; the revisioned machine
        # configuration owns the default runtime.
        status, body, _ = post('/api/app/configuration/load', {}, token, native=True)
        assert status == 200, (status, body[:400])
        configuration = json.loads(body)
        configuration['default_runtime'] = {
            'agent_id': agent['id'], 'provider_id': 'custom', 'model_id': 'fixture-model',
            'thinking_variant': 'Default',
        }
        assert post('/api/app/configuration/save', {'configuration': configuration}, token, native=True)[0] == 200
        completed = run('--run', 'tool fixture')
        assert completed.stdout.strip() == 'Fixture final answer', completed.stdout
        assert '\x1b' not in completed.stdout + completed.stderr
        assert (root / 'workspace/proof.txt').read_text() == 'written by the daemon fixture\n'
        (root / 'completed-stdout.txt').write_text(completed.stdout)
        (root / 'completed-stderr.txt').write_text(completed.stderr)
        # With the loopback account admitted, the same goal command that fails
        # closed without an account must now save the goal and complete its
        # planning run, keeping the receipt.
        planned = run('goal', 'Loopback planned goal')
        assert 'Loopback planned goal' in planned.stdout, planned.stdout
        assert 'Fixture plan acknowledgement' in planned.stdout, planned.stdout
        (root / 'planned-goal-stdout.txt').write_text(planned.stdout)
        process = subprocess.Popen([str(client), 'run', '--json', '--provider', 'custom',
                                    '--model', 'fixture-model', 'cancel fixture'],
                                   env=env, cwd=root / 'workspace', stdout=subprocess.PIPE,
                                   stderr=subprocess.PIPE, bufsize=0)
        owned.append(process)
        output = bytearray()
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline and process.poll() is None:
            if select.select([process.stdout], [], [], 0.1)[0]:
                output.extend(os.read(process.stdout.fileno(), 65536))
            # Wait for a real streamed delta AND the CLI's installed SIGINT
            # handler, not an arbitrary sleep that races submission/registration.
            status = Path(f'/proc/{process.pid}/status').read_text()
            caught = int(next(line.split()[1] for line in status.splitlines()
                              if line.startswith('SigCgt:')), 16)
            if b'fixture partial' in output and caught & (1 << (signal.SIGINT - 1)):
                break
        else:
            raise AssertionError('CLI did not enter a cancellable streamed run')
        process.send_signal(signal.SIGINT)
        remaining, stderr = process.communicate(timeout=20)
        output.extend(remaining)
        assert process.returncode != 0, stderr
        events = [json.loads(line) for line in output.splitlines()]
        assert all(event['version'] == 1 for event in events)
        assert any(event.get('event', {}).get('type') == 'run_cancelled' for event in events), events
        assert not any(event.get('event', {}).get('type') == 'run_completed' for event in events)
        (root / 'cancelled-run.json').write_text(json.dumps(events, indent=2))
        with sqlite3.connect(root / 'data/kanto.sqlite3') as db:
            # `status` is the retained legacy compatibility column; the
            # authoritative lifecycle distinguishes cancellation from failure.
            states = sorted(row[0] for row in db.execute('select lifecycle_status from agent_runs'))
        # Only admitted runs exist; rejected admissions create none.
        assert states == ['cancelled', 'completed', 'completed', 'completed', 'completed'], states
        # Plan answers: the first chat, its continuation and the planned goal (1 each).
        # Then the tool run (2), and the cancelled call (1).
        assert len(requests) == 6, requests
        assert sum(1 for request in requests if request['plan']) == 3, requests
        (root / 'provider-evidence.json').write_text(json.dumps({
            'requests': requests, 'run_states': states, 'real_provider_credentials': False,
            'fixture_project_write': True, 'ctrl_c_cancelled': True,
            'loopback_planned_goal_completed': True,
        }, indent=2))
    finally:
        release.set()
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)
        assert not thread.is_alive()


def check_thinking(client, env, root, post, token, run, owned):
    """Long streamed reasoning must survive streaming, storage and a restart.

    The provider advertises configurable reasoning, so the real adapter applies
    `reasoning_effort` before the request; the assertion on that request field
    is part of this fixture, not a mocked admission path.
    """
    requests = []

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            assert self.path == '/models'
            assert self.headers.get('Authorization') == 'Bearer fixture-thinking-token'
            body = json.dumps({'data': [{
                'id': 'fixture-thinking-model', 'name': 'Owned reasoning fixture',
                'limit': {'context': 100000, 'input': 90000, 'output': 4000},
                'modalities': {'input': ['text'], 'output': ['text']},
                'reasoning': True,
                'reasoning_options': [{'type': 'effort', 'values': ['low', 'high']}],
            }]}).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_POST(self):
            assert self.path == '/chat/completions'
            assert self.headers.get('Authorization') == 'Bearer fixture-thinking-token'
            size = int(self.headers['Content-Length'])
            assert 0 < size <= 4 * 1024 * 1024
            body = json.loads(self.rfile.read(size))
            assert body['model'] == 'fixture-thinking-model' and body['stream'] is True
            # The runtime must have applied the selected Low reasoning variant.
            assert body.get('reasoning_effort') == 'low', body.get('reasoning_effort')
            requests.append({'model': body['model'], 'reasoning_effort': body.get('reasoning_effort')})
            chunks = reasoning_sse()
            total = sum(len(chunk) for chunk in chunks)
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.send_header('Content-Length', str(total))
            self.end_headers()
            try:
                for index, chunk in enumerate(chunks):
                    self.wfile.write(chunk)
                    self.wfile.flush()
                    # A short pace keeps this a real incremental stream instead of
                    # one buffered write, without stretching the fixture runtime.
                    if index % 16 == 0:
                        time.sleep(0.002)
            except (BrokenPipeError, ConnectionResetError):
                pass

    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        base = f'http://127.0.0.1:{server.server_port}'
        credential = json.dumps({'api_key': 'fixture-thinking-token', 'models_url': base + '/models',
                                 'inference_url': base + '/chat/completions'})
        status, body, _ = post('/api/provider/accounts/connect', {'request': {
            'operation_id': 'fixture-thinking-connect', 'expected_revision': None, 'id': '',
            'provider_id': 'custom', 'label': 'Owned reasoning fixture', 'credential': credential,
        }}, token, native=True)
        assert status == 200, (status, body[:2000])
        completed = run('run', '--json', '--provider', 'custom', '--model', 'fixture-thinking-model',
                        '--thinking', 'low', 'thinking fixture')
        (root / 'thinking-stdout.txt').write_text(completed.stdout)
        (root / 'thinking-stderr.txt').write_text(completed.stderr)
        events = [json.loads(line) for line in completed.stdout.splitlines()]
        assert events and all(event['version'] == 1 for event in events), events[:2]
        run_events = [event['event'] for event in events if event.get('type') == 'run_event']
        streamed = ''.join(event['text'] for event in run_events
                           if event['type'] == 'thinking_delta')
        assert_reasoning_exact(streamed)
        answer = ''.join(event['text'] for event in run_events
                         if event['type'] == 'assistant_delta')
        assert ANSWER in answer, answer
        assert requests == [{'model': 'fixture-thinking-model', 'reasoning_effort': 'low'}], requests
        # Durable facts: the run events and the assembled transcript message must
        # hold the same exact text the stream produced.
        with sqlite3.connect(root / 'data/kanto.sqlite3') as db:
            stored_rows = db.execute("select id,chat_id,content from messages where role='thinking' order by id").fetchall()
            message_id, chat_id, stored = next(
                ((message_id, chat_id, content) for message_id, chat_id, content in stored_rows
                 if MARKER_FIRST in content), (None, None, None))
            assert chat_id is not None, stored_rows
            assert_reasoning_exact(stored)
            event_rows = db.execute('select event_json from agent_run_events order by run_id,sequence').fetchall()
        event_thinking = ''.join(json.loads(row[0])['text'] for row in event_rows
                                 if json.loads(row[0]).get('type') == 'thinking_delta')
        assert_reasoning_exact(event_thinking)
        # Restart the real daemon and reload through the authenticated frontend
        # API; the reasoning must come back byte-exact, not truncated or clipped.
        saved = json.loads((root / 'data/native-session.json').read_text())
        assert post('/api/daemon/shutdown', {}, saved['token'], native=True)[0] == 200
        deadline = time.monotonic() + 20
        while (root / 'data/daemon.sock').exists() and time.monotonic() < deadline:
            time.sleep(0.05)
        assert not (root / 'data/daemon.sock').exists()
        owned.append(subprocess.Popen([str(client), '--headless'], env=env, cwd=root / 'workspace',
                                      stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        deadline = time.monotonic() + 40
        while True:
            try:
                run('sessions')
                break
            except AssertionError:
                assert time.monotonic() < deadline, 'daemon did not restart for the reload check'
                time.sleep(0.2)
        before = None
        while True:
            status, body, _ = post('/api/conversations/transcript', {'request': {
                'chat_id': chat_id, 'through': 2**63 - 1, 'before': before, 'limit': 20,
            }}, token, native=True)
            assert status == 200, body
            page = json.loads(body)
            entry = next((row for row in page['entries'] if row['message']['id'] == message_id), None)
            if entry is not None:
                break
            cursor = page['next_before']
            assert cursor is not None and (before is None or cursor < before), page
            before = cursor
        assert entry['message']['role'] == 'thinking', entry
        reloaded_thinking = entry['message']['content']
        while len(reloaded_thinking) < entry['content_chars']:
            status, body, _ = post('/api/conversations/content', {'request': {
                'chat_id': chat_id, 'message_id': message_id, 'offset': len(reloaded_thinking),
            }}, token, native=True)
            assert status == 200, body
            chunk = json.loads(body)
            assert chunk['total_chars'] == entry['content_chars'] and chunk['text'], chunk
            reloaded_thinking += chunk['text']
        assert_reasoning_exact(reloaded_thinking)
        (root / 'thinking-reload.json').write_text(json.dumps({
            'chat_id': chat_id, 'reasoning_length': len(reasoning_text()),
            'streamed_length': len(streamed), 'stored_length': len(stored),
            'reloaded_length': len(reloaded_thinking),
            'markers': [MARKER_FIRST in streamed, MARKER_FIRST in stored, MARKER_FIRST in reloaded_thinking],
            'provider_requests': requests, 'restarted': True,
        }, indent=2))
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)
        assert not thread.is_alive()
