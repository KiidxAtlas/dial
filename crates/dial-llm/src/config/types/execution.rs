//! How tools and commands run: operator tools, the shell, SSH hosts, approval and the sandbox.
use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolConfig {
    pub program: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    /// Zero disables the execution deadline.
    #[serde(default)]
    pub timeout_secs: u64,
    /// What the tool does, shown to the model. Empty uses a generic description.
    #[serde(default)]
    pub description: String,
    /// JSON Schema (an object schema) for the arguments. When set, the model's arguments are
    /// validated against its required properties and passed to the program as one JSON object on
    /// stdin; when omitted the tool takes a single string `input`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<serde_json::Value>,
}

/// Which shell runs `bash` commands. `auto` uses Dial's built-in Bash-compatible shell on every OS.
/// Builds without `embedded-shell` fall back to system bash (Git for Windows, never WSL's launcher),
/// then PowerShell on Windows. `system` explicitly requires bash. `inprocess` runs the built-in
/// shell inside Dial itself and is refused unless `sandbox.mode` is `off`.
/// `powershell` runs PowerShell on Windows only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShellBackend {
    #[default]
    Auto,
    System,
    Embedded,
    /// The built-in shell run inside the Dial process. Allowed only with `sandbox.mode = "off"`.
    #[serde(rename = "inprocess")]
    InProcess,
    PowerShell,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShellConfig {
    /// Maximum bash timeout in seconds; zero disables the deadline.
    pub bash_timeout_secs: u64,
    /// Opt-in: transfer a still-running foreground command to `bg` after this duration. Zero (the
    /// default) keeps foreground commands in the call until they finish or reach their timeout,
    /// so a long command costs no extra `tool_load`/`bg wait` model rounds.
    pub auto_background_secs: u64,
    /// `--no-pty`: background commands run without a pseudo-terminal.
    pub no_pty: bool,
    /// Shell that runs `bash` commands: `auto`, `system`, `embedded` (built-in POSIX shell), or `inprocess` (built-in shell inside Dial; sandbox off only).
    pub backend: ShellBackend,
    /// Shrink the output of recognised noisy commands (cargo, git, npm, pytest, go test) before the model sees it.
    /// The complete raw output stays in the command's output artifact.
    pub minimize_output: bool,
    /// When `bash` and `bg` refuse git commands that discard uncommitted work: `workers`, `always` or `off`.
    pub git_guard: GitGuard,
    /// Opt-in: copy the project's source files before a turn's first shell command that may
    /// change files, so `/undo` also restores what `bash` changed, created or deleted.
    pub undo_snapshot: bool,
}
impl Default for ShellConfig {
    fn default() -> Self {
        Self {
            bash_timeout_secs: 300,
            auto_background_secs: 0,
            no_pty: false,
            backend: ShellBackend::Auto,
            minimize_output: true,
            git_guard: GitGuard::Workers,
            undo_snapshot: false,
        }
    }
}

/// Where `bash` and `bg` refuse git commands that discard uncommitted work (`git reset --hard`,
/// `git stash`, `git checkout -- <path>`, `git clean -f`, ...). `workers` guards delegated workers that
/// share the parent's checkout; `always` guards every command; `off` never refuses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GitGuard {
    #[default]
    Workers,
    Always,
    Off,
}

/// One host added with `/ssh add`. `~/.ssh/config` hosts are merged with these; an entry here wins on a name clash.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SshHostConfig {
    /// Hostname or address to connect to.
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Identity file path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Approval {
    /// Prompt before writes, edits and shell commands.
    Ask,
    /// Workspace edits, file writes and non-destructive shell commands run without a prompt;
    /// destructive commands (recursive deletes, history-rewriting git, privilege escalation,
    /// piping downloads into a shell) and tools that leave the workspace still ask.
    Write,
    /// Runs ordinary structured calls without prompting; explicit deny rules still apply.
    #[default]
    Auto,
    /// Read-only tools only.
    Readonly,
    /// Also accepts eligible calls recovered from model text. Does not expand the sandbox.
    Yolo,
}

impl Approval {
    /// Canonical policy names for command-line choices, completion and settings views.
    pub const NAMES: &'static [&'static str] = &["ask", "write", "auto", "readonly", "yolo"];

    /// Whether ordinary structured calls run without approval prompts.
    pub const fn is_automatic(self) -> bool {
        matches!(self, Self::Auto | Self::Yolo)
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Ask => "asks before every edit and command",
            Self::Write => {
                "edits and safe commands run; destructive or outside-the-project actions ask"
            }
            Self::Auto => "runs ordinary tools; calls recovered from text still ask",
            Self::Yolo => {
                "also runs tool calls recovered from text without asking; examples can become actions"
            }
            Self::Readonly => "read-only tools only",
        }
    }
}

/// Session-owned approval policy, also read by a provider while its prompt streams.
#[derive(Debug, Clone)]
pub struct LiveApproval(std::sync::Arc<parking_lot::RwLock<Approval>>);

impl LiveApproval {
    pub fn new(mode: Approval) -> Self {
        Self(std::sync::Arc::new(parking_lot::RwLock::new(mode)))
    }

    pub fn get(&self) -> Approval {
        *self.0.read()
    }

    /// Keep the current policy stable through a checked publication. The callback must not
    /// acquire the same approval lock again.
    pub fn with_current<T>(&self, check: impl FnOnce(Approval) -> T) -> T {
        let current = self.0.read();
        check(*current)
    }

    pub fn replace_if_current(&self, expected: Approval, next: Approval) -> bool {
        let mut current = self.0.write();
        if *current != expected {
            return false;
        }
        *current = next;
        true
    }

    pub fn set(&self, mode: Approval) {
        *self.0.write() = mode;
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SandboxMode {
    /// No confinement (the default).
    #[default]
    Off,
    /// Shell can read most of the system but not secrets or dial state, and write only the project.
    Dev,
    /// Workspace-only reads and writes, no network.
    Strict,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SandboxConfig {
    pub mode: SandboxMode,
    /// Dev mode only; strict mode never has network.
    pub allow_network: bool,
    /// Extra writable directories in dev mode (for example `~/.cargo`, `~/.npm`).
    pub extra_write: Vec<PathBuf>,
    /// Domains sandboxed commands may reach when network is allowed: `example.com` (exact) or
    /// `*.example.com` (subdomains), `*` for any. Non-empty (or a non-empty `network_deny`) routes
    /// command traffic through Dial's filtering proxy; empty with no denials leaves it unfiltered.
    pub network_allow: Vec<String>,
    /// Domains sandboxed commands may never reach; wins over `network_allow`.
    pub network_deny: Vec<String>,
    /// Let sandboxed commands open USB serial adapters (Arduino, ESP32 and similar boards) so
    /// build tools can flash them and read their serial output. Off by default.
    pub serial_ports: bool,
    /// Per-command CPU time limit in seconds (`RLIMIT_CPU` / Windows Job Object limit). Zero inherits the parent OS limit.
    #[serde(default)]
    pub max_cpu_secs: u64,
    /// Memory limit in MiB (`RLIMIT_AS` / Windows Job Object memory limit). Zero inherits the parent OS limit.
    #[serde(default)]
    pub max_memory_mb: u64,
    /// Maximum single file size in MiB (`RLIMIT_FSIZE` on Unix). Zero inherits the parent OS limit.
    #[serde(default)]
    pub max_file_size_mb: u64,
    /// Maximum open file descriptors (`RLIMIT_NOFILE` on Unix). Zero inherits the parent OS limit.
    #[serde(default)]
    pub max_open_files: u64,
    /// Maximum simultaneous processes (`RLIMIT_NPROC` / Windows Job Object limit). Zero inherits the parent OS limit.
    #[serde(default)]
    pub max_processes: u32,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            mode: SandboxMode::Off,
            allow_network: true,
            extra_write: vec![],
            network_allow: vec![],
            network_deny: vec![],
            serial_ports: false,
            max_cpu_secs: 0,
            max_memory_mb: 0,
            max_file_size_mb: 0,
            max_open_files: 0,
            max_processes: 0,
        }
    }
}
