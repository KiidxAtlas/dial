#!/usr/bin/env python3
"""`make bench`: pick a model, benchmark the installed `dial`, keep every result in one folder.

Nothing is built. The run measures a private copy of the `dial` found on PATH, so installing a new
build mid-run cannot mix two versions in one report. `bench_suite.py` runs and grades the suites;
this file only selects the model, prepares it in LM Studio and names the output directory:
`benchmarks/results/<time>-<provider>-<model>/`.
"""
import argparse
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import urllib.parse
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path.insert(0, str(HERE))

import bench_suite  # noqa: E402
import bench_targets  # noqa: E402
from bench_targets import TargetError  # noqa: E402

RESULTS = ROOT / "benchmarks" / "results"
# `headline` is the `local` suite under another name whenever both use one profile, as they do here.
SUITES = "local,efficiency"
NOT_CHAT = ("embedding", "rerank", "image", "audio")
LOCAL_ORDER = ("lm-studio", "mlx", "ollama", "llama-cpp")
SHOWN = 30


# ---------------------------------------------------------------- models


def is_local(selection):
    if selection.get("provider") == "mlx":
        return True
    host = urllib.parse.urlsplit(selection.get("base_url") or "").hostname or ""
    return host in ("localhost", "::1") or host.startswith("127.")


def chat_models(catalog):
    """Models `dial benchmark` can run, once each, local first. The catalog may list one model twice."""
    entries = catalog.get("models") if isinstance(catalog, dict) else None
    if not isinstance(entries, list):
        raise TargetError("`dial models --json` returned no `models` list")
    merged, rejected = {}, set()
    for entry in entries:
        selection = entry.get("selection") or {}
        provider, model = selection.get("provider"), selection.get("model")
        if not provider or not model:
            continue
        key = (provider, model)
        if (entry.get("metadata") or {}).get("kind") in NOT_CHAT:
            rejected.add(key)
        # Benchmarks need an endpoint, or for MLX a model directory.
        runnable = Path(model).is_dir() if provider == "mlx" else bool(selection.get("base_url"))
        if entry.get("available") is False or not runnable:
            continue
        merged.setdefault(key, {"provider": provider, "model": model, "base_url": selection.get("base_url"),
                                "local": is_local(selection), "status": ""})
        source = entry.get("source") or ""
        if provider == "lm-studio" and "·" in source:
            merged[key]["status"] = source.split("·", 1)[1].strip()

    def order(item):
        rank = LOCAL_ORDER.index(item["provider"]) if item["provider"] in LOCAL_ORDER else len(LOCAL_ORDER)
        return (not item["local"], rank, item["status"] != "loaded", item["provider"], item["model"])
    return sorted((item for key, item in merged.items() if key not in rejected), key=order)


def matching(models, text):
    words = text.lower().split()
    return [item for item in models if all(word in f"{item['provider']}/{item['model']}".lower() for word in words)]


def named_model(models, text):
    """The model MODEL= names, or None when it needs the picker. A cloud model must be named in full:
    a fragment never starts a run that costs money."""
    full = [item for item in models if f"{item['provider']}/{item['model']}" == text]
    exact = full or [item for item in models if item["model"] == text]
    if len(exact) == 1:
        return exact[0]
    found = exact or matching(models, text)
    return found[0] if len(found) == 1 and found[0]["local"] else None


def describe(item):
    where = item["status"] or "local" if item["local"] else "cloud, uses your account"
    return f"{item['provider']}/{item['model']}  ({where})"


def pick(models, text="", ask=input, say=print):
    """Choose by number, or type part of a name to search. The first list shows local models only."""
    while True:
        found = matching(models, text) if text else [item for item in models if item["local"]] or models
        if not found:
            say(f"No model matches '{text}'.")
        for number, item in enumerate(found[:SHOWN], 1):
            say(f"{number:3}  {describe(item)}")
        if len(found) > SHOWN:
            say(f"     … {len(found) - SHOWN} more; type more of the name")
        cloud = sum(not item["local"] for item in models)
        hint = f" ({cloud} cloud models are searchable)" if not text and cloud else ""
        answer = ask(f"Number, or part of a name to search{hint}; q to quit: ").strip()
        if answer.lower() == "q":
            return None
        if answer.isdigit() and 1 <= int(answer) <= min(len(found), SHOWN):
            return found[int(answer) - 1]
        if answer.isdigit() and not matching(models, answer):
            say(f"Choose 1-{min(len(found), SHOWN)}.")
            continue
        text = answer


# ---------------------------------------------------------------- LM Studio


def lms(*arguments):
    executable = shutil.which("lms") or str(Path.home() / ".lmstudio" / "bin" / "lms")
    try:
        result = subprocess.run([executable, *arguments], capture_output=True, text=True, timeout=900)
    except (OSError, subprocess.SubprocessError) as error:
        raise TargetError(f"could not run `lms {arguments[0]}`: {error}. Load the model in LM Studio, then rerun") from error
    if result.returncode:
        raise TargetError(f"`lms {' '.join(arguments)}` failed: {(result.stderr or result.stdout).strip()}")


def lm_studio_target(item, dry_run, fetch=bench_targets.fetch_lmstudio_models, run_lms=lms):
    """Resolve the model on the server Dial uses, loading it first if needed. Returns (target, notes, loaded_here)."""
    server = bench_targets.lmstudio_root(
        {"LM_STUDIO_BASE_URL": os.environ.get("LM_STUDIO_BASE_URL") or item["base_url"]})
    payload = fetch(server)
    entries = [entry for entry in payload.get("data") or [] if entry.get("type") in bench_targets.CHAT_TYPES]
    others = [entry["id"] for entry in entries if entry.get("state") == "loaded" and entry["id"] != item["model"]]
    notes = [f"also loaded in LM Studio, which can slow this run: {', '.join(others)}"] if others else []
    entry = next((entry for entry in entries if entry.get("id") == item["model"]), None)
    if entry is None:
        raise TargetError(f"{item['model']} is not a chat model on {server}")
    loaded_here = False
    if entry.get("state") != "loaded":
        if dry_run:
            notes.append("not loaded; a real run loads it and unloads it afterwards")
            payload = {"data": [dict(entry, state="loaded")]}
        else:
            if not is_local({"base_url": server}):
                raise TargetError(f"{item['model']} is not loaded on {server}; load it there, then rerun")
            context = min(bench_targets.SHARED_LIMITS["context_window"],
                          entry.get("max_context_length") or bench_targets.SHARED_LIMITS["context_window"])
            print(f"Loading {item['model']} in LM Studio ({context} token context)…", file=sys.stderr)
            run_lms("load", item["model"], "--identifier", item["model"], "--context-length", str(context), "--yes")
            loaded_here = True
            payload = fetch(server)
    target = bench_targets.pick_local_model(payload, item["model"])
    target["server"] = server
    return target, notes, loaded_here


# ---------------------------------------------------------------- run


def run_name(item):
    model = Path(item["model"]).name if item["provider"] == "mlx" else item["model"]
    return re.sub(r"[^A-Za-z0-9._]+", "-", f"{item['provider']}-{model}").strip("-.")[:100]


def resolve_target(item, dry_run):
    notes, loaded_here = [], False
    if item["provider"] == "lm-studio":
        target, notes, loaded_here = lm_studio_target(item, dry_run)
    else:
        target = {"provider": item["provider"], "model": item["model"], "allow_remote": not item["local"],
                  "credential": f"Dial's configured {item['provider']} sign-in or API key"}
    # A finished run is a measurement whatever its score; only a BASELINE regression or an error fails it.
    target.update(name=run_name(item), command="make bench", resolved_from="your selection in `dial models`",
                  limits={"minimum_correctness": 0.0}, any_score=True)
    return target, notes, loaded_here


def stop(*_):
    raise KeyboardInterrupt


def main(argv=None):
    environ = os.environ
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("model", nargs="?", default=environ.get("MODEL") or "",
                        help="model ID, provider/model, or part of a name (default: choose from a list)")
    parser.add_argument("--dial", default=environ.get("DIAL_BIN") or "dial", help="default: dial on PATH")
    parser.add_argument("--suites", default=environ.get("SUITES") or SUITES)
    parser.add_argument("--reps", default=environ.get("REPS") or None, help="1-10 (default 3)")
    parser.add_argument("--baseline", default=environ.get("BASELINE") or None, help="an earlier results directory")
    parser.add_argument("--out-root", default=str(RESULTS))
    parser.add_argument("--dry-run", action="store_true", help="choose and plan; run and load nothing")
    args = parser.parse_args(argv)

    dial = shutil.which(args.dial)
    if not dial:
        print(f"bench: `{args.dial}` not found; run `make update` to install Dial", file=sys.stderr)
        return 2
    # Refuse bad options before asking for a model or loading one.
    options = ["--suites", args.suites, "--out-root", args.out_root]
    for flag, value in (("--reps", args.reps), ("--baseline", args.baseline)):
        options += [flag, value] if value else []
    options += ["--dry-run"] if args.dry_run else []
    bench_suite.parse_args(options)

    loaded_here = None
    with tempfile.TemporaryDirectory(prefix="dial-bench-") as directory:
        copy = Path(directory) / Path(dial).name
        shutil.copy2(dial, copy)
        try:
            print(f"Dial: {bench_suite.binary_identity(copy)['version_output']} from {dial}", file=sys.stderr)
            models = chat_models(bench_targets.fetch_catalog(copy, None))
            item = named_model(models, args.model) if args.model else None
            if item is None:
                if not sys.stdin.isatty():
                    found = matching(models, args.model)[:SHOWN] if args.model else []
                    raise TargetError("set MODEL to one exact provider/model"
                                      + ("; matches:\n  " + "\n  ".join(map(describe, found)) if found else
                                         f"; nothing matches '{args.model}'" if args.model else ""))
                item = pick(models, args.model)
                if item is None:
                    return 130
            target, notes, loaded = resolve_target(item, args.dry_run)
            loaded_here = item["model"] if loaded else None
            print(f"Model: {describe(item)}", file=sys.stderr)
            return bench_suite.main(["--dial", str(copy), *options], target=target, prefix="", dial_source=dial,
                                    extra_notes=notes)
        except TargetError as error:
            print(f"bench: {error}", file=sys.stderr)
            return 2
        except (KeyboardInterrupt, EOFError):
            print(f"\nbench: stopped; any partial results are in {args.out_root}", file=sys.stderr)
            return 130
        finally:
            if loaded_here:
                try:
                    lms("unload", loaded_here)
                except TargetError as error:
                    print(f"bench: {loaded_here} is still loaded: {error}", file=sys.stderr)


if __name__ == "__main__":
    # Closing the terminal or `kill` must also remove the private copy and unload the model.
    for name in ("SIGTERM", "SIGHUP"):
        if hasattr(signal, name):
            signal.signal(getattr(signal, name), stop)
    raise SystemExit(main())
