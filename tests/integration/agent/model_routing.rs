//! Provider authentication, delegated model selection and fallback.
use super::*;

#[test]
fn saved_provider_credentials_authorize_real_http_requests() {
    let server = serve_authenticated(vec![Reply::Text("authorized")], Some("fixture-token"));
    let e = env(&server.url, "auto");
    dial::llm::catalog::save_credential(&e.layout.user_dir, &server.url, "fixture-token").unwrap();
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    assert_eq!(
        a.turn("hello", &mut Recorder::default()).unwrap().text,
        "authorized"
    );
}

#[test]
fn delegated_task_uses_its_role_and_returns_to_the_main_model() {
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","role":"scout","task":"Inspect this project.","solution_space":"s"}),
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
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    assert_eq!(
        a.turn("Delegate an investigation.", &mut Recorder::default())
            .unwrap()
            .text,
        "main finished"
    );
    assert_eq!(side.requests.lock()[0]["model"], "side-model");
    let main_requests = main.requests.lock();
    assert_eq!(main_requests[1]["model"], "scripted");
    assert!(
        main_requests[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "tool"
                && m["content"].as_str().is_some_and(|content| content
                    .starts_with("independent findings\n\n[Controller acceptance: ")))
    );
}

#[test]
fn task_role_models_reach_sync_and_background_requests_without_changing_the_parent() {
    for action in ["run", "start"] {
        for scenario in ["task", "specialists", "helper-defaults"] {
            let mut replies = vec![Reply::Call(
                "agent",
                json!({"action":action,"tasks":[
                    {"role":"worker","task":"implement","solution_space":"s"},
                    {"role":"scout","task":"inspect","solution_space":"s"},
                    {"role":"reviewer","task":"review","solution_space":"s"},
                    {"role":"planner","task":"plan","solution_space":"s"},
                    {"role":"test-runner","task":"test","solution_space":"s"}
                ]}),
            )];
            if action == "start" {
                replies.push(Reply::Call("agent", json!({"action":"wait"})));
            }
            replies.push(Reply::Text("parent finished"));
            let main = serve(replies);
            let side = serve_fn(Arc::new(|_| Reply::Text("child finished")), None, None);
            let mut e = env(&main.url, "auto");
            let roles: &[&str] = match scenario {
                "task" => &["task"],
                "specialists" => &["task", "small", "tester", "coach"],
                _ => &["coach", "small"],
            };
            for role in roles {
                e.config.model_roles.insert(
                    (*role).into(),
                    dial::llm::model_config::ModelSelection {
                        provider: "reviewer".into(),
                        model: format!("{role}-model"),
                        base_url: Some(side.url.clone()),
                        ..Default::default()
                    },
                );
            }
            let mut ui = Recorder::default();
            assert_eq!(
                run_turn(&e, &mut ui).text,
                "parent finished",
                "{action}, scenario={scenario}"
            );
            let mut models: Vec<_> = side
                .requests
                .lock()
                .iter()
                .map(|r| r["model"].as_str().unwrap().to_owned())
                .collect();
            models.sort();
            let mut expected = match scenario {
                "specialists" => vec![
                    "task-model",
                    "small-model",
                    "tester-model",
                    "coach-model",
                    "tester-model",
                ],
                "helper-defaults" => vec![
                    "coach-model",
                    "small-model",
                    "coach-model",
                    "coach-model",
                    "coach-model",
                ],
                _ => vec!["task-model"; 5],
            };
            expected.sort();
            assert_eq!(
                models, expected,
                "{action}, scenario={scenario}: {:?}",
                ui.results
            );
            assert!(
                main.requests
                    .lock()
                    .iter()
                    .all(|r| r["model"] == "scripted")
            );
        }
    }
}

#[test]
fn subagent_roles_reach_distinct_backends_and_custom_base_roles_keep_their_thinking() {
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","tasks":[
                {"role":"custom-review","task":"review-only","solution_space":"s"},
                {"role":"custom-plan","task":"plan-only","solution_space":"s"},
                {"role":"test-runner","task":"test-only","solution_space":"s"}
            ]}),
        ),
        Reply::Text("Role routing verified."),
    ]);
    let review = serve_fn(
        Arc::new(|_| Reply::Text("Review/test complete.")),
        None,
        None,
    );
    let plan = serve(vec![Reply::Text("Plan complete.")]);
    let mut e = env(&main.url, "auto");
    for (role, model, url) in [
        ("tester", "review-model", &review.url),
        ("coach", "plan-model", &plan.url),
    ] {
        e.config.model_roles.insert(
            role.into(),
            dial::llm::model_config::ModelSelection {
                provider: "reviewer".into(),
                model: model.into(),
                base_url: Some(url.clone()),
                ..Default::default()
            },
        );
    }
    e.config.agents.insert(
        "custom-review".into(),
        serde_json::from_value(
            json!({"base":"reviewer","prompt":"Review only.","thinking_level":"high"}),
        )
        .unwrap(),
    );
    e.config.agents.insert(
        "custom-plan".into(),
        serde_json::from_value(json!({"base":"planner","prompt":"Plan only."})).unwrap(),
    );
    e.config.model_profiles.insert(
        "review-controls".into(),
        dial::llm::profiles::ModelProfile {
            provider: "reviewer".into(),
            model: "review-model".into(),
            capabilities: dial::llm::profiles::ModelCapabilities {
                reasoning: dial::llm::profiles::ReasoningApi::OpenaiEffort,
                reasoning_efforts: vec![dial::llm::profiles::ReasoningEffort::High],
                ..Default::default()
            },
            ..Default::default()
        },
    );
    assert_eq!(
        run_turn(&e, &mut Recorder::default()).text,
        "Role routing verified."
    );
    let review_requests = review.requests.lock();
    assert_eq!(
        review_requests.len(),
        2,
        "reviewer and test runner must both use tester"
    );
    assert!(
        review_requests
            .iter()
            .all(|request| request["model"] == "review-model")
    );
    let custom = review_requests
        .iter()
        .find(|request| prompt_of(request) == "review-only")
        .unwrap();
    assert_eq!(custom["reasoning_effort"], "high");
    assert_eq!(plan.requests.lock()[0]["model"], "plan-model");
    let result = task_result(&main);
    assert!(
        result.contains("role tester, model reviewer/review-model"),
        "{result}"
    );
    assert!(
        result.contains("role coach, model reviewer/plan-model"),
        "{result}"
    );
}

#[test]
fn custom_subagents_in_one_role_keep_distinct_model_overrides_in_sync_and_background_runs() {
    for action in ["run", "start"] {
        let mut replies = vec![Reply::Call(
            "agent",
            json!({"action":action,"tasks":[
                {"role":"alpha","task":"alpha slice","solution_space":"s"},
                {"role":"beta","task":"beta slice","solution_space":"s"}
            ]}),
        )];
        if action == "start" {
            replies.push(Reply::Call("agent", json!({"action":"wait"})));
        }
        replies.push(Reply::Text("Both slices complete."));
        let main = serve(replies);
        let side = serve_fn(Arc::new(|_| Reply::Text("Slice complete.")), None, None);
        let mut e = env(&main.url, "auto");
        with_subagent_role(&mut e, &side.url);
        for (name, model) in [("alpha", "alpha-model"), ("beta", "beta-model")] {
            e.config.agents.insert(
                name.into(),
                serde_json::from_value(
                    json!({"base":"scout","prompt":"Investigate your slice.","model":[model]}),
                )
                .unwrap(),
            );
        }
        assert_eq!(
            run_turn(&e, &mut Recorder::default()).text,
            "Both slices complete."
        );
        let mut models: Vec<String> = side
            .requests
            .lock()
            .iter()
            .map(|request| request["model"].as_str().unwrap().to_owned())
            .collect();
        models.sort();
        assert_eq!(models, ["alpha-model", "beta-model"], "{action}");
        if action == "start" {
            let root = e.layout.state_dir.join("subagents");
            let files: Vec<_> = std::fs::read_dir(root)
                .unwrap()
                .flat_map(|entry| std::fs::read_dir(entry.unwrap().path()).unwrap())
                .map(|entry| entry.unwrap().path())
                .collect();
            let mut recorded: Vec<_> = files
                .iter()
                .map(|path| {
                    let text = std::fs::read_to_string(path).unwrap();
                    let end: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
                    assert_eq!(end["role"], "small");
                    assert_eq!(end["model_source"], "definition");
                    end["model"].as_str().unwrap().to_owned()
                })
                .collect();
            recorded.sort();
            assert_eq!(recorded, ["reviewer/alpha-model", "reviewer/beta-model"]);
        }
    }
}

#[test]
fn markdown_subagents_use_role_and_thinking_selectors_in_both_launch_paths() {
    for action in ["run", "start"] {
        let arguments = if action == "start" {
            json!({"action":"start","role":"file-review","task":"Review the slice",
                "scope":"The assigned slice only","deliverable":"Review findings"})
        } else {
            json!({"action":"run","role":"file-review","task":"Review the slice",
                "solution_space":"The assigned slice only"})
        };
        let mut replies = vec![Reply::Call("agent", arguments)];
        if action == "start" {
            replies.push(Reply::Call("agent", json!({"action":"wait"})));
        }
        replies.push(Reply::Text("File reviewer complete."));
        let main = serve(replies);
        let side = serve(vec![Reply::Text("No findings in the assigned slice.")]);
        let mut e = env(&main.url, "auto");
        with_subagent_role(&mut e, &side.url);
        let mut selection = e.config.model_roles["small"].clone();
        selection.model = "file-review-model".into();
        e.config.model_roles.insert("tester".into(), selection);
        e.config.model_profiles.insert(
            "file-review-controls".into(),
            dial::llm::profiles::ModelProfile {
                provider: "reviewer".into(),
                model: "file-review-model".into(),
                capabilities: dial::llm::profiles::ModelCapabilities {
                    reasoning: dial::llm::profiles::ReasoningApi::OpenaiEffort,
                    reasoning_efforts: vec![dial::llm::profiles::ReasoningEffort::None],
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        let defs = e.project.path().join(".dial/agents");
        std::fs::create_dir_all(&defs).unwrap();
        std::fs::write(defs.join("file-review.md"),
            "---\nname: file-review\ndescription: reviews a slice\nmodel: ['@tester']\nthinking_level: off\n---\nReview your assigned slice."
        ).unwrap();
        assert_eq!(
            run_turn(&e, &mut Recorder::default()).text,
            "File reviewer complete."
        );
        let requests = side.requests.lock();
        assert_eq!(requests.len(), 1, "{action}: {}", task_result(&main));
        assert_eq!(requests[0]["model"], e.config.model_roles["tester"].model);
        assert_eq!(requests[0]["reasoning_effort"], "none");
        if action == "start" {
            let transcript = std::fs::read_dir(e.layout.state_dir.join("subagents"))
                .unwrap()
                .flat_map(|entry| std::fs::read_dir(entry.unwrap().path()).unwrap())
                .next()
                .unwrap()
                .unwrap()
                .path();
            let contents = std::fs::read_to_string(transcript).unwrap();
            let header: Value = serde_json::from_str(contents.lines().next().unwrap()).unwrap();
            assert_eq!(header["role"], "tester");
            assert_eq!(header["model"], "reviewer/file-review-model");
        } else {
            assert!(task_result(&main).contains("No findings in the assigned slice."));
        }
    }
}

#[test]
fn assigned_local_subagent_model_never_reuses_the_parent_endpoint() {
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","role":"reviewer","task":"Review code","solution_space":"s"}),
        ),
        Reply::Text("The requested local model is unavailable."),
    ]);
    let mut e = env(&main.url, "auto");
    let absent = e.project.path().join("absent-local-model");
    e.config.model_roles.insert(
        "tester".into(),
        dial::llm::model_config::ModelSelection {
            provider: "mlx".into(),
            model: absent.to_string_lossy().into_owned(),
            ..Default::default()
        },
    );
    assert_eq!(
        run_turn(&e, &mut Recorder::default()).text,
        "The requested local model is unavailable."
    );
    assert_eq!(
        main.requests.lock().len(),
        2,
        "The child must never run on the parent's endpoint"
    );
    let result = task_result(&main);
    assert!(result.contains("subagent provider unavailable"), "{result}");
    assert!(
        result.contains(&absent.to_string_lossy().to_string()),
        "{result}"
    );
}

#[test]
fn configured_subagent_fallback_is_used_before_work_but_never_replays_completed_tools() {
    for progressed in [false, true] {
        let main = serve(vec![
            Reply::Call(
                "agent",
                json!({"action":"run","role":"routed","task":"Find the marker","solution_space":"s"}),
            ),
            Reply::Text("Worker result received."),
        ]);
        let mut responses = vec![];
        if progressed {
            responses.push(Reply::Call("read", json!({"path":"marker.txt"})));
        }
        responses.push(Reply::Http(402, "Insufficient credits"));
        let primary = serve(responses);
        let backup = serve(vec![Reply::Text("The marker is ORCHID.")]);
        let mut e = env(&main.url, "auto");
        std::fs::write(e.project.path().join("marker.txt"), "ORCHID\n").unwrap();
        e.config.retry.max_attempts = 1;
        for (role, url, model) in [
            ("small", &primary.url, "primary"),
            ("tester", &backup.url, "backup"),
        ] {
            e.config.model_roles.insert(
                role.into(),
                dial::llm::model_config::ModelSelection {
                    provider: "reviewer".into(),
                    model: model.into(),
                    base_url: Some(url.clone()),
                    ..Default::default()
                },
            );
        }
        e.config.agents.insert(
            "routed".into(),
            serde_json::from_value(
                json!({"base":"scout","prompt":"Find the marker.","model":["@small","@tester"]}),
            )
            .unwrap(),
        );
        run_turn(&e, &mut Recorder::default());
        if progressed {
            assert!(
                backup.requests.lock().is_empty(),
                "fallback must not restart a child after it has run tools"
            );
        } else {
            assert_eq!(backup.requests.lock().len(), 1);
            let result = task_result(&main);
            assert!(result.contains("ORCHID"), "{result}");
        }
    }
}
