//! Small deterministic task classification. Profiles still require measured acceptance;
//! classification never grants permissions or changes success criteria.
use serde::{Deserialize, Serialize};
mod outcome;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Debugging,
    Editing,
    Investigation,
    #[default]
    General,
}
impl Kind {
    /// Classifies by the requested outcome. A failure noun ("bug", "crash") still marks the
    /// subject as debugging work; repair, edit and investigation words count only in request
    /// position, so "don't change anything, explain why" is investigation and "explain the fix"
    /// is not a fix.
    pub fn classify(prompt: &str) -> Self {
        let outcomes = outcome::requested(prompt);
        let lower = prompt.to_lowercase();
        let words: std::collections::HashSet<_> =
            lower.split(|c: char| !c.is_alphanumeric()).collect();
        let failure_subject = ["bug", "crash", "regression", "failing"]
            .iter()
            .any(|w| words.contains(w));
        let requests = |list: &[&str]| list.iter().any(|w| outcomes.contains(w));
        if failure_subject || requests(outcome::DEBUG) {
            Self::Debugging
        } else if requests(outcome::EDIT) {
            Self::Editing
        } else if requests(outcome::INVESTIGATE) {
            Self::Investigation
        } else {
            Self::General
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Debugging => "debugging",
            Self::Editing => "editing",
            Self::Investigation => "investigation",
            Self::General => "general",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Policy {
    pub kind: Kind,
    pub lightweight: bool,
    /// The request explicitly asks for verification ("verify", "verified", "verification").
    pub verification_requested: bool,
}
impl Policy {
    pub fn for_prompt(prompt: &str) -> Self {
        let kind = Kind::classify(prompt);
        let complex = prompt.len() > 1200
            || ["across", "migration", "architecture", "multiple"]
                .iter()
                .any(|w| prompt.to_lowercase().contains(w));
        Self {
            kind,
            lightweight: !complex && prompt.len() <= 600 && kind != Kind::Debugging,
            verification_requested: asks_for_verification(prompt),
        }
    }
}

/// Whether `prompt` asks to explain a behaviour ("run X and tell me why it fails") without asking
/// for a repair. Observing such a failure answers the request; it does not count as unfinished
/// work. A repair word in request position ("fix", "make it pass", ...) keeps it an ordinary task;
/// negated repair words ("don't fix it") and repair nouns ("explain the fix") do not.
pub fn diagnosis_only(prompt: &str) -> bool {
    let outcomes = outcome::requested(prompt);
    let asks_why = outcome::DIAGNOSE.iter().any(|w| outcomes.contains(w));
    let asks_repair = outcome::REPAIR.iter().any(|w| outcomes.contains(w));
    asks_why && !asks_repair
}

/// Whether `prompt` only asks about the assistant's own replies ("why did you say that"). The
/// conversation answers it, so the workspace holds no evidence to inspect.
pub fn about_conversation(prompt: &str) -> bool {
    Kind::classify(prompt) == Kind::Investigation && outcome::about_reply(prompt)
}

/// Whether a word of `prompt` starts with "verif": verify, verifies, verified, verifying,
/// verification. Words like "check" or "test" are not an explicit verification request.
fn asks_for_verification(prompt: &str) -> bool {
    prompt
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| word.starts_with("verif"))
}
/// Tools whose failures come from running project code or commands, where a failure is
/// evidence about behaviour and the hypothesis-revision checkpoint applies.
const EXECUTION_TOOLS: &[&str] = &[
    "bash",
    "bg",
    "eval",
    "notebook",
    "test",
    "ssh",
    "harness_probe",
    "autoresearch",
];

/// Failures that already name their exact correction: argument/schema validation, tool
/// protocol, bookkeeping preconditions and patch grammar. Debugging advice adds nothing there
/// and pads every retry, so they get no checkpoint.
fn mechanical(tool: &str, error: &str) -> bool {
    matches!(tool, "todo" | "codebase_memory" | "memory")
        || error.starts_with("invalid tool call")
        || [
            "missing required argument",
            "missing string",
            "unknown or unavailable tool",
            "not a valid json object",
            "needs at least one",
            "the limit is",
            "shorten it",
            "expected_revision",
        ]
        .iter()
        .any(|needle| error.contains(needle))
        || (matches!(tool, "edit" | "ast_edit")
            && [
                "`put",
                "`cut",
                "`+` row",
                "empty patch",
                "section header",
                "duplicate rem",
            ]
            .iter()
            .any(|needle| error.contains(needle)))
}

/// Fixed recovery guidance derived from actual failed operations, never executable error text.
/// `None` when the error is mechanical or no specific guidance applies.
pub fn recovery_hint(tool: &str, output: &str) -> Option<&'static str> {
    recovery_hint_for(tool, None, output)
}

const HINT_PERMISSION: &str = "Recovery checkpoint: respect the permission or sandbox boundary. Explain the needed permission or choose an allowed operation; do not bypass it with another tool or path.";
const HINT_TIMEOUT: &str = "Recovery checkpoint: distinguish a slow operation from a stuck process. Inspect retained output/process status; use the managed background tool for long-running services and honor cancellation. Do not start duplicate processes or rerun merely to recover output.";
const HINT_ENVIRONMENT: &str = "Recovery checkpoint: this is an environment/runner failure. Inspect the project metadata and use its declared runner or interpreter. Do not rewrite application code to satisfy an unrelated environment; installing dependencies or using the network still needs approval.";
const HINT_NOT_FOUND: &str = "Recovery checkpoint: verify the path or symbol with one scoped lookup; use the observed location before retrying. An empty search is evidence, not a reason to repeat it unchanged.";
const HINT_SYNTAX: &str = "Recovery checkpoint: inspect the exact syntax diagnostic and smallest affected region, correct its structure, then rerun the same check.";
const HINT_EDIT_RETRY: &str = "Recovery checkpoint: refresh the exact edit region once, rebuild the edit against current content, and verify the resulting diff. Do not retry an unchanged failed patch.";
const HINT_EXEC_RETRY: &str = "Recovery checkpoint: identify what the failure disproves, choose one check that distinguishes the remaining causes, and change the attempted approach before retrying. Preserve the original acceptance criteria.";

/// Typed-diagnostic-first recovery guidance. When a producer attaches a [`Diagnostic`],
/// classification reads only `diagnostic.code` so changing human-readable error wording causes
/// zero behavioral change. Falls back to legacy prose matching only when `diagnostic` is `None`.
pub fn recovery_hint_for(
    tool: &str,
    diagnostic: Option<&crate::runtime::execution::Diagnostic>,
    output: &str,
) -> Option<&'static str> {
    use crate::runtime::execution::DiagnosticCode;
    if let Some(diagnostic) = diagnostic {
        if matches!(tool, "todo" | "codebase_memory" | "memory") {
            return None;
        }
        return match diagnostic.code {
            DiagnosticCode::PermissionDenied | DiagnosticCode::AuthRequired => {
                Some(HINT_PERMISSION)
            }
            DiagnosticCode::Timeout => Some(HINT_TIMEOUT),
            DiagnosticCode::EnvironmentUnavailable => Some(HINT_ENVIRONMENT),
            DiagnosticCode::NotFound => Some(HINT_NOT_FOUND),
            DiagnosticCode::SyntaxError => Some(HINT_SYNTAX),
            DiagnosticCode::Cancelled | DiagnosticCode::UnknownEffect => Some(
                "Recovery checkpoint: inspect affected state or process status before taking further action; interruption does not imply rollback.",
            ),
            DiagnosticCode::RateLimited | DiagnosticCode::Retryable | DiagnosticCode::Busy => Some(
                "Recovery checkpoint: transient contention or throttling occurred. Wait for backoff or inspect active work before retrying.",
            ),
            DiagnosticCode::Conflict => Some(
                "Recovery checkpoint: refresh the conflicting state before building a new change. Do not replay an unchanged failed mutation.",
            ),
            DiagnosticCode::ContextOverflow => {
                Some("Recovery checkpoint: narrow the request or compact context before retrying.")
            }
            DiagnosticCode::InvalidInput => None,
            DiagnosticCode::InternalFault | DiagnosticCode::Other => {
                if matches!(tool, "edit" | "ast_edit") {
                    Some(HINT_EDIT_RETRY)
                } else if EXECUTION_TOOLS.contains(&tool) {
                    Some(HINT_EXEC_RETRY)
                } else {
                    None
                }
            }
        };
    }
    let error = output.trim_start().to_lowercase();
    if mechanical(tool, &error) {
        return None;
    }
    let hint = if tool == "read"
        && (error.contains("line selector")
            || error.contains("range end")
            || error.contains("offset/limit"))
    {
        "Recovery checkpoint: repair the numeric line selector, not the filename. Use path:25-50 or separate offset/limit arguments; do not repeat the malformed path or search for it as a literal filename."
    } else if matches!(tool, "bash" | "bg")
        && (error.contains("no module named pytest")
            || error.contains("python requirement")
            || error.contains("command not found"))
    {
        HINT_ENVIRONMENT
    } else if error.contains("permission denied")
        || error.contains("approval denied")
        || error.contains("sandbox")
        || error.contains("outside the workspace")
    {
        HINT_PERMISSION
    } else if error.contains("timed out") || error.contains("timeout") {
        HINT_TIMEOUT
    } else if tool == "edit" && error.contains("expected a line number") {
        "Recovery checkpoint: fix the patch target, not the file. PUT N.=M: needs both endpoints; use PUT N.=N: for one line, PUT >N: to insert after it, or PUT >$: to append. Keep the latest read's header/tag and + body rows. Do not repeat the malformed target or reread unchanged content to fix syntax."
    } else if error.contains("not found") || error.contains("no such file") {
        HINT_NOT_FOUND
    } else if error.contains("syntax") || error.contains("parse") || error.contains("invalid json")
    {
        HINT_SYNTAX
    } else if matches!(tool, "edit" | "ast_edit") {
        HINT_EDIT_RETRY
    } else if EXECUTION_TOOLS.contains(&tool) {
        HINT_EXEC_RETRY
    } else {
        return None;
    };
    Some(hint)
}
#[cfg(test)]
mod tests;
