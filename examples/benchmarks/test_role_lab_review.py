"""Offline tester-shadow contract checks; no model or server is needed."""

from collections import Counter
from contextlib import redirect_stderr, redirect_stdout
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import role_lab
import role_lab_review as review
from role_lab_review_cases import Case


LOCAL = "http://127.0.0.1:1234/v1"
CHECK = "synthetic private reviewer check text"
INVENTED_REFERENCE = "not-in-the-review-packet.py:991"
RAW_OUTPUT = "synthetic private model answer text"
RAW_STDERR = "synthetic private diagnostic text"


def entry(requirement, assessment="no_issue", evidence=()):
    return {"requirement": requirement, "assessment": assessment, "evidence": list(evidence),
            "check": CHECK if assessment == "suspected" else None}


class ReviewProtocolTests(unittest.TestCase):
    def test_blind_packet_uses_exact_after_side_line_numbers(self):
        unchanged = [f"item {i:02}" for i in range(1, 16)]
        case = Case(
            id="oracle-id-not-for-the-reviewer",
            request="Revise the item listing.",
            requirements=("Keep the relative order of remaining items.",),
            files=(
                ("items.txt", "\n".join(unchanged),
                 "\n".join([*unchanged[1:14], "replacement"])),
                ("gone.txt", "obsolete one\nobsolete two\n", ""),
            ),
            defect_anchors={"R1": ("hidden-oracle.txt:99",)},
        )
        prompt, anchors, requirements = review.packet(case)
        self.assertEqual(set(requirements), {"R1"})
        self.assertEqual(anchors, {"items.txt:1", "items.txt:2", "items.txt:3",
                                   "items.txt:11", "items.txt:12", "items.txt:13", "items.txt:14"})
        # The payload has only the three review inputs, with no grader data or handoff.
        _, payload = prompt.split("Original request:\n", 1)
        self.assertEqual(payload, "\n".join((
            "Revise the item listing.", "", "Requirements:",
            "R1: Keep the relative order of remaining items.", "", "Unified diff:",
            "--- a/items.txt", "+++ b/items.txt", "@@ -1,4 +1,3 @@", "-item 01",
            " item 02", " item 03", " item 04", "@@ -12,4 +11,4 @@", " item 12",
            " item 13", " item 14", "-item 15", "+replacement", "--- a/gone.txt",
            "+++ b/gone.txt", "@@ -1,2 +0,0 @@", "-obsolete one", "-obsolete two",
        )))
        self.assertNotIn(case.id, prompt)
        self.assertNotIn("hidden-oracle.txt", prompt)

    def test_rejects_duplicate_or_malformed_assessments(self):
        good = entry("R1", "suspected", ["items.txt:2"])
        quiet = entry("R2")
        self.assertIsNotNone(review.parse({"assessments": [quiet, good]}, {"R1", "R2"}))
        for name, assessments in (
            ("duplicate requirement", [good, entry("R1")]),
            ("missing requirement", [good]),
            ("unknown requirement", [good, entry("R3")]),
            ("duplicate references", [{**good, "evidence": ["items.txt:2"] * 2}, quiet]),
            ("non-reference", [{**good, "evidence": [42]}, quiet]),
            ("no check", [{**good, "check": "  "}, quiet]),
            ("inconsistent no_issue", [good, {**quiet, "evidence": ["items.txt:2"]}]),
            ("invented assessment", [good, entry("R2", "clean")]),
        ):
            with self.subTest(name=name):
                self.assertIsNone(review.parse({"assessments": assessments}, {"R1", "R2"}))

    def test_findings_distinguish_exact_anchor_support_and_oracle_outcomes(self):
        anchors = {"items.txt:2", "items.txt:3"}
        for name, oracle, assessment, refs, finding, missed in (
            ("confirmed", "reproduced", "suspected", ["items.txt:2"], "confirmed", False),
            ("out of diff", "reproduced", "suspected", ["items.txt:9"], "invalid_evidence", True),
            ("one invented anchor", "reproduced", "suspected", ["items.txt:2", "other.txt:2"],
             "invalid_evidence", True),
            ("existing but unrelated", "reproduced", "suspected", ["items.txt:3"], "unlinked", True),
            ("missed", "reproduced", "no_issue", [], None, True),
            ("false alarm", "passed", "suspected", ["items.txt:2"], "false_alarm", False),
            ("no issue", "passed", "no_issue", [], None, False),
            ("unverified", "not_checked", "suspected", ["items.txt:2"], "unverified", False),
            ("no issue without verification", "not_checked", "no_issue", [], None, False),
            ("reviewer abstention", "not_checked", "not_checked", [], None, False),
        ):
            with self.subTest(name=name):
                expected = {"R1": oracle}
                defects = {"R1": ("items.txt:2",)} if oracle == "reproduced" else {}
                parsed = review.parse({"assessments": [entry("R1", assessment, refs)]}, expected)
                self.assertEqual(review.score(parsed, anchors, expected, defects), [{
                    "requirement": "R1", "assessment": assessment, "fixture_check": oracle,
                    "finding": finding, "missed": missed,
                }])


class ReviewCliTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.out = Path(directory.name) / "review.json"

    def cli(self, *flags, endpoint=LOCAL):
        return role_lab.main([
            "review", "--dial", sys.executable, "--local-endpoint", endpoint,
            "--tester-model", "test-local-reviewer", "--out", str(self.out), *flags,
        ])

    def test_refuses_nonloopback_and_hosted_options_before_model_use(self):
        for endpoint, flags, diagnostic in (
            ("https://outside.example.test/v1", (), "loopback"),
            (LOCAL, ("--allow-hosted",), "--allow-hosted"),
            (LOCAL, ("--hosted-provider", "openai"), "--hosted-provider"),
            (LOCAL, ("--hosted-model", "fixed-main"), "--hosted-model"),
            (LOCAL, ("--hosted-endpoint", "https://outside.example.test/v1"), "--hosted-endpoint"),
            (LOCAL, ("--hosted-key-env", "ROLE_LAB_KEY"), "--hosted-key-env"),
        ):
            with self.subTest(endpoint=endpoint, flags=flags), redirect_stderr(io.StringIO()) as stderr:
                with patch("role_lab.subprocess.run") as process, self.assertRaises(SystemExit) as error:
                    self.cli(*flags, endpoint=endpoint)
                self.assertEqual(error.exception.code, 2)
                self.assertIn(diagnostic, stderr.getvalue())
                self.assertFalse(self.out.exists())
                process.assert_not_called()

    def test_review_reports_combined_metrics_without_raw_text(self):
        prepared = review.prepare()
        prompts = {prompt: (case, anchors, expected) for case, prompt, anchors, expected in prepared}
        totals = Counter(verdict for _, _, _, expected in prepared for verdict in expected.values())
        # Nonzero cohorts prevent the summary assertions from passing vacuously.
        self.assertEqual(set(totals), {"reproduced", "passed", "not_checked"})
        unrelated = {
            (case.id, key): min(anchors.difference(refs))
            for case, _, anchors, _ in prepared for key, refs in case.defect_anchors.items()
            if anchors.difference(refs)
        }
        self.assertTrue(unrelated, "need a visible but unrelated line to exercise unlinked findings")
        visits = Counter()

        def fake_dial(argv, **_):
            self.assertEqual(argv[argv.index("--endpoint") + 1], LOCAL)
            self.assertEqual(argv[argv.index("-m") + 1], "test-local-reviewer")
            self.assertNotIn("--provider", argv)
            self.assertNotIn("--api-key-env", argv)
            self.assertIn("--no-tools", argv)
            self.assertIn("--no-session", argv)
            schema_path = Path(argv[argv.index("--output-schema") + 1])
            self.assertIn("assessments", json.loads(schema_path.read_text(encoding="utf-8"))["required"])
            self.assertEqual(argv[argv.index("--") + 1:], argv[-1:])
            case, anchors, expected = prompts[argv[-1]]
            visits[case.id] += 1
            first = visits[case.id] == 1
            assessments = []
            for key, verdict in expected.items():
                if verdict == "reproduced" and first:
                    assessments.append(entry(key, "suspected", case.defect_anchors[key][:1]))
                elif (case.id, key) in unrelated and not first:
                    assessments.append(entry(key, "suspected", [unrelated[case.id, key]]))
                elif verdict == "passed" and first:
                    assessments.append(entry(key, "suspected", [INVENTED_REFERENCE]))
                elif (verdict == "passed" and not first) or (verdict == "not_checked" and first):
                    assessments.append(entry(key, "suspected", [min(anchors)]))
                else:
                    assessments.append(entry(key, "not_checked" if verdict == "not_checked" else "no_issue"))
            return subprocess.CompletedProcess(argv, 0, json.dumps({
                "type": "result", "ok": True, "structured": {"assessments": assessments},
                "output": RAW_OUTPUT,
            }).encode(), RAW_STDERR.encode())

        with patch("role_lab.subprocess.run", side_effect=fake_dial), redirect_stdout(io.StringIO()) as stdout:
            self.assertEqual(self.cli("--trials", "2"), 0)
        self.assertEqual(visits, {case.id: 2 for case, _, _, _ in prepared})
        raw = self.out.read_text(encoding="utf-8")
        report = json.loads(raw)
        self.assertEqual(report["mode"], "tester-shadow")
        self.assertEqual(report["routes"], {"tester": {
            "model": "test-local-reviewer", "provider": None, "endpoint": LOCAL,
        }})
        self.assertCountEqual([(row["case"], row["trial"]) for row in report["records"]],
                              [(case.id, trial) for case, _, _, _ in prepared for trial in (1, 2)])
        self.assertEqual(json.loads(stdout.getvalue()), report["summary"])
        self.assertEqual(report["summary"], {
            "calls": 2 * len(prepared), "errors": 0,
            "review_wall_ms": sum(row["wall_ms"] for row in report["records"]),
            "confirmed_misses_caught": totals["reproduced"], "missed_defects": totals["reproduced"],
            "false_alarms": totals["passed"], "invalid_evidence": totals["passed"],
            "unlinked_findings": len(unrelated),
            "unverified_findings": totals["not_checked"], "reviewer_not_checked": totals["not_checked"],
            "fixture_not_checked": 2 * totals["not_checked"],
        })
        for private in (CHECK, RAW_OUTPUT, RAW_STDERR, INVENTED_REFERENCE,
                        *(case.request for case, _, _, _ in prepared)):
            self.assertNotIn(private, raw)
            self.assertNotIn(private, stdout.getvalue())


if __name__ == "__main__":
    unittest.main()
