import sys
from pathlib import Path
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from tests.fullapp_phases import summarize_fullapp_phases  # noqa: E402


class FullAppAggregationTest(unittest.TestCase):
    def test_both_requested_phases_pass(self):
        result = summarize_fullapp_phases({'all': 0, 'thinking': 0})
        self.assertTrue(result['passed'])
        self.assertEqual(result['executed'], ['all', 'thinking'])
        self.assertEqual(result['failed'], [])
        self.assertEqual(result['not_executed'], [])

    def test_failing_broad_phase_never_aggregates_as_pass(self):
        result = summarize_fullapp_phases({'all': 1, 'thinking': 0})
        self.assertFalse(result['passed'])
        self.assertEqual(result['failed'], ['all'])
        self.assertEqual(result['exits'], {'all': 1, 'thinking': 0})
        self.assertIn('all', result['summary'])

    def test_failing_focused_phase_never_aggregates_as_pass(self):
        result = summarize_fullapp_phases({'all': 0, 'thinking': 1})
        self.assertFalse(result['passed'])
        self.assertEqual(result['failed'], ['thinking'])

    def test_phase_that_did_not_run_is_not_a_pass(self):
        result = summarize_fullapp_phases({'thinking': 0})
        self.assertFalse(result['passed'])
        self.assertEqual(result['executed'], ['thinking'])
        self.assertEqual(result['not_executed'], ['all'])
        self.assertIn('did not run', result['summary'])

    def test_explicit_requested_scope_is_preserved(self):
        result = summarize_fullapp_phases({'thinking': 0}, requested=['thinking'])
        self.assertTrue(result['passed'])
        self.assertEqual(result['requested'], ['thinking'])


if __name__ == '__main__':
    unittest.main()
