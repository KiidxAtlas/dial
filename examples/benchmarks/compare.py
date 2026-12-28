#!/usr/bin/env python3
"""Compare Dial benchmark reports; report analysis is not new model-quality proof."""
import argparse
import copy
import json
import statistics
from pathlib import Path


def direct_report(payload, configuration=None):
    if not isinstance(payload, dict):
        raise ValueError("expected a benchmark report object")
    report = payload.get("report", payload)
    if not isinstance(report, dict):
        raise ValueError("expected a benchmark report object")
    machine = report.get("machine_benchmark", report)
    if not isinstance(machine, dict):
        raise ValueError("expected a machine benchmark report object")
    if "configurations" not in machine:
        if configuration is not None:
            raise ValueError("configuration selection requires a machine benchmark report")
        return report
    entries = machine["configurations"]
    if not isinstance(entries, list) or not entries:
        raise ValueError("expected nonempty machine configurations")
    if any(not isinstance(entry, dict) or not isinstance(entry.get("configuration"), dict)
           or not isinstance(entry.get("report"), dict) for entry in entries):
        raise ValueError("expected machine configuration and report objects")
    names = [entry["configuration"]["name"] for entry in entries]
    if any(not isinstance(name, str) or not name for name in names) or len(names) != len(set(names)):
        raise ValueError("configuration names must be nonempty and unique")
    if configuration is None:
        if len(entries) != 1:
            raise ValueError("select a machine configuration explicitly; available: " + ", ".join(names))
        return entries[0]["report"]
    if configuration not in names:
        raise ValueError(f"unknown machine configuration: {configuration}; available: " + ", ".join(names))
    return entries[names.index(configuration)]["report"]


def evidence(case):
    return case.get("evidence") or {}


def indexed(report):
    cases = report["cases"]
    if not isinstance(cases, list) or not cases:
        raise ValueError("comparison requires nonempty benchmark cases")
    result = {}
    for case in cases:
        key = case["id"]
        if key in result:
            raise ValueError(f"duplicate case: {key}")
        for name in ("checks_total", "checks_passed"):
            if type(case[name]) is not int or case[name] < 0:
                raise ValueError(f"invalid {name}: {key}")
        if type(case["passed"]) is not bool or case["checks_passed"] > case["checks_total"]:
            raise ValueError(f"invalid outcome: {key}")
        if case["passed"] and case["checks_passed"] != case["checks_total"]:
            raise ValueError(f"passing outcome hides failed checks: {key}")
        for name in ("elapsed_ms", "prompt_tokens", "output_tokens", "tool_calls", "tool_errors"):
            if type(case["metrics"][name]) is not int or case["metrics"][name] < 0:
                raise ValueError(f"invalid metric {name}: {key}")
        recorded = evidence(case)
        if recorded:
            count = recorded["outcome_checks"]
            if type(count) is not int or not 0 <= count <= case["checks_total"]:
                raise ValueError(f"invalid outcome checks: {key}")
            for field in ("failed_check_indices", "unavailable_check_indices"):
                indices = recorded[field]
                if not isinstance(indices, list) or any(type(i) is not int or not 0 <= i < case["checks_total"] for i in indices) or len(indices) != len(set(indices)):
                    raise ValueError(f"invalid {field}: {key}")
            if len(recorded["failed_check_indices"]) != case["checks_total"] - case["checks_passed"] or not set(recorded["unavailable_check_indices"]).issubset(recorded["failed_check_indices"]):
                raise ValueError(f"verification evidence disagrees: {key}")
            claim = recorded.get("false_completion")
            if claim is not None and (type(claim) is not bool or not count or
                    "answer_requires_manual_review" in recorded.get("categories", []) or
                    (claim and not set(recorded["failed_check_indices"]).difference(recorded["unavailable_check_indices"]))):
                raise ValueError(f"invalid false_completion evidence: {key}")
            contract = recorded["contract_sha256"]
            if not isinstance(contract, str) or len(contract) != 64 or any(c not in "0123456789abcdef" for c in contract):
                raise ValueError(f"invalid verification contract: {key}")
        result[key] = case
    return result


ACTIVITY_METRICS = ("prompt_tokens", "output_tokens", "cached_tokens", "reasoning_tokens", "tool_calls", "compactions", "turns_completed")


def run_contract(report):
    """Validate recorded execution identity; configuration/build may vary between runs."""
    contract = report.get("contract")
    if not isinstance(contract, dict) or type(contract.get("schema_version")) is not int or contract["schema_version"] != 1:
        raise ValueError("analysis requires a version-1 run contract")
    for name in ("suite_sha256", "source_sha256", "executable_sha256", "configuration_sha256"):
        value = contract.get(name)
        if not isinstance(value, str) or len(value) != 64 or any(c not in "0123456789abcdef" for c in value):
            raise ValueError(f"invalid run contract: {name}")
    return contract


def failed_before_model_activity(metrics):
    if not isinstance(metrics, dict):
        raise ValueError("case metrics must be an object")
    usage = metrics.get("runtime_usage")
    if usage is None:
        usage = {}
    if not isinstance(usage, dict):
        raise ValueError("runtime_usage must be an object or null")
    all_usage = usage.get("all", {})
    if not isinstance(all_usage, dict):
        raise ValueError("runtime_usage.all must be an object")
    attempts = all_usage.get("transport_attempts", 0)
    if type(attempts) is not int or not 0 <= attempts <= 2**64 - 1:
        raise ValueError("runtime_usage.all.transport_attempts must be an unsigned 64-bit integer")
    return (metrics.get("agent_error") is True and metrics.get("inflight_progress") is None
            and attempts == 0 and not metrics.get("token_usage_observed")
            and not metrics.get("token_usage_incomplete") and all(not metrics.get(name) for name in ACTIVITY_METRICS))


def invalid_reason(report):
    # Mirrors BenchmarkReport::invalid_reason: a run whose every case failed before any observed
    # model activity never measured the model, so its zero score is not a result.
    if report.get("invalid_run"):
        return report["invalid_run"]
    cases = report.get("cases")
    if not isinstance(cases, list) or not cases:
        return None
    # Validate every case, even if an earlier active case makes the run non-inert.
    activity = [failed_before_model_activity(case.get("metrics", {})) for case in cases]
    if all(activity):
        return f"all {len(cases)} cases failed before any observed model activity"
    return None


def checked_success(case):
    # Informational cases explicitly requiring manual review cannot establish correctness.
    recorded = evidence(case)
    categories = recorded.get("categories", case.get("categories", []))
    outcome_checks = recorded.get("outcome_checks", 0)
    return case["passed"] and outcome_checks > 0 and "answer_requires_manual_review" not in categories


# Per-case stall metrics recorded by `dial benchmark` (RunMetrics.stall). Null values and legacy
# cases without the object are unknown and are counted, never folded into zeros.
STALL_TIMES = ("first_tool_call_ms", "first_file_change_ms", "post_first_pass_ms")
STALL_COUNTS = ("text_only_unfinished", "silent_unfinished", "announced_not_taken", "duplicate_tool_calls")
STALL_SHARES = ("reasoning_token_share", "reasoning_byte_share", "reasoning_time_share", "repeated_shingle_share", "reasoning_recoveries_per_turn")
LOOP_KINDS = ("exact_cycle", "novelty_collapse", "paragraph_replay", "code_block", "statements", "header_run", "phrase", "other")


def stall_summary(cases):
    """Medians of per-case times/shares and totals of counts over the cases that recorded them."""
    recorded = [case["metrics"].get("stall") for case in cases.values()]
    present = [stall for stall in recorded if isinstance(stall, dict)]

    def known(name):
        values = [stall.get(name) for stall in present]
        values = [value for value in values if isinstance(value, (int, float)) and not isinstance(value, bool)]
        return values, len(recorded) - len(values)

    summary = {"cases": len(recorded), "recorded": len(present), "complete": sum(stall.get("complete") is True for stall in present)}
    for name in STALL_TIMES + STALL_SHARES:
        values, unknown = known(name)
        summary[name] = {"median": statistics.median(values) if values else None, "known": len(values), "unknown_or_none": unknown}
    for name in STALL_COUNTS:
        values, unknown = known(name)
        summary[name] = {"total": sum(values) if values else None, "known": len(values), "unknown": unknown}
    summary["lower_bound_duplicate_cases"] = sum(stall.get("duplicate_tool_calls_lower_bound") is True for stall in present)
    summary["loop_hits"] = {kind: sum(int((stall.get("loop_hits") or {}).get(kind) or 0) for stall in present) if present else None for kind in LOOP_KINDS}
    summary["reasoning_recoveries"] = sum(int(stall.get("reasoning_recoveries") or 0) for stall in present) if present else None
    shadows = [stall.get("shadow_novelty") for stall in present if isinstance(stall.get("shadow_novelty"), dict)]
    summary["shadow_novelty"] = None if not shadows else {
        "cases": len(shadows),
        "hits": sum(int(shadow.get("hits") or 0) for shadow in shadows),
        "after_hit_ms": sum(int(shadow.get("after_hit_ms") or 0) for shadow in shadows),
    }
    return summary


def totals(cases):
    successes = [case for case in cases.values() if checked_success(case)]
    elapsed = [case["metrics"]["elapsed_ms"] for case in successes]
    usage_complete = all(
        case["metrics"].get("token_usage_observed") is True
        and not case["metrics"].get("token_usage_incomplete", False)
        for case in cases.values()
    )
    prompt_tokens = sum(case["metrics"]["prompt_tokens"] for case in cases.values()) if usage_complete else None
    output_tokens = sum(case["metrics"]["output_tokens"] for case in cases.values()) if usage_complete else None
    total_tokens = (prompt_tokens + output_tokens) if usage_complete else None
    requests_vals = [case["metrics"].get("requests") for case in cases.values()]
    requests = sum(requests_vals) if all(type(v) is int and v >= 0 for v in requests_vals) else None
    cost_vals = [
        case["metrics"].get("observed_cost_usd")
        for case in cases.values()
        if usage_complete and case["metrics"].get("observed_cost_complete") is True
    ]
    observed_cost_usd = (
        sum(cost_vals)
        if len(cost_vals) == len(cases) and all(isinstance(v, (int, float)) and not isinstance(v, bool) and v >= 0 for v in cost_vals)
        else None
    )
    false_vals = [evidence(case).get("false_completion") for case in cases.values()]
    false_completions = sum(int(v) for v in false_vals) if all(type(v) is bool for v in false_vals) else None
    elapsed_ms = sum(case["metrics"]["elapsed_ms"] for case in cases.values())
    return {
        "checked_successes": len(successes),
        "total_cases": len(cases),
        "successful_case_median_ms": statistics.median(elapsed) if elapsed else None,
        "elapsed_ms": elapsed_ms,
        "tokens": total_tokens,
        "prompt_tokens": prompt_tokens,
        "output_tokens": output_tokens,
        "requests": requests,
        "tool_calls": sum(case["metrics"]["tool_calls"] for case in cases.values()),
        "tool_errors": sum(case["metrics"]["tool_errors"] for case in cases.values()),
        "observed_cost_usd": observed_cost_usd,
        "cost_per_success_usd": (observed_cost_usd / len(successes)) if observed_cost_usd is not None and successes else None,
        "tokens_per_success": (total_tokens / len(successes)) if total_tokens is not None and successes else None,
        "false_completions": false_completions,
        "stall": stall_summary(cases),
    }


DEFAULT_BUDGETS = {
    "tokens": {"warn_pct": 3.0, "block_pct": 8.0},
    "prompt_tokens": {"warn_pct": 3.0, "block_pct": 8.0},
    "output_tokens": {"warn_pct": 5.0, "block_pct": 10.0},
    "cost_per_success_usd": {"warn_pct": 5.0, "block_pct": 10.0},
    "elapsed_ms": {"warn_pct": 5.0, "block_pct": 10.0},
    "requests": {"warn_pct": 5.0, "block_pct": 10.0},
    "tool_calls": {"warn_pct": 5.0, "block_pct": 10.0},
    "system_bytes": {"warn_pct": 1.0, "block_pct": 3.0},
    "false_completions": {"max_increase": 0},
}

ATTRIBUTION_FIELDS = (
    "system_bytes",
    "tool_schema_bytes",
    "history_bytes",
    "request_tail_bytes",
    "stable_message_bytes",
    "changed_message_bytes",
    "completion_nudges",
    "incomplete_stops",
    "full_builds",
    "questions_before_investigation",
    "delivered_answer_bytes",
)


def _case_projection_totals(case):
    efficiency = case.get("metrics", {}).get("efficiency")
    if not isinstance(efficiency, dict):
        return {}
    turns = efficiency.get("turns")
    if not isinstance(turns, list) or not turns:
        return {}
    projections = []
    for turn in turns:
        report = turn.get("report") if isinstance(turn, dict) else None
        proj = report.get("projection_bytes") if isinstance(report, dict) else None
        if isinstance(proj, dict):
            projections.append(proj)
    if not projections:
        return {}
    result = {}
    for field in ATTRIBUTION_FIELDS:
        values = [p.get(field) for p in projections]
        if all(type(v) is int and v >= 0 for v in values):
            result[field] = sum(values)
    return result


def attribution_summary(before_cases, after_cases):
    """Aggregate per-component byte/event attribution deltas across all paired cases."""
    before_proj = {key: _case_projection_totals(case) for key, case in before_cases.items()}
    after_proj = {key: _case_projection_totals(case) for key, case in after_cases.items()}
    components = {}
    for field in ATTRIBUTION_FIELDS:
        if all(field in before_proj[key] and field in after_proj[key] for key in before_cases):
            b_val = sum(before_proj[key][field] for key in before_cases)
            a_val = sum(after_proj[key][field] for key in after_cases)
            delta = a_val - b_val
            pct = (delta / b_val * 100.0) if b_val > 0 else (0.0 if delta == 0 else None)
            components[field] = {"baseline": b_val, "candidate": a_val, "delta": delta, "delta_pct": round(pct, 2) if pct is not None else None}
        else:
            components[field] = None
    return components


def _first_case_divergence(case_id, before_case, after_case):
    """Identify the earliest observable behavioral divergence between baseline and candidate."""
    b_m, a_m = before_case["metrics"], after_case["metrics"]
    b_turns = ((b_m.get("efficiency") or {}).get("turns") or [])
    a_turns = ((a_m.get("efficiency") or {}).get("turns") or [])
    for idx, (bt, at) in enumerate(zip(b_turns, a_turns), 1):
        bp = ((bt.get("report") or {}).get("projection_bytes") or {})
        ap = ((at.get("report") or {}).get("projection_bytes") or {})
        b_reqs = bp.get("prepared_requests") or []
        a_reqs = ap.get("prepared_requests") or []
        for req_idx, (br, ar) in enumerate(zip(b_reqs, a_reqs), 1):
            for field in ("system_bytes", "tool_schema_bytes", "history_bytes", "request_tail_bytes"):
                bv, av = br.get(field), ar.get(field)
                if type(bv) is int and type(av) is int and av != bv:
                    return {
                        "case": case_id,
                        "turn": idx,
                        "request": req_idx,
                        "signal": field,
                        "baseline": bv,
                        "candidate": av,
                        "delta": av - bv,
                    }
        if len(b_reqs) != len(a_reqs) and (b_reqs or a_reqs):
            return {
                "case": case_id,
                "turn": idx,
                "request": min(len(b_reqs), len(a_reqs)) + 1,
                "signal": "request_count",
                "baseline": len(b_reqs),
                "candidate": len(a_reqs),
                "delta": len(a_reqs) - len(b_reqs),
            }
        for counter in ("completion_nudges", "incomplete_stops", "full_builds"):
            bv, av = bp.get(counter), ap.get(counter)
            if type(bv) is int and type(av) is int and av != bv:
                return {
                    "case": case_id,
                    "turn": idx,
                    "request": None,
                    "signal": counter,
                    "baseline": bv,
                    "candidate": av,
                    "delta": av - bv,
                }
    for metric in ("requests", "tool_calls", "tool_errors"):
        bv, av = b_m.get(metric), a_m.get(metric)
        if type(bv) is int and type(av) is int and av != bv:
            return {
                "case": case_id,
                "turn": None,
                "request": None,
                "signal": metric,
                "baseline": bv,
                "candidate": av,
                "delta": av - bv,
            }
    if checked_success(before_case) != checked_success(after_case):
        return {
            "case": case_id,
            "turn": None,
            "request": None,
            "signal": "checked_success",
            "baseline": checked_success(before_case),
            "candidate": checked_success(after_case),
            "delta": int(checked_success(after_case)) - int(checked_success(before_case)),
        }
    return None


def metric_delta(baseline_val, candidate_val):
    if baseline_val is None or candidate_val is None:
        return {"baseline": baseline_val, "candidate": candidate_val, "delta": None, "ratio": None, "delta_pct": None}
    delta = candidate_val - baseline_val
    ratio = (candidate_val / baseline_val) if baseline_val > 0 else (1.0 if candidate_val == 0 else None)
    delta_pct = ((delta / baseline_val) * 100.0) if baseline_val > 0 else (0.0 if delta == 0 else None)
    return {
        "baseline": baseline_val,
        "candidate": candidate_val,
        "delta": delta,
        "ratio": round(ratio, 4) if ratio is not None else None,
        "delta_pct": round(delta_pct, 2) if delta_pct is not None else None,
    }


def evaluate_budgets(baseline_metrics, candidate_metrics, budgets, *, extra_hard_violations=None, require_complete=False):
    """Evaluate relative/absolute regression budgets and return (deltas, warnings, violations, unknown_gated)."""
    deltas = {}
    warnings = []
    violations = list(extra_hard_violations or [])
    unknown_gated = []
    if not budgets:
        return deltas, warnings, violations, unknown_gated
    for metric, spec in budgets.items():
        b_val = baseline_metrics.get(metric)
        a_val = candidate_metrics.get(metric)
        entry = metric_delta(b_val, a_val)
        deltas[metric] = entry
        if b_val is None or a_val is None:
            if require_complete and metric != "system_bytes":
                unknown_gated.append(metric)
            continue
        if "max_increase" in spec:
            max_inc = spec["max_increase"]
            if entry["delta"] > max_inc:
                violations.append({
                    "metric": metric,
                    "baseline": b_val,
                    "candidate": a_val,
                    "delta": entry["delta"],
                    "limit": f"+{max_inc}",
                })
            continue
        delta_pct = entry["delta_pct"]
        if delta_pct is None:
            if a_val > b_val:
                violations.append({
                    "metric": metric,
                    "baseline": b_val,
                    "candidate": a_val,
                    "delta": entry["delta"],
                    "delta_pct": None,
                    "limit": f"+{spec.get('block_pct')}%",
                })
            continue
        block_pct = spec.get("block_pct")
        warn_pct = spec.get("warn_pct")
        if block_pct is not None and delta_pct > block_pct:
            violations.append({
                "metric": metric,
                "baseline": b_val,
                "candidate": a_val,
                "delta": entry["delta"],
                "delta_pct": delta_pct,
                "limit": f"+{block_pct}%",
            })
        elif warn_pct is not None and delta_pct > warn_pct:
            warnings.append({
                "metric": metric,
                "baseline": b_val,
                "candidate": a_val,
                "delta": entry["delta"],
                "delta_pct": delta_pct,
                "limit": f"+{warn_pct}%",
            })
    return deltas, warnings, violations, unknown_gated


def load_budgets(spec):
    if spec is None or spec == "default":
        return copy.deepcopy(DEFAULT_BUDGETS)
    if spec in ("none", "off", False):
        return {}
    if isinstance(spec, dict):
        return spec
    data = json.loads(Path(spec).read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise ValueError("budget file must contain a JSON object")
    return data


def compare(
    baseline,
    candidate,
    baseline_configuration=None,
    candidate_configuration=None,
    *,
    budgets="default",
    require_identity=False,
    require_complete_usage=False,
):
    baseline = direct_report(baseline, baseline_configuration)
    candidate = direct_report(candidate, candidate_configuration)
    for name, report in (("baseline", baseline), ("candidate", candidate)):
        reason = invalid_reason(report)
        if reason:
            raise ValueError(f"{name} report is an invalid run and cannot be compared: {reason}")
    contracts = [run_contract(report) if report.get("contract") is not None else None
                 for report in (baseline, candidate)]
    if all(contract is not None for contract in contracts):
        if any(contracts[0][field] != contracts[1][field]
               for field in ("schema_version", "suite_sha256", "source_sha256")):
            raise ValueError("run contracts must have identical schema, suite and source identities")
        run_identity = "matched"
    else:
        run_identity = "legacy_unknown"
    before, after = indexed(baseline), indexed(candidate)
    if baseline["suite"] != candidate["suite"] or before.keys() != after.keys():
        raise ValueError("reports must contain the same suite and case IDs")
    if any(before[key]["checks_total"] != after[key]["checks_total"] or evidence(before[key]).get("outcome_checks") != evidence(after[key]).get("outcome_checks") or evidence(before[key]).get("contract_sha256") != evidence(after[key]).get("contract_sha256") or evidence(before[key]).get("categories", before[key].get("categories", [])) != evidence(after[key]).get("categories", after[key].get("categories", [])) for key in before):
        raise ValueError("case verification contracts differ")
    regressions = [key for key in before if checked_success(before[key]) and not checked_success(after[key])]
    gains = [key for key in before if not checked_success(before[key]) and checked_success(after[key])]
    matched = [key for key in before if checked_success(before[key]) and checked_success(after[key])]
    before_ms = sum(before[key]["metrics"]["elapsed_ms"] for key in matched)
    after_ms = sum(after[key]["metrics"]["elapsed_ms"] for key in matched)

    before_totals = totals(before)
    after_totals = totals(after)
    attribution = attribution_summary(before, after)
    sys_attr = attribution.get("system_bytes")
    budget_baseline = dict(before_totals, system_bytes=sys_attr["baseline"] if sys_attr else None)
    budget_candidate = dict(after_totals, system_bytes=sys_attr["candidate"] if sys_attr else None)

    false_completion_increases = [
        key for key in before
        if evidence(before[key]).get("false_completion") is False
        and evidence(after[key]).get("false_completion") is True
    ]
    extra_violations = [
        {"metric": "false_completions", "case": key, "baseline": False, "candidate": True, "limit": "+0"}
        for key in false_completion_increases
    ]
    active_budgets = load_budgets(budgets)
    efficiency, budget_warnings, budget_violations, unknown_gated = evaluate_budgets(
        budget_baseline,
        budget_candidate,
        active_budgets,
        extra_hard_violations=extra_violations,
        require_complete=require_complete_usage,
    )
    # Deduplicate aggregate false_completions violation if per-case already recorded it.
    if false_completion_increases:
        budget_violations = [
            v for v in budget_violations
            if not (v.get("metric") == "false_completions" and "case" not in v)
        ]

    correctness_nonregressing = not regressions if any(checked_success(case) for case in before.values()) else None
    inconclusive_reasons = []
    if correctness_nonregressing is None:
        inconclusive_reasons.append("no baseline checked successes")
    if require_identity and run_identity != "matched":
        inconclusive_reasons.append("run_identity is legacy_unknown")
    if unknown_gated:
        inconclusive_reasons.append("incomplete metrics for gated fields: " + ", ".join(unknown_gated))

    if regressions or budget_violations:
        verdict = "regression"
    elif inconclusive_reasons:
        verdict = "inconclusive"
    else:
        verdict = "pass"

    divergences = [d for d in (_first_case_divergence(key, before[key], after[key]) for key in before) if d is not None]

    return {
        "kind": "benchmark-report-comparison",
        "suite": baseline["suite"],
        "run_identity": run_identity,
        "baseline_run_contract": contracts[0],
        "candidate_run_contract": contracts[1],
        "baseline_build": baseline.get("execution_build"),
        "candidate_build": candidate.get("execution_build"),
        "baseline": before_totals,
        "candidate": after_totals,
        "regressed_cases": regressions,
        "gained_cases": gains,
        "matched_successful_cases": matched,
        "matched_success_latency_ratio": after_ms / before_ms if before_ms else None,
        "correctness_nonregressing": correctness_nonregressing,
        "efficiency": efficiency,
        "attribution": attribution,
        "first_divergences": divergences,
        "budget_warnings": budget_warnings,
        "budget_violations": budget_violations,
        "inconclusive_reasons": inconclusive_reasons,
        "verdict": verdict,
        "limitations": "Uses recorded checks, not new proof. Legacy reports without outcome-check metadata remain readable but cannot establish checked coding success. Use identical fixture versions, models and declared verifiers; compare real-model runs separately from scripted runs. Unknown token usage is null, not free. Metric-only and manually reviewed checks do not establish model quality.",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--baseline-configuration", help="Configuration name in the baseline machine report")
    parser.add_argument("--candidate-configuration", help="Configuration name in the candidate machine report")
    parser.add_argument("--budget", default="default",
                        help="Budget spec: 'default', 'none', or path to a JSON budget file")
    parser.add_argument("--require-identity", action="store_true",
                        help="Mark verdict inconclusive when version-1 run contracts are missing")
    parser.add_argument("--require-complete-usage", action="store_true",
                        help="Mark verdict inconclusive when gated token/cost/request metrics are unknown")
    args = parser.parse_args()
    try:
        report = compare(
            json.loads(args.baseline.read_text()),
            json.loads(args.candidate.read_text()),
            args.baseline_configuration,
            args.candidate_configuration,
            budgets=args.budget,
            require_identity=args.require_identity,
            require_complete_usage=args.require_complete_usage,
        )
    except (ValueError, KeyError, TypeError, OSError) as error:
        parser.error(str(error))
    text = json.dumps(report, indent=2) + "\n"
    if args.output:
        args.output.write_text(text)
    print(text, end="")
    if report["verdict"] == "inconclusive":
        return 3
    return 0 if report["verdict"] == "pass" else 1


if __name__ == "__main__":
    raise SystemExit(main())
