#!/usr/bin/env python3
"""Bump a release version in every area that app's release flow touches.

Usage: version_bump.py desktop|engine VERSION

Desktop bumps its package.json, Tauri manifest and config, and workspace Cargo.lock entry.
The pinned Engine release stays unchanged so Desktop can ship independently.
Engine bumps the inherited workspace version, Cargo.lock entries and CHANGELOG.md.
"""
import argparse
import datetime
import json
import pathlib
import re
import sys

REPO_URL = "https://github.com/KiidxAtlas/dial"


def workspace_crates(root):
    """Package names that inherit the engine version in this workspace."""
    names = set()
    manifests = [root / "apps/cli/Cargo.toml", root / "xtask/Cargo.toml",
                 *sorted((root / "crates").glob("*/Cargo.toml"))]
    for manifest in manifests:
        section = re.search(r"^\[package\]\n(.*?)(?=^\[|\Z)", manifest.read_text(), re.M | re.S)
        name = section and re.search(r'^name = "([^"]+)"', section.group(1), re.M)
        if not name:
            raise SystemExit(f"could not find the package name in {manifest}")
        if re.search(r'^version\.workspace\s*=\s*true\s*$', section.group(1), re.M):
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


def bump_desktop(root, version):
    # Validate every input before writing any file.
    desktop = root / "apps/desktop"
    pkg = desktop / "package.json"
    cargo = desktop / "src-tauri/Cargo.toml"
    lock = root / "Cargo.lock"
    conf = desktop / "src-tauri/tauri.conf.json"

    writes = {
        cargo: set_version(cargo.read_text(), "package", "apps/desktop/src-tauri/Cargo.toml", version),
        lock: bump_lock(lock.read_text(), {"dial-desktop"}, version),
    }
    for path in (pkg, conf):
        data = json.loads(path.read_text())
        data["version"] = version
        writes[path] = json.dumps(data, indent=2, ensure_ascii=False) + "\n"
    for path, text in writes.items():
        path.write_text(text)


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
    args = parser.parse_args()
    root = pathlib.Path(__file__).resolve().parent.parent
    if args.app == "desktop":
        bump_desktop(root, args.version)
    else:
        bump_engine(root, args.version)
    return 0


if __name__ == "__main__":
    sys.exit(main())
