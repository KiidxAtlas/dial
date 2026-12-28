#!/usr/bin/env python3
"""Model targets for `make benchmark-local` / `make benchmark-sonnet`, and their comparison.

Resolution only; `bench_suite.py --target` runs the suites. Both targets render one shared profile
(same task set, repetitions, deadline, correctness floor and context budget), so their reports are
comparable. Nothing falls back silently: an ambiguous or missing model is an error.

- local:  the model LM Studio reports as loaded (`/api/v0/models`, state=loaded, type llm/vlm).
- sonnet: Anthropic Sonnet (default 5.5), resolved to an exact ID from Dial's own model catalog
          (`dial models anthropic --json`, provider `anthropic` only, never an OpenRouter alias).

`python3 bench_targets.py compare` prints the two latest non-dry-run reports side by side;
`python3 bench_targets.py resolve local|sonnet` prints the resolved target and runs nothing.
"""
import argparse
import json
import os
import re
import subprocess
import sys
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path.insert(0, str(HERE))

import compare  # noqa: E402

TARGETS = ("local", "sonnet")
DEFAULT_LMSTUDIO = "http://127.0.0.1:1234"
DEFAULT_SONNET = "5.5"
CHAT_TYPES = ("llm", "vlm")
# Shared limits: one definition for both targets, so local and Sonnet reports stay comparable.
SHARED_LIMITS = {"repetitions": 3, "case_timeout_secs": 180, "minimum_correctness": 1.0, "context_window": 32768}


class TargetError(Exception):
    """The requested target cannot be resolved; the message says why and what to set."""


# ---------------------------------------------------------------- local (LM Studio)


def lmstudio_root(environ=None):
    """Server root for `/api/v0`. Dial's own override (LM_STUDIO_BASE_URL, an OpenAI `/v1` URL)
    wins, then bench-suite's LMSTUDIO_URL, then LM Studio's default."""
    environ = os.environ if environ is None else environ
    url = environ.get("LM_STUDIO_BASE_URL") or environ.get("LMSTUDIO_URL") or DEFAULT_LMSTUDIO
    url = url.strip().rstrip("/")
    return url[:-3] if url.endswith("/v1") else url


def fetch_lmstudio_models(root, timeout=3):
    url = root + "/api/v0/models"
    try:
        with urllib.request.urlopen(url, timeout=timeout) as response:
            return json.loads(response.read())
    except Exception as error:  # noqa: BLE001 - every failure becomes one clear message
        raise TargetError(f"LM Studio is not reachable at {url}: {error}. Start its server, or set "
                          "LM_STUDIO_BASE_URL to the URL Dial uses.") from error


def pick_local_model(payload, requested=None):
    """Return the loaded chat model to measure; embeddings and unloaded models never qualify."""
    entries = payload.get("data") if isinstance(payload, dict) else None
    if not isinstance(entries, list):
        raise TargetError("LM Studio /api/v0/models returned no `data` list")
    loaded = [entry for entry in entries if isinstance(entry, dict) and entry.get("state") == "loaded"]
    chat = [entry for entry in loaded if entry.get("type") in CHAT_TYPES]
    ids = [entry.get("id") for entry in chat]
    if requested:
        match = next((entry for entry in chat if entry.get("id") == requested), None)
        if match is None:
            raise TargetError(f"MODEL={requested} is not a loaded LM Studio chat model; loaded: "
                              + (", ".join(ids) or "none"))
    elif not chat:
        skipped = [f"{entry.get('id')} ({entry.get('type')})" for entry in loaded]
        raise TargetError("no chat model is loaded in LM Studio"
                          + (f"; loaded but not chat models: {', '.join(skipped)}" if skipped else "")
                          + ". Load one (e.g. `lms load <model>`), then rerun.")
    elif len(chat) > 1:
        raise TargetError(f"{len(chat)} chat models are loaded in LM Studio ({', '.join(ids)}); "
                          "pick one with MODEL=<id>")
    else:
        match = chat[0]
    return {
        "name": "local", "provider": "lm-studio", "model": match.get("id"), "type": match.get("type"),
        "loaded_context_length": match.get("loaded_context_length"),
        "max_context_length": match.get("max_context_length"),
        "quantization": match.get("quantization"), "arch": match.get("arch"),
        "compatibility_type": match.get("compatibility_type"),
        "resolved_from": "MODEL (verified loaded)" if requested else "the single loaded LM Studio chat model",
        "allow_remote": False,
    }


def resolve_local(requested=None, environ=None, fetch=fetch_lmstudio_models):
    root = lmstudio_root(environ)
    target = pick_local_model(fetch(root), requested)
    target["server"] = root
    return target


# ---------------------------------------------------------------- sonnet (Anthropic)


def sonnet_pattern(requested):
    """`5.5`, `5-5`, `sonnet-5.5` -> regex over Anthropic IDs; a full `claude-...` ID is exact."""
    text = (requested or DEFAULT_SONNET).strip()
    if text.startswith("claude-"):
        if not text.startswith("claude-sonnet-"):
            raise TargetError(f"MODEL={text} is not a Sonnet model ID")
        return re.compile(re.escape(text) + r"$")
    version = re.sub(r"^(claude-)?sonnet-", "", text).replace(".", "-")
    if not re.fullmatch(r"\d+(-\d+)*", version):
        raise TargetError(f"MODEL={text} is neither a Sonnet version (e.g. 5.5) nor a claude-sonnet-* ID")
    return re.compile(r"claude-sonnet-" + re.escape(version) + r"(-\d{8})?$")


def _model_id(entry):
    return (entry.get("selection") or {}).get("model") or ""


def pick_sonnet_model(catalog, requested=None):
    """Resolve one exact Anthropic model from `dial models --json` output; never another provider."""
    label = (requested or DEFAULT_SONNET).strip()
    models = catalog.get("models") if isinstance(catalog, dict) else None
    if not isinstance(models, list):
        raise TargetError("Dial's model catalog returned no `models` list")
    anthropic = [entry for entry in models if isinstance(entry, dict)
                 and (entry.get("selection") or {}).get("provider") == "anthropic"]
    pattern = sonnet_pattern(label)
    matches = [entry for entry in anthropic if pattern.match(_model_id(entry))]
    if not matches:
        sonnets = sorted({_model_id(entry) for entry in anthropic if "sonnet" in _model_id(entry)})
        raise TargetError(f"Sonnet {label} is not in Dial's Anthropic catalog; available Sonnet IDs: "
                          + (", ".join(sonnets) or "none (is an Anthropic sign-in or API key configured?)")
                          + ". Set MODEL= to one of them; there is no automatic fallback.")
    ids = sorted({_model_id(entry) for entry in matches})
    if len(ids) > 1:
        # An undated alias plus dated snapshots: the alias is the exact ID asked for; otherwise ask.
        undated = [entry for entry in matches if not re.search(r"-\d{8}$", _model_id(entry))]
        if len(undated) != 1:
            raise TargetError(f"Sonnet {label} is ambiguous in Dial's catalog ({', '.join(ids)}); "
                              "set MODEL=<exact id>")
        match = undated[0]
    else:
        match = matches[0]
    if match.get("available") is False:
        raise TargetError(f"{_model_id(match)} is listed but not available: sign in with "
                          "`dial login anthropic` or configure an Anthropic API key")
    selection = match["selection"]
    return {
        "name": "sonnet", "provider": "anthropic", "model": selection["model"], "requested": label,
        "catalog_context_window": selection.get("context_window"), "catalog_source": match.get("source"),
        "resolved_from": "Dial's model catalog (`dial models anthropic --json`)",
        "credential": "Dial's configured Anthropic sign-in or API key (shared auth, not --isolated-auth)",
        "allow_remote": True,
    }


def fetch_catalog(dial, provider="anthropic"):
    command = [str(dial or "dial"), "models", *([provider] if provider else []), "--json"]
    try:
        result = subprocess.run(command, capture_output=True, text=True, timeout=120, cwd=ROOT)
    except (OSError, subprocess.SubprocessError) as error:
        raise TargetError(f"`{' '.join(command)}` failed: {error}") from error
    if result.returncode != 0:
        raise TargetError(f"`{' '.join(command)}` exited {result.returncode}: {result.stderr.strip()}")
    try:
        return json.loads(result.stdout)
    except ValueError as error:
        raise TargetError(f"`{' '.join(command)}` printed invalid JSON: {error}") from error


def resolve_sonnet(dial, requested=None, fetch=fetch_catalog):
    return pick_sonnet_model(fetch(dial), requested)


def resolve(name, requested=None, dial=None, environ=None):
    if name == "local":
        return resolve_local(requested, environ)
    if name == "sonnet":
        return resolve_sonnet(dial, requested)
    raise TargetError(f"unknown target {name}; choose {', '.join(TARGETS)}")


# ---------------------------------------------------------------- shared profile


def render_target_profile(target, limits=None):
    limits = dict(SHARED_LIMITS, **(limits or target.get("limits") or {}))
    return "\n".join([
        f"# Generated for `{target.get('command') or 'make benchmark-' + target['name']}`; every target shares the limits below.",
        "[machine]",
        f"repetitions = {limits['repetitions']}",
        f"case_timeout_secs = {limits['case_timeout_secs']}",
        f"minimum_correctness = {limits['minimum_correctness']}",
        f"allow_remote = {'true' if target['allow_remote'] else 'false'}",
        "",
        "[[configurations]]",
        f"name = {json.dumps(target['name'])}",
        f"provider = {json.dumps(target['provider'])}",
        f"model = {json.dumps(target['model'])}",
        f"context_window = {limits['context_window']}",
        "",
    ])


def target_notes(target, limits=None):
    limits = dict(SHARED_LIMITS, **(limits or {}))
    notes = [f"target {target['name']}: provider {target['provider']}, model `{target['model']}` "
             f"(resolved from {target['resolved_from']})"]
    loaded = target.get("loaded_context_length")
    if target["provider"] == "lm-studio":
        notes.append(f"LM Studio server {target.get('server')}: loaded context {loaded if loaded else 'unknown'}"
                     f" of max {target.get('max_context_length') or 'unknown'}")
        if loaded and loaded < limits["context_window"]:
            notes.append(f"loaded context {loaded} is below the shared context budget {limits['context_window']}; "
                         "the runtime caps to the loaded context, so the targets are not equally budgeted")
    elif target["allow_remote"]:
        cost = "spends Anthropic quota" if target["provider"] == "anthropic" else "may spend quota or credits"
        notes.append(f"remote inference via {target['credential']}; {cost}")
    return notes


# ---------------------------------------------------------------- comparison


def latest_report(out_root, target):
    """Newest non-dry-run suite directory whose summary names this target."""
    candidates = []
    for summary_path in Path(out_root).glob("suite-*/summary.json"):
        try:
            summary = json.loads(summary_path.read_text())
        except (OSError, ValueError):
            continue
        if (summary.get("target") or {}).get("name") == target and not summary.get("dry_run"):
            candidates.append((summary.get("created_at") or "", summary_path.parent.name, summary_path.parent, summary))
    if not candidates:
        return None, None
    _, _, directory, summary = max(candidates, key=lambda item: item[:2])
    return directory, summary


def _metric(config, key, kind=None):
    value = ((config or {}).get("metrics") or {}).get(key)
    if value is None:
        return "unknown"
    if kind == "ratio":
        return f"{value:.0%}"
    if kind == "ms":
        return f"{value / 1000:.1f} s"
    return str(value)


def _verdict(local_dir, left, sonnet_dir, right):
    if not (left.get("report") and right.get("report")):
        return "not compared (no report)"
    try:
        result = compare.compare(json.loads((Path(local_dir) / left["report"]).read_text()),
                                 json.loads((Path(sonnet_dir) / right["report"]).read_text()))
    except (OSError, ValueError, KeyError, TypeError) as error:
        return f"not comparable: {error}"
    if result["regressed_cases"]:
        return "sonnet fails " + ", ".join(result["regressed_cases"]) + " that local passed"
    if result["correctness_nonregressing"] is None:
        return "inconclusive (local passed no case)"
    return "sonnet passes every case local passed"


def compare_targets(local_dir, local, sonnet_dir, sonnet):
    """Markdown: one row per suite, plus compare.py's case-level verdict (local as the baseline)."""
    def who(summary):
        target = summary.get("target") or {}
        extra = f", loaded context {target['loaded_context_length']}" if target.get("loaded_context_length") else ""
        return f"{target.get('provider')} `{target.get('model')}`{extra}"
    lines = ["# Local vs Sonnet", "", f"- local: `{local_dir}` — {who(local)}",
             f"- sonnet: `{sonnet_dir}` — {who(sonnet)}"]
    if local.get("repetitions") != sonnet.get("repetitions"):
        lines.append(f"- WARNING: repetitions differ ({local.get('repetitions')} vs {sonnet.get('repetitions')})")
    if (local.get("binary") or {}).get("sha256") != (sonnet.get("binary") or {}).get("sha256"):
        lines.append("- WARNING: the two runs used different Dial binaries")
    lines += ["", "| Suite | Correctness local | Correctness sonnet | Time local | Time sonnet | Tokens local | Tokens sonnet | Cases (sonnet vs local) |",
              "| --- | --- | --- | --- | --- | --- | --- | --- |"]
    suites = {suite["name"]: suite for suite in sonnet.get("suites", [])}
    for left in local.get("suites", []):
        right = suites.get(left["name"])
        if not right or not left.get("configurations") or not right.get("configurations"):
            continue
        a, b = left["configurations"][0], right["configurations"][0]
        lines.append("| " + " | ".join([
            left["name"], _metric(a, "correctness", "ratio"), _metric(b, "correctness", "ratio"),
            _metric(a, "elapsed_ms_total", "ms"), _metric(b, "elapsed_ms_total", "ms"),
            _metric(a, "tokens"), _metric(b, "tokens"),
            _verdict(local_dir, left, sonnet_dir, right).replace("|", "\\|")]) + " |")
    lines += ["", "Correctness first; time and tokens only mean something for matched successes. "
              "Unknown is not zero.", ""]
    return "\n".join(lines)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command")
    cmp_parser = sub.add_parser("compare", help="compare the latest local and sonnet suite reports")
    cmp_parser.add_argument("--out-root", default=None, help="default $CARGO_TARGET_DIR/benchmarks")
    cmp_parser.add_argument("--local", default=os.environ.get("LOCAL_REPORT") or None, help="local suite directory")
    cmp_parser.add_argument("--sonnet", default=os.environ.get("SONNET_REPORT") or None, help="sonnet suite directory")
    resolve_parser = sub.add_parser("resolve", help="print the resolved target as JSON; runs nothing")
    resolve_parser.add_argument("target", choices=TARGETS)
    resolve_parser.add_argument("--model", default=os.environ.get("MODEL") or None)
    resolve_parser.add_argument("--dial", default=os.environ.get("DIAL_BIN") or "dial")
    args = parser.parse_args(argv)
    if args.command is None:
        parser.error("choose a command: compare or resolve")
    if args.command == "resolve":
        try:
            print(json.dumps(resolve(args.target, args.model, args.dial), indent=2))
        except TargetError as error:
            print(f"benchmark-{args.target}: {error}", file=sys.stderr)
            return 2
        return 0
    out_root = Path(args.out_root or Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "target") / "benchmarks")
    if not out_root.is_absolute():
        out_root = ROOT / out_root
    found = {}
    for name in TARGETS:
        explicit = getattr(args, name)
        if explicit:
            directory = Path(explicit)
            found[name] = (directory, json.loads((directory / "summary.json").read_text()))
        else:
            found[name] = latest_report(out_root, name)
    missing = [name for name, (directory, _) in found.items() if directory is None]
    if missing:
        print(f"benchmark-compare: no completed {' or '.join(missing)} report under {out_root}; "
              "run `make benchmark-local` / `make benchmark-sonnet` first", file=sys.stderr)
        return 2
    print(compare_targets(found["local"][0], found["local"][1], found["sonnet"][0], found["sonnet"][1]))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
