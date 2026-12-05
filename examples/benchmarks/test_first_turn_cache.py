import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import first_turn_cache as probe


def result(word, *, cache_read=0, requests=1, unreported=0, cache_reported=1):
    total = {"input": 5000, "output": 5, "cache_read": cache_read, "cache_write": 0,
             "requests": requests, "unreported_attempts": unreported,
             "cache_reported_responses": cache_reported}
    return subprocess.CompletedProcess([], 0, json.dumps({
        "type": "result", "text": word, "usage": {"total": {"all": total}},
    }), "")


class FirstTurnCacheTests(unittest.TestCase):
    def test_warm_control_and_cross_repo_observations_use_isolated_homes(self):
        seen = []

        def run(command, *, cwd, env, **_):
            self.assertEqual(command[-1], probe.PROMPT)
            self.assertNotIn("-c", command)
            self.assertTrue((cwd / ".git").is_dir())
            code = probe.FIXTURES[cwd.name]
            self.assertIn(f"code word is {code}.", (cwd / "AGENTS.md").read_text())
            seen.append((cwd.name, env["DIAL_HOME"]))
            return result(code, cache_read=2500 if len(seen) == 2 else 0)

        with tempfile.TemporaryDirectory() as tmp, patch.object(probe, "run_agent_process", side_effect=run):
            report = probe.measure("/stub/dial", "fixture", 1, Path(tmp))
        self.assertEqual(report["same_repo_control"], "warm")
        self.assertEqual([row["kind"] for row in report["observations"]],
                         ["seed", "same_repo", "cross_repo", "cross_repo", "cross_repo"])
        self.assertEqual([repo for repo, _ in seen], ["alpha", "alpha", "bravo", "charlie", "delta"])
        self.assertEqual(len({home for _, home in seen}), len(seen))
        self.assertEqual([row["cache_read"] for row in report["observations"]], [0, 2500, 0, 0, 0])

    def test_bad_reply_multiple_requests_and_unknown_usage_are_not_measurements(self):
        for process, status in [
            (result("wrong", cache_read=42), "incorrect_reply"),
            (result("copper", requests=2), "not_one_tool_free_request"),
            (result("copper", unreported=1), "missing_or_incomplete_usage"),
            (result("copper", cache_reported=0), "missing_or_incomplete_usage"),
            (subprocess.CompletedProcess([], 0, "", ""), "missing_result"),
        ]:
            with self.subTest(status=status):
                observed = probe.observation(process, "copper")
                self.assertEqual(observed["status"], status)
                self.assertIsNone(observed["cache_read"])

    def test_plan_never_starts_an_agent(self):
        with patch.object(probe, "measure") as measure, patch("builtins.print") as printed:
            self.assertEqual(probe.main(["--model", "fixture"]), 0)
        measure.assert_not_called()
        plan = json.loads(printed.call_args.args[0])
        self.assertEqual(plan["mode"], "plan")
        self.assertEqual(plan["sequence"], [["seed", "alpha"], ["same_repo", "alpha"],
                                          ["cross_repo", "bravo"], ["cross_repo", "charlie"],
                                          ["cross_repo", "delta"]])
