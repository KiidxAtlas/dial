"""Offline coverage and eligibility checks; no benchmark execution."""
import json
import unittest

if __package__:
    from . import context_matrix as matrix
else:
    import context_matrix as matrix


class ContextMatrixTests(unittest.TestCase):
    def test_published_inventory_matches_suites(self):
        result = matrix.inventory()
        path = matrix.MEASUREMENTS / 'context-matrix.json'
        self.assertEqual(result, json.loads(path.read_text(encoding='utf-8')))
        keys = {case['id'] for case in result['tasks']}
        self.assertEqual(len(keys), len(result['tasks']))
        self.assertEqual(len(keys), 100)
        for group, coverage in result['coverage'].items():
            self.assertEqual(coverage['gap'], 0, group)
        for case in result['tasks']:
            fixture = matrix.ROOT.parents[1] / case['project']
            self.assertTrue(fixture.is_dir(), case['id'])
        self.assertNotIn('reuse-evidence', keys)  # same add repair as failing-test-repair
        self.assertIn('failing-test-repair', result['prior_pilot_overlap'])

    def test_route_only_or_short_journey_is_not_eligible(self):
        for checks, turns, error in [
            (['tool_invoked', 'metric'], [], 'missing outcome'),
            (['file_equals'], [{'compact_before': True}], 'compaction journey'),
            (['file_equals'], [{}, {}], 'compaction journey'),
        ]:
            with self.subTest(checks=checks, turns=turns), self.assertRaisesRegex(ValueError, error):
                matrix.validate(dict(id='continued-session', turns=turns,
                                     checks=[dict(kind=k) for k in checks]))
