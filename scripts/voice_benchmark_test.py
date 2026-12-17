import hashlib
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import voice_benchmark as bench


class VoiceBenchmark(unittest.TestCase):
    def test_corpus(self):
        cases = list(bench.cases(200))
        self.assertEqual(len(cases), 1150)
        self.assertEqual(len({(group, i) for group, i, _ in cases}), 1150)
        self.assertEqual(sum(not text for _, _, text in cases), 175)

    def test_mix(self):
        def speech(text, speed):
            return [1., -.5] * 1600

        def render(group, text='open the report'):
            return bench.render(group, 0, text, speech)

        normal, end = render('normal')
        self.assertEqual(end, 500)
        self.assertLess(max(render('quiet')[0]), max(normal) // 10)
        self.assertEqual(render('hesitation')[1], 1100)
        noise = render('noise', '')
        self.assertEqual(noise, render('noise', ''))
        for samples, end in [noise, render('echo', '')]:
            self.assertIsNone(end)
            self.assertGreater(max(samples), 0)

    def test_endpoint_rates_and_word_edits(self):
        speech = dict(text='Open report', speech_end_ms=500, sha256='a')
        result = bench.metrics([
            (speech, dict(texts=['open report!', 'OPEN REPORT'], end_ms=[499, 510], sha256='a')),
            (speech, dict(texts=[], end_ms=[], sha256='a')),
            (dict(text='', sha256='b'), dict(texts=['noise'], sha256='b')),
        ])
        self.assertEqual(result['wer'], 1.)
        for metric in ['missed', 'duplicate', 'premature']:
            self.assertEqual(result[metric], .5)
        self.assertEqual(result['false'], 1.)

    def test_reject_incomplete_and_mismatched_results(self):
        corpus = {'one': dict(id='one', group='normal', text='yes', sha256='a', speech_end_ms=1)}
        for observations in [{}, {'one': dict(sha256='b', texts=[])},
                             {'one': dict(sha256='a', texts=['yes'], end_ms=[])}]:
            with self.assertRaises(ValueError):
                bench.report(corpus, observations)

    def test_non_speech_marker_and_unobserved_endpoints(self):
        corpus = {'one': dict(group='short', text='yes', sha256=hashlib.sha256(b'clip').hexdigest())}
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            (path / 'one.wav').write_bytes(b'clip')
            output = path / 'results.jsonl'
            with patch.object(subprocess, 'run', return_value=subprocess.CompletedProcess([], 0, '[BLANK_AUDIO]')):
                bench.recognize(path, corpus, 'model', output)
            result = bench.report(corpus, bench.read_rows(output))['all']
            self.assertEqual(result['missed'], 1.)
            self.assertIsNone(result['premature'])
            self.assertIsNone(result['duplicate'])


if __name__ == '__main__':
    unittest.main()
