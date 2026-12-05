#!/usr/bin/env python3
"""Measure lean-local and hosted core offers from a real engine; no live model or network service.

Both profiles use the same fixture and local scripted provider. The hosted URL is a reserved
.invalid name; an isolated HTTP proxy environment sends it to the loopback script without DNS.
Use --before to repeat the exact probe with a pre-consolidation artifact.
"""
import argparse
import json
import os
import pathlib
import subprocess
import tempfile
import threading

from smoke import Handler, ScriptedProvider, offered_actions


PROFILES = {"lean-local": 12 * 1024, "hosted": 31 * 1024}
SUITE = '''version = 1
name = "wire-tool-offer"

[[cases]]
id = "offer-read"
prompt = "BENCH_CASE=offer-read. Read probe.txt and answer with its exact content."
checks = [{kind="response_equals",content="WIRE-OFFER-721"}]
'''


class OfferHandler(Handler):
    def do_CONNECT(self):
        # ureq uses CONNECT even for an HTTP target. Terminate the tunnel at the scripted
        # provider, never connect to a requested host or expose a general-purpose proxy.
        if self.path != "dial-offer-script.invalid:80":
            self.send_error(403, "Unexpected scripted tunnel target")
            return
        self.wfile.write(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        self.close_connection = False


def measure(request):
    schemas = request.get("tools", [])
    names = sorted(schema["function"]["name"] for schema in schemas)
    if not names or len(set(names)) != len(names) or "read" not in names:
        raise ValueError(f"expected a unique, nonempty core tool offer with read, got {names}")
    # Compact serialized JSON payload size of the tools list, not HTTP compression or tokens.
    def encoded_bytes(value):
        return len(json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode("utf-8"))

    return {"offered_schema_count": len(schemas), "tool_schema_bytes": encoded_bytes(schemas),
            "names": names, "qualified_actions": sorted(offered_actions(request) - set(names)),
            "bytes_by_schema": {schema["function"]["name"]: encoded_bytes(schema) for schema in schemas}}


def probe(binary, profile, *, require_action=True):
    provider = ScriptedProvider(OfferHandler)
    thread = threading.Thread(target=provider.serve_forever, daemon=True)
    thread.start()
    try:
        with tempfile.TemporaryDirectory(prefix="dial-offer-smoke-") as path:
            root = pathlib.Path(path)
            home = root / "home"
            home.mkdir(mode=0o700)
            project = root / "project"
            project.mkdir()
            (project / "probe.txt").write_text("WIRE-OFFER-721\n", encoding="utf-8")
            suite = root / "suite.toml"
            suite.write_text(SUITE, encoding="utf-8")
            report = root / "report.json"
            proxy = f"http://127.0.0.1:{provider.server_port}"
            hosted = profile == "hosted"
            endpoint = "http://dial-offer-script.invalid" if hosted else proxy
            (home / "config.toml").write_text(
                f'''model="scripted"
provider="openai"
context_window=32768
[endpoint]
base_url="{endpoint}/v1"
allow_insecure=true
protocol="chat-completions"
api_key_env="DIAL_SCRIPTED_OFFER_KEY"
[improve]
enabled=false
[assistance]
lean_local={str(not hosted).lower()}
compact_tools=true
[harness]
max_steps=6
max_tokens=4096
''', encoding="utf-8")
            env = {name: value for name, value in os.environ.items()
                   if not name.lower().endswith("_proxy") and not name.endswith("_API_KEY")}
            env.update(DIAL_HOME=str(home), DIAL_SCRIPTED_OFFER_KEY="scripted-not-a-secret")
            if hosted:
                env.update(http_proxy=proxy, HTTP_PROXY=proxy)
            proc = subprocess.run([str(binary), "--dir", str(project), "benchmark", str(suite),
                                   "--report", str(report)], env=env, text=True, capture_output=True, timeout=45)
            failures = []
            if proc.returncode or provider.errors:
                failures.append(f"engine/provider failed: {proc.stdout}\n{proc.stderr}\n{provider.errors}")
            observed = json.loads(report.read_text(encoding="utf-8")) if report.is_file() else {}
            cases = observed.get("report", observed).get("cases", [])
            passed = len(cases) == 1 and cases[0]["passed"]
            if not passed:
                failures.append(f"real read/response check failed: {[case.get('evidence') for case in cases]}")
            grouped_file = bool(provider.requests and "read.file" in offered_actions(provider.requests[0]))
            if require_action and not grouped_file:
                failures.append("candidate did not advertise the exact read.file action")
            if (require_action or grouped_file) and cases:
                trace = cases[0]["metrics"].get("tool_trace") or {}
                if (trace.get("invoked_actions") or {}).get("read.file") != 1:
                    failures.append("candidate did not record exactly one admitted read.file")
            if len(provider.requests) != 2:
                failures.append(f"expected one tool call and one final reply, saw {len(provider.requests)} requests")
            measurements = []
            for request in provider.requests:
                try:
                    measurements.append(measure(request))
                except (KeyError, TypeError, ValueError) as error:
                    failures.append(f"invalid schema offer: {error}")
            if any(row["tool_schema_bytes"] > PROFILES[profile] for row in measurements):
                failures.append(f"compact serialized tools exceed {PROFILES[profile]} bytes")
            return {"passed_cases": int(passed), "requests": measurements, "failures": failures}
    finally:
        provider.shutdown()
        provider.server_close()
        thread.join(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dial", required=True, type=pathlib.Path)
    parser.add_argument("--before", type=pathlib.Path)
    args = parser.parse_args()
    binaries = {"current": args.dial.resolve(strict=True)}
    if args.before:
        binaries["before"] = args.before.resolve(strict=True)
    results = {label: {profile: probe(binary, profile, require_action=label == "current")
                       for profile in PROFILES} for label, binary in binaries.items()}
    print(json.dumps({"kind": "scripted-real-engine-tool-offer", "model_quality_evidence": False,
                      "profile_schema_byte_budgets": PROFILES, "builds": results}, indent=2))
    if any(row["failures"] for profiles in results.values() for row in profiles.values()):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
