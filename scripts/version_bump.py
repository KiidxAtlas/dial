#!/usr/bin/env python3
"""Bump a release version in every area that app's release flow touches.

Usage: version_bump.py desktop|engine VERSION [--engine-rev SHA|auto]

Desktop bumps package.json, package-lock.json, src-tauri/Cargo.toml,
src-tauri/Cargo.lock, src-tauri/tauri.conf.json and packaging/engine/VERSION.
An optional desktop engine pin must be a local dial-engine commit (auto uses HEAD).
Engine bumps Cargo.toml, Cargo.lock (workspace crates) and CHANGELOG.md.
"""
import argparse
import datetime
import json
import pathlib
import re
import subprocess
import sys

REPO_URL = "https://github.com/KiidxAtlas/dial"
DESKTOP_REPO_URL = "https://github.com/KiidxAtlas/dial-desktop"


def workspace_crates(root):
    """Package names of the root crate and every crate under crates/."""
    names = set()
    for manifest in [root / "Cargo.toml", *sorted((root / "crates").glob("*/Cargo.toml"))]:
        section = re.search(r"^\[package\]\n(.*?)(?=^\[|\Z)", manifest.read_text(), re.M | re.S)
        name = section and re.search(r'^name = "([^"]+)"', section.group(1), re.M)
        if not name:
            raise SystemExit(f"could not find the package name in {manifest}")
        names.add(name.group(1))
    return names


def bump_lock(text, names, version):
    """Set the version of the named workspace packages in a Cargo.lock.

    A workspace package has no `source` line; a registry or git package of the same name is left
    alone. Every name must be found exactly once, so a stale entry cannot slip through `--locked`.
    """
    found = []

    def replace(match):
        if match.group(2) not in names:
            return match.group(0)
        found.append(match.group(2))
        return match.group(1) + f'version = "{version}"'

    updated = re.sub(r'(name = "([^"\n]+)"\n)version = "[^"\n]+"(?!\nsource = )', replace, text)
    missing = sorted(names - set(found))
    if missing:
        raise SystemExit(f"Cargo.lock has no workspace entry for: {', '.join(missing)}")
    if len(found) != len(names):
        raise SystemExit("Cargo.lock lists a workspace package more than once")
    return updated


def set_version(text, table, label, version):
    section = re.search(rf"^\[{re.escape(table)}\]\r?\n(.*?)(?=^\[|\Z)", text, re.M | re.S)
    if not section:
        raise SystemExit(f"could not find [{table}] in {label}")
    body, count = re.subn(r'^version = "[^"]+"', f'version = "{version}"', section.group(1), count=1, flags=re.M)
    if count != 1:
        raise SystemExit(f"could not find the version in [{table}] of {label}")
    return text[:section.start(1)] + body + text[section.end(1):]


def resolve_engine_rev(root, rev):
    """Resolve auto or verify a full commit SHA in the sibling engine checkout."""
    sha = r"[0-9a-f]{40}"
    if rev != "auto" and not re.fullmatch(sha, rev.lower()):
        raise SystemExit("--engine-rev must be a full 40-character commit SHA or auto")
    if not (root / ".git").exists():
        raise SystemExit(f"not an engine checkout: {root}")
    ref = "HEAD" if rev == "auto" else rev.lower()
    result = subprocess.run(
        ["git", "-C", str(root), "rev-parse", "--verify", "--end-of-options", f"{ref}^{{commit}}"],
        capture_output=True, text=True,
    )
    commit = result.stdout.strip()
    if result.returncode or not re.fullmatch(sha, commit) or (rev != "auto" and ref != commit):
        raise SystemExit(f"--engine-rev {rev} does not identify a full commit in {root}")
    return commit


def set_engine_rev(text, rev):
    """Replace only the revision in the desktop's inline dial-client dependency."""
    section = re.search(r"^\[dependencies\]\r?\n(.*?)(?=^\[|\Z)", text, re.M | re.S)
    if section:
        body, count = re.subn(
            r'(^[ \t]*dial-client[ \t]*=[ \t]*\{(?:[^}\r\n]*?,)?[ \t]*rev[ \t]*=[ \t]*")[^"\r\n]+(?=")',
            lambda match: match.group(1) + rev, section.group(1), flags=re.M,
        )
        if count == 1:
            return text[:section.start(1)] + body + text[section.end(1):]
    raise SystemExit("could not find one dial-client rev in [dependencies] of src-tauri/Cargo.toml")


def bump_desktop(root, version, engine_rev=None):
    # Compute every file first; nothing is written until all of them are known to be valid.
    writes = {}

    pkg = root / "package.json"
    data = json.loads(pkg.read_text())
    data["version"] = version
    writes[pkg] = json.dumps(data, indent=2) + "\n"

    lock = root / "package-lock.json"
    data = json.loads(lock.read_text())
    data["version"] = version
    if "" in data.get("packages", {}):
        data["packages"][""]["version"] = version
    writes[lock] = json.dumps(data, indent=2) + "\n"

    cargo = root / "src-tauri" / "Cargo.toml"
    if engine_rev is None:
        cargo_text = cargo.read_text()
    else:
        cargo_text = set_engine_rev(cargo.read_bytes().decode("utf-8"), engine_rev)
    writes[cargo] = set_version(cargo_text, "package", "src-tauri/Cargo.toml", version)

    lock = root / "src-tauri" / "Cargo.lock"
    writes[lock] = bump_lock(lock.read_text(), {"dial-desktop"}, version)

    conf = root / "src-tauri" / "tauri.conf.json"
    data = json.loads(conf.read_text())
    data["version"] = version
    writes[conf] = json.dumps(data, indent=2) + "\n"

    writes[root / "packaging" / "engine" / "VERSION"] = f"v{version}\n"

    for path, text in writes.items():
        if path == cargo and engine_rev is not None:
            path.write_bytes(text.encode("utf-8"))
        else:
            path.write_text(text)
    pin_note = "the dial-client rev in src-tauri/Cargo.toml is not changed by this script"
    if engine_rev is not None:
        pin_note = f"dial-client is pinned to {engine_rev}; refresh src-tauri/Cargo.lock with Cargo"
    print(
        f"note: packaging/engine/VERSION now names engine v{version}; that engine release must exist, and {pin_note}",
        file=sys.stderr,
    )


def bump_engine(root, version):
    # Compute every file first; nothing is written until all of them are known to be valid.
    cargo = root / "Cargo.toml"
    cargo_text = set_version(cargo.read_text(), "workspace.package", "Cargo.toml", version)

    lock = root / "Cargo.lock"
    lock_text = bump_lock(lock.read_text(), workspace_crates(root), version)

    changelog = root / "CHANGELOG.md"
    log = changelog.read_text()
    heading = "## [Unreleased]\n"
    if log.count(heading) != 1:
        raise SystemExit("CHANGELOG.md must have exactly one [Unreleased] section")
    start = log.index(heading) + len(heading)
    rest = log[start:]
    nxt = re.search(r"^## \[", rest, re.M)
    entries = rest[:nxt.start()] if nxt else rest
    entries = re.split(r"^\[[^\]\n]+\]:", entries, maxsplit=1, flags=re.M)[0]
    if not entries.strip():
        raise SystemExit("the [Unreleased] section is empty; describe the release first")
    date = datetime.date.today().isoformat()
    log = log[:start] + f"\n## [{version}] - {date}\n" + rest
    versions, refs = parse_changelog(log)
    if versions[0] != version:
        raise SystemExit(f"CHANGELOG.md latest release must be {version}")
    unreleased = f"[Unreleased]: {REPO_URL}/compare/v{versions[0]}...HEAD"
    if "Unreleased" in refs:
        match = refs["Unreleased"]
        log = log[:match.start()] + unreleased + log[match.end():]
    else:
        log = log.rstrip() + "\n\n" + unreleased + "\n"
    if version not in refs:
        log = log.rstrip() + "\n" + f"[{version}]: {REPO_URL}/tree/v{version}\n"
    cargo.write_text(cargo_text)
    lock.write_text(lock_text)
    changelog.write_text(log)


def parse_changelog(text):
    headings = re.findall(r"^## \[([^\]\n]+)\](?: - \d{4}-\d{2}-\d{2})?[ \t]*$", text, re.M)
    if not headings or headings[0] != "Unreleased":
        raise SystemExit("CHANGELOG.md needs one leading [Unreleased]")
    refs = {}
    for match in re.finditer(r"^\[([^\]\n]+)\]:[^\n]*$", text, re.M):
        label = match.group(1)
        if label.lower() == "unreleased" or re.fullmatch(r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)", label):
            key = "Unreleased" if label.lower() == "unreleased" else label
            refs[key] = match
    return headings[1:], refs


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("app", choices=["desktop", "engine"])
    parser.add_argument("version")
    parser.add_argument("--engine-rev", metavar="SHA|auto", help="desktop only: pin dial-client to a dial-engine commit (auto uses HEAD)")
    args = parser.parse_args()
    if args.engine_rev is not None and args.app != "desktop":
        parser.error("--engine-rev is only supported for desktop")
    root = pathlib.Path(__file__).resolve().parent.parent / f"dial-{args.app}"
    if args.app == "desktop":
        rev = None if args.engine_rev is None else resolve_engine_rev(root.parent / "dial-engine", args.engine_rev)
        bump_desktop(root, args.version, rev)
    else:
        bump_engine(root, args.version)
    return 0


if __name__ == "__main__":
    sys.exit(main())
