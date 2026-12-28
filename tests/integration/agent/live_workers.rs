//! Background communication, worker lifecycle and approval boundaries.
use super::*;

#[test]
fn consistent_ux_background_worker_findings_are_delivered_without_status_polling() {
    let side = serve(vec![Reply::Text(
        "The parser drops the last line at EOF. Fix parse_tail in parser.rs.",
    )]);
    let main = serve(vec![Reply::Text("The worker identified the EOF defect.")]);
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let started = a
        .start_subagents(
            &json!({"task":"Inspect parser","solution_space":"read-only source analysis"}),
            &mut ui,
        )
        .unwrap();
    assert_eq!(started[0]["status"], "running");
    let deadline = Instant::now() + Duration::from_secs(5);
    while a.live_task_control().any_running() {
        assert!(Instant::now() < deadline);
        a.pump_subagents(&mut ui);
        thread::sleep(Duration::from_millis(10));
    }
    a.turn("Use the worker findings", &mut ui).unwrap();
    let request = main.requests.lock()[0].clone();
    let notices: Vec<_> = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| {
            m["content"]
                .as_str()
                .is_some_and(|s| s.contains("[Worker result from Dial"))
        })
        .collect();
    assert_eq!(notices.len(), 1);
    let notice = notices[0]["content"].as_str().unwrap();
    assert!(notice.contains("Fix parse_tail in parser.rs"));
    assert!(!notice.contains("portable_rules") && !notice.contains("solution_space"));
}

#[test]
fn worker_message_reaches_parent_next_step() {
    let side = serve(vec![
        Reply::Call(
            "message",
            json!({"to":"parent","text":"parse_tail drops the last line"}),
        ),
        Reply::Text("Investigation complete."),
    ]);
    let main = serve(vec![Reply::Text("Noted the worker message.")]);
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    a.start_subagents(
        &json!({"task":"Inspect parser","solution_space":"read-only source analysis"}),
        &mut ui,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while a.live_task_control().any_running() {
        assert!(Instant::now() < deadline);
        a.pump_subagents(&mut ui);
        thread::sleep(Duration::from_millis(10));
    }
    a.turn("Use the worker message", &mut ui).unwrap();
    let request = main.requests.lock()[0].clone();
    let text = request["messages"].to_string();
    assert!(text.contains("[Message from"), "{text}");
    assert!(text.contains("parse_tail drops the last line"), "{text}");
}

#[test]
fn live_worker_coordination_during_generation_discards_stale_writes() {
    let main = serve(vec![Reply::Text("unused")]);
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let side = serve_fn(
        Arc::new(move |request| {
            if request["messages"]
                .to_string()
                .contains("Stop writing; answer four")
            {
                return Reply::Text("Four.");
            }
            started_tx.send(()).unwrap();
            release_rx
                .lock()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            Reply::Call(
                "write",
                json!({"path":"stale.txt","content":"must not run"}),
            )
        }),
        None,
        None,
    );
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let started = a
        .start_subagents(
            &json!({"agent":"worker","task":"Write stale.txt","solution_space":"s"}),
            &mut ui,
        )
        .unwrap();
    let id = started[0]["id"].as_str().unwrap();
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    a.subagent_message(id, "Stop writing; answer four").unwrap();
    release_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let state = a.subagent_status(Some(id), &mut ui).unwrap();
        if state["status"] != "running" {
            assert_eq!(state["status"], "done", "{state}");
            assert_eq!(state["result"], "Four.");
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!e.project.path().join("stale.txt").exists());
    assert_eq!(side.requests.lock().len(), 2);
}

#[test]
fn live_subagent_messages_results_and_cancel_are_real_independent_runs() {
    let main = serve(vec![Reply::Text("parent independent")]);
    let side = serve_fn(
        Arc::new(|request| {
            thread::sleep(Duration::from_millis(30));
            if request["messages"]
                .to_string()
                .contains("steered directive")
            {
                Reply::Text("received steering")
            } else {
                Reply::Call("read", json!({"path":"shared.txt"}))
            }
        }),
        None,
        None,
    );
    let mut e = env(&main.url, "ask");
    with_subagent_role(&mut e, &side.url);
    std::fs::write(e.project.path().join("shared.txt"), "shared evidence").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let started = a
        .start_subagents(
            &json!({"task":"inspect shared files","solution_space":"s","name":"live"}),
            &mut ui,
        )
        .unwrap();
    let id = started[0]["id"].as_str().unwrap().to_owned();
    a.subagent_message(&id, "steered directive").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let final_state = loop {
        let state = a.subagent_status(Some(&id), &mut ui).unwrap();
        if state["status"] != "running" {
            break state;
        }
        assert!(Instant::now() < deadline, "live job failed to finish");
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(final_state["status"], "done");
    assert_eq!(final_state["result"], "received steering");
    assert!(
        final_state["artifact"]
            .as_str()
            .unwrap()
            .starts_with("artifact://")
    );
    assert!(
        a.session().messages().is_empty(),
        "children must not contaminate the parent conversation"
    );
    assert!(
        side.requests
            .lock()
            .iter()
            .any(|r| r["messages"].to_string().contains("steered directive"))
    );
    let started = a
        .start_subagents(
            &json!({"task":"cancel this investigation","solution_space":"s"}),
            &mut ui,
        )
        .unwrap();
    let id = started[0]["id"].as_str().unwrap();
    a.cancel_subagent(id).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let state = a.subagent_status(Some(id), &mut ui).unwrap();
        if state["status"] != "running" {
            assert_eq!(state["status"], "cancelled");
            break;
        }
        assert!(Instant::now() < deadline, "cancelled job failed to stop");
        thread::sleep(Duration::from_millis(10));
    }
    assert!(a.subagent_status(Some("not-a-job"), &mut ui).is_err());
}

#[test]
fn live_worker_preserves_read_only_and_per_operation_approval_boundaries() {
    let main = serve(vec![Reply::Text("unused")]);
    let side = serve(vec![
        Reply::Call(
            "write",
            json!({"path":"worker.txt","content":"approved worker output"}),
        ),
        Reply::Text("done"),
    ]);
    let mut e = env(&main.url, "ask");
    with_subagent_role(&mut e, &side.url);
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    a.set_plan_mode(true);
    assert!(
        a.start_subagents(
            &json!({"agent":"worker","task":"write worker.txt","solution_space":"s"}),
            &mut ui
        )
        .is_err()
    );
    assert!(!e.project.path().join("worker.txt").exists());
    a.set_plan_mode(false);
    let started = a
        .start_subagents(
            &json!({"agent":"worker","task":"write worker.txt","solution_space":"s"}),
            &mut ui,
        )
        .unwrap();
    let id = started[0]["id"].as_str().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let state = a.subagent_status(Some(id), &mut ui).unwrap();
        if state["status"] != "running" {
            assert_eq!(state["status"], "done");
            break;
        }
        assert!(Instant::now() < deadline, "worker did not finish");
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(ui.approvals, ["task", "write"]);
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("worker.txt")).unwrap(),
        "approved worker output"
    );
}

#[test]
fn plan_mode_blocks_future_mutations_from_preexisting_live_workers() {
    let main = serve(vec![Reply::Text("unused")]);
    let side = serve(vec![
        Reply::Call(
            "write",
            json!({"path":"blocked.txt","content":"must not be written"}),
        ),
        Reply::Text("write denied"),
    ]);
    let mut e = env(&main.url, "ask");
    with_subagent_role(&mut e, &side.url);
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let started = a
        .start_subagents(
            &json!({"agent":"worker","task":"write blocked.txt","solution_space":"s"}),
            &mut ui,
        )
        .unwrap();
    a.set_plan_mode(true);
    let id = started[0]["id"].as_str().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if a.subagent_status(Some(id), &mut ui).unwrap()["status"] != "running" {
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!e.project.path().join("blocked.txt").exists());
    assert_eq!(ui.approvals, ["task"]);
    assert!(
        side.requests
            .lock()
            .iter()
            .any(|r| r["messages"].to_string().contains("read-only"))
    );
}

#[test]
fn out_of_band_live_cancellation_unblocks_pending_approval_without_mutation() {
    struct Waiting {
        control: dial::agent::LiveTaskControl,
        entered: bool,
    }
    impl Ui for Waiting {
        fn approve(&mut self, _: &str, _: &str) -> Decision {
            Decision::Allow
        }
        fn approve_with_cancel(&mut self, tool: &str, _: &str, cancel: &AtomicBool) -> Decision {
            if tool == "task" {
                return Decision::Allow;
            }
            assert_eq!(tool, "write");
            self.entered = true;
            let control = self.control.clone();
            thread::spawn(move || {
                control.cancel("task-1").unwrap();
            });
            let until = Instant::now() + Duration::from_secs(2);
            while !cancel.load(Ordering::SeqCst) {
                assert!(Instant::now() < until);
                thread::sleep(Duration::from_millis(5));
            }
            Decision::Deny
        }
    }
    let main = serve(vec![Reply::Text("unused")]);
    let side = serve(vec![
        Reply::Call("write", json!({"path":"cancelled.txt","content":"no"})),
        Reply::Text("unused"),
    ]);
    let mut e = env(&main.url, "ask");
    with_subagent_role(&mut e, &side.url);
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let control = a.live_task_control();
    let mut ui = Waiting {
        control: control.clone(),
        entered: false,
    };
    let started = a
        .start_subagents(
            &json!({"agent":"worker","task":"write cancelled.txt","solution_space":"s"}),
            &mut ui,
        )
        .unwrap();
    let id = started[0]["id"].as_str().unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let state = a.subagent_status(Some(id), &mut ui).unwrap();
        if state["status"] != "running" {
            assert_eq!(state["status"], "cancelled");
            break;
        }
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    }
    assert!(ui.entered);
    assert!(!e.project.path().join("cancelled.txt").exists());
    assert!(control.send(id, "too late").is_err());
}

#[test]
fn finished_worker_resumes_its_saved_conversation_under_the_same_identity() {
    let main = serve(vec![Reply::Text("unused")]);
    let side = serve(vec![
        Reply::Text("Original finding: marker-731."),
        Reply::Text("Follow-up completed using marker-731."),
    ]);
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let start = a
        .start_subagents(
            &json!({"task":"record a finding","solution_space":"s"}),
            &mut ui,
        )
        .unwrap();
    let id = start[0]["id"].as_str().unwrap().to_owned();
    for round in 0..2 {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let state = a.subagent_status(Some(&id), &mut ui).unwrap();
            if state["status"] != "running" {
                assert_eq!(state["status"], "done", "{state}");
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        if round == 0 {
            let session_path = a.session().path().unwrap().to_owned();
            drop(a);
            a = Agent::interactive(
                &e.config,
                make_backend(&e.config).unwrap(),
                e.layout.clone(),
                Session::open(&session_path).unwrap(),
                None,
                None,
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
            let resumed = a.start_subagents(&json!({"action":"resume","id":id,"message":"Use the previous finding for the follow-up."}), &mut ui).unwrap();
            assert_eq!(resumed[0]["id"], id);
        }
    }
    let requests = side.requests.lock();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[1]["messages"]
            .to_string()
            .contains("Original finding: marker-731.")
    );
    assert!(
        requests[1]["messages"]
            .to_string()
            .contains("Use the previous finding")
    );
    let roles: Vec<_> = requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|message| message["role"].as_str())
        .filter(|role| *role != "system")
        .collect();
    // The assignment and its answer come first, then the resume note and the follow-up.
    assert_eq!(roles, ["user", "assistant", "user", "user"]);
    assert_eq!(tool_names(&requests[0]), tool_names(&requests[1]));
}
