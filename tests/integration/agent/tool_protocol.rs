//! Streamed arguments, reliability checks and wire schema validation.
use super::*;

#[test]
fn streamed_tool_arguments_are_observable_before_validated_invocation() {
    #[derive(Default)]
    struct Progress {
        order: Vec<String>,
        arguments: Vec<(u64, String, String, String)>,
    }
    impl Ui for Progress {
        fn tool_arguments_delta(&mut self, index: u64, id: &str, name: &str, delta: &str) {
            self.order.push(format!("arguments:{name}"));
            self.arguments
                .push((index, id.into(), name.into(), delta.into()));
        }
        fn tool_call(&mut self, name: &str, _: &str) {
            self.order.push(format!("call:{name}"));
        }
    }
    let server = serve(vec![
        Reply::Calls(vec![
            ("read", json!({"path":"first.txt"})),
            ("read", json!({"path":"second.txt"})),
        ]),
        Reply::Text("both files read"),
    ]);
    let e = env(&server.url, "auto");
    std::fs::write(e.project.path().join("first.txt"), "first evidence").unwrap();
    std::fs::write(e.project.path().join("second.txt"), "second evidence").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Progress::default();
    a.turn("read both fixtures", &mut ui).unwrap();
    assert_eq!(ui.arguments.len(), 2);
    assert_eq!(
        (
            &ui.arguments[0].0,
            ui.arguments[0].1.as_str(),
            ui.arguments[0].2.as_str()
        ),
        (&0, "call_0", "read")
    );
    assert_eq!(
        (
            &ui.arguments[1].0,
            ui.arguments[1].1.as_str(),
            ui.arguments[1].2.as_str()
        ),
        (&1, "call_1", "read")
    );
    assert_eq!(
        serde_json::from_str::<Value>(&ui.arguments[0].3).unwrap(),
        json!({"path":"first.txt"})
    );
    assert_eq!(
        serde_json::from_str::<Value>(&ui.arguments[1].3).unwrap(),
        json!({"path":"second.txt"})
    );
    assert_eq!(
        ui.order,
        ["arguments:read", "arguments:read", "call:read", "call:read"]
    );
    let requests = server.requests.lock();
    assert!(
        requests[1]["messages"]
            .to_string()
            .contains("first evidence")
            && requests[1]["messages"]
                .to_string()
                .contains("second evidence")
    );
}

#[test]
fn reliability_capability_check_executes_only_disposable_expected_calls() {
    if skip_without_sandbox() {
        return;
    }
    let server = serve_fn(
        Arc::new(|request| {
            if request["tools"].as_array().unwrap().len() == 2 {
                return Reply::Calls(vec![
                    ("read", json!({"path":"fixture.py"})),
                    ("glob", json!({"pattern":"*.py"})),
                ]);
            }
            let name = request["tools"][0]["function"]["name"].as_str().unwrap();
            let content = request["messages"].as_array().unwrap().last().unwrap()["content"]
                .as_str()
                .unwrap();
            let args: Value =
                serde_json::from_str(content.split_once("arguments: ").unwrap().1).unwrap();
            match name {
                "read" => Reply::Call("read", args),
                "write" => Reply::Call("write", args),
                "edit" => Reply::Call("edit", args),
                "grep" => Reply::Call("grep", args),
                "glob" => Reply::Call("glob", args),
                "todo" => Reply::Call("todo", args),
                "bash" => Reply::Call("bash", args),
                _ => panic!("unexpected probe tool"),
            }
        }),
        None,
        None,
    );
    let mut e = env(&server.url, "auto");
    std::fs::write(
        e.project.path().join("fixture.py"),
        "user source must remain unchanged",
    )
    .unwrap();
    let report = dial::reliability::check(&e.config).unwrap();
    assert_eq!(report["passed"], 8, "{report}");
    assert_eq!(report["batch_passed"], true);
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("fixture.py")).unwrap(),
        "user source must remain unchanged"
    );
    assert!(!e.project.path().join("created.txt").exists());
    assert!(dial::reliability::measured(&e.config).is_some());
    let profile = dial::llm::profiles::ModelProfile {
        provider: e.config.selection().provider,
        model: e.config.model.clone(),
        capabilities: dial::llm::profiles::ModelCapabilities {
            parallel_tool_calls: Some(false),
            ..Default::default()
        },
        ..Default::default()
    };
    e.config.model_profiles.insert("single".into(), profile);
    e.config.model_profile = Some("single".into());
    let report = dial::reliability::check(&e.config).unwrap();
    assert_eq!(report["batch_disabled"], true);
    assert_eq!(report["passed"], 7);
    assert_eq!(report["total"], 7);
    assert!(report["cases"].as_array().unwrap().last().unwrap()["skipped"] == true);
}

#[test]
fn reliability_stops_different_contract_failures_without_executing_them() {
    let server = serve(vec![
        Reply::Call("read", json!({"action":"file","path":5})),
        // Compatibility accepts numeric and Boolean string fields as their JSON text.
        // An object is unambiguously invalid for write content and must not create the file.
        Reply::Call(
            "write",
            json!({"path":"must-not-exist.txt","content":{"body":5}}),
        ),
        Reply::Calls(vec![
            (
                "write",
                json!({"path":"must-not-exist.txt","content":"bad batch"}),
            ),
            ("read", json!({"action":"file","path":"existing.txt"})),
        ]),
        Reply::Text("No tool operation ran."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.reliability.auto_continue_rounds = 0; // this test exercises the stop itself
    e.config.reliability.measured_interfaces = true;
    std::fs::write(e.project.path().join("existing.txt"), "evidence").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = a.turn("Fix a fixture", &mut ui).unwrap();
    // Contract failures escalate; the turn is no longer ended for them. With no successful
    // observation the reply gets the one investigation nudge, which only advises: the next
    // tool-free answer is accepted rather than ending the turn Incomplete.
    assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    let sentinel = e.project.path().join("must-not-exist.txt");
    assert!(
        !sentinel.exists(),
        "sentinel: {:?}; tool results: {:?}; reliability: {}",
        std::fs::read_to_string(&sentinel),
        ui.results,
        a.session().control_state()["reliability"]
    );
    assert_eq!(ui.results.len(), 4, "{:?}", ui.results);
    for ((name, text, failed), (expected, diagnostic)) in ui.results.iter().zip([
        ("read", "$.path"),
        ("write", "$.content"),
        ("write", "entire batch is rejected"),
        ("read", "entire batch is rejected"),
    ]) {
        assert_eq!(name, expected);
        assert!(*failed && text.contains(diagnostic), "{text}");
    }
    assert_eq!(server.requests.lock().len(), 5);
    let control = a.session().control_state();
    assert_eq!(control["reliability"]["interface"], "compact single call");
    assert_eq!(control["reliability"]["stats"]["successes"], 0);
}

#[test]
fn strict_tool_wire_schema_and_optional_nulls_preserve_execution_contract() {
    let server = serve(vec![
        Reply::Call(
            "read",
            json!({"path":"fixture.txt","limit":null,"offset":null}),
        ),
        Reply::Text("Read succeeded"),
    ]);
    let mut e = env(&server.url, "auto");
    let profile = dial::llm::profiles::ModelProfile {
        provider: e.config.selection().provider,
        model: e.config.model.clone(),
        capabilities: dial::llm::profiles::ModelCapabilities {
            temperature: true,
            strict_tools: true,
            parallel_tool_calls: Some(false),
            ..Default::default()
        },
        ..Default::default()
    };
    e.config.model_profiles.insert("strict".into(), profile);
    e.config.model_profile = Some("strict".into());
    std::fs::write(e.project.path().join("fixture.txt"), "real evidence").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("Read fixture.txt", &mut Recorder::default())
        .unwrap();
    assert_eq!(a.metrics().tool_contract_errors, 0);
    let requests = server.requests.lock();
    let read = requests[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == "read")
        .unwrap();
    assert_eq!(read["function"]["strict"], true);
    assert_eq!(
        read["function"]["parameters"]["properties"]["limit"]["type"],
        json!(["integer", "null"])
    );
    assert_eq!(requests[0]["parallel_tool_calls"], false);
    assert!(
        requests[1]["messages"]
            .to_string()
            .contains("real evidence")
    );
}
