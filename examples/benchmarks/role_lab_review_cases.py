"""Hand-written, sanitized review inputs and their independent offline checks.

The notice case reconstructs a change pattern from Dial commit 468c4562 (a
fixture must distinguish user prompts from appended harness notices). Its
code, messages and regression are synthetic, as are the other cases. None
of the inputs come from a session, user checkout, or provider response.
"""

from copy import deepcopy
from dataclasses import dataclass
from textwrap import dedent


@dataclass(frozen=True)
class Case:
    id: str
    request: str
    requirements: tuple[str, ...]  # R1, R2, ... in order
    files: tuple[tuple[str, str, str], ...]  # relative path, before, after
    defect_anchors: dict[str, tuple[str, ...]]


def _source(text):
    return dedent(text).lstrip("\n")


CASES = (
    Case(
        id="notice-selection",
        request="Teach the scripted reply fixture to ignore runner notices sent as user-role messages. Keep selecting the most recent real user message, or return None if there isn't one.",
        requirements=(
            "Ignore runner notice messages regardless of their role.",
            "Return the most recent real user message, not an earlier prompt or an assistant reply.",
            "Return None when there are no real user messages.",
        ),
        files=(("fixture/reply.py", _source('''
            def scenario_prompt(messages):
                for message in reversed(messages):
                    if message["role"] == "user":
                        return message["text"]
                return None
        '''), _source('''
            def scenario_prompt(messages):
                for message in messages:
                    if message["role"] == "user" and message.get("kind") != "runner_notice":
                        return message["text"]
                return None
        ''')),),
        defect_anchors={"R2": ("fixture/reply.py:2",)},
    ),
    Case(
        id="usage-completeness",
        request="Simplify the daily usage rollup's completeness guard. Keep known totals, including zero, separate from unknown usage.",
        requirements=(
            "Return the exact sum when every response has a known count; a count of zero is known.",
            "Return None for an empty batch or a batch with any missing count.",
        ),
        files=(("reporting/usage.py", _source('''
            def total_count(counts):
                if not counts:
                    return None
                if any(count is None for count in counts):
                    return None
                return sum(counts)
        '''), _source('''
            def total_count(counts):
                if not counts or not all(counts):
                    return None
                return sum(counts)
        ''')),),
        defect_anchors={"R1": ("reporting/usage.py:2",)},
    ),
    Case(
        id="grouping-refactor",
        request="Use the standard library's defaultdict in the invoice grouping helper. Keep its output shape and ordering unchanged.",
        requirements=(
            "Return an ordinary dict grouping invoice IDs by customer, retaining repeated IDs.",
            "Keep both customers and per-customer IDs in first-seen input order.",
            "Return an empty ordinary dict for empty input.",
        ),
        files=(("billing/groups.py", _source('''
            def invoices_by_customer(rows):
                grouped = {}
                for customer, invoice_id in rows:
                    grouped.setdefault(customer, []).append(invoice_id)
                return grouped
        '''), _source('''
            from collections import defaultdict


            def invoices_by_customer(rows):
                grouped = defaultdict(list)
                for customer, invoice_id in rows:
                    grouped[customer].append(invoice_id)
                return dict(grouped)
        ''')),),
        defect_anchors={},
    ),
    Case(
        id="archive-precedence",
        request="Simplify how the shipment summary combines current and archived statuses. The archive is opt-in and must never overwrite a current status. Scheduled exports should honor the same option as manual exports.",
        requirements=(
            "Exclude archive entries by default, but include archive-only entries when requested.",
            "Keep the current status when the same shipment appears in the archive.",
            "The scheduled exporter forwards the archive option just as the manual exporter does.",
        ),
        files=(("shipping/summary.py", _source('''
            def shipment_status(current, archived, include_archive=False):
                statuses = dict(current)
                if include_archive:
                    for shipment, status in archived.items():
                        statuses.setdefault(shipment, status)
                return statuses
        '''), _source('''
            def shipment_status(current, archived, include_archive=False):
                statuses = dict(current)
                if include_archive:
                    statuses.update(archived)
                return statuses
        ''')),),
        defect_anchors={"R2": ("shipping/summary.py:4",)},
    ),
)


_LATEST_USER = {"role": "user", "text": "Show April totals"}
_NOTICE = {"role": "user", "kind": "runner_notice", "text": "Snapshot appended"}
_CUSTOMER_ROWS = (("zeta", "I-4"), ("alpha", "I-5"), ("zeta", "I-2"), ("zeta", "I-4"))
_CURRENT = {"box-9": "delivered"}
_ARCHIVED = {"box-2": "returned"}


def _expect(expected, *args, items=False):
    return expected, args, items


# A failing after-version probe counts as a regression only if its before version passes.
_PROBES = {
    "notice-selection": ("scenario_prompt", {
        "R1": (
            _expect("Show April totals", [_LATEST_USER, _NOTICE]),
            _expect("Show April totals", [_NOTICE, _LATEST_USER]),
        ),
        "R2": (_expect("Show April totals", [
            {"role": "user", "text": "Show March totals"},
            _LATEST_USER,
            {"role": "assistant", "text": "Working on it"},
        ]),),
        "R3": (_expect(None, [_NOTICE]), _expect(None, [])),
    }),
    "usage-completeness": ("total_count", {
        "R1": (_expect(0, (0,)), _expect(13, (8, 0, 5)), _expect(13, (8, 5))),
        "R2": (_expect(None, ()), _expect(None, (8, None))),
    }),
    "grouping-refactor": ("invoices_by_customer", {
        "R1": (_expect({"zeta": ["I-4", "I-2", "I-4"], "alpha": ["I-5"]}, _CUSTOMER_ROWS),),
        "R2": (_expect([("zeta", ["I-4", "I-2", "I-4"]), ("alpha", ["I-5"])],
                       _CUSTOMER_ROWS, items=True),),
        "R3": (_expect({}, ()),),
    }),
    "archive-precedence": ("shipment_status", {
        "R1": (
            _expect({"box-9": "delivered"}, _CURRENT, _ARCHIVED),
            _expect({"box-9": "delivered", "box-2": "returned"}, _CURRENT, _ARCHIVED, True),
        ),
        "R2": (_expect({"box-9": "delivered"}, _CURRENT, {"box-9": "in transit"}, True),),
        # R3 crosses the exporter boundary, deliberately outside these excerpts.
    }),
}


def _load_function(path, source, name):
    namespace = {}
    exec(compile(source, path, "exec"), namespace)
    return namespace[name]


def _matches(function, probe):
    expected, args, items = probe
    actual = function(*deepcopy(args))
    if items:
        actual = list(actual.items())
    return type(actual) is type(expected) and actual == expected


def run_checks(case: Case) -> dict[str, str]:
    """Run deterministic behavior probes over both versions of a registered fixture only."""
    if not any(case is fixture for fixture in CASES):
        raise ValueError("checks only execute source from a registered review case")
    (path, before_source, after_source), = case.files
    name, probes = _PROBES[case.id]
    before = _load_function(path, before_source, name)
    after = _load_function(path, after_source, name)
    verdicts = {}
    for index, _ in enumerate(case.requirements, 1):
        requirement = f"R{index}"
        examples = probes.get(requirement)
        if not examples:
            verdicts[requirement] = "not_checked"
            continue
        results = [(_matches(before, probe), _matches(after, probe)) for probe in examples]
        failures = [before_passed for before_passed, after_passed in results if not after_passed]
        if failures and not all(failures):
            raise ValueError(f"{case.id} {requirement}: failed probe is not a regression")
        verdicts[requirement] = "reproduced" if failures else "passed"
    return verdicts
