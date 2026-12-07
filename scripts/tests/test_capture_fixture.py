"""Reject malformed fixture synchronization before starting any native process."""
import json
import importlib.util
from unittest.mock import patch
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "capture-linux-window.py"


class CaptureFixtureTest(unittest.TestCase):
    def test_gpui_showcase_records_the_complete_turn(self):
        spec = importlib.util.spec_from_file_location("gpui_capture", SCRIPT.with_name("capture-gpui-screens.py"))
        capture = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(capture)
        with patch("sqlite3.connect") as connect:
            capture.seed_transcript("unused", "tools", "script")
        rows = connect.return_value.__enter__.return_value.executemany.call_args.args[1]
        turn = [row for row in rows if row[0] == "tools"]
        search = next(json.loads(row[8]) for row in turn if row[3] == "web_search")
        self.assertEqual(len(search["sources"]["links"]), 3)
        self.assertEqual(search["sources"]["links"][2]["title"], "Project guide — preserving evidence")
        self.assertIn("Have one agent check the sources and another verify the result.", turn[0][2])
        self.assertTrue(turn[1][2].endswith("and Sol verify it once it is in."))
        self.assertEqual(sum(row[3] == "exec" for row in turn), 1)
        self.assertEqual(sum(row[3] in ("file_patch", "file_write") for row in turn), 3)
        self.assertIn("Sol has finished: both regression checks pass.", turn[-2][2])

    def test_gpui_file_edits_keep_contents_only_in_the_file_panel(self):
        spec = importlib.util.spec_from_file_location("gpui_capture", SCRIPT.with_name("capture-gpui-screens.py"))
        capture = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(capture)
        with patch("sqlite3.connect") as connect:
            capture.seed_transcript("unused", "tools", "script")
        rows = connect.return_value.__enter__.return_value.executemany.call_args.args[1]
        edits = [row for row in rows if row[0] == "tools" and row[3] in ("file_patch", "file_write")]
        self.assertEqual([row[2] for row in edits], ["", "", ""])
        self.assertEqual([json.loads(row[8])["project_details"]["files"][0]["after"] for row in edits],
                         [capture.GUARDED, capture.TESTS, capture.NOTES])

    def test_gpui_edit_marker_does_not_match_a_read_card(self):
        spec = importlib.util.spec_from_file_location("gpui_capture", SCRIPT.with_name("capture-gpui-screens.py"))
        capture = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(capture)
        marker = "Edited research/pipeline.py"
        self.assertTrue(capture.marker_matches("Edited research/pipeline.py\nDone 300 ms", marker))
        self.assertFalse(capture.marker_matches("Read research/pipeline.py\nCopy exact source", marker))
        self.assertFalse(capture.marker_matches("Edited research/NOTES.md\nCopy exact source", marker))

    def test_gpui_question_counter_preserves_the_first_and_total_digits(self):
        spec = importlib.util.spec_from_file_location("gpui_capture", SCRIPT.with_name("capture-gpui-screens.py"))
        capture = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(capture)
        first = capture.QUESTION_FIRST_OF_TWO
        for label in ("1 of 2", "1of 2", "10of 2"):
            self.assertTrue(capture.marker_matches(f"Sisyphus asks · {label}", first))
        for label in ("2 of 2", "1 of 12", "11 of 2", "10 of 2", "10of 12", "1 off 2", "1of 20", "11of 2"):
            self.assertFalse(capture.marker_matches(f"Sisyphus asks · {label}", first))

    def test_gpui_pixel_check_accepts_antialiased_token_pixels_only(self):
        spec = importlib.util.spec_from_file_location("gpui_capture", SCRIPT.with_name("capture-gpui-screens.py"))
        capture = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(capture)
        # Real ImageMagick txt: rows from the dark open chip's accent ring.
        sample = ("0,0: (44,120,223)  #2C78DF  srgb(44,120,223)\n"
                  "1,0: (41,112,207)  #2970CF  srgb(41,112,207)\n"
                  "2,0: (32,32,33)  #202021  srgb(32,32,33)\n"
                  "3,0: (47,128,237)  #2F80ED  srgb(47,128,237)\n")
        self.assertEqual(capture.near_color_pixels(sample, "#2F80ED"), 2)
        self.assertEqual(capture.near_color_pixels(sample, "#A1A1A1"), 0)

    def test_gpui_click_span_does_not_include_adjacent_controls(self):
        spec = importlib.util.spec_from_file_location("gpui_capture", SCRIPT.with_name("capture-gpui-screens.py"))
        capture = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(capture)
        self.assertEqual(capture.marker_span(["Bots", "Projects", "Chats"], "Projects"), (1, 2))
        self.assertEqual(capture.marker_span(["Cancel", "Make", "de", "fault"], "Make default"), (1, 4))
        self.assertEqual(capture.marker_span(["Saved", "Save"], "Save"), (1, 2))

    def test_fixture_expectations_are_bounded(self):
        for state in ({}, {"unknown": 1}, {"draft_length": -1}, {"draft_length": 4097},
                      {"message_count": 1001}, {"viewport_width": 100},
                      {"viewport_width": "640"}, {"draft_length": True}):
            with self.subTest(state=state), tempfile.TemporaryDirectory(prefix="kanto-capture-args-") as directory:
                fixture = Path(directory) / "actions.json"
                fixture.write_text(json.dumps([{"kind": "expect-fixture", "state": state}]))
                result = subprocess.run([sys.executable, str(SCRIPT), "/nonexistent-kanto",
                                         "--actions", str(fixture)], capture_output=True, text=True)
                self.assertEqual(result.returncode, 2)
                self.assertIn("expect-fixture requires bounded", result.stderr)
                self.assertNotIn("Capture artifacts", result.stdout)
