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
        Update::ConnectFailed(error) => serde_json::json!({"event":"failed", "message":error}),
        Update::Message(Message::Disconnected { .. }) => {
            serde_json::json!({"event":"failed", "message":"Provider setup disconnected."})
        }
        _ => return None,
    })
}

pub(crate) fn prepare(
    program: &Path,
    root: &Path,
    workspace: bool,
    legacy: impl FnOnce() -> Launch,
) -> Result<Launch, String> {
    let probe = crate::launcher::run_captured(
        Command::new(program)
            .args(["rpc", FLAG, "--help"])
            .env("NO_COLOR", "1"),
        Duration::from_secs(10),
        64 * 1024,
        |error| format!("Could not start the engine compatibility check: {error}"),
    )?;
    let stdout = String::from_utf8_lossy(&probe.stdout);
    let stderr = String::from_utf8_lossy(&probe.stderr);
    let rpc_usage = |line: &str| line.trim_end() == "Usage: dial rpc [OPTIONS]";
    if probe.status.success()
        && stdout.lines().any(rpc_usage)
        && stdout
            .lines()
            .any(|line| line.split_whitespace().next() == Some(FLAG))
    {
        let launch = Launch::new(program)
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
        && stderr.lines().next() == Some("error: unexpected argument '--provider-admin' found")
    {
        return Ok(legacy());
    }
    Err("Could not verify that the selected Dial engine supports provider setup. Check the engine in Settings → Updates.".into())
}
