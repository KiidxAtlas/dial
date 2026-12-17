//! Interrupted and crashed turns, session switching and memory migration.
use super::*;

#[test]
fn interrupt_repairs_all_unanswered_calls_and_resume_keeps_them() {
    struct Stop(Arc<AtomicBool>);
    impl Ui for Stop {
        fn tool_result(&mut self, _: &str, _: &ToolOutput) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let server = serve(vec![Reply::Calls(vec![
        ("read", json!({"path":"a.txt"})),
        ("write", json!({"path":"never.txt","content":"no"})),
        ("read", json!({"path":"a.txt"})),
    ])]);
    let mut e = env(&server.url, "auto");
    // Per-call interrupt granularity; dependency dispatch would run the independent write in the
    // first wave, so the interrupt only takes effect at the wave boundary.
    e.config.experimental.dependency_dispatch = false;
    std::fs::write(e.project.path().join("a.txt"), "hello").unwrap();
    let flag = Arc::new(AtomicBool::new(false));
    let mut a = agent_with(&e, None, flag.clone());
    assert!(a.turn("work", &mut Stop(flag)).unwrap().interrupted);
    assert!(!e.project.path().join("never.txt").exists());
    let reopened = Session::read(a.session().path().unwrap()).unwrap();
    let messages = reopened.messages();
    let results: Vec<&Value> = messages.iter().filter(|m| m["role"] == "tool").collect();
    assert_eq!(
        results
            .iter()
            .map(|m| m["tool_call_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["call_0", "call_1", "call_2"]
    );
    assert!(
        results[1]["content"]
            .as_str()
            .unwrap()
            .contains("interrupted")
    );
}

#[test]
fn crashed_session_is_repaired_on_open() {
    let server = serve(vec![]);
    let e = env(&server.url, "auto");
    let mut session = Session::create(
        &e.layout,
        SessionMeta {
            model: "scripted".into(),
        },
    )
    .unwrap();
    session
        .append(json!({"role":"assistant","tool_calls":[
            {"id":"a","type":"function","function":{"name":"read","arguments":"{}"}},
            {"id":"b","type":"function","function":{"name":"read","arguments":"{}"}}
        ]}))
        .unwrap();
    session
        .append(json!({"role":"tool","tool_call_id":"a","content":"done"}))
        .unwrap();
    let path = session.path().unwrap().to_owned();
    drop(session);
    let mut resumed = Session::open(&path).unwrap();
    assert_eq!(resumed.messages().last().unwrap()["tool_call_id"], "b");
    assert_eq!(resumed.repair_incomplete_tools().unwrap(), 0);
}

#[test]
fn rpc_admission_abort_is_not_cleared_by_the_agent_turn() {
    let server = serve(vec![Reply::Text("must not be requested")]);
    let e = env(&server.url, "auto");
    let interrupt = Arc::new(AtomicBool::new(true));
    let mut a = agent_with(&e, None, interrupt);
    let report = a
        .turn_preserving_interrupt("cancel before dispatch", &mut Recorder::default())
        .unwrap();
    assert!(report.interrupted);
    assert!(server.requests.lock().is_empty());
    assert_eq!(a.metrics().turns_completed, 0);
}

#[test]
fn legacy_admitted_split_memory_selection_migrates_runtime_without_rewriting_history() {
    let server = serve(vec![
        Reply::Call(
            "memory",
            json!({"action":"recall","query":"durable fixture"}),
        ),
        Reply::Text("recalled"),
        Reply::Text("resumed"),
    ]);
    let e = env(&server.url, "ask");
    let mut legacy = e.config.harness.clone();
    legacy.tools.retain(|name| name != "memory");
    legacy.tools.push("recall".into());
    let store = Store::open(&e.layout.state_dir, "scripted", "legacy-consumer", &legacy).unwrap();
    let memory = dial::tools::provenance::ProvenanceMemory::open(&e.layout).unwrap();
    memory
        .retain(
            dial::tools::provenance::Scope::Project,
            "durable fixture fact",
            "user-confirmed fixture",
            "primer-session",
            None,
        )
        .unwrap();
    let mut a = agent_with(&e, Some(&store), Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    a.turn("recall durable fixture", &mut ui).unwrap();
    assert_eq!(ui.calls, ["memory"]);
    let requests = server.requests.lock();
    let names = tool_names(&requests[0]);
    assert!(names.iter().any(|n| n == "memory") && !names.iter().any(|n| n == "recall"));
    assert!(
        requests[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "tool")
            .any(|m| m["content"]
                .as_str()
                .unwrap_or("")
                .contains("durable fixture fact"))
    );
    drop(requests);
    let path = a.session().path().unwrap().to_owned();
    a.swap_session(Session::ephemeral()).unwrap();
    let resumed = Session::open(&path).unwrap();
    a.swap_session(resumed).unwrap();
    a.turn("continue", &mut ui).unwrap();
    assert_eq!(
        ui.notices
            .iter()
            .filter(|n| n.contains("Migrated legacy split memory tool selection"))
            .count(),
        1
    );
    assert!(
        store
            .active()
            .unwrap()
            .harness
            .tools
            .iter()
            .any(|n| n == "recall"),
        "immutable admitted harness must not be rewritten"
    );
}

#[test]
fn a_session_switch_forgets_previous_context_and_token_count() {
    let server = serve_with(
        vec![Reply::Text("old-answer"), Reply::Text("fresh-answer")],
        None,
        Some(16384),
    );
    let e = env(&server.url, "auto");
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    a.turn("old-conversation-marker", &mut Recorder::default())
        .unwrap();
    assert!(!a.session().messages().is_empty());
    a.record_prompt_usage(4000);
    a.swap_session(
        Session::create(
            &e.layout,
            SessionMeta {
                model: e.config.model.clone(),
            },
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(a.last_prompt_tokens, 0);
    assert!(a.session().messages().is_empty());
    assert!(!a.todo().has_open());
    a.turn("fresh-conversation-marker", &mut Recorder::default())
        .unwrap();
    let requests = server.requests.lock();
    let messages = requests.last().unwrap()["messages"].to_string();
    assert!(messages.contains("fresh-conversation-marker"));
    assert!(!messages.contains("old-conversation-marker"));
    assert!(!messages.contains("old-answer"));
}
