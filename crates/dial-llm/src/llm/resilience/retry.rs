//! Bounded provider retries for transient requests, throttles and explicitly incomplete streams.
//!
//! Only explicit "wait this long" headers are honoured as a minimum delay (`retry-after`,
//! `retry-after-ms`, `x-ratelimit-reset`, `x-ratelimit-reset-ms`).
//! Rate-limit *window* headers (`x-ratelimit-reset-requests/-tokens`,
//! `anthropic-ratelimit-*-reset`) say when a bucket refills, not how long a throttled request
//! must wait, so they are recorded only as a quota reset time and never force a wait.
use super::errors::ErrorClass;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hash, RandomState};
use std::sync::{
    Arc, LazyLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A request-local handle for explicitly skipping a pending provider retry wait.
/// Commands issued during inference or after the wait ends never affect a later retry.
#[derive(Debug, Clone, Default)]
pub struct RetryControl {
    state: Arc<parking_lot::Mutex<WaitSlot>>,
}

/// The control's current wait. `generation` identifies which [`PendingWait`] owns `state`, so a
/// finished wait can never clear or consume a newer one.
#[derive(Debug, Default)]
struct WaitSlot {
    state: WaitState,
    generation: u64,
}

#[derive(Debug, Default, PartialEq, Eq)]
enum WaitState {
    #[default]
    Idle,
    Waiting,
    Requested,
}

impl RetryControl {
    /// Release the current wait, including a server-requested delay. Returns false if there is
    /// no pending wait or an immediate retry has already been requested.
    pub fn request_now(&self) -> bool {
        let mut slot = self.state.lock();
        if slot.state != WaitState::Waiting {
            return false;
        }
        slot.state = WaitState::Requested;
        true
    }

    pub(crate) fn begin_wait(&self) -> PendingWait {
        let mut slot = self.state.lock();
        slot.generation = slot.generation.wrapping_add(1);
        slot.state = WaitState::Waiting;
        PendingWait {
            control: self.clone(),
            generation: slot.generation,
        }
    }
}

pub(crate) struct PendingWait {
    control: RetryControl,
    generation: u64,
}

impl PendingWait {
    pub(crate) fn wait(
        &self,
        delay: Duration,
        interrupt: &AtomicBool,
    ) -> Result<(), super::Interrupted> {
        let start = Instant::now();
        loop {
            if interrupt.load(Ordering::SeqCst) {
                return Err(super::Interrupted);
            }
            if self.requested() || start.elapsed() >= delay {
                return Ok(());
            }
            std::thread::sleep(
                delay
                    .saturating_sub(start.elapsed())
                    .min(Duration::from_millis(50)),
            );
        }
    }

    pub(in crate::llm) fn requested(&self) -> bool {
        let slot = self.control.state.lock();
        slot.generation == self.generation && slot.state == WaitState::Requested
    }
}

impl Drop for PendingWait {
    fn drop(&mut self) {
        let mut slot = self.control.state.lock();
        if slot.generation == self.generation {
            slot.state = WaitState::Idle;
        }
    }
}

/// Attempts on one model, including the first, before a failure a configured fallback accepts
/// moves the request on to that fallback instead of waiting out further retries.
pub(crate) const FAILOVER_ATTEMPTS: usize = 2;
/// Longest wait before a retry while a fallback is ready; a longer one fails over instead.
pub(crate) const FAILOVER_MAX_WAIT: Duration = Duration::from_secs(10);
/// Keep a ready fallback's brief first retry independent of the ordinary automatic interval.
const FAILOVER_INTERVAL: Duration = Duration::from_secs(1);
/// Base automatic retry interval; subsequent retries grow exponentially with bounded jitter.
pub(crate) const CONNECTION_RETRY: Duration = Duration::from_secs(2);
/// Unhinted exponential backoff never waits longer than this per attempt. `retry.max_delay_secs`
/// still bounds server hints and quota waits, which can legitimately be longer.
pub(crate) const BACKOFF_CAP: Duration = Duration::from_secs(60);

/// Process-local throttle deadlines for the same wire, endpoint, model and credential. The
/// random, process-local fingerprint keeps URLs and auth out of shared state and diagnostics.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::llm) struct CooldownRoute(u64);

static ROUTE_COOLDOWNS: LazyLock<parking_lot::Mutex<HashMap<CooldownRoute, Cooldown>>> =
    LazyLock::new(Default::default);

// Keep a relative deadline so even a very long explicit delay needn't fit in an Instant.
struct Cooldown {
    observed: Instant,
    delay: Duration,
}

impl Cooldown {
    fn remaining(&self, now: Instant) -> Duration {
        self.delay
            .saturating_sub(now.saturating_duration_since(self.observed))
    }
}

impl CooldownRoute {
    pub(in crate::llm) fn new(route: impl Hash) -> Self {
        static HASHER: LazyLock<RandomState> = LazyLock::new(RandomState::new);
        Self(HASHER.hash_one(route))
    }

    pub(in crate::llm) fn record(self, delay: Duration) {
        if delay.is_zero() {
            return;
        }
        let mut routes = ROUTE_COOLDOWNS.lock();
        let observed = Instant::now();
        routes.retain(|_, deadline| !deadline.remaining(observed).is_zero());
        let cooldown = Cooldown { observed, delay };
        routes
            .entry(self)
            .and_modify(|deadline| {
                if deadline.remaining(observed) < delay {
                    *deadline = Cooldown { observed, delay };
                }
            })
            .or_insert(cooldown);
    }

    pub(in crate::llm) fn remaining(self) -> Option<Duration> {
        let routes = ROUTE_COOLDOWNS.lock();
        routes
            .get(&self)
            .map(|deadline| deadline.remaining(Instant::now()))
            .filter(|left| !left.is_zero())
    }
}

/// Server timing hints from one non-2xx response.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ServerHints {
    /// Explicit minimum wait before retrying this request.
    pub(crate) delay: Option<Duration>,
    /// When the provider says its rate-limit or quota window refills.
    pub(crate) reset_at: Option<SystemTime>,
    /// The provider's explicit verdict on retrying this request (`x-should-retry`). `Some(false)`
    /// means the same request must not be resent; another credential or model still may be tried.
    pub(crate) should_retry: Option<bool>,
}

/// Read the explicit retry delay and the quota-window reset time from response headers.
pub(crate) fn server_delay(headers: &ureq::http::HeaderMap) -> ServerHints {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    hints(header, SystemTime::now())
}

impl From<Option<Duration>> for ServerHints {
    fn from(delay: Option<Duration>) -> Self {
        Self {
            delay,
            reset_at: None,
            should_retry: None,
        }
    }
}

/// Google RPC `RetryInfo.retryDelay` ("37s", "1.5s") carried in an error body, used when no
/// retry header was sent (Gemini 429/503).
pub(crate) fn body_delay(body: &[u8]) -> Option<Duration> {
    let text = std::str::from_utf8(body).ok()?;
    let at = text.find("\"retryDelay\"")?;
    let rest = text[at + "\"retryDelay\"".len()..]
        .trim_start()
        .strip_prefix(':')?
        .trim_start();
    let value = rest.strip_prefix('"')?.split('"').next()?;
    duration_text(value).filter(|delay| !delay.is_zero())
}

fn hints<'a>(header: impl Fn(&str) -> Option<&'a str>, now: SystemTime) -> ServerHints {
    let delay = [
        header("retry-after-ms")
            .and_then(number)
            .filter(|ms| *ms > 0.0)
            .map(|ms| Duration::from_secs_f64(ms / 1000.0)),
        header("retry-after").and_then(|value| retry_after(value, now)),
        header("x-ratelimit-reset-ms").and_then(|value| reset_value(value, true, now)),
        header("x-ratelimit-reset").and_then(|value| reset_value(value, false, now)),
    ]
    .into_iter()
    .flatten()
    .max();
    let reset_at = [
        "anthropic-ratelimit-unified-reset",
        "anthropic-ratelimit-requests-reset",
        "anthropic-ratelimit-tokens-reset",
        "anthropic-ratelimit-input-tokens-reset",
        "anthropic-ratelimit-output-tokens-reset",
        "x-ratelimit-reset-requests",
        "x-ratelimit-reset-tokens",
        "x-codex-primary-reset-after-seconds",
        "x-codex-secondary-reset-after-seconds",
    ]
    .into_iter()
    .filter_map(|name| {
        let value = header(name)?;
        if name.ends_with("-after-seconds") {
            return number(value).and_then(|s| now.checked_add(Duration::from_secs_f64(s)));
        }
        number(value)
            .and_then(|n| reset_instant(n, false, now))
            .or_else(|| duration_text(value).and_then(|d| now.checked_add(d)))
            .or_else(|| reset_date(value))
    })
    .filter(|at| *at > now)
    .max();
    let should_retry = header("x-should-retry").and_then(|value| {
        match value.trim().to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    });
    ServerHints {
        delay,
        reset_at,
        should_retry,
    }
}

fn retry_after(value: &str, now: SystemTime) -> Option<Duration> {
    if let Some(seconds) = number(value) {
        return (seconds > 0.0).then(|| Duration::from_secs_f64(seconds));
    }
    httpdate::parse_http_date(value.trim())
        .ok()
        .and_then(|date| date.duration_since(now).ok())
        .filter(|delay| !delay.is_zero())
}

/// `x-ratelimit-reset[-ms]`: a delta, or an epoch timestamp in seconds/milliseconds.
fn reset_value(value: &str, millis: bool, now: SystemTime) -> Option<Duration> {
    let n = number(value).filter(|n| *n > 0.0)?;
    reset_instant(n, millis, now)?
        .duration_since(now)
        .ok()
        .filter(|delay| !delay.is_zero())
}

/// A bare reset number: an epoch timestamp in milliseconds or seconds when it is that large,
/// otherwise a delta from `now` in seconds (milliseconds when `millis`).
fn reset_instant(n: f64, millis: bool, now: SystemTime) -> Option<SystemTime> {
    if n > 1e12 {
        UNIX_EPOCH.checked_add(Duration::from_secs_f64(n / 1000.0))
    } else if n > 1e9 {
        UNIX_EPOCH.checked_add(Duration::from_secs_f64(n))
    } else {
        now.checked_add(Duration::from_secs_f64(if millis { n / 1000.0 } else { n }))
    }
}

fn number(value: &str) -> Option<f64> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n >= 0.0 && *n <= 1e15)
}

fn duration_text(mut value: &str) -> Option<Duration> {
    value = value.trim();
    if value.is_empty() || value.starts_with(|c: char| !c.is_ascii_digit()) {
        return None;
    }
    let mut seconds = 0.0;
    while !value.is_empty() {
        let at = value.find(|c: char| !c.is_ascii_digit() && c != '.')?;
        let n = number(&value[..at])?;
        value = &value[at..];
        let (unit, factor) = [("ms", 0.001), ("s", 1.0), ("m", 60.0), ("h", 3600.0)]
            .into_iter()
            .find(|(unit, _)| value.starts_with(unit))?;
        seconds += n * factor;
        value = &value[unit.len()..];
    }
    (seconds.is_finite() && seconds < 1e15).then(|| Duration::from_secs_f64(seconds))
}

/// A UTC RFC3339 reset timestamp; bare numbers are handled by [`reset_instant`].
fn reset_date(value: &str) -> Option<SystemTime> {
    // Anthropic emits UTC RFC3339 reset timestamps, optionally with fractional seconds.
    let value = value.trim().strip_suffix('Z')?;
    let whole = value.split('.').next()?;
    if whole.len() != 19 {
        return None;
    }
    let seconds = crate::platform::time::parse_utc(whole)?;
    (seconds >= 0).then(|| UNIX_EPOCH + Duration::from_secs(seconds as u64))
}

/// Retry limits for one model request (`[retry]`).
#[derive(Debug, Clone)]
pub(crate) struct Policy {
    pub(crate) max_attempts: usize,
    pub(crate) max_delay: Duration,
    pub(crate) max_elapsed: Option<Duration>,
    pub(crate) wait_for_quota_reset: bool,
    pub(crate) rotate_accounts: bool,
    /// Initial automatic retry interval, capped at two seconds and bounded by `max_delay`.
    pub(crate) backoff: Duration,
    /// A fallback model is ready for failures of this class (`retry.fallback_on`): such failures
    /// are retried briefly here, then handed to the caller to fail over.
    pub(crate) failover: Option<crate::config::types::FallbackOn>,
}

impl Policy {
    pub(crate) fn new(config: &crate::config::types::RetryConfig, backoff: Duration) -> Self {
        Self {
            max_attempts: config.max_attempts.clamp(1, 50) as usize,
            max_delay: Duration::from_secs(config.max_delay_secs.clamp(1, 3600)),
            max_elapsed: (config.max_elapsed_secs != 0)
                .then(|| Duration::from_secs(config.max_elapsed_secs)),
            wait_for_quota_reset: config.wait_for_quota_reset,
            rotate_accounts: config.rotate_accounts,
            backoff,
            failover: None,
        }
    }

    pub(crate) fn with_failover(
        mut self,
        failover: Option<crate::config::types::FallbackOn>,
    ) -> Self {
        self.failover = failover;
        self
    }

    pub(crate) fn remaining(&self, elapsed: Duration) -> Option<Duration> {
        self.max_elapsed.map(|limit| limit.saturating_sub(elapsed))
    }

    /// Whether a ready fallback takes over failures of `class` after a brief retry.
    fn fails_over(&self, class: &ErrorClass) -> bool {
        self.failover
            .is_some_and(|on| crate::llm::fallback::fallback_applies(class, on))
    }

    pub(in crate::llm) fn cooldown_timeout(
        &self,
        delay: Duration,
        elapsed: Duration,
        timeout_secs: u64,
    ) -> anyhow::Result<u64> {
        use super::errors::Classified;
        let class = ErrorClass::RateLimited {
            retry_after: Some(delay),
        };
        let retry_left = self
            .remaining(elapsed)
            .map(|left| left.saturating_sub(delay));
        let request_left = (timeout_secs != 0).then(|| {
            Duration::from_secs(timeout_secs)
                .saturating_sub(elapsed)
                .saturating_sub(delay)
        });
        // A finite transport timeout is expressed in whole seconds (zero means unlimited).
        let exhausted = |left: Duration| left.as_secs() == 0;
        let message = if self.fails_over(&class) && delay > FAILOVER_MAX_WAIT {
            "provider route is cooling down; moving to the configured fallback model instead"
        } else if delay > self.max_delay {
            "provider route cooldown exceeds retry.max_delay_secs; the request was not sent"
        } else if retry_left.is_some_and(exhausted) {
            "provider route cooldown exceeds the remaining elapsed-time budget; the request was not sent"
        } else if request_left.is_some_and(exhausted) {
            "provider route cooldown exceeds the remaining request timeout; the request was not sent"
        } else {
            return Ok(retry_left
                .into_iter()
                .chain(request_left)
                .min()
                .map_or(0, |left| left.as_secs()));
        };
        Err(Classified::new(class, message).into())
    }

    fn initial_interval(&self, class: &ErrorClass) -> Duration {
        let cap = if self.fails_over(class) {
            FAILOVER_INTERVAL
        } else {
            CONNECTION_RETRY
        };
        self.backoff.min(cap).min(self.max_delay)
    }

    pub(in crate::llm) fn throttle_cooldown(
        &self,
        class: &ErrorClass,
        hinted: Option<Duration>,
    ) -> Option<Duration> {
        match class {
            ErrorClass::RateLimited { retry_after } => Some(
                hinted
                    .max(*retry_after)
                    .unwrap_or_else(|| self.initial_interval(class)),
            ),
            _ => None,
        }
    }

    /// Attempts allowed for a request failing with `class`, including the first.
    pub(crate) fn attempts(&self, class: &ErrorClass) -> usize {
        if self.fails_over(class) {
            self.max_attempts.min(FAILOVER_ATTEMPTS)
        } else {
            self.max_attempts
        }
    }
}

/// What the retry loop should do after a failed attempt.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Decision {
    Retry {
        delay: Duration,
        reason: &'static str,
        delay_source: &'static str,
    },
    /// Give up; the text explains why for the error context.
    Stop(Option<String>),
}

/// Decide whether attempt `attempt` (1-based) that failed with `class` is retried, and after how long.
/// `hinted` is the server's explicit minimum delay; it is never shortened, and a hint beyond
/// `max_delay` ends the request rather than waiting longer than the operator allowed.
/// Automatic retries back off exponentially with up to 25% positive jitter. Explicit hints
/// replace the automatic delay; the connection argument is retained for caller compatibility.
pub(crate) fn decide(
    class: &ErrorClass,
    hinted: Option<Duration>,
    attempt: usize,
    _connection: bool,
    policy: &Policy,
) -> Decision {
    let (reason, minimum) = match class {
        ErrorClass::Transient => ("transient provider failure", hinted),
        ErrorClass::RateLimited { retry_after } => ("rate limited", hinted.max(*retry_after)),
        ErrorClass::QuotaExhausted { reset_at } if policy.wait_for_quota_reset => {
            let until_reset = reset_at.and_then(|at| at.duration_since(SystemTime::now()).ok());
            match until_reset.max(hinted) {
                Some(wait) if wait <= policy.max_delay => {
                    ("usage quota exhausted; waiting for its reset", Some(wait))
                }
                Some(wait) => {
                    return Decision::Stop(Some(format!(
                        "usage quota retry requires {}s, beyond retry.max_delay_secs ({}s)",
                        wait.as_secs(),
                        policy.max_delay.as_secs()
                    )));
                }
                None => {
                    return Decision::Stop(Some(
                        "usage quota exhausted and the provider gave no reset time".into(),
                    ));
                }
            }
        }
        _ => return Decision::Stop(None),
    };
    let failing_over = policy.fails_over(class);
    if attempt >= policy.attempts(class) {
        return Decision::Stop(Some(if failing_over {
            format!(
                "provider request failed after {attempt} attempts; moving to the configured fallback model"
            )
        } else {
            format!(
                "provider request failed after {attempt} attempts; the turn is paused. Say \"continue\" to retry"
            )
        }));
    }
    let initial_interval = policy.initial_interval(class);
    let interval = if failing_over {
        initial_interval
    } else {
        initial_interval
            .saturating_mul(1u32 << attempt.saturating_sub(1).min(10))
            .min(BACKOFF_CAP)
            .min(policy.max_delay)
    };
    // Explicit hints replace the automatic interval, rather than being inflated by it.
    // Unhinted retries use bounded exponential backoff with independent positive jitter.
    let delay = minimum.unwrap_or_else(|| {
        if failing_over || interval < Duration::from_millis(100) {
            interval
        } else {
            let jitter = interval.mul_f64(rand::random::<f64>() * 0.25);
            interval.saturating_add(jitter).min(policy.max_delay)
        }
    });
    if failing_over && delay > FAILOVER_MAX_WAIT {
        return Decision::Stop(Some(format!(
            "provider asked to wait {:.0}s; moving to the configured fallback model instead",
            delay.as_secs_f64()
        )));
    }
    if delay > policy.max_delay {
        return Decision::Stop(Some(format!(
            "provider asked to wait {:.0}s, beyond retry.max_delay_secs ({}s)",
            delay.as_secs_f64(),
            policy.max_delay.as_secs()
        )));
    }
    Decision::Retry {
        delay,
        reason,
        delay_source: if minimum.is_some() {
            "provider hint"
        } else {
            "automatic backoff"
        },
    }
}

#[cfg(test)]
mod tests;
