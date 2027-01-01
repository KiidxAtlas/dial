//! Investigation evidence, optional findings and repeated inspections.
use super::*;

#[test]
fn final_report_retains_optional_follow_ups_without_extra_requests() {
    let server = serve(vec![
        Reply::Call(
            "plan",
            json!({"action":"create","tasks":[{"content":"Architecture report","kind":"follow_up"},{"content":"Test report","kind":"follow_up"}]}),
        ),
        Reply::Text(
            "Architecture: UI and inference boundaries stay separate. Tests: exercise failure recovery and completion review.",
        ),
    ]);
    let e = env(&server.url, "auto");
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = agent
        .turn("Write both reports", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    // A14-01: a completed turn never marks work that was not started as done.
    assert!(agent.todo().has_open());
    assert_eq!(server.requests.lock().len(), 2);
}

#[test]
fn prose_does_not_replace_investigation_tool_evidence() {
    let server = serve(vec![
        Reply::Call(
            "plan",
            json!({"action":"create","tasks":[{"content":"Inspect source","investigation":true}]}),
        ),
        Reply::Text(
            "The architecture looks correct based on what I recall; I have not read the source.",
        ),
        Reply::Call(
            "plan",
            json!({"action":"update","op":"done","finding":"Looks correct","evidence":["src/lib.rs:1"]}),
        ),
        Reply::Call(
            "plan",
            json!({"action":"update","op":"block","index":1,"reason":"Current source has not been inspected"}),
        ),
        Reply::Text("Blocked: source not inspected."),
    ]);
    let e = env(&server.url, "auto");
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = agent
        .turn("Inspect source", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Blocked);
    assert!(agent.todo().has_open());
    assert!(
        !server.requests.lock()[3]["messages"]
            .to_string()
            .contains("Step not closed")
    );
}

#[test]
fn optional_findings_redirect_duplicate_reads_and_survive_resume() {
    // Exercises the task evidence packet, which is opt-in.
    let conclusion = json!({"action":"update","op":"done", "finding":"The current value is five", "evidence":["marker.txt:1"]});
    let server = serve(vec![
        Reply::Call(
            "plan",
            json!({"action":"create","tasks":[
                {"content":"What is the current value?","investigation":true},
                {"content":"Change to the requested value"}
            ]}),
        ),
        Reply::Call("plan", json!({"action":"view",})),
        Reply::Call("read", json!({"path":"marker.txt"})),
        Reply::Call("plan", conclusion.clone()),
        Reply::Call("read", json!({"path":"marker.txt"})),
        Reply::Call("plan", json!({"action":"view",})),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"blocked","summary":"Found the value","reason":"What value should replace five?"}),
        ),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.efficiency.task_packet = true;
    // Long enough that a pointer is shorter than the rows; a smaller repeat is simply returned.
    std::fs::write(
        e.project.path().join("marker.txt"),
        format!("five\n{}\n", "note ".repeat(50)),
    )
    .unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    assert_eq!(
        a.turn("Investigate and update the value", &mut ui)
            .unwrap()
            .outcome,
        TurnOutcome::Blocked
    );
    let requests = server.requests.lock();
    assert!(
        !requests[2]["messages"]
            .to_string()
            .contains("no tool has run")
    );
    assert!(
        !requests[4]["messages"]
            .to_string()
            .contains("Investigation done needs")
    );
    let duplicate = requests[5]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "tool")
        .unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(
        duplicate
            .lines()
            .any(|line| line.starts_with("[Unchanged read]")),
        "{duplicate}"
    );
    assert!(duplicate.contains("still-visible tool call"));
    let original = requests[3]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "tool")
        .unwrap();
    assert!(duplicate.contains(original["tool_call_id"].as_str().unwrap()));
    assert!(duplicate.len() < original["content"].as_str().unwrap().len());
    assert!(
        !requests[6]["messages"]
            .to_string()
            .contains("Investigation done needs")
    );
    assert!(
        !ui.notices
            .iter()
            .any(|n| n.contains("unchanged observation")),
        "read pointers must not emit a verbose recovery notice"
    );
    let path = a.session().path().unwrap().to_owned();
    drop(a);
    let resumed = Session::open(&path).unwrap();
    let a = Agent::interactive(
        &e.config,
        make_backend(&e.config).unwrap(),
        e.layout.clone(),
        resumed,
        None,
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    assert_eq!(
        a.todo().tasks()[0].finding.as_deref(),
        Some("The current value is five")
    );
    assert_eq!(a.todo().tasks()[0].evidence, ["marker.txt:1"]);
    assert!(a.todo().has_open());
}

#[test]
fn interactive_recovery_asks_for_direction_and_continues_with_corrected_evidence() {
    #[derive(Default)]
    struct RecoveryUi {
        asked: usize,
    }
    impl Ui for RecoveryUi {
        fn ask_user(
            &mut self,
            title: &str,
            _question: &str,
            _options: &[String],
        ) -> Option<String> {
            assert_eq!(title, "Recovery needs direction");
            self.asked += 1;
            Some("Read marker.txt instead of guessing the missing path".into())
        }
    }
    let mut script = (0..5)
        .map(|_| Reply::Call("read", json!({"path":"missing.txt"})))
        .collect::<Vec<_>>();
    script.push(Reply::Call("read", json!({"path":"marker.txt"})));
    script.push(Reply::Text("Recovered with current evidence."));
    let server = serve(script);
    let mut e = env(&server.url, "auto");
    e.config.reliability.auto_continue_rounds = 0; // this test exercises the stop itself
    std::fs::write(e.project.path().join("marker.txt"), "real evidence").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = RecoveryUi::default();
    let report = a.turn("Inspect the project", &mut ui).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    // Repeated failures escalate in place; the user is no longer interrupted to redirect.
    assert_eq!(ui.asked, 0);
    assert!(
        server.requests.lock().last().unwrap()["messages"]
            .to_string()
            .contains("real evidence")
    );
}

#[test]
fn repeated_reads_across_failed_checks_stop_and_keep_compact_evidence() {
    let mut script = vec![
        open_todo(),
        Reply::IdentifiedCall("read", json!({"path":"marker.txt"}), "original".into()),
    ];
    for attempt in 0..5 {
        script.push(Reply::IdentifiedCall(
            "shell",
            json!({"action":"run","command":format!("false # check {attempt}")}),
            format!("check-{attempt}"),
        ));
        script.push(Reply::IdentifiedCall(
            "read",
            json!({"path":format!("other-{attempt}.txt")}),
            format!("other-{attempt}"),
        ));
        script.push(Reply::IdentifiedCall(
            "read",
            json!({"path":"marker.txt"}),
            format!("repeat-{attempt}"),
        ));
    }
    script.push(Reply::Text("Must never reach this request"));
    let server = serve(script);
    let mut e = env(&server.url, "auto");
    e.config.reliability.auto_continue_rounds = 0; // this test exercises the stop itself
    // Keep every row below the read cap: a clipped result must not become a pointer.
    let original = format!(
        "ORIGINAL_EVIDENCE\n{}",
        "evidence evidence evidence evidence\n".repeat(100)
    );
    std::fs::write(e.project.path().join("marker.txt"), &original).unwrap();
    for attempt in 0..5 {
        std::fs::write(
            e.project.path().join(format!("other-{attempt}.txt")),
            "other evidence",
        )
        .unwrap();
    }
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = a
        .turn("Inspect the current code and fix the build", &mut ui)
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
    let requests = server.requests.lock();
    assert!(
        requests[5]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["function"]["name"] == "read")
    );
    let messages = requests.last().unwrap()["messages"].as_array().unwrap();
    let duplicates: Vec<_> = messages
        .iter()
        .filter(|m| {
            m["content"]
                .as_str()
                .is_some_and(|s| s.lines().any(|line| line.starts_with("[Unchanged read]")))
        })
        .collect();
    assert_eq!(duplicates.len(), 1);
    for message in duplicates {
        assert!(
            !message["content"]
                .as_str()
                .unwrap()
                .contains("ORIGINAL_EVIDENCE")
        );
        assert!(
            message["content"]
                .as_str()
                .unwrap()
                .contains("tool call original")
        );
        assert!(
            !message["content"].as_str().unwrap().contains("artifact://"),
            "the visible original is sufficient; do not add a redundant artifact link"
        );
    }
    let original_message = a
        .session()
        .messages()
        .into_iter()
        .find(|m| m["tool_call_id"] == "original")
        .unwrap();
    assert!(
        original_message["content"]
            .as_str()
            .unwrap()
            .contains("ORIGINAL_EVIDENCE")
    );
    assert!(
        original_message["dial_evidence"]["artifact"]
            .as_str()
            .unwrap()
            .starts_with("artifact://")
    );
    assert!(
        requests[5]["messages"]
            .to_string()
            .contains("ORIGINAL_EVIDENCE"),
        "duplicate must not supersede the original observation"
    );
}

#[test]
fn repeated_successful_shell_inspections_withhold_bash_and_stop_without_step_limit() {
    if skip_without_sandbox() {
        return;
    }
    let command = "cd . && grep '^version' pyproject.toml && grep '__version__' version.py";
    let mut script = vec![open_todo()];
    script.extend((0..8).map(|n| {
        Reply::IdentifiedCall(
            "shell",
            json!({"action":"run","command":command, "timeout":30+n}),
            format!("version-{n}"),
        )
    }));
    script.push(Reply::Text("Must never reach this request"));
    let server = serve(script);
    let mut e = env(&server.url, "auto");
    e.config.reliability.auto_continue_rounds = 0; // this test exercises the stop itself
    e.config.harness.max_steps = 0;
    std::fs::write(
        e.project.path().join("pyproject.toml"),
        "version = \"0.3.31\"\n",
    )
    .unwrap();
    std::fs::write(
        e.project.path().join("version.py"),
        "__version__ = \"0.3.31\"\n",
    )
    .unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = a.turn("Verify the package version", &mut ui).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Blocked, "{}", report.text);
    assert!(
        report.text.contains("identical `bash` call"),
        "{}",
        report.text
    );
    assert!(
        report.text.contains("the task is not complete"),
        "{}",
        report.text
    );
    assert!(report.text.contains("Send a correction"), "{}", report.text);
    assert_eq!(
        ui.results
            .iter()
            .filter(|(name, _, failed)| name == "bash" && !failed)
            .count(),
        4,
        "report: {}; results: {:?}",
        report.text,
        ui.results
    );
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 9, "stop after the eight repeated calls");
    assert!(
        offers_action(&requests[3], "shell", "run"),
        "different commands remain available"
    );
    let messages = a.session().messages();
    let original = messages
        .iter()
        .find(|m| m["tool_call_id"] == "version-0")
        .unwrap();
    assert!(original["content"].as_str().unwrap().contains("0.3.31"));
    let duplicate = messages
        .iter()
        .find(|m| m["tool_call_id"] == "version-1")
        .unwrap();
    assert!(
        duplicate["content"]
            .as_str()
            .unwrap()
            .contains("unchanged from tool call version-0")
    );
    assert!(!duplicate["content"].as_str().unwrap().contains("0.3.31"));
    let ignored = messages
        .iter()
        .find(|m| m["tool_call_id"] == "version-2")
        .unwrap();
    assert!(
        ignored["content"]
            .as_str()
            .unwrap()
            .contains("This call was not executed")
    );
}

#[test]
fn context_includes_tool_evidence_before_the_next_request_without_changing_usage() {
    struct ContextUi {
        requests: Arc<Mutex<Vec<Value>>>,
        pending_read: bool,
        after_read: Option<(u64, bool, usize)>,
        usage: Vec<(Option<u64>, Option<u64>)>,
    }
    impl Ui for ContextUi {
        fn tool_result(&mut self, name: &str, _: &ToolOutput) {
            self.pending_read = name == "read";
        }
        fn context_usage(&mut self, tokens: u64, estimated: bool) {
            if self.pending_read {
                self.after_read = Some((tokens, estimated, self.requests.lock().len()));
                self.pending_read = false;
            }
        }
        fn usage(&mut self, prompt: Option<u64>, output: Option<u64>, _: f64) {
            self.usage.push((prompt, output));
        }
    }
    let server = serve(vec![
        Reply::Call("read", json!({"path":"marker.txt"})),
        Reply::Text("Inspected."),
    ]);
    let e = env(&server.url, "auto");
    std::fs::write(
        e.project.path().join("marker.txt"),
        "evidence\n".repeat(1000),
    )
    .unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = ContextUi {
        requests: server.requests.clone(),
        pending_read: false,
        after_read: None,
        usage: Vec::new(),
    };
    a.turn("Read marker.txt", &mut ui).unwrap();
    let (tokens, estimated, requests) = ui.after_read.expect("tool results must update the meter");
    assert!(tokens > 2000 && estimated);
    assert_eq!(requests, 1, "update before starting the next request");
    assert_eq!(ui.usage.len(), 2);
    assert!(
        ui.usage[1].0 > ui.usage[0].0,
        "the evidence read grows the reported prompt: {:?}",
        ui.usage
    );
    assert!(ui.usage.iter().all(|(_, output)| *output == Some(5)));
}

#[test]
fn extended_inspection_keeps_every_tool_without_a_plan() {
    let mut script: Vec<_> = (0..6)
        .map(|n| Reply::Call("read", json!({"path":format!("{n}.txt")})))
        .collect();
    script.push(Reply::Text("Inspected all six files."));
    let server = serve(script);
    let e = env(&server.url, "auto");
    for n in 0..6 {
        std::fs::write(
            e.project.path().join(format!("{n}.txt")),
            format!("evidence {n}"),
        )
        .unwrap();
    }
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a
        .turn("Investigate the checks", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 7);
    let last = requests[6]["tools"].as_array().unwrap();
    for name in ["read", "write", "shell"] {
        assert!(
            last.iter().any(|s| s["function"]["name"] == name),
            "{name} must stay offered after many unplanned reads"
        );
    }
}
