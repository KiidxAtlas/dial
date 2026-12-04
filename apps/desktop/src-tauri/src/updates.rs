//! Keeping Dial current from the desktop app: the engine (`dial`) and the app itself.
//!
//! The engine owns its own updates. The app asks it with `dial update --check --json`, installs
//! with `dial update` (which follows however Dial was installed: the signed release installer,
//! Homebrew, Cargo or a source checkout). For missing or externally managed engines the user
//! can choose a separate signed release installed into Desktop's own directory.
//!
//! The app updates through Tauri's updater plugin against this repository's signed releases. The
//! verifying public key lives in `tauri.release.conf.json`, so development and local builds,
//! which lack it, never check.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[cfg(test)]
mod tests;

/// Whether the updater plugin's config (`plugins.updater`) carries a public key, which only
/// release builds (`--config tauri.release.conf.json`) have.
pub fn updater_configured(updater: Option<&serde_json::Value>) -> bool {
    updater
        .and_then(|config| config.get("pubkey"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|key| !key.trim().is_empty())
}

/// Unix installer: Dial's short address, where dial-web serves terminal clients its own
/// `install.sh`. That script installs the CLI through the release's signed installer and then
/// Dial Desktop.
const INSTALL_UNIX: &str = "curl -fsSL https://dial.rootatlas.dev/install | sh";
/// Windows installer: the same address serves `install.ps1` to PowerShell.
const INSTALL_WINDOWS: &str = "irm https://dial.rootatlas.dev/install | iex";

/// GitHub may be slow; the engine waits up to 15 s itself.
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// A Cargo or source-checkout update rebuilds Dial, which takes minutes.
const UPDATE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Output kept for the UI from a long install or update.
const OUTPUT_TAIL: usize = 4000;

/// `dial update --check --json`, as the engine reports it. Unknown fields are ignored and missing
/// ones default, so newer and older engines both parse.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct EngineStatus {
    pub current: String,
    pub latest: Option<String>,
    pub update_available: bool,
    pub installation: String,
    pub method: String,
    pub can_update: bool,
    pub update_command: String,
    pub error: Option<String>,
}

/// What the app knows about the engine's updates, as the UI shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EngineUpdateView {
    /// The engine answered.
    Checked { status: EngineStatus },
    /// The engine predates `--check`; `dial update` still works, so offer it.
    Unsupported { detail: String },
    /// No engine could be run.
    Missing { error: String },
    /// A selected engine exists but the OS refuses to run it.
    Unlaunchable { error: String },
    /// The check ran but failed.
    Failed { error: String },
}

/// How the engine failed to connect, so the UI can offer the right fix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EngineProblem {
    /// No `dial` executable was found: offer to install it.
    Missing,
    /// The OS refuses this executable: offer a separate signed copy without replacing it.
    Unlaunchable,
    /// The engine speaks no protocol version this app does: offer to update one of them.
    Incompatible,
    /// Anything else: the error text says what.
    Other,
}

/// Classify a connect error from `dial_client` (`ClientError`'s display text).
pub fn classify_failure(error: &str) -> EngineProblem {
    let lower = error.to_ascii_lowercase();
    let not_found = lower.contains("not found")
        || lower.contains("no such file")
        || lower.contains("(os error 2)")
        || lower.contains("cannot find the file");
    if lower.starts_with("could not start") && not_found {
        EngineProblem::Missing
    } else if lower.starts_with("could not start") {
        EngineProblem::Unlaunchable
    } else if lower.contains("engine serves protocol") {
        EngineProblem::Incompatible
    } else {
        EngineProblem::Other
    }
}

/// The next step for a connect error whose cause the operating system named: the engine file
/// exists but may not or cannot run. `None` when the error text does not say. `windows` picks
/// that platform's error codes, which mean other things elsewhere.
pub fn failure_hint(error: &str, windows: bool) -> Option<&'static str> {
    let lower = error.to_ascii_lowercase();
    if !lower.starts_with("could not start") {
        return None;
    }
    let code = |n: u32| lower.contains(&format!("(os error {n})"));
    let blocked = lower.contains("application control policy")
        || lower.contains("blocked by group policy")
        || (windows && (code(4551) || code(1260)));
    let foreign = lower.contains("not a valid win32 application")
        || lower.contains("exec format error")
        || lower.contains("bad cpu type")
        || if windows {
            code(193) || code(216)
        } else {
            code(8) || code(86)
        };
    let elevation = lower.contains("requires elevation") || (windows && code(740));
    let denied = lower.contains("permission denied")
        || lower.contains("access is denied")
        || if windows { code(5) } else { code(13) };
    if blocked {
        Some(
            "Windows blocked this engine before it could run (Smart App Control or an application control policy). Install the signed release in Settings → Updates, or ask whoever manages this computer to allow it.",
        )
    } else if foreign {
        Some(
            "The system could not load this engine as an executable. It may be damaged or built for a different kind of computer. Install a signed copy for this computer in Settings → Updates.",
        )
    } else if elevation {
        Some(
            "This engine asks for administrator rights, which Dial never uses. Choose another engine in Settings → Updates.",
        )
    } else if denied {
        Some(
            "The system refused to run the engine file. Check that it is allowed to run, or install a fresh copy in Settings → Updates.",
        )
    } else {
        None
    }
}

/// Fold the outcome of `dial update --check --json` into what the UI shows.
pub fn parse_check(outcome: Result<RunOutput, String>) -> EngineUpdateView {
    let output = match outcome {
        Ok(output) => output,
        Err(error) => {
            return match classify_failure(&error) {
                EngineProblem::Missing => EngineUpdateView::Missing { error },
                EngineProblem::Unlaunchable => EngineUpdateView::Unlaunchable { error },
                _ => EngineUpdateView::Failed { error },
            };
        }
    };
    if output.success {
        return match serde_json::from_str::<EngineStatus>(output.stdout.trim()) {
            Ok(status) => EngineUpdateView::Checked { status },
            Err(error) => EngineUpdateView::Failed {
                error: format!("unreadable answer from `dial update --check`: {error}"),
            },
        };
    }
    // clap refuses the unknown flag on engines from before `--check`.
    let stderr = output.stderr.trim();
    if stderr.contains("--check") || stderr.contains("unexpected argument") {
        EngineUpdateView::Unsupported {
            detail: "This Dial engine predates update checks; updating it adds them.".into(),
        }
    } else {
        EngineUpdateView::Failed {
            error: last_lines(stderr, OUTPUT_TAIL),
        }
    }
}

/// Ask the engine at `program` whether a newer release exists.
pub fn check_engine(program: &Path) -> EngineUpdateView {
    let mut command = Command::new(program);
    command.args(["update", "--check", "--json"]);
    parse_check(run_bounded(&mut command, CHECK_TIMEOUT))
}

/// Run `dial update` with the engine at `program`; returns the tail of its output.
pub fn update_engine(program: &Path) -> Result<String, String> {
    let mut command = Command::new(program);
    command.arg("update");
    finished(run_bounded(&mut command, UPDATE_TIMEOUT)?, "dial update")
}

/// The shell command that installs the engine on this platform.
pub fn install_command(windows: bool) -> (&'static str, Vec<&'static str>) {
    if windows {
        (
            "powershell",
            vec![
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                INSTALL_WINDOWS,
            ],
        )
    } else {
        ("sh", vec!["-c", INSTALL_UNIX])
    }
}

/// Reserve a fresh destination: never let the installer overwrite an existing binary or backup.
pub fn install_engine(app_dir: &Path) -> Result<(PathBuf, String), String> {
    install_separate(app_dir, |directory| {
        let (program, args) = install_command(cfg!(windows));
        let mut command = Command::new(program);
        command
            .args(args)
            .env("DIAL_INSTALL_DIR", directory)
            .env("DIAL_NO_MODIFY_PATH", "1")
            .env_remove("DIAL_ALLOW_UNSIGNED_INSTALL");
        finished(
            run_bounded(&mut command, INSTALL_TIMEOUT)?,
            "the Dial installer",
        )
    })
}

fn install_separate(
    app_dir: &Path,
    install: impl FnOnce(&Path) -> Result<String, String>,
) -> Result<(PathBuf, String), String> {
    use crate::launcher::{DIAL_NAME, ENGINE_SELECTION};
    use std::io::Write;
    std::fs::create_dir_all(app_dir).map_err(|e| e.to_string())?;
    let directory = tempfile::Builder::new()
        .prefix("engine-")
        .tempdir_in(app_dir)
        .map_err(|e| e.to_string())?;
    let log = install(directory.path())?;
    let binary = directory.path().join(DIAL_NAME);
    if !crate::launcher::is_executable(&binary) {
        return Err(format!(
            "The installer did not create an executable at {}.\n{log}",
            binary.display()
        ));
    }
    let mut selection = tempfile::NamedTempFile::new_in(app_dir).map_err(|e| e.to_string())?;
    let name = directory
        .path()
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Invalid engine directory")?;
    selection
        .write_all(name.as_bytes())
        .map_err(|e| e.to_string())?;
    selection
        .persist(app_dir.join(ENGINE_SELECTION))
        .map_err(|e| e.to_string())?;
    let _ = directory.keep();
    Ok((binary, log))
}

fn finished(output: RunOutput, what: &str) -> Result<String, String> {
    let text = last_lines(
        &format!("{}\n{}", output.stdout.trim(), output.stderr.trim()),
        OUTPUT_TAIL,
    );
    if output.success {
        Ok(text)
    } else {
        Err(if text.is_empty() {
            format!("{what} failed")
        } else {
            format!("{what} failed:\n{text}")
        })
    }
}

/// The end of `text`, at most `limit` bytes, cut at a line start.
pub fn last_lines(text: &str, limit: usize) -> String {
    let text = text.trim();
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut start = text.len() - limit;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let tail = &text[start..];
    tail.split_once('\n')
        .map_or(tail, |(_, rest)| rest)
        .to_owned()
}

/// What a finished command printed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Maximum stdout/stderr bytes captured by [`run_bounded`] per stream.
const MAX_CAPTURE_BYTES: u64 = 8 * 1024 * 1024;

/// Run `command` without stdin, capturing both streams; killed after `timeout`. `Err` when it
/// cannot be started, runs out of time or exceeds [`MAX_CAPTURE_BYTES`].
pub fn run_bounded(command: &mut Command, timeout: Duration) -> Result<RunOutput, String> {
    let shown = format!("{:?}", command.get_program());
    let output = crate::launcher::run_captured(command, timeout, MAX_CAPTURE_BYTES, |error| {
        format!("could not start {shown}: {error}")
    })?;
    Ok(RunOutput {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}
