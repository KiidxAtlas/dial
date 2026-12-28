//! Hardened `git` command builder shared across the workspace.
//!
//! Disables interactive prompts (`GIT_TERMINAL_PROMPT=0`), pagers, fsmonitor, and
//! external diff drivers by default so untrusted repository configuration cannot hang
//! or execute arbitrary programs during Dial's internal Git queries.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::{Command, ExitStatus, Output, Stdio};

/// `-c` overrides that point `core.hooksPath` at the null device, so repository hooks do not run.
/// Every commit and push that honours `git.bypass_hooks` uses these, in the engine and in Desktop.
pub fn hooks_off_args() -> [&'static str; 2] {
    #[cfg(windows)]
    return ["-c", "core.hooksPath=NUL"];
    #[cfg(not(windows))]
    return ["-c", "core.hooksPath=/dev/null"];
}

/// Builder for a hardened `git` subprocess.
#[derive(Debug)]
pub struct GitCommand {
    command: Command,
}

impl Default for GitCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl GitCommand {
    /// Create a non-interactive `git` command with untrusted repo hooks/drivers neutralized
    /// for inspection (`core.fsmonitor=false`, `core.pager=cat`, `diff.external=`).
    pub fn new() -> Self {
        let mut command = Command::new("git");
        command
            .args([
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.pager=cat",
                "-c",
                "diff.external=",
            ])
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "true")
            .env("GIT_EDITOR", "true")
            .env("LC_MESSAGES", "C");
        Self { command }
    }

    /// Create a hardened `git` command scoped to `dir`.
    pub fn in_dir(dir: impl AsRef<Path>) -> Self {
        let mut builder = Self::new();
        builder.command.current_dir(dir);
        builder
    }

    /// Create a hardened `git` command that also avoids taking optional index locks
    /// (`GIT_OPTIONAL_LOCKS=0`), suitable for read-only status/diff/rev-parse queries.
    pub fn read_only(dir: impl AsRef<Path>) -> Self {
        let mut builder = Self::in_dir(dir);
        builder.command.env("GIT_OPTIONAL_LOCKS", "0");
        builder
    }

    pub fn current_dir(&mut self, dir: impl AsRef<Path>) -> &mut Self {
        self.command.current_dir(dir);
        self
    }

    pub fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Self {
        self.command.arg(arg);
        self
    }

    pub fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.command.args(args);
        self
    }

    pub fn env(&mut self, key: impl AsRef<OsStr>, val: impl AsRef<OsStr>) -> &mut Self {
        self.command.env(key, val);
        self
    }

    pub fn stdin(&mut self, cfg: impl Into<Stdio>) -> &mut Self {
        self.command.stdin(cfg);
        self
    }

    pub fn stdout(&mut self, cfg: impl Into<Stdio>) -> &mut Self {
        self.command.stdout(cfg);
        self
    }

    pub fn stderr(&mut self, cfg: impl Into<Stdio>) -> &mut Self {
        self.command.stderr(cfg);
        self
    }

    /// Consume the builder and return the underlying [`Command`].
    pub fn into_command(self) -> Command {
        self.command
    }

    /// Mutable access to the underlying [`Command`] for platform-specific tweaks.
    pub fn command_mut(&mut self) -> &mut Command {
        &mut self.command
    }

    pub fn output(&mut self) -> io::Result<Output> {
        self.command.output()
    }

    pub fn status(&mut self) -> io::Result<ExitStatus> {
        self.command.status()
    }
}

#[cfg(test)]
mod tests;
