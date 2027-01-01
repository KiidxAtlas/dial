use super::*;
use crate::agent::NullUi;
use crate::agent::run::tool_exposure::default_offer_tests::with_review_disabled;
use crate::agent::window::request_prefix::Tracker;
use crate::llm::{
    Chat,
    fake::{self, Script},
    provider::{Backend, ProviderKind},
};

fn anthropic_sse(events: &[Value]) -> Script {
    Script::Sse(
        events
            .iter()
            .map(|event| {
                format!(
                    "event: {}\ndata: {event}\n\n",
                    event["type"].as_str().unwrap()
                )
            })
            .collect(),
    )
}

/// A signed (display-omitted) thinking block, then the answer.
fn thinking_reply(n: usize) -> Script {
    anthropic_sse(&[
        json!({"type":"message_start","message":{"usage":{"input_tokens":1,"output_tokens":0}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":format!("sig-{n}")}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":format!("answer {n}")}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}),
        json!({"type":"message_stop"}),
    ])
}

/// Measure the serialized Messages request, including cache markers and any deferred tools.
/// Token usage in a scripted response is synthetic and cannot measure the prompt.
fn unattended_request(minimal: bool, task: &str) -> Value {
    unattended_with_profile(minimal, task, "")
}

fn unattended_with_profile(minimal: bool, task: &str, profile: &str) -> Value {
    use crate::agent::run::tool_exposure::default_offer_tests::with_default_agent;

    let server = fake::serve(vec![thinking_reply(0)]);
    let _first_party = crate::llm::anthropic::test_first_party(&server.url);
    let model = "claude-sonnet-5-6";
    with_default_agent(
        &format!(
            "provider='anthropic'\nmodel='claude-sonnet-5-6'\n{profile}\n\
         [efficiency]\nenabled=true\ncompact_requests=true\nminimal_unattended={minimal}\n\
         [habits]\nregression_tests=false\nupdate_docs=false\ncomment_style=false\n\
         exhaustive_checks=false\ndata_checks=false\nprogress_updates=false\ncite_evidence=false"
        ),
        |agent| {
            agent.backend = Some(Backend::new(
                ProviderKind::AnthropicEndpoint {
                    base_url: format!("{}/v1", server.url),
                    model: model.into(),
                    api_key: Some("test".into()),
                },
                std::path::PathBuf::new(),
                5,
            ));
            agent.modes.launch.unattended = true;
            agent.rebuild_system();
            agent.turn(task, &mut NullUi).unwrap();
        },
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    fake::body(&requests[0])
}

#[test]
fn compact_anthropic_first_request_budget() {
    let body = unattended_request(false, "Fix the parser.");
    let tools = body["tools"].as_array().unwrap();
    let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    let policy = body["system"].to_string();
    // The tools installed on this machine are listed in the prompt. Budget Dial's own text only,
    // so the result does not depend on the host.
    let inventory =
        Value::from(crate::tools::fs::system::session_inventory().compact()).to_string();
    let inventory = inventory.trim_matches('"');
    assert_eq!(policy.matches(inventory).count(), 1);
    let host = inventory.len();
    let system = policy.len() - host;
    let schemas = body["tools"].to_string().len();
    let total = body.to_string().len() - host;
    eprintln!("Messages bytes: system={system} schemas={schemas} total={total} host={host}");
    for rule in [
        "representative",
        "output fields",
        "own scratch",
        "preserve exit status",
    ] {
        assert!(policy.contains(rule), "missing {rule}");
    }
    assert_eq!(names, ["edit", "eval", "read", "shell", "tools", "write"]);
    assert!(tools.iter().all(|tool| tool["defer_loading"] != true));
    assert!(system > 100 && system <= 3800);
    assert!(schemas <= 6200 && total <= 10000);
}

#[test]
fn minimal_unattended_wire_comparison() {
    let task = "Fix the parser.";
    let compact = unattended_request(false, task);
    let minimal = unattended_request(true, task);
    let names: Vec<_> = minimal["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["edit", "read", "shell", "tools", "write"]);
    let policy = minimal["system"].to_string();
    for rule in [
        "sandbox",
        "unrelated user changes",
        "representative",
        "action=load",
    ] {
        assert!(policy.contains(rule), "missing {rule}");
    }
    for key in ["system", "tools"] {
        let before = compact[key].to_string().len();
        let after = minimal[key].to_string().len();
        eprintln!("{key}: {before} -> {after} bytes");
        assert!(after < before);
    }
    assert_eq!(minimal["messages"], compact["messages"]);
}

#[test]
fn minimal_bash_only_guidance_matches_wire_offer() {
    let body = unattended_with_profile(
        true,
        "Fix the parser.\nIt must reject truncated input.",
        "model_profile='only'\n[model_profiles.only]\nprovider='anthropic'\nmodel='claude-sonnet-5-6'\ntools=['bash']\n[model_profiles.only.capabilities]\ntools=true\nreasoning='anthropic-adaptive'\nreasoning_efforts=['low']",
    );
    assert_eq!(body["tools"].as_array().unwrap().len(), 1);
    assert_eq!(body["tools"][0]["name"], "shell");
    let policy = body["system"].to_string();
    for absent in ["`shell`", "`edit`", "`read`", "@fN", "sys://", "`write`"] {
        assert!(!policy.contains(absent), "unexpected {absent}");
    }
    for rule in ["not the code or its comments", "sandbox", "set -e"] {
        assert!(policy.contains(rule), "missing {rule}");
    }
    assert!(!body["messages"].to_string().contains("Check targets"));
}

#[test]
fn unattended_check_targets_reach_the_wire_once() {
    let task = "Fix the parser.\nIt must reject truncated input.\nUnsure about EOF.";
    let body = unattended_request(false, task);
    let messages = body["messages"].to_string();
    assert_eq!(messages.matches("constraints [2]").count(), 1);
    assert_eq!(messages.matches("uncertainty [3]").count(), 1);
    assert_eq!(messages.matches("reject truncated input").count(), 1);
    let minimal = unattended_request(true, task)["messages"].to_string();
    assert!(!minimal.contains("Check targets"));
    assert_eq!(minimal.matches("reject truncated input").count(), 1);
}

/// The history the provider received: wire messages without cache breakpoints, which move
/// between requests and are not part of the conversation; a string content is its text block.
fn wire_history(body: &Value) -> Chat {
    fn unmark(value: &mut Value) {
        match value {
            Value::Object(object) => {
                object.remove("cache_control");
                object.values_mut().for_each(unmark);
            }
            Value::Array(items) => items.iter_mut().for_each(unmark),
            _ => {}
        }
    }
    let mut messages = body["messages"].as_array().cloned().unwrap_or_default();
    for message in &mut messages {
        if let Some(text) = message["content"].as_str().map(str::to_owned) {
            message["content"] = json!([{"type":"text","text":text}]);
        }
        unmark(message);
    }
    Chat {
        messages,
        tools: vec![],
        temperature: 0.0,
        max_tokens: 0,
        seed: None,
    }
}

fn texts(body: &Value, needle: &str) -> usize {
    body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message.to_string().contains(needle))
        .count()
}

/// Three turns on a preserved-thinking route, each request carrying the session-mode notice and
/// a one-shot background notice after its history.
fn run(model: &str) -> Vec<Value> {
    let server = fake::serve((0..3).map(thinking_reply).collect());
    with_review_disabled("", |agent| {
        agent.auth_config.provider = Some("anthropic".into());
        agent.auth_config.model = model.into();
        agent.backend = Some(Backend::new(
            ProviderKind::AnthropicEndpoint {
                base_url: server.url.clone(),
                model: model.into(),
                api_key: Some("anth-secret".into()),
            },
            std::path::PathBuf::new(),
            5,
        ));
        agent.plan_mode = true;
        for turn in 0..3 {
            agent
                .background
                .notices
                .push(format!("background notice {turn}"));
            agent
                .turn(&format!("question {turn}"), &mut NullUi)
                .unwrap();
        }
    });
    server
        .requests()
        .iter()
        .map(|raw| fake::body(raw))
        .collect()
}

#[test]
fn preserved_thinking_requests_only_append_to_the_history_already_sent() {
    let bodies = run("claude-opus-5-5");
    assert_eq!(bodies.len(), 3, "{bodies:#?}");
    let mut tracker = Tracker::default();
    for body in &bodies {
        tracker.assert_appends_only("claude-opus-5-5", &wire_history(body));
    }
    let last = bodies.last().unwrap();
    // Every one-shot notice stays where it was first sent, once.
    for turn in 0..3 {
        assert_eq!(
            texts(last, &format!("background notice {turn}")),
            1,
            "{last:#}"
        );
    }
    // The unchanged mode notice is sent once, not restated on every request.
    assert_eq!(texts(last, "Plan mode is on"), 1, "{last:#}");
}

#[test]
fn other_routes_keep_request_notes_transient() {
    let bodies = run("claude-opus-5");
    // Without the record, the second request already drops the first one's notes.
    let mut tracker = Tracker::default();
    tracker.observe("claude-opus-5", &wire_history(&bodies[0]));
    assert!(
        !tracker
            .observe("claude-opus-5", &wire_history(&bodies[1]))
            .appends_only()
    );
    let last = bodies.last().unwrap();
    assert_eq!(texts(last, "background notice 0"), 0, "{last:#}");
    assert_eq!(texts(last, "Plan mode is on"), 1, "{last:#}");
}

#[test]
fn notes_are_reinserted_after_the_history_they_followed_and_repeats_are_dropped() {
    let history = vec![
        json!({"role":"system","content":"rules"}),
        json!({"role":"user","content":"task"}),
        json!({"role":"assistant","content":"a1"}),
    ];
    let mode =
        json!({"role":"user","content":"mode","dial_transient":true,"dial_mode_notice":true});
    let epoch = epoch(&history).unwrap();
    let records = vec![
        (
            1,
            json!({"epoch":epoch,"notes":[resend(&mode), resend(&json!({"role":"user","content":"once","dial_transient":true}))]}),
        ),
        (
            2,
            json!({"epoch":"other","notes":[{"role":"user","content":"stale","dial_sent_note":"user"}]}),
        ),
    ];
    let mut messages = history.clone();
    messages.push(mode.clone());
    reinsert(&mut messages, &records, 2);
    assert_eq!(messages[2]["content"], "mode");
    assert_eq!(messages[3]["content"], "once");
    assert_eq!(messages[4]["content"], "a1");
    assert!(!messages.iter().any(|m| m["content"] == "stale"));
    let mut after_reply = messages.clone();
    drop_repeated(&mut after_reply);
    // After an assistant reply the request must still end with a user-side message, so the
    // identical mode notice stays rather than leaving the reply as a trailing prefill.
    assert_eq!(after_reply.len(), 6);
    assert_eq!(after_reply[5]["content"], "mode");
    // After a tool result the identical notice is dropped; a changed one would be sent.
    messages.insert(5, json!({"role":"tool","tool_call_id":"c1","content":"ok"}));
    drop_repeated(&mut messages);
    assert_eq!(messages.len(), 6);
    assert_eq!(messages[5]["role"], "tool");
    let mut changed = messages.clone();
    changed.push(
        json!({"role":"user","content":"mode 2","dial_transient":true,"dial_mode_notice":true}),
    );
    drop_repeated(&mut changed);
    assert_eq!(changed.len(), 7);
    // Another history (a preview of a compacted one) receives nothing.
    let mut other = vec![
        json!({"role":"user","content":"summary"}),
        json!({"role":"assistant","content":"x"}),
    ];
    reinsert(&mut other, &records, 2);
    assert_eq!(other.len(), 2);
}

/// A signed thinking block, then a read-only tool call.
fn thinking_tool_call(n: usize) -> Script {
    anthropic_sse(&[
        json!({"type":"message_start","message":{"usage":{"input_tokens":1,"output_tokens":0}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":format!("sig-call-{n}")}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":format!("call-{n}"),"name":"glob","input":{}}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"pattern\":\"*.md\"}"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":5}}),
        json!({"type":"message_stop"}),
    ])
}

#[test]
fn a_tool_loop_keeps_each_request_an_extension_of_the_previous_one() {
    let model = "claude-sonnet-5-5";
    let server = fake::serve(vec![
        thinking_tool_call(0),
        thinking_tool_call(1),
        thinking_reply(2),
    ]);
    with_review_disabled("", |agent| {
        agent.auth_config.provider = Some("anthropic".into());
        agent.auth_config.model = model.into();
        agent.backend = Some(Backend::new(
            ProviderKind::AnthropicEndpoint {
                base_url: server.url.clone(),
                model: model.into(),
                api_key: Some("anth-secret".into()),
            },
            std::path::PathBuf::new(),
            5,
        ));
        agent.plan_mode = true;
        agent.background.notices.push("background notice".into());
        agent.turn("list the docs", &mut NullUi).unwrap();
    });
    let bodies: Vec<Value> = server
        .requests()
        .iter()
        .map(|raw| fake::body(raw))
        .collect();
    assert_eq!(bodies.len(), 3);
    let mut tracker = Tracker::default();
    for body in &bodies {
        tracker.assert_appends_only(model, &wire_history(body));
    }
    let last = bodies.last().unwrap();
    assert!(last.to_string().contains("sig-call-0"), "{last:#}");
    assert_eq!(texts(last, "background notice"), 1, "{last:#}");
}
