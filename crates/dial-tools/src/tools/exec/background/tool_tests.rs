use super::*;
use crate::tools::testkit::workspace;
use std::sync::mpsc;

fn owner() -> Background {
    Background {
        table: Mutex::new(Table::default()),
        interrupt: AtomicBool::new(false),
        pty_allowed: true,
        unattended: AtomicBool::new(false),
    }
}

fn run(tool: &Background, ws: &Workspace, args: Value) -> ToolOutput {
    tool.call(
        &ToolContext {
            workspace: ws,
            config: &Config::default(),
            mutation_authorizer: None,
            confirm: None,
        },
        &args,
    )
}

#[test]
fn default_wait_yields_while_a_quiet_job_is_still_running() {
    let (_dir, ws) = workspace();
    let tool = owner();
    let (finish, parked) = mpsc::channel();
    let name = tool
        .adopt_job(AdoptedJob::Cell(CellJob {
            command: "quiet capture".into(),
            network: false,
            kernel_pid: 0,
            work: Box::new(move |_| {
                ToolOutput::ok(
                    parked
                        .recv_timeout(Duration::from_secs(30))
                        .unwrap_or_default(),
                )
            }),
        }))
        .unwrap();
    let status = run(&tool, &ws, json!({"action":"wait", "name":name}));
    assert!(!status.is_error, "{}", status.text);
    assert!(
        !status.execution.observation.as_ref().unwrap().satisfied,
        "{}",
        status.text
    );
    assert_eq!(status.process_outcome().unwrap().exit_code, None);
    finish.send(Default::default()).unwrap();
}

#[test]
fn live_previews_are_bounded_independent_deltas_or_rendered_screens() {
    let mut ring = Ring::new(4096);
    ring.push(&[b'x'; 2048]);
    ring.push(b"diagnostic");
    let preview = ring.take_preview().unwrap();
    assert!(preview.starts_with("[…] ") && preview.ends_with("diagnostic"));
    assert!(preview.len() < 1100);
    assert_eq!(ring.cursor, 0);
    assert_eq!(ring.take_preview(), None);
    ring.push(&[0xc3]);
    assert_eq!(ring.take_preview(), None);
    ring.push(&[0xa9]);
    assert_eq!(ring.take_preview().as_deref(), Some("é"));
    ring.push(b"already read");
    ring.cursor = ring.total;
    assert_eq!(ring.take_preview(), None);
    let mut terminal = Ring::terminal(1024, 2, 20);
    terminal.push(b"old\r\x1b[Knew");
    assert_eq!(terminal.take_preview().as_deref(), Some("new"));
    assert_eq!(terminal.take_preview(), None);
}

#[test]
fn live_failures_survive_ring_eviction_and_report_each_new_one_once() {
    let mut ring = Ring::new(64);
    ring.track_live_failures(true);
    ring.push(&[b'x'; 8192]);
    ring.push(b"error: not a line start\nroutine progress\n\x1b[31mer");
    assert!(ring.take_live_failure().is_empty());
    ring.push(b"ror: split diagnostic\x1b[0m\n");
    ring.push(&[b'x'; 128]);
    assert_eq!(ring.take_live_failure(), ["error: split diagnostic"]);
    assert_eq!(ring.cursor, 0);
    // Later failures are still news, including several from one chunk; repeats are not.
    ring.push(b"\nerror: second\nerror: split diagnostic\nerror: third\nerror: second\n");
    assert_eq!(ring.take_live_failure(), ["error: second", "error: third"]);
    ring.push(b"error: third\n");
    assert!(ring.take_live_failure().is_empty());
    // A job that keeps failing differently stops being announced; its exit still reports it.
    let mut announced = 0;
    for n in 0..200 {
        ring.push(format!("error: case {n}\n").as_bytes());
        announced += ring.take_live_failure().len();
    }
    assert!((1..32).contains(&announced), "{announced}");
}

#[test]
fn output_cursor_replays_bounded_pipe_deltas_without_consuming_the_shared_read() {
    let (_dir, ws) = workspace();
    let tool = owner();
    let (finish, parked) = mpsc::channel();
    let name = tool
        .adopt_job(AdoptedJob::Cell(CellJob {
            command: "controlled capture".into(),
            network: false,
            kernel_pid: 0,
            work: Box::new(move |_| ToolOutput::ok(parked.recv().unwrap_or_default())),
        }))
        .unwrap();
    let ring = tool.table().snapshot(&name).unwrap().ring;
    let observe = |cursor: &str| {
        let output = run(
            &tool,
            &ws,
            json!({"action":"output", "name":name, "cursor":cursor}),
        );
        assert!(!output.is_error, "{}", output.text);
        let next = output.data.as_ref().unwrap()["next_cursor"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(output.text.contains(&format!("[next_cursor: {next}]")));
        (output, next)
    };
    lock(&ring).push(b"first\n\xc3");
    let (first, cursor) = observe("start");
    assert!(first.text.contains("first\n") && !first.text.contains('�'));
    let (unchanged, next) = observe(&cursor);
    assert!(unchanged.text.contains("(no new output)") && next == cursor);

    lock(&ring).push(b"\xa9\nsecond\n");
    let legacy = run(&tool, &ws, json!({"action":"output", "name":name}));
    let legacy_data = legacy.data.as_ref().unwrap();
    assert!(legacy_data.get("next_cursor").is_none());
    assert!(
        legacy.text.contains("first\né\nsecond\n"),
        "{}",
        legacy.text
    );
    let (delta, next) = observe(&cursor);
    assert!(delta.text.contains("é\nsecond\n") && !delta.text.contains("first\n"));
    assert_eq!(
        delta.data.as_ref().unwrap()["process"],
        legacy_data["process"]
    );
    assert_eq!(observe(&cursor).0.text, delta.text);
    assert!(observe("start").0.text.contains("(no new output)"));

    let mut burst = vec![b'x'; table::MAX_BUFFER];
    burst.extend_from_slice(b"marker\n");
    lock(&ring).push(&burst);
    let (clipped, next) = observe(&next);
    assert!(
        clipped.text.contains("marker\n")
            && clipped
                .text
                .contains("bytes of earlier output were discarded")
    );
    assert_eq!(clipped.data.unwrap()["ring_lost_bytes"], 7);
    assert!(clipped.text.len() < MAX_OUTPUT + 1024);

    finish.send("finished\n".into()).unwrap();
    let wait = run(
        &tool,
        &ws,
        json!({"action":"wait", "name":name, "timeout":5}),
    );
    assert!(
        !wait.is_error && wait.text.contains("finished\n"),
        "{}",
        wait.text
    );
    let (final_output, next) = observe(&next);
    assert!(final_output.text.contains("finished\n") && final_output.text.contains("exited"));
    assert!(observe(&next).0.text.contains("(no new output)"));
    assert_eq!(
        tool.drain_notifications()
            .iter()
            .filter(|event| event.kind == "complete")
            .count(),
        1
    );
    assert!(tool.drain_notifications().is_empty());
}

#[test]
fn output_cursor_rejects_malformed_and_unsupported_requests() {
    let (_dir, ws) = workspace();
    let tool = owner();
    let pipe = tool
        .adopt_job(AdoptedJob::Cell(CellJob {
            command: "pipe".into(),
            network: false,
            kernel_pid: 0,
            work: Box::new(|_| ToolOutput::ok(String::new())),
        }))
        .unwrap();
    let initial = run(
        &tool,
        &ws,
        json!({"action":"output", "name":pipe, "cursor":"start"}),
    );
    let (job, _) = initial.data.as_ref().unwrap()["next_cursor"]
        .as_str()
        .unwrap()
        .rsplit_once(':')
        .unwrap();
    tool.adopt_job(AdoptedJob::Tool(ToolJob {
        name: Some("typed".into()),
        command: "typed".into(),
        work: Box::new(|_| ToolOutput::ok("done".into())),
    }))
    .unwrap();
    for (args, error) in [
        (
            json!({"action":"output", "name":pipe, "cursor":"malformed"}),
            "invalid output cursor",
        ),
        (
            json!({"action":"output", "name":pipe, "cursor":format!("{job}:1")}),
            "beyond the end",
        ),
        (
            json!({"action":"output", "name":"typed", "cursor":"start"}),
            "session jobs with pipe output",
        ),
        (
            json!({"action":"output", "name":"durable", "cursor":"start", "persist":true}),
            "not supported for durable jobs",
        ),
        (
            json!({"action":"list", "cursor":"start"}),
            "accepted only by output",
        ),
    ] {
        let result = run(&tool, &ws, args);
        assert!(
            result.is_error && result.text.contains(error),
            "{}",
            result.text
        );
    }
}

#[test]
fn oversized_terminal_is_refused_before_start_or_resize() {
    let (_dir, ws) = workspace();
    let tool = owner();
    let output = run(
        &tool,
        &ws,
        json!({"action": "start", "name": "absent", "command": "exit 0", "pty": true,
            "rows": 513, "cols": 513}),
    );
    assert!(output.is_error);
    assert!(output.text.contains("terminal size"), "{}", output.text);
    let error = match tool.table().resize("absent", 65535, 65535) {
        Ok(_) => panic!("oversized resize must be refused"),
        Err(error) => error,
    };
    assert!(error.contains("terminal size"), "{error}");
}
#[test]
fn structured_success_and_failure_survive_wait_and_output_without_process_facts() {
    let (_dir, ws) = workspace();
    for failed in [false, true] {
        let tool = owner();
        let mut expected = if failed {
            ToolOutput::err("typed failure")
        } else {
            ToolOutput::ok("typed success".into())
        };
        expected.data = Some(json!({"nested": [1, {"value": true}]}));
        expected = expected.with_effects(crate::tools::surface::outcome::Effects::None);
        let result = expected.clone();
        tool.adopt_job(AdoptedJob::Tool(ToolJob {
            name: Some("typed".into()),
            command: "test tool".into(),
            work: Box::new(move |_| result),
        }))
        .unwrap();
        for action in ["wait", "output"] {
            let result = run(
                &tool,
                &ws,
                json!({"action": action, "name": "typed", "timeout": 5}),
            );
            assert_eq!(result.is_error, failed, "{}", result.text);
            assert_eq!(result.data, expected.data);
            assert_eq!(
                serde_json::to_value(&result.execution).unwrap(),
                serde_json::to_value(&expected.execution).unwrap()
            );
            assert!(result.text.contains(&expected.text));
            assert!(result.process_outcome().is_none());
        }
        assert!(tool.drain_notifications().iter().any(|event| {
            event.kind == "complete"
                && event
                    .text
                    .contains(if failed { "failed" } else { "completed" })
        }));
    }
}

#[test]
fn streaming_job_delivers_failure_before_worker_completion() {
    let (_dir, ws) = workspace();
    let tool = owner();
    let (emit, emit_requested) = mpsc::channel();
    let (observed, events_ready) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let seconds = Duration::from_secs(5);
    tool.adopt_job(AdoptedJob::StreamingTool(StreamingToolJob {
        name: Some("ci".into()),
        command: "watch test CI".into(),
        work: Box::new(move |_, on_event| {
            emit_requested.recv_timeout(seconds).unwrap();
            for (kind, text) in [
                ("progress", "watching"),
                ("github_job_failure", "unit tests failed"),
                ("github_job_log", "lint: output is now available"),
                ("progress", "remaining jobs still running"),
                ("complete", "not an owner completion"),
            ] {
                on_event(ToolEvent {
                    kind: kind.into(),
                    name: "not the owned job".into(),
                    text: text.into(),
                    artifact: None,
                });
            }
            observed.send(()).unwrap();
            released.recv_timeout(seconds).unwrap();
            ToolOutput::ok("watch finished".into())
        }),
    }))
    .unwrap();
    let before = wake::generation();
    emit.send(()).unwrap();
    events_ready.recv_timeout(seconds).unwrap();
    assert_ne!(wake::generation(), before);

    let call_events = Mutex::new(Vec::new());
    let result = tool.call_streaming(
        &ToolContext {
            workspace: &ws,
            config: &Config::default(),
            mutation_authorizer: None,
            confirm: None,
        },
        &json!({"action": "list"}),
        &|event| lock(&call_events).push(event),
        &AtomicBool::new(false),
    );
    assert!(!result.is_error, "{}", result.text);
    let call_events = call_events.into_inner().unwrap();
    assert!(call_events.iter().all(|event| event.name == "ci"));
    let progress: Vec<_> = call_events
        .iter()
        .filter(|event| event.kind != "start")
        .map(|event| (event.kind.as_str(), event.text.as_str()))
        .collect();
    assert_eq!(progress, [("progress", "remaining jobs still running")]);

    let notifications = tool.drain_notifications();
    assert_eq!(notifications.len(), 1);
    assert_eq!(notifications[0].kind, "github_job_failure");
    assert_eq!(notifications[0].name, "ci");
    assert_eq!(notifications[0].text, "unit tests failed");
    assert!(tool.has_live_work());
    assert!(tool.drain_notifications().is_empty());
    let live = run(&tool, &ws, json!({"action":"output", "name":"ci"}));
    assert!(live.text.contains("running tool job"));
    assert!(live.text.contains("lint: output is now available"));
    assert!(tool.drain_notifications().is_empty());

    release.send(()).unwrap();
    let result = run(
        &tool,
        &ws,
        json!({"action":"wait", "name":"ci", "timeout":5}),
    );
    assert!(
        !result.is_error && result.text.contains("watch finished"),
        "{}",
        result.text
    );
    assert!(
        tool.drain_notifications()
            .iter()
            .any(|event| event.kind == "complete")
    );
}

#[test]
fn cancellation_keeps_uncompleted_tools_owned_for_named_and_all_kills() {
    let (_dir, ws) = workspace();
    for all in [false, true] {
        let tool = owner();
        let (release, released) = mpsc::channel();
        let (requested, observed) = mpsc::channel();
        let (admit, admitted) = mpsc::channel();
        tool.adopt_job(AdoptedJob::Tool(ToolJob {
            name: Some("slow".into()),
            command: "delayed".into(),
            work: Box::new(move |cancel| {
                // Keep the work queued until after Stop, then observe the retained request.
                admitted.recv_timeout(Duration::from_secs(5)).unwrap();
                assert!(cancel.load(Ordering::Acquire));
                requested.send(()).unwrap();
                released.recv().unwrap();
                ToolOutput::err("cancelled after actual completion")
            }),
        }))
        .unwrap();
        let args = if all {
            json!({"action":"kill", "all":true})
        } else {
            json!({"action":"kill", "name":"slow"})
        };
        let output = run(&tool, &ws, args);
        assert!(
            output.text.contains("cancellation requested"),
            "{}",
            output.text
        );
        assert!(tool.has_live_work());
        assert_eq!(tool.awaited_work().len(), 1);
        assert!(tool.session_work().is_empty());
        let view = tool.jobs_view(None);
        assert!(view.jobs[0].running && view.jobs[0].stop_requested);
        assert!(
            tool.dismiss_job("slow")
                .unwrap_err()
                .contains("still running")
        );
        admit.send(()).unwrap();
        observed.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            !tool
                .drain_notifications()
                .iter()
                .any(|event| event.kind == "complete")
        );
        assert!(
            tool.adopt_job(AdoptedJob::Tool(ToolJob {
                name: Some("slow".into()),
                command: "duplicate".into(),
                work: Box::new(|_| panic!("must not launch"))
            }))
            .is_err()
        );
        release.send(()).unwrap();
        let result = run(
            &tool,
            &ws,
            json!({"action":"wait", "name":"slow", "timeout":5}),
        );
        assert!(result.is_error, "{}", result.text);
        assert!(!tool.has_live_work());
        assert!(tool.awaited_work().is_empty());
        assert!(!tool.jobs_view(None).jobs[0].running);
        tool.dismiss_job("slow").unwrap();
        assert!(tool.jobs_view(None).jobs.is_empty());
    }
}

#[test]
fn call_launch_validation_rejects_shell_fields_and_direct_execution() {
    let valid =
        json!({"action":"start", "name":"job", "call":{"name":"read", "arguments":{"path":"x"}}});
    let parsed = tool_call_request(&valid).unwrap().unwrap();
    assert_eq!(parsed.name.as_deref(), Some("job"));
    assert_eq!(parsed.tool, "read");
    assert_eq!(parsed.arguments, json!({"path":"x"}));
    for field in [
        "command", "cwd", "persist", "lifetime", "pty", "stdin", "rows", "cols", "ready",
        "timeout", "until", "tail", "all", "text",
    ] {
        let mut args = valid.clone();
        args[field] = json!(false);
        assert!(tool_call_request(&args).is_err(), "{field}");
    }
    for action in [
        "wait",
        "output",
        "list",
        "kill",
        "input",
        "resize",
        "close_stdin",
    ] {
        let mut args = valid.clone();
        args["action"] = json!(action);
        assert!(tool_call_request(&args).is_err(), "{action}");
    }
    for call in [
        json!("read"),
        json!({"name":"read"}),
        json!({"name":"read","arguments":[]}),
        json!({"name":"read","arguments":{},"extra":true}),
    ] {
        let mut args = valid.clone();
        args["call"] = call;
        assert!(tool_call_request(&args).is_err());
    }
    let mut no_call = valid.clone();
    no_call["call"] = Value::Null;
    assert!(tool_call_request(&no_call).unwrap().is_none());
    let missing_call = json!({"action":"start"});
    assert!(tool_call_request(&missing_call).unwrap().is_none());
    let (_dir, ws) = workspace();
    let tool = owner();
    let output = run(&tool, &ws, valid);
    assert!(output.is_error && output.text.contains("controller admission"));
    assert!(!tool.has_live_work());
}

#[test]
fn large_results_are_bounded_with_full_structured_artifact_and_panics_complete() {
    let (dir, ws) = workspace();
    let store =
        crate::storage::artifact::ArtifactStore::new(&dir.path().join("artifacts")).unwrap();
    let ws = ws.with_artifacts(store.clone());
    let tool = owner();
    let payload = "x".repeat(MAX_OUTPUT * 3);
    let expected = payload.clone();
    tool.adopt_job(AdoptedJob::Tool(ToolJob {
        name: Some("large".into()),
        command: "large tool".into(),
        work: Box::new(move |_| {
            let mut out = ToolOutput::ok(payload.clone());
            out.data = Some(json!({"large": payload}));
            out
        }),
    }))
    .unwrap();
    let output = run(
        &tool,
        &ws,
        json!({"action":"wait","name":"large","timeout":5}),
    );
    assert!(output.text.len() < MAX_OUTPUT + 1024);
    let uri = output.data.as_ref().unwrap()["background_result"]["artifact"]
        .as_str()
        .unwrap();
    let full = store.read_text(uri, 1024 * 1024).unwrap().unwrap();
    let full: Value = serde_json::from_str(&full).unwrap();
    assert_eq!(full["text"], expected);
    assert_eq!(full["data"]["large"], expected);
    tool.adopt_job(AdoptedJob::Tool(ToolJob {
        name: Some("panic".into()),
        command: "panic".into(),
        work: Box::new(|_| panic!("test panic")),
    }))
    .unwrap();
    let result = run(
        &tool,
        &ws,
        json!({"action":"wait","name":"panic","timeout":5}),
    );
    assert!(result.is_error && result.text.contains("panicked"));
    assert!(!tool.has_live_work());
}

#[test]
fn artifact_caps_and_unavailable_storage_are_explicit() {
    for capped in [false, true] {
        let (dir, ws) = workspace();
        let ws = if capped {
            let store = crate::storage::artifact::ArtifactStore::new(&dir.path().join("artifacts"))
                .unwrap()
                .with_limits(&crate::storage::artifact::ArtifactConfig {
                    max_bytes: 1024,
                    head_bytes: 512,
                });
            ws.with_artifacts(store)
        } else {
            ws
        };
        let tool = owner();
        tool.adopt_job(AdoptedJob::Tool(ToolJob {
            name: Some("bounded".into()),
            command: "bounded".into(),
            work: Box::new(|_| {
                let mut result = ToolOutput::ok("result".into());
                result.data = Some(json!({"large": "x".repeat(MAX_OUTPUT * 2)}));
                result
            }),
        }))
        .unwrap();
        let output = run(
            &tool,
            &ws,
            json!({"action":"wait","name":"bounded","timeout":5}),
        );
        assert!(
            output.is_error,
            "lost structured data must not be reported as delivered"
        );
        assert_eq!(
            output.data.as_ref().unwrap()["background_result"]["artifact_complete"],
            false
        );
        assert!(
            output.text.contains(if capped {
                "partial output:"
            } else {
                "artifact storage unavailable"
            }),
            "{}",
            output.text
        );
        assert!(output.process_outcome().is_none());
        assert!(
            tool.jobs_view(None)
                .jobs
                .iter()
                .all(|job| job.process_outcome.is_none())
        );
    }
}

#[test]
fn oversized_results_fail_retention_instead_of_reporting_success() {
    let (_dir, ws) = workspace();
    let tool = owner();
    tool.adopt_job(AdoptedJob::Tool(ToolJob {
        name: Some("oversized".into()),
        command: "oversized".into(),
        work: Box::new(|_| ToolOutput::ok("x".repeat(MAX_TOOL_RESULT_BYTES))),
    }))
    .unwrap();
    let result = run(
        &tool,
        &ws,
        json!({"action":"wait", "name":"oversized", "timeout":5}),
    );
    assert!(
        result.is_error && result.text.contains("exceeds retention limit"),
        "{}",
        result.text
    );
    assert!(result.text.contains("full result unavailable"));
    assert!(result.text.len() < MAX_OUTPUT);
    assert!(!tool.has_live_work());
}

#[test]
fn tool_jobs_share_capacity_and_finished_names_can_be_reused() {
    let (_dir, ws) = workspace();
    let tool = owner();
    let release = Arc::new(AtomicBool::new(false));
    for index in 0..table::MAX_PROCESSES {
        let release = release.clone();
        tool.adopt_job(AdoptedJob::Tool(ToolJob {
            name: Some(format!("job{index}")),
            command: "capacity".into(),
            work: Box::new(move |cancel| {
                while !release.load(Ordering::Acquire) && !cancel.load(Ordering::Acquire) {
                    std::thread::yield_now();
                }
                ToolOutput::ok("done".into())
            }),
        }))
        .unwrap();
    }
    assert!(!tool.accepts_adoption());
    assert!(
        tool.adopt_job(AdoptedJob::Tool(ToolJob {
            name: None,
            command: "over capacity".into(),
            work: Box::new(|_| panic!("must not launch"))
        }))
        .is_err()
    );
    release.store(true, Ordering::Release);
    for index in 0..table::MAX_PROCESSES {
        assert!(
            !run(
                &tool,
                &ws,
                json!({"action":"wait", "name": format!("job{index}"), "timeout":5})
            )
            .is_error
        );
    }
    assert!(tool.accepts_adoption());
    tool.adopt_job(AdoptedJob::Tool(ToolJob {
        name: Some("job0".into()),
        command: "replacement".into(),
        work: Box::new(|_| ToolOutput::err("replacement result")),
    }))
    .unwrap();
    let result = run(
        &tool,
        &ws,
        json!({"action":"wait", "name":"job0", "timeout":5}),
    );
    assert!(result.is_error && result.text.contains("replacement result"));
}

#[test]
fn a_failed_cell_is_reported_as_failed_by_every_view_of_its_job() {
    let (_dir, ws) = workspace();
    let tool = owner();
    let adopt = |output: ToolOutput| {
        tool.adopt_job(AdoptedJob::Cell(CellJob {
            command: "cell".into(),
            network: false,
            kernel_pid: 0,
            work: Box::new(move |_| output),
        }))
        .unwrap()
    };
    let failed = adopt(ToolOutput {
        data: Some(json!({"error":"ValueError: bad","runtime_state":"ready"})),
        ..ToolOutput::err("ValueError: bad")
    });
    let passed = adopt(ToolOutput::ok("42".into()));
    for (name, is_error, label) in [
        (&failed, true, "exited (failed)"),
        (&passed, false, "exited (completed)"),
    ] {
        for args in [
            json!({"action":"wait", "name":name, "timeout":5}),
            json!({"action":"output", "name":name}),
            json!({"action":"output", "name":name, "cursor":"start"}),
        ] {
            let output = run(&tool, &ws, args.clone());
            assert_eq!(output.is_error, is_error, "{args}: {}", output.text);
            assert!(output.text.contains(label), "{args}: {}", output.text);
            if is_error {
                assert_eq!(output.data.unwrap()["eval"]["runtime_state"], "ready");
            }
        }
        let jobs = tool.jobs_view(None).jobs;
        let job = jobs.iter().find(|job| job.name == *name).unwrap();
        assert_eq!(job.status, label);
        let events = tool.drain_notifications();
        assert!(
            events
                .iter()
                .any(|event| event.name == *name && event.text.contains(label))
                || *name == passed,
        );
    }
}
