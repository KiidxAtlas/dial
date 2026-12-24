//! Experience capture, replay safeguards and adaptive settings.
use super::*;

fn experience_checks(e: &mut Env) {
    e.config.assistance.enabled = true;
    e.config.verification.enabled = false; // Explicit tool checks still record their observed result.
    e.config.verification.commands = vec![VerificationCommand {
        name: "value check".into(),
        command: "test \"$(cat value.txt)\" = fixed".into(),
        file_extensions: vec!["txt".into()],
        timeout_secs: 5,
    }];
    e.config.verification.behavioral_checks = vec!["value check".into()];
}
#[test]
fn experience_capture_replay_and_stale_refusal_use_real_tools() {
    if skip_without_sandbox() {
        return;
    }
    let server = serve(vec![
        Reply::Call("read", json!({"path":"value.txt"})),
        Reply::Call("write", json!({"path":"value.txt","content":"fixed"})),
        Reply::Call(
            "shell",
            json!({"action":"run","command":"test \"$(cat value.txt)\" = fixed"}),
        ),
        Reply::Text("Repaired."),
    ]);
    let mut e = env(&server.url, "auto");
    experience_checks(&mut e);
    std::fs::write(e.project.path().join("value.txt"), "old").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("repair value", &mut Recorder::default()).unwrap();
    let store = dial::storage::experience::Experience::open(&e.layout).unwrap();
    let entries = store.inspect().unwrap();
    let recipe = entries["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["kind"] == "recipe")
        .expect("observed edit with passing behavioral check should save a recipe");
    let id = recipe["id"].as_str().unwrap().to_owned();
    let replay = serve(vec![
        Reply::Call(
            "tools",
            json!({"action":"load","names":["memory.experience"]}),
        ),
        Reply::Call(
            "memory",
            json!({"action":"experience","operation":"run","id":id}),
        ),
        Reply::Text("Done."),
    ]);
    let mut resumed = env(&replay.url, "auto");
    resumed.layout = e.layout.clone();
    resumed.config = e.config.clone();
    resumed.config.endpoint.as_mut().unwrap().base_url = replay.url.clone();
    std::fs::write(e.project.path().join("value.txt"), "old").unwrap();
    let mut a = agent_with(&resumed, None, Arc::new(AtomicBool::new(false)));
    a.turn("run recorded recipe", &mut Recorder::default())
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("value.txt")).unwrap(),
        "fixed"
    );
    assert!(offers_action(
        &replay.requests.lock()[1],
        "memory",
        "experience"
    ));
    drop(a);
    let stale = serve(vec![
        Reply::Call(
            "tools",
            json!({"action":"load","names":["memory.experience"]}),
        ),
        Reply::Call(
            "memory",
            json!({"action":"experience","operation":"run","id":id}),
        ),
        Reply::Text("Stale; investigate."),
    ]);
    resumed.config.endpoint.as_mut().unwrap().base_url = stale.url.clone();
    std::fs::write(e.project.path().join("value.txt"), "concurrent edit").unwrap();
    let mut a = agent_with(&resumed, None, Arc::new(AtomicBool::new(false)));
    a.turn("reuse recipe", &mut Recorder::default()).unwrap();
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("value.txt")).unwrap(),
        "concurrent edit"
    );
    let requests = stale.requests.lock();
    assert!(offers_action(&requests[1], "memory", "experience"));
    assert!(
        requests[2]["messages"]
            .to_string()
            .contains("preconditions changed")
    );
}
#[test]
fn experience_requires_current_behavioral_check_after_last_write() {
    let server = serve(vec![
        Reply::Call("write", json!({"path":"value.txt","content":"fixed"})),
        Reply::Call(
            "shell",
            json!({"action":"run","command":"test \"$(cat value.txt)\" = fixed"}),
        ),
        Reply::Call("write", json!({"path":"value.txt","content":"unchecked"})),
        Reply::Text("Unverified."),
    ]);
    let mut e = env(&server.url, "auto");
    experience_checks(&mut e);
    std::fs::write(e.project.path().join("value.txt"), "old").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("repair value", &mut Recorder::default()).unwrap();
    let report = dial::storage::experience::Experience::open(&e.layout)
        .unwrap()
        .inspect()
        .unwrap();
    assert!(
        !report["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == "recipe")
    );
}
#[test]
fn experience_ledger_survives_session_resume_and_unrelated_source_changes() {
    let server = serve(vec![
        Reply::Call("read", json!({"path":"a.rs"})),
        Reply::Text("Observed."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.assistance.enabled = true;
    std::fs::write(e.project.path().join("a.rs"), "fn a() {}\n").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("where is entry point", &mut Recorder::default())
        .unwrap();
    let state = a.session().control_state();
    assert_eq!(
        state["investigation_ledger"]["observations"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let path = a.session().path().unwrap().to_owned();
    drop(a);
    let resumed = serve(vec![
        Reply::Call(
            "memory",
            json!({"action":"experience","operation":"ledger"}),
        ),
        Reply::Text("Reused."),
    ]);
    let mut e = e;
    e.config.endpoint.as_mut().unwrap().base_url = resumed.url.clone();
    std::fs::write(e.project.path().join("unrelated.rs"), "fn unrelated() {}\n").unwrap();
    let session = Session::open(&path).unwrap();
    let mut a = Agent::interactive(
        &e.config,
        make_backend(&e.config).unwrap(),
        e.layout.clone(),
        session,
        None,
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    a.turn("where is entry point", &mut Recorder::default())
        .unwrap();
    assert!(
        resumed.requests.lock()[0]["messages"]
            .to_string()
            .contains("unchanged source evidence")
    );
}
#[test]
fn experience_teacher_is_opt_in_and_cannot_replace_recipe_evidence() {
    if skip_without_sandbox() {
        return;
    }
    let main = serve(vec![
        Reply::Call("read", json!({"path":"value.txt"})),
        Reply::Call("write", json!({"path":"value.txt","content":"fixed"})),
        Reply::Call(
            "shell",
            json!({"action":"run","command":"test \"$(cat value.txt)\" = fixed"}),
        ),
        Reply::Text("Fixed."),
    ]);
    let teacher = serve(vec![Reply::Text(
        "{\"lesson\":\"Check the changed value using the configured assertion.\"}",
    )]);
    let mut e = env(&main.url, "auto");
    experience_checks(&mut e);
    e.config.assistance.teacher_enabled = true;
    e.config.model_roles.insert(
        "coach".into(),
        dial::llm::model_config::ModelSelection {
            provider: "teacher".into(),
            model: "teacher-model".into(),
            base_url: Some(teacher.url.clone()),
            ..Default::default()
        },
    );
    // Completion review also uses the coach route; this test isolates the teacher request.
    e.config.verification.review.enabled = Some(false);
    std::fs::write(e.project.path().join("value.txt"), "old").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("repair value", &mut Recorder::default()).unwrap();
    assert_eq!(teacher.requests.lock().len(), 1);
    assert!(
        teacher.requests.lock()[0]["tools"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    let report = dial::storage::experience::Experience::open(&e.layout)
        .unwrap()
        .inspect()
        .unwrap();
    let recipe = report["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["kind"] == "recipe")
        .unwrap();
    assert!(
        recipe["payload"]["lesson"]
            .as_str()
            .unwrap()
            .contains("configured assertion")
    );
    assert_eq!(
        recipe["payload"]["checks"][0],
        "test \"$(cat value.txt)\" = fixed"
    );
}

#[test]
fn experience_replay_still_requires_each_write_approval() {
    #[derive(Default)]
    struct DenyWrites {
        writes: usize,
    }
    impl Ui for DenyWrites {
        fn approve(&mut self, name: &str, _: &str) -> Decision {
            if name == "write" {
                self.writes += 1;
                Decision::Deny
            } else {
                Decision::Allow
            }
        }
    }
    let server = serve(vec![Reply::Text("placeholder")]);
    let mut e = env(&server.url, "ask");
    experience_checks(&mut e);
    std::fs::write(e.project.path().join("value.txt"), "old").unwrap();
    let ws = dial::tools::Workspace::new(e.project.path()).unwrap();
    let store = dial::storage::experience::Experience::open(&e.layout).unwrap();
    let id = store
        .recipe(&dial::storage::experience::Recipe {
            objective: "repair value".into(),
            model: e.config.model.clone(),
            session: "fixture".into(),
            steps: vec![dial::storage::experience::Step {
                tool: "write".into(),
                args: json!({"path":"value.txt","content":"fixed"}),
                sources: dial::storage::experience::preconditions(
                    &ws,
                    "write",
                    &json!({"path":"value.txt"}),
                ),
            }],
            checks: vec![e.config.verification.commands[0].command.clone()],
            lesson: None,
        })
        .unwrap();
    let replay = serve(vec![
        Reply::Call(
            "tools",
            json!({"action":"load","names":["memory.experience"]}),
        ),
        Reply::Call(
            "memory",
            json!({"action":"experience","operation":"run","id":id}),
        ),
        Reply::Text("Write denied."),
    ]);
    e.config.endpoint.as_mut().unwrap().base_url = replay.url.clone();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = DenyWrites::default();
    a.turn("reuse recipe", &mut ui).unwrap();
    assert_eq!(ui.writes, 1, "the replay must ask before writing");
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("value.txt")).unwrap(),
        "old"
    );
    let requests = replay.requests.lock();
    assert!(offers_action(&requests[1], "memory", "experience"));
    assert!(requests[2]["messages"].to_string().contains("denied"));
}

#[test]
fn experience_does_not_capture_untracked_shell_mutations() {
    if skip_without_sandbox() {
        return;
    }
    let server = serve(vec![
        Reply::Call("write", json!({"path":"value.txt","content":"fixed"})),
        Reply::Call(
            "shell",
            json!({"action":"run","command":"printf other > untracked.txt"}),
        ),
        Reply::Call(
            "shell",
            json!({"action":"run","command":"test \"$(cat value.txt)\" = fixed"}),
        ),
        Reply::Text("Finished."),
    ]);
    let mut e = env(&server.url, "auto");
    experience_checks(&mut e);
    std::fs::write(e.project.path().join("value.txt"), "old").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("repair value", &mut Recorder::default()).unwrap();
    let report = dial::storage::experience::Experience::open(&e.layout)
        .unwrap()
        .inspect()
        .unwrap();
    assert!(
        !report["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == "recipe")
    );
    assert!(e.project.path().join("untracked.txt").is_file());
}

#[test]
fn adaptive_settings_follow_real_reads_edits_checks_and_review_handoff() {
    if skip_without_sandbox() {
        return;
    }
    let server = serve(vec![
        Reply::Call("read", json!({"path":"marker.txt"})),
        Reply::Call("write", json!({"path":"marker.txt","content":"after\n"})),
        Reply::Call(
            "shell",
            json!({"action":"run","command":"python3 -m unittest discover -s tests","check":true}),
        ),
        Reply::Call("read", json!({"path":"missing.txt"})),
        Reply::Text("Updated and checked the marker."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.harness.max_tokens = 8192;
    e.config.verification.enabled = false;
    e.config.adaptive.sampling = true;
    // Local models keep their own sampling by default; phase sampling applies to Dial's.
    e.config.assistance.local.sampling = dial::config::types::LocalSamplingSource::Harness;
    e.config.adaptive.output_limits = true;
    let profile = dial::llm::profiles::ModelProfile {
        provider: e.config.selection().provider,
        model: e.config.model.clone(),
        capabilities: dial::llm::profiles::ModelCapabilities {
            temperature: true,
            top_p: true,
            seed: true,
            ..Default::default()
        },
        ..Default::default()
    };
    e.config.model_profiles.insert("sampling".into(), profile);
    e.config.model_profile = Some("sampling".into());
    std::fs::write(e.project.path().join("marker.txt"), "before\n").unwrap();
    std::fs::create_dir(e.project.path().join("tests")).unwrap();
    std::fs::write(e.project.path().join("tests/test_ok.py"),"import unittest\nclass Check(unittest.TestCase):\n def test_ok(self): self.assertEqual(1, 1)\n").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("Implement the marker change", &mut Recorder::default())
        .unwrap();
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 5);
    assert_eq!(requests[0]["temperature"], 0.2);
    assert_eq!(requests[2]["temperature"], 0.15);
    assert_eq!(requests[3]["temperature"], 0.05);
    assert_eq!(requests[4]["temperature"], 0.1);
    assert_eq!(requests[0]["max_tokens"], 2048);
    assert_eq!(requests[2]["max_tokens"], 8192);
    assert_eq!(requests[3]["max_tokens"], 1536);
    let control = a.session().control_state();
    assert_eq!(control["adaptive_policy"]["selection"]["phase"], "recovery");
    assert_eq!(control["adaptive_history"].as_array().unwrap().len(), 4);
}
