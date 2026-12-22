use super::*;

#[test]
fn compaction_summary_role_chatgpt_does_not_inject_output_limits() {
    for assigned in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        llm::chatgpt::test_account(home.path(), false);
        let output = json!({"type":"message","role":"assistant","status":"completed",
            "content":[{"type":"output_text","text":"summary","annotations":[]}]});
        let server = llm::fake::serve(vec![llm::fake::Script::Sse(format!(
            "data: {}\n\ndata: {}\n\n",
            json!({"type":"response.output_text.delta","delta":"summary"}),
            json!({"type":"response.completed","response":{"status":"completed","output":[output],"usage":{"input_tokens":10,"output_tokens":2}}})
        ))]);
        let profile = llm::profiles::ModelProfile {
            provider: "chatgpt".into(),
            model: "account-model".into(),
            ..Default::default()
        };
        let mut config = Config {
            provider: Some("chatgpt".into()),
            model: "account-model".into(),
            user_dir: home.path().to_path_buf(),
            model_profile: Some("plan".into()),
            ..Default::default()
        };
        config.model_profiles.insert("plan".into(), profile.clone());
        if assigned {
            config
                .model_roles
                .insert("small".into(), config.selection());
        }
        let backend = || {
            let mut backend = Backend::new(
                ProviderKind::ChatGpt {
                    model: "account-model".into(),
                    user_dir: home.path().to_path_buf(),
                },
                Default::default(),
                5,
            )
            .with_session_id("role-compaction")
            .with_profile(profile.clone());
            backend.chatgpt_url = Some(format!("{}/codex/responses", server.url));
            backend
        };
        let version = Version {
            id: 0,
            parent: None,
            kind: "config".into(),
            harness: config.harness.clone(),
            adapter: None,
            status: "active".into(),
        };
        let mut agent =
            Agent::hermetic(&config, backend(), &version, workspace.path(), None, None).unwrap();
        if assigned {
            agent.role_backends.insert("small".into(), backend());
        }
        let mut main = agent.backend.take().unwrap();
        let request = Chat {
            messages: vec![json!({"role":"user","content":"Summarize."})],
            tools: vec![],
            temperature: 0.0,
            max_tokens: 64,
            seed: None,
        };
        assert_eq!(
            agent
                .role_chat(
                    &mut main,
                    "small",
                    llm::usage::Purpose::Compaction,
                    &request,
                    &mut NullUi,
                )
                .unwrap(),
            "summary"
        );
        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        let body = llm::fake::body(&requests[0]);
        for field in ["max_tokens", "max_output_tokens", "temperature", "top_p"] {
            assert!(
                body.get(field).is_none(),
                "assigned={assigned}, {field}: {body}"
            );
        }
        assert!(main.model_profile().unwrap().max_tokens.is_none());
        assert!(config.active_model_profile().unwrap().max_tokens.is_none());
    }
}

#[test]
fn auxiliary_output_budget_preserves_endpoint_caps_and_selected_profiles() {
    let backend = Backend::new(
        ProviderKind::Endpoint {
            base_url: "http://127.0.0.1:9/v1".into(),
            model: "test".into(),
            api_key: None,
        },
        Default::default(),
        5,
    )
    .with_profile(llm::profiles::ModelProfile {
        provider: "openai".into(),
        model: "test".into(),
        max_tokens: Some(1024),
        ..Default::default()
    });
    let selected = llm::profiles::ModelProfile {
        max_tokens: Some(32),
        ..backend.model_profile().unwrap().clone()
    };
    assert_eq!(
        backend
            .bounded_request_profile(None, 64)
            .unwrap()
            .max_tokens,
        Some(64)
    );
    assert_eq!(
        backend
            .bounded_request_profile(Some(&selected), 64)
            .unwrap()
            .max_tokens,
        Some(32)
    );
    assert_eq!(
        backend.bounded_request_profile(None, 0).unwrap().max_tokens,
        Some(1024)
    );
    assert_eq!(backend.model_profile().unwrap().max_tokens, Some(1024));
}

#[test]
fn semantic_index_budget_is_bounded_without_raising_configured_caps() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(temp.path()).unwrap();
    let request = crate::tools::code::navigation::semantic_request(
        &workspace,
        &json!({"query":"rank source evidence", "ranking":"semantic"}),
    )
    .unwrap()
    .unwrap();
    for (configured, expected) in [(0, 512), (32, 32), (512, 512), (32_000, 512)] {
        let chat = semantic_chat(&request, configured);
        assert_eq!(chat.max_tokens, expected);
        assert!(chat.tools.is_empty());
        assert_eq!(chat.messages[0]["content"], request.system);
        assert_eq!(chat.messages[1]["content"], request.prompt);
    }
}

#[test]
fn empty_semantic_find_skips_model_admission() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let request = retrieval_request(
        &workspace,
        "find",
        &json!({"query":"absent", "ranking":"semantic"}),
        &std::sync::atomic::AtomicBool::new(false),
    )
    .unwrap()
    .unwrap();
    let output = request
        .rank(32, |_| panic!("unexpected model call"))
        .unwrap();
    assert!(!output.is_error);
    assert!(output.text.contains("semantic model was not invoked"));
}

#[test]
fn retained_evidence_ranking_uses_index_only_chat_and_no_lsp_supplement() {
    use crate::runtime::evidence::{
        Evidence, EvidenceContext, EvidenceKind, Location, Method, Representation,
    };
    use crate::storage::artifact::ArtifactStore;
    let dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path())
        .unwrap()
        .with_artifacts(ArtifactStore::new(state.path()).unwrap());
    let bytes = b"The timeout is five seconds.";
    let evidence = Evidence {
        source: "requirements.txt".into(),
        location: Location::Whole,
        method: Method::Read,
        producer: "test/source".into(),
        kind: EvidenceKind::Observation,
        summary: "Captured requirements".into(),
        representation: Representation::of_bytes("text/plain", bytes),
        limitations: vec![],
        context: EvidenceContext::default(),
    };
    let reference = workspace
        .artifacts()
        .unwrap()
        .retain_evidence(&evidence, bytes)
        .unwrap();
    let args = json!({"action":"search", "query":"timeout", "references":[reference], "ranking":"semantic"});
    let request = retrieval_request(
        &workspace,
        "evidence",
        &args,
        &std::sync::atomic::AtomicBool::new(false),
    )
    .unwrap()
    .unwrap();
    assert!(request.has_candidates());
    assert!(request.supplementary(&args).unwrap().is_none());
    assert!(
        request
            .rank(32, |_| Ok(r#"{"indices":[9999]}"#.into()))
            .is_err()
    );
    let output = request
        .rank(32, |chat| {
            assert_eq!(chat.max_tokens, 32);
            assert!(chat.tools.is_empty());
            Ok(r#"{"indices":[0]}"#.into())
        })
        .unwrap();
    assert!(output.text.contains("five seconds"), "{}", output.text);
    assert!(
        retrieval_request(
            &workspace,
            "evidence",
            &json!({"action":"search","query":"timeout","references":[reference]}),
            &std::sync::atomic::AtomicBool::new(false)
        )
        .unwrap()
        .is_none()
    );
    // Other evidence actions never rank.
    assert!(
        retrieval_request(
            &workspace,
            "evidence",
            &json!({"action":"inspect","reference":reference}),
            &std::sync::atomic::AtomicBool::new(false)
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn cancelled_role_request_never_initializes_a_backend_or_sends_a_request() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    let server = llm::fake::serve(vec![]);
    with_agent("", |agent| {
        agent.interrupt.store(true, Ordering::SeqCst);
        // No session identity: cancellation must precede even backend/cache validation.
        let mut main = Backend::new(
            ProviderKind::Endpoint {
                base_url: format!("{}/v1", server.url),
                model: "test".into(),
                api_key: None,
            },
            Default::default(),
            5,
        );
        let chat = Chat {
            messages: vec![json!({"role":"user","content":"Decide"})],
            tools: vec![],
            temperature: 0.0,
            max_tokens: 64,
            seed: None,
        };
        let error = agent
            .role_chat(
                &mut main,
                "small",
                llm::usage::Purpose::Judgment,
                &chat,
                &mut NullUi,
            )
            .unwrap_err();
        assert!(error.to_string().contains("cancelled"), "{error:#}");
        assert!(agent.role_backends.is_empty());
    });
    assert!(server.requests().is_empty());
}

#[test]
fn reused_role_thinking_is_scoped_to_the_request_not_the_loaded_model() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    use llm::profiles::{ModelCapabilities, ModelProfile, ReasoningApi, ReasoningEffort};
    for reuse in [false, true] {
        let server = llm::fake::serve(vec![llm::fake::Script::Sse(format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]})
        ))]);
        let main_provider = "mlx";
        let endpoint = "";
        let overlay = format!(
            r#"
provider='{main_provider}'
model='test'
{endpoint}
model_profile='reasoning'
[model_profiles.reasoning]
provider='{main_provider}'
model='test'
reasoning_effort='low'
[model_profiles.reasoning.capabilities]
reasoning='openai-effort'
reasoning_efforts=['none','low','high']
[model_roles.small]
provider='{main_provider}'
model='{}'
thinking='high'
[assistance.local]
side_models='reuse_main'
"#,
            if reuse { "other-model" } else { "test" }
        );
        with_agent(&overlay, |agent| {
            assert!(agent.role_selection("small").is_none());
            let profile = ModelProfile {
                provider: main_provider.into(),
                model: "test".into(),
                reasoning_effort: Some(ReasoningEffort::None),
                thinking: Some(false),
                max_tokens: Some(1024),
                capabilities: ModelCapabilities {
                    reasoning: ReasoningApi::OpenaiEffort,
                    reasoning_efforts: vec![
                        ReasoningEffort::None,
                        ReasoningEffort::Low,
                        ReasoningEffort::High,
                    ],
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut backend = Backend::new(
                ProviderKind::Endpoint {
                    base_url: format!("{}/v1", server.url),
                    model: "test".into(),
                    api_key: None,
                },
                Default::default(),
                5,
            )
            .with_profile(profile.clone())
            .with_session_id(agent.session().id());
            backend.next_request_profile(Some(profile.clone()));
            let request = Chat {
                messages: vec![json!({"role":"user","content":"Decide"})],
                tools: vec![],
                temperature: 0.0,
                max_tokens: 64,
                seed: None,
            };
            assert_eq!(
                agent
                    .role_chat(
                        &mut backend,
                        "small",
                        llm::usage::Purpose::Judgment,
                        &request,
                        &mut NullUi
                    )
                    .unwrap(),
                "ok"
            );
            let requests = server.requests();
            let body = llm::fake::body(requests.last().unwrap());
            assert_eq!(body["reasoning_effort"], "high");
            assert_eq!(body["max_tokens"], 64);
            assert_eq!(
                backend.compaction_profile().unwrap().reasoning_effort,
                Some(ReasoningEffort::None)
            );
            assert_eq!(
                backend.model_profile().unwrap().reasoning_effort,
                Some(ReasoningEffort::None)
            );
        });
    }
}

#[test]
fn auxiliary_role_waits_cancellably_for_its_actual_provider_slot() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    struct QueuedUi {
        cancel: Arc<AtomicBool>,
        queued: bool,
    }
    impl Ui for QueuedUi {
        fn notice(&mut self, text: &str) {
            if text == crate::agent::model::provider_slots::QUEUED_NOTICE {
                self.queued = true;
                self.cancel.store(true, Ordering::SeqCst);
            }
        }
    }
    for mode in ["fallback", "assigned", "reuse_main"] {
        let server = llm::fake::serve(vec![]);
        let overlay = format!(
            "provider='openai'\nmodel='fixture'\n[model_roles.small]\nprovider='openai'\nmodel='side'\nbase_url='{}/v1'\n",
            server.url
        );
        let overlay = match mode {
            "assigned" => overlay,
            "reuse_main" => "provider='mlx'\nmodel='fixture'\n[model_roles.small]\nprovider='mlx'\nmodel='other'\n[assistance.local]\nside_models='reuse_main'\n".to_owned(),
            _ => String::new(),
        };
        with_agent(&overlay, |agent| {
            assert_eq!(agent.role_selection("small").is_some(), mode == "assigned");
            let route = if mode == "assigned" {
                agent.auth_config.for_role("small")
            } else {
                agent.auth_config.clone()
            };
            let cancel = Arc::new(AtomicBool::new(false));
            let _held = crate::agent::model::provider_slots::acquire(&route, &cancel).unwrap();
            let mut main = Backend::new(
                ProviderKind::Endpoint {
                    base_url: format!("{}/v1", server.url),
                    model: "fixture".into(),
                    api_key: None,
                },
                Default::default(),
                5,
            )
            .with_session_id(agent.session().id());
            let request = index_chat("Return text", "Decide", 64);
            let mut ui = QueuedUi {
                cancel: cancel.clone(),
                queued: false,
            };
            let result = agent.bounded_role_chat_with_cancel(
                &mut main,
                "small",
                llm::usage::Purpose::Judgment,
                &request,
                &mut ui,
                (2, cancel),
            );
            assert!(
                result.is_err(),
                "request bypassed its occupied provider slot"
            );
            assert!(ui.queued, "{mode} did not wait for the actual route");
            assert_eq!(
                agent.efficiency_metrics.backend_operations.borrow()["role_provider_slot_wait"]
                    .calls,
                1
            );
        });
        assert!(
            server.requests().is_empty(),
            "queued auxiliary request reached the provider"
        );
    }
}
