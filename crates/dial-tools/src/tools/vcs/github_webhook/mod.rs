//! Opt-in, process-local acceleration for pinned github.com Actions watches.
//!
//! Only app startup opens a listener. An operator-managed HTTPS proxy forwards the
//! unmodified JSON body to loopback; REST polling remains the source of catch-up.

use super::{gh_common::valid_repo, gh_run_watch::failure::GithubJobFailure};
use parking_lot::Mutex;
use ring::hmac;
use serde_json::Value;
use std::{
    collections::VecDeque,
    fs::OpenOptions,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::Path,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

const PORT_ENV: &str = "DIAL_GITHUB_WEBHOOK_PORT";
const REPO_ENV: &str = "DIAL_GITHUB_WEBHOOK_REPO";
const SECRET_FILE_ENV: &str = "DIAL_GITHUB_WEBHOOK_SECRET_FILE";
const ROUTE: &str = "/github/webhook";
const MAX_SECRET: usize = 4096;
const MAX_HEADERS: usize = 8192;
const MAX_BODY: usize = 256 * 1024;
const MAX_BACKLOG: usize = 128;
const READ_TIMEOUT: Duration = Duration::from_secs(2);

static START_LOCK: Mutex<()> = Mutex::new(());
static SOURCE: OnceLock<Arc<Source>> = OnceLock::new();

/// Starts the optional listener once per process. Returns `false` unless explicitly enabled
/// by the port variable. This does not arm watches, reach GitHub, or configure a proxy.
pub fn start_from_env() -> Result<bool, String> {
    let _guard = START_LOCK.lock();
    if SOURCE.get().is_some() {
        return Ok(true);
    }
    let Some(port) = std::env::var_os(PORT_ENV) else {
        return Ok(false);
    };
    let port = port
        .to_str()
        .and_then(|port| port.parse::<u16>().ok())
        .filter(|port| *port != 0)
        .ok_or_else(|| format!("{PORT_ENV} must be a port from 1 to 65535"))?;
    let repo = std::env::var(REPO_ENV)
        .ok()
        .and_then(|repo| github_slug(&repo).map(str::to_ascii_lowercase))
        .ok_or_else(|| format!("{REPO_ENV} must name exactly one github.com owner/repo"))?;
    let path = std::env::var_os(SECRET_FILE_ENV)
        .ok_or_else(|| format!("{SECRET_FILE_ENV} is required"))?;
    let key = load_key(Path::new(&path))?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .map_err(|err| format!("cannot bind GitHub webhook to 127.0.0.1:{port}: {err}"))?;
    let source = Arc::new(Source::new(repo));
    let ingress = source.clone();
    std::thread::Builder::new()
        .name("dial-github-webhook".into())
        .spawn(move || serve(listener, &ingress, &key))
        .map_err(|err| format!("cannot start GitHub webhook listener: {err}"))?;
    let _ = SOURCE.set(source);
    Ok(true)
}

fn load_key(path: &Path) -> Result<hmac::Key, String> {
    let bad_file =
        || format!("{SECRET_FILE_ENV} must point to a readable private absolute regular file");
    if !path.is_absolute() {
        return Err(bad_file());
    }
    // Do not follow a symlink at the file itself. Nonblocking open also avoids getting
    // stuck if a FIFO was accidentally configured in place of the secret file.
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    if !path.symlink_metadata().map_err(|_| bad_file())?.is_file() {
        return Err(bad_file());
    }
    let file = options.open(path).map_err(|_| bad_file())?;
    let metadata = file.metadata().map_err(|_| bad_file())?;
    if !metadata.is_file() || metadata.len() > MAX_SECRET as u64 {
        return Err(bad_file());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(bad_file());
        }
    }
    let mut bytes = Vec::new();
    file.take(MAX_SECRET as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| bad_file())?;
    let secret = bytes
        .strip_suffix(b"\r\n")
        .or_else(|| bytes.strip_suffix(b"\n"))
        .unwrap_or(&bytes);
    if secret.is_empty() || bytes.len() > MAX_SECRET {
        return Err(bad_file());
    }
    Ok(hmac::Key::new(hmac::HMAC_SHA256, secret))
}

// gh's generic repository parser can treat an Enterprise GH_HOST as its bare default.
// Here both the configured repository and the signed payload are always on github.com.
fn github_slug(repo: &str) -> Option<&str> {
    let slug = match repo.split_once('/') {
        Some((host, slug)) if slug.contains('/') && host.eq_ignore_ascii_case("github.com") => slug,
        _ => repo,
    };
    valid_repo(slug)
        .ok()
        .filter(|slug| slug.split('/').all(|part| part != "." && part != ".."))
}

fn valid_sha(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
}

enum Pin {
    Head(String),
    Run(u64),
}

/// A watch's independent position in the bounded webhook backlog. New watches start at
/// the present tail. If a cursor falls behind the retained records, polling catches up.
pub(in crate::tools) struct Cursor {
    source: Arc<Source>,
    pin: Pin,
    next: u64,
}

/// Subscribes only when an enabled source matches this github.com repository and exact SHA.
pub(in crate::tools) fn subscribe(repo: &str, head_sha: &str) -> Option<Cursor> {
    if !valid_sha(head_sha) {
        return None;
    }
    SOURCE
        .get()?
        .subscribe(repo, Pin::Head(head_sha.to_ascii_lowercase()))
}

/// Subscribes to an exact run even before its first REST response is available.
pub(in crate::tools) fn subscribe_run(repo: &str, run_id: u64) -> Option<Cursor> {
    if run_id == 0 {
        return None;
    }
    SOURCE.get()?.subscribe(repo, Pin::Run(run_id))
}

impl Cursor {
    pub(in crate::tools) fn drain(&mut self) -> Vec<GithubJobFailure> {
        let backlog = self.source.backlog.lock();
        let failures = backlog
            .events
            .iter()
            .filter(|(seq, failure)| {
                *seq >= self.next
                    && match &self.pin {
                        Pin::Head(head) => failure.key.head_sha.eq_ignore_ascii_case(head),
                        Pin::Run(run) => failure.key.run_id == *run,
                    }
            })
            .map(|(_, failure)| failure.clone())
            .collect();
        self.next = backlog.next;
        failures
    }
}

#[derive(Default)]
struct Backlog {
    next: u64,
    events: VecDeque<(u64, GithubJobFailure)>,
}

struct Source {
    repo: String,
    backlog: Mutex<Backlog>,
}

impl Source {
    fn new(repo: String) -> Self {
        Self {
            repo,
            backlog: Mutex::new(Backlog::default()),
        }
    }

    fn subscribe(self: &Arc<Self>, repo: &str, pin: Pin) -> Option<Cursor> {
        if !github_slug(repo)?.eq_ignore_ascii_case(&self.repo) {
            return None;
        }
        let backlog = self.backlog.lock();
        Some(Cursor {
            source: self.clone(),
            pin,
            next: backlog.next,
        })
    }

    fn publish(&self, failure: GithubJobFailure) {
        let mut backlog = self.backlog.lock();
        // Use the signed semantic job identity, not the unauthenticated delivery-id header.
        // GitHub gives new job IDs on reruns; retries of the same job must not wake twice.
        if backlog.events.iter().any(|(_, recent)| {
            recent.key.run_id == failure.key.run_id && recent.key.job_id == failure.key.job_id
        }) {
            return;
        }
        if backlog.events.len() == MAX_BACKLOG {
            backlog.events.pop_front();
        }
        let sequence = backlog.next;
        backlog.events.push_back((sequence, failure));
        backlog.next += 1;
    }
}

// A single bounded read deadline (not an idle timeout) keeps a slow request from growing
// the listener's concurrency or monopolizing it indefinitely. Responses are tiny and close.
struct DeadlineReader<'a> {
    stream: &'a mut TcpStream,
    deadline: Instant,
}

impl Read for DeadlineReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(remaining))?;
        self.stream.read(bytes)
    }
}

fn serve(listener: TcpListener, source: &Source, key: &hmac::Key) {
    for incoming in listener.incoming() {
        let mut stream = match incoming {
            Ok(stream) => stream,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        if stream.set_write_timeout(Some(READ_TIMEOUT)).is_err() {
            continue;
        }
        let reader = DeadlineReader {
            stream: &mut stream,
            deadline: Instant::now() + READ_TIMEOUT,
        };
        let status = handle_request(reader, source, key).unwrap_or_else(|status| status);
        let _ = write!(stream, "HTTP/1.1 {status}\r\nConnection: close\r\n\r\n");
    }
}

type HttpResult<T> = Result<T, &'static str>;
const BAD_REQUEST: &str = "400 Bad Request";
const FORBIDDEN: &str = "403 Forbidden";
const NO_CONTENT: &str = "204 No Content";
const HEADERS_TOO_LARGE: &str = "431 Request Header Fields Too Large";

fn read_error(err: io::Error) -> &'static str {
    if matches!(
        err.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ) {
        "408 Request Timeout"
    } else {
        BAD_REQUEST
    }
}

fn header<'a>(headers: &[httparse::Header<'a>], name: &str) -> HttpResult<Option<&'a [u8]>> {
    let mut matches = headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case(name));
    let value = matches.next().map(|header| header.value);
    if matches.next().is_some() {
        return Err(BAD_REQUEST);
    }
    Ok(value)
}

fn handle_request(read: impl Read, source: &Source, key: &hmac::Key) -> HttpResult<&'static str> {
    let mut read = BufReader::new(read);
    let mut raw_headers = Vec::new();
    let mut limited = (&mut read).take(MAX_HEADERS as u64);
    loop {
        let start = raw_headers.len();
        limited
            .read_until(b'\n', &mut raw_headers)
            .map_err(read_error)?;
        let line = &raw_headers[start..];
        if line == b"\r\n" {
            break;
        }
        if !line.ends_with(b"\r\n") {
            return Err(if limited.limit() == 0 {
                HEADERS_TOO_LARGE
            } else {
                BAD_REQUEST
            });
        }
    }
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut request = httparse::Request::new(&mut headers);
    match request.parse(&raw_headers) {
        Ok(httparse::Status::Complete(end)) if end == raw_headers.len() => {}
        Err(httparse::Error::TooManyHeaders) => return Err(HEADERS_TOO_LARGE),
        _ => return Err(BAD_REQUEST),
    }
    if request.path != Some(ROUTE) {
        return Err("404 Not Found");
    }
    if request.method != Some("POST") {
        return Err("405 Method Not Allowed");
    }
    if header(request.headers, "Transfer-Encoding")?.is_some()
        || header(request.headers, "Content-Encoding")?.is_some()
    {
        return Err(BAD_REQUEST);
    }
    let length = header(request.headers, "Content-Length")?.ok_or("411 Length Required")?;
    if length.is_empty() || !length.iter().all(u8::is_ascii_digit) {
        return Err(BAD_REQUEST);
    }
    let length = std::str::from_utf8(length)
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|length| *length <= MAX_BODY)
        .ok_or("413 Content Too Large")?;
    let signature = header(request.headers, "X-Hub-Signature-256")?
        .and_then(decode_signature)
        .ok_or(FORBIDDEN)?;
    let event = header(request.headers, "X-GitHub-Event")?.ok_or(BAD_REQUEST)?;
    let mut body = vec![0; length];
    read.read_exact(&mut body).map_err(read_error)?;
    hmac::verify(key, &body, &signature).map_err(|_| FORBIDDEN)?;
    if event != b"workflow_job" {
        return Ok(NO_CONTENT); // Includes GitHub's initial ping; never publishes an event.
    }
    let payload: Value = serde_json::from_slice(&body).map_err(|_| BAD_REQUEST)?;
    let repo = payload
        .pointer("/repository/full_name")
        .and_then(Value::as_str)
        .ok_or(BAD_REQUEST)?;
    if !repo.eq_ignore_ascii_case(&source.repo) {
        return Err(FORBIDDEN);
    }
    if payload.get("action").and_then(Value::as_str) != Some("completed") {
        return Ok(NO_CONTENT);
    }
    let job = payload
        .get("workflow_job")
        .filter(|job| job.is_object())
        .ok_or(BAD_REQUEST)?;
    let qualified_repo = format!("github.com/{}", source.repo);
    if let Some(failure) = GithubJobFailure::from_workflow_job(&qualified_repo, job) {
        source.publish(failure);
    }
    Ok(NO_CONTENT)
}

fn decode_signature(raw: &[u8]) -> Option<[u8; 32]> {
    let text = raw.strip_prefix(b"sha256=")?;
    if text.len() != 64 {
        return None;
    }
    let mut signature = [0; 32];
    for (byte, pair) in signature.iter_mut().zip(text.as_chunks::<2>().0) {
        let hi = char::from(pair[0]).to_digit(16)?;
        let lo = char::from(pair[1]).to_digit(16)?;
        *byte = ((hi << 4) | lo) as u8;
    }
    Some(signature)
}

#[cfg(test)]
mod tests;
