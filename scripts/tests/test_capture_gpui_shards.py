"""Check the builder matrix partition without launching a desktop or browser."""
import collections
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest

BATCH = Path(__file__).resolve().parents[1] / "capture-gpui-batch.sh"


class CaptureShardsTest(unittest.TestCase):
    def batch(self, directory, theme, *, shard="all", recipes=""):
        return subprocess.run(
            ["bash", str(BATCH), sys.executable, sys.executable, directory],
            env={**os.environ, "PATH": f"{directory}:{os.environ['PATH']}",
                 "GPUI_CAPTURE_THEME": theme, "GPUI_CAPTURE_SHARD": shard,
                 "GPUI_CAPTURE_RECIPES": recipes, "GPUI_CAPTURE_EXTRAS": "1"},
            capture_output=True, text=True, check=False,
        )

    def test_split_assigns_each_recipe_once_and_keeps_terminal_skips(self):
        with tempfile.TemporaryDirectory() as directory:
            self.stub_timeout(directory)
            for theme in ("dark", "light"):
                with self.subTest(theme=theme):
                    complete, one, two = (self.batch(directory, theme, shard=shard)
                                          for shard in ("all", "1/2", "2/2"))
                    for run in (complete, one, two):
                        self.assertEqual(run.returncode, 0, run.stderr)
                    steps = lambda run: re.findall(r"^STEP .+$", run.stdout, re.MULTILINE)
                    counts = collections.Counter(steps(one) + steps(two))
                    self.assertEqual(counts, collections.Counter(steps(complete)))
                    self.assertTrue(all(count == 1 for count in counts.values()))
                    self.assertIn(f"STEP gpui-{theme}-full EXIT=0", counts)
                    self.assertIn(f"STEP gpui-{theme}-dashboard-only EXIT=0", counts)
                    self.assertIn(f"STEP gpui-{theme}-focus-only SKIPPED (requires terminal)", counts)
                    self.assertIn(f"STEP gpui-{theme}-editor-terminal-failures SKIPPED (requires terminal)", counts)

    def test_targeted_run_has_no_unrequested_recipes(self):
        with tempfile.TemporaryDirectory() as directory:
            self.stub_timeout(directory)
            run = self.batch(directory, "light", recipes="settings-browser subagent-bar full")
            self.assertEqual(run.returncode, 0, run.stderr)
            self.assertEqual(re.findall(r"^STEP (.+) EXIT=0$", run.stdout, re.MULTILINE), [
                "gpui-light-subagent-bar", "gpui-light-settings-browser", "gpui-light-full",
            ])
            unknown = self.batch(directory, "light", recipes="does-not-exist subagent-bar")
            self.assertEqual(unknown.returncode, 2)
            self.assertIn("Unknown GPUI recipe: does-not-exist", unknown.stderr)
            self.assertNotIn("STEP ", unknown.stdout)

    def test_failed_recipe_does_not_prevent_the_next_recipe_from_running(self):
        with tempfile.TemporaryDirectory() as directory:
            self.stub_timeout(directory, 'for arg do [ "$arg" != --subagent-bar ] || exit 7; done')
            run = self.batch(directory, "dark", recipes="subagent-bar settings-browser")
            self.assertEqual(run.returncode, 1)
            self.assertIn("STEP gpui-dark-subagent-bar EXIT=7", run.stdout)
            self.assertIn("STEP gpui-dark-settings-browser EXIT=0", run.stdout)

    @staticmethod
    def stub_timeout(directory, script=""):
        stub = Path(directory) / "timeout"
        stub.write_text(f"#!/bin/sh\n{script}\nexit 0\n")
        stub.chmod(0o700)
