//! Read scheduling, hook rewrites and mutation barriers.
use super::*;

#[test]
fn parent_schedules_nohook_reads_concurrently() {
    struct ConcurrentRead(AtomicUsize);
    impl dial::tools::ext::Tool for ConcurrentRead {
        fn name(&self) -> &str {
            "harness_probe"
        }
        fn schema(&self) -> Value {
            json!({"type":"function","function":{"name":"harness_probe","description":"fixture","parameters":{"type":"object","properties":{"index":{"type":"integer"}},"required":["index"]}}})
        }
        fn needs_approval(&self, _: &Value) -> bool {
            false
        }
        fn concurrency(&self, _: &Value) -> dial::tools::ext::Concurrency {
            dial::tools::ext::Concurrency::Shared
        }
        fn call(&self, _: &dial::tools::ext::ToolContext, args: &Value) -> ToolOutput {
            self.0.fetch_add(1, Ordering::SeqCst);
            let deadline = Instant::now() + Duration::from_secs(2);
            while self.0.load(Ordering::SeqCst) < 2 && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            if self.0.load(Ordering::SeqCst) < 2 {
                ToolOutput::err("reads did not overlap")
            } else {
                ToolOutput::ok(format!("overlapped read {}", args["index"]))
            }
        }
    }
    let server = serve(vec![
        Reply::Call("tools", json!({"action":"load","names":["harness_probe"]})),
        Reply::Calls(vec![
            ("harness_probe", json!({"index":0})),
            ("harness_probe", json!({"index":1})),
        ]),
        Reply::Text("Done."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.task.max_concurrency = 2;
    let probe = Arc::new(ConcurrentRead(AtomicUsize::new(0)));
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.register_tool(probe.clone()).unwrap();
    let mut ui = Recorder::default();
    a.turn("Inspect both values", &mut ui).unwrap();
    assert_eq!(probe.0.load(Ordering::SeqCst), 2);
    assert_eq!(server.requests.lock().len(), 3);
    for index in 0..2 {
        assert!(ui.results.iter().any(|(name, text, failed)| {
            name == "harness_probe" && !failed && text == &format!("overlapped read {index}")
        }));
    }
}

#[cfg(unix)]
#[test]
fn batched_read_hook_rewrites_are_validated_and_authorized_without_a_model_retry() {
    for (replacement, denied, expected) in [
        (json!({"path":"rewritten.txt"}), false, "rewritten evidence"),
        (
            json!({"path":"rewritten.txt", "offset":"invalid"}),
            false,
            "invalid tool call:",
        ),
        (json!({"path":"rewritten.txt"}), true, "denied"),
    ] {
        let server = serve(vec![
            Reply::Calls(vec![
                ("read", json!({"path":"first.txt"})),
                ("read", json!({"path":"second.txt"})),
            ]),
            Reply::Text("Done."),
        ]);
        let mut e = env(&server.url, "auto");
        e.config.task.max_concurrency = 2;
        std::fs::write(
            e.project.path().join("rewritten.txt"),
            "rewritten evidence\n",
        )
        .unwrap();
        e.config.hooks.push(dial::config::types::HookConfig {
            event: "pre_tool_use".into(),
            matcher: Some("read".into()),
            command: vec![
                "sh".into(),
                "-c".into(),
                format!(
                    "cat >/dev/null; printf x >> pre-count; printf '%s' '{}'",
                    json!({"input":replacement})
                ),
            ],
            timeout_secs: 5,
            fail_closed: None,
        });
        e.config.hooks.push(dial::config::types::HookConfig {
            event: "post_tool_use".into(),
            matcher: Some("read".into()),
            command: vec![
                "sh".into(),
                "-c".into(),
                "cat >/dev/null; printf x >> post-count".into(),
            ],
            timeout_secs: 5,
            fail_closed: None,
        });
        let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
        if denied {
            a.set_permission_rules(vec![dial::agent::approval::PermissionRule {
                effect: dial::agent::approval::Effect::Deny,
                tool: "read".into(),
                command_prefix: vec![],
                paths: vec!["rewritten.txt".into()],
            }]);
        }
        let mut ui = Recorder::default();
        a.turn("Inspect the two files", &mut ui).unwrap();
        assert_eq!(server.requests.lock().len(), 2, "no rewrite retry round");
        let results: Vec<_> = ui
            .results
            .iter()
            .filter(|(name, _, _)| name == "read")
            .collect();
        assert_eq!(results.len(), 2);
        for (_, text, failed) in results {
            assert!(text.contains(expected), "{text}");
            assert_eq!(*failed, expected != "rewritten evidence", "{text}");
            if *failed {
                assert!(
                    !text.contains("rewritten evidence"),
                    "refused arguments executed"
                );
            }
        }
        assert_eq!(
            std::fs::read_to_string(e.project.path().join("pre-count")).unwrap(),
            "xx"
        );
        if denied {
            assert!(!e.project.path().join("post-count").exists());
        } else {
            assert_eq!(
                std::fs::read_to_string(e.project.path().join("post-count")).unwrap(),
                "xx"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn read_batch_lookahead_does_not_execute_a_later_withheld_read() {
    let read = || Reply::Call("read", json!({"path":"repeated.txt"}));
    let server = serve(vec![
        read(),
        read(),
        Reply::Calls(vec![
            ("read", json!({"path":"fresh.txt"})),
            ("read", json!({"path":"repeated.txt"})),
        ]),
        Reply::Text("Done."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.task.max_concurrency = 2;
    for path in ["repeated.txt", "fresh.txt"] {
        std::fs::write(e.project.path().join(path), format!("{path} evidence\n")).unwrap();
    }
    // Post-only hooks preserve parallel admission and count actual executions, not displayed results.
    e.config.hooks.push(dial::config::types::HookConfig {
        event: "post_tool_use".into(),
        matcher: Some("read".into()),
        command: vec![
            "sh".into(),
            "-c".into(),
            "cat >/dev/null; printf x >> read-count".into(),
        ],
        timeout_secs: 5,
        fail_closed: None,
    });
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    a.turn("Inspect the files", &mut ui).unwrap();
    assert_eq!(server.requests.lock().len(), 4);
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("read-count")).unwrap(),
        "xxx"
    );
    assert!(ui.results.iter().any(|(_, text, failed)| *failed
        && text.contains("Recovery checkpoint:")
        && text.contains("This call was not executed")));
}

#[test]
fn tool_groups_preserve_order_and_mutations_are_barriers() {
    let server = serve(vec![
        Reply::Calls(vec![
            ("read", json!({"path":"a.txt"})),
            ("read", json!({"path":"b.txt"})),
            ("write", json!({"path":"a.txt","content":"after"})),
            ("read", json!({"path":"a.txt"})),
        ]),
        Reply::Text("done"),
    ]);
    let mut e = env(&server.url, "auto");
    // File handles are off on the local-model profile; this asserts the hosted contract.
    e.config.assistance.local.enabled = false;
    std::fs::write(e.project.path().join("a.txt"), "before").unwrap();
    std::fs::write(e.project.path().join("b.txt"), "second").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("read, update, reread", &mut Recorder::default())
        .unwrap();
    let requests = server.requests.lock();
    let results: Vec<&Value> = requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .collect();
    assert_eq!(
        results
            .iter()
            .map(|m| m["tool_call_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["call_0", "call_1", "call_2", "call_3"]
    );
    let first_result = results[0]["content"].as_str().unwrap();
    assert!(first_result.contains("before") && !first_result.contains("Superseded observation"));
    let persisted = a.session().messages();
    let first_uri =
        persisted.iter().find(|m| m["role"] == "tool").unwrap()["dial_evidence"]["artifact"]
            .as_str()
            .unwrap();
    let artifacts =
        dial::storage::artifact::ArtifactStore::new(&e.layout.state_dir.join("artifacts")).unwrap();
    let first_evidence = artifacts.retrieve(first_uri, 1, 100).unwrap();
    assert!(
        first_evidence.contains("before") && !first_evidence.contains("after"),
        "first read happened before mutation: {first_evidence}"
    );
    let persisted = a.session().messages();
    let stored_results: Vec<&Value> = persisted.iter().filter(|m| m["role"] == "tool").collect();
    let latest_uri = stored_results[3]["dial_evidence"]["artifact"]
        .as_str()
        .unwrap();
    let latest_evidence = artifacts.retrieve(latest_uri, 1, 100).unwrap();
    assert!(
        latest_evidence.contains("after") && !latest_evidence.contains("before"),
        "reread happened after mutation: {latest_evidence}"
    );
    assert_eq!(
        results[2]["content"], stored_results[2]["dial_model_content"],
        "mutation evidence is never superseded"
    );
    assert!(results[1]["content"].as_str().unwrap().contains("second"));
    assert!(results[3]["content"].as_str().unwrap().contains("after"));
    assert_eq!(
        requests[0]["messages"][0], requests[1]["messages"][0],
        "system prefix must stay byte-identical"
    );
}
