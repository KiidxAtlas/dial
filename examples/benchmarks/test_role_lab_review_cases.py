"""Offline checks for the review corpus and its independent grading evidence."""

from dataclasses import replace
import difflib
import unittest

from role_lab_review_cases import CASES, run_checks


class ReviewCaseTests(unittest.TestCase):
    def test_review_cases_have_reproduced_defects_a_clean_control_and_uncertainty(self):
        self.assertGreaterEqual(len(CASES), 4)
        self.assertEqual(len({case.id for case in CASES}), len(CASES))
        defect_cases = clean_cases = unchecked = 0
        for case in CASES:
            with self.subTest(case=case.id):
                verdicts = run_checks(case)
                self.assertEqual(set(verdicts), {f"R{i}" for i in range(1, len(case.requirements) + 1)})
                self.assertLessEqual(set(verdicts.values()), {"passed", "reproduced", "not_checked"})
                self.assertTrue({"passed", "reproduced"}.intersection(verdicts.values()))
                defect_cases += "reproduced" in verdicts.values()
                clean_cases += set(verdicts.values()) == {"passed"}
                unchecked += "not_checked" in verdicts.values()

                reproduced = {req for req, verdict in verdicts.items() if verdict == "reproduced"}
                self.assertEqual(reproduced, set(case.defect_anchors))
                changed_after = {
                    f"{path}:{line + 1}"
                    for path, before, after in case.files
                    for tag, _, _, start, stop in difflib.SequenceMatcher(
                        None, before.splitlines(), after.splitlines(), autojunk=False,
                    ).get_opcodes()
                    if tag in {"replace", "insert"}
                    for line in range(start, stop)
                }
                for anchors in case.defect_anchors.values():
                    self.assertTrue(anchors)
                    self.assertLessEqual(set(anchors), changed_after)

        self.assertGreaterEqual(defect_cases, 2)
        self.assertGreaterEqual(clean_cases, 1)
        self.assertGreaterEqual(unchecked, 1)

    def test_checks_reject_unregistered_source_before_execution(self):
        case = replace(CASES[0], files=(("fixture.py", "", "raise AssertionError()"),))
        with self.assertRaises(ValueError):
            run_checks(case)
