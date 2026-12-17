//! Invalid tool calls, retries and verified repair guidance.
use super::*;

#[test]
fn oversized_tool_recovery_does_not_abort_the_session() {
    let server = serve(vec![
        Reply::Text("{\"name\": \"read\", \"arguments\": {\"path\": \"a.txt\"}"),
        Reply::Call("read", json!({"path":"a.txt"})),
        Reply::Text("It says hello."),
        Reply::Text("Still available."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.context_window = 200000;
    std::fs::write(e.project.path().join("a.txt"), "hello\n").unwrap();
    std::fs::create_dir_all(&e.layout.state_dir).unwrap();
    let store = Store::open(&e.layout.state_dir, "scripted", "t", &e.config.harness).unwrap();
    let mut a = agent_with(&e, Some(&store), Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let prompt = format!(
        "What does a.txt say? Archive data follows: {}",
        "x".repeat(250 * 1024)
    );
    let report = a.turn(&prompt, &mut ui).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(report.text, "It says hello.");
    assert_eq!(
        ui.calls,
        ["read"],
        "a malformed call must not execute, or replay the repaired call"
    );
    assert!(store.tool_recoveries().unwrap().is_empty());
    assert!(
        server.requests.lock()[1]["messages"]
            .to_string()
            .contains(&prompt)
    );
    let next = a.turn("Are you still available?", &mut ui).unwrap();
    assert_eq!(next.outcome, TurnOutcome::Completed);
    assert_eq!(next.text, "Still available.");
}

#[test]
fn repaired_tool_call_becomes_a_verified_training_recovery() {
    let server = serve(vec![
        // Malformed: no tool-call channel, JSON-looking text.
        Reply::Text("{\"name\": \"read\", \"arguments\": {\"path\": \"a.txt\"}"),
        Reply::Call("read", json!({"path": "a.txt"})),
        Reply::Text("It says hello."),
    ]);
    let e = env(&server.url, "auto");
    std::fs::write(e.project.path().join("a.txt"), "hello\n").unwrap();
    std::fs::create_dir_all(&e.layout.state_dir).unwrap();
    let store = Store::open(&e.layout.state_dir, "scripted", "t", &e.config.harness).unwrap();
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, Some(&store));
    let mut ui = Recorder::default();
    let report = a.turn("what does a.txt say?", &mut ui).unwrap();
    assert_eq!(report.text, "It says hello.");
    assert_eq!(ui.calls, ["read"], "the plain-text call must not execute");
    let recoveries = store.tool_recoveries().unwrap();
    assert_eq!(recoveries.len(), 1, "one verified repair");
    let payload = &recoveries[0].1;
    assert_eq!(payload["failure_kinds"], json!(["text_call"]));
    assert_eq!(payload["rejected"][0]["role"], "assistant");
    assert_eq!(
        payload["rejected"][0]["content"],
        "{\"name\": \"read\", \"arguments\": {\"path\": \"a.txt\"}"
    );
    let root = std::fs::canonicalize(e.project.path()).unwrap();
    assert_eq!(payload["project_root"].as_str(), root.to_str());
    // Training context is the actual pre-failure request, including contract guidance,
    // but never the subsequent correction message.
    assert_eq!(payload["context"], server.requests.lock()[0]["messages"]);
    assert_eq!(
        payload["corrected"]["tool_calls"][0]["function"]["name"],
        "read"
    );
    // The model was told what went wrong before its second attempt.
    let second = &server.requests.lock()[1];
    assert!(
        second["messages"]
            .to_string()
            .contains("Plain-text calls do not run")
    );
}

#[test]
fn repeated_unusable_tool_calls_stop_even_without_a_step_limit() {
    for max_steps in [0, 2] {
        for mode in 0..3 {
            let replies = (0..10)
                .map(|n| {
                    if mode == 0 || (mode == 2 && n % 2 == 0) {
                        Reply::DroppedCall
                    } else {
                        Reply::Text("{\"name\": \"read\", \"arguments\": {\"path\": \"a.txt\"}")
                    }
                })
                .collect();
            let server = serve(replies);
            let mut e = env(&server.url, "auto");
            e.config.harness.max_steps = max_steps;
            let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
            let mut ui = Recorder::default();
            let report = a.turn("Read a.txt", &mut ui).unwrap();
            assert_eq!(report.outcome, TurnOutcome::Incomplete);
            assert!(
                report.text.contains("unusable tool calls"),
                "{}",
                report.text
            );
            assert_eq!(server.requests.lock().len(), 8);
            assert!(ui.calls.is_empty(), "invalid calls must never execute");
        }
    }
}

#[test]
fn valid_calls_reset_unusable_tool_recovery() {
    let mut replies = Vec::new();
    for n in 0..2 {
        for _ in 0..7 {
            replies.push(Reply::DroppedCall);
        }
        replies.push(Reply::Call("read", json!({"path":format!("f{n}.txt")})));
    }
    replies.push(Reply::Text("done"));
    let server = serve(replies);
    let mut e = env(&server.url, "auto");
    e.config.harness.max_steps = 0;
    for n in 0..2 {
        std::fs::write(e.project.path().join(format!("f{n}.txt")), "hello").unwrap();
    }
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = a.turn("Read the numbered files", &mut ui).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(report.text, "done");
    assert_eq!(ui.calls, ["read", "read"]);
    assert_eq!(server.requests.lock().len(), 17);
}

#[test]
fn matching_verified_repairs_become_advisory_context_in_the_user_turn() {
    let server = serve(vec![Reply::Text("Current file inspection is pending.")]);
    let mut e = env(&server.url, "ask");
    e.config.assistance.repair_hints = true;
    std::fs::create_dir_all(&e.layout.state_dir).unwrap();
    let store = Store::open(&e.layout.state_dir, "scripted", "t", &e.config.harness).unwrap();
    let version = store.active().unwrap().id;
    let trajectory = store
        .begin_trajectory(version, "coding", "prior-repair", "prompt")
        .unwrap();
    let project_root = std::fs::canonicalize(e.project.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    store.tool_recovery(trajectory, version, &json!({
        "project_root": project_root,
        "context": [
            {"role":"system","content":"work safely"},
            {"role":"user","content":"Fix the parser for emoji filenames"}
        ],
        "tools": [{"type":"function","function":{"name":"edit","parameters":{"type":"object"}}}],
        "corrected": {"role":"assistant","content":null,"tool_calls":[{
            "id":"repair-1","type":"function",
            "function":{"name":"edit","arguments":"{\"path\":\"private/secret.txt\",\"input\":\"SECRET_VALUE\"}"}
        }]},
        "rejected": [{"role":"assistant","content":"invalid shape"}],
        "failure_kinds": ["schema"]
    })).unwrap();
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, Some(&store));
    let report = a
        .turn(
            "Please fix the parser and emoji filenames",
            &mut Recorder::default(),
        )
        .unwrap();
    assert_eq!(report.text, "Current file inspection is pending.");
    let requests = server.requests.lock();
    let first_request = &requests[0]["messages"];
    assert!(
        !first_request[0]["content"]
            .as_str()
            .unwrap()
            .contains("verified repair patterns"),
        "the system prompt stays fixed"
    );
    let user = first_request
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "user")
        .unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(user.contains("Relevant verified repair patterns"));
    assert!(user.contains("edit") && user.contains("path") && user.contains("schema"));
    assert!(!user.contains("private/secret.txt") && !user.contains("SECRET_VALUE"));
}

#[test]
fn a_tool_call_with_raw_newlines_in_its_arguments_runs_instead_of_being_regenerated() {
    // Local models routinely write real line breaks into JSON strings. This verifies the raw write executes once;
    // The final diff review arrives on the request after the write; the reply below closes the turn.
    let raw = "{\"path\":\"out.txt\",\"content\":\"line one\nline two\n\"}".to_owned();
    assert!(serde_json::from_str::<Value>(&raw).is_err());
    let server = serve(vec![Reply::RawCall("write", raw), Reply::Text("done")]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a.turn("write out.txt", &mut Recorder::default()).unwrap();
    assert_eq!(report.text, "done");
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("out.txt")).unwrap(),
        "line one\nline two\n"
    );
    assert_eq!(
        server.requests.lock().len(),
        2,
        "the raw write runs once; the final diff review rides on the request after it, not a regenerated call"
    );
}
#[test]
fn a_cut_off_tool_call_is_still_refused_and_nothing_is_written() {
    let server = serve(vec![
        Reply::RawCall(
            "write",
            "{\"path\":\"out.txt\",\"content\":\"half a fi".into(),
        ),
        Reply::Text("gave up"),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("write out.txt", &mut Recorder::default()).unwrap();
    assert!(
        !e.project.path().join("out.txt").exists(),
        "a half-written call must not execute"
    );
}
fn recovery_fixture(e: &Env) -> Store {
    std::fs::create_dir_all(&e.layout.state_dir).unwrap();
    let store = Store::open(&e.layout.state_dir, "scripted", "t", &e.config.harness).unwrap();
    let version = store.active().unwrap().id;
    let trajectory = store
        .begin_trajectory(version, "coding", "prior-repair", "prompt")
        .unwrap();
    let project_root = std::fs::canonicalize(e.project.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    store.tool_recovery(trajectory, version, &json!({
        "project_root": project_root,
        "context": [{"role":"user","content":"Fix the parser for emoji filenames"}],
        "tools": [{"type":"function","function":{"name":"edit","parameters":{"type":"object"}}}],
        "corrected": {"role":"assistant","content":null,"tool_calls":[{"id":"repair-1","type":"function",
            "function":{"name":"edit","arguments":"{\"path\":\"private/secret.txt\",\"input\":\"SECRET_VALUE\"}"}}]},
        "rejected": [{"role":"assistant","content":"invalid shape"}],
        "failure_kinds": ["schema"]
    })).unwrap();
    store
}

#[test]
fn repair_hints_ride_with_the_user_turn_so_the_system_prompt_never_changes() {
    // Hints used to be appended to the system prompt for one request and dropped from the next, so message 0 differed
    // between the first and second step and a cached prefix could never be reused past it.
    let server = serve(vec![
        Reply::Call("read", json!({"path":"notes.txt"})),
        Reply::Text("first"),
        Reply::Call("read", json!({"path":"notes.txt"})),
        Reply::Text("second"),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.assistance.repair_hints = true;
    std::fs::write(e.project.path().join("notes.txt"), "parser notes").unwrap();
    let store = recovery_fixture(&e);
    let mut a = agent_with(&e, Some(&store), Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    a.turn("Please fix the parser and emoji filenames", &mut ui)
        .unwrap();
    a.turn("Fix the parser and emoji filenames once more", &mut ui)
        .unwrap();
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 4);
    let system = requests[0]["messages"][0]["content"].as_str().unwrap();
    assert!(
        !system.contains("verified repair patterns"),
        "hints no longer live in the system prompt"
    );
    for request in requests.iter() {
        assert_eq!(
            request["messages"][0]["content"], system,
            "the system prompt is identical on every request"
        );
    }
    let messages = requests[0]["messages"].as_array().unwrap();
    let advisory = messages
        .iter()
        .filter(|m| m["role"] == "user")
        .find_map(|m| {
            m["content"]
                .as_str()
                .filter(|c| c.contains("Relevant verified repair patterns"))
        })
        .unwrap_or_else(|| panic!("no user turn carries the repair advisory: {messages:?}"));
    assert!(
        advisory.contains("edit") && !advisory.contains("SECRET_VALUE"),
        "{advisory}"
    );
    assert!(
        messages
            .iter()
            .filter(|m| m["role"] == "system")
            .all(|m| !m["content"]
                .as_str()
                .unwrap_or("")
                .contains("Relevant verified repair patterns")),
        "the system prompt must not carry repair hints"
    );
    for (n, pair) in requests.windows(2).enumerate() {
        let (before, after) = (
            conversation_messages(&pair[0]),
            conversation_messages(&pair[1]),
        );
        assert_eq!(
            &after[..before.len()],
            &before[..],
            "request {} rewrote what request {n} had already sent",
            n + 1
        );
    }
}
