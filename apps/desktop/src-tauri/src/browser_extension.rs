//! The Dial Chrome extension, for Settings: writes its folder and checks its connection by running
//! `dial browser-relay install` and `dial browser-relay status`.

use crate::updates::{RunOutput, last_lines, run_bounded};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[cfg(test)]
mod tests;

const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionStatus {
    pub connected: bool,
    pub message: String,
}

fn run(program: &Path, action: &str, port: u16, json: bool) -> Result<RunOutput, String> {
    let mut command = Command::new(program);
    crate::launcher::apply_shell_env(&mut command).args([
        "browser-relay",
        action,
        "--port",
        &port.to_string(),
    ]);
    if json {
        command.arg("--json");
    }
    run_bounded(&mut command, TIMEOUT)
}

fn said(output: &RunOutput) -> String {
    last_lines(
        &format!("{}\n{}", output.stdout.trim(), output.stderr.trim()),
        2000,
    )
}

/// Engines before `status --json` reject the flag; their exit code still says whether it connected.
fn rejects_json(output: &RunOutput) -> bool {
    !output.success
        && output.stderr.contains("--json")
        && output.stderr.contains("unexpected argument")
}

/// A missing connection exits 1 but still prints its report, so the JSON is read before the code.
fn parse_status(output: &RunOutput) -> Result<ExtensionStatus, String> {
    serde_json::from_str(output.stdout.trim()).map_err(|_| match said(output) {
        text if text.is_empty() => "Dial could not check the Chrome extension".into(),
        text => text,
    })
}

pub fn status(program: &Path, port: u16) -> Result<ExtensionStatus, String> {
    let output = run(program, "status", port, true)?;
    if !rejects_json(&output) {
        return parse_status(&output);
    }
    let output = run(program, "status", port, false)?;
    Ok(ExtensionStatus {
        connected: output.success,
        message: said(&output),
    })
}

/// The folder on the line after "Installed the Dial browser extension to:".
fn parse_folder(stdout: &str) -> Option<PathBuf> {
    let mut lines = stdout.lines();
    lines.find(|line| line.trim_end().ends_with("extension to:"))?;
    let folder = PathBuf::from(lines.next()?.trim());
    folder.is_absolute().then_some(folder)
}

/// Write the extension for a relay on `port` and return the folder Chrome should load.
pub fn install(program: &Path, port: u16) -> Result<PathBuf, String> {
    let output = run(program, "install", port, false)?;
    if output.success
        && let Some(folder) = parse_folder(&output.stdout)
    {
        return Ok(folder);
    }
    Err(match said(&output) {
        text if text.is_empty() => "Dial could not write the Chrome extension".into(),
        text => text,
    })
}
