"""Offline contracts for bench.py: model choice, LM Studio loading, private copy and results; no model."""
import contextlib
import csv
import io
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import bench
import bench_suite
from bench_targets import TargetError
from test_bench_suite import case, machine_report


def entry(provider, model, url="http://127.0.0.1:1234/v1", kind="chat", available=True, source=""):
    return {"available": available, "source": source, "metadata": {"kind": kind},
            "selection": {"provider": provider, "model": model, "base_url": url}}


CLOUD = "https://openrouter.ai/api/v1"
CATALOG = {"models": [
    entry("openrouter", "qwen/qwen4-35b-a3b", CLOUD, "unknown"),
    entry("openrouter", "vendor/only-cloud", CLOUD, "unknown"),
    entry("lm-studio", "qwen/qwen4-35b-a3b", source="LM Studio · loads on first use"),
    entry("lm-studio", "qwen/qwen4-35b-a3b", kind="unknown", available=False),
    entry("lm-studio", "gemma", source="LM Studio · loaded"),
    entry("lm-studio", "embed", kind="unknown"),
    entry("lm-studio", "embed", kind="embedding"),
    entry("apple", "on-device", None),
    entry("mlx", "/no/such/model", None),
    entry("gemini", "signed-out", CLOUD, available=False)]}
MODELS = bench.chat_models(CATALOG)


class ChoiceTests(unittest.TestCase):
    def test_lists_each_runnable_chat_model_once_with_loaded_local_models_first(self):
        self.assertEqual([(m["provider"], m["model"], m["local"]) for m in MODELS],
                         [("lm-studio", "gemma", True), ("lm-studio", "qwen/qwen4-35b-a3b", True),
                          ("openrouter", "qwen/qwen4-35b-a3b", False), ("openrouter", "vendor/only-cloud", False)])

    def test_a_name_never_guesses_and_never_reaches_a_cloud_model_by_fragment(self):
        for text, expected in [("gem", "lm-studio"), ("openrouter/qwen/qwen4-35b-a3b", "openrouter"),
                               ("lm-studio/qwen/qwen4-35b-a3b", "lm-studio"), ("vendor/only-cloud", "openrouter"),
                               ("only-cloud", None), ("qwen/qwen4-35b-a3b", None), ("nothing", None)]:
            with self.subTest(text):
                found = bench.named_model(MODELS, text)
                self.assertEqual(found and found["provider"], expected)

    def test_picker_starts_local_searches_everything_and_can_quit(self):
        def run(*answers):
            replies, shown = iter(answers), []
            return bench.pick(MODELS, ask=lambda _: next(replies), say=shown.append), shown
        chosen, shown = run("9", "only-cloud", "1")
        self.assertEqual(chosen["model"], "vendor/only-cloud")
        self.assertNotIn("openrouter", shown[0] + shown[1])
        self.assertIn("Choose 1-2.", shown)
        self.assertEqual(run("2")[0]["model"], "qwen/qwen4-35b-a3b")
        self.assertIsNone(run("q")[0])


class LmStudioTests(unittest.TestCase):
    def setUp(self):
        self.calls, self.state = [], "not-loaded"
        self.item = next(m for m in MODELS if m["model"] == "qwen/qwen4-35b-a3b" and m["local"])

    def fetch(self, _):
        def model(name, state):
            return {"id": name, "type": "llm", "state": state, "max_context_length": 1048576,
                    "loaded_context_length": 32768}
        return {"data": [model("gemma", "loaded"), model(self.item["model"], self.state)]}

    def lms(self, *arguments):
        self.calls.append(arguments)
        self.state = "loaded"

    def resolve(self, dry_run=False):
        with patch.dict(os.environ), contextlib.redirect_stderr(io.StringIO()):
            os.environ.pop("LM_STUDIO_BASE_URL", None)
            return bench.lm_studio_target(self.item, dry_run, self.fetch, self.lms)

    def test_loads_an_unloaded_model_and_reports_other_loaded_ones(self):
        target, notes, loaded_here = self.resolve()
        self.assertTrue(loaded_here)
        self.assertEqual(self.calls, [("load", "qwen/qwen4-35b-a3b", "--identifier", "qwen/qwen4-35b-a3b",
                                       "--context-length", "32768", "--yes")])
        self.assertEqual((target["model"], target["server"]), ("qwen/qwen4-35b-a3b", "http://127.0.0.1:1234"))
        self.assertIn("gemma", notes[0])

    def test_leaves_a_loaded_model_alone_and_a_dry_run_loads_nothing(self):
        self.assertFalse(self.resolve(dry_run=True)[2])
        self.state = "loaded"
        self.assertFalse(self.resolve()[2])
        self.assertEqual(self.calls, [])


class RunTests(unittest.TestCase):
    def run_bench(self, root, *arguments, attempts=None, exit_code=0):
        report = root / "fixture.json"
        attempts = attempts or [case("0:a", True), case("1:a", False, tokens_known=False)]
        attempts[0]["metrics"]["stall"] = {"model_ms": 7, "loop_hits": {"other": 0}, "events": [1, 2]}
        report.write_text(json.dumps(machine_report(attempts, "vendor/only-cloud")))
        catalog = root / "catalog.json"
        catalog.write_text(json.dumps(CATALOG))
        dial = root / "dial"
        dial.write_text("#!/bin/sh\ncase \"$1\" in --version) echo 'dial 9.9.9 (0123456789ab; dirty=false)'; exit;;\n"
                        f"models) cat '{catalog}'; exit;; esac\necho \"$0\" > '{root}/ran-from'\n"
                        f"rm -f '{root}/dial'\n"  # an install replacing PATH's dial mid-run
                        f"while [ $# -gt 0 ]; do if [ \"$1\" = --report ]; then cp '{report}' \"$2\"; fi; shift; done\nexit {exit_code}\n")
        dial.chmod(0o755)
        environ = {k: v for k, v in os.environ.items()
                   if k not in ("HARBOR", "SUITES", "REPS", "BASELINE", "MODEL", "DIAL_BIN", "BENCH_PROFILE")}
        with patch.dict(os.environ, dict(environ, PATH=f"{root}{os.pathsep}{os.environ['PATH']}"), clear=True), \
                patch("sys.stdin", io.StringIO()), contextlib.redirect_stdout(io.StringIO()), \
                contextlib.redirect_stderr(io.StringIO()) as errors:
            return bench.main([*arguments, "--out-root", str(root / "results")]), errors.getvalue()

    def test_measures_a_private_copy_of_path_dial_and_saves_every_metric(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            code, errors = self.run_bench(root, "vendor/only-cloud", "--reps", "2")
            [out] = (root / "results").iterdir()
            summary = json.loads((out / "summary.json").read_text())
            with open(out / "metrics.csv", newline="") as handle:
                rows = list(csv.DictReader(handle))
            ran_from = (root / "ran-from").read_text().strip()
            profile = bench_suite.profile_fields((out / "profiles.toml").read_text())
            self.assertEqual(code, 0, errors)
            self.assertTrue(out.name.endswith("-openrouter-vendor-only-cloud"), out.name)
            self.assertEqual(summary["binary"]["path"], str(root / "dial"))
            self.assertNotEqual(ran_from, str(root / "dial"))
            self.assertFalse(Path(ran_from).exists())
            self.assertIn("minimum_correctness = 0.0\n", (out / "profiles.toml").read_text())
            self.assertEqual(profile, {"allow_remote": True, "repetitions": 2, "models": ["vendor/only-cloud"]})
            self.assertEqual([(r["suite"], r["case"], r["repetition"], r["passed"]) for r in rows],
                             [("local", "a", "1", "true"), ("local", "a", "2", "false"),
                              ("efficiency", "a", "1", "true"), ("efficiency", "a", "2", "false")])
            self.assertEqual((rows[0]["stall.model_ms"], rows[0]["stall.loop_hits.other"], rows[0]["stall.events.count"]),
                             ("7", "0", "2"))
            self.assertEqual((rows[0]["prompt_tokens"], rows[1]["prompt_tokens"], rows[1]["stall.model_ms"]), ("100", "", ""))
            self.assertIn("| local | local-loaded | 1.0 s | unknown |", (out / "summary.md").read_text())

    def test_a_zero_score_is_a_measurement_but_an_error_still_fails(self):
        for exit_code, status, expected in [(1, "completed", 0), (2, "failed", 1)]:
            with self.subTest(exit_code), tempfile.TemporaryDirectory() as directory:
                code, errors = self.run_bench(Path(directory), "vendor/only-cloud", "--suites", "local",
                                              attempts=[case("0:a", False)], exit_code=exit_code)
                [out] = (Path(directory) / "results").iterdir()
                suite = json.loads((out / "summary.json").read_text())["suites"][0]
                self.assertEqual((code, suite["status"], suite["exit_code"]), (expected, status, exit_code), errors)
                self.assertTrue((out / "metrics.csv").is_file())

    def test_an_unclear_model_without_a_terminal_lists_matches_and_writes_nothing(self):
        with tempfile.TemporaryDirectory() as directory:
            code, errors = self.run_bench(Path(directory), "qwen4")
            self.assertEqual(code, 2)
            self.assertIn("openrouter/qwen/qwen4-35b-a3b", errors)
            self.assertFalse((Path(directory) / "results").exists())


if __name__ == "__main__":
    unittest.main()
