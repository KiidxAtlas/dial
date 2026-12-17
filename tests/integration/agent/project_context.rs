//! Architecture maintenance and codebase context across turns and sessions.
use super::*;

#[test]
fn architecture_uses_its_selected_model_and_restores_coding() {
    let main = serve(vec![
        Reply::Text("First answer."),
        Reply::Text("Second answer."),
    ]);
    let side=serve(vec![Reply::Say(json!({"sections":[
        {"id":"purpose","kind":"purpose","title":"Application","summary":"Routes requests.","sources":["main.rs"]},
        {"id":"router","kind":"component","title":"Router","summary":"run handles routing.","sources":["main.rs"]}
    ],"unknowns":[]}).to_string())]);
    let mut e = env(&main.url, "auto");
    e.config.codebase.synthesize_architecture = true;
    e.config.codebase.ambient_context = true;
    e.config.model_roles.insert(
        "small".into(),
        dial::llm::model_config::ModelSelection {
            provider: "summary".into(),
            model: "architecture-model".into(),
            base_url: Some(side.url.clone()),
            context_window: Some(8192),
            ..Default::default()
        },
    );
    e.config.validate().unwrap();
    std::fs::write(
        e.project.path().join("main.rs"),
        "fn main() { run(); }\nfn run() {}\n",
    )
    .unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    assert_eq!(
        a.turn("Summarize the supplied routing notes", &mut ui)
            .unwrap()
            .text,
        "First answer."
    );
    assert_eq!(
        a.turn("Summarize again", &mut ui).unwrap().text,
        "Second answer."
    );
    assert_eq!(main.requests.lock().len(), 2);
    let requests = side.requests.lock();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["model"], "architecture-model");
    assert!(
        requests[0]["messages"][0]["content"]
            .as_str()
            .unwrap()
            .starts_with("Summarize useful architecture")
    );
    assert!(
        ui.notices
            .iter()
            .any(|notice| notice.contains("Saved 2 architecture sections"))
    );
}

#[test]
fn architecture_is_built_after_the_task_and_reused_without_extra_generations() {
    let server = serve_fn(
        Arc::new(|request| {
            if request["messages"][0]["content"]
                .as_str()
                .unwrap_or("")
                .starts_with("Summarize useful architecture")
            {
                Reply::Say(json!({"sections":[
                {"id":"purpose","kind":"purpose","title":"Application","summary":"Routes requests.","sources":["main.rs"]},
                {"id":"router","kind":"component","title":"Router","summary":"run handles routing.","sources":["main.rs"]}
            ],"unknowns":["Persistence is not shown."]}).to_string())
            } else {
                Reply::Text("Explained.")
            }
        }),
        None,
        None,
    );
    let mut e = env(&server.url, "auto");
    e.config.codebase.synthesize_architecture = true;
    e.config.codebase.ambient_context = true;
    std::fs::write(
        e.project.path().join("main.rs"),
        "fn main() { run(); }\nfn run() {}\n",
    )
    .unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    a.turn("Summarize the supplied routing notes", &mut ui)
        .unwrap();
    assert_eq!(server.requests.lock().len(), 2);
    assert!(
        !server.requests.lock()[0]["messages"][0]["content"]
            .as_str()
            .unwrap()
            .starts_with("Synthesize")
    );
    drop(a);
    let mut restarted = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    restarted
        .turn("Summarize the supplied routing notes again", &mut ui)
        .unwrap();
    let requests = server.requests.lock();
    assert_eq!(
        requests.len(),
        3,
        "unchanged sources must not trigger another synthesis"
    );
    assert!(
        requests[2]["messages"]
            .to_string()
            .contains("run handles routing")
    );
    assert!(
        ui.notices
            .iter()
            .any(|notice| notice.contains("Saved 2 architecture sections"))
    );
}

#[test]
fn stale_assumptions_block_blind_edit_retries_until_current_source_is_read() {
    let server = serve(vec![
        Reply::Call(
            "write",
            json!({"path":"main.rs","content":"fn main() { println!(\"changed\"); }\n"}),
        ),
        Reply::Call(
            "write",
            json!({"path":"main.rs","content":"fn main() { println!(\"changed\"); }\n"}),
        ),
        Reply::Call("read", json!({"path":"main.rs"})),
        Reply::Call(
            "write",
            json!({"path":"main.rs","content":"fn main() { println!(\"changed\"); }\n"}),
        ),
        Reply::Text("Updated after checking current evidence."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.verification.enabled = false;
    std::fs::write(e.project.path().join("main.rs"), "fn main() {}\n").unwrap();
    let cache = Arc::new(dial::tools::codebase::Codebase::open(&e.layout).unwrap());
    let ws = dial::tools::Workspace::new(e.project.path()).unwrap();
    cache.refresh(&ws, &AtomicBool::new(false)).unwrap();
    let tool = dial::tools::codebase::tool(cache.clone(), "old".into());
    let saved=tool.call(&dial::tools::ext::ToolContext { workspace: &ws, config: &e.config, mutation_authorizer: None, confirm: None },&json!({"action":"remember","topic":"entry ownership","summary":"Main owns dispatch","sources":["main.rs"]}));
    assert!(!saved.is_error, "{}", saved.text);
    cache
        .invalidate_finding("entry ownership", "Ownership has not been established")
        .unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("Change main output", &mut Recorder::default())
        .unwrap();
    let requests = server.requests.lock();
    assert!(
        requests[1]["messages"]
            .to_string()
            .contains("Before editing main.rs")
    );
    assert!(
        requests[2]["messages"]
            .to_string()
            .contains("Read current main.rs before retrying")
    );
    assert!(
        requests[3]["messages"].to_string().contains("fn main() {}"),
        "blocked retries must not have changed the file before read"
    );
    assert!(
        std::fs::read_to_string(e.project.path().join("main.rs"))
            .unwrap()
            .contains("changed")
    );
}

#[test]
fn malformed_architecture_does_not_fail_the_task_or_repeat_automatically() {
    let server = serve(vec![
        Reply::Text("Done."),
        Reply::Text("not architecture JSON"),
        Reply::Text("Done again."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.codebase.synthesize_architecture = true;
    e.config.codebase.ambient_context = true;
    std::fs::write(e.project.path().join("main.rs"), "fn main() {}\n").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    assert_eq!(
        a.turn("Summarize", &mut ui).unwrap().outcome,
        dial::agent::TurnOutcome::Completed
    );
    assert!(
        ui.notices
            .iter()
            .any(|n| n.contains("Architecture update deferred"))
    );
    a.turn("Summarize again", &mut ui).unwrap();
    // A malformed synthesis is deferred, not recorded as attempted, so the next completed turn
    // retries it once (see `defer_architecture_attempt_on_failure`); the task itself never fails.
    assert_eq!(server.requests.lock().len(), 4);
}

#[test]
fn queued_work_skips_architecture_maintenance_without_consuming_model_calls() {
    struct QueuedUi;
    impl Ui for QueuedUi {
        fn maintenance_ready(&mut self) -> bool {
            false
        }
    }
    let server = serve(vec![Reply::Text("Done.")]);
    let mut e = env(&server.url, "auto");
    e.config.codebase.synthesize_architecture = true;
    e.config.codebase.ambient_context = true;
    std::fs::write(e.project.path().join("main.rs"), "fn main() {}\n").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("Summarize", &mut QueuedUi).unwrap();
    assert_eq!(server.requests.lock().len(), 1);
    let cache = dial::tools::codebase::Codebase::open(&e.layout).unwrap();
    assert!(cache.architecture_synthesis(8000, false).unwrap().is_some());
}

#[test]
fn codebase_understanding_is_saved_across_new_sessions_and_invalidated_by_edits() {
    let server = serve(vec![
        // Saved codebase understanding is reached through memory's codebase store.
        Reply::Call(
            "tools",
            json!({"action":"load","names":["memory.codebase"]}),
        ),
        Reply::Call("read", json!({"path":"src/router.rs"})),
        Reply::Call(
            "memory",
            json!({"action":"codebase","operation":"remember","topic":"request routing","summary":"Router forwards requests into storage.","sources":["src/router.rs"]}),
        ),
        Reply::Text("understood"),
        Reply::Text("reused"),
        Reply::Text("refreshed"),
    ]);
    let mut e = env(&server.url, "ask");
    e.config.codebase.ambient_context = true;
    // The tool is loadable only; the brief is opt-in.
    std::fs::create_dir(e.project.path().join("src")).unwrap();
    std::fs::write(
        e.project.path().join("src/router.rs"),
        "//! Routes requests into storage.\npub fn route_request() {}\n",
    )
    .unwrap();
    let mut first = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let first_id = first.session().id().to_owned();
    let mut ui = Recorder::default();
    assert_eq!(
        first
            .turn("understand request routing", &mut ui)
            .unwrap()
            .text,
        "understood"
    );
    assert!(
        ui.approvals.is_empty(),
        "saving harness knowledge must not ask to mutate project files"
    );
    drop(first);
    let mut second = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    assert_ne!(first_id, second.session().id());
    assert_eq!(
        second
            .turn("summarize request routing", &mut Recorder::default())
            .unwrap()
            .text,
        "reused"
    );
    std::fs::write(
        e.project.path().join("src/router.rs"),
        "pub fn new_routing_path() {}\n",
    )
    .unwrap();
    assert_eq!(
        second
            .turn("summarize request routing again", &mut Recorder::default())
            .unwrap()
            .text,
        "refreshed"
    );
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 6);
    assert!(
        requests[0]["messages"]
            .to_string()
            .contains("route_request"),
        "automatic index should be available before any model tool call"
    );
    let reused = requests[4]["messages"].to_string();
    assert!(
        reused.contains("Router forwards requests into storage.") && reused.contains(&first_id),
        "{reused}"
    );
    let persistent = conversation_messages(&requests[5]);
    let newest = persistent
        .iter()
        .rev()
        .find(|m| m["role"] == "user")
        .unwrap()
        .to_string();
    assert!(
        newest.contains("needs refresh") && newest.contains("new_routing_path"),
        "{newest}"
    );
    assert!(
        !newest.contains("Router forwards requests into storage.")
            && !newest.contains("route_request")
    );
    // After the load round the offer is settled; saved context must not rewrite it mid-turn.
    for pair in requests[1..4].windows(2) {
        assert_eq!(
            pair[0]["messages"][0], pair[1]["messages"][0],
            "saved context must not rewrite the system prompt mid-turn"
        );
    }
}

#[test]
fn independent_child_follows_the_ambient_codebase_context_setting() {
    for ambient in [true, false] {
        let main = serve(vec![
            Reply::Call(
                "agent",
                json!({"action":"run","task":"inspect request router","solution_space":"s"}),
            ),
            Reply::Text("received"),
        ]);
        let side = serve(vec![Reply::Text("located")]);
        let mut e = env(&main.url, "auto");
        e.config.codebase.ambient_context = ambient;
        std::fs::write(
            e.project.path().join("router.rs"),
            "pub fn request_router() {}\n",
        )
        .unwrap();
        with_subagent_role(&mut e, &side.url);
        run_turn(&e, &mut Recorder::default());
        let child = side.requests.lock()[0].clone();
        assert_eq!(prompt_of(&child), "inspect request router");
        let messages = child["messages"].to_string();
        assert_eq!(
            messages.contains("request_router")
                && messages.contains("Saved codebase understanding"),
            ambient,
            "ambient_context = {ambient}: {messages}"
        );
    }
}

#[test]
fn disabling_codebase_context_preserves_session_only_behavior() {
    let server = serve(vec![Reply::Text("done")]);
    let mut e = env(&server.url, "auto");
    e.config.codebase.enabled = false;
    std::fs::write(
        e.project.path().join("router.rs"),
        "pub fn request_router() {}\n",
    )
    .unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    assert!(
        !a.available_tool_names()
            .iter()
            .any(|name| name == "codebase_memory")
    );
    a.turn("inspect router", &mut Recorder::default()).unwrap();
    assert!(
        !server.requests.lock()[0]["messages"]
            .to_string()
            .contains("Saved codebase understanding")
    );
    assert!(!e.layout.state_dir.join("codebase.sqlite3").exists());
}
