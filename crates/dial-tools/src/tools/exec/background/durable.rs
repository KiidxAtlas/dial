//! Explicit, finite-lifetime pipe jobs owned by a separate process, never a replay queue.
//!
//! The launch contract travels once over stdin. Only identity and bounded observations survive
//! on disk. Local control authority is the current user's private socket directory.
use crate::tools::{ToolOutput, Workspace};
use serde_json::Value;
use std::sync::atomic::AtomicBool;

/// Private re-exec entry point; it is not a user-facing command.
pub const OWNER_ARG: &str = "--dial-background-owner";

#[cfg(any(unix, windows))]
mod owner;

/// Metadata only: discovery never contacts an owner, reads output, or acquires control.
#[derive(serde::Serialize)]
pub struct Discovery {
    pub name: String,
    pub status: &'static str,
    pub lifetime_secs: Option<u64>,
    /// Live instance selector for explicit administrative stop; never an access token.
    pub pin: Option<String>,
}

pub fn discover(home: &std::path::Path, root: &std::path::Path) -> anyhow::Result<Vec<Discovery>> {
    #[cfg(any(unix, windows))]
    {
        owner::discover(home, root)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (home, root);
        Ok(Vec::new())
    }
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        && name != "."
        && name != ".."
}

pub fn valid_pin(pin: &str) -> bool {
    pin.len() == 32
        && pin
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Read bounded output from the existing owner or its retained final observation.
pub fn log(home: &std::path::Path, root: &std::path::Path, name: &str) -> anyhow::Result<JobLog> {
    #[cfg(any(unix, windows))]
    return owner::admin_log(home, root, name);
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (home, root, name);
        anyhow::bail!("durable job administration is unavailable on this platform")
    }
}

/// Where a durable job stands, read from its records without contacting the owner.
pub enum Settlement {
    Running,
    Final(JobLog),
    /// The owner died before recording a result.
    Lost,
    /// No record: the job was forgotten or never admitted.
    Gone,
}

pub fn settlement(
    home: &std::path::Path,
    root: &std::path::Path,
    name: &str,
) -> anyhow::Result<Settlement> {
    #[cfg(any(unix, windows))]
    return owner::settlement(home, root, name);
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (home, root, name);
        Ok(Settlement::Gone)
    }
}

#[derive(serde::Serialize)]
pub struct JobLog {
    pub text: String,
    pub final_observation: bool,
    pub is_error: bool,
}

/// Ask only the pinned live owner to stop the child it already owns. Never forget a record.
pub fn stop(
    home: &std::path::Path,
    root: &std::path::Path,
    name: &str,
    pin: &str,
) -> anyhow::Result<bool> {
    #[cfg(any(unix, windows))]
    return owner::admin_stop(home, root, name, pin);
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (home, root, name, pin);
        anyhow::bail!("durable job administration is unavailable on this platform")
    }
}
pub(super) fn dispatch(
    ws: &Workspace,
    args: &Value,
    cancel: &AtomicBool,
    interrupt: &AtomicBool,
) -> Result<ToolOutput, String> {
    #[cfg(any(unix, windows))]
    {
        owner::dispatch(ws, args, cancel, interrupt)
            .map_err(|error| format!("durable bg: {error:#}"))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (ws, args, cancel, interrupt);
        Err(
            "durable bg is supported only on Unix and Windows; ordinary session jobs are unchanged"
                .into(),
        )
    }
}

/// Run the private owner. Invalid or missing launch input fails closed, without starting a job.
pub fn owner_main() -> i32 {
    #[cfg(any(unix, windows))]
    {
        match owner::owner_main() {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("background owner: {error:#}");
                1
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        1
    }
}
