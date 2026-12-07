"""Pure-Python regression coverage for the streamed-reasoning fixture contract.

Run locally: python3 -B -m unittest scripts.tests.test_thinking_fixture
No application, provider or toolchain command runs here.
"""

import json
import unittest

from tests.thinking_fixture import (
    ANSWER,
    MARKER_FIRST,
    MARKER_LAST,
    MARKER_MIDDLE,
    REASONING_CHUNK,
    answer_deltas,
    assert_reasoning_exact,
    markers_split_across_deltas,
    reasoning_lines,
    reasoning_sse,
    reasoning_text,
    sse_event,
    thinking_deltas,
)


class ThinkingFixtureTest(unittest.TestCase):
    def test_markers_are_unique_ordered_and_multibyte(self):
        text = reasoning_text()
        for marker in (MARKER_FIRST, MARKER_MIDDLE, MARKER_LAST):
            self.assertEqual(text.count(marker), 1, marker)
            self.assertGreater(len(marker.encode()), len(marker), marker)
        self.assertLess(text.index(MARKER_FIRST), text.index(MARKER_MIDDLE))
        self.assertLess(text.index(MARKER_MIDDLE), text.index(MARKER_LAST))

    def test_deltas_reassemble_the_contract_text(self):
        self.assertEqual("".join(thinking_deltas()), reasoning_text())
        self.assertEqual("".join(answer_deltas()), ANSWER)

    def test_deltas_split_unicode_markers_across_boundaries(self):
        self.assertTrue(markers_split_across_deltas())
        text = reasoning_text()
        boundaries = set(range(REASONING_CHUNK, len(text), REASONING_CHUNK))
        split = [marker for marker in (MARKER_FIRST, MARKER_MIDDLE, MARKER_LAST)
                 if any(text.index(marker) < boundary < text.index(marker) + len(marker)
                        for boundary in boundaries)]
        self.assertTrue(split, "at least one Unicode marker must cross a delta boundary")

    def test_reasoning_is_long_enough_for_scroll_and_paging_checks(self):
        self.assertGreaterEqual(len(reasoning_lines()), 100)
        self.assertGreaterEqual(len(reasoning_text()), 4000)

    def test_sse_events_are_parseable_json_deltas(self):
        for chunk in reasoning_sse():
            self.assertTrue(chunk.startswith(b"data: ") and chunk.endswith(b"\n\n"))
            payload = chunk[len(b"data: "):-2]
            if payload == b"[DONE]":
                continue
            parsed = json.loads(payload.decode())
            self.assertEqual(len(parsed["choices"]), 1)
            self.assertEqual(parsed["choices"][0]["index"], 0)

    def test_exactness_assertion_rejects_truncation(self):
        text = reasoning_text()
        assert_reasoning_exact(text)
        for clipped in (text[:100], text[:len(text) // 2], text[:-1], text + " "):
            with self.assertRaises(AssertionError, msg=f"accepted clipped length {len(clipped)}"):
                assert_reasoning_exact(clipped)

    def test_sse_event_keeps_unicode_unescaped(self):
        event = sse_event({"reasoning_content": MARKER_FIRST})
        self.assertIn(MARKER_FIRST.encode(), event)


if __name__ == "__main__":
    unittest.main()
