//! Edit and shell effects, history, rollback and review at completion.
use super::*;

#[test]
fn code_history_finds_a_diff_an_earlier_turn_made() {
    let server = serve(vec![
        Reply::Call(
            "write",
            json!({"path":"marker.txt","content":"retry_backoff = 3\n"}),
        ),
        Reply::Text("Created marker."),
        Reply::Call("tools", json!({"action":"load","names":["history"]})),
        Reply::Call(
            "memory",
            json!({"action":"changes","operation":"search","query":"retry_backoff"}),
        ),
        Reply::Text("Found it."),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("add the backoff marker", &mut Recorder::default())
        .unwrap();
    let mut ui = Recorder::default();
    a.turn("when did the backoff marker appear?", &mut ui)
        .unwrap();
    let (_, text, _) = ui
        .results
        .iter()
        .find(|(name, _, _)| name == "history")
        .unwrap_or_else(|| panic!("memory changes did not run: {:?}", ui.results));
    assert!(
        ui.results.iter().all(|(_, _, failed)| !failed),
        "{:?}",
        ui.results
    );
    assert!(
        text.contains("marker.txt (created +1 -0)") && text.contains("add the backoff marker"),
        "{text}"
    );
}

#[test]
fn edits_complete_without_a_harness_review_round() {
    let server = serve(vec![
        Reply::Call("write", json!({"path":"marker.txt","content":"first"})),
        Reply::Call("write", json!({"path":"marker.txt","content":"second"})),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Updated marker."}),
        ),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a
        .turn("create and revise marker", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("marker.txt")).unwrap(),
        "second"
    );
    let requests = server.requests.lock();
    assert_eq!(
        requests.len(),
        3,
        "finish is accepted without a review round"
    );
    assert!(!requests[2]["messages"].to_string().contains("+second"));
    drop(requests);
    let status = a.session().control_state();
    assert_eq!(status["reliability"]["edit_loop"]["mutations"], 2);
    assert_eq!(
        status["reliability"]["edit_loop"]["diff_surfaced_mutations"],
        2
    );
}

#[test]
fn simple_edit_completes_on_the_first_final_response() {
    let server = serve(vec![
        Reply::Call("write", json!({"path":"marker.txt","content":"created"})),
        Reply::Text("Reviewed the marker; no automatic behavioral check was available."),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a
        .turn(
            "Create marker.txt and review the change",
            &mut Recorder::default(),
        )
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("marker.txt")).unwrap(),
        "created"
    );
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 2, "no review round after the final answer");
    drop(requests);
    assert_eq!(
        a.session()
            .messages()
            .iter()
            .filter(|message| message["role"] == "assistant" && message["content"] == report.text)
            .count(),
        1
    );
}

#[test]
fn completed_plan_delivers_review_without_a_redundant_finish_round() {
    let server = serve(vec![
        open_todo(),
        Reply::Call("write", json!({"path":"marker.txt","content":"done"})),
        close_todo(),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Created and reviewed marker."}),
        ),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a
        .turn(
            "Debug the failing marker.txt with a plan",
            &mut Recorder::default(),
        )
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 4);
    assert!(!a.todo().has_open());
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("marker.txt")).unwrap(),
        "done"
    );
}

#[test]
fn text_only_completion_surfaces_uncheckpointed_shell_mutations() {
    if skip_without_sandbox() {
        return;
    }
    let server = serve(vec![
        Reply::Call(
            "shell",
            json!({"action":"run","command":"printf shell > untracked.txt"}),
        ),
        Reply::Text("done"),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a
        .turn("create a file through shell", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(report.text, "done");
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("untracked.txt")).unwrap(),
        "shell"
    );
    assert_eq!(server.requests.lock().len(), 2, "no git review round");
    let status = a.session().control_state();
    assert_eq!(
        status["reliability"]["edit_loop"]["uncheckpointed_shell_commands"],
        1
    );
    assert_eq!(
        status["reliability"]["edit_loop"]["phase"],
        "uncheckpointed_operations_disclosed_not_verified"
    );
}

#[test]
fn shell_undo_snapshot_makes_shell_changes_undoable_only_when_enabled() {
    if skip_without_sandbox() {
        return;
    }
    for enabled in [false, true] {
        let server = serve(vec![
            Reply::Call(
                "shell",
                json!({"action":"run","command":"printf changed > keep.txt; rm gone.txt; printf new > made.txt"}),
            ),
            Reply::Text("done"),
        ]);
        let mut e = env(&server.url, "auto");
        e.config.shell.undo_snapshot = enabled;
        let file = |name: &str| e.project.path().join(name);
        std::fs::write(file("keep.txt"), "original").unwrap();
        std::fs::write(file("gone.txt"), "frames").unwrap();
        let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
        let report = a
            .turn("change files through shell", &mut Recorder::default())
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed);
        assert_eq!(
            std::fs::read_to_string(file("keep.txt")).unwrap(),
            "changed"
        );
        assert!(!file("gone.txt").exists());
        let checkpoints = a.checkpoints().unwrap();
        if !enabled {
            assert!(checkpoints.list().is_empty(), "off keeps shell effects out");
            continue;
        }
        let rollback = checkpoints.rollback(1).unwrap();
        assert!(rollback.warnings.is_empty(), "{rollback:?}");
        assert_eq!(
            std::fs::read_to_string(file("keep.txt")).unwrap(),
            "original"
        );
        assert_eq!(std::fs::read_to_string(file("gone.txt")).unwrap(), "frames");
        assert!(!file("made.txt").exists());
    }
}

#[test]
fn safe_git_review_batch_completes_without_another_effects_review_round() {
    if skip_without_sandbox() {
        return;
    }
    let git = "git -c core.fsmonitor=false -c core.pager=cat --no-pager";
    let command = format!(
        "{git} status --short --untracked-files=all; {git} diff --no-color --no-ext-diff --no-textconv; {git} diff --no-color --no-ext-diff --no-textconv --staged"
    );
    let server = serve(vec![
        Reply::Call("shell", json!({"action":"run","command":command})),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Reviewed the working tree."}),
        ),
    ]);
    let e = env(&server.url, "auto");
    assert!(
        std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(e.project.path())
            .status()
            .unwrap()
            .success()
    );
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = a.turn("Inspect the working tree", &mut ui).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(
        server.requests.lock().len(),
        2,
        "the review must not cause a new finish round"
    );
    assert_eq!(
        a.session().control_state()["reliability"]["edit_loop"]["uncheckpointed_shell_commands"],
        0
    );
}

#[test]
fn completion_evidence_keeps_pending_obligations_without_claiming_test_coverage() {
    let server = serve(vec![
        Reply::Call(
            "plan",
            json!({"action":"create","tasks":[
                {"content":"Summarize the investigation"},
                {"content":"Implement separately requested change"}
            ]}),
        ),
        Reply::Text("The investigation found the owning implementation."),
        Reply::Text("The investigation found the owning implementation."),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a
        .turn("Investigate the implementation", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Incomplete);
    assert!(report.text.contains("Execution steps remain open"));
    let control = a.session().control_state();
    let evidence = &control["completion_evidence"];
    assert_eq!(evidence["execution_outcome"], "incomplete");
    assert_eq!(evidence["verification_coverage"], "not_observed");
    assert_eq!(evidence["deliverable_coverage"], "open_obligations");
    assert_eq!(evidence["outstanding_tasks"].as_array().unwrap().len(), 2);
    assert_eq!(control["efficiency"]["completion_evidence"], *evidence);
    assert!(a.turn("", &mut Recorder::default()).is_err());
    assert!(a.session().control_state()["completion_evidence"].is_null());
}

#[test]
fn completion_evidence_repaired_shell_effects_replace_failing_baseline() {
    if skip_without_sandbox() {
        return;
    }
    let command = "test \"$(cat value.txt)\" = fixed || { echo 'assertion failed: value is not fixed'; exit 1; }";
    let server = serve(vec![
        Reply::Call(
            "shell",
            json!({"action":"run","command":"printf 'fixed\\n' > value.txt"}),
        ),
        Reply::Text("Repaired the value."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.verification.automatic_checks = true;
    e.config.verification.commands.push(VerificationCommand {
        name: "value_behavior".into(),
        command: command.into(),
        file_extensions: vec!["txt".into()],
        // Covers the embedded-shell host's cold first start on macOS; the command is instant.
        timeout_secs: 30,
    });
    e.config
        .verification
        .behavioral_checks
        .push("value_behavior".into());
    std::fs::write(e.project.path().join("value.txt"), "broken\n").unwrap();
    let store = Store::open(&e.layout.state_dir, "scripted", "coding", &e.config.harness).unwrap();
    let mut a = agent_with(&e, Some(&store), Arc::new(AtomicBool::new(false)));
    let report = a.turn("Fix the value", &mut Recorder::default()).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    let evidence = &a.session().control_state()["completion_evidence"]["checks"];
    assert_eq!(evidence["baseline"][command]["status"], "code_failed");
    assert_eq!(evidence["latest"][command]["status"], "passed");
    assert_eq!(evidence["passing_behavioral_checks"], 1);
    assert_eq!(store.verified_live_turns().unwrap(), 1);
}

#[test]
fn completion_evidence_surfaces_session_recovery_once_without_injecting_damaged_bytes() {
    let server = serve(vec![
        Reply::Text("First answer."),
        Reply::Text("Second answer."),
    ]);
    let e = env(&server.url, "auto");
    let mut session = Session::create(
        &e.layout,
        SessionMeta {
            model: "scripted".into(),
        },
    )
    .unwrap();
    session
        .append(json!({"role":"user","content":"Earlier question"}))
        .unwrap();
    let path = session.path().unwrap().to_owned();
    drop(session);
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        file.write_all(b"DO_NOT_TRUST_JOURNAL\n").unwrap();
    }
    let resumed = Session::open(&path).unwrap();
    let mut a = Agent::interactive(
        &e.config,
        make_backend(&e.config).unwrap(),
        e.layout.clone(),
        resumed,
        None,
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let mut ui = Recorder::default();
    a.turn("Answer the first question", &mut ui).unwrap();
    a.turn("Answer the second question", &mut ui).unwrap();
    assert!(a.session().control_state()["turn_summary"]["run_id"].is_null());
    assert_eq!(
        ui.notices
            .iter()
            .filter(|text| text.starts_with("Session recovery:"))
            .count(),
        1
    );
    assert_eq!(
        a.session()
            .messages()
            .iter()
            .filter(|m| m["dial_session_recovery"] == true)
            .count(),
        1
    );
    let requests = server.requests.lock();
    assert!(
        requests[0]["messages"]
            .to_string()
            .contains("resumed history may be incomplete")
    );
    assert!(
        !requests[0]["messages"]
            .to_string()
            .contains("DO_NOT_TRUST_JOURNAL")
    );
}

#[test]
fn live_shell_results_name_the_files_each_command_changed() {
    if skip_without_sandbox() {
        return;
    }
    #[derive(Default)]
    struct Observed(Vec<(Vec<std::path::PathBuf>, String)>);
    impl Ui for Observed {
        fn tool_result(&mut self, _: &str, output: &ToolOutput) {
            self.0
                .push((output.execution.observed_paths.clone(), output.text.clone()));
        }
        fn approve(&mut self, _: &str, _: &str) -> Decision {
            Decision::Allow
        }
    }
    let run = |command: &str| ("shell", json!({"action":"run","command":command}));
    let server = serve(vec![
        Reply::Calls(vec![
            run("printf one > a.txt"),
            run("printf longer > a.txt; printf two > b.txt"),
        ]),
        Reply::Text("done"),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.shell.undo_snapshot = true;
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Observed::default();
    a.turn("change files through shell", &mut ui).unwrap();
    let names: Vec<Vec<_>> =
        ui.0.iter()
            .map(|(paths, _)| {
                paths
                    .iter()
                    .map(|path| path.file_name().unwrap().to_str().unwrap())
                    .collect()
            })
            .collect();
    assert_eq!(names, [vec!["a.txt"], vec!["a.txt", "b.txt"]], "{:?}", ui.0);
}

#[test]
fn a_turn_lists_its_own_changes_and_not_those_made_beside_it() {
    if skip_without_sandbox() {
        return;
    }
    /// Another chat and an editor working in the same project while this turn runs.
    struct Beside {
        root: std::path::PathBuf,
        other_chat: dial::storage::checkpoint::Checkpoints,
        results: usize,
        observed: Vec<Vec<std::path::PathBuf>>,
    }
    impl Ui for Beside {
        fn tool_result(&mut self, _: &str, output: &ToolOutput) {
            self.observed.push(output.execution.observed_paths.clone());
            self.results += 1;
            std::fs::write(self.root.join(format!("editor-{}.txt", self.results)), "x").unwrap();
            if self.results == 1 {
                // The other chat's edit lands while the second command runs.
                let theirs = self.root.join("theirs.txt");
                self.other_chat.before_write(&theirs).unwrap();
            }
        }
        fn approve(&mut self, _: &str, _: &str) -> Decision {
            Decision::Allow
        }
    }
    let run = |command: &str| Reply::Call("shell", json!({"action":"run","command":command}));
    let server = serve(vec![
        run("printf one > a.txt"),
        run("printf two > b.txt; printf edit > theirs.txt"),
        Reply::Text("done"),
        Reply::Call("read", json!({"action":"file","path":"a.txt"})),
        Reply::Text("looked"),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.shell.undo_snapshot = true;
    let root = std::fs::canonicalize(e.project.path()).unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let other_chat = dial::storage::checkpoint::Checkpoints::new(
        e.layout.checkpoints_dir().join("other-chat"),
        root.clone(),
    )
    .unwrap();
    other_chat.begin_turn("other").unwrap();
    let mut ui = Beside {
        root: root.clone(),
        other_chat,
        results: 0,
        observed: Vec::new(),
    };
    let listed = |a: &Agent| {
        a.session()
            .client_messages()
            .iter()
            .rev()
            .find(|message| message["role"] == "dial_turn_files")
            .expect("settled turn receipt")["file_changes"]["paths"]
            .clone()
    };
    a.turn("change files through shell", &mut ui).unwrap();
    assert_eq!(
        ui.observed,
        [vec![root.join("a.txt")], vec![root.join("b.txt")]]
    );
    assert_eq!(listed(&a), json!(["a.txt", "b.txt"]));

    a.turn("look at a.txt", &mut ui).unwrap();
    assert_eq!(ui.results, 3);
    assert_eq!(
        listed(&a),
        json!([]),
        "a turn that only read changed nothing"
    );

    a.checkpoints().unwrap().rollback(1).unwrap();
    for name in ["theirs.txt", "editor-1.txt", "editor-2.txt", "editor-3.txt"] {
        assert!(root.join(name).exists(), "undo removed {name}");
    }
    assert!(!root.join("a.txt").exists() && !root.join("b.txt").exists());
}
