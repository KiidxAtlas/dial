#!/usr/bin/env python3
"""Print one compact behavior record per benchmark case, without response prose."""

import argparse
import json
from pathlib import Path


def fields(source, names):
    return {name: source.get(name) for name in names.split()}


def report_profiles(document):
    for key in ("assistance_ablation", "machine_benchmark"):
        if key in document:
            for row in document[key]["configurations"]:
                yield row["configuration"]["name"], row["report"]
            return
    if "profile_comparison" in document:
        for profile in document["profile_comparison"]["profiles"]:
            yield profile["profile"]["name"], profile["report"]
    else:
        yield None, document.get("report", document)


def case_record(case):
    metrics = case["metrics"]
    stall = metrics.get("stall") or {}
    usage = (metrics.get("runtime_usage") or {}).get("all") or {}
    trace = metrics.get("tool_trace") or {}
    evidence = case.get("evidence") or {}
    usage_observed = metrics.get("token_usage_observed")
    return {
        "case": case["id"],
        "passed": case["passed"],
        **fields(evidence, "failed_check_indices unavailable_check_indices false_completion"),
        **fields(metrics, "elapsed_ms turns_completed agent_error"),
        "reasoning": {
            "tokens": metrics.get("reasoning_tokens") if usage_observed else None,
            "usage_observed": usage_observed,
            "usage_incomplete": metrics.get("token_usage_incomplete"),
            **fields(stall, "reasoning_bytes reasoning_ms model_ms reasoning_time_share reasoning_token_share"),
        },
        "repetition": fields(stall, "reasoning_shingles repeated_shingle_share loop_hits shadow_novelty"),
        "tools": {
            **fields(metrics, "tool_calls tool_errors tool_contract_errors"),
            **fields(
                stall,
                "duplicate_tool_calls duplicate_read_calls duplicate_tool_calls_lower_bound "
                "first_tool_call_ms edit_error_results verify_tool_calls check_passed_events",
            ),
            "trace_complete": trace.get("complete"),
            "invoked_actions": trace.get("invoked_actions"),
        },
        "stalls": fields(
            stall,
            "complete sends responses silent_unfinished text_only_unfinished announced_not_taken "
            "first_file_change_ms first_pass_ms post_first_pass_ms reasoning_recoveries",
        ),
        "recovery": {
            **fields(metrics, "repair_attempts truncated_recoveries"),
            **fields(usage, "transport_attempts retries discarded_attempts failed_requests"),
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reports", type=Path, nargs="+", help="Dial benchmark JSON reports")
    args = parser.parse_args()
    for path in args.reports:
        try:
            document = json.loads(path.read_text(encoding="utf-8"))
            for profile, report in report_profiles(document):
                contract = report.get("contract") or {}
                for case in report["cases"]:
                    identity = {
                        "report": path.name,
                        "suite": report["suite"],
                        "profile": profile,
                        "source_sha256": contract.get("source_sha256"),
                        "revision": (report.get("execution_build") or {}).get("revision"),
                    }
                    print(json.dumps({**identity, **case_record(case)}))
        except (OSError, ValueError, KeyError, TypeError, AttributeError) as error:
            parser.exit(1, f"{path}: invalid or unreadable benchmark report: {error}\n")


if __name__ == "__main__":
    main()
