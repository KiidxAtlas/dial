//! The `bash` tool: platform-native shell execution, process ownership, live output and artifacts.

use super::sandbox::inherit_allowed_env;
#[cfg(not(windows))]
use super::sandbox::{Policy, Sandbox};
use crate::config::types::ShellBackend;
use crate::runtime::execution::{
    Completeness, Effects, OutputIntegrity, ProcessOutcome, ShellLaunch, ShellStdin, ToolStatus,
};
use crate::tools::{ToolOutput, Workspace, opt_bool, opt_u64, req_str};
use crate::workspace_copy::SCRATCH_DIR;
use anyhow::Result;
use serde_json::Value;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
pub mod session;
use session::{SessionClaim, admit};

const DEFAULT_BASH_TIMEOUT_SECS: u64 = 300;

/// The command's working directory: the primary root by default, or `cwd` / a leading simple
/// `cd path && ...` resolved through [`Workspace::resolve`], so explicitly added roots work and
/// symlink escapes, protected Dial storage and undeclared directories stay refused.
fn working_directory(
    ws: &Workspace,
    args: &Value,
    command: &str,
) -> Result<(std::path::PathBuf, String), String> {
    let mut cwd = ws.root().to_path_buf();
    if let Some(value) = args.get("cwd").filter(|v| !v.is_null()) {
        let value = value.as_str().ok_or("cwd must be a string")?;
        cwd = ws.resolve(value)?;
        if !cwd.is_dir() {
            return Err("cwd must be an existing directory inside a workspace root".into());
        }
    }
    #[cfg(not(windows))]
    {
        // Retain the bash convenience of accepting an initial `cd path && ...`; PowerShell
        // commands stay untouched and use the explicit `cwd` argument/current directory.
        // Retain the bash convenience of accepting an initial `cd path && ...` or `cd "path" && ...`
        // (and `;`-separated form); PowerShell stays untouched and uses explicit `cwd`.
        let trimmed = command.trim_start();
        if let Some(rest) = trimmed.strip_prefix("cd ")
            && let Some((raw_target, script)) =
                rest.split_once(" && ").or_else(|| rest.split_once("; "))
        {
            let raw_target = raw_target.trim();
            let unquoted = raw_target
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .or_else(|| {
                    raw_target
                        .strip_prefix('\'')
                        .and_then(|s| s.strip_suffix('\''))
                })
                .unwrap_or(raw_target);
            if !unquoted.is_empty()
                && !unquoted.contains(['\'', '"', '`', '$', ';', '|', '&', '<', '>'])
            {
                // Relative targets are relative to the effective cwd, not the primary root.
                let candidate = cwd.join(unquoted);
                if let Some(path) = candidate
                    .to_str()
                    .and_then(|candidate| ws.resolve(candidate).ok())
                    && path.is_dir()
                {
                    return Ok((path, script.to_owned()));
                }
            }
        }
    }
    Ok((cwd, command.to_owned()))
}

/// Recognize only Dial's own Unix scratch variable in a fresh shell. Keep the script
/// untouched; a literal '$TMPDIR', a session's reassignment, or a failed resolution
/// must not redirect preflight away from the original WAL.
fn wal_scratch_directory(ws: &Workspace, args: &Value, first: &str) -> Option<PathBuf> {
    let target = first.strip_prefix("cd ")?.trim_start();
    if cfg!(windows) || args.get("session").is_some_and(|v| !v.is_null()) {
        return None;
    }
    let scratch = ws.resolve(SCRATCH_DIR).ok()?;
    match target {
        "\"$TMPDIR\"" | "\"${TMPDIR}\"" => (),
        "$TMPDIR" if !scratch.to_str()?.contains([' ', '\t', '\n', '*', '?', '[']) => (),
        _ => return None,
    }
    (scratch == ws.root().join(SCRATCH_DIR) && scratch.is_dir()).then_some(scratch)
}

/// Refuses a `sqlite3` CLI command that would open a database read-write while its `-wal`
/// holds data SQLite would discard (an invalid header or checksum chain, or an uncommitted
/// tail). Such an open checkpoints, truncates or deletes the WAL, destroying the only copy of
/// those bytes, so the refusal comes before the command runs. `-readonly`, `mode=ro` and
/// `immutable=1` opens and intentional WAL replacement are not rewritten. A
/// mention or listing of the log is not evidence of a backup.
fn sqlite_wal_guard(ws: &Workspace, args: &Value, command: &str) -> Option<(PathBuf, String)> {
    use std::io::Read as _;
    if !command.contains("sqlite3") {
        return None;
    }
    let (cwd, script) = working_directory(ws, args, command).ok()?;
    let segments = super::bash_interceptor::extract_flat_shell_command_segments(&script);
    // Follow a leading `cd "$TMPDIR" &&` across a simple query chain only. Other
    // separators can run after a failed cd; other programs can change directory.
    let mut scratch_chain = segments.first().and_then(|first| {
        let rest = script.trim_start().strip_prefix(&first.text)?;
        Some((wal_scratch_directory(ws, args, &first.text)?, rest))
    });
    for (index, segment) in segments.iter().enumerate() {
        if index > 0 {
            scratch_chain = scratch_chain.and_then(|(dir, rest)| {
                let next = rest.trim_start().strip_prefix("&&")?.trim_start();
                let program = segment.text.split_ascii_whitespace().next()?;
                if !matches!(program, "sqlite3" | "echo") && !program.ends_with("/sqlite3") {
                    return None;
                }
                Some((dir, next.strip_prefix(&segment.text)?))
            });
        }
        let Some(words) = shlex::split(&segment.text) else {
            continue;
        };
        let Some(at) = words.iter().position(|word| !word.contains('=')) else {
            continue;
        };
        if words[at] != "sqlite3" && !words[at].ends_with("/sqlite3") {
            continue;
        }
        let operands = &words[at + 1..];
        let mut args = operands.iter().map(String::as_str);
        while let Some(operand) = args.next() {
            match operand {
                "-readonly" | "--readonly" => break,
                "-cmd" | "-init" | "-separator" | "-newline" | "-nullvalue" | "-vfs" => {
                    args.next();
                    continue;
                }
                option if option.starts_with('-') => continue,
                _ => (),
            }
            // Only URI options on the database operand count, not SQL literals.
            let database = if let Some(uri) = operand.strip_prefix("file:") {
                let (path, query) = uri.split_once('?').unwrap_or((uri, ""));
                if query
                    .split('&')
                    .any(|p| matches!(p, "mode=ro" | "immutable=1"))
                {
                    break;
                }
                path
            } else {
                operand
            };
            if database.is_empty() {
                continue;
            }
            let wal_name = format!("{database}-wal");
            let handled_earlier = segments[..index].last().is_some_and(|previous| {
                let Some(words) = shlex::split(&previous.text) else {
                    return false;
                };
                matches!(words.as_slice(), [op, _, dest] if matches!(op.as_str(), "cp" | "mv")
                    && cwd.join(dest) == cwd.join(&wal_name))
                    && script
                        .strip_prefix(&previous.text)
                        .is_some_and(|rest| rest.trim_start().starts_with("&&"))
            });
            if handled_earlier {
                break;
            }
            // SQLite follows the database symlink before selecting its sidecars.
            let wal_target = scratch_chain
                .as_ref()
                .and_then(|(dir, _)| {
                    let db = ws.resolve_read(dir.join(database).to_str()?).ok()?;
                    Some(PathBuf::from(format!("{}-wal", db.to_str()?)))
                })
                .unwrap_or_else(|| cwd.join(&wal_name));
            let Some(wal_path) = wal_target
                .to_str()
                .and_then(|path| ws.resolve_read(path).ok())
            else {
                break;
            };
            let mut bytes = Vec::new();
            if !wal_path.is_file() {
                break;
            }
            let Ok(file) = crate::tools::edit::edit_transaction::open_read(ws, &wal_path) else {
                return Some((wal_path, "Blocked before running: cannot safely inspect the SQLite WAL. Preserve the originals; use a closed offline export.".into()));
            };
            const LIMIT: u64 = 64 * 1024 * 1024;
            if file.take(LIMIT + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > LIMIT {
                return Some((wal_path, "Blocked before running: SQLite WAL unreadable or over 64 MiB; preserve the originals and use a closed offline export.".into()));
            }
            let Some((report, hint)) = crate::tools::fs::binary::wal_discard_report(&bytes) else {
                break;
            };
            let summary = report.lines().next().unwrap_or_default();
            let summary = summary.split(". ").next().unwrap_or(summary);
            let advice = match hint {
                Some(hint) => format!(
                    "{hint} Query COPY read-only (e.g. `sqlite3 -readonly`, not immutable), export, and verify with `check:true` in the same step."
                ),
                None => format!(
                    "Preserve originals. Use `read {database}` for schema and WAL status or `read {wal_name}:bytes=0+64`. Use `sqlite3 -readonly` only on a consistent disposable copy with matching sidecars. Invalid frames may be ignored; immutable mode skips WAL."
                ),
            };
            let message = format!(
                "Blocked before running: a writable open can destroy `{wal_name}` ({} bytes; {summary}). {advice}",
                bytes.len()
            );
            return Some((wal_path, message));
        }
    }
    None
}
const MAX_COMMAND: usize = 64 * 1024;
// Keep the model-facing preview tail-biased so build/test summaries fit inline without an
// extra artifact-read round, while complete output is still spooled independently below.
const BASH_HEAD: usize = 6 * 1024;
const BASH_TAIL: usize = 10 * 1024;
/// Keep medium source listings intact, leaving room for exit and session notes.
const SOURCE_BODY_BYTES: usize = 24 * 1024;
/// Hosted preview ceiling before model, configured and batch limits apply.
pub const SOURCE_SHELL_PREVIEW_BYTES: usize = SOURCE_BODY_BYTES + 1024;
// Capture::push holds this much contiguous output before dropping any bytes.
const _: () = assert!(SOURCE_BODY_BYTES <= BASH_HEAD + 2 * BASH_TAIL);
/// Complete outputs up to this size are re-read from their artifact so the output filter can
/// apply even when the inline view had to be cut to head and tail.
const FULL_FILTER_MAX: u64 = 4 * 1024 * 1024;
/// Diagnostic lines kept from the omitted middle (a compiler's first error is often there).
const BASH_DIAGNOSTICS: usize = 3 * 1024;
/// Farthest a cut moves to reach a line boundary; a longer line is cut by bytes instead.
const BASH_LINE_SLACK: usize = 512;
/// The original call already contains the script; don't repeat it in a job receipt.
const HANDOFF_COMMAND_BYTES: usize = 256;
#[cfg(not(windows))]
const CLT_DIR: &str = "/Library/Developer/CommandLineTools";

/// Advice when job control is available (possibly starting on the next request).
pub const BG_OFFERED_HINT: &str = " Carry on with other work: its exit is delivered to you automatically, so do not wait, poll or start it again.";
/// The agent replaces this with [`BG_OFFERED_HINT`] after activating job control itself.
pub const BG_LOAD_HINT: &str = " If needed, use `tools` action=load names:[\"bg\"] to load the shared job owner, but its exit is delivered to you automatically; carry on.";

/// Helper languages the session prompt reports, each with the program names that provide it.
const SHELL_INTERPRETERS: &[(&str, &[&str])] = &[
    ("python3", &["python3"]),
    ("node", &["node", "nodejs"]),
    ("perl", &["perl"]),
    ("ruby", &["ruby"]),
    ("C compiler", &["cc", "gcc", "clang"]),
    ("go", &["go"]),
    ("rustc", &["rustc"]),
    ("java", &["java"]),
];

/// Which helper languages the shell's `PATH` provides, for the session prompt. Models otherwise
/// write a whole Python or Node helper before discovering the image has neither; the bash
/// missing-program notice arrives only after that output has been generated and paid for.
pub fn interpreter_guidance(ws: &Workspace) -> String {
    let path = std::env::var_os("PATH");
    #[cfg(not(windows))]
    let path = if !ws.unsandboxed && matches!(ws.policy, None | Some(Policy::Strict { .. })) {
        Some(bash_path_for(ws).into())
    } else {
        path
    };
    interpreter_guidance_for(ws, path.as_deref())
}

fn interpreter_guidance_for(ws: &Workspace, path: Option<&std::ffi::OsStr>) -> String {
    let dirs: Vec<PathBuf> = path
        .map(std::env::split_paths)
        .into_iter()
        .flatten()
        .map(|dir| ws.root().join(dir))
        .collect();
    let found = |program: &str| {
        dirs.iter().any(|dir| {
            crate::platform::fs::executable_candidate(&dir.join(program))
                .is_some_and(|p| !ws.sandbox_hides(&p))
        })
    };
    let (mut available, mut missing) = (Vec::new(), Vec::new());
    for (language, programs) in SHELL_INTERPRETERS {
        match programs.iter().copied().find(|program| found(program)) {
            Some(program) if program == *language => available.push((*language).to_owned()),
            Some(program) => available.push(format!("{language} ({program})")),
            None if *language == "python3" && bundled_path::offered(ws, path) => {
                available.push(format!(
                    "python3 (Dial's bundled CPython {}, standard library only; after every PATH entry)",
                    crate::setup::deps::bundled_python::version().unwrap_or("3")
                ));
            }
            None => missing.push(*language),
        }
    }
    if missing.contains(&"node") {
        for program in ["bun", "deno"] {
            if found(program) {
                available.push(format!("{program} (not Node)"));
            }
        }
    }
    // A bare `python` is not evidence of Python 3 (it may be Python 2 or a different interpreter),
    // so it is advertised as an unverified launcher and never as `python3`.
    let bare_python = !found("python3") && found("python");
    if bare_python {
        available.push(if missing.contains(&"python3") {
            "python (unverified version; no python3 launcher)".to_owned()
        } else {
            "python (unverified version)".to_owned()
        });
    }
    let validation = if missing.contains(&"python3") {
        " No python3 launcher resolves on the shell PATH. For Python-specific behavior, use Python Eval if offered; a different engine is only partial evidence."
    } else {
        " Use the resolved command for helpers; lookup does not test runtime compatibility."
    };
    let available = if available.is_empty() {
        "none".to_owned()
    } else {
        available.join(", ")
    };
    let missing = if missing.is_empty() {
        String::new()
    } else {
        format!("; not found: {}", missing.join(", "))
    };
    format!("- Shell PATH languages: {available}{missing}.{validation}\n")
}

/// Entries under `dir` keyed by relative path, or `None` when it is unreadable or too large to
/// compare. Nested directories are walked a few levels deep so a command that leaves a build
/// product beside a deliverable (`gcc main.c -o out/cmain`) is noticed, not only top-level files.
struct DirectoryEntries {
    /// Levels walked; the later snapshot uses the same depth so the two compare like for like.
    depth: usize,
    /// Size and modification time, for the directory's own files only.
    entries: std::collections::BTreeMap<
        std::path::PathBuf,
        Option<(u64, Option<std::time::SystemTime>)>,
    >,
}

/// Levels below the working directory whose new entries are reported.
const ENTRY_DEPTH: usize = 3;
/// Total entries compared before the delta is abandoned as too large to be useful.
const ENTRY_LIMIT: usize = 4096;

fn directory_entries(dir: &Path) -> Option<DirectoryEntries> {
    // A large tree keeps the top-level comparison rather than losing the note entirely.
    entries_to_depth(dir, ENTRY_DEPTH).or_else(|| entries_to_depth(dir, 1))
}

fn entries_to_depth(dir: &Path, max_depth: usize) -> Option<DirectoryEntries> {
    let mut names = std::collections::BTreeMap::new();
    let mut pending = vec![(std::path::PathBuf::new(), 1_usize)];
    while let Some((relative, depth)) = pending.pop() {
        let read = fs::read_dir(dir.join(&relative));
        // Only the working directory itself must be readable; an unreadable subdirectory is
        // still listed as an entry, just not descended into.
        let entries = match read {
            Ok(entries) => entries,
            Err(_) if depth > 1 => continue,
            Err(_) => return None,
        };
        for entry in entries {
            let entry = entry.ok()?;
            let name = entry.file_name();
            if depth == 1 && name == crate::workspace_copy::SCRATCH_DIR {
                continue;
            }
            let kind = entry.file_type().ok();
            // Only top-level entries are compared for changes in `created_entries_note`;
            // skip per-file `stat` syscalls at deeper levels.
            let size = (depth == 1)
                .then_some(kind)
                .flatten()
                .filter(|kind| kind.is_file())
                .and_then(|_| entry.metadata().ok())
                .map(|meta| (meta.len(), meta.modified().ok()));
            let path = relative.join(&name);
            if depth < max_depth
                && kind.is_some_and(|kind| kind.is_dir())
                && !UNWALKED_DIRS.contains(&name.to_string_lossy().as_ref())
                && !PYTHON_CACHE_DIRS.contains(&name.to_string_lossy().as_ref())
            {
                pending.push((path.clone(), depth + 1));
            }
            names.insert(path, size);
            if names.len() > ENTRY_LIMIT {
                return None;
            }
        }
    }
    Some(DirectoryEntries {
        depth: max_depth,
        entries: names,
    })
}

/// Dependency, VCS and cache trees: their creation is reported, their contents are not walked.
const UNWALKED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    ".cache",
    ".tox",
];
/// Also unwalked, but their creation is routine during verification.
const PYTHON_CACHE_DIRS: &[&str] = &["__pycache__", ".mypy_cache", ".pytest_cache"];

const PREVIEW_FILES: usize = 2;
const PREVIEW_LINES: usize = 3;
const PREVIEW_CHARS: usize = 160;
/// Larger files are not read for a preview.
const PREVIEW_READ: u64 = 64 * 1024;

/// ` (12 bytes)` for a regular file, ` (3 entries)` for a directory, otherwise nothing.
fn entry_size(path: &Path) -> String {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => format!(" ({} bytes)", metadata.len()),
        Ok(metadata) if metadata.is_dir() => {
            fs::read_dir(path).map_or(String::new(), |entries| match entries.take(100).count() {
                100 => " (100 or more entries)".to_owned(),
                1 => " (1 entry)".to_owned(),
                count => format!(" ({count} entries)"),
            })
        }
        _ => String::new(),
    }
}

/// The first lines of a small text file as one quoted line, so file content cannot pass for a
/// notice. Files that are private by name, location, mode or content are never previewed.
fn file_preview(ws: &Workspace, path: &Path) -> Option<String> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > PREVIEW_READ {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 == 0 {
            return None;
        }
    }
    // Judge the path inside the workspace: a parent such as `/private/tmp` is not a secret.
    let resolved = ws.resolve_read(path.to_str()?).ok()?;
    if crate::tools::code::navigation::sensitive_path(&ws.rel(&resolved).replace('\\', "/")) {
        return None;
    }
    let text = fs::read_to_string(&resolved).ok()?;
    if text.contains('\0')
        || matches!(
            crate::storage::redact::redact_text(&text),
            std::borrow::Cow::Owned(_)
        )
    {
        return None;
    }
    let head: String = text
        .split_inclusive('\n')
        .take(PREVIEW_LINES)
        .flat_map(str::chars)
        .take(PREVIEW_CHARS)
        .collect();
    let more = if head.len() < text.len() { " ..." } else { "" };
    Some(format!("{}{more}", Value::from(head)))
}

/// Bounded directory deltas are observations, never proof that removal was unintended.
/// `detail` also names rewritten files and shows the first lines of small text files. Checks go
/// without it: their output is read for failures and compared between runs.
fn created_entries_note(
    ws: &Workspace,
    before: Option<&DirectoryEntries>,
    dir: &Path,
    detail: bool,
) -> Option<String> {
    let (before, after) = (
        &before?.entries,
        entries_to_depth(dir, before?.depth)?.entries,
    );
    // Name a new directory once rather than every file inside it.
    let created: Vec<_> = after
        .keys()
        .filter(|path| !before.contains_key(*path))
        .filter(|path| {
            path.parent()
                .is_none_or(|parent| parent.as_os_str().is_empty() || before.contains_key(parent))
        })
        // Keep cache names in both snapshots for lost-input warnings. Files and
        // links with the same names are not cache directories.
        .filter(|path| {
            !path.file_name().is_some_and(|name| {
                PYTHON_CACHE_DIRS.contains(&name.to_string_lossy().as_ref())
                    && dir
                        .join(path)
                        .symlink_metadata()
                        .is_ok_and(|meta| meta.is_dir())
            })
        })
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect();
    // Removal and shrinkage are reported for the working directory's own entries only: nested
    // deletions are usually deliberate cleanup, and this note warns about lost task inputs.
    let lost: Vec<_> = before
        .iter()
        .filter(|(path, _)| path.components().count() == 1)
        .filter_map(|(name, size)| match after.get(name) {
            None => Some(format!("{} disappeared", name.to_string_lossy())),
            Some(Some((now, _))) if size.is_some_and(|(old, _)| *now < old) => Some(format!(
                "{} shrank from {} to {now} bytes",
                name.to_string_lossy(),
                size.map_or(0, |(old, _)| old)
            )),
            _ => None,
        })
        .collect();
    let changed: Vec<_> = before
        .iter()
        .filter_map(|(path, old)| {
            let (old, now) = ((*old)?, (*after.get(path)?)?);
            (old != now && now.0 >= old.0).then(|| path.to_string_lossy().replace('\\', "/"))
        })
        .collect();
    let described = |names: &[String]| {
        let shown = names
            .iter()
            .take(10)
            .map(|name| format!("{name}{}", entry_size(&dir.join(name))))
            .collect::<Vec<_>>()
            .join(", ");
        match names.len().saturating_sub(10) {
            0 => shown,
            more => format!("{shown} and {more} more"),
        }
    };
    let mut note = String::new();
    if !created.is_empty() {
        note.push_str(&format!("[new: {}]\n", described(&created)));
    }
    if detail && !changed.is_empty() {
        note.push_str(&format!(
            "[changed in the working directory: {}]\n",
            described(&changed)
        ));
    }
    if detail {
        for (name, text) in created
            .iter()
            .chain(&changed)
            .filter_map(|name| Some((name, file_preview(ws, &dir.join(name))?)))
            .take(PREVIEW_FILES)
        {
            note.push_str(&format!("[{name} starts: {text}]\n"));
        }
    }
    if !lost.is_empty() {
        // A copy exists only when input preservation retained one; that path adds its own
        // `input_evidence_changed` notice naming the artifacts. Never imply a copy otherwise,
        // and never prescribe an unoffered tool or alarm over intentional scratch cleanup.
        note.push_str(&format!(
            "[{}. Ignore intentional cleanup. Restore exact input bytes only from artifacts named by input_evidence_changed. Otherwise no Dial copy; don't search for or invent lost data.]\n",
            lost.iter().take(10).cloned().collect::<Vec<_>>().join("; ")
        ));
    }
    (!note.is_empty()).then_some(note)
}

/// Transfers the process leader out of the foreground owner's drop guard.
pub(crate) fn release_process(group: ProcessGroup) -> Child {
    group.release()
}
/// A foreground process and its output stream, transferred intact to the managed background owner.
#[doc(hidden)]
pub struct ForegroundJob {
    schedule: Option<super::schedule::Run>,
    pub(crate) instance: u64,
    pub(crate) workspace: Workspace,
    pub(crate) command: String,
    pub(crate) cwd: std::path::PathBuf,
    pub(crate) child: Child,
    pub(crate) reader: io::PipeReader,
    /// Output already read before adoption, so the adopted job keeps it.
    pub(crate) captured: Vec<u8>,
    pub(crate) captured_total: u64,
    pub(super) index: super::output_index::Index,
    /// Complete-output artifact already being written before adoption.
    pub(crate) spool: Option<crate::storage::artifact::ArtifactSpool>,
    pub(crate) artifact_error: Option<String>,
    /// Named session this command runs in; the claim keeps it busy until an adopted job settles.
    pub(crate) session: Option<SessionClaim>,
    /// The caller asked for the background (`background: true`), rather than a threshold or
    /// steering moving a command it expected to finish in the foreground.
    pub(crate) requested: bool,
}

/// The last lines of output captured before adoption, bounded so the adoption notice stays small.
fn output_tail(bytes: &[u8]) -> String {
    const MAX_BYTES: usize = 2000;
    const MAX_LINES: usize = 20;
    let text = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(MAX_BYTES)..]);
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(MAX_LINES)..].join("\n")
}

/// Start of the private-use range that stands in for quoted ASCII characters.
const QUOTED: u32 = 0xE000;

/// Hides a quoted character from the scan for shell syntax; [`unmask_quoted`] restores it.
fn mask_quoted(ch: char) -> char {
    if ch.is_ascii() {
        char::from_u32(QUOTED + ch as u32).unwrap_or(ch)
    } else {
        ch
    }
}

fn unmask_quoted(ch: char) -> char {
    (ch as u32)
        .checked_sub(QUOTED)
        .and_then(|code| u8::try_from(code).ok())
        .filter(u8::is_ascii)
        .map_or(ch, char::from)
}

/// Advice for a command sent to `bg`: when it sends its stdout to a file, `bg wait until=` only
/// sees what the job itself prints, so a pattern echoed into that file never matches; and a fixed
/// `sleep N` beside forked work delays the job's own exit and output by N seconds. Both make a
/// wait last far longer than the work. A hint only: heredoc bodies are skipped, and quoted text can
/// name a target but is never read as shell syntax.
pub(crate) fn background_output_note(command: &str) -> Option<String> {
    let script = command.split("<<").next().unwrap_or(command);
    let mut unquoted = String::with_capacity(script.len());
    let mut quote = None;
    for ch in script.chars() {
        match (quote, ch) {
            (None, '\'' | '"') => quote = Some(ch),
            (Some(open), _) if ch == open => quote = None,
            (None, _) => unquoted.push(ch),
            (Some(_), _) => unquoted.push(mask_quoted(ch)),
        }
    }
    let bytes = unquoted.as_bytes();
    let mut files = Vec::new();
    let mut at = 0;
    while let Some(offset) = unquoted[at..].find('>') {
        let index = at + offset;
        at = index + 1;
        let before = index.checked_sub(1).map(|i| bytes[i]);
        // `2>`, `>&2`, `&>` stays on the job's output only for stdout; `>>` is handled once.
        if matches!(before, Some(b'2' | b'>' | b'<')) {
            continue;
        }
        let rest = unquoted[at..].trim_start_matches('>');
        if rest.starts_with('&') || rest.starts_with('|') {
            continue;
        }
        let target = rest.split_whitespace().next().unwrap_or("");
        let target: String = target
            .trim_end_matches([';', ')', '&'])
            .chars()
            .map(unmask_quoted)
            .collect();
        if target.is_empty() || target == "/dev/null" || files.contains(&target) {
            continue;
        }
        files.push(target);
    }
    let mut notes = Vec::new();
    if !files.is_empty() {
        let shown: Vec<String> = files.iter().take(3).map(|f| format!("`{f}`")).collect();
        notes.push(format!(
            "It writes output to {}; `jobs` action=wait with until only matches the job's own output, not that file. Wait without until or read the file.",
            shown.join(", ")
        ));
    }
    let forks = unquoted.replace("&&", "").contains('&');
    if forks {
        let words: Vec<&str> = unquoted
            .split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')'))
            .filter(|w| !w.is_empty())
            .collect();
        if let Some(seconds) = words
            .windows(2)
            .filter(|pair| pair[0] == "sleep")
            .filter_map(|pair| pair[1].trim_end_matches('s').parse::<u64>().ok())
            .find(|seconds| *seconds >= 10)
        {
            notes.push(format!(
                "Its fixed `sleep {seconds}` delays the job's own exit and output by {seconds}s even if the forked work ends sooner; `jobs` action=wait already blocks without polling."
            ));
        }
    }
    (!notes.is_empty()).then(|| notes.join(" "))
}
/// The moment a foreground command is handed to the background owner, or `None` when a zero
/// threshold disables automatic backgrounding. A longer `timeout` does not hold the caller past
/// it: the command moves to `bg` and runs on. Steering and an explicit background request still
/// adopt at once.
fn adoption_deadline(auto_background: Duration) -> Option<Duration> {
    (!auto_background.is_zero()).then_some(auto_background)
}

/// Whether the timeout kills the command on this pass. A timeout at or after the adoption deadline
/// never kills, because the command is handed to `bg` at the deadline first. Only a timeout shorter
/// than the threshold kills, or any timeout when backgrounding is disabled.
fn timeout_kills(timeout: Duration, elapsed: Duration, adopt_after: Option<Duration>) -> bool {
    !timeout.is_zero() && elapsed >= timeout && adopt_after.is_none_or(|adopt| adopt > timeout)
}

/// Whether this pass should adopt: an explicit background request, steering, or the deadline.
fn adoption_due(
    asynchronous: bool,
    steering: bool,
    elapsed: Duration,
    deadline: Option<Duration>,
) -> bool {
    asynchronous || steering || deadline.is_some_and(|deadline| elapsed >= deadline)
}

/// Silence before a foreground command is checked for a reader stuck on a daemon's pipe, and the
/// interval between checks; each check reads the process table. The silence is long enough that a
/// reader deliberately watching a detached server's output (`setsid server | grep -m1 Ready`)
/// usually sees it first; a daemon's start-up command prints within seconds or not at all.
const PIPE_STALL_IDLE: Duration = Duration::from_secs(20);
const PIPE_STALL_EVERY: Duration = Duration::from_secs(5);

/// Stops a reader that only a detached process keeps waiting. Unix only; other platforms never
/// report one.
fn stop_reader(pid: u32) -> bool {
    #[cfg(unix)]
    {
        crate::platform::process::signal_pid(pid, 15).is_ok()
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

fn pipe_stall_note(stall: &crate::platform::pipe_stall::PipeStall, elapsed: Duration) -> String {
    let writers = stall
        .writers
        .iter()
        .map(|(pid, name)| format!("`{name}` (pid {pid})"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "[after {}s Dial stopped `{}` (pid {}): it was waiting for the end of a pipe that only {writers} keeps open, a process that left this command's process group and so outlives it. That process keeps running; the rest of the command went on. Output the stopped reader would have printed is lost: send a daemon's start-up output to a file, not through a pipe.]\n",
        elapsed.as_secs(),
        stall.reader_name,
        stall.reader,
    )
}

/// Takes over a foreground command that should keep running in the background.
pub trait Adopter: Sync {
    fn unattended(&self) -> bool {
        false
    }

    /// For a fixed delay that cannot finish in the foreground, yield to an already
    /// handed-off command's next event instead. Never consumes the job's receipt.
    fn wait_for_handoff(&self, _cancel: &AtomicBool) -> Option<ToolOutput> {
        None
    }

    /// Whether a hand-off would currently be accepted. The command is handed over only when this
    /// holds, because a refused hand-off drops the job and so stops the command.
    fn available(&self) -> bool {
        true
    }
    fn adopt(&self, job: ForegroundJob) -> Result<String, String>;
    /// Takes a command that is still waiting for a build slot. `None` when this owner cannot
    /// queue one; the command then starts here without a slot.
    fn queue(
        &self,
        _job: crate::tools::exec::background::QueuedShell,
    ) -> Option<Result<String, String>> {
        None
    }
}

impl<F: Fn(ForegroundJob) -> Result<String, String> + Sync> Adopter for F {
    fn adopt(&self, job: ForegroundJob) -> Result<String, String> {
        self(job)
    }
}

/// Hard cancellation outranks adoption on the same pass: a cancelled command is never transferred.
fn may_adopt(cancelled: bool, due: bool) -> bool {
    !cancelled && due
}

/// The parts of a [`ForegroundJob`] that an adopter takes over; the job itself is not dropped.
pub(crate) struct ForegroundParts {
    pub(super) schedule: Option<super::schedule::Run>,
    pub(crate) instance: u64,
    pub(crate) workspace: Workspace,
    pub(crate) command: String,
    pub(crate) cwd: std::path::PathBuf,
    pub(crate) child: Child,
    pub(crate) reader: io::PipeReader,
    pub(crate) captured: Vec<u8>,
    pub(crate) captured_total: u64,
    pub(super) index: super::output_index::Index,
    pub(crate) spool: Option<crate::storage::artifact::ArtifactSpool>,
    pub(crate) artifact_error: Option<String>,
    pub(crate) session: Option<SessionClaim>,
    pub(crate) requested: bool,
}

impl ForegroundJob {
    pub(crate) fn into_parts(self) -> ForegroundParts {
        let job = std::mem::ManuallyDrop::new(self);
        // SAFETY: ManuallyDrop suppresses ForegroundJob::drop and all field drops, and
        // job is an initialized, aligned ForegroundJob that will never be dropped or
        // accessed again. Each non-Copy field below is read once into its sole new owner;
        // no fallible calls intervene, and the child's kill/reap obligation transfers with it.
        unsafe {
            ForegroundParts {
                schedule: std::ptr::read(&job.schedule),
                instance: job.instance,
                workspace: std::ptr::read(&job.workspace),
                command: std::ptr::read(&job.command),
                cwd: std::ptr::read(&job.cwd),
                child: std::ptr::read(&job.child),
                reader: std::ptr::read(&job.reader),
                captured: std::ptr::read(&job.captured),
                captured_total: job.captured_total,
                index: std::ptr::read(&job.index),
                spool: std::ptr::read(&job.spool),
                artifact_error: std::ptr::read(&job.artifact_error),
                session: std::ptr::read(&job.session),
                requested: job.requested,
            }
        }
    }
}

impl Drop for ForegroundJob {
    fn drop(&mut self) {
        let _ = crate::platform::process::kill_group(self.child.id());
        let _ = self.child.wait();
    }
}

// Compatibility path for existing process-owning adapters.
pub use crate::runtime::process::ProcessGroup;

/// Keeps the first and last bytes of a stream, counting what was dropped, plus the diagnostic lines
/// (errors, panics, failed tests) found in the dropped middle.
struct Capture {
    head: Vec<u8>,
    tail: Vec<u8>,
    total: usize,
    newlines: usize,
    index: super::output_index::Index,
    diagnostics: crate::tools::code::diagnostics::Collector,
}

impl Capture {
    fn new() -> Self {
        Capture {
            head: Vec::new(),
            tail: Vec::new(),
            total: 0,
            newlines: 0,
            index: Default::default(),
            diagnostics: crate::tools::code::diagnostics::Collector::new(BASH_DIAGNOSTICS),
        }
    }

    /// The head and tail bytes kept so far, in order; the dropped middle is not retained.
    fn retained(&self) -> Vec<u8> {
        let mut bytes = self.head.clone();
        bytes.extend_from_slice(&self.tail);
        bytes
    }

    fn push(&mut self, mut chunk: &[u8]) {
        self.index.feed(chunk);
        self.total += chunk.len();
        self.newlines += chunk.iter().filter(|byte| **byte == b'\n').count();
        if self.head.len() < BASH_HEAD {
            let take = (BASH_HEAD - self.head.len()).min(chunk.len());
            self.head.extend_from_slice(&chunk[..take]);
            chunk = &chunk[take..];
        }
        self.tail.extend_from_slice(chunk);
        if self.tail.len() > 2 * BASH_TAIL {
            self.drop_front(self.tail.len() - BASH_TAIL);
        }
    }

    fn drop_front(&mut self, excess: usize) {
        self.diagnostics.feed(&self.tail[..excess]);
        self.tail.drain(..excess);
    }

    fn finish(mut self) -> String {
        if self.tail.len() > BASH_TAIL {
            self.drop_front(self.tail.len() - BASH_TAIL);
        }
        let mut dropped = self.total - self.head.len() - self.tail.len();
        if dropped == 0 {
            // Head and tail are contiguous: decode them together so a character that straddles
            // the head cut is not split into replacement characters.
            let mut all = std::mem::take(&mut self.head);
            all.extend_from_slice(&self.tail);
            return String::from_utf8_lossy(&all).into_owned();
        }
        // Move both cuts to nearby line boundaries, so the view shows whole lines and the
        // omission can be named as a line range of the complete output.
        let slack = self.tail.len().min(BASH_LINE_SLACK);
        let tail_at_line = match self.tail[..slack].iter().position(|byte| *byte == b'\n') {
            Some(newline) => {
                self.drop_front(newline + 1);
                dropped += newline + 1;
                true
            }
            None => false,
        };
        self.diagnostics.finish();
        let floor = self.head.len().saturating_sub(BASH_LINE_SLACK);
        if let Some(newline) = self.head[floor..].iter().rposition(|byte| *byte == b'\n') {
            let keep = floor + newline + 1;
            // The collector never saw the head, so a diagnostic line that starts there stays.
            let fragment = String::from_utf8_lossy(&self.head[keep..]);
            if !crate::tools::code::diagnostics::is_diagnostic(&fragment) {
                dropped += self.head.len() - keep;
                self.head.truncate(keep);
            }
        }
        let count = |bytes: &[u8]| bytes.iter().filter(|byte| **byte == b'\n').count();
        let first_line = count(&self.head) + 1;
        // A tail that starts inside a line leaves that line partly omitted.
        let last_line = self.newlines - count(&self.tail) + usize::from(!tail_at_line);
        let range = if last_line > first_line {
            format!(" (lines {first_line}-{last_line})")
        } else {
            format!(" (line {first_line})")
        };
        // Around an omission, trim each side back to whole characters and count the rest as omitted.
        let head_end = complete_utf8_prefix(&self.head);
        let tail_start = self
            .tail
            .iter()
            .take(3)
            .take_while(|byte| (**byte & 0xC0) == 0x80)
            .count();
        dropped += (self.head.len() - head_end) + tail_start;
        self.head.truncate(head_end);
        self.tail.drain(..tail_start);
        let mut text = String::from_utf8_lossy(&self.head).into_owned();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        let (kept, lines, overflow) = self.diagnostics.kept();
        if dropped > 0 && lines > 0 {
            let more = if overflow > 0 {
                format!(" ({overflow} more not shown)")
            } else {
                String::new()
            };
            text.push_str(&format!("[... {dropped} bytes of output omitted{range}; {lines} diagnostic line(s) from that part follow{more} ...]\n{kept}[... end of omitted-part diagnostics ...]\n"));
        } else if dropped > 0 {
            text.push_str(&format!(
                "[... {dropped} bytes of output omitted{range} ...]\n"
            ));
        }
        text.push_str(&String::from_utf8_lossy(&self.tail));
        text
    }
}

/// Length of `bytes` without an incomplete UTF-8 sequence at its end.
pub(in crate::tools::exec) fn complete_utf8_prefix(bytes: &[u8]) -> usize {
    match std::str::from_utf8(bytes) {
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        _ => bytes.len(),
    }
}

/// Whether a shell command prints a diff or file contents, possibly trimmed by a pager-like filter.
/// Saving a file (`cat > f`) or feeding one to another program does not print it.
pub fn prints_source(command: &str) -> bool {
    command
        .split(['\n', ';'])
        .flat_map(|line| line.split("&&"))
        .any(|statement| {
            let mut stages = statement.split('|').map(str::trim);
            let words: Vec<&str> = stages
                .next()
                .unwrap_or_default()
                .split_whitespace()
                .collect();
            let shows = match words.as_slice() {
                ["cat" | "head" | "nl" | "diff", _, ..] | ["sed", "-n", _, ..] => true,
                ["git", rest @ ..] => {
                    let mut rest = rest.iter();
                    loop {
                        match rest.next() {
                            Some(&("-C" | "-c")) => {
                                rest.next();
                            }
                            Some(word) if word.starts_with('-') => {}
                            word => break matches!(word, Some(&("diff" | "show"))),
                        }
                    }
                }
                _ => false,
            };
            shows
                && !words.iter().any(|word| {
                    word.starts_with('>') || word.starts_with("1>") || word.starts_with("<<")
                })
                && stages.all(|stage| {
                    matches!(
                        stage.split_whitespace().next(),
                        Some("cat" | "head" | "tail" | "nl" | "sed")
                    )
                })
        })
}

/// The contract of one foreground command.
#[derive(Clone, Copy)]
struct Foreground<'a> {
    ws: &'a Workspace,
    command: &'a str,
    cwd: &'a Path,
    expected_codes: &'a [i32],
    focus: Option<&'a output_focus::Focus>,
}

#[derive(Clone, Copy)]
enum Interruption {
    Cancelled,
    Timeout,
    Idle(Duration),
}

/// Output and interruption facts travel together through streaming, cleanup and publication.
/// An interrupted command can have neither EOF nor a read error.
struct ForegroundRun {
    capture: Capture,
    spool: Option<crate::storage::artifact::ArtifactSpool>,
    capture_error: Option<String>,
    artifact_error: Option<String>,
    eof: bool,
    interruption: Option<Interruption>,
}

impl ForegroundRun {
    fn open(ws: &Workspace) -> Result<Self, String> {
        let (spool, artifact_error) = command_spool(
            ws.artifacts().map(|store| store.spool()).transpose(),
            "creating command output artifact",
        )?;
        Ok(Self {
            capture: Capture::new(),
            spool,
            artifact_error,
            capture_error: None,
            eof: false,
            interruption: None,
        })
    }

    /// Bounded work per pass so a noisy child cannot starve the deadline check.
    fn drain(
        &mut self,
        reader: &mut (impl Read + crate::platform::io::Pipe),
        on_output: &(dyn Fn(&[u8]) + Sync),
    ) {
        if self.eof || self.capture_error.is_some() {
            return;
        }
        let mut buffer = [0u8; 16 * 1024];
        for _ in 0..16 {
            match crate::platform::io::read_nonblocking(reader, &mut buffer) {
                Ok(0) => {
                    self.eof = true;
                    break;
                }
                Ok(count) => {
                    let bytes = &buffer[..count];
                    if let Some(writer) = &mut self.spool
                        && let Err(error) = writer.write_all(bytes)
                    {
                        self.artifact_error = Some(format!("capturing complete output: {error}"));
                        self.spool = None;
                    }
                    self.capture.push(bytes);
                    on_output(bytes);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    self.capture_error = Some(format!("reading command output: {error}"));
                    break;
                }
            }
        }
    }

    /// A descendant may hold the pipe after exit. Bound the wait, but always probe
    /// once more after waking: ready output or EOF can outlive the grace period.
    fn drain_after_exit(
        &mut self,
        reader: &mut (impl Read + crate::platform::io::Pipe),
        waiter: &crate::platform::wake::Waiter,
        on_output: &(dyn Fn(&[u8]) + Sync),
        grace_limit: Duration,
    ) -> Result<(), String> {
        let grace = Instant::now();
        loop {
            self.drain(reader, on_output);
            if self.eof || self.capture_error.is_some() {
                return Ok(());
            }
            if grace.elapsed() >= grace_limit {
                self.capture_error = Some(format!(
                    "pipe did not reach EOF within the {}ms cleanup grace; output may be incomplete",
                    grace_limit.as_millis(),
                ));
                return Ok(());
            }
            waiter
                .wait(
                    Some(&*reader),
                    None::<&Child>,
                    Some(grace_limit.saturating_sub(grace.elapsed())),
                )
                .map_err(|e| format!("waiting for command output: {e}"))?;
        }
    }
}

/// The captured stream as result text: `(no output)` when empty, always newline-terminated.
fn captured_text(capture: Capture) -> String {
    let mut text = capture.finish();
    if text.is_empty() {
        text.push_str("(no output)");
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

fn failure_source_pointer(cwd: &Path, text: &str) -> Option<Value> {
    crate::tools::code::diagnostics::failure_source_pointer(
        cwd,
        &super::minimizer::clean_terminal(text),
    )
}

/// Recover only the missing innermost frame from the submitted script, never from disk.
fn python_stdin_hint(command: &str, output: &str) -> Option<String> {
    use crate::tools::code::diagnostics::{first_error_location, shorten};

    let (_, traceback) = output.rsplit_once("Traceback (most recent call last):")?;
    let body = saved_script::python_body(command)?;
    let ("<stdin>", number, _) = first_error_location(traceback)? else {
        return None;
    };
    let source = body.lines().nth(number - 1)?.trim();
    if source.is_empty()
        || source.contains(char::is_control)
        || traceback.lines().any(|line| line.trim() == source)
    {
        return None;
    }
    Some(format!("[<stdin>:{number}] {}\n", shorten(source)))
}

/// Recognize a scratch path in an actual diagnostic, not just `/tmp` and an errno.
/// A two-operand transfer error does not prove which operand failed. Advice only.
pub fn scratch_write_hint(workspace: &Path, output: &str) -> Option<&'static str> {
    scratch_obstacle(workspace, output).map(|_| "[scratch: for temporary output, use \"$TMPDIR\" (Python: os.environ['TMPDIR']) instead of hard-coding /tmp. Check both source and destination parent before retrying a transfer.]")
}

/// Keep operation, source (when present), destination parent and OS error.
/// A changed basename alone does not establish a different scratch root.
pub fn scratch_obstacle(workspace: &Path, output: &str) -> Option<String> {
    if !cfg!(unix) || !output.contains("/tmp") {
        return None; // Windows launches set TEMP/TMP, not Dial's Unix TMPDIR.
    }
    static WRITE_DIAGNOSTIC: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"^(?:(?:\S*/)?(?:mkdir: (?:cannot create directory )?",
            r"|mktemp: (?:(?:cannot|failed to) create (?:file |directory )?(?:via template )?)?",
            r"|touch: (?:cannot touch )?|tee: ",
            r"|(?:cp|mv|install): cannot create (?:regular file |directory )?",
            r"|(?:cp|mv): .+ -> )",
            r#"['"‘]?(?P<path>/(?:private/)?tmp(?:/[^:'"’\r\n]*)?)['"’]?: "#,
            r"(?:Read-only file system|Permission denied|Operation not permitted|No such file or directory)(?: \(os error [0-9]+\))?",
            r"|(?:FileNotFoundError|PermissionError|OSError): \[Errno (?:1|2|13|30)\] ",
            r"(?:No such file or directory|Read-only file system|Permission denied|Operation not permitted): ",
            r#"['"](?P<python>/(?:private/)?tmp(?:/[^'"\r\n]*)?)['"])$"#,
        ))
        .expect("valid scratch write diagnostic pattern")
    });
    // On macOS the same path may be reported with or without its /private prefix. Don't
    // redirect a write already inside the workspace, which may itself be located under /tmp.
    fn tmp_relative(path: &Path) -> Option<&Path> {
        path.strip_prefix("/tmp")
            .or_else(|_| path.strip_prefix("/private/tmp"))
            .ok()
    }
    let workspace = tmp_relative(workspace);
    output
        .lines()
        .filter(|line| line.len() <= 4096)
        .filter_map(|line| WRITE_DIAGNOSTIC.captures(line.trim()))
        .find_map(|diagnostic| {
            let target = diagnostic
                .name("path")
                .or_else(|| diagnostic.name("python"))?;
            let path = tmp_relative(Path::new(target.as_str()))?;
            if path
                .components()
                .any(|part| part == std::path::Component::ParentDir)
                || workspace.is_some_and(|root| path.starts_with(root))
            {
                return None;
            }
            let line = diagnostic.get(0)?.as_str();
            Some(format!(
                "{}\0{}\0{}",
                &line[..target.start()],
                path.parent().unwrap_or(path).display(),
                &line[target.end()..]
            ))
        })
}

fn output_integrity(
    original: u64,
    inline: u64,
    elided: Option<u64>,
    artifact: Option<String>,
    complete: bool,
    minimized: bool,
) -> OutputIntegrity {
    let retained = if artifact.is_some() {
        original.saturating_sub(elided.unwrap_or(0))
    } else {
        inline
    };
    OutputIntegrity {
        capture: if complete {
            Completeness::Complete
        } else {
            Completeness::Partial
        },
        retention: if retained == original {
            Completeness::Complete
        } else {
            Completeness::Partial
        },
        presentation: if original <= inline && !minimized {
            Completeness::Complete
        } else {
            Completeness::Partial
        },
        original_bytes: Some(original),
        retained_bytes: Some(retained),
        omitted_bytes: Some(original.saturating_sub(retained)),
        presented_bytes: (!minimized).then_some(inline),
        artifact,
    }
}

/// Drop only the generated trailer, never a lookalike printed by the command.
/// The raw artifact stays available through the structured integrity record.
fn omit_inline_link(text: &mut String, notes_start: usize, integrity: &OutputIntegrity) {
    if integrity.capture == Completeness::Complete
        && integrity.retention == Completeness::Complete
        && integrity.presentation == Completeness::Complete
        && let Some(uri) = &integrity.artifact
        && let Some(notes) = text.get(notes_start..)
        && notes == format!("[complete output: {uri}]\n")
        && !text.contains('\u{fffd}')
    {
        text.truncate(notes_start);
    }
}

// Only a full volume allows running without the requested spool. Reuse the bounded
// inline capture and normal delivery-error path; never redirect private output elsewhere.
pub(super) fn command_spool(
    opened: Result<Option<crate::storage::artifact::ArtifactSpool>>,
    context: &str,
) -> Result<
    (
        Option<crate::storage::artifact::ArtifactSpool>,
        Option<String>,
    ),
    String,
> {
    match opened {
        Ok(spool) => Ok((spool, None)),
        Err(error)
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::StorageFull) =>
        {
            Ok((
                None,
                Some(format!(
                    "{context}: {error}; only bounded in-memory output available, no artifact"
                )),
            ))
        }
        Err(error) => Err(format!("{context}: {error}")),
    }
}

/// Finishes the artifact spool and appends the `[complete|partial output: uri]` block plus any
/// capture/artifact error lines. A failed spool finish becomes the artifact error.
/// A stop before EOF leaves capture incomplete even without a read error.
fn append_output_notes(
    text: &mut String,
    spool: Option<crate::storage::artifact::ArtifactSpool>,
    complete_capture: bool,
    capture_error: &Option<String>,
    artifact_error: &mut Option<String>,
) -> Option<String> {
    let mut artifact = None;
    if let Some(spool) = spool {
        let elided = spool.elided_bytes();
        match spool.finish() {
            Ok(uri) => {
                let completeness = if !complete_capture || elided > 0 {
                    "partial"
                } else {
                    "complete"
                };
                text.push_str(&format!("[{completeness} output: {uri}]\n"));
                artifact = Some(uri);
            }
            Err(error) => {
                *artifact_error = Some(format!("saving complete command output artifact: {error}"));
            }
        }
    }
    if let Some(error) = capture_error {
        text.push_str(&format!("[output capture error: {error}]\n"));
    }
    if let Some(error) = artifact_error {
        text.push_str(&format!(
            "[output artifact error: {error}; inline output retained]\n"
        ));
    }
    artifact
}

/// Publish launch and termination facts together after the backend has stopped the command.
/// A reaped timeout is a known failure; cancellation or incomplete cleanup stays uncertain.
fn finish_foreground(
    mut output: ToolOutput,
    mut process: ProcessOutcome,
    integrity: OutputIntegrity,
    uncertain: bool,
) -> ToolOutput {
    process.output_complete &= integrity.retention == Completeness::Complete;
    if process.cancelled {
        output = super::execution::stopped(output, "shell", ToolStatus::Aborted);
    } else if process.timed_out {
        output = super::execution::stopped(output, "shell", ToolStatus::Timeout);
    }
    if process.cancelled || uncertain {
        output = output.with_effects(Effects::Unknown);
    }
    output
        .with_process(process)
        .with_output_integrity(integrity)
        .with_shell_launch(ShellLaunch {
            stdin: ShellStdin::Eof,
            terminal_allocated: false,
            job: None,
        })
}

/// What a backend knows once its command stops. Backends word their own cleanup, so the
/// shared result code never needs to ask which one ran.
#[derive(Default)]
struct BackendExit<'a> {
    /// `None` when the backend has no authoritative code, such as an interrupted script.
    exit_code: Option<i32>,
    signal: Option<i32>,
    /// How the command was stopped; empty when it ended by itself.
    stop_note: String,
    /// Observations placed directly after the exit status.
    exit_note: String,
    /// Observation placed after everything else.
    closing_note: Option<String>,
    diagnostics: Option<LaunchDiagnostics>,
    /// The backend could not establish that everything it started has stopped.
    uncertain: bool,
    /// Filter clipped output from the saved artifact and lead a failure with a digest.
    digest_clipped: bool,
    session: Option<session::ForegroundSession<'a>>,
}

fn child_stop_note(stop: Option<Interruption>, timeout_secs: u64) -> String {
    match stop {
        None => String::new(),
        Some(Interruption::Cancelled) => "[cancelled; process group killed]\n".into(),
        Some(Interruption::Idle(idle)) => format!(
            "[no output for {}s; process group killed by idle_timeout]\n[idle_timeout stops a command that was silent for the full limit; for long quiet work use jobs.start if offered, or raise idle_timeout]\n",
            idle.as_secs()
        ),
        Some(Interruption::Timeout) => format!(
            "[timed out after {timeout_secs}s; process group killed]\n[foreground commands do not survive this timeout; reuse an existing service or use jobs.start if offered, then wait for readiness before browsing]\n"
        ),
    }
}

impl ForegroundRun {
    fn finish(self, call: Foreground<'_>, exit: BackendExit<'_>) -> ToolOutput {
        let Foreground {
            ws,
            command,
            cwd,
            focus,
            ..
        } = call;
        let Self {
            capture,
            spool,
            capture_error,
            mut artifact_error,
            eof,
            interruption,
        } = self;
        let mut capture = capture;
        // Only spend extra context if it saves a second read of a complete listing.
        // Otherwise preserve the usual head/tail split and middle diagnostics.
        if (BASH_HEAD + BASH_TAIL + 1..=SOURCE_BODY_BYTES).contains(&capture.total)
            && eof
            && capture_error.is_none()
            && interruption.is_none()
            // A missing optional file can end a useful listing with status 1.
            // Retain the bytes, not a pass: the process verdict is unchanged.
            && matches!(exit.exit_code, Some(0 | 1))
            && call.expected_codes.contains(&0)
            && !exit.uncertain
            && focus.is_none()
            && prints_source(command)
        {
            capture.head.append(&mut capture.tail);
        }
        let original = capture.total as u64;
        let inline_retained = (capture.head.len() + capture.tail.len().min(BASH_TAIL)) as u64;
        let elided = spool.as_ref().map(|spool| spool.elided_bytes());
        let index = std::mem::take(&mut capture.index).finish(eof);
        let mut text = captured_text(capture);
        let body_len = text.len();
        let interrupted = interruption.is_some();
        let cancelled = matches!(interruption, Some(Interruption::Cancelled));
        let BackendExit {
            exit_code,
            signal,
            stop_note,
            exit_note,
            closing_note,
            diagnostics,
            uncertain,
            digest_clipped,
            mut session,
        } = exit;
        text.push_str(&stop_note);
        let mut nothing_found = false;
        if !interrupted {
            if let Some(code) = exit_code {
                nothing_found = append_exit_note(&mut text, command, code, call.expected_codes);
            } else if let Some(signal) = signal {
                text.push_str(&format!("[terminated by signal {signal}]\n"));
            }
        }
        text.push_str(&exit_note);
        let success =
            !interrupted && exit_code.is_some_and(|code| call.expected_codes.contains(&code));
        let notes_start = text.len();
        let complete_capture = eof && capture_error.is_none();
        let artifact = append_output_notes(
            &mut text,
            spool,
            complete_capture,
            &capture_error,
            &mut artifact_error,
        );
        let successful_zero = success && exit_code == Some(0) && !uncertain;
        let has_failure_source = !interrupted && !success && exit_code.is_some();
        // All backends use the full raw output for focus and hidden failure locations.
        let full = if complete_capture
            && elided == Some(0)
            && (((digest_clipped || has_failure_source) && original != inline_retained)
                || (focus.is_some() && successful_zero))
        {
            read_full_output(ws, artifact.as_deref())
        } else {
            None
        };
        let raw_body = full.as_deref().unwrap_or(&text[..body_len]);
        let failure_source = if has_failure_source {
            failure_source_pointer(cwd, raw_body)
        } else {
            None
        };
        if has_failure_source && exit_code != Some(0) && !uncertain && complete_capture {
            let source = python_stdin_hint(command, raw_body);
            if let Some(hint) = scratch_write_hint(ws.root(), raw_body) {
                text.push_str(hint);
                text.push('\n');
            }
            if let Some(source) = source {
                text.push_str(&source);
            }
        }
        let state_error = if let Some(session) = &mut session
            && let Err(error) =
                session.publish(ws, !interrupted && capture_error.is_none(), &mut text)
        {
            text.push_str(&format!("[shell state invalidated: {error}]\n"));
            true
        } else {
            false
        };
        let successful_zero = successful_zero && !state_error;
        let minimized = if let Some(focus) = focus {
            let source = if !successful_zero {
                Err("the command did not settle successfully with exit 0")
            } else {
                full.as_deref()
                    .ok_or("no complete readable raw artifact within 4 MiB")
            };
            focus.apply(command, body_len, &mut text, source)
        } else {
            let raw = full.as_deref().filter(|_| digest_clipped);
            minimize_body(
                ws,
                command,
                body_len,
                &mut text,
                complete_capture && (original == inline_retained || raw.is_some()),
                raw,
            ) || (successful_zero
                && raw.is_some_and(|full| preview_sections(full, body_len, &mut text)))
        };
        if digest_clipped
            && !success
            && !interrupted
            && let Some(digest) =
                super::minimizer::failure_digest(command, full.as_deref().unwrap_or(&text), &text)
        {
            text.insert_str(
                0,
                &format!("[failure digest: failing tests and first errors; the output follows]\n{digest}[end of digest]\n"),
            );
        }
        let integrity = output_integrity(
            original,
            inline_retained,
            elided,
            artifact,
            complete_capture,
            minimized,
        );
        if successful_zero {
            omit_inline_link(&mut text, notes_start, &integrity);
        }
        if let Some(note) = closing_note {
            text.push_str(&note);
        }
        let mut output = ToolOutput {
            execution: Default::default(),
            data: diagnostics.map(|diagnostics| diagnostics.data()),
            text,
            is_error: !success
                || capture_error.is_some()
                || artifact_error.is_some()
                || uncertain
                || state_error,
        };
        crate::tools::code::diagnostics::attach_failure_source(&mut output, failure_source);
        if has_failure_source && !uncertain && complete_capture {
            index.guide(ws, command, &mut output);
        }
        index.attach(
            &mut output,
            digest_clipped
                && has_failure_source
                && elided == Some(0)
                && integrity.artifact.is_some(),
        );
        // Only marked when the exit status is the sole reason for the error.
        if nothing_found
            && !interrupted
            && !uncertain
            && !state_error
            && capture_error.is_none()
            && artifact_error.is_none()
        {
            output.data.get_or_insert_with(|| serde_json::json!({}))["nothing_found"] = true.into();
        }
        let process = ProcessOutcome {
            started: true,
            exit_code,
            signal,
            timed_out: interrupted && !cancelled,
            cancelled,
            output_complete: complete_capture && artifact_error.is_none(),
        };
        finish_foreground(output, process, integrity, uncertain)
    }
}

fn read_full_output(ws: &Workspace, artifact: Option<&str>) -> Option<String> {
    ws.artifacts()?
        .read_text(artifact?, FULL_FILTER_MAX)
        .ok()
        .flatten()
}

/// A single head/tail cut can hide whole files in a `=== name` listing. Share the
/// same budget across sections only when the raw artifact is fully recoverable.
fn preview_sections(full: &str, body_len: usize, text: &mut String) -> bool {
    const BUDGET: usize = BASH_HEAD + BASH_TAIL - 512; // Leave room for the artifact link and exit.
    const MAX_SECTIONS: usize = 32; // At least a few hundred bytes per file.
    if !full.starts_with("=== ") || full.len() <= BUDGET {
        return false;
    }
    let mut starts = vec![0];
    for (at, _) in full.match_indices("\n=== ") {
        if starts.len() == MAX_SECTIONS {
            return false;
        }
        starts.push(at + 1);
    }
    if starts.len() < 3
        || full
            .lines()
            .any(crate::tools::code::diagnostics::is_diagnostic)
    {
        return false;
    }
    let share = BUDGET / starts.len();
    starts.push(full.len());
    let mut preview = String::with_capacity(BUDGET);
    let mut first_line = 1;
    for pair in starts.windows(2) {
        let section = &full[pair[0]..pair[1]];
        let start = first_line;
        first_line += section.lines().count();
        if section.len() <= share {
            preview.push_str(section);
            continue;
        }
        // Keep complete lines, reserving space for an exact per-section omission notice.
        let half = (share - 80) / 2;
        let Some(head) = section[..section.floor_char_boundary(half)].rfind('\n') else {
            return false;
        };
        let tail = section.ceil_char_boundary(section.len() - half);
        let Some(offset) = section[tail..].find('\n') else {
            return false;
        };
        let end = tail + offset + 1;
        let gap = &section[head + 1..end];
        let first = start + section[..=head].lines().count();
        let last = first + gap.lines().count() - 1;
        preview.push_str(&section[..=head]);
        preview.push_str(&format!(
            "[... {} bytes of output omitted (lines {first}-{last}) ...]\n",
            gap.len()
        ));
        preview.push_str(&section[end..]);
    }
    if !preview.ends_with('\n') {
        preview.push('\n');
    }
    text.replace_range(..body_len, &preview);
    true
}

/// Replaces the first `body_len` bytes of `text` (the captured output) with their minimized form
/// when `shell.minimize_output` is on and the complete output is saved as an artifact, which the
/// `[complete output: ...]` line that follows the note names. Without that line the raw output
/// would be unrecoverable, so the text is left alone.
fn minimize_body(
    ws: &Workspace,
    command: &str,
    body_len: usize,
    text: &mut String,
    capture_complete: bool,
    full: Option<&str>,
) -> bool {
    if !capture_complete
        || !ws.minimizing_output()
        || !text[body_len..].contains("[complete output: artifact://")
        || text.contains("[output capture error:")
        || text.contains("[output artifact error:")
    {
        return false;
    }
    let Some(minimized) = super::minimizer::minimize(command, full.unwrap_or(&text[..body_len]))
    else {
        return false;
    };
    // A filtered complete output that still exceeds the inline view keeps the head/tail view and
    // its middle diagnostics instead.
    if full.is_some() && minimized.text.len() > BASH_HEAD + BASH_TAIL {
        return false;
    }
    let mut body = minimized.text;
    if !body.ends_with('\n') {
        body.push('\n');
    }
    body.push_str(&format!(
        "[output filtered ({}): {} -> {} bytes; the complete output is at the artifact below]\n",
        minimized.filter, minimized.before, minimized.after
    ));
    text.replace_range(..body_len, &body);
    true
}

/// Deletes the one-shot script an embedded-shell command line refers to. The host removes it when
/// it runs; a command that is never spawned would otherwise leak it into the scratch directory.
pub(in crate::tools) fn discard_unspawned_script(spawn: &std::process::Command) {
    crate::embedded_shell::discard_script(spawn.get_args());
}

/// The strict sandboxed bash's PATH on Unix: exactly the trusted package bin directories that exist
/// and are not hidden (Homebrew `/opt/homebrew/bin`, `/usr/local/bin`), the Command Line Tools,
/// then the system bins. The operator's inherited `PATH` is never extended into the sandbox.
#[cfg(not(windows))]
fn bash_path_for(ws: &Workspace) -> String {
    let mut paths: Vec<PathBuf> = Vec::new();
    for candidate in ["/opt/homebrew/bin", "/usr/local/bin"] {
        let path = Path::new(candidate);
        if path.is_dir() && !ws.sandbox_hides(path) {
            paths.push(path.to_path_buf());
        }
    }
    if Path::new(CLT_DIR).is_dir() {
        paths.push(PathBuf::from("/Library/Developer/CommandLineTools/usr/bin"));
    }
    paths.extend(["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from));
    std::env::join_paths(paths)
        .ok()
        .and_then(|joined| joined.into_string().ok())
        .unwrap_or_else(|| "/usr/bin:/bin:/usr/sbin:/sbin".into())
}

/// Recognize only simple, conventional preview commands. This is a routing diagnostic, never an
/// approval exemption; compound shell scripts and one-shot flags retain normal bash handling.
fn preview_server(command: &str) -> bool {
    if command.chars().any(|c| ";&|`$\n\r".contains(c)) {
        return false;
    }
    let words: Vec<_> = command.split_whitespace().collect();
    let Some(program) = words.first() else {
        return false;
    };
    if words
        .iter()
        .any(|w| matches!(*w, "--help" | "-h" | "--version" | "-v" | "--once"))
    {
        return false;
    }
    let args = &words[1..];
    let program = Path::new(program)
        .file_name()
        .and_then(|p| p.to_str())
        .unwrap_or(program);
    match program {
        "pnpm" | "yarn" | "bun" | "npm" => {
            let args = args.strip_prefix(&["run"]).unwrap_or(args);
            args.first()
                .is_some_and(|arg| matches!(*arg, "dev" | "serve" | "preview" | "watch"))
        }
        "nuxt" | "nuxi" | "next" | "astro" => args.first() == Some(&"dev"),
        "vite" => {
            args.is_empty()
                || args.first().is_some_and(|arg| {
                    arg.starts_with('-') || matches!(*arg, "dev" | "serve" | "preview")
                })
        }
        "python" | "python3" => args.starts_with(&["-m", "http.server"]),
        _ => false,
    }
}

pub(in crate::tools) fn bash_tool(
    ws: &Workspace,
    args: &Value,
    timeout_secs: u64,
) -> Result<ToolOutput, String> {
    bash_tool_streaming(ws, args, timeout_secs, &|_| {}, &AtomicBool::new(false))
}

/// The deadline for one command: `requested` is the model's `timeout` argument, `cap` the
/// configured maximum (0 = no cap and, per the documented contract, no deadline for an omitted
/// timeout). An explicit 0 asks for the cap itself; 0 as result means no deadline.
fn effective_timeout(requested: Option<u64>, cap: u64) -> u64 {
    match requested {
        None => DEFAULT_BASH_TIMEOUT_SECS.min(cap),
        Some(0) => cap,
        Some(requested) if cap == 0 => requested,
        Some(requested) => requested.min(cap),
    }
}

/// Only a literal, blocking first step; never reinterpret a loop, a fork or a pipeline.
fn oversized_sleep(command: &str, wall_secs: u64) -> bool {
    let first = command
        .trim_start()
        .split([';', '\n'])
        .next()
        .unwrap_or_default();
    let first = first.split_once("&&").map_or(first, |(first, _)| first);
    let mut words = first.split_whitespace();
    if words.next() != Some("sleep") || wall_secs < 60 {
        return false;
    }
    let Some(interval) = words.next() else {
        return false;
    };
    let (number, scale) = match interval.strip_suffix('m') {
        Some(minutes) => (minutes, 60),
        None => (interval.strip_suffix('s').unwrap_or(interval), 1),
    };
    words.next().is_none()
        && number
            .parse::<u64>()
            .is_ok_and(|n| n.saturating_mul(scale) >= wall_secs)
}

/// The opt-in silence limit for one foreground command. Absent keeps the wall-time contract. It is
/// a watchdog, not a longer deadline: it must be 1..=the command's wall timeout, and it never
/// applies to background, named-session or PTY commands.
fn idle_timeout_secs(
    args: &Value,
    asynchronous: bool,
    named_session: bool,
    wall_secs: u64,
) -> Result<Option<Duration>, String> {
    let Some(idle) = opt_u64(args, "idle_timeout")? else {
        return Ok(None);
    };
    if idle == 0 {
        return Err("idle_timeout needs at least 1 second".into());
    }
    if asynchronous || named_session {
        return Err("idle_timeout is foreground-only; background and named-session commands keep the wall-time contract".into());
    }
    if wall_secs != 0 && idle > wall_secs {
        return Err(format!(
            "idle_timeout ({idle}s) cannot exceed the command timeout ({wall_secs}s)"
        ));
    }
    Ok(Some(Duration::from_secs(idle)))
}

/// Explicit command-result semantics, never inferred from diagnostic text. Acceptance checks
/// and managed jobs retain their own unmodified exit contracts.
fn expected_exit_codes(args: &Value) -> Result<Vec<i32>, String> {
    let Some(value) = args.get("expected_exit_codes").filter(|v| !v.is_null()) else {
        return Ok(vec![0]);
    };
    let values = value
        .as_array()
        .filter(|values| !values.is_empty() && values.len() <= 8)
        .ok_or("expected_exit_codes needs 1..8 integers in 0..255")?;
    let codes = values
        .iter()
        .map(|value| {
            value
                .as_u64()
                .filter(|code| *code <= 255)
                .map(|code| code as i32)
                .ok_or_else(|| "expected_exit_codes needs 1..8 integers in 0..255".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()?;
    for field in ["check", "background", "pty", "trace"] {
        if opt_bool(args, field)? {
            return Err(format!(
                "expected_exit_codes is for foreground inspection, not {field}=true"
            ));
        }
    }
    Ok(codes)
}

/// For the model's own `bash` calls: a silent "nothing found" exit is a result, not a failure.
/// Other callers keep the error, since they read its absence as a pass.
pub(crate) fn accept_nothing_found(args: &Value, output: &mut ToolOutput) {
    let is_check = args.get("check").and_then(Value::as_bool).unwrap_or(false);
    if !is_check
        && output
            .data
            .as_ref()
            .is_some_and(|data| data["nothing_found"] == true)
    {
        output.is_error = false;
    }
}

/// Returns whether the exit is a silent "nothing found" style result rather than a failure.
fn append_exit_note(text: &mut String, command: &str, code: i32, expected: &[i32]) -> bool {
    let silent = text == "(no output)\n";
    text.push_str(&format!("[exit code: {code}]\n"));
    if code != 0 && expected.contains(&code) {
        text.push_str("[accepted command result: exit code explicitly listed in expected_exit_codes; not verification evidence]\n");
    }
    if code == 0 {
        if let Some(failure) = super::minimizer::masked_failure(command, text) {
            text.push_str(&format!(
                "[exit 0 is the last step's status; earlier output reports a failure: {failure}. Confirm that step succeeded before relying on its result]\n"
            ));
        } else if let Some(note) = super::minimizer::masked_stage_note(command) {
            text.push_str(&format!("[{note}]\n"));
        }
    }
    if silent && let Some(meaning) = super::minimizer::silent_exit_meaning(command, code) {
        text.push_str(&format!(
            "[exit {code} without output conventionally means {meaning}]\n"
        ));
        return true;
    }
    false
}

/// The stuck detector for a call that stays in the foreground.
pub(super) fn foreground_idle() -> super::background::Idle {
    #[cfg(all(test, unix))]
    if let Some(idle) = tests::hastened_idle() {
        return idle;
    }
    super::background::Idle::default()
}

struct ForegroundOnly;

impl Adopter for ForegroundOnly {
    fn available(&self) -> bool {
        false
    }

    fn adopt(&self, _job: ForegroundJob) -> Result<String, String> {
        Err("managed background adoption is unavailable".into())
    }
}

/// Executes the platform-native shell with bounded live chunks, artifact capture, and cooperative cancellation.
/// The callback runs before the final result, on the calling thread, with at most 16 KiB.
/// Cancellation is checked at least once per wait slice (100 ms) and after every pipe-drain pass (at most 256 KiB).
/// Artifact failures retain inline output and exit status, but make the tool result an error.
/// Cleanup waits up to 300ms for pipe EOF; a saved stream without EOF is labeled partial.
pub fn bash_tool_streaming(
    ws: &Workspace,
    args: &Value,
    timeout_secs: u64,
    on_output: &(dyn Fn(&[u8]) + Sync),
    cancel: &AtomicBool,
) -> Result<ToolOutput, String> {
    if opt_bool(args, "background")? {
        return Err("managed background adoption is unavailable".into());
    }
    // Without an adoption owner, cooperative steering must not kill foreground effects.
    // Hard cancellation still travels through `cancel`.
    super::signals::scope(&super::signals::CallSignals::new(), || {
        bash_tool_streaming_with_adopter(
            ws,
            args,
            timeout_secs,
            0,
            on_output,
            cancel,
            &ForegroundOnly,
        )
    })
}

/// Run one foreground loop predicate. An exit code is meaningful only after the configured
/// shell itself starts: a sandbox launcher can fail with the same status as a false predicate.
/// The script remains operator-authored and gets the same interception and sandbox as `bash`.
pub fn run_loop_predicate(
    ws: &Workspace,
    command: &str,
    timeout_secs: u64,
    on_output: &(dyn Fn(&[u8]) + Sync),
    cancel: &AtomicBool,
) -> Result<ToolOutput, String> {
    const START: &[u8] = b"DIAL_LOOP_PREDICATE_STARTED";
    // Capture only the first marker-length bytes, independent of the shell's chunking.
    let prefix = std::sync::Mutex::new(Vec::with_capacity(START.len()));
    let observe = |bytes: &[u8]| {
        let mut prefix = prefix.lock().unwrap_or_else(|p| p.into_inner());
        let n = bytes.len().min(START.len() - prefix.len());
        prefix.extend_from_slice(&bytes[..n]);
        on_output(bytes);
    };
    let args = serde_json::json!({"command":command,"expected_exit_codes":[0,1]});
    let mut output = super::signals::scope(&super::signals::CallSignals::new(), || {
        with_bash_interceptor(ws, &args, |command, expected_codes, focus| {
            run_bash(
                ws,
                &args,
                command,
                expected_codes,
                timeout_secs,
                0,
                &observe,
                cancel,
                &|mut job: ForegroundJob| {
                    let _ = crate::platform::process::kill_group(job.child.id());
                    let _ = job.child.wait();
                    Err("loop predicates cannot run in the background".into())
                },
                Some("DIAL_LOOP_PREDICATE_STARTED"),
                focus,
            )
        })
    })?;
    if prefix.into_inner().unwrap_or_else(|p| p.into_inner()) != START {
        output.execution.process = None;
        output.is_error = true;
    }
    Ok(output)
}

pub fn bash_tool_streaming_with_adopter(
    ws: &Workspace,
    args: &Value,
    timeout_secs: u64,
    auto_background_secs: u64,
    on_output: &(dyn Fn(&[u8]) + Sync),
    cancel: &AtomicBool,
    on_adopt: &dyn Adopter,
) -> Result<ToolOutput, String> {
    if opt_bool(args, "pty")? {
        return Err("bash pty=true requires the managed bg registry; use the native execution boundary or bg start with pty=true".into());
    }
    with_bash_interceptor(ws, args, |command, expected_codes, focus| {
        let trace = trace::prepare(ws, args, command)?;
        let mut output = run_bash(
            ws,
            args,
            trace
                .as_ref()
                .map_or(command, |trace| trace.command.as_str()),
            expected_codes,
            timeout_secs,
            auto_background_secs,
            on_output,
            cancel,
            on_adopt,
            None,
            focus,
        )?;
        if let Some(trace) = trace {
            trace.finish(&mut output);
        }
        Ok(output)
    })
}

/// Validate and decorate both launch modes at the same bash interceptor boundary.
fn with_bash_interceptor(
    ws: &Workspace,
    args: &Value,
    run: impl FnOnce(&str, &[i32], Option<&output_focus::Focus>) -> Result<ToolOutput, String>,
) -> Result<ToolOutput, String> {
    let expected_codes = expected_exit_codes(args)?;
    let focus = output_focus::Focus::parse(args)?;
    let command = req_str(args, "command")?;
    if command.trim().is_empty() {
        return Err("command must not be empty".to_string());
    }
    if command.len() > MAX_COMMAND {
        return Err(format!("command is longer than {MAX_COMMAND} bytes"));
    }
    if let Some((path, message)) = sqlite_wal_guard(ws, args, command) {
        let mut output =
            ToolOutput::err(message).with_effects(crate::runtime::execution::Effects::None);
        output.execution.preflight_input = Some(path);
        output.data = Some(serde_json::json!({"error_kind": "sqlite_wal_guard"}));
        return Ok(output);
    }
    use crate::tools::exec::bash_interceptor::{self, Verdict};
    let is_check = args.get("check").and_then(Value::as_bool).unwrap_or(false);
    let interceptor = ws.bash_interceptor().map(|(config, offered)| {
        (
            config,
            offered.iter().map(String::as_str).collect::<Vec<_>>(),
            ws.bash_interceptor_loadable()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
        )
    });
    let hint = match &interceptor {
        Some((config, offered, loadable)) => {
            let prior_hints = if is_check { 0 } else { ws.bash_lookup_hints() };
            let checked = bash_interceptor::check_with_escalation(
                config,
                offered,
                loadable,
                command,
                &|path| ws.resolve_read(path).is_ok(),
                prior_hints,
            );
            match checked.verdict {
                Some(Verdict::Block(message)) => {
                    return Ok(ToolOutput::err(message)
                        .with_effects(crate::runtime::execution::Effects::None));
                }
                Some(Verdict::Hint(line)) if !is_check => {
                    if checked.is_offered_lookup {
                        ws.record_bash_lookup_hint();
                    }
                    Some(line)
                }
                _ => None,
            }
        }
        None => None,
    };
    let mut output = run(command, &expected_codes, focus.as_ref())?;
    if opt_bool(args, "background").unwrap_or(false)
        && args.get("output").is_some_and(|v| !v.is_null())
    {
        output.text.push_str(
            "\n[note] `output` filter was ignored because `background=true`; use `jobs.output` with `tail` to inspect logs.",
        );
    }
    if let Some(codes) = args.get("expected_exit_codes").filter(|v| !v.is_null()) {
        let data = output.data.get_or_insert_with(|| serde_json::json!({}));
        if let Some(data) = data.as_object_mut() {
            data.insert("expected_exit_codes".into(), codes.clone());
        }
    }
    if let Some(note) = bash_interceptor::exit_masking_hint(command) {
        output.text.push('\n');
        output.text.push_str(note);
    }
    if let Some(note) = super::cargo_target::low_space_note(ws, command) {
        output.text.push('\n');
        output.text.push_str(&note);
    }
    if !is_check
        && let Some((config, offered, _)) = interceptor
        && let Some(line) = path_lookup_recovery(config, &offered, command, &output)
            .map(str::to_owned)
            .or_else(|| direct_calls_hint(ws, args, config, &offered, command))
            .or(hint)
            .or_else(|| later_hint(config, &offered, command, &output.text))
    {
        if !output.text.ends_with('\n') {
            output.text.push('\n');
        }
        output.text.push_str(&line);
    }
    Ok(output)
}

/// The calls that replace a lookup command, with paths resolved from where the command ran. A
/// shell `session` keeps its own directory, which is not known here, so it gets none.
fn direct_calls_hint(
    ws: &Workspace,
    args: &Value,
    config: &crate::config::tools::bash_interceptor::BashInterceptorConfig,
    offered: &[&str],
    command: &str,
) -> Option<String> {
    use std::path::{Component, PathBuf};
    if args.get("session").is_some_and(|value| !value.is_null()) {
        return None;
    }
    let base = match args.get("cwd").filter(|value| !value.is_null()) {
        Some(cwd) => ws.resolve(cwd.as_str()?).ok()?,
        None => ws.root().to_path_buf(),
    };
    crate::tools::exec::bash_interceptor::direct_calls_hint(
        config,
        offered,
        command,
        &|directory, path| {
            let mut target = PathBuf::new();
            for part in base.join(directory.unwrap_or("")).join(path).components() {
                match part {
                    Component::CurDir => {}
                    Component::ParentDir => {
                        target.pop();
                    }
                    part => target.push(part),
                }
            }
            if !ws.resolve_read(target.to_str()?).ok()?.exists() {
                return None;
            }
            let shown = target.strip_prefix(ws.root()).unwrap_or(&target);
            Some(match shown.to_str()? {
                "" => ".".to_owned(),
                shown => shown.to_owned(),
            })
        },
    )
}

/// Advisory lines that depend on the finished command, in the order `bash` offers them.
fn later_hint(
    config: &crate::config::tools::bash_interceptor::BashInterceptorConfig,
    offered: &[&str],
    command: &str,
    text: &str,
) -> Option<String> {
    use crate::tools::exec::bash_interceptor;
    bash_interceptor::ci_poll_hint(config, offered, command, text)
        .or_else(|| bash_interceptor::trim_hint(config, command))
        .or_else(|| bash_interceptor::notes_hint(config, command))
}

fn path_lookup_recovery(
    config: &crate::config::tools::bash_interceptor::BashInterceptorConfig,
    offered: &[&str],
    command: &str,
    output: &ToolOutput,
) -> Option<&'static str> {
    if !output.is_error
        || !output
            .execution
            .process
            .as_ref()?
            .exit_code
            .is_some_and(|code| code != 0)
    {
        return None;
    }
    crate::tools::exec::bash_interceptor::failed_path_lookup_hint(config, offered, command)
}

/// Remove the advisory usage line `bash` appended to `text` for `command`. A controller-run
/// verification check is the operator's command, not a shell line the model wrote, so advice
/// about which tool to call is noise in its diagnostics. Only the exact line `bash` would add
/// is removed; program output that merely starts with `[hint]` is kept.
pub fn strip_advisory_hint(ws: &Workspace, command: &str, output: &mut ToolOutput) {
    use crate::tools::exec::bash_interceptor::{self, Verdict};
    let text = &output.text;
    let body_end = text
        .trim_end_matches('\n')
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let last = text[body_end..].trim_end_matches('\n');
    if !last.starts_with("[hint] ") {
        return;
    }
    let Some((config, offered)) = ws.bash_interceptor() else {
        return;
    };
    let offered: Vec<&str> = offered.iter().map(String::as_str).collect();
    let loadable: Vec<&str> = ws
        .bash_interceptor_loadable()
        .iter()
        .map(String::as_str)
        .collect();
    let expected = if let Some(line) = path_lookup_recovery(config, &offered, command, output) {
        Some(line.to_owned())
    } else if let Some(line) = direct_calls_hint(
        ws,
        &serde_json::json!({ "command": command }),
        config,
        &offered,
        command,
    ) {
        Some(line)
    } else {
        match bash_interceptor::check_in_with_loadable(
            config,
            &offered,
            &loadable,
            command,
            &|path| ws.resolve_read(path).is_ok(),
        ) {
            Some(Verdict::Hint(line)) => Some(line),
            Some(Verdict::Block(_)) => None,
            None => later_hint(config, &offered, command, &text[..body_end]),
        }
    };
    if expected.as_deref() == Some(last) {
        output.text.truncate(body_end);
    }
}

/// A PTY always belongs to `bg`; the caller supplies its registry-backed launch, never a runner.
pub(super) fn bash_tool_pty(
    ws: &Workspace,
    args: &Value,
    start: impl FnOnce(&Value) -> ToolOutput,
) -> Result<ToolOutput, String> {
    for field in [
        "session",
        "timeout",
        "idle_timeout",
        "check",
        "check_paths",
        "expected_exit_codes",
        "output",
        "trace",
    ] {
        if args
            .get(field)
            .is_some_and(|value| !value.is_null() && value != &serde_json::json!(false))
        {
            return Err(format!(
                "shell.run with pty=true does not accept {field}; it starts a managed terminal immediately. Use `jobs` with action=input, output, wait, resize or kill."
            ));
        }
    }
    // These flags cannot delay a PTY launch, but malformed values must not be silently ignored.
    opt_bool(args, "background")?;
    with_bash_interceptor(ws, args, |command, _, _| {
        let (cwd, command) = working_directory(ws, args, command)?;
        let cwd = cwd.to_str().ok_or("working directory is not UTF-8")?;
        // Forward only supported launch fields. Explicit stdin keeps ConPTY input and resize
        // available too; terminal input is implicit in the Unix background runner.
        let mut output = start(&serde_json::json!({
            "action": "start", "command": command, "cwd": cwd, "pty": true, "stdin": true
        }));
        if output
            .data
            .as_ref()
            .and_then(|data| data.get("job"))
            .is_some()
        {
            let bg_offered = ws
                .bash_interceptor()
                .is_none_or(|(_, offered)| offered.iter().any(|tool| tool == "bg"));
            if !bg_offered {
                output.text.push_str("\nIf permitted, load the shared job owner with `tools` action=load names:[\"bg\"], then call the `jobs` action you need.");
            }
            if !output
                .process_outcome()
                .is_some_and(|process| process.exit_code.is_some() || process.signal.is_some())
            {
                output.text.push_str("\nPTY running; this is not command completion. Use the job name with `jobs` action=input, output, wait, resize or kill. Do independent work first.");
            }
        }
        Ok(output)
    })
}

#[allow(clippy::too_many_arguments)]
fn run_bash(
    ws: &Workspace,
    args: &Value,
    command: &str,
    expected_codes: &[i32],
    timeout_secs: u64,
    auto_background_secs: u64,
    on_output: &(dyn Fn(&[u8]) + Sync),
    cancel: &AtomicBool,
    on_adopt: &dyn Adopter,
    start_marker: Option<&str>,
    focus: Option<&output_focus::Focus>,
) -> Result<ToolOutput, String> {
    let session = crate::tools::opt_str(args, "session")?;
    let asynchronous = opt_bool(args, "background")?;
    let explicit_exit_codes = args
        .get("expected_exit_codes")
        .is_some_and(|v| !v.is_null());
    let must_stay_foreground = explicit_exit_codes || focus.is_some();
    if let Some(name) = session {
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            return Err(
                "shell session name needs 1..64 ASCII letters, digits, underscores or hyphens"
                    .into(),
            );
        }
        // A named session may move to the background (explicitly or at the threshold); its state is
        // written back when the job settles. Only the embedded runner keeps that state.
        if runner_for(ws)? != Runner::Embedded {
            return Err("named shell state requires the embedded backend".into());
        }
    }
    let mut sessions = session
        .map(|_| {
            ws.shell_sessions
                .try_lock()
                .map_err(|_| "another named shell command is active in this workspace".to_string())
        })
        .transpose()?;
    if let (Some(name), Some(sessions)) = (session, sessions.as_mut()) {
        admit(ws, sessions, name)?;
    }
    let seed = session.and_then(|name| sessions.as_ref()?.get(name).cloned());
    if sessions.as_ref().is_some_and(|sessions| {
        sessions.len() >= 128 && session.is_some_and(|name| !sessions.contains_key(name))
    }) {
        return Err("workspace shell state limit is 128 named sessions".into());
    }
    let mut effective = args.clone();
    if effective.get("cwd").is_none_or(Value::is_null)
        && let Some(seed) = &seed
    {
        effective["cwd"] = serde_json::json!(seed.cwd);
    }
    let (cwd, command) = working_directory(ws, &effective, command)?;
    if session.is_none()
        && let Some(refusal) = super::cargo_target::preflight(ws, &command)
    {
        return Ok(refusal);
    }
    let exchange = if session.is_some() {
        let mut seed = seed.unwrap_or_else(|| crate::embedded_shell::state::State::new(&cwd));
        seed.cwd = cwd.clone();
        Some(crate::embedded_shell::state::Exchange::new(
            &ws.root.join(SCRATCH_DIR),
            &seed,
        )?)
    } else {
        None
    };
    if let Some(refusal) = super::git_guard::guard(ws, &command, &cwd) {
        return Ok(refusal);
    }
    if !asynchronous && preview_server(&command) {
        let start = serde_json::json!({"action":"start","name":"preview","command":command});
        return Ok(ToolOutput::err(format!(
            "Command not started: preview servers must use `jobs` action=start: {start}"
        )));
    }
    let requested_timeout = opt_u64(args, "timeout")?;
    let timeout_secs = effective_timeout(requested_timeout, timeout_secs);
    let idle_timeout = idle_timeout_secs(args, asynchronous, session.is_some(), timeout_secs)?;
    if start_marker.is_none()
        && session.is_none()
        && ws.shell_policy() == ShellPolicy::Bash
        && on_adopt.unattended()
    {
        let external_owner = cfg!(target_os = "linux")
            && ws.unsandboxed
            && !asynchronous
            && std::env::var_os("DIAL_EXTERNAL_SERVICE_OWNER").as_deref()
                == Some(std::ffi::OsStr::new("container"));
        if command.contains('&')
            && (command.contains("nohup") || command.contains("setsid"))
            && ws.bash_interceptor().is_some_and(|(_, tools)| {
                !tools
                    .iter()
                    .chain(ws.bash_interceptor_loadable())
                    .any(|t| t == "bg" || t == "jobs")
            })
            && super::git_guard::unjoined_detach(&command, external_owner)
        {
            return Ok(ToolOutput::err(unjoined_detach_refusal(external_owner))
                .with_effects(Effects::None));
        }
        if !asynchronous
            && !must_stay_foreground
            && idle_timeout.is_none()
            && (auto_background_secs == 0 || timeout_secs < auto_background_secs)
            && oversized_sleep(&command, timeout_secs)
            && let Some(output) = on_adopt.wait_for_handoff(cancel)
        {
            return Ok(output);
        }
    }

    let ticket = if session.is_none() && start_marker.is_none() {
        super::schedule::Ticket::reserve(ws, &cwd, &command)
    } else {
        None
    };
    // Ordering is advisory: an explicit background request starts at once and only keeps its place,
    // and a foreground command stops queueing at the point it would have moved to the background.
    if let Some(ticket) = &ticket
        && !asynchronous
        && !ticket.ready()
    {
        let queued = Instant::now();
        let limit = Duration::from_secs(
            [timeout_secs, auto_background_secs, 60]
                .into_iter()
                .filter(|secs| *secs > 0)
                .min()
                .unwrap_or(60),
        );
        ticket.wait(|| {
            cancel.load(Ordering::Acquire)
                || crate::tools::exec::signals::steering_requested()
                || queued.elapsed() >= limit
        });
    }
    if !cancel.load(Ordering::Acquire)
        && !must_stay_foreground
        && (asynchronous || auto_background_secs > 0)
        && idle_timeout.is_none()
        && let Some(waiting) = &ticket
        && !waiting.ready()
        && let Some(reason) = waiting.machine_queue()
        && on_adopt.available()
        && let Some(queued) = on_adopt.queue(super::background::QueuedShell {
            workspace: ws.clone(),
            command: command.clone(),
            cwd: cwd.clone(),
            requested: asynchronous,
        })
    {
        let id = queued?;
        let mut output = ToolOutput::ok(format!(
            "command is background job {id}, not started yet: {command}\n{reason}. It starts by itself when one frees, and you are notified when it finishes. Carry on with other work; do not start it again."
        ));
        output.data = Some(serde_json::json!({"background_job": id}));
        return Ok(
            output.with_shell_launch(crate::runtime::execution::ShellLaunch {
                stdin: crate::runtime::execution::ShellStdin::Eof,
                terminal_allocated: false,
                job: Some(id),
            }),
        );
    }
    if cancel.load(Ordering::Acquire) {
        return Ok(super::execution::cancelled(
            "shell",
            "[cancelled before command started]\n",
        ));
    }
    let command_observations = if !asynchronous {
        Some(ws.snapshot_command_observations(&cwd, &command))
    } else {
        None
    };
    let command = if let Some(marker) = start_marker {
        // Add the marker only after guards and working-directory resolution see the exact script.
        // Explicit `exit 1` retains its meaning. An unterminated/malformed script does not start.
        if runner_for(ws)? == Runner::PowerShell {
            format!("Write-Output '{marker}';\n{command}")
        } else {
            format!("printf '%s\\n' '{marker}'\n{command}")
        }
    } else {
        command
    };
    let call = Foreground {
        ws,
        command: &command,
        cwd: &cwd,
        expected_codes,
        focus,
    };
    if asynchronous && !on_adopt.available() {
        return Err(
            "cannot run command in background: background job slots are unavailable or disabled; wait for or kill an existing job first".into(),
        );
    }
    let entries_before = if asynchronous {
        None
    } else {
        directory_entries(&cwd)
    };
    let schedule = (session.is_none() && start_marker.is_none())
        .then(|| (ticket, super::schedule::Timing::new(ws, &cwd, &command)));
    let mut run = ForegroundRun::open(ws)?;
    let ShellCommand {
        mut spawn,
        diagnostics,
    } = shell_command_with_state(
        ws,
        &command,
        &cwd,
        None,
        exchange.as_ref().map(|exchange| exchange.path()),
        false,
        None,
    )?;
    let spawned = (|| {
        let (reader, writer) = io::pipe().map_err(|e| format!("creating output pipe: {e}"))?;
        let writer_err = writer
            .try_clone()
            .map_err(|e| format!("creating output pipe: {e}"))?;
        spawn.stdin(Stdio::null()).stdout(writer).stderr(writer_err);
        let child = crate::platform::process::spawn_group_limited(&mut spawn, ws.resource_limits())
            .map_err(|e| format!("starting sandboxed shell: {e}"))?;
        Ok::<_, String>((reader, child))
    })();
    let (mut reader, child) = match spawned {
        Ok(started) => started,
        Err(error) => {
            discard_unspawned_script(&spawn);
            return Err(error);
        }
    };
    // The Command owns the pipe's write ends; release them so EOF is observable.
    drop(spawn);

    let mut group = ProcessGroup::new(child);
    if let Some((Some(ticket), _)) = &schedule {
        ticket.supervise(group.child().id());
    }
    let instance = super::execution::next_instance();
    crate::platform::io::set_nonblocking(&reader)
        .map_err(|e| format!("configuring output pipe: {e}"))?;

    let timeout = Duration::from_secs(timeout_secs);
    let started = Instant::now();
    let mut last_output = started;
    let auto_background = Duration::from_secs(auto_background_secs);
    let mut adopt_after = if must_stay_foreground || idle_timeout.is_some() {
        None
    } else {
        adoption_deadline(auto_background)
    };
    // A call pinned to the foreground is handed over only once it looks stuck, so the caller learns
    // of it before the timeout. `idle_timeout` already bounds silence.
    let mut stuck = (must_stay_foreground && idle_timeout.is_none() && !auto_background.is_zero())
        .then(foreground_idle);
    // Set once no background owner could take the command (none registered, or every slot in use).
    // It then stays here under its own timeout: a refused hand-off would drop, and so stop, it.
    let mut adoption_refused = false;
    // Readers stopped because only a detached process held their input pipe, with the note for each.
    let mut stall_checked = started;
    let mut stalled_readers = std::collections::BTreeSet::new();
    let mut stall_notes = String::new();
    let waiter = crate::platform::wake::Waiter::new()
        .map_err(|e| format!("creating command wait channel: {e}"))?;
    loop {
        // Hard cancellation is read once per pass and outranks adoption: a cancelled command stays
        // with this owner, and the group kill below reaps it.
        let cancel_now = cancel.load(Ordering::Acquire);
        let stall = stuck.as_mut().and_then(|idle| {
            idle.observe(Instant::now(), last_output.elapsed(), || {
                crate::platform::tree_usage::tree_usage(group.child().id())
            });
            idle.current()
        });
        let adoption_wanted = !adoption_refused
            && (stall.is_some()
                || !must_stay_foreground
                    && adoption_due(
                        asynchronous,
                        crate::tools::exec::signals::steering_requested(),
                        started.elapsed(),
                        adopt_after,
                    ));
        if may_adopt(cancel_now, adoption_wanted) && !on_adopt.available() {
            adoption_refused = true;
            adopt_after = None;
        } else if may_adopt(cancel_now, adoption_wanted) {
            crate::platform::io::set_blocking(&reader)
                .map_err(|e| format!("restoring adopted output pipe mode: {e}"))?;
            let ForegroundRun {
                capture,
                spool,
                artifact_error,
                ..
            } = run;
            let mut captured = capture.retained();
            if captured.len() < capture.total {
                // Only a contiguous suffix can be placed in bg's offset-addressed ring.
                captured = capture.tail.clone();
            }
            let so_far = output_tail(&captured);
            let pid = group.child().id();
            let job = ForegroundJob {
                schedule,
                instance,
                workspace: ws.clone(),
                command: command.clone(),
                cwd: cwd.clone(),
                child: release_process(group),
                reader,
                captured,
                captured_total: capture.total as u64,
                index: capture.index,
                spool,
                artifact_error: artifact_error.clone(),
                session: session
                    .zip(exchange)
                    .map(|(name, exchange)| SessionClaim::new(ws, name, exchange)),
                requested: asynchronous,
            };
            return on_adopt.adopt(job).map(|id| {
                let so_far = if so_far.is_empty() {
                    String::new()
                } else {
                    format!("Output so far:\n{so_far}\n")
                };
                // The interceptor carries this request's offer; without it (direct tool use) `bg`
                // is assumed callable, as before.
                let offered = |tool: &str| {
                    ws.bash_interceptor()
                        .is_none_or(|(_, offered)| offered.iter().any(|name| name == tool))
                };
                let manage = if offered("bg") {
                    BG_OFFERED_HINT
                } else if offered("tool_search") || offered("tool_load") {
                    BG_LOAD_HINT
                } else {
                    " No polling."
                };
                let advice = background_output_note(&command)
                    .map(|note| format!(" {note}"))
                    .unwrap_or_default();
                let label = if command.len() > HANDOFF_COMMAND_BYTES {
                    "[long command omitted]"
                } else {
                    &command
                };
                let mut output = ToolOutput::ok(format!(
                    "command is running as background job {id} (after {}s): {label}\n{so_far}You are notified when it finishes.{manage}{advice}",
                    started.elapsed().as_secs()
                ));
                if let Some(stall) = &stall {
                    output.text.insert_str(0, &format!(
                        "possible stall: this command has had {}, so it moved to the background still running. `expected_exit_codes` and `output` no longer apply to it. Find what it is waiting for, or kill it and rerun only the stuck part with a timeout.\n",
                        stall.describe()
                    ));
                }
                if let Some(error) = artifact_error {
                    output.text.push_str(&format!("\n[output artifact error: {error}]"));
                }
                // Structured so the controller can follow the job without parsing this prose.
                output.data = Some(if asynchronous {
                    output.text.push_str(&format!("\n[session job {id}: launcher PID {pid}]"));
                    serde_json::json!({"background_job": id, "pid": pid})
                } else {
                    serde_json::json!({"background_job": id})
                });
                let output = super::execution::with_instance(output, instance);
                output.with_shell_launch(crate::runtime::execution::ShellLaunch {
                    stdin: crate::runtime::execution::ShellStdin::Eof,
                    terminal_allocated: false,
                    job: Some(id),
                })
            });
        }
        if cancel_now {
            run.interruption = Some(Interruption::Cancelled);
            break;
        }
        let before = run.capture.total;
        run.drain(&mut reader, on_output);
        if run.capture_error.is_some() {
            break;
        }
        if run.capture.total != before {
            last_output = Instant::now();
        }
        if group
            .exited()
            .map_err(|e| format!("observing command exit: {e}"))?
        {
            break;
        }
        // A reader whose input pipe only a detached daemon holds open (`postfix start | tail`)
        // waits until that daemon exits, which for a service is never, and the shell waits for the
        // reader. Stopping the reader lets the rest of the command run; the daemon keeps running.
        if last_output.elapsed() >= PIPE_STALL_IDLE && stall_checked.elapsed() >= PIPE_STALL_EVERY {
            stall_checked = Instant::now();
            for stall in crate::platform::pipe_stall::detached_pipe_stalls(group.child().id()) {
                if stalled_readers.insert(stall.reader) && stop_reader(stall.reader) {
                    stall_notes.push_str(&pipe_stall_note(&stall, started.elapsed()));
                }
            }
        }
        if timeout_kills(timeout, started.elapsed(), adopt_after) {
            run.interruption = Some(Interruption::Timeout);
            break;
        }
        // Opt-in silence limit: only output (not elapsed wall time) resets it, and the wall deadline
        // above still bounds the command. A quiet command shorter than the limit is never touched.
        if let Some(idle) = idle_timeout
            && last_output.elapsed() >= idle
        {
            run.interruption = Some(Interruption::Idle(idle));
            break;
        }
        // Block until output arrives, the leader exits, a cancel is signalled, or a deadline
        // passes; the loop re-checks each condition on every return.
        // Cap each slice so a cancel flag stored without a wake signal is still seen promptly.
        let slice = Duration::from_millis(100);
        let mut limit = (!timeout.is_zero()).then(|| timeout.saturating_sub(started.elapsed()));
        if let Some(adopt_after) = adopt_after {
            let until = adopt_after.saturating_sub(started.elapsed());
            limit = Some(limit.map_or(until, |l| l.min(until)));
        }
        let limit = Some(limit.map_or(slice, |l| l.min(slice)));
        waiter
            .wait((!run.eof).then_some(&reader), Some(group.child()), limit)
            .map_err(|e| format!("waiting for command output: {e}"))?;
    }
    group.terminate();
    let status = group.wait().map_err(|e| format!("reaping command: {e}"))?;
    if let Some((_, timing)) = schedule
        && status.success()
        && run.interruption.is_none()
    {
        timing.record();
    }
    // Everything in the group is dead; collect what it wrote.
    run.drain_after_exit(&mut reader, &waiter, on_output, Duration::from_millis(300))?;
    if let Some(snapshot) = &command_observations {
        ws.acknowledge_command_observations(snapshot);
    }

    let session = match (session, sessions.as_mut(), exchange.as_ref()) {
        (Some(name), Some(sessions), Some(exchange)) => Some(session::ForegroundSession {
            name,
            sessions,
            exchange,
        }),
        _ => None,
    };
    let cancelled = matches!(run.interruption, Some(Interruption::Cancelled));
    let exit = BackendExit {
        // A reaped child keeps its raw status even when a deadline stopped it.
        exit_code: status.code(),
        signal: crate::platform::process::exit_signal(&status),
        stop_note: child_stop_note(run.interruption, timeout_secs),
        exit_note: stall_notes,
        closing_note: (!cancelled)
            .then(|| created_entries_note(ws, entries_before.as_ref(), &cwd, args["check"] != true))
            .flatten(),
        diagnostics: Some(diagnostics),
        digest_clipped: true,
        session,
        ..Default::default()
    };
    Ok(super::execution::with_instance(
        run.finish(call, exit),
        instance,
    ))
}

/// Build the platform shell command in `cwd`. Commands use the workspace sandbox policy or its
/// explicit unsandboxed opt-out; on Windows the sandbox is the Low-integrity Dev backend.
/// Stdio and process ownership belong to the caller.
#[cfg(not(windows))]
pub(in crate::tools) fn shell_command(
    ws: &Workspace,
    script: &str,
    cwd: &Path,
) -> Result<std::process::Command, String> {
    shell_command_mode(ws, script, cwd, None)
}

/// Eval's mandatory process fence is independent of the filesystem sandbox opt-out.
#[cfg(not(windows))]
pub(super) fn shell_command_fenced(
    ws: &Workspace,
    script: &str,
    cwd: &Path,
    bundle: Option<&crate::setup::deps::bundled_python::Runtime>,
) -> Result<std::process::Command, String> {
    shell_command_with_state(ws, script, cwd, None, None, true, bundle).map(|command| command.spawn)
}

/// Whether approval may use the Bash parser for this trusted backend selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellPolicy {
    Bash,
    Opaque,
}

impl ShellPolicy {
    pub fn for_backend(backend: ShellBackend) -> Self {
        Self::for_build(backend, cfg!(feature = "embedded-shell"), cfg!(windows))
    }

    fn for_build(backend: ShellBackend, embedded_built: bool, windows: bool) -> Self {
        match backend {
            ShellBackend::PowerShell => Self::Opaque,
            // Do not probe for Git Bash here: it could disappear before `resolve_runner` is
            // called at launch. A slim Windows build can opt in to Bash policy via `system`.
            ShellBackend::Auto if windows && !embedded_built => Self::Opaque,
            ShellBackend::Auto | ShellBackend::System | ShellBackend::Embedded => Self::Bash,
        }
    }
}

impl Workspace {
    /// Classify the same backend setting the launcher will use, without relying on discovery.
    pub fn shell_policy(&self) -> ShellPolicy {
        ShellPolicy::for_backend(self.shell_backend)
    }
}

/// Which program runs a `bash` command.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Runner {
    /// bash with `-c script`: `/bin/bash`, or Git for Windows' `bash.exe` on Windows.
    Bash(PathBuf),
    /// PowerShell (Windows only).
    PowerShell,
    /// Dial's built-in shell, hosted by a child Dial process.
    Embedded,
}

/// Maps `shell.backend` to a runner. `auto` uses the built-in shell on every OS when compiled in;
/// slim builds fall back to system bash, then PowerShell on Windows.
fn resolve_runner(
    backend: ShellBackend,
    system_bash: Option<PathBuf>,
    embedded_built: bool,
    windows: bool,
) -> Result<Runner, String> {
    match backend {
        ShellBackend::Auto if embedded_built => Ok(Runner::Embedded),
        ShellBackend::Auto => match system_bash {
            Some(bash) => Ok(Runner::Bash(bash)),
            None if windows => Ok(Runner::PowerShell),
            None => Err("no bash was found and the built-in shell is not in this build".into()),
        },
        ShellBackend::System => system_bash.map(Runner::Bash).ok_or_else(|| {
            if windows {
                "shell.backend is \"system\" but no bash was found; install Git for Windows, or set shell.backend to \"embedded\" or \"powershell\"".into()
            } else {
                "shell.backend is \"system\" but no bash was found (/bin/bash is missing); set shell.backend to \"embedded\"".into()
            }
        }),
        ShellBackend::PowerShell if windows => Ok(Runner::PowerShell),
        ShellBackend::PowerShell => Err(
            "shell.backend is \"powershell\" but PowerShell is only available on Windows; set shell.backend to \"system\" or \"embedded\""
                .into(),
        ),
        ShellBackend::Embedded if embedded_built => Ok(Runner::Embedded),
        ShellBackend::Embedded => Err(
            "the built-in shell is not in this build (the embedded-shell feature is disabled); set shell.backend to \"system\""
                .into(),
        ),
    }
}

/// `bash` parameters that cannot work in this host's configuration, so the offered schema leaves
/// them out. Calls that pass one anyway still get the runtime's specific refusal.
pub fn unavailable_parameters(shell: &crate::config::types::ShellConfig) -> Vec<&'static str> {
    // A backend that does not resolve fails every call; its error names the setting to change.
    let Ok(runner) = resolve_runner(
        shell.backend,
        find_system_bash(),
        cfg!(feature = "embedded-shell"),
        cfg!(windows),
    ) else {
        return Vec::new();
    };
    let mut hidden = Vec::new();
    if !(cfg!(target_os = "linux") && matches!(runner, Runner::Bash(_))) {
        hidden.push("trace");
    }
    if runner != Runner::Embedded {
        hidden.push("session");
    }
    if shell.no_pty {
        hidden.push("pty");
    }
    hidden
}

/// Removes [`unavailable_parameters`] from a `bash` schema. Each one is an additive property
/// (`surface::contracts`), so history recorded with or without it stays valid.
pub fn hide_unavailable_parameters(
    schema: &mut serde_json::Value,
    shell: &crate::config::types::ShellConfig,
) {
    if let Some(properties) = schema
        .pointer_mut("/function/parameters/properties")
        .and_then(serde_json::Value::as_object_mut)
    {
        for name in unavailable_parameters(shell) {
            properties.remove(name);
        }
    }
}

/// The runner for this workspace.
fn runner_for(ws: &Workspace) -> Result<Runner, String> {
    resolve_runner(
        ws.shell_backend,
        find_system_bash(),
        cfg!(feature = "embedded-shell"),
        cfg!(windows),
    )
}

/// One variable a caller adds to a command's environment through [`environment_prefix`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvEntry {
    /// `name=value`.
    Set(String, String),
    /// `name=value` followed by the variable's current value, if any, joined with the platform
    /// path-list separator (`;` on Windows, `:` elsewhere).
    Prepend(String, String),
}

/// `command` preceded by statements that add `entries` to its environment, in the syntax of the
/// shell this workspace runs commands with: POSIX `export` for bash and the built-in shell,
/// `$env:` assignments for PowerShell. Dial rebuilds a command's environment from an allowlist, so
/// the shell line is the only place an extra variable can enter without changing the tool schema.
pub fn environment_prefix(
    ws: &Workspace,
    entries: &[EnvEntry],
    command: &str,
) -> Result<String, String> {
    Ok(render_environment(&runner_for(ws)?, entries, command))
}

fn render_environment(runner: &Runner, entries: &[EnvEntry], command: &str) -> String {
    let separator = if cfg!(windows) { ';' } else { ':' };
    if *runner == Runner::PowerShell {
        let quote = |text: &str| format!("'{}'", text.replace('\'', "''"));
        let statements: Vec<String> = entries
            .iter()
            .map(|entry| match entry {
                EnvEntry::Set(name, value) => format!("$env:{name} = {}", quote(value)),
                EnvEntry::Prepend(name, value) => format!(
                    "$env:{name} = {} + $(if ($env:{name}) {{ '{separator}' + $env:{name} }} else {{ '' }})",
                    quote(value)
                ),
            })
            .collect();
        return format!("{}\n{command}", statements.join("; "));
    }
    let quote = |text: &str| format!("'{}'", text.replace('\'', r"'\''"));
    let assignments: Vec<String> = entries
        .iter()
        .map(|entry| match entry {
            EnvEntry::Set(name, value) => format!("{name}={}", quote(value)),
            EnvEntry::Prepend(name, value) => {
                format!("{name}={}\"${{{name}:+{separator}${name}}}\"", quote(value))
            }
        })
        .collect();
    format!("export {}\n{command}", assignments.join(" "))
}

/// The bash `auto` and `system` use: `/bin/bash` on Unix; on Windows Git for Windows' `bash.exe`
/// from its standard install folders or PATH. WSL's `bash.exe` launcher is not Git Bash and is
/// never returned.
fn find_system_bash() -> Option<PathBuf> {
    if !cfg!(windows) {
        let bash = Path::new("/bin/bash");
        return bash.is_file().then(|| bash.to_path_buf());
    }
    let mut bin_dirs = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(dir) = std::env::var_os(var) {
            bin_dirs.push(PathBuf::from(dir).join("Git").join("bin"));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        bin_dirs.push(
            PathBuf::from(local)
                .join("Programs")
                .join("Git")
                .join("bin"),
        );
    }
    if let Some(path) = std::env::var_os("PATH") {
        bin_dirs.extend(std::env::split_paths(&path));
    }
    git_for_windows_bash(bin_dirs)
}

/// The first `bin` folder holding `bash.exe` whose Git installation (its parent) also has
/// `cmd\git.exe`. That pair identifies Git for Windows and rejects WSL's launcher.
fn git_for_windows_bash(bin_dirs: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    bin_dirs.into_iter().find_map(|bin| {
        let bash = bin.join("bash.exe");
        let git = bin.parent()?.join("cmd").join("git.exe");
        (bash.is_file() && git.is_file()).then_some(bash)
    })
}

/// Windows PowerShell running `script`, exiting with the last native command's failure status.
fn powershell_command(script: &str) -> Result<std::process::Command, String> {
    let system_root = std::env::var_os("SystemRoot").ok_or("SystemRoot is unavailable")?;
    let powershell = Path::new(&system_root)
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    let command = format!(
        "$global:LASTEXITCODE = 0; {script}; if ($LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}"
    );
    let mut spawn = std::process::Command::new(powershell);
    spawn
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"])
        .arg(command);
    Ok(spawn)
}

/// A command that runs a user-written script outside the `bash` tool, such as a `/loop --while`
/// condition: `sh -c` on Unix. Windows has no `sh`, so it uses Git for Windows' bash when installed
/// and otherwise Windows PowerShell, the `bash` tool's `auto` order without the built-in shell.
/// Environment, stdio and process ownership belong to the caller.
pub fn host_script_command(script: &str) -> Result<std::process::Command, String> {
    if !cfg!(windows) {
        let mut command = std::process::Command::new("sh");
        command.args(["-c", script]);
        return Ok(command);
    }
    match find_system_bash() {
        Some(bash) => {
            let mut command = std::process::Command::new(bash);
            command.args(["-c", script]);
            Ok(command)
        }
        None => powershell_command(script),
    }
}

struct ShellCommand {
    spawn: std::process::Command,
    diagnostics: LaunchDiagnostics,
}

/// Initial resolution only: a script can subsequently change its own PATH.
#[derive(Debug, Clone, Copy)]
struct LaunchDiagnostics {
    backend: &'static str,
    python3_source: &'static str,
}

impl LaunchDiagnostics {
    fn data(self) -> Value {
        serde_json::json!({"shell_backend": self.backend, "python3_source": self.python3_source})
    }
}

/// Writes `script` for the built-in shell and returns the host program and its arguments.
fn embedded_invocation(
    scratch: &Path,
    script: &str,
    state: Option<&Path>,
) -> Result<(String, Vec<String>), String> {
    let (program, mut args) = crate::embedded_shell::invocation(scratch, script)
        .map_err(|e| format!("preparing the built-in shell: {e}"))?;
    let prepared = (|| {
        if let Some(state) = state {
            args.push(
                state
                    .to_str()
                    .ok_or("shell state path is not UTF-8")?
                    .to_owned(),
            );
        }
        Ok::<_, String>(
            program
                .to_str()
                .ok_or("Dial executable path is not UTF-8")?
                .to_owned(),
        )
    })();
    match prepared {
        Ok(program) => Ok((program, args)),
        Err(error) => {
            crate::embedded_shell::discard_script(&args);
            Err(error)
        }
    }
}

/// Refuses Windows sandbox settings the Low-integrity backend cannot enforce.
#[cfg(windows)]
pub(in crate::tools) fn windows_enforceable(ws: &Workspace) -> Result<(), String> {
    if ws.network_rules().is_some() {
        return Err("sandbox.network_allow and sandbox.network_deny cannot be enforced on Windows; clear them or set sandbox.mode = \"off\"".into());
    }
    Ok(())
}

/// `program args…` under the workspace's Windows sandbox. The Low-integrity launcher rebuilds
/// the allowlisted environment and TEMP itself.
#[cfg(windows)]
pub(in crate::tools) fn windows_sandboxed(
    ws: &Workspace,
    program: &str,
    args: &[String],
) -> Result<std::process::Command, String> {
    windows_enforceable(ws)?;
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    ws.sandbox
        .clone()
        .unwrap_or_else(super::sandbox::Sandbox::detect)
        .command_with_policy(&ws.root, &ws.sandbox_policy(), program, &arg_refs)
}

/// Background PTYs alone retain a new private terminal session through the sandbox.
pub(in crate::tools) fn shell_command_mode(
    ws: &Workspace,
    script: &str,
    cwd: &Path,
    owned_terminal: Option<i32>,
) -> Result<std::process::Command, String> {
    shell_command_with_state(ws, script, cwd, owned_terminal, None, false, None)
        .map(|command| command.spawn)
}

/// Command that runs `script` in `ws`'s root through the workspace's configured shell backend (the
/// embedded engine by default) and sandbox. It serves callers outside a tool turn, such as learning
/// verifiers and autoresearch benchmarks. The caller owns stdio, capture and the exit-status verdict;
/// an `Err` means the command could not be built, not that the script failed.
pub fn verifier_command(ws: &Workspace, script: &str) -> Result<std::process::Command, String> {
    if let Some(refusal) = super::cargo_target::preflight(ws, script) {
        return Err(refusal.text);
    }
    shell_command_mode(ws, script, ws.root(), None)
}
fn shell_command_with_state(
    ws: &Workspace,
    script: &str,
    cwd: &Path,
    owned_terminal: Option<i32>,
    state: Option<&Path>,
    fork_fence: bool,
    bundle: Option<&crate::setup::deps::bundled_python::Runtime>,
) -> Result<ShellCommand, String> {
    let runner = runner_for(ws)?;
    let backend = match &runner {
        Runner::Bash(_) => "system",
        Runner::PowerShell => "powershell",
        Runner::Embedded => "embedded",
    };
    #[cfg(not(windows))]
    let strict = !ws.unsandboxed && matches!(ws.policy, None | Some(Policy::Strict { .. }));
    #[cfg(not(windows))]
    let shell_path = if strict {
        Some(std::ffi::OsString::from(bash_path_for(ws)))
    } else {
        std::env::var_os("PATH")
    };
    #[cfg(windows)]
    let shell_path = std::env::var_os("PATH");
    // Fenced eval carries its own exact interpreter, never a shell fallback.
    let python = if bundle.is_none() && !fork_fence {
        bundled_path::fallback(ws, shell_path.as_deref())
    } else {
        None
    };
    let diagnostics = LaunchDiagnostics {
        backend,
        python3_source: if python.is_some() {
            "bundled"
        } else if bundle.is_some() || fork_fence {
            "fenced"
        } else if bundled_path::resolves(ws, shell_path.as_deref(), "python3") {
            "path"
        } else {
            "unavailable"
        },
    };
    let scratch = ws.root.join(SCRATCH_DIR);
    fs::create_dir_all(&scratch).map_err(|e| format!("creating scratch directory: {e}"))?;
    #[cfg(target_os = "linux")]
    let entered;
    #[cfg(target_os = "linux")]
    let script = if !ws.unsandboxed && cwd != ws.root.as_path() {
        // bubblewrap starts scripts in the workspace root, not the requested cwd.
        let cwd_str = cwd.to_str().ok_or("working directory is not UTF-8")?;
        entered = format!(
            "cd {} || exit 1\n{script}",
            crate::tools::exec::kernel::shell_quote(cwd_str)
        );
        entered.as_str()
    } else {
        script
    };
    #[cfg(windows)]
    {
        if !ws.unsandboxed {
            windows_enforceable(ws)?;
        }
        if owned_terminal.is_some() {
            return Err("Windows PTY commands require the ConPTY process interface".into());
        }
        let mut spawn = match runner {
            Runner::Bash(bash) => {
                let mut spawn = std::process::Command::new(bash);
                spawn.args(["-c", &missing_program::decorate(script)]);
                spawn
            }
            Runner::Embedded => {
                let (program, args) = embedded_invocation(&scratch, script, state)?;
                let mut spawn = std::process::Command::new(program);
                spawn.args(args);
                spawn
            }
            Runner::PowerShell => powershell_command(script)?,
        };
        let mut spawn = if ws.unsandboxed {
            inherit_allowed_env(&mut spawn);
            spawn
        } else {
            let args: Vec<String> = spawn
                .get_args()
                .map(|arg| arg.to_str().map(str::to_owned))
                .collect::<Option<_>>()
                .ok_or("command arguments are not UTF-8")?;
            let built = spawn
                .get_program()
                .to_str()
                .ok_or_else(|| "shell path is not UTF-8".to_string())
                .and_then(|program| windows_sandboxed(ws, program, &args));
            match built {
                Ok(sandboxed) => sandboxed,
                Err(error) => {
                    crate::embedded_shell::discard_script(&args);
                    return Err(error);
                }
            }
        };
        if let Some((_, path)) = python {
            spawn.env("PATH", path);
        }
        crate::tools::exec::cargo_target::apply(&mut spawn, ws.cargo_target_dir());
        spawn
            .current_dir(cwd)
            .env("TEMP", &scratch)
            .env("TMP", &scratch)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never");
        Ok(ShellCommand { spawn, diagnostics })
    }
    #[cfg(not(windows))]
    {
        let root = ws.root.to_str().ok_or("workspace path is not UTF-8")?;
        let cwd_str = cwd.to_str().ok_or("working directory is not UTF-8")?;
        let scratch_str = scratch
            .to_str()
            .ok_or("scratch path is not UTF-8")?
            .to_owned();
        let bundle = bundle.or(python.as_ref().map(|(runtime, _)| *runtime));
        let (program, args) = match runner {
            Runner::Bash(bash) => {
                (
                    bash.to_str().ok_or("bash path is not UTF-8")?.to_owned(),
                    // Missing-program hints are for model commands. A fenced launch script is
                    // controller-owned, and the hint prelude forks (`$(…)` on Bash 3), which the
                    // macOS in-profile fork fence refuses before the interpreter is exec'd.
                    vec![
                        "-c".to_owned(),
                        if fork_fence {
                            script.to_owned()
                        } else {
                            missing_program::decorate(script)
                        },
                    ],
                )
            }
            Runner::Embedded => embedded_invocation(&scratch, script, state)?,
            Runner::PowerShell => return Err("PowerShell is only available on Windows".into()),
        };
        let mut spawn;
        if ws.unsandboxed {
            spawn = std::process::Command::new(&program);
            spawn.args(&args);
            inherit_allowed_env(&mut spawn);
            spawn
                .env("TMPDIR", &scratch_str)
                .env("PAGER", "cat")
                .env("GIT_PAGER", "cat");
            #[cfg(target_os = "linux")]
            if fork_fence {
                super::sandbox::fork_fence::direct(&mut spawn)?;
            }
        } else {
            let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let sandbox = ws.sandbox.clone().unwrap_or_else(Sandbox::detect);
            let policy = ws.sandbox_policy();
            let network = match &policy {
                Policy::Strict { allow_network, .. } | Policy::Dev { allow_network, .. } => {
                    *allow_network
                }
            };
            let proxy = match ws.network_proxy() {
                Ok(proxy) => proxy.filter(|_| network),
                Err(error) => {
                    crate::embedded_shell::discard_script(&args);
                    return Err(error);
                }
            };
            let built = sandbox.command_routed(
                &ws.root,
                &policy,
                proxy.as_deref(),
                &program,
                &arg_refs,
                super::sandbox::CommandMode {
                    owned_terminal,
                    fork_fence,
                    bundle,
                },
            );
            spawn = match built {
                Ok(spawn) => spawn,
                Err(error) => {
                    crate::embedded_shell::discard_script(&args);
                    return Err(error);
                }
            };
            if strict {
                spawn
                    .env_clear()
                    .env("PATH", shell_path.as_deref().unwrap_or_default())
                    .env("HOME", root)
                    .env("TMPDIR", &scratch_str)
                    .env("PWD", cwd_str)
                    .env("SHELL", "/bin/bash")
                    .env("LANG", "en_US.UTF-8");
                if Path::new(CLT_DIR).is_dir() {
                    spawn.env("DEVELOPER_DIR", CLT_DIR);
                }
            } else {
                spawn.env("PAGER", "cat").env("GIT_PAGER", "cat");
            }
            // After the environment is final, so no inherited proxy setting can bypass it.
            if let Some(proxy) = &proxy {
                spawn.envs(crate::tools::exec::sandbox::netproxy::client_env(
                    proxy.client_port(),
                ));
            }
        }
        if let Some((_, path)) = &python {
            spawn.env("PATH", path);
        }
        crate::tools::exec::cargo_target::apply(&mut spawn, ws.cargo_target_dir());
        spawn
            .current_dir(cwd)
            .env("TERM", "dumb")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never")
            .env("GIT_ASKPASS", "/usr/bin/false")
            .env("SSH_ASKPASS", "/usr/bin/false");
        Ok(ShellCommand { spawn, diagnostics })
    }
}

/// Refusal text for an unjoined `nohup`/`setsid` `&` launch in an unattended Bash session
/// without job control. When an external container owns service cleanup, `nohup ... &` alone
/// still dies with the foreground process group, so point to `setsid` rather than steering away
/// from it.
fn unjoined_detach_refusal(external_owner: bool) -> &'static str {
    if external_owner {
        "Command not started: `nohup ... &` alone is killed when Dial reaps the foreground process group. For a service that must outlive this session, run setup separately and launch it with `setsid <cmd> >log 2>&1 </dev/null &`; for a session-only service, use shell background:true."
    } else {
        "Command not started: a detached '&' launch may be killed on shell exit or escape session cleanup. Run setup separately, then the service command alone without nohup, setsid or '&' using shell background:true for this session."
    }
}

mod bundled_path;
mod missing_program;
mod output_focus;
pub mod saved_script;
mod trace;

#[cfg(test)]
mod backend_tests;

#[cfg(all(test, unix))]
pub(super) mod tests;

#[cfg(all(test, unix))]
mod drain_tests;
