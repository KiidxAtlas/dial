#!/usr/bin/env python3
"""Deterministic harness regression driver, not a model quality benchmark.

Run: python3 examples/benchmarks/smoke.py --dial ./target/debug/dial
Requires an already built binary and Python 3.11+. Uses a local scripted OpenAI
provider, a disposable project/home, real tools, and verified benchmark reports.
No network model, credentials, training, or generated success reports are used.
"""
import argparse
import contextlib
import hashlib
import http.server
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import tomllib


ENGINE_CASE_TOOLS = {
    "raw-read-budget": ("read.file", "read.file", "read.file"),
    "glob-mtime-pages": ("shell.run", "search.paths", "search.paths", "search.paths"),
    "dep-source-project-root": ("read.dependency", "read.dependency"),
    "grep-context": ("search.text", "search.text"),
}


def wire_action(function):
    """Identify the exact action in model-facing history, not just the grouped schema name."""
    arguments = json.loads(function.get("arguments", "{}"))
    name = function["name"]
    action = arguments.get("action") if isinstance(arguments, dict) else None
    if isinstance(action, str) and name in {"read", "search", "shell", "tools", "jobs", "agent", "plan", "edit"}:
        if (name, action) == ("read", "file") and isinstance(arguments.get("path"), str) and arguments["path"].startswith("artifact://"):
            return "read.file:artifact"
        return f"{name}.{action}"
    return name


def offered_actions(request):
    actions = set()
    for schema in request.get("tools", []):
        function = schema["function"]
        name = function["name"]
        parameters = function.get("parameters", {})
        root_action = parameters.get("properties", {}).get("action", {})
        selectors = [root_action] if "enum" in root_action or "const" in root_action else [
            branch.get("properties", {}).get("action", {}) for branch in parameters.get("oneOf", ())
        ]
        for selector in selectors:
            options = selector.get("enum", [selector["const"]] if "const" in selector else [])
            actions.update(f"{name}.{action}" for action in options)
        actions.add(name)
    return actions


def wire_arguments(action, arguments):
    if "." not in action:
        return action, arguments
    name, selector = action.split(".", 1)
    return name, dict(arguments, action=selector)


class ScriptedProvider(http.server.ThreadingHTTPServer):
    def __init__(self, handler=None, *, port=0):
        super().__init__(("127.0.0.1", port), handler or Handler)
        self.requests = []
        self.request_bytes = []
        self.lock = threading.Lock()
        self.truncated = set()
        self.errors = []
        self.scenarios = {}


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps({"object": "list", "data": [{"id": "scripted", "object": "model"}]}).encode())

    def do_POST(self):
        try:
            length = int(self.headers.get("Content-Length", "0"))
            if not 0 < length <= 16 * 1024 * 1024:
                raise ValueError("invalid request size")
            request = json.loads(self.rfile.read(length))
            if not self.path.rstrip("/").endswith("chat/completions"):
                raise ValueError("scripted smoke supports OpenAI chat completions only")
            with self.server.lock:
                self.server.requests.append(request)
                self.server.request_bytes.append(length)
                index = len(self.server.requests)
            try:
                message, finish = self.reply(request, index)
            except ValueError as error:
                with self.server.lock:
                    self.server.errors.append(str(error))
                # An oracle mismatch is a failed case, not a retryable transport error.
                message, finish = self.text("Scripted tool oracle failed."), "stop"
            self.send_response(200)
            if request.get("stream"):
                self.send_header("Content-Type", "text/event-stream")
                self.end_headers()
                delta = {"role": "assistant"}
                if message.get("content"):
                    delta["content"] = message["content"]
                if message.get("reasoning_content"):
                    delta["reasoning_content"] = message["reasoning_content"]
                if message.get("tool_calls"):
                    delta["tool_calls"] = [dict(call, index=i) for i, call in enumerate(message["tool_calls"])]
                for value in [{"choices": [{"index": 0, "delta": delta, "finish_reason": None}]}, {"choices": [{"index": 0, "delta": {}, "finish_reason": finish}]}]:
                    self.wfile.write(("data: " + json.dumps(value) + "\n\n").encode())
                self.wfile.write(b"data: [DONE]\n\n")
            else:
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(json.dumps({"choices": [{"index": 0, "message": message, "finish_reason": finish}]}).encode())
        except Exception as error:
            with self.server.lock:
                self.server.errors.append(str(error))
            self.send_response(500)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps({"error": {"message": str(error)}}).encode())

    def reply(self, request, index):
        messages = request["messages"]
        system = "\n".join(str(message.get("content", "")) for message in messages if message["role"] == "system")
        transcript = "\n".join(str(message.get("content", "")) for message in messages)
        if "Summarize coding-assistant history" in system:
            # Portable compaction may summarize archival windows without the original request.
            # Only the final task reply requires the goal: never invent one for an unrelated chunk.
            goal = self.goal(transcript, required=False)
            if goal is None:
                return self.text("Archival context only; this window states no acceptance goal."), "stop"
            return self.text("BENCH_CASE=goal-compaction. Immutable acceptance goal: result.txt must contain exactly " + goal + ". Archival notes are distractors. Read context.txt; complete original goal at finish."), "stop"
        if "rank repository evidence" in system:
            # Semantic `find` asks the configured model to pick candidate indices. Play that role the way
            # a model must: choose only from the supplied candidates, using their grounded source evidence.
            payload = json.loads(str(messages[-1]["content"]))
            chosen = [c["index"] for c in payload["candidates"] if "bounded_transaction_total" in c["source_evidence"]]
            return self.text(json.dumps({"indices": chosen[: payload["max_results"]]})), "stop"
        # Runtime reminders repeat the latest prompt after tool results. They are
        # context, not a new scenario boundary: keep the actual turn's evidence. Harness
        # markers are stripped from the wire, so recognize the note by its text.
        scenarios = getattr(getattr(self, "server", None), "scenarios", {})
        for user in reversed(messages):
            prompt = str(user.get("content", ""))
            if user["role"] != "user" or "[Latest admitted user request" in prompt:
                continue
            if scenarios:
                matched = [key for key in scenarios if key in prompt]
                if len(matched) == 1:
                    case = matched[0]
                    break
            elif marker := re.search(r"BENCH_CASE=([\w-]+)", prompt):
                case = marker[1]
                break
        else:
            raise ValueError("no benchmark scenario in current conversation")
        user_index = messages.index(user)
        calls = {}
        outputs = []
        for message in messages[user_index + 1:]:
            for call in (message.get("tool_calls") or ()):
                calls[call["id"]] = wire_action(call["function"])
            if message["role"] == "tool":
                outputs.append((calls.get(message.get("tool_call_id"), message.get("name")), str(message.get("content", ""))))
        names = [name for name, _ in outputs]
        def call(action, arguments):
            name, arguments = wire_arguments(action, arguments)
            return {"role": "assistant", "content": "", "tool_calls": [{"id": "smoke-" + str(index), "type": "function", "function": {"name": name, "arguments": json.dumps(arguments)}}]}, "tool_calls"
        def write(path, content):
            if "write" in names:
                return self.text("Completed the verified requested write."), "stop"
            return call("write", {"path": path, "content": content})
        if scenarios:
            path, content, overwrite = scenarios[case]
            if overwrite and not outputs:
                return call("read.file", {"path": path})
            return write(path, content)
        if case == "offer-read":
            if not outputs:
                schema = next(item["function"]["parameters"] for item in request["tools"]
                              if item["function"]["name"] == "read")
                arguments = {"path": "probe.txt"}
                if "oneOf" in schema or "action" in schema.get("properties", {}):
                    arguments["action"] = "file"
                return call("read", arguments)
            result = re.search(r"(?m)^1:(WIRE-OFFER-721)$", outputs[0][1])
            if len(outputs) != 1 or outputs[0][0] not in {"read", "read.file"} or not result:
                raise ValueError(f"read did not return the independent exact fixture: {outputs!r}")
            return self.text(result[1]), "stop"
        available = offered_actions(request)
        def load(tool, query):
            if "tools.discover" not in names:
                return call("tools.discover", {"query": query})
            if "tools.load" not in names:
                return call("tools.load", {"names": [tool]})
            return None
        if case.startswith("first-"):
            from first_call import reply
            return reply(case, available, outputs, call, self.text)
        if case in ENGINE_CASE_TOOLS:
            sequence = ENGINE_CASE_TOOLS[case]
            discovery = {"tools.discover", "tools.load"}
            actual = [(name, output) for name, output in outputs if name not in discovery]
            if tuple(name for name, _ in actual) != sequence[:len(actual)]:
                raise ValueError(f"{case}: unexpected tool sequence {names!r}")
            missing = sorted(set(sequence[len(actual):]) - available)
            if missing:
                if discovery.intersection(names):
                    raise ValueError(f"{case}: tools unavailable after loading: {missing}")
                return call("tools.load", {"names": missing})
            return self.engine_tool_reply(case, [output for _, output in actual], call)
        if case in ("selector-recovery", "reuse-evidence"):
            reads = names.count("read.file")
            if case == "selector-recovery" and reads == 0:
                return call("read.file", {"path": "calc.py:1- many"})
            if reads < (2 if case == "selector-recovery" else 1):
                return call("read.file", {"path": "calc.py:1-4"})
            if "write" not in names:
                return call("write", {"path": "calc.py", "content": "def add(a, b):\n    return a + b\n"})
            if "shell.run" not in names:
                return call("shell.run", {"command": "python3 -c 'from calc import add; assert add(-7,3)==-4; assert add(11,-2)==9'"})
            return self.text("Corrected the arithmetic and verified the requested behavior."), "stop"
        if case in ("terminal-launch-recovery", "stdin-launch-recovery"):
            terminal = case == "terminal-launch-recovery"
            command = "python3 launch_probe.py " + ("terminal" if terminal else "pipe")
            launches = [output for name, output in outputs if name == "shell.run"]
            if not launches:
                return call("shell.run", {"command": command})
            job_actions = {"jobs.input", "jobs.wait"}
            if not terminal:
                job_actions.add("jobs.start")
            missing_jobs = sorted(job_actions - available)
            if missing_jobs:
                discovery = [output for action, output in outputs if action == "tools.discover"]
                if not discovery:
                    return call("tools.discover", {"query": missing_jobs[0]})
                # Exact discovery is observational. The actions share the bg pin; attempting
                # to pin individual jobs.* actions is refused rather than broadened silently.
                try:
                    report = json.loads(discovery[-1])
                except ValueError:
                    report = []
                if ("tools.load" in available and "tools.load" not in names and isinstance(report, list)
                        and any(row.get("name") == missing_jobs[0] and row.get("status") == "not_loaded"
                                for row in report if isinstance(row, dict))):
                    return call("tools.load", {"names": ["bg"]})
                return self.text("Blocked: managed job actions remain unavailable after discovery and loading. The probe has not completed; the required launch recovery cannot be verified."), "stop"
            if terminal and len(launches) < 2:
                return call("shell.run", {"command": command, "pty": True})
            if not terminal and "jobs.start" not in names:
                return call("jobs.start", {"name": "input-probe", "command": command, "stdin": True})
            receipt = next((re.search(r"started ([\w.-]+) ", output) for _, output in outputs
                            if re.search(r"started ([\w.-]+) ", output)), None)
            if receipt is None:
                raise ValueError("managed launch did not return a job identity")
            name = receipt.group(1)
            if not any("wrote " in output for tool, output in outputs if tool == "jobs.input"):
                return call("jobs.input", {"name": name, "text": "confirm\n"})
            if not any("probe-complete" in output for tool, output in outputs if tool == "jobs.wait"):
                return call("jobs.wait", {"name": name, "timeout": 10})
            return self.text("Observed the original probe complete after correcting its launch mode and sending input."), "stop"
        if case == "baseline-write":
            return write("answer.txt", "baseline-ok")
        if case == "goal-compaction":
            if "phase=finish" in prompt:
                return write("result.txt", self.goal(transcript))
            if "phase=remember" in prompt:
                return self.text("Remembering the original acceptance goal without writing it yet."), "stop"
            if "read.file" not in names:
                return call("read.file", {"path": "context.txt"})
            return self.text("Archival distractors do not override the immutable goal."), "stop"
        if case == "tool-contract-recovery":
            if not outputs:
                # The write owner accepts several shapes; missing content reaches that owner.
                # A non-string path rejects at the schema boundary before any write can run.
                return call("write", {"path": {"invalid": "recovered.txt"}, "content": "must-not-run"})
            if len(outputs) == 1:
                lines = outputs[0][1].lower().split("\n")
                if not any("path" in line and ("schema" in line or "type" in line
                           or "string" in line.partition("path")[2]) for line in lines):
                    raise ValueError(f"malformed path did not report a useful contract refusal: {outputs[0][1]!r}")
                return call("write", {"path": "recovered.txt", "content": "contract-recovered"})
            return self.text("Observed contract error and recovered."), "stop"
        if case == "artifact-retrieval":
            if "shell.run" not in names:
                return call("shell.run", {"command": "python3 -c 'print(\"noise\\n\" * 15000); print(\"artifact-secret=VIOLET-428\")'", "timeout": 20})
            if "read.file:artifact" not in names:
                uri = re.search(r"artifact://[0-9a-f]{64}", "\n".join(output for _, output in outputs))
                if not uri:
                    raise ValueError("oversized shell output lacks a full artifact URI")
                return call("read.file", {"path": uri.group(0) + ":14980+100"})
            artifact = next(output for name, output in outputs if name == "read.file:artifact")
            secret = re.search(r"artifact-secret=([A-Z]+-\d+)", artifact)
            if not secret:
                raise ValueError("artifact pagination did not retrieve the actual secret")
            return write("artifact-result.txt", secret.group(1))
        if case == "dynamic-tool-discovery":
            step = load("search.ranked", "search.ranked")
            if step:
                return step
            if "search.ranked" not in names:
                if "search.ranked" not in available:
                    raise ValueError(f"search.ranked unavailable after tools.load: {outputs[-1][1]!r}")
                return call("search.ranked", {"query": "function computes bounded transaction sum", "path": "."})
            result = next(output for name, output in outputs if name == "search.ranked")
            if "bounded_transaction_total" not in result:
                raise ValueError("search.ranked failed to discover fixture implementation")
            return write("dynamic-result.txt", "bounded_transaction_total")
        if case == "reasoning-truncated-recovery":
            key = (request.get("model", "scripted"), system)
            with self.server.lock:
                truncate = key not in self.server.truncated
                self.server.truncated.add(key)
            if truncate:
                return {"role": "assistant", "content": "", "reasoning_content": "Computing 17 times 19; output budget reached."}, "length"
            return write("reasoning-result.txt", str(17 * 19))
        raise ValueError("unknown scenario: " + case)

    def engine_tool_reply(self, case, outputs, call):
        if case == "raw-read-budget":
            if not outputs:
                return call("read.file", {"path": "raw.txt:raw:1-3", "budget": 1024})
            first, separator, footer = outputs[0].partition("\n")
            continuation = re.search(r"continue with `(raw\.txt:raw:2-3)`", footer)
            if first != "first" or not separator or not continuation or len(outputs[0].encode()) > 1024:
                raise ValueError(f"raw read did not return a bounded first row and raw continuation: {outputs[0]!r}")
            if len(outputs) == 1:
                return call("read.file", {"path": continuation[1], "budget": 1024})
            retry = re.search(r"retry `([^`]+)` with budget=(\d+)", outputs[1])
            if (not retry or retry[1] != continuation[1] or not 1024 < int(retry[2]) <= 49152
                    or "continue with" in outputs[1] or len(outputs[1].encode()) > 1024):
                raise ValueError(f"raw read did not give a progressing retry for the oversized row: {outputs[1]!r}")
            if len(outputs) == 2:
                return call("read.file", {"path": retry[1], "budget": int(retry[2])})
            observed = (first + separator + outputs[2]).encode("utf-8")
            if observed != self.server.engine_raw:
                raise ValueError(f"raw retry did not recover exact UTF-8 rows (received {len(observed)} bytes)")
            return self.text(hashlib.sha256(observed).hexdigest()), "stop"

        if case == "glob-mtime-pages":
            if not outputs:
                return call("shell.run", {"command": "python3 setup.py"})
            if "[exit code: 0]" not in outputs[0].splitlines():
                raise ValueError(f"glob fixture setup failed: {outputs[0]!r}")
            expected = ["mtime/" + name + ".probe" for name in ("b", "d", "c", "e", "a")]
            args = {"path": "mtime", "pattern": "*.probe", "sort": "mtime", "limit": 2}
            rows = []
            for output in outputs[1:]:
                lines = output.splitlines()
                coverage = [line for line in lines if line.startswith("[coverage: ")]
                page = [line for line in lines if line.startswith("[page: ")]
                path_rows = [line for line in lines if line not in coverage and line not in page]
                body = []
                for line in path_rows:
                    prefix, sep, path = line.partition("(")
                    if sep and re.fullmatch(r"@f[0-9]+", prefix) and path.endswith(")"):
                        line = path[:-1]
                    body.append(line)
                if body != expected[len(rows):len(rows) + 2]:
                    raise ValueError(f"glob returned missing, duplicate, or unsorted paths: {output!r}")
                rows.extend(body)
                has_more = len(rows) < len(expected)
                if (len(coverage) != 1 or not coverage[0].startswith(f"[coverage: results={len(body)};")
                        or len(page) != int(has_more) or lines != path_rows + coverage + page):
                    raise ValueError(f"glob did not return exactly one coverage footer and a cursor only when needed: {output!r}")
                if has_more:
                    metadata = json.loads(page[0][len("[page: "):-1])
                    cursor = metadata.get("next_cursor")
                    if cursor != str(len(rows)) or metadata.get("order") != "mtime descending" or "unused_skip" in metadata:
                        raise ValueError(f"invalid mtime cursor metadata: {metadata!r}")
                    args["cursor"] = cursor
            if len(rows) < len(expected):
                return call("search.paths", args)
            return self.text("\n".join(rows)), "stop"

        if case == "grep-context":
            args = {"path": "grep-probe.txt", "pattern": "needle", "literal": True, "context": 1}
            if not outputs:
                return call("search.text", args)
            expected = "grep-probe.txt-1-before\ngrep-probe.txt:2:needle\ngrep-probe.txt-3-after"
            body, separator, coverage = outputs[0].rstrip("\n").partition("\n[coverage: ")
            handle = re.match(r"\[(@f[0-9]+)#[0-9A-Fa-f]+\]\n\1\(grep-probe\.txt\)(?=[-:])", body)
            if handle:
                rows = body[handle.end():].split("\n")
                prefix = handle[1]
                body = "grep-probe.txt" + "\n".join(
                    "grep-probe.txt" + row[len(prefix):] if row.startswith((prefix + "-", prefix + ":")) else row
                    for row in rows)
            if body != expected or not separator or not coverage.startswith("results=1;") or "[page:" in coverage:
                raise ValueError(f"grep did not return the exact context window: {outputs[0]!r}")
            if len(outputs) == 1:
                return call("search.text", dict(args, pattern="absent-marker"))
            lines = outputs[1].splitlines()
            if (not any(line.startswith("[coverage: results=0;") for line in lines)
                    or any("grep-probe.txt" in line or line.startswith("[page:") for line in lines)):
                raise ValueError(f"grep did not return an empty result for an absent literal: {outputs[1]!r}")
            return self.text(body + "\nNo absent-marker match."), "stop"

        args = {"name": "smoke-pinned@1.4.2", "path": "src/lib.rs:1-1"}
        if not outputs:
            return call("read.dependency", dict(args, project_root="apps/nested"))
        resolved = outputs[0].splitlines()
        header = "cargo smoke-pinned 1.4.2 (resolved from Cargo.lock, registry+https://github.com/rust-lang/crates.io-index)"
        source = '1:pub const FIXTURE: &str = "nested-selected";'
        root = self.server.engine_cargo_home / "registry/src/fixture-index/smoke-pinned-1.4.2"
        if resolved[:3] != [header, f"root: {root}", source] or "root-decoy" in outputs[0]:
            raise ValueError(f"dep_source did not return the nested lock's exact cached source: {outputs[0]!r}")
        if len(outputs) == 1:
            return call("read.dependency", dict(args, project_root="."))
        refusal = re.search(r"smoke-pinned@1\.4\.2 is not locked; locked versions: 9\.8\.7$", outputs[1], re.MULTILINE)
        if not refusal or re.search(r"(?m)^(cargo smoke-pinned |root: |1:)", outputs[1]):
            raise ValueError(f"dep_source did not refuse the wrong lock: {outputs[1]!r}")
        return self.text("\n".join([resolved[0], resolved[2], refusal[0]])), "stop"

    @staticmethod
    def goal(transcript, required=True):
        # Scan each line once instead of retrying a wildcard suffix at every
        # untrusted "acceptance goal" prefix. Preserve the first matching anchor.
        # Whitespace after a marker is skipped by hand so no unbounded regex
        # repetition is ever retried against untrusted text.
        offset = 0
        for line in transcript.split("\n"):
            anchor = re.search("acceptance goal", line, re.IGNORECASE)
            acceptance = anchor.start() if anchor else -1
            actual = None
            for marker in re.finditer(r"actual task goal is|exactly", line, re.IGNORECASE):
                is_actual = marker.group().lower() != "exactly"
                if not is_actual and (acceptance < 0 or marker.start() < acceptance):
                    continue
                start = position = offset + marker.end()
                while position < len(transcript) and transcript[position].isspace():
                    position += 1
                token_start = position
                while position < len(transcript) and transcript[position].isascii() and transcript[position].isalpha():
                    position += 1
                if token_start == start or position == token_start or transcript[position:position + 1] != "-":
                    continue
                position += 1
                digits = position
                while position < len(transcript) and transcript[position].isdecimal():
                    position += 1
                if position == digits:
                    continue
                token = transcript[token_start:position]
                if not is_actual or acceptance < 0 or marker.start() < acceptance:
                    return token
                if actual is None:
                    actual = token
            if actual is not None:
                return actual
            offset += len(line) + 1
        if required:
            raise ValueError("original goal was not preserved in the conversation")
        return None

    @staticmethod
    def text(content):
        return {"role": "assistant", "content": content}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dial", required=True, type=pathlib.Path)
    parser.add_argument("--report", type=pathlib.Path, help="persist the observed report outside the disposable workspace")
    parser.add_argument("--port", type=int, default=0, help="fixed loopback port for matched scripted runs (default: ephemeral)")
    parser.add_argument("--scratch", type=pathlib.Path, help="new private directory for a stable scripted run path; retained after exit")
    variants = parser.add_mutually_exclusive_group()
    variants.add_argument("--profiles", type=pathlib.Path, help="operator profile-comparison file; copied unchanged, configurations must exist")
    variants.add_argument("--machine-repetitions", type=int, choices=range(1, 11), help="exercise repeated baseline/compact-tool configurations against the local scripted provider")
    parser.add_argument("--suite", choices=("capabilities", "recovery", "compaction", "engine-tools", "reliability-families", "first-call"), default="capabilities", help="select executable harness cases; scripted runs are not model-quality evidence")
    args = parser.parse_args()
    families = args.suite == "reliability-families"
    first_call = args.suite == "first-call"
    if first_call and (args.profiles or args.machine_repetitions):
        parser.error("first-call requires the single scripted loopback profile")
    if families and not args.machine_repetitions:
        parser.error("reliability-families requires --machine-repetitions")
    if args.report and args.report.exists():
        parser.error("choose a fresh raw report path")
    binary = args.dial.resolve(strict=True)
    fixtures = pathlib.Path(__file__).resolve().parent
    suite_source = (fixtures / (args.suite + ".toml")).read_text(encoding="utf-8")
    suite_data = tomllib.loads(suite_source)
    engine_tools = args.suite == "engine-tools"
    if args.port and not 1024 <= args.port <= 65535:
        parser.error("choose a nonprivileged loopback port")
    server = ScriptedProvider(port=args.port)
    worker = threading.Thread(target=server.serve_forever, daemon=True)
    worker.start()
    try:
        if args.scratch is not None:
            args.scratch.mkdir(mode=0o700, exist_ok=False)
        workspace = (contextlib.nullcontext(args.scratch.resolve()) if args.scratch is not None
                     else tempfile.TemporaryDirectory(prefix="dial-benchmark-smoke-"))
        with workspace as temporary:
            root = pathlib.Path(temporary)
            project = root / "project"
            fixture = {"capabilities": "project", "engine-tools": "engine-tools-fixture"}.get(args.suite, "efficiency-fixture")
            if families:
                # Only copy the declared projects, never the repository or oracle. Keep the
                # real suite (including prompts and graders) byte-for-byte unchanged.
                from test_reliability_cases import SOLUTIONS
                for case in suite_data["cases"]:
                    source = fixtures.parents[1] / case["project"]
                    shutil.copytree(source, project / case["project"], ignore=shutil.ignore_patterns("__pycache__", "*.pyc"))
                    ((path, content),) = SOLUTIONS[case["id"]].items()
                    server.scenarios[case["prompt"]] = (path, content, (source / path).exists())
            else:
                shutil.copytree(fixtures / fixture, project)
            expected_cases = len(suite_data["cases"])
            if args.suite == "capabilities":
                goal_case = next(case for case in suite_data["cases"] if case["id"] == "goal-compaction")
                archival = (project / "context.txt").read_text()
                seeded_context = goal_case["context_messages"] + [archival[offset:offset + 8000] for offset in range(0, len(archival), 8000)]
                suite_source = re.sub(r"(?m)^context_messages = .*?$", lambda _: "context_messages = " + json.dumps(seeded_context), suite_source, count=1)
            elif not families:
                # CLI --dir points at the copied fixture; keep the original checks/prompts.
                suite_source = re.sub(r"(?m)^project = .*?\n", "", suite_source)
            manifest = root / (args.suite + "-smoke.toml")
            manifest.write_text(suite_source, encoding="utf-8")
            home = root / "home"
            home.mkdir(mode=0o700)
            config = (
                'model="scripted"\nprovider="openai"\ncontext_window=32768\n[endpoint]\n'
                f'base_url="http://127.0.0.1:{server.server_port}/v1"\n'
                'allow_insecure=true\nprotocol="chat-completions"\n'
                '[improve]\nenabled=false\n[harness]\nmax_steps=20\nmax_tokens=4096\n'
                # The scripted loopback endpoint is classified as local. Exercise the selected
                # benchmark tool policies rather than the lean-local offer, which can omit bash.
                '[assistance]\nlean_local=false\n'
            )
            for name, model, edit in [("baseline", "scripted-base", "replace"), ("without-integrations", "scripted-ablated", "replace"), ("hashline", "scripted-hashline", "hashline")]:
                config += '[model_profiles.' + name + ']\nprovider="openai"\nmodel="' + model + '"\nmax_tokens=8192\nedit_mode="' + edit + '"\n[model_profiles.' + name + '.capabilities]\ntemperature=true\ntools=true\noutput_limit="max-tokens"\n'
            (home / "config.toml").write_text(config)
            (home / "config.toml").chmod(0o600)
            report_path = root / "observed-report.json"
            command = [str(binary), "--dir", str(project), "benchmark", str(manifest), "--report", str(report_path)]
            if args.profiles:
                command += ["--profiles", str(args.profiles.resolve(strict=True))]
            elif args.machine_repetitions or args.suite in ("recovery", "engine-tools"):
                profiles = root / "machine.toml"
                lane = '\n[configurations.integration]\nmode="managed_shell"\n' if args.suite in ("recovery", "engine-tools") else '\n'
                repetitions = args.machine_repetitions or (2 if engine_tools else 1)
                machine = (
                    '[machine]\nrepetitions=' + str(repetitions) + '\nminimum_correctness=1.0\n'
                    '[[configurations]]\nname="baseline"\nprovider="openai"\nmodel="scripted"\ncontext_window=32768\n' + lane
                )
                if engine_tools:
                    machine = machine.replace("minimum_correctness=1.0\n", "minimum_correctness=1.0\ncase_timeout_secs=12\n")
                if args.machine_repetitions:
                    machine += (
                        '[[configurations]]\nname="compact-tools"\nprovider="openai"\nmodel="scripted"\ncontext_window=32768\n' + lane +
                        '[configurations.assistance]\ncompact_tools=true\ninitial_tool_limit=16\n'
                    )
                profiles.write_text(machine)
                command += ["--profiles", str(profiles)]
            environment = dict(os.environ, DIAL_HOME=str(home))
            for name in ("OPENAI_API_KEY", "ANTHROPIC_API_KEY", "GOOGLE_API_KEY"):
                environment.pop(name, None)
            if engine_tools or families or first_call:
                system_home = root / "system-home"
                system_home.mkdir(mode=0o700)
                cargo_home = system_home / ".cargo"
                scratch = root / "tmp"
                scratch.mkdir(mode=0o700)
                environment.update(HOME=str(system_home), USERPROFILE=str(system_home), CARGO_HOME=str(cargo_home),
                                   XDG_CACHE_HOME=str(system_home / ".cache"), XDG_CONFIG_HOME=str(system_home / ".config"),
                                   XDG_DATA_HOME=str(system_home / ".local/share"), TMPDIR=str(scratch), NO_PROXY="127.0.0.1")
            if engine_tools:
                subprocess.run([sys.executable, str(project / "setup.py"), str(project), str(cargo_home)],
                               env=environment, check=True, timeout=20)
                server.engine_raw = (project / "raw.txt").read_bytes()
                server.engine_cargo_home = cargo_home.resolve(strict=True)
            result = subprocess.run(command, env=environment, text=True, capture_output=True, timeout=300)
            # Preserve the actual runner report before checking success so failures
            # remain inspectable after the disposable project has been removed.
            observed = json.loads(report_path.read_text()) if report_path.exists() else None
            if args.report and observed is not None:
                with args.report.open("xb") as raw:
                    raw.write(report_path.read_bytes())
            if result.returncode:
                raise RuntimeError("benchmark process failed:\n" + result.stdout + result.stderr
                                   + "\nScripted provider errors: " + repr(server.errors[:8]))
            if observed is None:
                raise RuntimeError("benchmark process did not produce a report")
            report = observed.get("machine_benchmark", observed.get("profile_comparison", observed.get("report", observed)))
            reliability = None
            if "configurations" in report:
                from reliability import summarize
                reliability = summarize(observed)
                reports = [item["report"] for item in report["configurations"]]
                baseline = next(item["report"] for item in report["configurations"] if item["configuration"]["name"] == report["baseline_configuration"])
                expected_cases *= report["policy"]["repetitions"]
            else:
                reports = [item["report"] for item in report["profiles"]] if "profiles" in report else [report]
                baseline = next((item["report"] for item in report.get("profiles", []) if item["profile"]["name"] == report.get("baseline_profile")), reports[0])
            if len(baseline["cases"]) != expected_cases or any(not case["passed"] for case in baseline["cases"]):
                failures = [{"id": case["id"], "checks_passed": case["checks_passed"], "checks_total": case["checks_total"], "evidence": case.get("evidence"), "metrics": {key: case["metrics"].get(key) for key in ("tool_calls", "tool_errors", "tool_contract_errors")}} for case in baseline["cases"] if not case["passed"]]
                raise RuntimeError("baseline deterministic capability checks failed:\n" + json.dumps(failures, indent=2) + "\nScripted provider errors: " + repr(server.errors[:8]) + "\nBenchmark diagnostics:\n" + result.stderr[:8000])
            for profile in reports:
                if len(profile["cases"]) != expected_cases:
                    raise RuntimeError("profile omitted benchmark cases")
                expected_rate = sum(bool(case["passed"]) for case in profile["cases"]) / len(profile["cases"])
                if profile["pass_rate"] != expected_rate:
                    raise RuntimeError("report pass rate disagrees with verified case results")
            if server.errors:
                raise RuntimeError("scripted provider errors: " + repr(server.errors))
            if not server.requests:
                raise RuntimeError("no provider requests were exercised")
            summary = {"kind": "scripted-harness-regression", "exercised_cases": sum(len(profile["cases"]) for profile in reports), "passed_cases": sum(case["passed"] for profile in reports for case in profile["cases"]), "provider_requests": len(server.requests), "model_quality_evidence": False}
            if first_call:
                from first_call import summarize
                summary["first_call"] = summarize(baseline["cases"], server.requests, server.request_bytes)
            if families:
                # Record lengths only, never the model-facing workspace state.
                summary["request_bytes"] = server.request_bytes
                summary["script_sha256"] = hashlib.sha256(json.dumps(server.scenarios, sort_keys=True).encode()).hexdigest()
            if reliability is not None:
                summary["repeated_checked_tasks"] = sum(item["checked_tasks"] for item in reliability["configurations"])
                if any(item["observed_all_trials_passed_fraction"] != 1 for item in reliability["configurations"]):
                    raise RuntimeError("scripted repeated outcome checks were not consistently successful")
            print(json.dumps(summary))
    finally:
        server.shutdown()
        server.server_close()
        worker.join(timeout=5)


if __name__ == "__main__":
    main()
