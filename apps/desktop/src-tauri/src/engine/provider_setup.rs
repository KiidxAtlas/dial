//! Select the credential-only engine before submitting any requests. The legacy launch is a
//! compatibility path, not recovery from an ambiguous launch or a failed credential operation.

use dial_client::Launch;
use std::{path::Path, process::Command, time::Duration};

const FLAG: &str = "--provider-admin";

pub(crate) fn panel_event(update: super::Update) -> Option<serde_json::Value> {
    use super::Update;
    use dial_client::Message;
    Some(match update {
        Update::Message(Message::Event(e))
            if matches!(
                e.kind.as_str(),
                "auth_url" | "auth_progress" | "auth_prompt"
            ) =>
        {
            e.body
        }
        // The raw line can hold commands and program output; publish only known phases.
        Update::Message(Message::Event(e)) if e.kind == "extension_progress" => {
            let phase = crate::model::ExtensionProgress::phase(e.body["message"].as_str()?)?;
            serde_json::json!({"event":"extension_progress", "phase":phase})
        }
        Update::ConnectFailed(error) => serde_json::json!({"event":"failed", "message":error}),
        Update::Message(Message::Disconnected { .. }) => {
            serde_json::json!({"event":"failed", "message":"Provider setup disconnected."})
        }
        _ => return None,
    })
}

/// clap names the program from argv[0], so Windows prints `Usage: dial.exe rpc [OPTIONS]`.
fn rpc_usage(line: &str) -> bool {
    line.trim_end()
        .strip_prefix("Usage: ")
        .and_then(|rest| rest.strip_suffix(" rpc [OPTIONS]"))
        .is_some_and(|program| {
            program.eq_ignore_ascii_case("dial") || program.eq_ignore_ascii_case("dial.exe")
        })
}

pub(crate) fn prepare(
    program: &Path,
    root: &Path,
    workspace: bool,
    legacy: impl FnOnce() -> Result<Launch, String>,
) -> Result<Launch, String> {
    let probe = crate::launcher::run_captured(
        crate::launcher::apply_shell_env(&mut Command::new(program))
            .args(["rpc", FLAG, "--help"])
            .env("NO_COLOR", "1"),
        Duration::from_secs(10),
        64 * 1024,
        |error| format!("Could not start the engine compatibility check: {error}"),
    )?;
    let stdout = String::from_utf8_lossy(&probe.stdout);
    let stderr = String::from_utf8_lossy(&probe.stderr);
    if probe.status.success()
        && stdout.lines().any(rpc_usage)
        && stdout
            .lines()
            .any(|line| line.split_whitespace().next() == Some(FLAG))
    {
        let launch = crate::launcher::engine_launch(Launch::new(program))
            .arg(FLAG)
            .current_dir(root)
            .interactive(true);
        return Ok(if workspace {
            launch.arg("--dir").arg(root)
        } else {
            launch
        });
    }
    if probe.status.code() == Some(2)
        && stderr.lines().any(rpc_usage)
        && stderr.lines().next().map(str::trim_end)
            == Some("error: unexpected argument '--provider-admin' found")
    {
        return legacy();
    }
    Err("Could not verify that the selected Dial engine supports provider setup. Check the engine in Settings → Updates.".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn rpc_usage_accepts_the_windows_program_name() {
        assert!(super::rpc_usage("Usage: dial rpc [OPTIONS]"));
        assert!(super::rpc_usage("Usage: dial.exe rpc [OPTIONS]\r"));
        assert!(super::rpc_usage("Usage: DIAL.EXE rpc [OPTIONS]"));
        assert!(!super::rpc_usage("Usage: dial-desktop rpc [OPTIONS]"));
        assert!(!super::rpc_usage("Usage: dial rpc"));
        assert!(!super::rpc_usage("Usage: dial attach <SESSION>"));
    }
}
