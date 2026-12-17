//! Delegation limits, worker writes and inherited restrictions.
use super::*;

#[test]
fn a_worker_edits_through_the_parents_approval_and_checkpoints() {
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","role": "worker", "task": "rewrite f.txt", "solution_space": "s"}),
        ),
        Reply::Text("main finished"),
    ]);
    let side = serve(vec![
        Reply::Call("read", json!({"path": "f.txt"})),
        Reply::Call("write", json!({"path": "f.txt", "content": "changed\n"})),
        Reply::Text("changed f.txt"),
    ]);
    let mut e = env(&main.url, "ask");
    with_subagent_role(&mut e, &side.url);
    std::fs::write(e.project.path().join("f.txt"), "one\ntwo\n").unwrap();
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    let mut ui = Recorder::default();
    a.turn("delegate", &mut ui).unwrap();
    assert_eq!(ui.approvals, ["task", "write"]);
    let policy = dial::agent::safety::approval::PolicyExplanation {
        reason: dial::agent::safety::approval::PolicyReason::PromptRequired,
        rule_scope: None,
    };
    // The prompt leads with the worker's action; the generic policy line is no longer repeated.
    assert!(ui.summaries[1].starts_with("[worker] f.txt\n"));
    assert!(!ui.summaries[1].contains(&policy.to_string()));
    for choice in ["Once:", "Session:"] {
        assert!(ui.summaries[1].contains(choice), "{}", ui.summaries[1]);
    }
    assert!(
        !ui.summaries[1].contains("Project:"),
        "A worker prompt must not offer a durable project grant: {}",
        ui.summaries[1]
    );
    assert_eq!(task_result(&main), "changed f.txt");
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("f.txt")).unwrap(),
        "changed\n"
    );
    a.checkpoints().unwrap().rollback(1).unwrap();
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("f.txt")).unwrap(),
        "one\ntwo\n",
        "the worker's write is undoable like the parent's"
    );
}

#[test]
fn refusing_the_task_keeps_a_worker_from_starting() {
    for (mode, deny) in [("ask", true), ("readonly", false)] {
        let main = serve(vec![
            Reply::Call(
                "agent",
                json!({"action":"run","role": "worker", "task": "write out.txt", "solution_space": "s"}),
            ),
            Reply::Text("ok"),
        ]);
        let side = serve(vec![
            Reply::Call("write", json!({"path": "out.txt", "content": "x"})),
            Reply::Text("done"),
        ]);
        let mut e = env(&main.url, mode);
        with_subagent_role(&mut e, &side.url);
        let mut ui = Recorder {
            deny,
            ..Recorder::default()
        };
        run_turn(&e, &mut ui);
        assert!(
            side.requests.lock().is_empty(),
            "{mode}: no worker may start"
        );
        assert!(!e.project.path().join("out.txt").exists());
        assert!(task_result(&main).contains("denied"), "{mode}");
    }
}

#[test]
fn read_only_agents_need_no_approval_even_in_readonly_mode() {
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","role": "reviewer", "task": "review", "solution_space": "s"}),
        ),
        Reply::Text("ok"),
    ]);
    let side = serve(vec![Reply::Text("looks fine")]);
    let mut e = env(&main.url, "readonly");
    with_subagent_role(&mut e, &side.url);
    let mut ui = Recorder::default();
    run_turn(&e, &mut ui);
    assert!(ui.approvals.is_empty());
    assert_eq!(task_result(&main), "looks fine");
}

#[test]
fn subagents_without_explicit_spawn_permissions_cannot_delegate() {
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","task": "outer", "solution_space": "s"}),
        ),
        Reply::Text("ok"),
    ]);
    let side = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","task": "inner", "solution_space": "s"}),
        ),
        Reply::Text("gave up"),
    ]);
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    run_turn(&e, &mut Recorder::default());
    let requests = side.requests.lock();
    assert_eq!(
        requests.len(),
        2,
        "the nested task must not have started a third conversation"
    );
    assert!(
        requests[1]["messages"]
            .to_string()
            .contains("agent is not offered in this request")
    );
    drop(requests);
    assert_eq!(task_result(&main), "gave up");
}

#[test]
fn hermetic_agents_neither_offer_nor_run_task() {
    let server = serve(vec![
        Reply::Call("task", json!({"task": "x", "solution_space": "s"})),
        Reply::Text("done"),
    ]);
    let e = env(&server.url, "auto");
    let version = dial::config::types::Version {
        id: 1,
        parent: None,
        kind: "initial".into(),
        harness: e.config.harness.clone(),
        adapter: None,
        status: "active".into(),
    };
    let passed = dial::agent::check_case(
        &mut dial::agent::Runtime::new(),
        &e.config,
        &version,
        "say done",
        &Default::default(),
        &dial::learn::verify::Check::AnswerExact {
            expected: "done".into(),
        },
    )
    .unwrap();
    assert!(passed);
    let requests = server.requests.lock();
    let offered = tool_names(&requests[0]);
    assert!(
        offered.iter().all(
            |n| ["read", "write", "edit", "glob", "grep", "bash", "todo"].contains(&n.as_str())
        ),
        "{offered:?}"
    );
    assert!(
        requests[1]["messages"]
            .to_string()
            .contains("unknown or unavailable tool: task")
    );
}

#[test]
fn permitted_descendants_share_one_slot_and_stop_at_the_depth_boundary() {
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","role":"lead","task":"outer","solution_space":"s"}),
        ),
        Reply::Text("Delegation complete."),
    ]);
    let side = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","role":"scout","task":"inner","solution_space":"s"}),
        ),
        Reply::Text("Nested evidence collected."),
        Reply::Text("Evidence reviewed."),
    ]);
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    e.config.task.max_concurrency = 1;
    e.config.task.max_recursion_depth = 2;
    e.config.agents.insert("lead".into(), serde_json::from_value(json!({"base":"scout","prompt":"Coordinate permitted scouts.","tools":["read","task"],"spawns":["scout"]})).unwrap());
    run_turn(&e, &mut Recorder::default());
    let requests = side.requests.lock();
    assert_eq!(requests.len(), 3);
    assert!(offers_action(&requests[0], "agent", "run"));
    assert!(!offers_action(&requests[1], "agent", "run"));
    assert!(
        requests[2]["messages"]
            .to_string()
            .contains("Nested evidence collected.")
    );
}
