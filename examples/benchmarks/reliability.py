#!/usr/bin/env python3
"""Analyze repeated Dial machine benchmarks offline; never invokes a model or a judge."""
import argparse
import json
import math
import statistics
from pathlib import Path

from compare import checked_success, evidence, failed_before_model_activity, indexed, invalid_reason, run_contract


def wilson_interval(successes, trials):
    """95% Wilson interval for repeated Bernoulli trials of one fixed task."""
    if not trials:
        return None
    z = 1.959963984540054
    rate = successes / trials
    denominator = 1 + z * z / trials
    middle = (rate + z * z / (2 * trials)) / denominator
    radius = z * math.sqrt(rate * (1 - rate) / trials + z * z / (4 * trials * trials)) / denominator
    return [max(0.0, middle - radius), min(1.0, middle + radius)]


def pass_at_k(trials, successes, k):
    """Unbiased chance that at least one of k trials drawn from n passes: 1 - C(n-c,k)/C(n,k)."""
    if not 1 <= k <= trials or not 0 <= successes <= trials:
        raise ValueError("pass@k requires 1 <= k <= trials and 0 <= successes <= trials")
    return 1 - math.comb(trials - successes, k) / math.comb(trials, k)


def pass_hat_k(trials, successes, k):
    """Unbiased chance that all k trials drawn from n pass (tau-bench pass^k): C(c,k)/C(n,k)."""
    if not 1 <= k <= trials or not 0 <= successes <= trials:
        raise ValueError("pass^k requires 1 <= k <= trials and 0 <= successes <= trials")
    return math.comb(successes, k) / math.comb(trials, k)


def consistency_curves(trials, successes):
    """pass@k and pass^k for every k in 1..n, keyed by k as a string for JSON."""
    ks = range(1, trials + 1)
    return ({str(k): pass_at_k(trials, successes, k) for k in ks},
            {str(k): pass_hat_k(trials, successes, k) for k in ks})


def mean_curve(curves):
    """Task-level mean of per-task curves (same keys); None without tasks."""
    if not curves:
        return None
    return {k: sum(curve[k] for curve in curves) / len(curves) for k in curves[0]}


def task_contract(case):
    recorded = evidence(case)
    if not recorded:
        raise ValueError("reliability analysis requires outcome-check evidence")
    return (case["checks_total"], recorded["outcome_checks"],
            recorded["contract_sha256"], recorded.get("categories", []))


def group_trials(report, repetitions):
    """Return {task: {trial: case}} for a complete, prefix-validated repetition set."""
    groups = {}
    for key, case in indexed(report).items():
        trial, separator, task = key.partition(":")
        if not separator or not task or trial not in {str(i) for i in range(repetitions)}:
            raise ValueError(f"case lacks a valid repetition prefix: {key}")
        task_contract(case)
        groups.setdefault(task, {})[int(trial)] = case
    return groups


FAMILIES = {"correctness", "data_transformation", "code_changes", "debugging", "constraint_handling"}


def outcome(case):
    """Disjoint diagnostics; do not drop unavailable trials from the conservative rate."""
    record = evidence(case)
    if not record["outcome_checks"] or "answer_requires_manual_review" in record.get("categories", []):
        return "ineligible"
    if case["passed"] and (case["metrics"].get("agent_error") or case["metrics"].get("agent_succeeded") is False):
        raise ValueError(f"passing case contradicts agent failure: {case['id']}")
    if failed_before_model_activity(case["metrics"]):
        return "skipped"
    if checked_success(case):
        return "passed"
    if record["unavailable_check_indices"] and not set(record["failed_check_indices"]).difference(record["unavailable_check_indices"]):
        return "unscored"
    return "failed"


def measurements(case):
    m = case["metrics"]
    ledger = (m.get("runtime_usage") or {}).get("all", {})
    stall = m.get("stall") or {}
    if not isinstance(stall, dict):
        raise ValueError("stall must be an object or null")
    complete = m.get("token_usage_incomplete", False) is False
    tokens = m.get("token_usage_observed") is True and complete
    requests = ledger.get("requests")
    # A settled ledger can count requests even if a provider did not report token usage.
    if not complete and not (requests is not None and ledger.get("successful_requests", -1) >= 0
                             and ledger.get("failed_requests", -1) >= 0
                             and ledger["successful_requests"] + ledger["failed_requests"] == requests):
        requests = None
    # Usage groups count cache and reasoning coverage independently of ordinary tokens.
    reported = ledger.get("reported_responses")
    cache = tokens and reported and ledger.get("cache_reported_responses") == reported
    reasoning = tokens and reported and ledger.get("reasoning_reported_responses") == reported
    values = {
        "elapsed_ms": m["elapsed_ms"], "tool_calls": m["tool_calls"], "tool_errors": m["tool_errors"],
        "model_requests": requests,
        "reasoning_ms": stall.get("reasoning_ms") if stall.get("complete") is True else None,
        "reasoning_tokens": m.get("reasoning_tokens") if reasoning else None,
        "input_tokens": m["prompt_tokens"] if tokens else None,
        "output_tokens": m["output_tokens"] if tokens else None,
        "cache_read_tokens": m.get("cached_tokens") if cache else None,
        "cache_write_tokens": ledger.get("cache_write") if cache else None,
        "estimated_cost_usd": m.get("observed_cost_usd") if tokens and m.get("observed_cost_complete") is True else None,
    }
    if stall.get("reasoning_bytes") and values["reasoning_tokens"] == 0:
        values["reasoning_tokens"] = None
    for name, value in values.items():
        if value is None:
            continue
        if not (type(value) is int or (name == "estimated_cost_usd" and type(value) is float and math.isfinite(value))) or value < 0:
            raise ValueError(f"invalid {name}: {case['id']}")
    return values


def scorecard(cases):
    counts = dict.fromkeys(("passed", "failed", "unscored", "skipped", "ineligible"), 0)
    rows = []
    for case in cases:
        status = outcome(case)
        counts[status] += 1
        if status not in ("skipped", "ineligible"):
            rows.append(measurements(case))
    scored = counts["passed"] + counts["failed"]
    elapsed = sorted(row["elapsed_ms"] for row in rows)
    missing = {name: sum(row[name] is None for row in rows) for name in rows[0]} if rows else {}
    totals = {name: None if unknown else sum(row[name] for row in rows) for name, unknown in missing.items()}
    price = totals.get("estimated_cost_usd")
    return {
        "outcomes": counts,
        "scored_pass_rate": counts["passed"] / scored if scored else None,
        "attempted_trials": len(rows),
        "median_ms": statistics.median(elapsed) if elapsed else None,
        "p95_ms": elapsed[math.ceil(.95 * len(elapsed)) - 1] if elapsed else None,
        "totals": totals, "missing_trials": missing,
        "cost_usd_per_success": price / counts["passed"] if counts["passed"] and price is not None else None,
    }


def summarize_configuration(entry, repetitions):
    report = entry["report"]
    reason = invalid_reason(report)
    if reason:
        raise ValueError(f"invalid run for {entry['configuration']['name']}: {reason}")
    run_contract(report)
    groups = group_trials(report, repetitions)
    contracts = {}
    tasks = []
    families = {}
    for task, trials in sorted(groups.items()):
        if set(trials) != set(range(repetitions)):
            raise ValueError(f"missing repetitions for task: {task}")
        cases = list(trials.values())
        contract = task_contract(cases[0])
        if any(task_contract(case) != contract for case in cases):
            raise ValueError(f"verification contract changed across trials: {task}")
        contracts[task] = contract
        tags = FAMILIES.intersection(contract[3])
        family = next(iter(tags)) if len(tags) == 1 else "unclassified"
        families.setdefault(family, []).extend(cases)
        eligible = contract[1] > 0 and "answer_requires_manual_review" not in contract[3]
        successes = sum(checked_success(case) for case in cases)
        complete_usage = all(case["metrics"].get("token_usage_observed") is True
                             and not case["metrics"].get("token_usage_incomplete", False) for case in cases)
        repairs = [case["metrics"].get("repair_attempts") for case in cases]
        if any(value is not None and (type(value) is not int or value < 0) for value in repairs):
            raise ValueError(f"invalid repair attempts: {task}")
        successful_ms = [case["metrics"]["elapsed_ms"] for case in cases if checked_success(case)]
        false_completions = {trial: evidence(case).get("false_completion") for trial, case in trials.items()}
        any_curve, all_curve = consistency_curves(repetitions, successes) if eligible else (None, None)
        tasks.append({
            "id": task,
            "family": family,
            "verification_contract": contract,
            "scorecard": scorecard(cases),
            "trial_outcomes": [outcome(trials[i]) for i in range(repetitions)],
            "checked": eligible,
            "trials": repetitions,
            "checked_successes": successes,
            "first_trial_passed": checked_success(trials[0]) if eligible else None,
            "checked_success_rate": successes / repetitions if eligible else None,
            "success_rate_wilson_95": wilson_interval(successes, repetitions) if eligible else None,
            "all_trials_passed": successes == repetitions if eligible else None,
            "any_trial_passed": successes > 0 if eligible else None,
            "false_completion_trials": sorted(i for i, value in false_completions.items() if value is True),
            "false_completion_assessed_trials": sum(value is not None for value in false_completions.values()),
            "unavailable_check_trials": sum(bool(evidence(case)["unavailable_check_indices"]) for case in cases),
            "agent_error_trials": sum(case["metrics"].get("agent_error") is True for case in cases),
            "all_trial_median_ms": statistics.median(case["metrics"]["elapsed_ms"] for case in cases),
            "successful_trial_median_ms": statistics.median(successful_ms) if successful_ms else None,
            "observed_tokens": sum(case["metrics"]["prompt_tokens"] + case["metrics"]["output_tokens"] for case in cases) if complete_usage else None,
            "elapsed_ms_per_success": sum(case["metrics"]["elapsed_ms"] for case in cases) / successes
                                     if eligible and successes else None,
            "observed_tokens_per_success": sum(case["metrics"]["prompt_tokens"] + case["metrics"]["output_tokens"]
                                               for case in cases) / successes
                                           if eligible and successes and complete_usage else None,
            "tool_calls": sum(case["metrics"]["tool_calls"] for case in cases),
            "tool_errors": sum(case["metrics"]["tool_errors"] for case in cases),
            "repair_attempts": sum(repairs) if all(value is not None for value in repairs) else None,
            "pass_at_k": any_curve,
            "pass_hat_k": all_curve,
        })
    checked = [task for task in tasks if task["checked"]]
    return {
        "name": entry["configuration"]["name"],
        "scorecard": scorecard(report["cases"]),
        "families": {key: scorecard(cases) for key, cases in sorted(families.items())},
        "machine_eligible": entry.get("eligible"),
        "model": entry["configuration"].get("model"),
        "provider": entry["configuration"].get("provider"),
        "execution_build": report.get("execution_build"),
        "run_contract": report["contract"],
        "checked_tasks": len(checked),
        "excluded_tasks": [task["id"] for task in tasks if not task["checked"]],
        "false_completions": sum(len(task["false_completion_trials"]) for task in checked)
                             if any(task["false_completion_assessed_trials"] for task in checked) else None,
        "false_completion_assessed_trials": sum(task["false_completion_assessed_trials"] for task in checked),
        "first_trial_passed_fraction": sum(task["first_trial_passed"] for task in checked) / len(checked) if checked else None,
        "checked_trial_success_rate": sum(task["checked_successes"] for task in checked) / (len(checked) * repetitions) if checked else None,
        "observed_all_trials_passed_fraction": sum(task["all_trials_passed"] for task in checked) / len(checked) if checked else None,
        "observed_any_trial_passed_fraction": sum(task["any_trial_passed"] for task in checked) / len(checked) if checked else None,
        "pass_at_k": mean_curve([task["pass_at_k"] for task in checked]),
        "pass_hat_k": mean_curve([task["pass_hat_k"] for task in checked]),
        "tasks": tasks,
    }, contracts


def summarize(payload, against=None):
    payload = payload.get("report", payload)
    report = payload.get("machine_benchmark", payload)
    repetitions = report["policy"]["repetitions"]
    if type(repetitions) is not int or not 1 <= repetitions <= 10:
        raise ValueError("machine repetitions must be 1..10")
    entries = report["configurations"]
    if not isinstance(entries, list) or not entries:
        raise ValueError("expected nonempty machine configurations")
    summaries = []
    names = set()
    reference = None
    for entry in entries:
        name = entry["configuration"]["name"]
        if not isinstance(name, str) or not name or name in names:
            raise ValueError("configuration names must be nonempty and unique")
        names.add(name)
        summary, contracts = summarize_configuration(entry, repetitions)
        contract = summary["run_contract"]
        identity = (entry["report"]["suite"], contract["suite_sha256"], contract["source_sha256"], contracts)
        if reference is not None and identity != reference:
            raise ValueError("configurations must have identical task, source and verification contracts")
        reference = identity
        summaries.append(summary)
    baseline_name = report["baseline_configuration"]
    baseline = next((entry for entry in summaries if entry["name"] == baseline_name), None)
    if baseline is None:
        raise ValueError("baseline configuration is absent")
    previous = summarize(against) if against is not None else None
    if previous:
        before = {entry["name"]: entry for entry in previous["configurations"]}
        if (before.keys() != names or previous["policy"] != report["policy"] or
                previous["suite"] != reference[0] or previous["baseline_configuration"] != baseline_name):
            raise ValueError("unmatched suite, policy or configurations")
    comparisons = []
    for entry in summaries:
        origin = before[entry["name"]] if previous else baseline
        baseline_tasks = {task["id"]: task for task in origin["tasks"]}
        if previous:
            fields = ("suite_sha256", "source_sha256", "configuration_sha256")
            if (any(entry["run_contract"][key] != origin["run_contract"][key] for key in fields)
                    or {task: item["verification_contract"] for task, item in baseline_tasks.items()} != reference[3]):
                raise ValueError("unmatched suite, source, verification or settings contract")
        regressions = [task["id"] for task in entry["tasks"] if task["checked"]
                       and task["checked_successes"] < baseline_tasks[task["id"]]["checked_successes"]]
        matched = [task for task in entry["tasks"] if task["all_trials_passed"] is True
                   and baseline_tasks[task["id"]]["all_trials_passed"] is True]
        before_ms = sum(baseline_tasks[task["id"]]["successful_trial_median_ms"] for task in matched)
        after_ms = sum(task["successful_trial_median_ms"] for task in matched)
        complete_pair = all(item["checked_tasks"] and not item["scorecard"]["outcomes"]["unscored"]
                            and not item["scorecard"]["outcomes"]["skipped"] for item in (origin, entry))
        comparisons.append({
            "name": entry["name"],
            "baseline_name": origin["name"],
            "same_effective_settings": (origin["run_contract"]["configuration_sha256"] ==
                                        entry["run_contract"]["configuration_sha256"]),
            "baseline_scorecard": origin["scorecard"],
            "candidate_scorecard": entry["scorecard"],
            "observed_regressed_tasks": regressions,
            "matched_consistent_tasks": [task["id"] for task in matched],
            "matched_consistent_latency_ratio": after_ms / before_ms if before_ms else None,
            "observed_correctness_nonregressing": not regressions if complete_pair else None,
        })
    return {
        "kind": "repeated-benchmark-reliability",
        "suite": entries[0]["report"]["suite"],
        "repetitions": repetitions,
        "policy": report["policy"],
        "historical_site_results": "unmatched; excluded from comparisons",
        "baseline_configuration": baseline_name,
        "configurations": summaries,
        "comparison_basis": "same settings across reports" if previous else "configurations within report",
        "comparisons": comparisons,
        "reference_configurations": previous["configurations"] if previous else None,
        "limitations": "Recorded outcome checks only; no model calls or new correctness proof. All/any-trial fractions are empirical task counts. pass_at_k (at least one of k passes) and pass_hat_k (all k pass, tau-bench pass^k) are unbiased per-task estimates from n recorded trials, averaged over checked tasks; key \"1\" is the mean success rate and key n equals the any/all-trial fractions. They assume independent, identically distributed trials; few repetitions leave substantial uncertainty. Per-task Wilson intervals share that assumption. Unavailable checks and agent errors remain in the denominator. Unknown usage is null. Compare real-model measurements separately from scripted harness regressions; inspect traces and manually assess output quality.",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path, help="machine benchmark JSON, direct or CLI envelope")
    parser.add_argument("--against", type=Path, help="baseline machine JSON with identical tasks, policy and settings")
    parser.add_argument("--output", type=Path, help="new summary file; existing files are never overwritten")
    args = parser.parse_args()
    try:
        baseline = json.loads(args.against.read_text()) if args.against else None
        if args.against and not isinstance(baseline, dict):
            raise ValueError("baseline must be a machine report object")
        result = summarize(json.loads(args.report.read_text()), baseline)
        text = json.dumps(result, indent=2, allow_nan=False) + "\n"
        if args.output:
            with args.output.open("x") as output:
                output.write(text)
    except (ValueError, KeyError, TypeError, OSError) as error:
        parser.error(str(error))
    print(text, end="")
    return int(any(entry["observed_regressed_tasks"] for entry in result["comparisons"]))


if __name__ == "__main__":
    raise SystemExit(main())
