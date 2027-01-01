use super::*;
use crate::{RequestId, RpcError};
use serde_json::json;

fn event(body: Value) -> Message {
    Message::Event(Event {
        kind: body["event"].as_str().unwrap().to_owned(),
        body,
    })
}

fn response(method: &str, result: Value) -> Message {
    Message::Response {
        id: RequestId(1),
        method: method.to_owned(),
        result: Ok(result),
    }
}

fn feed(view: &mut Conversation, frames: Vec<Value>) {
    for frame in frames {
        view.apply(&event(frame));
    }
}

#[test]
fn replay_uses_original_prompt_provider_thoughts_and_worker_result() {
    let mut view = Conversation::new();
    view.load_history(None, &[
        json!({"role":"user","content":"draft","dial_turn_draft":{"original":"typed"}}),
        json!({"role":"assistant","dial_provider_content":[{"type":"thinking","thinking":"plan"}]}),
        json!({"role":"tool","tool_call_id":"a","content":"summary","dial_child_tool_result":{"text":"detail","is_error":true}}),
    ]);
    let [
        Entry::User(user),
        Entry::Assistant(answer),
        Entry::Tool(tool),
    ] = view.entries()
    else {
        panic!("unexpected history: {:?}", view.entries());
    };
    assert_eq!(user.text, "typed");
    assert_eq!(answer.reasoning, "plan");
    let result = tool.result.as_ref().unwrap();
    assert_eq!(result.text, "detail");
    assert_eq!(result.succeeded(), Some(false));
}

#[test]
fn omni_notice_matches_live_and_reopened_turns() {
    let mut view = Conversation::default();
    view.load_history(None, &[json!({"role":"user","content":"Fix parser"})]);
    view.apply(&event(json!({"event":"notice","kind":"omni","lane":"divider","message":"Omni · Retrieval: focused search"})));
    let live = view.entries().to_vec();
    assert_eq!(live.len(), 2);
    view.load_history(
        None,
        &[json!({"role":"user","content":"Fix parser","dial_omni":"Retrieval: focused search"})],
    );
    assert_eq!(view.entries(), live);
}

#[test]
fn journal_replay_preserves_each_turn_identity_and_accepts_legacy_prompts() {
    let mut view = Conversation::default();
    view.load_history(
        None,
        &[
            json!({"role":"user","content":"Same question","dial_identity_name":"Atlas"}),
            json!({"role":"assistant","content":"First reply"}),
            json!({"role":"user","content":"Same question","dial_identity_name":"Orion"}),
            json!({"role":"assistant","content":"Second reply"}),
            json!({"role":"user","content":"Older prompt"}),
        ],
    );
    let names: Vec<_> = view
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            Entry::User(prompt) => Some(prompt.identity_name.as_deref()),
            _ => None,
        })
        .collect();
    assert_eq!(names, [Some("Atlas"), Some("Orion"), None]);
}

#[test]
fn background_wait_lives_with_the_running_turn_not_the_transcript() {
    let mut view = Conversation::new();
    view.apply(&event(json!({"event":"ready", "session_id":"s1"})));
    view.push_turn("work", 0, RequestId(1));
    let started_at = view.turn_started_at_ms().expect("running turn has a start");
    let wait = |session: &str, request, state: &str| {
        event(json!({
            "event":"notice", "kind":"wait", "session_id":session, "request_id":request,
            "background_wait":{"state":state, "jobs":["bg1"]}
        }))
    };
    view.apply(&wait("s2", 1, "started"));
    view.apply(&wait("s1", 2, "started"));
    assert!(!view.waiting_for_background());
    view.apply(&wait("s1", 1, "started"));
    assert!(view.waiting_for_background());
    assert_eq!(view.waiting_jobs(), ["bg1"]);
    assert!(view.load_snapshot(&json!({
        "session_id":"s1", "seq":1, "messages":[], "busy":true,
        "pending_approvals":[], "question":null, "todo":[]
    })));
    assert!(view.waiting_for_background());
    assert_eq!(view.turn_started_at_ms(), Some(started_at));
    view.apply(&wait("s1", 1, "ended"));
    assert!(!view.waiting_for_background());
    assert!(view.waiting_jobs().is_empty());
    assert_eq!(view.turn_started_at_ms(), Some(started_at));
    view.apply(&wait("s1", 1, "started"));
    view.apply(&response("send", json!({})));
    assert!(!view.waiting_for_background());
    assert_eq!(view.turn_started_at_ms(), None);
}

#[test]
fn queued_speech_marks_only_the_answer_and_notices_that_will_be_read() {
    let mut view = Conversation::new();
    view.push_user("Check the build", 0);
    feed(
        &mut view,
        vec![
            json!({"event":"text", "delta":"Working on it."}),
            json!({"event":"notice", "kind":"companion_ack", "message":"Checking.", "spoken":true}),
            json!({"event":"notice", "kind":"side_reply", "message":"Still working.", "spoken":false}),
            json!({"event":"text", "delta":"Build passed."}),
        ],
    );
    view.apply(&response(
        "send",
        json!({"text":"Build passed.", "playback_started":true}),
    ));
    view.push_user("What else?", 0);
    view.apply(&response(
        "send",
        json!({"text":"Nothing else.", "playback_started":false}),
    ));
    view.push_user("Summarize", 0);
    view.apply(&response(
        "live_listen",
        json!({"text":"All clear.", "playback_started":true}),
    ));
    let marked: Vec<_> = view
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            Entry::Assistant(answer) if answer.speech_queued => Some(answer.text.as_str()),
            Entry::Notice(notice) if notice.speech_queued => Some(notice.message.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(marked, ["Checking.", "Build passed.", "All clear."]);
}

#[test]
fn a_streamed_turn_becomes_user_assistant_and_tool_rows() {
    let mut view = Conversation::new();
    view.push_user("fix it", 1);
    assert!(view.turn_running());
    feed(
        &mut view,
        vec![
            json!({"event":"reasoning","seq":1,"delta":"think"}),
            json!({"event":"text","seq":2,"delta":"Look"}),
            json!({"event":"text","seq":3,"delta":"ing."}),
            json!({"event":"tool_arguments","seq":4,"id":"c1","name":"read","delta":"{\"path\""}),
            json!({"event":"tool_call","seq":5,"call_id":"c1","name":"read","summary":"read a.rs"}),
            json!({"event":"tool_card","seq":6,"call_id":"c1","label":"Read","target":"a.rs","tone":"tools"}),
            json!({"event":"tool_output","seq":7,"name":"read","delta":"line"}),
            json!({"event":"tool_result","seq":8,"call_id":"c1","name":"read","text":"ok","is_error":false,"status":"ok","changed_paths":["/w/a.rs"]}),
            json!({"event":"text","seq":9,"delta":"Done."}),
        ],
    );
    view.apply(&response("send", json!({"text":"Looking.Done."})));

    let entries = view.entries();
    assert_eq!(entries.len(), 4, "{entries:?}");
    assert_eq!(
        entries[0],
        Entry::User(UserEntry {
            text: "fix it".into(),
            images: 1,
            identity_name: None,
        })
    );
    assert_eq!(
        entries[1],
        Entry::Assistant(AssistantEntry {
            text: "Looking.".into(),
            reasoning: "think".into(),
            streaming: false,
            abandoned: false,
            speech_queued: false,
        })
    );
    let Entry::Tool(tool) = &entries[2] else {
        panic!("tool row expected: {entries:?}")
    };
    assert_eq!(tool.name, "read");
    assert_eq!(tool.summary, "read a.rs");
    assert_eq!(tool.arguments, "{\"path\"");
    assert_eq!(tool.output, "line");
    assert_eq!(tool.card.as_ref().unwrap().target, "a.rs");
    let result = tool.result.as_ref().unwrap();
    assert_eq!(result.status.as_deref(), Some("ok"));
    assert_eq!(result.changed_paths, ["/w/a.rs"]);
    assert!(matches!(&entries[3], Entry::Assistant(a) if a.text == "Done." && !a.streaming));
    assert!(!view.turn_running());
    assert!(!view.needs_reload());
}

#[test]
fn a_turn_without_streamed_text_keeps_the_response_text_and_marks_interruption() {
    let mut view = Conversation::new();
    view.push_user("hi", 0);
    view.apply(&response(
        "send",
        json!({"text":"hello","interrupted":true}),
    ));
    assert!(matches!(&view.entries()[1], Entry::Assistant(a) if a.text == "hello"));
    assert!(
        matches!(&view.entries()[2], Entry::Notice(n) if n.kind.as_deref() == Some("interrupted"))
    );
}

#[test]
fn a_failed_turn_shows_the_error_and_unrelated_responses_change_nothing() {
    let mut view = Conversation::new();
    view.push_user("hi", 0);
    assert!(!view.apply(&response("state", json!({}))));
    view.apply(&Message::Response {
        id: RequestId(2),
        method: "retry".into(),
        result: Err(RpcError {
            code: Some("busy".into()),
            message: "a turn is running".into(),
        }),
    });
    assert_eq!(
        view.entries()[1],
        Entry::Error("busy: a turn is running".into())
    );
    assert!(!view.turn_running());
    assert_eq!(view.turn_outcome(), Some("failed"));
}

#[test]
fn approvals_and_questions_open_and_close() {
    let mut view = Conversation::new();
    feed(
        &mut view,
        vec![
            json!({"event":"approval","approval_id":"a1","tool":"bash","summary":"rm","call_id":"c9"}),
            json!({"event":"question","request":{"question_id":"q1","text":"which?"}}),
        ],
    );
    assert_eq!(view.pending_approvals().len(), 1);
    assert_eq!(view.pending_approvals()[0].call_id.as_deref(), Some("c9"));
    assert_eq!(view.question().unwrap()["text"], "which?");
    assert!(!view.apply(&event(
        json!({"event":"question_closed","question_id":"other","outcome":"answered"})
    )));
    feed(
        &mut view,
        vec![
            json!({"event":"approval_resolved","approval_id":"a1"}),
            json!({"event":"question_closed","question_id":"q1","outcome":"answered"}),
        ],
    );
    assert!(view.pending_approvals().is_empty());
    assert!(view.question().is_none());
}

#[test]
fn history_loads_messages_with_images_reasoning_and_tool_results() {
    let mut view = Conversation::new();
    view.push_user("stale", 0);
    view.load_history(
        Some("s1"),
        &[
            json!({"role":"system","content":"rules"}),
            json!({"role":"user","content":[{"type":"text","text":"see"},{"type":"image_url","image_url":{"url":"data:"}}]}),
            json!({"role":"assistant","content":null,"reasoning_content":"plan","tool_calls":[{"id":"c1","type":"function","function":{"name":"grep","arguments":"{\"q\":1}"}}]}),
            json!({"role":"tool","tool_call_id":"c1","content":"3 hits"}),
            json!({"role":"assistant","content":"found"}),
        ],
    );
    let entries = view.entries();
    assert_eq!(view.session_id(), Some("s1"));
    assert_eq!(entries.len(), 4, "{entries:?}");
    assert_eq!(
        entries[0],
        Entry::User(UserEntry {
            text: "see".into(),
            images: 1,
            identity_name: None,
        })
    );
    assert!(
        matches!(&entries[1], Entry::Assistant(a) if a.reasoning == "plan" && a.text.is_empty())
    );
    let Entry::Tool(tool) = &entries[2] else {
        panic!("tool row expected: {entries:?}")
    };
    assert_eq!(
        (tool.name.as_str(), tool.arguments.as_str()),
        ("grep", "{\"q\":1}")
    );
    assert_eq!(tool.result.as_ref().unwrap().text, "3 hits");
    assert!(matches!(&entries[3], Entry::Assistant(a) if a.text == "found"));
}

#[test]
fn history_shows_provider_run_tools_as_settled_rows_before_the_answer() {
    let mut view = Conversation::new();
    view.load_history(
        Some("s1"),
        &[
            json!({"role":"user","content":"fix it"}),
            json!({"role":"assistant","content":"done","reasoning_content":"think",
                "dial_provider_tools":[
                    {"id":"a","name":"read","summary":"File a.rs","arguments":{"paths":["/w/a.rs"]},"text":"","is_error":false},
                    {"id":"b","name":"bash","summary":"cargo test","arguments":{},"text":"1 failed","is_error":true},
                    {"id":"c","name":"edit","summary":"File b.rs","arguments":{}},
                ]}),
        ],
    );
    let entries = view.entries();
    assert_eq!(entries.len(), 5, "{entries:?}");
    let tools: Vec<&ToolEntry> = entries[1..4]
        .iter()
        .map(|entry| match entry {
            Entry::Tool(tool) => tool.as_ref(),
            other => panic!("tool row expected: {other:?}"),
        })
        .collect();
    assert_eq!(
        tools
            .iter()
            .map(|t| (t.name.as_str(), t.summary.as_str()))
            .collect::<Vec<_>>(),
        [
            ("read", "File a.rs"),
            ("bash", "cargo test"),
            ("edit", "File b.rs")
        ]
    );
    assert_eq!(tools[0].arguments, "{\"paths\":[\"/w/a.rs\"]}");
    assert!(tools.iter().all(|t| t.batch == tools[0].batch));
    assert_eq!(tools[0].result.as_ref().unwrap().succeeded(), Some(true));
    let failed = tools[1].result.as_ref().unwrap();
    assert_eq!(
        (failed.succeeded(), failed.text.as_str()),
        (Some(false), "1 failed")
    );
    // Never finished by the provider: settled with an unknown outcome, not left running.
    assert_eq!(tools[2].result.as_ref().unwrap().succeeded(), None);
    assert!(view.running_tools.is_empty());
    assert!(
        matches!(&entries[4], Entry::Assistant(a) if a.text == "done" && a.reasoning == "think")
    );
}

#[test]
fn a_session_switch_replays_the_new_history() {
    let mut view = Conversation::new();
    feed(
        &mut view,
        vec![
            json!({"event":"ready","session_id":"s1"}),
            json!({"event":"text","delta":"old"}),
            json!({"event":"todo","tasks":[{"content":"x"}]}),
            json!({"event":"active_session","session_id":"s2"}),
            json!({"event":"replay_message","message":{"role":"user","content":"new"}}),
        ],
    );
    assert_eq!(view.session_id(), Some("s2"));
    assert!(view.todo().is_empty());
    assert_eq!(
        view.entries(),
        [Entry::User(UserEntry {
            text: "new".into(),
            images: 0,
            identity_name: None,
        })]
    );
}

#[test]
fn a_sequence_gap_asks_for_history_and_live_state_reload() {
    let mut view = Conversation::new();
    feed(
        &mut view,
        vec![
            json!({"event":"text","seq":1,"delta":"a"}),
            json!({"event":"text","seq":3,"delta":"b"}),
        ],
    );
    assert!(view.needs_reload());
    view.load_history(None, &[]);
    assert!(
        view.needs_reload(),
        "history cannot repair lost live prompts"
    );
    assert!(view.entries().is_empty());
}

#[test]
fn a_disconnect_ends_the_turn_and_drops_live_prompts() {
    let mut view = Conversation::new();
    view.push_user("hi", 0);
    feed(
        &mut view,
        vec![json!({"event":"approval","approval_id":"a1","tool":"bash","summary":"x"})],
    );
    view.apply(&Message::Disconnected {
        outstanding: Vec::new(),
    });
    assert!(!view.turn_running());
    assert_eq!(view.turn_outcome(), None);
    assert!(view.pending_approvals().is_empty());
    assert!(matches!(view.entries().last(), Some(Entry::Error(_))));
}

#[test]
fn unknown_events_are_ignored() {
    let mut view = Conversation::new();
    assert!(!view.apply(&event(json!({"event":"from_the_future","x":1}))));
    assert!(view.entries().is_empty());
}

#[test]
fn recovery_does_not_let_an_older_response_settle_the_active_request() {
    let mut view = Conversation::new();
    view.new_connection(&ready_frame("s1"));
    view.push_turn("next", 0, RequestId(2));
    assert!(view.load_snapshot(&json!({
        "session_id":"s1", "seq":2, "messages":[], "busy":true,
        "pending_approvals":[], "question":null, "todo":[]
    })));
    view.apply(&response("send", json!({"outcome":"completed"})));
    assert!(view.turn_running());
    assert!(!view.load_snapshot(&json!({
        "session_id":"s1", "seq":2, "messages":[], "busy":false,
        "pending_approvals":[], "question":null, "todo":[],
        "latest_run":{"run_id":"old","terminal":{"outcome":"completed"}}
    })));
    assert!(view.turn_running());
    assert_eq!(view.turn_outcome(), None);
}

#[test]
fn only_the_correlated_turn_reply_sets_an_outcome() {
    let mut view = Conversation::new();
    view.new_connection(&ready_frame("s1"));
    view.push_turn("work", 0, RequestId(1));
    feed(
        &mut view,
        vec![
            json!({"event":"run_started","seq":2,"request_id":7,"run_id":"old"}),
            json!({"event":"run_started","seq":3,"request_id":1,"run_id":"current"}),
            json!({"event":"check_passed","seq":4}),
            json!({"event":"turn_files","seq":5,"run_id":"old","run_terminal":{"outcome":"completed"}}),
            json!({"event":"question","seq":4,"request":{"question_id":"stale"}}),
        ],
    );
    assert!(view.question().is_none());
    assert_eq!(view.turn_run_id(), Some("current"));
    for stale in [json!({"session_id":"other"}), json!({"run_id":"old"})] {
        assert!(!view.apply(&response("send", stale)));
    }
    assert!(view.turn_running());
    assert_eq!(view.turn_outcome(), None);
    assert!(view.apply(&response("send", json!({"outcome":"completed"}))));
    assert_eq!(view.turn_run_id(), Some("current"));
    assert_eq!(view.turn_outcome(), Some("completed"));
    assert!(!view.apply(&response("send", json!({"outcome":"failed"}))));
    assert_eq!(view.turn_outcome(), Some("completed"));
    assert!(view.load_snapshot(&json!({
        "session_id":"s1", "seq":8, "messages":[], "busy":false,
        "pending_approvals":[], "question":null, "todo":[],
        "latest_run":{"run_id":"other","terminal":{"outcome":"failed"}}
    })));
    assert_eq!(view.turn_outcome(), None);
    assert_eq!(view.turn_run_id(), None);

    for (result, outcome) in [
        (
            json!({"outcome":"completed","interrupted":true}),
            "interrupted",
        ),
        (json!({"outcome":"incomplete"}), "incomplete"),
        (
            json!({"outcome":"completed","step_limit":true}),
            "incomplete",
        ),
        (json!({"outcome":"needs_input"}), "needs_input"),
        (json!({"text":"done"}), "unknown"),
    ] {
        view.expect_turn(RequestId(1));
        assert_eq!(view.turn_run_id(), None);
        assert_eq!(view.turn_outcome(), None);
        view.apply(&response("retry", result));
        assert_eq!(view.turn_outcome(), Some(outcome));
    }
    view.new_connection(&ready_frame("s1"));
    assert_eq!(view.turn_outcome(), None);
    assert!(!view.apply(&response("send", json!({"outcome":"completed"}))));
}

#[test]
fn guest_turn_uses_the_nested_outcome_not_rpc_success() {
    let mut view = Conversation::new();
    view.apply(&event(
        json!({"event":"run_started","request_id":null,"run_id":"guest"}),
    ));
    assert!(!view.apply(&response("send", json!({"outcome":"completed"}))));
    assert!(view.turn_running());
    view.apply(&event(
        json!({"event":"collaboration_turn","outcome":"completed",
        "result":{"run_id":"guest","outcome":"incomplete"}}),
    ));
    assert!(!view.turn_running());
    assert_eq!(view.turn_outcome(), Some("incomplete"));
    assert_eq!(view.turn_run_id(), Some("guest"));
}

#[test]
fn unrelated_turn_responses_do_not_settle_the_tracked_turn() {
    let mut view = Conversation::new();
    view.push_turn("fix it", 0, RequestId(5));
    let busy = Message::Response {
        id: RequestId(2),
        method: "retry".into(),
        result: Err(RpcError {
            code: Some("busy".into()),
            message: "a turn is running".into(),
        }),
    };
    assert!(!view.apply(&busy));
    assert!(view.turn_running());
    assert_eq!(view.entries().len(), 1);
    view.apply(&Message::Response {
        id: RequestId(5),
        method: "send".into(),
        result: Ok(json!({"text":"done"})),
    });
    assert!(!view.turn_running());
    assert!(matches!(view.entries().last(), Some(Entry::Assistant(a)) if a.text == "done"));
}

#[test]
fn a_retried_answer_is_kept_when_an_earlier_attempt_streamed_text() {
    let mut view = Conversation::new();
    view.push_user("hi", 0);
    feed(
        &mut view,
        vec![json!({"event":"text","seq":1,"delta":"partial"})],
    );
    view.apply(&response("send", json!({"text":"partial"})));
    view.expect_turn(RequestId(2));
    view.apply(&Message::Response {
        id: RequestId(2),
        method: "retry".into(),
        result: Ok(json!({"text":"full answer"})),
    });
    let entries = view.entries();
    assert_eq!(entries.len(), 3, "{entries:?}");
    assert!(matches!(&entries[1], Entry::Assistant(a) if a.text == "partial"));
    assert!(matches!(&entries[2], Entry::Assistant(a) if a.text == "full answer"));
}

#[test]
fn tool_result_keeps_effects_and_structured_data() {
    let mut view = Conversation::new();
    feed(
        &mut view,
        vec![
            json!({"event":"tool_call","seq":1,"call_id":"c1","name":"bash","summary":"sleep"}),
            json!({"event":"tool_result","seq":2,"call_id":"c1","name":"bash","text":"timed out","is_error":true,"status":"timeout","effects":"unknown","process":{"started":true,"timed_out":true},"data":{"exit_code":124},"changed_paths":[]}),
        ],
    );
    let Entry::Tool(tool) = &view.entries()[0] else {
        panic!("tool row expected: {:?}", view.entries())
    };
    let result = tool.result.as_ref().expect("settled");
    assert_eq!(result.effects.as_deref(), Some("unknown"));
    assert_eq!(
        result.process,
        Some(json!({"started":true,"timed_out":true}))
    );
    assert_eq!(result.data, Some(json!({"exit_code":124})));
}

#[test]
fn replay_keeps_tool_paths_and_effects_from_execution_metadata() {
    let mut view = Conversation::new();
    let counts = json!([{"path":"/w/a.rs","added":4,"removed":2}]);
    view.load_history(None, &[
        json!({"role":"assistant","tool_calls":[
            {"id":"c1","function":{"name":"edit","arguments":"{}"}},
            {"id":"c2","function":{"name":"write","arguments":"{}"}}
        ]}),
        json!({"role":"tool","tool_call_id":"c1","content":"edited",
            "dial_execution":{"effects":"known","changed_paths":["/w/a.rs"],"observed_paths":["/w/b.rs"]},
            "dial_line_counts":counts,"dial_evidence":{"outcome":{"ran":true}}}),
        json!({"role":"tool","tool_call_id":"c2","content":"written","dial_line_counts":counts}),
    ]);
    let [Entry::Tool(tool), Entry::Tool(write)] = view.entries() else {
        panic!("two tool rows expected")
    };
    let result = tool.result.as_ref().expect("settled");
    assert_eq!(result.changed_paths, ["/w/a.rs"]);
    assert_eq!(result.observed_paths, ["/w/b.rs"]);
    assert_eq!(result.effects.as_deref(), Some("known"));
    assert_eq!(result.data, Some(json!({"ran":true,"line_counts":counts})));
    assert_eq!(
        write.result.as_ref().expect("settled").data,
        Some(json!({"line_counts":counts}))
    );
}

#[test]
fn replay_keeps_controller_command_and_check_outcomes() {
    let mut view = Conversation::new();
    let process = json!({"started": true, "exit_code": 1});
    let check =
        json!({"results":[{"command":"cargo test","status":"passed","ran":true,"reused":false}]});
    view.load_history(None, &[
        json!({"role":"assistant","tool_calls":[
            {"id":"c1","function":{"name":"bash","arguments":"{}"}},
            {"id":"c2","function":{"name":"verify","arguments":"{}"}}
        ]}),
        json!({"role":"tool","tool_call_id":"c1","content":"command output","dial_execution_status":"error","dial_execution":{"process":process}}),
        json!({"role":"tool","tool_call_id":"c2","content":"check output","is_error":false,"dial_verify":check}),
    ]);
    let [Entry::Tool(shell), Entry::Tool(verify)] = view.entries() else {
        panic!("expected two tools")
    };
    let shell = shell.result.as_ref().unwrap();
    assert_eq!(shell.succeeded(), Some(false));
    assert_eq!(shell.process, Some(process));
    assert_eq!(verify.result.as_ref().unwrap().data, Some(check));
}

#[test]
fn replay_preserves_typed_invocation_failure_without_parsing_text() {
    let mut view = Conversation::new();
    let outcome = json!({"call_form":{"kind":"invalid_arguments","executed":false}});
    view.load_history(None, &[
        json!({"role":"assistant","tool_calls":[{"id":"c","function":{"name":"eval","arguments":"{}"}}]}),
        json!({"role":"tool","tool_call_id":"c","content":"details","is_error":true,"dial_evidence":{"outcome":outcome}}),
    ]);
    let [Entry::Tool(row)] = view.entries() else {
        panic!("expected a tool row")
    };
    let result = row.result.as_ref().unwrap();
    assert_eq!(result.succeeded(), Some(false));
    assert_eq!(result.data.as_ref(), Some(&outcome));
}

#[test]
fn a_session_switch_forgets_tool_rows_so_call_ids_do_not_reattach() {
    let mut view = Conversation::new();
    feed(
        &mut view,
        vec![
            json!({"event":"tool_call","seq":1,"call_id":"c1","name":"read","summary":"old"}),
            json!({"event":"active_session","seq":2,"session_id":"s2"}),
            json!({"event":"tool_result","seq":3,"call_id":"c1","name":"read","text":"new","is_error":false}),
        ],
    );
    assert_eq!(view.entries().len(), 1, "{:?}", view.entries());
    let Entry::Tool(tool) = &view.entries()[0] else {
        panic!("tool row expected: {:?}", view.entries())
    };
    assert!(tool.summary.is_empty());
    assert_eq!(tool.result.as_ref().map(|r| r.text.as_str()), Some("new"));
}

#[test]
fn an_automatic_retry_abandons_the_streamed_attempt_and_streams_a_fresh_row() {
    let mut view = Conversation::new();
    view.push_turn("hi", 0, RequestId(5));
    feed(
        &mut view,
        vec![
            json!({"event":"reasoning","seq":1,"delta":"plan"}),
            json!({"event":"text","seq":2,"delta":"partial"}),
            json!({"event":"notice","seq":3,"kind":"retry","lane":"context","message":"Provider retry"}),
            json!({"event":"text","seq":4,"delta":"fresh"}),
        ],
    );
    let entries = view.entries();
    assert_eq!(entries.len(), 4, "{entries:?}");
    assert!(matches!(
        &entries[1],
        Entry::Assistant(a) if a.text == "partial" && a.reasoning == "plan" && a.abandoned && !a.streaming
    ));
    assert!(matches!(&entries[2], Entry::Notice(n) if n.kind.as_deref() == Some("retry")));
    assert!(matches!(
        &entries[3],
        Entry::Assistant(a) if a.text == "fresh" && !a.abandoned && a.streaming
    ));
    // The response text must not replace what the attempt streamed after the boundary.
    view.apply(&Message::Response {
        id: RequestId(5),
        method: "send".into(),
        result: Ok(json!({"text":"fresh"})),
    });
    assert_eq!(view.entries().len(), 4);
    assert!(!view.turn_running());
}

#[test]
fn an_abandoned_attempt_is_not_the_response_fallback_and_unrelated_replies_are_ignored() {
    let mut view = Conversation::new();
    view.push_turn("hi", 0, RequestId(5));
    feed(
        &mut view,
        vec![
            json!({"event":"text","seq":1,"delta":"partial"}),
            json!({"event":"notice","seq":2,"kind":"retry","lane":"context","message":"Provider retry"}),
        ],
    );
    let busy = Message::Response {
        id: RequestId(2),
        method: "retry".into(),
        result: Err(RpcError {
            code: Some("busy".into()),
            message: "a turn is running".into(),
        }),
    };
    assert!(!view.apply(&busy));
    assert!(view.turn_running());
    view.apply(&Message::Response {
        id: RequestId(5),
        method: "send".into(),
        result: Ok(json!({"text":"final answer"})),
    });
    let entries = view.entries();
    assert_eq!(entries.len(), 4, "{entries:?}");
    assert!(matches!(&entries[1], Entry::Assistant(a) if a.text == "partial" && a.abandoned));
    assert!(matches!(
        &entries[3],
        Entry::Assistant(a) if a.text == "final answer" && !a.abandoned && !a.streaming
    ));
}

#[test]
fn post_inference_suffix_merges_into_the_closing_assistant_answer() {
    let mut view = Conversation::new();
    view.push_turn("build it", 0, RequestId(7));
    feed(
        &mut view,
        vec![
            json!({"event":"tool_call","seq":1,"call_id":"c1","name":"edit","summary":"edit a.rs"}),
            json!({"event":"tool_result","seq":2,"call_id":"c1","name":"edit","text":"ok","is_error":false}),
            json!({"event":"reasoning","seq":3,"delta":"checking results"}),
            json!({"event":"text","seq":4,"delta":"Implemented the verified action primitive."}),
            json!({"event":"inference_done","seq":5,"id":"inf-1"}),
            json!({"event":"notice","seq":6,"kind":"status","message":"Changed a.rs"}),
            json!({"event":"text","seq":7,"delta":"\n\nVisual inspection was not completed for the latest result."}),
        ],
    );
    let final_text = "Implemented the verified action primitive.\n\nVisual inspection was not completed for the latest result.";
    view.apply(&Message::Response {
        id: RequestId(7),
        method: "send".into(),
        result: Ok(json!({"text": final_text, "playback_started": true})),
    });

    let answers: Vec<_> = view
        .entries()
        .iter()
        .filter_map(|e| match e {
            Entry::Assistant(a) => Some((a.text.as_str(), a.reasoning.as_str(), a.speech_queued)),
            _ => None,
        })
        .collect();
    assert_eq!(answers, [(final_text, "checking results", true)]);
}

#[test]
fn post_inference_suffix_merges_across_a_completion_gate_check() {
    // The completion gate can run a check after the answer and before the suffix arrives; the
    // check is the engine's, not a model call, so it must not leave the answer folded as a note.
    let mut view = Conversation::new();
    view.push_turn("build it", 0, RequestId(9));
    feed(
        &mut view,
        vec![
            json!({"event":"tool_call","seq":1,"call_id":"c1","name":"edit","summary":"edit a.rs"}),
            json!({"event":"tool_result","seq":2,"call_id":"c1","name":"edit","text":"ok","is_error":false}),
            json!({"event":"text","seq":3,"delta":"Implemented it."}),
            json!({"event":"inference_done","seq":4,"id":"inf-1"}),
            json!({"event":"tool_call","seq":5,"call_id":"focused-check:cargo check: .","name":"bash","summary":"cargo check"}),
            json!({"event":"tool_result","seq":6,"call_id":"focused-check:cargo check: .","name":"bash","text":"ok","is_error":false}),
            json!({"event":"text","seq":7,"delta":"\n\nVisual inspection was not completed for the latest result."}),
        ],
    );
    let final_text =
        "Implemented it.\n\nVisual inspection was not completed for the latest result.";
    view.apply(&Message::Response {
        id: RequestId(9),
        method: "send".into(),
        result: Ok(json!({"text": final_text})),
    });
    let kinds: Vec<_> = view
        .entries()
        .iter()
        .map(|e| match e {
            Entry::Assistant(a) => format!("answer:{}", a.text),
            Entry::Tool(t) => format!("tool:{}", t.call_id),
            Entry::User(_) => "user".into(),
            _ => "other".into(),
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "user".to_owned(),
            "tool:c1".into(),
            "tool:focused-check:cargo check: .".into(),
            format!("answer:{final_text}"),
        ]
    );
}

#[test]
fn unstreamed_final_answer_after_earlier_tool_narration_is_still_shown() {
    let mut view = Conversation::new();
    view.push_turn("do it", 0, RequestId(8));
    feed(
        &mut view,
        vec![
            json!({"event":"text","seq":1,"delta":"Checking files."}),
            json!({"event":"inference_done","seq":2,"id":"inf-1"}),
            json!({"event":"tool_call","seq":3,"call_id":"c1","name":"read","summary":"read a.rs"}),
            json!({"event":"tool_result","seq":4,"call_id":"c1","name":"read","text":"ok","is_error":false}),
        ],
    );
    view.apply(&Message::Response {
        id: RequestId(8),
        method: "send".into(),
        result: Ok(json!({"text": "All done."})),
    });

    let answers: Vec<_> = view
        .entries()
        .iter()
        .filter_map(|e| match e {
            Entry::Assistant(a) => Some(a.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(answers, ["Checking files.", "All done."]);
}

#[test]
fn same_name_tool_output_and_progress_route_by_call_id() {
    let mut view = Conversation::new();
    feed(
        &mut view,
        vec![
            json!({"event":"tool_call","seq":1,"call_id":"c1","name":"bash","summary":"first"}),
            json!({"event":"tool_call","seq":2,"call_id":"c2","name":"bash","summary":"second"}),
            json!({"event":"tool_output","seq":3,"call_id":"c1","name":"bash","delta":"a"}),
            json!({"event":"tool_output","seq":4,"call_id":"c2","name":"bash","delta":"b"}),
            json!({"event":"tool_progress","seq":5,"call_id":"c1","name":"bash","text":"step 1"}),
            json!({"event":"tool_progress","seq":6,"call_id":"c1","name":"bash","text":"step 2"}),
            json!({"event":"tool_progress","seq":7,"call_id":"c2","name":"bash","text":"other"}),
            json!({"event":"tool_result","seq":8,"call_id":"c2","name":"bash","text":"done","is_error":false}),
            json!({"event":"tool_progress","seq":9,"call_id":"c2","name":"bash","text":"late"}),
        ],
    );
    let tools: Vec<&ToolEntry> = view
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            Entry::Tool(tool) => Some(tool.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(tools.len(), 2, "{:?}", view.entries());
    assert_eq!(tools[0].call_id, "c1");
    assert_eq!(tools[0].output, "a");
    assert_eq!(tools[0].progress.as_deref(), Some("step 2"));
    assert!(tools[0].result.is_none());
    assert_eq!(tools[1].call_id, "c2");
    assert_eq!(tools[1].output, "b");
    assert!(
        tools[1].progress.is_none(),
        "a settled call has no live status"
    );
    assert!(tools[1].result.is_some());
}

fn ready_frame(session: &str) -> Ready {
    Ready::parse(json!({
        "event": "ready",
        "seq": 1,
        "session_id": session,
        "protocol_version": 2,
        "methods": [],
    }))
    .expect("a ready frame parses")
}

/// One reconnect scenario: the old connection's `(seq, delta)` text events, then a new connection
/// in `session` whose events follow `new_connection`.
struct Reconnect {
    name: &'static str,
    old: &'static [(u64, &'static str)],
    session: &'static str,
    new: &'static [(u64, &'static str)],
    reload: bool,
    /// The assistant rows shown afterwards. A new connection settles the streamed answer, so text
    /// from the new connection starts a new row.
    rows: &'static [&'static str],
}

/// Reconnect continuity versus reload gaps. The view starts in session `s1`, as a loaded history
/// does, so a reconnect to `s1` keeps its rows and a reconnect to `s2` replaces them.
#[test]
fn a_reconnect_continues_the_sequence_unless_events_were_lost() {
    let cases = [
        Reconnect {
            name: "same session, contiguous seq from ready",
            old: &[(2, "a"), (3, "b")],
            session: "s1",
            new: &[(2, "c"), (3, "d")],
            reload: false,
            rows: &["ab", "cd"],
        },
        Reconnect {
            name: "a gap on the new connection asks for a reload",
            old: &[(2, "a"), (3, "b")],
            session: "s1",
            new: &[(2, "c"), (4, "d")],
            reload: true,
            rows: &["ab", "cd"],
        },
        Reconnect {
            name: "a gap on the old connection survives the reconnect",
            old: &[(2, "a"), (4, "b")],
            session: "s1",
            new: &[(2, "c")],
            reload: true,
            rows: &["ab", "c"],
        },
        Reconnect {
            name: "a different session replaces the rows and needs no reload",
            old: &[(2, "a"), (3, "b")],
            session: "s2",
            new: &[(2, "c")],
            reload: false,
            rows: &["c"],
        },
    ];
    let frames = |pairs: &[(u64, &str)]| {
        pairs
            .iter()
            .map(|(seq, delta)| json!({"event":"text","seq":seq,"delta":delta}))
            .collect::<Vec<_>>()
    };
    for case in cases {
        let mut view = Conversation::new();
        view.load_history(Some("s1"), &[]);
        feed(&mut view, frames(case.old));
        view.new_connection(&ready_frame(case.session));
        assert_eq!(view.session_id(), Some(case.session), "{}", case.name);
        feed(&mut view, frames(case.new));
        assert_eq!(view.needs_reload(), case.reload, "{}", case.name);
        let rows: Vec<&str> = view
            .entries()
            .iter()
            .filter_map(|entry| match entry {
                Entry::Assistant(answer) => Some(answer.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(rows, case.rows, "{}", case.name);
    }
}

/// A reconnect voids the old connection's ids: its approvals, question and turn. The rows and the
/// tool results already shown stay, and the streaming answer and running tool are settled.
#[test]
fn a_new_connection_voids_its_prompts_and_settles_its_turn_without_losing_history() {
    let mut view = Conversation::new();
    view.load_history(Some("s1"), &[json!({"role":"user","content":"earlier"})]);
    view.push_turn("now", 0, RequestId(7));
    feed(
        &mut view,
        vec![
            json!({"event":"text","seq":2,"delta":"half"}),
            json!({"event":"tool_call","seq":3,"call_id":"c1","name":"bash","summary":"sleep"}),
            json!({"event":"tool_progress","seq":4,"call_id":"c1","name":"bash","text":"step 1"}),
            json!({"event":"approval","seq":5,"approval_id":"a1","tool":"bash","summary":"rm"}),
            json!({"event":"question","seq":6,"request":{"question_id":"q1"}}),
        ],
    );
    let shown = view.entries().len();

    view.new_connection(&ready_frame("s1"));

    assert!(view.pending_approvals().is_empty(), "approval ids are void");
    assert!(view.question().is_none(), "question ids are void");
    assert!(
        !view.turn_running(),
        "the old turn cannot be settled by the new connection"
    );
    assert!(!view.needs_reload());
    let entries = view.entries();
    assert_eq!(
        entries.len(),
        shown + 1,
        "history stays and one error row is added"
    );
    assert!(matches!(entries.last(), Some(Entry::Error(_))));
    assert!(entries.iter().any(|entry| matches!(
        entry,
        Entry::Assistant(answer) if answer.text == "half" && !answer.streaming
    )));
    let Some(Entry::Tool(tool)) = entries.iter().find(|entry| matches!(entry, Entry::Tool(_)))
    else {
        panic!("the tool row stays: {entries:?}");
    };
    assert!(tool.progress.is_none(), "stale live status is cleared");
    let outcome = tool
        .result
        .as_ref()
        .expect("lost calls have explicit unknown outcomes");
    assert_eq!(outcome.succeeded(), None);
    assert_eq!(outcome.effects.as_deref(), Some("unknown"));

    // A late answer from the old connection cannot resolve the voided approval.
    view.apply(&Message::Event(Event {
        kind: "approval_resolved".into(),
        body: json!({"event":"approval_resolved","approval_id":"a1"}),
    }));
    assert!(view.pending_approvals().is_empty());
}

#[test]
fn historical_outcomes_preserve_metadata_and_do_not_invent_success() {
    assert!(ToolOutcome::default().is_error);
    assert_eq!(ToolOutcome::default().succeeded(), None);
    for (metadata, expected_error, status, succeeded) in [
        (json!({}), true, None, None),
        (json!({"is_error":false}), false, None, Some(true)),
        (json!({"is_error":true}), true, None, Some(false)),
        (
            json!({"is_error":false,"status":"ok"}),
            false,
            Some("ok"),
            Some(true),
        ),
        (json!({"status":"ok"}), false, Some("ok"), Some(true)),
        (json!({"status":"unknown"}), true, Some("unknown"), None),
        (
            json!({"status":"blocked","is_error":false}),
            true,
            Some("blocked"),
            Some(false),
        ),
        (
            json!({"status":"ok","is_error":true}),
            true,
            Some("ok"),
            Some(false),
        ),
        (
            json!({"is_error":true,"status":"timeout","effects":"unknown"}),
            true,
            Some("timeout"),
            Some(false),
        ),
    ] {
        let mut message = json!({"role":"tool","tool_call_id":"c","content":"result"});
        message
            .as_object_mut()
            .unwrap()
            .extend(metadata.as_object().unwrap().clone());
        let mut view = Conversation::new();
        view.load_history(None, &[message]);
        let Entry::Tool(tool) = &view.entries()[0] else {
            panic!("expected tool")
        };
        let result = tool.result.as_ref().unwrap();
        assert_eq!(result.is_error, expected_error);
        assert_eq!(result.status.as_deref(), status);
        assert_eq!(result.succeeded(), succeeded);
        assert_eq!(result.outcome_known, succeeded.is_some());
    }
}

#[test]
fn gap_recovery_requires_a_complete_current_snapshot_and_replaces_live_state() {
    let mut view = Conversation::new();
    feed(
        &mut view,
        vec![
            json!({"event":"ready","session_id":"s1","seq":1}),
            json!({"event":"approval","seq":3,"approval_id":"stale","tool":"bash","summary":"old"}),
            json!({"event":"question","seq":4,"request":{"question_id":"old"}}),
            json!({"event":"todo","seq":5,"tasks":[{"content":"old"}]}),
        ],
    );
    view.push_user("stale turn", 0);
    let snapshot = json!({"session_id":"s1","seq":5,"messages":[{"role":"user","content":"saved"}],
        "busy":false,"pending_approvals":[],"question":null,"todo":[]});
    for key in [
        "session_id",
        "seq",
        "messages",
        "busy",
        "pending_approvals",
        "question",
        "todo",
    ] {
        let mut incomplete = snapshot.clone();
        incomplete.as_object_mut().unwrap().remove(key);
        assert!(!view.load_snapshot(&incomplete), "missing {key}");
        assert!(view.needs_reload());
        assert_eq!(view.pending_approvals()[0].request.approval_id, "stale");
    }
    for (key, invalid) in [
        ("seq", json!(4)),
        ("session_id", json!("other")),
        ("question", json!({})),
        ("pending_approvals", json!([{}])),
    ] {
        let mut malformed = snapshot.clone();
        malformed[key] = invalid;
        assert!(!view.load_snapshot(&malformed));
    }
    assert!(view.load_snapshot(&snapshot));
    assert!(!view.needs_reload());
    assert!(!view.turn_running());
    assert!(view.pending_approvals().is_empty());
    assert!(view.question().is_none());
    assert!(view.todo().is_empty());
    assert!(matches!(&view.entries()[0], Entry::User(user) if user.text == "saved"));
    let mut busy = snapshot;
    busy["busy"] = json!(true);
    busy["pending_approvals"] =
        json!([{"approval_id":"new","tool":"bash","summary":"new","call_id":"c"}]);
    busy["question"] = json!({"question_id":"new"});
    busy["todo"] = json!([{"content":"new"}]);
    assert!(view.load_snapshot(&busy));
    assert!(view.turn_running());
    assert_eq!(view.pending_approvals()[0].call_id.as_deref(), Some("c"));
    assert_eq!(view.question().unwrap()["question_id"], "new");
    assert_eq!(view.todo()[0]["content"], "new");
    feed(
        &mut view,
        vec![json!({"event":"text","seq":6,"delta":"next"})],
    );
    assert!(!view.needs_reload());
}

#[test]
fn tracked_goal_and_remote_completion_settle_only_their_own_turns() {
    let mut view = Conversation::new();
    view.expect_turn(RequestId(1));
    assert!(view.apply(&event(
        json!({"event":"collaboration_turn","outcome":"completed","result":{"text":"remote"}})
    )));
    assert!(view.turn_running());
    assert!(view.apply(&response("goal", json!({"text":"goal done"}))));
    assert!(!view.turn_running());
    assert!(view.apply(&event(
        json!({"event":"collaboration_turn","outcome":"completed","result":{"text":"remote"}})
    )));
    assert!(matches!(view.entries().last(), Some(Entry::Assistant(a)) if a.text == "remote"));
    view.apply(&event(json!({"event":"collaboration_turn","outcome":"failed","error":{"message":"remote failed"}})));
    assert!(matches!(view.entries().last(), Some(Entry::Error(e)) if e == "remote failed"));
}

#[test]
fn an_engine_turn_restored_from_a_snapshot_still_settles() {
    let mut view = Conversation::new();
    view.apply(&event(json!({"event":"ready","session_id":"s1","seq":1})));
    assert!(!view.engine_turn());
    assert!(view.load_snapshot(&json!({
        "session_id":"s1","seq":4,"messages":[],"busy":true,"pending_approvals":[],
        "question":null,"todo":[]
    })));
    assert!(view.engine_turn());
    view.apply(&event(
        json!({"event":"collaboration_turn","seq":5,"session_id":"s1",
        "outcome":"completed","result":{"session_id":"s1","outcome":"completed","text":"done"}}),
    ));
    assert!(!view.turn_running());
    view.push_turn("next", 0, RequestId(1));
    assert!(!view.engine_turn());
}

#[test]
fn edit_previews_replace_only_live_argument_drafts() {
    let mut view = Conversation::new();
    view.push_turn("edit", 0, RequestId(1));
    let preview = |id: &str, text: &str| {
        event(json!({"event":"edit_preview","id":id,"text":text,"request_id":1}))
    };
    let drafts = |view: &Conversation| {
        view.entries()
            .iter()
            .filter_map(|entry| match entry {
                Entry::Tool(tool) => tool.edit_preview.clone(),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(!view.apply(&preview("unknown", "orphan")));
    for id in ["a", "b"] {
        view.apply(&event(
            json!({"event":"tool_arguments","id":id,"name":"edit","delta":"{"}),
        ));
        assert!(view.apply(&preview(id, id)));
    }
    assert!(!view.apply(&event(
        json!({"event":"edit_preview","id":"a","text":"wrong turn","request_id":2})
    )));
    assert_eq!(drafts(&view), ["a", "b"]);
    view.apply(&preview("a", "new"));
    assert_eq!(drafts(&view), ["new", "b"]);
    view.apply(&preview("a", ""));
    assert_eq!(drafts(&view), ["b"]);
    view.apply(&preview("a", "again"));
    view.apply(&event(
        json!({"event":"tool_call","call_id":"b","name":"edit"}),
    ));
    assert!(!view.apply(&preview("b", "late")));
    assert_eq!(drafts(&view), ["again"]);
    for boundary in [
        event(json!({"event":"inference_done"})),
        event(json!({"event":"notice","kind":"retry"})),
        response("send", json!({"interrupted":true})),
    ] {
        let mut ended = view.clone();
        ended.apply(&boundary);
        assert!(drafts(&ended).is_empty(), "{boundary:?}");
        assert!(!ended.apply(&preview("a", "late")), "{boundary:?}");
    }
}

#[test]
fn retry_discards_all_assistant_fragments_and_only_unexecuted_tool_drafts() {
    let mut view = Conversation::new();
    view.push_user("go", 0);
    feed(
        &mut view,
        vec![
            json!({"event":"text","delta":"first"}),
            json!({"event":"notice","message":"context"}),
            json!({"event":"text","delta":"second"}),
            json!({"event":"tool_arguments","id":"draft","name":"write","delta":"{"}),
            json!({"event":"tool_call","call_id":"executed","name":"bash","summary":"run"}),
            json!({"event":"tool_result","call_id":"executed","text":"done","status":"ok","effects":"known"}),
            json!({"event":"notice","kind":"retry","message":"retry"}),
        ],
    );
    assert!(
        view.entries()
            .iter()
            .filter_map(|e| match e {
                Entry::Assistant(a) => Some(a),
                _ => None,
            })
            .all(|a| a.abandoned && !a.streaming)
    );
    let draft = view
        .entries()
        .iter()
        .find_map(|e| match e {
            Entry::Tool(t) if t.call_id == "draft" => Some(t),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        draft.result.as_ref().unwrap().effects.as_deref(),
        Some("none")
    );
    let executed = view
        .entries()
        .iter()
        .find_map(|e| match e {
            Entry::Tool(t) if t.call_id == "executed" => Some(t),
            _ => None,
        })
        .unwrap();
    assert_eq!(executed.result.as_ref().unwrap().succeeded(), Some(true));
}

#[test]
fn disconnect_invalidates_live_tools_with_unknown_outcomes() {
    let mut view = Conversation::new();
    feed(
        &mut view,
        vec![
            json!({"event":"tool_call","call_id":"c","name":"bash"}),
            json!({"event":"tool_progress","call_id":"c","text":"still running"}),
        ],
    );
    view.apply(&Message::Disconnected {
        outstanding: Vec::new(),
    });
    let Entry::Tool(tool) = &view.entries()[0] else {
        panic!()
    };
    assert!(tool.progress.is_none());
    let result = tool.result.as_ref().unwrap();
    assert_eq!(result.succeeded(), None);
    assert_eq!(result.effects.as_deref(), Some("unknown"));
}

#[test]
fn completed_inference_keeps_earlier_rounds_out_of_later_retry_discard() {
    // Both boundary forms: the tree node, and `inference_done` without tree events.
    for boundary in [
        json!({"event":"state_node","node":{"kind":"inference","parent":null,"result":{"phase":"completed"}}}),
        json!({"event":"inference_done","id":"inference-1"}),
    ] {
        let mut view = Conversation::new();
        feed(
            &mut view,
            vec![
                json!({"event":"text","delta":"earlier"}),
                boundary.clone(),
                json!({"event":"text","delta":"partial"}),
                json!({"event":"notice","kind":"retry","message":"retry"}),
            ],
        );
        let answers: Vec<_> = view
            .entries()
            .iter()
            .filter_map(|entry| match entry {
                Entry::Assistant(a) => Some((a.text.as_str(), a.abandoned)),
                _ => None,
            })
            .collect();
        assert_eq!(
            answers,
            [("earlier", false), ("partial", true)],
            "{boundary}"
        );
    }
}

#[test]
fn anchored_model_requests_end_a_batch_but_a_workers_do_not() {
    let call = |id: &str| json!({"event":"tool_call","call_id":id,"name":"read","summary":""});
    let node = |id: &str, kind: &str, parent: &str| json!({"event":"state_node","node":{"id":id,"kind":kind,"parent":parent,"result":{"phase":"completed"}}});
    let mut view = Conversation::new();
    feed(
        &mut view,
        vec![
            // Session nodes hang off the journal entry they follow, not off another node.
            call("a"),
            node("runtime-1", "inference", "entry-1"),
            call("b"),
            node("runtime-2", "worker", "entry-2"),
            node("runtime-3", "inference", "runtime-2"),
            call("c"),
            node("runtime-4", "inference", "entry-2"),
            call("d"),
        ],
    );
    let batches = batches(&view);
    assert_ne!(batches[0], batches[1], "a completed request ends its batch");
    assert_eq!(batches[1], batches[2], "a worker's request does not");
    assert_ne!(batches[2], batches[3]);
}

/// Batch numbers of the tool rows, in order.
fn batches(view: &Conversation) -> Vec<u32> {
    view.entries()
        .iter()
        .filter_map(|entry| match entry {
            Entry::Tool(tool) => Some(tool.batch),
            _ => None,
        })
        .collect()
}

#[test]
fn calls_from_one_model_response_share_a_batch() {
    let call = |id: &str| json!({"event":"tool_call","call_id":id,"name":"read","summary":""});
    let args = |id: &str| json!({"event":"tool_arguments","id":id,"name":"read","delta":"{}"});
    let result =
        |id: &str| json!({"event":"tool_result","call_id":id,"text":"ok","is_error":false});
    let done = json!({"event":"inference_done","id":"i"});
    // Calls reported before their response's boundary, with streamed arguments.
    let mut view = Conversation::new();
    feed(
        &mut view,
        vec![
            args("a"),
            args("b"),
            call("a"),
            call("b"),
            done.clone(),
            result("a"),
            result("b"),
            args("c"),
            call("c"),
            done.clone(),
            result("c"),
            args("d"),
            args("e"),
            call("d"),
            call("e"),
            done.clone(),
        ],
    );
    let live = batches(&view);
    assert_eq!(live[0], live[1]);
    assert_ne!(live[1], live[2]);
    assert_ne!(live[2], live[3]);
    assert_eq!(live[3], live[4]);
    // Calls reported after their response's boundary, without streamed arguments.
    let mut view = Conversation::new();
    feed(
        &mut view,
        vec![
            done.clone(),
            call("a"),
            call("b"),
            result("a"),
            result("b"),
            done.clone(),
            call("c"),
            result("c"),
            done.clone(),
            call("d"),
            call("e"),
        ],
    );
    let after = batches(&view);
    assert_eq!(after[0], after[1]);
    assert_ne!(after[1], after[2]);
    assert_ne!(after[2], after[3]);
    assert_eq!(after[3], after[4]);
    // History: each assistant message's calls are one batch, even back to back.
    let message = |ids: &[&str]| {
        json!({"role":"assistant","content":"","tool_calls":
        ids.iter().map(|id| json!({"id":id,"function":{"name":"read","arguments":"{}"}})).collect::<Vec<_>>()})
    };
    let mut view = Conversation::new();
    view.load_history(
        Some("s1"),
        &[message(&["a", "b"]), message(&["c"]), message(&["d", "e"])],
    );
    let history = batches(&view);
    assert_eq!(history[0], history[1]);
    assert_ne!(history[1], history[2]);
    assert_ne!(history[2], history[3]);
    assert_eq!(history[3], history[4]);
}

#[test]
fn harness_written_user_records_never_show_as_the_users_words() {
    let mut view = Conversation::default();
    let summary = json!({"role":"user","dial_compaction_summary":true,
        "content":"<summary>\nSummary of the earlier conversation (older messages were compacted away):\nold\n</summary>"});
    let legacy = json!({"role":"user",
        "content":"<summary>\nSummary of the earlier conversation (older messages were compacted away):\nold\n</summary>"});
    let carry = json!({"role":"user","dial_compaction_critical":true,"content":"Exact session-control carry"});
    let files =
        json!({"role":"user","dial_compaction_files":true,"content":"Current content of files"});
    let hidden = json!({"role":"user","dial_portable_rules":true,"content":"rules"});
    let companion =
        json!({"role":"user","dial_companion_notice":true,"content":"Internal delegation prompt"});
    let reminder = json!({"role":"user","dial_reminder":true,
        "content":"<dial-notice kind=\"x\">Check the build</dial-notice>"});
    let typed = json!({"role":"user","content":"Your tool call was unreadable: my example", "dial_structured_text":true});
    let messages = [
        summary, legacy, carry, files, hidden, companion, reminder, typed,
    ];
    view.load_history(None, &messages);
    let users: Vec<&str> = view
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            Entry::User(user) => Some(user.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(users, ["Your tool call was unreadable: my example"]);
    let notices: Vec<(&str, Option<&str>)> = view
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            Entry::Notice(notice) => Some((notice.message.as_str(), notice.lane.as_deref())),
            _ => None,
        })
        .collect();
    assert_eq!(notices.len(), 5, "{notices:?}");
    assert_eq!(
        notices[0],
        ("Earlier conversation was compacted", Some("divider"))
    );
    assert_eq!(notices[4], ("Check the build", Some("context")));
    let harness: Vec<bool> = messages.iter().map(is_harness_message).collect();
    assert_eq!(harness, [true, true, true, true, true, true, true, false]);
}

#[test]
fn a_stop_announced_as_a_notice_shows_once_as_the_reply() {
    let mut view = Conversation::new();
    view.push_user("try again", 0);
    let stop = "Stopped: the request is too large.";
    view.apply(&event(
        json!({"event":"notice","kind":"recovery","message":"compacting and retrying"}),
    ));
    view.apply(&event(json!({"event":"notice","message":stop})));
    view.apply(&response("send", json!({"text":stop})));
    let copies = view
        .entries()
        .iter()
        .filter(|entry| match entry {
            Entry::Notice(n) => n.message == stop,
            Entry::Assistant(a) => a.text == stop,
            _ => false,
        })
        .count();
    assert_eq!(copies, 1, "{:?}", view.entries());
    assert!(matches!(view.entries().last(), Some(Entry::Assistant(a)) if a.text == stop));
    assert!(
        matches!(&view.entries()[1], Entry::Notice(n) if n.message == "compacting and retrying")
    );
}

#[test]
fn event_operation_exposes_structured_lifecycle_view_when_present() {
    let Message::Event(waiting) = event(json!({
        "event": "approval",
        "approval_id": "a1",
        "tool": "bash",
        "summary": "run tests",
        "operation": {
            "state": "waiting",
            "reason": "approval_required",
            "available_actions": ["approve_once", "deny", "cancel"]
        }
    })) else {
        panic!("expected Event");
    };
    let op = waiting.operation().expect("operation view present");
    assert_eq!(op.state, dial_protocol::OperationState::Waiting);
    assert_eq!(
        op.reason,
        Some(dial_protocol::WaitingReason::ApprovalRequired)
    );
    assert_eq!(
        op.available_actions,
        vec![
            dial_protocol::OperationAction::ApproveOnce,
            dial_protocol::OperationAction::Deny,
            dial_protocol::OperationAction::Cancel,
        ]
    );

    let Message::Event(legacy) =
        event(json!({"event": "tool_result", "name": "read", "text": "ok"}))
    else {
        panic!("expected Event");
    };
    assert_eq!(legacy.operation(), None);

    let Message::Event(malformed) = event(json!({
        "event": "approval",
        "operation": {"state": "waiting", "extra": true}
    })) else {
        panic!("expected Event");
    };
    assert_eq!(malformed.operation(), None);
}
