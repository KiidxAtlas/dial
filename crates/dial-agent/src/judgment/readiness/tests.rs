use super::*;

#[test]
fn decision_probe_accepts_only_listed_choices_and_keeps_steering_separate() {
    for (reply, state) in [
        (r#"{"choice":"blue"}"#, ReadinessState::Ready),
        (r#"{"choice":"red"}"#, ReadinessState::Unverified),
        ("blue", ReadinessState::Unverified),
    ] {
        for (provider, steer) in [
            (typesafe::PROVIDER, false),
            (crate::config::omni::PROVIDER, true),
            ("openai", true),
        ] {
            let result = choice_readiness(reply, capabilities(provider));
            assert_eq!(result.state, state);
            let caps = result.capabilities.unwrap();
            assert_eq!(caps.active_message_steering, Some(steer));
            assert_eq!(
                caps.shared_judgment,
                (state == ReadinessState::Ready).then_some(true)
            );
        }
    }
}

#[test]
fn omni_verification_probes_the_selected_service_even_with_a_cached_choice() {
    use super::super::{cache, key_for, now_secs};
    use crate::config::paths::Layout;
    use crate::llm::{fake, model_config::ModelSelection};
    use serde_json::json;

    let home = tempfile::tempdir().unwrap();
    let layout = Layout {
        user_dir: home.path().to_path_buf(),
        project_root: home.path().to_path_buf(),
        project_dir: home.path().to_path_buf(),
        state_dir: home.path().to_path_buf(),
    };
    let cache = cache::Cache::open(&cache::default_path(home.path()).unwrap(), 60, 10).unwrap();
    let mut entry = ModelEntry {
        selection: ModelSelection::new(crate::config::omni::PROVIDER, crate::config::omni::MODEL),
        label: "Omni".into(),
        source: "decision".into(),
        available: true,
        metadata: Default::default(),
    };
    for (choice, expected) in [
        ("blue", ReadinessState::Ready),
        ("invalid", ReadinessState::Unverified),
    ] {
        let service = fake::serve(vec![fake::json(
            200,
            &json!({"answers":{"choice":{"choice":choice}}}),
        )]);
        let main = fake::serve(vec![]);
        let mut config: Config = serde_json::from_value(json!({
            "provider":"lm-studio", "model":"main", "endpoint":{"base_url": format!("{}/v1", main.url)},
        })).unwrap();
        config.user_dir = home.path().to_path_buf();
        entry.selection.base_url = Some(service.url.clone());
        config
            .model_roles
            .insert("decision".into(), entry.selection.clone());
        cache
            .put(
                &key_for(&super::super::omni_identity(&config).unwrap(), &QUESTION),
                "blue",
                now_secs(),
            )
            .unwrap();
        let readiness = verify_decision_role(&VerifyContext {
            role: Role::Decision,
            entry: &entry,
            config: &config,
            layout: &layout,
            cancel: Default::default(),
        });
        assert_eq!(readiness.state, expected, "{readiness:?}");
        let requests = service.requests();
        assert_eq!(requests.len(), 1);
        assert!(fake::request_line(&requests[0]).starts_with("POST /v1/systemone"));
        assert!(main.requests().is_empty());
    }
}
