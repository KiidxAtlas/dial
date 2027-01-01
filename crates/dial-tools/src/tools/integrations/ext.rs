//! Pluggable tools: anything beyond the file/shell built-ins that is not tied to the agent loop's
//! own state (todo, memory, skills, task).
//!
//! A tool implements [`Tool`], and [`Registry::standard`] is the only place that lists them. The
//! agent asks the registry for schemas, approval requirements and execution, so adding a tool
//! touches the tool's own module plus one line in the registry.

use crate::config::types::Config;
use crate::tools::{ToolOutput, Workspace};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

/// Tools owning processes and watches that must outlive an agent rebuilt for the same session.
const LIVE_PROCESS_TOOLS: [&str; 2] = ["bg", "monitor"];

/// Authorizes `(tool, paths, unbounded_effects)` before a native tool mutates or starts a process.
pub type MutationAuthorizer<'a> =
    &'a dyn Fn(&str, &[std::path::PathBuf], bool) -> Result<(), String>;

/// Everything a tool may use while running. Tools hold no reference to the agent itself.
pub struct ToolContext<'a> {
    pub workspace: &'a Workspace,
    pub config: &'a Config,
    /// Controller-owned authorization for targets discovered inside native tools.
    /// Missing authority permits inspection, never native mutation or process startup.
    pub mutation_authorizer: Option<MutationAuthorizer<'a>>,
    /// Controller-owned user confirmation for effects a tool gates on its own (for example, computer actions).
    /// `None` means no interactive owner is attached; the tool must refuse. The argument is a summary of the action.
    pub confirm: Option<&'a dyn Fn(&str) -> bool>,
}
impl ToolContext<'_> {
    pub fn authorize_mutation(
        &self,
        tool: &str,
        paths: &[std::path::PathBuf],
        unbounded_effects: bool,
    ) -> Result<(), String> {
        let authorize = self.mutation_authorizer.ok_or_else(|| {
            "native mutation requires execution-controller authorization".to_owned()
        })?;
        authorize(tool, paths, unbounded_effects)
    }
}

/// Version of the public extension-tool lifecycle API.
pub const EXTENSION_API_VERSION: u32 = 1;

/// A sanitized lifecycle event emitted by the agent for observational integrations.
///
/// Event producers should only populate these fields with identifiers and status, never prompts,
/// source contents, arguments, credentials, or tool output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifecycleEvent {
    pub event: String,
    pub session_id: Option<String>,
    pub turn_id: Option<String>,
    pub tool_name: Option<String>,
    pub is_error: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct ToolEvent {
    pub kind: String,
    pub name: String,
    pub text: String,
    pub artifact: Option<String>,
}

/// Adapt setup's diagnostic lines to the existing, public tool-progress channel. Installer
/// output can contain private paths, URLs, credentials or arbitrary package-manager text.
#[derive(Clone, Copy)]
pub(crate) struct InstallProgress<'a> {
    pub name: &'a str,
    pub emit: &'a (dyn Fn(ToolEvent) + Sync),
}

impl InstallProgress<'_> {
    pub fn phase(self, text: &str) {
        (self.emit)(ToolEvent {
            kind: "progress".into(),
            name: self.name.into(),
            text: text.into(),
            artifact: None,
        });
    }

    pub fn lines(self, component: &'static str) -> impl FnMut(&str) {
        // A managed runtime lookup can hit the cache without ever starting an install.
        let mut started = false;
        move |line| {
            if !started {
                self.phase(&format!("Installing {component}…"));
                started = true;
            }
            let phase = match line {
                "Verifying archive checksum…" => "Verifying download…",
                "Archive verified (SHA-256). Unpacking…" => "Unpacking…",
                "checking that it works" => "Checking installation…",
                line if crate::setup::deps::run::is_archive_progress(line) => line,
                _ => return,
            };
            self.phase(&format!("{component} · {phase}"));
        }
    }
}

/// Code-mode requests return to the execution owner's controller. A tool never
/// receives direct registry access or an approval-bypassing executor.
#[derive(Debug, Clone)]
pub enum ToolCallback {
    Schemas,
    Call { name: String, arguments: Value },
}

impl ToolCallback {
    /// How many calls this request counts as against a cell's callback limit.
    pub fn entries(&self) -> usize {
        match self {
            Self::Call { name, arguments } if name == crate::tools::exec::eval::BATCH_CALLBACK => {
                arguments["calls"]
                    .as_array()
                    .map_or(1, |calls| calls.len().max(1))
            }
            _ => 1,
        }
    }
}

/// How a call may be scheduled within one assistant batch. Shared calls between exclusive
/// barriers run concurrently; an exclusive call waits for everything before it and blocks
/// everything after it until it finishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Concurrency {
    Shared,
    Exclusive,
}

pub trait Tool: Send + Sync {
    /// Trusted scheduling resources, independent of approval and read-only hints. Return None
    /// for external/unbounded effects. Mutators must use ToolContext::authorize_mutation for
    /// every computed effect; the controller rejects effects beyond these declared files.
    fn resources(
        &self,
        _workspace: &Workspace,
        _args: &Value,
    ) -> Option<crate::tools::surface::resources::Access> {
        None
    }
    /// Unique name the model calls; also the entry in `harness.tools` that enables it.
    fn name(&self) -> &str;

    /// OpenAI-style function schema: `{"type":"function","function":{...}}`.
    fn schema(&self) -> Value;

    /// Current advisory execution prerequisites. Implementations may inspect configuration and
    /// already-held runtime state only: no startup, installation, network or execution probes.
    /// This never grants permission, and unknown is preferable to guessing from missing metadata.
    fn readiness(&self, _config: &Config) -> crate::tools::surface::catalog::Readiness {
        crate::tools::surface::catalog::Readiness::Unknown
    }

    /// Semantic behavior revision, independent of the extension SDK and schema fingerprint.
    /// Increment when identical arguments can acquire a different meaning.
    fn contract_revision(&self) -> u32 {
        1
    }

    /// Explicit compatibility for settled historical calls. This never permits re-execution,
    /// weakens current schema validation, or changes the durable original record.
    fn accepts_historical_contract(
        &self,
        _recorded: &crate::tools::surface::contracts::Identity,
    ) -> bool {
        false
    }
    /// Deterministic projection of a settled old call; never executes the call or changes its journal.
    fn project_historical_call(
        &self,
        _recorded: &crate::tools::surface::contracts::Identity,
        _call: &crate::tools::surface::contracts::HistoricalCall,
    ) -> Option<crate::tools::surface::contracts::HistoricalCall> {
        None
    }

    /// Portable equivalents of tool-owned call and result renderer hooks.
    fn render_call(&self, args: &Value) -> crate::tools::surface::presentation::Presentation {
        crate::tools::surface::presentation::render_call(self.name(), args)
    }
    fn render_result(
        &self,
        args: &Value,
        output: &ToolOutput,
    ) -> crate::tools::surface::presentation::Presentation {
        let mut view = self.render_call(args);
        let result = crate::tools::surface::presentation::render_result(self.name(), args, output);
        view.facts.extend(result.facts);
        view
    }

    /// The completed execution's state; renderers cannot change it.
    fn outcome(&self, args: &Value, output: &ToolOutput) -> crate::runtime::Phase {
        crate::tools::surface::outcome::result_phase(self.name(), args, output)
    }

    /// Whether this call changes anything or reaches outside the workspace and so needs approval.
    fn needs_approval(&self, args: &Value) -> bool;
    /// The tool's provider declares it read-only (for example MCP `annotations.readOnlyHint`).
    /// Read-only subagents are offered such tools. The hint bypasses approval only where the
    /// provider's config trusts it (MCP `trust_read_only_hint`); it is never a boundary by itself.
    fn read_only_hint(&self) -> bool {
        false
    }
    /// Whether a registered host tool stays deferred (discoverable via `tools`) instead of being
    /// eagerly added to the offered set on registration.
    fn defer_loading(&self) -> bool {
        false
    }
    /// Whether this operation may change workspace files outside `Workspace`'s write observer.
    /// The default is conservative for approval-requiring tools; integrations backed only by
    /// external state should return false.
    fn may_modify_workspace(&self, args: &Value) -> bool {
        self.needs_approval(args)
    }
    /// Explicit opt-in for a finite, nonmutating native operation to run as an owned `bg` job.
    /// The controller still validates and authorizes the exact call. Implementations must not
    /// require live controller callbacks; mutable cancellation state must be session-forkable.
    fn supports_background(&self, _args: &Value) -> bool {
        false
    }
    /// Fork owned background cancellation state, where needed. A shared immutable implementation
    /// may return `None`; this is called only after explicit background admission.
    fn fork_background(
        &self,
        _cancel: Arc<std::sync::atomic::AtomicBool>,
    ) -> Option<Arc<dyn Tool>> {
        self.fork_session()
    }
    /// Owns the workspace mutation barrier internally. The controller must not
    /// acquire the same non-reentrant lock around this tool's operation.
    fn manages_workspace_serialization(&self) -> bool {
        false
    }
    /// Scheduling class for this call. Shared calls must have no side effects and must not depend
    /// on effects of sibling calls in the same batch; approvals and hooks still apply. The default
    /// follows the provider's read-only declaration (MCP `readOnlyHint`, extension manifests).
    fn concurrency(&self, _args: &Value) -> Concurrency {
        if self.read_only_hint() {
            Concurrency::Shared
        } else {
            Concurrency::Exclusive
        }
    }
    /// A pure wait (no work of its own to finish): queued user steering ends it early through the
    /// per-call cancel flag and `signals::wait_interrupted()`.
    fn interruptible(&self, _args: &Value) -> bool {
        false
    }
    /// The controller's launch mode: a print or RPC run nobody can steer or interrupt. Tools that
    /// wait without a caller-supplied bound use it to keep such waits bounded.
    fn set_unattended(&self, _unattended: bool) {}
    /// Whether the controller has marked this session as unattended.
    fn is_unattended(&self) -> bool {
        false
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> ToolOutput;

    /// Local project-fact search for a controller that has already authorized this memory owner.
    /// Other tools cannot supply facts to ranked workspace search.
    fn project_memory_search(
        &self,
        _root: &std::path::Path,
        _query: &str,
        _limit: usize,
        _max_bytes: usize,
    ) -> Option<anyhow::Result<Value>> {
        None
    }

    fn call_streaming(
        &self,
        ctx: &ToolContext,
        args: &Value,
        _on_event: &(dyn Fn(ToolEvent) + Sync),
        _cancel: &std::sync::atomic::AtomicBool,
    ) -> ToolOutput {
        self.call(ctx, args)
    }
    /// Whether this tool can suspend code execution for controller-authorized calls.
    /// Ordinary integrations use the streaming lifecycle without callback access.
    fn supports_tool_dispatch(&self) -> bool {
        false
    }
    fn call_with_dispatch(
        &self,
        ctx: &ToolContext,
        args: &Value,
        on_event: &(dyn Fn(ToolEvent) + Sync),
        cancel: &std::sync::atomic::AtomicBool,
        _adopt: &dyn Fn(crate::tools::exec::background::AdoptedJob) -> Result<String, String>,
        _dispatch: &mut dyn FnMut(ToolCallback) -> ToolOutput,
    ) -> ToolOutput {
        self.call_streaming(ctx, args, on_event, cancel)
    }
    fn drain_notifications(&self) -> Vec<ToolEvent> {
        Vec::new()
    }
    /// Whether this tool owns approved, unexpired application watches.
    fn has_monitors(&self) -> bool {
        false
    }
    /// Poll bounded incremental output; returned diagnostics are untrusted source data.
    fn poll_monitors(&self) -> Vec<String> {
        Vec::new()
    }
    /// Revoke watches when the user replaces the task; never stop the observed application.
    fn stop_monitors(&self) {}
    /// Session-owned asynchronous work which is still running between controller turns.
    /// Stateless tools have no pending wake; process owners report their actual live state.
    fn has_live_work(&self) -> bool {
        false
    }
    /// Non-consuming wake predicate for a controller waiting on another owner.
    fn has_job_event(&self) -> bool {
        false
    }
    /// Bounded new output from this session's jobs, for the next model request only.
    /// Independent of UI delivery; previews never consume explicit `bg output` reads.
    fn take_live_job_previews(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    /// First failure-line diagnostic from each still-running background pipe shell.
    /// Independent of explicit output; a match is not an exit status.
    fn take_live_job_failures(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    /// Commands expected to finish that have gone idle, with what was observed. Advisory: a job can
    /// be idle because its work happens elsewhere.
    fn take_live_job_stalls(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    /// Names of `bash`-started jobs this session still awaits. A turn ending while any remain
    /// waits for them (see `await_work`), and `finish completed` is refused.
    fn awaited_work(&self) -> Vec<String> {
        Vec::new()
    }
    /// The subset of [`awaited_work`](Self::awaited_work) the caller explicitly sent to the
    /// background (`bash background: true`). An unattended run reports these at once instead of
    /// waiting on them: the caller already chose not to block on them.
    fn requested_background_work(&self) -> Vec<String> {
        Vec::new()
    }
    /// Running jobs this session owns but does not await, as `name (command)`: named services
    /// and watchers started explicitly. They end with the session, so an unattended run is told
    /// about them before it ends (see `Agent::await_background_jobs`).
    fn session_work(&self) -> Vec<String> {
        Vec::new()
    }
    /// Interrupt an active blocking operation without acquiring its session mutex.
    fn cancel_operation(&self) {}

    /// Give a child execution its own mutable tool session. Stateless tools and
    /// shared request-multiplexed services may return `None` to share this instance.
    /// Tools owning a process, REPL or workspace-rooted client must return a fresh
    /// instance so child cancellation cannot stop a parent or sibling operation.
    /// Edit write-through (LSP) follows the forked owner, so a child's edits never reach its parent's servers.
    fn fork_session(&self) -> Option<Arc<dyn Tool>> {
        None
    }

    /// Whether this tool can serve a session rooted at `root`. Tools bound to one project's
    /// state (caches, change history) return false for other roots, such as an isolated worker's
    /// copy, so they are not offered where every call would fail.
    fn serves_root(&self, _root: &std::path::Path) -> bool {
        true
    }

    /// Write explicit interactive keyboard input to a user-attached PTY owned by this tool.
    fn attach_user_pty(&self, _name: &str, _bytes: &[u8]) -> Result<usize, String> {
        Err("this tool does not own interactive PTY jobs".into())
    }
    /// Snapshot a running terminal job. An instance id prevents following a reused name.
    fn job_pty_view(&self, _name: &str, _instance: Option<&str>) -> Result<JobPtyView, String> {
        Err("this tool does not own interactive PTY jobs".into())
    }
    /// Deliver explicitly confirmed input only to the matching running terminal instance.
    fn job_pty_input(&self, _name: &str, _instance: &str, _bytes: &[u8]) -> Result<usize, String> {
        Err("this tool does not own interactive PTY jobs".into())
    }
    /// Write to the open stdin pipe of exactly this [`JobEntry::instance`]; terminals are refused.
    fn job_pipe_input(&self, _name: &str, _instance: u64, _bytes: &[u8]) -> Result<usize, String> {
        Err("this tool does not own jobs with a stdin pipe".into())
    }
    /// Job table and the rendered screen of `attached` (a PTY job), for the interactive jobs panel.
    /// Tools without background jobs return `None`.
    fn jobs_view(&self, _attached: Option<&str>) -> Option<JobsView> {
        None
    }
    /// Stop a background job this tool owns, at the user's explicit request (the `/watch` pane).
    /// Returns what was stopped. Tools without background jobs refuse.
    fn kill_job(&self, _name: &str) -> Result<String, String> {
        Err("this tool does not own background jobs".into())
    }
    /// Stop only the native job instance shown in a reviewed inventory.
    fn kill_reviewed_job(&self, _name: &str, _instance: u64) -> Result<String, String> {
        Err("this tool does not support reviewed job stopping".into())
    }
    /// Dismiss an observed terminal job from retained history; never stops live work.
    fn dismiss_job(&self, _name: &str) -> Result<String, String> {
        Err("this tool does not own dismissible job history".into())
    }
    /// Whether [`Self::adopt_job`] would currently accept a job (capacity, not job validity).
    /// A refused hand-off drops, and so stops, the job, so callers check this first.
    #[doc(hidden)]
    fn accepts_adoption(&self) -> bool {
        false
    }
    /// Transfer a foreground shell command or native cell to a managed background owner.
    #[doc(hidden)]
    fn adopt_job(
        &self,
        _job: crate::tools::exec::background::AdoptedJob,
    ) -> Result<String, String> {
        Err("this tool does not accept foreground jobs".into())
    }

    /// Version of this tool's public extension lifecycle contract.
    fn extension_api_version(&self) -> u32 {
        EXTENSION_API_VERSION
    }

    /// Event names this tool is configured to observe. Empty by default.
    fn lifecycle_hooks(&self) -> &[String] {
        &[]
    }

    /// Key of the event stream this tool delivers through. Tools that share one stream (every
    /// tool of one MCP server) return the same key so an event is delivered once per stream.
    fn lifecycle_channel(&self) -> Option<&str> {
        None
    }

    /// Observes a sanitized lifecycle event. Implementations must not affect tool behavior.
    fn on_lifecycle_event(&self, _event: &LifecycleEvent) {}
}

/// A bounded, plain-text projection of an owned PTY, independent of tool output cursors.
pub struct JobPtyView {
    pub instance: String,
    pub text: String,
    pub truncated: bool,
}

/// Plain snapshot of background jobs for the interactive panel. Carries no tool-internal types, so
/// the UI depends only on this shape.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JobsView {
    pub jobs: Vec<JobEntry>,
    /// Plain pipe-output rows (PTY jobs use `terminal` without flattening styles).
    pub screen: Vec<String>,
    /// Legacy custom-provider cursor; built-in PTY views carry their cursor in `terminal`.
    pub cursor: Option<(u16, u16)>,
    /// Styled emulator cells and child input modes; absent for pipe jobs.
    pub terminal: Option<crate::runtime::terminal::Screen>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobEntry {
    pub name: String,
    pub instance: u64,
    pub command: String,
    pub status: String,
    pub elapsed_secs: u64,
    pub activity: Option<String>,
    pub typical_secs: Option<u64>,
    /// Optional native owner receipt; absent for older/custom job-view providers.
    pub process_outcome: Option<crate::runtime::execution::ProcessOutcome>,
    pub running: bool,
    pub stop_requested: bool,
    /// Runs on a pseudo-terminal.
    pub terminal: bool,
    /// Runs without a terminal and its stdin pipe is still open.
    pub stdin: bool,
}

#[derive(Default, Clone)]
pub struct Registry {
    tools: BTreeMap<String, Arc<dyn Tool>>,
    notices: Vec<String>,
    mcp_instructions: Vec<(String, String)>,
    origins: BTreeMap<String, crate::tools::surface::catalog::Origin>,
    /// MCP tools mirrored from the connected servers; [`Registry::sync_mcp`] applies their changes.
    mcp: super::mcp::Live,
    /// Configured servers still connecting at startup; [`Registry::adopt_mcp`] mounts them.
    pending_mcp: Option<(Arc<super::mcp::Connecting>, BTreeSet<String>)>,
    /// The configured servers as connected, before this registry mirrored them, so an agent
    /// rebuilt for the same servers can adopt them ([`Registry::mcp_handoff`]).
    mcp_source: Option<Arc<super::mcp::Connecting>>,
    /// Set when servers were adopted, so the next [`Registry::sync_mcp`] reports a change.
    mcp_adopted: bool,
    /// Raw owners of consolidated tools (`surface::facade::GROUPS`): every member and its native
    /// successor. The successor's slot in `tools` holds their facade; members are not listed.
    folded: BTreeMap<String, Arc<dyn Tool>>,
    /// Session shell configuration for admission and scheduling; never sourced from tool args.
    shell_backend: crate::config::types::ShellBackend,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_shell_backend(mut self, backend: crate::config::types::ShellBackend) -> Self {
        self.shell_backend = backend;
        self
    }

    pub fn shell_policy(&self) -> crate::tools::exec::shell::ShellPolicy {
        crate::tools::exec::shell::ShellPolicy::for_backend(self.shell_backend)
    }

    pub fn outcome(&self, name: &str, args: &Value, output: &ToolOutput) -> crate::runtime::Phase {
        let phase = self.get(name).map_or_else(
            || crate::tools::surface::outcome::result_phase(name, args, output),
            |tool| tool.outcome(args, output),
        );
        crate::tools::surface::outcome::normalize(phase, output)
    }

    pub fn render_call(
        &self,
        name: &str,
        args: &Value,
    ) -> crate::tools::surface::presentation::Presentation {
        self.get(name).map_or_else(
            || crate::tools::surface::presentation::render_call(name, args),
            |tool| tool.render_call(args),
        )
    }
    pub fn render_result(
        &self,
        name: &str,
        args: &Value,
        output: &ToolOutput,
    ) -> crate::tools::surface::presentation::Presentation {
        self.get(name).map_or_else(
            || crate::tools::surface::presentation::render_result(name, args, output),
            |tool| tool.render_result(args, output),
        )
    }

    pub fn has_live_work(&self) -> bool {
        self.tools.values().any(|tool| tool.has_live_work())
    }

    pub fn has_monitors(&self) -> bool {
        self.tools.values().any(|tool| tool.has_monitors())
    }

    pub fn poll_monitors(&self) -> Vec<String> {
        self.tools
            .values()
            .flat_map(|tool| tool.poll_monitors())
            .collect()
    }

    pub fn stop_monitors(&self) {
        for tool in self.tools.values() {
            tool.stop_monitors();
        }
    }

    /// `(server, text)` instructions that connected MCP servers sent at initialize.
    pub fn mcp_instructions(&self) -> &[(String, String)] {
        &self.mcp_instructions
    }

    /// Instructions only from MCP servers with a tool in the current request's offer.
    /// Use the registered stream identity, not sanitized or truncated model-facing names.
    pub fn mcp_instructions_for(&self, names: &[String]) -> Vec<&(String, String)> {
        let servers: std::collections::BTreeSet<&str> = names
            .iter()
            .filter(|name| self.origin(name) == Some(crate::tools::surface::catalog::Origin::Mcp))
            .filter_map(|name| self.get(name).and_then(|tool| tool.lifecycle_channel()))
            .collect();
        self.mcp_instructions
            .iter()
            .filter(|(server, _)| servers.contains(server.as_str()))
            .collect()
    }

    /// Share immutable definitions and multiplexed services (including MCP), but
    /// give every execution owner fresh workspace/process/native-tool state.
    pub fn fork_session(&self) -> Self {
        let fork = |tools: &BTreeMap<String, Arc<dyn Tool>>| -> BTreeMap<String, Arc<dyn Tool>> {
            tools
                .iter()
                .map(|(name, tool)| {
                    (
                        name.clone(),
                        tool.fork_session().unwrap_or_else(|| Arc::clone(tool)),
                    )
                })
                .collect()
        };
        let mut forked = Self {
            tools: fork(
                &self
                    .tools
                    .iter()
                    .filter(|(name, _)| crate::tools::surface::facade::group_of(name).is_none())
                    .map(|(name, tool)| (name.clone(), Arc::clone(tool)))
                    .collect(),
            ),
            notices: Vec::new(),
            mcp_instructions: self.mcp_instructions.clone(),
            origins: self.origins.clone(),
            mcp: self.mcp.clone(),
            pending_mcp: self.pending_mcp.clone(),
            mcp_source: self.mcp_source.clone(),
            mcp_adopted: self.mcp_adopted,
            folded: fork(&self.folded),
            shell_backend: self.shell_backend,
        };
        for group in crate::tools::surface::facade::GROUPS {
            forked.refold(group);
        }
        forked
    }

    /// File a consolidated tool's raw owner and rebuild its group's model-facing entry.
    fn fold(&mut self, name: &str) {
        let Some(group) = crate::tools::surface::facade::group_of(name) else {
            return;
        };
        if let Some(tool) = self.tools.remove(name) {
            self.folded.insert(name.to_owned(), tool);
        }
        self.refold(group);
    }

    /// One facade under the successor's name while a member is present (and the successor too
    /// when required); otherwise every owner stays listed under its own name.
    fn refold(&mut self, group: &crate::tools::surface::facade::Group) {
        let native = self.folded.get(group.successor).cloned();
        if group.successor == "dap" {
            use crate::tools::surface::facade::{Facade, Member};
            let members: Vec<Member> = self
                .folded
                .iter()
                .filter_map(|(name, tool)| {
                    name.strip_prefix("dap_")
                        .map(|adapter| Member::select("adapter", adapter, Arc::clone(tool)))
                })
                .collect();
            if members.is_empty() {
                if let Some(native) = native {
                    self.tools.insert("dap".into(), native);
                } else {
                    self.tools.remove("dap");
                    self.origins.remove("dap");
                }
            } else {
                let description = native
                    .as_ref()
                    .or_else(|| members.first().map(|member| &member.tool))
                    .map(|tool| {
                        tool.schema()["function"]["description"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned()
                    })
                    .unwrap_or_default();
                self.tools.insert(
                    "dap".into(),
                    Arc::new(Facade::new(
                        "dap",
                        description,
                        group.selector_note,
                        native,
                        members,
                    )),
                );
                self.origins
                    .entry("dap".into())
                    .or_insert(crate::tools::surface::catalog::Origin::Native);
            }
            return;
        }
        let present: Vec<(&'static str, Arc<dyn Tool>)> = group
            .members
            .iter()
            .filter_map(|(name, _)| self.folded.get(*name).map(|tool| (*name, Arc::clone(tool))))
            .collect();
        let facade = crate::tools::surface::facade::build(group, native.clone(), &present);
        match facade {
            Some(facade) => {
                for (name, _) in &present {
                    self.tools.remove(*name);
                }
                if native.is_none() {
                    self.origins.insert(
                        group.successor.to_owned(),
                        crate::tools::surface::catalog::Origin::Native,
                    );
                }
                self.tools.insert(
                    group.successor.to_owned(),
                    Arc::new(facade) as Arc<dyn Tool>,
                );
            }
            None => {
                for (name, tool) in present
                    .into_iter()
                    .chain(native.into_iter().map(|tool| (group.successor, tool)))
                {
                    self.tools.insert(name.to_owned(), tool);
                }
                if !self.folded.contains_key(group.successor) {
                    self.tools.remove(group.successor);
                    self.origins.remove(group.successor);
                }
            }
        }
    }

    /// Whether `name` is registered but reached only through its successor.
    pub fn is_folded(&self, name: &str) -> bool {
        (matches!(name, "web_fetch" | "ast_search") && self.tools.contains_key(name))
            || (self.folded.contains_key(name) && !self.tools.contains_key(name))
    }

    /// Members reached through `successor` (registered, not listed under their own name).
    pub fn folded_members(&self, successor: &str) -> Vec<&'static str> {
        crate::tools::surface::facade::GROUPS
            .iter()
            .filter(|group| group.successor == successor)
            .flat_map(|group| group.members.iter().map(|(name, _)| *name))
            .filter(|name| self.folded.contains_key(*name) && !self.tools.contains_key(*name))
            .collect()
    }

    /// A consolidated tool's own owner, by its own name (members and native successors).
    pub fn owner(&self, name: &str) -> Option<&Arc<dyn Tool>> {
        self.folded.get(name).or_else(|| self.tools.get(name))
    }

    /// Every tool dial ships, configured from `config`. `native` carries the tool groups owned by
    /// layers above `tools` (computer use); they register with the built-in groups, before MCP
    /// servers. MCP servers connect concurrently with a startup budget; a server that fails only
    /// adds a notice. Servers a startup prefetch is still connecting are not waited for here: see
    /// [`Registry::adopt_mcp`].
    pub fn standard(config: &Config, native: Vec<Arc<dyn Tool>>) -> Self {
        let mut registry = Self::new().with_shell_backend(config.shell.backend);
        let groups = [
            crate::tools::exec::background::tools(config),
            crate::tools::net::web::tools(config),
            crate::tools::code::lsp::tools(config),
            crate::tools::edit::ast::tools(config),
            crate::tools::vcs::git::tools(config),
            super::ssh::tools(config),
            crate::tools::fs::notebook::tools(config),
            crate::tools::vcs::gh::tools(config),
            crate::tools::vcs::glab::tools(config),
            crate::tools::vcs::tea::tools(config),
            crate::tools::knowledge::live_db::tools(config),
            native,
            crate::security::tools(config),
            crate::tools::net::browser::tools(config),
            crate::tools::net::image_gen::tools(config),
            crate::tools::fs::image_weights::tools(config),
            super::report_tool_issue::tools(config),
            crate::tools::exec::eval::tools(config),
            crate::tools::code::navigation::tools(config),
            crate::tools::code::ida::tools(config),
            crate::tools::knowledge::autoresearch::tools(config),
            crate::tools::knowledge::evidence::tools(config),
            crate::tools::knowledge::data::tools(config),
            crate::tools::fs::documents::analysis_tools(config),
            crate::tools::fs::audio::tools(config),
            crate::tools::fs::video::tools(config),
            crate::tools::fs::visual::tools(config),
            crate::tools::knowledge::notebook::tools(config),
            crate::tools::knowledge::runtime_inspect::tools(config),
            crate::tools::knowledge::network_inspect::tools(config),
            crate::tools::knowledge::database::tools(config),
            crate::tools::fs::archive::tools(config),
            crate::tools::knowledge::deps::tools(config),
            crate::tools::vision::search::tools(config),
        ];
        for tool in crate::tools::code::dap::tools(&config.dap) {
            if config
                .integrations
                .iter()
                .any(|name| name == "dap" || name == tool.name())
            {
                registry.register_native(tool);
            }
        }
        for tool in groups.into_iter().flatten() {
            if crate::tools::surface::catalog::integration_enabled(
                tool.name(),
                &config.integrations,
            ) {
                registry.register_native(tool);
            }
        }
        // Offered without an `integrations` entry in automatic mode (`image.auto`).
        match crate::tools::net::image_gen::auto_tools(config) {
            Ok(tools) => {
                for tool in tools {
                    if !registry.contains(tool.name()) {
                        registry.register_native(tool);
                    }
                }
            }
            Err(error) if !registry.contains(crate::tools::net::image_gen::TOOL) => {
                registry.notices.push(format!(
                    "image_gen auto-registration unavailable: {}",
                    crate::storage::redact::redact_text(&format!("{error:#}"))
                ))
            }
            Err(_) => {}
        }
        registry.attach_mcp(config, super::mcp::start(config));
        registry
    }

    /// Mounts the configured servers as startup finds them: connected ones now, a pass still
    /// connecting later through [`Registry::adopt_mcp`].
    pub(crate) fn attach_mcp(&mut self, config: &Config, startup: super::mcp::Startup) {
        match startup {
            super::mcp::Startup::Ready(loaded) => self.mount_mcp(config, loaded),
            super::mcp::Startup::Connecting(connecting) => {
                self.register_native(connecting.inventory_tool());
                self.pending_mcp = Some((connecting, BTreeSet::new()));
                self.adopt_mcp(false);
            }
        }
    }

    /// Attaches `config`'s servers while they are still connecting.
    #[cfg(feature = "test-support")]
    pub fn attach_connecting_mcp(&mut self, config: &Config) {
        self.attach_mcp(config, super::mcp::start_connecting(config));
    }

    fn mount_mcp(&mut self, config: &Config, mut loaded: super::mcp::McpLoad) {
        self.mcp_source = Some(super::mcp::Connecting::ready(config, loaded.clone()));
        self.register_native(loaded.inventory_tool(config));
        self.mcp = std::mem::take(&mut loaded.live);
        self.sync_mcp();
        self.notices.extend(loaded.notices);
        self.mcp_instructions = loaded.instructions;
    }

    /// The configured servers this registry connected, or the pass still connecting them, for
    /// [`super::mcp::retain`]: an agent rebuilt for the same servers adopts them instead of
    /// reconnecting. Servers added later in the session (temporary connections) are not included.
    pub fn mcp_handoff(&self) -> Option<Arc<super::mcp::Connecting>> {
        self.pending_mcp
            .as_ref()
            .map(|(pass, _)| pass.clone())
            .or_else(|| self.mcp_source.clone())
    }

    /// Names of the enabled MCP servers still connecting, so the prompt can say they are coming.
    pub fn mcp_connecting(&self) -> Option<Vec<String>> {
        self.pending_mcp.as_ref().and_then(|(pass, seen)| {
            let names: Vec<_> = pass
                .servers()
                .into_iter()
                .filter(|name| !seen.contains(name))
                .collect();
            (!names.is_empty()).then_some(names)
        })
    }

    /// Enabled MCP servers whose startup failed or whose session disconnected (non-blocking).
    pub fn mcp_unavailable(&self) -> Option<Vec<String>> {
        let source = self
            .mcp_source
            .as_ref()
            .or_else(|| self.pending_mcp.as_ref().map(|(pass, _)| pass))?;
        let list: Vec<String> = source
            .unavailable_servers()
            .into_iter()
            .map(|(name, status)| format!("{name} ({status})"))
            .collect();
        (!list.is_empty()).then_some(list)
    }

    /// The `bg` and `monitor` tools while they own running jobs or armed watches, for an agent
    /// rebuilt for the same session and project (after a settings change) to adopt through
    /// [`Registry::adopt_live_processes`]. Dropping them instead kills every background job.
    /// Both travel together because a watch observes the jobs of its own `bg` table. Empty when
    /// nothing is running, so the rebuilt tools then take the new configuration.
    pub fn live_processes(&self) -> Vec<Arc<dyn Tool>> {
        let owners: Vec<Arc<dyn Tool>> = LIVE_PROCESS_TOOLS
            .iter()
            .filter_map(|name| self.owner(name).cloned())
            .collect();
        if owners
            .iter()
            .any(|tool| tool.has_live_work() || tool.has_monitors())
        {
            owners
        } else {
            Vec::new()
        }
    }

    /// Replace this registry's freshly built process tools with the previous agent's
    /// ([`Registry::live_processes`]), keeping their jobs and watches. A tool the new
    /// configuration no longer registers is dropped, which stops what it owned.
    pub fn adopt_live_processes(&mut self, tools: Vec<Arc<dyn Tool>>) {
        for tool in tools {
            if self.owner(tool.name()).is_some() {
                self.register_native(tool);
            }
        }
    }

    /// Publish newly ready servers at the caller's stable boundary. Explicit discovery can wait
    /// for the complete pass. Append to the existing mirror: previously offered tools and their
    /// retired names must survive every later wave.
    pub fn adopt_mcp(&mut self, wait: bool) -> bool {
        let Some((pending, seen)) = &mut self.pending_mcp else {
            return false;
        };
        let settled = (wait || pending.is_finished()).then(|| pending.wait());
        let mut delta = super::mcp::McpLoad {
            live: std::mem::take(&mut self.mcp),
            ..Default::default()
        };
        let changed = pending.publish(seen, &mut delta);
        self.mcp = delta.live;
        if let Some(loaded) = settled {
            let inventory = loaded.inventory_tool(pending.config());
            self.mcp_source = Some(super::mcp::Connecting::ready(
                pending.config(),
                loaded.clone(),
            ));
            self.pending_mcp = None;
            self.register_native(inventory);
        }
        if changed {
            self.notices.extend(delta.notices);
            self.mcp_instructions.extend(delta.instructions);
            self.mcp_instructions.sort_unstable();
            self.sync_mcp();
            self.mcp_adopted = true;
        }
        changed
    }

    /// Startup diagnostics (for example an MCP server that failed to connect). Returned once, then cleared.
    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    pub fn register(&mut self, tool: Arc<dyn Tool>) {
        let result = if self.contains(tool.name()) {
            self.replace(tool)
        } else {
            self.try_register(tool)
        };
        if let Err(error) = result {
            self.notices
                .push(format!("tool registration refused: {error:#}"));
        }
    }
    /// Removes a tool and its origin; returns whether it was registered.
    pub fn remove(&mut self, name: &str) -> bool {
        self.origins.remove(name);
        let removed = self.folded.remove(name).is_some() | self.tools.remove(name).is_some();
        if let Some(group) = crate::tools::surface::facade::group_of(name) {
            self.refold(group);
        }
        removed
    }
    pub fn try_register(&mut self, tool: Arc<dyn Tool>) -> anyhow::Result<()> {
        self.register_extension(tool, false)
    }
    pub fn replace(&mut self, tool: Arc<dyn Tool>) -> anyhow::Result<()> {
        self.register_extension(tool, true)
    }

    fn register_extension(&mut self, tool: Arc<dyn Tool>, replace: bool) -> anyhow::Result<()> {
        if let Some(reason) = crate::config::tools::selectors::public_name_collision(tool.name()) {
            anyhow::bail!("{reason}");
        }
        self.register_as(
            tool,
            replace,
            crate::tools::surface::catalog::Origin::Extension,
        )
    }

    fn register_as(
        &mut self,
        tool: Arc<dyn Tool>,
        replace: bool,
        origin: crate::tools::surface::catalog::Origin,
    ) -> anyhow::Result<()> {
        crate::tools::surface::catalog::validate_tool(tool.as_ref())?;
        let name = tool.name().to_owned();
        if replace {
            let prior = self
                .owner(&name)
                .ok_or_else(|| anyhow::anyhow!("tool is not registered"))?;
            anyhow::ensure!(
                tool.contract_revision() >= prior.contract_revision(),
                "tool semantic revision cannot go backwards"
            );
        } else {
            anyhow::ensure!(!self.contains(&name), "duplicate tool name {name}");
        }
        self.origins.insert(name.clone(), origin);
        self.tools.insert(name.clone(), tool);
        self.fold(&name);
        Ok(())
    }

    /// Fork just the already registered tool. Do not retain the background job owner or
    /// reinterpret an existing native tool as a newly registered extension.
    pub fn background_tool_registry(
        &self,
        name: &str,
    ) -> Option<impl FnOnce(Arc<std::sync::atomic::AtomicBool>) -> Self + use<>> {
        let tool = self.get(name)?.clone();
        let name = name.to_owned();
        Some(move |cancel: Arc<std::sync::atomic::AtomicBool>| {
            let tool = tool.fork_background(cancel).unwrap_or(tool);
            let mut registry = Self::new();
            registry.tools.insert(name, tool);
            registry
        })
    }

    /// Register an engine-owned tool, including owners constructed by the agent layer.
    /// This changes provenance, not schema validation or admission policy.
    pub fn register_native(&mut self, tool: Arc<dyn Tool>) {
        let name = tool.name().to_owned();
        let origin = crate::tools::surface::catalog::Origin::Native;
        if let Err(error) = self.register_as(tool, self.contains(&name), origin) {
            self.notices
                .push(format!("native tool {name} refused: {error:#}"));
        }
    }
    pub fn origin(&self, name: &str) -> Option<crate::tools::surface::catalog::Origin> {
        self.origins.get(name).copied()
    }
    /// Refresh native image availability after a model/account switch, without replacing extensions.
    /// Explicit integration opt-in remains available even without automatic credentials.
    ///
    /// # Errors
    /// Returns invalid explicit image configuration or credential lookup failures.
    pub fn sync_image_generation(
        &mut self,
        config: &crate::config::types::Config,
    ) -> anyhow::Result<bool> {
        use crate::tools::{
            net::image_gen,
            surface::catalog::{Origin, integration_enabled},
        };
        let name = image_gen::TOOL;
        if self.contains(name) && self.origin(name) != Some(Origin::Native) {
            return Ok(false);
        }
        let tools = if integration_enabled(name, &config.integrations) {
            image_gen::tools(config)
        } else {
            image_gen::auto_tools(config)?
        };
        let available = !tools.is_empty();
        if self.contains(name) == available {
            return Ok(false);
        }
        if available {
            for tool in tools {
                self.register_native(tool);
            }
        } else {
            self.remove(name);
        }
        Ok(true)
    }
    /// Applies the MCP servers' current tool lists. Returns whether any registered tool changed,
    /// so the caller rebuilds the offered schemas. Removed tools leave the registry; redefined
    /// tools replace theirs.
    pub fn sync_mcp(&mut self) -> bool {
        let change = self.mcp.sync();
        self.notices.extend(change.notices);
        let changed = !(change.upserted.is_empty() && change.removed.is_empty());
        for name in change.removed {
            self.tools.remove(&name);
            self.origins.remove(&name);
        }
        for (name, tool) in change.upserted {
            self.origins
                .insert(name.clone(), crate::tools::surface::catalog::Origin::Mcp);
            self.tools.insert(name, tool);
        }
        std::mem::take(&mut self.mcp_adopted) || changed
    }

    /// Whether `name` was an MCP tool its server withdrew and has not returned.
    pub fn is_retired_mcp(&self, name: &str) -> bool {
        self.mcp.is_retired(name)
    }

    /// Project an exact retired MCP wrapper identity without executing or authorizing it.
    pub fn historical_mcp_projection(
        &self,
        recorded: &crate::tools::surface::contracts::Identity,
        arguments: &Value,
    ) -> Option<(String, Value)> {
        self.mcp.historical_surface_projection(recorded, arguments)
    }
    /// The model-facing tool of `name`, or a consolidated member's own owner under its old name
    /// (internal callers, approval of recorded calls).
    pub fn get(&self, name: &str) -> Option<&Arc<dyn Tool>> {
        self.tools.get(name).or_else(|| self.folded.get(name))
    }

    /// Model-facing names: consolidated members are reached through their successor.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.tools
            .keys()
            .map(String::as_str)
            .filter(|name| !self.is_folded(name))
    }

    pub fn contains(&self, name: &str) -> bool {
        self.tools.contains_key(name) || self.folded.contains_key(name)
    }
    /// Deliver only to tools that explicitly subscribed; hook failures cannot alter execution.
    pub fn fire_lifecycle(&self, event: &LifecycleEvent) {
        let mut channels = std::collections::HashSet::new();
        for tool in self.tools.values().filter(|tool| {
            tool.extension_api_version() == EXTENSION_API_VERSION
                && tool
                    .lifecycle_hooks()
                    .iter()
                    .any(|hook| hook == &event.event)
        }) {
            if tool
                .lifecycle_channel()
                .is_some_and(|channel| !channels.insert(channel))
            {
                continue;
            }
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                tool.on_lifecycle_event(event)
            }));
        }
    }
}

#[cfg(test)]
mod tests;
