import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

if __package__:
    from . import preview_scorecard as card
else:
    import preview_scorecard as card


def report(build, passed):
    contract = dict(schema_version=1, source_sha256='1'*64, configuration_sha256='2'*64,
                    suite_sha256='3'*64, executable_sha256=build*64)
    cases = []
    for i, outcome in enumerate(passed):
        projection = dict(preview_recovery_calls=i, preview_tracking_truncated=False,
                          preview_possible_tracking_truncated=False, preview_shadow_candidates=1)
        efficiency = {'turns': [{'send': 1, 'report': {'projection_bytes': projection}}],
                      'recovery_observation': {'projection_bytes': projection}}
        metrics = dict(token_usage_observed=True, token_usage_incomplete=False, prompt_tokens=100+i,
                       elapsed_ms=50, efficiency=efficiency, turns_completed=1, cached_tokens=20,
                       output_tokens=20, tool_calls=1, tool_errors=0, tool_contract_errors=0,
                       runtime_usage={'all': {'requests': 1, 'cache_reported_responses': 1}})
        evidence = dict(contract_sha256='4'*64, outcome_checks=1, false_completion=False,
                        failed_check_indices=[] if outcome else [0], unavailable_check_indices=[])
        cases.append(dict(id=str(i), passed=outcome, checks_total=1, checks_passed=int(outcome),
                          evidence=evidence, metrics=metrics))
    return dict(suite='paired', contract=contract, cases=cases)


class PairedReports(unittest.TestCase):
    def test_cli_counts_failures_and_pairs_by_id(self):
        a, b = report('a', [True, False]), report('b', [False, True])
        b['cases'][0]['metrics']['prompt_tokens'] += 30
        b['cases'].reverse()
        with tempfile.TemporaryDirectory() as root:
            paths = [Path(root)/name for name in ('old', 'new')]
            for path, doc in zip(paths, [a, b]):
                path.write_text(json.dumps({'report': doc}))
            result, = json.loads(subprocess.check_output([sys.executable, card.__file__, *paths]))
        self.assertEqual((result['gained'], result['lost']), (['1'], ['0']))
        totals = result['totals']
        self.assertEqual(totals['prompt_tokens'], dict(baseline=201, candidate=231, delta=30))
        self.assertEqual(totals['preview_recovery_calls']['candidate'], 1)
        self.assertEqual(totals['cached_tokens']['baseline'], 40)
        self.assertIsNone(totals['observed_cost_usd'])
        self.assertEqual(result['per_success']['prompt_tokens'], dict(baseline=201, candidate=231))

    def test_paired_safety_does_not_cancel_or_promote(self):
        a, b = report('a', [False]*2 + [True]*18), report('b', [False]*2 + [True]*18)
        for i, doc in enumerate((a, b)):
            doc['cases'][i]['metrics']['tool_contract_errors'] = 1
            doc['cases'][i]['evidence']['false_completion'] = True
        for i, case in enumerate(b['cases']):
            case['metrics']['elapsed_ms'] = 10 * (i + 1)
        b['cases'].reverse()
        row = card.compare(a, b)
        for field in ('tool_contract_errors', 'false_completions'):
            self.assertEqual(row['totals'][field]['delta'], 0)
            self.assertEqual(row['paired_increases'][field], ['1'])
            self.assertFalse(row['descriptive_gates']['no_paired_increase_' + field])
        self.assertEqual(row['median_ms'], dict(baseline=50, candidate=105, delta=55))
        self.assertEqual(row['p95_ms']['candidate'], 190)
        self.assertAlmostEqual(row['iid_zero_loss_upper_95'], .13910834)
        self.assertFalse(row['promotion_authorized'])

    def test_missing_required_latency_rejects_pair(self):
        a, b = report('a', [True]), report('b', [True])
        del b['cases'][0]['metrics']['elapsed_ms']
        with self.assertRaisesRegex(KeyError, 'elapsed_ms'):
            card.compare(a, b)

    def test_missing_observations_block_descriptive_gates(self):
        a, b = report('a', [True, False]), report('b', [False, False])
        case = b['cases'][1]
        del case['evidence']['false_completion']
        del case['metrics']['tool_contract_errors']
        case['metrics']['token_usage_incomplete'] = True
        row = card.compare(a, b)
        for field in ('false_completions', 'tool_contract_errors', 'prompt_tokens', 'output_tokens'):
            self.assertEqual(row['observed_cases'][field], dict(baseline=2, candidate=1))
            self.assertIsNone(row['totals'][field])
        for gate in ('no_pass_losses', 'complete_token_usage', 'no_paired_increase_false_completions',
                     'no_paired_increase_tool_contract_errors'):
            self.assertFalse(row['descriptive_gates'][gate])
        self.assertIsNone(row['iid_zero_loss_upper_95'])

    def test_cost_per_success_includes_failures_and_requires_a_success(self):
        a, b = report('a', [True, True]), report('b', [False, False])
        costs = card.compare(a, b)['per_success']
        self.assertEqual(costs['prompt_tokens'], dict(baseline=100.5, candidate=None))
        self.assertIsNone(costs['observed_cost_usd']['baseline'])

    def test_context_totals_separate_prefixes_and_keep_failed_attempts(self):
        a, b = report('a', [True, False]), report('b', [True, True])
        for doc in (a, b):
            for case in doc['cases']:
                p = case['metrics']['efficiency']['turns'][0]['report']['projection_bytes']
                p.update(system_bytes=7, tool_schema_bytes=11, history_bytes=13, request_tail_bytes=5,
                         requests=2, prefix_invalidations={'initial': 1, 'none': 1},
                         stable_message_bytes=20, changed_message_bytes=9)
        result = card.compare(a, b)
        self.assertEqual(result['per_success']['prepared_bytes'], dict(baseline=72, candidate=36))
        self.assertEqual(result['totals']['message_bytes']['baseline'], 58)
        p['prefix_invalidations']['none'] = 0
        totals = card.compare(a, b)['totals']
        self.assertIsNone(totals['stable_message_bytes'])
        self.assertEqual(totals['prepared_bytes']['candidate'], 72)
        p['history_bytes'] = False
        self.assertIsNone(card.compare(a, b)['totals']['prepared_bytes'])

    def test_growth_counts_positive_steps_only_with_complete_request_rows(self):
        rows = [dict(history_bytes=h, tool_schema_bytes=s)
                for h, s in [(20, 4), (32, 6), (5, 4), (9, 4)]]
        turn = dict(requests=4, prepared_requests=rows, omitted_prepared_requests=0,
                    history_bytes=66, tool_schema_bytes=18)
        result = card.context_observations([turn, turn])
        self.assertEqual(result['history_growth_bytes'], 32)
        self.assertEqual(result['tool_schema_growth_bytes'], 4)
        for change in [dict(omitted_prepared_requests=1), dict(requests=5),
                       dict(history_bytes=65), dict(prepared_requests=rows[:-1] + [None])]:
            self.assertIsNone(card.context_observations([turn, dict(turn, **change)])
                              ['history_growth_bytes'])

    def test_noncompleted_send_costs_count_once_but_gaps_stay_unknown(self):
        case, = report('a', [False])['cases']
        turns = case['metrics']['efficiency']['turns']
        turns[0]['report']['completed'] = True
        for outcome in ('answered', 'blocked'):
            turns[1:] = [dict(send=2, report=dict(turns[0]['report'], completed=False, outcome=outcome))]
            self.assertEqual(card.observations(case)['preview_shadow_candidates'], 2)
        turns[1]['send'] = 3
        self.assertIsNone(card.observations(case)['preview_shadow_candidates'])

    def test_unknown_is_not_zero(self):
        a, b = report('a', [True]), report('b', [True])
        m = b['cases'][0]['metrics']
        m.update(token_usage_incomplete=True, observed_cost_usd=0.1, turns_completed=2)
        totals = card.compare(a, b)['totals']
        for field in ('prompt_tokens', 'observed_cost_usd', 'cached_tokens', 'preview_recovery_calls'):
            self.assertIsNone(totals[field])

    def test_unpaired_or_invalid(self):
        a = report('a', [True])
        for mutate in [lambda b: b.update(invalid_run='offline'),
                       lambda b: b['contract'].update(source_sha256='0'*64),
                       lambda b: b['contract'].update(configuration_sha256='0'*64),
                       lambda b: b['contract'].update(executable_sha256='a'*64),
                       lambda b: b['cases'].append(b['cases'][0]),
                       lambda b: b['cases'][0]['evidence'].update(false_completion=True),
                       lambda b: b['cases'][0]['evidence'].update(contract_sha256='5'*64),
                       lambda b: b['cases'][0].update(id='other'),
                       lambda b: b['cases'][0]['metrics'].update(token_usage_observed=False)]:
            b = report('b', [True])
            mutate(b)
            with self.assertRaises(ValueError):
                card.compare(a, b)

    def test_exact_discordant_pairs_by_profile(self):
        def profiles(build, names):
            return {'profile_comparison': {'profiles': [
                {'profile': {'name': name}, 'report': report(build, [build == 'a']*6)} for name in names]}}
        rows = card.score(profiles('a', ['x', 'y']), profiles('b', ['y', 'x']))
        self.assertEqual([row['mcnemar_p'] for row in rows], [0.03125, 0.03125])
        with self.assertRaises(ValueError):
            card.score(profiles('a', ['x']), profiles('b', ['y']))
