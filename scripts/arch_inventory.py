#!/usr/bin/env python3
"""Reproducible workspace architecture inventory for Dial's redesign scorecard.

Separates production, test, generated, and vendored code across Rust, TypeScript/Vue/JS/CSS,
and Python, and reports largest modules and functions.
"""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import re
import sys
import tomllib
from collections import defaultdict

ROOT = pathlib.Path(__file__).resolve().parent.parent

SKIP_DIRS = {"target", "node_modules", "dist", "__pycache__", ".tmp", ".git"}
WEB_EXTS = {".ts", ".js", ".mjs", ".cjs", ".vue", ".css"}
PY_EXTS = {".py"}
FN_RE = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)")


def source_files(group: str, extensions: set[str]):
    # Prune build trees before descending. Ancestors of the checkout are not exclusions.
    for root, dirs, files in os.walk(ROOT / group):
        dirs[:] = sorted(d for d in dirs if d not in SKIP_DIRS)
        for name in sorted(files):
            path = pathlib.Path(root, name)
            if path.suffix in extensions and path.is_file():
                yield path


def count_lines(path: pathlib.Path, lang: str) -> tuple[int, int, int, int]:
    try:
        text = path.read_text("utf-8", errors="ignore")
    except OSError:
        return (0, 0, 0, 0)
    code = blank = comment = 0
    in_block = False
    lines = text.splitlines()
    for ln in lines:
        st = ln.strip()
        if not st:
            blank += 1
            continue
        if lang == "py":
            if st.startswith("#"):
                comment += 1
            else:
                code += 1
            continue
        if in_block:
            comment += 1
            if "*/" in st:
                in_block = False
            continue
        if st.startswith("//"):
            comment += 1
        elif st.startswith("/*"):
            comment += 1
            if "*/" not in st:
                in_block = True
        else:
            code += 1
    return (len(lines), code, comment, blank)


def classify_rs(rel: str) -> str:
    if rel.startswith("vendor/"):
        return "vendor"
    if "/generated/" in rel or rel.endswith("/generated.rs"):
        return "generated"
    if (
        rel.startswith("tests/")
        or "/tests/" in rel
        or rel.endswith("/tests.rs")
        or rel.endswith("_tests.rs")
        or rel.endswith("/testkit.rs")
        or rel.endswith("/test_support.rs")
    ):
        return "test"
    return "prod"


def classify_other(rel: str, name: str) -> str:
    if rel.startswith("vendor/"):
        return "vendor"
    if "/generated/" in rel or name == "generated.ts":
        return "generated"
    if (
        ".test." in name
        or name.startswith("test_")
        or name.endswith("_test.py")
        or "/tests/" in rel
        or rel.startswith("tests/")
    ):
        return "test"
    return "prod"


def _strip_rust_literals_and_comments(line: str, in_block: bool) -> tuple[str, bool]:
    """Keep only structural braces outside comments and string/char literals."""
    out = []
    i = 0
    n = len(line)
    while i < n:
        if in_block:
            if line[i : i + 2] == "*/":
                in_block = False
                i += 2
            else:
                i += 1
            continue
        ch = line[i]
        nxt = line[i : i + 2]
        if nxt == "//":
            break
        if nxt == "/*":
            in_block = True
            i += 2
            continue
        if ch == '"':
            i += 1
            while i < n:
                if line[i] == "\\":
                    i += 2
                    continue
                if line[i] == '"':
                    i += 1
                    break
                i += 1
            continue
        if ch == "'":
            # Char literal ('x', '\n', '{') vs lifetime ('a).
            if i + 2 < n and line[i + 2] == "'":
                i += 3
                continue
            if i + 3 < n and line[i + 1] == "\\" and line[i + 3] == "'":
                i += 4
                continue
            i += 1
            continue
        if ch in "{}":
            out.append(ch)
        i += 1
    return "".join(out), in_block


def scan_rust_large_fns(path: pathlib.Path, rel: str, threshold: int = 150) -> list[dict]:
    try:
        lines = path.read_text("utf-8", errors="ignore").splitlines()
    except OSError:
        return []
    hits = []
    i = 0
    n = len(lines)
    while i < n:
        m = FN_RE.match(lines[i])
        if not m:
            i += 1
            continue
        name = m.group(1)
        # Find opening brace within the next 15 lines
        brace_line = None
        for j in range(i, min(i + 15, n)):
            if ";" in lines[j] and "{" not in lines[j]:
                break
            if "{" in lines[j]:
                brace_line = j
                break
        if brace_line is None:
            i += 1
            continue
        depth = 0
        end = brace_line
        started = False
        in_block = False
        for j in range(brace_line, n):
            braces, in_block = _strip_rust_literals_and_comments(lines[j], in_block)
            opens = braces.count("{")
            closes = braces.count("}")
            depth += opens - closes
            if opens > 0:
                started = True
            if started and depth <= 0:
                end = j
                break
        length = end - i + 1
        if length >= threshold:
            hits.append({"file": rel, "fn": name, "start_line": i + 1, "lines": length})
        i = max(end + 1, i + 1)
    return hits


def crate_dependencies() -> dict[str, list[str]]:
    deps: dict[str, list[str]] = {}
    manifests = sorted((ROOT / "crates").glob("*/Cargo.toml"))
    for extra in ("apps/cli/Cargo.toml", "apps/desktop/src-tauri/Cargo.toml", "xtask/Cargo.toml"):
        ep = ROOT / extra
        if ep.is_file():
            manifests.append(ep)
    for mf in manifests:
        rel = mf.relative_to(ROOT).as_posix()
        key = rel.removesuffix("/Cargo.toml")
        try:
            data = tomllib.loads(mf.read_text("utf-8"))
        except Exception:
            continue
        deps[key] = sorted({
            name
            for table in (data, *data.get("target", {}).values())
            for section in ("dependencies", "dev-dependencies", "build-dependencies")
            for name in table.get(section, {})
            if name.startswith("dial-")
        })
    return deps


def gather() -> dict:
    buckets: dict[tuple[str, str, str], list[int]] = defaultdict(lambda: [0, 0, 0, 0, 0])
    large_files: list[dict] = []
    large_fns: list[dict] = []

    def record(group: str, lang: str, cat: str, path: pathlib.Path, rel: str) -> None:
        raw, code, cmt, blk = count_lines(path, lang)
        v = buckets[(group, lang, cat)]
        v[0] += 1
        v[1] += raw
        v[2] += code
        v[3] += cmt
        v[4] += blk
        if cat == "prod" and lang == "rs" and raw >= 800:
            large_files.append({"file": rel, "raw": raw, "code": code})
        if cat == "prod" and lang == "rs" and raw >= 150:
            large_fns.extend(scan_rust_large_fns(path, rel, threshold=150))

    crates = sorted((ROOT / "crates").glob("*/Cargo.toml"))
    groups = [manifest.parent.relative_to(ROOT).as_posix() for manifest in crates]
    for group in (*groups, "apps/cli", "apps/desktop/src-tauri", "xtask", "tests", "vendor"):
        for path in source_files(group, {".rs"}):
            rel = path.relative_to(ROOT).as_posix()
            record(group, "rs", classify_rs(rel), path, rel)

    for group in ("apps/desktop/src", "packages", "runtimes", "scripts", "examples/benchmarks"):
        for path in source_files(group, WEB_EXTS | PY_EXTS):
            lang = "web" if path.suffix in WEB_EXTS else "py"
            rel = path.relative_to(ROOT).as_posix()
            record(group, lang, classify_other(rel, path.name), path, rel)

    rows = []
    totals: dict[tuple[str, str], list[int]] = defaultdict(lambda: [0, 0, 0, 0, 0])
    for (group, lang, cat), vals in sorted(buckets.items()):
        rows.append(
            {
                "group": group,
                "lang": lang,
                "category": cat,
                "files": vals[0],
                "raw": vals[1],
                "code": vals[2],
                "comment": vals[3],
                "blank": vals[4],
            }
        )
        t = totals[(lang, cat)]
        for idx in range(5):
            t[idx] += vals[idx]

    large_files.sort(key=lambda x: x["raw"], reverse=True)
    large_fns.sort(key=lambda x: x["lines"], reverse=True)

    return {
        "rows": rows,
        "totals": [
            {
                "lang": lang,
                "category": cat,
                "files": vals[0],
                "raw": vals[1],
                "code": vals[2],
                "comment": vals[3],
                "blank": vals[4],
            }
            for (lang, cat), vals in sorted(totals.items())
        ],
        "large_rust_prod_files_ge_800": large_files,
        "large_rust_prod_fns_ge_150": large_fns,
        "crate_deps": crate_dependencies(),
    }


def render_markdown(data: dict) -> str:
    out = ["## Totals by language and category", "", "| Lang | Category | Files | Raw | Code | Comment | Blank |", "| --- | --- | ---: | ---: | ---: | ---: | ---: |"]
    for t in data["totals"]:
        out.append(f"| {t['lang']} | {t['category']} | {t['files']:,} | {t['raw']:,} | {t['code']:,} | {t['comment']:,} | {t['blank']:,} |")
    out += ["", "## Breakdown by group", "", "| Group | Lang | Category | Files | Raw | Code | Comment |", "| --- | --- | --- | ---: | ---: | ---: | ---: |"]
    for r in data["rows"]:
        out.append(f"| `{r['group']}` | {r['lang']} | {r['category']} | {r['files']:,} | {r['raw']:,} | {r['code']:,} | {r['comment']:,} |")
    out += ["", f"## Largest Rust production files (>= 800 raw lines): {len(data['large_rust_prod_files_ge_800'])} total (top 30)", "", "| File | Raw | Code |", "| --- | ---: | ---: |"]
    for f in data["large_rust_prod_files_ge_800"][:30]:
        out.append(f"| `{f['file']}` | {f['raw']:,} | {f['code']:,} |")
    out += ["", f"## Largest Rust production functions (>= 150 lines): {len(data['large_rust_prod_fns_ge_150'])} total (top 30)", "", "| File | Function | Start line | Lines |", "| --- | --- | ---: | ---: |"]
    for fn in data["large_rust_prod_fns_ge_150"][:30]:
        out.append(f"| `{fn['file']}` | `{fn['fn']}` | {fn['start_line']} | {fn['lines']} |")
    return "\n".join(out) + "\n"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--json-out", type=pathlib.Path)
    ap.add_argument("--md-out", type=pathlib.Path)
    args = ap.parse_args()
    data = gather()
    if args.json_out:
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(json.dumps(data, indent=2) + "\n", "utf-8")
    if args.md_out:
        args.md_out.parent.mkdir(parents=True, exist_ok=True)
        args.md_out.write_text(render_markdown(data), "utf-8")
    if not args.json_out and not args.md_out:
        sys.stdout.write(render_markdown(data))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
