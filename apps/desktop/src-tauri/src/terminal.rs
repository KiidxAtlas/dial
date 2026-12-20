//! Interactive shells for the Terminal panel: one pseudo-terminal per shell, its output streamed
//! to a sink (the app forwards it as `terminal` events), keystrokes and resizes sent back in.

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::Serialize;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

#[cfg(unix)]
mod host;
#[cfg(unix)]
pub(crate) use host::connect;
#[cfg(unix)]
pub use host::{HOST_FLAG, run_host};

/// What a shell reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TerminalEvent {
    /// Output text; split multi-byte characters are held back until complete.
    Data { id: u32, data: String },
    /// The shell ended.
    Exit { id: u32 },
}

struct Shell {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
}

/// The open shells, by id. Shared with reader threads so naturally-exited shells are reaped and
/// removed as soon as their output closes.
#[derive(Default)]
pub struct Terminals {
    next: u32,
    #[cfg(unix)]
    attached: host::Attachments,
    shells: Arc<Mutex<HashMap<u32, Shell>>>,
}
/// Git/MSYS shells may export a Unix-only SHELL such as `/usr/bin/bash`. Only honor a
/// Windows executable that can actually be found; otherwise prefer PowerShell 7 on PATH.
fn windows_shell(shell: Option<&OsStr>, path: Option<&OsStr>) -> PathBuf {
    let resolve = |name: &OsStr| {
        let mut exe = PathBuf::from(name);
        if name.is_empty() {
            return None;
        }
        if let Some(ext) = exe.extension() {
            if !ext.eq_ignore_ascii_case("exe") {
                return None;
            }
        } else {
            exe.set_extension("exe");
        }
        if exe.is_absolute() {
            return exe.is_file().then_some(exe);
        }
        if exe.components().count() != 1 {
            return None;
        }
        path.into_iter()
            .flat_map(std::env::split_paths)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(&exe))
            .find(|file| file.is_file())
    };
    shell
        .and_then(resolve)
        .or_else(|| resolve(OsStr::new("pwsh.exe")))
        .unwrap_or_else(|| "powershell.exe".into())
}

/// The user's login shell, run in `cwd`.
pub fn login_shell(cwd: &Path) -> CommandBuilder {
    let shell = std::env::var_os("SHELL").filter(|s| !s.is_empty());
    let program = if cfg!(windows) {
        windows_shell(shell.as_deref(), std::env::var_os("PATH").as_deref())
    } else {
        shell.map(PathBuf::from).unwrap_or_else(|| "/bin/sh".into())
    };
    let mut command = CommandBuilder::new(program);
    if !cfg!(windows) {
        command.arg("-l");
    }
    command.cwd(cwd);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    command
}

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Task {
    Slash {
        command: String,
    },
    Attach {
        session: String,
    },
    PrepareGguf {
        source: PathBuf,
        output: PathBuf,
    },
    Scheduler {
        /// Run the entries that are due now, then exit (`schedule run --once`).
        #[serde(default)]
        once: bool,
    },
}

/// Old engines accept unknown positional words as a new prompt, even `attach <id>`.
/// Probe help without the id and require the subcommand's usage, not just exit status 0.
pub fn check_attach(program: &Path) -> Result<(), String> {
    let output = crate::launcher::run_with_timeout(
        std::process::Command::new(program).args(["attach", "--help"]),
        std::time::Duration::from_secs(5),
    );
    if output.is_some_and(|bytes| attach_usage(&String::from_utf8_lossy(&bytes))) {
        Ok(())
    } else {
        Err("This engine did not confirm support for dial attach. Update the Dial engine to open a running chat.".into())
    }
}

fn attach_usage(help: &str) -> bool {
    help.lines()
        .filter_map(|line| line.trim().strip_prefix("Usage:"))
        .any(|usage| usage.split_whitespace().nth(1) == Some("attach"))
}

impl Task {
    pub fn child(self, program: &Path, cwd: &Path) -> Result<CommandBuilder, String> {
        match self {
            Self::Slash { command } => slash_command(program, cwd, &command),
            Self::PrepareGguf { source, output } => {
                if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
                    return Err("Local LoRA training requires Apple Silicon.".into());
                }
                if !source.is_absolute()
                    || !source.is_file()
                    || !output.is_absolute()
                    || output.exists()
                {
                    return Err("Choose an installed GGUF file and a new output folder.".into());
                }
                let mut child = CommandBuilder::new("uv");
                child.cwd(std::env::temp_dir());
                child.args([
                    "run",
                    "--no-config",
                    "--no-project",
                    "--isolated",
                    "--no-build",
                    "--python",
                    "3.12",
                    "--with",
                    "transformers==4.57.6",
                    "--with",
                    "gguf==0.19.0",
                    "--with",
                    "torch==2.8.0",
                    "--with",
                    "accelerate==1.12.0",
                    "--with",
                    "sentencepiece==0.2.2",
                    "--with",
                    "protobuf==7.36.2",
                    "--with",
                    "tiktoken==0.14.0",
                    "python",
                    "-I",
                    "-u",
                    "-c",
                    include_str!("terminal/prepare_gguf.py"),
                ]);
                child.arg(source);
                child.arg(output);
                child.env("HF_HUB_OFFLINE", "1");
                Ok(child)
            }
            Self::Attach { session } => {
                if session.is_empty() || !session.bytes().all(|c| c.is_ascii_hexdigit()) {
                    return Err("Invalid session ID".into());
                }
                let mut child = CommandBuilder::new(program);
                child.args(["attach", "--", &session]);
                child.cwd(cwd);
                child.env("TERM", "xterm-256color");
                Ok(child)
            }
            Self::Scheduler { once } => {
                let mut child = CommandBuilder::new(program);
                child.args(["schedule", "run"]);
                if once {
                    child.arg("--once");
                }
                child.cwd(cwd);
                Ok(child)
            }
        }
    }
}

/// A separate interactive engine with one literal startup argument; never execute shell syntax.
pub fn slash_command(program: &Path, cwd: &Path, text: &str) -> Result<CommandBuilder, String> {
    let name = text
        .split_ascii_whitespace()
        .next()
        .and_then(|s| s.strip_prefix('/'));
    if !text.starts_with('/')
        || text.chars().any(char::is_control)
        || !name.is_some_and(|s| {
            s.starts_with(|c: char| c.is_ascii_alphabetic())
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        })
    {
        return Err("Expected a single-line slash command".into());
    }
    let mut child = CommandBuilder::new(program);
    child.arg(text);
    child.cwd(cwd);
    child.env("TERM", "xterm-256color");
    child.env("COLORTERM", "truecolor");
    Ok(child)
}

impl Terminals {
    fn lock_shells(&self) -> std::sync::MutexGuard<'_, HashMap<u32, Shell>> {
        self.shells.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Only local shells block restart. A restart detaches persistent shells.
    pub fn open_ids(&self) -> Vec<u32> {
        self.lock_shells().keys().copied().collect()
    }
    /// Start `command` in a terminal of `cols`×`rows`; its output goes to `sink` from a reader
    /// thread until it ends. Returns the shell's id.
    pub fn open(
        &mut self,
        mut command: CommandBuilder,
        cols: u16,
        rows: u16,
        sink: impl Fn(TerminalEvent) + Send + 'static,
    ) -> Result<u32, String> {
        // What the user runs here is theirs, not part of the AppImage Dial may run from.
        for (key, value) in crate::launcher::appimage_env_fixes(std::env::vars_os()) {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            }
        }
        let pair = native_pty_system()
            .openpty(size(cols, rows))
            .map_err(|e| format!("Could not open a terminal: {e}"))?;
        let child = pair
            .slave
            .spawn_command(command)
            .map_err(|e| format!("Could not start the shell: {e}"))?;
        // The child holds its own handle; ours would keep the terminal open after it exits.
        drop(pair.slave);
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("Could not read the terminal: {e}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("Could not write to the terminal: {e}"))?;
        self.next += 1;
        let id = self.next;
        self.lock_shells().insert(
            id,
            Shell {
                master: pair.master,
                writer,
                child,
            },
        );
        // ConPTY keeps its output pipe open after the shell exits, until the pseudoconsole
        // closes; watch the shell and close it (by removing it) so the reader below ends.
        #[cfg(windows)]
        {
            let shells = Arc::clone(&self.shells);
            let _ = thread::Builder::new()
                .name(format!("dial-terminal-{id}-exit"))
                .spawn(move || {
                    loop {
                        thread::sleep(std::time::Duration::from_millis(150));
                        let mut open = shells.lock().unwrap_or_else(PoisonError::into_inner);
                        let Some(shell) = open.get_mut(&id) else {
                            break;
                        };
                        if !matches!(shell.child.try_wait(), Ok(None)) {
                            let ended = open.remove(&id);
                            drop(open);
                            drop(ended);
                            break;
                        }
                    }
                });
        }
        let shells = Arc::clone(&self.shells);
        if let Err(e) = thread::Builder::new()
            .name(format!("dial-terminal-{id}"))
            .spawn(move || {
                stream_output(&mut reader, id, &sink);
                // Reap and remove the finished shell before notifying the UI so FDs and
                // the list of open terminals are already clean when `Exit` arrives.
                let ended = shells
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&id);
                if let Some(mut shell) = ended {
                    let _ = shell.child.wait();
                }
                sink(TerminalEvent::Exit { id });
            })
        {
            self.close(id);
            return Err(format!("Could not start the terminal reader: {e}"));
        }
        Ok(id)
    }

    /// Type `data` into shell `id`.
    pub fn write(&mut self, id: u32, data: &str) -> Result<(), String> {
        #[cfg(unix)]
        if let Some(result) = self.attached.write(id, data) {
            return result;
        }
        let mut shells = self.lock_shells();
        let shell = shells.get_mut(&id).ok_or("That terminal is closed")?;
        shell
            .writer
            .write_all(data.as_bytes())
            .and_then(|()| shell.writer.flush())
            .map_err(|e| format!("Could not write to the terminal: {e}"))
    }

    pub fn resize(&mut self, id: u32, cols: u16, rows: u16) -> Result<(), String> {
        #[cfg(unix)]
        if let Some(result) = self.attached.resize(id, cols, rows) {
            return result;
        }
        let shells = self.lock_shells();
        let shell = shells.get(&id).ok_or("That terminal is closed")?;
        shell
            .master
            .resize(size(cols, rows))
            .map_err(|e| format!("Could not resize the terminal: {e}"))
    }

    /// Release a persistent view without ending the shell it was displaying.
    pub fn detach(&mut self, id: u32) {
        #[cfg(unix)]
        if self.attached.detach(id) {
            return;
        }
        self.close(id);
    }

    /// End shell `id`; closing one that already ended is fine.
    pub fn close(&mut self, id: u32) {
        #[cfg(unix)]
        self.attached.close(id);
        let removed = self.lock_shells().remove(&id);
        if let Some(mut shell) = removed {
            let _ = shell.child.kill();
            let _ = shell.child.wait();
        }
    }

    /// End local shells and detach persistent ones when the workspace closes or the app quits.
    pub fn close_all(&mut self) {
        #[cfg(unix)]
        self.attached.detach_all();
        let removed: Vec<Shell> = {
            let mut shells = self.lock_shells();
            shells.drain().map(|(_, shell)| shell).collect()
        };
        for mut shell in removed {
            let _ = shell.child.kill();
            let _ = shell.child.wait();
        }
    }
}

impl Drop for Terminals {
    fn drop(&mut self) {
        self.close_all();
    }
}

fn stream_output(reader: &mut impl Read, id: u32, sink: &impl Fn(TerminalEvent)) {
    let mut buf = [0u8; 8192];
    let mut pending = Vec::new();
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                pending.extend_from_slice(&buf[..n]);
                let data = take_utf8(&mut pending);
                if !data.is_empty() {
                    sink(TerminalEvent::Data { id, data });
                }
            }
        }
    }
    if !pending.is_empty() {
        let data = String::from_utf8_lossy(&pending).into_owned();
        sink(TerminalEvent::Data { id, data });
    }
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.max(2),
        cols: cols.max(10),
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// Take the complete UTF-8 text from the front of `pending`, leaving an unfinished multi-byte
/// character there for the next read. Invalid bytes become U+FFFD.
pub fn take_utf8(pending: &mut Vec<u8>) -> String {
    let mut out = String::new();
    let mut rest: &[u8] = pending;
    loop {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                out.push_str(text);
                rest = &[];
                break;
            }
            Err(e) => {
                let (valid, after) = rest.split_at(e.valid_up_to());
                out.push_str(std::str::from_utf8(valid).unwrap_or_default());
                match e.error_len() {
                    // Incomplete character at the end: keep it.
                    None => {
                        rest = after;
                        break;
                    }
                    Some(len) => {
                        out.push('\u{FFFD}');
                        rest = &after[len..];
                    }
                }
            }
        }
    }
    *pending = rest.to_vec();
    out
}

#[cfg(test)]
mod tests;
