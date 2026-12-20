"""Offline stream and scoring contract; no Harbor installation, Docker or provider required."""
import json
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import AsyncMock, patch

if __package__:
    from . import cross_agent
else:
    import cross_agent

site = SimpleNamespace(DialAgent=object, ENV={}, MODEL='claude-sonnet-4-6')
with patch.dict(sys.modules, dial_harbor=site, cross_agent=cross_agent):
    if __package__:
        from . import harbor_capture as adapter
    else:
        import harbor_capture as adapter


def stream(*events):
    return '\n'.join(map(json.dumps, events))


class CaptureTests(unittest.IsolatedAsyncioTestCase):
    async def test_private_stream_retains_only_public_observations_and_trial_accounting(self):
        notice = 'Completion deferred: missing check.\nRun the verifier.'
        args = '{"command":"private-é","private":true,"check":true}'
        model = f'anthropic/{site.MODEL}'
        total = {'requests': 2, 'successful_requests': 2, 'reported_responses': 2,
                 'input': 100, 'output': 11, 'cache_read': 50}
        stdout = stream(
            {'type': 'text', 'delta': 'I will '}, {'type': 'reasoning', 'delta': 'private'},
            {'type': 'text', 'delta': 'check.'},
            {'type': 'tool_arguments', 'index': 0, 'name': 'shell', 'delta': args[:9]},
            {'type': 'tool_arguments', 'index': 0, 'name': '', 'delta': args[9:]},
            {'type': 'usage', 'prompt_tokens': 40, 'output_tokens': 8, 'extra': 'private'},
            {'type': 'cached_usage', 'read_tokens': 20},
            {'type': 'tool_call', 'summary': 'private'}, {'type': 'tool_result', 'text': 'private'},
            {'type': 'notice', 'message': 'private'}, {'type': 'notice', 'message': notice},
            {'type': 'text', 'delta': 'Bearer pri'}, {'type': 'text', 'delta': 'vate'},
            {'type': 'usage', 'prompt_tokens': 60, 'output_tokens': 3},
            {'type': 'result', 'text': 'private', 'tool_trace': 'private',
             'outcome': 'incomplete',
             'efficiency': {'projection_bytes': {'prepared_requests': [
                 {'phase': 'recovery', 'history_bytes': 42, 'content': 'private'}]},
                 'completion_evidence': {'checks': {'unattended_evidence_reason': 'missing_current_check',
                                                    'latest': 'private'}}},
             'tool_calls': [{'name': 'shell', 'is_error': True, 'summary': 'private'}],
             'usage': {'total': {'all': total, 'by_model': {model: {'main': total}}}}})
        env = SimpleNamespace(exec=AsyncMock(side_effect=[
            SimpleNamespace(stdout=stdout, stderr='private', return_code=0), SimpleNamespace(return_code=1)]))
        agent, context = adapter.DialAgent(), SimpleNamespace()
        with tempfile.TemporaryDirectory() as directory:
            agent.logs_dir = Path(directory)
            await agent.run('task', env, context)
            self.assertEqual(list(agent.logs_dir.iterdir()), [agent.logs_dir / 'dial.json'])
            raw = (agent.logs_dir / 'dial.json').read_text()
        self.assertNotIn('private', raw)
        message, tool, first, cache, deferred, sensitive, second, final = map(json.loads, raw.splitlines())
        self.assertEqual(message['text'], 'I will check.')
        self.assertEqual((tool['name'], tool['bytes'], tool['fields']), ('shell', len(args.encode()), ['check', 'command']))
        self.assertEqual((first['prompt_tokens'], cache['read_tokens'], second['output_tokens']), (40, 20, 3))
        self.assertIsNone(cache['write_tokens'])
        self.assertEqual(deferred['message'], notice)
        self.assertEqual(sensitive['text'], cross_agent.REDACTED)
        self.assertEqual(final['usage']['total']['all'], total)
        self.assertEqual(final['outcome'], 'incomplete')
        self.assertEqual(final['efficiency']['projection_bytes']['prepared_requests'],
                         [{'phase': 'recovery', 'history_bytes': 42}])
        self.assertEqual(final['efficiency']['completion_evidence']['checks'],
                         {'unattended_evidence_reason': 'missing_current_check'})
        self.assertEqual(context.metadata['models'], [model])
        self.assertEqual(context.metadata['tool_errors'], 1)
        self.assertEqual((context.n_input_tokens, context.n_output_tokens, context.n_cache_tokens), (100, 11, 50))

    def test_dispatch_failures_are_not_attached_check_failures(self):
        stdout = stream(
            {'type': 'tool_result', 'name': 'write', 'is_error': False, 'call_id': 'private',
             'data': {'post_write_verify': {'is_error': True, 'text': 'private'}}},
            {'type': 'tool_result', 'name': 'edit', 'is_error': False,
             'data': {'post_edit_verify': {'is_error': False, 'data': {'private': 2}}}},
            {'type': 'tool_result', 'name': 'edit', 'data': {'post_edit_verify': {'is_error': 'private'}}},
            {'type': 'result', 'tool_calls': [{'name': 'write', 'is_error': False}],
             'tool_trace': {'calls_omitted': 1, 'calls': [
                 {'tool': 'write', 'ordinal': 1, 'outcome': 'ok', 'input_keys': ['private']},
                 {'tool': 'edit', 'ordinal': 4, 'outcome': 'error', 'error_class': 'edit_source_changed',
                  'input_sha256': 'private'},
                 {'tool': 'shell', 'ordinal': 5, 'outcome': 'error', 'error_class': 'private'}]}})
        events = list(adapter.capture(stdout))
        self.assertNotIn('private', json.dumps(events))
        failed, passed, result = events
        self.assertEqual(failed, {'type': 'attached_verification', 'name': 'write', 'is_error': True})
        self.assertEqual(passed, {'type': 'attached_verification', 'name': 'edit', 'is_error': False})
        self.assertFalse(result['tool_calls'][0]['is_error'])
        self.assertEqual(result['dispatch'], {'calls_omitted': 1, 'errors': [
            {'tool': 'edit', 'ordinal': 4, 'error_class': 'edit_source_changed'},
            {'tool': 'shell', 'ordinal': 5}]})

    def test_verification_and_projection_keep_only_structured_observations(self):
        checks = {'current_checks': 1, 'passing_checks': 1, 'stale_checks': 2,
                  'current_inspection': 'saved_output', 'current_shell_pass': False,
                  'unattended_evidence_reason': 'focused_behavior'}
        evidence = {'checks': checks, 'verification_coverage': 'partial_or_stale',
                    'work_completion_accepted': True}
        request = {'phase': 'delivery', 'guidance_priority': 'review', 'estimated_fixed_tokens': 32,
                   'artifact_guidance': 'check_passed',
                   'estimated_history_tokens': 18, 'superseded_draft_projections': 1,
                   'superseded_draft_saved_bytes': 200}
        projection = {'mode_acknowledgments': 1, 'completion_nudges': 2,
                      'prepared_requests': [request, {}]}
        metrics = adapter.ledger({'efficiency': {
            'completion_evidence': {**evidence, 'checks': {**checks, 'private': 1, 'latest': ['private']}},
            'projection_bytes': {**projection, 'prepared_requests': [
                {**request, 'private': 1}, {'guidance_priority': 'private', 'phase': 'private',
                                            'artifact_guidance': 'private'}]}}})
        self.assertEqual(metrics['efficiency'], {'completion_evidence': evidence, 'projection_bytes': projection})

    def test_bounds_do_not_displace_usage_and_partial_arguments_do_not_leak(self):
        long_text = {'type': 'text', 'delta': 'checked. ' * 500}
        usage = {'type': 'usage', 'prompt_tokens': None}
        partial = {'type': 'tool_arguments', 'index': 1, 'name': 'write', 'delta': '{"content":"private'}
        with patch.object(adapter, 'MAX_EXCERPTS', 1):
            first, _, limit, last, tool = adapter.capture(stream(long_text, usage, long_text, usage, partial))
        self.assertEqual(len(first['text']), adapter.MAX_EXCERPT)
        self.assertEqual(limit['type'], 'assistant_limit')
        self.assertIsNone(last['prompt_tokens'])
        self.assertIsNone(tool['fields'])
        self.assertNotIn('private', json.dumps(tool))
