"""Offline contract for trial_trace: python3 -m unittest discover -s examples/benchmarks -p 'test_trial_trace.py'"""
import contextlib
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import trial_trace  # noqa: E402

USAGE = {'input': 30, 'output': 7, 'requests': 3}
REVIEW = {'type': 'result_review', 'review': {
    'status': 'no_error_found', 'detail': None, 'reasoning': 'checked the rows', 'reply': '{"wrong": false}',
    'messages': [{'role': 'user', 'content': 'evidence'}], 'seconds': 1.0, 'usage': {'input': 10, 'output': 2}}}
DIAL = [
    {'type': 'system', 'session_id': 's1'},
    {'type': 'reasoning', 'delta': 'look '}, {'type': 'reasoning', 'delta': 'first'},
    {'type': 'tool_arguments', 'id': 'c1', 'delta': '{"command":'},
    {'type': 'tool_arguments', 'id': 'c1', 'delta': '"ls"}'},
    {'type': 'usage', 'prompt_tokens': 10, 'output_tokens': 3, 'seconds': 1.5},
    {'type': 'cached_usage', 'read_tokens': 4, 'write_tokens': 5},
    {'type': 'tool_call', 'call_id': 'c1', 'name': 'bash', 'summary': 'ls'},
    {'type': 'tool_result', 'call_id': 'c1', 'name': 'bash', 'text': 'clipped', 'is_error': True},
    {'type': 'text', 'delta': 'Done.'},
    {'type': 'usage', 'prompt_tokens': 10, 'output_tokens': 2, 'seconds': 1.0},
    REVIEW,
    {'type': 'result', 'ok': True, 'outcome': 'completed', 'usage': {'total': {'all': USAGE}}},
]
JOURNAL = [
    {'type': 'session', 'id': 's1'},
    {'type': 'message', 'message': {'role': 'user', 'content': 'task'}},
    {'type': 'message', 'ts': 'T1', 'message': {'role': 'assistant'}},
    {'type': 'message', 'message': {'role': 'tool', 'tool_call_id': 'c1', 'content': 'the full output'}},
    {'type': 'message', 'message': {'role': 'user', 'content': 'finish properly'}},
    {'type': 'message', 'ts': 'T2', 'message': {'role': 'assistant'}},
]
PI = [
    {'type': 'message_end', 'message': {'role': 'user', 'content': 'task'}},
    {'type': 'message_end', 'message': {
        'role': 'assistant', 'stopReason': 'toolUse', 'usage': {'input': 1, 'cacheRead': 2, 'cacheWrite': 3, 'output': 4},
        'content': [{'type': 'thinking', 'thinking': 'hmm'},
                    {'type': 'toolCall', 'id': 'p1', 'name': 'bash', 'arguments': {'command': 'ls'}}]}},
    {'type': 'message_end', 'message': {'role': 'toolResult', 'toolCallId': 'p1', 'toolName': 'bash',
                                        'content': [{'type': 'text', 'text': 'a.txt'}], 'isError': False}},
    {'type': 'agent_end'},
]


class TrialTrace(unittest.TestCase):
    def trial(self, agent, events, journal, **provenance):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        logs = Path(root.name) / 'agent'
        (logs / 'state').mkdir(parents=True)
        lines = [e if isinstance(e, str) else json.dumps(e) for e in events]
        (logs / 'stream.jsonl').write_text('\n'.join(lines))
        if journal:
            (logs / 'state' / 'session.jsonl').write_text('\n'.join(map(json.dumps, journal)))
        (logs / 'provenance.json').write_text(json.dumps({'agent': agent, 'exit_code': 0, **provenance}))
        (logs / 'first_request.json').write_text('{"tools": []}')
        return Path(root.name)

    def test_dial_steps_are_complete_ordered_and_byte_stable(self):
        trial = self.trial('dial', DIAL, JOURNAL)
        trace = trial_trace.write(trial)
        self.assertEqual(trace['problems'], [])
        self.assertEqual([(s['request'], s['kind']) for s in trace['steps']], [
            (1, 'reasoning'), (1, 'usage'), (1, 'tool_call'), (1, 'tool_result'), (1, 'harness_message'),
            (2, 'text'), (2, 'usage'), (2, 'result_review')])
        by_kind = {s['kind']: s for s in reversed(trace['steps'])}
        self.assertEqual(by_kind['reasoning']['text'], 'look first')
        self.assertEqual(by_kind['tool_call']['arguments'], {'command': 'ls'})
        self.assertEqual(by_kind['tool_result']['text'], 'the full output')
        self.assertEqual(by_kind['harness_message']['text'], 'finish properly')
        self.assertEqual((by_kind['usage']['cache_read'], by_kind['usage']['at']), (4, 'T1'))
        self.assertEqual(trace['tool_errors'], 1)
        self.assertEqual(by_kind['tool_result']['result_kind'], 'unknown')
        self.assertEqual(trace['tool_result_counts']['unknown'], 1)
        saved = [(trial / 'agent' / name).read_bytes() for name in ('trace.json', 'trace.md')]
        self.assertIn(b'checked the rows', saved[1])
        trial_trace.write(trial)
        self.assertEqual(saved, [(trial / 'agent' / name).read_bytes() for name in ('trace.json', 'trace.md')])

    def test_result_kinds_are_journal_evidence_not_raw_error_flags(self):
        for label in ('success', 'negative_discovery', 'failed_verification', 'execution_error', 'uncertain', 'future'):
            with self.subTest(label):
                message = {**JOURNAL[3]['message'], 'dial_evidence': {'result_kind': label}}
                journal = JOURNAL[:3] + [{'type': 'message', 'message': message}] + JOURNAL[4:]
                trace = trial_trace.build(self.trial('dial', DIAL, journal))
                self.assertEqual(trace['problems'], [])
                expected = 'unknown' if label == 'future' else label
                self.assertEqual(trace['tool_errors'], 1)
                self.assertEqual(trace['tool_result_counts'][expected], 1)
                self.assertEqual(sum(trace['tool_result_counts'].values()), 1)
                rendered = trial_trace.markdown(trace)
                self.assertIn(f'{expected} 1', rendered)
                self.assertIn(f'tool_result bash ERROR ({expected})', rendered)

    def test_focused_checks_are_journaled_without_inventing_model_rounds(self):
        events = DIAL[:-2]
        journal = JOURNAL.copy()
        for i in (1, 2):
            call = f'focused-check:build:{i}'
            args = {'command': f'build {i}'}
            events += [{'type': 'tool_call', 'name': 'bash', 'call_id': call, 'arguments': args},
                       {'type': 'tool_result', 'name': 'bash', 'call_id': call, 'text': 'clipped', 'is_error': False}]
            journal.append({'type': 'custom', 'custom_type': 'focused_check_v1', 'data': {
                'call_id': call, 'name': 'bash', 'arguments': args, 'content': f'full {i}',
                'dial_evidence': {'result_kind': 'success'}}})
        trace = trial_trace.build(self.trial('dial', events + DIAL[-2:], journal))
        self.assertEqual(trace['problems'], [])
        checks = [s for s in trace['steps'] if s.get('id', '').startswith('focused-check:')]
        self.assertEqual([s['arguments']['command'] for s in checks[::2]], ['build 1', 'build 2'])
        self.assertEqual([s['text'] for s in checks[1::2]], ['full 1', 'full 2'])
        self.assertEqual(trace['tool_result_counts']['success'], 2)
        self.assertEqual((trace['tool_calls'], trace['model_tool_calls'], trace['automatic_tool_calls']), (3, 1, 2))
        self.assertEqual([s['origin'] for s in checks], ['automatic'] * 4)
        self.assertIn('tool_call bash (automatic)', trial_trace.markdown(trace))
        self.assertEqual(trace['totals'], USAGE)
        incomplete = trial_trace.build(self.trial('dial', events + DIAL[-2:], journal[:-1]))
        self.assertIn('not in the journal', '; '.join(incomplete['problems']))

    def test_snapshot_and_output_sizes_are_not_provider_usage(self):
        trial = self.trial('dial', DIAL, JOURNAL)
        tools = [{'name': 'π', 'defer_loading': False},
                 {'function': {'name': 'git'}, 'dial_tool_offer': {'deferred': True}}]
        (trial / 'agent/first_request.json').write_text(json.dumps({'request': {'tools': tools}}))
        self.assertTrue(trial_trace.snapshot_tools({'tools': tools}))
        trace = trial_trace.build(trial)
        self.assertEqual(trace['snapshot_tools'], [
            {'name': 'π', 'bytes': len('{"name":"π","defer_loading":false}'.encode()), 'deferred': False},
            {'name': 'git', 'bytes': len('{"function":{"name":"git"},"dial_tool_offer":{"deferred":true}}'),
             'deferred': True}])
        self.assertEqual(trace['argument_bytes'], len('{"command":"ls"}'))
        self.assertEqual(trace['text_chars'], len('Done.'))
        self.assertEqual(trace['totals'], USAGE)

    def test_provider_bytes_align_with_main_requests_only(self):
        sizes = [{'payload_bytes': n, 'system_bytes': 12, 'tool_schema_bytes': 23,
                  'history_bytes': n - 50, 'chained': False} for n in (100, 200)]
        projection = {'requests': 2, 'provider_observations': 2, 'provider_payload_bytes': 300,
                      'prepared_requests': [{'provider_bytes': row} for row in sizes]}
        final = {**DIAL[-1], 'efficiency': {'projection_bytes': projection}}
        events = DIAL[:-1] + [final]
        trace = trial_trace.build(self.trial('dial', events, JOURNAL))
        self.assertEqual(trace['problems'], [])
        self.assertEqual([s['provider_bytes'] for s in trace['steps'] if s['kind'] == 'usage'], sizes)
        self.assertIn('"payload_bytes": 200', trial_trace.markdown(trace))
        projection['prepared_requests'].pop(0)
        trace = trial_trace.build(self.trial('dial', events, JOURNAL))
        self.assertIn('not aligned', '; '.join(trace['problems']))
        self.assertFalse(any('provider_bytes' in s for s in trace['steps']))

    def test_repeated_id_cannot_mask_a_missing_result_or_reuse_arguments(self):
        call = next(e for e in DIAL if e['type'] == 'tool_call')
        events = DIAL[:8] + [call] + DIAL[8:]
        trace = trial_trace.build(self.trial('dial', events, JOURNAL))
        problems = '; '.join(trace['problems'])
        self.assertIn('without a matching result', problems)
        self.assertIn('no recorded arguments', problems)

    def test_pi_steps_and_totals(self):
        trace = trial_trace.build(self.trial('pi', PI, [{'type': 'session', 'id': 'p'}]))
        self.assertEqual(trace['problems'], [])
        self.assertEqual([s['kind'] for s in trace['steps']], ['reasoning', 'tool_call', 'usage', 'tool_result'])
        self.assertEqual(trace['totals'], {'requests': 1, 'input': 6, 'output': 4})
        self.assertEqual((trace['model_tool_calls'], trace['automatic_tool_calls']), (1, 0))
        self.assertEqual(trace['tool_errors'], 0)
        self.assertEqual(trace['tool_result_counts']['unknown'], 1)

    def test_missing_evidence_is_reported_not_hidden(self):
        without = lambda *kinds: [e for e in DIAL if e['type'] not in kinds]
        for label, agent, events, journal, extra, expected in [
            ('hidden request', 'dial', without('result_review'), JOURNAL, {}, 'a model request is missing'),
            ('killed run', 'dial', without('result') + ['{"type":"te'], JOURNAL, {}, 'no final result event'),
            ('torn line', 'dial', DIAL + ['{"type":"te'], JOURNAL, {}, '1 unreadable stream lines'),
            ('no journal', 'dial', DIAL, [], {}, 'no session journal'),
            ('lost result', 'dial', without('tool_result'), JOURNAL, {}, 'without a matching result'),
            ('lost arguments', 'dial', without('tool_arguments'), JOURNAL, {}, 'no recorded arguments'),
            ('unsynced', 'dial', DIAL, JOURNAL, {'unsynced': ['./stream.jsonl']}, 'incomplete on the host'),
            ('killed pi', 'pi', PI[:-1], [{'type': 'session'}], {}, 'no agent_end event'),
        ]:
            with self.subTest(label):
                trial = self.trial(agent, events, journal, **extra)
                self.assertIn(expected, '; '.join(trial_trace.build(trial)['problems']))
                with contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(trial_trace.main([str(trial)]), 1)


if __name__ == '__main__':
    unittest.main()
