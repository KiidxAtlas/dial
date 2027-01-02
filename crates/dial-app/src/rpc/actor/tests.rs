use super::*;
use std::cell::RefCell;

#[test]
fn panics_reply_to_pending_request_then_fatal_and_stop() {
    for id in [None, Some(json!(17)), Some(json!("request"))] {
        let events = RefCell::new(Vec::new());
        let outcome = run_boundary(
            |pending| {
                *pending = id.clone();
                panic!("private panic payload");
            },
            |id, result| {
                let error = result.unwrap_err();
                assert_eq!(
                    error.downcast_ref::<RequestError>().unwrap().code,
                    ErrorCode::InternalError
                );
                events
                    .borrow_mut()
                    .push(json!({"reply":id,"error":error.to_string()}));
            },
            |message| events.borrow_mut().push(json!({"fatal":message})),
        );
        assert!(outcome.is_err());
        let events = events.into_inner();
        assert_eq!(events.len(), if id.is_some() { 2 } else { 1 });
        if let Some(id) = id {
            assert_eq!(events[0]["reply"], id);
        }
        assert!(events.last().unwrap()["fatal"].is_string());
        assert!(
            !events
                .iter()
                .any(|event| event.to_string().contains("private panic payload"))
        );
    }
}

#[test]
fn normal_actor_failure_emits_fatal_without_duplicate_request_reply() {
    let events = RefCell::new(Vec::new());
    let outcome = run_boundary(
        |_| anyhow::bail!("initialization failed"),
        |_, _| panic!("normal errors already have request replies"),
        |message| events.borrow_mut().push(message.to_owned()),
    );
    assert!(outcome.is_err());
    assert_eq!(*events.borrow(), ["initialization failed"]);
    assert!(
        run_boundary(
            |_| Ok(()),
            |_, _| panic!("unexpected reply"),
            |_| panic!("unexpected fatal")
        )
        .is_ok()
    );
}

/// Capture typed events through the same UI and wire serializer used by the actor.
pub(in crate::rpc) fn typed_ui_events() -> Vec<Value> {
    let (writer, reader) = crate::output::StdoutWriter::memory_only(8192);
    with_runtime(
        |_| {},
        |runtime| {
            let ui = &mut runtime.ui;
            ui.out.writer = writer;
            ui.compacting(true);
            ui.background_compacting(false);
            ui.context_usage(12, true);
            let reply = crate::llm::Reply {
                first_output: Some(std::time::Duration::from_millis(200)),
                load_secs: Some(0.1),
                prefill_tokens_per_second: Some(500.0),
                decode_tokens_per_second: Some(40.0),
                ..Default::default()
            };
            ui.usage_with_timing(Some(10), Some(12), 0.5, reply.inference_timing());
            ui.efficiency(&json!({}));
            ui.result_review(&json!({"status":"no_error_found"}));
            ui.session_review("fixture", &json!({}));
            ui.check_passed_with_delivery(&|| 2);
        },
    );
    (0..8)
        .map(|_| {
            let frame = reader.recv_timeout(std::time::Duration::ZERO).unwrap();
            serde_json::from_slice(&frame).unwrap()
        })
        .collect()
}

#[test]
fn session_tree_comparison_preserves_live_plan_until_answer_navigation() {
    with_runtime(
        |_| {},
        |runtime| {
            let agent = &mut runtime.agent;
            let session = agent.session_mut();
            let prompt = session
                .append(json!({"role":"user","content":"first"}))
                .unwrap();
            let answer = session
                .append(json!({"role":"assistant","content":"done"}))
                .unwrap();
            session
                .append(json!({"role":"user","content":"second"}))
                .unwrap();
            agent.restore_plan_carry((Some("second plan".into()), None));
            let result =
                crate::rpc::tree::tree(agent, &json!({"compare_entry_id":prompt})).unwrap();
            assert_eq!(result["comparison"]["answer"]["entry_id"], answer);
            assert_eq!(agent.plan_carry().0.as_deref(), Some("second plan"));
            let moved = crate::rpc::tree::navigate(agent, &json!({"entry_id":answer})).unwrap();
            assert_eq!(moved["moved"], true);
            assert!(moved["prefill"].is_null());
            assert_eq!(agent.plan_carry(), (None, None));
        },
    );
}

pub(super) fn with_runtime(
    configure: impl FnOnce(&mut Config),
    f: impl FnOnce(&mut ActorRuntime<'_>),
) {
    with_runtime_at("http://127.0.0.1:9/v1", configure, f);
}

fn with_runtime_at(
    url: &str,
    configure: impl FnOnce(&mut Config),
    f: impl FnOnce(&mut ActorRuntime<'_>),
) {
    // Actor prompt routing consults the process-wide room. Keep fixture sessions isolated from
    // collaboration's guest/host fixtures, including the guest retry admission regression.
    let _room = collaboration::TEST_ROOM.lock().unwrap();
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_path_buf()).unwrap();
    let mut config = Config {
        state_dir: layout.state_dir.clone(),
        model: "test".into(),
        use_case: "coding".into(),
        compute_locks: false,
        ..Config::default()
    };
    config.codebase.enabled = false;
    config.memory.backend = crate::config::memory_backend::MemoryBackendId::Off;
    config.improve.enabled = false;
    configure(&mut config);
    let (store, _) = serving_setup(&config).unwrap();
    let backend = crate::llm::provider::Backend::new(
        crate::llm::provider::ProviderKind::Endpoint {
            base_url: url.into(),
            model: "test".into(),
            api_key: None,
        },
        std::path::PathBuf::new(),
        5,
    );
    let flag = Arc::new(AtomicBool::new(false));
    let agent = Agent::interactive(
        &config,
        backend,
        layout.clone(),
        Session::create(
            &layout,
            SessionMeta {
                model: "test".into(),
            },
        )
        .unwrap(),
        None,
        store.as_ref(),
        flag.clone(),
    )
    .unwrap();
    let out = Sender {
        output: Arc::new(Mutex::new(Output {
            acp: None,
            protocol: DEFAULT_PROTOCOL_VERSION,
            interactive: false,
            draft_review: false,
            tree_events: true,
            envelope: Envelope::default(),
        })),
        writer: crate::output::StdoutWriter::new().unwrap(),
        failed: Arc::new(AtomicBool::new(false)),
        failure: Arc::new(OnceLock::new()),
    };
    let (_, approvals) = mpsc::channel();
    let (_, questions) = mpsc::channel();
    let (_, rx) = mpsc::channel();
    let active = Arc::new(AtomicBool::new(false));
    let ui = RpcUi {
        unattended: false,
        voice_stream: None,
        live_feed: None,
        policy_history: None,
        out: out.clone(),
        approvals,
        pending_approval: Arc::new(Mutex::new(None)),
        question_answers: questions,
        pending_question: Arc::new(Mutex::new(None)),
        interrupt: flag.clone(),
        input_disconnected: Arc::new(AtomicBool::new(false)),
        steering: Default::default(),
        query_cache: Default::default(),
        active: active.clone(),
        prompt_queued: Arc::new(AtomicBool::new(false)),
        next: 0,
        node_cursors: Default::default(),
        node_revisions: Default::default(),
        node_meta: Default::default(),
        requests_done: Default::default(),
        projection_dirty: false,
        tree: None,
    };
    let mut runtime = ActorRuntime {
        task_context: Default::default(),
        resuming: None,
        rule_review: Default::default(),
        print: None,
        steering_cleanup: SteeringCleanup::new(&ui),
        parked: Default::default(),
        ui,
        agent,
        compute: None,
        layout: &layout,
        config: &config,
        scan: Default::default(),
        overlay: &toml::Table::new(),
        acp: true,
        rx,
        worker_out: &out,
        flag,
        active,
        worker_closing: Arc::new(AtomicBool::new(false)),
        worker_prompt_queued: Arc::new(AtomicBool::new(false)),
        worker_host: Default::default(),
        worker_uris: Default::default(),
        worker_query_cache: Default::default(),
        worker_live: Default::default(),
        projected_messages: 0,
        projected_at: Instant::now(),
        recovery_reply: None,
        current: true,
        peers: Default::default(),
        sides: Default::default(),
    };
    // Exercise runtime unwinding without poisoning the process-wide fixture isolation lock.
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        f(&mut runtime);
    }));
    drop(_room);
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

#[test]
fn acp_contended_resume_refuses_without_creating_a_sibling() {
    with_runtime(
        |_| {},
        |runtime| {
            let held = Session::create(
                runtime.layout,
                SessionMeta {
                    model: "test".into(),
                },
            )
            .unwrap();
            let before = Session::find_prefix(runtime.layout, "").unwrap().len();
            let active = runtime.agent.session().id().to_owned();
            let result = runtime.resume(&json!({"session_id":held.id()}));
            assert!(
                result.is_err(),
                "ACP must preserve the requested session identity"
            );
            assert_eq!(runtime.agent.session().id(), active);
            assert_eq!(
                Session::find_prefix(runtime.layout, "").unwrap().len(),
                before
            );
        },
    );
}

#[test]
fn native_session_switches_reseed_live_interactions() {
    for method in ["new", "resume", "fork"] {
        with_runtime(
            |_| {},
            |runtime| {
                runtime.acp = false;
                runtime
                    .worker_out
                    .emit(json!({"event":"todo","tasks":[{"id":"old"}]}));
                match method {
                    "new" => {
                        runtime.new_session(&json!({})).unwrap();
                    }
                    "resume" => {
                        let session = Session::create(
                            runtime.layout,
                            SessionMeta {
                                model: "test".into(),
                            },
                        )
                        .unwrap();
                        let id = session.id().to_owned();
                        drop(session);
                        runtime.resume(&json!({"session_id":id})).unwrap();
                    }
                    "fork" => {
                        runtime.fork_native(&json!({})).unwrap();
                    }
                    _ => unreachable!(),
                }
                let output = runtime.worker_out.output.lock().unwrap();
                let live = output
                    .envelope
                    .live
                    .snapshot(output.envelope.session_id.as_deref(), 0);
                assert_eq!(live["session_id"], runtime.agent.session().id(), "{method}");
                assert_eq!(
                    live["todo"],
                    json!(runtime.agent.todo().snapshot()),
                    "{method}"
                );
            },
        );
    }
}

#[test]
fn steering_admission_is_scoped_and_settlement_discards_unconsumed_input() {
    with_runtime(
        |_| {},
        |runtime| {
            // An administrative request may hold generic busy without owning a model turn.
            runtime.active.store(true, Ordering::SeqCst);
            assert!(
                runtime
                    .ui
                    .steering
                    .lock()
                    .unwrap()
                    .enqueue("not a turn", None)
                    .is_err()
            );
            let session = runtime.agent.session().id().to_owned();
            {
                let mut steering = runtime.ui.steering.lock().unwrap();
                steering.begin(&session, json!(1));
                assert!(steering.enqueue("wrong session", Some("other")).is_err());
                steering.enqueue("late input", Some(&session)).unwrap();
            }
            runtime.settle_request(&json!({"method":"send"}), &json!(1), Ok(json!({})));
            assert!(runtime.ui.take_steering().is_empty());
            assert!(
                runtime
                    .ui
                    .steering
                    .lock()
                    .unwrap()
                    .enqueue("after turn", None)
                    .is_err()
            );
            runtime
                .ui
                .steering
                .lock()
                .unwrap()
                .begin("next-session", json!(2));
            assert!(runtime.ui.take_steering().is_empty());
        },
    );
}

#[test]
fn a_background_request_needs_its_turn_is_taken_once_and_ends_with_the_turn() {
    let mut steering = Steering::default();
    assert!(steering.request_background(None).is_err(), "no turn");
    steering.begin("session", json!(1));
    assert!(steering.request_background(Some("other")).is_err());
    assert!(!steering.background);
    steering.request_background(Some("session")).unwrap();
    assert!(steering.background);
    assert!(steering.take().is_empty(), "no message is queued");
    steering.end();
    assert!(
        !steering.background,
        "a request never reaches the next turn"
    );
}

#[test]
fn panic_after_steering_begin_closes_admission_and_discards_pending_input() {
    let retained = RefCell::new(None);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_runtime(
            |_| {},
            |runtime| {
                let steering = runtime.ui.steering.clone();
                {
                    let mut state = steering.lock().unwrap();
                    state.begin(runtime.agent.session().id(), json!(1));
                    state.enqueue("pending input", None).unwrap();
                }
                let seq = runtime.worker_out.output.lock().unwrap().envelope.seq;
                *retained.borrow_mut() = Some((steering, runtime.worker_out.clone(), seq));
                panic!("panic after turn admission");
            },
        );
    }));
    assert!(outcome.is_err());
    let (steering, out, seq) = retained.into_inner().unwrap();
    assert_eq!(
        out.output.lock().unwrap().envelope.seq,
        seq + 1,
        "usable transport must publish the unconsumed-input notice"
    );
    let mut state = steering
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    assert!(
        state.pending.is_empty(),
        "pending steering must be settled during unwind"
    );
    assert!(state.enqueue("after panic", None).is_err());
}

#[test]
fn serving_setup_never_initializes_learning_when_disabled_and_honors_enabled_pin() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config {
        model: "original-model".into(),
        use_case: "coding".into(),
        state_dir: dir.path().join("learning"),
        ..Config::default()
    };
    config.improve.enabled = false;
    let (store, serving) = serving_setup(&config).unwrap();
    assert!(store.is_none());
    assert_eq!(serving.model, config.model);
    assert!(!config.state_dir.exists());

    config.improve.enabled = true;
    let (store, _) = serving_setup(&config).unwrap();
    store
        .unwrap()
        .set_meta(
            "serving_capabilities",
            &json!({"resolved_model":"pinned-model"}).to_string(),
        )
        .unwrap();
    let (store, serving) = serving_setup(&config).unwrap();
    assert!(store.is_some());
    assert_eq!(serving.model, "pinned-model");
    assert_eq!(config.model, "original-model");

    config.improve.enabled = false;
    let (store, serving) = serving_setup(&config).unwrap();
    assert!(store.is_none());
    assert_eq!(serving.model, "original-model");
}

#[test]
fn rpc_runtime_adopts_an_admitted_candidate_at_next_turn_without_rebuild() {
    with_runtime(
        |config| config.improve.enabled = true,
        |runtime| {
            let baseline = runtime.agent.version().clone();
            assert_ne!(baseline.id, 0);
            let store = crate::storage::store::Store::open(
                &runtime.config.state_dir,
                &runtime.config.model,
                &runtime.config.use_case,
                &runtime.config.harness,
            )
            .unwrap();
            let mut harness = baseline.harness.clone();
            harness
                .system_prompt
                .push_str("\nAccepted runtime regression marker.");
            let candidate = store
                .candidate(baseline.id, "harness", &harness, None)
                .unwrap();
            store
                .admit(&crate::config::types::Admission {
                    candidate: candidate.id,
                    baseline: baseline.id,
                    passed: true,
                    reason: "measured regression fixture".into(),
                    scores: [("primary", true), ("guard", false)]
                        .into_iter()
                        .map(|(name, primary)| crate::config::types::SuiteScore {
                            name: name.into(),
                            primary,
                            baseline: 50.0,
                            candidate: 60.0,
                            cases: 10,
                            candidate_only: 0,
                            baseline_only: 0,
                            tier: None,
                        })
                        .collect(),
                })
                .unwrap();
            assert_eq!(runtime.agent.version().id, baseline.id);
            // Admission runs before the interrupted model loop, so no provider or real model is
            // needed to observe the same between-turn refresh used by RPC prompts.
            runtime.flag.store(true, Ordering::SeqCst);
            runtime
                .agent
                .turn_preserving_interrupt("observe admitted version", &mut runtime.ui)
                .unwrap();
            assert_eq!(runtime.agent.version().id, candidate.id);
            assert_eq!(
                runtime.agent.version().harness.system_prompt,
                harness.system_prompt
            );
        },
    );
}

#[test]
fn move_rebuild_publishes_destination_to_queries_and_controller_administration() {
    with_runtime(
        |_| {},
        |runtime| {
            let destination = tempfile::tempdir().unwrap();
            let initial = runtime.layout.clone();
            let model = initial.user_dir.join("move-test-model");
            std::fs::create_dir_all(&model).unwrap();
            std::fs::write(model.join("config.json"), "{}").unwrap();
            std::fs::write(model.join("model.safetensors"), "weights").unwrap();
            let mut config = runtime.config.clone();
            config.model = model.to_string_lossy().into_owned();
            config.compute_locks = true;
            let mut overlay = toml::Table::new();
            overlay.insert("model".into(), toml::Value::String(config.model.clone()));
            overlay.insert("compute_locks".into(), toml::Value::Boolean(true));
            overlay.insert(
                "memory".into(),
                toml::Value::Table(toml::Table::from_iter([(
                    "backend".into(),
                    toml::Value::String("off".into()),
                )])),
            );
            overlay.insert(
                "codebase".into(),
                toml::Value::Table(toml::Table::from_iter([(
                    "enabled".into(),
                    toml::Value::Boolean(false),
                )])),
            );
            let published_config = Arc::new(std::sync::RwLock::new(config.clone()));
            let published_layout = Arc::new(std::sync::RwLock::new(initial.clone()));
            let admin = Admin {
                layout: published_layout.clone(),
                config: published_config.clone(),
                scan: Default::default(),
                overlay: overlay.clone(),
            };
            let (requests, rx) = mpsc::channel();
            // Admission precedes branch range validation, so this acquires the initial lease
            // without running inference. The move must reattribute that retained lease.
            requests
                .send(json!({"id":"admit","method":"branch_session","params":{
                    "turns":0,"confirm":true,
                }}))
                .unwrap();
            requests
                .send(json!({"id":"move","method":"move_session","params":{
                    "path":destination.path(),"confirm":true,
                }}))
                .unwrap();
            drop(requests);
            let (_, approval_rx) = mpsc::channel();
            let (_, question_rx) = mpsc::channel();
            let (control_tx, _) = mpsc::sync_channel(4);
            let actor = Actor {
                initial_session: None,
                print: None,
                max_request: MAX_REQUEST,
                layout: initial.clone(),
                config,
                overlay,
                acp: false,
                launch: Default::default(),
                rx,
                approval_rx,
                question_rx,
                control_tx,
                worker_out: runtime.worker_out.clone(),
                flag: runtime.flag.clone(),
                wrap_up: Default::default(),
                active: runtime.active.clone(),
                worker_closing: runtime.worker_closing.clone(),
                worker_prompt_queued: runtime.worker_prompt_queued.clone(),
                worker_pending: Default::default(),
                worker_host: runtime.worker_host.clone(),
                worker_uris: runtime.worker_uris.clone(),
                worker_questions: Default::default(),
                worker_disconnected: Default::default(),
                worker_query_cache: runtime.worker_query_cache.clone(),
                worker_live: runtime.worker_live.clone(),
                queue: Default::default(),
                worker_fs: Default::default(),
                admin_config: published_config.clone(),
                scan: admin.scan.clone(),
                admin_layout: published_layout.clone(),
                peers: runtime.peers.clone(),
                sides: runtime.sides.clone(),
            };
            actor.spawn().unwrap().join().unwrap().unwrap();
            let target = destination.path().canonicalize().unwrap();
            assert_eq!(admin.layout().project_root, target);
            let config = published_config.read().unwrap();
            assert_eq!(config.project_root, target);
            assert_eq!(config.state_dir, config.learning_dir(&admin.layout()));
            let owner: Value = serde_json::from_slice(
                &std::fs::read(initial.user_dir.join("compute-owner.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(owner["project"], json!(target));
            assert_eq!(owner["state"], json!(config.state_dir));
            assert_eq!(owner["model"], json!(config.model));
            drop(config);
            let projection = runtime.worker_query_cache.lock().unwrap();
            assert_eq!(projection.state["workspace"]["root"], json!(target));
            let session_id = projection.state["session_id"].as_str().unwrap();
            let listed = admin
                .handle(
                    "list_sessions",
                    &json!({"include_empty":true}),
                    Admin::current(&projection),
                )
                .unwrap();
            assert!(
                listed["sessions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["session_id"] == session_id)
            );
            assert!(
                !Session::list_by_activity(&initial, usize::MAX)
                    .unwrap()
                    .iter()
                    .any(|session| session.id == session_id)
            );
        },
    );
}

#[test]
fn fork_before_checks_scope_and_releases_only_the_new_writer() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let root = runtime.layout.project_root.clone();
            let source = runtime.agent.session().id().to_owned();
            let marker = root.join("marker");
            std::fs::write(&marker, "current workspace").unwrap();
            for message in [
                json!({"role":"user","content":"continue"}),
                json!({"role":"assistant","content":"middle"}),
                json!({"role":"user","content":[{"type":"text","text":"con"},{"type":"text","text":"tinue"}]}),
                json!({"role":"user","content":"later"}),
            ] {
                runtime.agent.session_mut().append(message).unwrap();
            }
            let path = runtime.agent.session().path().unwrap().to_owned();
            let bytes = std::fs::read(&path).unwrap();
            let valid = json!({"method":"fork_before","params":{
                "workspace_root": root, "session_id": source, "prompt":"continue", "occurrence":2, "matches":2,
            }});
            for (key, replacement, code) in [
                ("workspace_root", json!("/elsewhere"), ErrorCode::Conflict),
                ("session_id", json!(&source[..1]), ErrorCode::Conflict),
                ("matches", json!(3), ErrorCode::Conflict),
                ("occurrence", json!(0), ErrorCode::InvalidParams),
            ] {
                let mut request = valid.clone();
                request["params"][key] = replacement;
                let err = runtime.handle_request(&request).unwrap_err();
                assert_eq!(err.downcast_ref::<RequestError>().unwrap().code, code);
                assert_eq!(
                    Session::list_by_activity(runtime.layout, usize::MAX)
                        .unwrap()
                        .len(),
                    1
                );
            }
            let receipt = runtime.handle_request(&valid).unwrap();
            assert_eq!(receipt["forked_from"], source);
            let copy_id = receipt["session_id"].as_str().unwrap();
            assert_ne!(copy_id, source);
            let sessions = Session::list_by_activity(runtime.layout, usize::MAX).unwrap();
            assert_eq!(sessions.len(), 2);
            let info = sessions
                .into_iter()
                .find(|info| info.id == copy_id)
                .unwrap();
            let copy = Session::open_exact(runtime.layout, &info.path).unwrap();
            assert_eq!(
                copy.client_messages(),
                vec![
                    json!({"role":"user","content":"continue"}),
                    json!({"role":"assistant","content":"middle"}),
                ]
            );
            assert_eq!(runtime.agent.session().id(), source);
            assert!(Session::open_exact(runtime.layout, &path).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            assert_eq!(
                std::fs::read_to_string(marker).unwrap(),
                "current workspace"
            );
        },
    );
}

#[test]
fn fork_worktree_copies_the_conversation_but_only_committed_files() {
    use crate::tools::vcs::git;
    use std::fs;
    with_runtime(
        |config| config.worktree.clean_source = true,
        |runtime| {
            runtime.acp = false;
            let root = runtime.layout.project_root.clone();
            fs::write(root.join("tracked"), "base").unwrap();
            git::initialize_private_snapshot(&root).unwrap();
            // Isolate this fixture from global conversion drivers (e.g. Git LFS).
            // The real checkout refuses configured drivers, even for plain files.
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let args = git::filters_off_args(&root, &cancel).unwrap();
            for [_, setting] in args.as_chunks::<2>().0 {
                let (key, value) = setting.split_once('=').unwrap();
                git::run_checked(&root, &["config", "--local", key, value], true).unwrap();
            }
            #[cfg(unix)]
            {
                let hooks = root.join(".git/hooks");
                fs::create_dir_all(&hooks).unwrap();
                let hook = hooks.join("post-checkout");
                fs::write(&hook, "#!/bin/sh\ntouch hook-ran\nexit 1\n").unwrap();
                crate::platform::fs::set_mode(&hook, 0o755).unwrap();
            }
            fs::write(root.join("tracked"), "dirty").unwrap();
            fs::write(root.join("local"), "untracked").unwrap();
            let source = runtime.agent.session().id().to_owned();
            runtime
                .agent
                .session_mut()
                .append(json!({"role":"user","content":"try another way"}))
                .unwrap();
            let request = json!({"method":"fork_worktree","params":{
                "workspace_root":root,"session_id":source,"confirm":true,
            }});
            for (key, value, code) in [
                ("confirm", json!(false), ErrorCode::Refused),
                ("workspace_root", json!("/other"), ErrorCode::Conflict),
                ("session_id", json!("stale"), ErrorCode::Conflict),
            ] {
                let mut invalid = request.clone();
                invalid["params"][key] = value;
                let error = runtime.handle_request(&invalid).unwrap_err();
                assert_eq!(error.downcast_ref::<RequestError>().unwrap().code, code);
            }
            let extra = tempfile::tempdir().unwrap();
            runtime
                .agent
                .session_mut()
                .set_additional_dirs(&[extra.path().to_owned()])
                .unwrap();
            let error = runtime.handle_request(&request).unwrap_err();
            assert_eq!(
                error.downcast_ref::<RequestError>().unwrap().code,
                ErrorCode::Refused
            );
            runtime
                .agent
                .session_mut()
                .set_additional_dirs(&[])
                .unwrap();
            let driver = "filter.fixture.smudge";
            git::run_checked(&root, &["config", "--local", driver, "cat"], true).unwrap();
            let error = runtime.handle_request(&request).unwrap_err();
            assert!(error.to_string().contains("conversion filters"), "{error}");
            assert!(!error.to_string().contains("worktree fork incomplete"));
            git::run_checked(&root, &["config", "--local", driver, ""], true).unwrap();
            assert!(!root.join(".git/worktrees").exists());
            let reply = runtime.handle_request(&request).unwrap();
            let path = std::path::Path::new(reply["workspace_root"].as_str().unwrap());
            let layout = Layout::with_user_dir(path, runtime.layout.user_dir.clone()).unwrap();
            let file = Session::list_by_activity(&layout, 1)
                .unwrap()
                .pop()
                .unwrap();
            let copy = Session::open_exact(&layout, &file.path).unwrap();
            assert_eq!(copy.id(), reply["session_id"]);
            assert_ne!(copy.id(), source);
            assert_eq!(
                copy.client_messages(),
                runtime.agent.session().client_messages()
            );
            assert_eq!(runtime.agent.session().id(), source);
            assert_eq!(fs::read_to_string(path.join("tracked")).unwrap(), "base");
            assert!(!path.join("local").exists());
            assert!(!path.join("hook-ran").exists());
            assert!(copy.additional_dirs().is_empty());
            assert_eq!(fs::read_to_string(root.join("tracked")).unwrap(), "dirty");
            assert_eq!(fs::read_to_string(root.join("local")).unwrap(), "untracked");
            git::worktree_remove_clean(&root, path).unwrap();
        },
    );
}

#[cfg(unix)]
#[test]
fn fork_worktree_obeys_branch_veto_before_registration() {
    with_runtime(
        |config| {
            config.hooks.push(crate::config::types::HookConfig {
                event: "session_before_branch".into(),
                matcher: None,
                command: vec![
                    "sh".into(),
                    "-c".into(),
                    "printf '{\"decision\":\"block\",\"reason\":\"stay here\"}'".into(),
                ],
                timeout_secs: 5,
                fail_closed: None,
            });
        },
        |runtime| {
            runtime.acp = false;
            let root = runtime.layout.project_root.clone();
            crate::tools::vcs::git::initialize_private_snapshot(&root).unwrap();
            let source = runtime.agent.session().id().to_owned();
            let error = runtime
                .handle_request(&json!({"method":"fork_worktree","params":{
                    "workspace_root":root,"session_id":source,"confirm":true,
                }}))
                .unwrap_err();
            assert!(error.to_string().contains("stay here"), "{error:#}");
            assert!(!root.join(".git/worktrees").exists());
        },
    );
}

#[test]
fn branching_waits_for_compute_before_changing_the_conversation() {
    with_runtime(
        |config| {
            config.compute_locks = true;
            config.model = "test-local-model".into();
        },
        |runtime| {
            runtime.acp = false;
            runtime
                .agent
                .session_mut()
                .append(json!({"role":"user","content":"keep history"}))
                .unwrap();
            let messages = runtime.agent.session().messages();
            runtime.flag.store(true, Ordering::SeqCst);
            assert!(
                runtime
                    .handle_request(&json!({"method":"branch_session","params":{
                        "turns":1,"confirm":true,
                    }}))
                    .is_err()
            );
            assert!(runtime.compute.is_none());
            assert_eq!(runtime.agent.session().messages(), messages);
        },
    );
}

#[cfg(unix)]
#[test]
fn implicit_parked_activation_obeys_switch_veto_without_teardown() {
    with_runtime(
        |config| {
            config.hooks.push(crate::config::types::HookConfig {
                event: "session_before_switch".into(),
                matcher: None,
                command: vec![
                    "sh".into(),
                    "-c".into(),
                    "printf '{\"decision\":\"block\",\"reason\":\"stay here\"}'".into(),
                ],
                timeout_secs: 5,
                fail_closed: None,
            });
        },
        |runtime| {
            let current = runtime.agent.session().id().to_owned();
            let next = Session::create(
                runtime.layout,
                SessionMeta {
                    model: "test".into(),
                },
            )
            .unwrap();
            let wanted = next.id().to_owned();
            runtime
                .parked
                .insert(wanted.clone(), ParkedSession::fresh(&runtime.agent, next));
            runtime.agent.set_plan_mode(true);
            let background = runtime.agent.background_control().unwrap();
            runtime.worker_uris.declare(vec!["ticket".into()]);
            let error = runtime
                .handle_request(
                    &json!({"method":"plan","params":{"session_id":wanted,"enabled":false}}),
                )
                .unwrap_err();
            assert!(error.to_string().contains("stay here"), "{error:#}");
            assert_eq!(runtime.agent.session().id(), current);
            assert!(runtime.agent.plan_mode());
            assert!(runtime.parked.contains_key(&wanted));
            assert!(Arc::ptr_eq(
                &background,
                &runtime.agent.background_control().unwrap()
            ));
            assert!(
                crate::tools::integrations::host_uri::HostUriResolver::serves(
                    &host_uris::Resolver::new(
                        runtime.worker_uris.clone(),
                        runtime.worker_out.clone()
                    ),
                    "ticket"
                )
            );
        },
    );
}

#[test]
fn session_activation_replaces_roots_and_restores_saved_incoming_roots() {
    for acp in [false, true] {
        with_runtime(
            |_| {},
            |runtime| {
                runtime.acp = acp;
                let a_dir = tempfile::tempdir().unwrap();
                let b_dir = tempfile::tempdir().unwrap();
                let a_root = a_dir.path().canonicalize().unwrap();
                let b_root = b_dir.path().canonicalize().unwrap();
                runtime.agent.workspace_mut().add_root(&a_root).unwrap();
                runtime.agent.persist_workspace_roots().unwrap();
                let a_id = runtime.agent.session().id().to_owned();
                let mut b = Session::create(
                    runtime.layout,
                    SessionMeta {
                        model: "test".into(),
                    },
                )
                .unwrap();
                b.set_additional_dirs(std::slice::from_ref(&b_root))
                    .unwrap();
                let b_id = b.id().to_owned();
                drop(b);
                runtime.resume(&json!({"session_id":b_id})).unwrap();
                assert_eq!(
                    runtime.agent.workspace().additional_roots(),
                    std::slice::from_ref(&b_root),
                    "acp={acp}"
                );
                assert!(
                    runtime
                        .agent
                        .workspace()
                        .resolve(a_root.to_str().unwrap())
                        .is_err()
                );
                let b_file = b_root.join("checkpoint.txt");
                std::fs::write(&b_file, "before").unwrap();
                let checkpoints = runtime.agent.checkpoints().unwrap().clone();
                checkpoints.begin_turn("incoming edit").unwrap();
                runtime.agent.workspace().observe_write(&b_file).unwrap();
                std::fs::write(&b_file, "after").unwrap();
                assert_eq!(
                    checkpoints.list()[0].files,
                    1,
                    "incoming root must be checkpointed"
                );
                checkpoints.rollback(1).unwrap();
                assert_eq!(std::fs::read_to_string(&b_file).unwrap(), "before");
                runtime.new_session(&json!({})).unwrap();
                assert!(
                    runtime.agent.workspace().additional_roots().is_empty(),
                    "acp={acp}"
                );
                runtime.resume(&json!({"session_id":a_id})).unwrap();
                assert_eq!(
                    runtime.agent.workspace().additional_roots(),
                    [a_root],
                    "acp={acp}"
                );
                runtime.resume(&json!({"session_id":b_id})).unwrap();
                assert_eq!(
                    runtime.agent.workspace().additional_roots(),
                    [b_root],
                    "acp={acp}"
                );
            },
        );
    }
}

#[test]
fn invalid_parked_checkpoint_setup_preserves_active_session_and_writer() {
    with_runtime(
        |_| {},
        |runtime| {
            let current = runtime.agent.session().id().to_owned();
            let next = Session::create(
                runtime.layout,
                SessionMeta {
                    model: "test".into(),
                },
            )
            .unwrap();
            let wanted = next.id().to_owned();
            runtime
                .parked
                .insert(wanted.clone(), ParkedSession::fresh(&runtime.agent, next));
            std::fs::write(
                runtime.layout.checkpoints_dir().join(&wanted),
                "not a directory",
            )
            .unwrap();
            let background = runtime.agent.background_control().unwrap();
            assert!(runtime.activate_parked(&wanted).is_err());
            assert_eq!(runtime.agent.session().id(), current);
            assert!(runtime.parked.contains_key(&wanted));
            assert!(Arc::ptr_eq(
                &background,
                &runtime.agent.background_control().unwrap()
            ));
        },
    );
}

#[test]
fn returning_to_parked_session_does_not_restore_sensitive_grants() {
    with_runtime(
        |_| {},
        |runtime| {
            let a_id = runtime.agent.session().id().to_owned();
            let sensitive = runtime.layout.user_dir.join("sensitive-test");
            std::fs::create_dir_all(&sensitive).unwrap();
            let sensitive = sensitive.canonicalize().unwrap();
            let file = sensitive.join("note");
            std::fs::write(&file, "private").unwrap();
            runtime.agent.workspace_mut().add_root(&sensitive).unwrap();
            runtime
                .agent
                .workspace_mut()
                .grant_sensitive_directory(&sensitive)
                .unwrap();
            runtime.agent.persist_workspace_roots().unwrap();
            assert!(
                runtime
                    .agent
                    .workspace()
                    .resolve(file.to_str().unwrap())
                    .is_ok()
            );
            runtime.new_session(&json!({})).unwrap();
            runtime.activate_parked(&a_id).unwrap();
            assert_eq!(runtime.agent.workspace().additional_roots(), [sensitive]);
            assert!(
                runtime
                    .agent
                    .workspace()
                    .resolve(file.to_str().unwrap())
                    .is_err()
            );
        },
    );
}

fn code(error: &anyhow::Error) -> ErrorCode {
    error
        .downcast_ref::<RequestError>()
        .unwrap_or_else(|| panic!("uncoded error: {error:#}"))
        .code
}

#[test]
fn picker_round_trip_uses_the_discovered_route_and_wire_id_without_a_disk_listing() {
    use crate::llm::catalog::{ModelEntry, ModelKind, ModelMetadata};
    use crate::llm::model_config::ModelSelection;
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let provider = "fixture-endpoint";
            let selection = ModelSelection {
                base_url: Some("http://127.0.0.1:49152/v1".into()),
                context_window: Some(65_536),
                ..ModelSelection::new(provider, "owner/model:revision")
            };
            let entry = |id: &str, kind| ModelEntry {
                selection: ModelSelection {
                    model: id.into(),
                    ..selection.clone()
                },
                label: "Display label, not wire ID".into(),
                source: "fixture".into(),
                available: true,
                metadata: ModelMetadata {
                    kind,
                    ..Default::default()
                },
            };
            runtime
                .scan
                .publish(
                    runtime.scan.begin(),
                    vec![
                        entry(&selection.model, ModelKind::Chat),
                        entry("vectors", ModelKind::Embedding),
                        entry("paint", ModelKind::Image),
                    ],
                )
                .unwrap();
            let admin = Admin {
                layout: Arc::new(std::sync::RwLock::new(runtime.layout.clone())),
                config: Arc::new(std::sync::RwLock::new(runtime.config.clone())),
                scan: runtime.scan.clone(),
                overlay: toml::Table::new(),
            };
            for (purpose, expected) in [
                ("embedding", "vectors"),
                ("image", "paint"),
                ("chat", selection.model.as_str()),
            ] {
                let reply = admin
                    .handle(
                        "list_models",
                        &json!({"purpose":purpose,"provider":provider}),
                        (None, runtime.config.selection()),
                    )
                    .unwrap();
                let rows = reply["models"].as_array().unwrap();
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0]["model_id"], expected);
                let set = runtime.handle_request(&json!({"method":"set_model", "params": {"provider":rows[0]["provider"], "model_id": rows[0]["model_id"]}}));
                if purpose == "chat" {
                    assert_eq!(set.unwrap()["model"], selection.model);
                    let cfg = runtime.agent.effective_config();
                    assert_eq!(cfg.selection().base_url, selection.base_url);
                    assert_eq!(cfg.context_window, 65_536);
                } else {
                    assert_eq!(code(&set.unwrap_err()), ErrorCode::NotFound);
                }
            }
        },
    );
}

#[test]
fn set_approval_changes_the_mode_and_refuses_unknown_modes() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let result = runtime
                .handle_request(&json!({"method":"set_approval","params":{"mode":"readonly"}}))
                .unwrap();
            assert_eq!(result["approval"], json!(runtime.agent.approval()));
            assert_eq!(
                runtime.agent.approval(),
                crate::config::types::Approval::Readonly
            );
            let error = runtime
                .handle_request(&json!({"method":"set_approval","params":{"mode":"nope"}}))
                .unwrap_err();
            assert_eq!(code(&error), ErrorCode::InvalidParams);
            assert_eq!(
                runtime.agent.approval(),
                crate::config::types::Approval::Readonly
            );
            // YOLO is chosen explicitly over RPC too, and reported with its own name.
            let result = runtime
                .handle_request(&json!({"method":"set_approval","params":{"mode":"yolo"}}))
                .unwrap();
            assert_eq!(result["approval"], json!("yolo"));
            assert_eq!(
                runtime.agent.approval(),
                crate::config::types::Approval::Yolo
            );
        },
    );
}

#[test]
fn permission_rules_list_add_and_remove_through_the_session_owner() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let listed = runtime
                .handle_request(&json!({"method":"list_permission_rules"}))
                .unwrap();
            assert_eq!(listed, json!({"rules":[]}));
            let error = runtime
                .handle_request(&json!({"method":"list_permission_rules","params":{"all":true}}))
                .unwrap_err();
            assert_eq!(code(&error), ErrorCode::InvalidParams);

            // Bash prefixes are parsed like `/permissions allow`: quotes and spacing normalise to argv.
            let added = runtime
                .handle_request(&json!({"method":"add_permission_rule","params":{
                    "effect":"allow","tool":"bash","command_prefix":["git"," status "]
                }}))
                .unwrap();
            assert_eq!(added["rule"]["index"], json!(0));
            assert_eq!(added["rule"]["effect"], json!("allow"));
            assert_eq!(added["rule"]["command_prefix"], json!(["git", "status"]));
            assert_eq!(added["persisted"], json!(false));
            assert_eq!(added["count"], json!(1));

            let added = runtime
                .handle_request(&json!({"method":"add_permission_rule","params":{
                    "effect":"deny","tool":"read","paths":["*.pem"]
                }}))
                .unwrap();
            assert_eq!(added["rule"]["index"], json!(1));
            assert_eq!(added["rule"]["effect"], json!("deny"));
            assert_eq!(added["rule"]["paths"], json!(["*.pem"]));
            assert_eq!(runtime.agent.permission_rules().len(), 2);

            let listed = runtime
                .handle_request(&json!({"method":"list_permission_rules"}))
                .unwrap();
            assert_eq!(listed["rules"][1]["index"], json!(1));
            assert_eq!(listed["rules"][1]["tool"], json!("read"));
            assert_eq!(listed["rules"][1]["scope"], json!("deny read on *.pem"));

            let removed = runtime
                .handle_request(&json!({"method":"remove_permission_rule","params":{"index":0}}))
                .unwrap();
            assert_eq!(removed["removed"]["tool"], json!("bash"));
            assert_eq!(removed["count"], json!(1));
            assert_eq!(runtime.agent.permission_rules()[0].tool, "read");

            let error = runtime
                .handle_request(&json!({"method":"remove_permission_rule","params":{"index":1}}))
                .unwrap_err();
            assert_eq!(code(&error), ErrorCode::NotFound);
            assert_eq!(runtime.agent.permission_rules().len(), 1);
        },
    );
}

#[test]
fn permission_rule_requests_refuse_invalid_rules_without_changing_them() {
    let cases = [
        json!({"effect":"ask","tool":"read"}),
        json!({"effect":"allow","tool":"mcp__work__*"}),
        json!({"effect":"deny","tool":"mcp__*"}),
        json!({"effect":"allow","tool":""}),
        json!({"effect":"allow","tool":"read worker"}),
        json!({"effect":"allow","tool":"bash"}),
        json!({"effect":"allow","tool":"bash","command_prefix":["git",""]}),
        json!({"effect":"allow","tool":"bash","command_prefix":["git","push","--force","origin"]}),
        json!({"effect":"allow","tool":"bash","command_prefix":["git","status","&&","rm","x"]}),
        json!({"effect":"allow","tool":"read","command_prefix":["git"]}),
        json!({"effect":"allow","tool":"bash","command_prefix":["git"],"paths":["*.rs"]}),
        json!({"effect":"allow","tool":"read","paths":[""]}),
        json!({"effect":"allow","tool":"read","unknown":true}),
    ];
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            for params in cases {
                let error = runtime
                    .handle_request(&json!({"method":"add_permission_rule","params":params}))
                    .unwrap_err();
                assert_eq!(code(&error), ErrorCode::InvalidParams, "{params}");
            }
            assert!(runtime.agent.permission_rules().is_empty());
            let error = runtime
                .handle_request(&json!({"method":"remove_permission_rule","params":{"index":"0"}}))
                .unwrap_err();
            assert_eq!(code(&error), ErrorCode::InvalidParams);
        },
    );
}

#[test]
fn persisted_permission_rules_reach_the_project_store_and_leave_it_on_remove() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let store = runtime.layout.state_dir.join("permissions.toml");
            runtime
                .handle_request(&json!({"method":"add_permission_rule","params":{
                    "effect":"allow","tool":"bash","command_prefix":["cargo","test"],"persist":true
                }}))
                .unwrap();
            let saved = crate::agent::safety::approval::load(&store).unwrap();
            assert_eq!(saved.len(), 1);
            assert_eq!(saved[0].command_prefix, ["cargo", "test"]);
            let removed = runtime
                .handle_request(&json!({
                    "method":"remove_permission_rule",
                    "params":{"index":0,"persist":true}
                }))
                .unwrap();
            assert_eq!(removed["persisted"], json!(true));
            assert!(
                crate::agent::safety::approval::load(&store)
                    .unwrap()
                    .is_empty()
            );
            assert!(runtime.agent.permission_rules().is_empty());
        },
    );
}

#[test]
fn reviewed_permission_removal_refuses_a_stale_rule_session_or_saved_scope() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let session = runtime.agent.session().id().to_owned();
            let list =
                json!({"method":"list_permission_rules","params":{"review_session":session}});
            let store = runtime.layout.state_dir.join("permissions.toml");
            runtime
                .handle_request(&json!({"method":"add_permission_rule","params":{
                    "effect":"allow","tool":"bash","command_prefix":["cargo","test"],"persist":true
                }}))
                .unwrap();
            runtime
                .handle_request(&json!({"method":"add_permission_rule","params":{
                    "effect":"deny","tool":"read","paths":["*.pem"]
                }}))
                .unwrap();
            let rules = runtime.handle_request(&list).unwrap();
            assert_eq!(rules["session_id"], session);
            assert_eq!(rules["rules"][0]["saved"], true);
            assert_eq!(rules["rules"][1]["saved"], false);
            let review = |index, listed: &Value, session: &str, persist| {
                json!({
                    "method":"remove_permission_rule","params":{
                        "index":index,"persist":persist,
                        "expected":{"session_id":session,"rule":listed,"saved":listed["saved"]}
                    }
                })
            };
            let contents = std::fs::read(&store).unwrap();
            for request in [
                review(0, &rules["rules"][0], "another-session", true),
                review(0, &rules["rules"][1], &session, false),
                review(1, &rules["rules"][1], &session, true),
            ] {
                let error = runtime.handle_request(&request).unwrap_err();
                assert_eq!(code(&error), ErrorCode::Conflict);
                assert_eq!(runtime.handle_request(&list).unwrap(), rules);
                assert_eq!(std::fs::read(&store).unwrap(), contents);
            }

            // Another project controller has already revoked this rule. This actor's live copy
            // still exists, but the old review must not revoke anything or even rewrite the store.
            std::fs::write(&store, "# independently changed\nrules = []\n").unwrap();
            let error = runtime
                .handle_request(&review(0, &rules["rules"][0], &session, true))
                .unwrap_err();
            assert_eq!(code(&error), ErrorCode::Conflict);
            assert_eq!(runtime.agent.permission_rules().len(), 2);
            assert_eq!(
                std::fs::read_to_string(&store).unwrap(),
                "# independently changed\nrules = []\n"
            );

            std::fs::write(&store, contents).unwrap();
            runtime
                .handle_request(&review(0, &rules["rules"][0], &session, true))
                .unwrap();
            let current = runtime.handle_request(&list).unwrap();
            assert_eq!(current["rules"][0]["tool"], "read");
            assert_eq!(current["rules"].as_array().unwrap().len(), 1);
            assert!(
                crate::agent::safety::approval::load(&store)
                    .unwrap()
                    .is_empty()
            );
        },
    );
}

#[test]
fn add_and_remove_dir_use_the_workspace_owner() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let extra = tempfile::tempdir().unwrap();
            let path = extra.path().canonicalize().unwrap();
            let added = runtime
                .handle_request(&json!({"method":"add_dir","params":{"path":path}}))
                .unwrap();
            assert_eq!(added["changed"], true);
            assert_eq!(added["dirs"], json!([path]));
            let workspace = crate::rpc::state_projection(&runtime.agent)["workspace"].clone();
            assert_eq!(workspace["dirs"], json!([path]));
            assert_eq!(workspace["read_only_dirs"], json!([]));
            assert_eq!(
                runtime.agent.workspace().additional_roots(),
                std::slice::from_ref(&path)
            );
            let again = runtime
                .handle_request(&json!({"method":"add_dir","params":{"path":path}}))
                .unwrap();
            assert_eq!(again["changed"], false);
            let removed = runtime
                .handle_request(&json!({"method":"remove_dir","params":{"path":path}}))
                .unwrap();
            assert_eq!(removed["changed"], true);
            assert_eq!(removed["dirs"], json!([]));
            let error = runtime
                .handle_request(&json!({"method":"add_dir","params":{}}))
                .unwrap_err();
            assert_eq!(code(&error), ErrorCode::InvalidParams);
        },
    );
}

#[test]
fn retry_refuses_when_there_is_no_unanswered_prompt() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let error = runtime
                .handle_request(&json!({"method":"retry","params":{}}))
                .unwrap_err();
            assert_eq!(code(&error), ErrorCode::InvalidParams);
            assert!(error.to_string().contains("session is empty"), "{error:#}");
        },
    );
}

#[test]
fn retry_rewind_needs_no_summary_provider() {
    with_runtime(
        |_| {},
        |runtime| {
            let session = runtime.agent.session_mut();
            session
                .append(json!({"role":"assistant","content":"Previous answer"}))
                .unwrap();
            session
                .append(json!({"role":"user","content":"Unanswered"}))
                .unwrap();
            let rewound = crate::rewind::rewind_for_retry(&mut runtime.agent).unwrap();
            assert_eq!(rewound.dropped, 1);
            assert!(
                rewound.note.is_none(),
                "unexpected summary fallback: {:?}",
                rewound.note
            );
            assert_eq!(
                runtime.agent.session().messages(),
                [json!({"role":"assistant","content":"Previous answer"})]
            );
        },
    );
}

#[test]
fn retry_after_tool_result_keeps_work_and_allows_the_next_send() {
    retry_after_tool_result("failed");
}

#[test]
fn retry_after_interruption_keeps_work_and_allows_the_next_send() {
    retry_after_tool_result("interrupted");
}

fn two_replies(first: &str) -> crate::llm::fake::Fake {
    use crate::llm::fake;
    let reply = |text: &str| {
        fake::Script::Sse(format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":{"content":text},"finish_reason":"stop"}]})
        ))
    };
    // The loopback endpoint is also probed for /props after the first reply.
    fake::serve(vec![
        reply(first),
        fake::json(
            200,
            &json!({"total_slots":1,"default_generation_settings":{"n_ctx":131072}}),
        ),
        reply("Next."),
    ])
}

#[test]
fn rule_author_amendment_replaces_the_last_reviewable_draft() {
    use crate::llm::fake;
    let rule = |condition: &str| {
        json!({"name":"no-any","description":"No any","condition":condition,
            "scope":"text","body":"Use unknown."})
        .to_string()
    };
    let reply = |content: String| {
        fake::json(
            200,
            &json!({"choices":[{"message":{"role":"assistant","content":content},"finish_reason":"stop"}]}),
        )
    };
    let server = fake::serve_chat_with_optional_probes(vec![
        reply(rule("first_miss")),
        reply(rule("last_miss")),
        reply("invalid".into()),
        reply(rule(": any")),
    ]);
    with_runtime_at(
        &format!("{}/v1", server.url),
        |_| {},
        |runtime| {
            runtime.acp = false;
            let session = runtime.agent.session_mut();
            session
                .append(json!({"role":"assistant","content":"const x: any = 1;"}))
                .unwrap();
            let history = session.messages();
            let id = session.id().to_owned();
            let mut draft = json!({"method":"rule_author","params":{"action":"draft","session_id":id,"complaint":"avoid any"}});
            let first = runtime.handle_request(&draft).unwrap();
            assert_eq!(first["matched"], false);
            assert!(first["markdown"].as_str().unwrap().contains("last_miss"));
            draft["params"]["amend"] = json!({"token":first["token"],"text":"match annotations"});
            let next = runtime.handle_request(&draft).unwrap();
            assert_eq!(next["matched"], true);
            assert_eq!(runtime.agent.session().messages(), history);
            let save = |token: &Value, confirm: bool| {
                json!({"method":"rule_author","params":{
                "action":"save","session_id":id,"scope":"project","token":token,"confirm":confirm}})
            };
            for (request, expected) in [
                (save(&first["token"], true), ErrorCode::Conflict),
                (save(&next["token"], false), ErrorCode::Refused),
            ] {
                assert_eq!(
                    code(&runtime.handle_request(&request).unwrap_err()),
                    expected
                );
            }
            let confirmed = save(&next["token"], true);
            let saved = runtime.handle_request(&confirmed).unwrap();
            assert_eq!(
                std::fs::read_to_string(saved["path"].as_str().unwrap()).unwrap(),
                next["markdown"]
            );
            assert_eq!(
                code(&runtime.handle_request(&confirmed).unwrap_err()),
                ErrorCode::Conflict
            );
        },
    );
    let requests = server.requests();
    let amended = fake::body(requests.last().unwrap());
    let prompt = amended["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(prompt.contains("match annotations") && prompt.contains("last_miss"));
    assert!(!prompt.contains("first_miss"));
}

#[test]
fn no_tools_applies_only_to_the_requested_send() {
    use crate::llm::fake;
    let server = two_replies("Guidance.");
    with_runtime_at(
        &format!("{}/v1", server.url),
        |_| {},
        |runtime| {
            runtime.acp = false;
            for (params, expected) in [
                (json!({"text":"Explain", "no_tools":true}), "Guidance."),
                (json!({"text":"Next question"}), "Next."),
            ] {
                let reply = runtime
                    .handle_request(&json!({"method":"send","params":params}))
                    .unwrap();
                assert_eq!(reply["text"], expected);
            }
        },
    );
    let offers: Vec<_> = server
        .requests()
        .iter()
        .filter(|r| fake::request_line(r).starts_with("POST "))
        .map(|r| {
            fake::body(r)["tools"]
                .as_array()
                .is_some_and(|tools| !tools.is_empty())
        })
        .collect();
    assert_eq!(offers, [false, true]);
}

fn retry_after_tool_result(outcome: &str) {
    use crate::llm::fake;
    let server = two_replies("Recovered.");
    with_runtime_at(
        &format!("{}/v1", server.url),
        |_| {},
        |runtime| {
            runtime.acp = false;
            let session = runtime.agent.session_mut();
            let id = session.id().to_owned();
            session.append(json!({"role":"user","content":"Inspect the file","dial_checkpoint":{"session":id,"turn":1}})).unwrap();
            session.append(json!({"role":"assistant","tool_calls":[{"id":"call1","type":"function","function":{"name":"read","arguments":"{}"}}]})).unwrap();
            session
                .append(json!({"role":"tool","tool_call_id":"call1","content":"saved tool result"}))
                .unwrap();
            session
                .settle_turn(json!({"outcome":outcome,"checkpoint_turn":1}))
                .unwrap();
            let retry = runtime
                .handle_request(&json!({"method":"retry","params":{}}))
                .unwrap();
            let next = runtime
                .handle_request(&json!({"method":"send","params":{"text":"Next question"}}))
                .unwrap();
            let id = next["run_id"]
                .as_str()
                .expect("durable reply names its run");
            assert!(retry["run_id"].is_string());
            assert_ne!(retry["run_id"], id);
            let recovery = runtime
                .handle_request(&json!({"id":1,"method":"recovery_snapshot","params":{}}))
                .unwrap();
            assert_eq!(recovery["latest_run"]["run_id"], id);
            assert_eq!(
                recovery["latest_run"]["terminal"]["outcome"],
                next["outcome"]
            );
            assert_eq!(
                recovery["latest_run"]["terminal"]["step_limit"],
                next["step_limit"]
            );
            assert_eq!(
                runtime.agent.session().messages().last().unwrap()["content"],
                "Next."
            );
            assert!(
                fake::body(&server.requests()[0])["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|m| m["role"] == "tool" && m["tool_call_id"] == "call1")
            );
            assert_eq!(
                server
                    .requests()
                    .iter()
                    .filter(|r| fake::request_line(r).starts_with("POST "))
                    .count(),
                2
            );
            assert_eq!(
                code(
                    &runtime
                        .handle_request(&json!({"method":"retry","params":{}}))
                        .unwrap_err()
                ),
                ErrorCode::InvalidParams
            );
        },
    );
}

#[test]
fn restart_model_refuses_external_endpoints() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let error = runtime
                .handle_request(&json!({"method":"restart_model","params":{}}))
                .unwrap_err();
            assert_eq!(code(&error), ErrorCode::InvalidParams);
            assert!(
                error.to_string().contains("external endpoints"),
                "{error:#}"
            );
        },
    );
}

#[test]
fn no_tools_requires_an_interactive_native_send() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            for (method, params) in [
                ("send", json!({"text":"look","no_tools":"true"})),
                (
                    "send",
                    json!({"text":"look","no_tools":true,"companion_notice":true}),
                ),
                ("retry", json!({"no_tools":true})),
            ] {
                let error = runtime
                    .handle_request(&json!({"method":method,"params":params}))
                    .unwrap_err();
                assert_eq!(code(&error), ErrorCode::InvalidParams, "{params}");
            }
            assert_eq!(runtime.agent.session().message_count(), 0);
        },
    );
}

#[test]
fn send_validates_attachments_before_starting_a_turn() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            for params in [
                json!({"text":"look","images":"one.png"}),
                json!({"text":"look","images":[1]}),
                json!({"text":"look","inline_images":["%%%"]}),
                // The test endpoint does not accept images, so a valid attachment is refused too.
                json!({"text":"look","inline_images":["aGVsbG8="]}),
            ] {
                let error = runtime
                    .handle_request(&json!({"method":"send","params":params}))
                    .unwrap_err();
                assert_eq!(code(&error), ErrorCode::InvalidParams, "{params}");
            }
            assert_eq!(runtime.agent.session().message_count(), 0);
        },
    );
}

#[test]
fn available_commands_carry_their_rpc_surface() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let result = runtime
                .handle_request(&json!({"method":"get_available_commands","params":{}}))
                .unwrap();
            let commands = result["commands"].as_array().unwrap();
            let find = |name: &str| commands.iter().find(|row| row["name"] == name).unwrap();
            assert_eq!(
                find("add-dir")["rpc"],
                json!({"surface":"method","method":"add_dir"})
            );
            assert_eq!(
                find("commit")["rpc"],
                json!({"surface":"method","method":"git_panel"})
            );
            assert!(
                commands.iter().all(|row| row["rpc"].is_object()),
                "{commands:?}"
            );
            assert!(
                find("commit")["descriptor"]["category"].is_string(),
                "{:?}",
                find("commit")
            );
            assert!(
                result["categories"]
                    .as_array()
                    .is_some_and(|cats| !cats.is_empty()),
                "{result:?}"
            );
        },
    );
}

#[test]
fn session_knowledge_memory_never_reads_other_banks_or_changes_the_journal() {
    use crate::tools::knowledge::provenance::{ProvenanceMemory, Scope};
    with_runtime(
        |config| {
            config.memory.enabled = true;
            config.memory.backend = crate::config::memory_backend::MemoryBackendId::Provenance;
        },
        |runtime| {
            runtime.acp = false;
            let session = runtime.agent.session().id().to_owned();
            let store = ProvenanceMemory::open(runtime.layout).unwrap();
            for (scope, fact) in [
                (Scope::Project, "project orchard"),
                (Scope::Global, "global orchard"),
            ] {
                store
                    .retain(scope, fact, "fixture", &session, None)
                    .unwrap();
            }
            let before = runtime.agent.session().messages();
            let method = |id: &str| json!({"method":"session_knowledge","params":{"session_id":id,"view":{"action":"memory","query":"orchard"}}});
            let reply = runtime.handle_request(&method(&session)).unwrap();
            let text = reply["text"].as_str().unwrap();
            assert!(text.contains("project orchard"), "{text}");
            assert!(!text.contains("global orchard"), "{text}");
            assert_eq!(
                code(
                    &runtime
                        .handle_request(&method("another-session"))
                        .unwrap_err()
                ),
                ErrorCode::NotFound
            );
            assert_eq!(runtime.agent.session().messages(), before);
        },
    );
}

#[test]
fn peer_claims_can_only_change_the_active_participant() {
    with_runtime(
        |config| config.coordination.enabled = true,
        |runtime| {
            runtime.acp = false;
            let session = runtime.agent.session().id().to_owned();
            let peer =
                crate::storage::coordination::Participant::join(runtime.layout, "other").unwrap();
            peer.publish("other", "idle", &["src/lib.rs".into()])
                .unwrap();
            let request = |method, params| json!({"method": method, "params": params});
            let claimed = runtime
                .handle_request(&request(
                    "claim_peer_paths",
                    json!({"session_id":session,"scopes":["src"]}),
                ))
                .unwrap();
            assert_eq!(claimed["session_id"], session);
            assert_eq!(claimed["overlaps"][0]["id"], peer.id());
            let participant = claimed["id"].as_str().unwrap();
            let scopes_seen_by_peer = || {
                peer.peers()
                    .unwrap()
                    .into_iter()
                    .find(|row| row.id == participant)
                    .unwrap()
                    .scopes
            };
            assert_eq!(scopes_seen_by_peer(), ["src"]);

            for (method, params, expected) in [
                (
                    "claim_peer_paths",
                    json!({"session_id":session,"scopes":[]}),
                    ErrorCode::InvalidParams,
                ),
                (
                    "claim_peer_paths",
                    json!({"session_id":session,"scopes":["../escape"]}),
                    ErrorCode::Refused,
                ),
                (
                    "clear_peer_claims",
                    json!({"session_id":"other"}),
                    ErrorCode::Conflict,
                ),
                (
                    "clear_peer_claims",
                    json!({"session_id":session,"to":peer.id()}),
                    ErrorCode::InvalidParams,
                ),
            ] {
                assert_eq!(
                    code(
                        &runtime
                            .handle_request(&request(method, params))
                            .unwrap_err()
                    ),
                    expected
                );
                assert_eq!(scopes_seen_by_peer(), ["src"]);
            }

            let cleared = runtime
                .handle_request(&request("clear_peer_claims", json!({"session_id":session})))
                .unwrap();
            assert_eq!(cleared["scopes"], json!([]));
            assert!(scopes_seen_by_peer().is_empty());
            let board = runtime.agent.peer_board().unwrap();
            assert!(board.scopes.is_empty());
            assert_eq!(board.peers[0].peer.scopes, ["src/lib.rs"]);
        },
    );
}

#[test]
fn diagnostics_refuse_bad_params_with_coded_errors() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let refused = [
                ("evidence", json!({})),
                ("evidence", json!({"action":"bogus"})),
                ("evidence", json!({"action":"check"})),
                ("evidence", json!({"action":"check","name":" \t"})),
                ("evidence", json!({"action":"inspect"})),
                ("evidence", json!({"action":"inspect","reference":"a b"})),
                ("evidence", json!({"action":"lineage","references":[]})),
                (
                    "evidence",
                    json!({"action":"lineage","references":vec!["x"; 17]}),
                ),
                (
                    "evidence",
                    json!({"action":"compare","reference":"artifact://a"}),
                ),
                ("evidence_correct", json!({"reference":"artifact://a"})),
                (
                    "evidence_correct",
                    json!({"reference":"artifact://a","correction":"  "}),
                ),
            ];
            for (method, params) in refused {
                let error = runtime
                    .handle_request(&json!({"method":method,"params":params}))
                    .unwrap_err();
                assert_eq!(code(&error), ErrorCode::InvalidParams, "{method} {params}");
            }
            let error = runtime
                .handle_request(
                    &json!({"method":"evidence","params":{"action":"check","name":"fmt"}}),
                )
                .unwrap_err();
            assert_eq!(code(&error), ErrorCode::NotFound);
        },
    );
}

#[test]
fn evidence_check_reads_retained_log_by_exact_multiword_name() {
    use crate::runtime::evidence::{Evidence, EvidenceKind, Location, Method, Representation};

    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let log = "retained diagnostic for the parser check";
            let reference = runtime
                .agent
                .workspace()
                .artifacts()
                .unwrap()
                .retain_evidence(
                    &Evidence {
                        source: "parser check".into(),
                        location: Location::Whole,
                        method: Method::Read,
                        producer: "test".into(),
                        kind: EvidenceKind::Observation,
                        summary: "check log fixture".into(),
                        representation: Representation::of_bytes("text/plain", log.as_bytes()),
                        limitations: vec![],
                        context: Default::default(),
                    },
                    log.as_bytes(),
                )
                .unwrap();
            let name = "cargo test: parser";
            runtime
                .agent
                .session_mut()
                .settle_turn(json!({"recorded_checks":[{
                    "name":name,"status":"code_failed","evidence_ref":reference
                }]}))
                .unwrap();
            let request =
                |name: &str| json!({"method":"evidence","params":{"action":"check","name":name}});
            let reply = runtime.handle_request(&request(name)).unwrap();
            assert_eq!(reply["action"], "check");
            assert!(reply["text"].as_str().unwrap().contains(log), "{reply}");
            for nonmatch in ["cargo test", "Cargo test: parser", "cargo  test: parser"] {
                let error = runtime.handle_request(&request(nonmatch)).unwrap_err();
                assert_eq!(code(&error), ErrorCode::NotFound, "{nonmatch}: {error}");
            }
        },
    );
}

#[test]
fn diagnostics_answer_reads_for_a_session_without_recorded_checks() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let checks = runtime
                .handle_request(&json!({"method":"evidence","params":{"action":"checks"}}))
                .unwrap();
            assert_eq!(
                checks,
                json!({"session_id": runtime.agent.session().id(), "run_id": null, "checks_current": null, "recorded_checks": []})
            );
            let policy = runtime
                .handle_request(&json!({"method":"policy","params":{}}))
                .unwrap();
            assert!(policy.get("config").is_some() && policy.get("scope").is_some());
            let reliability = runtime
                .handle_request(&json!({"method":"reliability","params":{}}))
                .unwrap();
            assert!(reliability.get("max_contract_failures").is_some());
            let plan = runtime
                .handle_request(&json!({"method":"work_plan","params":{}}))
                .unwrap();
            assert_eq!(plan["tasks"], json!([]));
            assert!(plan.get("progress").is_some_and(Value::is_object), "{plan}");
        },
    );
}

#[test]
fn session_review_threshold_is_saved_and_scoped_to_its_chat() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let id = runtime.agent.session().id().to_owned();
            let set = |session: &str, value| {
                json!({
                    "method": "set_session_review_threshold",
                    "params": {"session_id": session, "signal": "repeats", "value": value}
                })
            };
            assert!(runtime.handle_request(&set("other-session", 0)).is_err());
            assert!(runtime.handle_request(&set(&id, 10)).is_err());
            assert_eq!(
                runtime.agent.session_review_report()["thresholds"]["repeats"],
                3
            );
            let updated = runtime.handle_request(&set(&id, 0)).unwrap();
            assert_eq!(updated["thresholds"]["repeats"], 0);
            runtime
                .handle_request(&json!({"method":"new_session","params":{}}))
                .unwrap();
            assert!(runtime.handle_request(&set(&id, 1)).is_err());
            assert_eq!(
                runtime.agent.session_review_report()["thresholds"]["repeats"],
                3
            );
            runtime
                .handle_request(&json!({"method":"resume","params":{"session_id":id}}))
                .unwrap();
            assert_eq!(
                runtime.agent.session_review_report()["thresholds"]["repeats"],
                0
            );
        },
    );
}

#[test]
fn actor_settlement_rebinds_side_threads_after_session_switch() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let old = runtime.agent.session().id().to_owned();
            let path =
                crate::storage::side_thread::path_for(runtime.agent.session().path().unwrap());
            let mut threads = crate::storage::side_thread::SideThreads::default();
            threads.create(None);
            crate::storage::side_thread::save(&path, &threads).unwrap();
            runtime.sides.bind(&runtime.agent, None).unwrap();
            assert_eq!(
                runtime.sides.handle(&json!({"action":"list"})).unwrap()["threads"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
            let (tx, rx) = mpsc::channel();
            tx.send(json!({"id":1,"method":"new_session","params":{}}))
                .unwrap();
            drop(tx);
            runtime.rx = rx;
            assert!(matches!(runtime.run(&mut None).unwrap(), Exit::Closed));
            assert_ne!(runtime.agent.session().id(), old);
            assert_eq!(
                runtime.sides.handle(&json!({"action":"list"})).unwrap()["threads"],
                json!([])
            );
        },
    );
}

#[test]
fn a_new_session_keeps_only_the_requested_setup() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let model = crate::llm::model_config::ModelSelection {
                provider: "kept".into(),
                model: "kept-model".into(),
                base_url: Some("http://127.0.0.1:9/v1".into()),
                protocol: Some(crate::llm::model_config::ApiProtocol::ChatCompletions),
                ..Default::default()
            };
            runtime.agent.switch_model(&model, None).unwrap();
            let folder = tempfile::tempdir().unwrap();
            let folder = folder.path().canonicalize().unwrap();
            runtime
                .agent
                .session_mut()
                .set_additional_dirs(std::slice::from_ref(&folder))
                .unwrap();
            runtime
                .agent
                .session_mut()
                .append(json!({"role":"user","content":"earlier work"}))
                .unwrap();
            let source = runtime.agent.session().id().to_owned();
            let configured = runtime.config.selection().model;

            // Omitted params keep the old meaning, and an open source and a parked one read alike.
            for (params, expected_model, folders, plan) in [
                (json!({"keep_from":source}), "kept-model", false, false),
                (json!({}), configured.as_str(), false, false),
                (
                    json!({"keep_from":source,"keep_folders":true,"plan_mode":true,"approval":"readonly"}),
                    "kept-model",
                    true,
                    true,
                ),
            ] {
                let created = runtime.new_session(&params).unwrap();
                assert_eq!(created["plan_mode"], plan, "{params}");
                let agent = &runtime.agent;
                assert_ne!(agent.session().id(), source);
                assert!(agent.session().messages().is_empty(), "{params}");
                assert_eq!(
                    agent.effective_config().selection().model,
                    expected_model,
                    "{params}"
                );
                assert_eq!(
                    agent.session().additional_dirs() == [folder.clone()],
                    folders,
                    "{params}"
                );
            }
            assert_eq!(
                runtime.agent.approval(),
                crate::config::types::Approval::Readonly
            );

            let current = runtime.agent.session().id().to_owned();
            for (params, code) in [
                (json!({"keep_from":"missing"}), ErrorCode::NotFound),
                (json!({"keep_folders":true}), ErrorCode::InvalidParams),
                (json!({"approval":"anything"}), ErrorCode::InvalidParams),
            ] {
                let error = runtime.new_session(&params).unwrap_err();
                assert_eq!(
                    error.downcast_ref::<RequestError>().unwrap().code,
                    code,
                    "{params}"
                );
                assert_eq!(runtime.agent.session().id(), current, "{params}");
            }
        },
    );
}

#[test]
fn idle_recovery_handler_returns_history_and_authoritative_live_root_contract() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let message = json!({"role":"user","content":"saved prompt"});
            runtime.agent.session_mut().append(message.clone()).unwrap();
            runtime
                .agent
                .session_mut()
                .compact("summary".into(), 0)
                .unwrap();
            assert_ne!(runtime.agent.session().messages(), vec![message.clone()]);
            let session_id = runtime.agent.session().id().to_owned();
            {
                let mut output = runtime.worker_out.mapping().unwrap();
                output
                    .envelope
                    .stamp(&mut json!({"event":"todo","tasks":[{"content":"stale event task"}]}));
            }
            let snapshot = runtime
                .handle_request(&json!({"id":1,"method":"recovery_snapshot","params":{}}))
                .unwrap();
            assert_eq!(
                snapshot,
                json!({
                    "session_id":session_id,"seq":1,"messages":[message],"busy":false,
                    "pending_approvals":[],"question":null,"todo":[]
                })
            );
        },
    );
}

#[test]
fn persistent_modes_rebuild_and_publish_effective_settings_without_resetting_session_modes() {
    with_runtime(
        |_| {},
        |runtime| {
            use crate::config::settings_store::{self, Change, Scope};
            let model = runtime.layout.user_dir.join("mode-test-model");
            std::fs::create_dir_all(&model).unwrap();
            std::fs::write(model.join("config.json"), "{}").unwrap();
            std::fs::write(model.join("model.safetensors"), "weights").unwrap();
            let change = |path: &str, value| Change::Set {
                path: path.into(),
                value,
            };
            settings_store::save_config(
                runtime.layout,
                Scope::Project,
                &[
                    change(
                        "model",
                        toml::Value::String(model.to_string_lossy().into_owned()),
                    ),
                    change("compute_locks", false.into()),
                    change("memory.backend", "off".into()),
                    change("codebase.enabled", false.into()),
                ],
            )
            .unwrap();
            settings_store::save_config(
                runtime.layout,
                Scope::Global,
                &[
                    change("fast_mode", true.into()),
                    change("slow_mode", true.into()),
                    change("service_tier", "ultrafast".into()),
                ],
            )
            .unwrap();
            let overlay = toml::Table::new();
            let config = settings_store::load_config(runtime.layout, &overlay)
                .unwrap()
                .for_coding();
            let published_config = Arc::new(std::sync::RwLock::new(config.clone()));
            let (requests, rx) = mpsc::channel();
            for (id, params) in [
                json!({"mode":"advisor","state":"completion"}),
                json!({"mode":"external_thinking","enabled":true}),
                json!({"mode":"plan","enabled":true}),
                json!({"mode":"drafter","enabled":true}),
                json!({"mode":"extended_context","enabled":true}),
                json!({"mode":"fast","state":"off"}),
                json!({"mode":"slow","enabled":false}),
            ]
            .into_iter()
            .enumerate()
            {
                requests
                    .send(json!({"id":id,"method":"set_mode","params":params}))
                    .unwrap();
            }
            drop(requests);
            let (_, approval_rx) = mpsc::channel();
            let (_, question_rx) = mpsc::channel();
            let (control_tx, _) = mpsc::sync_channel(16);
            let actor = Actor {
                initial_session: None,
                print: None,
                max_request: MAX_REQUEST,
                layout: runtime.layout.clone(),
                config,
                overlay,
                acp: false,
                launch: Default::default(),
                rx,
                approval_rx,
                question_rx,
                control_tx,
                worker_out: runtime.worker_out.clone(),
                flag: runtime.flag.clone(),
                wrap_up: Default::default(),
                active: runtime.active.clone(),
                worker_closing: runtime.worker_closing.clone(),
                worker_prompt_queued: runtime.worker_prompt_queued.clone(),
                worker_pending: Default::default(),
                worker_host: runtime.worker_host.clone(),
                worker_uris: runtime.worker_uris.clone(),
                worker_questions: Default::default(),
                worker_disconnected: Default::default(),
                worker_query_cache: runtime.worker_query_cache.clone(),
                worker_live: runtime.worker_live.clone(),
                queue: Default::default(),
                worker_fs: Default::default(),
                admin_config: published_config.clone(),
                scan: Default::default(),
                admin_layout: Arc::new(std::sync::RwLock::new(runtime.layout.clone())),
                peers: runtime.peers.clone(),
                sides: runtime.sides.clone(),
            };
            // Production runs the actor on its own thread, not on a stack already
            // holding the fixture's Agent and ActorRuntime.
            std::thread::spawn(move || actor.run())
                .join()
                .unwrap()
                .unwrap();
            let config = published_config.read().unwrap();
            assert!(config.experimental.turn_optimizer);
            assert!(config.extended_context);
            assert!(!config.fast_mode);
            assert!(!config.slow_mode);
            assert_eq!(config.service_tier, "none");
            let projection = runtime.worker_query_cache.lock().unwrap();
            let state = &projection.state["working_modes"];
            assert_eq!(state["settings"]["turn_optimizer"], true);
            assert_eq!(state["settings"]["extended_context"], true);
            assert_eq!(state["settings"]["fast_mode"], false);
            assert_eq!(state["settings"]["slow_mode"], false);
            assert_eq!(state["settings"]["service_tier"], "none");
            assert_eq!(state["advisor"]["enabled"], true);
            assert_eq!(state["advisor"]["completion_only"], true);
            assert_eq!(state["external_thinking"], true);
            assert_eq!(state["plan"], true);
            assert!(!runtime.active.load(Ordering::SeqCst));
            let sessions: Vec<_> = Session::list_by_activity(runtime.layout, usize::MAX)
                .unwrap()
                .into_iter()
                .filter(|session| session.id != runtime.agent.session().id())
                .collect();
            assert_eq!(
                sessions.len(),
                1,
                "the real actor adds one session alongside the fixture; rebuilds must not fork it"
            );
            assert_eq!(projection.state["session_id"], sessions[0].id);
        },
    );
}

#[test]
fn removed_plan_automation_is_not_an_rpc_mode() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            for enabled in [true, false] {
                let params = json!({"mode":"plan_yolo","enabled":enabled});
                let error = runtime.mode_change(&params).err().unwrap();
                assert_eq!(code(&error), ErrorCode::InvalidParams);
            }
            let state = runtime
                .handle_request(&json!({"method": "get_modes", "params": {}}))
                .unwrap();
            assert_eq!(state["plan"], false);
            assert!(!state.as_object().unwrap().contains_key("plan_yolo_target"));
        },
    );
}

#[test]
fn persistent_mode_validation_refuses_before_publication_and_acp_remains_native_only() {
    with_runtime(
        |_| {},
        |runtime| {
            let params = json!({"mode":"drafter","enabled":true});
            let error = runtime.mode_change(&params).err().unwrap();
            assert_eq!(
                error.downcast_ref::<RequestError>().unwrap().code,
                ErrorCode::UnknownMethod
            );
            runtime.acp = false;
            let before: Vec<_> = runtime
                .layout
                .config_files()
                .iter()
                .map(std::fs::read)
                .collect();
            let error = runtime.mode_change(&params).err().unwrap();
            assert_eq!(
                error.downcast_ref::<RequestError>().unwrap().code,
                ErrorCode::InvalidParams
            );
            let after: Vec<_> = runtime
                .layout
                .config_files()
                .iter()
                .map(std::fs::read)
                .collect();
            for (before, after) in before.iter().zip(after.iter()) {
                assert_eq!(before.as_ref().ok(), after.as_ref().ok());
                assert_eq!(before.is_err(), after.is_err());
            }
            assert_eq!(
                workflows::modes(&runtime.agent)["settings"]["turn_optimizer"],
                false
            );
        },
    );
}

#[test]
fn internal_goal_prompts_are_literal_but_client_send_still_refuses_builtin_commands() {
    for params in [
        json!({"action":"resume"}),
        json!({"action":"budget","token_budget":20}),
        json!({"action":"set","objective":"/goal resume"}),
    ] {
        with_runtime(
            |_| {},
            |runtime| {
                runtime.acp = false;
                runtime
                    .agent
                    .goal_mutate(|state| {
                        state.start("finish the task", Some(10));
                        if params["action"] == "resume" {
                            state.pause().unwrap();
                        }
                    })
                    .unwrap();
                // Cancellation keeps the real turn off the fixture's unreachable backend.
                runtime.flag.store(true, Ordering::SeqCst);
                let result = runtime.handle_request(&json!({"method":"goal","params":params}));
                assert!(
                    result.is_ok(),
                    "goal continuation must enter the normal cancelled turn: {result:?}"
                );
                assert_eq!(result.unwrap()["interrupted"], true);
                let messages = runtime.agent.session().messages();
                let expected = if params["action"] == "budget" {
                    "/goal budget 20"
                } else {
                    "/goal resume"
                };
                assert!(
                    messages
                        .iter()
                        .any(|message| message["role"] == "user" && message["content"] == expected)
                );
                let error = runtime
                    .handle_request(&json!({"method":"send","params":{"text":"/goal resume"}}))
                    .unwrap_err();
                assert_eq!(
                    error.downcast_ref::<RequestError>().unwrap().code,
                    ErrorCode::InvalidParams
                );
            },
        );
    }
}

#[test]
fn strict_slash_send_requires_a_current_custom_command_or_enabled_skill() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let commands = runtime.layout.project_dir.join("commands");
            std::fs::create_dir_all(&commands).unwrap();
            std::fs::write(commands.join("triage.md"), "Triage issue $1 carefully.").unwrap();
            let skill = runtime.layout.skills_dirs()[0].join("dial-slash-fixture");
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(
                skill.join("SKILL.md"),
                "---\nname: dial-slash-fixture\ndescription: Test slash admission.\n---\nRead the notes.\n",
            )
            .unwrap();

            // Cancellation keeps accepted sends off the fixture's unreachable backend.
            runtime.flag.store(true, Ordering::SeqCst);
            for params in [
                json!({"text":"  /unknown-command inspect", "require_slash_command":true}),
                json!({"text":"/skill:unknown-skill inspect", "require_slash_command":true}),
                json!({"text":"/tmp/file.txt inspect", "require_slash_command":true}),
                json!({"text":"inspect /tmp/file.txt", "require_slash_command":true}),
                json!({"text":"/compact", "require_slash_command":true}),
                json!({"text":"/triage 42", "require_slash_command":true, "literal":true}),
                json!({"text":"/triage 42", "require_slash_command":"true"}),
            ] {
                let error = runtime
                    .handle_request(&json!({"method":"send", "params":params}))
                    .unwrap_err();
                assert_eq!(
                    error.downcast_ref::<RequestError>().unwrap().code,
                    ErrorCode::InvalidParams,
                    "{params}: {error:#}"
                );
                assert_eq!(runtime.agent.session().message_count(), 0, "{params}");
                assert!(runtime.agent.session().latest_run().is_none(), "{params}");
            }
            for (params, expected) in [
                (
                    json!({"text":"/triage 42", "require_slash_command":true}),
                    "Triage issue 42 carefully.",
                ),
                (
                    json!({"text":"/skill:dial-slash-fixture check links", "require_slash_command":true}),
                    "Use the \"dial-slash-fixture\" skill (load it with the skill tool first). Task: check links",
                ),
                (
                    json!({"text":"/tmp/file.txt inspect"}),
                    "/tmp/file.txt inspect",
                ),
                (json!({"text":"/triage 42", "literal":true}), "/triage 42"),
            ] {
                runtime.flag.store(true, Ordering::SeqCst);
                let result = runtime
                    .handle_request(&json!({"method":"send", "params":params}))
                    .unwrap();
                assert_eq!(result["interrupted"], true, "{params}");
                let messages = runtime.agent.session().messages();
                let recorded = messages
                    .iter()
                    .rev()
                    .find(|message| message["role"] == "user")
                    .unwrap()["content"]
                    .as_str()
                    .unwrap();
                // Turn preparation can append a skill hint after the expanded instruction.
                assert_eq!(recorded.split("\n\n").next().unwrap(), expected, "{params}");
            }
        },
    );
}

#[test]
fn goal_edits_acquire_local_compute_only_when_they_produce_a_prompt() {
    use crate::agent::modes::goal::Status;
    for (params, paused, expected) in [
        (json!({"action":"get"}), false, Some((Status::Active, 10))),
        (json!({"action":"pause"}), false, Some((Status::Paused, 10))),
        (json!({"action":"drop"}), false, Some((Status::Dropped, 10))),
        (
            json!({"action":"budget","token_budget":20}),
            true,
            Some((Status::Paused, 20)),
        ),
        (json!({"action":"budget","token_budget":20}), false, None),
        (json!({"action":"resume"}), true, None),
        (
            json!({"action":"set","objective":"replacement"}),
            false,
            None,
        ),
    ] {
        with_runtime(
            |config| {
                config.compute_locks = true;
                config.model = "test-local-model".into();
            },
            |runtime| {
                assert!(runtime.config.requires_compute_lock());
                runtime.acp = false;
                runtime
                    .agent
                    .goal_mutate(|state| {
                        state.start("finish the task", Some(10));
                        if paused {
                            state.pause().unwrap();
                        }
                    })
                    .unwrap();
                let before = json!(runtime.agent.modes().goal);
                let saved_before = runtime.agent.session().control_state();

                runtime.flag.store(true, Ordering::SeqCst);
                let result = runtime.handle_request(&json!({"method":"goal","params":params}));
                let after = json!(runtime.agent.modes().goal);
                let saved_after = runtime.agent.session().control_state();
                if let Some((status, budget)) = expected {
                    let reply = result.expect("nonprompt goal edits need no compute lease");
                    assert_eq!(reply["goal"], after);
                    assert_eq!(after["goal"]["status"], json!(status));
                    assert_eq!(after["goal"]["token_budget"], budget);
                    assert_eq!(saved_after["modes"]["goal"], after);
                } else {
                    assert!(
                        result.is_err(),
                        "{params}: compute cancellation must precede publication"
                    );
                    assert_eq!(after, before, "{params}");
                    assert_eq!(saved_after, saved_before, "{params}");
                }
                assert!(runtime.compute.is_none());
                assert!(runtime.agent.session().messages().is_empty());
            },
        );
    }
}

#[test]
fn model_edits_never_silently_skip_requested_preparation() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let before = runtime.agent.session().control_state();
            for (method, value) in [
                ("set_model", json!("true")),
                ("set_model_selection", Value::Null),
            ] {
                let err = runtime
                    .handle_request(&json!({
                        "method":method,
                        "params":{
                            "session_id":runtime.agent.session().id(),"level":"default",
                            "provider":"mlx","model_id":"test","prepare_local_model":value
                        }
                    }))
                    .unwrap_err();
                assert_eq!(
                    err.downcast_ref::<RequestError>().unwrap().code,
                    ErrorCode::InvalidParams,
                    "{method}: {err}"
                );
                assert_eq!(runtime.agent.session().control_state(), before);
                assert!(runtime.compute.is_none());
            }
        },
    );
}

#[test]
fn model_edits_cannot_follow_a_native_session_switch() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let old = runtime.agent.session().id().to_owned();
            runtime.new_session(&json!({})).unwrap();
            for (method, params) in [
                (
                    "set_model",
                    json!({"session_id":old,"provider":"wrong","model_id":"wrong"}),
                ),
                ("set_thinking", json!({"session_id":old,"level":"default"})),
            ] {
                let err = runtime
                    .handle_request(&json!({"method":method,"params":params}))
                    .unwrap_err();
                assert!(err.to_string().contains("active session changed"), "{err}");
            }
        },
    );
}

#[test]
fn recovery_publication_fence_orders_controller_events_and_closes_abandoned_tickets() {
    const CHILD: &str = "DIAL_TEST_RPC_RECOVERY_FENCE_CHILD";
    if std::env::var_os(CHILD).is_some() {
        for case in ["success", "refused", "panic"] {
            with_runtime(
                |_| {},
                |runtime| {
                    runtime.acp = false;
                    let hello = Hello::parse(&json!({"protocol_version":2}), false).unwrap();
                    runtime.worker_out.negotiate(&hello).unwrap();
                    let request = json!({"id":case,"method":"recovery_snapshot","params":{}});
                    let snapshot = runtime.handle_request(&request).unwrap();
                    // Deliberately publish a controller event after capture, before settlement.
                    // Its later ticket must wait behind the recovery response's reserved ticket.
                    assert!(
                        runtime
                            .worker_out
                            .emit(json!({"event":"side_state","publication_case":case}))
                    );
                    if case == "panic" {
                        let reply = runtime.recovery_reply.take().unwrap();
                        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let _reply = reply;
                            panic!("abandon reserved recovery response");
                        }));
                        assert!(panic.is_err());
                        runtime.worker_out.result(
                            &json!(case),
                            Err(coded(ErrorCode::InternalError, "actor panic")),
                        );
                    } else {
                        let result = if case == "refused" {
                            live_snapshot::bounded(snapshot, 1)
                        } else {
                            Ok(snapshot)
                        };
                        runtime.settle_request(&request, &json!(case), result);
                    }
                    runtime
                        .worker_out
                        .writer
                        .drain(Some(Duration::from_secs(5)))
                        .unwrap();
                },
            );
        }
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "rpc::actor::tests::recovery_publication_fence_orders_controller_events_and_closes_abandoned_tickets", "--nocapture", "--format", "terse"])
        .env(CHILD, "1")
        .output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let frames: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| {
            line.find('{')
                .and_then(|start| serde_json::from_str(&line[start..]).ok())
        })
        .collect();
    for case in ["success", "refused", "panic"] {
        let replies: Vec<_> = frames
            .iter()
            .enumerate()
            .filter(|(_, frame)| frame["id"] == case)
            .collect();
        assert_eq!(replies.len(), 1, "one response for {case}: {frames:?}");
        let (reply_position, reply) = replies[0];
        let event_position = frames
            .iter()
            .position(|frame| frame["publication_case"] == case)
            .unwrap();
        match case {
            "success" => {
                assert!(
                    reply_position < event_position,
                    "controller event overtook recovery: {frames:?}"
                );
                assert!(
                    frames[event_position]["seq"].as_u64().unwrap()
                        > reply["result"]["seq"].as_u64().unwrap()
                );
            }
            "refused" => {
                assert!(reply_position < event_position);
                assert_eq!(reply["error"]["code"], "refused");
                assert!(reply.get("result").is_none());
            }
            _ => assert_eq!(reply["error"]["code"], "internal_error"),
        }
    }
}

#[test]
fn retry_replays_literal_goal_and_already_expanded_command_text() {
    for initial in ["goal", "custom"] {
        with_runtime(
            |_| {},
            |runtime| {
                runtime.acp = false;
                runtime.flag.store(true, Ordering::SeqCst);
                let expected = if initial == "goal" {
                    runtime
                        .agent
                        .goal_mutate(|state| {
                            state.start("finish the task", None);
                            state.pause().unwrap();
                        })
                        .unwrap();
                    let result = runtime
                        .handle_request(&json!({"method":"goal","params":{"action":"resume"}}))
                        .unwrap();
                    assert_eq!(result["interrupted"], true);
                    "/goal resume"
                } else {
                    let commands = runtime.layout.project_dir.join("commands");
                    std::fs::create_dir_all(&commands).unwrap();
                    std::fs::write(
                        commands.join("retry-literal.md"),
                        "/compact expanded instruction",
                    )
                    .unwrap();
                    let result = runtime
                        .handle_request(
                            &json!({"method":"send","params":{"text":"/retry-literal"}}),
                        )
                        .unwrap();
                    assert_eq!(result["interrupted"], true);
                    // Replaying history must not rediscover the source command or expand its result.
                    std::fs::write(commands.join("retry-literal.md"), "changed instruction")
                        .unwrap();
                    "/compact expanded instruction"
                };
                let result = runtime.handle_request(&json!({"method":"retry","params":{}}));
                assert!(
                    result.is_ok(),
                    "retry must replay recorded text literally: {result:?}"
                );
                assert_eq!(result.unwrap()["interrupted"], true);
                let messages = runtime.agent.session().messages();
                let users: Vec<_> = messages
                    .iter()
                    .filter(|message| message["role"] == "user")
                    .collect();
                assert_eq!(
                    users.len(),
                    1,
                    "rewind must replace the interrupted attempt"
                );
                assert_eq!(users[0]["content"], expected);
                let error = runtime
                    .handle_request(&json!({"method":"send","params":{"text":expected}}))
                    .unwrap_err();
                assert_eq!(
                    error.downcast_ref::<RequestError>().unwrap().code,
                    ErrorCode::InvalidParams
                );
            },
        );
    }
}

#[test]
fn unattended_send_keeps_prompt_literal_and_does_not_leak_to_the_next_send() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let commands = runtime.layout.project_dir.join("commands");
            std::fs::create_dir_all(&commands).unwrap();
            std::fs::write(commands.join("profile-probe.md"), "expanded instruction").unwrap();

            let invalid = runtime.handle_request(&json!({"method":"send","params":{
                "text":"must not be admitted","unattended":true,"output_schema":{"type":"invalid"}
            }})).unwrap_err();
            assert_eq!(code(&invalid), ErrorCode::InvalidParams);
            assert!(runtime.agent.session().latest_run().is_none());

            // Abort has already arrived, so these requests exercise admission and settlement
            // without contacting the provider.
            runtime.flag.store(true, Ordering::SeqCst);
            for unattended in [true, false] {
                let reply = runtime
                    .handle_request(&json!({"method":"send","params":{
                        "text":"/profile-probe","unattended":unattended
                    }}))
                    .unwrap();
                assert_eq!(reply["interrupted"], true);
                assert_eq!(reply.get("completed").is_some(), unattended);
                assert_eq!(reply.get("usage").is_some(), unattended);
                assert!(!runtime.agent.modes().launch.unattended);
                assert!(!runtime.ui.unattended);
            }
            let messages = runtime.agent.session().messages();
            let user_text: Vec<_> = messages
                .iter()
                .filter(|row| row["role"] == "user")
                .map(|row| row["content"].as_str().unwrap())
                .collect();
            assert_eq!(user_text, ["/profile-probe", "expanded instruction"]);
        },
    );
}

#[test]
fn guest_retry_refuses_before_rewinding_local_history() {
    with_runtime(
        |_| {},
        |runtime| {
            use crate::collab::{guest::Guest, room};
            struct Cleanup;
            impl Drop for Cleanup {
                fn drop(&mut self) {
                    let _ = room::leave();
                }
            }
            let _cleanup = Cleanup;
            runtime.acp = false;
            runtime
                .agent
                .session_mut()
                .append(json!({"role":"user","content":"local interrupted instruction"}))
                .unwrap();
            let before = runtime.agent.session().messages();
            let session = runtime.agent.session().id().to_owned();
            room::with(|slot| {
                assert!(slot.is_none());
                *slot = Some(room::Room::Guest(Guest::fixture(&[])));
            });
            let error = runtime
                .handle_request(&json!({"method":"retry","params":{}}))
                .unwrap_err();
            assert_eq!(
                error.downcast_ref::<RequestError>().unwrap().code,
                ErrorCode::Refused
            );
            assert_eq!(runtime.agent.session().id(), session);
            assert_eq!(runtime.agent.session().messages(), before);
        },
    );
}

#[test]
fn maintenance_yields_when_any_actor_request_is_active() {
    with_runtime(
        |_| {},
        |runtime| {
            assert!(runtime.ui.maintenance_ready());
            runtime.active.store(true, Ordering::SeqCst);
            assert!(
                !runtime.ui.maintenance_ready(),
                "queued non-turn actor requests must make idle maintenance yield"
            );
            runtime.active.store(false, Ordering::SeqCst);
            assert!(runtime.ui.maintenance_ready());
        },
    );
}

#[test]
fn query_snapshot_matches_actor_modes_goal_and_evidence_queries() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let mut projection = QueryProjection::default();
            query_snapshot(&runtime.agent, &mut projection);
            assert_eq!(
                super::modes_reply(&projection).unwrap(),
                runtime
                    .handle_request(&json!({"method": "get_modes", "params": {}}))
                    .unwrap()
            );
            assert_eq!(
                super::goal_get_reply(&projection).unwrap(),
                runtime
                    .handle_request(&json!({"method": "goal", "params": {"action": "get"}}))
                    .unwrap()
            );
            for action in ["turns", "model_request", "checks"] {
                let params = json!({"action": action});
                assert_eq!(
                    diagnostics::cached(&projection.evidence, &params).unwrap(),
                    runtime
                        .handle_request(&json!({"method": "evidence", "params": params}))
                        .unwrap(),
                    "evidence action {action}"
                );
            }
        },
    );
}

#[test]
fn a_goal_set_by_the_running_request_can_be_paused_from_its_snapshot() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            // Cancellation keeps the real turn off the fixture's unreachable backend.
            runtime.flag.store(true, Ordering::SeqCst);
            runtime
                .agent
                .goal_mutate(|state| state.start("ship it", None))
                .unwrap();
            runtime
                .handle_request(
                    &json!({"method":"goal","params":{"action":"budget","token_budget":500}}),
                )
                .unwrap();
            runtime
                .handle_request(&json!({"method":"send","params":{"text":"go"}}))
                .unwrap();
            // The request has not settled, so clients still see its turn running.
            let edit = {
                let projection = runtime.worker_query_cache.lock().unwrap();
                assert!(projection.turn_running);
                super::super::goal_edit_during_turn(&projection, &json!({"action": "pause"}))
            };
            assert_eq!(edit.unwrap().unwrap()["goal"]["goal"]["status"], "paused");
            runtime.agent.apply_queued_goal_edits().unwrap();
            let goal = json!(runtime.agent.modes().goal);
            assert_eq!(goal["goal"]["status"], "paused");
            assert_eq!(goal["goal"]["token_budget"], 500);
            assert_eq!(
                runtime.agent.session().control_state()["modes"]["goal"],
                goal
            );
        },
    );
}

#[test]
fn run_shell_refuses_timeouts_outside_the_user_shell_limits() {
    with_runtime(
        |_| {},
        |runtime| {
            runtime.acp = false;
            let max = crate::app::USER_SHELL_MAX_TIMEOUT_SECS;
            for (timeout, named) in [
                (json!(0), "timeout_secs"),
                (json!(max + 1), "timeout_secs"),
                (json!(-1), "timeout_secs"),
                (json!("30"), "timeout_secs"),
                // Accepted limits get as far as the missing command.
                (json!(1), "command"),
                (json!(max), "command"),
                (Value::Null, "command"),
            ] {
                let error = runtime
                    .run_shell(&json!({"command": " ", "timeout_secs": timeout}), false)
                    .unwrap_err();
                assert_eq!(
                    error.downcast_ref::<RequestError>().unwrap().code,
                    ErrorCode::InvalidParams
                );
                assert!(error.to_string().contains(named), "{timeout}: {error}");
            }
        },
    );
}

/// Serve one OpenAI-style image reply on loopback.
fn image_server() -> (String, std::thread::JoinHandle<String>) {
    use std::io::{BufRead, BufReader, Read, Write};
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let served = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let mut length = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
            if line.trim().is_empty() {
                break;
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let reply = json!({"data":[{"b64_json":PNG}]}).to_string();
        write!(
            reader.into_inner(),
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
            reply.len()
        )
        .unwrap();
        String::from_utf8(body).unwrap()
    });
    (base, served)
}

#[test]
fn generate_image_runs_the_shared_owner_under_session_policy() {
    let (base, served) = image_server();
    with_runtime(
        |config| {
            config.user_dir = config.state_dir.join("image-user");
            config.image.base_url = base;
            config.image.model = "fixture-image".into();
            // An explicit API needs no key on loopback.
            config.image.api = Some(crate::llm::profiles::ImageGenerationApi::Images);
        },
        |runtime| {
            runtime.acp = false;
            let (writer, events) = crate::output::StdoutWriter::memory_only(64 * 1024);
            runtime.ui.out.writer = writer;
            let request = |params: Value| json!({"method":"generate_image","params":params});
            let code = |result: Result<Value>| {
                let error = result.unwrap_err();
                error
                    .downcast_ref::<RequestError>()
                    .unwrap_or_else(|| panic!("uncoded: {error:#}"))
                    .code
            };
            let kite = request(json!({"action":"generate","prompt":"a red kite"}));
            assert_eq!(code(runtime.handle_request(&kite)), ErrorCode::Refused);
            runtime.ui.out.output.lock().unwrap().interactive = true;
            for params in [
                json!({"action":"generate","prompt":" "}),
                json!({"action":"edit","prompt":"brighter"}),
                json!({"action":"gif","prompt":"spin","source":"a.png"}),
                json!({"action":"settings","prompt":"x"}),
                json!({"action":"generate","prompt":"x","output":"chosen.png"}),
            ] {
                let result = runtime.handle_request(&request(params.clone()));
                assert_eq!(code(result), ErrorCode::InvalidParams, "{params}");
            }
            runtime.agent.set_plan_mode(true);
            assert_eq!(code(runtime.handle_request(&kite)), ErrorCode::Refused);
            runtime.agent.set_plan_mode(false);

            let reply = runtime.handle_request(&kite).unwrap();
            assert_eq!(reply["is_error"], false, "{reply}");
            let output = reply["output"].as_str().unwrap();
            assert!(output.starts_with("image-a-red-kite."), "{reply}");
            assert!(runtime.agent.workspace().root().join(output).is_file());
            let mut names = Vec::new();
            while let Ok(frame) = events.recv_timeout(std::time::Duration::ZERO) {
                let event: Value = serde_json::from_slice(&frame).unwrap();
                names.extend(event["event"].as_str().map(str::to_owned));
            }
            for expected in ["tool_call", "tool_result", "generated_image"] {
                assert!(names.iter().any(|name| name == expected), "{names:?}");
            }
        },
    );
    assert!(served.join().unwrap().contains("a red kite"));
}

#[test]
fn a_fired_watch_starts_one_turn_for_an_idle_interactive_client() {
    use crate::llm::fake;
    let sse = |delta: Value, finish: &str| {
        fake::Script::Sse(format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":delta,"finish_reason":finish}]})
        ))
    };
    let call = |id: &str, name: &str, args: Value| {
        sse(
            json!({"tool_calls":[{"index":0,"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}}]}),
            "tool_calls",
        )
    };
    let server = fake::serve_chat_with_optional_probes(vec![
        call("c1", "tools", json!({"action":"load","names":["bg"]})),
        call(
            "c2",
            "jobs",
            json!({"action":"watch","name":"deploy","after_secs":1}),
        ),
        sse(json!({"content":"Watching."}), "stop"),
        sse(json!({"content":"The timer fired."}), "stop"),
    ]);
    with_runtime_at(
        &format!("{}/v1", server.url),
        |config| {
            config.integrations = vec!["monitor".into()];
            config.coordination.enabled = false;
            config.verification.enabled = false;
        },
        |runtime| {
            runtime.acp = false;
            runtime.agent.set_skillful(Some(false)).unwrap();
            let armed = runtime
                .handle_request(
                    &json!({"method":"send","params":{"text":"Tell me when the timer fires"}}),
                )
                .unwrap();
            assert_eq!(armed["text"], "Watching.");
            assert_eq!(armed["watching"], true, "{armed}");
            let deadline = Instant::now() + std::time::Duration::from_secs(5);
            while Instant::now() < deadline && !runtime.agent.monitor_wake_pending() {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            assert_eq!(
                runtime.wake_due().unwrap(),
                None,
                "only interactive clients get unrequested turns"
            );
            runtime.ui.out.output.lock().unwrap().interactive = true;
            runtime.worker_prompt_queued.store(true, Ordering::SeqCst);
            assert_eq!(runtime.wake_due().unwrap(), None, "a prompt goes first");
            runtime.worker_prompt_queued.store(false, Ordering::SeqCst);
            assert_eq!(runtime.wake_due().unwrap(), Some(MONITOR_WAKE));
            let reply = runtime
                .handle_request(&json!({"method":MONITOR_WAKE,"_collaboration":true}))
                .unwrap();
            assert_eq!(reply["text"], "The timer fired.");
            assert!(reply["watching"].is_null(), "{reply}");
            assert_eq!(runtime.wake_due().unwrap(), None, "one wake per watch");
            assert!(
                runtime
                    .handle_request(&json!({"method":MONITOR_WAKE}))
                    .is_err(),
                "a client cannot ask for a wake"
            );
        },
    );
}
