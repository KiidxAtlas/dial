#!/usr/bin/env python3
"""Offline contract for the voice latency report."""

import subprocess
import sys
import unittest
from pathlib import Path


def report(lines, *args):
    return subprocess.run(
        [sys.executable, str(Path(__file__).with_name("voice-budget.py")), *args],
        input=lines, text=True, capture_output=True, check=False,
    )


class VoiceBudget(unittest.TestCase):
    def test_nearest_rank_and_inclusive_limit(self):
        samples = "".join(f"voice synthesis_ms={ms}\n" for ms in range(20, 0, -1))
        for limit, code in [(19, 0), (18, 1)]:
            with self.subTest(limit=limit):
                result = report(samples, "--budget", f"synthesis_ms={limit}")
                self.assertEqual(result.returncode, code)
                self.assertIn("synthesis_ms n=20 p50=10 p95=19 max=20", result.stdout)

    def test_retry_and_durations_stay_separate_without_echoing_logs(self):
        result = report(
            "secret\nvoice opened_at_ms=40 retry=0\nvoice opened_at_ms=900 retry=2\n"
            "voice utterance=1 hearing_at_ms=400\nvoice utterance=1 final_at_ms=640 "
            "hearing_to_final_ms=240 secret_ms=123\nvoice synthesis_ms=secret\n",
            "--budget", "opened_at_ms=50", "--budget", "hearing_to_final_ms=240",
        )
        self.assertEqual(result.returncode, 0)
        self.assertIn("retry_opened_at_ms n=1 p50=900", result.stdout)
        self.assertNotIn("secret", result.stdout + result.stderr)
        self.assertNotIn("hearing_at_ms", result.stdout)

    def test_missing_or_invalid_budget_never_passes(self):
        for lines, args, code in [
            ("voice utterance=1 hearing_at_ms=1\n", [], 1),
            ("voice synthesis_ms=0\n", ["--budget", "interrupt_to_player_return_ms=70"], 1),
            ("voice synthesis_ms=0\n", ["--budget", "unknown_ms=10"], 2),
        ]:
            with self.subTest(args=args):
                self.assertEqual(report(lines, *args).returncode, code)


if __name__ == "__main__":
    unittest.main()
