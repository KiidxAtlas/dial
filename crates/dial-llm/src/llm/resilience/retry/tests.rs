use super::*;

fn at(headers: &[(&str, &str)], now: SystemTime) -> ServerHints {
    hints(
        |name| headers.iter().find(|(n, _)| *n == name).map(|(_, v)| *v),
        now,
    )
}

fn policy() -> Policy {
    Policy::new(
        &crate::config::types::RetryConfig::default(),
        Duration::from_millis(10),
    )
}

#[test]
fn default_budget_allows_a_full_retry_after_remote_idle_timeout() {
    let config = crate::config::types::Config::default();
    let idle = Duration::from_secs(config.remote_model_idle_timeout_secs);
    let policy = Policy::new(&config.retry, CONNECTION_RETRY);
    let Decision::Retry { delay, .. } = decide(&ErrorClass::Transient, None, 1, false, &policy)
    else {
        panic!("the first transient stall should be retryable");
    };
    assert!(
        policy
            .remaining(idle + delay)
            .is_some_and(|left| left >= idle),
        "the default budget must cover a remote idle timeout, backoff and another idle window"
    );
}

#[test]
fn elapsed_retry_budget_is_shared_by_all_attempts_and_can_be_disabled() {
    let config = crate::config::types::RetryConfig {
        max_elapsed_secs: 60,
        ..Default::default()
    };
    let policy = Policy::new(&config, Duration::ZERO);
    assert_eq!(
        policy.remaining(Duration::from_secs(0)),
        Some(Duration::from_secs(60))
    );
    assert_eq!(
        policy.remaining(Duration::from_secs(59)),
        Some(Duration::from_secs(1))
    );
    assert_eq!(
        policy.remaining(Duration::from_secs(61)),
        Some(Duration::ZERO)
    );
    let unlimited = crate::config::types::RetryConfig {
        max_elapsed_secs: 0,
        ..Default::default()
    };
    assert_eq!(
        Policy::new(&unlimited, Duration::ZERO).remaining(Duration::MAX),
        None
    );
}

#[test]
fn shared_cooldown_leaves_a_finite_whole_second_dispatch_budget() {
    let policy = policy();
    assert_eq!(
        policy
            .cooldown_timeout(Duration::ZERO, Duration::from_millis(1250), 5)
            .unwrap(),
        3
    );
    assert_eq!(
        policy
            .cooldown_timeout(Duration::ZERO, Duration::from_millis(148_900), 0)
            .unwrap(),
        1
    );
    let error = policy
        .cooldown_timeout(Duration::from_millis(250), Duration::from_secs(4), 5)
        .unwrap_err();
    assert!(matches!(
        super::super::errors::classify(&error),
        ErrorClass::RateLimited { .. }
    ));
}

#[test]
fn explicit_delay_headers_are_parsed() {
    let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    for (header, value, expected) in [
        ("retry-after", "4", 4.0),
        ("retry-after-ms", "250", 0.25),
        ("x-ratelimit-reset-ms", "1500", 1.5),
        ("x-ratelimit-reset", "7", 7.0),
        ("x-ratelimit-reset", "1800000030", 30.0),
        ("x-ratelimit-reset-ms", "1800000002000", 2.0),
    ] {
        assert_eq!(
            at(&[(header, value)], now).delay.unwrap().as_secs_f64(),
            expected,
            "{header}"
        );
    }
    assert_eq!(
        at(&[("retry-after", "Thu, 01 Jan 1970 00:00:01 GMT")], now).delay,
        None
    );
    assert_eq!(at(&[("retry-after", "0")], now).delay, None);
    assert_eq!(
        at(&[("retry-after", "2"), ("retry-after-ms", "5000")], now).delay,
        Some(Duration::from_secs(5))
    );
    assert_eq!(
        reset_date("1970-01-01T00:00:01Z"),
        Some(UNIX_EPOCH + Duration::from_secs(1))
    );
}

#[test]
fn window_reset_headers_never_become_the_retry_delay() {
    let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let hints = at(
        &[
            ("retry-after", "1"),
            ("x-ratelimit-reset-tokens", "6m0s"),
            ("anthropic-ratelimit-tokens-reset", "2027-01-15T08:00:00Z"),
        ],
        now,
    );
    assert_eq!(hints.delay, Some(Duration::from_secs(1)));
    assert!(
        hints
            .reset_at
            .is_some_and(|reset| reset >= now + Duration::from_secs(360))
    );
    let only_window = at(&[("x-ratelimit-reset-requests", "1m2s")], now);
    assert_eq!(only_window.delay, None);
    assert_eq!(only_window.reset_at, Some(now + Duration::from_secs(62)));
}

#[test]
fn bare_number_window_resets_are_relative_seconds_or_epoch_timestamps() {
    let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let relative = at(&[("x-ratelimit-reset-requests", "60")], now);
    assert_eq!(relative.delay, None);
    assert_eq!(relative.reset_at, Some(now + Duration::from_secs(60)));
    assert_eq!(
        at(&[("x-ratelimit-reset-tokens", "1.5")], now).reset_at,
        Some(now + Duration::from_millis(1500))
    );
    assert_eq!(
        at(&[("anthropic-ratelimit-tokens-reset", "1800000090")], now).reset_at,
        Some(now + Duration::from_secs(90))
    );
    assert_eq!(
        at(&[("x-ratelimit-reset-requests", "1800000005000")], now).reset_at,
        Some(now + Duration::from_secs(5))
    );
    assert_eq!(
        at(&[("x-ratelimit-reset-requests", "1700000000")], now).reset_at,
        None,
        "a past epoch is not a future reset"
    );
}

#[test]
fn overloaded_with_short_retry_after_and_long_window_reset_retries() {
    let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let hints = at(
        &[
            ("retry-after", "1"),
            ("anthropic-ratelimit-unified-reset", "1800003600"),
        ],
        now,
    );
    let class = ErrorClass::RateLimited {
        retry_after: hints.delay,
    };
    match decide(&class, hints.delay, 1, false, &policy()) {
        Decision::Retry { delay, .. } => {
            assert!(delay >= Duration::from_secs(1) && delay < Duration::from_secs(2))
        }
        other => panic!("529 with retry-after:1 must retry, got {other:?}"),
    }
}

#[test]
fn quota_exhaustion_fails_fast_unless_waiting_is_opted_in() {
    let reset = Some(SystemTime::now() + Duration::from_secs(30));
    let class = ErrorClass::QuotaExhausted { reset_at: reset };
    assert!(matches!(
        decide(&class, None, 1, false, &policy()),
        Decision::Stop(None)
    ));
    let mut waiting = policy();
    waiting.wait_for_quota_reset = true;
    assert!(
        matches!(decide(&class, None, 1, false, &waiting), Decision::Retry { delay, .. } if delay >= Duration::from_secs(29))
    );
    let longer_hint = Duration::from_secs(60);
    assert!(matches!(
        decide(&class, Some(longer_hint), 1, false, &waiting),
        Decision::Retry { delay, .. } if delay == longer_hint
    ));
    waiting.max_delay = Duration::from_secs(45);
    assert!(matches!(
        decide(&class, Some(longer_hint), 1, false, &waiting),
        Decision::Stop(Some(_))
    ));
    waiting.max_delay = Duration::from_secs(10);
    assert!(matches!(
        decide(&class, None, 1, false, &waiting),
        Decision::Stop(Some(_))
    ));
}

#[test]
fn attempts_and_delay_ceiling_bound_retries() {
    let policy = policy();
    assert!(matches!(
        decide(&ErrorClass::Transient, None, 1, false, &policy),
        Decision::Retry { .. }
    ));
    assert!(matches!(
        decide(
            &ErrorClass::Transient,
            None,
            policy.max_attempts,
            false,
            &policy
        ),
        Decision::Stop(Some(_))
    ));
    let long = Some(Duration::from_secs(301));
    assert!(matches!(
        decide(
            &ErrorClass::RateLimited { retry_after: long },
            long,
            1,
            false,
            &policy
        ),
        Decision::Stop(Some(_))
    ));
    assert!(matches!(
        decide(&ErrorClass::Fatal, None, 1, false, &policy),
        Decision::Stop(None)
    ));
    assert!(matches!(
        decide(&ErrorClass::ContextOverflow, None, 1, false, &policy),
        Decision::Stop(None)
    ));
    assert!(matches!(
        decide(&ErrorClass::Auth, None, 1, false, &policy),
        Decision::Stop(None)
    ));
}

#[test]
fn a_ready_fallback_shortens_only_the_failures_it_accepts() {
    use crate::config::types::FallbackOn;
    let failover = Policy::new(
        &crate::config::types::RetryConfig::default(),
        Duration::from_secs(300),
    )
    .with_failover(Some(FallbackOn::UsageLimit));
    let throttled = ErrorClass::RateLimited { retry_after: None };
    assert!(matches!(
        decide(&throttled, None, 1, false, &failover),
        Decision::Retry { delay, .. } if delay == Duration::from_secs(1)
    ));
    assert!(
        matches!(decide(&throttled, None, FAILOVER_ATTEMPTS, false, &failover), Decision::Stop(Some(why)) if why.contains("fallback"))
    );
    let long = Some(FAILOVER_MAX_WAIT + Duration::from_secs(1));
    assert!(
        matches!(decide(&throttled, long, 1, false, &failover), Decision::Stop(Some(why)) if why.contains("fallback")),
        "a long wait fails over instead"
    );
    // A failure the fallback does not take keeps every configured attempt.
    assert!(matches!(
        decide(&ErrorClass::Transient, None, FAILOVER_ATTEMPTS, false, &failover),
        Decision::Retry { delay, .. } if (Duration::from_secs(4)..=Duration::from_secs(5)).contains(&delay)
    ));
    assert_eq!(
        failover.attempts(&ErrorClass::Transient),
        failover.max_attempts
    );
    assert_eq!(failover.attempts(&throttled), FAILOVER_ATTEMPTS);
}

#[test]
fn automatic_retries_back_off_with_bounded_jitter_and_honor_short_hints() {
    let mut policy = Policy::new(
        &crate::config::types::RetryConfig::default(),
        Duration::from_secs(300),
    );
    for attempt in 1..=5 {
        let base = Duration::from_secs(2 << (attempt - 1));
        assert!(matches!(
            decide(&ErrorClass::Transient, None, attempt, false, &policy),
            Decision::Retry { delay, .. } if delay >= base && delay <= base.mul_f64(1.25)
        ));
    }
    // Unhinted doubling stops at the backoff cap even though max_delay allows 300 seconds.
    for attempt in 7..=9 {
        assert!(matches!(
            decide(&ErrorClass::Transient, None, attempt, false, &policy),
            Decision::Retry { delay, .. }
                if delay >= BACKOFF_CAP && delay <= BACKOFF_CAP.mul_f64(1.25)
        ));
    }
    for seconds in [1, 30, 300] {
        assert!(matches!(
            decide(&ErrorClass::Transient, Some(Duration::from_secs(seconds)), 1, false, &policy),
            Decision::Retry { delay, .. } if delay == Duration::from_secs(seconds)
        ));
    }
    policy.max_delay = Duration::from_secs(10);
    assert!(matches!(
        decide(&ErrorClass::Transient, None, 9, false, &policy),
        Decision::Retry { delay, .. } if delay == Duration::from_secs(10)
    ));
}

#[test]
fn manual_retry_only_releases_the_current_wait_and_cancellation_wins() {
    let control = RetryControl::default();
    let other = RetryControl::default();
    let interrupt = AtomicBool::new(false);
    assert!(!control.request_now(), "idle requests must not be queued");
    {
        let pending = control.begin_wait();
        assert!(!other.request_now(), "another request's wait is isolated");
        assert!(control.request_now());
        assert!(!control.request_now(), "do not queue multiple retries");
        pending.wait(Duration::from_secs(300), &interrupt).unwrap();
    }
    assert!(!control.request_now());
    {
        let pending = control.begin_wait();
        assert!(control.request_now(), "each wait needs its own command");
        interrupt.store(true, Ordering::SeqCst);
        assert!(pending.wait(Duration::from_secs(300), &interrupt).is_err());
    }
    assert!(!control.request_now(), "cancelled waits are cleared");
    drop(control.begin_wait());
    assert!(
        !control.request_now(),
        "early exits also clear the pending wait"
    );
}

#[test]
fn a_finished_wait_never_clears_a_newer_wait_on_the_same_control() {
    let control = RetryControl::default();
    let interrupt = AtomicBool::new(false);
    let stale = control.begin_wait();
    let current = control.begin_wait();
    drop(stale);
    assert!(
        control.request_now(),
        "the newer wait still accepts an immediate retry"
    );
    current.wait(Duration::from_secs(300), &interrupt).unwrap();
    drop(current);
    assert!(!control.request_now());
}

#[test]
fn x_should_retry_is_read_as_an_explicit_verdict() {
    let now = SystemTime::now();
    assert_eq!(
        at(&[("x-should-retry", "false")], now).should_retry,
        Some(false)
    );
    assert_eq!(
        at(&[("x-should-retry", " TRUE ")], now).should_retry,
        Some(true)
    );
    assert_eq!(at(&[("x-should-retry", "maybe")], now).should_retry, None);
    assert_eq!(at(&[], now).should_retry, None);
}
