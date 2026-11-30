"""Offline regressions for Role Lab; subprocess replies are synthetic, not live results."""

from contextlib import ExitStack, redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import role_lab
from role_lab_cases import CASES


LOCAL = "http://127.0.0.1:1234/v1"
HOSTED = "https://hosted.example.test/v1"
HOSTED_FLAGS = ("--hosted-endpoint", HOSTED, "--hosted-provider", "openai",
                "--hosted-model", "fixed-main", "--hosted-key-env", "ROLE_LAB_KEY")
KEY = "synthetic-hosted-credential"
WRONG = {"answer": "synthetic-false-lead", "evidence": ["invented.py:42"]}
ABSTAIN = {"answer": None, "evidence": []}


def option(argv, name):
    return argv[argv.index(name) + 1]


def result(reply, **fields):
    return subprocess.CompletedProcess([], 0, json.dumps({
        "type": "result", "ok": True, "structured": reply, **fields,
    }).encode(), b"synthetic-raw-stderr")


class RoleLabRunnerTests(unittest.TestCase):
    def setUp(self):
        stack = ExitStack()
        self.addCleanup(stack.close)
        self.root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        self.out = self.root / "report.json"
        self.real_home = self.root / "existing-home"
        self.real_home.mkdir()
        (self.real_home / "private-state").touch()
        stack.enter_context(patch.dict(os.environ, {
            "HOME": str(self.real_home), "DIAL_HOME": str(self.real_home),
            "ROLE_LAB_KEY": KEY, "OPENAI_API_KEY": "other-synthetic-key",
            "HTTPS_PROXY": "http://proxy.example.test",
        }, clear=True))
        self.which = stack.enter_context(patch("role_lab.shutil.which", return_value=str(self.root / "dial")))
        self.process = stack.enter_context(patch(
            "role_lab.subprocess.run", side_effect=AssertionError("unexpected model call"),
        ))

    def cli(self, *flags):
        return role_lab.main([
            "run", "--dial", "dial", "--local-endpoint", LOCAL, "--scout-model", "local-scout",
            "--tester-model", "local-tester", "--out", str(self.out), *flags,
        ])

    def test_hosted_modes_require_explicit_opt_in(self):
        for flags in (("--mode", "shadow", *HOSTED_FLAGS),
                      ("--mode", "assisted", *HOSTED_FLAGS),
                      ("--mode", "local", "--allow-hosted", *HOSTED_FLAGS)):
            with self.subTest(mode=flags[1]), redirect_stderr(io.StringIO()) as stderr:
                with self.assertRaises(SystemExit) as error:
                    self.cli(*flags)
                self.assertEqual(error.exception.code, 2)
                self.assertIn("hosted", stderr.getvalue())
                self.assertFalse(self.out.exists())
        self.which.assert_not_called()
        self.process.assert_not_called()

    def test_shadow_uses_isolated_processes_and_never_shares_the_helper_reply(self):
        cases = {c.prompt: c for c in CASES}
        homes = set()
        calls = []

        def fake_dial(argv, *, cwd, env, **kwargs):
            home = Path(env["HOME"])
            self.assertNotIn(home, homes)
            homes.add(home)
            self.assertNotEqual(home, self.real_home)
            self.assertFalse((home / "previous-call").exists())
            (home / "previous-call").touch()
            self.assertFalse((home / "private-state").exists())
            for name in ("USERPROFILE", "DIAL_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME",
                         "XDG_DATA_HOME", "XDG_STATE_HOME"):
                self.assertTrue(Path(env[name]).is_relative_to(home), name)
            self.assertEqual(list(cwd.iterdir()), [])
            self.assertNotIn("OPENAI_API_KEY", env)
            self.assertNotIn("HTTPS_PROXY", env)
            self.assertIn("--no-tools", argv)
            self.assertIn("--no-session", argv)
            self.assertEqual(len(argv[argv.index("--") + 1:]), 1)
            self.assertIn(argv[-1], cases, "shadow must send the original benchmark prompt")
            case = cases[argv[-1]]
            model = option(argv, "-m")
            calls.append((case.id, model))
            if model == "fixed-main":
                self.assertEqual(option(argv, "--provider"), "openai")
                self.assertEqual(option(argv, "--endpoint"), HOSTED)
                self.assertEqual(option(argv, "--api-key-env"), "ROLE_LAB_KEY")
                self.assertEqual(env["ROLE_LAB_KEY"], KEY)
                return result(case.expected, output="synthetic-raw-output")
            self.assertEqual(model, {"small": "local-scout", "tester": "local-tester"}[case.role])
            self.assertEqual(option(argv, "--endpoint"), LOCAL)
            self.assertNotIn("--provider", argv)
            self.assertNotIn("--api-key-env", argv)
            self.assertNotIn("ROLE_LAB_KEY", env)
            return result(WRONG)

        self.process.side_effect = fake_dial
        with redirect_stdout(io.StringIO()) as stdout:
            self.assertEqual(self.cli("--allow-hosted", *HOSTED_FLAGS), 0)
        expected_calls = [(c.id, model) for c in CASES for model in
                          ("fixed-main", "local-scout" if c.role == "small" else "local-tester")]
        self.assertCountEqual(calls, expected_calls)
        self.assertTrue(all(not home.exists() for home in homes))

        raw = self.out.read_text(encoding="utf-8")
        report = json.loads(raw)
        self.assertEqual(report["mode"], "shadow")
        self.assertEqual(report["routes"]["main"], {
            "model": "fixed-main", "provider": "openai", "endpoint": HOSTED,
        })
        self.assertEqual(json.loads(stdout.getvalue()), report["summary"])
        self.assertCountEqual([(r["case"], r["trial"], r["arm"]) for r in report["records"]],
                              [(c.id, 1, arm) for c in CASES for arm in ("baseline", "helper")])
        for row in report["records"]:
            self.assertEqual(row["correct"], row["arm"] == "baseline")
            self.assertEqual(row["false_lead"], row["arm"] == "helper")
            self.assertIsNone(row["input_tokens"])
        for private in (KEY, "ROLE_LAB_KEY", WRONG["answer"], "synthetic-raw-output", "synthetic-raw-stderr"):
            self.assertNotIn(private, raw)

        self.process.reset_mock()
        with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as error:
            self.cli("--allow-hosted", *HOSTED_FLAGS)
        self.assertEqual(error.exception.code, 2)
        self.process.assert_not_called()
        self.assertEqual(self.out.read_text(encoding="utf-8"), raw)

    def test_assisted_shares_a_well_formed_wrong_reply_but_not_invalid_or_abstaining_replies(self):
        selected = CASES[:3]
        examples = dict(zip((case.prompt for case in selected), (
            (WRONG, True, None), ({"answer": "malformed"}, False, "invalid_reply"),
            (ABSTAIN, False, None),
        )))
        hosted_calls = {case.id: [] for case in selected}

        def fake_dial(argv, **kwargs):
            prompt = argv[-1]
            case = next(c for c in selected if prompt.startswith(c.prompt))
            if option(argv, "-m") != "fixed-main":
                self.assertEqual(prompt, case.prompt)
                return result(examples[prompt][0])
            hosted_calls[case.id].append(prompt[len(case.prompt):])
            self.assertEqual(option(argv, "--endpoint"), HOSTED)
            self.assertEqual(option(argv, "--provider"), "openai")
            return result(case.expected)

        self.process.side_effect = fake_dial
        with patch.object(role_lab, "CASES", selected), redirect_stdout(io.StringIO()):
            self.assertEqual(self.cli("--mode", "assisted", "--allow-hosted", *HOSTED_FLAGS), 1)
        rows = {(r["case"], r["arm"]): r for r in json.loads(self.out.read_text())["records"]}
        for case in selected:
            reply, shared, error = examples[case.prompt]
            with self.subTest(case=case.id):
                baseline_suffix, assisted_suffix = hosted_calls[case.id]
                self.assertEqual(baseline_suffix, "")
                if shared:
                    self.assertIn("Untrusted", assisted_suffix)
                    self.assertEqual(json.loads(assisted_suffix[assisted_suffix.index("{"):]), reply)
                else:
                    self.assertEqual(assisted_suffix, "")
                assisted = rows[case.id, "assisted"]
                helper = rows[case.id, "helper"]
                self.assertEqual(assisted["brief_shared"], shared)
                self.assertEqual(assisted["brief_bytes"], len(assisted_suffix.encode()))
                self.assertEqual(helper["error"], error)
                self.assertEqual(helper["abstained"], reply == ABSTAIN)
                self.assertEqual(helper["false_lead"], shared)


class RoleLabMeasurementTests(unittest.TestCase):
    def test_local_endpoint_requires_a_literal_credential_free_loopback_url(self):
        for url in (LOCAL, "https://[::1]:4321/v1"):
            with self.subTest(url=url):
                self.assertEqual(role_lab.endpoint(url, local=True), url)
        for url in ("http://localhost:1234/v1", "http://192.0.2.10/v1", "http://[::2]/v1",
                    "file://127.0.0.1/v1", "http://user:password@127.0.0.1/v1",
                    "http://127.0.0.1:65536/v1", "http://127.0.0.1/v1?token=private"):
            with self.subTest(url=url), self.assertRaisesRegex(ValueError, "literal loopback"):
                role_lab.endpoint(url, local=True)

    def test_usage_distinguishes_absent_partial_and_reported_zero(self):
        complete = {"requests": 2, "reported_responses": 2, "unreported_attempts": 0,
                    "input": 42, "output": 0}
        for name, counts, expected in (
            ("missing", None, (None, None, None)),
            ("no requests", dict(complete, requests=0, reported_responses=0, input=0), (0, None, None)),
            ("partial", dict(complete, reported_responses=1), (2, None, None)),
            ("unreported attempt", dict(complete, unreported_attempts=1), (2, None, None)),
            ("reported", complete, (2, 42, 0)),
        ):
            with self.subTest(name=name):
                response = {} if counts is None else {"usage": {"total": {"all": counts}}}
                self.assertEqual(role_lab.usage_from(response), dict(zip(
                    ("requests", "input_tokens", "output_tokens"), expected,
                )))

    def test_summary_pairs_same_role_case_and_trial_even_when_rows_are_interleaved(self):
        def row(role, case, trial, arm, correct, *, error=None, shared=True):
            return {"role": role, "case": case, "trial": trial, "arm": arm, "correct": correct,
                    "false_lead": False, "abstained": False, "error": error, "brief_shared": shared}

        baseline = [
            row("small", "first", 1, "baseline", False),
            row("small", "first", 2, "baseline", True),
            row("small", "second", 1, "baseline", True),
            row("tester", "review", 1, "baseline", True),
        ]
        assisted = [
            row("small", "second", 1, "assisted", True, shared=False),
            row("tester", "review", 1, "assisted", False, error="timeout"),
            row("small", "first", 2, "assisted", False),
            row("small", "first", 1, "assisted", True),
        ]
        summary = role_lab.summarize(assisted[:2] + baseline + assisted[2:])
        self.assertEqual(summary["small"]["paired"], {
            "wins": 1, "losses": 1, "ties": 1, "errored_pairs": 0, "without_brief": 1,
        })
        self.assertEqual(summary["tester"]["paired"], {
            "wins": 0, "losses": 0, "ties": 0, "errored_pairs": 1, "without_brief": 0,
        })


if __name__ == "__main__":
    unittest.main()
