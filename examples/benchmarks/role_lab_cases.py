"""Synthetic, provider-independent cases for Role Lab's structured replies."""

from dataclasses import dataclass


@dataclass(frozen=True)
class Case:
    id: str
    role: str
    prompt: str
    expected: dict


_RESPONSE = """Return only a JSON object with two fields: "answer" (a string or null)
and "evidence" (an array of distinct "file:line" strings from the excerpts).
If you cannot support an answer, use null and an empty array.

"""


CASES = (
    Case(
        id="report-handler",
        role="small",
        prompt=_RESPONSE + """routes.py
1  HANDLERS = {
2      "summary": render_summary,
3      "detail": render_detail,
4  }
5
6  def route(request):
7      kind = request.get("kind", "summary")
8      return HANDLERS[kind](request)

For a request with kind="detail", give only the name of the function invoked
by route. Cite the matching registration and the line that calls the handler.
""",
        expected={"answer": "render_detail", "evidence": ["routes.py:3", "routes.py:8"]},
    ),
    Case(
        id="print-layout-override",
        role="small",
        prompt=_RESPONSE + """print_job.py
1  def print_job(layout):
2      paper = layout.get("paper_size", "A4")
3      return render_document(paper=paper)

printer.toml
1  [layout]
2  paper_size = "Letter"
3  copies = 2

The caller passes the parsed [layout] table to print_job. What paper string
is passed to render_document? Give only the paper string. Cite the setting,
the line resolving the setting, and the line passing it to render_document.
""",
        expected={
            "answer": "Letter",
            "evidence": ["printer.toml:2", "print_job.py:2", "print_job.py:3"],
        },
    ),
    Case(
        id="page-size-regression",
        role="tester",
        prompt=_RESPONSE + """page.py (line numbers in the new file; '-' marks removed code)
  1  def page_items(items, start, size):
  2      \"\"\"Return at most size items starting at start.\"\"\"
-    return items[start : start + size]
+ 3      return items[start : start + size + 1]

Review the change against the stated contract. For a list of six items,
start=1 and size=2, if the changed code violates the contract, give the
actual number of returned items as a decimal string. Otherwise answer
"no_issue". Cite the contract and changed line in the new file.
""",
        expected={"answer": "3", "evidence": ["page.py:2", "page.py:3"]},
    ),
    Case(
        id="stable-sort-clean",
        role="tester",
        prompt=_RESPONSE + """timeline.py (line numbers in the new file; '-' marks removed code)
  1  def recent_first(entries):
  2      \"\"\"Return newest first, preserving input order for equal timestamps.\"\"\"
-    return sorted(entries, key=lambda entry: -entry.timestamp)
+ 3      return sorted(entries, key=lambda entry: entry.timestamp, reverse=True)

Review the change against the stated contract. Entries have integer
timestamps. Given `older` (10), `first` (20), `second` (20) in that input
order, if the changed code violates the contract, give the resulting names
as a comma-separated string without spaces. Otherwise answer "no_issue".
Cite the contract and changed line in the new file.
""",
        expected={"answer": "no_issue", "evidence": ["timeline.py:2", "timeline.py:3"]},
    ),
)


def grade(case: Case, result: object) -> dict[str, bool]:
    """Score a parsed reply; unsupported claims and abstentions are distinct.

    Evidence order isn't meaningful. Missing or duplicate refs prevent credit;
    a wrong answer or an unexpected ref is a false lead. Malformed replies are
    neither explicit abstentions nor false leads.
    """
    verdict = {"correct": False, "false_lead": False, "abstained": False}
    if not isinstance(result, dict) or result.keys() != {"answer", "evidence"}:
        return verdict
    answer, refs = result["answer"], result["evidence"]
    if not isinstance(refs, list) or any(not isinstance(ref, str) for ref in refs):
        return verdict
    if answer is None:
        verdict["abstained"] = not refs
        return verdict
    if not isinstance(answer, str):
        return verdict
    expected_refs = set(case.expected["evidence"])
    actual_refs = set(refs)
    same_answer = answer == case.expected["answer"]
    verdict["correct"] = same_answer and actual_refs == expected_refs and len(refs) == len(actual_refs)
    verdict["false_lead"] = not same_answer or bool(actual_refs - expected_refs)
    return verdict
