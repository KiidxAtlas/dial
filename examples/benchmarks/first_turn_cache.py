#!/usr/bin/env python3
"""Measure first-turn Anthropic cache reuse across synthetic Dial workspaces."""
import argparse
import json
import os
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

from cross_agent import agent_environment, binary_identity, parse_dial_json, run_agent_process

PROMPT = "Reply with just the benchmark code word from the repository instructions. Do not call tools."
FIXTURES = {"alpha": "copper", "bravo": "indigo", "charlie": "cedar", "delta": "quartz"}
SEQUENCE = [("seed", "alpha"), ("same_repo", "alpha"), *(
    ("cross_repo", name) for name in FIXTURES if name != "alpha"
)]
TOKEN_FIELDS = ("input_total", "uncached_input", "cache_read", "cache_write", "output")


def observation(process, expected):
    text, usage = parse_dial_json(process.stdout, require_cache_usage=True)
    failure = None
    if process.returncode:
        failure = "nonzero_exit"
    elif text is None:
        failure = "missing_result"
    elif text.strip() != expected:
        failure = "incorrect_reply"
    elif not usage["usage_complete"] or usage["input_total"] <= 0:
        failure = "missing_or_incomplete_usage"
    elif usage["requests"] != 1 or usage["tool_calls"]:
        failure = "not_one_tool_free_request"
    return {
        "status": failure or "observed",
        "exit_code": process.returncode,
        **{key: usage[key] if failure is None else None for key in TOKEN_FIELDS},
    }


def measure(executable, model, timeout, root):
    for repo, word in FIXTURES.items():
        path = root / repo
        path.mkdir()
        subprocess.run(["git", "init", "--quiet", "--template="], cwd=path, check=True,
                       env={k: v for k, v in os.environ.items() if not k.startswith("GIT_")})
        (path / "AGENTS.md").write_text(
            f"# {repo} benchmark workspace\n\nThe benchmark code word is {word}.\n",
            encoding="utf-8",
        )
    observations = []
    command = [executable, "-p", "--output-format", "json", "--provider", "anthropic",
               "--endpoint", "https://api.anthropic.com/v1", "--model", model,
               "--thinking", "off", "--max-time", str(timeout), PROMPT]
    for index, (kind, repo) in enumerate(SEQUENCE):
        # Separate local state even for the same-repo control: only the provider cache can carry over.
        env = agent_environment({"env": {"DIAL_HOME": "{trial_root}/dial-home"}},
                                {"trial_root": str(root / f"trial-{index}")})
        started = time.monotonic()
        try:
            process = run_agent_process(command, timeout=timeout + 10, cwd=root / repo,
                                        env=env, stdin=subprocess.DEVNULL)
            row = observation(process, FIXTURES[repo])
        except subprocess.TimeoutExpired:
            row = {"status": "timeout", "exit_code": None, **dict.fromkeys(TOKEN_FIELDS)}
        observations.append({"kind": kind, "repo": repo, "wall_seconds": round(time.monotonic() - started, 3), **row})
        if row["status"] != "observed":
            break
    same = next((row for row in observations if row["kind"] == "same_repo"), None)
    control = "unavailable" if same is None or same["cache_read"] is None else (
        "warm" if same["cache_read"] > 0 else "no_cache_read"
    )
    return {"same_repo_control": control, "observations": observations}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", required=True, help="exact Anthropic API model ID")
    parser.add_argument("--dial", default="dial", help="Dial executable to measure")
    parser.add_argument("--timeout", type=int, default=60, help="seconds per Dial run")
    parser.add_argument("--live", action="store_true", help="allow up to five paid Dial invocations")
    args = parser.parse_args(argv)
    if args.timeout < 1:
        parser.error("--timeout must be positive")
    report = {"provider": "anthropic", "model": args.model, "mode": "live" if args.live else "plan"}
    if not args.live:
        print(json.dumps({**report, "sequence": SEQUENCE}, indent=2))
        return 0
    if os.name != "posix":
        parser.error("the benchmark runner needs POSIX process groups")
    if not os.environ.get("ANTHROPIC_API_KEY"):
        parser.error("--live requires ANTHROPIC_API_KEY in the environment")
    executable = shutil.which(args.dial)
    if not executable or not shutil.which("git"):
        parser.error("--live requires the Dial executable and Git")
    executable = str(Path(executable).resolve())
    identity = binary_identity([executable])
    with tempfile.TemporaryDirectory(prefix="dial-first-turn-cache-") as tmp:
        run = measure(executable, args.model, args.timeout, Path(tmp))
    print(json.dumps({**report, "binary": identity, **run}, indent=2))
    return 0 if len(run["observations"]) == len(SEQUENCE) and all(
        row["status"] == "observed" for row in run["observations"]
    ) else 1


if __name__ == "__main__":
    raise SystemExit(main())
