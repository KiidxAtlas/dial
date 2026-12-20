//! Persistent sandboxed worker protocol and host loop for `shell.backend = "embedded"`.
//!
//! Spawning a fresh Dial binary per command pays ~14 ms of process startup, dynamic linking, and
//! sandbox launcher setup before brush executes a single line. Keeping one long-lived
//! `dial __embedded-shell --worker` process alive *inside* the OS sandbox amortizes that cost
//! across commands while preserving the process boundary (separate fd table, no Unix POSIX lock
//! loss, fail-closed OS confinement).
//!
//! Protocol over stdin/stdout uses a 5-byte binary frame header (`[tag: u8][len: u32 BE]`):
//! - [`TAG_REQ`] (client → host): UTF-8 JSON [`Request`]
//! - [`TAG_STDOUT`] (host → client): raw stdout/stderr bytes from the running command
//! - [`TAG_DONE`] (host → client): UTF-8 JSON [`Done`]
//! - [`TAG_ERROR`] (host → client): UTF-8 JSON [`ProtocolError`]

use std::io::{self, Read, Write};
#[cfg(feature = "embedded-shell")]
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// argv[2] that starts the persistent worker loop instead of running a one-shot script file.
pub const WORKER_ARG: &str = "--worker";

/// Maximum size of a single framed message (16 MiB).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
/// Chunk size when streaming captured command output back to the parent process.
#[cfg(feature = "embedded-shell")]
const OUTPUT_CHUNK_BYTES: usize = 32 * 1024;

pub const TAG_REQ: u8 = 1;
pub const TAG_OUTPUT: u8 = 2;
pub const TAG_DONE: u8 = 3;
pub const TAG_ERROR: u8 = 4;

/// A single command sent from the parent process to the sandboxed worker.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Request {
    pub id: u64,
    pub cwd: String,
    pub script: String,
    #[serde(default)]
    pub exported: Vec<(String, String)>,
    #[serde(default)]
    pub return_exports: bool,
}

/// Completion frame for a single [`Request`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Done {
    pub id: u64,
    pub exit_code: i32,
    pub cwd: String,
    #[serde(default)]
    pub exported: Vec<(String, String)>,
}

/// Host-side setup or protocol failure for a single [`Request`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProtocolError {
    pub id: u64,
    pub message: String,
}

/// Writes one framed message `[tag: u8][len: u32 BE][payload]`.
pub fn write_frame<W: Write>(writer: &mut W, tag: u8, payload: &[u8]) -> io::Result<()> {
    if payload.len() > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("embedded shell frame too large ({} bytes)", payload.len()),
        ));
    }
    let len = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "frame length overflow"))?;
    let mut header = [0u8; 5];
    header[0] = tag;
    header[1..].copy_from_slice(&len.to_be_bytes());
    writer.write_all(&header)?;
    if !payload.is_empty() {
        writer.write_all(payload)?;
    }
    writer.flush()
}

/// Reads one framed message `[tag: u8][len: u32 BE][payload]`.
/// Returns `Ok(None)` on clean EOF before the header.
pub fn read_frame<R: Read>(reader: &mut R) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut header = [0u8; 5];
    match reader.read(&mut header[..1])? {
        0 => return Ok(None),
        1 => {}
        _ => unreachable!(),
    }
    reader.read_exact(&mut header[1..])?;
    let tag = header[0];
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("embedded shell frame exceeds limit ({len} bytes)"),
        ));
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        reader.read_exact(&mut payload)?;
    }
    Ok(Some((tag, payload)))
}

/// Runs the persistent embedded shell worker loop over stdin/stdout.
///
/// Each request executes in a freshly initialized `brush_core::Shell` inside this warm Tokio
/// runtime, so stateless commands never leak variables, aliases, traps, or `cwd` across calls
/// while still avoiding process spawn, dynamic linking, and sandbox startup per command.
#[cfg(feature = "embedded-shell")]
pub fn run_worker() -> i32 {
    use brush_builtins::{BuiltinSet, ShellBuilderExt};
    use brush_core::openfiles::{self, OpenFile, OpenFiles};
    use brush_core::{ProfileLoadBehavior, RcLoadBehavior, SourceInfo};

    #[cfg(unix)]
    let _owner = match super::watch_owner() {
        Ok(guard) => guard,
        Err(error) => {
            eprintln!("dial: watching embedded shell worker owner: {error}");
            return 125;
        }
    };

    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("dial: cannot start embedded shell worker runtime: {err}");
            return 2;
        }
    };

    let inherited = super::state::inherited_env();
    let stdin = io::stdin();
    let mut reader = io::BufReader::new(stdin.lock());
    let mut writer = io::BufWriter::new(io::stdout());

    loop {
        let (tag, payload) = match read_frame(&mut reader) {
            Ok(Some(frame)) => frame,
            Ok(None) => return 0,
            Err(err) => {
                eprintln!("dial: embedded shell worker read error: {err}");
                return 2;
            }
        };
        if tag != TAG_REQ {
            let err = ProtocolError {
                id: 0,
                message: format!("unexpected frame tag {tag}"),
            };
            if let Ok(bytes) = serde_json::to_vec(&err) {
                let _ = write_frame(&mut writer, TAG_ERROR, &bytes);
            }
            return 2;
        }
        let req: Request = match serde_json::from_slice(&payload) {
            Ok(req) => req,
            Err(err) => {
                let err = ProtocolError {
                    id: 0,
                    message: format!("invalid worker request: {err}"),
                };
                if let Ok(bytes) = serde_json::to_vec(&err) {
                    let _ = write_frame(&mut writer, TAG_ERROR, &bytes);
                }
                return 2;
            }
        };

        let (out_reader, out_writer) = match io::pipe() {
            Ok(pair) => pair,
            Err(err) => {
                let msg = ProtocolError {
                    id: req.id,
                    message: format!("creating command output pipe: {err}"),
                };
                if let Ok(bytes) = serde_json::to_vec(&msg)
                    && write_frame(&mut writer, TAG_ERROR, &bytes).is_err()
                {
                    return 2;
                }
                continue;
            }
        };
        let err_writer = match out_writer.try_clone() {
            Ok(w) => w,
            Err(err) => {
                let msg = ProtocolError {
                    id: req.id,
                    message: format!("cloning command output pipe: {err}"),
                };
                if let Ok(bytes) = serde_json::to_vec(&msg)
                    && write_frame(&mut writer, TAG_ERROR, &bytes).is_err()
                {
                    return 2;
                }
                continue;
            }
        };
        let null_stdin = match openfiles::null() {
            Ok(n) => n,
            Err(err) => {
                let msg = ProtocolError {
                    id: req.id,
                    message: format!("opening null stdin: {err}"),
                };
                if let Ok(bytes) = serde_json::to_vec(&msg)
                    && write_frame(&mut writer, TAG_ERROR, &bytes).is_err()
                {
                    return 2;
                }
                continue;
            }
        };

        // Drain the command pipe concurrently on a reader thread so large output never deadlocks.
        let writer_result = std::thread::scope(|scope| {
            let mut pipe_reader = out_reader;
            let drain = scope.spawn(move || -> io::Result<()> {
                let mut frame_out = io::BufWriter::new(io::stdout());
                let mut buf = [0u8; OUTPUT_CHUNK_BYTES];
                loop {
                    let n = match pipe_reader.read(&mut buf) {
                        Ok(0) => return Ok(()),
                        Ok(n) => n,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => return Err(e),
                    };
                    write_frame(&mut frame_out, TAG_OUTPUT, &buf[..n])?;
                }
            });

            let cwd = PathBuf::from(&req.cwd);
            let script = req.script;
            let exported_in = req.exported;
            let return_exports = req.return_exports;
            let inherited_ref = &inherited;
            let exec_result = runtime.block_on(async move {
                let fds = [
                    (OpenFiles::STDIN_FD, null_stdin),
                    (OpenFiles::STDOUT_FD, OpenFile::from(out_writer)),
                    (OpenFiles::STDERR_FD, OpenFile::from(err_writer)),
                ]
                .into_iter()
                .collect();
                let mut shell = brush_core::Shell::builder()
                    .default_builtins(BuiltinSet::BashMode)
                    .builtins(super::builtins::registrations())
                    .profile(ProfileLoadBehavior::Skip)
                    .rc(RcLoadBehavior::Skip)
                    .interactive(false)
                    .shell_name("bash".to_owned())
                    .working_dir(cwd)
                    .fds(fds)
                    .build()
                    .await
                    .map_err(|err| format!("cannot start embedded shell: {err}"))?;
                #[cfg(target_os = "macos")]
                shell
                    .env_mut()
                    .unset("__CF_USER_TEXT_ENCODING")
                    .map_err(|err| format!("scrubbing embedded shell environment: {err}"))?;
                for (name, value) in exported_in {
                    let mut variable = brush_core::variables::ShellVariable::new(value);
                    variable.export();
                    shell
                        .env_mut()
                        .set_global(&name, variable)
                        .map_err(|err| format!("restoring shell state: {err}"))?;
                }
                let params = shell.default_exec_params();
                let source = SourceInfo::default();
                let result = shell
                    .run_string(script, &source, &params)
                    .await
                    .map_err(|err| err.to_string())?;
                let exit_code = i32::from(u8::from(result.exit_code));
                let final_cwd = shell.working_dir().display().to_string();
                let exported_out = if return_exports {
                    super::state::changed_exports(
                        shell.env().iter_exported().filter_map(|(name, variable)| {
                            if let brush_core::variables::ShellValue::String(value) =
                                variable.value()
                            {
                                Some((name.clone(), value.clone()))
                            } else {
                                None
                            }
                        }),
                        inherited_ref,
                    )
                    .into_iter()
                    .collect()
                } else {
                    Vec::new()
                };
                Ok::<_, String>((exit_code, final_cwd, exported_out))
            });

            // `out_writer` and `err_writer` were moved into the async block and dropped when it
            // returned, so the drain thread observes EOF and finishes cleanly.
            let drain_res = drain
                .join()
                .map_err(|_| io::Error::other("embedded shell output drain thread panicked"))?;
            drain_res?;
            Ok::<_, io::Error>(exec_result)
        });

        // Re-use `writer` directly now that the scoped drain thread has joined.
        match writer_result {
            Ok(Ok((exit_code, cwd, exported))) => {
                let done = Done {
                    id: req.id,
                    exit_code,
                    cwd,
                    exported,
                };
                match serde_json::to_vec(&done) {
                    Ok(bytes) => {
                        if write_frame(&mut writer, TAG_DONE, &bytes).is_err() {
                            return 0;
                        }
                    }
                    Err(err) => {
                        eprintln!("dial: encoding worker done frame: {err}");
                        return 2;
                    }
                }
            }
            Ok(Err(message)) => {
                let err = ProtocolError {
                    id: req.id,
                    message,
                };
                if let Ok(bytes) = serde_json::to_vec(&err)
                    && write_frame(&mut writer, TAG_ERROR, &bytes).is_err()
                {
                    return 0;
                }
            }
            Err(_) => {
                // Parent closed stdout pipe while streaming output.
                return 0;
            }
        }
    }
}

#[cfg(not(feature = "embedded-shell"))]
pub fn run_worker() -> i32 {
    eprintln!("dial: embedded shell feature is disabled in this build");
    2
}

#[cfg(test)]
mod tests;
