use super::*;
use crate::llm::fake::{self, Script};

fn message_reply(id: &str, output: Value) -> String {
    format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"delta":{"tool_calls":[{
            "index":0, "id":id, "type":"function", "function":{
                "name":"message", "arguments":json!({"output":output}).to_string()
            }
        }]},"finish_reason":"tool_calls"}]})
    )
}

fn start(
    tasks: &mut LiveTasks,
    workspace: &Workspace,
    endpoint: &fake::Fake,
    assignment: &str,
    inputs: &[&str],
    role: &str,
) -> Value {
    let mut args = json!({"action":"start","agent":role,"task":assignment,
        "solution_space":"fixture","inputs":inputs});
    launch(tasks, workspace, endpoint, &mut args)[0].clone()
}

fn launch(
    tasks: &mut LiveTasks,
    workspace: &Workspace,
    endpoint: &fake::Fake,
    args: &mut Value,
) -> Value {
    let mut config = Config {
        project_root: workspace.root().to_owned(),
        ..Config::default()
    };
    config.task.persist = false;
    config.task.max_concurrency = 2;
    config.subagent_max_live_jobs = 2;
    config.model = "test".into();
    config.endpoint =
        Some(serde_json::from_value(json!({"base_url":format!("{}/v1", endpoint.url)})).unwrap());
    config.compaction.enabled = false;
    config.codebase.enabled = false;
    if args["agent"] == "worker" {
        use crate::config::types::{VerificationCommand, VerificationInputs};
        config.verification.commands.push(VerificationCommand {
            name: "fixture".into(),
            command: "test -f fixture.txt".into(),
            file_extensions: vec![],
            timeout_secs: 10,
        });
        config.verification.inputs.insert(
            "fixture".into(),
            VerificationInputs {
                paths: vec!["fixture.txt".into()],
                environment: vec![],
            },
        );
        args["acceptance_checks"] = json!(["fixture"]);
        args["isolation"] = json!("copy");
    }
    tasks
        .start(
            StartContext {
                config: &config,
                workspace,
                ext: &Registry::new(),
                layout: None,
                session_id: "parent",
                harness: &Harness::default(),
                usage: None,
                context_cap: None,
                memory: None,
                plan_mode: false,
                agents_messages: &[],
                handoff: subagents::Handoff::capture(&json!({}), &[]),
            },
            args,
        )
        .expect("collaboration task start")
}

fn pump_until(
    tasks: &mut LiveTasks,
    workspace: &Workspace,
    id: &str,
    ready: impl Fn(&Value) -> bool,
) -> Value {
    struct View;
    impl Ui for View {}
    let deadline = Instant::now() + Duration::from_secs(20);
    let waiter = crate::platform::wake::Waiter::new().unwrap();
    let mut rules = vec![];
    loop {
        tasks.pump(
            Approval::Auto,
            PumpPolicy {
                read_only: false,
                rules: &mut rules,
                root: workspace.root(),
                extra_roots: &[],
            },
            None,
            &mut None,
            &mut View,
        );
        let status = tasks.status(Some(id)).unwrap();
        if ready(&status) {
            return status;
        }
        assert!(Instant::now() < deadline, "worker {id} timed out: {status}");
        waiter
            .wait::<std::io::PipeReader>(None, None, Some(Duration::from_millis(20)))
            .unwrap();
    }
}

const FINISH: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"finished\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

#[test]
fn publication_starts_the_dependent_without_parent_relay_and_supersedes_its_pin() {
    let project = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(project.path()).unwrap();
    std::fs::write(workspace.root().join("fixture.txt"), "fixture data").unwrap();
    let mut tasks = LiveTasks::default();
    // Dropping a gate during unwinding also releases its fake response before LiveTasks joins.
    let (first, first_response) = mpsc::channel();
    let (second, second_response) = mpsc::channel();
    let (finish, finish_response) = mpsc::channel();
    let producer = fake::serve_chat_with_optional_probes(vec![
        Script::SseControlled(first_response),
        Script::SseControlled(second_response),
        Script::SseControlled(finish_response),
    ]);
    let consumer = fake::serve_chat_with_optional_probes(vec![
        Script::Sse(message_reply(
            "consume-repro",
            json!({"consume":"task-1/repro"}),
        )),
        Script::Sse(message_reply(
            "publish-candidate",
            json!({"publish":"candidate","data":"candidate based on revision 1"}),
        )),
        Script::Sse(FINISH.into()),
    ]);
    let reviewer = fake::serve_chat_with_optional_probes(vec![
        Script::Sse(message_reply(
            "consume-candidate",
            json!({"consume":"task-3/candidate"}),
        )),
        Script::Sse(message_reply(
            "publish-review",
            json!({"publish":"review","data":"looks good"}),
        )),
        Script::Sse(FINISH.into()),
    ]);

    assert_eq!(
        start(
            &mut tasks,
            &workspace,
            &producer,
            "Publish a repro",
            &[],
            "scout"
        )["id"],
        "task-1"
    );
    let parked = start(
        &mut tasks,
        &workspace,
        &producer,
        "Wait for two outputs",
        &["task-1/repro", "task-1/not-ready"],
        "scout",
    );
    assert_eq!(parked["id"], "task-2");
    let dependent = start(
        &mut tasks,
        &workspace,
        &consumer,
        "Read the repro",
        &["task-1/repro"],
        "worker",
    );
    assert_eq!(dependent["id"], "task-3");
    assert_eq!(dependent["status"], "running");
    assert_eq!(dependent["collaboration"]["queued"], true);
    assert_eq!(
        dependent["collaboration"]["waiting"],
        json!(["task-1/repro"])
    );
    assert!(tasks.team().roster("parent").as_array().unwrap().is_empty());
    let review = start(
        &mut tasks,
        &workspace,
        &reviewer,
        "Review the candidate",
        &["task-3/candidate"],
        "reviewer",
    );
    assert_eq!(review["id"], "task-4");
    assert_eq!(review["collaboration"]["queued"], true);

    // A different worker controller in this project can occupy the second project slot.
    let mut slot_config = Config {
        project_root: workspace.root().to_owned(),
        ..Config::default()
    };
    slot_config.task.max_concurrency = 2;
    let held = crate::agent::workers::task_slots::reserve(&slot_config).unwrap();
    let draft = json!({"signal":"child-only-draft", "line":17});
    first
        .send(message_reply(
            "publish-first",
            json!({"publish":"repro","data":draft}),
        ))
        .unwrap();
    drop(first);
    let waiting = pump_until(&mut tasks, &workspace, "task-3", |s| {
        s["phase"] == "waiting for worker capacity" || s["status"] != "running"
    });
    assert_eq!(waiting["status"], "running", "{waiting}");
    assert_eq!(waiting["collaboration"]["queued"], true);
    drop(held);
    // The older, still blocked worker cannot occupy an execution slot or hide this ready job.
    let completed = pump_until(&mut tasks, &workspace, "task-3", |s| {
        s["status"] != "running"
    });
    assert_eq!(completed["status"], "done", "{completed}");
    assert_eq!(completed["collaboration"]["queued"], false);
    assert_eq!(completed["collaboration"]["stale"], json!([]));
    assert_eq!(tasks.status(Some("task-1")).unwrap()["status"], "running");
    let reviewed = pump_until(&mut tasks, &workspace, "task-4", |s| {
        s["status"] != "running"
    });
    assert_eq!(reviewed["status"], "done", "{reviewed}");
    assert_eq!(
        reviewed["collaboration"]["outputs"],
        json!(["task-4/review@1"])
    );
    assert_ne!(reviewed["acceptance"]["state"], "accepted");
    assert_eq!(tasks.status(Some("task-1")).unwrap()["status"], "running");
    assert!(tasks.take_parent_messages().is_empty());

    let requests = consumer.requests();
    // Optional capability probes are recorded too; the second chat request carries the reply.
    let request = requests
        .iter()
        .filter(|raw| raw.starts_with(b"POST /v1/chat/completions "))
        .map(|raw| fake::body(raw))
        .nth(1)
        .expect("the consumer sent a second chat request");
    let reply = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "tool" && message["tool_call_id"] == "consume-repro")
        .expect("the child model received its message tool reply");
    let receipt: Value = serde_json::from_str(reply["content"].as_str().unwrap()).unwrap();
    assert_eq!(receipt["ref"], "task-1/repro@1");
    assert_eq!(receipt["data"], draft);

    second
        .send(message_reply(
            "publish-second",
            json!({"publish":"repro","data":{"line":21}}),
        ))
        .unwrap();
    drop(second);
    let stale = pump_until(&mut tasks, &workspace, "task-3", |s| {
        s["collaboration"]["stale"] == json!(["task-1/repro"])
    });
    assert_eq!(
        stale["status"], "done",
        "supersession does not rerun a settled worker"
    );
    assert_eq!(stale["acceptance"]["state"], "needs_verification");
    let review = tasks.status(Some("task-4")).unwrap();
    assert_eq!(
        review["collaboration"]["stale"],
        json!(["task-3/candidate"])
    );
    assert_eq!(review["collaboration"]["outputs"], json!([]));
    let live = tasks.control().status(Some("task-3")).unwrap();
    assert_eq!(
        live["collaboration"]["stale"],
        stale["collaboration"]["stale"]
    );
    assert_eq!(live["acceptance"]["state"], "needs_verification");
    assert_eq!(
        tasks.control().status(Some("task-4")).unwrap()["collaboration"],
        review["collaboration"]
    );
    let parked = tasks.status(Some("task-2")).unwrap();
    assert_eq!(
        parked["collaboration"]["waiting"],
        json!(["task-1/not-ready"])
    );
    assert_eq!(parked["collaboration"]["stale"], json!([]));
    assert_eq!(
        parked["collaboration"]["unconsumed"],
        json!(["task-1/repro"])
    );
    assert!(tasks.take_parent_messages().is_empty());

    tasks.cancel("task-2").unwrap();
    let cancelled = pump_until(&mut tasks, &workspace, "task-2", |s| {
        s["status"] != "running"
    });
    assert_eq!(cancelled["status"], "cancelled");
    assert_eq!(cancelled["steps"], 0);
    assert!(!tasks.control().list().iter().any(|(id, _)| id == "task-2"));
    let blocked = start(
        &mut tasks,
        &workspace,
        &producer,
        "Wait for missing output",
        &["task-1/missing"],
        "scout",
    );
    assert_eq!(blocked["id"], "task-5");
    assert_eq!(blocked["collaboration"]["queued"], true);

    finish.send(FINISH.into()).unwrap();
    drop(finish);
    let completed = pump_until(&mut tasks, &workspace, "task-1", |s| {
        s["status"] != "running"
    });
    assert_eq!(completed["status"], "done", "{completed}");
    assert_eq!(
        completed["collaboration"]["outputs"],
        json!(["task-1/repro@2"])
    );
    let blocked = pump_until(&mut tasks, &workspace, "task-5", |s| {
        s["status"] != "running"
    });
    assert_eq!(blocked["status"], "incomplete");
    assert_eq!(blocked["steps"], 0);
    let live = tasks.control().status(Some("task-5")).unwrap();
    assert_eq!(live["status"], "incomplete");
    assert_eq!(live["collaboration"]["blocked"], json!(["task-1/missing"]));
    assert_eq!(live["collaboration"]["queued"], false);
    let _ = reviewer.requests();
    let _ = producer.requests();
}

#[test]
fn after_releases_only_successful_steps_and_reports_named_pins() {
    let project = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(project.path()).unwrap();
    let mut tasks = LiveTasks::default();
    let endpoint = fake::serve_chat_with_optional_probes(vec![
        Script::Sse(FINISH.into()),
        Script::Sse(FINISH.into()),
    ]);
    let started = launch(
        &mut tasks,
        &workspace,
        &endpoint,
        &mut json!({
            "action":"start", "tasks":[
                {"name":"inspect", "task":"inspect"},
                {"name":"review", "task":"review"},
                {"name":"cancel", "task":"cancel before launch"},
                {"name":"combine", "task":"combine"}
            ], "after":{"1":[0],"3":[1,2]}
        }),
    );
    assert_eq!(started[1]["step"]["requires"], json!(["task-1/result"]));
    assert!(
        tasks
            .outputs
            .call("task-1", &json!({"publish":"result","data":"premature"}))
            .is_err()
    );
    assert!(matches!(
        tasks.outputs.readiness("task-2"),
        Readiness::Waiting(_)
    ));
    tasks.cancel("task-3").unwrap();
    let review = pump_until(&mut tasks, &workspace, "task-2", |s| {
        s["status"] != "running"
    });
    assert_eq!(review["status"], "done", "{review}");
    assert_eq!(review["step"]["name"], "review");
    assert_eq!(
        review["step"]["output"],
        json!({"ref":"task-2/result@1","inputs":["task-1/result@1"]})
    );
    let blocked = pump_until(&mut tasks, &workspace, "task-4", |s| {
        s["status"] != "running"
    });
    assert_eq!(blocked["status"], "incomplete", "{blocked}");
    assert_eq!(blocked["step"]["name"], "combine");
    assert_eq!(blocked["steps"], 0);
    assert_eq!(
        blocked["collaboration"]["blocked"],
        json!(["task-3/result"])
    );
}
