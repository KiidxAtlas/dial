"""Offline contracts for bench_suite.py: summary merge, unknowns, baseline and dry-run; no model."""
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

if __package__:
    from . import bench_suite
else:
    import bench_suite


def case(case_id, passed, tokens_known=True, elapsed=1000, tool_calls=2, tool_errors=0):
    return {"id": case_id, "passed": passed, "checks_total": 1, "checks_passed": int(passed),
            "evidence": {"categories": ["debugging"], "outcome_checks": 1,
                         "failed_check_indices": [] if passed else [0], "unavailable_check_indices": [],
                         "contract_sha256": "a" * 64},
            "metrics": {"elapsed_ms": elapsed, "prompt_tokens": 100, "output_tokens": 10,
                        "tool_calls": tool_calls, "tool_errors": tool_errors, "requests": 3,
                        "agent_succeeded": True, "last_turn_completed": passed,
                        "token_usage_observed": tokens_known, "token_usage_incomplete": False}}


def machine_report(cases, model="tiny-model"):
    return {"machine_benchmark": {"suite": "local-tasks-v2", "configurations": [{
        "configuration": {"name": "local-loaded", "model": model, "provider": "lm-studio"},
        "wall_time_ms": 5000,
        "report": {"suite": "local-tasks-v2", "cases": cases,
                   "execution_build": {"revision": "abc123def456", "version": "0.4.4"}}}]}}


class SummaryMergeTests(unittest.TestCase):
    def test_harbor_requires_working_embedded_python_before_trials(self):
        good = {"checks": ["bundled-python"], "python_version": "3.14.2", "schema_version": 1}
        for status, payload, expected in (
            (0, json.dumps(good), "3.14.2"),
            (1, json.dumps(good), None),
            (0, "not JSON", None),
            (0, json.dumps(dict(good, checks=[])), None),
            (0, json.dumps(dict(good, python_version=None)), None),
        ):
            with self.subTest(payload=payload, status=status), patch.object(bench_suite.subprocess, "run") as run:
                run.return_value.returncode = status
                run.return_value.stdout = payload
                self.assertEqual(bench_suite.bundled_python_version("dial"), expected)
                self.assertEqual(run.call_args.args[0][-2:], ["__installed-smoke", "--require-bundled-python"])

    def test_report_summary_keeps_unknown_tokens_unknown(self):
        [config] = bench_suite.summarize_report(machine_report([case("a", True), case("b", False, tokens_known=False)]))
        metrics = config["metrics"]
        self.assertEqual((metrics["checked_successes"], metrics["outcome_checked_cases"]), (1, 2))
        self.assertEqual(metrics["correctness"], 0.5)
        self.assertEqual((metrics["completed_cases"], metrics["completion"]), (1, 0.5))
        self.assertIsNone(metrics["tokens"])
        self.assertEqual(metrics["tokens_known_cases"], 1)
        self.assertEqual((metrics["tool_calls"], metrics["tool_errors"], metrics["elapsed_ms_total"]), (4, 0, 2000))
        self.assertEqual(config["model"], "tiny-model")

    def test_harbor_job_counts_errored_trials_as_unscored(self):
        with tempfile.TemporaryDirectory() as directory:
            job = Path(directory)
            for name, reward, exception in (("regex-log__a", 1, None), ("db-wal__b", None, "AgentSetupError")):
                (job / name).mkdir()
                (job / name / "result.json").write_text(json.dumps({
                    "task_name": name.split("__")[0],
                    "verifier_result": {"rewards": {"reward": reward}} if reward is not None else None,
                    "exception_info": {"exception_type": exception} if exception else None,
                    "agent_result": {"n_input_tokens": 50, "n_output_tokens": 5,
                                     "metadata": {"elapsed_sec": 2.0, "exit_code": 0, "usage_complete": True,
                                                  "requests": 2, "tool_calls": 1, "tool_errors": 0}}}))
            [config] = bench_suite.summarize_harbor_job(job)
        metrics = config["metrics"]
        self.assertEqual((metrics["checked_successes"], metrics["outcome_checked_cases"], metrics["cases"]), (1, 1, 2))
        self.assertEqual(metrics["exceptions"], 1)
        self.assertEqual((metrics["tokens"], metrics["elapsed_ms_total"]), (110, 4000))

    def test_merge_records_skips_regressions_and_renders_unknowns(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "local").mkdir()
            (root / "local" / "report.json").write_text(json.dumps(machine_report([case("a", True)])))
            baseline_summary = bench_suite.merge_summary({}, [{"name": "local", "status": "completed",
                                                              "report": "local/report.json"}])
            (root / "summary.json").write_text(json.dumps(baseline_summary))
            baseline = bench_suite.load_baseline(str(root))
            candidate = machine_report([case("a", False)])
            configurations = bench_suite.summarize_report(candidate)
            comparison = bench_suite.compare_suite(baseline, "local", candidate, configurations)
        self.assertEqual(comparison["status"], "compared")
        self.assertEqual(comparison["configurations"][0]["regressed_cases"], ["a"])
        suites = [
            {"name": "local", "status": "completed", "configurations": configurations, "baseline_comparison": comparison},
            {"name": "harbor", "status": "skipped", "reason": "docker is not on PATH", "configurations": None},
        ]
        context = {"created_at": "2026-12-05T00:00:00", "binary": {"path": "/bin/dial", "sha256": None, "version": "0.4.4",
                                                                  "revision": None, "dirty": None},
                   "profile": "profiles.toml", "allow_remote": False, "reps": 1, "baseline": str(root)}
        summary = bench_suite.merge_summary(context, suites)
        self.assertEqual(summary["model"]["ids"], ["tiny-model"])
        self.assertEqual(summary["outcome"]["failed_or_skipped"], ["harbor"])
        self.assertEqual(summary["outcome"]["baseline_regressions"], ["local"])
        self.assertFalse(summary["outcome"]["ok"])
        markdown = bench_suite.render_markdown(summary)
        self.assertIn("docker is not on PATH", markdown)
        self.assertIn("REGRESSION (a)", markdown)
        self.assertIn("sha256 `unknown`", markdown)
        self.assertIn("| local | completed | local-loaded | 0/1 (0%) | 0/1 (0%) | 1.0 s | 110 |", markdown)

    def test_the_last_line_totals_every_suite_once(self):
        def suite(name, cases, status="completed"):
            return {"name": name, "status": status,
                    "configurations": [{"name": "local", "metrics": bench_suite.summarize_cases({"cases": cases})}]}

        def last_line(suites, **context):
            return bench_suite.render_markdown(bench_suite.merge_summary(context, suites)).splitlines()[-1]

        first = suite("local", [case("0:a", True, elapsed=61_000), case("1:a", False, elapsed=59_600)])
        each = first["configurations"][0]["metrics"]
        second = suite("efficiency", [case("0:b", True, elapsed=500)])
        extra = second["configurations"][0]["metrics"]
        tokens, requests = each["tokens"] + extra["tokens"], each["requests"] + extra["requests"]
        expected = f"Total: 2 passed, 1 failed · 2m 1s · {tokens:,} tokens · {requests:,} requests"
        self.assertEqual(last_line([first, second]), expected)
        self.assertEqual(last_line([first, second, dict(first, name="headline", status="reused")]), expected)
        self.assertEqual(last_line([first, second, {"name": "harbor", "status": "skipped", "configurations": None}]),
                         expected + " · not measured: harbor")

        partial = suite("local", [case("0:a", True), case("1:a", True, tokens_known=False)])
        known = partial["configurations"][0]["metrics"]["tokens_known_total"]
        self.assertGreater(known, 0)
        self.assertIn(f"· at least {known:,} tokens (1 of 2 cases incomplete) ·", last_line([partial]))
        self.assertIn("· unknown tokens ·", last_line([suite("local", [case("0:a", True, tokens_known=False)])]))
        self.assertEqual(last_line([], dry_run=True), "Total: nothing measured (dry run)")

    def test_profile_rendering_substitutes_model_and_repetitions(self):
        text = Path(bench_suite.ROOT / bench_suite.DEFAULT_PROFILE).read_text()
        fields = bench_suite.profile_fields(bench_suite.render_profile(text, "my/model", 2))
        self.assertEqual(fields, {"allow_remote": False, "repetitions": 2, "models": ["my/model"]})

    def test_dry_run_writes_plan_without_running(self):
        with tempfile.TemporaryDirectory() as directory:
            environment = {key: os.environ.pop(key) for key in ("HARBOR", "SUITES", "REPS", "BASELINE") if key in os.environ}
            try:
                code = bench_suite.main(["--dry-run", "--dial", sys.executable, "--model", "tiny-model",
                                         "--out-root", directory, "--reps", "1"])
            finally:
                os.environ.update(environment)
            [out] = Path(directory).glob("suite-*")
            summary = json.loads((out / "summary.json").read_text())
            self.assertEqual(code, 0)
            self.assertTrue(summary["dry_run"])
            self.assertEqual([(s["name"], s["status"]) for s in summary["suites"]],
                             [("local", "planned"), ("efficiency", "planned"), ("headline", "planned"),
                              ("harbor", "not_requested")])
            self.assertIn("reused", summary["suites"][2]["reason"])
            self.assertEqual(summary["model"]["ids"], ["tiny-model"])
            self.assertIn('model = "tiny-model"', (out / "profiles.toml").read_text())
            self.assertFalse(list(out.glob("*/report.json")))
            self.assertTrue((out / "summary.md").is_file())

    def test_run_with_fake_binary_merges_raw_reports(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            report = root / "fixture-report.json"
            report.write_text(json.dumps(machine_report([case("a", True)])))
            fake = root / "dial"
            fake.write_text("#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'dial 9.9.9 (0123456789ab; dirty=false)'; exit 0; fi\n"
                            f"while [ $# -gt 0 ]; do if [ \"$1\" = --report ]; then cp '{report}' \"$2\"; fi; shift; done\n")
            fake.chmod(0o755)
            environment = {key: os.environ.pop(key) for key in ("HARBOR", "SUITES", "REPS", "BASELINE") if key in os.environ}
            try:
                code = bench_suite.main(["--dial", str(fake), "--model", "tiny-model", "--suites", "local,headline",
                                         "--out-root", str(root / "out"), "--baseline", str(report)])
            finally:
                os.environ.update(environment)
            [out] = (root / "out").glob("suite-*")
            summary = json.loads((out / "summary.json").read_text())
        self.assertEqual(code, 0)
        self.assertEqual(summary["binary"]["revision"], "0123456789ab")
        self.assertIs(summary["binary"]["dirty"], False)
        local, headline = summary["suites"][:2]
        self.assertEqual((local["status"], headline["status"]), ("completed", "reused"))
        self.assertEqual(local["report"], "local/report.json")
        self.assertIs(local["baseline_comparison"]["configurations"][0]["correctness_nonregressing"], True)
        self.assertTrue(summary["outcome"]["ok"])

    def test_harbor_paired_comparison_catches_task_swaps_and_efficiency_regressions(self):
        def make_harbor_config(trials):
            with tempfile.TemporaryDirectory() as directory:
                job = Path(directory)
                for name, reward, in_tok, out_tok, sec, reqs, calls, cost in trials:
                    (job / name).mkdir()
                    (job / name / "result.json").write_text(json.dumps({
                        "task_name": name.split("__")[0],
                        "verifier_result": {"rewards": {"reward": reward}},
                        "agent_result": {"n_input_tokens": in_tok, "n_output_tokens": out_tok, "cost_usd": cost,
                                         "metadata": {"elapsed_sec": sec, "exit_code": 0, "usage_complete": True,
                                                      "requests": reqs, "tool_calls": calls, "tool_errors": 0}}}))
                return bench_suite.summarize_harbor_job(job)

        base_cfg = make_harbor_config([
            ("task-a__1", 1, 1000, 100, 10.0, 5, 4, 0.10),
            ("task-b__1", 0, 1000, 100, 10.0, 5, 4, 0.10),
        ])
        baseline = {"kind": "suite", "path": "base/summary.json",
                    "summary": {"suites": [{"name": "harbor", "configurations": base_cfg}]}, "root": Path(".")}

        # Swap: task-a fails, task-b passes -> aggregate is still 1/2, MUST be caught as regression!
        swap_cfg = make_harbor_config([
            ("task-a__1", 0, 1000, 100, 10.0, 5, 4, 0.10),
            ("task-b__1", 1, 1000, 100, 10.0, 5, 4, 0.10),
        ])
        swap_comp = bench_suite.compare_harbor(baseline, swap_cfg)
        self.assertEqual(swap_comp["verdict"], "regression")
        self.assertFalse(swap_comp["correctness_nonregressing"])
        self.assertEqual(swap_comp["regressed_cases"], ["task-a"])
        self.assertEqual(swap_comp["gained_cases"], ["task-b"])

        # Same pass outcomes, +30% tokens & time -> efficiency regression
        bloat_cfg = make_harbor_config([
            ("task-a__1", 1, 1300, 130, 13.0, 6, 5, 0.13),
            ("task-b__1", 0, 1300, 130, 13.0, 6, 5, 0.13),
        ])
        bloat_comp = bench_suite.compare_harbor(baseline, bloat_cfg)
        self.assertTrue(bloat_comp["correctness_nonregressing"])
        self.assertEqual(bloat_comp["verdict"], "regression")
        violated = {v["metric"] for v in bloat_comp["budget_violations"]}
        self.assertIn("tokens", violated)
        self.assertIn("elapsed_ms", violated)

    def test_require_baseline_rejects_missing_or_inconclusive_comparisons(self):
        summary = bench_suite.merge_summary(
            {"require_baseline": True, "baseline": None},
            [{"name": "local", "status": "completed", "configurations": [], "baseline_comparison": None}],
        )
        self.assertTrue(summary["outcome"]["missing_baseline"])
        self.assertEqual(summary["outcome"]["inconclusive_suites"], ["local"])
        self.assertFalse(summary["outcome"]["ok"])
        md = bench_suite.render_markdown(summary)
        self.assertIn("missing required baseline", md)


if __name__ == "__main__":
    unittest.main()
