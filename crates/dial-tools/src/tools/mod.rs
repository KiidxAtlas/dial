//! Built-in, model-facing tools: read, write, edit, glob, grep and bash.
//!
//! Every file path a model supplies is resolved against the workspace root:
//! `..` escapes, absolute paths outside the root and symlinks that lead out of
//! it are rejected, and directory walks (glob, grep) never follow symlinks.
//! `bash` runs inside the platform sandbox (macOS sandbox-exec or Linux/WSL2 bubblewrap;
//! see [`sandbox`]) and refuses to run at all when no sandbox is available. There is no implicit
//! unsandboxed fallback; only an explicit operator opt-out (`Workspace::without_sandbox`) runs
//! unsandboxed, and that is a separate trust mode rather than something an approval grants.
//!
//! Residual limits, stated plainly:
//! * Path checks and later file operations are not atomic. Tools run one at a
//!   time, but a process the model leaves running between calls could swap a
//!   symlink in the window; bash is killed at the end of every call, so only a
//!   process that escapes its process group (e.g. via `setsid`) could do so.
//!   The sandbox still bounds what such a process can reach.
//! * Hard links to files outside the workspace cannot be detected by path.
//!   The sandbox forbids creating them from inside bash, but a pre-existing
//!   hard link in the workspace would be readable.
//!   Likewise, pre-existing hard links to protected Dial files are not identified by path checks.
//! * Native protected-path checks do not confine external language servers, MCP servers, remote SSH
//!   tools, or unsandboxed shell commands; those need their own execution/approval boundary.
//! * Timeouts kill the bash process group. A command that calls `setsid` can
//!   outlive the call (still sandboxed, but orphaned).
use crate::config::tools::EditSettings;

use crate::config::tools::BUILTIN;

/// How every edit grammar treats `.ipynb` files. It is shown with notebook reads and failed notebook
/// edits rather than in every `edit` schema.
pub const NOTEBOOK_EDIT_NOTE: &str = "Notebooks: ordinary .ipynb reads expose cell source as # %% [code|markdown|raw] cell:N (zero-based). Keep indexed markers to retain authentic cells; unindexed # %% markers create cells. Preserve source-literal marker lines with one extra %, e.g. # %%%. All edit modes operate on this projection and retain untouched raw JSON metadata, number lexemes and outputs; changed code cells clear stale outputs/execution counts. Metadata-only changes invalidate witnesses. Read :raw for literal JSON; whole-file write requires actual JSON, not the source projection. Notebook moves/deletes need complete relevant source witnesses.";

pub mod code;
pub mod edit;
pub mod exec;
pub mod file_handles;
pub mod fs;
pub mod integrations;
pub mod knowledge;
pub mod net;
mod serial_operation;
pub use serial_operation::SerialOperation;
pub mod surface;
#[cfg(test)]
pub(crate) mod testkit;
pub mod vision;

// External `dial::tools::*` paths used by src/main.rs, src/cmd and tests/integration.
pub use edit::hashline;
pub use exec::sandbox;
pub use fs::binary::workspace_wal_warnings;
pub use fs::delta::{CoveredRun, DeltaPlan};
pub use fs::documents;
pub use fs::files::NativeReadSelection;
pub use fs::outline::available as outline_available;
pub use integrations::ext;
pub use knowledge::{codebase, provenance};
pub mod vcs;

use crate::config::types::SandboxConfig;
use crate::runtime::schema::tool_schema;
use crate::runtime::tool_output::ToolOutput;
use crate::storage::artifact;
use anyhow::{Context, Result, bail, ensure};
use exec::sandbox::Sandbox;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, atomic::AtomicBool};

/// Selected tools withheld from the default per-request offer. They stay in the catalog, so the
/// system prompt lists them under "Loadable tools" and `tool_load` (or `tool_search`) enables them
/// for the next round; schemas and historical contracts are unchanged. Each is either an
/// overlapping variant of a tool that stays offered (`ast_search` is the structural variant of
/// `grep`/`find`; `git` overlaps `bash`, though hosted interactive routes auto-offer `git` inside
/// Git/jj repositories) or a specialist most turns never call (language servers,
/// archived-session search, independent-session coordination and side questions). `working_state`,
/// the record that survives compaction, stays offered so a long task does not pay a discovery round
/// to keep it. `codebase_memory`, `experience` and `edit_preview` are not in the default harness
/// selection at all and are likewise loadable on demand. The deferred schemas cost about 10 KB on
/// every request; a first use costs
/// one `tool_load` round, after which the tool stays offered for the session. An operator-pinned
/// `[harness] tools` list, a hermetic run and the selection lent to subagents keep every selected
/// tool offered.
pub const DEFERRED_BY_DEFAULT: &[&str] = &["lsp", "git", "mcp_servers", "session_search", "peers"];

const MAX_LIST: usize = 500;

/// Most bytes of one tool result the agent keeps in the conversation. The built-in tools cap their own
/// output near this and say how to fetch the rest; the agent applies [`model_output_limit`] on top.
pub const MODEL_OUTPUT_LIMIT: usize = 48 * 1024;
/// Floor for [`model_output_limit`]: below this a compiler error with its location no longer fits.
const MIN_MODEL_OUTPUT: usize = 4 * 1024;

/// The per-result byte limit for a model with `context_window` tokens: about an eighth of the window
/// (at ~4 bytes per token) between 4 KiB and [`MODEL_OUTPUT_LIMIT`]. A fixed 48 KiB result is about
/// 12k tokens, more than an 8k local model's context; full text stays retrievable from artifacts.
pub fn model_output_limit(context_window: u32) -> usize {
    (context_window as usize / 2).clamp(MIN_MODEL_OUTPUT, MODEL_OUTPUT_LIMIT)
}

/// Bytes of one tool result the model sees inline. Successful inspections used to be cut to 8 KiB when
/// an artifact held the rest; that made the model fetch most grep, test and build output in a second
/// round, so every result now gets the full per-model limit. `efficiency.tool_preview_bytes` can
/// still reduce retained successful inspections for small-window models.
pub fn preview_limit(window: u32, tool: &str, failed: bool, retained: bool) -> usize {
    let _ = (tool, failed, retained);
    model_output_limit(window)
}

pub use surface::outcome::ToolStatus;

use crate::config::types::EditMode;
pub use edit::editing::{EditRepair, EditRepairRequest};
pub use edit::editing::{declared_targets as declared_edit_targets, targets as editing_targets};
pub use edit::editing::{instructions as editing_instructions, schema as editing_schema};

/// Called with the canonical absolute path BEFORE any file is created,
/// overwritten, moved or deleted by the file tools. An `Err` aborts the
/// mutation (and, for a multi-file patch, everything not yet written).
pub trait WriteObserver: Send + Sync {
    fn before_write(&self, abs: &Path) -> Result<()>;
    fn before_delete(&self, abs: &Path) -> Result<()> {
        self.before_write(abs)
    }
    /// An observer that attributes its writes to `owner` (a worker label), for grouped review.
    /// Observers that do not attribute return `None` and are shared as they are.
    fn scoped(&self, _owner: &str) -> Option<Arc<dyn WriteObserver>> {
        None
    }
}

/// Text file I/O that an ACP client performs for the agent (`fs/read_text_file`, `fs/write_text_file`),
/// so the editor's unsaved buffers are what is read and written. An operation the client did not
/// advertise reports `false` from `reads`/`writes`, and that operation stays local.
pub trait ClientFileIo: Send + Sync {
    fn reads(&self) -> bool;
    fn writes(&self) -> bool;
    fn read_text(&self, path: &Path) -> Result<String, String>;
    fn write_text(&self, path: &Path, content: &str) -> Result<(), String>;
    /// Typed write certainty. Older clients conservatively treat errors as unknown effects.
    fn write_text_confirmed(&self, path: &Path, content: &str) -> Result<(), ClientWriteError> {
        self.write_text(path, content)
            .map_err(ClientWriteError::Unknown)
    }
}

/// A client refusal before delivery differs from a lost acknowledgement after delivery.
#[derive(Debug, thiserror::Error)]
pub enum ClientWriteError {
    #[error("{0}")]
    NotWritten(String),
    #[error("{0}")]
    Unknown(String),
}

/// Installed client bridge; `None` keeps every file operation local.
#[derive(Clone, Default)]
struct ClientFilesSlot(Option<Arc<dyn ClientFileIo>>);

impl std::fmt::Debug for ClientFilesSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "Some(ClientFileIo)"
        } else {
            "None"
        })
    }
}

#[derive(Clone, Default)]
struct ObserverSlot(Option<Arc<dyn WriteObserver>>);

impl std::fmt::Debug for ObserverSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "Some(WriteObserver)"
        } else {
            "None"
        })
    }
}

#[derive(Debug, Clone)]
pub struct Workspace {
    syntax_guard: bool,
    /// Small/lean local tier: edits that add parser errors to a high-confidence grammar are refused.
    syntax_block: bool,
    root: PathBuf,
    additional_roots: Vec<PathBuf>,
    /// Explicit process-local native read grants, never shell write grants.
    read_only_roots: Vec<PathBuf>,
    /// Private application trees excluded independently of shell sandbox mode.
    protected_paths: Vec<PathBuf>,
    /// Explicit process-local native-file exceptions; never remove shell denies.
    sensitive_roots: Vec<PathBuf>,
    /// Credentials cannot be included in a sensitive storage grant.
    credential_paths: Vec<PathBuf>,
    sandbox: Option<Sandbox>,
    allow_network: bool,
    /// Domain rules for sandboxed commands' network (`sandbox.network_allow`/`network_deny`);
    /// `None` leaves allowed network unfiltered.
    network_rules: Option<exec::sandbox::netproxy::NetworkRules>,
    /// Why web fetches and URL reads are refused, or `None` when they may reach the network.
    /// A workspace with no session network policy attached refuses them.
    web_network_block: Option<&'static str>,
    web_pages: Arc<net::web::read::Pages>,
    policy: Option<exec::sandbox::Policy>,
    unsandboxed: bool,
    /// Optional OS resource limits applied to foreground and background shell commands.
    resource_limits: crate::platform::process::ResourceLimits,
    /// Shell that runs `bash` commands (`shell.backend`).
    shell_backend: crate::config::types::ShellBackend,
    /// Shrink the output of recognised noisy commands (`shell.minimize_output`).
    minimize_output: bool,
    /// Which commands the git guard refuses (`shell.git_guard`).
    git_guard: crate::config::types::GitGuard,
    /// This workspace is a delegated worker's view of the parent's live checkout, not an isolated
    /// copy. Set by the worker spawner; never inherited by [`Workspace::rebased`].
    shared_checkout: bool,
    edit_mode: EditMode,
    edit_settings: EditSettings,
    /// Bash intent interceptor and the tool names offered this session (a redirect applies only
    /// when its target is offered). `None` leaves bash commands unchecked.
    bash_interceptor: Option<(
        crate::config::tools::bash_interceptor::BashInterceptorConfig,
        Vec<String>,
    )>,
    /// Deferred tools loadable via `tool_search`, so `Hint` mode can point at them without blocking.
    bash_interceptor_loadable: Vec<String>,
    /// Count of ignored offered-lookup (`read`/`grep`/`glob`) hints in this session; after two
    /// hints, further pure lookup duplicates escalate to `Block`.
    bash_lookup_hints: Arc<std::sync::atomic::AtomicUsize>,
    /// User SSH settings (`Config.ssh`) applied to `ssh://` reads and writes this session.
    ssh: crate::config::tools::ssh::SshConfig,
    /// Connection targets for `ssh://` hosts, keyed by name (see [`Workspace::with_ssh_hosts`]).
    ssh_hosts: Arc<BTreeMap<String, integrations::ssh::Target>>,
    /// Resolver for host-served resource schemes (see [`integrations::host_uri`]); `None` serves none.
    host_uris: Option<Arc<dyn integrations::host_uri::HostUriResolver>>,
    edit_repair: edit::editing::RepairSlot,
    edit_blackbox_dir: Option<PathBuf>,
    observer: ObserverSlot,
    /// ACP client file bridge (see [`ClientFileIo`]); `None` leaves reads and writes local.
    client_files: ClientFilesSlot,
    /// Session snapshots / seen lines / registers for hashline; shared by clones.
    edits: Arc<Mutex<edit::hashline::EditStore>>,
    file_handles: Arc<Mutex<file_handles::Registry>>,
    /// `ast_edit` dry-run previews awaiting an `apply_token`; shared by clones.
    staged_rewrites: Arc<edit::ast::StagedPreviews>,
    artifacts: Option<artifact::ArtifactStore>,
    /// Session name scoping Cargo build output (see [`exec::cargo_target`]); `None` leaves it unset.
    cargo_session: Option<String>,
    /// Shared ownership prevents maintenance while this workspace or its jobs can use the target.
    cargo_lease: Option<Arc<exec::cargo_target::TargetLease>>,
    /// Workspace clones, including local workers, share build lanes but not job output.
    schedule: Arc<exec::schedule::Schedule>,
    /// Machine-wide limit on heavy builds; `None` leaves builds unlimited.
    build_slots: Option<Arc<exec::schedule::build_slots::Slots>>,
    operations: Arc<AtomicBool>,
    shell_sessions: Arc<Mutex<BTreeMap<String, crate::embedded_shell::state::State>>>,
    /// Named sessions a background shell job holds, or settled since their last use.
    shell_busy: Arc<Mutex<BTreeMap<String, exec::shell::session::SessionBusy>>>,
    pub speculation: Arc<exec::speculation::Pool>,
    /// Project symbol index that ranked search consults; `None` leaves search purely lexical.
    symbols: Option<Arc<knowledge::codebase::symbols::Index>>,
}

impl Workspace {
    pub fn new(root: &Path) -> Result<Workspace> {
        let root = root
            .canonicalize()
            .with_context(|| format!("workspace {} does not exist", root.display()))?;
        ensure!(
            root.is_dir(),
            "workspace {} is not a directory",
            root.display()
        );
        ensure!(
            root.parent().is_some(),
            "the filesystem root cannot be a workspace"
        );
        Ok(Workspace {
            syntax_guard: false,
            syntax_block: false,
            root,
            additional_roots: Vec::new(),
            read_only_roots: Vec::new(),
            protected_paths: Vec::new(),
            sensitive_roots: Vec::new(),
            credential_paths: Vec::new(),
            sandbox: None,
            allow_network: false,
            network_rules: None,
            web_network_block: Some("no session network policy is attached"),
            web_pages: Arc::default(),
            policy: None,
            unsandboxed: false,
            resource_limits: crate::platform::process::ResourceLimits::default(),
            shell_backend: crate::config::types::ShellBackend::Auto,
            minimize_output: false,
            git_guard: crate::config::types::GitGuard::Workers,
            shared_checkout: false,
            edit_mode: EditMode::default(),
            edit_settings: EditSettings::default(),
            bash_interceptor: None,
            bash_interceptor_loadable: Vec::new(),
            bash_lookup_hints: Arc::default(),
            ssh: crate::config::tools::ssh::SshConfig::default(),
            ssh_hosts: Arc::default(),
            host_uris: None,
            edit_repair: edit::editing::RepairSlot::default(),
            edit_blackbox_dir: None,
            observer: ObserverSlot::default(),
            client_files: ClientFilesSlot::default(),
            edits: Arc::default(),
            file_handles: Arc::default(),
            staged_rewrites: Arc::default(),
            artifacts: None,
            cargo_session: None,
            cargo_lease: None,
            schedule: Arc::default(),
            build_slots: None,
            operations: Arc::default(),
            shell_sessions: Arc::default(),
            shell_busy: Arc::default(),
            speculation: Arc::default(),
            symbols: None,
        })
    }

    pub fn with_symbols(mut self, cache: &knowledge::codebase::Codebase) -> Self {
        self.symbols = cache.symbols().cloned();
        self
    }
    /// The index, unless this workspace has moved to another root.
    pub(in crate::tools) fn symbols(&self) -> Option<&knowledge::codebase::symbols::Index> {
        self.symbols
            .as_deref()
            .filter(|index| index.root() == self.root)
    }

    pub(crate) fn speculative_workspace(&self) -> Self {
        let mut isolated = self.clone();
        isolated.speculation = Arc::default();
        isolated.edits = Arc::default();
        isolated.staged_rewrites = Arc::default();
        isolated.observer = ObserverSlot::default();
        isolated.client_files = ClientFilesSlot::default();
        isolated.artifacts = None;
        isolated
    }
    pub fn with_artifacts(mut self, store: artifact::ArtifactStore) -> Self {
        self.artifacts = Some(store);
        self
    }
    pub fn artifacts(&self) -> Option<&artifact::ArtifactStore> {
        self.artifacts.as_ref()
    }
    /// Scopes Cargo output and leases its directory for this workspace and its clones.
    /// Invalid names leave isolation off; an unavailable lease refuses setup before export.
    pub fn with_cargo_session(mut self, session: &str) -> Result<Self> {
        self.cargo_session = exec::cargo_target::valid_session(session).then(|| session.to_owned());
        self.cargo_lease = self
            .cargo_session
            .as_deref()
            .map(|name| exec::cargo_target::session_lease(&self.root, name))
            .transpose()?;
        Ok(self)
    }
    /// Cargo target directory for commands run in this workspace, or `None` without a session scope.
    pub fn cargo_target_dir(&self) -> Option<PathBuf> {
        self.cargo_session
            .as_deref()
            .map(|session| exec::cargo_target::dir_for(&self.root, session))
    }
    pub fn serial_operation(&self) -> SerialOperation {
        self.serial_operation_checked(|| Ok::<_, std::convert::Infallible>(()))
            .unwrap_or_else(|never| match never {})
    }
    pub(crate) fn try_serial_operation(&self) -> Option<SerialOperation> {
        SerialOperation::try_acquire(&self.operations)
    }

    /// Wait for workspace ownership without losing cancellation or deadline checks. The caller
    /// retains the guard while effects run; cancellation never detaches an active operation.
    pub fn serial_operation_checked<E>(
        &self,
        mut check: impl FnMut() -> std::result::Result<(), E>,
    ) -> std::result::Result<SerialOperation, E> {
        loop {
            check()?;
            if let Some(guard) = self.try_serial_operation() {
                check()?;
                return Ok(guard);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Override sandbox detection (tests, or an operator who pre-probed).
    pub fn with_sandbox(mut self, sandbox: Sandbox) -> Self {
        self.sandbox = Some(sandbox);
        self
    }

    /// Permit network access from bash. Off by default.
    pub fn with_network(mut self, allow: bool) -> Self {
        self.allow_network = allow;
        self
    }

    /// Route sandboxed commands' network through the filtering proxy for `rules`.
    pub fn with_network_rules(
        mut self,
        rules: Option<exec::sandbox::netproxy::NetworkRules>,
    ) -> Self {
        self.network_rules = rules;
        self
    }

    pub fn network_rules(&self) -> Option<&exec::sandbox::netproxy::NetworkRules> {
        self.network_rules.as_ref()
    }

    /// The running filtering proxy sandboxed commands must use, started on first need; `None`
    /// when no rules are configured.
    #[cfg(unix)]
    pub(crate) fn network_proxy(
        &self,
    ) -> std::result::Result<Option<Arc<exec::sandbox::netproxy::Endpoint>>, String> {
        self.network_rules
            .as_ref()
            .map(exec::sandbox::netproxy::endpoint)
            .transpose()
    }

    /// Set the web network gate from the session's sandbox policy (`None` allows the network).
    pub(in crate::tools) fn with_web_network_block(mut self, block: Option<&'static str>) -> Self {
        self.web_network_block = block;
        self
    }

    pub(in crate::tools) fn web_network_block(&self) -> Option<&'static str> {
        self.web_network_block
    }

    /// Run bash under an explicit sandbox policy (strict or developer).
    pub fn with_policy(mut self, policy: exec::sandbox::Policy) -> Self {
        self.policy = Some(policy);
        self
    }

    /// Configure OS-enforced resource limits for shell commands spawned in this workspace.
    pub fn with_resource_limits(
        mut self,
        limits: crate::platform::process::ResourceLimits,
    ) -> Self {
        self.resource_limits = limits;
        self
    }

    pub fn resource_limits(&self) -> crate::platform::process::ResourceLimits {
        self.resource_limits
    }

    /// The sandbox policy in force at exec time. Attached roots get normal write access,
    /// except roots inside protected storage: those can only receive native-file grants.
    /// Fold roots in here so attachment/removal takes effect on the next command.
    pub fn sandbox_policy(&self) -> exec::sandbox::Policy {
        let roots = self
            .additional_roots
            .iter()
            .filter(|root| {
                !self.protected_paths.iter().any(|protected| {
                    Self::canonical_prefix(root).starts_with(Self::canonical_prefix(protected))
                })
            })
            .cloned();
        match &self.policy {
            Some(exec::sandbox::Policy::Dev {
                deny_read,
                extra_write,
                allow_network,
                serial_ports,
            }) => exec::sandbox::Policy::Dev {
                deny_read: deny_read
                    .iter()
                    .chain(&self.protected_paths)
                    .cloned()
                    .collect(),
                extra_write: extra_write.iter().cloned().chain(roots).collect(),
                allow_network: *allow_network,
                serial_ports: *serial_ports,
            },
            Some(exec::sandbox::Policy::Strict {
                allow_network,
                deny_read,
                extra_write,
                serial_ports,
            }) => exec::sandbox::Policy::Strict {
                allow_network: *allow_network,
                deny_read: deny_read
                    .iter()
                    .chain(&self.protected_paths)
                    .cloned()
                    .collect(),
                extra_write: extra_write.iter().cloned().chain(roots).collect(),
                serial_ports: *serial_ports,
            },
            None => exec::sandbox::Policy::Strict {
                allow_network: self.allow_network,
                deny_read: self.protected_paths.clone(),
                extra_write: roots.collect(),
                serial_ports: false,
            },
        }
    }

    /// Run bash with no sandbox, only a scrubbed environment. An explicit operator opt-out.
    pub fn without_sandbox(mut self) -> Self {
        self.unsandboxed = true;
        self
    }

    /// Concise human-readable summary of the active shell sandbox and network posture.
    pub fn sandbox_summary(&self) -> String {
        if self.unsandboxed {
            return "off (unsandboxed)".to_owned();
        }
        let (mode, allow_network) = match self.sandbox_policy() {
            exec::sandbox::Policy::Strict { allow_network, .. } => ("strict", allow_network),
            exec::sandbox::Policy::Dev { allow_network, .. } => ("dev", allow_network),
        };
        let network = if !allow_network {
            "network blocked"
        } else if self.network_rules.is_some() {
            "network filtered"
        } else {
            "network allowed"
        };
        format!("{mode} ({network})")
    }

    /// Whether sandboxed shell commands are refused `path` because it lies under a `deny_read`
    /// or protected-storage entry. The path itself is matched as well as its resolved form: running
    /// a symlinked interpreter reads the link even when its target is visible.
    pub fn sandbox_hides(&self, path: &Path) -> bool {
        if self.unsandboxed {
            return false;
        }
        let denied = match self.sandbox_policy() {
            exec::sandbox::Policy::Dev { deny_read, .. }
            | exec::sandbox::Policy::Strict { deny_read, .. } => deny_read,
        };
        let canonical = Self::canonical_prefix(path);
        denied.iter().any(|denied| {
            let resolved = Self::canonical_prefix(denied);
            path.starts_with(denied)
                || path.starts_with(&resolved)
                || canonical.starts_with(&resolved)
        })
    }

    /// Select the shell that runs `bash` commands (`shell.backend`).
    pub fn with_shell_backend(mut self, backend: crate::config::types::ShellBackend) -> Self {
        self.shell_backend = backend;
        self
    }

    /// Apply the whole `[shell]` section: backend, output minimizer and git guard.
    pub fn with_shell_config(mut self, shell: &crate::config::types::ShellConfig) -> Self {
        self.shell_backend = shell.backend;
        self.minimize_output = shell.minimize_output;
        self.git_guard = shell.git_guard;
        self
    }

    /// Share a limit on heavy builds with every workspace that uses the same `dir`. A `limit` of
    /// zero sizes it to this machine.
    pub fn with_build_slots(mut self, dir: &Path, limit: usize) -> Self {
        self.build_slots = Some(Arc::new(exec::schedule::build_slots::Slots::new(
            dir, limit,
        )));
        self
    }

    /// Mark this workspace as a delegated worker running in the parent's live checkout, which is
    /// what `shell.git_guard = "workers"` protects.
    pub fn with_shared_checkout(mut self, shared: bool) -> Self {
        self.shared_checkout = shared;
        self
    }

    pub(crate) fn minimizing_output(&self) -> bool {
        self.minimize_output
    }

    /// Whether `bash` and `bg` refuse git commands that discard uncommitted work here.
    pub(crate) fn git_guard_active(&self) -> bool {
        use crate::config::types::GitGuard;
        match self.git_guard {
            GitGuard::Always => true,
            GitGuard::Workers => self.shared_checkout,
            GitGuard::Off => false,
        }
    }

    pub(crate) fn git_guard_policy(&self) -> crate::config::types::GitGuard {
        self.git_guard
    }

    /// Choose the `edit`/`read` contract (default: hashline).
    pub fn with_edit_mode(mut self, mode: EditMode) -> Self {
        self.edit_mode = mode;
        self
    }

    pub fn with_edit_settings(mut self, settings: EditSettings) -> Self {
        self.edit_mode = settings.mode;
        self.edit_settings = settings;
        self
    }
    pub fn edit_settings(&self) -> &EditSettings {
        &self.edit_settings
    }
    /// Enables the bash intent interceptor for this session. `available_tools` are the tool names
    /// offered to the model; a redirect is applied only when its target is among them.
    pub fn with_bash_interceptor(
        mut self,
        config: crate::config::tools::bash_interceptor::BashInterceptorConfig,
        available_tools: Vec<String>,
    ) -> Self {
        self.bash_interceptor = Some((config, available_tools));
        self.bash_lookup_hints = Arc::default();
        self
    }
    pub fn bash_interceptor(
        &self,
    ) -> Option<&(
        crate::config::tools::bash_interceptor::BashInterceptorConfig,
        Vec<String>,
    )> {
        self.bash_interceptor.as_ref()
    }
    /// Records deferred tools that `Hint` mode may point the model toward loading via `tool_search`.
    pub fn with_bash_interceptor_loadable(mut self, loadable_tools: Vec<String>) -> Self {
        self.bash_interceptor_loadable = loadable_tools;
        self
    }
    pub fn bash_interceptor_loadable(&self) -> &[String] {
        &self.bash_interceptor_loadable
    }
    pub(crate) fn bash_lookup_hints(&self) -> usize {
        self.bash_lookup_hints
            .load(std::sync::atomic::Ordering::Relaxed)
    }
    pub(crate) fn record_bash_lookup_hint(&self) {
        self.bash_lookup_hints
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    /// Applies the user's SSH settings (`Config.ssh`) to `ssh://` reads and writes.
    pub fn with_ssh_config(mut self, ssh: crate::config::tools::ssh::SshConfig) -> Self {
        self.ssh = ssh;
        self
    }
    pub fn ssh_config(&self) -> &crate::config::tools::ssh::SshConfig {
        &self.ssh
    }
    /// Applies the `[ssh_hosts]` table, merged with `~/.ssh/config` aliases, to `ssh://` targets.
    pub fn with_ssh_hosts(
        mut self,
        configured: &BTreeMap<String, crate::config::types::SshHostConfig>,
    ) -> Self {
        self.ssh_hosts = Arc::new(match crate::config::paths::home_dir() {
            Some(home) => integrations::ssh::host_targets(&home, configured),
            None => BTreeMap::new(),
        });
        self
    }
    pub fn ssh_hosts(&self) -> &BTreeMap<String, integrations::ssh::Target> {
        &self.ssh_hosts
    }
    /// Installs (or with `None` removes) the resolver for host-served resource schemes.
    pub fn set_host_uris(
        &mut self,
        resolver: Option<Arc<dyn integrations::host_uri::HostUriResolver>>,
    ) {
        self.host_uris = resolver;
    }
    pub fn host_uris(&self) -> Option<&Arc<dyn integrations::host_uri::HostUriResolver>> {
        self.host_uris.as_ref()
    }
    pub fn with_edit_repair(mut self, repair: Arc<dyn EditRepair>) -> Self {
        self.edit_repair = edit::editing::RepairSlot(Some(repair));
        self
    }
    pub fn with_edit_blackbox_dir(mut self, path: PathBuf) -> Self {
        self.edit_blackbox_dir = Some(path);
        self
    }

    /// Install the observer that sees every file mutation before it happens.
    pub fn with_observer(mut self, observer: Arc<dyn WriteObserver>) -> Self {
        self.observer = ObserverSlot(Some(observer));
        self
    }

    /// Route this session's text reads and writes through the ACP client (see [`ClientFileIo`]).
    /// Copies from [`Workspace::rebased`] and speculative workspaces never inherit the bridge: an
    /// isolated copy is a different tree, and the editor's buffers belong to the live project.
    pub fn set_client_files(&mut self, client: Arc<dyn ClientFileIo>) {
        self.client_files = ClientFilesSlot(Some(client));
    }

    pub(crate) fn client_files(&self) -> Option<&dyn ClientFileIo> {
        self.client_files.0.as_deref()
    }

    /// The installed write observer, shared with a child that edits the same project directly.
    pub fn observer(&self) -> Option<Arc<dyn WriteObserver>> {
        self.observer.0.clone()
    }

    pub fn edit_mode(&self) -> EditMode {
        self.edit_mode
    }

    pub fn with_syntax_guard(mut self, enabled: bool) -> Self {
        self.syntax_guard = enabled;
        self
    }
    pub(crate) fn syntax_guard_enabled(&self) -> bool {
        self.syntax_guard
    }
    /// Refuse (instead of only reporting) edits that add parser errors; the controller sets it on the
    /// small and lean local tiers. It needs the syntax guard, and `allow_syntax_errors` overrides it.
    pub fn with_syntax_block(mut self, enabled: bool) -> Self {
        self.syntax_block = enabled;
        self
    }
    pub fn syntax_blocking(&self) -> bool {
        self.syntax_guard && self.syntax_block
    }
    pub(crate) fn syntax_advisory(
        &self,
        path: &Path,
        before: &str,
        proposed: &str,
    ) -> Option<String> {
        if self.syntax_guard {
            edit::syntax::advisory(path, before, proposed)
        } else {
            None
        }
    }

    /// The same sandbox, edit policy, and SSH settings over another directory, such as an isolated
    /// project copy. Attached roots, edit history, and the write observer are not shared: the copy
    /// reaches the project only through an explicit merge.
    pub fn rebased(&self, root: &Path) -> Result<Workspace> {
        let mut copy = Workspace::new(root)?;
        copy.sandbox = self.sandbox.clone();
        copy.allow_network = self.allow_network;
        copy.network_rules = self.network_rules.clone();
        copy.web_network_block = self.web_network_block;
        copy.host_uris = self.host_uris.clone();
        copy.policy = self.policy.clone();
        copy.protected_paths = self.protected_paths.clone();
        copy.credential_paths = self.credential_paths.clone();
        copy.unsandboxed = self.unsandboxed;
        copy.bash_interceptor = self.bash_interceptor.clone();
        copy.bash_interceptor_loadable = self.bash_interceptor_loadable.clone();
        copy.shell_backend = self.shell_backend;
        copy.minimize_output = self.minimize_output;
        copy.git_guard = self.git_guard;
        copy.edit_mode = self.edit_mode;
        copy.edit_settings = self.edit_settings.clone();
        copy.edit_repair = self.edit_repair.clone();
        copy.edit_blackbox_dir = self.edit_blackbox_dir.clone();
        copy.syntax_guard = self.syntax_guard;
        copy.syntax_block = self.syntax_block;
        copy.ssh = self.ssh.clone();
        copy.ssh_hosts = Arc::clone(&self.ssh_hosts);
        copy.artifacts = self.artifacts.clone();
        copy.schedule = self.schedule.clone();
        copy.build_slots = self.build_slots.clone();
        if let Some(session) = &self.cargo_session {
            copy = copy.with_cargo_session(session)?;
        }
        Ok(copy)
    }

    /// The same session configuration (sandbox, edit mode, SSH, artifacts) over another primary
    /// root, for `/move` in a live session. Attached roots belonged to the old project and are dropped.
    pub fn reroot(&self, root: &Path) -> Result<Workspace> {
        let fresh = Workspace::new(root)?;
        let mut next = self.clone();
        next.root = fresh.root;
        next.web_pages = Arc::default();
        next.file_handles = Arc::new(Mutex::new(
            self.file_handles
                .lock()
                .expect("file handle registry poisoned")
                .retired(),
        ));
        next.additional_roots.clear();
        next.read_only_roots.clear();
        next.sensitive_roots.clear();
        if let Some(session) = &self.cargo_session {
            next = next.with_cargo_session(session)?;
        }
        Ok(next)
    }

    pub(crate) fn staged_rewrites(&self) -> &edit::ast::StagedPreviews {
        &self.staged_rewrites
    }
    pub(crate) fn store(&self) -> MutexGuard<'_, edit::hashline::EditStore> {
        self.edits
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
    /// Record immutable search/read evidence; callers pass only complete verbatim source rows.
    pub fn record_edit_witnesses(
        &self,
        path: &Path,
        source: &str,
        complete_ranges: &[(usize, usize)],
    ) -> Result<(), String> {
        self.record_witnesses(path, source, complete_ranges, false)
    }
    /// [`Self::record_edit_witnesses`] for a broad search page: new files enter at the old end of
    /// the witness store's eviction order (see `Store::record_search`).
    pub fn record_search_witnesses(
        &self,
        path: &Path,
        source: &str,
        complete_ranges: &[(usize, usize)],
    ) -> Result<(), String> {
        self.record_witnesses(path, source, complete_ranges, true)
    }
    fn record_witnesses(
        &self,
        path: &Path,
        source: &str,
        complete_ranges: &[(usize, usize)],
        search: bool,
    ) -> Result<(), String> {
        if complete_ranges.is_empty() {
            return Ok(());
        }
        if source.len() > edit::hashline::MAX_FILE as usize {
            return Err("edit witness source exceeds 4 MiB".into());
        }
        let resolved = self.resolve_read(&self.rel(path))?;
        if resolved != path {
            return Err("edit witness target is not a canonical workspace path".into());
        }
        let lf = edit::hashline::normalize(source);
        let count = edit::hashline::split_lines(&lf).len();
        if complete_ranges
            .iter()
            .any(|&(a, b)| a == 0 || b < a || b > count)
        {
            return Err("edit witness ranges are out of bounds".into());
        }
        if lf.len() > edit::hashline::MAX_FILE as usize {
            return Err("edit witness source exceeds 4 MiB".into());
        }
        let current = edit::edit_transaction::read(self, path)?
            .ok_or("edit witness target no longer exists")?;
        if current.text != source {
            return Err("edit witness source changed before publication; not recorded".into());
        }
        if search {
            self.store().record_search(path, &lf, complete_ranges);
        } else {
            self.store().record(path, &lf, complete_ranges);
        }
        Ok(())
    }
    /// Complete source rows returned by the owner-local notebook cell reader.
    pub fn record_notebook_cell_witnesses(
        &self,
        path: &Path,
        raw: &str,
        index: usize,
        coverage: &[(usize, usize)],
    ) -> Result<(), String> {
        edit::edit_source::record_cell(self, path, raw, index, coverage)
    }

    pub fn observe_write(&self, abs: &Path) -> Result<(), String> {
        self.check_protected_mutation(abs)?;
        code::navigation::invalidate(abs);
        match &self.observer.0 {
            Some(observer) => observer
                .before_write(abs)
                .map_err(|e| format!("write to {:?} blocked by the harness: {e:#}", self.rel(abs))),
            None => Ok(()),
        }
    }

    pub fn observe_delete(&self, abs: &Path) -> Result<(), String> {
        self.check_protected_mutation(abs)?;
        code::navigation::invalidate(abs);
        match &self.observer.0 {
            Some(observer) => observer.before_delete(abs).map_err(|e| {
                format!(
                    "delete of {:?} blocked by the harness: {e:#}",
                    self.rel(abs)
                )
            }),
            None => Ok(()),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Advisory changes to previously observed native text in the primary workspace.
    /// Does not refresh snapshots, grant edit witnesses or provide overwrite protection.
    /// Round-robin polling considers at most 64 files, reads at most 4 MiB, and returns
    /// at most 16 paths. Files over 256 KiB and notebooks are skipped. The 50 ms budget
    /// is cooperative between filesystem calls (slow filesystems can exceed it).
    /// Missing/unreadable versions are deduplicated by error kind until recovery or reread.
    pub fn changed_observations(&self) -> Vec<String> {
        self.changed_observations_with_context()
            .into_iter()
            .map(|change| change.path)
            .collect()
    }

    /// Same one-shot poll as `changed_observations`, retaining advisory Eval intent.
    pub fn changed_observations_with_context(&self) -> Vec<hashline::ChangedObservation> {
        edit::hashline::changed_observations(self)
    }

    pub(crate) fn snapshot_command_observations(
        &self,
        cwd: &Path,
        command: &str,
    ) -> edit::hashline::CommandObservationSnapshot {
        edit::hashline::snapshot_command_observations(self, cwd, command)
    }

    pub(crate) fn acknowledge_command_observations(
        &self,
        snapshot: &edit::hashline::CommandObservationSnapshot,
    ) {
        edit::hashline::acknowledge_command_observations(self, snapshot);
    }

    /// Every root this workspace may touch: the primary root first, then the
    /// additional roots attached with `with_additional_roots`.
    pub fn roots(&self) -> impl Iterator<Item = &Path> {
        std::iter::once(self.root.as_path())
            .chain(self.additional_roots.iter().map(PathBuf::as_path))
    }

    fn read_roots(&self) -> impl Iterator<Item = &Path> {
        self.roots()
            .chain(self.read_only_roots.iter().map(PathBuf::as_path))
    }

    /// Exclusions for automatic workspace scans, even when a sensitive native grant is active.
    pub fn file_tracking_exclusions(&self) -> impl Iterator<Item = &Path> {
        self.protected_paths
            .iter()
            .chain(&self.credential_paths)
            .map(PathBuf::as_path)
    }

    /// Exclude private trees from native tools, including when the shell sandbox is off.
    /// Missing tails are retained so protection also covers state created later.
    pub fn with_protected_paths(mut self, paths: &[PathBuf]) -> Self {
        self.protected_paths = paths
            .iter()
            .map(|path| {
                let absolute = if path.is_absolute() {
                    path.clone()
                } else {
                    self.root.join(path)
                };
                Self::canonical_prefix(&absolute)
            })
            .collect();
        self
    }
    /// Validate a requested existing directory without granting it. Sensitive requests must
    /// name a directory inside protected storage, never an ancestor (for example home).
    pub fn directory_request(&self, dir: &Path, sensitive: bool) -> Result<PathBuf> {
        let absolute = if dir.is_absolute() {
            dir.to_owned()
        } else {
            self.root.join(dir)
        };
        let canonical = Self::canonical_dir(&absolute)?;
        ensure!(
            canonical.parent().is_some(),
            "the filesystem root cannot be added"
        );
        if sensitive {
            ensure!(
                self.protected_paths
                    .iter()
                    .any(|p| canonical.starts_with(Self::canonical_prefix(p))),
                "sensitive access must name a directory inside protected Dial storage, not its ancestor"
            );
            ensure!(
                !self.credential_paths.iter().any(|p| {
                    let p = Self::canonical_prefix(p);
                    canonical.starts_with(&p) || p.starts_with(&canonical)
                }),
                "sensitive directory includes credentials; request a narrower non-credential directory"
            );
        }
        Ok(canonical)
    }

    /// Apply an explicit human-approved native-file exception. Callers must display the
    /// canonical path and obtain a separate decision; ordinary root attachment never calls this.
    pub fn grant_sensitive_directory(&mut self, canonical: &Path) -> Result<()> {
        let checked = self.directory_request(canonical, true)?;
        ensure!(checked == canonical, "directory changed since approval");
        if checked != self.root && !self.additional_roots.contains(&checked) {
            self.additional_roots.push(checked.clone());
        }
        if !self.sensitive_roots.contains(&checked) {
            self.sensitive_roots.push(checked);
        }
        Ok(())
    }

    fn sensitive_access(&self, path: &Path) -> bool {
        if self.sensitive_roots.is_empty() {
            return false;
        }
        self.sensitive_access_canonical(&Self::canonical_prefix(path))
    }

    fn sensitive_access_canonical(&self, canonical: &Path) -> bool {
        // Only an explicitly granted sensitive root can apply; skip checks in the common case.
        if self.sensitive_roots.is_empty() {
            return false;
        }
        !self
            .credential_paths
            .iter()
            .any(|p| canonical.starts_with(p))
            && self
                .sensitive_roots
                .iter()
                .any(|root| canonical.starts_with(root))
    }

    pub(crate) fn is_protected_canonical(&self, canonical: &Path) -> bool {
        if self.protected_paths.is_empty() {
            return false;
        }
        if self.sensitive_access_canonical(canonical) {
            return false;
        }
        self.protected_paths
            .iter()
            .any(|protected| canonical.starts_with(protected))
    }

    pub(crate) fn is_protected(&self, path: &Path) -> bool {
        if self.protected_paths.is_empty() {
            return false;
        }
        let canonical = Self::canonical_prefix(path);
        if self.sensitive_access_canonical(&canonical) {
            return false;
        }
        self.protected_paths
            .iter()
            .any(|protected| path.starts_with(protected) || canonical.starts_with(protected))
    }

    fn check_protected_mutation(&self, path: &Path) -> Result<(), String> {
        let canonical = Self::canonical_prefix(path);
        if !self.roots().any(|root| canonical.starts_with(root)) {
            return Err("mutation is outside writable workspace roots (read-only access does not grant writes)".into());
        }
        // Git configuration and hooks are executed later by host-side Git. Native mutations
        // respect the same metadata boundary as sandboxed shell commands, including linked
        // worktrees, aliases, and deleting an ancestor of the metadata directory.
        let roots: Vec<_> = self.roots().map(Path::to_path_buf).collect();
        if [path, canonical.as_path()].iter().any(|path| {
            path.components()
                .any(|component| component.as_os_str() == ".git")
        }) {
            return Err("mutation would affect protected Git metadata; use an approved git operation instead".into());
        }
        if sandbox::git_metadata(&roots)?.iter().any(|metadata| {
            path.starts_with(metadata)
                || metadata.starts_with(path)
                || canonical.starts_with(metadata)
                || metadata.starts_with(&canonical)
        }) {
            return Err("mutation would affect protected Git metadata; use an approved git operation instead".into());
        }
        if self.protected_paths.is_empty() {
            return Ok(());
        }
        if self.sensitive_access_canonical(&canonical) {
            return Ok(());
        }
        if self.is_protected_canonical(&canonical)
            || self.protected_paths.iter().any(|protected| {
                path.starts_with(protected)
                    || protected.starts_with(path)
                    || protected.starts_with(&canonical)
            })
        {
            return Err("mutation would affect protected Dial storage".into());
        }
        Ok(())
    }

    /// Resolve a model-supplied path to a canonical-prefixed absolute path that
    /// lies inside one of the workspace roots. Relative paths resolve against the
    /// primary root; absolute paths must fall under some root. The target need not
    /// exist; existing components are resolved through symlinks and re-checked.
    pub fn resolve(&self, input: &str) -> Result<PathBuf, String> {
        self.resolve_checked(input)
            .map_err(|error| error.to_string())
    }

    fn resolve_checked(&self, input: &str) -> io::Result<PathBuf> {
        let expanded = self.expand_file_handle_checked(input)?;
        if file_handles::is_handle_with_selector(input) {
            return Err(io::Error::other(
                "read selectors are not accepted by path resolution",
            ));
        }
        self.resolve_literal(&expanded, false)
    }

    fn expand_path_prefixes<'a>(&self, input: &'a str) -> std::borrow::Cow<'a, str> {
        if (input == "~" || input.starts_with("~/"))
            && let Some(home) = crate::config::paths::home_dir()
        {
            let rest = input.strip_prefix("~/").unwrap_or("");
            let joined = if rest.is_empty() {
                home
            } else {
                home.join(rest)
            };
            return std::borrow::Cow::Owned(joined.to_string_lossy().into_owned());
        }
        for prefix in ["$TMPDIR", "${TMPDIR}"] {
            if input == prefix || input.starts_with(&format!("{prefix}/")) {
                let rest = input
                    .strip_prefix(prefix)
                    .unwrap_or("")
                    .trim_start_matches('/');
                // Shell and kernel launches use workspace scratch. Before its first creation,
                // never expand this alias to the controller's unrelated host temp directory.
                let base = self.root.join(crate::workspace_copy::SCRATCH_DIR);
                let joined = if rest.is_empty() {
                    base
                } else {
                    base.join(rest)
                };
                return std::borrow::Cow::Owned(joined.to_string_lossy().into_owned());
            }
        }
        std::borrow::Cow::Borrowed(input)
    }

    fn resolve_literal(&self, input: &str, read_only: bool) -> io::Result<PathBuf> {
        if input.contains('\0') {
            return Err(io::Error::other("path contains a NUL byte"));
        }
        let expanded = self.expand_path_prefixes(input);
        let path = Path::new(expanded.as_ref());
        if !path.is_absolute() && !self.sensitive_roots.is_empty() {
            let absolute = Self::canonical_prefix(&self.root.join(path));
            if self.sensitive_access(&absolute) {
                return self.resolve_literal(&absolute.to_string_lossy(), read_only);
            }
        }
        let (root, relative): (&Path, PathBuf) = if path.is_absolute() {
            let within = |candidate: &Path| {
                self.roots()
                    .chain(
                        self.read_only_roots
                            .iter()
                            .map(PathBuf::as_path)
                            .filter(|_| read_only),
                    )
                    .filter_map(|root| {
                        candidate
                            .strip_prefix(root)
                            .ok()
                            .map(|rest| (root, rest.to_path_buf()))
                    })
                    .max_by_key(|(root, _)| root.components().count())
            };
            // Roots are canonical (`/private/var` on macOS); input may name the same place through a symlink.
            within(path)
                .or_else(|| within(&Self::canonical_prefix(path)))
                .ok_or_else(|| {
                    if self.is_protected(&Self::canonical_prefix(path)) {
                        return io::Error::new(io::ErrorKind::PermissionDenied, Self::protected_refusal(input));
                    }
                    // Name the directory to add, so the model can ask for it instead of giving up.
                    let project = path
                        .ancestors()
                        .skip(1)
                        .find(|dir| dir.join(".git").exists())
                        .or_else(|| path.parent())
                        .unwrap_or(path);
                    let text = path.to_string_lossy();
                    let hint = if text.contains("/.cargo/registry/")
                        || text.contains("/.cargo/git/")
                        || text.contains("/.rustup/toolchains/")
                        || text.contains("/site-packages/")
                        || text.contains("/pkg/mod/")
                    {
                        " For dependency source, use `read` action=dependency when offered. Find it with `tools` action=discover."
                    } else if Self::in_system_temp(path) {
                        " For scratch files, use a workspace path such as `.tmp/<name>` instead of a system temp directory."
                    } else {
                        ""
                    };
                    io::Error::new(io::ErrorKind::PermissionDenied, format!(
                        "path {input:?} is {} with path {:?} to ask for a yes/no access approval, then retry the tool. Normal directory access does not unlock protected Dial storage; that requires a separate sensitive request.{hint}",
                        Self::OUTSIDE_WORKSPACE_ASK_HINT,
                        project.display()
                    ))
                })?
        } else {
            (self.root.as_path(), path.to_path_buf())
        };
        let mut current = root.to_path_buf();
        if self.is_protected_canonical(&current) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                Self::protected_refusal(input),
            ));
        }
        let mut missing = false;
        for component in relative.components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => {
                    if missing || current.as_path() == root {
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            format!("path {input:?} escapes the workspace"),
                        ));
                    }
                    current.pop();
                }
                Component::Normal(name) => {
                    current.push(name);
                    if self.is_protected_canonical(&current) {
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            Self::protected_refusal(input),
                        ));
                    }
                    if missing {
                        continue;
                    }
                    match std::fs::symlink_metadata(&current) {
                        Ok(meta) if meta.file_type().is_symlink() => {
                            current = std::fs::canonicalize(&current).map_err(|error| {
                                io::Error::new(
                                    error.kind(),
                                    format!("path {input:?} goes through a dangling symlink"),
                                )
                            })?;
                            if !current.starts_with(root) {
                                return Err(io::Error::new(
                                    io::ErrorKind::PermissionDenied,
                                    format!(
                                        "path {input:?} follows a symlink out of the workspace"
                                    ),
                                ));
                            }
                            if self.is_protected_canonical(&current) {
                                return Err(io::Error::new(
                                    io::ErrorKind::PermissionDenied,
                                    Self::protected_refusal(input),
                                ));
                            }
                        }
                        Ok(_) => {}
                        Err(e) if e.kind() == io::ErrorKind::NotFound => missing = true,
                        Err(e) => {
                            return Err(io::Error::new(
                                e.kind(),
                                format!("cannot access {input:?}: {e}"),
                            ));
                        }
                    }
                }
                Component::RootDir | Component::Prefix(_) => {
                    return Err(io::Error::other(format!(
                        "path {input:?} is not a valid workspace path"
                    )));
                }
            }
        }
        Ok(current)
    }

    pub const OUTSIDE_WORKSPACE_ASK_HINT: &str =
        "outside the workspace; call `ask` action=directory";
    pub const PROTECTED_STORAGE_REFUSAL: &str = "enters protected Dial storage";

    /// The refusal for a path in protected Dial storage, judged by the requested `input` (the
    /// walk may stop at a protected ancestor). Session transcripts are the usual target, and
    /// `session_search` reads them under Dial's own authority.
    fn protected_refusal(input: &str) -> String {
        let path = Path::new(input);
        let transcript = path.extension().is_some_and(|ext| ext == "jsonl")
            && path.components().any(|part| part.as_os_str() == "sessions");
        if transcript {
            format!(
                "path {input:?} is a Dial session transcript in protected Dial storage; search past sessions with the session_search tool instead"
            )
        } else {
            format!("path {input:?} {}", Self::PROTECTED_STORAGE_REFUSAL)
        }
    }

    /// Attach extra directories the session may read and write alongside the primary
    /// root. Each must be an existing directory; duplicates and the primary root are skipped.
    pub fn with_additional_roots(mut self, dirs: &[PathBuf]) -> Result<Self> {
        for dir in dirs {
            let canonical = Self::canonical_dir(dir)?;
            if canonical != self.root {
                self.add_root(&canonical)?;
            }
        }
        Ok(self)
    }

    /// Grant native read/search access to existing directories for this process only.
    /// Relative directories resolve against the primary workspace. Private storage and symlink
    /// checks still apply. This never changes shell access or writable roots.
    ///
    /// # Errors
    /// Refuses missing directories, filesystem roots and protected Dial storage.
    pub fn with_read_only_roots(mut self, dirs: &[PathBuf]) -> Result<Self> {
        self.read_only_roots.clear();
        for dir in dirs {
            let canonical = self.directory_request(dir, false)?;
            ensure!(
                !self.is_protected(&canonical),
                "read-only directory enters protected Dial storage"
            );
            if !self.read_only_roots.contains(&canonical) {
                self.read_only_roots.push(canonical);
            }
        }
        Ok(self)
    }

    /// Resolve a native read/search path without granting mutation authority.
    pub fn resolve_read(&self, input: &str) -> Result<PathBuf, String> {
        let expanded = self
            .expand_file_handle_checked(input)
            .map_err(|e| e.to_string())?;
        if file_handles::is_handle_with_selector(input) {
            return Err("read selectors are not accepted by path resolution".into());
        }
        self.resolve_literal(&expanded, true)
            .map_err(|e| e.to_string())
    }

    /// Extra roots attached to this workspace, in the order they were added.
    pub fn additional_roots(&self) -> &[PathBuf] {
        &self.additional_roots
    }

    /// Extra read-only roots granted to native file tools, in the order they were added.
    pub fn read_only_roots(&self) -> &[PathBuf] {
        &self.read_only_roots
    }

    /// Attach one read-only directory at run time for native read/search tools only.
    /// Returns `false` when already attached. Refuses filesystem roots and protected storage.
    pub fn add_read_only_root(&mut self, dir: &Path) -> Result<bool> {
        let canonical = self.directory_request(dir, false)?;
        ensure!(
            !self.is_protected(&canonical),
            "read-only directory enters protected Dial storage"
        );
        if self.read_only_roots.contains(&canonical) {
            return Ok(false);
        }
        self.read_only_roots.push(canonical);
        Ok(true)
    }

    /// Detach a runtime read-only root. Returns `false` when it was not attached.
    pub fn remove_read_only_root(&mut self, dir: &Path) -> bool {
        let target = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        let before = self.read_only_roots.len();
        self.read_only_roots.retain(|root| *root != target);
        self.read_only_roots.len() != before
    }

    /// Attach one directory at run time. Returns `false` when it is already a root and
    /// refuses the primary root, which is always present.
    pub fn add_root(&mut self, dir: &Path) -> Result<bool> {
        let canonical = Self::canonical_dir(dir)?;
        ensure!(
            canonical != self.root,
            "{} is already the primary workspace root",
            canonical.display()
        );
        if self.additional_roots.contains(&canonical) {
            return Ok(false);
        }
        self.additional_roots.push(canonical);
        Ok(true)
    }

    /// Detach an extra root. Returns `false` when it is not attached. The primary root
    /// cannot be removed. A directory that no longer exists can still be detached by path.
    pub fn remove_root(&mut self, dir: &Path) -> Result<bool> {
        let target = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        ensure!(
            target != self.root,
            "{} is the primary workspace root and cannot be removed",
            target.display()
        );
        let before = self.additional_roots.len();
        self.additional_roots.retain(|root| *root != target);
        self.sensitive_roots.retain(|root| *root != target);
        Ok(self.additional_roots.len() != before)
    }

    fn canonical_dir(dir: &Path) -> Result<PathBuf> {
        let canonical = dir
            .canonicalize()
            .with_context(|| format!("workspace directory {} does not exist", dir.display()))?;
        ensure!(
            canonical.is_dir(),
            "workspace directory {} is not a directory",
            canonical.display()
        );
        Ok(canonical)
    }

    /// Whether `path` lies in a conventional system temp directory, where models put scratch files.
    fn in_system_temp(path: &Path) -> bool {
        let canonical = Self::canonical_prefix(path);
        ["/tmp", "/var/tmp"]
            .iter()
            .map(PathBuf::from)
            .chain(std::iter::once(std::env::temp_dir()))
            .any(|dir| {
                path.starts_with(&dir) || canonical.starts_with(Self::canonical_prefix(&dir))
            })
    }

    /// `path` with its deepest existing ancestor canonicalized and the missing tail re-appended, so an
    /// absolute path named through a symlink (`/var` → `/private/var`) compares against canonical roots.
    fn canonical_prefix(path: &Path) -> PathBuf {
        let mut tail: Vec<std::ffi::OsString> = Vec::new();
        let mut head = path.to_path_buf();
        loop {
            if let Ok(canonical) = head.canonicalize() {
                return tail
                    .iter()
                    .rev()
                    .fold(canonical, |acc, part| acc.join(part));
            }
            match (
                head.file_name().map(ToOwned::to_owned),
                head.parent().map(Path::to_path_buf),
            ) {
                (Some(name), Some(parent)) => {
                    tail.push(name);
                    head = parent;
                }
                _ => return path.to_path_buf(),
            }
        }
    }

    /// Existing directory a controller can ask to attach for this explicit local path. This is
    /// discovery only: tools must still resolve the original argument after any human decision.
    /// Never widen a read-only launch grant, follow a workspace escape, or propose a sensitive
    /// exception for a command. Sensitive native access must pass the ordinary two decisions.
    pub fn pending_directory_access(&self, input: &str, tool: &str) -> Option<(PathBuf, bool)> {
        let expanded = self.expand_path_prefixes(input);
        let path = Path::new(expanded.as_ref());
        if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
            return None;
        }
        let path = if tool == "read" {
            Path::new(fs::select::split_target(self, expanded.as_ref()).ok()?.0)
        } else {
            path
        };
        let canonical = Self::canonical_prefix(path);
        let sensitive = self.is_protected(&canonical);
        if self
            .read_only_roots
            .iter()
            .any(|root| canonical.starts_with(root))
        {
            return None;
        }
        if sensitive
            && !(matches!(tool, "read" | "edit" | "write")
                || surface::families::is_file_search(tool))
        {
            return None;
        }
        // A symlink that points out of an existing root is not an invitation to attach its target.
        if self
            .read_roots()
            .any(|root| path.starts_with(root) && !canonical.starts_with(root))
            || (!sensitive && self.read_roots().any(|root| canonical.starts_with(root)))
        {
            return None;
        }
        let directory = if path.is_dir() { path } else { path.parent()? };
        self.directory_request(directory, sensitive).ok()?;
        Some((directory.to_owned(), sensitive))
    }

    /// Resolve a native read path, including selectors, even when its target is missing.
    /// Missing targets remain confined paths; this does not grant read access or a witness.
    pub fn resolve_read_target(&self, input: &str) -> Result<PathBuf, String> {
        let (path, _) = fs::select::split_target(self, input)?;
        self.resolve_read(path)
    }

    /// Bounded, workspace-confined identity for a read observation, including selectors.
    /// Directories hash the same visible listing as `read`, not metadata or hidden descendants.
    /// Used only to expire recovery feedback; this is not access, a witness or verification evidence.
    pub fn read_identity(&self, input: &str) -> Option<[u8; 32]> {
        self.observation_identity(input, false)
    }

    /// Retry dependencies, unlike source receipts, include SQLite sidecars.
    pub fn retry_identity(&self, input: &str) -> Option<[u8; 32]> {
        self.observation_identity(input, true)
    }

    fn observation_identity(&self, input: &str, companions: bool) -> Option<[u8; 32]> {
        use sha2::{Digest, Sha256};
        let path = self.resolve_read_target(input).ok()?;
        if path.is_dir() {
            return fs::files::list_dir(self, &path)
                .ok()
                .map(|listing| Sha256::digest(listing.as_bytes()).into());
        }
        let (path, digest, sqlite) = self.file_version(&path)?;
        if !companions || !sqlite {
            return Some(digest);
        }
        // A checkpoint or a commit can change the visible schema without changing
        // the main file. Track only companions of actual SQLite inputs, never
        // recurse on sidecar contents or authorize through this fingerprint.
        let mut version = Sha256::new();
        version.update(digest);
        for (suffix, length) in fs::binary::sqlite_companions(self, &path).ok()? {
            version.update(suffix);
            version.update(length.to_le_bytes());
            if suffix != "-shm" {
                let companion = format!("{}{suffix}", path.to_str()?);
                version.update(self.file_identity(Path::new(&companion))?.1);
            }
        }
        Some(version.finalize().into())
    }

    /// Canonical workspace path and SHA-256 of an exact file path (never a read selector, since
    /// file names may contain `:`). `None` for paths outside every root, protected storage,
    /// non-UTF-8 names, missing or unreadable targets, directories and files over 16 MiB.
    /// Recovery bookkeeping only; this is not verification evidence.
    pub fn file_identity(&self, input: &Path) -> Option<(PathBuf, [u8; 32])> {
        self.file_version(input)
            .map(|(path, digest, _)| (path, digest))
    }

    fn file_version(&self, input: &Path) -> Option<(PathBuf, [u8; 32], bool)> {
        use sha2::{Digest, Sha256};
        let (path, data) = self.bounded_file(input, 16 * 1024 * 1024)?;
        Some((
            path,
            Sha256::digest(&data).into(),
            data.starts_with(b"SQLite format 3\0"),
        ))
    }

    /// Read at most `limit` bytes to sample record layouts, never a witness or a passing check.
    pub fn verification_prefix(&self, input: &Path, limit: u64) -> Option<String> {
        use std::io::Read;
        let path = self.resolve_read(input.to_str()?).ok()?;
        if path != input || !path.starts_with(self.root()) {
            return None;
        }
        let file = edit::edit_transaction::open_read(self, &path).ok()?;
        let mut data = Vec::new();
        file.take(limit).read_to_end(&mut data).ok()?;
        let text = match std::str::from_utf8(&data) {
            Ok(text) => text,
            Err(error) if error.error_len().is_none() => {
                std::str::from_utf8(&data[..error.valid_up_to()]).ok()?
            }
            Err(_) => return None,
        };
        (!text.contains('\0')).then(|| text.to_owned())
    }

    fn bounded_file(&self, input: &Path, limit: u64) -> Option<(PathBuf, Vec<u8>)> {
        use std::io::Read;
        let path = self.resolve_read(input.to_str()?).ok()?;
        let file = edit::edit_transaction::open_read(self, &path).ok()?;
        let metadata = file.metadata().ok()?;
        if !metadata.is_file() || metadata.len() > limit {
            return None;
        }
        let mut data = Vec::new();
        file.take(limit + 1).read_to_end(&mut data).ok()?;
        (data.len() as u64 <= limit).then_some((path, data))
    }

    pub fn rel(&self, path: &Path) -> String {
        match path.strip_prefix(&self.root) {
            Ok(rest) if rest.as_os_str().is_empty() => ".".to_string(),
            Ok(rest) => rest.to_string_lossy().into_owned(),
            Err(_) => path.to_string_lossy().into_owned(),
        }
    }

    /// The workspace root that contains `path` (already resolved by [`Self::resolve`]), preferring
    /// the deepest one when an added root sits inside another. `None` when no root contains it.
    pub(crate) fn root_containing(&self, path: &Path) -> Option<&Path> {
        self.read_roots()
            .filter(|root| path.starts_with(root))
            .max_by_key(|root| root.components().count())
    }
}

const READ_DESC: &str = "Read files or directories. Put all known targets in one call: `path`, or up to 16 `paths`. For a large file, use `:outline`, `:sym=NAME` or `search` first, then read only the ranges you need. Handles text, docs, data, read-only DBs, archives, media and binaries (else hex). 48 KiB cap; page with `offset`/`limit`. Suffixes: `:50-100`, `:50+20`, `:-30`, `:80~10`, `:outline=NAME`, `:bytes=O+N`, `:raw`, `:member`, `:table`, `:profile` (CSV/TSV/JSONL types and anomalies), `:rows=O+N`, `:sheet=N`, `?q=<jq>`, `:img`/`:page=N:img`. URIs: `ssh://`, `http(s)://`, `pr://N`, `issue://N`, `conflict://`, `artifact://H`, `sys://procs|ports|host`.";

const HASHLINE_WRITE_DESC: &str = "Create files or replace nearly all content; use edit for local changes. Read existing files in full first. Pass path and content or source (artifact://SHA256 plus matching sha256); batch with files. Creates parents. Max 1 MiB/file, 8 MiB/batch. Use literal JSON for notebooks. Strips inline read prefixes, rejects partial projections and preserves artifact bytes. Optional: acceptance/verify. Returns [PATH#TAG] and receipts. SSH: path/content only.";

const HASHLINE_EDIT_DESC: &str = r#"Change existing files via `input`; use write for whole files. Send all decided changes, across files, in one call. Start each file with `[PATH#TAG]` from read/search/edit/write. Use complete numbered rows, not outlines or clips. Lines are 1-based in that snapshot.
PUT N.=M: replace lines N through M (N.=N for one); CUT N.=M deletes
PUT <N: insert before N; PUT >N: after N (PUT <1: top, PUT >$: end)
PUT N*: replace block at N (function/class, braces/brackets, indent, Markdown section); PUT >N*: append after; CUT N* deletes
REM deletes file; MV new/path renames after edits
After `PUT ...:`, prefix each line with `+` before indentation (blank `+`, signs `++x`/`+-x`). No `-` rows or empty PUT.
Move within or across files: `CUT 3.=5 @tmp` then `PUT >9 @tmp` or `PUT N.=M @tmp`; omit @tmp for unnamed register.
Example:
[src/main.rs#3FA9]
PUT 4.=4:
+    let total = a + b;
Returns fresh header and changes. Unchanged rows stay usable, so don't reread them. On conflict, reuse the complete rows in the error, read only what is missing and retry with the current header.
Also accepts {path,old_string,new_string,replace_all?} (expected_sha256 only with replace_all=true) or *** Begin Patch."#;

fn schema(name: &str, mode: EditMode) -> Option<Value> {
    let hashline = mode == EditMode::Hashline;
    Some(match name {
        "read" => {
            let rows = if hashline {
                "Returns `[PATH#TAG]` and `LINE:TEXT` for edits. Rereads show diffs."
            } else {
                "Returns numbered lines and the next range."
            };
            let mut schema = tool_schema(
                "read",
                &format!("{READ_DESC} {rows}"),
                json!({
                    "path": {"type": "string", "description": "Workspace path with an optional selector. Also: `ssh://host/path` and `http(s)://` URLs (approval required; archives take `:member`), `pr://N[/diff]` and `issue://N` (GitHub via gh), `conflict://` (unmerged paths) or `conflict://PATH` (merge hunks with edit anchors), `artifact://H` retained output (line ranges, `:info` retention, `:annotations` human feedback, `:bytes=O+N` exact base64 bytes), `sys://` live host state."},
                    "offset": {"type": "integer", "minimum": 1, "description": "1-based line to start at (default 1); not together with a path selector."},
                    "limit": {"type": "integer", "minimum": 1, "description": "Maximum number of lines (default 2000); not with :outline, :bytes or artifact selectors."},
                    "paths": {"type": "array", "items": {"type": "string"}, "maxItems": 16, "description": "Several targets, each with its own selector, read in one call; use instead of path."},
                    "format": {"type":"string","enum":["text","base64"],"description":"Lossless local data, at most 1 MiB, in data.content; no selectors or paths. Text output is a receipt."},
                    "retain": {"type":"boolean","description":"With format: preserve exact source bytes as an artifact before recovery operations."},
                    "fetch": {"type":"boolean","description":"Single HTTP(S): discovery (default); false for direct like paths. Page with offset/limit; fresh refetches."},
                    "raw": {"type":"boolean","description":"Unconverted web body or unnumbered local text."},
                    "max_chars": {"type":"integer","minimum":1,"maximum":100000,"description":"With fetch: character cap (default 20000)."},
                    "budget": {"type":"integer","minimum":1024,"maximum":49152,"description":"Smaller output byte cap."},
                    "fresh": {"type":"boolean","description":"Resend rows already visible."},
                    "structural_context": {"type":"boolean","description":"After anchored source rows, add bounded syntax context for enclosing declarations. Context is not editable evidence."},
                    "widen": {"type":"boolean","description":"Line ranges that cut a small declaration are widened to it by default; false keeps the exact range."},
                }),
                &[],
            );
            schema["function"]["parameters"]["minProperties"] = json!(1);
            schema["function"]["parameters"]["properties"]["paths"]["minItems"] = json!(1);
            schema
        }
        "write" => fs::write::schema(if hashline {
            HASHLINE_WRITE_DESC
        } else {
            "Create files or replace nearly all content. For local changes use edit. Read existing files first. Pass full content or an immutable artifact source. Max 1 MiB/file, 8 MiB/batch."
        }),
        "edit" => edit::editing::schema(mode),
        "glob" => tool_schema(
            "glob",
            "Find files by name or path pattern. Set preview=true to get editable excerpts in the same call. Bare patterns match names at any depth. Skips .git, scratch and symlinks. Returns sorted paths, up to 500 per page; resume with next_cursor.",
            json!({
                "pattern": {"type": "string", "description": "Glob such as `src/**/*.rs` or `*.py` (supports `;!exclude` negation)."},
                "ignore_case": {"type": "boolean", "description": "Case-insensitive (default false)."},
                "path": {"type": "string", "description": "Scope: file, directory or semicolon-separated scopes (default workspace root)."},
                "type": {"type": "string", "enum": ["file", "dir", "all"], "description": "Entry type to match (default file)."},
                "sort": {"type": "string", "enum": ["name", "mtime"], "description": "Sort order: name (default) or mtime (newest first)."},
                "hidden": {"type": "boolean", "description": "Include hidden entries (default true)."},
                "gitignore": {"type": "boolean", "description": "Honor ignore rules and skip dependency/build directories (default true)."},
                "limit": {"type": "integer", "minimum": 1, "maximum": 500, "description": "Paths per page (default 500)."},
                "preview": {"type": "boolean", "description": "Excerpts of up to 3 code files among the first 16 paths (default false)."},
                "cursor": {"type": "string", "description": "next_cursor from the previous page, unchanged; or \"N\" to skip N paths."},
            }),
            &["pattern"],
        ),
        "grep" => tool_schema(
            "grep",
            "grep: search file contents with a Rust regex (no lookaround or backreferences). Use it first for known names or text. Combine alternatives in one pattern (`a|b`) and narrow with path or glob. Set literal=true for exact text. Returns path:line:text, skipped or capped scopes and next_cursor.",
            json!({
                "pattern": {"type": "string", "description": "Non-empty Rust regex such as `fn \\w+\\(` or `TODO|FIXME`; set literal for literal text."},
                "ast": {"type":"boolean","description":"Structural ast-grep search: pattern is code; $VAR matches a node and $$$ARGS a node sequence (e.g. foo($A, $$$REST)). Only pattern/lang/path/limit apply. Preserves captures and source observations."},
                "lang": {"type":"string","description":"With ast: language name; omit to infer from extensions."},
                "literal": {"type": "boolean", "description": "Treat pattern as literal text (default false)."},
                "word": {"type": "boolean", "description": "Match whole words only (`\\b`)."},
                "invert": {"type": "boolean", "description": "Match lines NOT matching pattern (`-v`; incompatible with multiline)."},
                "path": {"oneOf": [{"type": "string"}, {"type": "array", "items": {"type": "string"}}], "description": "File, directory, array of scopes, `;`-separated scopes, `artifact://<hash>`, or `ssh://host/path`."},
                "glob": {"type": "string", "description": "Filter by glob; supports `;`-separated patterns and `!pattern` exclusions (e.g. `*.rs;!**/tests/**`)."},
                "ignore_case": {"type": "boolean", "description": "Case-insensitive (default false)."},
                "context": {"type": "integer", "minimum": 0, "description": "Lines before and after each match (default: 2 when at most 8 lines match, otherwise 0; max 10)."},
                "preview": {"type": "boolean", "description": "Bounded enclosing-source previews for first matching code files (default false)."},
                "focus_line": {"type": "integer", "minimum": 1, "description": "Editable excerpt for this matching line; needs one local code file, lines output, no preview/invert/multiline."},
                "limit": {"type": "integer", "minimum": 1, "maximum": 1000, "description": "Most matching lines (default 400; otherwise at most 20 per file)."},
                "output": {"type": "string", "enum": ["lines", "files", "count"], "description": "lines (default); files lists matching files with counts; count gives totals."},
                "multiline": {"type": "boolean", "description": "Match across lines (automatic when pattern has \\n); use (?s) for dotall."},
                "hidden": {"type": "boolean", "description": "Include hidden entries (default true)."},
                "gitignore": {"type": "boolean", "description": "Honor ignore rules and skip dependency/build directories (default true)."},
                "cursor": {"type": "string", "description": "next_cursor from previous page, unchanged; or \"N\" to skip N results."},
            }),
            &["pattern"],
        ),
        "bash" => tool_schema(
            "bash",
            if cfg!(windows) {
                "Run commands and tests (default embedded Bash; bundled utilities first). Settle doubts with one small reversible test. Make failed checks exit nonzero. Returns merged output and raw exit status. Use `cwd` for directory, `background` for jobs, `pty` for input. Windows dev sandbox uses Low integrity; strict or no network uses an AppContainer. Off uses your privileges."
            } else {
                "Run commands and tests (default embedded Bash; bundled utilities first). Settle doubts with one small reversible test. Make failed checks exit nonzero. Returns merged output and raw exit status. Use `cwd` for directory, `background` for jobs, `pty` for input. Sandbox may restrict writes and network; use $TMPDIR for temporary files."
            },
            json!({
                "command": {"type": "string", "maxLength": 65536, "description": "Shell command to execute. For downloads, use a transfer deadline (curl --max-time) and check file growth before waiting again."},
                "check": {"type":"boolean", "description":"Record foreground acceptance; preserve failures and assert expected results."},
                "check_paths": {"type":"array","items":{"type":"string"},"maxItems":32,"description":"Limit passing check credit to these files."},
                "expected_exit_codes": {"type":"array", "items":{"type":"integer", "minimum":0, "maximum":255}, "minItems":1, "maxItems":8, "description":"Accept these foreground raw exits (default [0]; not with check/background/pty/trace)."},
                "output": {"type":"object", "description":"Select exactly one of head, tail or pattern from retained log (foreground only; ignored for background=true; not with pty/trace).", "additionalProperties":false, "properties":{
                    "head":{"type":"integer","minimum":1,"description":"First N lines (clamped to 200)."},
                    "tail":{"type":"integer","minimum":1,"description":"Last N lines (clamped to 200)."},
                    "pattern":{"type":"string","minLength":1,"maxLength":512,"description":"Rust regex matched against individual lines."},
                    "context":{"type":"integer","minimum":0,"description":"Lines on either side of a pattern match (default 0, clamped to 10)."},
                    "limit":{"type":"integer","minimum":1,"description":"Maximum pattern matches (default 40, clamped to 100)."}
                }},
                "cwd": {"type": "string", "description": "Directory relative to workspace root or absolute in an added root; defaults to root."},
                "session": {"type":"string", "description":"Embedded only: share cwd and exports by session name."},
                "pty": {"type": "boolean", "description": "Start a terminal job; not with session, timeout, idle_timeout, check, check_paths, expected_exit_codes, output or trace."},
                "timeout": {"type": "integer", "minimum": 1, "description": "Seconds before kill (default 300). A command still running at the automatic handoff (60s in interactive sessions) moves to `jobs` and is not killed."},
                "idle_timeout": {"type": "integer", "minimum": 1, "description": "Kill after N quiet seconds (must be <= timeout); not with background, pty or session."},
                "background": {"type": "boolean", "description": "Start a managed job immediately."},
                "trace": {"type": "boolean", "description": "Linux foreground strace (requires shell.backend = \"system\"; not with background/pty/session/expected_exit_codes/output)."},
            }),
            &["command"],
        ),
        _ => return None,
    })
}

/// Argument names a built-in tool accepts beyond what its offered schema declares. The per-call
/// trace allowlists these with the schema's own properties; unknown names never qualify.
pub fn accepted_argument_names(tool: &str) -> Vec<&'static str> {
    match tool {
        "edit" => edit::editing::accepted_argument_names(),
        _ => Vec::new(),
    }
}

pub fn schemas(names: &[&str], mode: EditMode) -> Result<Vec<Value>> {
    names
        .iter()
        .map(|name| match schema(name, mode) {
            Some(value) => Ok(value),
            None => bail!("unknown tool {name:?}; built-in tools are {BUILTIN:?}"),
        })
        .collect()
}

/// Run one tool call. Never panics: failures become `is_error` output.
pub fn execute(ws: &Workspace, name: &str, args: &Value, timeout_secs: u64) -> ToolOutput {
    exec::execution::run(&std::sync::atomic::AtomicBool::new(false), || {
        dispatch(ws, name, args, timeout_secs).unwrap_or_else(ToolOutput::err)
    })
}

/// Read through the same confined parser pipeline while allowing managed
/// converter/cache misses to observe the execution owner's cancellation. `budget` is the
/// model-facing byte budget of this result (see [`model_output_limit`]): pages stop there and
/// only the rows they show are witnessed for editing.
pub fn read_tool_streaming(
    ws: &Workspace,
    args: &Value,
    cancel: &std::sync::atomic::AtomicBool,
    budget: usize,
) -> ToolOutput {
    read_streaming(ws, args, cancel, budget, None)
}

/// Preserve bounded, authorized task inputs without declaring workspace edits.
pub fn preserve_task_inputs(
    ws: &Workspace,
    checkpoints: &crate::storage::checkpoint::Checkpoints,
    turn: u64,
) -> Value {
    fs::data_io::preserve_inputs(ws, checkpoints, turn)
}

/// Whether a legacy media target requires explicit external-process approval.
pub fn media_read_needs_approval(path: &str) -> bool {
    fs::media::needs_approval(path)
}

/// Controller-owned read entry point; external media processes require explicit authorization.
pub fn read_with_context(
    context: &integrations::ext::ToolContext<'_>,
    args: &Value,
    cancel: &std::sync::atomic::AtomicBool,
    budget: usize,
) -> ToolOutput {
    // Direct and mixed `paths` reads only see the workspace. A tighter live policy must
    // still apply to each URL (including cache hits) without suppressing local results.
    if context.workspace.web_network_block().is_none()
        && let Some(reason) = net::web::network_disabled(&context.config.sandbox)
    {
        let blocked = context
            .workspace
            .clone()
            .with_web_network_block(Some(reason));
        return read_streaming(&blocked, args, cancel, budget, Some(context));
    }
    read_streaming(context.workspace, args, cancel, budget, Some(context))
}

fn read_streaming(
    ws: &Workspace,
    args: &Value,
    cancel: &std::sync::atomic::AtomicBool,
    budget: usize,
    context: Option<&integrations::ext::ToolContext<'_>>,
) -> ToolOutput {
    if !args.is_object() {
        return ToolOutput::err("tool arguments must be a JSON object");
    }
    exec::execution::run(cancel, || {
        let is_http_path = args
            .get("path")
            .and_then(Value::as_str)
            .is_some_and(net::web::is_url);
        if args.get("fetch").and_then(Value::as_bool) == Some(true)
            || (is_http_path && args.get("fetch").and_then(Value::as_bool) != Some(false))
        {
            return match context {
                Some(context) => net::web::fetch_read(context, args, cancel, budget),
                None => ToolOutput::err(
                    "page discovery fetch requires the controller's configured read context",
                ),
            };
        }
        if present(args, "max_chars")
            || (present(args, "raw") && !fs::files::local_raw_compatible(ws, args))
        {
            let mut output = ToolOutput::err(
                "max_chars requires web fetch. Outside web fetch, raw is only for local \
                 text files. Omit both for ordinary reads; use `path:bytes=0+512` for hex or \
                 format=base64 with a literal path for exact bytes in data.content (1 MiB max).",
            );
            output.data = Some(json!({"error_kind":"read_fetch_required"}));
            return output;
        }
        if args.get("format").is_some_and(|v| !v.is_null()) {
            return fs::data_io::read(ws, args).unwrap_or_else(ToolOutput::err);
        }
        if args.get("retain").is_some_and(|v| !v.is_null()) {
            return ToolOutput::err("retain requires a data read format");
        }
        if let Some(result) = fs::media::read(ws, args, cancel, context) {
            return result.unwrap_or_else(ToolOutput::err);
        }
        let budget = match fs::files::read_budget(args, budget) {
            Ok(budget) => budget,
            Err(error) => return ToolOutput::err(error),
        };
        let compact = context.is_some_and(|ctx| {
            let efficiency = &ctx.config.efficiency;
            efficiency.enabled && efficiency.compact_requests
        });
        let page = compact.then_some(fs::files::COMPACT_TEXT_PAGE);
        fs::files::read_output(ws, args, cancel, budget, page).unwrap_or_else(ToolOutput::err)
    })
}

/// Preview uses the same complete payload preparation but never repairs or writes.
pub fn preview_edit(ws: &Workspace, args: &Value) -> ToolOutput {
    preview_edit_inner(ws, args, false)
}

/// Streaming preview accepts an incomplete apply_patch envelope.
pub fn preview_edit_streaming(ws: &Workspace, args: &Value) -> ToolOutput {
    preview_edit_inner(ws, args, true)
}

fn preview_edit_inner(ws: &Workspace, args: &Value, streaming: bool) -> ToolOutput {
    let effective = match edit::editing::validate_effective_shape(ws.edit_mode, args) {
        Ok(mode) => mode,
        Err(error) => return ToolOutput::err(error),
    };
    let mut preview = ws.clone();
    preview.edits = Arc::new(Mutex::new(ws.store().clone()));
    let no_change = std::cell::Cell::new(false);
    let execution = edit::editing::Execution {
        preview_no_change: Some(&no_change),
        ..Default::default()
    };
    let result = if effective == EditMode::Hashline {
        edit::hashline::input_arg(args)
            .and_then(|input| edit::hashline::edit_with(&preview, input, false, &execution))
    } else {
        edit::editing::prepare_with_preview(&preview, args, Some(&no_change), streaming)
            .and_then(|prepared| {
                edit::editing::finish_prepared(&preview, prepared, false, &execution)
            })
            .map(|output| output.text)
            .map_err(|error| error.to_string())
    };
    let mut output = match result {
        Ok(text) => ToolOutput::ok(text),
        Err(error) => ToolOutput::err(error),
    };
    output.data = Some(json!({"edit_preview":{"no_change":no_change.get()}}));
    output
}
/// Only complete native/planner failures abort generation; already-satisfied edits do not.
pub fn preview_edit_should_abort(output: &ToolOutput) -> bool {
    output.is_error
        && !output
            .data
            .as_ref()
            .and_then(|data| data["edit_preview"]["no_change"].as_bool())
            .unwrap_or(false)
}
/// Validated literal destinations of a single-file or batched whole-file write.
pub fn declared_write_targets(args: &Value) -> Result<Vec<String>, String> {
    fs::write::targets(args)
}

/// Preserve the resolver's permission classification before any mutation is attempted. Other
/// binding errors remain ordinary call errors, never guessed from diagnostic text or path shape.
fn path_refusal(error: io::Error) -> ToolOutput {
    let blocked = error.kind() == io::ErrorKind::PermissionDenied;
    let output = ToolOutput::err(error.to_string());
    if blocked {
        output
            .with_status(ToolStatus::Blocked)
            .with_effects(surface::outcome::Effects::None)
    } else {
        output
    }
}
fn bind_edit_targets(
    ws: &Workspace,
    paths: Vec<String>,
) -> io::Result<Vec<(String, PathBuf, PathBuf)>> {
    paths
        .into_iter()
        .map(|literal| {
            let canonical = ws.resolve_checked(&literal)?;
            let path = Path::new(&literal);
            // The lexical spelling is authorized alongside the canonical target, so it must name a
            // workspace root as spelled. A path that reached a root only through another spelling
            // (a symlinked parent, or `C:\` against a verbatim `\\?\C:\` root on Windows) has no such
            // form; its canonical-prefixed path is the one resolution accepted.
            let lexical = if !path.is_absolute() {
                ws.root().join(path)
            } else if ws.roots().any(|root| path.starts_with(root)) {
                path.to_path_buf()
            } else {
                Workspace::canonical_prefix(path)
            };
            Ok((literal, canonical, lexical))
        })
        .collect()
}
fn authorize_edit_targets(
    ctx: &integrations::ext::ToolContext<'_>,
    name: &str,
    bound: &[(String, PathBuf, PathBuf)],
    paths: &[PathBuf],
) -> Result<(), String> {
    let mut all = paths.to_vec();
    for (literal, expected, lexical) in bound {
        if ctx.workspace.resolve(literal)? != *expected || !paths.contains(expected) {
            return Err(format!(
                "mutation target {literal:?} changed resolution while preparing the edit; read and retry"
            ));
        }
        all.push(lexical.clone());
        all.push(expected.clone());
    }
    all.sort();
    all.dedup();
    ctx.authorize_mutation(name, &all, false)
}
/// Controller entry point: real owner permission/cancellation is checked again after model repair.
/// The owner retains the workspace serial barrier; this function does not acquire it recursively.
pub fn edit_with_context(
    ctx: &integrations::ext::ToolContext<'_>,
    args: &Value,
    repair: Option<edit::syntax::RepairCallback<'_>>,
    cancel: &std::sync::atomic::AtomicBool,
) -> ToolOutput {
    edit_for_workspace(ctx, ctx.workspace, args, repair, cancel)
}
fn repair_source_authority(
    ctx: &integrations::ext::ToolContext<'_>,
    bound: &[(String, PathBuf, PathBuf)],
    request: &EditRepairRequest,
) -> Result<(), String> {
    if request.before.is_empty() {
        return Ok(());
    }
    authorize_source_targets(ctx, bound)
}
fn authorize_source_targets(
    ctx: &integrations::ext::ToolContext<'_>,
    bound: &[(String, PathBuf, PathBuf)],
) -> Result<(), String> {
    let mut paths = Vec::new();
    for (literal, expected, lexical) in bound {
        if ctx.workspace.resolve(literal)? != *expected {
            return Err("source target changed while preparing edit".into());
        }
        if expected.is_file() {
            paths.push(expected.clone());
            paths.push(lexical.clone());
        }
    }
    paths.sort();
    paths.dedup();
    if paths.is_empty() {
        Ok(())
    } else {
        ctx.authorize_mutation("read", &paths, false)
    }
}
fn edit_for_workspace(
    ctx: &integrations::ext::ToolContext<'_>,
    workspace: &Workspace,
    args: &Value,
    repair: Option<edit::syntax::RepairCallback<'_>>,
    cancel: &std::sync::atomic::AtomicBool,
) -> ToolOutput {
    let bound = match edit::editing::targets(workspace.edit_mode, args)
        .map_err(io::Error::other)
        .and_then(|paths| bind_edit_targets(workspace, paths))
    {
        Ok(bound) => bound,
        Err(error) => return path_refusal(error),
    };
    if let Err(error) = authorize_source_targets(ctx, &bound) {
        return ToolOutput::err(error);
    }
    let authorize = |paths: &[PathBuf]| authorize_edit_targets(ctx, "edit", &bound, paths);
    let guarded_repair = |request: &EditRepairRequest| {
        repair_source_authority(ctx, &bound, request)?;
        if let Some(callback) = repair {
            callback(request)
        } else {
            workspace
                .edit_repair
                .0
                .as_ref()
                .ok_or_else(|| "no repair callback".to_owned())?
                .repair(request)
        }
    };
    let effective_repair = (repair.is_some() || workspace.edit_repair.0.is_some())
        .then_some(&guarded_repair as &dyn Fn(&EditRepairRequest) -> Result<String, String>);
    let syntax = match edit::editing::syntax_gate(workspace, args) {
        Ok(gate) => gate,
        Err(error) => return ToolOutput::err(error),
    };
    let execution = edit::editing::Execution {
        repair: effective_repair,
        authorize: Some(&authorize),
        cancel: Some(cancel),
        preview_no_change: None,
        syntax,
    };
    let effective = edit::editing::effective_mode(workspace.edit_mode, args);
    if effective == EditMode::Hashline {
        return edit::hashline::input_arg(args)
            .and_then(|input| edit::hashline::edit_output_with(workspace, input, true, &execution))
            .unwrap_or_else(|error| {
                ToolOutput::err(fs::suggest::annotate_edit(workspace, args, error))
            });
    }
    let result = edit::editing::execute_prepared(workspace, args, &execution);
    match result {
        Ok(output) => output,
        Err(error) => ToolOutput::err(fs::suggest::annotate_edit(workspace, args, error)),
    }
}
pub fn write_with_context(
    ctx: &integrations::ext::ToolContext<'_>,
    args: &Value,
    repair: Option<edit::syntax::RepairCallback<'_>>,
    cancel: &std::sync::atomic::AtomicBool,
) -> ToolOutput {
    if let Err(error) = fs::write::entries(args) {
        return ToolOutput::err(error);
    }
    if let Some(encoding) = args.get("encoding").filter(|value| !value.is_null()) {
        if encoding != "base64" {
            return ToolOutput::err("write encoding must be base64 when supplied");
        }
        return exec::execution::run(cancel, || {
            fs::data_io::write(ctx, args, cancel).unwrap_or_else(ToolOutput::err)
        });
    }
    if let Some(path) = args
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| integrations::ssh::url::is_ssh_url(path))
    {
        if [
            "source",
            "files",
            "if_absent",
            "expected_sha256",
            "idempotent",
            "executable",
            "receipt",
            "verify",
            "acceptance",
            "allow_syntax_errors",
        ]
        .iter()
        .any(|key| present(args, key))
        {
            return ToolOutput::err(
                "remote writes accept only path and content; local write options are unsupported",
            );
        }
        let content = match args.get("content").and_then(Value::as_str) {
            Some(content) => content,
            None => return ToolOutput::err("missing string argument \"content\""),
        };
        if let Err(error) = ctx.authorize_mutation("write", &[], true) {
            return ToolOutput::err(error);
        }
        let user_dir = match integrations::ssh::user_dir() {
            Ok(path) => path,
            Err(error) => return ToolOutput::err(error),
        };
        return match integrations::ssh::write_url(
            path,
            &user_dir,
            ctx.workspace.ssh_config(),
            ctx.workspace.ssh_hosts(),
            content.as_bytes(),
            cancel,
        ) {
            Ok(()) => ToolOutput::ok(format!("wrote {} bytes to {path}", content.len())),
            Err(error) => ToolOutput::err(error),
        };
    }
    let bound = match fs::write::targets(args)
        .map_err(io::Error::other)
        .and_then(|paths| bind_edit_targets(ctx.workspace, paths))
    {
        Ok(bound) => bound,
        Err(error) => return path_refusal(error),
    };
    let authorize = |paths: &[PathBuf]| authorize_edit_targets(ctx, "write", &bound, paths);
    let guarded_repair = |request: &EditRepairRequest| {
        repair_source_authority(ctx, &bound, request)?;
        if let Some(callback) = repair {
            callback(request)
        } else {
            ctx.workspace
                .edit_repair
                .0
                .as_ref()
                .ok_or_else(|| "no repair callback".to_owned())?
                .repair(request)
        }
    };
    let effective_repair = (repair.is_some() || ctx.workspace.edit_repair.0.is_some())
        .then_some(&guarded_repair as &dyn Fn(&EditRepairRequest) -> Result<String, String>);
    let execution = edit::editing::Execution {
        repair: effective_repair,
        authorize: Some(&authorize),
        cancel: Some(cancel),
        preview_no_change: None,
        syntax: Default::default(),
    };
    match fs::files::write_with(ctx.workspace, args, &execution) {
        Ok(output) => output,
        Err(error) => ToolOutput::err(error),
    }
}

fn dispatch(
    ws: &Workspace,
    name: &str,
    args: &Value,
    timeout_secs: u64,
) -> Result<ToolOutput, String> {
    if !args.is_object() {
        return Err("tool arguments must be a JSON object".to_string());
    }
    match name {
        // Direct HTTP reads use the workspace network path without discovery context.
        "read"
            if (present(args, "raw") || present(args, "max_chars"))
                && !args["path"].as_str().is_some_and(net::web::is_url) =>
        {
            Ok(read_tool_streaming(
                ws,
                args,
                &std::sync::atomic::AtomicBool::new(false),
                fs::select::MAX_READ_OUTPUT,
            ))
        }
        "read" if args.get("format").is_some_and(|v| !v.is_null()) => fs::data_io::read(ws, args),
        "read" => match fs::media::read(ws, args, &std::sync::atomic::AtomicBool::new(false), None)
        {
            Some(result) => result,
            None => fs::files::read_output(
                ws,
                args,
                &std::sync::atomic::AtomicBool::new(false),
                fs::files::read_budget(args, fs::select::MAX_READ_OUTPUT)?,
                None,
            ),
        },
        "write" => {
            if present(args, "encoding") {
                return Err("binary writes require controller mutation admission".into());
            }
            if let Err(error) =
                fs::write::targets(args)
                    .map_err(io::Error::other)
                    .and_then(|paths| {
                        paths
                            .iter()
                            .try_for_each(|path| ws.resolve_checked(path).map(|_| ()))
                    })
            {
                return Ok(path_refusal(error));
            }
            fs::files::write_tool(ws, args)
        }
        "edit" => edit::editing::edit_output(ws, args)
            .map_err(|error| fs::suggest::annotate_edit(ws, args, error)),
        "glob" => fs::search::glob_tool(ws, args).map(ToolOutput::ok),
        "grep" if args.get("ast").and_then(Value::as_bool) == Some(true) => {
            match surface::facade::member_call("grep", args) {
                Some((_, own)) => Ok(edit::ast::search_output(ws, &own)),
                None => Err("ast search accepts only pattern, lang, path and limit".into()),
            }
        }
        "grep" => fs::search::grep_tool(ws, args).map(ToolOutput::ok),
        "bash" => exec::shell::bash_tool(ws, args, timeout_secs),
        _ => Err(format!(
            "unknown tool {name:?}; available tools: {}",
            BUILTIN.join(", ")
        )),
    }
}

/// A model-callable argument is present only when set to a non-null value. Strict-tools schemas make
/// every optional property nullable, so `null` means omitted, never a value.
pub fn present(args: &Value, key: &str) -> bool {
    args.get(key).is_some_and(|value| !value.is_null())
}

pub fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    match args.get(key) {
        None | Some(Value::Null) => Err(format!("missing required argument {key:?}")),
        Some(Value::String(text)) => Ok(text),
        Some(_) => Err(format!("argument {key:?} must be a string")),
    }
}

pub(crate) fn opt_str<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(format!("argument {key:?} must be a string")),
    }
}

pub(crate) fn opt_u64(args: &Value, key: &str) -> Result<Option<u64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("argument {key:?} must be a non-negative integer")),
    }
}

pub(crate) fn opt_bool(args: &Value, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(format!("argument {key:?} must be a boolean")),
    }
}

fn io_message(action: &str, path: &str, error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => format!("{action} {path:?}: no such file or directory"),
        io::ErrorKind::PermissionDenied => format!("{action} {path:?}: permission denied"),
        _ => format!("{action} {path:?}: {error}"),
    }
}

/// Unified OS sandbox policy and process resource limits shared across shell commands,
/// background PTY jobs, and opt-in sandboxed stdio MCP servers.
#[derive(Clone, Debug)]
pub struct SandboxSpec {
    pub policy: exec::sandbox::Policy,
    pub limits: crate::platform::process::ResourceLimits,
}

/// Convert `[sandbox]` config fields (`0 = inherit`) into OS process resource limits.
pub fn sandbox_resource_limits(config: &SandboxConfig) -> crate::platform::process::ResourceLimits {
    crate::platform::process::ResourceLimits {
        max_cpu_secs: (config.max_cpu_secs > 0).then_some(config.max_cpu_secs),
        max_memory_bytes: (config.max_memory_mb > 0)
            .then(|| config.max_memory_mb.saturating_mul(1024 * 1024)),
        max_file_size_bytes: (config.max_file_size_mb > 0)
            .then(|| config.max_file_size_mb.saturating_mul(1024 * 1024)),
        max_open_files: (config.max_open_files > 0).then_some(config.max_open_files),
        max_processes: (config.max_processes > 0).then_some(config.max_processes),
    }
}

/// Build the canonical Dev sandbox policy (project state, user dir, subscription auth, home
/// secrets denied; `extra_write` expanded from `~`).
pub fn sandbox_dev_policy(
    config: &SandboxConfig,
    protected: Option<(&Path, &Path)>,
) -> Result<exec::sandbox::Policy> {
    let home = crate::config::paths::home_dir();
    let mut deny_read: Vec<PathBuf> = Vec::new();
    if let Some((state, user)) = protected {
        deny_read.push(state.to_owned());
        deny_read.push(user.to_owned());
        deny_read.push(crate::config::paths::subscription_auth_dir(user)?);
    } else if let Ok(user) = crate::config::paths::user_dir() {
        if let Ok(auth) = crate::config::paths::subscription_auth_dir(&user) {
            deny_read.push(auth);
        }
        deny_read.push(user);
    }
    if let Some(home) = &home {
        deny_read.extend(dev_home_secrets(home));
    }
    let extra_write = config
        .extra_write
        .iter()
        .map(|p| match (p.strip_prefix("~"), &home) {
            (Ok(rest), Some(home)) => home.join(rest),
            _ => p.clone(),
        })
        .collect();
    Ok(exec::sandbox::Policy::Dev {
        deny_read,
        extra_write,
        allow_network: config.allow_network,
        serial_ports: config.serial_ports,
    })
}

/// Build the unified sandbox policy + resource limits for opt-in sandboxed stdio MCP servers.
pub fn sandbox_spec_for_mcp(
    config: &SandboxConfig,
    protected: Option<(&Path, &Path)>,
) -> Result<SandboxSpec> {
    Ok(SandboxSpec {
        policy: sandbox_dev_policy(config, protected)?,
        limits: sandbox_resource_limits(config),
    })
}

/// Apply `[sandbox]` configuration to a workspace (shell, background jobs, and web guard).
/// In Dev mode bash may read most of the machine but never Dial state or common credential dirs.
pub fn apply_sandbox_config(
    ws: Workspace,
    config: &SandboxConfig,
    protected: Option<(&Path, &Path)>,
) -> Result<Workspace> {
    use crate::config::types::SandboxMode;
    use exec::sandbox::Policy;
    let ws = match protected {
        Some((state, user)) => ws.with_protected_paths(&[
            state.to_owned(),
            user.to_owned(),
            crate::config::paths::subscription_auth_dir(user)?,
        ]),
        None => ws,
    };
    let mut ws = ws
        .with_web_network_block(net::web::network_disabled(config))
        .with_network_rules(
            exec::sandbox::netproxy::NetworkRules::new(&config.network_allow, &config.network_deny)
                .map_err(anyhow::Error::msg)?,
        )
        .with_resource_limits(sandbox_resource_limits(config));
    if let Some((_, user)) = protected {
        let auth = crate::config::paths::subscription_auth_dir(user)?;
        ws.credential_paths = vec![
            Workspace::canonical_prefix(&user.join("credentials.json")),
            Workspace::canonical_prefix(&crate::llm::chatgpt::credential_path(&auth)),
            Workspace::canonical_prefix(&crate::llm::anthropic_oauth::credential_path(&auth)),
        ];
    }
    Ok(match config.mode {
        SandboxMode::Off => ws.without_sandbox(),
        SandboxMode::Strict => ws.with_policy(Policy::Strict {
            allow_network: false,
            deny_read: Vec::new(),
            extra_write: Vec::new(),
            serial_ports: config.serial_ports,
        }),
        SandboxMode::Dev => ws.with_policy(sandbox_dev_policy(config, protected)?),
    })
}

/// Home paths the Dev sandbox policy never lets a command read: credential directories, and the
/// credential files that exist.
pub(crate) fn dev_home_secrets(home: &Path) -> Vec<PathBuf> {
    let mut denied: Vec<PathBuf> = [
        ".ssh",
        ".aws",
        ".gnupg",
        ".config/gcloud",
        ".azure",
        ".kube",
        ".docker",
        "Library/Keychains",
    ]
    .iter()
    .map(|rel| home.join(rel))
    .collect();
    // Credential files and the GitHub CLI's token directory. Only present ones are listed: Linux
    // cannot mask an absent path inside a writable home, and it keeps the rest of the home
    // unreadable anyway.
    let mut credentials = vec![
        ".config/gh",
        ".git-credentials",
        ".config/git/credentials",
        ".netrc",
        ".npmrc",
        ".pypirc",
        ".gem/credentials",
    ];
    // Linux mounts `~/.cargo` read-only for toolchains and refuses a denied path inside a read
    // mount, so cargo's registry token stays readable there.
    if !cfg!(target_os = "linux") {
        credentials.extend([".cargo/credentials.toml", ".cargo/credentials"]);
    }
    if cfg!(windows) {
        credentials.extend([
            "AppData/Roaming/gcloud",
            "AppData/Roaming/GitHub CLI",
            "_netrc",
        ]);
    }
    denied.extend(
        credentials
            .into_iter()
            .map(|rel| home.join(rel))
            .filter(|path| path.symlink_metadata().is_ok()),
    );
    denied
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod directory_access_tests;
#[cfg(test)]
mod image_tests;
#[cfg(test)]
mod multi_root_tests;

impl crate::storage::experience::SourceRoot for Workspace {
    fn resolve(&self, input: &str) -> Result<PathBuf, String> {
        Workspace::resolve(self, input)
    }
}
