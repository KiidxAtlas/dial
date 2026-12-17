use super::*;

fn reply(status: u16, body: &str) -> Response {
    Response {
        url: String::new(),
        status,
        retry_after: None,
        media_type: None,
        charset: None,
        body: body.as_bytes().to_vec(),
        truncated: false,
    }
}

#[test]
fn rejected_credentials_stay_local_until_rotated() {
    let state = Readiness::default();
    let provider = Some(Provider::Brave);
    let body = r#"{"error":{"code":"SUBSCRIPTION_TOKEN_INVALID","detail":"secret"}}"#;
    let error = state
        .exchange(provider, "old", "q", || Ok(reply(422, body)))
        .map(|_| ())
        .unwrap_err();
    assert!(error.contains("BRAVE_API_KEY") && !error.contains("secret"));
    let skipped = state
        .exchange(provider, "old", "changed", || {
            panic!("repeated invalid credential")
        })
        .map(|_| ())
        .unwrap_err();
    assert!(skipped.contains("422") && !skipped.contains("secret"));
    state
        .exchange(provider, "new", "changed", || Ok(reply(200, "")))
        .unwrap();
}

#[test]
fn cooldown_spans_queries_but_not_engines_and_expires() {
    for (engine, status, body, seconds) in [
        (
            Provider::DuckDuckGo,
            202,
            r#"<div class="anomaly-modal">"#,
            300,
        ),
        (
            Provider::Mojeek,
            200,
            include_str!("../search_providers/scrapers/fixtures/mojeek_captcha.html"),
            300,
        ),
        (Provider::Brave, 429, "", 60),
    ] {
        let state = Readiness::default();
        let provider = Some(engine);
        state
            .exchange(provider, (), "one", || Ok(reply(status, body)))
            .map(|_| ())
            .unwrap_err();
        let error = state
            .exchange(provider, (), "two", || panic!("repeated {engine:?}"))
            .map(|_| ())
            .unwrap_err();
        assert!(error.contains("cooldown"), "{engine:?}: {error}");
        state
            .exchange(Some(Provider::Startpage), (), "two", || Ok(reply(200, "")))
            .unwrap();
        let after = Instant::now() + Duration::from_secs(seconds);
        assert!(
            state
                .blocked(provider, state.hashes.hash_one(()), 0, after)
                .is_none()
        );
        state
            .exchange(provider, (), "two", || Ok(reply(200, "")))
            .unwrap();
    }
}

#[test]
fn transient_search_retries_only_once_for_get_without_a_server_delay() {
    for (get, status, delayed, expected) in [
        (true, 502, false, 2),
        (true, 503, false, 2),
        (true, 504, false, 2),
        (false, 503, false, 1),
        (true, 503, true, 1),
        (true, 429, false, 1),
        (true, 422, false, 1),
        (true, 403, false, 1),
    ] {
        let mut attempts = 0;
        let response = send_search(get, || {
            attempts += 1;
            let mut result = reply(status, "");
            result.retry_after = delayed.then_some(Duration::from_secs(10));
            Ok(result)
        })
        .unwrap();
        assert_eq!(response.status, status);
        assert_eq!(
            attempts, expected,
            "get={get}, status={status}, delayed={delayed}"
        );
    }
}
