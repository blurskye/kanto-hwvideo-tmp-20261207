"""Owned capture-driver cleanup, without starting a browser or daemon."""
import importlib.util
from pathlib import Path
import signal
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch

spec = importlib.util.spec_from_file_location(
    "capture_web", Path(__file__).resolve().parents[1] / "capture-web-screens.py")
capture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(capture)


class CaptureWebGroupsTest(unittest.TestCase):
    def test_mutating_scenes_cannot_hide_shared_sidebar_rows(self):
        shared = dict(view="sidebar", name="shared")
        seeded = dict(view="sidebar", name="seeded", rowStatus=True)
        notice = dict(view="chat", name="retry", notice="retry")
        self.assertEqual(capture.groups_for([shared, seeded, notice]), [[shared], [seeded], [notice]])

    def test_empty_subagents_fixture_does_not_leak_a_chat_into_the_sidebar(self):
        sidebar = dict(view="sidebar", name="sidebar")
        empty = dict(view="subagents", name="subagents-empty", empty=True)
        self.assertEqual(capture.groups_for([sidebar, empty]), [[sidebar], [empty]])

    def test_project_drop_target_fixture_keeps_unassigned_chat_out_of_shared_sidebar(self):
        shared = capture.SCREENS_BY_NAME["d14-sidebar-chats"]
        drop_targets = capture.SCREENS_BY_NAME["d13-sidebar-project-open"]
        self.assertTrue(drop_targets["dropTargets"])
        self.assertEqual(capture.groups_for([shared, drop_targets]), [[shared], [drop_targets]])

    def test_width_shards_cover_both_themes_without_overlap(self):
        full = {item["name"] for item in capture.selected_screens(None, True, None)}
        desktop, phone = ({item["name"] for item in capture.selected_screens(None, True, layout)}
                          for layout in ("desktop", "phone"))
        self.assertTrue(desktop and phone)
        self.assertFalse(desktop & phone)
        self.assertEqual(desktop | phone, full)

    def test_phone_run_notices_keep_canonical_light_names_without_duplicate_twins(self):
        names = ["p02-run-retry", "p02-run-retry-dark",
                 "p02-run-limit-menu", "p02-run-limit-menu-dark"]
        for requested in (names, names[1::2]):
            with self.subTest(requested=requested):
                selected = capture.selected_screens(requested, True, "phone")
                self.assertEqual({item["name"]: item.get("light", False) for item in selected},
                                 {name: not name.endswith("-dark") for name in names})

    def test_a_skipped_screen_is_not_missing(self):
        items = [{"name": name, "layout": "desktop"} for name in ("shot", "terminal", "lost")]
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            (output / "desktop").mkdir()
            capture.screen_png(output, items[0]).write_bytes(b"png")
            capture.screen_skip(output, items[1]).write_text("terminal supervision is unavailable here\n")
            captured, skipped, missing = capture.tally(output, items)
            self.assertEqual((captured, [item["name"] for item in skipped], missing), (1, ["terminal"], 1))
            # A PNG wins over a stale skip note.
            capture.screen_skip(output, items[0]).write_text("old\n")
            self.assertEqual(capture.tally(output, items)[1], skipped)

    def test_interrupted_report_keeps_unfinished_screens(self):
        reports = [capture.interrupted([{"name": name}]) for name in ("one", "two", "three")]
        with tempfile.TemporaryDirectory() as directory:
            report = Path(directory) / "failures.txt"
            capture.write_report(report, reports)
            self.assertEqual(len(report.read_text().splitlines()), 3)
            reports[0] = ""
            reports[1] = "two: click failed\n"
            capture.write_report(report, reports)
            self.assertEqual(report.read_text(), "two: click failed\nthree: Couldn't finish the capture. Try again.\n")
            self.assertFalse(report.with_suffix(".tmp").exists())

    def test_a_stopped_group_keeps_finished_pngs_and_discards_unverified_pngs(self):
        group = [dict(view="chat", name=name, layout="phone") for name in ("finished", "unfinished")]
        for error, message in (
            (subprocess.TimeoutExpired("driver", 1), "Couldn't complete the capture group. Try again."),
            (capture.CaptureInterrupted(), "Couldn't finish the capture. Try again."),
        ):
            with self.subTest(error=type(error)), tempfile.TemporaryDirectory() as directory:
                output = Path(directory)
                finished = output / "phone/finished.png"
                pending = output / "phone/unfinished.png.tmp"
                finished.parent.mkdir()
                finished.touch()
                pending.touch()
                with patch.object(capture, "run_group", side_effect=error):
                    result, report = capture.capture_group(group, None, output, None, None, None, lambda: False)
                self.assertTrue(finished.exists())
                self.assertFalse(pending.exists())
            self.assertEqual(result, 1)
            self.assertEqual(len(report.splitlines()), 1)
            self.assertTrue(report.startswith(f"unfinished: {message}"))


class CaptureWebCleanupTest(unittest.TestCase):
    def test_driver_gets_time_to_close_its_browser(self):
        process = Mock(pid=123, **{"poll.return_value": None})
        with tempfile.TemporaryDirectory() as directory, patch.object(capture.os, "killpg") as kill:
            capture.stop_capture(process, Path(directory) / "browser.pid")
        process.terminate.assert_called_once_with()
        process.wait.assert_called_once_with(timeout=20)
        kill.assert_not_called()

    def test_hung_driver_is_killed_before_browser_fallback(self):
        process = Mock(pid=123, **{"poll.return_value": None})
        process.wait.side_effect = [subprocess.TimeoutExpired("capture", 20), 0]
        with tempfile.TemporaryDirectory() as directory, patch.object(capture, "stop_owned_browser") as stop:
            pid = Path(directory) / "browser.pid"
            pid.write_text("456 100")
            capture.stop_capture(process, pid)
            stop.assert_called_once_with(pid)
        process.kill.assert_called_once_with()

    def test_fallback_signals_only_the_owned_browser_and_logs_it(self):
        for reused in (False, True):
            with self.subTest(reused=reused), tempfile.TemporaryDirectory() as directory:
                pid = Path(directory) / "browser.pid"
                fields = ["S"] + ["0"] * 18 + ["101" if reused else "100"]
                with patch.object(Path, "read_text", side_effect=["456 100", "456 (browser) " + " ".join(fields)]), \
                        patch.object(capture.os, "pidfd_open", return_value=8) as open_pid, \
                        patch.object(capture.os, "close") as close_fd, \
                        patch.object(capture.signal, "pidfd_send_signal") as kill, \
                        patch("builtins.print") as log:
                    capture.stop_owned_browser(pid)
                open_pid.assert_called_once_with(456)
                close_fd.assert_called_once_with(8)
                if reused:
                    kill.assert_not_called()
                    log.assert_not_called()
                else:
                    kill.assert_called_once_with(8, signal.SIGKILL)
                    self.assertIn("Chromium PID 456", log.call_args.args[0])
