"""Offline pilot checks: synthetic CLI results only."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tomllib
import unittest
from unittest.mock import patch

with patch.object(sys, 'path', [str(Path(__file__).resolve().parent), *sys.path]):
    import decision_advice_ab as ab


class DecisionAdviceTests(unittest.TestCase):
    def test_pairs_are_isolated_and_only_checked_matches_contribute_to_medians(self):
        args = argparse.Namespace(model='stub', dial=sys.executable, pairs=2, timeout=5,
                                  endpoint='http://127.0.0.1:1234/v1')
        target = ab.recall.make_target('lexical', Path(__file__).resolve().parents[2])
        correct = f'owner: {target.owner_path}:{target.owner_fn}\ntest: {target.check_path}:{target.check_fn}'
        commands, homes, arms = [], [], []

        def respond(cmd, *, env, cwd, **kwargs):
            state = Path(env['DIAL_HOME'])
            self.assertNotIn(state, homes)
            self.assertNotIn('OPENAI_API_KEY', env)
            self.assertTrue((cwd / target.owner_path).is_file())
            homes.append(state)
            commands.append(cmd)
            config = tomllib.loads((state / 'config.toml').read_text())
            arms.append(config['decision_advice'])
            if arms[-1]:
                self.assertEqual(config['model_roles']['decision']['provider'], 'omni')
            else:
                self.assertNotIn('model_roles', config)
            n = len(homes)
            usage = dict(requests=1, input=n, output=20, reported_responses=1, unreported_attempts=int(n == 3))
            result = dict(type='result', ok=True, text=correct if n != 3 else 'DONE',
                          usage={'total': {'all': usage}}, tool_calls=[{'is_error': False}])
            return subprocess.CompletedProcess(cmd, 0, json.dumps(result).encode())

        with patch.dict('os.environ', OPENAI_API_KEY='synthetic'), patch('subprocess.run', respond):
            report = ab.run(args)
        self.assertEqual(arms, [False, True, True, False])
        self.assertTrue(all(cmd == commands[0] for cmd in commands))
        self.assertTrue(all(not path.exists() for path in homes))
        self.assertEqual(report['summary']['checked'], {'off': 2, 'on': 1})
        self.assertEqual(report['summary']['matched_successes'], 1)
        self.assertEqual(report['summary']['matched_median_on_minus_off']['input_tokens'], 1)
        self.assertIsNone(report['pairs'][1]['on_minus_off']['input_tokens'])

    def test_timeouts_are_errors_not_successes_or_zero_usage(self):
        args = argparse.Namespace(model='stub', dial=sys.executable, pairs=1, timeout=5,
                                  endpoint='http://127.0.0.1:1234/v1')
        with patch('subprocess.run', side_effect=subprocess.TimeoutExpired('dial', 5)):
            report = ab.run(args)
        self.assertEqual(report['summary']['errors'], {'off': 1, 'on': 1})
        self.assertEqual(report['summary']['matched_successes'], 0)
        self.assertIsNone(report['pairs'][0]['off']['requests'])
        self.assertIsNone(report['summary']['matched_median_on_minus_off']['wall_ms'])
