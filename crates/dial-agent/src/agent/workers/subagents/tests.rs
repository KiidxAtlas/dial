use crate::config::subagents::builtin;
use crate::config::subagents::is_reserved;
use crate::config::types::Approval;
use crate::llm::ToolCall;

use super::*;

#[test]
fn worker_queries_distinguish_disconnection_from_interruption() {
    use crate::agent::workflow::questions::QuestionOutcome;

    let interrupt = AtomicBool::new(false);
    let cancel = AtomicBool::new(false);
    for sent in [false, true] {
        assert!(matches!(
            request_questions(&interrupt, &cancel, |_| sent),
            QuestionOutcome::Disconnected
        ));
        assert_eq!(
            request_capture_policy(&interrupt, &cancel, |_| sent).unwrap_err(),
            "memory capture owner disconnected"
        );
    }
    let outcome = request_questions(&interrupt, &cancel, |reply| {
        reply.send(QuestionOutcome::Disconnected).unwrap();
        interrupt.store(true, Ordering::SeqCst);
        true
    });
    assert!(matches!(outcome, QuestionOutcome::Cancelled));
    assert_eq!(
        request_capture_policy(&interrupt, &cancel, |_| panic!("sent after interruption"))
            .unwrap_err(),
        "memory capture cancelled"
    );
    assert!(!cancel.load(Ordering::SeqCst));
}

#[test]
fn controller_grant_cannot_override_job_or_callback_cancellation() {
    let interrupt = AtomicBool::new(false);
    let cancel = AtomicBool::new(true);
    assert!(matches!(
        request_approval(&interrupt, &cancel, |_| panic!("sent a cancelled request")),
        Err(Denial::User)
    ));
    cancel.store(false, Ordering::SeqCst);
    let result = request_mutation(&interrupt, &cancel, |reply| {
        reply.send(Ok(())).unwrap();
        interrupt.store(true, Ordering::SeqCst);
        true
    });
    assert_eq!(result.unwrap_err(), "native mutation cancelled");
    assert!(cancel.load(Ordering::SeqCst));
}

#[test]
fn mutation_controller_distinguishes_disconnect_from_a_decision() {
    let interrupt = AtomicBool::new(false);
    let cancel = AtomicBool::new(false);
    for sent in [false, true] {
        let result = request_mutation(&interrupt, &cancel, |_| sent);
        assert_eq!(
            result.unwrap_err(),
            "native mutation controller unavailable"
        );
    }
    for decision in [Ok(()), Err(String::from("outside scope"))] {
        let result = request_mutation(&interrupt, &cancel, |reply| {
            reply.send(decision.clone()).is_ok()
        });
        assert_eq!(result, decision);
    }
}

#[test]
fn fresh_run_and_start_handoffs_match_without_replacing_explicit_context() {
    let config = config(&[]);
    let args = json!({"task":"inspect parser","solution_space":"area audit","context":"explicit background"});
    let control = json!({"original_goal":"repair parser", "working_state":{"claim":"unverified"}});
    let todos: Vec<crate::agent::workflow::todo::Task> = serde_json::from_value(json!([
        {"content":"closed", "status":"completed"},
        {"content":"next", "status":"pending"},
        {"content":"active", "status":"in_progress"}
    ]))
    .unwrap();
    let check = "parser.rs → parser tests (not run)";
    let handoff = Handoff::capture(&control, &todos).with_change_check_hint(Some(check.into()));
    let mut run = parse(&args, &config).unwrap();
    let mut start_args = args.clone();
    start_args["action"] = json!("start");
    let mut start = parse(&start_args, &config).unwrap();
    handoff.apply(&mut run.jobs);
    handoff.apply(&mut start.jobs);
    let brief = start.jobs[0].brief();
    assert_eq!(run.jobs[0].brief(), brief);
    assert!(brief.contains("repair parser"));
    assert!(brief.contains("recorded claims, not verified"));
    assert!(brief.contains("explicit background"));
    assert!(brief.contains("inspect parser"));
    assert!(!brief.contains("closed"));
    assert!(brief.find("active").unwrap() < brief.find("next").unwrap());
    assert!(brief.contains("advisory data for the parent checkpoint only"));
    assert!(brief.contains("isolated workers do not share that checkpoint"));
    assert!(brief.contains("not worker acceptance"));
    assert!(brief.contains(check));
    assert!(brief.find(check).unwrap() < brief.find("Assignment:").unwrap());

    let long = Handoff::capture(
        &json!({"original_goal":"x".repeat(100_000), "working_state":"y".repeat(100_000)}),
        &todos,
    );
    assert!(long.goal.unwrap().len() < 5000);
    assert!(long.working_state.unwrap().len() < 3000);
}

#[test]
fn resumed_jobs_keep_saved_background_and_conversation() {
    let config = config(&[]);
    let mut request = parse(
        &json!({"task":"follow up", "solution_space":"s", "context":"saved context"}),
        &config,
    )
    .unwrap();
    let saved = json!({"role":"user", "content":"saved brief"});
    request.jobs[0].resume_messages = vec![saved.clone()];
    request.jobs[0].resume_tools = Some(vec!["read".into()]);
    Handoff::capture(&json!({"original_goal":"new parent goal"}), &[])
        .with_change_check_hint(Some("new parent checkpoint evidence".into()))
        .apply(&mut request.jobs);
    assert_eq!(request.jobs[0].resume_messages, [saved]);
    assert_eq!(request.jobs[0].resume_tools, Some(vec!["read".into()]));
    assert!(request.jobs[0].handoff.goal.is_none());
    let brief = request.jobs[0].brief();
    assert!(brief.contains("saved context"));
    assert!(!brief.contains("new parent goal"));
    assert!(!brief.contains("new parent checkpoint evidence"));
}

#[test]
fn handoff_does_not_render_partial_check_commands_or_verdicts() {
    let config = config(&[]);
    let args = json!({"task":"inspect parser", "solution_space":"s"});
    for (hint, expected) in [
        (None, None),
        (Some("  \n".into()), None),
        (
            Some(format!("cargo test -- {}", "界".repeat(4096))),
            Some("[Parent evidence omitted: exceeds handoff budget.]"),
        ),
    ] {
        let mut request = parse(&args, &config).unwrap();
        Handoff::default()
            .with_change_check_hint(hint)
            .apply(&mut request.jobs);
        let brief = request.jobs[0].brief();
        assert_eq!(
            brief.contains("Parent change-to-check evidence"),
            expected.is_some()
        );
        if let Some(expected) = expected {
            assert!(brief.contains(expected));
        }
        assert!(!brief.contains("cargo test --"));
    }
}

#[test]
fn handoff_brief_leads_with_the_current_request_and_labels_the_first_goal_as_history() {
    let config = config(&[]);
    let mut request = parse(
        &json!({"task":"fix the CSS regression", "solution_space":"s"}),
        &config,
    )
    .unwrap();
    let control = json!({
        "original_goal": "explain the repo layout",
        "current_instruction": "fix the CSS regression"
    });
    Handoff::capture(&control, &[]).apply(&mut request.jobs);
    let brief = request.jobs[0].brief();
    assert!(brief.starts_with("Parent's current request"));
    // The exact request already appears in the explicit assignment; its precedence
    // is retained by reference rather than copying the assignment ahead of history.
    assert!(brief.contains("included in the assignment/context below; it takes precedence"));
    assert_eq!(brief.matches("fix the CSS regression").count(), 1);
    assert!(brief.contains("Session-start context (historical"));
    assert!(!brief.contains("Parent goal (background"));

    // Before any newer instruction, the first goal is still the framing context.
    let first = json!({"original_goal": "explain the repo layout", "current_instruction": "explain the repo layout"});
    Handoff::capture(&first, &[]).apply(&mut request.jobs);
    let brief = request.jobs[0].brief();
    assert_eq!(brief.matches("explain the repo layout").count(), 1);
    assert!(brief.contains("Parent's current request"));
}

#[test]
fn worker_handoff_preserves_original_intent_separately_from_effective_draft() {
    let config = config(&[]);
    let mut request = parse(
        &json!({"task":"inspect parser", "solution_space":"read only"}),
        &config,
    )
    .expect("valid worker assignment");
    let intent = json!({"latest":{"text":"inspect, do not edit", "entry_id":"u2"},
        "earlier":[{"text":"fix parser", "entry_id":"u1"}], "omitted_messages":0});
    let control =
        json!({"current_instruction":"## Objective\nInspect the parser", "user_intent":intent});
    Handoff::capture(&control, &[]).apply(&mut request.jobs);
    let brief = request.jobs[0].brief();
    assert!(brief.contains("Inspect the parser"));
    assert!(brief.contains("inspect, do not edit"));
    assert!(brief.contains("u2"));
    let oversized = Handoff::capture(
        &json!({"user_intent":{"latest":{"text":"x".repeat(10_000)}}}),
        &[],
    );
    let carried: Value =
        serde_json::from_str(oversized.user_intent.as_deref().expect("intent snapshot"))
            .expect("overflow remains valid JSON");
    assert_eq!(carried["critical_context_incomplete"], true);
    assert!(
        carried["omitted_fields"]
            .as_array()
            .expect("omitted fields")
            .contains(&json!("latest"))
    );
}

#[test]
fn handoff_intent_trail_references_texts_the_brief_already_carries() {
    let config = config(&[]);
    let (current, goal) = ("ship the parser fix", "audit the parser");
    let entry = |text: &str, id: &str| json!({"text":text,"entry_id":id,"kind":"user_turn"});
    for (earlier, distinct) in [
        // Only repeats of the current request and the session goal: no provenance block.
        (vec![entry(goal, "u1")], None),
        // A distinct older message stays verbatim next to the references.
        (
            vec![entry(goal, "u1"), entry("also keep the CLI flag", "u2")],
            Some("also keep the CLI flag"),
        ),
    ] {
        let mut request = parse(
            &json!({"task":"edit parser.rs", "solution_space":"s"}),
            &config,
        )
        .unwrap();
        let control = json!({"current_instruction":current, "original_goal":goal,
            "user_intent":{"latest":entry(current, "u3"),"earlier":earlier,"omitted_messages":0,"legacy_context":null}});
        Handoff::capture(&control, &[]).apply(&mut request.jobs);
        let brief = request.jobs[0].brief();
        assert_eq!(brief.matches(current).count(), 1, "{brief}");
        assert_eq!(brief.matches(goal).count(), 1, "{brief}");
        assert_eq!(
            brief.contains("user-message provenance"),
            distinct.is_some(),
            "{brief}"
        );
        if let Some(text) = distinct {
            assert!(brief.contains(text));
            assert!(brief.contains("parent_current_request"));
            assert!(brief.contains("session_start_context"));
        }
    }
}

#[test]
fn reviewer_preserves_read_only_permissions_and_optional_schema() {
    let config = config(&[]);
    let mut args =
        json!({"agent":"reviewer", "task":"audit parser", "solution_space":"area audit"});
    let request = parse(&args, &config).unwrap();
    let job = &request.jobs[0];
    assert!(job.schema.is_none());
    assert!(!job.spec.mutates);
    assert_eq!(job.spec.tools, ["read", "glob", "grep", "skill"]);
    args["output_schema"] = json!({"type":"object", "required":["verdict"], "properties":{"verdict":{"type":"string"}}});
    let request = parse(&args, &config).unwrap();
    assert_eq!(
        request.jobs[0].schema.as_ref(),
        Some(&args["output_schema"])
    );
}

#[test]
fn read_only_children_are_told_their_limits_before_the_first_call() {
    let config = config(&[]);
    let parse_one = |agent: &str| {
        parse(
            &json!({"agent":agent, "task":"t", "solution_space":"s"}),
            &config,
        )
        .unwrap()
    };
    let root = Path::new("/repo");
    let scout = parse_one("scout");
    let with_shell = scout.jobs[0].system(root, &["read".into(), "bash".into()]);
    assert!(with_shell.contains("READ-ONLY"), "{with_shell}");
    assert!(with_shell.contains(&crate::agent::safety::approval::safe_bash_rule()));
    // Without `bash` the shell rule is not restated.
    let reviewer = parse_one("reviewer");
    let without_shell = reviewer.jobs[0].system(root, &["read".into()]);
    assert!(without_shell.contains("READ-ONLY") && !without_shell.contains("`cwd`"));
    let worker = parse_one("worker");
    assert!(
        !worker.jobs[0]
            .system(root, &["read".into(), "bash".into()])
            .contains("READ-ONLY")
    );
    // Workers recall saved codebase context; the parent saves findings after integration.
    let memory = worker.jobs[0].system(root, &["read".into(), "codebase_memory".into()]);
    assert!(
        memory.contains("memory action=codebase, operation=recall")
            && memory.contains("Recall only; the parent records reusable findings"),
        "{memory}"
    );
    assert!(!memory.contains("Save reusable architectural findings"));
}

#[test]
fn synchronous_previews_retain_complete_single_and_batch_reports() {
    use base64::Engine;
    let config = config(&[]);
    let root = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let workspace = crate::tools::Workspace::new(project.path())
        .unwrap()
        .with_artifacts(crate::storage::artifact::ArtifactStore::new(root.path()).unwrap());
    let store = workspace.artifacts().unwrap();
    let report = format!("{}FINAL-EVIDENCE", "évidence ".repeat(4000));
    for batch in [false, true] {
        let args = if batch {
            json!({"tasks":[{"task":"audit", "solution_space":"s"}, {"task":"second", "solution_space":"s"}]})
        } else {
            json!({"task":"audit", "solution_space":"s"})
        };
        let request = parse(&args, &config).unwrap();
        let outcomes = request
            .jobs
            .iter()
            .map(|_| {
                let mut outcome = Outcome::failed(2, "");
                outcome.status = Status::done(report.clone());
                Some(outcome)
            })
            .collect();
        let output = render(&request, outcomes, Some(&workspace));
        assert!(!output.is_error);
        assert!(
            output
                .text
                .contains("Preview only; complete task report: artifact://")
        );
        assert!(!output.text.contains("FINAL-EVIDENCE"));
        let data = output.data.unwrap();
        assert_eq!(data["jobs"][0]["preview"], true);
        let uri = data["artifact"].as_str().unwrap();
        let mut bytes = Vec::new();
        loop {
            let chunk: Value = serde_json::from_str(
                &store
                    .retrieve_bytes(uri, bytes.len() as u64, 16384)
                    .unwrap(),
            )
            .unwrap();
            bytes.extend(
                base64::engine::general_purpose::STANDARD
                    .decode(chunk["data"].as_str().unwrap())
                    .unwrap(),
            );
            if chunk["next_offset"] == chunk["total_bytes"] {
                break;
            }
        }
        let retained: Value = serde_json::from_slice(&bytes).unwrap();
        for job in retained["jobs"].as_array().unwrap() {
            assert_eq!(job["result"], report);
            assert!(job.get("preview").is_none());
        }
    }
}

#[test]
fn synchronous_retention_failure_and_absence_preserve_full_typed_report() {
    let config = config(&[]);
    let request = parse(&json!({"task":"audit", "solution_space":"s"}), &config).unwrap();
    let root = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let store = crate::storage::artifact::ArtifactStore::new(root.path())
        .unwrap()
        .with_limits(&crate::storage::artifact::ArtifactConfig {
            max_bytes: 128,
            head_bytes: 64,
        });
    let workspace = crate::tools::Workspace::new(project.path())
        .unwrap()
        .with_artifacts(store);
    let report = "é".repeat(20_000);
    for workspace in [None, Some(&workspace)] {
        let output = render(
            &request,
            vec![Some(Outcome::failed(2, report.clone()))],
            workspace,
        );
        assert!(output.is_error);
        assert!(output.text.contains(&report));
        let data = output.data.unwrap();
        assert_eq!(data["jobs"][0]["result"], report);
        assert!(data.get("artifact").is_none());
        assert!(data["jobs"][0].get("preview").is_none());
        if workspace.is_some() {
            assert!(
                data["artifact_error"]
                    .as_str()
                    .unwrap()
                    .contains("retention limit")
            );
            assert!(output.text.contains("Artifact retention failed"));
        }
    }
}

#[test]
fn synchronous_structured_results_remain_intact() {
    let config = config(&[]);
    let request = parse(
        &json!({"task":"audit", "solution_space":"s", "output_schema":{"type":"object"}}),
        &config,
    )
    .unwrap();
    let value = json!({"evidence":"x".repeat(30_000)});
    let text = value.to_string();
    let mut outcome = Outcome::failed(2, "");
    outcome.status = Status::done(text.clone());
    outcome.data = Some(value.clone());
    outcome.record_child_evidence(&json!({
        "verification_coverage":"observed_checks_passed",
        "checks":{
            "current_inspection":"x".repeat(65),
            "unattended_evidence_reason":"file_bound_eval",
            "result_review_status":"tested",
            "output":"private check output"
        }
    }));
    let output = render(&request, vec![Some(outcome)], None);
    assert!(!output.is_error);
    assert_eq!(output.text, text);
    let data = output.data.unwrap();
    assert_eq!(data["jobs"][0]["result"], value);
    let job = &data["jobs"][0];
    assert_eq!(
        job["child_evidence"],
        json!({
            "verification_coverage":"observed_checks_passed",
            "current_inspection":null,
            "unattended_evidence_reason":"file_bound_eval",
            "result_review_status":"tested"
        })
    );
    assert_eq!(job["projection"]["child_evidence"], job["child_evidence"]);
    assert_eq!(job["acceptance"]["state"], "needs_verification");
    assert!(
        data["jobs"][0]["id"]
            .as_str()
            .unwrap()
            .starts_with("inline-")
    );
    assert_eq!(data["jobs"][0]["model"], config.selection().display_name());
    assert_eq!(data["jobs"][0]["model_fallback"], false);
}

#[test]
fn completed_candidate_without_controller_observations_remains_unverified() {
    let config = config(&[]);
    let request = parse(
        &json!({"task":"implement parser", "agent":"worker", "solution_space":"parser only"}),
        &config,
    )
    .unwrap();
    let mut outcome = Outcome::failed(2, "");
    outcome.status = Status::done("All checks passed, according to the worker".into());
    let output = render(&request, vec![Some(outcome)], None);
    let data = output.data.unwrap();
    assert_eq!(data["jobs"][0]["candidate"]["completion"], "done");
    assert_eq!(
        data["jobs"][0]["candidate"]["acceptance"],
        "needs_verification"
    );
    assert_eq!(data["jobs"][0]["candidate"]["check_owner"], "none");
    assert_eq!(data["jobs"][0]["acceptance"]["state"], "needs_verification");
}

fn config(presets: &[(&str, &str)]) -> Config {
    Config {
        subagents: presets
            .iter()
            .map(|(n, p)| (n.to_string(), p.to_string()))
            .collect(),
        ..Config::default()
    }
}

#[test]
fn sibling_jobs_share_system_prompt_and_brief_prefix_up_to_their_assignment() {
    let config = config(&[]);
    let request = parse(
        &json!({
            "tasks": [
                {"task": "audit module a", "solution_space": "s"},
                {"task": "audit module b", "solution_space": "s"}
            ],
            "context": "Shared batch context."
        }),
        &config,
    )
    .unwrap();
    assert!(request.batch);
    let (first, second) = (&request.jobs[0], &request.jobs[1]);
    let tools = ["read", "grep", "codebase_memory"].map(str::to_owned);
    let root = Path::new("/repo");
    // Same kind and no per-item contract: the system prompt is byte-identical across siblings.
    assert_eq!(first.system(root, &tools), second.system(root, &tools));
    // The brief carries the shared context before the per-job scope and assignment.
    let (a, b) = (first.brief(), second.brief());
    let split = a.find("Scope:").unwrap();
    assert_eq!(a[..split], b[..b.find("Scope:").unwrap()]);
    assert!(a[split..].contains("audit module a"));
    assert!(b[split..].contains("audit module b"));
    assert!(a.contains("Shared batch context."));
}

#[test]
fn a_single_prompt_defaults_to_a_scout_with_the_types_step_budget() {
    let config = config(&[]);
    let request = parse(&json!({"task":"look around","solution_space":"s"}), &config).unwrap();
    let job = &request.jobs[0];
    assert!(!request.batch);
    assert_eq!(
        (job.spec.name, job.max_steps, job.label.as_str()),
        ("scout", 30, "scout")
    );
    // An explicit 0 still means unlimited.
    let unlimited = parse(
        &json!({"task":"look around","solution_space":"s","max_steps":0}),
        &config,
    )
    .unwrap();
    assert_eq!(unlimited.jobs[0].max_steps, 0);
}

#[test]
fn batches_are_validated_whole_and_capped() {
    let config = config(&[]);
    let ok = parse(
        &json!({"tasks":[
            {"agent":"reviewer","task":"a","solution_space":"s","name":"first"},
            {"task":"b","max_steps":999}
        ]}),
        &config,
    )
    .unwrap();
    assert!(ok.batch);
    assert_eq!(ok.jobs[0].solution_space, "s");
    assert_eq!(ok.jobs[1].solution_space, "moderate");
    assert_eq!(
        (ok.jobs[0].label.as_str(), ok.jobs[0].spec.name),
        ("first", "reviewer")
    );
    assert_eq!(
        (ok.jobs[1].label.as_str(), ok.jobs[1].max_steps),
        ("scout#2", 999)
    );
    let bad = |args: Value| parse(&args, &config).err().unwrap();
    assert!(
        bad(json!({"tasks":[{"task":"a","solution_space":"s"},{"agent":"nope","task":"b","solution_space":"s"}]}))
            .contains("tasks[1]: unknown agent \"nope\"")
    );
    assert!(
        bad(
            json!({"tasks":[{"task":"a","solution_space":"s"},{"task":"  ","solution_space":"s"}]})
        )
        .contains("tasks[1]: needs a non-empty `task`")
    );
    assert!(
        bad(json!({"tasks":[{"task":"a","solution_space":false}]}))
            .contains("tasks[0]: `solution_space` must be a string")
    );
    assert!(
        bad(json!({"tasks":(0..MAX_BATCH+1).map(|_| json!({"task":"x","solution_space":"s"})).collect::<Vec<_>>()}))
            .contains(&format!("1 to {MAX_BATCH}"))
    );
    for (key, size) in [("context", 16 * 1024), ("solution_space", 16 * 1024)] {
        let mut args = json!({"task":"a","solution_space":"s"});
        args[key] = json!("é".repeat(size / 2));
        assert!(parse(&args, &config).is_ok(), "{key} at the limit");
        args[key] = json!("é".repeat(size / 2 + 1));
        assert!(bad(args).contains(&format!("`{key}` exceeds {size} bytes")));
    }
    assert!(bad(json!({"task":"a","solution_space":"s","tasks":[]})).contains("not both"));
    assert!(bad(json!({})).contains("`task` or a `tasks`"));
}
#[test]
fn presets_are_custom_scouts_and_types_win_the_name() {
    let config = config(&[("security", "Focus on injection bugs.")]);
    let job = &parse(
        &json!({"task":"audit","solution_space":"s","agent":"security"}),
        &config,
    )
    .unwrap()
    .jobs[0];
    assert_eq!((job.spec.name, job.kind), ("scout", "security"));
    assert!(
        job.system(Path::new("/p"), &["read".into()])
            .contains("Focus on injection bugs.")
    );
    assert!(is_reserved("worker") && !is_reserved("security"));
}

#[test]
fn custom_agents_narrow_a_read_only_base_and_cannot_be_writers() {
    use crate::config::types::AgentConfig;
    let mut cfg = config(&[]);
    cfg.agents.insert(
        "sec".into(),
        AgentConfig {
            base: "reviewer".into(),
            description: "security review".into(),
            prompt: "Look for injection.".into(),
            tools: Some(vec!["read".into(), "grep".into()]),
            max_steps: Some(5),
            spawns: None,
            model: Vec::new(),
            thinking_level: None,
            output: None,
            autoload_skills: Vec::new(),
        },
    );
    cfg.validate().unwrap();
    let job = &parse(
        &json!({"task":"audit","solution_space":"s","agent":"sec"}),
        &cfg,
    )
    .unwrap()
    .jobs[0];
    assert_eq!(
        (job.spec.name, job.kind, job.max_steps),
        ("reviewer", "sec", 5)
    );
    assert_eq!(
        job.allowed_tools,
        Some(&["read".to_owned(), "grep".to_owned()][..])
    );
    assert!(
        schema(&cfg)["function"]["description"]
            .as_str()
            .unwrap()
            .contains("sec: security review")
    );
    // A worker-based custom agent is a writer: it validates, and launching it needs approval
    // (`launches_writer` is fail-closed for custom names).
    let mut writer = cfg.clone();
    writer.agents.get_mut("sec").unwrap().base = "worker".into();
    writer.validate().unwrap();
    let job = &parse(
        &json!({"task":"audit","solution_space":"s","agent":"sec"}),
        &writer,
    )
    .unwrap()
    .jobs[0];
    assert_eq!(job.spec.name, "worker");
    assert!(job.spec.mutates, "a custom worker-based agent is a writer");
    assert!(
        launches_worker(&json!({"agent":"sec","task":"audit","solution_space":"s"})),
        "launching a custom writer needs approval"
    );
    let mut autoloaded = writer.clone();
    autoloaded.agents.get_mut("sec").unwrap().autoload_skills = vec!["db".into()];
    let mut job = parse(
        &json!({"task":"audit","solution_space":"s","agent":"sec"}),
        &autoloaded,
    )
    .unwrap()
    .jobs
    .remove(0);
    assert_eq!(job.autoload_skills, ["db"]);
    assert!(
        !job.system(Path::new("/repo"), &[])
            .contains("PRELOADED SKILLS")
    );
    job.preloaded = "BODY-OF-DB-SKILL".into();
    assert!(
        job.system(Path::new("/repo"), &[])
            .contains("BODY-OF-DB-SKILL")
    );
    let mut bad = cfg.clone();
    bad.agents.get_mut("sec").unwrap().base = "unknown".into();
    assert!(
        bad.validate().is_err(),
        "custom agents need a built-in base"
    );
    let mut bad = cfg.clone();
    bad.agents.get_mut("sec").unwrap().tools = Some(vec!["write".into()]);
    assert!(bad.validate().is_err(), "a custom agent never gains tools");
    let mut bad = cfg;
    bad.agents.insert(
        "scout".into(),
        AgentConfig {
            base: "scout".into(),
            description: String::new(),
            prompt: "x".into(),
            tools: None,
            max_steps: None,
            spawns: None,
            model: Vec::new(),
            thinking_level: None,
            output: None,
            autoload_skills: Vec::new(),
        },
    );
    assert!(bad.validate().is_err());
}

#[test]
fn a_batch_schema_is_the_default_and_an_unusable_schema_is_refused() {
    let config = config(&[]);
    let schema = json!({"type":"object","required":["n"]});
    let request = parse(&json!({"output_schema":schema,"tasks":[{"task":"a","solution_space":"s"},{"task":"b","solution_space":"s","output_schema":{"type":"string"}}]}), &config).unwrap();
    assert_eq!(request.jobs[0].schema.as_ref(), Some(&schema));
    assert_eq!(request.jobs[1].schema, Some(json!({"type":"string"})));
    assert!(
        parse(
            &json!({"task":"a","solution_space":"s","output_schema":{"oneOf":[]}}),
            &config
        )
        .err()
        .unwrap()
        .contains("invalid `output_schema`")
    );
}

#[test]
fn experimental_work_packets_are_off_by_default_and_enforce_handoff_contracts() {
    let args = json!({
        "task":"inspect this change","solution_space":"s",
        "work_packet":{
            "scope":"src/agent/subagents.rs",
            "interface":"Keep existing task argument compatibility.",
            "acceptance":["Existing calls remain valid.","Invalid packets are rejected."]
        }
    });
    let mut config = config(&[]);
    assert!(parse(&args, &config).err().unwrap().contains("work_packet"));
    assert!(schema(&config)["function"]["parameters"]["properties"]["work_packet"].is_null());
    config.experimental.work_packet_contracts = true;
    let request = parse(&args, &config).unwrap();
    let prompt = request.jobs[0].system(Path::new("/repo"), &[]);
    assert!(prompt.contains("WORK PACKET CONTRACT"));
    assert!(prompt.contains("Keep existing task argument compatibility."));
    assert!(prompt.contains("Never claim a check or interface contract passed"));
    assert!(prompt.contains("checks_run") && prompt.contains("gaps"));
    assert_eq!(
        request.jobs[0]
            .work_packet
            .as_ref()
            .unwrap()
            .acceptance
            .len(),
        2
    );
    assert!(
        parse(
            &json!({
                "task":"x","solution_space":"s",
                "work_packet":{"scope":"x","interface":"x","acceptance":[]}
            }),
            &config
        )
        .err()
        .unwrap()
        .contains("1 to 16")
    );
}

#[test]
fn experimental_profile_matching_only_accepts_named_operator_profiles() {
    let mut config = config(&[]);
    config.model_profiles.insert(
        "fast".into(),
        crate::llm::profiles::ModelProfile {
            provider: "openai".into(),
            model: "small".into(),
            ..Default::default()
        },
    );
    let args = json!({"task":"summarize","solution_space":"s","model_profile":"fast"});
    assert!(
        parse(&args, &config)
            .err()
            .unwrap()
            .contains("profile_matching")
    );
    assert!(schema(&config)["function"]["parameters"]["properties"]["model_profile"].is_null());
    config.experimental.profile_matching = true;
    assert_eq!(
        schema(&config)["function"]["parameters"]["properties"]["model_profile"]["enum"],
        json!(["fast"])
    );
    assert_eq!(
        parse(&args, &config).unwrap().model_profile.as_deref(),
        Some("fast")
    );
    assert!(
        parse(
            &json!({"task":"x","solution_space":"s","model_profile":"openai/unlisted"}),
            &config
        )
        .err()
        .unwrap()
        .contains("unknown configured model profile")
    );
    let role = config
        .for_role("small")
        .with_named_model_profile("fast")
        .unwrap();
    assert_eq!(role.selection().model, "small");
    assert_eq!(role.model_profile.as_deref(), Some("fast"));
}

/// `task` history stays resumable when the configured profile list or the experimental fields
/// change between turns, and across the `verify` action; any other contract change is refused.
#[test]
fn task_history_survives_profile_and_optional_field_changes() {
    use crate::tools::integrations::ext::Registry;
    use crate::tools::surface::contracts::{assistant_message, validate_history};
    let profile = |model: &str| crate::llm::profiles::ModelProfile {
        provider: "openai".into(),
        model: model.into(),
        ..Default::default()
    };
    let history = |config: &Config| {
        let reply = crate::llm::Reply {
            tool_calls: vec![crate::llm::ToolCall {
                id: "c1".into(),
                name: "task".into(),
                arguments: json!({"action":"status"}),
                malformed_arguments: false,
            }],
            ..Default::default()
        };
        vec![
            assistant_message(&reply, &[schema(config)], &Registry::new()),
            json!({"role":"tool","tool_call_id":"c1","content":"no jobs"}),
        ]
    };
    let mut before = config(&[]);
    before.experimental.profile_matching = true;
    before
        .model_profiles
        .insert("fast".into(), profile("small"));
    let recorded = history(&before);

    let mut after = before.clone();
    after.model_profiles.insert("deep".into(), profile("large"));
    after.experimental.work_packet_contracts = !before.experimental.work_packet_contracts;
    validate_history(&recorded, &[schema(&after)], &Registry::new()).unwrap();

    // History recorded before the `verify` action existed is still recognized.
    let mut legacy = schema(&before);
    legacy["function"]["parameters"]["properties"]["action"]["enum"]
        .as_array_mut()
        .unwrap()
        .retain(|action| action != "verify");
    let old = history_with(&recorded, &legacy);
    validate_history(&old, &[schema(&after)], &Registry::new()).unwrap();

    // A real contract change (a property changing type) is still refused.
    let mut changed = schema(&after);
    changed["function"]["parameters"]["properties"]["timeout"]["type"] = json!("string");
    assert!(validate_history(&recorded, &[changed], &Registry::new()).is_err());
}

#[test]
fn task_history_before_start_scope_and_deliverable_resumes() {
    use crate::tools::integrations::ext::Registry;
    use crate::tools::surface::contracts::{assistant_message, project_history};

    let current = schema(&config(&[]));
    let mut previous = current.clone();
    let properties = previous["function"]["parameters"]["properties"]
        .as_object_mut()
        .unwrap();
    assert!(properties.remove("scope").is_some());
    assert!(properties.remove("deliverable").is_some());

    let registry = Registry::new();
    let reply = crate::llm::Reply {
        tool_calls: vec![crate::llm::ToolCall {
            id: "c1".into(),
            name: "task".into(),
            arguments: json!({"action":"status"}),
            malformed_arguments: false,
        }],
        ..Default::default()
    };
    let history = [
        assistant_message(&reply, std::slice::from_ref(&previous), &registry),
        json!({"role":"tool","tool_call_id":"c1","content":"no jobs"}),
    ];
    assert!(
        project_history(&history, std::slice::from_ref(&current), &registry)
            .unwrap()
            .is_none()
    );

    previous["function"]["parameters"]["properties"]["timeout"]["type"] = json!("string");
    let incompatible = history_with(&history, &previous);
    assert!(project_history(&incompatible, &[current], &registry).is_err());
}

/// `recorded` with its `task` identity replaced by the identity of `schema`.
fn history_with(recorded: &[Value], schema: &Value) -> Vec<Value> {
    let identity = crate::tools::surface::contracts::identities(
        std::slice::from_ref(schema),
        &crate::tools::integrations::ext::Registry::new(),
    )
    .remove("task")
    .unwrap();
    let mut old = recorded.to_vec();
    old[0]["dial_tool_contracts"]["c1"] = json!(identity);
    old
}
#[test]
fn only_worker_launches_need_approval() {
    assert!(!launches_worker(&json!({"task":"x","solution_space":"s"})));
    assert!(!launches_worker(
        &json!({"agent":"reviewer","task":"x","solution_space":"s"})
    ));
    assert!(launches_worker(
        &json!({"agent":"worker","task":"x","solution_space":"s"})
    ));
    assert!(launches_worker(
        &json!({"tasks":[{"agent":"scout","task":"x","solution_space":"s"},{"agent":"worker","task":"y","solution_space":"s"}]})
    ));
}

#[test]
fn role_follows_the_agent_type() {
    let builtin_role = |name: &str| role_for_agent(builtin(name).unwrap());
    assert_eq!(builtin_role("scout"), "small");
    assert_eq!(builtin_role("reviewer"), "tester");
    assert_eq!(builtin_role("planner"), "coach");
    assert_eq!(builtin_role("worker"), "task");
    assert_eq!(builtin_role("test-runner"), "tester");
}

#[test]
fn task_defaults_do_not_override_assigned_specialists_or_explicit_routes() {
    use crate::llm::model_config::ModelSelection;
    let mut config = config(&[]);
    config.model = "main-model".into();
    let selection = |model: &str| ModelSelection {
        provider: "openai".into(),
        model: model.into(),
        ..Default::default()
    };
    config
        .model_roles
        .insert("task".into(), selection("task-model"));
    let args = json!({"tasks":[
        {"agent":"worker","task":"implement","solution_space":"s"},
        {"agent":"scout","task":"inspect","solution_space":"s"},
        {"agent":"reviewer","task":"review","solution_space":"s"},
        {"agent":"planner","task":"plan","solution_space":"s"},
        {"agent":"test-runner","task":"test","solution_space":"s"}
    ]});
    let request = parse(&args, &config).unwrap();
    assert!(
        request
            .jobs
            .iter()
            .all(|job| job.role == "task" && job.model_routes[0].config.model == "task-model")
    );
    for role in ["small", "tester", "coach"] {
        config
            .model_roles
            .insert(role.into(), selection(&format!("{role}-model")));
    }
    let request = parse(&args, &config).unwrap();
    let roles: Vec<_> = request.jobs.iter().map(|job| job.role).collect();
    assert_eq!(roles, ["task", "small", "tester", "coach", "tester"]);
    for job in &request.jobs {
        assert_eq!(
            job.model_routes[0].config.model,
            format!("{}-model", job.role)
        );
        assert_eq!(job.model_routes[0].source, "assigned");
    }
    config.experimental.profile_matching = true;
    config.model_profiles.insert(
        "explicit".into(),
        crate::llm::profiles::ModelProfile {
            provider: "openai".into(),
            model: "explicit-model".into(),
            ..Default::default()
        },
    );
    // Merely exposing profiles must never change the configured role.
    assert_eq!(
        parse(&args, &config).unwrap().jobs[0].model_routes[0]
            .config
            .model,
        "task-model"
    );
    let override_args = json!({"agent":"worker","task":"implement","solution_space":"s","model_profile":"explicit"});
    let request = parse(&override_args, &config).unwrap();
    assert_eq!(
        request.jobs[0].model_routes[0].config.model,
        "explicit-model"
    );
    assert_eq!(request.jobs[0].model_routes[0].source, "profile");
    assert!(
        request.jobs[0].model_routes[0]
            .explanation
            .contains("Explicit model profile explicit selected")
    );
    assert!(
        !request.jobs[0].model_routes[0]
            .explanation
            .contains("unassigned")
    );
    config.model_roles.clear();
    assert_eq!(
        parse(&args, &config).unwrap().jobs[0].model_routes[0]
            .config
            .model,
        "main-model"
    );
}

#[test]
fn task_defaults_use_configured_helper_chains_before_main() {
    use crate::llm::model_config::ModelSelection;
    let helpers = ["task", "small", "coach", "tester"];
    let cases = [
        ("worker", &["task", "coach"][..]),
        ("scout", &["small", "task"][..]),
        ("reviewer", &["tester", "coach", "task"][..]),
        ("test-runner", &["tester", "coach", "task"][..]),
        ("planner", &["coach", "task"][..]),
    ];
    // Exercise every assignment combination, including no helpers and all specialists.
    for mask in 0..(1 << helpers.len()) {
        let mut config = config(&[]);
        config.model = "main-model".into();
        for (i, role) in helpers.iter().enumerate() {
            if mask & (1 << i) != 0 {
                config.model_roles.insert(
                    (*role).into(),
                    ModelSelection::new("openai", &format!("{role}-model")),
                );
            }
        }
        for (agent, chain) in cases {
            let expected = chain
                .iter()
                .find(|role| config.model_roles.contains_key(**role));
            let args = json!({"agent":agent,"task":"slice","solution_space":"s"});
            let request = parse(&args, &config).unwrap();
            let route = &request.jobs[0].model_routes[0];
            let expected_model =
                expected.map_or("main-model".to_owned(), |role| format!("{role}-model"));
            assert_eq!(route.config.model, expected_model, "{agent}, mask={mask}");
            if let Some(role) = expected {
                assert_eq!(route.role, *role);
            }
        }
    }
    let mut config = config(&[]);
    config.model = "main-model".into();
    config
        .model_roles
        .insert("coach".into(), ModelSelection::new("openai", "coach-model"));
    config.agents.insert(
        "explicit-main".into(),
        serde_json::from_value(json!({
            "base":"worker", "prompt":"Implement", "model":["@main"]
        }))
        .unwrap(),
    );
    let args = json!({"agent":"explicit-main","task":"slice","solution_space":"s"});
    let request = parse(&args, &config).unwrap();
    assert_eq!(request.jobs[0].model_routes[0].config.model, "main-model");
    assert_eq!(request.jobs[0].model_routes[0].source, "definition");
    assert!(
        request.jobs[0].model_routes[0]
            .explanation
            .contains("Agent definition model selector @main selected")
    );
    assert!(
        !request.jobs[0].model_routes[0]
            .explanation
            .contains("unassigned")
    );
}

#[test]
fn worker_routes_append_the_configured_fallback_chain_for_their_role() {
    use crate::llm::model_config::ModelSelection;
    let mut config = config(&[]);
    config.model = "main-model".into();
    config
        .model_roles
        .insert("task".into(), ModelSelection::new("openai", "task-model"));
    config.retry.fallback_chains.insert(
        "task".into(),
        vec!["backup-model".into(), "openai/task-model".into()],
    );
    let args = json!({"agent":"worker","task":"slice","solution_space":"s"});
    let routes = &parse(&args, &config).unwrap().jobs[0].model_routes;
    let models: Vec<_> = routes.iter().map(|r| r.config.model.as_str()).collect();
    assert_eq!(models, ["task-model", "backup-model"]);
    assert_eq!(routes[1].source, "fallback");
    let explanation = routes[1].metadata()["model_explanation"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(explanation.contains("task assigned, selected"));
    assert!(explanation.contains("provider-error fallback selected:"));
    assert!(!explanation.contains("missing-assignment default"));
    assert_eq!(routes[1].role, "task");
    // An exact provider/model chain and a provider wildcard apply when no role chain does.
    config.retry.fallback_chains.clear();
    config
        .retry
        .fallback_chains
        .insert("openai/*".into(), vec!["wild-model".into()]);
    let routes = &parse(&args, &config).unwrap().jobs[0].model_routes;
    assert_eq!(routes.len(), 2);
    assert_eq!(routes[1].config.model, "wild-model");
    // No chain, no extra routes.
    config.retry.fallback_chains.clear();
    assert_eq!(parse(&args, &config).unwrap().jobs[0].model_routes.len(), 1);
}

#[test]
fn recorded_worker_explanation_retains_only_evaluated_missing_assignments() {
    use crate::llm::model_config::ModelSelection;
    let mut config = config(&[]);
    config.model = "main-model".into();
    let args = json!({"agent":"reviewer","task":"review","solution_space":"s"});
    for (assignments, expected) in [
        (
            vec![],
            "tester unassigned -> coach unassigned -> task unassigned -> main selected (missing-assignment default)",
        ),
        (
            vec!["coach", "task"],
            "tester unassigned -> coach assigned, selected",
        ),
        (vec!["tester", "coach"], "tester assigned, selected"),
    ] {
        config.model_roles.clear();
        for role in assignments {
            config.model_roles.insert(
                role.into(),
                ModelSelection::new("openai", &format!("{role}-model")),
            );
        }
        let request = parse(&args, &config).unwrap();
        let route = &request.jobs[0].model_routes[0];
        assert_eq!(
            route.metadata()["model_explanation"],
            format!(
                "reviewer: {expected}; route {}",
                route.config.selection().display_name()
            )
        );
        assert!(!route.explanation.contains("provider-error"));
        assert!(!route.explanation.contains("promotion"));
    }
}

#[test]
fn file_defined_agents_spawn_with_their_base_prompt_and_autoloads() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().canonicalize().unwrap();
    std::fs::create_dir_all(project.join(".git")).unwrap();
    std::fs::create_dir_all(project.join(".dial/agents")).unwrap();
    std::fs::write(
        project.join(".dial/agents/migrator.md"),
        "---\ndescription: migrates\ntools: [read, edit]\nautoload_skills: [db]\n---\nMIGRATE-BODY",
    )
    .unwrap();
    let base = Config {
        project_root: project,
        ..Config::default()
    };
    let merged = with_file_agents(&base);
    let request = parse(
        &json!({"agent": "migrator", "task": "run it", "solution_space": "s"}),
        &merged,
    )
    .unwrap();
    let job = &request.jobs[0];
    assert_eq!(job.kind, "migrator");
    assert_eq!(job.spec.name, "worker");
    assert!(job.spec.mutates);
    assert_eq!(job.autoload_skills, ["db"]);
    assert!(job.system(&base.project_root, &[]).contains("MIGRATE-BODY"));
    assert!(launches_worker(
        &json!({"agent": "migrator", "task": "run it", "solution_space": "s"})
    ));
}

#[test]
fn the_harness_can_withhold_tools_from_every_type() {
    let enabled: Vec<String> = ["read", "grep"].map(String::from).into();
    let ext = Registry::new();
    assert_eq!(
        toolset(builtin("scout").unwrap(), &enabled, &ext),
        ["read", "grep"]
    );
    assert!(!toolset(builtin("worker").unwrap(), &enabled, &ext).contains(&"write".to_owned()));
}

/// Read-only agents may consult dependency source: `dep_source` needs no approval and never
/// leaves the package root, unlike other integrations they are denied.
#[test]
fn read_only_agents_get_dependency_source() {
    let enabled: Vec<String> = ["read", "dep_source", "git", "grep", "ast_edit"]
        .map(String::from)
        .into();
    let mut ext = Registry::new();
    for tool in crate::tools::knowledge::deps::tools(&crate::config::Config::default()) {
        ext.register_native(tool);
    }
    for tool in crate::tools::vcs::git::tools(&crate::config::Config::default()) {
        ext.register_native(tool);
    }
    for tool in crate::tools::edit::ast::tools(&crate::config::Config::default()) {
        ext.register_native(tool);
    }
    let tools = toolset(builtin("scout").unwrap(), &enabled, &ext);
    assert!(tools.contains(&"read".to_owned()));
    assert!(tools.contains(&"dep_source".to_owned()));
    assert!(tools.contains(&"git".to_owned()));
    assert!(tools.contains(&"grep".to_owned()));
    assert!(crate::agent::safety::approval::is_read_only(
        &ext,
        "grep",
        &json!({"ast":true,"pattern":"foo($A)","lang":"rust"}),
    ));
    assert!(!tools.contains(&"ast_edit".to_owned()));
}

#[test]
fn handoff_state_valid_priority_json_and_explicit_overflow() {
    let state = json!({"revision":7,"constraints":["Never modify credentials"],"evidence":["x".repeat(5000)]});
    let handoff = Handoff::capture(
        &json!({"working_state":state,"current_instruction":"z".repeat(6000)}),
        &[],
    );
    let packed = handoff.working_state.unwrap();
    assert!(packed.len() <= MAX_HANDOFF_STATE);
    let packed: Value = serde_json::from_str(&packed).unwrap();
    assert_eq!(packed["constraints"], state["constraints"]);
    assert_eq!(packed["revision"], 7);
    assert_eq!(packed["handoff_overflow"], true);
    assert!(
        handoff
            .current_instruction
            .unwrap()
            .contains("CRITICAL HANDOFF OVERFLOW")
    );
    let huge = Handoff::capture(
        &json!({"working_state":{"constraints":["x".repeat(5000)]}}),
        &[],
    );
    let packed: Value = serde_json::from_str(huge.working_state.as_deref().unwrap()).unwrap();
    assert_eq!(packed["critical_context_incomplete"], true);
    assert!(
        packed["omitted_fields"]
            .as_array()
            .unwrap()
            .contains(&json!("constraints"))
    );
}

#[test]
fn acceptance_projection_missing_ids_and_custom_payload() {
    let payload = json!({"custom":"legacy", "acceptance":{"acceptance_1":{"status":"met"}}});
    let before = payload.clone();
    let projection = result_projection(
        "done",
        Some(&payload),
        &["one".into(), "two".into()],
        None,
        None,
    );
    assert_eq!(projection["acceptance"]["acceptance_1"]["status"], "met");
    assert_eq!(
        projection["acceptance"]["acceptance_2"]["status"],
        "not_verified"
    );
    assert_eq!(payload, before);
    let projection = result_projection("All done, success", None, &["one".into()], None, None);
    assert_eq!(
        projection["acceptance"]["acceptance_1"]["status"],
        "not_verified"
    );
}

#[test]
fn evidence_audit_labels_references_and_downgrades_only_invalid_met_claims() {
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir(project.path().join("src")).unwrap();
    std::fs::write(project.path().join("src/lib.rs"), "a\nb\nc\n").unwrap();
    let artifacts = tempfile::tempdir().unwrap();
    let store = crate::storage::artifact::ArtifactStore::new(artifacts.path()).unwrap();
    let uri = store.retain("retained evidence").unwrap();
    let workspace = crate::tools::Workspace::new(project.path())
        .unwrap()
        .with_artifacts(store);
    let payload = json!({
        "evidence_refs": ["src/lib.rs:2", "src/lib.rs:9-12", "src/gone.rs", uri, "artifact://missing", "ran the tests", "/etc/passwd"],
        "acceptance": {
            "acceptance_1": {"status":"met", "evidence":["src/gone.rs:3"]},
            "acceptance_2": {"status":"met", "evidence":["src/lib.rs:1-3"]},
            "acceptance_3": {"status":"met", "evidence":"src/gone.rs and friends"},
            "acceptance_4": {"status":"unmet", "evidence":["src/gone.rs"]}
        }
    });
    let before = payload.clone();
    let acceptance: Vec<String> = (1..=4).map(|n| format!("item {n}")).collect();
    let projection = result_projection("", Some(&payload), &acceptance, Some(&workspace), None);
    assert_eq!(payload, before, "the worker payload is never modified");
    let status = |reference: &str| {
        projection["evidence_audit"]["refs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["ref"] == reference)
            .map(|entry| entry["status"].as_str().unwrap().to_owned())
            .unwrap()
    };
    assert_eq!(status("src/lib.rs:2"), "valid");
    assert_eq!(status("src/lib.rs:9-12"), "stale");
    assert_eq!(status("src/gone.rs"), "invalid");
    assert_eq!(status(&uri), "valid");
    assert_eq!(status("artifact://missing"), "invalid");
    assert_eq!(status("ran the tests"), "unparsed");
    assert_eq!(status("/etc/passwd"), "invalid");
    assert_eq!(status("src/lib.rs:1-3"), "valid");
    let acceptance = &projection["acceptance"];
    assert_eq!(acceptance["acceptance_1"]["status"], "not_verified");
    assert_eq!(
        acceptance["acceptance_1"]["basis"],
        "cited_evidence_invalid"
    );
    assert_eq!(acceptance["acceptance_2"]["status"], "met");
    // Prose cannot be checked, so the claim stays a worker claim.
    assert_eq!(acceptance["acceptance_3"]["status"], "met");
    // Never upgraded or changed when not claimed as met.
    assert_eq!(acceptance["acceptance_4"]["status"], "unmet");
    assert_eq!(
        projection["evidence_audit"]["downgraded"],
        json!(["acceptance_1"])
    );
    // Evidence lists stay as the worker reported them.
    assert_eq!(projection["evidence_refs"][2], "src/gone.rs");
    // Without a workspace (legacy derived projections) there is no audit.
    assert!(
        result_projection("", Some(&payload), &acceptance_ids(4), None, None)
            .get("evidence_audit")
            .is_none()
    );
}

fn acceptance_ids(count: usize) -> Vec<String> {
    (1..=count).map(|n| format!("item {n}")).collect()
}

#[test]
fn sync_results_receive_separate_model_visible_acceptance_metadata() {
    for exact in [r#"{"value":7}"#, "independent findings"] {
        let projection = result_projection(
            "blocked: missing service",
            None,
            &["boundary".into()],
            None,
            None,
        );
        let output = ToolOutput {
            text: exact.into(),
            data: Some(
                json!({"jobs":[{"name":"child","status":"completed","projection":projection}]}),
            ),
            is_error: false,
            execution: Default::default(),
        };
        let note = structured_result_note(&output).unwrap();
        assert_eq!(output.text, exact);
        let content = note["content"].as_str().unwrap();
        assert!(content.contains("not_verified"));
        assert!(content.contains("blocked: missing service"));
        assert_eq!(note["dial_transient"], true);
    }
}

#[test]
fn handoff_dedup_preserves_distinct_parent_constraints_and_explicit_inputs() {
    let config = config(&[]);
    let args = json!({"task":"Repair parser", "solution_space":"Parser only", "context":"Repair parser\nNever edit auth\nNever edit auth"});
    let mut request = parse(&args, &config).unwrap();
    Handoff::capture(&json!({
        "current_instruction":"Repair parser; never change signatures",
        "original_goal":"Retain compatibility",
        "working_state":{"goal":"Retain compatibility", "constraints":["Never edit auth"], "evidence":["artifact://evidence"]}
    }), &[]).apply(&mut request.jobs);
    let brief = request.jobs[0].brief();
    assert!(brief.contains("Repair parser; never change signatures"));
    assert!(brief.contains(args["context"].as_str().unwrap()));
    assert!(brief.contains("artifact://evidence"));
    // The independent constraint field remains even if explicit context repeats it.
    assert!(brief.contains("\"constraints\":[\"Never edit auth\"]"));
    assert_eq!(brief.matches("Retain compatibility").count(), 1);
}

#[test]
fn batch_controller_cancellation_reports_final_reason_and_rolls_back_grant() {
    struct View {
        interrupt: Arc<AtomicBool>,
        reasons: Vec<approval::PolicyReason>,
    }
    impl Ui for View {
        fn approve(&mut self, _: &str, _: &str) -> crate::agent::Decision {
            self.interrupt.store(true, Ordering::SeqCst);
            crate::agent::Decision::AllowAlways
        }
        fn policy_explanation(
            &mut self,
            _: &str,
            _: &str,
            explanation: &approval::PolicyExplanation,
        ) {
            self.reasons.push(explanation.reason);
        }
    }
    for (initially_cancelled, provenance) in [
        (false, approval::CallProvenance::Structured),
        (true, approval::CallProvenance::Structured),
        (false, approval::CallProvenance::RecoveredText),
        (true, approval::CallProvenance::RecoveredText),
    ] {
        let root = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(root.path()).unwrap();
        let config = Config::default();
        let ext = Registry::new();
        let harness = Harness::default();
        let interrupt = Arc::new(AtomicBool::new(initially_cancelled));
        let cancel = Arc::new(AtomicBool::new(false));
        let env = Env {
            config: &config,
            workspace: &workspace,
            ext: &ext,
            layout: None,
            harness: &harness,
            interrupt: &interrupt,
            usage: None,
            context_cap: None,
            memory: None,
            plan_mode: false,
            agents_messages: &[],
        };
        let mut ui = View {
            interrupt: interrupt.clone(),
            reasons: vec![],
        };
        let mut rules = vec![];
        let mut cost = None;
        let mut direct = Direct {
            approval: Approval::Ask,
            always: &mut rules,
            root: workspace.root(),
            extra_roots: &[],
            layout: None,
            plan_mode: false,
            cost: &mut cost,
            ui: &mut ui,
        };
        let (tx, rx) = mpsc::channel();
        let (reply, answer) = mpsc::channel();
        tx.send(Message::Approve {
            call: ToolCall {
                id: "batch-call".into(),
                name: "write".into(),
                arguments: json!({"path":"file", "content":"data"}),
                malformed_arguments: false,
            },
            summary: "write".into(),
            needs_approval: (true, approval::ShellPolicy::Bash),
            provenance,
            cancel: cancel.clone(),
            reply,
        })
        .unwrap();
        drop(tx);
        pump_messages(&rx, env, &[], &mut direct, &mut []);
        assert!(matches!(answer.recv().unwrap(), Err(Denial::User)));
        assert!(rules.is_empty());
        assert!(cancel.load(Ordering::SeqCst));
        assert_eq!(ui.reasons.last(), Some(&approval::PolicyReason::Cancelled));
        if initially_cancelled {
            assert_eq!(ui.reasons, [approval::PolicyReason::Cancelled]);
        } else {
            assert!(ui.reasons.contains(&approval::PolicyReason::OperatorAllow));
        }
    }
}

#[test]
fn isolation_backend_is_chosen_per_task_and_absent_keeps_the_configured_backend() {
    use crate::config::isolation::Preference;
    let config = config(&[]);
    let single = parse(
        &json!({"agent":"worker","task":"edit","solution_space":"s","isolation_backend":"worktree"}),
        &config,
    )
    .unwrap();
    assert!(
        single.jobs[0].isolated,
        "a backend implies an isolated copy"
    );
    assert_eq!(single.jobs[0].isolation_backend, Some(Preference::Worktree));

    let batch = parse(
        &json!({"tasks":[
            {"agent":"worker","task":"a","solution_space":"s","isolation":"copy","isolation_backend":"clone"},
            {"agent":"worker","task":"b","solution_space":"s","isolation":"copy"},
            {"agent":"worker","task":"c","solution_space":"s"},
            {"task":"d","solution_space":"s"}
        ]}),
        &config,
    )
    .unwrap();
    let chosen: Vec<_> = batch
        .jobs
        .iter()
        .map(|job| (job.isolated, job.isolation_backend))
        .collect();
    assert_eq!(
        chosen,
        [
            (true, Some(Preference::Clone)),
            (true, None),
            (false, None),
            (false, None)
        ],
        "`copy` alone and an absent isolation keep their old meaning"
    );

    for (args, expected) in [
        (
            json!({"task":"t","solution_space":"s","isolation_backend":"worktree"}),
            "apply only to workers",
        ),
        (
            json!({"agent":"worker","task":"t","solution_space":"s","isolation_backend":"zfs"}),
            "unknown isolation_backend \"zfs\"",
        ),
        (
            json!({"agent":"worker","task":"t","solution_space":"s","isolation_backend":7}),
            "`isolation_backend` must be a string",
        ),
        (
            json!({"agent":"worker","task":"t","solution_space":"s","isolation":"clone"}),
            "unknown isolation \"clone\"",
        ),
    ] {
        let error = parse(&args, &config).err().unwrap();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn unavailable_isolation_backend_is_refused_before_any_worker_starts() {
    let config = config(&[]);
    let project = tempfile::tempdir().unwrap();
    std::fs::write(project.path().join("a.txt"), "a").unwrap();
    let workspace = Workspace::new(project.path()).unwrap();
    let request = parse(
        &json!({"tasks":[
            {"agent":"worker","task":"a","solution_space":"s","isolation_backend":"copy"},
            {"agent":"worker","task":"b","solution_space":"s","isolation_backend":"worktree","name":"wt"}
        ]}),
        &config,
    )
    .unwrap();
    let error = check_isolation_backends(&request.jobs, &workspace, &config).unwrap_err();
    assert!(
        error.starts_with("wt: isolation backend `worktree` is unavailable:"),
        "{error}"
    );
    assert!(error.contains("no worker was started"), "{error}");

    // Tasks without a backend, and backends that can run here, pass the check.
    let fine = parse(
        &json!({"tasks":[
            {"agent":"worker","task":"a","solution_space":"s","isolation":"copy"},
            {"agent":"worker","task":"b","solution_space":"s","isolation_backend":"auto"},
            {"agent":"worker","task":"c","solution_space":"s","isolation_backend":"copy"}
        ]}),
        &config,
    )
    .unwrap();
    check_isolation_backends(&fine.jobs, &workspace, &config).unwrap();
}

#[test]
fn task_schema_offers_isolation_backend_for_single_tasks_and_batch_items() {
    let schema = schema(&config(&[]));
    let properties = &schema["function"]["parameters"]["properties"];
    for property in [
        &properties["isolation_backend"],
        &properties["tasks"]["items"]["properties"]["isolation_backend"],
    ] {
        assert_eq!(
            property["enum"],
            json!(["auto", "clone", "overlay", "worktree", "copy", "projfs"])
        );
    }
    assert_eq!(properties["isolation"]["enum"], json!(["copy"]));
}

#[test]
fn acceptance_contract_only_resolves_configured_checks_and_isolates_mutating_jobs() {
    let mut config = config(&[]);
    config
        .verification
        .commands
        .push(crate::config::types::VerificationCommand {
            name: "behavior".into(),
            command: "operator-command".into(),
            file_extensions: vec![],
            timeout_secs: 10,
        });
    for agent in ["worker", "scout"] {
        let request = parse(&json!({"agent":agent,"task":"work","solution_space":"s","acceptance_checks":["behavior"]}), &config).unwrap();
        assert_eq!(request.jobs[0].isolated, agent == "worker");
        assert_eq!(request.jobs[0].acceptance_checks, ["behavior"]);
        let prompt = request.jobs[0].system(Path::new("/repo"), &[]);
        assert!(prompt.contains("CONTROLLER ACCEPTANCE") && prompt.contains("behavior"));
        let candidate = candidate_status(
            "failed",
            Default::default(),
            &request.jobs[0].acceptance_checks,
        );
        assert_eq!(candidate["acceptance"], "needs_verification");
        assert_eq!(candidate["check_owner"], "controller");
        assert_eq!(candidate["acceptance_checks"], json!(["behavior"]));
    }
    for checks in [
        json!([]),
        json!(["behavior", "behavior"]),
        json!(["echo arbitrary-command"]),
    ] {
        assert!(parse(&json!({"agent":"worker","task":"work","solution_space":"s","acceptance_checks":checks}), &config).is_err());
    }
}

#[test]
fn recovered_safe_reads_prompt_through_direct_and_remote_approval_owners() {
    struct View(usize);
    impl Ui for View {
        fn approve(&mut self, _: &str, _: &str) -> crate::agent::Decision {
            self.0 += 1;
            crate::agent::Decision::AllowAlways
        }
    }
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(root.path()).unwrap();
    let config = Config::default();
    let ext = Registry::new();
    let harness = Harness::default();
    let interrupt = Arc::new(AtomicBool::new(false));
    let env = Env {
        config: &config,
        workspace: &workspace,
        ext: &ext,
        layout: None,
        harness: &harness,
        interrupt: &interrupt,
        usage: None,
        context_cap: None,
        memory: None,
        plan_mode: true,
        agents_messages: &[],
    };
    let call = ToolCall {
        id: "read".into(),
        name: "read".into(),
        arguments: json!({"path":"file"}),
        malformed_arguments: false,
    };
    for remote in [false, true] {
        for provenance in [
            approval::CallProvenance::Structured,
            approval::CallProvenance::RecoveredText,
        ] {
            let mut rules = vec![];
            let mut cost = None;
            let mut view = View(0);
            let cancel = Arc::new(AtomicBool::new(false));
            let mut direct = Direct {
                approval: Approval::Auto,
                always: &mut rules,
                root: workspace.root(),
                extra_roots: &[],
                layout: None,
                plan_mode: true,
                cost: &mut cost,
                ui: &mut view,
            };
            if remote {
                std::thread::scope(|scope| {
                    let (tx, rx) = mpsc::channel();
                    let call = &call;
                    let interrupt = interrupt.clone();
                    let worker = scope.spawn(move || {
                        Remote(tx, None, 0, interrupt).authorize_from(
                            call,
                            "read",
                            (false, approval::ShellPolicy::Bash),
                            provenance,
                            &cancel,
                        )
                    });
                    pump_messages(&rx, env, &[], &mut direct, &mut []);
                    assert!(worker.join().unwrap().is_ok());
                });
            } else {
                assert!(
                    direct
                        .authorize_from(
                            &call,
                            "read",
                            (false, approval::ShellPolicy::Bash),
                            provenance,
                            &cancel
                        )
                        .is_ok()
                );
            }
            assert_eq!(
                view.0,
                usize::from(provenance == approval::CallProvenance::RecoveredText),
                "remote={remote}, {provenance:?}"
            );
            assert!(
                rules.is_empty(),
                "a recovered delegated call must not create grants"
            );
        }
    }
}

#[test]
fn worker_report_returns_string_checks_and_gaps_to_the_parent() {
    let long = "x".repeat(400);
    let mut checks: Vec<Value> = (0..9)
        .map(|n| json!(format!("check {n} => exit 0")))
        .collect();
    checks.insert(0, json!({"command":"not a string row"}));
    checks.push(json!(long));
    let payload = json!({
        "checks_run": checks,
        "gaps": ["acceptance_2: integration binary not run"]
    });
    let projection = result_projection(
        "",
        Some(&payload),
        &["one".into(), "two".into()],
        None,
        None,
    );
    let kept = projection["checks_run"].as_array().unwrap();
    // Object rows are dropped and disclosed, the list keeps eight string rows and flags the overflow.
    assert_eq!(kept.len(), 8);
    assert_eq!(kept[0], "check 0 => exit 0");
    assert!(kept.iter().all(|row| row.as_str().unwrap().len() <= 192));
    assert_eq!(projection["checks_run_dropped"], 1);
    assert_eq!(projection["checks_run_overflow"], true);
    assert_eq!(projection["checks_run_reported"], true);
    assert_eq!(projection["gaps"], payload["gaps"]);
    assert_eq!(projection["gaps_reported"], true);
    assert!(projection.get("gaps_dropped").is_none());
    let bare = result_projection("done", None, &["one".into()], None, None);
    assert_eq!(bare["checks_run"], Value::Null);
    assert_eq!(bare["checks_run_reported"], false);
}

#[test]
fn unreported_empty_and_malformed_handoff_rows_are_never_confused() {
    // (label, raw field value; None = the field is absent, as in a custom output_schema answer).
    // Expected: projected value, `<key>_reported`, and `<key>_dropped` when rows were discarded.
    type Case = (&'static str, Option<Value>, Value, bool, Option<u64>);
    let cases: &[Case] = &[
        ("absent", None, Value::Null, false, None),
        ("explicit empty", Some(json!([])), json!([]), true, None),
        (
            "object only",
            Some(json!([{"command":"cargo test"}])),
            Value::Null,
            true,
            Some(1),
        ),
        (
            "malformed string",
            Some(json!("cargo test => exit 0")),
            Value::Null,
            false,
            None,
        ),
        (
            "mixed rows",
            Some(json!([{"command":"x"}, "cargo test => exit 0"])),
            json!(["cargo test => exit 0"]),
            true,
            Some(1),
        ),
    ];
    for key in ["checks_run", "gaps"] {
        for (label, raw, expected, reported, dropped) in cases {
            let payload = match raw {
                Some(raw) => json!({ key: raw }),
                None => json!({"answer": "done"}),
            };
            let projection = result_projection("", Some(&payload), &[], None, None);
            assert_eq!(projection[key], *expected, "{key}: {label}");
            assert_eq!(
                projection[format!("{key}_reported")],
                *reported,
                "{key}: {label}"
            );
            assert_eq!(
                projection.get(format!("{key}_dropped")).cloned(),
                dropped.map(|n| json!(n)),
                "{key}: {label}"
            );
        }
    }
}

#[test]
fn custom_output_schema_absent_fields_stay_unknown_in_the_parent_projection() {
    let payload = json!({"answer": "done", "checks_run": "not part of my schema"});
    let projection = result_projection("done", Some(&payload), &["one".into()], None, None);
    assert_eq!(projection["checks_run"], Value::Null);
    assert_eq!(projection["checks_run_reported"], false);
    assert_eq!(projection["gaps_reported"], false);
    assert_eq!(projection["blockers"], json!([]));
}

#[test]
fn custom_output_schema_prompt_does_not_request_report_keys() {
    let mut config = config(&[]);
    config.experimental.work_packet_contracts = true;
    let args = json!({
        "task":"inspect this change","solution_space":"s",
        "work_packet":{"scope":"s","interface":"i","acceptance":["one"]},
        "output_schema":{"type":"object","properties":{"answer":{"type":"string"}},"required":["answer"],"additionalProperties":false}
    });
    let request = parse(&args, &config).unwrap();
    let prompt = request.jobs[0].system(Path::new("/repo"), &[]);
    assert!(prompt.contains("output_schema remains authoritative"));
    assert!(!prompt.contains("checks_run"));
}

#[test]
fn controller_receipts_judge_cited_spans_and_downgrade_only_changed_met_claims() {
    use crate::agent::workers::read_receipts::ReadReceipts;
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir(project.path().join("src")).unwrap();
    std::fs::write(project.path().join("src/lib.rs"), "a\nb\nc\nd\n").unwrap();
    let workspace = crate::tools::Workspace::new(project.path()).unwrap();
    // The worker's own read displays rows 2-3; the parent's earlier read of rows 1-2 is not one.
    let arguments = json!({"path": "src/lib.rs:2-3"});
    let output = crate::tools::execute(&workspace, "read", &arguments, 10);
    let call = crate::llm::ToolCall {
        id: "read-1".into(),
        name: "read".into(),
        arguments,
        malformed_arguments: false,
    };
    let mut receipts = ReadReceipts::default();
    receipts.record(&workspace, &call, &output);
    // Row 3 disappears; a receipt must still detect that the cited old span changed.
    std::fs::write(project.path().join("src/lib.rs"), "a\nB\n").unwrap();
    let stored = serde_json::to_value(&receipts).unwrap();
    let controller = json!({
        "acceptance": {"state":"accepted","reason":"all checks passed","checks":[{"check":"unit","verdict":"passed"}]},
        "read_receipts": stored,
    });
    let payload = json!({"acceptance": {
        "acceptance_1": {"status":"met", "evidence":["src/lib.rs:2-3"]},
        "acceptance_2": {"status":"met", "evidence":["src/lib.rs:1-2"]},
        "acceptance_3": {"status":"unmet", "evidence":["src/lib.rs:2"]}
    }});
    let acceptance: Vec<String> = (1..=3).map(|n| format!("item {n}")).collect();
    let projection = result_projection(
        "",
        Some(&payload),
        &acceptance,
        Some(&workspace),
        Some(&controller),
    );
    let coverage = &projection["acceptance"];
    assert_eq!(coverage["acceptance_1"]["status"], "not_verified");
    assert_eq!(
        coverage["acceptance_1"]["basis"],
        "cited_evidence_changed_since_read"
    );
    // No receipt covers rows 1-2, so the worker's claim stays a claim, not a downgrade.
    assert_eq!(coverage["acceptance_2"]["status"], "met");
    assert_eq!(coverage["acceptance_3"]["status"], "unmet");
    assert_eq!(
        projection["evidence_audit"]["read"],
        json!({"current":0,"changed":2,"no_receipt":1,"unknown_revision":0})
    );
    assert_eq!(
        projection["evidence_audit"]["read_provenance"],
        "controller_receipts"
    );
    assert_eq!(
        projection["evidence_audit"]["downgraded"],
        json!(["acceptance_1"])
    );
    assert_eq!(projection["controller_acceptance"]["state"], "accepted");
    assert_eq!(
        projection["controller_acceptance"]["checks"][0]["verdict"],
        "passed"
    );
    assert_eq!(
        projection["controller_acceptance"]["basis"],
        "controller_receipt"
    );
    // Results recorded before controller receipts existed keep the worker claims unjudged.
    let legacy = result_projection("", Some(&payload), &acceptance, Some(&workspace), None);
    assert_eq!(legacy["acceptance"]["acceptance_1"]["status"], "met");
    assert_eq!(legacy["evidence_audit"]["read_provenance"], "not_reported");
    assert_eq!(legacy["controller_acceptance"]["state"], "not_reported");
}

#[test]
fn superseded_collaboration_input_blocks_promotion_even_when_configured_check_passes() {
    use super::super::outputs::Outputs;
    use crate::agent::safety::approval::Denial;
    use crate::agent::verify::worker_acceptance::State;
    use crate::config::types::{VerificationCommand, VerificationInputs};

    struct VerificationApproval<'a> {
        outputs: &'a Outputs,
        supersede: bool,
        calls: usize,
    }
    impl Approver for VerificationApproval<'_> {
        fn authorize(&mut self, call: &ToolCall, _: &str, _: bool) -> Result<(), Denial> {
            assert_eq!(call.id, "worker-acceptance:behavior");
            self.calls += 1;
            if self.supersede {
                self.outputs
                    .call("task-1", &json!({"publish":"spec","data":"second"}))
                    .unwrap();
            }
            Ok(())
        }
    }

    for supersede in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.txt");
        std::fs::write(&path, "original").unwrap();
        let workspace = Workspace::new(dir.path()).unwrap();
        let mut config = config(&[]);
        config.isolation.backend = crate::config::isolation::Preference::Copy;
        config.verification.commands.push(VerificationCommand {
            name: "behavior".into(),
            command: "test -f source.txt".into(),
            file_extensions: vec![],
            timeout_secs: 10,
        });
        config.verification.inputs.insert(
            "behavior".into(),
            VerificationInputs {
                paths: vec!["source.txt".into()],
                environment: vec![],
            },
        );
        let outputs = Outputs::default();
        outputs.register("task-1", &[], None).unwrap();
        outputs
            .register("task-2", &["task-1/spec".into()], None)
            .unwrap();
        outputs
            .call("task-1", &json!({"publish":"spec","data":"first"}))
            .unwrap();
        outputs
            .call("task-2", &json!({"consume":"task-1/spec"}))
            .unwrap();
        let mut request = parse(&json!({"agent":"worker","task":"edit source","solution_space":"source only","acceptance_checks":["behavior"],"isolation":"copy"}), &config).unwrap();
        request.jobs[0].collaboration = Some((outputs.clone(), "task-2".into()));
        let ext = Registry::new();
        let harness = Harness::default();
        let interrupt = Arc::new(AtomicBool::new(false));
        let env = Env {
            config: &config,
            workspace: &workspace,
            ext: &ext,
            layout: None,
            harness: &harness,
            interrupt: &interrupt,
            usage: None,
            context_cap: None,
            memory: None,
            plan_mode: false,
            agents_messages: &[],
        };
        let mut approval = VerificationApproval {
            outputs: &outputs,
            supersede,
            calls: 0,
        };
        let outcome = run_job(env, &request.jobs[0], &mut approval, |env, _| {
            std::fs::write(env.workspace.root().join("source.txt"), "candidate").unwrap();
            let mut outcome = Outcome::incomplete(1, "unused");
            outcome.status = Status::done("work ready".into());
            outcome
        });
        assert_eq!(approval.calls, 1);
        let merge = outcome.isolation.as_ref().unwrap();
        if supersede {
            assert_eq!(
                outcome.acceptance.state,
                State::Rejected,
                "{:?}",
                outcome.acceptance
            );
            assert_ne!(outcome.status.wire(), "done");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "original");
            assert!(
                merge
                    .errors
                    .iter()
                    .any(|failure| failure.stage == "acceptance"
                        && failure.message.contains("task-1/spec")),
                "{:?}",
                merge.errors
            );
            let kept = merge.kept.as_ref().unwrap();
            assert_eq!(
                std::fs::read_to_string(kept.join("source.txt")).unwrap(),
                "candidate"
            );
            std::fs::remove_dir_all(kept).unwrap();
        } else {
            assert_eq!(
                outcome.acceptance.state,
                State::Accepted,
                "{:?}",
                outcome.acceptance
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "candidate");
        }
    }
}
