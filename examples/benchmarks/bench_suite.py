#!/usr/bin/env python3
"""Run the existing benchmark suites against one Dial build and write one merged report.

This orchestrates existing owners; it does not grade anything itself:
- `local`      `dial benchmark local-tasks.toml` with the selected profile.
- `efficiency` `dial benchmark efficiency.toml` with the selected profile.
- `headline`   the `make bench-headline` contract (local-tasks with HEADLINE_PROFILES). When it
               would repeat the `local` command exactly, the `local` result is reused, not rerun.
- `harbor`     opt-in (`--harbor`): the retained Harbor site's `dial_harbor.py` adapter against a
               Linux arm64 build of this tree. It uses a Claude subscription grant.

Comparisons reuse `compare.py`; Harbor trial diagnostics reuse `harbor_diagnostics.py`. Missing
values stay `null` in JSON and `unknown` in Markdown, never zero.
"""
import argparse
import csv
import datetime
import hashlib
import json
import os
import re
import shlex
import shutil
import statistics
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path.insert(0, str(HERE))

import bench_targets  # noqa: E402
import compare  # noqa: E402

SCHEMA_VERSION = 1
DEFAULT_SUITES = ("local", "efficiency", "headline")
SUITE_FILES = {
    "local": "examples/benchmarks/local-tasks.toml",
    "efficiency": "examples/benchmarks/efficiency.toml",
    "headline": "examples/benchmarks/local-tasks.toml",
}
DEFAULT_PROFILE = "examples/benchmarks/local-tasks-profiles.toml"
PLACEHOLDER = "REPLACE_WITH_LOADED_MODEL_ID"
HARBOR_MODEL = "anthropic/claude-sonnet-4-6"
HARBOR_COMMAND = "harbor run --config {config}"
ELF_AARCH64 = 0xB7
TOKEN_METRICS = ("prompt_tokens", "cached_tokens", "output_tokens", "reasoning_tokens")


class SuiteError(Exception):
    """A requested suite cannot run; the reason is recorded, never swallowed."""


# ---------------------------------------------------------------- identity


def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def parse_version(text):
    """`dial 0.4.4 (d48179dca3ff; dirty=true)` -> fields; anything unparsed stays None."""
    match = re.search(r"dial\s+(\S+)(?:\s+\(([0-9a-f]+|unknown)(?:;\s*dirty=(true|false|unknown))?\))?", text or "")
    if not match:
        return {"version": None, "revision": None, "dirty": None}
    dirty = {"true": True, "false": False}.get(match.group(3))
    return {"version": match.group(1), "revision": match.group(2), "dirty": dirty}


def binary_identity(path):
    identity = {"path": str(path) if path else None, "sha256": None, "version": None,
                "revision": None, "dirty": None, "version_output": None}
    if not path or not Path(path).is_file():
        identity["error"] = "binary not found"
        return identity
    identity["sha256"] = sha256_file(path)
    try:
        output = subprocess.run([str(path), "--version"], capture_output=True, text=True, timeout=30)
        identity["version_output"] = (output.stdout or output.stderr).strip() or None
        identity.update(parse_version(identity["version_output"]))
    except (OSError, subprocess.SubprocessError) as error:
        identity["error"] = f"--version failed: {error}"
    return identity


def git(*args):
    try:
        result = subprocess.run(["git", "-C", str(ROOT), *args], capture_output=True, text=True, timeout=30)
    except (OSError, subprocess.SubprocessError):
        return None
    return result.stdout.strip() if result.returncode == 0 else None


def checkout_identity():
    status = git("status", "--porcelain", "--untracked-files=no")
    dirty = None if status is None else bool(status)
    worktree_sha256 = None
    if dirty:
        diff = git("diff", "HEAD")
        if diff is not None:
            worktree_sha256 = hashlib.sha256(diff.encode("utf-8")).hexdigest()
    return {"root": str(ROOT), "branch": git("branch", "--show-current"), "commit": git("rev-parse", "HEAD"),
            "dirty": dirty, "worktree_sha256": worktree_sha256}


def elf_is_linux_aarch64(path):
    try:
        with open(path, "rb") as handle:
            header = handle.read(20)
    except OSError:
        return False
    return (len(header) == 20 and header[:4] == b"\x7fELF" and header[4] == 2
            and int.from_bytes(header[18:20], "little") == ELF_AARCH64)


# ---------------------------------------------------------------- profiles


def profile_fields(text):
    """Small line-based reader: Python 3.9 has no tomllib and the profile shape is fixed."""
    section, machine, models = None, {}, []
    for raw in text.splitlines():
        line = raw.split("#", 1)[0].strip()
        if line.startswith("["):
            section = line.strip("[]").strip()
            continue
        match = re.match(r'([A-Za-z_]+)\s*=\s*(.+)$', line)
        if not match:
            continue
        key, value = match.group(1), match.group(2).strip()
        if section == "machine":
            machine[key] = value
        elif section == "configurations" and key == "model":
            models.append(value.strip('"'))
    return {"allow_remote": machine.get("allow_remote", "false") == "true",
            "repetitions": int(machine["repetitions"]) if machine.get("repetitions", "").isdigit() else None,
            "models": models}


def render_profile(text, model=None, reps=None):
    if model:
        text = re.sub(r'(?m)^(\s*model\s*=\s*)"[^"]*"', lambda m: f'{m.group(1)}{json.dumps(model)}', text)
    if reps is not None:
        text, count = re.subn(r"(?m)^(\s*repetitions\s*=\s*)\d+", lambda m: f"{m.group(1)}{reps}", text, count=1)
        if not count:
            text = re.sub(r"(?m)^\[machine\]\s*$", f"[machine]\nrepetitions = {reps}", text, count=1)
    return text


def loaded_lm_studio_models(url, timeout=3):
    with urllib.request.urlopen(url.rstrip("/") + "/api/v0/models", timeout=timeout) as response:
        payload = json.loads(response.read())
    return [entry["id"] for entry in payload.get("data", [])
            if entry.get("state") == "loaded" and entry.get("type") in ("llm", "vlm")]


def resolve_model(args, notes):
    if args.model:
        return args.model
    try:
        loaded = loaded_lm_studio_models(args.lmstudio_url)
    except Exception as error:  # noqa: BLE001 - any failure leaves the model unresolved
        notes.append(f"LM Studio model lookup failed at {args.lmstudio_url}: {error}")
        return None
    if len(loaded) == 1:
        notes.append(f"model resolved from the single loaded LM Studio model: {loaded[0]}")
        return loaded[0]
    notes.append("set MODEL: LM Studio has " + (f"{len(loaded)} loaded models ({', '.join(loaded)})" if loaded else "no loaded model"))
    return None


# ---------------------------------------------------------------- summaries


def _known_sum(values):
    return sum(values) if values and all(value is not None for value in values) else None


def _ratio(numerator, denominator):
    return numerator / denominator if numerator is not None and denominator else None


def _int(value):
    return value if type(value) is int else None


def _flag(value):
    return int(value) if isinstance(value, bool) else None


def report_configurations(payload):
    """Return [(name, model, provider, wall_ms, report)] from a direct or machine report."""
    report = payload.get("report", payload) if isinstance(payload, dict) else None
    if not isinstance(report, dict):
        raise ValueError("expected a benchmark report object")
    machine = report.get("machine_benchmark", report)
    if isinstance(machine, dict) and isinstance(machine.get("configurations"), list):
        result = []
        for entry in machine["configurations"]:
            configuration = entry.get("configuration") or {}
            result.append((configuration.get("name"), configuration.get("model"), configuration.get("provider"),
                           _int(entry.get("wall_time_ms")), entry.get("report") or {}))
        return result
    return [(None, None, None, None, report)]


def summarize_cases(report):
    cases = report.get("cases") if isinstance(report.get("cases"), list) else []
    metrics = [case.get("metrics") if isinstance(case.get("metrics"), dict) else {} for case in cases]
    outcome_checked = [case for case in cases if (case.get("evidence") or {}).get("outcome_checks", 0) > 0]
    successes = [case for case in cases if isinstance(case.get("passed"), bool) and compare.checked_success(case)]
    completion = []
    for metric in metrics:
        if "agent_succeeded" in metric or "last_turn_completed" in metric:
            completion.append(bool(metric.get("agent_succeeded")) and metric.get("last_turn_completed") is not False
                              and not metric.get("agent_error"))
    elapsed = [_int(metric.get("elapsed_ms")) for metric in metrics]
    usage_known = [metric.get("token_usage_observed") is True and not metric.get("token_usage_incomplete", False)
                   for metric in metrics]
    tokens = [(_int(m.get("prompt_tokens")) or 0) + (_int(m.get("output_tokens")) or 0) if known else None
              for m, known in zip(metrics, usage_known)]
    try:
        invalid = compare.invalid_reason(report)
    except ValueError as error:
        invalid = f"unreadable report: {error}"
    return {
        "cases": len(cases),
        "outcome_checked_cases": len(outcome_checked),
        "checked_successes": len(successes),
        "correctness": _ratio(len(successes), len(outcome_checked)),
        "completed_cases": sum(completion) if completion else None,
        "completion_known_cases": len(completion),
        "completion": _ratio(sum(completion), len(completion)) if len(completion) == len(cases) else None,
        "elapsed_ms_total": _known_sum(elapsed),
        "elapsed_ms_median": statistics.median(elapsed) if elapsed and None not in elapsed else None,
        "tokens": _known_sum(tokens),
        "tokens_known_cases": sum(usage_known),
        "tokens_known_total": sum(value for value in tokens if value is not None),
        **{key: _known_sum([_int(m.get(key)) if known else None for m, known in zip(metrics, usage_known)])
           for key in TOKEN_METRICS},
        "observed_cost_usd": _known_sum([m.get("observed_cost_usd") if m.get("observed_cost_complete") is True
                                         else None for m in metrics]),
        "false_completions": _known_sum([_flag((case.get("evidence") or {}).get("false_completion"))
                                         for case in cases]),
        "tool_contract_errors": _known_sum([_int(m.get("tool_contract_errors")) for m in metrics]),
        "compactions": _known_sum([_int(m.get("compactions")) for m in metrics]),
        "requests": _known_sum([_int(m.get("requests")) for m in metrics]),
        "tool_calls": _known_sum([_int(m.get("tool_calls")) for m in metrics]),
        "tool_errors": _known_sum([_int(m.get("tool_errors")) for m in metrics]),
        "invalid_run": invalid,
    }


def summarize_report(payload):
    configurations = []
    for name, model, provider, wall_ms, report in report_configurations(payload):
        build = report.get("execution_build") or {}
        configurations.append({"name": name, "model": model, "provider": provider, "suite": report.get("suite"),
                               "wall_time_ms": wall_ms, "execution_build": build or None,
                               "metrics": summarize_cases(report)})
    return configurations


def summarize_harbor_job(job_dir):
    trials, rows = sorted(Path(job_dir).glob("*/result.json")), []
    for path in trials:
        try:
            record = json.loads(path.read_text())
        except (OSError, ValueError) as error:
            rows.append({"trial": path.parent.name, "error": f"unreadable result.json: {error}"})
            continue
        agent = record.get("agent_result") or {}
        meta = agent.get("metadata") or {}
        reward = ((record.get("verifier_result") or {}).get("rewards") or {}).get("reward")
        pair = (agent.get("n_input_tokens"), agent.get("n_output_tokens"))
        usage_complete = meta.get("usage_complete") is True and all(isinstance(v, int) for v in pair) and any(pair)
        cost_usd = agent.get("cost_usd")
        if not (isinstance(cost_usd, (int, float)) and not isinstance(cost_usd, bool) and cost_usd >= 0):
            cost_usd = None
        rows.append({
            "trial": path.parent.name,
            "task": str(record.get("task_name") or path.parent.name.split("__")[0]).split("/")[-1],
            "reward": reward, "exception": (record.get("exception_info") or {}).get("exception_type"),
            "elapsed_sec": meta.get("elapsed_sec"), "requests": meta.get("requests"),
            "input_tokens": pair[0] if usage_complete else None,
            "output_tokens": pair[1] if usage_complete else None,
            "tokens": sum(pair) if usage_complete else None,
            "cost_usd": cost_usd,
            "tool_calls": meta.get("tool_calls"), "tool_errors": meta.get("tool_errors"),
            "completed": meta.get("exit_code") == 0 if "exit_code" in meta else None,
        })
    scored = [row for row in rows if row.get("reward") in (0, 1, 0.0, 1.0)]
    passed = [row for row in scored if row["reward"] == 1]
    completion = [row.get("completed") for row in rows]

    def total(field):
        return _known_sum([row.get(field) for row in rows]) if rows else None

    total_tokens = total("tokens")
    total_cost = total("cost_usd")
    metrics = {
        "cases": len(rows), "outcome_checked_cases": len(scored), "checked_successes": len(passed),
        "correctness": _ratio(len(passed), len(scored)),
        "completed_cases": sum(completion) if rows and None not in completion else None,
        "completion_known_cases": sum(value is not None for value in completion),
        "completion": _ratio(sum(completion), len(completion)) if rows and None not in completion else None,
        "elapsed_ms_total": None if total("elapsed_sec") is None else round(total("elapsed_sec") * 1000),
        "elapsed_ms_median": None,
        "tokens": total_tokens, "tokens_known_cases": sum(row.get("tokens") is not None for row in rows),
        "tokens_known_total": sum(row["tokens"] for row in rows if row.get("tokens") is not None),
        "prompt_tokens": total("input_tokens"),
        "output_tokens": total("output_tokens"),
        "observed_cost_usd": total_cost,
        "cost_per_success_usd": _ratio(total_cost, len(passed)) if passed else None,
        "tokens_per_success": _ratio(total_tokens, len(passed)) if passed else None,
        "requests": total("requests"), "tool_calls": total("tool_calls"), "tool_errors": total("tool_errors"),
        "invalid_run": None if rows else "no Harbor trial results",
        "exceptions": sum(bool(row.get("exception")) for row in rows),
    }
    seconds = [row["elapsed_sec"] for row in rows if isinstance(row.get("elapsed_sec"), (int, float))]
    if rows and len(seconds) == len(rows):
        metrics["elapsed_ms_median"] = round(statistics.median(seconds) * 1000)
    return [{"name": "harbor", "model": HARBOR_MODEL, "provider": "anthropic", "suite": "harbor",
             "wall_time_ms": None, "execution_build": None, "metrics": metrics, "trials": rows}]


def flatten_metrics(value, prefix=""):
    """Nested case metrics -> {"stall.model_ms": 12}. A list becomes its length; report.json keeps the items."""
    flat = {}
    for key, item in value.items():
        name = prefix + str(key)
        if isinstance(item, dict):
            flat.update(flatten_metrics(item, name + "."))
        elif isinstance(item, list):
            flat[name + ".count"] = len(item)
        else:
            flat[name] = item
    return flat


def case_rows(suite_name, payload):
    """One flat row per case attempt with every recorded metric. An unreported value stays blank, never zero."""
    rows = []
    for name, model, provider, _, report in report_configurations(payload):
        build = report.get("execution_build") or {}
        for case in report.get("cases") or []:
            attempt, separator, case_id = str(case.get("id")).partition(":")
            repeated = bool(separator) and attempt.isdigit()
            metrics = dict(case.get("metrics") or {})
            if metrics.get("token_usage_observed") is not True:
                metrics.update({key: None for key in TOKEN_METRICS if key in metrics})
            rows.append({
                "suite": suite_name, "configuration": name, "provider": provider, "model": model,
                "dial_version": build.get("version"), "dial_revision": build.get("revision"),
                "case": case_id if repeated else case.get("id"), "repetition": int(attempt) + 1 if repeated else None,
                "passed": case.get("passed"), "checks_passed": case.get("checks_passed"),
                "checks_total": case.get("checks_total"),
                "false_completion": (case.get("evidence") or {}).get("false_completion"),
                **flatten_metrics(metrics)})
    return rows


def write_metrics_csv(path, rows):
    columns = list(dict.fromkeys(column for row in rows for column in row))
    with open(path, "w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, columns, restval="")
        writer.writeheader()
        for row in rows:
            writer.writerow({key: str(value).lower() if isinstance(value, bool) else value for key, value in row.items()})


# ---------------------------------------------------------------- baseline


def load_baseline(path):
    """A previous suite directory/summary.json, or a single `dial benchmark` report."""
    if not path:
        return None
    path = Path(path)
    summary = path / "summary.json" if path.is_dir() else path
    payload = json.loads(summary.read_text())
    if payload.get("kind") == "dial-bench-suite":
        return {"kind": "suite", "path": str(summary), "summary": payload, "root": summary.parent}
    return {"kind": "report", "path": str(path), "payload": payload}


def _baseline_report(baseline, name):
    if baseline["kind"] == "report":
        return baseline["payload"]
    entry = next((suite for suite in baseline["summary"].get("suites", []) if suite.get("name") == name), None)
    if not entry or not entry.get("report"):
        return None
    return json.loads((baseline["root"] / entry["report"]).read_text())


def compare_suite(baseline, name, report_payload, configurations, *, budgets="default",
                  require_identity=False, require_complete_usage=False):
    if baseline is None:
        return None
    try:
        before = _baseline_report(baseline, name)
    except (OSError, ValueError) as error:
        return {"status": "unavailable", "reason": f"baseline report unreadable: {error}"}
    if before is None:
        return {"status": "unavailable", "reason": f"baseline has no {name} report"}
    try:
        old = {config[0]: config for config in report_configurations(before)}
        if baseline["kind"] == "report" and old and next(iter(old.values()))[4].get("suite") != configurations[0].get("suite"):
            return {"status": "not_comparable", "reason": "baseline report is a different suite"}
        results = []
        for config in configurations:
            pair = (None, None)
            if len(old) > 1 or len(configurations) > 1:
                if config["name"] not in old:
                    results.append({"configuration": config["name"], "status": "not_comparable",
                                    "reason": "configuration absent from baseline"})
                    continue
                pair = (config["name"], config["name"])
            result = compare.compare(
                before, report_payload, *pair,
                budgets=budgets,
                require_identity=require_identity,
                require_complete_usage=require_complete_usage,
            )
            results.append({"configuration": config["name"], "status": "compared",
                            "verdict": result["verdict"],
                            "correctness_nonregressing": result["correctness_nonregressing"],
                            "regressed_cases": result["regressed_cases"],
                            "gained_cases": result["gained_cases"],
                            "matched_success_latency_ratio": result["matched_success_latency_ratio"],
                            "run_identity": result["run_identity"],
                            "efficiency": result["efficiency"],
                            "budget_warnings": result["budget_warnings"],
                            "budget_violations": result["budget_violations"],
                            "inconclusive_reasons": result["inconclusive_reasons"],
                            "attribution": result["attribution"],
                            "first_divergences": result["first_divergences"],
                            "baseline": {k: result["baseline"][k] for k in ("checked_successes", "total_cases", "tokens", "output_tokens", "requests", "tool_calls", "tool_errors", "elapsed_ms")},
                            "candidate": {k: result["candidate"][k] for k in ("checked_successes", "total_cases", "tokens", "output_tokens", "requests", "tool_calls", "tool_errors", "elapsed_ms")},
                            "baseline_build": result["baseline_build"]})
        return {"status": "compared", "configurations": results}
    except (ValueError, KeyError, TypeError) as error:
        return {"status": "not_comparable", "reason": str(error)}


def _harbor_task_pass_rates(config):
    by_task = {}
    for row in config.get("trials", []):
        task = row.get("task")
        if task is None:
            continue
        by_task.setdefault(task, []).append(row)
    rates = {}
    for task, trials in by_task.items():
        scored = [row for row in trials if row.get("reward") in (0, 1, 0.0, 1.0)]
        passed = sum(1 for row in scored if row["reward"] == 1)
        rates[task] = {"trials": len(trials), "scored": len(scored), "passed": passed,
                       "rate": (passed / len(scored)) if scored else None}
    return rates


def compare_harbor(baseline, configurations, *, budgets="default", require_complete_usage=False):
    if baseline is None:
        return None
    if baseline["kind"] != "suite":
        return {"status": "not_comparable", "reason": "baseline is a single dial benchmark report"}
    entry = next((suite for suite in baseline["summary"].get("suites", []) if suite.get("name") == "harbor"), None)
    old = (entry or {}).get("configurations") or []
    if not old:
        return {"status": "unavailable", "reason": "baseline has no Harbor result"}
    before, after = old[0], configurations[0]
    before_tasks = _harbor_task_pass_rates(before)
    after_tasks = _harbor_task_pass_rates(after)
    if set(before_tasks) != set(after_tasks) or not before_tasks:
        return {"status": "not_comparable", "reason": "Harbor task sets differ"}

    regressed_cases = []
    gained_cases = []
    per_task = {}
    for task in sorted(before_tasks):
        b_info, a_info = before_tasks[task], after_tasks[task]
        b_rate, a_rate = b_info["rate"], a_info["rate"]
        per_task[task] = {"baseline": b_info, "candidate": a_info}
        if b_rate is not None and a_rate is not None:
            if b_rate > 0 and a_rate < b_rate:
                regressed_cases.append(task)
            elif a_rate > b_rate:
                gained_cases.append(task)
        elif b_rate is not None and b_rate > 0 and a_rate is None:
            regressed_cases.append(task)

    fields = ("checked_successes", "outcome_checked_cases", "elapsed_ms_total", "tokens",
              "prompt_tokens", "output_tokens", "requests", "tool_calls", "tool_errors",
              "observed_cost_usd", "cost_per_success_usd")
    b_metrics = {k: before["metrics"].get(k) for k in fields}
    a_metrics = {k: after["metrics"].get(k) for k in fields}
    budget_base = dict(b_metrics, elapsed_ms=b_metrics.get("elapsed_ms_total"))
    budget_cand = dict(a_metrics, elapsed_ms=a_metrics.get("elapsed_ms_total"))
    active_budgets = compare.load_budgets(budgets)
    efficiency, budget_warnings, budget_violations, unknown_gated = compare.evaluate_budgets(
        budget_base, budget_cand, active_budgets, require_complete=require_complete_usage,
    )

    has_baseline_success = bool(before["metrics"].get("checked_successes"))
    correctness_nonregressing = (not regressed_cases) if has_baseline_success else None
    inconclusive_reasons = []
    if correctness_nonregressing is None:
        inconclusive_reasons.append("no baseline checked successes")
    if unknown_gated:
        inconclusive_reasons.append("incomplete metrics for gated fields: " + ", ".join(unknown_gated))

    if regressed_cases or budget_violations:
        verdict = "regression"
    elif inconclusive_reasons:
        verdict = "inconclusive"
    else:
        verdict = "pass"

    return {"status": "compared", "verdict": verdict,
            "baseline": b_metrics, "candidate": a_metrics,
            "regressed_cases": regressed_cases, "gained_cases": gained_cases,
            "per_task": per_task,
            "efficiency": efficiency,
            "budget_warnings": budget_warnings,
            "budget_violations": budget_violations,
            "inconclusive_reasons": inconclusive_reasons,
            "correctness_nonregressing": correctness_nonregressing}


# ---------------------------------------------------------------- merge + render


def _comparison_entries(suite):
    comp = suite.get("baseline_comparison")
    if not comp:
        return []
    return comp.get("configurations") or [comp]


def total_suites(suites):
    """Totals over every measured case. A reused suite is the same run as its twin, so it counts once."""
    counted = [suite for suite in suites if suite["status"] != "reused"]
    metrics = [config.get("metrics") or {} for suite in counted for config in suite.get("configurations") or []]

    def total(key):
        return _known_sum([entry.get(key) for entry in metrics])

    cases, scored, passed = total("cases"), total("outcome_checked_cases"), total("checked_successes")
    return {
        "cases": cases, "passed": passed,
        "failed": None if None in (scored, passed) else scored - passed,
        "unscored": None if None in (cases, scored) else cases - scored,
        "elapsed_ms": total("elapsed_ms_total"), "tokens": total("tokens"),
        "tokens_known_total": total("tokens_known_total"), "tokens_known_cases": total("tokens_known_cases"),
        "requests": total("requests"),
        "unmeasured_suites": [suite["name"] for suite in counted
                              if suite["status"] in ("failed", "skipped") and not suite.get("configurations")],
    }


def merge_summary(context, suites):
    """Pure merge of run context and per-suite results into the summary.json payload."""
    models = sorted({config.get("model") for suite in suites for config in suite.get("configurations") or []
                     if config.get("model")} | set(context.get("profile_models") or []))
    failed = [suite["name"] for suite in suites if suite["status"] in ("failed", "skipped")]
    require_baseline = bool(context.get("require_baseline"))
    missing_baseline = require_baseline and not context.get("baseline")
    regressions = [suite["name"] for suite in suites
                   if any(entry.get("correctness_nonregressing") is False or entry.get("verdict") == "regression"
                          for entry in _comparison_entries(suite))]
    efficiency_regressions = [suite["name"] for suite in suites
                              if any(entry.get("budget_violations") for entry in _comparison_entries(suite))]
    inconclusive = []
    if require_baseline:
        for suite in suites:
            if suite["status"] not in ("completed", "reused"):
                continue
            comp = suite.get("baseline_comparison")
            if not comp or comp.get("status") != "compared":
                inconclusive.append(suite["name"])
            elif any(entry.get("verdict") == "inconclusive" or entry.get("status") != "compared"
                     for entry in _comparison_entries(suite)):
                inconclusive.append(suite["name"])
    return {
        "schema_version": SCHEMA_VERSION, "kind": "dial-bench-suite",
        "created_at": context.get("created_at"), "dry_run": bool(context.get("dry_run")),
        "checkout": context.get("checkout"), "binary": context.get("binary"),
        "harbor_binary": context.get("harbor_binary"),
        "model": {"ids": models or None, "profile": context.get("profile"),
                  "allow_remote": context.get("allow_remote"),
                  "provider": (context.get("target") or {}).get("provider")},
        "target": context.get("target"),
        "repetitions": context.get("reps"), "baseline": context.get("baseline"),
        "require_baseline": require_baseline,
        "budget": context.get("budget"),
        "notes": context.get("notes") or [],
        "suites": suites,
        "totals": total_suites(suites),
        "outcome": {"failed_or_skipped": failed, "baseline_regressions": regressions,
                    "efficiency_regressions": efficiency_regressions,
                    "inconclusive_suites": inconclusive,
                    "missing_baseline": missing_baseline,
                    "ok": not failed and not regressions and not missing_baseline and not inconclusive},
        "interpretation": "Correctness first; efficiency budgets enforced on comparable baselines. Null means unknown, not zero. "
                          "A dry run or scripted provider is not a model measurement.",
    }


def _fmt(value, kind=None):
    if value is None:
        return "unknown"
    if kind == "ratio":
        return f"{value:.0%}"
    if kind == "ms":
        return f"{value / 1000:.1f} s"
    if isinstance(value, bool):
        return "true" if value else "false"
    return str(value)


def _duration(milliseconds):
    if milliseconds < 60_000:
        return f"{milliseconds / 1000:.1f}s"
    minutes, seconds = divmod(round(milliseconds / 1000), 60)
    hours, minutes = divmod(minutes, 60)
    return (f"{hours}h " if hours else "") + f"{minutes}m {seconds}s"


def render_totals(summary):
    """The last line of the results: pass/fail, time, tokens and requests over all suites."""
    totals = summary["totals"]
    missing = f" · not measured: {', '.join(totals['unmeasured_suites'])}" if totals["unmeasured_suites"] else ""
    if summary.get("dry_run") or not totals["cases"]:
        return "Total: nothing measured" + (" (dry run)" if summary.get("dry_run") else missing)
    score = f"{_fmt(totals['passed'])} passed, {_fmt(totals['failed'])} failed"
    if totals["unscored"]:
        score += f", {totals['unscored']} not scored"
    if totals["tokens"] is not None:
        tokens = f"{totals['tokens']:,} tokens"
    elif totals["tokens_known_cases"]:
        tokens = (f"at least {totals['tokens_known_total']:,} tokens "
                  f"({totals['cases'] - totals['tokens_known_cases']} of {totals['cases']} cases incomplete)")
    else:
        tokens = "unknown tokens"
    elapsed = "unknown time" if totals["elapsed_ms"] is None else _duration(totals["elapsed_ms"])
    requests = "unknown" if totals["requests"] is None else f"{totals['requests']:,}"
    return f"Total: {score} · {elapsed} · {tokens} · {requests} requests{missing}"


def _vs_baseline(comparison):
    if not comparison:
        return "—"
    if comparison.get("status") != "compared":
        return f"{comparison.get('status')}: {comparison.get('reason')}"
    entries = comparison.get("configurations") or [comparison]
    parts = []
    for entry in entries:
        verdict = entry.get("verdict")
        if verdict == "regression":
            if entry.get("regressed_cases"):
                label = "REGRESSION (" + ", ".join(entry["regressed_cases"]) + ")"
            else:
                label = "EFFICIENCY REGRESSION"
        elif verdict == "inconclusive":
            label = "inconclusive"
        elif verdict == "pass":
            label = "no regression"
        else:
            legacy = entry.get("correctness_nonregressing")
            label = {True: "no regression", False: "REGRESSION", None: "inconclusive"}.get(legacy, entry.get("status"))
            if entry.get("regressed_cases"):
                label += " (" + ", ".join(entry["regressed_cases"]) + ")"
        violations = entry.get("budget_violations") or []
        if violations:
            v_str = ", ".join(
                f"{v['metric']} +{v['delta_pct']}%" if v.get("delta_pct") is not None else v["metric"]
                for v in violations
            )
            label += f" [budget exceeded: {v_str}]"
        warnings = entry.get("budget_warnings") or []
        if warnings and not violations:
            w_str = ", ".join(f"{w['metric']} +{w['delta_pct']}%" for w in warnings if w.get("delta_pct") is not None)
            if w_str:
                label += f" [warn: {w_str}]"
        ratio = entry.get("matched_success_latency_ratio")
        if ratio is not None:
            label += f", latency ×{ratio:.2f}"
        parts.append(label)
    return "; ".join(parts)


def render_markdown(summary):
    binary = summary.get("binary") or {}
    lines = [f"# Dial benchmark suite {summary.get('created_at') or 'unknown'}", ""]
    if summary.get("dry_run"):
        lines += ["**Dry run** — nothing was executed; every measurement is unknown.", ""]
    checkout = summary.get("checkout") or {}
    lines += [
        f"- Binary: `{binary.get('path') or 'unknown'}` — version {_fmt(binary.get('version'))}, revision "
        f"{_fmt(binary.get('revision'))}, dirty {_fmt(binary.get('dirty'))}, sha256 `{binary.get('sha256') or 'unknown'}`",
        f"- Checkout: {_fmt(checkout.get('branch'))} @ {_fmt((checkout.get('commit') or '')[:12] or None)}, dirty {_fmt(checkout.get('dirty'))}",
        f"- Model: {', '.join(summary['model']['ids']) if summary['model'].get('ids') else 'unknown'} "
        f"(profile `{summary['model'].get('profile') or 'unknown'}`, allow_remote={_fmt(summary['model'].get('allow_remote'))})",
    ]
    target = summary.get("target")
    if target:
        context = (f", loaded context {_fmt(target.get('loaded_context_length'))} of max "
                   f"{_fmt(target.get('max_context_length'))}" if target.get("provider") == "lm-studio" else "")
        lines.append(f"- Target: `{target.get('name')}` — provider {target.get('provider')}, model "
                     f"`{target.get('model')}`{context}")
    lines += [
        f"- Repetitions: {_fmt(summary.get('repetitions'))}; baseline: {summary.get('baseline') or 'none'}",
    ]
    harbor = summary.get("harbor_binary")
    if harbor:
        lines.append(f"- Harbor binary: `{harbor.get('path') or 'unknown'}` — revision {_fmt(harbor.get('revision'))}, "
                     f"sha256 `{harbor.get('sha256') or 'unknown'}`")
    lines += ["", "| Suite | Status | Configuration | Correctness | Completion | Time (all cases) | Tokens | Requests | Tool calls | Tool errors | vs baseline |",
              "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |"]
    for suite in summary["suites"]:
        configs = suite.get("configurations") or [None]
        for config in configs:
            metrics = (config or {}).get("metrics") or {}
            correctness = "unknown" if metrics.get("correctness") is None else \
                f"{metrics['checked_successes']}/{metrics['outcome_checked_cases']} ({_fmt(metrics['correctness'], 'ratio')})"
            if metrics.get("exceptions"):
                correctness += f", {metrics['exceptions']} errored trial(s) unscored"
            completion = "unknown" if metrics.get("completion") is None else \
                f"{metrics['completed_cases']}/{metrics['cases']} ({_fmt(metrics['completion'], 'ratio')})"
            status = suite["status"] + (f" ({suite['reason']})" if suite.get("reason") else "")
            lines.append("| " + " | ".join([
                suite["name"], status.replace("|", "\\|"), _fmt((config or {}).get("name")), correctness, completion,
                _fmt(metrics.get("elapsed_ms_total"), "ms"), _fmt(metrics.get("tokens")), _fmt(metrics.get("requests")),
                _fmt(metrics.get("tool_calls")), _fmt(metrics.get("tool_errors")),
                _vs_baseline(suite.get("baseline_comparison")).replace("|", "\\|")]) + " |")
    details = [(suite["name"], config) for suite in summary["suites"] if suite["status"] != "reused"
               for config in suite.get("configurations") or []]
    if details:
        lines += ["", "| Suite | Configuration | Median case time | Input tokens | Cached input | Output tokens | Reasoning tokens "
                  "| Cost (USD) | False completions | Tool contract errors | Compactions |",
                  "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |"]
        for name, config in details:
            metrics = config.get("metrics") or {}
            lines.append("| " + " | ".join([name, _fmt(config.get("name")), _fmt(metrics.get("elapsed_ms_median"), "ms")]
                                           + [_fmt(metrics.get(key)) for key in (*TOKEN_METRICS, "observed_cost_usd",
                                              "false_completions", "tool_contract_errors", "compactions")]) + " |")
    invalid = [(s["name"], c["metrics"]["invalid_run"]) for s in summary["suites"]
               for c in s.get("configurations") or [] if (c.get("metrics") or {}).get("invalid_run")]
    if invalid:
        lines += ["", "Invalid runs (not a zero score):"] + [f"- {name}: {reason}" for name, reason in invalid]
    if summary.get("notes"):
        lines += ["", "Notes:"] + [f"- {note}" for note in summary["notes"]]
    outcome = summary["outcome"]
    verdict = {True: "ok", False: "NOT OK", None: "not measured (dry run)"}[outcome["ok"]]
    lines += ["", f"Outcome: {verdict}"
              + (f"; failed/skipped: {', '.join(outcome['failed_or_skipped'])}" if outcome["failed_or_skipped"] else "")
              + (f"; baseline regressions: {', '.join(outcome['baseline_regressions'])}" if outcome["baseline_regressions"] else "")
              + (f"; efficiency regressions: {', '.join(outcome.get('efficiency_regressions') or [])}" if outcome.get("efficiency_regressions") else "")
              + (f"; inconclusive: {', '.join(outcome.get('inconclusive_suites') or [])}" if outcome.get("inconclusive_suites") else "")
              + ("; missing required baseline" if outcome.get("missing_baseline") else ""),
              "", summary["interpretation"], "", render_totals(summary), ""]
    return "\n".join(lines)


# ---------------------------------------------------------------- execution


def run_logged(command, log_path, cwd=ROOT, env=None):
    log_path.parent.mkdir(parents=True, exist_ok=True)
    start = time.monotonic()
    with open(log_path, "w") as log:
        log.write("$ " + shlex.join(str(part) for part in command) + "\n")
        log.flush()
        with subprocess.Popen([str(part) for part in command], cwd=cwd, env=env, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, text=True, bufsize=1) as process:
            for line in process.stdout:
                sys.stderr.write(line)
                log.write(line)
            code = process.wait()
    return code, round(time.monotonic() - start, 3)


def plan_suites(args, profile_path, headline_path):
    plan = []
    for name in args.suites:
        profile = headline_path if name == "headline" else profile_path
        command = [args.dial or "dial", "benchmark", SUITE_FILES[name], "--profiles", profile, "--report", None]
        plan.append({"name": name, "suite_file": SUITE_FILES[name], "profile": profile, "command": command})
    for entry in plan:
        if entry["name"] == "headline":
            twin = next((other for other in plan if other["name"] == "local"), None)
            if twin and Path(twin["profile"]).read_text() == Path(entry["profile"]).read_text():
                entry["reuse"] = "local"
    return plan


def run_benchmark_suite(entry, out_dir, dry_run, score_required=True):
    """`score_required=False` accepts any valid report: `dial benchmark` also exits 1 when no case passes."""
    suite_dir = out_dir / entry["name"]
    report = suite_dir / "report.json"
    command = [str(part) for part in entry["command"][:-1]] + [str(report)]
    result = {"name": entry["name"], "suite_file": entry["suite_file"], "profile": str(entry["profile"]),
              "command": shlex.join(command), "status": "planned", "reason": None, "exit_code": None,
              "duration_s": None, "report": None, "log": None, "configurations": None}
    if dry_run:
        return result, None
    code, duration = run_logged(command, suite_dir / "run.log")
    result.update(exit_code=code, duration_s=duration, log=str(Path(entry["name"]) / "run.log"))
    if not report.is_file():
        result.update(status="failed", reason=f"exit {code}; no report written")
        return result, None
    payload = json.loads(report.read_text())
    result["report"] = str(Path(entry["name"]) / "report.json")
    result["configurations"] = summarize_report(payload)
    invalid = any(config["metrics"]["invalid_run"] for config in result["configurations"])
    below_floor = code == 1 and not score_required and not invalid \
        and any(config["metrics"]["outcome_checked_cases"] for config in result["configurations"])
    failed = bool(code) and not below_floor
    result["status"] = "failed" if failed or invalid else "completed"
    if failed:
        result["reason"] = f"dial benchmark exited {code}"
    elif invalid:
        result["reason"] = "invalid run"
    return result, payload


def harbor_site_default():
    base = ROOT / "benchmarks"
    current = base / "harbor-current"
    if (current / "dial_harbor.py").is_file():
        return current
    sites = sorted((path for path in base.glob("harbor-site-*") if (path / "dial_harbor.py").is_file()),
                   key=lambda path: path.stat().st_mtime, reverse=True)
    return sites[0] if sites else current


def harbor_prerequisites(args):
    """Raise SuiteError naming the first missing prerequisite."""
    if not shutil.which("docker"):
        raise SuiteError("docker is not on PATH")
    probe = subprocess.run(["docker", "info", "--format", "{{.Architecture}}"], capture_output=True, text=True)
    if probe.returncode:
        raise SuiteError("docker daemon unavailable: " + (probe.stderr.strip().splitlines() or ["docker info failed"])[-1])
    if probe.stdout.strip() not in ("aarch64", "arm64"):
        raise SuiteError(f"docker host architecture is {probe.stdout.strip() or 'unknown'}, not arm64")
    harbor_cli = shlex.split(args.harbor_command)[0]
    if not shutil.which(harbor_cli):
        raise SuiteError(f"Harbor CLI `{harbor_cli}` is not on PATH (install harbor or set HARBOR_COMMAND)")
    site = Path(args.harbor_site)
    for required in ("dial_harbor.py", "dataset"):
        if not (site / required).exists():
            raise SuiteError(f"Harbor site {site} lacks {required}")
    if args.harbor_dial and not elf_is_linux_aarch64(args.harbor_dial):
        raise SuiteError(f"HARBOR_DIAL_BIN {args.harbor_dial} is not a Linux aarch64 ELF executable")
    return site


def build_linux_dial(out_dir, revision):
    """Cross-build this tree (including uncommitted edits) with the repository Dockerfile's build stage."""
    tag = f"dial-bench-suite-build:{out_dir.name}"
    log = out_dir / "harbor" / "build.log"
    command = ["docker", "build", "--platform", "linux/arm64", "--target", "build", "-t", tag]
    if revision:
        command += ["--build-arg", f"DIAL_BUILD_REVISION={revision}"]
    code, _ = run_logged(command + ["."], log)
    if code:
        raise SuiteError(f"Linux arm64 build failed (exit {code}); see harbor/build.log")
    target = out_dir / "harbor" / "site" / "bin" / "dial"
    target.parent.mkdir(parents=True, exist_ok=True)
    container = subprocess.run(["docker", "create", "--platform", "linux/arm64", tag], capture_output=True, text=True, check=True).stdout.strip()
    try:
        subprocess.run(["docker", "cp", f"{container}:/out/dial", str(target)], check=True)
    finally:
        subprocess.run(["docker", "rm", container], capture_output=True)
    return target


def bundled_python_version(path):
    """Exercise the actual embedded eval driver, without a host Python or a grant."""
    probe = subprocess.run([
        "docker", "run", "--rm", "--network", "none", "--platform", "linux/arm64",
        "-w", "/tmp", "-v", f"{Path(path).resolve()}:/dial:ro", "debian:bookworm-slim",
        "/dial", "__installed-smoke", "--require-bundled-python",
    ], capture_output=True, text=True)
    if probe.returncode:
        return None
    try:
        report = json.loads(probe.stdout)
    except ValueError:
        return None
    if not isinstance(report, dict) or report.get("checks") != ["bundled-python"]:
        return None
    version = report.get("python_version")
    return version if isinstance(version, str) and re.fullmatch(r"\d+\.\d+\.\d+", version) else None


def linux_identity(path):
    identity = {"path": str(path), "sha256": sha256_file(path), "version": None, "revision": None, "dirty": None}
    probe = subprocess.run(["docker", "run", "--rm", "--platform", "linux/arm64", "-v", f"{Path(path).resolve()}:/dial:ro",
                            "debian:bookworm-slim", "/dial", "--version"], capture_output=True, text=True)
    identity["version_output"] = probe.stdout.strip() or None
    identity.update(parse_version(probe.stdout))
    identity["bundled_python"] = bundled_python_version(path) if identity.get("revision") else None
    return identity


def run_harbor(args, out_dir, checkout, dry_run):
    result = {"name": "harbor", "suite_file": None, "profile": None, "command": None, "status": "planned",
              "reason": None, "exit_code": None, "duration_s": None, "report": None, "log": None,
              "configurations": None, "model_note": f"Harbor uses its adapter's fixed model ({HARBOR_MODEL}) "
                                                     "through a Claude subscription grant, not PROFILE/MODEL."}
    try:
        site = harbor_prerequisites(args)
    except SuiteError as error:
        result.update(status="skipped", reason=str(error))
        return result, None
    harbor_dir = out_dir / "harbor"
    config_path = harbor_dir / "job.json"
    result["command"] = args.harbor_command.format(config=config_path)
    result["site"] = str(site)
    if dry_run:
        result["reason"] = "would " + ("reuse " + args.harbor_dial if args.harbor_dial else "cross-build this tree for linux/arm64 via the Dockerfile build stage")
        return result, None
    staging = harbor_dir / "site"
    (staging / "bin").mkdir(parents=True, exist_ok=True)
    try:
        binary = Path(args.harbor_dial) if args.harbor_dial else build_linux_dial(out_dir, checkout.get("commit"))
        if args.harbor_dial:
            shutil.copy2(binary, staging / "bin" / "dial")
        identity = linux_identity(staging / "bin" / "dial")
    except (SuiteError, subprocess.CalledProcessError, OSError) as error:
        result.update(status="skipped", reason=f"Linux arm64 dial unavailable: {error}")
        return result, None
    if not identity.get("revision"):
        result.update(status="skipped", reason="could not read the Linux binary's revision via docker", harbor_binary=identity)
        return result, None
    if not identity["bundled_python"]:
        result.update(status="skipped", harbor_binary=identity,
                      reason="Linux Dial failed the bundled Python smoke test; rebuild with the Dockerfile build stage")
        return result, None
    for name in ("dial_harbor.py", "sandbox-compose.yaml"):
        if (site / name).is_file():
            shutil.copy2(site / name, staging / name)
    shutil.copy2(HERE / "harbor_capture.py", staging / "harbor_capture.py")
    (staging / "revision").write_text(identity["revision"] + "\n")
    tasks = sorted(path for path in (site / "dataset").iterdir() if path.is_dir())
    job_name = out_dir.name
    config = {"job_name": job_name, "jobs_dir": str(harbor_dir / "jobs"), "n_attempts": args.reps or 1,
              "n_concurrent_trials": 1, "quiet": True, "retry": {"max_retries": 0},
              "agents": [{"import_path": "harbor_capture:DialAgent", "model_name": HARBOR_MODEL, "override_timeout_sec": 300}],
              "environment": {"type": "docker", **({"extra_docker_compose": [str(staging / "sandbox-compose.yaml")]}
                                                   if (staging / "sandbox-compose.yaml").is_file() else {})},
              "tasks": [{"path": str(task)} for task in tasks]}
    config_path.write_text(json.dumps(config, indent=2) + "\n")
    env = dict(os.environ, PYTHONPATH=os.pathsep.join(filter(None, [str(staging), str(HERE), os.environ.get("PYTHONPATH")])))
    code, duration = run_logged(shlex.split(result["command"]), harbor_dir / "run.log", cwd=staging, env=env)
    configurations = summarize_harbor_job(harbor_dir / "jobs" / job_name)
    try:
        from harbor_diagnostics import summarize_trial
        diagnostics = {}
        for trial in sorted((harbor_dir / "jobs" / job_name).glob("*/result.json")):
            try:
                diagnostics[trial.parent.name] = summarize_trial(trial.parent)
            except Exception as error:  # noqa: BLE001 - diagnostics are supplementary
                diagnostics[trial.parent.name] = {"error": str(error)}
        (harbor_dir / "diagnostics.json").write_text(json.dumps(diagnostics, indent=2) + "\n")
    except ImportError as error:
        result["diagnostics_error"] = str(error)
    result.update(exit_code=code, duration_s=duration, log="harbor/run.log", configurations=configurations,
                  report=str(Path("harbor") / "jobs" / job_name), harbor_binary=identity)
    result["status"] = "failed" if code or configurations[0]["metrics"]["invalid_run"] else "completed"
    if result["status"] == "failed":
        result["reason"] = f"harbor exited {code}" if code else configurations[0]["metrics"]["invalid_run"]
    return result, None


def parse_args(argv=None):
    environ = os.environ
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--dial", default=environ.get("DIAL_BIN") or shutil.which("dial"),
                        help="Dial executable to measure (default: DIAL_BIN or dial on PATH)")
    parser.add_argument("--profile", default=environ.get("BENCH_PROFILE") or None,
                        help=f"machine profile TOML for local/efficiency (default {DEFAULT_PROFILE})")
    parser.add_argument("--headline-profiles", default=environ.get("HEADLINE_PROFILES") or DEFAULT_PROFILE)
    parser.add_argument("--model", default=environ.get("MODEL") or None,
                        help="model ID substituted into the profile(s); default: the single loaded LM Studio model. "
                             "With --target: the exact loaded LM Studio ID (local) or a Sonnet version/ID (sonnet)")
    parser.add_argument("--target", choices=bench_targets.TARGETS, default=environ.get("BENCH_TARGET") or None,
                        help="generate the shared local-vs-Sonnet profile for this resolved model instead of --profile")
    parser.add_argument("--suites", default=environ.get("SUITES") or ",".join(DEFAULT_SUITES),
                        help="comma/space separated: local, efficiency, headline (harbor needs --harbor)")
    parser.add_argument("--harbor", action="store_true", default=environ.get("HARBOR") == "1",
                        help="also run Harbor (uses a Claude subscription grant)")
    parser.add_argument("--reps", type=int, default=int(environ["REPS"]) if environ.get("REPS") else None)
    parser.add_argument("--baseline", default=environ.get("BASELINE") or None,
                        help="earlier suite directory/summary.json, or a single dial benchmark report")
    parser.add_argument("--require-baseline", action="store_true", default=environ.get("REQUIRE_BASELINE") == "1",
                        help="promotion gate: require a comparable baseline and fail on inconclusive or missing comparisons")
    parser.add_argument("--budget", default=environ.get("BENCH_BUDGET") or "default",
                        help="efficiency regression budget: 'default', 'none', or path to JSON budget file")
    parser.add_argument("--allow-remote", action="store_true", default=environ.get("ALLOW_REMOTE") == "1",
                        help="accept a profile with allow_remote = true")
    parser.add_argument("--lmstudio-url", default=bench_targets.lmstudio_root(environ))
    parser.add_argument("--harbor-site", default=environ.get("HARBOR_SITE") or None)
    parser.add_argument("--harbor-dial", default=environ.get("HARBOR_DIAL_BIN") or None,
                        help="existing Linux arm64 dial; default cross-builds this tree")
    parser.add_argument("--harbor-command", default=environ.get("HARBOR_COMMAND") or HARBOR_COMMAND)
    parser.add_argument("--out-root", default=None,
                        help="parent directory (default $CARGO_TARGET_DIR/benchmarks)")
    parser.add_argument("--dry-run", action="store_true", help="plan, probe identities and write the report skeleton; run nothing")
    args = parser.parse_args(argv)
    suites = [name for name in re.split(r"[,+\s]+", args.suites.strip()) if name]
    if "harbor" in suites:
        suites.remove("harbor")
        args.harbor = True
    unknown = [name for name in suites if name not in SUITE_FILES]
    if unknown:
        parser.error(f"unknown suite(s): {', '.join(unknown)}; choose from {', '.join(SUITE_FILES)} (+ HARBOR=1)")
    if args.reps is not None and not 1 <= args.reps <= 10:
        parser.error("REPS must be between 1 and 10")
    args.suites = list(dict.fromkeys(suites))
    args.harbor_site = args.harbor_site or str(harbor_site_default())
    return args


def main(argv=None, target=None, prefix="suite-", dial_source=None, extra_notes=()):
    """`bench.py` passes an already resolved `target`, its directory `prefix`, and `dial_source`: the
    installed path that `--dial` is a private copy of."""
    args = parse_args(argv)
    timestamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    if (target or args.target) and args.profile:
        print("bench-suite: --target generates its own shared profile; drop BENCH_PROFILE", file=sys.stderr)
        return 2
    if args.target and not target:
        try:
            target = bench_targets.resolve(args.target, args.model, args.dial)
        except bench_targets.TargetError as error:
            print(f"benchmark-{args.target}: {error}", file=sys.stderr)
            return 2
    if target and target.get("server") and not os.environ.get("LM_STUDIO_BASE_URL"):
        # Dial reads this override; pin it so the run uses the server that was just queried.
        os.environ["LM_STUDIO_BASE_URL"] = target["server"] + "/v1"
    out_root = Path(args.out_root or Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "target") / "benchmarks")
    if not out_root.is_absolute():
        out_root = ROOT / out_root
    out_dir = out_root / (f"{prefix}{timestamp}-{target['name']}" if target else f"{prefix}{timestamp}")
    out_dir.mkdir(parents=True, exist_ok=False)
    notes = [*(bench_targets.target_notes(target) if target else []), *extra_notes]
    checkout = checkout_identity()
    binary = binary_identity(args.dial)
    if dial_source:
        binary["path"] = str(dial_source)
    if binary.get("revision") and checkout.get("commit") and not checkout["commit"].startswith(binary["revision"]):
        notes.append(f"Dial revision {binary['revision']} differs from the checkout HEAD {checkout['commit'][:12]}")
    if binary.get("error") and not args.dry_run:
        print(f"bench-suite: {args.dial or 'dial'}: {binary['error']}", file=sys.stderr)
        return 2

    model = None
    profile_source = Path(args.profile or DEFAULT_PROFILE)
    sources = {"profile": profile_source, "headline": Path(args.headline_profiles)}
    texts = {}
    for key, path in sources.items():
        if target:
            texts[key] = bench_targets.render_target_profile(target)
            continue
        path = path if path.is_absolute() else ROOT / path
        if not path.is_file():
            print(f"bench-suite: profile not found: {path}", file=sys.stderr)
            return 2
        texts[key] = path.read_text()
    needs_model = not target and any(PLACEHOLDER in text for text in texts.values())
    if (args.model or needs_model) and not target:
        model = resolve_model(args, notes)
        if needs_model and not model and not args.dry_run:
            print("bench-suite: " + notes[-1], file=sys.stderr)
            return 2
    written = {}
    for key, text in texts.items():
        rendered = render_profile(text, model, args.reps)
        fields = profile_fields(rendered)
        if fields["allow_remote"] and not args.allow_remote and not (target and target["allow_remote"]):
            print(f"bench-suite: {sources[key]} sets allow_remote = true; pass ALLOW_REMOTE=1 to send prompts off the machine",
                  file=sys.stderr)
            return 2
        path = out_dir / ("profiles.toml" if key == "profile" else "headline-profiles.toml")
        path.write_text(rendered)
        written[key] = (path, fields)

    baseline = None
    if args.baseline:
        try:
            baseline = load_baseline(args.baseline)
        except (OSError, ValueError) as error:
            print(f"bench-suite: BASELINE unreadable: {error}", file=sys.stderr)
            return 2
    elif args.require_baseline and not args.dry_run:
        print("bench-suite: --require-baseline set but no --baseline / BASELINE provided", file=sys.stderr)
        return 2

    plan = plan_suites(args, written["profile"][0], written["headline"][0])
    results, payloads = [], {}
    for entry in plan:
        if entry.get("reuse") and entry["reuse"] in payloads or (entry.get("reuse") and args.dry_run):
            twin = next(result for result in results if result["name"] == entry["reuse"])
            result = dict(twin, name=entry["name"], status="reused" if not args.dry_run else "planned",
                          reason=f"identical command to `{entry['reuse']}`; result reused, not rerun",
                          baseline_comparison=None)
            payloads[entry["name"]] = payloads.get(entry["reuse"])
        else:
            print(f"bench-suite: {'planning' if args.dry_run else 'running'} {entry['name']}", file=sys.stderr)
            result, payloads[entry["name"]] = run_benchmark_suite(
                entry, out_dir, args.dry_run, score_required=not (target and target.get("any_score")))
        if payloads.get(entry["name"]) is not None:
            result["baseline_comparison"] = compare_suite(
                baseline, entry["name"], payloads[entry["name"]], result["configurations"],
                budgets=args.budget,
                require_identity=args.require_baseline,
                require_complete_usage=args.require_baseline,
            )
        results.append(result)

    harbor_identity = None
    if args.harbor:
        result, _ = run_harbor(args, out_dir, checkout, args.dry_run)
        harbor_identity = result.pop("harbor_binary", None)
        if result.get("configurations"):
            result["baseline_comparison"] = compare_harbor(
                baseline, result["configurations"],
                budgets=args.budget,
                require_complete_usage=args.require_baseline,
            )
        if result["status"] == "skipped":
            print(f"bench-suite: harbor SKIPPED: {result['reason']}", file=sys.stderr)
        results.append(result)
    else:
        results.append({"name": "harbor", "status": "not_requested",
                        "reason": "opt-in with HARBOR=1 (uses a Claude subscription grant)", "configurations": None})

    context = {
        "created_at": datetime.datetime.now().astimezone().isoformat(timespec="seconds"),
        "dry_run": args.dry_run, "checkout": checkout, "binary": binary, "harbor_binary": harbor_identity,
        "profile": str(written["profile"][0].relative_to(out_dir)), "profile_models": written["profile"][1]["models"]
        if model or target or PLACEHOLDER not in texts["profile"] else [],
        "target": target,
        "allow_remote": written["profile"][1]["allow_remote"] or written["headline"][1]["allow_remote"],
        "reps": args.reps or written["profile"][1]["repetitions"],
        "baseline": baseline and baseline["path"],
        "require_baseline": args.require_baseline,
        "budget": args.budget,
        "notes": notes,
    }
    summary = merge_summary(context, results)
    rows = [row for result in results if result["status"] != "reused" and payloads.get(result["name"])
            for row in case_rows(result["name"], payloads[result["name"]])]
    if rows:
        write_metrics_csv(out_dir / "metrics.csv", rows)
    if args.dry_run:
        summary["outcome"]["ok"] = None
    (out_dir / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    (out_dir / "summary.md").write_text(render_markdown(summary))
    print(f"bench-suite: wrote summary.md, summary.json{' and metrics.csv' if rows else ''} to {out_dir}", file=sys.stderr)
    print(render_markdown(summary), end="", flush=True)  # the totals stay the last line
    if args.dry_run:
        return 0
    return 0 if summary["outcome"]["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
