//! The guarded HTTP client behind both web tools.
//!
//! * http/https only, no credentials in the URL, no proxy (a proxy would resolve the name itself and
//!   bypass [`GuardedResolver`]).
//! * Redirects are followed manually, at most [`MAX_REDIRECTS`], and each hop is re-validated and
//!   re-resolved through the guard. A bearer token is only sent to the origin it was meant for.
//! * One overall deadline across all hops, and a cap on how much of the body is read.

use super::guard::GuardedResolver;
use crate::config::types::DEFAULT_WEB_TIMEOUT_SECS;
#[cfg(test)]
use dial_llm::url::MAX_URL_LEN;
use dial_llm::url::has_scheme;
pub use dial_llm::url::{parse_url, percent_encode};
use std::collections::HashSet;
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use ureq::Error;
use ureq::http::Uri;
use ureq::unversioned::transport::DefaultConnector;

pub const MAX_REDIRECTS: usize = 5;
pub const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
/// How often a blocked request re-checks the interrupt flag.
const INTERRUPT_POLL: Duration = Duration::from_millis(50);
pub const USER_AGENT: &str = concat!(
    "dial-agent/",
    env!("CARGO_PKG_VERSION"),
    " (coding agent; web tools)"
);

pub struct Response {
    /// The URL that finally answered, after redirects.
    pub url: String,
    pub status: u16,
    pub retry_after: Option<Duration>,
    /// Media type without parameters, lowercased.
    pub media_type: Option<String>,
    pub charset: Option<String>,
    pub body: Vec<u8>,
    /// The body was cut at the per-response or shared discovery byte cap.
    pub truncated: bool,
}

impl Response {
    pub(super) fn status_error(&self) -> String {
        let retry = self.retry_after.map_or_else(String::new, |delay| {
            format!("; Retry-After: {} seconds", delay.as_secs())
        });
        format!("HTTP {}{retry} from {}", self.status, self.url)
    }
}

// A read uses one dedicated client. Any hop (including discovery) may veto reuse.
fn reuse_seconds(headers: &ureq::http::HeaderMap) -> u64 {
    if headers.contains_key("set-cookie") || headers.contains_key("expires") {
        return 0;
    }
    let mut ttl: u64 = 120;
    for value in headers.get_all("cache-control") {
        let Ok(value) = value.to_str() else { return 0 };
        for directive in value.split(',') {
            let (name, value) = directive.split_once('=').unwrap_or((directive, ""));
            match name.trim().to_ascii_lowercase().as_str() {
                "no-store" | "no-cache" | "private" => return 0,
                "max-age" => ttl = ttl.min(value.trim().trim_matches('"').parse().unwrap_or(0)),
                _ => {}
            }
        }
    }
    ttl.saturating_sub(
        headers
            .get("age")
            .and_then(|v| v.to_str().ok()?.parse().ok())
            .unwrap_or(0),
    )
}

/// One budget shared by all optional HTML discovery, including redirects and network readers.
struct Discovery {
    deadline: Instant,
    remaining: Mutex<DiscoveryRemaining>,
}

struct DiscoveryRemaining {
    requests: usize,
    bytes: usize,
    seen: HashSet<(String, String)>,
}

/// One running tool operation on a [`Client`]; see [`Client::begin_operation`].
pub struct Operation<'a> {
    client: &'a Client,
}

impl Drop for Operation<'_> {
    fn drop(&mut self) {
        let mut running = self
            .client
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *running = running.saturating_sub(1);
    }
}

pub struct Client {
    agent: ureq::Agent,
    interrupt: Arc<AtomicBool>,
    /// Tool calls running on this client. The interrupt flag is cleared only when the first one
    /// starts, so a sibling call starting mid-batch cannot clear a Stop meant for the others.
    in_flight: Arc<Mutex<usize>>,
    /// Job-owned cancellation is never cleared when an operation starts.
    external_cancel: Option<Arc<AtomicBool>>,
    /// Total seconds one request may take, set from `web.timeout_secs` at each tool call.
    timeout_secs: AtomicU64,
    discovery: Option<Arc<Discovery>>,
    reuse_secs: Arc<AtomicU64>,
}

impl Client {
    pub fn new() -> Self {
        Self::with_resolver(GuardedResolver::new())
    }

    pub(super) fn with_cancel(cancel: Arc<AtomicBool>) -> Self {
        Self {
            external_cancel: Some(cancel),
            ..Self::new()
        }
    }

    #[cfg(test)]
    pub fn allowing_loopback() -> Self {
        Self::with_resolver(GuardedResolver::allowing_loopback())
    }

    fn with_resolver(resolver: GuardedResolver) -> Self {
        let config = ureq::Agent::config_builder()
            .user_agent(USER_AGENT)
            .http_status_as_error(false)
            .max_redirects(0)
            .proxy(None)
            .build();
        Self {
            agent: ureq::Agent::with_parts(config, DefaultConnector::new(), resolver),
            interrupt: Arc::new(AtomicBool::new(false)),
            in_flight: Arc::new(Mutex::new(0)),
            external_cancel: None,
            timeout_secs: AtomicU64::new(DEFAULT_WEB_TIMEOUT_SECS),
            discovery: None,
            reuse_secs: Arc::new(AtomicU64::new(120)),
        }
    }

    pub(super) fn reuse_for(&self) -> Duration {
        Duration::from_secs(self.reuse_secs.load(Ordering::Acquire))
    }

    /// Bound later requests to `secs` seconds in total (`web.timeout_secs`).
    pub fn set_timeout_secs(&self, secs: u64) {
        self.timeout_secs.store(secs, Ordering::Release);
    }

    /// Abort in-flight and future requests until the next operation starts on an idle client.
    pub fn interrupt(&self) {
        self.interrupt.store(true, Ordering::Release);
    }

    /// Start one tool operation. A previous [`interrupt`](Self::interrupt) is cleared only when no
    /// other operation is in flight: concurrent `web_fetch`/`web_search` calls share this client,
    /// and a Stop must reach every running sibling rather than be cleared by the next one to start.
    /// Job-owned cancellation is never cleared.
    pub fn begin_operation(&self) -> Operation<'_> {
        let mut running = self
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *running == 0 {
            self.interrupt.store(false, Ordering::Release);
        }
        *running += 1;
        Operation { client: self }
    }

    pub fn is_interrupted(&self) -> bool {
        self.interrupt.load(Ordering::Acquire)
            || self
                .external_cancel
                .as_ref()
                .is_some_and(|cancel| cancel.load(Ordering::Acquire))
    }

    /// Share cancellation and transport, but scope HTTP cache vetoes to one search.
    pub(super) fn for_search(&self) -> Self {
        self.scoped(Arc::new(AtomicU64::new(120)))
    }

    fn scoped(&self, reuse_secs: Arc<AtomicU64>) -> Self {
        Self {
            agent: self.agent.clone(),
            interrupt: self.interrupt.clone(),
            in_flight: self.in_flight.clone(),
            external_cancel: self.external_cancel.clone(),
            timeout_secs: AtomicU64::new(self.timeout_secs.load(Ordering::Acquire)),
            reuse_secs,
            discovery: None,
        }
    }

    /// A scoped client for optional discovery; ordinary fetches and document downloads keep their
    /// independent limits. Every consumer of this clone shares the same ten-second (or configured
    /// shorter) deadline, twelve HTTP hops and four MiB body budget.
    pub(super) fn for_discovery(&self) -> Self {
        let timeout = self.remaining_timeout().min(Duration::from_secs(10));
        Self {
            discovery: Some(Arc::new(Discovery {
                deadline: Instant::now() + timeout,
                remaining: Mutex::new(DiscoveryRemaining {
                    requests: 12,
                    bytes: 4 * 1024 * 1024,
                    seen: HashSet::new(),
                }),
            })),
            ..self.scoped(self.reuse_secs.clone())
        }
    }

    pub(super) fn remaining_timeout(&self) -> Duration {
        let configured = Duration::from_secs(self.timeout_secs.load(Ordering::Acquire));
        self.discovery.as_ref().map_or(configured, |budget| {
            configured.min(budget.deadline.saturating_duration_since(Instant::now()))
        })
    }

    /// GET `url`. `bearer` is attached only to requests to the origin of `url`.
    pub fn get(&self, url: &str, accept: &str, bearer: Option<&str>) -> Result<Response, String> {
        let authorization = bearer.map(|token| format!("Bearer {token}"));
        let headers: Vec<(&str, &str)> = authorization
            .as_deref()
            .map(|value| ("Authorization", value))
            .into_iter()
            .collect();
        self.send(url, accept, &headers, None)
    }

    /// GET (or POST when `post` carries `(content_type, body)`) through the guard. `headers` (API
    /// keys included) are attached only to requests to the origin of `url`, never to a redirect
    /// target elsewhere. 307/308 keep the method and body; other redirects continue as GET.
    pub fn send(
        &self,
        url: &str,
        accept: &str,
        headers: &[(&str, &str)],
        post: Option<(&str, &[u8])>,
    ) -> Result<Response, String> {
        self.send_limited(url, accept, headers, post, MAX_BODY_BYTES)
    }

    /// [`send`](Self::send) with a caller-chosen body cap (documents exceed [`MAX_BODY_BYTES`]).
    /// Same guard, redirects, header scoping, and deadline; `truncated` reports a cut at `limit`.
    /// The request runs on a worker thread so [`interrupt`](Self::interrupt) returns within
    /// [`INTERRUPT_POLL`]; an abandoned request still ends at its own deadline.
    pub fn send_limited(
        &self,
        url: &str,
        accept: &str,
        headers: &[(&str, &str)],
        post: Option<(&str, &[u8])>,
        limit: usize,
    ) -> Result<Response, String> {
        self.send_limited_until(
            url,
            accept,
            headers,
            post,
            limit,
            self.external_cancel.as_deref().unwrap_or(&self.interrupt),
        )
    }

    /// [`send_limited`](Self::send_limited) that stops when `cancel` is set instead of this
    /// client's interrupt flag, so one-shot readers can own their cancellation.
    pub fn send_limited_until(
        &self,
        url: &str,
        accept: &str,
        headers: &[(&str, &str)],
        post: Option<(&str, &[u8])>,
        limit: usize,
        cancel: &AtomicBool,
    ) -> Result<Response, String> {
        let agent = self.agent.clone();
        let timeout = self.remaining_timeout();
        if cancel.load(Ordering::Acquire) || self.is_interrupted() {
            return Err("web request cancelled".into());
        }
        if timeout.is_zero() {
            return Err("discovery deadline exhausted".into());
        }
        let discovery = self.discovery.clone();
        let reuse_secs = self.reuse_secs.clone();
        let deadline = discovery
            .as_ref()
            .map_or(Instant::now() + timeout, |budget| budget.deadline);
        let url = url.to_owned();
        let accept = accept.to_owned();
        let headers: Vec<(String, String)> = headers
            .iter()
            .map(|&(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        let post = post.map(|(content_type, body)| (content_type.to_owned(), body.to_vec()));
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let headers: Vec<(&str, &str)> = headers
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str()))
                .collect();
            let post = post
                .as_ref()
                .map(|(content_type, body)| (content_type.as_str(), body.as_slice()));
            let _ = tx.send(Self::send_hops(
                &agent,
                &url,
                &accept,
                &headers,
                post,
                limit,
                (timeout, discovery.as_deref(), &reuse_secs),
            ));
        });
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("request timed out".into());
            }
            match rx.recv_timeout(INTERRUPT_POLL.min(remaining)) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Timeout) => {
                    if cancel.load(Ordering::Acquire) || self.is_interrupted() {
                        return Err("web request cancelled".into());
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return Err("web request failed".into()),
            }
        }
    }

    fn send_hops(
        agent: &ureq::Agent,
        url: &str,
        accept: &str,
        headers: &[(&str, &str)],
        mut post: Option<(&str, &[u8])>,
        limit: usize,
        bounds: (Duration, Option<&Discovery>, &AtomicU64),
    ) -> Result<Response, String> {
        let (timeout, discovery, reuse_secs) = bounds;
        let deadline = discovery.map_or(Instant::now() + timeout, |budget| budget.deadline);
        let first = parse_url(url)?;
        let mut current = first.clone();
        for _ in 0..=MAX_REDIRECTS {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("request timed out".into());
            }
            if let Some(budget) = discovery {
                let mut left = budget
                    .remaining
                    .lock()
                    .expect("discovery budget lock poisoned");
                if left.requests == 0 || left.bytes == 0 {
                    return Err("discovery budget exhausted".into());
                }
                if !left.seen.insert((current.to_string(), accept.to_owned())) {
                    return Err("duplicate discovery request".into());
                }
                left.requests -= 1;
            }
            let same_origin = origin(&current) == origin(&first);
            let sent = match post {
                None => {
                    let mut request = agent
                        .get(current.to_string())
                        .config()
                        .timeout_global(Some(remaining))
                        .build()
                        .header("Accept", accept);
                    for &(name, value) in headers.iter().filter(|_| same_origin) {
                        request = request.header(name, value);
                    }
                    request.call()
                }
                Some((content_type, body)) => {
                    let mut request = agent
                        .post(current.to_string())
                        .config()
                        .timeout_global(Some(remaining))
                        .build()
                        .header("Accept", accept)
                        .header("Content-Type", content_type);
                    for &(name, value) in headers.iter().filter(|_| same_origin) {
                        request = request.header(name, value);
                    }
                    request.send(body)
                }
            };
            let mut response = sent.map_err(describe)?;
            let status = response.status().as_u16();
            reuse_secs.fetch_min(reuse_seconds(response.headers()), Ordering::AcqRel);
            let retry_after = response.headers().get("retry-after").map(|value| {
                let value = value.to_str().unwrap_or_default().trim();
                if let Ok(seconds) = value.parse() {
                    return Duration::from_secs(seconds);
                }
                httpdate::parse_http_date(value).map_or(Duration::from_secs(60), |date| {
                    let remaining = date
                        .duration_since(std::time::SystemTime::now())
                        .unwrap_or_default();
                    Duration::from_secs(
                        remaining.as_secs() + u64::from(remaining.subsec_nanos() > 0),
                    )
                })
            });
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let location = response
                    .headers()
                    .get("location")
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(|| format!("HTTP {status} redirect without a Location header"))?;
                let next = resolve_url(&current.to_string(), location)
                    .ok_or_else(|| "redirect to an invalid URL".to_string())?;
                current = parse_url(&next).map_err(|error| format!("redirect refused: {error}"))?;
                if !matches!(status, 307 | 308) {
                    post = None;
                }
                continue;
            }
            let content_type = response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let (media_type, charset) = split_content_type(content_type.as_deref());
            // Reserve before reading so failures and abandoned workers cannot escape the aggregate
            // cap. Successful short reads refund unused capacity; failed reads spend the reservation.
            let wanted = limit.saturating_add(1);
            let allowance = discovery.map_or(wanted, |budget| {
                let mut left = budget
                    .remaining
                    .lock()
                    .expect("discovery budget lock poisoned");
                let allowance = wanted.min(left.bytes);
                left.bytes -= allowance;
                allowance
            });
            if allowance == 0 {
                return Err("discovery byte budget exhausted".into());
            }
            let mut body = Vec::new();
            response
                .body_mut()
                .as_reader()
                .take(allowance as u64)
                .read_to_end(&mut body)
                .map_err(|error| format!("reading response body: {}", io_message(&error)))?;
            if let Some(budget) = discovery {
                budget
                    .remaining
                    .lock()
                    .expect("discovery budget lock poisoned")
                    .bytes += allowance - body.len();
            }
            let truncated = body.len() > limit || (allowance < wanted && body.len() == allowance);
            body.truncate(limit);
            return Ok(Response {
                url: current.to_string(),
                status,
                retry_after,
                media_type,
                charset,
                body,
                truncated,
            });
        }
        Err(format!("too many redirects (more than {MAX_REDIRECTS})"))
    }
}

fn origin(uri: &Uri) -> (Option<&str>, Option<&str>, Option<u16>) {
    let default_port = if uri.scheme_str() == Some("https") {
        443
    } else {
        80
    };
    (
        uri.scheme_str(),
        uri.host(),
        Some(uri.port_u16().unwrap_or(default_port)),
    )
}

fn split_content_type(header: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(header) = header else {
        return (None, None);
    };
    let mut parts = header.split(';');
    let media = parts
        .next()
        .map(|m| m.trim().to_ascii_lowercase())
        .filter(|m| !m.is_empty());
    let charset = parts.find_map(|param| {
        let (key, value) = param.split_once('=')?;
        key.trim()
            .eq_ignore_ascii_case("charset")
            .then(|| value.trim().trim_matches('"').to_ascii_lowercase())
    });
    (media, charset)
}

fn io_message(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => "request timed out".into(),
        _ => error.to_string(),
    }
}

fn describe(error: Error) -> String {
    match error {
        Error::Io(io) => io_message(&io),
        Error::Timeout(_) => "request timed out".into(),
        Error::HostNotFound => "host not found".into(),
        other => other.to_string(),
    }
}

/// Resolve `reference` (absolute, scheme-relative, absolute-path, query-only or relative) against
/// the absolute URL `base`. Fragments are dropped. `None` when `base` has no scheme and authority.
pub fn resolve_url(base: &str, reference: &str) -> Option<String> {
    let reference = reference.trim().split('#').next().unwrap_or("");
    if has_scheme(reference) {
        return Some(reference.to_owned());
    }
    let base: Uri = base.parse().ok()?;
    let (scheme, authority) = (base.scheme_str()?, base.authority()?);
    if let Some(rest) = reference.strip_prefix("//") {
        return Some(format!("{scheme}://{rest}"));
    }
    let (path, query) = match reference.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (reference, None),
    };
    let merged = if path.starts_with('/') {
        path.to_owned()
    } else if path.is_empty() {
        base.path().to_owned()
    } else {
        let dir = &base.path()[..base.path().rfind('/').map_or(0, |i| i + 1)];
        format!("{dir}{path}")
    };
    let query = match (query, path.is_empty()) {
        (Some(query), _) => Some(query),
        (None, true) => base.query(),
        (None, false) => None,
    };
    let mut url = format!("{scheme}://{authority}{}", normalize_path(&merged));
    if let Some(query) = query {
        url.push('?');
        url.push_str(query);
    }
    Some(url)
}

/// Remove `.` and `..` segments (RFC 3986 section 5.2.4), keeping a trailing slash.
fn normalize_path(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut segments = path.split('/').peekable();
    while let Some(segment) = segments.next() {
        match segment {
            "." => {}
            ".." => {
                out.pop();
            }
            other => out.push(other),
        }
        if matches!(segment, "." | "..") && segments.peek().is_none() {
            out.push("");
        }
    }
    if out.first() != Some(&"") {
        out.insert(0, "");
    }
    out.join("/")
}

pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (
            bytes[i],
            bytes.get(i + 1).copied().and_then(hex),
            bytes.get(i + 2).copied().and_then(hex),
        ) {
            (b'%', Some(hi), Some(lo)) => {
                out.push((hi * 16 + lo) as u8);
                i += 3;
            }
            (b'+', ..) => {
                out.push(b' ');
                i += 1;
            }
            (byte, ..) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests;
