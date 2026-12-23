//! Concurrent tasks, approval order, failures and cancellation.
use super::*;

#[test]
fn a_batch_runs_read_only_agents_concurrently_and_reports_in_input_order() {
    let arrived = Arc::new(AtomicUsize::new(0));
    let stalled = Arc::new(AtomicBool::new(false));
    let side = {
        let (arrived, stalled) = (arrived.clone(), stalled.clone());
        serve_fn(
            Arc::new(move |request| {
                let prompt = prompt_of(request);
                arrived.fetch_add(1, Ordering::SeqCst);
                // Hold every request until all three children are in flight: only concurrent children get past.
                let deadline = Instant::now() + Duration::from_secs(10);
                while arrived.load(Ordering::SeqCst) < 3 {
                    if Instant::now() > deadline {
                        stalled.store(true, Ordering::SeqCst);
                        break;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                // Finish in reverse order so the report order cannot be an accident of timing.
                thread::sleep(Duration::from_millis(match prompt.as_str() {
                    "first" => 300,
                    "second" => 150,
                    _ => 0,
                }));
                Reply::Say(format!("answer to {prompt}"))
            }),
            None,
            None,
        )
    };
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","tasks": [
            {"task": "first", "name": "alpha", "solution_space": "s"}, {"role": "reviewer", "task": "second", "solution_space": "s"}, {"role": "planner", "task": "third", "solution_space": "s"}]}),
        ),
        Reply::Text("main finished"),
    ]);
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    // A localhost endpoint is one shared server and takes one request at a time unless the operator raises it.
    e.config
        .task
        .provider_concurrency
        .insert("reviewer".into(), 3);
    let mut ui = Recorder::default();
    assert_eq!(run_turn(&e, &mut ui).text, "main finished");
    assert!(
        !stalled.load(Ordering::SeqCst),
        "the three children were never in flight together"
    );
    let result = task_result(&main);
    let at = |needle: &str| {
        result
            .find(needle)
            .unwrap_or_else(|| panic!("{needle:?} missing from:\n{result}"))
    };
    assert!(
        at("## 1. alpha (scout, role main, model reviewer/side-model) - ok")
            < at("answer to first")
    );
    assert!(
        at("answer to first")
            < at("## 2. reviewer#2 (reviewer, role tester, model reviewer/side-model) - ok")
    );
    assert!(
        at("## 2. reviewer#2 (reviewer, role tester, model reviewer/side-model) - ok")
            < at("answer to second")
    );
    assert!(
        at("answer to second")
            < at("## 3. planner#3 (planner, role coach, model reviewer/side-model) - ok")
    );
    assert!(
        at("## 3. planner#3 (planner, role coach, model reviewer/side-model) - ok")
            < at("answer to third")
    );
    assert!(result.starts_with("3 subagent task(s): 3 ok, 0 failed."));
    // The user sees who ran and how each ended, and the UI switches to the subagent role and back.
    assert!(
        ui.notices
            .iter()
            .any(|n| n.starts_with("subagent alpha (1/3)")),
        "{:?}",
        ui.notices
    );
    assert!(
        ui.notices
            .iter()
            .any(|n| n.starts_with("subagent planner#3 finished")),
        "{:?}",
        ui.notices
    );
    assert_eq!(ui.roles, ["main", "tester", "coach", "main"]);
    // Each child ran as its own conversation: a system prompt and one brief. The parent's goal is
    // passed only as labelled background; the assignment itself is the child's own task.
    let prompts: Vec<String> = side.requests.lock().iter().map(prompt_of).collect();
    assert_eq!(prompts.len(), 3);
    assert!(
        prompts.iter().all(|p| !p.contains("delegate")),
        "{prompts:?}"
    );
    assert!(side.requests.lock().iter().all(|r| {
        r["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] != "system")
            .count()
            == 1
    }));
}

#[test]
fn one_failing_task_does_not_sink_the_batch() {
    let side = serve_fn(
        Arc::new(|request| match prompt_of(request).as_str() {
            "stuck" => Reply::Call("read", json!({"path": "x.txt"})),
            _ => Reply::Text("fine"),
        }),
        None,
        None,
    );
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","tasks": [{"task": "good", "solution_space": "s"}, {"task": "stuck", "solution_space": "s", "max_steps": 1}]}),
        ),
        Reply::Text("ok"),
    ]);
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    run_turn(&e, &mut Recorder::default());
    let result = task_result(&main);
    assert!(
        result.starts_with("2 subagent task(s): 1 ok, 1 failed."),
        "{result}"
    );
    assert!(
        result.contains("requested on the final step were not executed")
            && result.contains("used its 1-step limit"),
        "{result}"
    );
}

#[test]
fn workers_in_a_batch_run_alone_after_the_read_only_tasks_and_need_approval() {
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let side = {
        let log = log.clone();
        serve_fn(
            Arc::new(move |request| {
                let prompt = prompt_of(request);
                log.lock().push(format!("start {prompt}"));
                thread::sleep(Duration::from_millis(120));
                log.lock().push(format!("end {prompt}"));
                Reply::Say(format!("done {prompt}"))
            }),
            None,
            None,
        )
    };
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","tasks": [
            {"role": "worker", "task": "edit", "solution_space": "s"}, {"task": "scan-a", "solution_space": "s"}, {"task": "scan-b", "solution_space": "s"}]}),
        ),
        Reply::Text("ok"),
    ]);
    let mut e = env(&main.url, "ask");
    with_subagent_role(&mut e, &side.url);
    let mut ui = Recorder::default();
    run_turn(&e, &mut ui);
    assert_eq!(
        ui.approvals,
        ["task"],
        "launching a batch that contains a worker is itself approved"
    );
    let log = log.lock();
    let pos = |entry: &str| {
        log.iter()
            .position(|l| l == entry)
            .unwrap_or_else(|| panic!("{entry} missing from {log:?}"))
    };
    assert!(
        pos("start edit") > pos("end scan-a") && pos("start edit") > pos("end scan-b"),
        "{log:?}"
    );
    assert_eq!(
        pos("end edit"),
        pos("start edit") + 1,
        "nothing may overlap a worker: {log:?}"
    );
    let result = task_result(&main);
    assert!(
        result.find("## 1. worker#1").unwrap() < result.find("## 2. scout#2").unwrap(),
        "{result}"
    );
}

#[test]
fn safe_inspection_from_concurrent_subagents_needs_no_prompt() {
    let side = serve_fn(
        Arc::new(|request| {
            if has_tool_result(request) {
                Reply::Text("ok")
            } else {
                Reply::Call("shell", json!({"action":"run","command": "echo hi"}))
            }
        }),
        None,
        None,
    );
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","tasks": [{"task": "a", "solution_space": "s", "name": "one"}, {"task": "b", "solution_space": "s", "name": "two"}]}),
        ),
        Reply::Text("ok"),
    ]);
    let mut e = env(&main.url, "ask");
    with_subagent_role(&mut e, &side.url);
    let mut ui = Recorder {
        deny: true,
        ..Recorder::default()
    };
    run_turn(&e, &mut ui);
    assert!(
        ui.approvals.is_empty(),
        "read-only shell inspection needs no approval"
    );
    let followups: Vec<Value> = side
        .requests
        .lock()
        .iter()
        .filter(|r| has_tool_result(r))
        .cloned()
        .collect();
    assert_eq!(followups.len(), 2);
    assert!(
        followups.iter().all(
            |r| r["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["role"] == "tool"
                    && m["content"]
                        .as_str()
                        .is_some_and(|text| text.contains("hi") && !text.contains("denied")))
        )
    );
}

#[test]
fn an_interrupt_stops_running_subagents_and_the_turn() {
    let flag = Arc::new(AtomicBool::new(false));
    let side = {
        let flag = flag.clone();
        serve_fn(
            Arc::new(move |_| {
                flag.store(true, Ordering::SeqCst);
                Reply::Call("read", json!({"path": "x.txt"}))
            }),
            None,
            None,
        )
    };
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","tasks": [{"task": "a", "solution_space": "s"}, {"task": "b", "solution_space": "s"}, {"task": "c", "solution_space": "s"}]}),
        ),
        Reply::Text("must not be asked"),
    ]);
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    let mut a = agent_with(&e, None, flag);
    let report = a.turn("delegate", &mut Recorder::default()).unwrap();
    assert!(report.interrupted);
    assert_eq!(
        main.requests.lock().len(),
        1,
        "the parent must not ask the model again"
    );
    assert!(
        side.requests.lock().iter().all(|r| !has_tool_result(r)),
        "no child may continue after the interrupt"
    );
}

#[test]
fn silent_serial_and_parallel_subagents_keep_ui_alive_and_cancel_before_late_tools() {
    struct CancelOnHeartbeat {
        interrupt: Arc<AtomicBool>,
        child_started: bool,
        ticks: usize,
    }
    impl Ui for CancelOnHeartbeat {
        fn notice(&mut self, text: &str) {
            if text.starts_with("subagent ") && text.contains("(1/") {
                self.child_started = true;
            }
        }
        fn heartbeat(&mut self) {
            if self.child_started {
                self.ticks += 1;
                if self.ticks >= 3 {
                    self.interrupt.store(true, Ordering::SeqCst);
                }
            }
        }
        fn approve(&mut self, _: &str, _: &str) -> Decision {
            Decision::Allow
        }
    }
    for task in [
        json!({"action":"run","role":"worker","task":"Implement a fix","solution_space":"s"}),
        json!({"action":"run","role":"scout","task":"Inspect the code","solution_space":"s"}),
        json!({"action":"run","tasks":[{"role":"scout","task":"Inspect A","solution_space":"s"},{"role":"scout","task":"Inspect B","solution_space":"s"}]}),
    ] {
        let request_number = AtomicUsize::new(0);
        let server = serve_fn(
            Arc::new(move |_| {
                if request_number.fetch_add(1, Ordering::SeqCst) == 0 {
                    Reply::Call("agent", task.clone())
                } else {
                    Reply::Think {
                        reasoning: "Considering the request".into(),
                        // Far beyond the bound below: returning in time proves the cancel did not
                        // wait for this reply, even when parallel tests slow the turn's setup.
                        pause: Duration::from_secs(20),
                    }
                }
            }),
            None,
            None,
        );
        let e = env(&server.url, "auto");
        let interrupt = Arc::new(AtomicBool::new(false));
        let mut ui = CancelOnHeartbeat {
            interrupt: interrupt.clone(),
            child_started: false,
            ticks: 0,
        };
        let mut agent = agent_with(&e, None, interrupt);
        let started = Instant::now();
        let report = agent.turn("Delegate the work", &mut ui).unwrap();
        assert!(
            report.interrupted,
            "heartbeat-triggered cancellation must reach the child"
        );
        assert!(ui.ticks >= 3, "silent child must not block the UI owner");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "cancel must not wait for a child reply"
        );
        assert!(
            !e.project.path().join("gate-leak.txt").exists(),
            "late streamed writes cannot execute"
        );
    }
}
