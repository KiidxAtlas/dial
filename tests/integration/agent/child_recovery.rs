//! Child loop feedback, timeouts and reuse of inspection evidence.
use super::*;

#[test]
fn consistent_ux_unlimited_children_bound_empty_promised_and_malformed_replies() {
    for kind in ["empty", "promise", "transition", "present", "malformed"] {
        let side = serve_fn(
            Arc::new(move |_| match kind {
                "empty" => Reply::Text(""),
                "promise" => Reply::Text("I will inspect the parser next."),
                "transition" => Reply::Text("Now the full Stats page:"),
                "present" => Reply::Text("Writing the complete page now."),
                _ => Reply::DroppedCall,
            }),
            None,
            None,
        );
        let main = serve(vec![
            Reply::Call(
                "agent",
                json!({"action":"run","task":"Inspect parser","solution_space":"read-only source analysis","max_steps":0}),
            ),
            Reply::Text("The child did not finish its investigation."),
        ]);
        let mut e = env(&main.url, "auto");
        with_subagent_role(&mut e, &side.url);
        run_turn(&e, &mut Recorder::default());
        let result = task_result(&main);
        assert!(result.contains("incomplete"), "{kind}: {result}");
        assert_eq!(
            side.requests.lock().len(),
            if kind == "malformed" { 8 } else { 4 },
            "{kind}"
        );
    }
}

#[test]
fn child_repeated_successful_shell_inspections_stop_before_exhausting_steps() {
    if skip_without_sandbox() {
        return;
    }
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","task":"Verify the package version","solution_space":"s","role":"worker","max_steps":12}),
        ),
        Reply::Text("child stopped"),
    ]);
    let side = serve(
        (0..8)
            .map(|n| Reply::IdentifiedCall(
                "shell",
                json!({"action":"run","command":"cd . && grep '^version' pyproject.toml && grep '__version__' version.py", "timeout":30+n}),
                format!("version-{n}"),
            ))
            .collect(),
    );
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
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
    let mut ui = Recorder::default();
    run_turn(&e, &mut ui);
    let result = task_result(&main);
    assert!(
        result.contains("script exhausted"),
        "{result}; results: {:?}",
        ui.results
    );
    let requests = side.requests.lock();
    assert_eq!(requests.len(), 9);
    let results: Vec<_> = requests[2]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .collect();
    assert!(results[0]["content"].as_str().unwrap().contains("0.3.31"));
    assert!(
        results[1]["content"]
            .as_str()
            .unwrap()
            .contains("unchanged from tool call version-0")
    );
    assert!(!results[1]["content"].as_str().unwrap().contains("0.3.31"));
}

#[test]
fn parent_and_child_continue_after_reaped_timeouts() {
    if skip_without_sandbox() {
        return;
    }
    let calls = || {
        Reply::Calls(vec![
            (
                "shell",
                // The deadline includes sandbox startup. Give the write time to run even
                // under workspace load, then stall well past the deadline to force reaping.
                json!({"action":"run","command":"printf before > effect.txt; sleep 20", "timeout":6}),
            ),
            (
                "write",
                json!({"path":"must-not-run.txt", "content":"unsafe continuation"}),
            ),
        ])
    };
    let parent = serve(vec![calls(), Reply::Text("Recovered after timeout.")]);
    let e = env(&parent.url, "auto");
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = agent.turn("Perform the operations", &mut ui).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    assert_eq!(report.text, "Recovered after timeout.");
    assert!(
        ui.results
            .iter()
            .any(|(name, text, failed)| name == "bash" && *failed && text.contains("timed out"))
    );
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("effect.txt")).unwrap(),
        "before"
    );
    assert!(e.project.path().join("must-not-run.txt").exists());
    assert_eq!(parent.requests.lock().len(), 2);
    assert!(
        agent
            .session()
            .messages()
            .iter()
            .all(|m| m["dial_effects"] != "unknown")
    );

    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","task":"Perform the operations", "solution_space":"s", "role":"worker", "max_steps":8}),
        ),
        Reply::Text("The worker recovered after timeout."),
    ]);
    let side = serve(vec![calls(), Reply::Text("Recovered after timeout.")]);
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    run_turn(&e, &mut Recorder::default());
    assert!(
        task_result(&main).contains("Recovered after timeout."),
        "{}",
        task_result(&main)
    );
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("effect.txt")).unwrap(),
        "before"
    );
    assert!(e.project.path().join("must-not-run.txt").exists());
    assert_eq!(side.requests.lock().len(), 2);
}

#[test]
fn child_repeated_reads_reuse_evidence_and_stop_before_exhausting_steps() {
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","task":"Inspect marker.txt and report","solution_space":"s","role":"scout","max_steps":12}),
        ),
        Reply::Text("child stopped"),
    ]);
    let side = serve(
        (0..8)
            .map(|n| {
                let args = if n % 2 == 0 {
                    json!({"path":"marker.txt:1-2"})
                } else {
                    json!({"path":"marker.txt", "offset":1, "limit":2})
                };
                Reply::IdentifiedCall("read", args, format!("read-{n}"))
            })
            .collect(),
    );
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    std::fs::write(
        e.project.path().join("marker.txt"),
        "ORIGINAL_EVIDENCE\ntwo\n",
    )
    .unwrap();
    run_turn(&e, &mut Recorder::default());
    let result = task_result(&main);
    // Repeats are answered with a pointer and escalate; the child keeps running until it answers.
    assert!(result.contains("script exhausted"), "{result}");
    let requests = side.requests.lock();
    assert_eq!(requests.len(), 9);
    let messages = requests[2]["messages"].as_array().unwrap();
    let results: Vec<_> = messages.iter().filter(|m| m["role"] == "tool").collect();
    assert!(
        results[0]["content"]
            .as_str()
            .unwrap()
            .contains("ORIGINAL_EVIDENCE")
    );
    let duplicate = results[1]["content"].as_str().unwrap();
    assert!(
        duplicate
            .lines()
            .any(|line| line.starts_with("[Unchanged read]")),
        "{duplicate}"
    );
    assert!(duplicate.contains("tool call read-0"), "{duplicate}");
    assert!(duplicate.contains("still-visible tool call"), "{duplicate}");
    assert!(duplicate.len() < results[0]["content"].as_str().unwrap().len());
    assert!(!duplicate.contains("ORIGINAL_EVIDENCE"));
}

#[test]
fn child_repeated_narration_gets_loop_feedback_with_different_calls() {
    const NARRATION: &str = "I can see the current version. Let me verify the current state and check the UI header integration.";
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","role":"scout", "task":"Inspect three sources", "solution_space":"s"}),
        ),
        Reply::Text("done"),
    ]);
    let mut script = (0..3)
        .map(|n| Reply::NarratedCall(NARRATION, "read", json!({"path":format!("source-{n}.txt")})))
        .collect::<Vec<_>>();
    script.push(Reply::Text("The sources are inspected."));
    let side = serve(script);
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    for n in 0..3 {
        std::fs::write(
            e.project.path().join(format!("source-{n}.txt")),
            format!("evidence {n}"),
        )
        .unwrap();
    }
    run_turn(&e, &mut Recorder::default());
    assert!(task_result(&main).contains("The sources are inspected."));
    assert!(
        side.requests.lock()[3]["messages"]
            .to_string()
            .contains("kind=\\\"repeated_")
    );
}
