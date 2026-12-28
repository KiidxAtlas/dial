//! Executable module-boundary checks (see ARCHITECTURE.md). Each rule lists a module and the
//! sibling modules it must not depend on.
//!
//! Test-gated modules (out-of-line module files and their submodules, and files marked
//! `#![cfg(test)]`) are exempt; production code after a test module is still scanned. Comments
//! and string/char literal contents are ignored.
//!
//! Tests live in their own files: `tests_live_in_their_own_files` rejects inline test-gated
//! module bodies and `#[test]` functions outside a test module file.

use std::collections::BTreeSet;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("unreadable module directory {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("unreadable entry in {}: {e}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    Ok(())
}

/// Workspace root directory (`dial-engine/`), resolved from the `apps/cli` package manifest.
fn workspace_root() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    if manifest.join("crates").is_dir() {
        return manifest.to_path_buf();
    }
    manifest
        .ancestors()
        .find(|dir| dir.join("crates").is_dir() && dir.join("Cargo.toml").is_file())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| manifest.to_path_buf())
}

/// Source roots that hold the crate's modules: the CLI package's `apps/cli/src/` (or `src/` in
/// synthetic fixtures) and every workspace crate's `crates/<name>/src/`. Each module lives under
/// exactly one of them.
fn source_roots(manifest: &Path) -> Result<Vec<PathBuf>, String> {
    let mut roots = Vec::new();
    let cli_src = manifest.join("apps/cli/src");
    let root_src = manifest.join("src");
    if cli_src.is_dir() {
        roots.push(cli_src);
    } else if root_src.is_dir() {
        roots.push(root_src);
    }
    let crates = manifest.join("crates");
    let entries = fs::read_dir(&crates)
        .map_err(|e| format!("unreadable crates directory {}: {e}", crates.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("unreadable entry in {}: {e}", crates.display()))?;
        let src = entry.path().join("src");
        if src.is_dir() {
            roots.push(src);
        }
    }
    roots.sort();
    Ok(roots)
}

/// Every Rust file of a top-level module: `<root>/<m>.rs` plus everything under `<root>/<m>/`,
/// for the one source root that holds it. A module in no root is reported as missing rather
/// than treated as empty.
fn module_files(roots: &[PathBuf], module: &str) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    let mut found = false;
    for src in roots {
        let flat = src.join(format!("{module}.rs"));
        let dir = src.join(module);
        if !flat.is_file() && !dir.is_dir() {
            continue;
        }
        found = true;
        if flat.is_file() {
            files.push(flat);
        }
        if dir.exists() {
            rust_files(&dir, &mut files)?;
        }
    }
    if !found {
        return Err(format!(
            "module root `{module}` not found under {} (expected {module}.rs or {module}/)",
            roots
                .iter()
                .map(|r| r.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    files.sort();
    Ok(files)
}

/// Module definitions made twice under one directory: `foo.rs` beside `foo/mod.rs`. A module is
/// either `foo.rs` (children, if any, in `foo/`) or `foo/mod.rs`, never both. Every directory
/// under `base` is checked, so crate source roots are covered like the root package's `src/`.
fn ambiguous_modules(dir: &Path, base: &Path, out: &mut Vec<String>) -> Result<(), String> {
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("unreadable module directory {}: {e}", dir.display()))?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("unreadable entry in {}: {e}", dir.display()))?;
        paths.push(entry.path());
    }
    paths.sort();
    for path in &paths {
        if path.is_dir() {
            ambiguous_modules(path, base, out)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if stem != "mod" && dir.join(stem).join("mod.rs").is_file() {
                out.push(format!(
                    "{}: `{stem}.rs` and `{stem}/mod.rs` both define module `{stem}`; keep \
                     `{stem}.rs` (children in `{stem}/`) or `{stem}/mod.rs`",
                    path.strip_prefix(base).unwrap_or(path).display()
                ));
            }
        }
    }
    Ok(())
}

/// Layout violations across the root package's `src/` and every crate's `src/`.
fn layout_violations(manifest: &Path) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for src in source_roots(manifest)? {
        ambiguous_modules(&src, &src, &mut out)?;
    }
    Ok(out)
}

/// Blank comments and the contents of string/char literals (keeping byte offsets and newlines),
/// so braces and paths inside them are neither counted nor matched.
fn strip(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = b.to_vec();
    let blank = |out: &mut Vec<u8>, range: Range<usize>| {
        for byte in &mut out[range] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    };
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let end = b[i..]
                    .iter()
                    .position(|&c| c == b'\n')
                    .map_or(b.len(), |n| i + n);
                blank(&mut out, i..end);
                i = end;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let (mut depth, mut j) = (1, i + 2);
                while j < b.len() && depth > 0 {
                    if b[j] == b'/' && b.get(j + 1) == Some(&b'*') {
                        depth += 1;
                        j += 2;
                    } else if b[j] == b'*' && b.get(j + 1) == Some(&b'/') {
                        depth -= 1;
                        j += 2;
                    } else {
                        j += 1;
                    }
                }
                blank(&mut out, i..j);
                i = j;
            }
            b'r' | b'b' | b'c' if raw_string_start(b, i).is_some() => {
                let (open_end, hashes) = raw_string_start(b, i).unwrap();
                let mut j = open_end;
                let close = loop {
                    if j >= b.len() {
                        break b.len();
                    }
                    if b[j] == b'"'
                        && b[j + 1..]
                            .iter()
                            .take(hashes)
                            .filter(|&&c| c == b'#')
                            .count()
                            == hashes
                    {
                        break j;
                    }
                    j += 1;
                };
                blank(&mut out, open_end..close);
                i = (close + 1 + hashes).min(b.len());
            }
            b'"' => {
                let mut j = i + 1;
                while j < b.len() && b[j] != b'"' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                blank(&mut out, i + 1..j.min(b.len()));
                i = j + 1;
            }
            b'\'' => {
                // Char literal ('x', '\n', '\u{..}', multi-byte) versus lifetime/label ('a).
                let rest = &text[i + 1..];
                let len = if rest.starts_with('\\') {
                    rest.get(2..)
                        .and_then(|tail| tail.find('\''))
                        .map(|n| n + 2)
                } else {
                    rest.chars()
                        .next()
                        .filter(|c| rest[c.len_utf8()..].starts_with('\''))
                        .map(|c| c.len_utf8())
                };
                match len {
                    Some(len) => {
                        blank(&mut out, i + 1..i + 1 + len);
                        i += len + 2;
                    }
                    None => i += 1,
                }
            }
            _ => i += 1,
        }
    }
    String::from_utf8(out).expect("blanking keeps UTF-8 boundaries of untouched bytes")
}

/// `r"`, `r#"`, `br"`, `cr#"` … at `i` (not inside an identifier): returns (content start, #s).
fn raw_string_start(b: &[u8], i: usize) -> Option<(usize, usize)> {
    if i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_') {
        return None;
    }
    let mut j = i;
    if b[j] == b'b' || b[j] == b'c' {
        j += 1;
    }
    if b.get(j) != Some(&b'r') {
        return None;
    }
    j += 1;
    let hashes = b[j..].iter().take_while(|&&c| c == b'#').count();
    j += hashes;
    (b.get(j) == Some(&b'"')).then_some((j + 1, hashes))
}

fn skip_ws(s: &str, mut i: usize) -> usize {
    while i < s.len() && s.as_bytes()[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// End (exclusive) of the bracket group opening at `open`.
fn matching(s: &str, open: usize, (l, r): (u8, u8)) -> usize {
    let mut depth = 0usize;
    for (n, &c) in s.as_bytes()[open..].iter().enumerate() {
        if c == l {
            depth += 1;
        } else if c == r {
            depth -= 1;
            if depth == 0 {
                return open + n + 1;
            }
        }
    }
    s.len()
}

fn ident(s: &str, i: usize) -> &str {
    let end = s[i..]
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .map_or(s.len(), |n| i + n);
    &s[i..end]
}

struct TestModules {
    /// Byte ranges of inline test-gated `mod x { … }` bodies.
    inline: Vec<Range<usize>>,
    /// Out-of-line test-gated `mod x;` declarations: (name, explicit `#[path]`, names of the
    /// inline modules that enclose the declaration, outermost first).
    files: Vec<(String, Option<String>, Vec<String>)>,
}

/// Whether `attr` (`#[cfg(…)]`, from stripped source) compiles its item only under `cfg(test)`:
/// `test` itself, or `all(…)` with `test` among its direct arguments. `any(test, …)` and
/// `not(test)` also build outside tests, so they do not qualify.
fn is_test_gate(attr: &str) -> bool {
    let Some(predicate) = attr
        .strip_prefix("#[cfg(")
        .and_then(|rest| rest.strip_suffix(")]"))
    else {
        return false;
    };
    let predicate: String = predicate.chars().filter(|c| !c.is_whitespace()).collect();
    if predicate == "test" {
        return true;
    }
    let Some(args) = predicate
        .strip_prefix("all(")
        .and_then(|rest| rest.strip_suffix(')'))
    else {
        return false;
    };
    let (mut depth, mut start) = (0usize, 0);
    let mut direct = Vec::new();
    for (i, c) in args.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                direct.push(&args[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    direct.push(&args[start..]);
    direct.contains(&"test")
}

/// Names of the inline `mod x { … }` blocks that contain `offset`, outermost first.
fn enclosing_mods(code: &str, offset: usize) -> Vec<String> {
    let mut chain = Vec::new();
    let mut from = 0;
    while let Some(n) = code[from..offset].find("mod ") {
        let at = from + n;
        from = at + "mod ".len();
        if code[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
            continue;
        }
        let name_at = skip_ws(code, at + "mod".len());
        let name = ident(code, name_at);
        let open = skip_ws(code, name_at + name.len());
        if !name.is_empty()
            && code.as_bytes().get(open) == Some(&b'{')
            && matching(code, open, (b'{', b'}')) > offset
        {
            chain.push(name.to_owned());
        }
    }
    chain
}

/// Find test-gated module items in stripped source. `original` supplies `#[path]` values.
fn test_modules(code: &str, original: &str) -> TestModules {
    let mut found = TestModules {
        inline: Vec::new(),
        files: Vec::new(),
    };
    let mut from = 0;
    while let Some(at) = code[from..].find("#[cfg(").map(|n| from + n) {
        let gate_end = matching(code, at + 1, (b'[', b']'));
        from = gate_end;
        if !is_test_gate(&code[at..gate_end]) {
            continue;
        }
        let mut i = skip_ws(code, gate_end);
        let mut path_attr = None;
        // Further attributes on the same item.
        while code[i..].starts_with("#[") {
            let end = matching(code, i + 1, (b'[', b']'));
            let attr = &original[i..end];
            if let Some(rest) = attr.strip_prefix("#[path") {
                path_attr = rest.split('"').nth(1).map(str::to_owned);
            }
            i = skip_ws(code, end);
        }
        if code[i..].starts_with("pub") {
            i = skip_ws(code, i + 3);
            if code[i..].starts_with('(') {
                i = skip_ws(code, matching(code, i, (b'(', b')')));
            }
        }
        if !(code[i..].starts_with("mod") && code[i + 3..].starts_with(|c: char| c.is_whitespace()))
        {
            continue;
        }
        i = skip_ws(code, i + 3);
        let name = ident(code, i).to_owned();
        i = skip_ws(code, i + name.len());
        match code.as_bytes().get(i) {
            Some(b'{') => {
                let end = matching(code, i, (b'{', b'}'));
                found.inline.push(at..end);
                from = end;
            }
            Some(b';') => found
                .files
                .push((name, path_attr, enclosing_mods(code, at))),
            _ => {}
        }
    }
    found
}

/// Directory in which `file`'s child modules live.
fn child_dir(file: &Path) -> PathBuf {
    let parent = file.parent().unwrap().to_path_buf();
    match file.file_stem().and_then(|s| s.to_str()) {
        Some("mod" | "lib" | "main") => parent,
        Some(stem) => parent.join(stem),
        None => parent,
    }
}

/// Resolve every `#[cfg(test)]` out-of-line module (and its submodule tree) to exempt paths.
fn exempt_paths(roots: &[PathBuf]) -> Result<BTreeSet<PathBuf>, String> {
    let mut all = Vec::new();
    for src in roots {
        rust_files(src, &mut all)?;
    }
    let mut exempt = BTreeSet::new();
    for file in &all {
        let original =
            fs::read_to_string(file).map_err(|e| format!("unreadable {}: {e}", file.display()))?;
        let code = strip(&original);
        if code.trim_start().starts_with("#![cfg(test)]") {
            exempt.insert(file.clone());
            exempt.insert(child_dir(file));
        }
        for (name, path_attr, inline) in test_modules(&code, &original).files {
            let dir = file.parent().unwrap();
            let candidates = match path_attr {
                Some(path) => vec![dir.join(path)],
                None => {
                    // A declaration inside `mod x { … }` looks in `x/` below the file's own
                    // child directory.
                    let base = inline
                        .iter()
                        .fold(child_dir(file), |dir, module| dir.join(module));
                    vec![
                        base.join(format!("{name}.rs")),
                        base.join(&name).join("mod.rs"),
                    ]
                }
            };
            for candidate in candidates.into_iter().filter(|c| c.is_file()) {
                exempt.insert(child_dir(&candidate));
                exempt.insert(candidate);
            }
        }
    }
    Ok(exempt)
}

fn line_of(code: &str, offset: usize) -> usize {
    code[..offset].bytes().filter(|&c| c == b'\n').count() + 1
}

/// Every crate-level module dependency in stripped source, as (byte offset, module name):
/// - `crate::m…`, `$crate::m…` and `::crate::m…` paths, with arbitrary whitespace around `::`;
/// - bare module references such as `use crate::m;` and `use crate::m as x;` (the module is
///   recorded whatever follows its name, so aliases and grouped items are covered);
/// - `crate::{…}` groups, recording each top-level item of the group (`m::…`, `m as x`, `m`);
/// - workspace-qualified paths (`dial_llm::config::…`, including grouped imports), which
///   carry the same module boundary as that module's facade re-export;
/// - `self::` / `super::` chains, resolved against `module_path` (the file's own module, e.g.
///   `["ui", "composer"]`; empty at the crate root). A relative path that stays inside the
///   file's own top-level module records that module, which is never a forbidden target of
///   that module's own rule.
///
/// Known gaps: glob imports (`use super::*;`) followed by bare names, and inline `mod` blocks
/// inside a file (relative paths resolve from the file's module, not the inline module).
fn crate_refs(code: &str, module_path: &[String]) -> Vec<(usize, String)> {
    let b = code.as_bytes();
    let mut refs = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !(b[i].is_ascii_alphabetic() || b[i] == b'_') {
            i += 1;
            continue;
        }
        let word = ident(code, i);
        i += word.len();
        let external = CRATE_LAYERS
            .iter()
            .any(|name| name.replace('-', "_") == word);
        if !matches!(word, "crate" | "self" | "super") && !external {
            continue;
        }
        if !code[skip_ws(code, i)..].starts_with("::") {
            continue;
        }
        // `base` is the module the path is anchored at: the crate root for `crate::`, the
        // file's module for `self::`/`super::`, which pops one level per `super`.
        let mut base: Vec<String> = if word == "crate" || external {
            Vec::new()
        } else {
            module_path.to_vec()
        };
        let mut keyword = word;
        let mut at = skip_ws(code, i);
        let (seg_start, seg) = loop {
            if keyword == "super" {
                base.pop();
            }
            let seg_start = skip_ws(code, at + 2);
            let seg = ident(code, seg_start);
            let after = skip_ws(code, seg_start + seg.len());
            if matches!(seg, "self" | "super") && code[after..].starts_with("::") {
                keyword = seg;
                at = after;
                continue;
            }
            break (seg_start, seg);
        };
        if seg.is_empty() {
            if code[seg_start..].starts_with('{') {
                let end = matching(code, seg_start, (b'{', b'}'));
                let body = &code[seg_start + 1..end - 1];
                let (mut depth, mut start) = (0usize, 0usize);
                let mut items = Vec::new();
                for (n, c) in body.bytes().enumerate() {
                    match c {
                        b'{' => depth += 1,
                        b'}' => depth -= 1,
                        b',' if depth == 0 => {
                            items.push((start, &body[start..n]));
                            start = n + 1;
                        }
                        _ => {}
                    }
                }
                items.push((start, &body[start..]));
                for (offset, item) in items {
                    let lead = item.len() - item.trim_start().len();
                    let name = ident(item, lead);
                    if name.is_empty() || matches!(name, "self" | "super") {
                        continue;
                    }
                    let module = base.first().cloned().unwrap_or_else(|| name.to_owned());
                    refs.push((seg_start + 1 + offset + lead, module));
                }
                i = end;
            }
        } else {
            let module = base.first().cloned().unwrap_or_else(|| seg.to_owned());
            refs.push((seg_start, module));
            i = seg_start + seg.len();
        }
    }
    refs
}

/// Violations of `forbidden` in one source text, ignoring exempt `#[cfg(test)]` module bodies.
/// `module_path` is the file's own module (used to resolve `self::`/`super::`).
fn violations_in(
    original: &str,
    forbidden: &[&str],
    module_path: &[String],
) -> Vec<(usize, String)> {
    violations_in_except(original, forbidden, &[], module_path)
}

/// Like [`violations_in`], but a reference whose full path is one of `allowed` (for example
/// `config::schema`, matched on whole path segments) is not a violation even when its top-level
/// module is forbidden. Everything else under a forbidden module still is.
fn violations_in_except(
    original: &str,
    forbidden: &[&str],
    allowed: &[&str],
    module_path: &[String],
) -> Vec<(usize, String)> {
    let code = strip(original);
    let tests = test_modules(&code, original).inline;
    crate_refs(&code, module_path)
        .into_iter()
        .filter(|(offset, name)| {
            forbidden.contains(&name.as_str())
                && !tests.iter().any(|r| r.contains(offset))
                && !is_allowed_path(&code, *offset, allowed)
        })
        .map(|(offset, name)| (line_of(&code, offset), name))
        .collect()
}

/// Whether the path starting at `offset` (for example `config::schema::registry`) is, or lies
/// under, one of the `allowed` paths. Segments must match exactly: `config::schemas` is not
/// `config::schema`.
fn is_allowed_path(code: &str, offset: usize, allowed: &[&str]) -> bool {
    let path: String = code[offset..]
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == ':')
        .collect();
    allowed
        .iter()
        .any(|a| path == *a || path.starts_with(&format!("{a}::")))
}

/// Module path of a source file relative to `src`: `ui/composer.rs` → `["ui", "composer"]`,
/// `ui/mod.rs` and `ui.rs` → `["ui"]`, `main.rs` → `[]`.
fn module_path_of(src: &Path, file: &Path) -> Vec<String> {
    let rel = file.strip_prefix(src).unwrap_or(file);
    let mut parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if let Some(last) = parts.pop() {
        match last.strip_suffix(".rs") {
            Some("mod" | "lib" | "main") => {}
            Some(stem) => parts.push(stem.to_owned()),
            None => parts.push(last),
        }
    }
    parts
}

#[test]
fn modules_respect_their_dependency_boundaries() {
    // (module, forbidden `crate::<x>` paths, allowed sub-paths of a forbidden module)
    let rules: &[(&str, &[&str], &[&str])] = &[
        // ui reads the settings declarations (`config::schema`), persists settings through
        // `config::settings_store`, and uses the dial directory layout (`config::paths`), the
        // Omni provider constants (`config::omni`) and the per-model image settings types and
        // limits that `/image settings` edits (`config::image`). Any other `config` path is a new
        // dependency and must be added here deliberately.
        (
            "ui",
            &["learn", "tools", "config"],
            &[
                "config::schema",
                "config::settings_store",
                "config::paths",
                "config::omni",
                "config::image",
            ],
        ),
        // The Git backing service deliberately owns Git/configuration access, but not UI,
        // agent orchestration or unrelated tool domains.
        (
            "git_panel",
            &["ui", "agent", "learn", "tools", "config"],
            &["tools::vcs", "config::types"],
        ),
        ("llm", &["ui", "learn", "tools"], &[]),
        ("tools", &["ui", "learn", "agent"], &[]),
        ("runtime", &["ui", "learn", "agent", "tools", "llm"], &[]),
        ("storage", &["ui"], &[]),
        ("config", &["ui", "learn"], &[]),
        ("agent", &["ui"], &[]),
        ("learn", &["ui"], &[]),
        (
            "workspace_copy",
            &["agent", "benchmark", "learn", "config", "llm", "ui"],
            &[],
        ),
    ];
    let root = workspace_root();
    let roots = source_roots(&root).unwrap_or_else(|error| panic!("architecture guard: {error}"));
    let exempt = exempt_paths(&roots).unwrap_or_else(|error| panic!("architecture guard: {error}"));
    let mut violations = Vec::new();
    for (module, forbidden, allowed) in rules {
        let files = match module_files(&roots, module) {
            Ok(files) => files,
            Err(error) => {
                violations.push(format!("module root `{module}`: {error}"));
                continue;
            }
        };
        for file in files {
            if exempt.iter().any(|path| file.starts_with(path)) {
                continue;
            }
            let text = fs::read_to_string(&file)
                .unwrap_or_else(|error| panic!("unreadable {}: {error}", file.display()));
            let root = roots.iter().find(|r| file.starts_with(r)).unwrap();
            let module_path = module_path_of(root, &file);
            for (line, bad) in violations_in_except(&text, forbidden, allowed, &module_path) {
                violations.push(format!(
                    "{}:{line}: {module} must not use {bad}",
                    file.strip_prefix(root).unwrap().display()
                ));
            }
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn production_code_after_a_test_module_is_still_scanned() {
    let source = r#"
use crate::config::Config;
#[cfg(test)]
mod tests {
    use crate::tools::EditMode;
    fn braces() -> &'static str { "}}}" }
    fn chars() -> char { '}' }
}
// crate::tools::ignored in a comment
fn after() -> &'static str { let _ = "crate::tools::in_string"; crate::tools::helper() }
use crate::{config::types::Harness, tools::EditMode};
"#;
    let found = violations_in(source, &["tools"], &[]);
    assert_eq!(
        found,
        vec![(10, "tools".to_owned()), (11, "tools".to_owned())]
    );
}

#[test]
fn test_gated_non_module_items_are_scanned() {
    let source = "#[cfg(test)]\nuse crate::tools::EditMode;\n#[cfg(test)]\npub(crate) mod fake {\n    use crate::tools::X;\n}\n";
    assert_eq!(
        violations_in(source, &["tools"], &[]),
        vec![(2, "tools".to_owned())]
    );
}

#[test]
fn import_forms_are_recognised() {
    let source = "use crate::tools;\n\
        use crate::tools as t;\n\
        use crate :: config :: Config;\n\
        use crate::\n    tools::EditMode;\n\
        use crate::{config::Config, tools as t2, ui::{Thing}};\n\
        pub(crate) use crate::tools::Helper;\n\
        use ::crate::tools::Global;\n\
        macro_rules! call { () => { $crate::tools::run() } }\n";
    assert_eq!(
        violations_in(source, &["tools"], &[]),
        vec![
            (1, "tools".to_owned()),
            (2, "tools".to_owned()),
            (5, "tools".to_owned()),
            (6, "tools".to_owned()),
            (7, "tools".to_owned()),
            (8, "tools".to_owned()),
            (9, "tools".to_owned()),
        ]
    );
}

#[test]
fn lookalikes_and_non_paths_are_not_dependencies() {
    let source = "// use crate::tools;\nlet s = \"crate::tools::x\";\nuse crate::toolsmith::X;\nuse my_crate::tools::Y;\nuse crate::config::tools_like;\npub(crate) mod z {}\n";
    assert!(violations_in(source, &["tools"], &[]).is_empty());
}

#[test]
fn workspace_qualified_paths_cannot_bypass_module_rules() {
    let source = "use dial_llm::config::types::Config;\n\
        use dial_tools::{tools::EditMode, runtime::ToolOutput};\n\
        use ::dial_ui::ui::composer::Composer;\n\
        use other_crate::config::Config;\n\
        use dial_llm::config::schema::Setting;\n";
    assert_eq!(
        violations_in_except(source, &["config", "tools", "ui"], &["config::schema"], &[]),
        vec![
            (1, "config".to_owned()),
            (2, "tools".to_owned()),
            (3, "ui".to_owned())
        ],
    );
}

#[test]
fn allowed_sub_paths_of_a_forbidden_module_are_permitted() {
    let source = "use crate::config::schema::Kind;\n\
        use crate::config::types::Config;\n\
        use crate::{config::schema, config::types::Harness};\n\
        fn f() -> usize { crate::config::schema::registry().len() + crate::config::schemas::x() }\n\
        use crate::config::schema_extra::Y;\n";
    assert_eq!(
        violations_in_except(source, &["config"], &["config::schema"], &[]),
        vec![
            (2, "config".to_owned()),
            (3, "config".to_owned()),
            (4, "config".to_owned()),
            (5, "config".to_owned()),
        ]
    );
    // Without an allowlist every reference is a violation, as before.
    assert_eq!(violations_in(source, &["config"], &[]).len(), 7);
}

fn module_chain(path: &str) -> Vec<String> {
    path.split('/').map(str::to_owned).collect()
}

#[test]
fn relative_paths_resolve_against_the_file_module() {
    let source = "use super::tools::X;\nuse self::tools::Y;\n";
    // src/ui.rs: `super` is the crate root.
    assert_eq!(
        violations_in(source, &["tools"], &module_chain("ui")),
        vec![(1, "tools".to_owned())]
    );
    // src/ui/composer.rs: `super` is `ui`, so this is `ui::tools`, not `crate::tools`.
    assert!(violations_in(source, &["tools"], &module_chain("ui/composer")).is_empty());
    let grand = "use super::super::tools::X;\n";
    assert_eq!(
        violations_in(grand, &["tools"], &module_chain("ui/composer")),
        vec![(1, "tools".to_owned())]
    );
}

#[test]
fn module_path_follows_the_file_layout() {
    let src = Path::new("src");
    assert_eq!(
        module_path_of(src, Path::new("src/ui/composer.rs")),
        module_chain("ui/composer")
    );
    assert_eq!(
        module_path_of(src, Path::new("src/ui/mod.rs")),
        module_chain("ui")
    );
    assert_eq!(
        module_path_of(src, Path::new("src/ui.rs")),
        module_chain("ui")
    );
    assert!(module_path_of(src, Path::new("src/main.rs")).is_empty());
}

#[test]
fn missing_and_unreadable_module_roots_are_reported() {
    let root = std::env::temp_dir().join(format!("dial-arch-roots-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("present")).unwrap();
    fs::write(root.join("present/a.rs"), "").unwrap();
    let missing = module_files(std::slice::from_ref(&root), "absent");
    assert!(
        matches!(&missing, Err(error) if error.contains("not found")),
        "{missing:?}"
    );
    assert_eq!(
        module_files(std::slice::from_ref(&root), "present").unwrap(),
        vec![root.join("present/a.rs")]
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = root.join("locked");
        fs::create_dir_all(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        // Root ignores directory permissions; only assert when the directory really is unreadable.
        if fs::read_dir(&locked).is_err() {
            assert!(matches!(
                module_files(std::slice::from_ref(&root), "locked"),
                Err(error) if error.contains("unreadable")
            ));
        }
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn out_of_line_test_modules_are_exempt_files() {
    let root = std::env::temp_dir().join(format!("dial-arch-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("llm/nested")).unwrap();
    fs::write(
        root.join("llm/mod.rs"),
        "#[cfg(test)]\nmod tests;\nmod nested;\n",
    )
    .unwrap();
    fs::write(root.join("llm/tests.rs"), "use crate::tools::X;\n").unwrap();
    fs::write(
        root.join("llm/nested.rs"),
        "#[cfg(test)]\n#[path = \"nested/t.rs\"]\nmod t;\n",
    )
    .unwrap();
    fs::write(root.join("llm/nested/t.rs"), "use crate::tools::Y;\n").unwrap();
    let exempt = exempt_paths(std::slice::from_ref(&root)).unwrap();
    let _ = fs::remove_dir_all(&root);
    assert!(exempt.contains(&root.join("llm/tests.rs")));
    assert!(exempt.contains(&root.join("llm/nested/t.rs")));
    assert!(
        !exempt
            .iter()
            .any(|p| root.join("llm/mod.rs").starts_with(p))
    );
    assert!(
        !exempt
            .iter()
            .any(|p| root.join("llm/nested.rs").starts_with(p))
    );
}

/// Offsets of `#[test]`, `#[tokio::test]` and similar test-function attributes in stripped source.
fn test_attributes(code: &str) -> Vec<usize> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = code[from..].find("#[").map(|n| from + n) {
        let end = matching(code, at + 1, (b'[', b']'));
        let attr = &code[at + 2..end - 1];
        let name = attr.split('(').next().unwrap_or(attr).trim();
        if name == "test" || name.ends_with("::test") {
            found.push(at);
        }
        from = at + 2;
    }
    found
}

/// Test sources are separate files: no test-gated module body is written inline, and `#[test]`
/// functions only appear in files reached through a test-gated `mod x;` declaration.
#[test]
fn tests_live_in_their_own_files() {
    let root = workspace_root();
    let roots = source_roots(&root).unwrap_or_else(|error| panic!("architecture guard: {error}"));
    let exempt = exempt_paths(&roots).unwrap_or_else(|error| panic!("architecture guard: {error}"));
    let mut files = Vec::new();
    for src in &roots {
        rust_files(src, &mut files).unwrap_or_else(|error| panic!("architecture guard: {error}"));
    }
    files.sort();
    let mut violations = Vec::new();
    for file in files {
        let original = fs::read_to_string(&file)
            .unwrap_or_else(|error| panic!("unreadable {}: {error}", file.display()));
        let code = strip(&original);
        let root = roots.iter().find(|r| file.starts_with(r)).unwrap();
        let name = file.strip_prefix(root).unwrap().display().to_string();
        for range in test_modules(&code, &original).inline {
            violations.push(format!(
                "{name}:{}: inline test module; move its body to its own file and declare it \
                 with `mod <name>;`",
                line_of(&code, range.start)
            ));
        }
        if !exempt.iter().any(|path| file.starts_with(path)) {
            for offset in test_attributes(&code) {
                violations.push(format!(
                    "{name}:{}: test function outside a test module file",
                    line_of(&code, offset)
                ));
            }
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn inline_test_modules_and_stray_test_functions_are_detected() {
    let inline = "fn a() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n\
        #[cfg(all(test, unix))]\nmod unix_tests { }\n";
    let code = strip(inline);
    assert_eq!(test_modules(&code, inline).inline.len(), 2);
    assert_eq!(test_attributes(&code).len(), 1);

    let out_of_line = "#[cfg(test)]\nmod tests;\n#[cfg(any(test, feature = \"x\"))]\nmod shared {}\n\
        #[cfg(not(test))]\nmod prod {}\n";
    let code = strip(out_of_line);
    let found = test_modules(&code, out_of_line);
    assert!(found.inline.is_empty());
    assert_eq!(found.files.len(), 1);

    let tokio = "#[tokio::test(flavor = \"multi_thread\")]\nasync fn t() {}\n// #[test]\n\
        let s = \"#[test]\";\n#[derive(Debug)]\nstruct S;\n";
    assert_eq!(test_attributes(&strip(tokio)).len(), 1);
}

#[test]
fn test_gates_are_recognised_only_when_they_imply_cfg_test() {
    assert!(is_test_gate("#[cfg(test)]"));
    assert!(is_test_gate("#[cfg(all(test, unix))]"));
    assert!(is_test_gate(
        "#[cfg(all(unix, test, not(feature = \"desktop\")))]"
    ));
    assert!(!is_test_gate("#[cfg(any(test, unix))]"));
    assert!(!is_test_gate("#[cfg(not(test))]"));
    assert!(!is_test_gate("#[cfg(all(unix, not(test)))]"));
    assert!(!is_test_gate("#[cfg(feature = \"test\")]"));
}

#[test]
fn test_files_declared_inside_inline_modules_resolve_below_that_module() {
    let root = std::env::temp_dir().join(format!("dial-arch-nested-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("platform/time")).unwrap();
    fs::write(
        root.join("platform/mod.rs"),
        "pub mod time {\n    #[cfg(test)]\n    mod tests;\n}\n",
    )
    .unwrap();
    fs::write(root.join("platform/time/tests.rs"), "#[test]\nfn t() {}\n").unwrap();
    let exempt = exempt_paths(std::slice::from_ref(&root)).unwrap();
    let _ = fs::remove_dir_all(&root);
    assert!(exempt.contains(&root.join("platform/time/tests.rs")));
}

/// Workspace crates in layer order, lowest first (see ARCHITECTURE.md). A crate may depend on the
/// crates before it in this list and on nothing else; an unlisted crate is a violation, so a new
/// crate is placed in the order deliberately.
const CRATE_LAYERS: &[&str] = &[
    // Standalone libraries published to crates.io; they depend on no engine crate.
    "dial-json-repair",
    "dial-redact",
    "dial-tool-calls",
    "dial-hashline",
    // Plain-data wire vocabulary shared by the engine and clients; depends on nothing.
    "dial-protocol",
    // Headless command registry and discovery metadata; zero TUI or engine dependencies.
    "dial-commands",
    // Native local authority primitives; no engine dependencies.
    "dial-local-ipc",
    "dial-build-info",
    "dial-core",
    // Core configuration paths, daemon settings, and plugin discovery (zero HTTP/AWS/LLM deps).
    "dial-config",
    // Headless local daemon (`diald`) SessionHub, writer-lease arbiter, warm pools, lockfile.
    "dial-daemon",
    "dial-llm",
    "dial-storage",
    "dial-tools",
    "dial-computer",
    "dial-agent",
    // Self-training sits above the agent, which must stay free of it.
    "dial-training",
    // Headless Git diff/staging/commit service shared by TUI, RPC, and Desktop (zero TUI deps).
    "dial-git-panel",
    "dial-ui",
    "dial-app",
    // Frontend client: speaks the wire protocol using engine-free local IPC primitives.
    "dial-client",
    // Desktop floating Companion mind & screen capture (renamed from dial-collab; zero TUI deps).
    "dial-desktop-companion",
];

/// Workspace-crate dependencies of one crate's manifest that are not in the layers below it.
/// Dev-dependencies count too: a test dependency on a higher crate is the same cycle risk.
fn crate_layer_violations(name: &str, manifest: &str) -> Vec<String> {
    let Some(layer) = CRATE_LAYERS.iter().position(|c| *c == name) else {
        return vec![format!("crates/{name}: not listed in CRATE_LAYERS")];
    };
    let parsed: toml::Table = toml::from_str(manifest)
        .unwrap_or_else(|error| panic!("crates/{name}/Cargo.toml: {error}"));
    let mut tables = Vec::new();
    for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
        tables.extend(parsed.get(key).and_then(|v| v.as_table()));
    }
    for target in parsed
        .get("target")
        .and_then(|v| v.as_table())
        .into_iter()
        .flatten()
    {
        for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
            tables.extend(target.1.get(key).and_then(|v| v.as_table()));
        }
    }
    let mut violations = Vec::new();
    for table in tables {
        for dep in table.keys().filter(|k| k.starts_with("dial-")) {
            match CRATE_LAYERS.iter().position(|c| c == dep) {
                Some(below) if below < layer => {}
                _ => violations.push(format!("crates/{name} must not depend on {dep}")),
            }
        }
    }
    violations
}

/// Workspace crate names: every `crates/<name>/` directory that holds a manifest.
fn workspace_crate_names(manifest_dir: &Path) -> Result<BTreeSet<String>, String> {
    let crates = manifest_dir.join("crates");
    let entries = fs::read_dir(&crates)
        .map_err(|e| format!("unreadable crates directory {}: {e}", crates.display()))?;
    let mut names = BTreeSet::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("unreadable entry in {}: {e}", crates.display()))?;
        if entry.path().join("Cargo.toml").is_file() {
            names.insert(entry.file_name().to_string_lossy().into_owned());
        }
    }
    Ok(names)
}

/// The root manifest's `workspace.members` patterns.
fn workspace_members(manifest_dir: &Path) -> Result<Vec<String>, String> {
    let path = manifest_dir.join("Cargo.toml");
    let text =
        fs::read_to_string(&path).map_err(|e| format!("unreadable {}: {e}", path.display()))?;
    let parsed: toml::Table =
        toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let members = parsed
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(|m| m.as_array())
        .ok_or_else(|| format!("{}: no workspace.members array", path.display()))?;
    members
        .iter()
        .map(|m| {
            m.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{}: non-string workspace member {m}", path.display()))
        })
        .collect()
}

/// Whether one `workspace.members` pattern selects `path`: an exact path, or `dir/*` for each
/// direct child of `dir`.
fn member_matches(pattern: &str, path: &str) -> bool {
    match pattern.strip_suffix("/*") {
        Some(dir) => path
            .strip_prefix(dir)
            .and_then(|rest| rest.strip_prefix('/'))
            .is_some_and(|child| !child.is_empty() && !child.contains('/')),
        None => pattern == path,
    }
}

/// Registry and workspace discovery must agree in both directions: every layer names an existing
/// crate that is a workspace member, every crate with a manifest is listed, and none is listed
/// twice.
fn registry_violations(
    layers: &[&str],
    crates: &BTreeSet<String>,
    members: &[String],
) -> Vec<String> {
    let mut violations = Vec::new();
    let mut seen = BTreeSet::new();
    for layer in layers {
        if !seen.insert(*layer) {
            violations.push(format!("CRATE_LAYERS lists {layer} more than once"));
        }
        if !crates.contains(*layer) {
            violations.push(format!(
                "CRATE_LAYERS lists {layer}, but crates/{layer}/Cargo.toml does not exist"
            ));
        }
    }
    for name in crates {
        if !layers.contains(&name.as_str()) {
            violations.push(format!(
                "crates/{name} has a manifest but is not in CRATE_LAYERS"
            ));
        }
        let path = format!("crates/{name}");
        if !members.iter().any(|m| member_matches(m, &path)) {
            violations.push(format!(
                "crates/{name} is not selected by workspace.members"
            ));
        }
    }
    violations
}

#[test]
fn crates_depend_only_on_lower_layers() {
    let root = workspace_root();
    let crates = root.join("crates");
    let names = workspace_crate_names(&root).unwrap_or_else(|e| panic!("{e}"));
    let mut violations = Vec::new();
    for name in &names {
        let text = fs::read_to_string(crates.join(name).join("Cargo.toml"))
            .unwrap_or_else(|e| panic!("unreadable crates/{name}/Cargo.toml: {e}"));
        violations.extend(crate_layer_violations(name, &text));
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

/// Every crate is discovered and registered exactly once, and every registered layer exists.
#[test]
fn workspace_crates_and_layer_registry_agree() {
    let root = workspace_root();
    let names = workspace_crate_names(&root).unwrap_or_else(|e| panic!("{e}"));
    let members = workspace_members(&root).unwrap_or_else(|e| panic!("{e}"));
    let violations = registry_violations(CRATE_LAYERS, &names, &members);
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

/// Modules have one conventional definition in every source root (`src/` and `crates/*/src/`).
#[test]
fn modules_have_one_conventional_definition() {
    let violations = layout_violations(&workspace_root())
        .unwrap_or_else(|error| panic!("architecture guard: {error}"));
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn conventional_layout_accepts_leaf_and_mod_files_and_rejects_ambiguity() {
    let base = std::env::temp_dir().join(format!("dial-arch-layout-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let clean = base.join("clean");
    let dirty = base.join("dirty");
    for manifest in [&clean, &dirty] {
        fs::create_dir_all(manifest.join("src")).unwrap();
        fs::create_dir_all(manifest.join("crates/app/src")).unwrap();
    }
    // Accepted: leaf `foo.rs` with children in `foo/`, and `foo/mod.rs` alone.
    fs::create_dir_all(clean.join("src/leaf")).unwrap();
    fs::write(clean.join("src/leaf.rs"), "").unwrap();
    fs::write(clean.join("src/leaf/children.rs"), "").unwrap();
    fs::create_dir_all(clean.join("crates/app/src/modern")).unwrap();
    fs::write(clean.join("crates/app/src/modern/mod.rs"), "").unwrap();
    fs::write(clean.join("crates/app/src/modern/inner.rs"), "").unwrap();
    // Rejected: the same module defined by both `top.rs` and `top/mod.rs`, in the root package
    // and in a crate source root.
    fs::write(dirty.join("src/top.rs"), "").unwrap();
    fs::create_dir_all(dirty.join("src/top")).unwrap();
    fs::write(dirty.join("src/top/mod.rs"), "").unwrap();
    fs::write(dirty.join("crates/app/src/nest.rs"), "").unwrap();
    fs::create_dir_all(dirty.join("crates/app/src/nest")).unwrap();
    fs::write(dirty.join("crates/app/src/nest/mod.rs"), "").unwrap();
    let accepted = layout_violations(&clean);
    let rejected = layout_violations(&dirty);
    let _ = fs::remove_dir_all(&base);
    assert_eq!(accepted.unwrap(), Vec::<String>::new());
    let found = rejected.unwrap();
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found.iter().any(|v| v.starts_with("top.rs:")), "{found:?}");
    assert!(found.iter().any(|v| v.starts_with("nest.rs:")), "{found:?}");
}

#[test]
fn member_patterns_select_direct_children_only() {
    assert!(member_matches("crates/*", "crates/app"));
    assert!(!member_matches("crates/*", "crates"));
    assert!(!member_matches("crates/*", "crates/"));
    assert!(!member_matches("crates/*", "crates/app/inner"));
    assert!(member_matches("crates/app", "crates/app"));
    assert!(!member_matches("crates/app", "crates/other"));
    assert!(!member_matches(".", "crates/app"));
}

#[test]
fn registry_reports_unlisted_missing_duplicate_and_unselected_crates() {
    let crates: BTreeSet<String> = ["dial-core", "dial-extra"].map(str::to_owned).into();
    let all = ["crates/*".to_owned()];
    assert_eq!(
        registry_violations(&["dial-core", "dial-ghost", "dial-core"], &crates, &all),
        vec![
            "CRATE_LAYERS lists dial-ghost, but crates/dial-ghost/Cargo.toml does not exist"
                .to_owned(),
            "CRATE_LAYERS lists dial-core more than once".to_owned(),
            "crates/dial-extra has a manifest but is not in CRATE_LAYERS".to_owned(),
        ]
    );
    let only_core = ["crates/dial-core".to_owned()];
    assert_eq!(
        registry_violations(&["dial-core", "dial-extra"], &crates, &only_core),
        vec!["crates/dial-extra is not selected by workspace.members".to_owned()]
    );
    assert!(registry_violations(&["dial-core", "dial-extra"], &crates, &all).is_empty());
}

#[test]
fn workspace_discovery_is_read_from_the_manifests() {
    let base = std::env::temp_dir().join(format!("dial-arch-registry-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("crates/dial-a")).unwrap();
    fs::create_dir_all(base.join("crates/dial-b")).unwrap();
    fs::write(base.join("crates/dial-a/Cargo.toml"), "").unwrap();
    fs::write(base.join("crates/loose.txt"), "").unwrap();
    fs::write(
        base.join("Cargo.toml"),
        "[workspace]\nmembers = [\".\", \"crates/*\"]\n",
    )
    .unwrap();
    let names = workspace_crate_names(&base);
    let members = workspace_members(&base);
    let _ = fs::remove_dir_all(&base);
    assert_eq!(
        names.unwrap(),
        ["dial-a".to_owned()].into_iter().collect::<BTreeSet<_>>()
    );
    assert_eq!(
        members.unwrap(),
        vec![".".to_owned(), "crates/*".to_owned()]
    );
}

#[test]
fn crate_manifests_are_checked_against_the_layer_order() {
    let ok = "[dependencies]\ndial-core = { path = \"../dial-core\" }\n";
    assert!(crate_layer_violations("dial-llm", ok).is_empty());
    let up = "[dev-dependencies]\ndial-app.workspace = true\n";
    assert_eq!(
        crate_layer_violations("dial-core", up),
        vec!["crates/dial-core must not depend on dial-app".to_owned()]
    );
    let target = "[target.'cfg(unix)'.dependencies]\ndial-ui.workspace = true\n";
    assert_eq!(
        crate_layer_violations("dial-agent", target),
        vec!["crates/dial-agent must not depend on dial-ui".to_owned()]
    );
    assert_eq!(
        crate_layer_violations("dial-new", ok),
        vec!["crates/dial-new: not listed in CRATE_LAYERS".to_owned()]
    );
}

/// Strictly shrinking allowlist of legacy flat source directories exceeding 15 direct `.rs` files.
/// No new directory may exceed 15 files, and existing entries may only shrink over time.
const FLAT_DIR_MAX_FILES: usize = 15;
const FLAT_DIR_ALLOWLIST: &[(&str, usize)] = &[];

fn check_flat_dirs_in(dir: &Path, base: &Path, out: &mut Vec<String>) -> Result<(), String> {
    let entries =
        fs::read_dir(dir).map_err(|e| format!("unreadable directory {}: {e}", dir.display()))?;
    let mut rs_count = 0usize;
    let mut subdirs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("unreadable entry in {}: {e}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() {
            subdirs.push(path);
        } else if path.extension().is_some_and(|e| e == "rs") {
            rs_count += 1;
        }
    }
    let rel = dir
        .strip_prefix(base)
        .unwrap_or(dir)
        .to_string_lossy()
        .replace('\\', "/");
    let ceiling = FLAT_DIR_ALLOWLIST
        .iter()
        .find(|(allowed, _)| *allowed == rel)
        .map_or(FLAT_DIR_MAX_FILES, |(_, max)| *max);
    if rs_count > ceiling {
        out.push(format!(
            "{rel}: {rs_count} direct .rs files exceeds ceiling {ceiling}; group into submodules"
        ));
    }
    subdirs.sort();
    for sub in subdirs {
        check_flat_dirs_in(&sub, base, out)?;
    }
    Ok(())
}

/// Prevents new flat source dumps (>15 direct `.rs` files) and freezes legacy flat dirs from growing.
#[test]
fn no_new_flat_source_dirs() {
    let root = workspace_root();
    let roots = source_roots(&root).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    let mut violations = Vec::new();
    for src in roots {
        check_flat_dirs_in(&src, &root, &mut violations)
            .unwrap_or_else(|e| panic!("architecture guard: {e}"));
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

/// Headless lower-layer crates must never pull in terminal UI crates, and `dial-config` must stay
/// free of HTTP/AWS/LLM runtime dependencies.
#[test]
fn headless_crates_stay_decoupled_from_tui_and_http() {
    let root = workspace_root();
    let rules: &[(&str, &[&str])] = &[
        ("dial-protocol", &["ratatui", "crossterm", "dial-ui"]),
        ("dial-commands", &["ratatui", "crossterm", "dial-ui"]),
        (
            "dial-config",
            &[
                "ratatui",
                "crossterm",
                "dial-ui",
                "dial-llm",
                "ureq",
                "aws-config",
                "tiktoken-rs",
                "tungstenite",
            ],
        ),
        (
            "dial-daemon",
            &["ratatui", "crossterm", "dial-ui", "dial-llm", "ureq"],
        ),
        ("dial-git-panel", &["ratatui", "crossterm", "dial-ui"]),
        ("dial-client", &["ratatui", "crossterm", "dial-ui"]),
        (
            "dial-desktop-companion",
            &["ratatui", "crossterm", "dial-ui", "dial-app"],
        ),
    ];
    let mut violations = Vec::new();
    for (crate_name, forbidden) in rules {
        let path = root.join("crates").join(crate_name).join("Cargo.toml");
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("unreadable {}: {e}", path.display()));
        let parsed: toml::Table =
            toml::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
            if let Some(table) = parsed.get(section).and_then(|v| v.as_table()) {
                for dep in table.keys() {
                    if forbidden.contains(&dep.as_str()) {
                        violations.push(format!(
                            "crates/{crate_name} [{section}] must not depend on `{dep}`"
                        ));
                    }
                }
            }
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

/// Presentation code (`dial-ui`) must never branch on internal error prose to infer behavior.
fn ui_error_prose_violations(source: &str) -> Vec<(usize, String)> {
    const NEEDLES: &[&str] = &[
        ".contains(\"permission denied\")",
        ".contains(\"timed out\")",
        ".contains(\"rate limit\")",
        ".contains(\"syntax error:\")",
        ".contains(\"no such file\")",
        ".contains(\"approval denied\")",
    ];
    let mut found = Vec::new();
    for (idx, line) in source.lines().enumerate() {
        let code = line.split("//").next().unwrap_or("");
        let lower = code.to_ascii_lowercase();
        for needle in NEEDLES {
            if lower.contains(needle) {
                found.push((idx + 1, (*needle).to_owned()));
            }
        }
    }
    found
}

#[test]
fn ui_does_not_branch_on_error_prose() {
    let root = workspace_root();
    let roots = source_roots(&root).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    let exempt = exempt_paths(&roots).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    let files = module_files(&roots, "ui").unwrap_or_else(|e| panic!("architecture guard: {e}"));
    let mut violations = Vec::new();
    for file in files {
        if exempt.iter().any(|path| file.starts_with(path)) {
            continue;
        }
        let text = fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("unreadable {}: {e}", file.display()));
        let rel = file.strip_prefix(&root).unwrap_or(&file).display();
        for (line, needle) in ui_error_prose_violations(&text) {
            violations.push(format!(
                "{rel}:{line}: ui must not branch on error prose `{needle}`"
            ));
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn ui_error_prose_guard_detects_violations() {
    let bad = "if err.to_ascii_lowercase().contains(\"permission denied\") { retry(); }\n";
    let found = ui_error_prose_violations(bad);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, 1);
    let commented = "// err.contains(\"permission denied\")\n";
    assert!(ui_error_prose_violations(commented).is_empty());
    let ok = "if diag.code == DiagnosticCode::PermissionDenied { show_boundary(); }\n";
    assert!(ui_error_prose_violations(ok).is_empty());
}

/// Non-provider crates must never infer capabilities from hardcoded model-name prefixes.
fn model_name_prefix_violations(source: &str) -> Vec<(usize, String)> {
    const PREFIXES: &[&str] = &[
        "starts_with(\"claude-\")",
        "starts_with(\"gpt-\")",
        "starts_with(\"gemini-\")",
        "starts_with(\"o1-\")",
        "starts_with(\"o3-\")",
        "starts_with(\"qwen\")",
        "starts_with(\"llama\")",
    ];
    let mut found = Vec::new();
    for (idx, line) in source.lines().enumerate() {
        let code = line.split("//").next().unwrap_or("");
        for needle in PREFIXES {
            if code.contains(needle) {
                found.push((idx + 1, (*needle).to_owned()));
            }
        }
    }
    found
}

#[test]
fn no_model_name_prefix_checks_outside_dial_llm() {
    let root = workspace_root();
    let roots = source_roots(&root).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    let exempt = exempt_paths(&roots).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    let mut violations = Vec::new();
    let mut files = Vec::new();
    for module in ["agent", "ui", "app"] {
        files.extend(
            module_files(&roots, module).unwrap_or_else(|e| panic!("architecture guard: {e}")),
        );
    }
    let client_src = root.join("crates/dial-client/src");
    rust_files(&client_src, &mut files).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    for file in files {
        if exempt.iter().any(|path| file.starts_with(path)) {
            continue;
        }
        let text = fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("unreadable {}: {e}", file.display()));
        let rel = file.strip_prefix(&root).unwrap_or(&file).display();
        for (line, needle) in model_name_prefix_violations(&text) {
            violations.push(format!(
                "{rel}:{line}: capability check must not use model prefix `{needle}` outside dial-llm"
            ));
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn model_name_prefix_guard_detects_violations() {
    assert_eq!(
        model_name_prefix_violations("if model.starts_with(\"claude-\") { true }").len(),
        1
    );
    assert!(model_name_prefix_violations("// model.starts_with(\"gpt-\")\n").is_empty());
    assert!(
        model_name_prefix_violations("caps.model.supports_tools == CapabilityState::Available")
            .is_empty()
    );
}

/// Frontends render structured engine state and typed diagnostics; they must not classify
/// provider errors directly.
fn frontend_provider_error_violations(source: &str) -> Vec<(usize, String)> {
    const NEEDLES: &[&str] = &["errors::classify", "ErrorClass::"];
    let mut found = Vec::new();
    for (idx, line) in source.lines().enumerate() {
        let code = line.split("//").next().unwrap_or("");
        for needle in NEEDLES {
            if code.contains(needle) {
                found.push((idx + 1, (*needle).to_owned()));
            }
        }
    }
    found
}

#[test]
fn frontends_do_not_classify_provider_errors() {
    let root = workspace_root();
    let roots = source_roots(&root).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    let exempt = exempt_paths(&roots).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    let mut files = Vec::new();
    files.extend(module_files(&roots, "ui").unwrap_or_else(|e| panic!("architecture guard: {e}")));
    for dir in ["apps/desktop/src-tauri/src", "apps/cli/src"] {
        let path = root.join(dir);
        if path.is_dir() {
            rust_files(&path, &mut files).unwrap_or_else(|e| panic!("architecture guard: {e}"));
        }
    }
    let mut violations = Vec::new();
    for file in files {
        if exempt.iter().any(|path| file.starts_with(path)) {
            continue;
        }
        let text = fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("unreadable {}: {e}", file.display()));
        let rel = file.strip_prefix(&root).unwrap_or(&file).display();
        for (line, needle) in frontend_provider_error_violations(&text) {
            violations.push(format!(
                "{rel}:{line}: frontend must not classify provider errors directly (`{needle}`)"
            ));
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn frontend_provider_error_guard_detects_violations() {
    assert_eq!(
        frontend_provider_error_violations("match errors::classify(&err) { _ => {} }").len(),
        1
    );
    assert_eq!(
        frontend_provider_error_violations("if matches!(class, ErrorClass::RateLimited { .. }) {}")
            .len(),
        1
    );
    assert!(frontend_provider_error_violations("// errors::classify(&err)\n").is_empty());
    assert!(
        frontend_provider_error_violations("if state == OperationState::Waiting {}").is_empty()
    );
}

/// Steps of the agent loop that decide how to go on. Only `run/turn/step.rs` may take them; a
/// foreground turn or worker that does is growing a second loop.
fn agent_loop_decisions(source: &str) -> Vec<(usize, String)> {
    const NEEDLES: &[&str] = &[
        ".drive(",
        "reply_triage::truncation",
        "Truncation::",
        "FormFailure::of(",
        "recovery.form(",
        "Setback::Truncation",
        "Setback::NoAnswer",
    ];
    source
        .lines()
        .enumerate()
        .flat_map(|(idx, line)| {
            let code = line.split("//").next().unwrap_or("");
            NEEDLES
                .iter()
                .filter(|needle| code.contains(**needle))
                .map(|needle| (idx + 1, (*needle).to_owned()))
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn foreground_turns_and_workers_share_one_agent_loop() {
    assert_eq!(
        agent_loop_decisions("engine.drive(|engine| turn.step(engine)) // .drive(").len(),
        1
    );
    let root = workspace_root();
    let agent = root.join("crates/dial-agent/src/agent");
    let roots = source_roots(&root).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    let exempt = exempt_paths(&roots).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    // The loop itself, and the two owners that define what it calls.
    let owners = [
        "run/turn/step.rs",
        "run/turning/reply_triage.rs",
        "run/turn/progress.rs",
    ]
    .map(|path| agent.join(path));
    let owned = fs::read_to_string(&owners[0]).expect("the shared agent loop");
    assert!(
        agent_loop_decisions(&owned).len() >= 5,
        "the guard no longer matches the loop's own code"
    );
    let mut files = Vec::new();
    rust_files(&agent, &mut files).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    let mut violations = Vec::new();
    for file in files {
        if owners.contains(&file) || exempt.iter().any(|path| file.starts_with(path)) {
            continue;
        }
        let text = fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("unreadable {}: {e}", file.display()));
        let rel = file.strip_prefix(&root).unwrap_or(&file).display();
        for (line, needle) in agent_loop_decisions(&text) {
            violations.push(format!(
                "{rel}:{line}: `{needle}` belongs in run/turn/step.rs"
            ));
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

/// Frontends render structured state and must not import agent completion or verification policy.
fn frontend_policy_import_violations(source: &str) -> Vec<(usize, String)> {
    const NEEDLES: &[&str] = &[
        "outcome::completion",
        "verify::checks",
        "verify::obligations",
        "verify::evidence",
        "verify::requirements",
    ];
    let mut found = Vec::new();
    for (idx, line) in source.lines().enumerate() {
        let code = line.split("//").next().unwrap_or("");
        for needle in NEEDLES {
            if code.contains(needle) {
                found.push((idx + 1, (*needle).to_owned()));
            }
        }
    }
    found
}

#[test]
fn frontends_do_not_import_agent_completion_or_verify_policy() {
    let root = workspace_root();
    let roots = source_roots(&root).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    let exempt = exempt_paths(&roots).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    let mut files = Vec::new();
    files.extend(module_files(&roots, "ui").unwrap_or_else(|e| panic!("architecture guard: {e}")));
    for dir in ["apps/desktop/src-tauri/src", "apps/cli/src"] {
        let path = root.join(dir);
        if path.is_dir() {
            rust_files(&path, &mut files).unwrap_or_else(|e| panic!("architecture guard: {e}"));
        }
    }
    let mut violations = Vec::new();
    for file in files {
        if exempt.iter().any(|path| file.starts_with(path)) {
            continue;
        }
        let text = fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("unreadable {}: {e}", file.display()));
        let rel = file.strip_prefix(&root).unwrap_or(&file).display();
        for (line, needle) in frontend_policy_import_violations(&text) {
            violations.push(format!(
                "{rel}:{line}: frontend must not import agent policy `{needle}`"
            ));
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn frontend_policy_import_guard_detects_violations() {
    assert_eq!(
        frontend_policy_import_violations("use dial_agent::agent::outcome::completion;").len(),
        1
    );
    assert_eq!(
        frontend_policy_import_violations("let ok = agent::verify::checks::done();").len(),
        1
    );
    assert!(frontend_policy_import_violations("// outcome::completion\n").is_empty());
    assert!(frontend_policy_import_violations("let view = session.operation_view();").is_empty());
}

/// UI presentation layers (`dial-ui`, `apps/desktop/src-tauri`) must never import tool execution
/// internals or inspect `execution::Effects`.
fn ui_tool_exec_violations(source: &str) -> Vec<(usize, String)> {
    const NEEDLES: &[&str] = &["tools::exec::", "execution::Effects", "Effects::"];
    let mut found = Vec::new();
    for (idx, line) in source.lines().enumerate() {
        let code = line.split("//").next().unwrap_or("");
        for needle in NEEDLES {
            if code.contains(needle) {
                found.push((idx + 1, (*needle).to_owned()));
            }
        }
    }
    found
}

#[test]
fn ui_frontends_do_not_access_tool_exec_or_effects() {
    let root = workspace_root();
    let roots = source_roots(&root).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    let exempt = exempt_paths(&roots).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    let mut files = Vec::new();
    files.extend(module_files(&roots, "ui").unwrap_or_else(|e| panic!("architecture guard: {e}")));
    let tauri_src = root.join("apps/desktop/src-tauri/src");
    if tauri_src.is_dir() {
        rust_files(&tauri_src, &mut files).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    }
    let mut violations = Vec::new();
    for file in files {
        if exempt.iter().any(|path| file.starts_with(path)) {
            continue;
        }
        let text = fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("unreadable {}: {e}", file.display()));
        let rel = file.strip_prefix(&root).unwrap_or(&file).display();
        for (line, needle) in ui_tool_exec_violations(&text) {
            violations.push(format!(
                "{rel}:{line}: UI frontend must not access tool execution or effects (`{needle}`)"
            ));
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn ui_tool_exec_guard_detects_violations() {
    assert_eq!(
        ui_tool_exec_violations("dial_tools::tools::exec::sandbox::run();").len(),
        1
    );
    assert_eq!(
        ui_tool_exec_violations("if effects == Effects::Mutated {}").len(),
        1
    );
    assert!(ui_tool_exec_violations("// tools::exec::sandbox\n").is_empty());
    assert!(ui_tool_exec_violations("use crate::runtime::execution::ToolStatus;").is_empty());
}

/// Core execution, outcome, and verification owner crates must stay wired into the shared Pillar 15
/// invariant predicates in `dial_core::runtime::invariants`.
fn missing_invariant_owner_suites(owners: &[(&str, &str)]) -> Vec<String> {
    owners
        .iter()
        .filter_map(|(rel, text)| {
            (!text.contains("runtime::invariants::")).then_some((*rel).to_owned())
        })
        .collect()
}

#[test]
fn invariant_suite_wired_into_owner_crates() {
    const OWNERS: &[&str] = &[
        "crates/dial-core/src/runtime/contracts/operation/tests.rs",
        "crates/dial-tools/src/tools/surface/outcome/tests.rs",
        "crates/dial-tools/src/tools/exec/execution/tests.rs",
        "crates/dial-agent/src/agent/verify/evidence/tests.rs",
        "crates/dial-agent/src/agent/verify/review/verification_receipts/tests.rs",
    ];
    let root = workspace_root();
    let contents: Vec<(&str, String)> = OWNERS
        .iter()
        .map(|rel| {
            let path = root.join(rel);
            let text = fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("unreadable {}: {e}", path.display()));
            (*rel, text)
        })
        .collect();
    let refs: Vec<(&str, &str)> = contents.iter().map(|(r, t)| (*r, t.as_str())).collect();
    let missing = missing_invariant_owner_suites(&refs);
    assert!(
        missing.is_empty(),
        "owner suites stopped exercising runtime::invariants: {}",
        missing.join(", ")
    );
}

#[test]
fn invariant_owner_guard_detects_missing_suite() {
    assert_eq!(
        missing_invariant_owner_suites(&[
            (
                "a.rs",
                "use crate::runtime::invariants::failed_cannot_prove;"
            ),
            ("b.rs", "assert!(true);"),
        ]),
        vec!["b.rs".to_owned()]
    );
    assert!(
        missing_invariant_owner_suites(&[(
            "a.rs",
            "crate::runtime::invariants::cancellation_cannot_succeed(true, p)"
        )])
        .is_empty()
    );
}

fn contract_crate_src(root: &Path, crate_name: &str) -> PathBuf {
    match crate_name {
        "dial" => root.join("apps/cli/src"),
        "dial-desktop" => root.join("apps/desktop/src-tauri/src"),
        other => root.join("crates").join(other).join("src"),
    }
}

fn file_declares_fn_or_mod(path: &Path, needle: &str) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    let fn_pat = format!("fn {needle}");
    let mod_pat = format!("mod {needle}");
    text.contains(&fn_pat) || text.contains(&mod_pat)
}

fn selector_resolves(root: &Path, kind: &str, crate_name: &str, selector: &str) -> bool {
    if kind == "test-integration" {
        let parts: Vec<&str> = selector
            .split("::")
            .filter(|part| !part.is_empty())
            .collect();
        let base = root.join("tests/integration");
        for i in (1..=parts.len()).rev() {
            let mut sub = base.clone();
            for seg in &parts[..i] {
                sub.push(seg);
            }
            let rs = sub.with_extension("rs");
            if rs.exists() || sub.is_dir() {
                if i == parts.len() {
                    return true;
                }
                let needle = parts[i];
                if rs.exists() && file_declares_fn_or_mod(&rs, needle) {
                    return true;
                }
                if sub.is_dir() {
                    let mut files = Vec::new();
                    if rust_files(&sub, &mut files).is_ok() {
                        for file in files {
                            if file_declares_fn_or_mod(&file, needle) {
                                return true;
                            }
                        }
                    }
                }
            }
        }
        return false;
    }

    let src = contract_crate_src(root, crate_name);
    let trailing_sep = selector.ends_with("::");
    let parts: Vec<&str> = selector
        .trim_end_matches("::")
        .split("::")
        .filter(|part| !part.is_empty())
        .collect();
    if parts.is_empty() || !src.is_dir() {
        return false;
    }
    let mut cur = src;
    for (idx, part) in parts.iter().enumerate() {
        let dir = cur.join(part);
        let mod_rs = dir.join("mod.rs");
        let file_rs = cur.join(format!("{part}.rs"));
        if dir.is_dir() && (mod_rs.exists() || file_rs.exists()) {
            cur = dir;
            continue;
        }
        if file_rs.exists() {
            if idx + 1 == parts.len() {
                return true;
            }
            return idx + 2 == parts.len()
                && !trailing_sep
                && file_declares_fn_or_mod(&file_rs, parts[idx + 1]);
        }
        let parent_file = {
            let sibling = cur.with_extension("rs");
            if sibling.exists() {
                Some(sibling)
            } else {
                let m = cur.join("mod.rs");
                m.exists().then_some(m)
            }
        };
        if idx + 1 == parts.len() {
            if parent_file.is_some_and(|parent| file_declares_fn_or_mod(&parent, part)) {
                return true;
            }
            if !trailing_sep && let Ok(entries) = fs::read_dir(&cur) {
                return entries.flatten().any(|entry| {
                    let path = entry.path();
                    path.extension().is_some_and(|ext| ext == "rs")
                        && path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .is_some_and(|stem| stem.starts_with(part))
                });
            }
        }
        return false;
    }
    true
}

fn stale_contract_selectors(root: &Path, contract_name: &str, text: &str) -> Vec<String> {
    let mut stale = Vec::new();
    for (idx, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with("shared ")
            || line.starts_with("skip ")
        {
            continue;
        }
        let toks: Vec<&str> = line.split_whitespace().collect();
        let (kind, crate_name, selector) = match toks.as_slice() {
            ["test-lib", crate_name, selector, ..] => ("test-lib", *crate_name, *selector),
            [
                kind @ ("test-bin" | "test-integration"),
                crate_name,
                _target,
                selector,
                ..,
            ] => (*kind, *crate_name, *selector),
            _ => {
                stale.push(format!("{contract_name}:{}: malformed `{line}`", idx + 1));
                continue;
            }
        };
        if !selector_resolves(root, kind, crate_name, selector) {
            stale.push(format!(
                "{contract_name}:{}: {kind} {crate_name} {selector}",
                idx + 1
            ));
        }
    }
    stale
}

/// Every selector in `tests/contracts/*.txt` must resolve to a real module definition path (never
/// merely a `pub use` re-export), because `cargo test -- <filter>` matches definition paths.
#[test]
fn contract_selectors_resolve_to_real_paths() {
    let root = workspace_root();
    let dir = root.join("tests/contracts");
    let mut stale = Vec::new();
    let mut files = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("unreadable {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "txt"))
        .collect::<Vec<_>>();
    files.sort();
    for path in files {
        let name = path.file_name().unwrap().to_string_lossy();
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("unreadable {}: {e}", path.display()));
        stale.extend(stale_contract_selectors(&root, &name, &text));
    }
    assert!(
        stale.is_empty(),
        "stale platform contract selectors:\n{}",
        stale.join("\n")
    );
}

#[test]
fn contract_selector_guard_detects_stale_paths() {
    let root = workspace_root();
    let sample = "\
# comment
shared cli
test-lib dial-core platform::proc::procinfo
test-lib dial-core platform::does_not_exist::tests::
test-integration dial integration nonexistent_suite::test_foo
";
    let stale = stale_contract_selectors(&root, "sample.txt", sample);
    assert_eq!(stale.len(), 2, "expected 2 stale selectors, got {stale:?}");
    assert!(stale[0].contains("does_not_exist"));
    assert!(stale[1].contains("nonexistent_suite"));
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn extract_include_targets(source: &str) -> Vec<String> {
    let mut targets = Vec::new();
    let mut in_block_comment = false;
    for raw in source.lines() {
        let mut line = raw.trim();
        if in_block_comment {
            if let Some(end) = line.find("*/") {
                line = line[end + 2..].trim();
                in_block_comment = false;
            } else {
                continue;
            }
        }
        if line.starts_with("//") {
            continue;
        }
        if let Some(start) = line.find("/*")
            && !line[start + 2..].contains("*/")
        {
            line = &line[..start];
            in_block_comment = true;
        }
        for macro_name in ["include_str!(\"", "include_bytes!(\""] {
            let mut rest = line;
            while let Some(pos) = rest.find(macro_name) {
                let after = &rest[pos + macro_name.len()..];
                let Some(end) = after.find('"') else {
                    break;
                };
                let target = &after[..end];
                if !target.is_empty() && !target.contains('\\') {
                    // Only accept literal one-argument macro calls (`include_str!("path")`).
                    let tail = after[end + 1..].trim_start();
                    if tail.starts_with(')') {
                        targets.push(target.to_owned());
                    }
                }
                rest = &after[end + 1..];
            }
        }
    }
    targets
}

fn find_ignored_paths(root: &Path, rel_paths: &[String]) -> Vec<String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    if rel_paths.is_empty() || !root.join(".git").exists() {
        return Vec::new();
    }
    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["check-ignore", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn git check-ignore");
    if let Some(mut stdin) = child.stdin.take() {
        for path in rel_paths {
            let _ = writeln!(stdin, "{path}");
        }
    }
    let output = child.wait_with_output().expect("wait git check-ignore");
    // Exit 0 = at least one path is ignored; exit 1 = none ignored.
    if output.status.code() != Some(0) && output.status.code() != Some(1) {
        panic!(
            "git check-ignore failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Every literal `include_str!`/`include_bytes!` target under `crates/` and `apps/` must exist
/// and must not be untracked-and-ignored by Git (catching global/local ignore rules that break
/// clean checkouts, such as `coverage/sitecustomize.py`).
#[test]
fn embedded_assets_are_not_gitignored() {
    let root = workspace_root();
    let mut sources = Vec::new();
    for dir in ["crates", "apps"] {
        let base = root.join(dir);
        if base.is_dir() {
            rust_files(&base, &mut sources).expect("walk source trees");
        }
    }
    let mut checked = BTreeSet::new();
    for source in sources {
        let Ok(text) = fs::read_to_string(&source) else {
            continue;
        };
        let parent = source.parent().unwrap_or(&root);
        for target in extract_include_targets(&text) {
            let resolved = normalize_lexical(&parent.join(&target));
            if let Ok(rel) = resolved.strip_prefix(&root)
                && resolved.exists()
            {
                checked.insert(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let rel_paths: Vec<String> = checked.into_iter().collect();
    let ignored = find_ignored_paths(&root, &rel_paths);
    assert!(
        ignored.is_empty(),
        "embedded assets are ignored by git and missing from clean checkouts:\n{}",
        ignored.join("\n")
    );
}

#[test]
fn embedded_asset_guard_detects_ignored_targets() {
    let extracted = extract_include_targets(
        r#"
// include_str!("commented.py")
const A: &str = include_str!("sitecustomize.py");
const B: &[u8] = include_bytes!("nested/blob.bin");
const C: &str = include_str!(concat!(env!("OUT_DIR"), "/gen.rs"));
"#,
    );
    assert_eq!(extracted, vec!["sitecustomize.py", "nested/blob.bin"]);

    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["init", "-q"])
        .status()
        .expect("git init");
    assert!(status.success(), "git init failed");
    fs::write(root.join(".gitignore"), "coverage/\n").expect("write .gitignore");
    fs::create_dir_all(root.join("coverage")).expect("create coverage");
    fs::write(root.join("coverage/sitecustomize.py"), "x = 1\n").expect("write asset");
    fs::write(root.join("kept.txt"), "ok\n").expect("write kept");

    let ignored = find_ignored_paths(
        root,
        &[
            "coverage/sitecustomize.py".to_owned(),
            "kept.txt".to_owned(),
        ],
    );
    assert_eq!(ignored, vec!["coverage/sitecustomize.py"]);
}

/// Non-`dial-llm` crates must reuse `dial_llm::llm::{is_loopback_url, is_loopback_host}` instead
/// of re-parsing host strings into `IpAddr` and checking `is_loopback()`.
fn handrolled_loopback_violations(source: &str) -> Vec<usize> {
    let lines: Vec<&str> = source
        .lines()
        .map(|line| line.split("//").next().unwrap_or(""))
        .collect();
    let mut found = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if !line.contains(".is_loopback()") {
            continue;
        }
        let start = idx.saturating_sub(6);
        let window = &lines[start..=idx];
        let parses_ip = window
            .iter()
            .any(|l| l.contains(".parse::<") && l.contains("IpAddr"));
        if parses_ip {
            found.push(idx + 1);
        }
    }
    found
}

#[test]
fn no_handrolled_loopback_host_checks() {
    let root = workspace_root();
    let mut files = Vec::new();
    for dir in [
        "crates/dial-storage/src",
        "crates/dial-tools/src",
        "crates/dial-agent/src",
        "crates/dial-app/src",
        "apps/cli/src",
    ] {
        let base = root.join(dir);
        if base.is_dir() {
            rust_files(&base, &mut files).unwrap_or_else(|e| panic!("architecture guard: {e}"));
        }
    }
    let mut violations = Vec::new();
    for file in files {
        let rel = file
            .strip_prefix(&root)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        if rel.ends_with("/tests.rs")
            || rel.ends_with("_tests.rs")
            || rel.contains("/tests/")
            || rel.ends_with("/test_support.rs")
        {
            continue;
        }
        let text = fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("unreadable {}: {e}", file.display()));
        for line in handrolled_loopback_violations(&text) {
            violations.push(format!(
                "{rel}:{line}: reuse dial_llm::llm::{{is_loopback_url, is_loopback_host}} instead of parsing IpAddr::is_loopback inline"
            ));
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn handrolled_loopback_guard_detects_duplicates() {
    let bad = r#"
let loopback = host == "localhost"
    || host
        .trim_matches(['[', ']'])
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback());
"#;
    assert_eq!(handrolled_loopback_violations(bad).len(), 1);
    assert!(
        handrolled_loopback_violations("let loopback = crate::llm::is_loopback_host(host);")
            .is_empty()
    );
    assert!(
        handrolled_loopback_violations("if !bind.ip().is_loopback() { return Err(e); }").is_empty()
    );
    assert!(
        handrolled_loopback_violations("// .parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())\n")
            .is_empty()
    );
}

fn char_boundary_loop_violations(text: &str) -> Vec<usize> {
    let mut hits = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") {
            continue;
        }
        if trimmed.contains("while ") && trimmed.contains(".is_char_boundary(") {
            hits.push(idx + 1);
        }
    }
    hits
}

/// Production code reuses `dial_core::text::{truncate_bytes, tail_bytes, clip_bytes_to}` (or std
/// `str::{floor,ceil}_char_boundary` in leaf crates) instead of hand-rolled `is_char_boundary`
/// loops.
#[test]
fn no_handrolled_char_boundary_truncation_loops() {
    let root = workspace_root();
    let mut files = Vec::new();
    for dir in [root.join("crates"), root.join("apps")] {
        rust_files(&dir, &mut files).unwrap_or_else(|e| panic!("architecture guard: {e}"));
    }
    let mut violations = Vec::new();
    for file in files {
        let rel = file
            .strip_prefix(&root)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        if rel.ends_with("/tests.rs")
            || rel.ends_with("_tests.rs")
            || rel.contains("/tests/")
            || rel.ends_with("/test_support.rs")
            || rel.ends_with("/build.rs")
        {
            continue;
        }
        let text = fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("unreadable {}: {e}", file.display()));
        for line in char_boundary_loop_violations(&text) {
            violations.push(format!(
                "{rel}:{line}: reuse dial_core::text::{{truncate_bytes, tail_bytes, clip_bytes_to}} or str::floor_char_boundary instead of a manual is_char_boundary loop"
            ));
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn char_boundary_loop_guard_detects_duplicates() {
    assert_eq!(
        char_boundary_loop_violations("while !text.is_char_boundary(end) { end -= 1; }"),
        vec![1]
    );
    assert!(char_boundary_loop_violations("dial_core::text::truncate_bytes(text, max)").is_empty());
    assert!(char_boundary_loop_violations("text.floor_char_boundary(max)").is_empty());
    assert!(char_boundary_loop_violations("// while !text.is_char_boundary(end) {}").is_empty());
}

/// Lines of `matches!` calls that spell out every member of a tool family.
fn tool_family_copies(source: &str) -> Vec<usize> {
    const FAMILIES: [&[&str]; 2] = [
        &["\"write\"", "\"edit\"", "\"ast_edit\""],
        &["\"grep\"", "\"glob\"", "\"find\""],
    ];
    source
        .match_indices("matches!(")
        .filter(|(start, _)| {
            // Tool names never contain `;`, so the statement end bounds an unbalanced call.
            let call = source[*start..].split(';').next().unwrap_or_default();
            let mut depth = 0usize;
            let end = call
                .char_indices()
                .find(|(_, c)| {
                    match c {
                        '(' => depth += 1,
                        ')' => depth = depth.saturating_sub(1),
                        _ => return false,
                    }
                    depth == 0
                })
                .map_or(call.len(), |(end, _)| end);
            FAMILIES
                .iter()
                .any(|members| members.iter().all(|name| call[..end].contains(name)))
        })
        .map(|(start, _)| source[..start].matches('\n').count() + 1)
        .collect()
}

/// A tool added to a family must reach every consumer, so only `surface/families.rs` lists members.
#[test]
fn tool_families_have_one_owner() {
    let root = workspace_root();
    let mut files = Vec::new();
    rust_files(&root.join("crates"), &mut files)
        .unwrap_or_else(|e| panic!("architecture guard: {e}"));
    let mut violations = Vec::new();
    let mut owner_seen = false;
    for file in files {
        let rel = file
            .strip_prefix(&root)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        if rel.ends_with("/tests.rs") || rel.ends_with("_tests.rs") || rel.contains("/tests/") {
            continue;
        }
        let text = fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("unreadable {}: {e}", file.display()));
        let lines = tool_family_copies(&text);
        if rel == "crates/dial-tools/src/tools/surface/families.rs" {
            owner_seen = lines.len() == 2;
            continue;
        }
        for line in lines {
            violations.push(format!(
                "{rel}:{line}: use dial_tools::tools::surface::families instead of listing a tool family"
            ));
        }
    }
    assert!(owner_seen, "the tool family owner moved or changed shape");
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn tool_family_guard_detects_copies_but_not_partial_policies() {
    assert_eq!(
        tool_family_copies(
            "x();\nmatches!(call.name.as_str(), \"edit\" | \"write\" | \"ast_edit\")"
        ),
        vec![2]
    );
    assert_eq!(
        tool_family_copies(
            "matches!(name, \"read\"\n | \"find\" | \"grep\"\n | \"glob\" | \"lsp\")"
        ),
        vec![1]
    );
    assert!(tool_family_copies("matches!(name, \"read\" | \"grep\" | \"glob\")").is_empty());
    assert!(
        tool_family_copies("matches!(a, \"write\" | \"edit\") || matches!(b, \"ast_edit\")")
            .is_empty()
    );
}

/// Files that may name several test or lint runners. Credit for a check should come from a declared
/// check, not from recognising one more command, so this list may only shrink.
const RUNNER_LIST_OWNERS: &[&str] = &[
    "crates/dial-agent/src/agent/memory/selfplay.rs",
    "crates/dial-agent/src/agent/modes/cleanse/checkers.rs",
    "crates/dial-agent/src/agent/modes/cleanse/parsers.rs",
    "crates/dial-agent/src/agent/verify/checks/analysis.rs",
    "crates/dial-agent/src/agent/verify/verification.rs",
    "crates/dial-agent/src/agent/verify/verification/test_targets.rs",
    "crates/dial-desktop-companion/src/mind.rs",
    "crates/dial-llm/src/config/runtime_sections/tools/bash_interceptor.rs",
];

/// Whether non-comment source names at least three distinct runners inside string literals.
fn lists_runners(source: &str) -> bool {
    const RUNNERS: &[&str] = &[
        "cargo test",
        "cargo check",
        "cargo clippy",
        "npm test",
        "go test",
        "make test",
        "pytest",
        "mypy",
        "eslint",
        "ruff",
        "rspec",
        "ctest",
        "deno test",
        "bun test",
        "dotnet test",
        "swift test",
    ];
    let literals: Vec<&str> = source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(|line| line.split('"').skip(1).step_by(2))
        .collect();
    let names = |literal: &str, runner: &str| {
        literal.match_indices(runner).any(|(at, _)| {
            let word = |c: char| c.is_alphanumeric() || c == '_';
            !literal[..at].ends_with(word) && !literal[at + runner.len()..].starts_with(word)
        })
    };
    RUNNERS
        .iter()
        .filter(|runner| literals.iter().any(|literal| names(literal, runner)))
        .count()
        >= 3
}

#[test]
fn command_recognisers_do_not_spread() {
    let root = workspace_root();
    let mut files = Vec::new();
    rust_files(&root.join("crates"), &mut files)
        .unwrap_or_else(|e| panic!("architecture guard: {e}"));
    let mut found = Vec::new();
    for file in files {
        let rel = file
            .strip_prefix(&root)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        if rel.ends_with("tests.rs") || rel.contains("/tests/") {
            continue;
        }
        let text = fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("unreadable {}: {e}", file.display()));
        if lists_runners(&text) {
            found.push(rel);
        }
    }
    found.sort();
    assert_eq!(
        found, RUNNER_LIST_OWNERS,
        "use a declared check instead of a new runner list; remove entries that no longer apply"
    );
}

#[test]
fn runner_list_guard_ignores_comments_and_single_mentions() {
    assert!(lists_runners(r#"["cargo test", "pytest", "mypy src"]"#));
    assert!(!lists_runners(r#"["cargo test", "pytest"]"#));
    assert!(!lists_runners("// \"cargo test\" \"pytest\" \"mypy\""));
    assert!(!lists_runners(r#"["cargo test", "pytest", "mypyc"]"#));
}

/// Settling an experiment removes its switch, so this count may only shrink. Raising it needs the
/// maintainer's explicit decision.
#[test]
fn experimental_switches_only_shrink() {
    const SWITCHES: usize = 26;
    let path = workspace_root().join("crates/dial-llm/src/config/types/workflow.rs");
    let source = fs::read_to_string(&path).expect("readable workflow config");
    let body = source
        .split_once("pub struct ExperimentalConfig {")
        .and_then(|(_, rest)| rest.split_once("\n}"))
        .expect("ExperimentalConfig moved")
        .0;
    let count = body
        .lines()
        .filter(|line| line.starts_with("    pub "))
        .count();
    assert_eq!(
        count, SWITCHES,
        "settle an existing experiment before adding a switch; lower SWITCHES after removing one"
    );
}
