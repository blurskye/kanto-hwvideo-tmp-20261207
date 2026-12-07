"""Structural tests for the native full-app fixture arithmetic and loopback peer.

These run without a toolchain; they prove the exact page ranges the GUI pager
must copy and that the owned provider serves the shared reasoning contract.
"""
import json
import sys
from pathlib import Path
import unittest
import urllib.request

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from tests.native_app_fixture import (  # noqa: E402
    ANSWER,
    MODEL_ID,
    PAGE_CHARS,
    TOKEN,
    LoopbackReasoningProvider,
    page_label,
    reasoning_page,
    wait_for,
)
from tests.thinking_fixture import MARKER_FIRST, MARKER_LAST, reasoning_text  # noqa: E402


class PageRangeTest(unittest.TestCase):
    def test_contract_is_exactly_two_pages_with_markers_split(self):
        text = reasoning_text()
        first = reasoning_page(text, 0)
        second = reasoning_page(text, PAGE_CHARS)
        self.assertEqual(len(first), PAGE_CHARS)
        self.assertTrue(second)
        self.assertEqual(first + second, text)
        self.assertIn(MARKER_FIRST, first)
        self.assertNotIn(MARKER_LAST, first)
        self.assertIn(MARKER_LAST, second)
        self.assertNotIn(MARKER_FIRST, second)
        # Requesting the middle page must return the same chunk the pager shows.
        self.assertEqual(reasoning_page(text, PAGE_CHARS, 6), text[PAGE_CHARS:PAGE_CHARS + 6])

    def test_page_label_matches_displayed_range(self):
        self.assertEqual(page_label(0, 4096, 5014), 'Characters 1–4096 of 5014')
        self.assertEqual(page_label(4096, 5014, 5014), 'Characters 4097–5014 of 5014')


class WaitForTest(unittest.TestCase):
    def test_returns_last_predicate_value_after_timeout(self):
        self.assertEqual(wait_for(lambda: 'ready', 1), 'ready')
        self.assertIsNone(wait_for(lambda: None, 0.05))


class LoopbackProviderTest(unittest.TestCase):
    def test_serves_models_and_reasoning_stream_exactly(self):
        provider = LoopbackReasoningProvider().start()
        try:
            request = urllib.request.Request(provider.origin + '/models',
                                             headers={'Authorization': f'Bearer {TOKEN}'})
            with urllib.request.urlopen(request, timeout=5) as response:
                models = json.load(response)['data']
            self.assertEqual(models[0]['id'], MODEL_ID)
            self.assertTrue(models[0]['reasoning'])

            body = json.dumps({'model': MODEL_ID, 'stream': True,
                               'messages': [{'role': 'user', 'content': 'fixture'}]}).encode()
            request = urllib.request.Request(
                provider.origin + '/chat/completions', data=body,
                headers={'Authorization': f'Bearer {TOKEN}', 'Content-Type': 'application/json'})
            with urllib.request.urlopen(request, timeout=5) as response:
                stream = response.read().decode()
            reasoning = []
            content = []
            for line in stream.splitlines():
                if not line.startswith('data: ') or line == 'data: [DONE]':
                    continue
                delta = json.loads(line[6:])['choices'][0]['delta']
                if 'reasoning_content' in delta:
                    reasoning.append(delta['reasoning_content'])
                if 'content' in delta:
                    content.append(delta['content'])
            self.assertEqual(''.join(reasoning), reasoning_text())
            self.assertEqual(''.join(content), ANSWER)
            self.assertEqual(provider.summary()['requests'],
                             [{'model': MODEL_ID, 'reasoning_effort': None, 'stream': True}])
        finally:
            provider.stop()


if __name__ == '__main__':
    unittest.main()
