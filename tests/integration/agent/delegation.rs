//! Role prompts, shared evidence, task arguments and output validation.
use super::*;

#[test]
fn ordinary_turns_offer_task_and_skill_and_state_the_delegation_rules() {
    let server = serve(vec![Reply::Text("done")]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("Summarize the readme.", &mut Recorder::default())
        .unwrap();
    let requests = server.requests.lock();
    let names = tool_names(&requests[0]);
    assert!(offers_action(&requests[0], "agent", "run"), "{names:?}");
    assert!(names.iter().any(|n| n == "skill"), "{names:?}");
    assert!(
        requests[0]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "system" && m["content"].to_string().contains("# Delegation")),
        "system prompt lacks the delegation section"
    );
}

#[test]
fn task_items_receive_shared_context_goal_and_their_skill_body() {
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run",
                "context": "SHARED_CONTEXT_MARKER: the parser lives in src/parse.rs",
                "tasks": [{"role":"scout",
                    "task": "Inspect the parser.",
                    "solution_space": "read-only survey",
                    "skills": ["evidence"]
                }]
            }),
        ),
        Reply::Text("main finished"),
    ]);
    let side = serve(vec![Reply::Text("independent findings")]);
    let mut e = env(&main.url, "auto");
    e.config.model_roles.insert(
        "small".into(),
        dial::llm::model_config::ModelSelection {
            provider: "reviewer".into(),
            model: "side-model".into(),
            base_url: Some(side.url.clone()),
            ..Default::default()
        },
    );
    let skill_dir = e.layout.skills_dirs()[0].join("evidence");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: evidence\ndescription: test evidence\n---\n\nRead the actual evidence.",
    )
    .unwrap();
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    assert_eq!(
        a.turn("Delegate an investigation.", &mut Recorder::default())
            .unwrap()
            .text,
        "main finished"
    );
    let side_requests = side.requests.lock();
    let child = side_requests[0].to_string();
    assert!(child.contains("SHARED_CONTEXT_MARKER"), "{child}");
    assert!(child.contains("Delegate an investigation."), "{child}");
    assert!(child.contains("Inspect the parser."), "{child}");
    assert!(child.contains("read-only survey"), "{child}");
    assert!(child.contains("Read the actual evidence."), "{child}");
    let main_requests = main.requests.lock();
    let result = main_requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool")
        .unwrap()["content"]
        .to_string();
    assert!(result.contains("side-model"), "{result}");
    assert!(result.contains("small"), "{result}");
}

#[test]
fn delegation_efficiency_observes_exact_inspection_overlap_after_report_delivery() {
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","task":"Inspect marker.txt and report", "solution_space":"s", "role":"scout", "max_steps":4}),
        ),
        Reply::Call("read", json!({"path":"marker.txt"})),
        Reply::Text("checked"),
    ]);
    let side = serve(vec![
        Reply::Call("read", json!({"path":"marker.txt"})),
        Reply::Text("marker.txt contains evidence"),
    ]);
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    std::fs::write(e.project.path().join("marker.txt"), "evidence\n").unwrap();
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    a.turn("delegate the inspection", &mut Recorder::default())
        .unwrap();
    let report = a.efficiency_report();
    assert_eq!(report["projection_bytes"]["delivered_worker_results"], 1);
    assert_eq!(
        report["projection_bytes"]["parent_inspections_matching_delivered_workers"],
        1
    );
    assert_eq!(side.requests.lock().len(), 2);
}

#[test]
fn child_rereads_after_an_edit_are_fresh_evidence() {
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","task":"Update marker.txt","solution_space":"s","role":"worker"}),
        ),
        Reply::Text("done"),
    ]);
    let side = serve(vec![
        Reply::Call("read", json!({"path":"marker.txt"})),
        Reply::Call("read", json!({"path":"marker.txt"})),
        Reply::Call(
            "write",
            json!({"path":"marker.txt", "content":"new evidence"}),
        ),
        Reply::Call("read", json!({"path":"marker.txt"})),
        Reply::Text("changed and checked"),
    ]);
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    std::fs::write(e.project.path().join("marker.txt"), "old evidence").unwrap();
    run_turn(&e, &mut Recorder::default());
    let result = task_result(&main);
    assert!(result.contains("changed and checked"), "{result}");
    let requests = side.requests.lock();
    let messages = requests[4]["messages"].as_array().unwrap();
    let result = messages.iter().rev().find(|m| m["role"] == "tool").unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(result.contains("new evidence"));
    assert!(!result.contains("This observation is unchanged"));
}

#[test]
fn each_agent_type_gets_its_own_prompt_and_tool_allowlist() {
    let cases: [(&str, &[&str]); 5] = [
        ("scout", &["read", "search", "shell", "skill"]),
        ("reviewer", &["read", "search", "skill"]),
        ("planner", &["read", "search", "skill"]),
        (
            "worker",
            &["read", "search", "shell", "edit", "write", "skill"],
        ),
        // A config preset is a custom scout.
        ("security", &["read", "search", "shell", "skill"]),
    ];
    for (agent_type, tools) in cases {
        let main = serve(vec![
            Reply::Call(
                "agent",
                json!({"action":"run","role": agent_type, "task": "look", "solution_space": "s"}),
            ),
            Reply::Text("ok"),
        ]);
        let side = serve(vec![Reply::Text("child done")]);
        let mut e = env(&main.url, "auto");
        e.config
            .subagents
            .insert("security".into(), "Hunt for injection bugs.".into());
        with_subagent_role(&mut e, &side.url);
        run_turn(&e, &mut Recorder::default());
        let request = side.requests.lock()[0].clone();
        let names = tool_names(&request);
        // The child's offered list is sorted, so compare membership rather than order.
        for tool in tools {
            assert!(
                names.iter().any(|name| name == tool),
                "{agent_type} lacks {tool}: {names:?}"
            );
        }
        assert!(offers_action(&request, "read", "file"), "{agent_type}");
        assert!(offers_action(&request, "search", "paths"), "{agent_type}");
        assert!(offers_action(&request, "search", "text"), "{agent_type}");
        assert_eq!(
            offers_action(&request, "shell", "run"),
            tools.contains(&"shell")
        );
        // Read-only agents may receive enabled read-only extensions (codebase/memory recall,
        // archive inspection), never writers.
        if agent_type != "worker" {
            for extra in names.iter().filter(|name| !tools.contains(&name.as_str())) {
                assert!(
                    matches!(extra.as_str(), "memory" | "ask"),
                    "{agent_type} got non-read-only tool {extra}"
                );
            }
        }
        let system = system_text(&request);
        assert!(
            system.contains(&format!("You are a {agent_type} subagent")),
            "{agent_type}: {system}"
        );
        assert_eq!(
            system.contains("Hunt for injection bugs."),
            agent_type == "security"
        );
        // The model is told about every type, the preset and the batch form.
        let offered = main.requests.lock()[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["function"]["name"] == "agent")
            .unwrap()
            .clone();
        let description = offered["function"]["description"].as_str().unwrap();
        for name in ["scout", "reviewer", "planner", "worker", "security"] {
            assert!(description.contains(name), "{name}");
        }
        assert!(offered["function"]["parameters"]["properties"]["tasks"].is_object());
    }
}

#[test]
fn an_invalid_task_call_runs_nothing_and_tells_the_model_why() {
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","tasks": [{"task": "fine", "solution_space": "s"}, {"role": "nope", "task": "x", "solution_space": "s"}]}),
        ),
        Reply::Text("ok"),
    ]);
    let side = serve(vec![Reply::Text("never asked")]);
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    run_turn(&e, &mut Recorder::default());
    assert!(
        side.requests.lock().is_empty(),
        "a batch with one bad task must not start any"
    );
    assert!(
        task_result(&main).contains("tasks[1]: unknown agent \"nope\""),
        "{}",
        task_result(&main)
    );
}

#[test]
fn structured_output_is_validated_and_retried_once_with_the_error() {
    let schema = json!({"type": "object", "required": ["count"], "properties": {"count": {"type": "integer"}}, "additionalProperties": false});
    // Recovers: prose first, then a fenced JSON value that satisfies the schema.
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","task": "count", "solution_space": "s", "output_schema": schema}),
        ),
        Reply::Text("ok"),
    ]);
    let side = serve(vec![
        Reply::Text("The count is 3"),
        Reply::Text("```json\n{\"count\": 3}\n```"),
    ]);
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    run_turn(&e, &mut Recorder::default());
    assert_eq!(task_result(&main), "{\"count\":3}");
    let requests = side.requests.lock();
    assert!(system_text(&requests[0]).contains("JSON Schema"));
    let correction = requests[1]["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        correction.contains("rejected") && correction.contains("not valid JSON"),
        "{correction}"
    );
    drop(requests);

    // Gives up: the second answer is still wrong, so there is exactly one retry and then a failure.
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","task": "count", "solution_space": "s", "output_schema": schema}),
        ),
        Reply::Text("ok"),
    ]);
    let side = serve(vec![
        Reply::Text("{\"count\": \"x\"}"),
        Reply::Text("{\"count\": \"y\"}"),
    ]);
    let mut e = env(&main.url, "auto");
    e.config.task.max_schema_retries = 1;
    with_subagent_role(&mut e, &side.url);
    run_turn(&e, &mut Recorder::default());
    let result = task_result(&main);
    assert!(
        result.contains("does not match output_schema")
            && result.contains("$.count: expected integer, got string"),
        "{result}"
    );
    assert_eq!(side.requests.lock().len(), 2);
}

#[test]
fn a_subagent_preset_cannot_reuse_an_agent_type_name() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().join("dial")).unwrap();
    let overlay = |name: &str| -> toml::Table {
        toml::from_str(&format!(
        "model = \"m\"\n[endpoint]\nbase_url = \"http://127.0.0.1:1/v1\"\n[subagents]\n{name} = \"Extra guidance.\"\n")).unwrap()
    };
    let error = Config::load(&layout, Some(overlay("worker")))
        .expect_err("a preset named like an agent type must be refused");
    assert!(
        format!("{error:#}").contains("collides with a built-in agent type"),
        "{error:#}"
    );
    assert!(Config::load(&layout, Some(overlay("security"))).is_ok());
}
