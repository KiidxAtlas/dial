"""Offline web coding benchmark contracts. Never invokes a real agent."""
import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import web_grounded as bench  # noqa: E402
import test_trial_trace as fixture  # noqa: E402


class GroundedTests(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.root = Path(root.name)

    def test_exa_source_and_control_isolation(self):
        key = {'variable': 'EXA_API_KEY', 'key_saved': True}
        reply = {'id': 2, 'result': {'search_keys': [key]}}
        with patch.dict(os.environ, EXA_API_KEY=' ', DIAL_BENCH_SHARED_EXA='1'), \
                patch.object(subprocess, 'run') as rpc:
            rpc.return_value.stdout = json.dumps(reply)
            self.assertEqual(bench.exa_source('dial'), 'saved')
            key['key_saved'] = False
            rpc.return_value.stdout = json.dumps(reply)
            with self.assertRaisesRegex(SystemExit, 'Save an Exa key'):
                bench.exa_source('dial')
            for source in ('saved', 'environment'):
                if source == 'environment':
                    os.environ['EXA_API_KEY'] = 'test-only'
                    self.assertEqual(bench.exa_source('dial'), source)
                for mode in bench.MODES:
                    agent = self.root / source / mode
                    env = bench.setup(agent, mode)
                    enabled = mode in ('exa', 'verified')
                    self.assertEqual('EXA_API_KEY' in env, enabled and source == 'environment')
                    self.assertEqual(env.get('DIAL_BENCH_SHARED_EXA') == '1', enabled and source == 'saved')
                    config = (agent / 'state/config.toml').read_text()
                    self.assertNotIn('test-only', config)
                    self.assertEqual(tomllib.loads(config)['sandbox']['mode'], 'dev')

    @unittest.skipUnless(sys.platform in ('darwin', 'linux') and sys.version_info[:2] == (3, 14),
                         'requires the live verifier runtime')
    def test_verifier_cannot_read_sibling_state(self):
        work = self.root / 'work'
        work.mkdir()
        (self.root / 'private').write_text('fixture')
        (work / 'solution.py').write_text('def solve(): return open("../private").read()')
        result = bench.grade(work, 'try: solve()\nexcept OSError: pass\nelse: raise AssertionError')
        self.assertEqual(result.returncode, 0, result.stderr)

    @unittest.skipUnless(sys.version_info[:2] == (3, 14) and os.name == 'posix', 'requires CPython 3.14 on POSIX')
    def test_behavioral_checks_discriminate(self):
        repairs = {
            'strict-map': 'def solve(a,b): return map(int.__add__, a,b,strict=True)',
            'new-docs': 'import fnmatch\ndef solve(names, pattern): return fnmatch.filterfalse(names, pattern)',
            'migration': 'from shutil import which as solve',
            'upstream': 'from pathlib import Path\ndef solve(n): return Path(n).suffix not in ("", ".")',
            'outdated': 'from asyncio import run as solve',
            'conflicting': 'import argparse\ndef solve(): return argparse.ArgumentParser(color=False)',
            'local-regression': 'def solve(n): return 5*n - 2*(n>=3)',
        }
        for key, (_, broken, checks) in bench.CASES.items():
            with self.subTest(key=key):
                path = self.root / 'solution.py'
                path.write_text(broken)
                self.assertEqual(bench.grade(self.root, checks).returncode, 1)
                path.write_text(repairs[key])
                result = bench.grade(self.root, checks)
                self.assertEqual(result.returncode, 0, result.stderr)

    @unittest.skipUnless(os.name == 'posix', 'POSIX process groups')
    def test_smoke_keeps_journal_and_review_and_refuses_missing_usage(self):
        def fake(command, cwd, env, timeout):
            if '-IBS' in command:
                self.assertEqual(env, {})
                return subprocess.CompletedProcess(command, 0, '', '')
            state = Path(env['DIAL_HOME'])
            config = tomllib.loads((state / 'config.toml').read_text())
            for body in ('{"tools":[]}', '{"second":true}'):
                subprocess.run(config['hooks'][0]['command'], input=body, text=True, check=True)
            (state / 'session.jsonl').write_text('\n'.join(map(json.dumps, fixture.JOURNAL)))
            return subprocess.CompletedProcess(command, 0, '\n'.join(map(json.dumps, events)), '')

        events = [dict(event) for event in fixture.DIAL if event['type'] != 'tool_arguments']
        for event in events:
            if event['type'] == 'tool_call':
                event.update(name='web_search', arguments={'intent': 'docs', 'provider': 'exa'})
            if event['type'] == 'tool_result':
                event.update(name='web_search', is_error=False)
        with patch.object(bench, 'execute', fake):
            spec = {'binary_path': '/never/invoked', 'model': 'offline'}
            row = bench.trial(self.root, spec, 'exa', 'strict-map', True)
            self.assertEqual(row['requests'], 3)
            agent = self.root / 'strict-map-exa/agent'
            self.assertEqual(bench.load(agent / 'first_request.json'), {'tools': []})
            trace = bench.load(agent / 'trace.json')
            self.assertIn('the full output', [step.get('text') for step in trace['steps']])
            with self.assertRaisesRegex(SystemExit, 'off-policy'):
                bench.validate(trace, 'conventional', False)
            events.remove(fixture.REVIEW)
            with self.assertRaisesRegex(SystemExit, 'usage'):
                bench.trial(self.root, spec, 'exa', 'new-docs', True)

    def test_review_pending_then_all_attempt_cost_and_support(self):
        rows = []
        for case, passed in [('strict-map', True), ('local-regression', False)]:
            rows.append(dict(mode='exa', case=case, checks_pass=passed, seconds=5, input=30, output=7,
                             requests=3, searches=1))
            folder = self.root / (case + '-exa')
            folder.mkdir()
            bench.save(folder / 'review.json', dict(requirements_met=None, failed_attempts=1,
                                                    supported=1, citations=2, search_usd=None))
        bench.save(self.root / 'trials.json', rows)

        def metrics():
            with contextlib.redirect_stdout(io.StringIO()):
                bench.report(self.root)
            return bench.load(self.root / 'report.json')['summary']['exa']

        pending = metrics()
        self.assertIsNone(pending['solved'])
        self.assertIsNone(pending['search_usd_per_solution'])
        for path in self.root.glob('*/review.json'):
            bench.save(path, dict(bench.load(path), requirements_met=True, search_usd=0.03))
        scored = metrics()
        self.assertEqual(scored['solved'], 1)
        self.assertEqual(scored['seconds_per_solution'], 10)
        self.assertEqual(scored['search_usd_per_solution'], 0.06)
        self.assertEqual(scored['failed_attempts'], 2)
        self.assertEqual(scored['citation_support_accuracy'], 0.5)
        self.assertEqual(scored['unnecessary_search_rate'], 1)

    def test_matched_comparison_requires_unique_matrix_and_preserves_unknowns(self):
        rows = []
        for case in bench.CASES:
            for mode in bench.MODES:
                passed = (case, mode) not in [('migration', 'exa'), ('upstream', 'conventional')]
                rows.append(dict(case=case, mode=mode, checks_pass=passed, seconds=3 if mode == 'exa' else 5,
                                 input=30, output=7, requests=3, searches=1))
                folder = self.root / f'{case}-{mode}'
                folder.mkdir()
                bench.save(folder / 'review.json', dict(requirements_met=True, failed_attempts=int(not passed),
                                                        supported=1, citations=1 if mode == 'exa' else 2,
                                                        search_usd=0.01 if mode == 'exa' else 0))

        def report(trials):
            bench.save(self.root / 'trials.json', trials)
            with contextlib.redirect_stdout(io.StringIO()):
                bench.report(self.root)
            return bench.load(self.root / 'report.json')

        partial = report(rows[:-1])
        self.assertFalse(partial['complete_matrix'])
        self.assertIsNone(partial['exa_minus_conventional'])
        with self.assertRaises(ValueError):
            report(rows[:-1] + [rows[0]])

        matched = report(rows[::-1])
        self.assertTrue(matched['complete_matrix'])
        comparison = matched['exa_minus_conventional']
        self.assertEqual(comparison['wins'], ['upstream'])
        self.assertEqual(comparison['losses'], ['migration'])
        self.assertEqual(comparison['success_rate_delta'], 0)
        self.assertEqual(comparison['citation_support_accuracy_delta'], 0.5)
        self.assertEqual(comparison['mean_agent_seconds_delta'], -2)
        self.assertAlmostEqual(comparison['mean_search_usd_delta'], 0.01)

        path = self.root / 'upstream-exa/review.json'
        bench.save(path, dict(bench.load(path), requirements_met=None, search_usd=None))
        pending = report(rows)['exa_minus_conventional']
        for key in ('wins', 'losses', 'success_rate_delta', 'mean_search_usd_delta'):
            self.assertIsNone(pending[key], key)
