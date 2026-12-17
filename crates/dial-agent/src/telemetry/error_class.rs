//! Why an errored tool call failed, as a fixed label for the stats ledger.
//!
//! Labels come from typed result fields only (the edit outcome, the check counts, the process
//! outcome). Diagnostic prose is never parsed, and no payload, path or argument is retained.
use crate::runtime::{
    execution::{Effects, ToolStatus},
    tool_output::ToolOutput,
};

/// A label for a call whose status is [`ToolStatus::Error`], or `None` for every other status:
/// blocked, skipped, timed-out and aborted calls are already told apart by the status itself.
///
/// `check_failed` and `nonzero_exit` describe a check or command that ran, not a failure
/// to execute it. `bad_args` and `unknown_tool` are calls the dispatcher refused before running
/// them. Generic or missing labels do not establish why the call failed.
pub fn error_class(tool: &str, status: ToolStatus, output: &ToolOutput) -> Option<&'static str> {
    if status != ToolStatus::Error {
        return None;
    }
    Some(ToolErrorClass::classify(tool, output).as_str())
}

/// Closed vocabulary shared by the ledger and deserialized benchmark call records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolErrorClass {
    EffectsUnknown,
    BadArgs,
    UnknownTool,
    CallRefused,
    ResourceExhausted,
    EditSourceChanged,
    EditTargetNotFound,
    EditRefused,
    CheckFailed,
    VerifyRefused,
    Integration,
    NotStarted,
    CaptureIncomplete,
    Signalled,
    CommandNotFound,
    NotExecutable,
    NonzeroExit,
    ToolError,
    ReadFetchRequired,
    SqliteWalGuard,
    Blocked,
    Skipped,
    Timeout,
    Aborted,
}

impl ToolErrorClass {
    fn as_str(self) -> &'static str {
        match self {
            Self::EffectsUnknown => "effects_unknown",
            Self::BadArgs => "bad_args",
            Self::UnknownTool => "unknown_tool",
            Self::CallRefused => "call_refused",
            Self::ResourceExhausted => "resource_exhausted",
            Self::EditSourceChanged => "edit_source_changed",
            Self::EditTargetNotFound => "edit_target_not_found",
            Self::EditRefused => "edit_refused",
            Self::CheckFailed => "check_failed",
            Self::VerifyRefused => "verify_refused",
            Self::Integration => "integration",
            Self::NotStarted => "not_started",
            Self::CaptureIncomplete => "capture_incomplete",
            Self::Signalled => "signalled",
            Self::CommandNotFound => "command_not_found",
            Self::NotExecutable => "not_executable",
            Self::NonzeroExit => "nonzero_exit",
            Self::ToolError => "tool_error",
            Self::ReadFetchRequired => "read_fetch_required",
            Self::SqliteWalGuard => "sqlite_wal_guard",
            Self::Blocked => "blocked",
            Self::Skipped => "skipped",
            Self::Timeout => "timeout",
            Self::Aborted => "aborted",
        }
    }

    /// Traces only have a binary outcome, so retain non-error statuses on unsuccessful results.
    pub(crate) fn for_trace(tool: &str, output: &ToolOutput) -> Option<Self> {
        output
            .is_error
            .then(|| match ToolStatus::from_output(output) {
                ToolStatus::Blocked => Self::Blocked,
                ToolStatus::Skipped => Self::Skipped,
                ToolStatus::Timeout => Self::Timeout,
                ToolStatus::Aborted => Self::Aborted,
                ToolStatus::Error | ToolStatus::Ok => Self::classify(tool, output),
            })
    }

    fn classify(tool: &str, output: &ToolOutput) -> Self {
        if output.execution.effects == Effects::Unknown {
            return Self::EffectsUnknown;
        }
        let data = output.data.as_ref();
        if let Some(kind) = data.and_then(|data| data["call_form"]["kind"].as_str()) {
            return match kind {
                "schema" | "malformed_arguments" | "invalid_arguments" => Self::BadArgs,
                "unknown_tool" => Self::UnknownTool,
                _ => Self::CallRefused,
            };
        }
        match (tool, data.and_then(|data| data["error_kind"].as_str())) {
            ("read", Some("read_fetch_required")) => return Self::ReadFetchRequired,
            ("bash", Some("sqlite_wal_guard")) => return Self::SqliteWalGuard,
            _ => {}
        }
        match tool {
            "bash" if data.is_some_and(|data| data["resource_exhausted"] == true) => {
                return Self::ResourceExhausted;
            }
            "edit" | "ast_edit" => {
                return match data.and_then(|data| data["edit"]["outcome"].as_str()) {
                    Some("source_changed") => Self::EditSourceChanged,
                    Some("target_not_found") => Self::EditTargetNotFound,
                    _ => Self::EditRefused,
                };
            }
            "verify" => {
                let failed = data.and_then(|data| data["counts"]["failed"].as_u64());
                return if failed.is_some_and(|failed| failed > 0) {
                    Self::CheckFailed
                } else {
                    Self::VerifyRefused
                };
            }
            _ => {}
        }
        if output
            .execution
            .integration
            .as_ref()
            .is_some_and(|integration| integration.failure.is_some())
        {
            return Self::Integration;
        }
        if let Some(process) = &output.execution.process {
            return if !process.started {
                Self::NotStarted
            } else if !process.output_complete {
                Self::CaptureIncomplete
            } else if process.signal.is_some() {
                Self::Signalled
            } else if process.exit_code == Some(127) {
                // POSIX shells reserve 127 and 126 for a program that could not be found or run.
                Self::CommandNotFound
            } else if process.exit_code == Some(126) {
                Self::NotExecutable
            } else if process.exit_code.is_some_and(|code| code != 0) {
                Self::NonzeroExit
            } else {
                Self::ToolError
            };
        }
        Self::ToolError
    }
}

#[cfg(test)]
mod tests;
