#!/usr/bin/env python3
"""Preview or remove known build outputs and stale scratch from the umbrella checkout."""
import argparse
import io
import os
from pathlib import Path
import stat
import subprocess
import sys
import time

SCRIPTS_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPTS_DIR.parent
ROOT = REPO_ROOT.parent
sys.dont_write_bytecode = True

CARGO_TARGETS = (
    "target",
    "dial/apps/desktop/target",
    "dial/apps/desktop/src-tauri/target",
)
BUILD_OUTPUTS = (
    "dial/apps/desktop/dist",
    "dial/apps/desktop/node_modules/.vite",
    "dial/apps/desktop/.tmp/ui-preview",
    "dial/apps/desktop/src-tauri/resources/macos-guest/dial-mac-guest",
    "dial/apps/desktop/src-tauri/resources/macos-guest/dial-mac-prepare",
    "dial/apps/desktop/src-tauri/resources/macos-guest/dial-tools.iso",
    "dial-web/.nuxt",
    "dial-web/.nitro",
    "dial-web/.output",
    "dial-web/dist",
    "dial-web/node_modules/.cache",
)
# Scratch directories that sessions and tests fill with temporary checkouts, homes and logs.
SCRATCH_DIRS = (".tmp", "dial/.tmp", "dial-web/.tmp")
# Handled with their Cargo locks and session leases instead.
SCRATCH_KEEP = {"cargo-target", "preflight"}
# A scratch entry with nothing written for this long is not in use by a live session or test.
SCRATCH_IDLE_HOURS = 24
SCRATCH_SHOWN = 20
# Harbor mounts this as CARGO_TARGET_DIR. Keep its separate offline registry volume.
BENCHMARK_VOLUME = "dial-linux-target"


def local_path(root, path):
    """Do not descend through a symlink, including an intermediate directory."""
    return not any(p.is_symlink() for p in (path, *path.parents) if p.is_relative_to(root))


def written_since(path, cutoff):
    """Whether anything under `path` (not following symlinks) was modified at or after `cutoff`."""
    pending = [path]
    while pending:
        current = pending.pop()
        try:
            info = os.lstat(current)
        except OSError:
            continue
        if info.st_mtime >= cutoff:
            return True
        if stat.S_ISDIR(info.st_mode):
            try:
                pending.extend(os.path.join(current, name) for name in os.listdir(current))
            except OSError:
                return True  # Unreadable: leave it alone.
    return False


def stale_scratch(root, now=None):
    cutoff = (time.time() if now is None else now) - SCRATCH_IDLE_HOURS * 3600
    found = []
    for name in SCRATCH_DIRS:
        scratch = root / name
        if not scratch.is_dir() or not local_path(root, scratch):
            continue
        for entry in sorted(os.scandir(scratch), key=lambda e: e.name):
            path = Path(entry.path)
            if entry.name in SCRATCH_KEEP or entry.is_symlink():
                continue
            if not written_since(path, cutoff):
                found.append((path, None))
    return found


def clean_local(root, dry_run):
    sys.path.insert(0, str(SCRIPTS_DIR))
    import clean

    if clean.fcntl is None:
        raise OSError("Local cleanup needs file locking (macOS, Linux or WSL).")
    cargo = [(root / name, None) for name in CARGO_TARGETS]
    for name in ("", "dial", "dial/apps/desktop", "dial/apps/desktop/src-tauri", "dial-learn", "dial-web"):
        project = root / name
        if local_path(root, project):
            # Ignore CARGO_TARGET_DIR: a shell may point it outside this checkout.
            for path, lease in clean.candidates(project, "target"):
                if name == "dial" or path != project / "target":
                    cargo.append((path, lease))
    outputs = [(root / name, None) for name in BUILD_OUTPUTS]
    clean.clean_paths(root, [(p, lease) for p, lease in cargo if local_path(root, p)], dry_run)
    clean.clean_paths(root, [(p, lease) for p, lease in outputs if local_path(root, p)], dry_run,
                      cargo=False)
    # Tests leave thousands of small temporary directories; list the first few, then a count.
    scratch = stale_scratch(root)
    print(f"Scratch idle for {SCRATCH_IDLE_HOURS}h or more ({len(scratch)} entries):")
    report = io.StringIO()
    clean.clean_paths(root, scratch, dry_run, report, cargo=False)
    lines = report.getvalue().splitlines()
    shown = lines[:SCRATCH_SHOWN] + lines[-1:] if len(lines) > SCRATCH_SHOWN + 1 else lines
    if len(lines) > SCRATCH_SHOWN + 1:
        shown.insert(SCRATCH_SHOWN, f"... and {len(lines) - SCRATCH_SHOWN - 1} more")
    print("\n".join(shown))


def clean_benchmark_volume(dry_run):
    volumes = subprocess.check_output(["docker", "volume", "ls", "--format", "{{.Name}}"], text=True)
    if BENCHMARK_VOLUME not in volumes.splitlines():
        print(f"Docker volume {BENCHMARK_VOLUME} is already absent.")
    elif dry_run:
        print(f"would remove Docker volume {BENCHMARK_VOLUME} (if not in use)")
    else:
        # Docker refuses removal while a container references the volume. Never force it.
        subprocess.run(["docker", "volume", "rm", BENCHMARK_VOLUME], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--apply", action="store_true", help="delete instead of previewing")
    parser.add_argument("--benchmark-docker", action="store_true", help="clean only the Harbor Docker build volume")
    args = parser.parse_args()
    try:
        if args.benchmark_docker:
            clean_benchmark_volume(not args.apply)
        else:
            clean_local(ROOT, not args.apply)
    except (OSError, subprocess.CalledProcessError) as error:
        print(f"Cleanup failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
