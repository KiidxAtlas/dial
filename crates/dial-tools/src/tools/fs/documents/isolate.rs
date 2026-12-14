//! Out-of-process document parsing. Parsers see hostile input (spreadsheets, notebooks, archives,
//! jq programs over arbitrary JSON), so every job runs in a fresh copy of this executable. The
//! worker reads one job from stdin, writes one framed outcome to stdout, and exits. The parent
//! enforces the wall deadline, cancellation, an output cap and, on Unix, CPU and address-space
//! limits, and kills the whole worker group on any of them. A panic, abort, or runaway allocation
//! in a parser ends only the worker.
//!
//! Forking the agent instead is unsound: the agent is multithreaded, so a lock held by another
//! thread at fork time (allocator, SQLite, std) leaves the forked child blocked forever.

use std::{
    io::{self, Read, Seek, Write},
    panic::{self, AssertUnwindSafe},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::platform;

/// Frame markers on stdout. The payload is compact JSON with `<` escaped, so a marker can never
/// occur inside it.
const BEGIN: &[u8] = b"\n<<dial-document-worker:begin>>\n";
const END: &[u8] = b"\n<<dial-document-worker:end>>\n";
/// Set on every worker. The in-binary test entry point runs only when it is present.
const WORKER_ENV: &str = "DIAL_DOCUMENT_WORKER";
/// argv marker for the production worker; `main` dispatches it before CLI parsing.
pub const WORKER_ARG: &str = "__document-worker";
/// Largest job (JSON header plus payload) a worker accepts.
const MAX_JOB: u64 = super::MAX_INPUT + 64 * 1024;
/// Largest outcome frame the parent accepts.
const MAX_FRAME: u64 = 256 * 1024 * 1024;
const POLL: Duration = Duration::from_millis(10);
const EXIT_GRACE: Duration = Duration::from_secs(5);

/// One unit of parser work. The worker re-derives everything from these fields; paths were
/// authorized by the parent before dispatch.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "job", rename_all = "snake_case")]
pub(super) enum Job {
    Sqlite {
        path: PathBuf,
        member: Option<String>,
    },
    /// Immutable authorized bytes supplied by the parent; `name` is a label, not a path to open.
    Read {
        format: String,
        name: String,
        member: Option<String>,
    },
    /// In-memory document; the bytes travel as the payload after the JSON header.
    Convert {
        format: String,
    },
    Layout {
        format: String,
    },
    Table {
        sheet: Option<String>,
    },
    Workbook,
    /// Read-only investigation of already authorized SQLite bytes.
    Database {
        action: String,
        sql: Option<String>,
        limit: usize,
    },
    /// Archive held in memory (URL downloads); bytes travel as the payload, `name` picks the tar codec.
    ArchiveBytes {
        format: String,
        name: String,
        member: Option<String>,
    },
    #[cfg(test)]
    Probe {
        action: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
enum Outcome {
    Text { text: String },
    Failed { message: String },
    Panicked,
}

/// Run `job` in a worker process and return its text. `payload` is written to the worker's stdin
/// after the job header. Errors: the parser's own error, a panic or crash, the wall deadline,
/// cancellation, or an oversized output. The worker is always reaped before returning.
pub(super) fn run(
    label: &str,
    job: &Job,
    payload: &[u8],
    deadline: Duration,
    cancel: &AtomicBool,
) -> Result<String, String> {
    if cancel.load(Ordering::Acquire) {
        return Err(format!("{label} cancelled"));
    }
    let mut header = serde_json::to_vec(job).map_err(|e| format!("{label}: encoding job: {e}"))?;
    header.push(b'\n');
    let exe =
        std::env::current_exe().map_err(|e| format!("{label}: locating worker executable: {e}"))?;
    let mut command = Command::new(exe);
    command
        .args(worker_args())
        .env(WORKER_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    limit(&mut command, deadline);
    let mut child = platform::process::spawn_group(&mut command)
        .map_err(|e| format!("{label}: starting worker: {e}"))?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let (Some(mut stdin), Some(stdout)) = (stdin, stdout) else {
        stop(&mut child);
        return Err(format!("{label}: worker pipes were not created"));
    };
    thread::scope(|scope| {
        // The writer ends on its own: once the worker reads all input, or dies (EPIPE).
        scope.spawn(move || {
            let _ = stdin
                .write_all(&header)
                .and_then(|()| stdin.write_all(payload));
        });
        supervise(label, &mut child, stdout, deadline, cancel)
    })
}

fn supervise(
    label: &str,
    child: &mut Child,
    mut stdout: impl Read + Send + 'static,
    deadline: Duration,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut data = Vec::new();
        let read = stdout
            .by_ref()
            .take(MAX_FRAME + 1)
            .read_to_end(&mut data)
            .map(|_| data);
        let _ = tx.send(read);
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => {
                stop(child);
                return Err(format!("{label}: waiting for worker: {e}"));
            }
        }
        if cancel.load(Ordering::Acquire) {
            stop(child);
            return Err(format!("{label} cancelled; isolated worker killed"));
        }
        if started.elapsed() >= deadline {
            stop(child);
            return Err(format!(
                "{label} exceeded {deadline:?} and was stopped; simplify or narrow the request"
            ));
        }
        thread::sleep(POLL);
    };
    let data = match rx.recv_timeout(EXIT_GRACE) {
        Ok(Ok(data)) => data,
        Ok(Err(e)) => return Err(format!("{label}: reading worker output: {e}")),
        Err(_) => return Err(format!("{label}: worker output did not close")),
    };
    if data.len() as u64 > MAX_FRAME {
        return Err(format!("{label}: worker output exceeds {MAX_FRAME} bytes"));
    }
    match frame(&data) {
        Some(payload) => decode(label, payload),
        None => Err(format!(
            "{label} worker ended without a result ({status}); the input may be malformed"
        )),
    }
}

/// Kill the worker's whole process group (Unix) or job object (Windows), then reap it.
fn stop(child: &mut Child) {
    let _ = platform::process::kill_group(child.id());
    let _ = child.wait();
}

fn frame(data: &[u8]) -> Option<&[u8]> {
    let start = find(data, BEGIN)? + BEGIN.len();
    let len = find(&data[start..], END)?;
    Some(&data[start..start + len])
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn decode(label: &str, payload: &[u8]) -> Result<String, String> {
    match serde_json::from_slice::<Outcome>(payload) {
        Ok(Outcome::Text { text }) => Ok(text),
        Ok(Outcome::Failed { message }) => Err(message),
        Ok(Outcome::Panicked) => Err(format!(
            "{label} failed internally on this input (parser panic); the input may be malformed"
        )),
        Err(e) => Err(format!("{label}: invalid worker outcome: {e}")),
    }
}

#[cfg(test)]
fn worker_args() -> Vec<&'static str> {
    // Under `cargo test` the current executable is the test binary: run only the worker entry.
    vec![
        "tools::fs::documents::isolate::tests::worker_entry",
        "--exact",
        "--nocapture",
        "--test-threads=1",
    ]
}

#[cfg(not(test))]
fn worker_args() -> Vec<&'static str> {
    vec![WORKER_ARG]
}

/// Child-side CPU and address-space limits, applied between fork and exec.
#[cfg(unix)]
fn limit(command: &mut Command, deadline: Duration) {
    use std::os::unix::process::CommandExt;
    let cpu = deadline.as_secs().saturating_add(1) as libc::rlim_t;
    let memory = address_space_limit().map(|bytes| bytes as libc::rlim_t);
    // SAFETY: the post-fork closure uses only initialized stack rlimit values and
    // setrlimit's syscall wrapper (plus reading errno on error). It borrows no parent
    // heap state, allocates nothing, and acquires no inherited Rust locks.
    unsafe {
        command.pre_exec(move || {
            let cpu_limit = libc::rlimit {
                rlim_cur: cpu,
                rlim_max: cpu.saturating_add(1),
            };
            if libc::setrlimit(libc::RLIMIT_CPU, &cpu_limit) != 0 {
                return Err(io::Error::last_os_error());
            }
            if let Some(bytes) = memory {
                let memory_limit = libc::rlimit {
                    rlim_cur: bytes,
                    rlim_max: bytes,
                };
                if libc::setrlimit(libc::RLIMIT_AS, &memory_limit) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

#[cfg(not(unix))]
fn limit(_command: &mut Command, _deadline: Duration) {
    // Windows bounds the worker by its job object and the parent's deadline.
}

/// Address-space cap for the worker, in bytes. RLIMIT_AS counts every mapping the child inherits,
/// so a fixed cap would starve a parent that already maps more than that. Linux only: macOS does
/// not enforce RLIMIT_AS, and the wall-clock deadline still bounds the worker there.
#[cfg(target_os = "linux")]
fn address_space_limit() -> Option<u64> {
    const PARSER_ADDRESS_SPACE: u64 = 4 << 30;
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().next()?.parse().ok()?;
    // SAFETY: _SC_PAGESIZE is a supported sysconf query with no pointer arguments;
    // a failed or non-positive result is rejected below.
    let page = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) })
        .ok()
        .filter(|p| *p > 0)?;
    Some(
        pages
            .saturating_mul(page)
            .saturating_add(PARSER_ADDRESS_SPACE),
    )
}

#[cfg(all(unix, not(target_os = "linux")))]
fn address_space_limit() -> Option<u64> {
    None
}

/// Worker entry point. Reads one job from stdin, writes one framed outcome to stdout, and exits.
/// Never returns.
pub fn worker_main() -> ! {
    let outcome = match read_job() {
        Ok((job, payload)) => {
            match panic::catch_unwind(AssertUnwindSafe(|| execute(&job, &payload))) {
                Ok(Ok(text)) => Outcome::Text { text },
                Ok(Err(message)) => Outcome::Failed { message },
                Err(_) => Outcome::Panicked,
            }
        }
        Err(message) => Outcome::Failed { message },
    };
    let body = serde_json::to_vec(&outcome).unwrap_or_default();
    let mut escaped = Vec::with_capacity(body.len());
    for byte in body {
        if byte == b'<' {
            escaped.extend_from_slice(br"\u003c");
        } else {
            escaped.push(byte);
        }
    }
    let mut out = io::stdout().lock();
    let _ = out
        .write_all(BEGIN)
        .and_then(|()| out.write_all(&escaped))
        .and_then(|()| out.write_all(END))
        .and_then(|()| out.flush());
    std::process::exit(0)
}

fn read_job() -> Result<(Job, Vec<u8>), String> {
    let mut input = Vec::new();
    io::stdin()
        .take(MAX_JOB + 1)
        .read_to_end(&mut input)
        .map_err(|e| format!("reading worker input: {e}"))?;
    if input.len() as u64 > MAX_JOB {
        return Err("worker input exceeds the document size limit".into());
    }
    let split = input
        .iter()
        .position(|&b| b == b'\n')
        .ok_or_else(|| "worker input has no job header".to_string())?;
    let job: Job =
        serde_json::from_slice(&input[..split]).map_err(|e| format!("invalid worker job: {e}"))?;
    let payload = input.split_off(split + 1);
    Ok((job, payload))
}

fn execute(job: &Job, payload: &[u8]) -> Result<String, String> {
    match job {
        Job::Sqlite { path, member } => super::sqlite::read(path, member.as_deref()),
        Job::Read {
            format,
            name,
            member,
        } => {
            if super::is_archive(format) {
                return super::archives::read_bytes(format, name, payload, member.as_deref());
            }
            if let Some(text) = super::read_payload(format, payload, member.as_deref()) {
                return text;
            }
            let mut file = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
            file.write_all(payload).map_err(|e| e.to_string())?;
            file.rewind().map_err(|e| e.to_string())?;
            match format.as_str() {
                "notebook" => {
                    super::notebook(file.reopen().map_err(|e| e.to_string())?, member.as_deref())
                }
                "docx" | "xlsx" | "pptx" => super::office::read(
                    file.reopen().map_err(|e| e.to_string())?,
                    format,
                    member.as_deref(),
                ),
                "epub" => {
                    super::epub::read(file.reopen().map_err(|e| e.to_string())?, member.as_deref())
                }
                "json" => super::json::read(
                    file.path(),
                    name,
                    member.as_deref().ok_or("JSON query missing")?,
                ),
                // Downloaded bytes have no accompanying transaction files.
                "sqlite" if payload.get(18..20).is_some_and(|v| v.contains(&2)) => Err(
                    "Downloaded WAL-mode SQLite may be incomplete without sidecars; use a closed rollback-mode export or read the local database with its WAL.".into(),
                ),
                "sqlite" => super::sqlite::read(file.path(), member.as_deref())
                    .map(|text| format!("[Downloaded main file only; no SQLite sidecars available.]\n{text}")),
                _ => Err(format!("unsupported snapshot document format {format:?}")),
            }
        }
        Job::Layout { format } => super::layout::read(payload, format),
        Job::Table { sheet } => {
            let mut file = tempfile::tempfile().map_err(|e| e.to_string())?;
            file.write_all(payload).map_err(|e| e.to_string())?;
            file.rewind().map_err(|e| e.to_string())?;
            super::table::read(file, sheet.as_deref())
        }
        Job::Workbook => {
            let mut file = tempfile::tempfile().map_err(|e| e.to_string())?;
            file.write_all(payload).map_err(|e| e.to_string())?;
            file.rewind().map_err(|e| e.to_string())?;
            super::workbook::inspect(file)
        }
        Job::Database { action, sql, limit } => {
            let result = crate::tools::knowledge::database::inspect_snapshot(
                payload,
                action,
                sql.as_deref(),
                *limit,
            )
            .map_err(|e| format!("{e:#}"))?;
            serde_json::to_string(&result).map_err(|e| e.to_string())
        }
        Job::Convert { format } => {
            let mut file =
                tempfile::tempfile().map_err(|e| format!("creating parser input: {e}"))?;
            file.write_all(payload)
                .map_err(|e| format!("writing parser input: {e}"))?;
            file.rewind()
                .map_err(|e| format!("rewinding parser input: {e}"))?;
            super::convert_stream(file, format)
        }
        Job::ArchiveBytes {
            format,
            name,
            member,
        } => super::archives::read_bytes(format, name, payload, member.as_deref()),
        #[cfg(test)]
        Job::Probe { action } => probe(action),
    }
}

#[cfg(test)]
fn probe(action: &str) -> Result<String, String> {
    match action {
        "text" => Ok("alpha\nbeta <tag>".into()),
        "failed" => Err("bad input".into()),
        "panic" => panic!("boom"),
        "abort" => std::process::abort(),
        "hang" => loop {
            thread::sleep(Duration::from_secs(1));
        },
        other => Err(format!("unknown probe {other}")),
    }
}

#[cfg(test)]
mod tests;
