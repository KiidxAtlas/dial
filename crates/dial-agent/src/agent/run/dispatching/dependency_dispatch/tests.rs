use super::*;

type EffectProbe = Arc<dyn Fn(&[PathBuf]) -> std::result::Result<(), String> + Send + Sync>;
thread_local! {
    static EFFECT_PROBE: std::cell::RefCell<Option<EffectProbe>> = const { std::cell::RefCell::new(None) };
}
pub(in crate::agent::run) fn effect_probe() -> Option<EffectProbe> {
    EFFECT_PROBE.with(|slot| slot.borrow().clone())
}
struct ProbeScope;
impl Drop for ProbeScope {
    fn drop(&mut self) {
        EFFECT_PROBE.with(|slot| *slot.borrow_mut() = None);
    }
}

fn call(name: &str, path: &str) -> ToolCall {
    ToolCall {
        id: path.into(),
        name: name.into(),
        arguments: json!({"path":path,"content":"updated\n"}),
        malformed_arguments: false,
    }
}

fn backend() -> Backend {
    Backend::new(
        ProviderKind::Endpoint {
            base_url: "http://127.0.0.1:1/v1".into(),
            model: "test".into(),
            api_key: None,
        },
        PathBuf::new(),
        5,
    )
}

fn agent<'a>(config: &'a Config, root: &Path) -> Agent<'a> {
    let version = Version {
        id: 0,
        parent: None,
        kind: "config".into(),
        harness: config.harness.clone(),
        adapter: None,
        status: "active".into(),
    };
    Agent::hermetic(config, backend(), &version, root, None, None).unwrap()
}

#[test]
fn native_footprints_reject_conflicts_and_unknown_or_aliased_resources() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a"), "initial").unwrap();
    std::fs::write(root.path().join("b"), "initial").unwrap();
    let workspace = Workspace::new(root.path()).unwrap();
    let mode = crate::config::types::EditMode::default();
    let read = footprint(&workspace, mode, &call("read", "a")).unwrap();
    let write = footprint(&workspace, mode, &call("write", "a")).unwrap();
    assert!(read.conflicts(&write));
    assert!(write.conflicts(&read));
    assert!(write.conflicts(&write));
    assert!(!read.conflicts(&read));
    assert!(!write.conflicts(&footprint(&workspace, mode, &call("write", "b")).unwrap()));
    for (name, path) in [
        ("bash", "a"),
        ("write", "../outside"),
        ("edit", "a"),
        ("write", "missing/child"),
        ("write", ".gitignore"),
    ] {
        assert!(
            footprint(&workspace, mode, &call(name, path)).is_none(),
            "{name}: {path}"
        );
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("a", root.path().join("alias")).unwrap();
        assert!(footprint(&workspace, mode, &call("write", "alias")).is_none());
        std::fs::hard_link(root.path().join("a"), root.path().join("hard")).unwrap();
        assert!(footprint(&workspace, mode, &call("write", "a")).is_none());
    }
}

#[test]
fn independent_prefix_stops_at_first_conflict_or_unknown_effect() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.task.max_concurrency = 4;
    let mut agent = agent(&config, root.path());
    let calls = [
        call("write", "a"),
        call("write", "b"),
        call("read", "a"),
        call("write", "c"),
    ];
    assert_eq!(agent.dependency_wave(&calls).calls.len(), 2);
    let calls = [call("write", "a"), call("bash", "b"), call("write", "c")];
    assert_eq!(agent.dependency_wave(&calls).calls.len(), 1);
}

#[test]
fn disjoint_native_writes_keep_order_and_denials_have_no_effects() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = agent(&config, root.path());
    agent.hermetic = false;
    agent.set_approval(crate::config::types::Approval::Auto);
    let state = tempfile::tempdir().unwrap();
    let checkpoints = Arc::new(
        Checkpoints::new(state.path().join("session"), agent.workspace.root().into()).unwrap(),
    );
    checkpoints.begin_turn("wave").unwrap();
    agent.workspace = agent.workspace.clone().with_observer(Arc::new(
        crate::agent::base::helpers::CheckpointObserver(checkpoints.clone()),
    ));
    agent.checkpoints = Some(checkpoints.clone());
    // Pause at the real native mutation callback, after each worker has computed its paths.
    // A serial worker implementation cannot make both arrive and fails within the deadline.
    let arrivals = Arc::new((
        std::sync::Mutex::new(std::collections::BTreeSet::new()),
        std::sync::Condvar::new(),
    ));
    let observed = arrivals.clone();
    EFFECT_PROBE.with(|slot| {
        *slot.borrow_mut() = Some(Arc::new(move |paths| {
            let (lock, changed) = &*observed;
            let mut seen = lock.lock().unwrap();
            seen.extend(paths.iter().cloned());
            changed.notify_all();
            let (seen, _) = changed
                .wait_timeout_while(seen, Duration::from_secs(3), |seen| seen.len() < 2)
                .unwrap();
            if seen.len() < 2 {
                return Err("independent native workers did not overlap".into());
            }
            Ok(())
        }))
    });
    let probe = ProbeScope;
    let calls = [call("write", "a.txt"), call("write", "b.txt")];
    let results = agent.dispatch_dependency_wave(&mut backend(), &calls, &mut NullUi, None);
    drop(probe);
    assert_eq!(arrivals.0.lock().unwrap().len(), 2);
    assert_eq!(results.len(), 2);
    for (call, (output, _)) in calls.iter().zip(&results) {
        assert!(!output.is_error, "{}: {}", call.id, output.text);
        assert_eq!(
            std::fs::read_to_string(root.path().join(&call.id)).unwrap(),
            "updated\n"
        );
    }
    for call in &calls {
        let plan = checkpoints
            .revert_plan(&root.path().join(&call.id), false)
            .unwrap();
        assert_eq!(
            plan.content, None,
            "new file {} must revert to absence",
            call.id
        );
    }
    // A later wave must open a new per-path revision, not merge into the drained wave.
    assert!(!tools::execute(&agent.workspace, "read", &json!({"path":"b.txt"}), 30).is_error);
    let mut next = call("write", "b.txt");
    next.arguments["content"] = json!("next revision\n");
    let results = agent.dispatch_dependency_wave(
        &mut backend(),
        &[next, call("write", "c.txt")],
        &mut NullUi,
        None,
    );
    assert!(
        results.iter().all(|(output, _)| !output.is_error),
        "{results:?}"
    );
    assert_eq!(
        checkpoints
            .revert_plan(&root.path().join("b.txt"), false)
            .unwrap()
            .content,
        Some(b"updated\n".to_vec())
    );
    assert_eq!(
        checkpoints
            .revert_plan(&root.path().join("a.txt"), false)
            .unwrap()
            .content,
        None
    );
    // Outside edits after settlement must not be attributed to the wave or silently reverted.
    std::fs::write(root.path().join("a.txt"), "external edit").unwrap();
    assert!(
        checkpoints
            .revert_plan(&root.path().join("a.txt"), false)
            .is_err()
    );
    agent.plan_mode = true;
    let denied = call("write", "denied.txt");
    let results = agent.dispatch_dependency_wave(&mut backend(), &[denied], &mut NullUi, None);
    assert!(results[0].0.is_error);
    assert!(!root.path().join("denied.txt").exists());
}

#[test]
fn failed_mutations_skip_only_dependent_or_opaque_work_not_diagnostics() {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(root.path()).unwrap();
    let registry = crate::tools::integrations::ext::Registry::default();
    let mode = crate::config::types::EditMode::default();
    let mut prerequisites = BatchPrerequisites::default();
    prerequisites.observe(
        &workspace,
        mode,
        &call("write", "a"),
        &ToolOutput::err("refused").with_effects(tools::surface::outcome::Effects::None),
        &registry,
    );
    for (name, args, skipped) in [
        ("write", json!({"path":"a","content":"x"}), true),
        ("write", json!({"path":"b","content":"x"}), false),
        ("read", json!({"path":"a"}), false),
        ("grep", json!({"pattern":"cause"}), false),
        ("bash", json!({"command":"python3 a"}), true),
        ("bash", json!({"command":"python3 --version"}), false),
        (
            "bash",
            json!({"command":"cat a", "check":true,"check_paths":["a"]}),
            true,
        ),
        ("verify", json!({"targets":["build"]}), true),
        ("bg", json!({"action":"start","command":"python3 a"}), true),
        ("bg", json!({"action":"output","name":"job"}), false),
        ("tool_search", json!({"query":"debugger"}), false),
    ] {
        let action = ToolCall {
            id: "later".into(),
            name: name.into(),
            arguments: args,
            malformed_arguments: false,
        };
        let result = prerequisites.rejection(&workspace, mode, &registry, &action);
        assert_eq!(result.is_some(), skipped, "{action:?}");
        if let Some(output) = result {
            assert_eq!(output.execution.status, Some(tools::ToolStatus::Skipped));
            assert_eq!(
                output.execution.effects,
                tools::surface::outcome::Effects::None
            );
            assert!(output.execution.changed_paths.is_empty());
        }
    }
    assert!(!root.path().join("a").exists());
    // A fresh model request can deliberately diagnose or correct the failed prerequisite.
    assert!(
        BatchPrerequisites::default()
            .rejection(&workspace, mode, &registry, &call("write", "a"))
            .is_none()
    );
}

/// Windows cannot prove an absent directory unaliased, so it keeps the conservative skip.
#[cfg(not(windows))]
#[test]
fn an_edit_in_a_missing_directory_does_not_block_edits_to_other_files() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("app")).unwrap();
    std::fs::write(root.path().join("app/b.py"), "b\n").unwrap();
    let workspace = Workspace::new(root.path()).unwrap();
    let registry = crate::tools::integrations::ext::Registry::default();
    let mode = crate::config::types::EditMode::default();
    let action = |name: &str, arguments| ToolCall {
        id: "edit".into(),
        name: name.into(),
        arguments,
        malformed_arguments: false,
    };
    let edit = |path: &str| action("edit", json!({"input": format!("[{path}#ABCD]\nCUT 1.=1")}));
    let mut prerequisites = BatchPrerequisites::default();
    prerequisites.observe(
        &workspace,
        mode,
        &edit("app/app/a.py"),
        &ToolOutput::err("no such file"),
        &registry,
    );
    for (later, skipped) in [
        (edit("app/b.py"), false),
        (edit("app/app/c.py"), false),
        (edit("app/app/a.py"), true),
        (edit("../a.py"), true),
        // The shell would test source that is missing the failed change.
        (action("bash", json!({"command": "python3 app/b.py"})), true),
    ] {
        let result = prerequisites.rejection(&workspace, mode, &registry, &later);
        assert_eq!(result.is_some(), skipped, "{later:?}");
    }
}

#[test]
fn failed_mutation_skips_shell_even_in_a_disjoint_subdirectory() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("dial-engine/src")).unwrap();
    std::fs::create_dir_all(root.path().join("dial-desktop/.tmp")).unwrap();
    std::fs::write(root.path().join("dial-engine/src/app.rs"), "fn main() {}\n").unwrap();
    let workspace = Workspace::new(root.path()).unwrap();
    let registry = crate::tools::integrations::ext::Registry::default();
    let mode = crate::config::types::EditMode::default();
    let mut prerequisites = BatchPrerequisites::default();
    prerequisites.observe(
        &workspace,
        mode,
        &call("write", "dial-engine/src/app.rs"),
        &ToolOutput::err("refused").with_effects(tools::surface::outcome::Effects::None),
        &registry,
    );
    for (name, args) in [
        (
            "bash",
            json!({"command": "node -e 'const base=\".tmp/preview\"'", "cwd": "dial-desktop"}),
        ),
        (
            "bash",
            json!({"command": "cd dial-desktop && node -e 'console.log(1)'"}),
        ),
        (
            "bg",
            json!({"action": "start", "name": "preview", "command": "node index.mjs", "cwd": "dial-desktop"}),
        ),
        // Same subtree, parent escape, git command, check flag, or explicit reference stay skipped.
        (
            "bash",
            json!({"command": "cargo test", "cwd": "dial-engine"}),
        ),
        (
            "bash",
            json!({"command": "node ../dial-engine/script.mjs", "cwd": "dial-desktop"}),
        ),
        (
            "bash",
            json!({"command": "git add .", "cwd": "dial-desktop"}),
        ),
        (
            "bash",
            json!({"command": "node verify.mjs", "cwd": "dial-desktop", "check": true}),
        ),
        (
            "bash",
            json!({"command": "node script.mjs dial-engine", "cwd": "dial-desktop"}),
        ),
        (
            "bash",
            json!({"command": "node script.mjs app.rs", "cwd": "dial-desktop"}),
        ),
    ] {
        let action = ToolCall {
            id: "later".into(),
            name: name.into(),
            arguments: args,
            malformed_arguments: false,
        };
        let result = prerequisites.rejection(&workspace, mode, &registry, &action);
        assert_eq!(
            result.map(|output| output.execution.status),
            Some(Some(tools::ToolStatus::Skipped)),
            "{action:?}"
        );
    }
}

#[test]
fn a_failed_job_start_skips_later_actions_on_that_job_only() {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(root.path()).unwrap();
    let registry = crate::tools::integrations::ext::Registry::default();
    let mode = crate::config::types::EditMode::default();
    let bg = |args: Value| ToolCall {
        id: "later".into(),
        name: "bg".into(),
        arguments: args,
        malformed_arguments: false,
    };
    let mut prerequisites = BatchPrerequisites::default();
    prerequisites.observe(
        &workspace,
        mode,
        &bg(json!({"action":"start","name":"small6","command":"x"})),
        &ToolOutput::err("lifetime requires explicit persist=true"),
        &registry,
    );
    prerequisites.observe(
        &workspace,
        mode,
        &bg(json!({"action":"start","name":"busy","command":"x"})),
        &ToolOutput::err(
            "a process named \"busy\" is already running; kill it or pick another name",
        ),
        &registry,
    );
    for (args, skipped) in [
        (json!({"action":"wait","name":"small6"}), true),
        (json!({"action":"output","name":"small6"}), true),
        (json!({"action":"input","name":"small6","text":"q"}), true),
        (json!({"action":"kill","name":"small6"}), false),
        (json!({"action":"list"}), false),
        (json!({"action":"wait","name":"other"}), false),
        (json!({"action":"wait","name":"busy"}), false),
    ] {
        let result = prerequisites.rejection(&workspace, mode, &registry, &bg(args.clone()));
        assert_eq!(result.is_some(), skipped, "{args}");
        if let Some(output) = result {
            assert_eq!(output.execution.status, Some(tools::ToolStatus::Skipped));
            assert!(output.text.contains("`small6`"), "{}", output.text);
        }
    }
}

#[test]
fn checks_close_the_wave_after_the_verified_mutation() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = agent(&config, root.path());
    let mut last = call("write", "b");
    last.arguments["verify"] = json!(["candidate"]);
    let calls = [call("write", "a"), last, call("write", "c")];
    assert_eq!(agent.dependency_wave(&calls).calls.len(), 2);
    assert_eq!(
        agent.efficiency_metrics.scheduling.barriers["verification"],
        1
    );
}

#[test]
fn an_acceptance_check_sent_with_its_write_runs_after_the_write() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = agent(&config, root.path());
    let mut check = call("verify", "unused");
    check.arguments = json!({"acceptance":{"name":"shape","command":"test -s a"}});
    let calls = [call("write", "a"), check];
    let wave = agent.dependency_wave(&calls);
    assert_eq!(
        wave.calls
            .iter()
            .map(|call| call.name.as_str())
            .collect::<Vec<_>>(),
        ["write"],
        "barrier: {}",
        wave.barrier
    );
}

#[test]
fn bookkeeping_and_scoped_reads_join_native_groups_but_deliverable_changes_stay_boundaries() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("src")).unwrap();
    std::fs::write(root.path().join("a"), "evidence").unwrap();
    std::fs::write(root.path().join("b"), "evidence").unwrap();
    let mut config = Config::default();
    config.task.max_concurrency = 8;
    let mut agent = agent(&config, root.path());
    let mut read = call("read", "unused");
    read.arguments = json!({"paths":["a","b"]});
    let mut search = call("grep", "src");
    search.arguments["pattern"] = json!("source");
    let mut todo = call("todo", "unused");
    todo.arguments = json!({"op":"view"});
    let calls = [call("write", "new"), todo, read, search];
    assert_eq!(agent.dependency_wave(&calls).calls.len(), 4);
    let mut scope = call("todo", "unused");
    scope.arguments = json!({"op":"state_patch","state":{"deliverables":[]}});
    assert_eq!(
        agent
            .dependency_wave(&[calls[0].clone(), scope, calls[2].clone()])
            .calls
            .len(),
        1
    );
    for state in [
        json!({"op":"state_view"}),
        json!({"op":"state_patch","expected_revision":1,"state":{"goal":"ship"}}),
    ] {
        let mut notes = call("todo", "unused");
        notes.arguments = state;
        assert_eq!(
            agent
                .dependency_wave(&[calls[0].clone(), notes, calls[2].clone()])
                .calls
                .len(),
            3
        );
    }
    let mut replace = call("todo", "unused");
    replace.arguments = json!({"op":"state_update","state":{"goal":"ship"}});
    assert_eq!(
        agent
            .dependency_wave(&[calls[0].clone(), replace, calls[2].clone()])
            .calls
            .len(),
        1
    );
}

#[test]
fn grouped_verification_runs_once_after_all_source_epochs_and_bookkeeping_settle() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.task.max_concurrency = 4;
    let command = "test -f a && test -f b && printf 'checked\\n' >> checks";
    config
        .verification
        .commands
        .push(crate::config::types::VerificationCommand {
            name: "candidate".into(),
            command: command.into(),
            file_extensions: vec![],
            timeout_secs: 5,
        });
    let mut agent = agent(&config, root.path());
    agent.hermetic = false;
    let mut todo = call("todo", "todo");
    todo.arguments = json!({"op":"view"});
    let mut last = call("write", "b");
    last.arguments["verify"] = json!(["candidate"]);
    let calls = [call("write", "a"), todo, last];
    agent.verify_batch.begin(&calls);
    assert_eq!(agent.dependency_wave(&calls).calls.len(), 3);
    let mut results = agent.dispatch_dependency_wave(&mut backend(), &calls, &mut NullUi, None);
    let verification = crate::agent::verify::verify_tool::post_mutation_verify(&results[2].0)
        .unwrap_or_else(|| panic!("missing grouped verification result: {results:?}"));
    assert_eq!(verification["is_error"], false, "{verification}");
    for (call, (out, _)) in calls.iter().zip(&mut results) {
        assert!(!out.is_error, "{}: {}", call.name, out.text);
        agent.settle_tool_mutation(call, out); // ordinary settlement must not stale the checks
    }
    assert_eq!(agent.step_checks.mutations, 2);
    assert_eq!(
        std::fs::read_to_string(root.path().join("checks")).unwrap_or_else(|error| {
            panic!("grouped verification produced no check output: {error}; results: {results:?}")
        }),
        "checked\n"
    );
    assert_eq!(
        agent
            .step_checks
            .evidence
            .current_status(command, agent.step_checks.revision()),
        "passed"
    );
    assert_eq!(
        agent.efficiency_metrics.scheduling.groups["native"].sizes[&2],
        1
    );
}

/// A shell `acceptance` check closes the wave the same way: it runs once, after the earlier
/// mutations and bookkeeping in the wave have settled, and nothing is admitted past it.
#[test]
fn grouped_acceptance_closes_the_wave_and_runs_once_after_it_settles() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.task.max_concurrency = 4;
    let command = "test -f a && test -f b && printf 'checked\\n' >> checks";
    let mut agent = agent(&config, root.path());
    agent.hermetic = false;
    let checked = |path: &str| {
        let mut write = call("write", path);
        write.arguments["acceptance"] = json!({"name":"both","command":command});
        write
    };
    assert_eq!(
        agent
            .dependency_wave(&[checked("a"), call("write", "b")])
            .calls
            .len(),
        1,
        "no call is admitted past a mutation carrying a check"
    );
    let mut todo = call("todo", "todo");
    todo.arguments = json!({"op":"view"});
    let calls = [call("write", "a"), todo, checked("b")];
    agent.verify_batch.begin(&calls);
    assert_eq!(agent.dependency_wave(&calls).calls.len(), 3);
    let results = agent.dispatch_dependency_wave(&mut backend(), &calls, &mut NullUi, None);
    for (call, (out, _)) in calls.iter().zip(&results) {
        assert!(!out.is_error, "{}: {}", call.name, out.text);
    }
    let verification = crate::agent::verify::verify_tool::post_mutation_verify(&results[2].0)
        .unwrap_or_else(|| panic!("missing acceptance result: {results:?}"));
    assert_eq!(verification["is_error"], false, "{verification}");
    assert_eq!(
        verification["data"]["results"][0]["name"],
        "acceptance: both"
    );
    assert!(
        crate::agent::verify::verify_tool::post_mutation_verify(&results[0].0).is_none(),
        "only the closing mutation carries the result"
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("checks")).unwrap(),
        "checked\n"
    );
}

fn plan(
    workspace: &Workspace,
    registry: &crate::tools::integrations::ext::Registry,
    calls: &[ToolCall],
) -> Plan {
    plan_wave(
        calls,
        WaveScope {
            workspace,
            mode: crate::config::types::EditMode::default(),
            registry,
            hooks: &[],
            limit: 8,
        },
        |call| Ok(call.clone()),
    )
}

#[test]
fn bookkeeping_joins_a_wave_and_verification_closes_it() {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(root.path()).unwrap();
    let registry = crate::tools::integrations::ext::Registry::new();
    let mut todo = call("todo", "unused");
    todo.arguments = json!({"op":"view"});
    let calls = [call("write", "a"), todo, call("write", "b")];
    let parent = plan(&workspace, &registry, &calls);
    assert_eq!(parent.calls.len(), 3);
    assert!(parent.dispatchable() && parent.writes());

    let mut verified = call("write", "a");
    verified.arguments["verify"] = json!(["candidate"]);
    let calls = [call("write", "b"), verified, call("write", "c")];
    let parent = plan(&workspace, &registry, &calls);
    assert_eq!((parent.calls.len(), parent.barrier), (2, "verification"));
}

#[test]
fn effect_free_external_reads_form_a_wave_but_pure_read_groups_do_not() {
    let root = tempfile::tempdir().unwrap();
    for file in ["a", "b"] {
        std::fs::write(root.path().join(file), "source").unwrap();
    }
    let workspace = Workspace::new(root.path()).unwrap();
    let mut registry = crate::tools::integrations::ext::Registry::new();
    for tool in crate::tools::net::web::tools(&Config::default()) {
        registry.try_register(tool).unwrap();
    }
    let fetch = |url: &str| ToolCall {
        id: url.into(),
        name: "web_fetch".into(),
        arguments: json!({"url":url}),
        malformed_arguments: false,
    };
    let fetches = plan(
        &workspace,
        &registry,
        &[
            fetch("https://a.example"),
            fetch("https://b.example"),
            call("read", "a"),
        ],
    );
    assert_eq!(fetches.calls.len(), 3);
    assert!(fetches.external() && !fetches.writes() && fetches.dispatchable());
    let reads = plan(
        &workspace,
        &registry,
        &[call("read", "a"), call("read", "b")],
    );
    assert_eq!(reads.calls.len(), 2);
    assert!(
        !reads.dispatchable(),
        "pure reads keep the parallel-read path"
    );
}

#[test]
fn read_only_shell_commands_and_vcs_reads_join_waves_by_footprint() {
    let root = tempfile::tempdir().unwrap();
    for file in ["a", "b"] {
        std::fs::write(root.path().join(file), "source").unwrap();
    }
    let workspace = Workspace::new(root.path()).unwrap();
    let mut registry = crate::tools::integrations::ext::Registry::new();
    for tool in crate::tools::vcs::git::tools(&Config::default()) {
        registry.register_native(tool);
    }
    let tool = |name: &str, arguments: Value| ToolCall {
        id: name.into(),
        name: name.into(),
        arguments,
        malformed_arguments: false,
    };
    let mut todo = call("todo", "unused");
    todo.arguments = json!({"op":"view"});
    let shell = tool("bash", json!({"command":"ls"}));
    let log = tool("git", json!({"action":"log","vcs":"git"}));

    // Read-only shell commands read every root: they join reads and bookkeeping…
    let reads = plan(
        &workspace,
        &registry,
        &[
            todo.clone(),
            shell.clone(),
            call("read", "a"),
            shell.clone(),
        ],
    );
    assert_eq!(reads.calls.len(), 4);
    assert!(reads.dispatchable() && !reads.writes());
    // …but never run beside a write, in either order.
    for calls in [
        [call("write", "a"), shell.clone()],
        [shell.clone(), call("write", "b")],
    ] {
        let wave = plan(&workspace, &registry, &calls);
        assert_eq!((wave.calls.len(), wave.barrier), (1, "resource_conflict"));
    }
    for args in [
        json!({"command":"rm a"}),
        json!({"command":"ls","session":"s"}),
        json!({"command":"ls","pty":true}),
        json!({"command":"ls","background":true}),
    ] {
        let wave = plan(
            &workspace,
            &registry,
            &[call("write", "a"), tool("bash", args.clone())],
        );
        assert_eq!(
            (wave.calls.len(), wave.barrier),
            (1, "unknown_resources"),
            "{args}"
        );
    }

    // Object-database reads touch no source file, so they run beside writes.
    let wave = plan(
        &workspace,
        &registry,
        &[call("write", "a"), log, call("write", "b")],
    );
    assert_eq!(wave.calls.len(), 3);
    assert!(wave.dispatchable() && wave.external());
    let status = tool("git", json!({"action":"status","vcs":"git"}));
    let wave = plan(&workspace, &registry, &[call("write", "a"), status]);
    assert_eq!((wave.calls.len(), wave.barrier), (1, "resource_conflict"));
}

/// An approval-gated, workspace-inert tool: both calls must be in flight at once to succeed.
struct Rendezvous {
    name: &'static str,
    arrived: Arc<(std::sync::Mutex<usize>, std::sync::Condvar)>,
}
impl crate::tools::integrations::ext::Tool for Rendezvous {
    fn name(&self) -> &str {
        self.name
    }
    fn schema(&self) -> Value {
        json!({"type":"function","function":{"name":self.name,"parameters":{"type":"object","properties":{"url":{"type":"string"}}}}})
    }
    fn needs_approval(&self, _: &Value) -> bool {
        true
    }
    fn may_modify_workspace(&self, _: &Value) -> bool {
        false
    }
    fn concurrency(&self, _: &Value) -> crate::tools::integrations::ext::Concurrency {
        crate::tools::integrations::ext::Concurrency::Shared
    }
    fn resources(
        &self,
        _: &Workspace,
        _: &Value,
    ) -> Option<crate::tools::surface::resources::Access> {
        Some(Default::default())
    }
    fn call(&self, _: &crate::tools::integrations::ext::ToolContext, _: &Value) -> ToolOutput {
        let (count, ready) = &*self.arrived;
        let mut arrived = count.lock().unwrap();
        *arrived += 1;
        ready.notify_all();
        let (arrived, timeout) = ready
            .wait_timeout_while(arrived, Duration::from_secs(5), |arrived| *arrived < 2)
            .unwrap();
        if timeout.timed_out() {
            ToolOutput::err(format!("ran alone ({} arrived)", *arrived))
        } else {
            ToolOutput::ok("fetched".into())
        }
    }
}

#[derive(Default)]
struct Approvals(Vec<String>);
impl Ui for Approvals {
    fn approve(&mut self, tool: &str, _summary: &str) -> crate::agent::ui::surface::Decision {
        self.0.push(tool.to_owned());
        if matches!(tool, "fetch_denied" | "bash") {
            crate::agent::ui::surface::Decision::Deny
        } else {
            crate::agent::ui::surface::Decision::Allow
        }
    }
}

#[test]
fn authorized_external_reads_run_together_and_a_denied_one_never_starts() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = agent(&config, root.path());
    agent.hermetic = false;
    agent.set_approval(crate::config::types::Approval::Ask);
    let arrived = Arc::new((std::sync::Mutex::new(0), std::sync::Condvar::new()));
    for name in ["fetch_ok", "fetch_denied"] {
        agent
            .ext
            .try_register(Arc::new(Rendezvous {
                name,
                arrived: arrived.clone(),
            }))
            .unwrap();
    }
    let fetch = |id: &str, name: &str| ToolCall {
        id: id.into(),
        name: name.into(),
        arguments: json!({"url":"https://example.test"}),
        malformed_arguments: false,
    };
    let calls = [
        fetch("first", "fetch_ok"),
        fetch("denied", "fetch_denied"),
        fetch("second", "fetch_ok"),
    ];
    let plan = agent.dependency_wave(&calls);
    assert_eq!(plan.calls.len(), 3);
    assert!(plan.dispatchable() && plan.external());
    let mut ui = Approvals::default();
    let results = agent.dispatch_dependency_wave(&mut backend(), &calls, &mut ui, None);
    assert_eq!(
        ui.0,
        ["fetch_ok", "fetch_denied", "fetch_ok"],
        "serial, model-order approval"
    );
    assert_eq!(results[0].0.text, "fetched");
    assert_eq!(results[2].0.text, "fetched");
    assert!(results[1].0.is_error);
    assert_eq!(
        results[1].0.execution.status,
        Some(tools::ToolStatus::Blocked)
    );
    assert_eq!(*arrived.0.lock().unwrap(), 2, "the denied call never ran");
}

#[test]
fn gated_shell_reads_select_an_authorized_wave_and_declines_stay_blocked() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a"), "source").unwrap();
    let config = Config::default();
    let mut agent = agent(&config, root.path());
    agent.hermetic = false;
    agent.set_approval(crate::config::types::Approval::Ask);
    let shell = |cmd: &str| ToolCall {
        id: "shell".into(),
        name: "bash".into(),
        arguments: json!({"command":cmd}),
        malformed_arguments: false,
    };
    let mut read = call("read", "a");
    read.arguments = json!({"path":"a"});
    let fast = agent.dependency_wave(&[shell("cat a"), read.clone()]);
    assert_eq!(fast.calls.len(), 2);
    assert!(
        !fast.dispatchable(),
        "ordinary shared reads keep their path"
    );

    let calls = [shell("cat a | head -1"), read];
    let parent = agent.dependency_wave(&calls);
    assert!(parent.dispatchable());
    let mut ui = Approvals::default();
    let results = agent.dispatch_dependency_wave(&mut backend(), &parent.calls, &mut ui, None);
    assert_eq!(ui.0, ["bash"]);
    assert_eq!(
        results[0].0.execution.status,
        Some(tools::ToolStatus::Blocked)
    );
    assert!(!results[1].0.is_error, "{}", results[1].0.text);
    assert!(results[1].0.text.contains("source"));
}

#[test]
fn literal_inspections_read_only_the_files_they_name() {
    let root = tempfile::tempdir().unwrap();
    for file in ["a", "b", "-x"] {
        std::fs::write(root.path().join(file), "source").unwrap();
    }
    std::fs::create_dir(root.path().join("sub")).unwrap();
    std::fs::write(root.path().join("sub/c.txt"), "source").unwrap();
    let workspace = Workspace::new(root.path()).unwrap();
    let registry = crate::tools::integrations::ext::Registry::new();
    // (shell arguments, the file a sibling write targets, whether the two may share a wave).
    // Anything not provably a literal inspection keeps the broad read and joins nothing.
    let rows: Vec<(Value, &str, bool)> = vec![
        (json!({"command":"cat a"}), "b", true),
        (json!({"command":"wc -l a"}), "b", true),
        (json!({"command":"head -n 5 a"}), "b", true),
        (json!({"command":"tail -c 3 a"}), "b", true),
        (json!({"command":"stat -c %s a"}), "b", true),
        (json!({"command":"cat -- a"}), "b", true),
        (json!({"command":"cat c.txt", "cwd":"sub"}), "b", true),
        (json!({"command":"cat a"}), "a", false),
        (json!({"command":"cat a b"}), "b", false),
        (json!({"command":"wc -l a"}), "a", false),
        // After `--`, a leading dash names an operand, not an option.
        (json!({"command":"cat -- a -x"}), "-x", false),
        (
            json!({"command":"cat c.txt", "cwd":"sub"}),
            "sub/c.txt",
            false,
        ),
        (json!({"command":"cat a | wc -l"}), "b", false),
        (json!({"command":"cat a*"}), "b", false),
        (json!({"command":"cat -"}), "b", false),
        (json!({"command":"wc --files0-from=a"}), "b", false),
        (json!({"command":"cat missing.txt"}), "b", false),
        (json!({"command":"cat ../a"}), "b", false),
        (json!({"command":"cat $HOME"}), "b", false),
        (json!({"command":"cat @f1"}), "b", false),
        // GNU `stat -f` is --file-system, a boolean flag: its operand is still a file. BSD `-f` takes
        // a format instead, which then reads as an unresolved path and falls back to the broad read.
        (json!({"command":"stat -f a"}), "a", false),
        (json!({"command":"stat -f a"}), "b", true),
        (json!({"command":"stat -f %z a"}), "b", false),
        (json!({"command":"cat sub"}), "sub/c.txt", false),
        // Valued long options read their value as the option's argument, not as an operand.
        (json!({"command":"tail --lines 2 a"}), "b", true),
        (json!({"command":"head --lines 2 a"}), "b", true),
        (json!({"command":"head --lines=2 a"}), "b", true),
        (json!({"command":"head -n -5 a"}), "b", true),
        (json!({"command":"head -n a"}), "b", false),
        (json!({"command":"stat --format %s a"}), "b", true),
        (json!({"command":"stat --format=%s a"}), "b", true),
        (json!({"command":"stat --file-system a"}), "b", true),
        (json!({"command":"stat --file-system a"}), "a", false),
        (json!({"command":"cat --number a"}), "b", true),
        (json!({"command":"wc --lines a"}), "b", true),
        (json!({"command":"cat -- -x a"}), "b", true),
        (json!({"command":"cat -- -x a"}), "-x", false),
        // Unknown, abbreviated, bundled or `=`-suffixed options may take a file operand: broad read.
        (json!({"command":"wc --future-option=a b"}), "b", false),
        (json!({"command":"head --unknown a"}), "b", false),
        (json!({"command":"head --lin 2 a"}), "b", false),
        (json!({"command":"head --quiet=1 a"}), "b", false),
        (json!({"command":"head -n5 a"}), "b", false),
        (json!({"command":"cat -nA a"}), "b", false),
        (json!({"command":"cat -x a"}), "b", false),
        (json!({"command":"tail --follow=name a"}), "b", false),
        (json!({"command":"wc --total auto a"}), "b", false),
        // `grep`: the first operand is the pattern unless `-e` gives it; patterns may hold any byte.
        (json!({"command":"grep foo a"}), "b", true),
        (json!({"command":"grep foo a"}), "a", false),
        (json!({"command":"grep 'a*' b"}), "a", true),
        (json!({"command":"grep -n -e foo a"}), "b", true),
        (json!({"command":"grep -e foo a"}), "a", false),
        (json!({"command":"grep --regexp=foo a b"}), "b", false),
        (json!({"command":"grep -r foo sub"}), "b", true),
        (json!({"command":"grep -r foo sub"}), "sub/c.txt", false),
        (
            json!({"command":"grep -r --include='*.txt' foo sub"}),
            "b",
            true,
        ),
        (json!({"command":"grep -m 1 foo a"}), "b", true),
        (json!({"command":"grep foo"}), "b", false),
        (json!({"command":"grep -e foo"}), "b", false),
        (json!({"command":"grep -rn foo sub"}), "b", false),
        (json!({"command":"grep -f a b"}), "a", false),
        (json!({"command":"grep -f a b"}), "b", false),
        (json!({"command":"grep -R foo sub"}), "b", false),
        (json!({"command":"grep -C 3 foo a"}), "b", false),
        // `ls` reads the directories and files it names; with none it lists the working directory.
        (json!({"command":"ls -l sub"}), "b", true),
        (json!({"command":"ls -R sub"}), "sub/c.txt", false),
        (json!({"command":"ls"}), "b", false),
        (json!({"command":"ls -L sub"}), "b", false),
        // `find` reads only its starting points when the expression just filters and prints.
        (json!({"command":"find sub -name '*.txt'"}), "b", true),
        (json!({"command":"find sub -type f -print"}), "b", true),
        (json!({"command":"find sub ! -name x"}), "b", true),
        (
            json!({"command":"find sub -name '*.txt'"}),
            "sub/c.txt",
            false,
        ),
        (json!({"command":"find . -name x"}), "b", false),
        (json!({"command":"find -name x"}), "b", false),
        (json!({"command":"find sub -newer a"}), "b", false),
        (json!({"command":"find -L sub"}), "b", false),
        (json!({"command":"find sub -name"}), "b", false),
        (json!({"command":"find sub -exec cat {} +"}), "b", false),
        // One plain command only: a newline, `;`, `&&`, `&` or a trailing newline is a second
        // command or an operator, never a word that a literal read can absorb.
        (json!({"command":"cat a\nwc b"}), "b", false),
        (json!({"command":"cat a; wc b"}), "b", false),
        (json!({"command":"cat a && wc b"}), "b", false),
        (json!({"command":"cat a &"}), "b", false),
        (json!({"command":"cat a\n"}), "b", false),
    ];
    for (arguments, target, joins) in rows {
        let shell = ToolCall {
            id: "shell".into(),
            name: "bash".into(),
            arguments: arguments.clone(),
            malformed_arguments: false,
        };
        let wave = plan(&workspace, &registry, &[call("write", target), shell]);
        assert_eq!(
            wave.calls.len() == 2,
            joins,
            "{arguments} beside a write to {target}"
        );
    }
    #[cfg(unix)]
    {
        // A symlink, or a second hard link to a file, can name bytes outside the operand.
        std::os::unix::fs::symlink("a", root.path().join("link")).unwrap();
        std::fs::hard_link(root.path().join("a"), root.path().join("twin")).unwrap();
        for command in ["cat link", "cat twin"] {
            let shell = ToolCall {
                id: "shell".into(),
                name: "bash".into(),
                arguments: json!({ "command": command }),
                malformed_arguments: false,
            };
            let wave = plan(&workspace, &registry, &[call("write", "b"), shell]);
            assert_eq!(wave.calls.len(), 1, "{command} keeps the broad read");
        }
    }
    #[cfg(unix)]
    {
        // A `cwd` must be a plain directory: a symlink, a file, a missing path, a parent escape or
        // an absolute path outside the workspace keeps the broad read.
        std::os::unix::fs::symlink("sub", root.path().join("subl")).unwrap();
        for arguments in [
            json!({"command":"cat c.txt","cwd":"subl"}),
            json!({"command":"cat c.txt","cwd":"a"}),
            json!({"command":"cat c.txt","cwd":"missing"}),
            json!({"command":"cat c.txt","cwd":"../"}),
            json!({"command":"cat c.txt","cwd":"/"}),
        ] {
            let shell = ToolCall {
                id: "shell".into(),
                name: "bash".into(),
                arguments: arguments.clone(),
                malformed_arguments: false,
            };
            let wave = plan(&workspace, &registry, &[call("write", "b"), shell]);
            assert_eq!(wave.calls.len(), 1, "{arguments} keeps the broad read");
        }
    }
}

#[test]
fn read_only_shell_batches_join_waves_without_changing_approval() {
    let root = tempfile::tempdir().unwrap();
    for file in ["a", "b"] {
        std::fs::write(root.path().join(file), "source").unwrap();
    }
    let workspace = Workspace::new(root.path()).unwrap();
    let registry = crate::tools::integrations::ext::Registry::new();
    let shell = |arguments: Value| ToolCall {
        id: "shell".into(),
        name: "bash".into(),
        arguments,
        malformed_arguments: false,
    };
    let read = |path: &str| ToolCall {
        id: path.into(),
        name: "read".into(),
        arguments: json!({ "path": path }),
        malformed_arguments: false,
    };
    // Writes nothing, but is not an approval-free plain inspection: it still asks, then runs
    // beside reads. It reads every root, so it never runs beside a write.
    for command in [
        "git status",
        "git status --porcelain",
        "git diff --stat",
        "git diff HEAD -- src",
        "git grep -n foo",
        "git rev-list --count HEAD",
        "rg -n foo src | head -20",
        "df -h .",
        "du -sh target",
        "jq .name a",
        "diff a b",
        "ls -la; git log --oneline | head -3",
    ] {
        let arguments = json!({ "command": command });
        assert!(
            !crate::agent::safety::approval::is_read_only(&registry, "bash", &arguments),
            "{command} keeps its approval"
        );
        let wave = plan(
            &workspace,
            &registry,
            &[read("a"), shell(arguments.clone()), read("b")],
        );
        assert_eq!(wave.calls.len(), 3, "{command} joins reads");
        let wave = plan(
            &workspace,
            &registry,
            &[call("write", "b"), shell(arguments)],
        );
        assert_eq!(wave.calls.len(), 1, "{command} reads every root");
    }
    // Builds, tests, writers, redirection, external programs and stateful forms stay barriers.
    for arguments in [
        json!({"command":"cargo test"}),
        json!({"command":"make lint"}),
        json!({"command":"cargo fmt && git diff"}),
        json!({"command":"rg --pre cat foo"}),
        json!({"command":"rg --pre=cat foo"}),
        json!({"command":"git diff --ext-diff"}),
        json!({"command":"git diff --output=x"}),
        json!({"command":"git grep -O foo"}),
        json!({"command":"git grep --open-files-in-pager foo"}),
        json!({"command":"git -c diff.external=x diff"}),
        json!({"command":"git branch new"}),
        json!({"command":"rg foo > out"}),
        json!({"command":"du -sh target | tee out"}),
        json!({"command":"git status","background":true}),
        json!({"command":"git status","pty":true}),
        json!({"command":"git status","session":"s"}),
    ] {
        let wave = plan(
            &workspace,
            &registry,
            &[read("a"), shell(arguments.clone())],
        );
        assert_eq!(wave.calls.len(), 1, "{arguments} stays a barrier");
        assert_eq!(wave.barrier, "unknown_resources", "{arguments}");
        assert_eq!(wave.barrier_tool.as_deref(), Some("bash"), "{arguments}");
    }
}
