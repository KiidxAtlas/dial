use super::*;

/// Writes a synthetic, unexpired OAuth grant for `id` in the store's on-disk layout.
fn write_grant(user_dir: &Path, id: &str, extra: serde_json::Value) {
    let grant = json!({
        "access": "tok",
        "refresh": "",
        "expires_at_ms": 4_102_444_800_000u64,
        "extra": extra,
    });
    crate::config::settings_store::write_private(
        &user_dir.join(format!("oauth-{id}.json")),
        grant.to_string().as_bytes(),
    )
    .unwrap();
}

#[test]
fn oauth_grant_is_never_attached_to_a_non_canonical_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let user = dir.path().join("user");
    std::fs::create_dir_all(&user).unwrap();
    write_grant(&user, "kimi-code", json!({}));
    let binding = llm::oauth::Binding::for_provider(&user, "kimi-code").unwrap();
    // The configured route is a different server than the grant's canonical origin. The refusal
    // happens before dispatch, so this server is never sent a request or the bearer token.
    let server = fake::serve(vec![ok("pong")]);
    let mut remote = backend(endpoint(&format!("{}/v1", server.url))).with_oauth(Some(binding));
    let error = remote
        .chat(None, &request(), 5, None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("bound to its own endpoint"), "{error}");
    assert!(!error.contains("tok"), "{error}");
}

#[test]
fn invalid_grant_identifiers_fail_before_any_request_and_not_as_placeholders() {
    let dir = tempfile::tempdir().unwrap();
    let user = dir.path().join("user");
    std::fs::create_dir_all(&user).unwrap();
    write_grant(
        &user,
        "cloudflare-ai-gateway",
        json!({"accountId": "bad/account", "gatewayId": "gw"}),
    );
    let binding = llm::oauth::Binding::for_provider(&user, "cloudflare-ai-gateway").unwrap();
    let mut remote = backend(ProviderKind::AnthropicEndpoint {
        base_url: "https://gateway.ai.cloudflare.com/v1/<account>/<gateway>/anthropic".into(),
        model: "claude-x".into(),
        api_key: None,
    })
    .with_oauth(Some(binding));
    let error = remote
        .chat(None, &request(), 5, None)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("Cloudflare AI Gateway account or gateway ID is invalid"),
        "{error}"
    );
    assert!(!error.contains("placeholder"), "{error}");
}

#[test]
fn endpoint_key_is_read_at_each_dispatch_not_at_construction() {
    let dir = tempfile::tempdir().unwrap();
    let user = dir.path().join("user");
    std::fs::create_dir_all(&user).unwrap();
    let base = "https://key-rotation.example/v1";
    llm::catalog::save_credential(&user, base, "sk-first").unwrap();
    let remote = backend(endpoint(base)).with_credential_source(&user, base, None);
    let source = remote
        .credential
        .as_ref()
        .expect("key-authenticated endpoints read their key at dispatch");
    assert_eq!(source.resolve().unwrap().as_deref(), Some("sk-first"));
    llm::catalog::save_credential(&user, base, "sk-second").unwrap();
    assert_eq!(source.resolve().unwrap().as_deref(), Some("sk-second"));
    llm::catalog::remove_credential(&user, base).unwrap();
    assert_eq!(source.resolve().unwrap(), None);
}

#[test]
fn endpoint_retry_resolves_rotated_or_removed_key_without_stale_fallback() {
    for anthropic in [false, true] {
        for replacement in [Some("sk-replacement"), None] {
            let dir = tempfile::tempdir().unwrap();
            let server = fake::serve(vec![
                fake::json(
                    503,
                    &json!({"error": {"message": "temporarily unavailable"}}),
                ),
                if anthropic {
                    fake::json(
                        200,
                        &json!({
                            "id": "msg_test", "type": "message", "role": "assistant",
                            "content": [{"type": "text", "text": "retried"}],
                            "stop_reason": "end_turn", "usage": {"input_tokens": 1, "output_tokens": 1}
                        }),
                    )
                } else {
                    ok("retried")
                },
            ]);
            let base = format!("{}/v1", server.url);
            llm::catalog::save_credential(dir.path(), &base, "sk-original").unwrap();
            let kind = if anthropic {
                anthropic_endpoint(&base)
            } else {
                endpoint(&base)
            };
            let mut remote = backend(kind).with_credential_source(dir.path(), &base, None);
            let mut changed = false;
            let mut notices = Vec::new();
            let reply = remote
                .chat_with_control_events(
                    None,
                    &request(),
                    llm::Limits {
                        timeout_secs: 5,
                        interrupt: Arc::new(AtomicBool::new(false)),
                    },
                    None,
                    &mut |notice| notices.push(notice.to_owned()),
                    &mut |event| {
                        if matches!(event, llm::StreamEvent::Retry { waiting: true }) {
                            match replacement {
                                Some(key) => {
                                    llm::catalog::save_credential(dir.path(), &base, key).unwrap()
                                }
                                None => llm::catalog::remove_credential(dir.path(), &base).unwrap(),
                            }
                            changed = true;
                        }
                        true
                    },
                )
                .unwrap();
            assert!(changed);
            assert_eq!(reply.text, "retried");
            let requests = server.requests();
            assert_eq!(requests.len(), 2);
            let name = if anthropic {
                "x-api-key"
            } else {
                "authorization"
            };
            let expected = |key: &str| {
                if anthropic {
                    key.to_owned()
                } else {
                    format!("Bearer {key}")
                }
            };
            assert!(
                header(&requests[0], name).as_deref() == Some(expected("sk-original").as_str())
            );
            assert!(header(&requests[1], name) == replacement.map(expected));
            for secret in ["sk-original", "sk-replacement", "sk-secret", "anth-secret"] {
                assert!(!notices.iter().any(|notice| notice.contains(secret)));
            }
        }
    }
}

// Environment writes are unsafe in a multithreaded test runner, even for unique names: native
// libraries can enumerate the environment concurrently. Give these fixtures a fresh process's
// initial environment instead; the child runs only the selected test and never mutates it.
fn key_pool_subprocess(test: &str, variables: &[(&str, Option<&str>)]) -> bool {
    const CHILD: &str = "DIAL_KEY_POOL_TEST_CHILD";
    if std::env::var(CHILD).as_deref() == Ok(test) {
        return false;
    }
    let module = module_path!().split_once("::").unwrap().1;
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", &format!("{module}::{test}"), "--nocapture"]);
    command.env(CHILD, test);
    for &(name, value) in variables {
        match value {
            Some(value) => {
                command.env(name, value);
            }
            None => {
                command.env_remove(name);
            }
        }
    }
    assert!(
        command.status().unwrap().success(),
        "key-pool child failed: {test}"
    );
    true
}

#[test]
fn a_throttled_api_key_is_blocked_and_the_next_key_serves_with_affinity() {
    let (first, second) = ("DIAL_TEST_POOL_KEY_A", "DIAL_TEST_POOL_KEY_B");
    if key_pool_subprocess(
        "a_throttled_api_key_is_blocked_and_the_next_key_serves_with_affinity",
        &[(first, Some("pool-key-a")), (second, Some("pool-key-b"))],
    ) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let throttle = Script::HttpHeaders {
        status: 429,
        headers: vec![("Retry-After", "30".into())],
        body: b"{\"error\":\"slow down\"}".to_vec(),
    };
    let server = fake::serve(vec![throttle, ok("via b"), ok("still b")]);
    let base = format!("{}/v1", server.url);
    let mut remote = backend(endpoint(&base))
        .with_credential_source(dir.path(), &base, Some(first))
        .with_key_pool([first.to_owned(), second.to_owned()]);
    let (reply, notices) = notices_of(&mut remote);
    assert_eq!(reply.unwrap().text, "via b");
    assert!(
        notices.iter().any(|n| n.contains("next configured key")),
        "{notices:?}"
    );
    assert_eq!(
        remote.chat(None, &request(), 5, None).unwrap().text,
        "still b"
    );
    let seen = server.requests();
    let auth = |i: usize| header(&seen[i], "authorization");
    assert_eq!(auth(0).as_deref(), Some("Bearer pool-key-a"));
    assert_eq!(auth(1).as_deref(), Some("Bearer pool-key-b"));
    assert_eq!(auth(2).as_deref(), Some("Bearer pool-key-b"));
    // A second backend in this process starts on the blocked key's successor.
    let other = backend(endpoint(&base))
        .with_credential_source(dir.path(), &base, Some(first))
        .with_key_pool([first.to_owned(), second.to_owned()]);
    let mut other = other;
    other.settle_key_pool();
    assert_eq!(
        other.endpoint_api_key().unwrap().as_deref(),
        Some("pool-key-b")
    );
}

#[test]
fn a_pool_with_every_other_key_unavailable_surfaces_the_ordinary_retry() {
    let (only, missing) = ("DIAL_TEST_POOL_ONLY", "DIAL_TEST_POOL_UNSET");
    if key_pool_subprocess(
        "a_pool_with_every_other_key_unavailable_surfaces_the_ordinary_retry",
        &[(only, Some("only-key")), (missing, None)],
    ) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let throttle = Script::HttpHeaders {
        status: 429,
        headers: vec![("Retry-After", "0".into())],
        body: b"{}".to_vec(),
    };
    let server = fake::serve(vec![throttle, ok("same key")]);
    let base = format!("{}/v1", server.url);
    let mut remote = backend(endpoint(&base))
        .with_credential_source(dir.path(), &base, Some(only))
        .with_key_pool([only.to_owned(), missing.to_owned()]);
    let (reply, notices) = notices_of(&mut remote);
    assert_eq!(reply.unwrap().text, "same key");
    assert!(
        notices.iter().all(|n| !n.contains("next configured key")),
        "{notices:?}"
    );
    let seen = server.requests();
    assert_eq!(
        header(&seen[1], "authorization").as_deref(),
        Some("Bearer only-key")
    );
}

#[test]
fn credential_rotation_honors_the_fallback_attempt_budget() {
    let keys = [
        "DIAL_TEST_BUDGET_KEY_A",
        "DIAL_TEST_BUDGET_KEY_B",
        "DIAL_TEST_BUDGET_KEY_C",
    ];
    if key_pool_subprocess(
        "credential_rotation_honors_the_fallback_attempt_budget",
        &[
            (keys[0], Some("budget-key-a")),
            (keys[1], Some("budget-key-b")),
            (keys[2], Some("budget-key-c")),
        ],
    ) {
        return;
    }
    let throttled = || Script::HttpHeaders {
        status: 429,
        headers: vec![("Retry-After", "0".into())],
        body: b"{\"error\":\"slow down\"}".to_vec(),
    };
    // With a ready fallback, rotation cannot spend more than the two attempts the fallback
    // budget allows. Without one, every configured key is tried before the request gives up.
    let cases = [
        (
            Some(crate::config::types::FallbackOn::Any),
            vec![throttled(), throttled()],
            2,
        ),
        (
            None,
            vec![throttled(), throttled(), throttled(), ok("third key")],
            4,
        ),
    ];
    for (failover, scripts, primary_requests) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = fake::serve(scripts);
        let base = format!("{}/v1", server.url);
        let mut remote = backend(endpoint(&base))
            .with_credential_source(dir.path(), &base, Some(keys[0]))
            .with_key_pool(keys.map(str::to_owned));
        remote.retry_backoff = Duration::from_millis(1);
        remote.next_request_failover(failover);
        let result = remote.chat(None, &request(), 5, None);
        let seen = server.requests();
        assert_eq!(seen.len(), primary_requests, "failover {failover:?}");
        match failover {
            Some(_) => {
                let error = result.unwrap_err();
                assert!(
                    error
                        .to_string()
                        .contains("moving to the configured fallback model"),
                    "{error:#}"
                );
            }
            None => assert_eq!(result.unwrap().text, "third key"),
        }
        assert_eq!(
            header(&seen[0], "authorization").as_deref(),
            Some("Bearer budget-key-a")
        );
        assert_eq!(
            header(&seen[1], "authorization").as_deref(),
            Some("Bearer budget-key-b")
        );
    }
}

/// A masking backend sends placeholders, never the secret, and the tool call that comes back
/// carries the real value again. A local route is never masked.
#[test]
fn secrets_are_masked_on_the_wire_and_restored_in_tool_calls() {
    let dir = tempfile::tempdir().unwrap();
    let config = crate::config::secrets::Config {
        enabled: true,
        env: false,
        values: vec!["hunter2-hunter2".into()],
    };
    let placeholder = llm::secrets::Masker::from_config(&config, dir.path())
        .unwrap()
        .unwrap()
        .placeholder("hunter2-hunter2");
    let reply = json!({"choices": [{"finish_reason": "tool_calls", "message": {
        "content": format!("using {placeholder}"),
        "tool_calls": [{"id": "c1", "type": "function", "function": {
            "name": "bash", "arguments": json!({"cmd": format!("login {placeholder}")}).to_string()}}]}}]});
    let server = fake::serve(vec![fake::json(200, &reply)]);
    let mut backend = backend(endpoint(&format!("{}/v1", server.url)))
        .with_secrets(&config, dir.path())
        .unwrap();
    let mut chat = request();
    chat.messages = vec![json!({"role":"user","content":"password is hunter2-hunter2"})];
    let reply = backend.chat(None, &chat, 5, None).unwrap();
    assert_eq!(reply.text, "using hunter2-hunter2");
    assert_eq!(
        reply.tool_calls[0].arguments["cmd"],
        "login hunter2-hunter2"
    );
    let sent = String::from_utf8(server.requests().remove(0)).unwrap();
    assert!(!sent.contains("hunter2-hunter2"), "{sent}");
    assert!(sent.contains(&placeholder), "{sent}");
    assert_eq!(chat.messages[0]["content"], "password is hunter2-hunter2");

    let local = backend_for_local_route(&config, dir.path());
    assert!(local.secrets.is_none());
}

fn backend_for_local_route(config: &crate::config::secrets::Config, dir: &Path) -> Backend {
    backend(ProviderKind::Local {
        model_dir: "/nonexistent/model".into(),
    })
    .with_secrets(config, dir)
    .unwrap()
}

#[test]
fn xai_oauth_overrides_legacy_api_x_ai_url_and_attaches_grok_cli_headers() {
    let dir = tempfile::tempdir().unwrap();
    let user = dir.path().join("user");
    std::fs::create_dir_all(&user).unwrap();
    write_grant(&user, "xai-oauth", json!({}));
    let binding = llm::oauth::Binding::for_provider(&user, "xai-oauth").unwrap();
    let mut remote = backend(endpoint("https://api.x.ai/v1"))
        .with_protocol(Some(ApiProtocol::Responses))
        .with_oauth(Some(binding));
    let mut state = remote.retry_state(None);
    let interrupt = Arc::new(AtomicBool::new(false));
    let prepared = remote
        .prepare_remote_auth(
            &mut state,
            recovery::AuthAttempt {
                attempt: 1,
                interrupt: &interrupt,
                fallback_auth: None,
                fallback_url: "https://api.x.ai/v1/responses",
            },
        )
        .unwrap();
    assert_eq!(
        prepared.url.as_deref(),
        Some("https://cli-chat-proxy.grok.com/v1/responses")
    );
    assert_eq!(prepared.token(), Some("tok"));
    let headers = &prepared.oauth_access.as_ref().unwrap().headers;
    assert!(
        headers
            .iter()
            .any(|(k, v)| k == "X-XAI-Token-Auth" && v == "xai-grok-cli"),
        "{headers:?}"
    );
    assert!(
        headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("x-grok-client-version")),
        "{headers:?}"
    );
    assert!(
        headers
            .iter()
            .any(|(k, v)| k == "x-grok-client-identifier" && v == "grok-shell"),
        "{headers:?}"
    );
    assert!(
        headers
            .iter()
            .any(|(k, v)| k == "User-Agent" && v == "xai-grok-cli"),
        "{headers:?}"
    );
}
