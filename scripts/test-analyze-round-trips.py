#!/usr/bin/env python3
"""Known-answer tests for analyze-round-trips.py using synthetic journals."""
import importlib.util
import json
import unittest
from collections import Counter, defaultdict
from datetime import datetime, timezone
from pathlib import Path

SPEC = importlib.util.spec_from_file_location('round_trips', Path(__file__).with_name('analyze-round-trips.py'))
rt = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(rt)


class Journal:
    def __init__(self):
        self.lines, self.count, self.clock = [], 0, 1_800_000_000_000

    def message(self, **message):
        self.count += 1
        self.clock += 10
        stamp = datetime.fromtimestamp(self.clock / 1000, timezone.utc).isoformat().replace('+00:00', 'Z')
        self.lines.append(json.dumps({'type': 'message', 'id': f'e{self.count}', 'ts': stamp, 'message': message}))

    def user(self, text='go', **extra):
        self.message(role='user', content=text, **extra)
        return self

    def request(self, started, ms, phase='completed'):
        node = {'kind': 'inference', 'id': f'i{len(self.lines)}', 'result': {
            'phase': phase, 'timeline': {'started_ms': started},
            'data': {'latency': {'total_ms': ms, 'response_wait_ms': ms // 2}}}}
        self.lines.append(json.dumps({'type': 'runtime', 'node': node}))

    def round(self, *calls, ms=1000):
        """Each call is (tool name, arguments, result text[, is_error])."""
        started = self.clock + 1
        self.clock += ms
        ids = [f'c{self.count}-{n}' for n in range(len(calls))]
        self.message(role='assistant', content='', tool_calls=[
            {'id': i, 'function': {'name': c[0], 'arguments': json.dumps(c[1])}} for i, c in zip(ids, calls)])
        self.request(started, ms)  # journaled after the response it describes, as Dial does
        for i, c in zip(ids, calls):
            self.message(role='tool', tool_call_id=i, content=c[2], is_error=len(c) > 3 and c[3])
        return self

    def run(self, seen=None):
        self.scores, self.diagnostics = defaultdict(Counter), Counter()
        rounds, self.turns = rt.analyze_session(
            self.lines, self.scores, set() if seen is None else seen, self.diagnostics)
        return rounds

    def last(self):
        return self.run()[-1].bucket


EDIT = ('edit', {'input': '[src/a.rs#AB12]\nPUT 1.=1:\n+x'}, 'ok')
TEST = ('bash', {'command': 'cargo test -p a'}, 'test result: ok')
READ_A = ('read', {'path': 'src/a.rs'}, 'body')


class Classification(unittest.TestCase):
    def test_shell_kinds(self):
        for command, kind in [
            ('rg -n foo src | head -5', 'lookup'), ('git diff --stat && git log -1', 'lookup'),
            ("grep 'a > b; rm x' f.rs", 'other'),  # conservative: redirect-like text is not trusted
            ('cat a.rs 2>/dev/null', 'lookup'), ('ls 2>&1', 'lookup'),
            ('sed -i s/a/b/ f', 'other'), ('cat a > b', 'other'), ('for f in a b; do cat $f; done', 'lookup'),
            ('for f in a b; do rm $f; done', 'other'), ('git -C x status', 'lookup'), ('git -C x push', 'other'), ('git commit -m x', 'other'),
            ('cd x && cargo test --locked', 'check'), ('python3 build.py', 'other'),
        ]:
            with self.subTest(command):
                self.assertEqual(rt.shell_kind(command), kind)

    def test_round_buckets(self):
        search = ('grep', {'pattern': 'retry'}, '@f1(src/a.rs):3:fn retry')
        failed = ('bash', {'command': 'cargo test'}, 'src/a.rs:9: panicked\ntest result: FAILED')
        wait = ('bg', {'action': 'wait', 'name': 'x'}, 'running')
        cases = [
            ('first', [READ_A]),
            ('poll', [wait], [wait]),
            ('bookkeeping', [READ_A], [('todo', {}, 'ok')]),
            ('wrap_up_after_check', [TEST], []),
            ('wrap_up_other', [READ_A], []),
            ('wrap_up_other', [failed], []),
            ('detached_check', [EDIT], [TEST]),
            ('check', [EDIT, TEST], [TEST]),
            ('mixed_lookup', [READ_A], [READ_A, wait]),
            ('other', [READ_A], [('eval', {'code': '1'}, '1')]),
            ('wrap_up_other', [('bash', {'command': 'cargo test', 'background': True}, 'started')], []),
            ('failure_lookup', [failed], [READ_A]),
            ('same_file', [READ_A], [READ_A]),
            ('from_last_result', [search], [('read', {'path': '@f1:1-20'}, 'x')]),
            ('new_lookup', [READ_A], [('read', {'path': 'src/never.rs'}, 'x')]),
            ('edit', [READ_A], [EDIT, TEST]),
        ]
        for expected, *rounds in cases:
            with self.subTest(expected, rounds=len(rounds)):
                journal = Journal().user()
                for calls in rounds:
                    journal.round(*calls)
                self.assertEqual(journal.last(), expected)

    def test_target_known_before_last_result_is_available_earlier(self):
        journal = Journal().user('compare src/a.rs with src/b.rs').round(READ_A)
        journal.round(('read', {'path': 'src/b.rs'}, 'x'))
        self.assertEqual(journal.last(), 'available_earlier')

    def test_user_message_starts_a_new_chain(self):
        journal = Journal().user().round(EDIT).user('now test').round(TEST)
        self.assertEqual(journal.last(), 'first')
        self.assertEqual(journal.turns, [1, 1])


class Accounting(unittest.TestCase):
    def test_requests_are_charged_to_the_response_they_produced(self):
        journal = Journal().user().round(READ_A, ms=1000).round(EDIT, ms=2000)
        journal.request(journal.clock + 1, 90_000, 'interrupted')  # stopped, then a new message
        journal.clock += 90_000
        journal.user('again')
        journal.request(journal.clock + 1, 500, 'interrupted')  # failed attempt, retried
        journal.clock += 500
        journal.round(READ_A, ms=4000)
        self.assertEqual([r.total_ms for r in journal.run()], [1000, 2000, 4500])
        self.assertEqual(journal.diagnostics['interrupted request seconds'], 90)

    def test_predictor_precision_and_near_miss(self):
        search = ('grep', {'pattern': 'retry'}, '@f1(src/a.rs):3:fn retry')
        two = ('grep', {'pattern': 'retry'}, '@f1(src/a.rs):3:x\n@f2(src/b.rs):3:x')
        journal = Journal().user().round(search).round(READ_A).round(search).round(EDIT)
        journal.round(two).round(READ_A)
        journal.run()
        score = journal.scores['search names one file -> open it']
        self.assertEqual((score['fired'], score['exact'], score['exact_ms']), (2, 1, 1000))

    def test_forked_rounds_count_once(self):
        journal, seen = Journal().user().round(READ_A).round(EDIT), set()
        self.assertEqual(len(journal.run(seen)), 2)
        self.assertEqual(len(journal.run(seen)), 0)
        self.assertEqual(journal.diagnostics['rounds copied by forks'], 2)

    def test_summary_partitions_rounds_and_time(self):
        journal = Journal().user().round(READ_A, ms=3000).round(EDIT, ms=1000).round(TEST).round()
        journal.lines.append('{torn')
        rounds = journal.run()
        report = rt.summarize(rounds, journal.turns, 1, journal.scores, journal.diagnostics)
        self.assertEqual(sum(b['rounds'] for b in report['buckets'].values()), 4)
        self.assertEqual(sum(b['model_ms'] for b in report['buckets'].values()), 6000)
        self.assertEqual(report['wait_ms'], 3000)
        self.assertEqual(report['diagnostics'], {'malformed lines': 1, 'rounds without timing': 0})
        self.assertEqual(report['decision_rounds'], 2)
        self.assertEqual(report['mechanical_rounds'], 2)
        self.assertAlmostEqual(report['decision_density'], 0.5)
        rendered = rt.render(report)
        self.assertIn('4 model rounds', rendered)
        self.assertIn('Decision density', rendered)

    def test_feature_adoption_and_repair_predictors(self):
        failed = ('verify', {'targets': ['tests/retry.rs']}, 'src/retry.rs:9: panicked\ntest result: FAILED', True)
        grep_prev = ('grep', {'pattern': 'retry', 'preview': True}, '@f1(src/retry.rs):3:fn retry')
        read_ctx = ('read', {'path': 'src/retry.rs', 'structural_context': True}, 'body')
        read_same = ('read', {'path': 'src/retry.rs'}, 'more body')
        verify_failed = ('verify', {'targets': ['failed']}, 'Verify: Passed 1, Failed 0')
        journal = (
            Journal()
            .user()
            .round(grep_prev)
            .round(read_ctx)
            .round(read_same)
            .round(failed)
            .round(EDIT)
            .round(verify_failed)
        )
        rounds = journal.run()
        report = rt.summarize(rounds, journal.turns, 1, journal.scores, journal.diagnostics)
        adopt = report['feature_adoption']
        self.assertEqual(adopt['grep_calls'], 1)
        self.assertEqual(adopt['grep_with_preview'], 1)
        self.assertEqual(adopt['read_calls'], 2)
        self.assertEqual(adopt['read_with_structural_context'], 1)
        self.assertEqual(adopt['verify_calls'], 2)
        self.assertEqual(adopt['verify_with_failed_target'], 1)
        self.assertEqual(journal.scores['read -> read same file']['exact'], 1)
        self.assertEqual(journal.scores['edit after failed check -> rerun check']['exact'], 1)


if __name__ == '__main__':
    unittest.main()
