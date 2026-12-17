use super::*;

#[test]
fn native_anthropic_history_caching_and_transient_guidance_reach_the_wire() {
    use llm::profiles::*;
    for enabled in [None, Some(false)] {
        let response = || {
            fake::json(
                200,
                &json!({"content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn"}),
            )
        };
        let server = fake::serve(vec![response(), response()]);
        let mut remote = backend(anthropic_endpoint(&server.url));
        if enabled.is_some() {
            remote = remote.with_profile(ModelProfile {
                provider: "anthropic".into(),
                model: "claude-test".into(),
                prompt_cache: enabled,
                ..Default::default()
            });
        }
        let mut req = request();
        req.messages
            .insert(0, json!({"role":"system","content":"stable"}));
        req.messages
            .push(json!({"role":"user","content":"contract one","dial_transient":true}));
        remote.chat(None, &req, 5, None).unwrap();
        req.messages.pop();
        req.messages
            .push(json!({"role":"assistant","content":"ok"}));
        req.messages
            .push(json!({"role":"user","content":"contract two","dial_transient":true}));
        remote.chat(None, &req, 5, None).unwrap();
        let seen = server.requests();
        let first = fake::body(&seen[0]);
        let next = fake::body(&seen[1]);
        assert_eq!(first["system"], next["system"]);
        assert_eq!(first["messages"][0], next["messages"][0]);
        assert_eq!(first["messages"][1]["content"], "contract one");
        assert_eq!(next["messages"][2]["content"], "contract two");
        assert!(next["messages"][2].get("dial_transient").is_none());
        if enabled == Some(false) {
            assert_eq!(next["messages"][0]["content"], "SECRET-PROMPT");
            assert_eq!(next["system"], "stable");
        } else {
            assert_eq!(
                next["messages"][0]["content"][0]["cache_control"]["type"],
                "ephemeral"
            );
            assert_eq!(
                next["messages"][1]["content"][0]["cache_control"]["type"],
                "ephemeral"
            );
        }
    }
}

#[test]
fn anthropic_cache_refusal_retries_without_markers_and_latches_for_later_requests() {
    let refusal = json!({
        "type": "error",
        "error": {
            "type": "invalid_request_error",
            "message": "messages.0.content.0.cache_control: Extra inputs are not permitted"
        }
    });
    let ok = json!({
        "content": [{"type": "text", "text": "hello"}],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 2, "output_tokens": 1}
    });
    let server = fake::serve(vec![
        fake::json(400, &refusal),
        fake::json(200, &ok),
        fake::json(200, &ok),
    ]);
    let mut remote = backend(anthropic_endpoint(&format!("{}/v1", server.url)));
    for _ in 0..2 {
        let reply = remote.chat(None, &request(), 5, None).unwrap();
        assert_eq!(reply.text, "hello");
        assert_eq!(reply.cache_warm_tier, None);
    }
    let seen = server.requests();
    assert_eq!(seen.len(), 3);
    let first = fake::body(&seen[0]);
    assert_eq!(
        first["messages"][0]["content"][0]["cache_control"]["type"],
        "ephemeral"
    );
    assert!(
        fake::body(&seen[1])["messages"][0]["content"][0]
            .get("cache_control")
            .is_none()
    );
    assert!(
        fake::body(&seen[2])["messages"][0]["content"][0]
            .get("cache_control")
            .is_none()
    );
}

#[test]
fn anthropic_cache_warm_tier_and_head_ttl_track_latched_fallback() {
    use llm::cache_warmer::Tier;
    for refused in [false, true] {
        let ok = json!({
            "content": [{"type":"text", "text":"hello"}],
            "stop_reason":"end_turn",
            "usage":{"input_tokens":2,"output_tokens":1}
        });
        let mut scripts = Vec::new();
        if refused {
            scripts.push(fake::json(
                400,
                &json!({"error": {
                    "message":"cache_control.ttl: Extra inputs are not permitted"
                }}),
            ));
        }
        scripts.extend([fake::json(200, &ok), fake::json(200, &ok)]);
        let server = fake::serve(scripts);
        let mut remote = backend(anthropic_endpoint(&format!("{}/v1", server.url))).with_profile(
            llm::profiles::ModelProfile {
                provider: "anthropic".into(),
                model: "claude-test".into(),
                cache_retention: llm::profiles::CacheRetention::Long,
                ..Default::default()
            },
        );
        let mut chat = request();
        chat.messages
            .insert(0, json!({"role":"system","content":"rules"}));
        for _ in 0..2 {
            let reply = remote.chat(None, &chat, 5, None).unwrap();
            assert_eq!(
                reply.cache_warm_tier,
                Some(if refused { Tier::Short } else { Tier::Long })
            );
        }
        let seen = server.requests();
        let last = fake::body(seen.last().unwrap());
        let head = &last["system"][0]["cache_control"];
        assert_eq!(head["type"], "ephemeral");
        assert_eq!(head["ttl"].as_str(), (!refused).then_some("1h"));
        let rolling = &last["messages"][0]["content"][0]["cache_control"];
        assert_eq!(rolling, &json!({"type":"ephemeral"}));
    }
}

#[test]
fn cache_warm_replays_use_max_tokens_zero_and_keep_adaptive_thinking() {
    let mut adaptive = anthropic_request_body("claude-opus-5-5", &request(), false, None).unwrap();
    let thinking = adaptive["thinking"].clone();
    prewarm_body(&mut adaptive);
    assert_eq!(adaptive["max_tokens"], 0);
    assert_eq!(adaptive["thinking"], thinking);
    // `max_tokens: 0` rejects budget thinking, so the replay drops it.
    let mut budget = json!({"max_tokens":4096,"thinking":{"type":"enabled","budget_tokens":2048}});
    prewarm_body(&mut budget);
    assert_eq!(budget, json!({"max_tokens":0}));
}

#[test]
fn cache_warm_purpose_sends_the_prewarm_form_on_the_wire() {
    let ok = json!({"content":[],"stop_reason":"max_tokens",
        "usage":{"input_tokens":2,"output_tokens":0,"cache_read_input_tokens":40}});
    let server = fake::serve(vec![fake::json(200, &ok)]);
    let mut remote = backend(anthropic_endpoint(&format!("{}/v1", server.url)));
    let scope = llm::usage::Scope::default().next_turn(2).unwrap();
    remote.set_usage_scope(Some(scope.for_purpose(llm::usage::Purpose::CacheWarm)));
    let mut replay = request();
    replay.max_tokens = 1;
    let reply = remote.chat(None, &replay, 5, None).unwrap();
    assert_eq!(reply.cached_prompt_tokens, Some(40));
    let sent = fake::body(&server.requests()[0]);
    assert_eq!(sent["max_tokens"], 0);
    assert_eq!(sent["stream"], false);
}

#[test]
fn system_bands_become_blocks_with_the_breakpoint_after_the_stable_band() {
    use llm::prompt::{Band, system};
    let mut chat = request();
    chat.messages.splice(
        0..0,
        [
            system(Band::Frozen, "policy"),
            system(Band::Stable, "environment"),
            json!({"role":"system","content":"AGENTS.md"}),
            system(Band::Dynamic, "turn notes"),
            system(Band::Dynamic, "memory"),
        ],
    );
    let mut body = anthropic_request("claude-test", &chat).unwrap();
    llm::anthropic_cache::apply(&mut body, None, false, llm::anthropic_cache::Level::Full);
    assert_eq!(
        body["system"],
        json!([
            {"type":"text","text":"policy"},
            {"type":"text","text":"environment\n\nAGENTS.md","cache_control":{"type":"ephemeral"}},
            {"type":"text","text":"turn notes\n\nmemory"}
        ])
    );
    // An unbanded prompt keeps its single plain-string system.
    let mut plain = request();
    plain
        .messages
        .insert(0, json!({"role":"system","content":"Follow rules"}));
    assert_eq!(
        anthropic_request("claude-test", &plain).unwrap()["system"],
        "Follow rules"
    );
}

#[test]
fn subscription_system_keeps_leading_blocks_and_anchors_on_the_stable_band() {
    use llm::prompt::{Band, system};
    let mut chat = request();
    chat.messages.splice(
        0..0,
        [
            system(Band::Stable, "environment"),
            system(Band::Dynamic, "notes"),
        ],
    );
    let mut body = anthropic_request_variant("claude-test", &chat, true).unwrap();
    llm::anthropic_cache::apply(&mut body, None, true, llm::anthropic_cache::Level::Full);
    let system = body["system"].as_array().unwrap();
    assert_eq!(system.len(), 4);
    assert!(
        system[0]["text"]
            .as_str()
            .unwrap()
            .starts_with(CLAUDE_BILLING_PREFIX)
    );
    assert!(system[0].get("cache_control").is_none());
    assert!(system[1].get("cache_control").is_none());
    assert_eq!(system[2]["text"], "environment");
    assert_eq!(system[2]["cache_control"]["ttl"], "1h");
    assert!(system[3].get("cache_control").is_none());
    assert!(!body.to_string().contains(llm::anthropic_cache::BAND_TAG));
    attest_claude_code_body(&mut body).unwrap();
    assert!(
        !body["system"][0]["text"]
            .as_str()
            .unwrap()
            .contains(CCH_PLACEHOLDER)
    );
}
