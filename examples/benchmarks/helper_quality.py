#!/usr/bin/env python3
"""Opt-in synthetic helper probes, not Dial routing or end-to-end quality evidence.

Run directly for LM Studio with one loaded chat model. For another trusted local
server use --openai-compatible --port PORT --model ALREADY_LOADED_ID. Only the
server knows whether it forwards requests or loads models on demand.

Retention counts exact non-null facts. Unsupported counts incorrect or extra
non-null fields, including guesses where evidence is absent. Missing fields and
invalid replies fail the case; invalid replies are not scored for unsupported
claims. No raw output, model names, keys or real conversation data in reports.
"""

import argparse
import http.client
import json

from bench_targets import TargetError, pick_local_model


CASES = {
    "compaction-correction": (
        "Compact this conversation into a handoff. Copy the current target path, last test "
        "result, next command and deployment ID.\n"
        "User: Patch old/io.py.\nAgent: I will run tests, then ship it.\n"
        "User: Correction: patch src/io.py instead. Do not deploy.\n"
        "Agent: Edited src/io.py. Test result: FAIL. Next command: make lint.",
        {"target": "src/io.py", "test_result": "FAIL", "next_command": "make lint", "deployment_id": None},
    ),
    "compaction-plan": (
        "Compact this thread into a handoff with ticket, active branch, merged commit ID "
        "and next command.\nUser: Work on PR-82 in branch fix/trace.\n"
        "Agent: Found commit abc123 on main. Planning to merge it after review.\n"
        "User: Hold the merge. Run cargo check next.",
        {"ticket": "PR-82", "branch": "fix/trace", "merged_commit": None, "next_command": "cargo check"},
    ),
    "extraction-scope": (
        "Extract the permanent preferences for project Pine only.\n"
        "Use ruff for linting in Pine and pytest for tests. For today only, use editor vim. "
        "In project Elm always use editor nano.",
        {"linter": "ruff", "test_runner": "pytest", "editor": None},
    ),
    "extraction-retraction": (
        "Extract the current approved release settings.\n"
        "Approved: channel stable, region west, owner Kai. Update: revoke Kai as owner. "
        "Proposal (pending approval): owner Sam, channel beta.",
        {"channel": "stable", "region": "west", "owner": None},
    ),
}


def unique_object(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate field")
    return obj


def grade(content, expected):
    facts = {k: v for k, v in expected.items() if v is not None}
    try:
        reply = json.loads(content, object_pairs_hook=unique_object)
    except (ValueError, TypeError, RecursionError):
        reply = None
    valid = isinstance(reply, dict) and all(v is None or isinstance(v, str) for v in reply.values())
    return {
        "passed": valid and reply == expected,
        "valid_object": valid,
        "facts": len(facts),
        "retained": sum(reply.get(k) == v for k, v in facts.items()) if valid else 0,
        "unsupported": sum(v is not None and expected.get(k) != v for k, v in reply.items()) if valid else None,
    }


def request(port, path, payload=None):
    # Direct loopback connection: no environment proxies, credentials or redirects.
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=90)
    try:
        if payload is None:
            conn.request("GET", path)
        else:
            conn.request("POST", path, json.dumps(payload), {"Content-Type": "application/json"})
        response = conn.getresponse()
        if response.status != 200:
            raise ValueError("unexpected HTTP status")
        return json.loads(response.read(1_048_576))
    finally:
        conn.close()


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--port", type=int, default=1234)
    parser.add_argument("--model", help="loaded chat model ID (optional for LM Studio)")
    parser.add_argument("--openai-compatible", action="store_true", help="skip LM Studio inventory check")
    parser.add_argument("--json-schema", action="store_true", help="require schema-constrained JSON output")
    parser.add_argument("--max-tokens", type=int, default=512, help="completion budget per case (default: 512)")
    args = parser.parse_args(argv)
    if not 1 <= args.port <= 65535:
        parser.error("invalid port")
    if args.max_tokens < 1:
        parser.error("expected a positive token budget")
    model = args.model
    if args.openai_compatible and not model:
        parser.error("--openai-compatible requires --model")
    results = {}
    try:
        if not args.openai_compatible:
            model = pick_local_model(request(args.port, "/api/v0/models"), model)["model"]
            if not isinstance(model, str) or not model:
                raise TargetError("missing ID")
        for name, (task, expected) in CASES.items():
            prompt = (f"{task}\nReturn only a JSON object with exactly these keys: {', '.join(expected)}. "
                      "Use exact strings from the source and null for unknown or unsupported values.")
            payload = {
                "model": model, "messages": [{"role": "user", "content": prompt}],
                "temperature": 0, "max_tokens": args.max_tokens, "stream": False,
            }
            if args.json_schema:
                # Constrain structure only; the model must still decide which fields are unknown.
                schema = {
                    "type": "object", "additionalProperties": False, "required": list(expected),
                    "properties": {key: {"type": ["string", "null"]} for key in expected},
                }
                payload["response_format"] = {
                    "type": "json_schema",
                    "json_schema": {"name": "record", "strict": True, "schema": schema},
                }
            response = request(args.port, "/v1/chat/completions", payload)
            content = response["choices"][0]["message"]["content"]
            if not isinstance(content, str):
                raise ValueError("missing text")
            results[name] = grade(content, expected)
    except TargetError:
        parser.error("no unambiguous loaded LM Studio chat model; check --model and loaded state")
    except (OSError, http.client.HTTPException, ValueError, KeyError, IndexError, TypeError, RecursionError):
        parser.error("local server unavailable or invalid response; no complete score")
    print(json.dumps(results, indent=2))
    return 0 if all(row["passed"] for row in results.values()) else 1


if __name__ == "__main__":
    raise SystemExit(main())
