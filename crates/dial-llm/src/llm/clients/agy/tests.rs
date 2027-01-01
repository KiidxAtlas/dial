use super::render::{self, PermissionOption};
use super::{Chat, PERMISSION_CALL};
use serde_json::{Value, json};

fn chat(messages: Vec<Value>) -> Chat {
    Chat {
        messages,
        tools: Vec::new(),
        temperature: 0.0,
        max_tokens: 0,
        seed: None,
    }
}

fn options() -> Vec<PermissionOption> {
    render::permission_options(&json!({"options": [
        {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
        {"optionId": "deny", "name": "Deny", "kind": "reject_once"},
    ]}))
}

#[test]
fn native_auto_is_scoped_and_restores_the_original_mode() {
    let session = json!({"modes": {
        "currentModeId": "accept-edits",
        "availableModes": [{"id": "accept-edits"}, {"id": "auto"}],
    }});
    let mut mode = super::client::SessionMode::from_session(&session).unwrap();
    let mut selected = Vec::new();
    let mut select = |id: &str| {
        selected.push(id.to_owned());
        Ok(())
    };
    for enable in [false, true, true, false, false] {
        mode.sync(enable, &mut select).unwrap();
    }
    assert_eq!(selected, ["auto", "accept-edits"]);
}

#[test]
fn native_auto_can_be_revoked_even_if_agy_started_in_auto() {
    let advertised = |modes| json!({"modes": {"currentModeId": "auto", "availableModes": modes}});
    let mut mode = super::client::SessionMode::from_session(&advertised(
        json!([{"id":"auto"}, {"id":"default"}]),
    ))
    .unwrap();
    let mut selected = Vec::new();
    for enable in [true, false, false, true] {
        mode.sync(enable, |id| {
            selected.push(id.to_owned());
            Ok(())
        })
        .unwrap();
    }
    assert_eq!(selected, ["default", "auto"]);

    let mut auto_only =
        super::client::SessionMode::from_session(&advertised(json!([{"id":"auto"}]))).unwrap();
    assert!(
        auto_only
            .sync(false, |_| panic!("no supported manual mode"))
            .is_err()
    );
}

#[test]
fn native_auto_is_not_assumed_and_failed_switches_are_not_committed() {
    let without_auto = json!({"modes": {
        "currentModeId": "default", "availableModes": [{"id": "default"}],
    }});
    assert!(super::client::SessionMode::from_session(&without_auto).is_none());
    assert!(super::client::SessionMode::from_session(&json!({})).is_none());

    let mut mode = super::client::SessionMode::from_session(&json!({"modes": {
        "currentModeId": "default", "availableModes": [{"id": "default"}, {"id": "auto"}],
    }}))
    .unwrap();
    mode.sync(true, |_| Ok(())).unwrap();
    assert!(mode.sync(false, |_| anyhow::bail!("rejected")).is_err());
    let mut attempted = None;
    mode.sync(false, |id| {
        attempted = Some(id.to_owned());
        Ok(())
    })
    .unwrap();
    assert_eq!(attempted.as_deref(), Some("default"));

    assert!(mode.sync(true, |_| anyhow::bail!("timed out")).is_err());
    mode.sync(false, |id| {
        assert_eq!(id, "default");
        attempted = None;
        Ok(())
    })
    .unwrap();
    assert_eq!(attempted, None);
}

#[test]
fn prompt_sends_only_the_new_user_turn_without_dials_system_prompt() {
    let req = chat(vec![
        json!({"role": "system", "content": "Dial system prompt"}),
        json!({"role": "user", "content": "first"}),
        json!({"role": "assistant", "content": "answer"}),
        json!({"role": "user", "content": [
            {"type": "text", "text": "second"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
        ]}),
    ]);
    let prompt = render::prompt(&req, None).unwrap();
    assert_eq!(
        prompt,
        vec![
            json!({"type": "text", "text": "second"}),
            json!({"type": "image", "mimeType": "image/png", "data": "AAAA"}),
        ]
    );
}

#[test]
fn a_new_agy_session_receives_earlier_history_once() {
    let req = chat(vec![
        json!({"role": "system", "content": "Dial system prompt"}),
        json!({"role": "user", "content": "first"}),
        json!({"role": "assistant", "content": "answer"}),
        json!({"role": "user", "content": "second"}),
    ]);
    let prompt = render::prompt(&req, Some(1000)).unwrap();
    let history = prompt[0]["text"].as_str().unwrap();
    assert!(history.contains("user: first") && history.contains("assistant: answer"));
    assert!(!history.contains("Dial system prompt"));
    assert_eq!(prompt[1], json!({"type": "text", "text": "second"}));
    // A first message has no history to forward.
    let first = chat(vec![json!({"role": "user", "content": "hi"})]);
    assert_eq!(render::prompt(&first, Some(1000)).unwrap().len(), 1);
}

#[test]
fn permission_answer_maps_the_chosen_label_and_rejects_otherwise() {
    let call = format!("{PERMISSION_CALL}1");
    let answered = |content: &str| {
        chat(vec![
            json!({"role": "assistant", "content": "", "tool_calls": [{"id": call}]}),
            json!({"role": "tool", "tool_call_id": call, "content": content}),
        ])
    };
    let allow = answered(
        "User answers:\n{\"id\":\"permission\",\"selectedOptions\":[\"Allow\"],\"timedOut\":false}",
    );
    assert_eq!(
        render::permission_answer(&allow, &call, &options()).as_deref(),
        Some("allow")
    );
    let cancelled = answered("Ask input was cancelled; no answer was committed");
    assert_eq!(
        render::permission_answer(&cancelled, &call, &options()).as_deref(),
        Some("deny")
    );
    // A request that does not answer the parked call leaves it unanswered.
    let unrelated = chat(vec![json!({"role": "user", "content": "never mind"})]);
    assert_eq!(
        render::permission_answer(&unrelated, &call, &options()),
        None
    );
}

#[test]
fn permission_question_lists_agys_options_and_details() {
    let params = json!({"toolCall": {
        "title": "File hello.txt", "kind": "edit",
        "locations": [{"path": "/w/hello.txt"}],
        "content": [{"type": "diff", "path": "/w/hello.txt", "newText": "hi"}],
    }});
    let ask = render::permission_question(&params, &options());
    let question = &ask["questions"][0];
    assert_eq!(question["id"], "permission");
    assert_eq!(
        question["options"],
        json!([{"label": "Allow"}, {"label": "Deny"}])
    );
    assert_eq!(question["recommended"], 0);
    let text = question["question"].as_str().unwrap();
    assert!(text.starts_with("Antigravity wants to: File hello.txt"));
    assert!(text.contains("/w/hello.txt") && text.contains("hi"));
}

#[test]
fn acp_progress_is_not_model_reasoning() {
    let mut turn = super::Turn::default();
    let mut events = Vec::new();
    for update in [
        json!({"sessionUpdate":"agent_thought_chunk","content":{"text":"Considering options"}}),
        json!({"sessionUpdate":"tool_call","toolCallId":"1","title":"Inspect file"}),
        json!({"sessionUpdate":"plan","entries":[{"content":"Inspect file"}]}),
        json!({"sessionUpdate":"agent_message_chunk","content":{"text":"Done"}}),
    ] {
        super::apply_update(&mut turn, &update, &mut None, &mut |event| {
            events.push(event.clone());
            true
        })
        .unwrap();
    }
    assert_eq!(turn.reasoning, "Considering options");
    assert_eq!(turn.text, "Done");
    assert!(
        matches!(events.as_slice(), [super::StreamEvent::Reasoning(thought), super::StreamEvent::ProviderTool(tool), super::StreamEvent::ProviderStatus(plan)] if thought == "Considering options" && tool.summary == "Inspect file" && tool.result.is_none() && plan.contains("[agy] plan:"))
    );
}

#[test]
fn tool_updates_become_one_row_that_settles_once() {
    let mut tools = Vec::new();
    let start = json!({"sessionUpdate": "tool_call", "toolCallId": "a", "title": "Run tests",
        "kind": "execute", "status": "pending", "rawInput": {"command": "cargo test"}});
    let running =
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "a", "status": "in_progress"});
    let done = json!({"sessionUpdate": "tool_call_update", "toolCallId": "a", "status": "completed",
        "content": [{"type": "content", "content": {"type": "text", "text": "ok: 3 passed"}}]});
    let started = render::tool_update(&mut tools, &start).unwrap();
    assert_eq!(
        (started.name.as_str(), started.summary.as_str()),
        ("bash", "Run tests")
    );
    assert_eq!(
        started.arguments,
        json!({"input": {"command": "cargo test"}})
    );
    assert!(started.result.is_none());
    assert_eq!(render::tool_update(&mut tools, &running), None);
    let settled = render::tool_update(&mut tools, &done).unwrap();
    let result = settled.result.unwrap();
    assert_eq!(
        (result.text.as_str(), result.is_error),
        ("ok: 3 passed", false)
    );
    assert_eq!(render::tool_update(&mut tools, &done), None);
    assert_eq!(tools.len(), 1);

    // A tool first seen already failed settles at once; a diff becomes readable text.
    let failed = json!({"sessionUpdate": "tool_call", "toolCallId": "b", "title": "File a.txt",
        "kind": "edit", "status": "failed", "locations": [{"path": "/w/a.txt"}],
        "content": [{"type": "diff", "path": "/w/a.txt", "oldText": "x", "newText": "y"}]});
    let tool = render::tool_update(&mut tools, &failed).unwrap();
    assert_eq!(tool.name, "edit");
    assert_eq!(tool.arguments, json!({"paths": ["/w/a.txt"]}));
    let result = tool.result.unwrap();
    assert_eq!(
        (result.text.as_str(), result.is_error),
        ("/w/a.txt\n-x\n+y", true)
    );
}

#[test]
fn web_search_tool_updates_extract_structured_search_evidence() {
    let mut tools = Vec::new();
    let start = json!({
        "sessionUpdate": "tool_call",
        "toolCallId": "ws1",
        "title": "Search the web",
        "kind": "search",
        "status": "pending",
        "rawInput": {"query": "Rust workspace layering"}
    });
    let started = render::tool_update(&mut tools, &start).unwrap();
    assert_eq!(started.name, "web_search");
    assert_eq!(started.arguments["query"], "Rust workspace layering");
    assert!(started.result.is_none());

    let done = json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": "ws1",
        "status": "completed",
        "content": [{
            "type": "content",
            "content": {
                "type": "text",
                "text": "The search for \"Rust workspace layering\" returned the following summary:\nStrict crate layering prevents cyclic dependencies.\n\nSources:\n[1] [doc.rust-lang.org](https://doc.rust-lang.org/book/)\n[2] [rust-lang.github.io](https://rust-lang.github.io/api-guidelines/)\n[3] [bad](javascript:alert(1))\n"
            }
        }]
    });
    let settled = render::tool_update(&mut tools, &done).unwrap();
    let data = settled.result.as_ref().unwrap().data.as_ref().unwrap();
    assert_eq!(data["provider"], "antigravity");
    assert_eq!(data["cached"], false);
    assert_eq!(data["intent"], "research");
    assert_eq!(
        data["results"],
        json!([
            {
                "title": "doc.rust-lang.org",
                "url": "https://doc.rust-lang.org/book/",
                "snippet": "Strict crate layering prevents cyclic dependencies."
            },
            {
                "title": "rust-lang.github.io",
                "url": "https://rust-lang.github.io/api-guidelines/",
                "snippet": "Strict crate layering prevents cyclic dependencies."
            }
        ])
    );
    assert_eq!(settled.record()["data"], *data);

    // Local code search with locations or path keys must remain `grep`, not `web_search`.
    let local_grep = json!({
        "sessionUpdate": "tool_call",
        "toolCallId": "g1",
        "title": "Search files",
        "kind": "search",
        "status": "completed",
        "locations": [{"path": "/w/src"}],
        "rawInput": {"query": "ProviderTool", "path": "/w/src"}
    });
    let grep = render::tool_update(&mut tools, &local_grep).unwrap();
    assert_eq!(grep.name, "grep");
    assert!(grep.result.unwrap().data.is_none());
}

#[test]
fn finished_turn_records_its_tools_on_the_assistant_message() {
    let mut tools = Vec::new();
    render::tool_update(
        &mut tools,
        &json!({"sessionUpdate": "tool_call", "toolCallId": "a",
        "title": "File a.rs", "kind": "read", "status": "completed"}),
    );
    let turn = super::Turn {
        text: "Done".into(),
        reasoning: String::new(),
        tools,
    };
    let reply = super::finish(turn, &json!({"stopReason": "end_turn"})).unwrap();
    assert!(
        reply.tool_calls.is_empty(),
        "provider tools are never dispatched"
    );
    let message = crate::llm::assistant_message(&reply);
    assert_eq!(
        message["dial_provider_tools"],
        json!([{"id": "a", "name": "read", "summary": "File a.rs", "arguments": {},
            "text": "", "is_error": false}])
    );
}

#[test]
fn an_out_of_quota_notice_is_an_error_not_an_answer() {
    let finish = |text: &str| {
        let turn = super::Turn {
            text: text.into(),
            ..Default::default()
        };
        super::finish(turn, &json!({"stopReason": "end_turn"}))
    };
    let notice = "⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 28h24m44s.";
    for text in [notice.to_owned(), format!("Reading the file.\n{notice}\n")] {
        let error = finish(&text).unwrap_err();
        assert!(matches!(
            crate::llm::errors::classify(&error),
            crate::llm::errors::ErrorClass::QuotaExhausted { .. }
        ));
        assert!(error.to_string().contains("Resets in 28h24m44s"));
    }
    for answer in [
        "The log says: individual quota reached.",
        "⚠ This deletes the file.",
        "",
    ] {
        assert_eq!(finish(answer).unwrap().text, answer);
    }
}

#[test]
fn model_rows_parse_agy_models_output() {
    let text = "Fetching available models...\ngemini-4-neon-high\tGemini 4 Neon (High)\nclaude-opus-5-5-low\tClaude Opus 5.5 (Low)\n";
    assert_eq!(
        render::model_rows(text),
        vec![
            (
                "gemini-4-neon-high".to_owned(),
                "Gemini 4 Neon (High)".to_owned()
            ),
            (
                "claude-opus-5-5-low".to_owned(),
                "Claude Opus 5.5 (Low)".to_owned()
            ),
        ]
    );
    assert!(render::model_rows("Error: Please sign in to view available models.").is_empty());
}

#[test]
fn errors_explain_how_to_sign_in() {
    let text = super::client::describe_error(
        &json!({"code": -32000, "message": "Authentication required"}),
    );
    assert!(text.contains("agy acp --login"), "{text}");
    assert_eq!(super::client::request_key(&json!("1")), "1");
    assert_eq!(super::client::request_key(&json!(7)), "7");
}

#[test]
#[ignore = "runs the installed agy"]
fn live_discover() {
    eprintln!("binary {:?}", super::binary());
    let found = super::discover();
    eprintln!(
        "{:?}",
        found
            .as_ref()
            .map(|(status, models)| (status, models.len()))
    );
}
