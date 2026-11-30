"""Offline checks for Role Lab's exact-answer rubric."""

import unittest

from role_lab_cases import CASES, grade


class RoleLabCaseTests(unittest.TestCase):
    def test_exact_replies_for_every_case_ignore_reference_order(self):
        for case in CASES:
            with self.subTest(case=case.id):
                result = {**case.expected, "evidence": list(reversed(case.expected["evidence"]))}
                self.assertEqual(grade(case, result), {
                    "correct": True, "false_lead": False, "abstained": False,
                })

    def test_abstention_malformed_and_unsupported_replies(self):
        case = next(case for case in CASES if case.id == "stable-sort-clean")
        answer, evidence = case.expected["answer"], case.expected["evidence"]
        for name, result, false_lead, abstained in (
            ("abstention", {"answer": None, "evidence": []}, False, True),
            ("null with refs", {"answer": None, "evidence": evidence}, False, False),
            ("absent object", None, False, False),
            ("missing evidence", {"answer": answer}, False, False),
            ("extra field", {**case.expected, "correct": True}, False, False),
            ("nonstring answer", {"answer": True, "evidence": evidence}, False, False),
            ("nonlist refs", {"answer": answer, "evidence": tuple(evidence)}, False, False),
            ("nonstring ref", {"answer": answer, "evidence": [[]]}, False, False),
            ("no refs", {"answer": answer, "evidence": []}, False, False),
            ("partial refs", {"answer": answer, "evidence": evidence[:1]}, False, False),
            ("duplicate refs", {"answer": answer, "evidence": evidence + evidence[:1]}, False, False),
            ("extra ref", {"answer": answer, "evidence": evidence + ["timeline.py:4"]}, True, False),
            ("invented finding", {"answer": "second,first,older", "evidence": evidence}, True, False),
            ("inexact answer", {"answer": answer + " ", "evidence": evidence}, True, False),
        ):
            with self.subTest(name=name):
                self.assertEqual(grade(case, result), {
                    "correct": False, "false_lead": false_lead, "abstained": abstained,
                })


if __name__ == "__main__":
    unittest.main()
