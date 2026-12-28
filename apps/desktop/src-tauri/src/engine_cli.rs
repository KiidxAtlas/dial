//! Engine features that have no RPC yet, reached by running `dial` subcommands: the capability
//! doctor, stored provider accounts, and putting the engine on the terminal's PATH.
//!
//! Each call runs one fixed subcommand with validated arguments, normally with a time limit;
//! nothing here needs an open project. Text output is parsed into structures the UI draws; lines that do not
//! parse are kept as notes rather than dropped.

use crate::updates::{RunOutput, last_lines, run_bounded};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

mod relay;
pub use relay::{RelayManager, RelayStatus};

#[cfg(test)]
mod tests;
const LIST_TIMEOUT: Duration = Duration::from_secs(60);
/// Installing a language server or runtime downloads and may build.
const FIX_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const OUTPUT_TAIL: usize = 6000;

/// One optional capability from `dial doctor --all`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capability {
    /// The id `dial doctor --fix` takes; empty for installed ones in legacy text output.
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub installed: bool,
    /// The engine's name for its state; absent for older engines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// False when this computer cannot run it; absent for older engines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported: Option<bool>,
    /// Where it was found, for installed ones.
    #[serde(default)]
    pub path: Option<String>,
    /// Empty when automatic setup is available, absent for older engines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_blocker: Option<String>,
    /// Whether [`use_executable`] accepts it; false for older engines.
    #[serde(default)]
    pub takes_executable: bool,
    /// The existing executable the user chose, whether or not it still runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_executable: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorReport {
    #[serde(default)]
    pub capabilities: Vec<Capability>,
    /// Everything after the capability lists (memory backends and the like), as printed.
    #[serde(default)]
    pub notes: Vec<String>,
    /// Debuggers for the open project's languages; empty for older engines.
    #[serde(default)]
    pub debuggers: Vec<ProjectDebugger>,
}

/// Whether one language in the project can be debugged, and the one next step if not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDebugger {
    pub adapter: String,
    pub file_types: Vec<String>,
    pub installed: bool,
    /// The capability that sets it up, when Dial has one.
    #[serde(default)]
    pub setup_id: Option<String>,
    #[serde(default)]
    pub fix: String,
}

/// Ids are command names: `gopls`, `vscode-html-language-server`, `helm_ls`.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Doctor also accepts a validated Ollama model name under the explicit embedding setup prefix.
fn valid_doctor_id(id: &str) -> bool {
    valid_id(id)
        || id.strip_prefix("embeddings:").is_some_and(|model| {
            !model.is_empty()
                && model.len() <= 128
                && !model.starts_with('-')
                && model.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/' | b':')
                })
        })
}

/// Split a doctor row at its column gap (two or more spaces).
fn columns(row: &str) -> (&str, &str) {
    match row.find("  ") {
        Some(at) => (row[..at].trim(), row[at..].trim()),
        None => (row.trim(), ""),
    }
}

/// Parse the text of `dial doctor --all`.
pub fn parse_doctor(text: &str) -> DoctorReport {
    let mut report = DoctorReport::default();
    let mut in_lists = true;
    for line in text.lines() {
        let trimmed = line.trim();
        if in_lists {
            if let Some(row) = trimmed.strip_prefix('✓') {
                let (name, path) = columns(row.trim_start());
                report.capabilities.push(Capability {
                    id: String::new(),
                    name: name.to_owned(),
                    installed: true,
                    supported: None,
                    takes_executable: false,
                    chosen_executable: None,
                    status: None,
                    path: (!path.is_empty()).then(|| path.to_owned()),
                    setup_blocker: None,
                });
                continue;
            }
            if let Some(row) = trimmed.strip_prefix('·') {
                let (name, command) = columns(row.trim_start());
                let id = command
                    .rsplit_once("--fix ")
                    .map_or("", |(_, id)| id.trim());
                if valid_id(id) {
                    report.capabilities.push(Capability {
                        id: id.to_owned(),
                        name: name.to_owned(),
                        installed: false,
                        supported: None,
                        takes_executable: false,
                        chosen_executable: None,
                        status: None,
                        path: None,
                        setup_blocker: None,
                    });
                    continue;
                }
            }
            if trimmed.is_empty()
                || trimmed.starts_with("Installed (")
                || trimmed.starts_with("Not installed (")
            {
                continue;
            }
            in_lists = false;
        }
        report.notes.push(line.trim_end().to_owned());
    }
    while report.notes.last().is_some_and(|l| l.is_empty()) {
        report.notes.pop();
    }
    report
}

fn failed(output: &RunOutput, what: &str) -> String {
    let text = last_lines(
        &format!("{}\n{}", output.stdout.trim(), output.stderr.trim()),
        OUTPUT_TAIL,
    );
    if text.is_empty() {
        format!("{what} failed")
    } else {
        text
    }
}

fn dial(program: &Path, cwd: Option<&Path>) -> Command {
    let mut command = Command::new(program);
    crate::launcher::apply_shell_env(&mut command);
    if let Some(cwd) = cwd.filter(|p| p.is_dir()) {
        command.current_dir(cwd);
    }
    command
}

/// Parse the structured JSON output of `dial doctor --all --json`.
pub fn parse_doctor_json(text: &str) -> Result<DoctorReport, serde_json::Error> {
    serde_json::from_str(text)
}

/// Whether `output` failed because an older engine rejected the `--json` flag itself.
/// Only then is it safe to retry without `--json`; genuine runtime failures must not
/// re-execute commands like `commit` or `share`.
fn rejects_json_flag(output: &RunOutput) -> bool {
    if output.success {
        return false;
    }
    let text = format!("{}\n{}", output.stderr, output.stdout).to_ascii_lowercase();
    text.contains("--json")
        && (text.contains("unexpected argument")
            || text.contains("unrecognized option")
            || text.contains("unknown option")
            || text.contains("unknown flag")
            || text.contains("found argument")
            || text.contains("wasn't expected"))
}

/// `dial doctor --all --json`, falling back to legacy text parsing for older engines.
pub fn doctor(program: &Path, cwd: Option<&Path>) -> Result<DoctorReport, String> {
    let json_output = run_bounded(
        dial(program, cwd).args(["doctor", "--all", "--json"]),
        LIST_TIMEOUT,
    )?;
    if json_output.success {
        return Ok(parse_doctor_json(&json_output.stdout)
            .unwrap_or_else(|_| parse_doctor(&json_output.stdout)));
    }
    if !rejects_json_flag(&json_output) {
        return Err(failed(&json_output, "dial doctor"));
    }
    let output = run_bounded(dial(program, cwd).args(["doctor", "--all"]), LIST_TIMEOUT)?;
    if !output.success {
        return Err(failed(&output, "dial doctor"));
    }
    Ok(parse_doctor(&output.stdout))
}

/// A commit message `dial commit --dry-run` wrote for the staged changes; nothing is committed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommitPreview {
    pub message: String,
    /// The engine's validation warning about the message, if any.
    pub warning: Option<String>,
}

/// Model calls can take a while; a dry run never commits, so a slow one is only a wait.
const COMMIT_PREVIEW_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// `dial commit --dry-run` in the project: the engine's AI message for what is staged.
/// Tries `--json` first and falls back to legacy stdout parsing for older engines.
pub fn commit_message(program: &Path, cwd: &Path) -> Result<CommitPreview, String> {
    let json_out = run_bounded(
        dial(program, Some(cwd)).args(["commit", "--dry-run", "--no-changelog", "--json"]),
        COMMIT_PREVIEW_TIMEOUT,
    )?;
    if json_out.success {
        return match parse_commit_preview_json(&json_out.stdout) {
            Ok(preview) => preview,
            Err(_) => parse_commit_preview(&json_out.stdout),
        };
    }
    if !rejects_json_flag(&json_out) {
        return Err(failed(&json_out, "dial commit --dry-run"));
    }
    let output = run_bounded(
        dial(program, Some(cwd)).args(["commit", "--dry-run", "--no-changelog"]),
        COMMIT_PREVIEW_TIMEOUT,
    )?;
    if !output.success {
        return Err(failed(&output, "dial commit --dry-run"));
    }
    parse_commit_preview(&output.stdout)
}

/// Parse structured JSON from `dial commit --dry-run --json`.
pub fn parse_commit_preview_json(
    stdout: &str,
) -> Result<Result<CommitPreview, String>, serde_json::Error> {
    #[derive(serde::Deserialize)]
    struct WireCommit {
        kind: String,
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        warning: Option<String>,
    }
    let wire: WireCommit = serde_json::from_str(stdout.trim())?;
    Ok(match wire.kind.as_str() {
        "dry_run" => {
            let message = wire.message.unwrap_or_default().trim().to_owned();
            if message.is_empty() {
                Err("Dial wrote no commit message".into())
            } else {
                Ok(CommitPreview {
                    message,
                    warning: wire
                        .warning
                        .map(|w| w.trim().to_owned())
                        .filter(|w| !w.is_empty()),
                })
            }
        }
        "nothing_to_commit" | "would_push" => Err("There are no changes to describe".into()),
        _ => Err("Dial wrote no commit message".into()),
    })
}

/// The message in `dial commit --dry-run` output (`Dry run. Message:` then the message, then an
/// optional blank line and `Warning: …`).
pub fn parse_commit_preview(stdout: &str) -> Result<CommitPreview, String> {
    const HEAD: &str = "Dry run. Message:\n";
    let Some(at) = stdout.find(HEAD) else {
        let said = stdout.trim();
        return Err(
            if said.starts_with("Dry run. No changes") || said.starts_with("No changes") {
                "There are no changes to describe".to_owned()
            } else if said.is_empty() {
                "Dial wrote no commit message".to_owned()
            } else {
                last_lines(said, OUTPUT_TAIL)
            },
        );
    };
    let rest = stdout[at + HEAD.len()..].trim_end();
    let (message, warning) = match rest.rfind("\n\nWarning: ") {
        Some(split) => (
            &rest[..split],
            Some(rest[split + "\n\nWarning: ".len()..].trim().to_owned()),
        ),
        None => (rest, None),
    };
    let message = message.trim().to_owned();
    if message.is_empty() {
        return Err("Dial wrote no commit message".into());
    }
    Ok(CommitPreview { message, warning })
}

/// `dial doctor --fix <id>`: the preview of what would run, or with `apply` the install itself.
/// Returns what it printed.
pub fn doctor_fix(
    program: &Path,
    cwd: Option<&Path>,
    id: &str,
    apply: bool,
    progress: crate::updates::Progress,
    cancel: Option<&AtomicBool>,
) -> Result<String, String> {
    if !valid_doctor_id(id) {
        return Err(format!("`{id}` is not a capability id"));
    }
    let mut command = dial(program, cwd);
    command.args(["doctor", "--fix", id]);
    if apply {
        command.arg("--yes");
    }
    let output = if apply {
        // A multi-gigabyte weight pull can easily outlast the runtime install deadline.
        let timeout = if id == "muse-glimmer" {
            Duration::MAX
        } else {
            FIX_TIMEOUT
        };
        crate::updates::run_install(&mut command, timeout, progress, cancel).map_err(|error| {
            // Its downloader shares the engine's process group, so it was stopped too.
            if id == "muse-glimmer" && error == crate::setups::STOPPED {
                crate::setups::CANCELLED.into()
            } else {
                error
            }
        })?
    } else {
        run_bounded(&mut command, LIST_TIMEOUT)?
    };
    if !output.success {
        return Err(failed(&output, "dial doctor --fix"));
    }
    Ok(last_lines(
        &format!("{}\n{}", output.stdout.trim(), output.stderr.trim()),
        OUTPUT_TAIL,
    ))
}

/// `dial doctor --fix <id> --use <path>`: check an existing local model server and use it in every
/// project, or without a path go back to finding or installing one. Returns what it printed.
pub fn use_executable(
    program: &Path,
    cwd: Option<&Path>,
    id: &str,
    path: Option<&Path>,
) -> Result<String, String> {
    if !valid_id(id) {
        return Err(format!("`{id}` is not a capability id"));
    }
    let mut command = dial(program, cwd);
    command.args(["doctor", "--fix", id]);
    match path {
        Some(path) if path.is_absolute() => command.arg("--use").arg(path),
        Some(_) => return Err("Choose the executable by its full path".into()),
        None => command.arg("--use-default"),
    };
    let output = run_bounded(&mut command, LIST_TIMEOUT)?;
    if !output.success {
        return Err(failed(&output, "dial doctor --use"));
    }
    Ok(last_lines(output.stdout.trim(), OUTPUT_TAIL))
}

pub fn voice_setup(
    program: &Path,
    cwd: &Path,
    home: Option<&Path>,
    kind: &str,
    choice: Option<&str>,
    mut progress: impl FnMut(serde_json::Value),
) -> Result<serde_json::Value, String> {
    let piper_model = choice.is_some_and(|id| {
        id.strip_prefix("piper:").is_some_and(|name| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
        })
    });
    if !matches!(
        (kind, choice),
        (
            "microphone" | "wake",
            None | Some("enable" | "whisper-cpp" | "mlx-whisper")
        ) | ("speaker", None | Some("kokoro" | "piper" | "espeak"))
    ) && !(kind == "speaker" && piper_model)
    {
        return Err("Unknown voice setup choice".into());
    }
    let id = match choice {
        Some(choice) => format!("desktop-voice-{kind}:{choice}"),
        None => format!("desktop-voice-{kind}"),
    };
    let mut command = dial(program, Some(cwd));
    if let Some(home) = home {
        command.env("DIAL_HOME", home);
    }
    command.args(["doctor", "--fix", &id]);
    if choice.is_some() {
        command.arg("--yes");
    }
    let mut downloading = false;
    let output = crate::updates::run_bounded_with_progress(
        &mut command,
        if choice.is_some() {
            FIX_TIMEOUT
        } else {
            LIST_TIMEOUT
        },
        |line| {
            // Only forward the model transfer, never installer logs or paths. The
            // small JSON sidecar rounds to zero MB in the engine's byte reports.
            if piper_model && line.starts_with("Downloading the Piper voice:") {
                downloading = true;
            } else if downloading && line == "Verifying the Piper voice" {
                downloading = false;
                progress(serde_json::Value::Null);
            } else if downloading
                && let Some((done, total)) = line
                    .strip_prefix("downloaded ")
                    .and_then(|s| s.strip_suffix(" MB"))
                    .and_then(|s| s.split_once(" of "))
                && let (Ok(done), Ok(total)) = (done.parse::<u64>(), total.parse::<u64>())
                && total > 0
                && done <= total
            {
                progress(serde_json::json!({"done": done, "total": total}));
            }
        },
    )?;
    let report: Option<serde_json::Value> = serde_json::from_str(&output.stdout).ok();
    if let Some(error) = report.as_ref().and_then(|report| report["error"].as_str()) {
        return Err(error.to_owned());
    }
    if !output.success {
        return Err(failed(&output, "Voice setup"));
    }
    report.ok_or_else(|| "This Dial engine doesn't support in-context voice setup. Update the engine and try again.".into())
}

/// One stored sign-in of an OAuth provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    /// What `select` and `remove` take.
    pub key: String,
    /// The rest of the line (a name or address), when the engine prints one.
    pub detail: String,
    pub active: bool,
}

#[derive(Deserialize)]
struct JsonAccount {
    key: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    active: bool,
    #[serde(default)]
    cooling: bool,
}

/// Parse structured accounts from `dial auth accounts <provider> list --json` or the
/// `auth_accounts` RPC method. Engines answer with `{"provider": …, "accounts": [...]}`;
/// older ones printed the bare array, which is still accepted.
pub fn parse_accounts_json(text: &str) -> Result<Vec<Account>, serde_json::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Listing {
        Envelope { accounts: Vec<JsonAccount> },
        Bare(Vec<JsonAccount>),
    }
    let raw = match serde_json::from_str(text)? {
        Listing::Envelope { accounts } | Listing::Bare(accounts) => accounts,
    };
    Ok(raw
        .into_iter()
        .map(|row| {
            let label = row.label.trim();
            let detail = match (label.is_empty(), row.cooling) {
                (false, true) => format!("{label} (cooling down)"),
                (true, true) => "(cooling down)".to_owned(),
                (_, false) => label.to_owned(),
            };
            Account {
                key: row.key,
                detail,
                active: row.active,
            }
        })
        .collect())
}

/// Parse `dial auth accounts <provider> list`: one account per line, the active one marked `*`.
/// A line without a key-like first word (a "no stored accounts" sentence) is not an account.
pub fn parse_accounts(text: &str) -> Vec<Account> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            let (active, rest) = match line.strip_prefix('*') {
                Some(rest) => (true, rest.trim_start()),
                None => (false, line),
            };
            let (key, detail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            if key.is_empty()
                || line.to_ascii_lowercase().starts_with("no stored")
                || key.ends_with(':')
            {
                return None;
            }
            Some(Account {
                key: key.to_owned(),
                detail: detail.trim().to_owned(),
                active,
            })
        })
        .collect()
}

/// What to do with a provider's stored accounts.
pub enum AccountAction<'a> {
    List,
    Select(&'a str),
    Remove(&'a str),
}

/// `dial auth accounts <provider> [list|select|remove]`; always answers with the list afterwards.
pub fn accounts(
    program: &Path,
    cwd: Option<&Path>,
    provider: &str,
    action: AccountAction,
) -> Result<Vec<Account>, String> {
    if !valid_id(provider) {
        return Err(format!("`{provider}` is not a provider id"));
    }
    let run = |args: &[&str]| -> Result<RunOutput, String> {
        let mut command = dial(program, cwd);
        command.args(["auth", "accounts", provider]).args(args);
        let output = run_bounded(&mut command, LIST_TIMEOUT)?;
        if output.success {
            Ok(output)
        } else {
            Err(failed(&output, "dial auth accounts"))
        }
    };
    match action {
        AccountAction::List => {}
        AccountAction::Select(key) | AccountAction::Remove(key)
            if key.is_empty() || key.starts_with('-') =>
        {
            return Err("Choose an account first".into());
        }
        AccountAction::Select(key) => drop(run(&["select", key])?),
        AccountAction::Remove(key) => drop(run(&["remove", key])?),
    }
    let mut json_cmd = dial(program, cwd);
    json_cmd.args(["auth", "accounts", provider, "list", "--json"]);
    let json_out = run_bounded(&mut json_cmd, LIST_TIMEOUT)?;
    if json_out.success {
        // Structured output must parse as structure: reading JSON line by line turned every
        // brace into a stored "account" that could be selected or removed.
        let text = json_out.stdout.trim_start();
        if text.starts_with('{') || text.starts_with('[') {
            return parse_accounts_json(text)
                .map_err(|error| format!("dial auth accounts returned unreadable JSON: {error}"));
        }
        return Ok(parse_accounts(&json_out.stdout));
    }
    if !rejects_json_flag(&json_out) {
        return Err(failed(&json_out, "dial auth accounts"));
    }
    Ok(parse_accounts(&run(&["list"])?.stdout))
}

// ── `dial` in the terminal ───────────────────────────────────────────────────

/// Whether typing `dial` in a terminal reaches the engine Desktop uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliLink {
    /// The engine Desktop runs.
    pub engine: PathBuf,
    /// Where the command would be (or is) placed.
    pub link: PathBuf,
    /// `link` already runs `engine`.
    pub linked: bool,
    /// Only Desktop's complete, unmodified shim can be updated or removed.
    pub managed: bool,
    /// `link`'s folder is on this process's PATH (which includes the login shell's).
    pub on_path: bool,
    /// A different `dial` the terminal finds first, if any.
    pub other: Option<PathBuf>,
    /// Something that is not Desktop's link already sits at `link`; it is never replaced.
    pub blocked: bool,
    /// How new terminals get `link`'s folder on PATH, where Desktop can arrange that.
    pub shell: Option<ShellPath>,
}

const CMD_PREFIX: &[u8] =
    b"@rem Dial Desktop command-line link\r\n@setlocal DisableDelayedExpansion\r\n@\"";
const LEGACY_CMD_PREFIX: &[u8] = b"@rem Dial Desktop command-line link\r\n@\"";
const CMD_SUFFIX: &[u8] = b"\" %*\r\n";
const SH_PREFIX: &[u8] = b"#!/bin/sh\n# Dial Desktop command-line link\nexec '";
const SH_SUFFIX: &[u8] = b"' \"$@\"\n";

/// Where the terminal command goes: `~/.local/bin/dial`, or on Windows a `dial.cmd` in the
/// per-user WindowsApps folder, which is on PATH by default.
pub fn link_path(os: &str, home: Option<&Path>, local_app_data: Option<&Path>) -> Option<PathBuf> {
    match os {
        "windows" => Some(
            local_app_data
                .filter(|p| p.is_absolute())?
                .join("Microsoft")
                .join("WindowsApps")
                .join("dial.cmd"),
        ),
        _ => Some(home.filter(|p| p.is_absolute())?.join(".local/bin/dial")),
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn is_cmd(link: &Path) -> bool {
    link.extension().is_some_and(|e| e == "cmd")
}

fn shim_text(engine: &Path, cmd: bool) -> Result<Vec<u8>, String> {
    if !engine.is_absolute() {
        return Err("Choose an engine with an absolute path".into());
    }
    if cmd {
        let path = engine
            .to_str()
            .filter(|s| !s.contains(['\r', '\n', '"']))
            .ok_or("The engine path cannot be represented in a command file")?;
        Ok([CMD_PREFIX, path.replace('%', "%%").as_bytes(), CMD_SUFFIX].concat())
    } else {
        let mut text = SH_PREFIX.to_vec();
        // A single-quoted shell word, including literal non-UTF-8 bytes on Unix.
        for &b in engine.as_os_str().as_encoded_bytes() {
            if b == b'\'' {
                text.extend_from_slice(b"'\\''");
            } else {
                text.push(b);
            }
        }
        text.extend_from_slice(SH_SUFFIX);
        Ok(text)
    }
}

/// Parse only the exact two command-file templates and the single quoted POSIX exec word.
/// A copied marker with other commands, even trailing text, is not evidence of ownership.
fn shim_target(text: &[u8], cmd: bool) -> Option<PathBuf> {
    if cmd {
        let body = text.strip_suffix(CMD_SUFFIX)?;
        let (path, legacy) = body
            .strip_prefix(CMD_PREFIX)
            .map(|s| (s, false))
            .or_else(|| body.strip_prefix(LEGACY_CMD_PREFIX).map(|s| (s, true)))?;
        let path = std::str::from_utf8(path).ok()?;
        if path.contains(['\0', '\n', '\r', '"']) {
            return None;
        }
        let decoded = if legacy {
            path.to_owned()
        } else {
            path.replace("%%", "%")
        };
        if !legacy && decoded.replace('%', "%%") != path {
            return None;
        }
        let target = PathBuf::from(decoded);
        return target.is_absolute().then_some(target);
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let mut word = text.strip_prefix(SH_PREFIX)?.strip_suffix(SH_SUFFIX)?;
        if !word.starts_with(b"/") || word.contains(&0) {
            return None;
        }
        let mut path = Vec::new();
        while let Some(at) = word.iter().position(|&b| b == b'\'') {
            path.extend_from_slice(&word[..at]);
            path.push(b'\'');
            word = word[at..].strip_prefix(b"'\\''")?;
        }
        path.extend_from_slice(word);
        Some(std::ffi::OsString::from_vec(path).into())
    }
    #[cfg(not(unix))]
    None
}

#[derive(PartialEq)]
enum LinkEntry {
    Missing,
    Foreign,
    Shim(PathBuf),
}

const MAX_SHIM: u64 = 256 * 1024;

fn possible_shim(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    meta.is_file() && meta.len() <= MAX_SHIM
}

fn read_shim(link: &Path) -> Option<PathBuf> {
    use std::io::Read;
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x00200000;
        open.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    // Inspect the opened object too: the path may have changed since symlink_metadata.
    let file = open.open(link).ok()?;
    if !possible_shim(&file.metadata().ok()?) {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_SHIM + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_SHIM {
        return None;
    }
    shim_target(&bytes, is_cmd(link))
}

fn link_entry(link: &Path) -> LinkEntry {
    let meta = match std::fs::symlink_metadata(link) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return LinkEntry::Missing,
        Ok(meta) => meta,
        Err(_) => return LinkEntry::Foreign,
    };
    // Never follow a symlink (even one pointing at our exact shim), parse a device,
    // or read a standalone engine binary into memory to check its signature.
    if possible_shim(&meta)
        && let Some(target) = read_shim(link)
    {
        return LinkEntry::Shim(target);
    }
    LinkEntry::Foreign
}

fn runs_engine(link: &Path, entry: &LinkEntry, engine: &Path) -> bool {
    same_file(link, engine) || matches!(entry, LinkEntry::Shim(target) if same_file(target, engine))
}

/// The state of the terminal command for `engine`, given the PATH folders in order.
pub fn link_status(engine: &Path, link: &Path, path_dirs: &[PathBuf]) -> CliLink {
    let dir = link.parent().unwrap_or(Path::new(""));
    let entry = link_entry(link);
    let linked = runs_engine(link, &entry, engine);
    let names: &[&str] = if cfg!(windows) {
        &["dial.exe", "dial.cmd"]
    } else {
        &["dial"]
    };
    let first = path_dirs
        .iter()
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .find(|candidate| candidate.is_file());
    let other = first.filter(|found| !runs_engine(found, &link_entry(found), engine));
    CliLink {
        engine: engine.to_owned(),
        link: link.to_owned(),
        linked,
        managed: matches!(entry, LinkEntry::Shim(_)),
        on_path: path_dirs.iter().any(|d| d == dir || same_file(d, dir)),
        other,
        blocked: entry == LinkEntry::Foreign,
        shell: None,
    }
}

/// Point `link` at `engine`. Never replaces a file that is not Desktop's own link.
pub fn link_install(engine: &Path, link: &Path) -> Result<(), String> {
    if !crate::launcher::is_executable(engine) {
        return Err(format!("{} is not an executable file", engine.display()));
    }
    let entry = link_entry(link);
    if entry == LinkEntry::Foreign {
        return Err(format!(
            "{} already exists and is not Desktop’s shim; it was left alone.",
            link.display()
        ));
    }
    if runs_engine(link, &entry, engine) {
        return Ok(());
    }
    let dir = link.parent().ok_or("The link has no folder")?;
    let text = shim_text(engine, is_cmd(link))?;
    let install = || -> std::io::Result<()> {
        use std::io::Write;
        std::fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(&text)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tmp.as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o700))?;
        }
        match entry {
            LinkEntry::Missing => tmp.persist_noclobber(link)?,
            LinkEntry::Shim(_) if link_entry(link) == entry => tmp.persist(link)?,
            _ => {
                return Err(std::io::Error::other(
                    "the terminal command changed during installation",
                ));
            }
        };
        Ok(())
    };
    install().map_err(|e| format!("Could not install {}: {e}", link.display()))
}

/// Legacy Unix symlinks have no ownership marker. Leave them (and their targets) intact.
pub fn link_remove(link: &Path) -> Result<(), String> {
    match link_entry(link) {
        LinkEntry::Missing => Ok(()),
        LinkEntry::Shim(_) => std::fs::remove_file(link)
            .map_err(|e| format!("Could not remove {}: {e}", link.display())),
        LinkEntry::Foreign => Err(format!(
            "{} is not Desktop’s shim, so it was left in place.",
            link.display()
        )),
    }
}

// ── PATH for new terminals ───────────────────────────────────────────────────

/// The shell profile line that puts the link's folder on PATH for new terminals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellPath {
    /// The file a new terminal of the login shell reads.
    pub profile: PathBuf,
    /// The line that adds the folder.
    pub line: String,
    /// `profile` already holds `line`.
    pub present: bool,
}

/// Written above the line, so its origin is clear to whoever reads the profile later.
const PROFILE_MARK: &str = "# Added by Dial Desktop, so `dial` works in a terminal";
const POSIX_LINE: &str = "export PATH=\"$HOME/.local/bin:$PATH\"";
const FISH_LINE: &str = "fish_add_path \"$HOME/.local/bin\"";

/// The profile and line for the login shell `shell` (its path or name).
///
/// `None` on Windows (the link's folder is on PATH there already), for a folder other than
/// `~/.local/bin`, and for a shell whose profile this does not know: those are never edited.
pub fn shell_path(
    os: &str,
    shell: &str,
    home: &Path,
    zdotdir: Option<&Path>,
    dir: &Path,
) -> Option<ShellPath> {
    if os == "windows" || !home.is_absolute() || dir != home.join(".local/bin") {
        return None;
    }
    let (profile, line) = match Path::new(shell).file_name()?.to_str()? {
        "zsh" => (
            zdotdir
                .filter(|dir| dir.is_absolute())
                .unwrap_or(home)
                .join(".zshrc"),
            POSIX_LINE,
        ),
        // A macOS terminal starts a login shell, which reads only the first of these that
        // exists: creating `.bash_profile` beside a `.profile` would hide the latter.
        "bash" if os == "macos" => (
            [".bash_profile", ".bash_login", ".profile"]
                .iter()
                .map(|name| home.join(name))
                .find(|file| file.is_file())
                .unwrap_or_else(|| home.join(".bash_profile")),
            POSIX_LINE,
        ),
        "bash" => (home.join(".bashrc"), POSIX_LINE),
        "fish" => (home.join(".config/fish/config.fish"), FISH_LINE),
        "sh" | "dash" | "ksh" => (home.join(".profile"), POSIX_LINE),
        _ => return None,
    };
    let present = std::fs::read_to_string(&profile)
        .is_ok_and(|text| text.lines().any(|existing| existing.trim() == line));
    Some(ShellPath {
        profile,
        line: line.to_owned(),
        present,
    })
}

/// Append `setup.line` to its profile unless it is there already. Existing content is never
/// rewritten: the line is added at the end, after a comment naming Dial Desktop.
pub fn shell_path_add(setup: &ShellPath) -> Result<(), String> {
    use std::io::Write;
    let profile = &setup.profile;
    let existing = match std::fs::read(profile) {
        Ok(bytes) => String::from_utf8(bytes)
            .map_err(|_| format!("{} is not text, so it was left alone", profile.display()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("Could not read {}: {error}", profile.display())),
    };
    if existing.lines().any(|line| line.trim() == setup.line) {
        return Ok(());
    }
    if let Some(dir) = profile.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    }
    let gap = match existing.as_str() {
        "" => "",
        text if text.ends_with('\n') => "\n",
        _ => "\n\n",
    };
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(profile)
        .map_err(|e| format!("Could not open {}: {e}", profile.display()))?;
    file.write_all(format!("{gap}{PROFILE_MARK}\n{}\n", setup.line).as_bytes())
        .map_err(|e| format!("Could not write {}: {e}", profile.display()))
}

// ── JSON reports ─────────────────────────────────────────────────────────────

const APPLY_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// The arguments of one fixed maintenance subcommand, and whether it changes anything.
/// `target` is a process id for the `ps` actions.
pub fn report_args(
    kind: &str,
    apply: bool,
    target: Option<&str>,
) -> Result<(Vec<String>, bool), String> {
    let pid = || -> Result<String, String> {
        target
            .filter(|t| !t.is_empty() && t.len() <= 10 && t.bytes().all(|b| b.is_ascii_digit()))
            .map(str::to_owned)
            .ok_or_else(|| "Choose a process first".to_owned())
    };
    let (mut args, changes): (Vec<String>, bool) = match kind {
        "gc" => (vec!["dev".into(), "gc".into()], apply),
        "images" => (vec!["images".into(), "status".into()], false),
        "images_purge" => (vec!["images".into(), "purge".into()], apply),
        "ps" => (vec!["ps".into(), "list".into()], false),
        "ps_stop" => (vec!["ps".into(), "stop".into(), pid()?], true),
        "ps_kill" => (vec!["ps".into(), "kill".into(), pid()?], true),
        "ps_logs" => (vec!["ps".into(), "logs".into(), pid()?], false),
        "ps_restart" => (vec!["ps".into(), "restart".into(), pid()?], true),
        "rules" => (vec!["rules".into(), "list".into()], false),
        // Saved project understanding and experience: read without loading a model.
        "understanding" => {
            let mut args = vec!["understanding".to_owned()];
            if let Some(query) = target.map(str::trim).filter(|q| !q.is_empty()) {
                if query.starts_with('-') || query.len() > 200 {
                    return Err("Search for words, not options".into());
                }
                args.push(query.to_owned());
            }
            (args, false)
        }
        "experience" => (vec!["experience".into()], false),
        other => return Err(format!("Unknown report `{other}`")),
    };
    args.push("--json".into());
    if apply && matches!(kind, "gc" | "images_purge") {
        args.push("--apply".into());
    }
    Ok((args, changes))
}

/// Run one maintenance subcommand and return its JSON (or its text, when it prints none).
pub fn report(
    program: &Path,
    cwd: Option<&Path>,
    kind: &str,
    apply: bool,
    target: Option<&str>,
) -> Result<serde_json::Value, String> {
    let (args, changes) = report_args(kind, apply, target)?;
    let output = run_bounded(
        dial(program, cwd).args(&args),
        if changes { APPLY_TIMEOUT } else { LIST_TIMEOUT },
    )?;
    if !output.success {
        return Err(failed(&output, &format!("dial {}", args.join(" "))));
    }
    Ok(serde_json::from_str(output.stdout.trim())
        .unwrap_or_else(|_| serde_json::Value::String(last_lines(&output.stdout, OUTPUT_TAIL))))
}

// ── Review, share and the collaboration relay ───────────────────────────────

/// What `dial review` looks at: the working tree, the changes since a branch, or one commit.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum ReviewTarget {
    Uncommitted,
    Base(String),
    Commit(String),
}

/// A git ref or hash the review may name: one word that cannot be read as an option.
fn valid_ref(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 200
        && !text.starts_with('-')
        && !text.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// The fixed `dial review` arguments for `target`, writing the report to `report`.
pub fn review_args(
    target: &ReviewTarget,
    focus: &str,
    report: &Path,
) -> Result<Vec<String>, String> {
    let mut args = vec!["review".to_owned(), "--output-format".into(), "text".into()];
    match target {
        ReviewTarget::Uncommitted => args.push("--uncommitted".into()),
        ReviewTarget::Base(name) | ReviewTarget::Commit(name) => {
            if !valid_ref(name) {
                return Err(format!("`{name}` is not a branch or commit"));
            }
            let flag = if matches!(target, ReviewTarget::Base(_)) {
                "--base"
            } else {
                "--commit"
            };
            args.extend([flag.to_owned(), name.clone()]);
        }
    }
    args.extend([
        "--output-last-message".to_owned(),
        report.display().to_string(),
    ]);
    let focus = focus.trim();
    if !focus.is_empty() {
        // After `--`, focus words are never read as options.
        args.extend(["--".to_owned(), focus.to_owned()]);
    }
    Ok(args)
}

/// A review runs a model turn over the diff; long ones are a wait, not a failure.
const REVIEW_TIMEOUT: Duration = Duration::from_secs(20 * 60);

/// `dial review` in the project, read-only: the engine's review report.
pub fn review(
    program: &Path,
    cwd: &Path,
    target: &ReviewTarget,
    focus: &str,
) -> Result<String, String> {
    let dir = tempfile::tempdir().map_err(|e| format!("Could not prepare the review: {e}"))?;
    let report = dir.path().join("review.md");
    let args = review_args(target, focus, &report)?;
    let output = run_bounded(dial(program, Some(cwd)).args(&args), REVIEW_TIMEOUT)?;
    if !output.success {
        return Err(failed(&output, "dial review"));
    }
    let text = std::fs::read_to_string(&report).unwrap_or_default();
    let text = if text.trim().is_empty() {
        output.stdout
    } else {
        text
    };
    if text.trim().is_empty() {
        return Err("Dial wrote no review".into());
    }
    Ok(text.trim().to_owned())
}

/// A link `dial share` uploaded the session to, with what was trimmed to fit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct ShareLink {
    pub url: String,
    /// Everything else it printed: the key warning and any trim note.
    #[serde(default)]
    pub notes: Vec<String>,
}

/// Parse structured JSON from `dial share --json`.
pub fn parse_share_json(stdout: &str) -> Result<ShareLink, String> {
    let link: ShareLink = serde_json::from_str(stdout.trim()).map_err(|e| e.to_string())?;
    if link.url.starts_with("https://") || link.url.starts_with("http://") {
        Ok(link)
    } else {
        Err("Dial did not return a valid share link".into())
    }
}

/// The `Share URL: …` line (or bare `https://…` URL from `dial share`) and any notes after it.
pub fn parse_share(stdout: &str) -> Result<ShareLink, String> {
    let mut url = None;
    let mut notes = Vec::new();
    for line in stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(link) = line.strip_prefix("Share URL:") {
            if url.is_none() {
                url = Some(link.trim().to_owned());
                continue;
            }
        } else if url.is_none() && (line.starts_with("https://") || line.starts_with("http://")) {
            url = Some(line.to_owned());
            continue;
        }
        notes.push(line.trim_start_matches("Note: ").to_owned());
    }
    match url.filter(|u| u.starts_with("https://") || u.starts_with("http://")) {
        Some(url) => Ok(ShareLink { url, notes }),
        None => {
            let said = last_lines(stdout.trim(), 600);
            Err(if said.is_empty() {
                "Dial did not return a link".into()
            } else {
                said
            })
        }
    }
}

/// Session ids are hex-ish words; nothing that could be read as an option.
fn valid_session(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// `dial share <session>`: an encrypted upload of the active branch, or a secret gist via `gh`.
/// Tries `--json` first and falls back to plain output for older engines.
pub fn share(program: &Path, cwd: &Path, session: &str, gist: bool) -> Result<ShareLink, String> {
    if !valid_session(session) {
        return Err("Open a saved session first".into());
    }
    let mut json_cmd = dial(program, Some(cwd));
    json_cmd.args(["share", session, "--json"]);
    if gist {
        json_cmd.arg("--gist");
    }
    let json_out = run_bounded(&mut json_cmd, LIST_TIMEOUT)?;
    if json_out.success {
        return parse_share_json(&json_out.stdout).or_else(|_| parse_share(&json_out.stdout));
    }
    if !rejects_json_flag(&json_out) {
        return Err(failed(&json_out, "dial share"));
    }
    let mut command = dial(program, Some(cwd));
    command.args(["share", session]);
    if gist {
        command.arg("--gist");
    }
    let output = run_bounded(&mut command, LIST_TIMEOUT)?;
    if !output.success {
        return Err(failed(&output, "dial share"));
    }
    parse_share(&output.stdout)
}
