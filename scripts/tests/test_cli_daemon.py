"""Check daemon ownership without starting or signaling any processes."""
import importlib.util
import os
from pathlib import Path
import signal
import sys
import tempfile
import unittest
from unittest.mock import patch

if sys.platform != "linux":
    raise unittest.SkipTest("CLI daemon fixture uses Linux process evidence")

SCRIPTS = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("cli_daemon", SCRIPTS / "check-cli-daemon.py")
fixture = importlib.util.module_from_spec(spec)
with patch.object(sys, "path", [str(SCRIPTS), *sys.path]):
    spec.loader.exec_module(fixture)


class CliDaemonCleanupTest(unittest.TestCase):
    def test_matching_command_and_cwd_are_not_enough_to_signal(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            data = root / "fixture data"
            entry = root / "123"
            entry.mkdir()
            (entry / "cwd").symlink_to(data)
            daemon = root / "kanto-daemon"
            (entry / "cmdline").write_bytes(os.fsencode(daemon) + b"\0--managed-daemon\0")
            env = {"KANTO_DATA_DIR": str(data), "KANTO_DAEMON_PORT": "48731"}
            matching = os.fsencode(f"KANTO_DATA_DIR={data}") + b"\0KANTO_DAEMON_PORT=48731\0"

            for environ, owned in (
                (None, False),
                (b"KANTO_DATA_DIR=/normal/data\0KANTO_DAEMON_PORT=48731\0", False),
                (matching.replace(b"48731", b"8192"), False),
                (matching, True),
            ):
                with self.subTest(environ=environ):
                    if environ is not None:
                        (entry / "environ").write_bytes(environ)
                    errors = []
                    with (
                        patch.object(Path, "iterdir", return_value=[entry]),
                        patch.object(os, "pidfd_open", return_value=8, create=True),
                        patch.object(os, "close") as close_fd,
                        patch.object(signal, "pidfd_send_signal", create=True) as send,
                        patch.object(fixture.select, "poll") as poll,
                    ):
                        poll.return_value.poll.return_value = [(8, fixture.select.POLLIN)]
                        fixture.stop_fixture_daemons(data, daemon, env, errors)
                    self.assertEqual(errors, [])
                    close_fd.assert_called_once_with(8)
                    if owned:
                        send.assert_called_once_with(8, signal.SIGTERM)
                    else:
                        send.assert_not_called()
