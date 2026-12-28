use super::*;

fn mode_settings(config: &crate::config::Config, params: &Value) -> Result<Option<ModeSettings>> {
    super::mode_settings(config, &parse(params)?)
}

#[test]
fn strict_requests_refuse_ignored_fields_and_invalid_values() {
    for request in [
        json!({"mode":"vibe","enabled":true,"confirm":true}),
        json!({"mode":"plan","enabled":"yes"}),
        json!({"mode":"prewalk","action":"arm"}),
        json!({"mode":"unknown","enabled":true}),
    ] {
        assert!(parse::<ModeRequest>(&request).is_err(), "{request}");
    }
    assert!(parse::<SideRequest>(&json!({"action":"cancel","thread_id":"1"})).is_err());
}

#[test]
fn goal_requests_refuse_invalid_inputs_and_completion_bypass() {
    for params in [
        json!({"action":"set","objective":" "}),
        json!({"action":"set","objective":"replacement","token_budget":0}),
        json!({"action":"budget","token_budget":0}),
        json!({"action":"guided","idea":"  "}),
        json!({"action":"complete"}),
        json!({"action":"pause","objective":"ignored"}),
    ] {
        let error = parse::<GoalRequest>(&params)
            .and_then(|request| goal_edit(&request).map(|_| ()))
            .unwrap_err();
        assert_eq!(
            error
                .downcast_ref::<super::super::RequestError>()
                .unwrap()
                .code,
            ErrorCode::InvalidParams,
            "{params}",
        );
    }
}

#[test]
fn side_management_needs_no_live_agent_and_missing_context_is_coded() {
    let mut state = SideThreadState::default();
    assert_eq!(
        side(&mut state, None, &json!({"action":"list"})).unwrap()["threads"],
        json!([])
    );
    assert_eq!(
        side(&mut state, None, &json!({"action":"cancel"})).unwrap()["cancelled"],
        false
    );
    for (params, expected) in [
        (json!({"action":"ask","question":"why"}), ErrorCode::Busy),
        (
            json!({"action":"ask","question":" "}),
            ErrorCode::InvalidParams,
        ),
        (
            json!({"action":"open","thread_id":"missing"}),
            ErrorCode::NotFound,
        ),
        (json!({"action":"answer"}), ErrorCode::NotFound),
    ] {
        let error = side(&mut state, None, &params).unwrap_err();
        assert_eq!(
            error
                .downcast_ref::<super::super::RequestError>()
                .unwrap()
                .code,
            expected,
            "{params}"
        );
    }
}

#[test]
fn persistent_modes_preserve_scope_and_tier_ownership() {
    use crate::config::settings_store::{Change, Scope};
    let config = crate::config::Config {
        provider: Some("openai".into()),
        slow_mode: true,
        ..Default::default()
    };
    for (request, scope, path) in [
        (
            json!({"mode":"drafter","enabled":true}),
            Scope::Project,
            "experimental.turn_optimizer",
        ),
        (
            json!({"mode":"extended_context","enabled":false}),
            Scope::Global,
            "extended_context",
        ),
        (
            json!({"mode":"fast","state":"on"}),
            Scope::Global,
            "fast_mode",
        ),
        (
            json!({"mode":"fast","state":"ultra"}),
            Scope::Global,
            "service_tier",
        ),
        (
            json!({"mode":"slow","enabled":false}),
            Scope::Global,
            "slow_mode",
        ),
    ] {
        let (actual_scope, changes) = mode_settings(&config, &request).unwrap().unwrap();
        assert_eq!(actual_scope, scope, "{request}");
        assert_eq!(changes.len(), 1, "{request}");
        assert!(matches!(&changes[0], Change::Set { path: actual, .. } if actual == path));
    }
    assert!(
        mode_settings(&config, &json!({"mode":"advisor","state":"completion"}))
            .unwrap()
            .is_none()
    );
}

#[test]
fn advertised_tiers_match_enable_requests() {
    for provider in ["mlx", "openai", "anthropic", "google", "google-vertex"] {
        let config = crate::config::Config {
            provider: Some(provider.into()),
            ..Default::default()
        };
        let support = tier_support(&config);
        assert_eq!(support["provider"], provider);
        for (key, request) in [
            ("fast", json!({"mode":"fast","state":"on"})),
            ("ultra", json!({"mode":"fast","state":"ultra"})),
            ("slow", json!({"mode":"slow","enabled":true})),
        ] {
            assert_eq!(support[key], mode_settings(&config, &request).is_ok());
        }
    }
}

#[test]
fn unsupported_tiers_are_coded_refusals_and_off_is_always_available() {
    for (provider, request) in [
        ("mlx", json!({"mode":"fast","state":"on"})),
        ("anthropic", json!({"mode":"fast","state":"ultra"})),
        ("anthropic", json!({"mode":"slow","enabled":true})),
    ] {
        let config = crate::config::Config {
            provider: Some(provider.into()),
            ..Default::default()
        };
        let error = mode_settings(&config, &request).err().unwrap();
        assert_eq!(
            error
                .downcast_ref::<super::super::RequestError>()
                .unwrap()
                .code,
            ErrorCode::Refused
        );
        for off in [
            json!({"mode":"fast","state":"off"}),
            json!({"mode":"slow","enabled":false}),
        ] {
            assert!(mode_settings(&config, &off).unwrap().is_some());
        }
    }
}

#[test]
fn mode_preferences_reject_malformed_requests_before_planning() {
    let config = crate::config::Config::default();
    for request in [
        json!({"mode":"drafter","enabled":true,"scope":"global"}),
        json!({"mode":"fast","enabled":true}),
        json!({"mode":"fast","state":"priority"}),
        json!({"mode":"advisor","state":"toggle"}),
        json!({"mode":"external_thinking","enabled":"yes"}),
        json!({"mode":"extended_context"}),
    ] {
        let error = mode_settings(&config, &request).err().unwrap();
        assert_eq!(
            error
                .downcast_ref::<super::super::RequestError>()
                .unwrap()
                .code,
            ErrorCode::InvalidParams,
            "{request}"
        );
    }
}

#[test]
fn toggle_uses_owner_config_and_profile_off_only_removes_project_override() {
    use crate::config::settings_store::{Change, Scope};
    for current in [false, true] {
        let mut config = crate::config::Config::default();
        config.experimental.turn_optimizer = current;
        let (scope, changes) =
            mode_settings(&config, &json!({"mode":"drafter", "enabled":"toggle"}))
                .unwrap()
                .unwrap();
        assert_eq!(scope, Scope::Project);
        assert!(
            matches!(changes.as_slice(), [Change::Set { path, value }] if path == "experimental.turn_optimizer" && value.as_bool() == Some(!current))
        );
    }
    let config = crate::config::Config::default();
    let (scope, changes) = mode_settings(&config, &json!({"mode":"profile", "name":"off"}))
        .unwrap()
        .unwrap();
    assert_eq!(scope, Scope::Project);
    assert!(matches!(changes.as_slice(), [Change::Remove { path }] if path == "model_profile"));
    assert!(mode_settings(&config, &json!({"mode":"profile", "name":"missing"})).is_err());
}
