//! The agent runtime: one conversation, native tool calling, sessions, approvals, checkpoints,
//! compaction and (optionally) trajectory recording for the self-improvement loop.
//!
//! The same loop serves three callers: the interactive REPL and print mode (full context: memory,
//! skills, project files, persistent session) and the sealed gate (`run`: hermetic, ephemeral,
//! auto-approved, strict sandbox, nothing read from the user's environment).
pub mod base;
pub(in crate::agent) mod behavior;
pub mod compact;
pub mod memory;
pub mod model;
pub(in crate::agent) mod outcome;
pub(crate) mod prompts;
pub mod run;
pub mod safety;
pub mod tool_trace;
pub mod ui;
pub mod verify;
pub mod window;
pub mod workers;
pub mod workflow;
pub use outcome::completion::TurnOutcome;
pub mod modes;
#[cfg(test)]
mod verification_state_tests;
pub use verify::verification::test_targets::suggested_checks;
pub use verify::verification::{plan_with_runner, related_tests_with_runner};
pub use workers::live_tasks::{LiveTaskControl, WorkerActivity, WorkerActivityKind};

// Agent impl and helpers split out of this file by concern; private items are glob-imported so
// sibling modules keep resolving them through `crate::agent::`.
#[cfg(test)]
mod tests;

pub use base::helpers::{json_text, truncate};
#[cfg(any(test, feature = "test-support"))]
pub use behavior::failure_guidance::test_provider_failure;
pub use behavior::failure_guidance::user_failure_text;
pub use compact::compaction;
pub use memory::selfplay::{check_case, check_case_measured, selfplay_run};
pub use model::backend::{
    LocalWeightsUnavailable, Runtime, make_backend, make_session_backend, unconfigured_backend,
};
pub use run::call_summary::{legacy_tool_presentation, legacy_tool_result, summarize_call};
pub use run::coordination::{BoardPeer, CoordinationCarry, PeerBoard, PeerMessage, PeerSender};
pub use run::scheduling_replay::{SchedulingReplay, replay_scheduling};
pub use safety::approval;
pub use ui::surface::{Decision, NullUi, RequestPhase, Ui};
#[cfg(any(test, feature = "test-support"))]
pub use verify::repair_evidence::Tracker as RepairTracker;
pub use workflow::todo;

use base::helpers::*;
use memory::selfplay::*;
use model::backend::*;
use run::call_summary::*;
use run::dispatch::*;
use run::steering::*;
use ui::chat::*;
use verify::repair::*;

use crate::config::paths::Layout;
use crate::config::types::{Approval, Config, Event, SandboxMode, Version};
use crate::learn::verify::Check;
use crate::learn::worker;
use crate::llm::provider::{Backend, ProviderKind};
use crate::llm::{self, Chat, ToolCall};
use crate::runtime::tool_output::ToolOutput;
use crate::storage::checkpoint::Checkpoints;
use crate::storage::session::{self, Session};
use crate::storage::skills;
use crate::storage::store::Store;
use crate::tools::integrations::ext::{LifecycleEvent, Registry, ToolContext};
use crate::tools::knowledge::codebase::Codebase;
use crate::tools::knowledge::provenance::ProvenanceMemory;
use crate::tools::{self, Workspace};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};
use workflow::todo::TodoList;

#[derive(Debug)]
pub struct TurnReport {
    pub text: String,
    pub outcome: TurnOutcome,
    pub steps: u32,
    pub interrupted: bool,
    pub trajectory: Option<i64>,
}
impl run::engine::Terminal for TurnReport {
    fn prevent_completion(&mut self, reason: &str) {
        if self.outcome == TurnOutcome::Completed {
            self.outcome = TurnOutcome::Incomplete;
            self.text.push_str(&format!("\n{reason}"));
        }
    }
}
impl TurnReport {
    pub fn reached_step_limit(&self, max_steps: u32) -> bool {
        self.outcome == TurnOutcome::Incomplete && max_steps > 0 && self.steps >= max_steps
    }

    /// Whether automatic follow-up turns (goal continuations, `/loop` iterations) must stop and
    /// wait for the human: the turn was interrupted, asked a question, declared a blocker or
    /// failed. An incomplete turn keeps going; the callers' own stall and budget rules bound it.
    pub fn halts_automation(&self) -> bool {
        self.interrupted
            || matches!(
                self.outcome,
                TurnOutcome::Answered
                    | TurnOutcome::NeedsInput
                    | TurnOutcome::Blocked
                    | TurnOutcome::Failed
                    | TurnOutcome::Interrupted
            )
    }

    /// The report of a turn stopped by the user's interrupt after `steps` steps.
    pub(crate) fn interrupted(steps: u32) -> Self {
        Self {
            text: String::new(),
            outcome: TurnOutcome::Interrupted,
            steps,
            interrupted: true,
            trajectory: None,
        }
    }
}

struct PromptParts {
    soul: Option<String>,
    overrides: (Option<String>, Option<String>),
    context: Vec<window::context::ContextFile>,
    workspace_map: String,
    date_line: String,
    skills: String,
    memory: String,
    system_template: Option<window::prompt_template::Template>,
    system_template_error: Option<String>,
}

#[derive(Default, Debug, serde::Serialize)]
pub struct AgentMetrics {
    pub cached_tokens: u64,
    /// Main-agent responses in this runtime; transport retries and workers are not included.
    pub responses: u64,
    pub usage_reported_responses: u64,
    pub prompt_tokens: u64,
    pub output_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
    pub compactions: u64,
    pub tool_contract_errors: u64,
    pub artifacts_retrieved: u64,
    pub dynamic_tools_used: u64,
    pub truncated_recoveries: u64,
    /// Automatic focused-verification repair rounds actually executed.
    pub repair_attempts: u64,
    /// Main-agent schema offers and admitted executions; worker and extension calls are not included.
    pub tool_trace: tool_trace::ToolTraceCounts,
    pub turns_completed: u64,
    /// Time spent blocked on running work, so `/cost` shows what waiting cost.
    pub waiting: WaitMetrics,
}

/// Main-agent waiting in this runtime. An explicit wait is a tool call; a park
/// waits without any model request.
#[derive(Default, Debug, serde::Serialize)]
pub struct WaitMetrics {
    /// Explicit job and worker waits.
    pub tool_waits: u64,
    /// Job waits that ended on their timeout with the job still running.
    pub tool_wait_timeouts: u64,
    pub tool_wait_ms: u64,
    /// Repeated waits on the same target within a turn, without intervening work.
    pub repeated_waits: u64,
    /// Wake reasons for explicit job and worker waits, without user text or identifiers.
    pub wake_reasons: BTreeMap<&'static str, u64>,
    /// Controller waits for running work with no model requests.
    pub parked_waits: u64,
    pub parked_ms: u64,
}

/// Reviews and hints that may each fire once per user turn. They steer wording and one-time
/// deferrals only; none is evidence that a check ran or passed.
#[derive(Default)]
struct OncePerTurn {
    /// Early tool guidance must not spend the one corrective completion review.
    unattended_check_hint_sent: bool,
    /// Completion already asked for current evidence this turn.
    unattended_check_noted: bool,
    /// Completion was already deferred this turn. Local models get no further optional advice.
    local_completion_deferred: bool,
    /// The check-never-read-the-named-input deferral already fired this turn.
    unread_input_noted: bool,
    /// `shell.undo_snapshot` already said this turn that no pre-image could be taken.
    shell_undo_unavailable_noted: bool,
    /// `experimental.repro_first` already advised or refused once this turn.
    repro_first_fired: bool,
}

/// Effects of this turn that checkpoints cannot observe, and how much of them the last check
/// covered or the last report disclosed.
#[derive(Default)]
struct OutsideEffects {
    /// At least one tool settled with uncertain effects; never inferred from diagnostic prose.
    effects_unknown: bool,
    /// Something of this session that checkpoints do not observe may have written files.
    unobserved_work: bool,
    /// Some of that work ran without a pre-image to compare its changes with.
    uncompared_work: bool,
    /// Non-read-only shell attempts outside checkpoint observation.
    uncheckpointed_shell_commands: u64,
    disclosed_shell_commands: u64,
    /// Approval-requiring extension attempts that may have effects outside checkpoint observation.
    uncheckpointed_extension_calls: u64,
    disclosed_extension_calls: u64,
    /// Side-effect epochs covered by the last focused verification pass.
    checked_shell_commands: u64,
    checked_extension_calls: u64,
    uncheckpointed_extension_tools: std::collections::BTreeSet<String>,
    /// Potentially mutating reproduction attempts. They stale evidence like any shell effect,
    /// but cannot themselves count as the intervening change that fixes a reproduction.
    repro_shell_commands: u64,
}

/// Session `bg` job completions, and which running jobs a completion wait already handled.
struct BackgroundWaits {
    /// `bash` job completions not yet delivered to the model; sent once as a transient message
    /// in the next request (see `pump_subagents`, `run_loop`).
    notices: Vec<String>,
    /// Session `bg` jobs an unattended run was already told end with it, so the notice is not repeated.
    exit_bound_noticed: std::collections::BTreeSet<String>,
    /// Running `bash` jobs an unattended run already waited on for its bound. No user can steer
    /// that run, so later completion waits skip them instead of parking until the run deadline.
    unattended_wait_noticed: std::collections::BTreeSet<String>,
    /// Attended jobs already handed back for inspection; still block verified completion.
    attended_wait_noticed: std::collections::BTreeSet<String>,
    /// Maximum automatic park before asking the model to inspect a running job.
    max_wait: std::time::Duration,
    /// Last active background jobs/watches snapshot announced to the model; reset on compaction.
    last_notice: Option<String>,
    /// Whether jobs or workers were running at the last look, for crediting file changes.
    work_seen: bool,
    /// Session and durable jobs whose results are still owed; see `run::job_ledger`.
    ledger: run::job_ledger::State,
}

impl Default for BackgroundWaits {
    fn default() -> Self {
        Self {
            notices: Vec::new(),
            exit_bound_noticed: Default::default(),
            unattended_wait_noticed: Default::default(),
            attended_wait_noticed: Default::default(),
            max_wait: run::waiting::BACKGROUND_JOB_WAIT,
            last_notice: None,
            work_seen: false,
            ledger: Default::default(),
        }
    }
}

/// User direction received while a turn runs, by how far it has been processed.
#[derive(Default)]
struct SteeringQueues {
    /// Live steering the server accepted for the reply in flight; journaled after that reply.
    accepted_live: Vec<(Value, String)>,
    pending_tool: Vec<String>,
    /// Steering prepared while the turn optimizer is on, waiting for the drafter: the main stream
    /// holds the backend, so it is drafted and journaled at the next step boundary.
    undrafted: Vec<(Value, String)>,
}

/// Per-turn bookkeeping for what `todo done` checks at step boundaries.
#[derive(Default)]
struct StepChecks {
    once: OncePerTurn,
    effects: OutsideEffects,
    /// Last explicit wait in an uninterrupted series of waits.
    last_wait_target: Option<(String, String)>,
    /// Give each ready set one chance to redirect a wait, never a retry loop.
    suggested_work: Vec<String>,
    /// Actual non-bookkeeping tool attempts in this user turn, including failed investigations.
    observations: u64,
    /// An interrupt between calls closed the batch with explicit results for every pending call.
    interrupted_batch_settled: bool,
    /// A transient provider failure paused a settled turn. Keep the cause for the terminal receipt.
    provider_pause: Option<(String, &'static str)>,
    /// Peer/monitor callbacks carry observations from their existing task, not a fresh work request.
    autonomous_continuation: bool,
    /// Slow check commands and the last observed native-edit count; hints never authorize reuse.
    slow_checks: std::collections::BTreeMap<String, u64>,
    /// The related tests were already suggested in place of a whole test run.
    related_tests_suggested: bool,
    /// Consultation allowance and failure ledger span all repair reentries in this user turn.
    auto_escalation: verify::auto_escalation::AutoEscalation,
    visual: verify::visual::Review,
    /// A successful finish call can request review without accepting the turn's outcome.
    finish_accepted: bool,
    /// The checkpoint turn whose changed files the checks cover.
    turn: Option<u64>,
    /// Wall-clock admission time for comparing file modification times, not for budgeting.
    started_at: Option<std::time::SystemTime>,
    /// Successful file edits this turn, and how many of them the last check run covered.
    mutations: u64,
    checked: u64,
    /// Number of checkpointed edits whose bounded diff has been surfaced for review.
    diff_surfaced: u64,
    /// Exact configured checks whose most recent run failed; retain them across new edits.
    failed_checks: Vec<verify::verification::FocusedCheck>,
    failed: bool,
    evidence: verify::evidence::Ledger,
    /// Artifact-local Eval observations, kept separate from command and requirement evidence.
    eval_checks: verify::eval_checks::History,
    /// Failed runs of files changed this turn, open until the file changes or the same consumer passes.
    failed_runs: verify::failed_runs::FailedRuns,
    /// The latest `bash` command that put a process in the background with `&` without waiting
    /// for it. Its process group was stopped when the call returned; an unattended completion is
    /// deferred once so a service the task needs can be restarted under `bg`.
    stopped_shell_job: Option<String>,
    /// Failing test names seen in this turn's `bash`, `eval` and `verify` output, so a later check
    /// that excludes one of them is not counted as passing.
    failed_tests: std::collections::BTreeSet<String>,
    /// Failing test names in each focused check's latest output, keyed by command.
    check_failures: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
    /// Background check results that differ from the previous run, sent with the next request.
    background_changes: Vec<String>,
    /// Named inputs present before dispatch, with an optional pre-existing record to sample.
    requested_inputs: BTreeMap<String, Option<(PathBuf, std::time::SystemTime, u64)>>,
    /// Named inputs observed through shell or Eval, not caller-file read receipts.
    inspected_inputs: std::collections::BTreeSet<String>,
    /// Suppress further permission reminders after a prompt or refusal.
    permission_prompt_closed: bool,
    /// At most one local advisory awaiting a reply; never consulted by verification gates.
    repair_brief: Option<verify::checks::RepairBrief>,
    /// Revision of the latest successful foreground shell check explicitly declared or configured.
    shell_check_passed: Option<verify::evidence::Revision>,
    /// Declared `check_paths` of that pass and the content of every file it covers. `None` is
    /// unknown, never unchanged.
    shell_check_covers: Option<(Vec<String>, verify::inputs::Snapshot)>,
    /// Reason the latest passing foreground `bash check:true` call on a revision did not earn credit.
    shell_check_rejected: Option<(verify::evidence::Revision, &'static str)>,
    /// How many `shell_check_runs` preceded the latest check that exited 0 in a form that earns no
    /// credit but showed no failure. A failure before it no longer blocks; completion discloses it.
    ambiguous_pass_after: Option<usize>,
    /// A foreground validation attempt exited 127. Never itself evidence of a code defect.
    validation_launch_gap: bool,
    /// A validation attempt could not start its directly invoked runner.
    validation_runner_missing: bool,
    /// Strongest current inspection, distinct from a behavioral check.
    inspection: Option<(verify::evidence::Revision, verify::checks::Inspection)>,
    /// Evidence gap accepted at completion and disclosed without recording a pass.
    accepted_evidence_gap: Option<String>,
    /// `bash` calls marked `check` that ran to an exit this turn, as `(command, passed, revision)`,
    /// so the turn report lists them beside focused checks.
    shell_check_runs: Vec<(String, bool, verify::evidence::Revision)>,
    /// The last counted shell check timed out rather than returning a verdict.
    shell_check_timed_out: bool,
    /// The fresh-context review of this turn's computed result.
    result_review: verify::result_review::ResultReview,
    /// Passed `bash` checks `verify` can rerun by name. Unlike acceptance helpers they are never
    /// selected by the completion gate on their own.
    saved_checks: Vec<verify::verification::FocusedCheck>,
    /// Check command to its text plus the saved script it ran, as of its latest run. Only commands
    /// that ran a saved script are listed.
    checked_scripts: std::collections::BTreeMap<String, String>,
    /// Absolute paths of inline scripts saved this turn.
    saved_scripts: Vec<PathBuf>,
    /// Model-authored acceptance helpers, distinct from operator/task-provided checks.
    registered_acceptance: Vec<verify::verification::FocusedCheck>,
    /// Resolved path each attached `write`/`edit` acceptance helper targeted, keyed by command.
    registered_acceptance_paths: std::collections::BTreeMap<String, String>,
    registered_checked: Option<verify::evidence::Revision>,
    /// Bounded last helper failures, for concise notices without reusing failed evidence.
    registered_failures: Vec<(
        verify::verification::FocusedCheck,
        verify::verification::CheckStatus,
        String,
    )>,
    /// Empty `grep`/`glob` results this turn, forgotten whenever the workspace revision moves.
    empty_searches: run::search_frontier::EmptySearches,
    /// Workspace-relative files successfully read this turn; they clear caller obligations.
    visited_paths: std::collections::BTreeSet<String>,
    /// Paths the latest admitted request asks to run, and the runs observed for them.
    targets: verify::targets::Targets,
    /// A bash test command failed or a `check` result was `code_failed` this turn.
    reproduced: bool,
    /// `experimental.outcome_gradient_rounds` error-count history for this turn.
    outcome_gradient: run::outcome_gradient::Gradient,
    /// `experimental.fault_witness` and `experimental.edit_bisection_runs` results this turn.
    counterfactual: verify::counterfactual::State,
}
impl StepChecks {
    fn revision(&self) -> verify::evidence::Revision {
        [
            self.mutations,
            self.effects.uncheckpointed_shell_commands,
            self.effects.uncheckpointed_extension_calls,
        ]
    }
    /// Monotonic count of every effect generation in `revision`: a checkpointed edit, an opaque
    /// shell command or a possibly-modifying extension call each advance it.
    fn effect_epoch(&self) -> u64 {
        self.revision().iter().sum()
    }
    fn fix_revision(&self) -> verify::evidence::Revision {
        let mut revision = self.revision();
        revision[1] -= self.effects.repro_shell_commands;
        revision
    }
    /// A model-written reproduction may have effects a checkpoint does not observe.
    fn note_repro_run(&mut self) {
        self.effects.repro_shell_commands += 1;
        self.effects.uncheckpointed_shell_commands += 1;
        self.effects.disclosed_shell_commands += 1;
    }
    fn clean(&self) -> bool {
        self.checks_current() && !self.uncheckpointed_pending()
    }
    fn checks_current(&self) -> bool {
        (self.checked > 0
            || self.effects.checked_shell_commands > 0
            || self.effects.checked_extension_calls > 0)
            && self.checked == self.mutations
            && !self.failed
            && self.failed_checks.is_empty()
            && self.effects.checked_shell_commands == self.effects.uncheckpointed_shell_commands
            && self.effects.checked_extension_calls == self.effects.uncheckpointed_extension_calls
    }
    fn record_checked(&mut self) {
        self.checked = self.mutations;
        self.effects.checked_shell_commands = self.effects.uncheckpointed_shell_commands;
        self.effects.checked_extension_calls = self.effects.uncheckpointed_extension_calls;
    }
    fn uncheckpointed_pending(&self) -> bool {
        self.effects.uncheckpointed_shell_commands > self.effects.disclosed_shell_commands
            || self.effects.uncheckpointed_extension_calls > self.effects.disclosed_extension_calls
    }
    fn has_uncheckpointed_operations(&self) -> bool {
        self.effects.uncheckpointed_shell_commands > 0
            || self.effects.uncheckpointed_extension_calls > 0
    }
    fn include_failed_checks(
        &mut self,
        root: &Path,
        checks: &mut Vec<verify::verification::FocusedCheck>,
    ) {
        // A Python syntax obligation for a file renamed or deleted since the failure is obsolete.
        self.failed_checks
            .retain(|failed| !verify::verification::obsolete_check(root, failed));
        for failed in &self.failed_checks {
            if !checks.iter().any(|check| check.command == failed.command) {
                checks.push(failed.clone());
            }
        }
    }
    fn status(&self) -> Value {
        let phase = if self.failed {
            "checks_failed"
        } else if self.uncheckpointed_pending() {
            "uncheckpointed_operations_pending_review"
        } else if self.has_uncheckpointed_operations() {
            "uncheckpointed_operations_disclosed_not_verified"
        } else if self.mutations == 0 {
            "no_edits"
        } else if self.checked < self.mutations {
            "edited_unchecked"
        } else if self.diff_surfaced < self.mutations {
            "checks_passed_diff_surfaced_review_pending"
        } else {
            "checks_passed_diff_surfaced"
        };
        json!({
            "phase":phase,
            "mutations":self.mutations,
            "checked_mutations":self.checked,
            "diff_surfaced_mutations":self.diff_surfaced,
            "uncheckpointed_shell_commands":self.effects.uncheckpointed_shell_commands,
            "disclosed_shell_commands":self.effects.disclosed_shell_commands,
            "uncheckpointed_extension_calls":self.effects.uncheckpointed_extension_calls,
            "disclosed_extension_calls":self.effects.disclosed_extension_calls,
            "uncheckpointed_extension_tools":self.effects.uncheckpointed_extension_tools,
            "failed_checks":self.failed_checks.iter().map(|check| &check.name).collect::<Vec<_>>()
        })
    }
}

/// The Type a user turn belongs to. Its id is kept on the message; its briefing is model-only context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeContext {
    pub id: String,
    pub briefing: Option<String>,
}
pub use window::identity::{IdentityContext, IdentityDocRef, IdentityFileRef, IdentityLinkRef};
pub use window::workspace_state::{ClientBrowserFocus, ClientContext, ClientFileFocus};

pub struct Agent<'a> {
    cancellation: crate::runtime::cancellation::SessionCancellation,
    config: &'a Config,
    auth_config: Config,
    omni_runtime: crate::llm::decision::runtime::Runtime,
    /// Owned so a turn can move it into `run_loop` without conflicting with `&mut self`.
    backend: Option<Backend>,
    /// Cached local backend and the model it serves, for a role that has its own model.
    subagent_backend: Option<(String, Backend)>,
    /// Lazily created, cached side backends for role-routed requests (compaction, …).
    role_backends: BTreeMap<String, Backend>,
    /// Context the serving endpoint reports as currently loaded; may be far below the configured window.
    context_cap: Option<u32>,
    /// Prompt ceiling learned when the local server ran out of memory prefilling a request (Metal
    /// OOM, oMLX guard): the loaded window overstates what this machine can serve. Cleared with
    /// `context_cap` whenever the route or model changes.
    memory_ceiling: Option<u32>,
    /// The configured route's backend-bound state: fallback cooldown and the primary's loaded cap.
    route: model::route::ActiveRoute,
    layout: Option<Layout>,
    session: Session,
    workspace: Workspace,
    /// Pluggable tools (web, MCP, LSP, …); empty for hermetic agents.
    ext: Registry,
    background: BackgroundWaits,
    steering: SteeringQueues,
    /// Bounded `additional_context` notes from lifecycle hooks, delivered once as transient
    /// notes in the next request (see `queue_hook_context`).
    hook_context: Vec<String>,
    peer_state: run::coordination::State,
    monitor_state: run::monitoring::State,
    work_wake: run::work_wake::State,
    /// Build/test results shared with peer sessions through the run ledger.
    shared_runs: verify::shared_runs::State,
    todo: TodoList,
    memory: Option<Arc<ProvenanceMemory>>,
    memory_runtime: Option<Arc<crate::storage::memory_backend::MemoryRuntime>>,
    codebase: Option<Arc<Codebase>>,
    /// A worker's handle on its owner's project index, for searches and post-edit hints only. The
    /// saved notes, checks and guardrails behind `codebase` stay with the owner.
    worker_index: Option<Arc<Codebase>>,
    guardrails: memory::knowledge::GuardrailState,
    /// Per-turn code diffs searchable across sessions (`code_history`); `None` when disabled.
    history: Option<Arc<crate::tools::knowledge::history::ChangeHistory>>,
    experience: Option<Arc<crate::storage::experience::Experience>>,
    assistance: model::assistance::State,
    checkpoints: Option<Arc<Checkpoints>>,
    store: Option<&'a Store>,
    version: Version,
    system: String,
    system_messages: Vec<Value>,
    agents_messages: Vec<Value>,
    parts: PromptParts,
    approval: crate::config::types::LiveApproval,
    always: Vec<safety::approval::PermissionRule>,
    plan_mode: bool,
    session_cost: Option<f64>,
    pending_plan: Option<String>,
    /// Session-only model override set by `/switch`; the config on disk is never written.
    model_override: Option<Config>,
    /// While plan mode applies the `plan` model role: the `model_override` in force before it, restored
    /// when plan mode ends. `None` when the plan model is not in force.
    plan_model_prior: Option<Option<Config>>,
    /// Most recent plan submitted through `exit_plan`, so `/plan-review` can re-surface it.
    latest_plan: Option<String>,
    /// Actual nested human input awaiting projection onto its enclosing durable tool message.
    callback_question_results: Vec<Value>,
    pending_context_rollover: Option<window::context_notes::NewContextRequest>,
    exploration: workflow::exploration::Lifecycle,
    modes: modes::State,
    context_notes_reminder_boundary: Option<String>,
    /// Side-request cache namespace of the maintenance run in progress, so every summary chunk of
    /// one compaction shares a cache identity instead of minting a fresh one per call.
    active_side_namespace: Option<String>,
    context_rule_catalog: Option<Arc<safety::rules::Catalog>>,
    interrupt: Arc<AtomicBool>,
    /// User-triggered mid-thought steering: cancels active reasoning and retries at minimal effort.
    wrap_up_thinking: Arc<AtomicBool>,
    hermetic: bool,
    /// Set when this agent is a worker: its assignment, fixed tools and instructions.
    grant: Option<workers::child::Grant<'a>>,
    /// Overrides the trajectory domain (self-play records as `selfplay:<family>`).
    domain_override: Option<String>,
    trajectory: Option<(i64, String, String)>,
    last_trajectory: Option<i64>,
    /// Actual inference requests paired with eligible targets from the current turn.
    training_capture: memory::training::Capture,
    logging: bool,
    /// Outcomes of recognised check commands (tests, builds, linters) run during the turn.
    verifications: Vec<bool>,
    /// Pass/fail of each behavioral check run this turn; all-passing clean turns record `checks:behavioral`.
    behavioral_checks: Vec<bool>,
    step_checks: StepChecks,
    /// Controller-owned, never derived from untrusted tool output metadata.
    portable_callback_intercepted: bool,
    edit_preview_intercepted: bool,
    /// Round-local exact one-shot choices, never permission rules.
    pending_batch_approvals: Vec<(ToolCall, bool)>,
    /// Narrow direct web approvals during a research round. Never grants access.
    ask_before_web: bool,
    pending_check: Option<verify::checks::PendingCheck>,
    /// `edit`/`write` `verify` entries of the current assistant batch.
    verify_batch: verify::verify_tool::VerifyBatch,
    cur_step: u32,
    pub last_prompt_tokens: u64,
    context_meter: window::context_meter::ContextMeter,
    /// How many conversation messages the request behind `last_prompt_tokens` carried.
    reported_messages: usize,
    step_probe: Option<crate::learn::probe::StepProbe>,
    enabled_tools: HashSet<String>,
    /// Task-scoped specialist selection; never durable pins or execution authority.
    tool_routing: run::tool_exposure::ToolRouting,
    /// Retry floor left by an automatic compaction that could not shrink the request. It seeds the
    /// next turn so a new user message does not rerun a method chain that just failed.
    compaction_retry_carry: Option<u64>,
    lean_tools: bool,
    /// `[assistance.local]` escalation reached this session (see `local_profile`).
    local_escalation: model::local_profile::Escalation,
    /// `[assistance.local]` per-session server facts, phase state and unsaved evidence.
    local_session: model::local_profile::LocalSession,
    metrics: AgentMetrics,
    usage_scope: llm::usage::Scope,
    /// Prompt-cache warmer for `cache.warm`; `None` while warming is off.
    cache_warm: Option<model::cache_warm::CacheWarm>,
    preparation: model::preparation::State,
    compaction_runtime: compact::compaction_runtime::CompactionRuntime,
    memory_controller: memory::memory_controller::Controller,
    usage_cost_base: f64,
    /// Warn-threshold crossing for session spend, armed lazily from the first observed total.
    session_cost_warn: Option<run::turn::cost_warn::Crossing>,
    last_auto_thinking: Option<String>,
    workflow_metrics: std::cell::RefCell<crate::learn::measure::Metrics>,
    efficiency_metrics: workflow::efficiency::Metrics,
    session_review: behavior::session_review::Review,
    /// Session-wide count of prompt-prefix resets by cause; see [`Agent::prefix_resets`].
    prefix_resets: std::collections::BTreeMap<&'static str, u64>,
    workflow_started: Instant,
    task_policy: crate::learn::task_policy::Policy,
    request_phase: crate::adaptive::State,
    repair_tracker: verify::repair_evidence::Tracker,
    repair_sequence: u64,
    task_packet: workers::task_packet::PacketCache,
    live_tasks: workers::live_tasks::LiveTasks,
    workflow_contracts: workers::contracts::Ledger,
    side_questions: workers::side_questions::Questions,
    superseded: workflow::evidence::Supersession,
    legacy_memory_migrated: bool,
    /// The Type the next user turn was written in; set by the RPC layer for that turn only.
    pending_type: Option<TypeContext>,
    /// Transient UI state attached by a client (e.g. Dial Desktop) for the active turn only.
    active_client_context: Option<ClientContext>,
    /// An additional per-turn restriction; never changes launch or persisted permissions.
    turn_no_tools: bool,
    /// Shared with the interactive client's playback lane only for its current turn.
    spoken_replies: Option<Arc<AtomicBool>>,
    /// Active Identity persona attached by a client (e.g. Dial Desktop) for the active turn only.
    active_identity_context: Option<IdentityContext>,
    /// Read-only resource root temporarily mounted for `active_identity_context`.
    identity_read_only_root: Option<PathBuf>,
    /// Last workspace VCS snapshot announced to the model, so unchanged state is not repeated.
    last_vcs_notice: Option<String>,
    /// The turn's version-control probe while it runs beside admission.
    vcs_probe: Option<std::thread::JoinHandle<window::workspace_state::VcsState>>,
    /// Local date string embedded in the cached system prompt; checked at turn start for midnight rollover.
    session_date: String,
    /// Last active route/runtime-limits snapshot announced to the model; reset on compaction.
    last_route_notice: Option<String>,
    /// Cached capability of the active backend while `self.backend` is borrowed by the turn loop.
    image_input_supported: bool,
    request_prefix: window::request_prefix::Tracker,
    /// The workspace files as the last turn left them; during a turn, as it found them. The next
    /// scan reads only the files that changed since.
    file_snapshot: Option<run::turn_loop::file_changes::Baseline>,
    /// True while this agent owns the session lifecycle: `session_start` has been fired for the
    /// session and `session_end` is due when the agent goes away.
    session_lifecycle: bool,
}

#[cfg(test)]
mod subscription_tests;

#[cfg(test)]
mod extension_sdk_tests;
