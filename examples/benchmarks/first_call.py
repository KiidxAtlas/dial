"""Paired first-call controls and one injected failure, for smoke.py only."""
import json
import re


SUM = "total = 0\nfor n in range(1, 21):\n    total += n\nprint(total)"
CONTROLS = {"first-eval": ("eval", {"language": "py", "code": SUM}),
            "first-verify": ("verify", {"plan": True})}
# Match the specific refusal, not any tool failure. Runtime exceptions are a
# negative control: an executed cell is not an argument-validation failure.
FAULTS = {
    "first-language": ("first-eval", {"code": SUM}, r"language"),
    "first-callback": ("first-eval", {"language": "py", "code": "tool.skill(name='fixture')"},
                       r"skill.*(?:not available|unavailable|unsupported|scope)"),
    "first-runtime": ("first-eval", {"language": "py", "code": "print(1 / 0)"}, r"ZeroDivisionError"),
    "first-mixed": ("first-verify", {"plan": True, "targets": ["failed"]}, r"plan.*(?:alone|combin|other)"),
}


def reply(case, available, outputs, call, text):
    control, injected, expected = FAULTS.get(case, (case, None, None))
    if control not in CONTROLS:
        raise ValueError(f"unknown script: {case}")
    tool, valid = CONTROLS[control]
    if not outputs and tool not in available and "tools.load" in available:
        return call("tools.load", {"names": [tool]})
    if outputs and outputs[0][0] == "tools.load":
        outputs = outputs[1:]
    if tool not in available or any(name != tool for name, _ in outputs):
        raise ValueError(f"{case}: expected {tool} offer and history")
    if injected:
        if not outputs:
            return call(tool, injected)
        if not re.search(expected, outputs[0][1], re.I):
            raise ValueError(f"{case}: missing expected failure: {outputs[0][1][:300]}")
        outputs = outputs[1:]
    if not outputs:
        return call(tool, valid)
    if len(outputs) != 1:
        raise ValueError(f"{case}: unexpected retries")
    result = outputs[0][1]
    if tool == "eval":
        cell, _ = json.JSONDecoder().raw_decode(result)
        if isinstance(cell, dict) and cell.get("backend") == "python" and cell.get("error") is None:
            return text(cell["stdout"].strip()), "stop"
    elif "Verification plan: nothing ran" in result:
        return text("PREVIEW ONLY"), "stop"
    raise ValueError(f"{case}: no verified result: {result[:300]}")


def summarize(cases, requests, sizes):
    rows = {}
    for case in cases:
        key = case["id"]
        metrics = case["metrics"]
        rows[key] = {field: metrics[field] for field in ("tool_calls", "tool_errors", "elapsed_ms")}
        rows[key].update(requests=0, request_bytes=0, loads=0, passed=case["passed"])
    if set(rows) != CONTROLS.keys() | FAULTS.keys() or len(rows) != len(cases):
        raise ValueError("missing or duplicate first-call trial")
    for request, size in zip(requests, sizes, strict=True):
        markers = {key for key in rows for m in request["messages"]
                   if m["role"] == "user" and f"BENCH_CASE={key}." in str(m["content"])}
        if len(markers) != 1:
            raise ValueError("cannot attribute provider request")
        key = markers.pop()
        row = rows[key]
        # Count observed setup calls once, from the final transcript only.
        row["loads"] = sum(c["function"]["name"] == "tools" for m in request["messages"]
                           for c in m.get("tool_calls") or ())
        row["requests"] += 1
        row["request_bytes"] += size
    for key, row in rows.items():
        errors = int(key in FAULTS)
        calls = 1 + errors + row["loads"]
        if not row["passed"] or row["loads"] > 1 or (
            row["tool_calls"], row["tool_errors"], row["requests"]
        ) != (calls, errors, calls + 1):
            raise ValueError(f"{key}: unexpected dispatch, errors or retries: {row}")
        if errors:
            control = FAULTS[key][0]
            row["vs"] = control
            row["extra"] = {field: row[field] - rows[control][field] for field in
                            ("tool_calls", "requests", "request_bytes", "elapsed_ms")}
    return {"trials": rows, "first_attempt_successes": sum(row["tool_errors"] == 0 for row in rows.values()),
            "reasoning_tokens": None, "model_tokens": None}
