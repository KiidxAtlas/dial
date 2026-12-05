use super::super::{decode, encode, project_with, route_eligible};
use crate::{
    agent::{
        NullUi, run::tool_exposure::default_offer_tests::with_default_agent, safety::approval,
    },
    config::types::{Approval, Config},
    llm::ToolCall,
    storage::experience::Experience,
    tools::{
        self, Workspace,
        integrations::ext::{Registry, ToolContext},
    },
};
use serde_json::{Value, json};
use std::sync::Arc;

fn call(name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        id: "fixed-extra-test".into(),
        name: name.into(),
        arguments,
        malformed_arguments: false,
    }
}

#[test]
fn evidence_capture_keeps_source_policy_and_separates_experiment_control() {
    let dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let source = dir.path().join("private.txt");
    std::fs::write(&source, "private evidence fixture").unwrap();
    let workspace = Workspace::new(dir.path())
        .unwrap()
        .with_policy(tools::exec::sandbox::Policy::Strict {
            deny_read: vec![source],
            extra_write: vec![],
            allow_network: false,
            serial_ports: false,
        })
        .with_artifacts(crate::storage::artifact::ArtifactStore::new(state.path()).unwrap());
    let config = Config::default();
    let mut registry = Registry::new();
    for owner in tools::knowledge::evidence::tools(&config)
        .into_iter()
        .chain(tools::knowledge::notebook::tools(&config))
        .chain(tools::knowledge::autoresearch::tools(&config))
    {
        registry.register(owner);
    }
    let owner = registry.get("evidence").unwrap();
    let schemas = || vec![owner.schema()];
    let mut projected = schemas();
    project_with(&mut projected, |_| true, Some(&registry));
    assert_eq!(projected.len(), 2);
    assert!(
        !projected
            .iter()
            .any(|schema| schema["function"]["name"] == "evidence")
    );
    let capture = json!({"action":"evidence","operation":"capture","path":"private.txt"});
    let mut request = call("read", capture.clone());
    decode(&mut request, &projected).unwrap();
    assert_eq!(
        (request.name.as_str(), &request.arguments),
        (
            "evidence",
            &json!({"action":"capture","path":"private.txt"})
        )
    );
    let output = owner.call(
        &ToolContext {
            workspace: &workspace,
            config: &config,
            mutation_authorizer: None,
            confirm: None,
        },
        &request.arguments,
    );
    assert!(
        output.is_error && output.text.contains("denied by workspace read policy"),
        "{}",
        output.text
    );
    encode(&mut request);
    assert_eq!(request.arguments, capture);

    let mut evidence_only = schemas();
    project_with(
        &mut evidence_only,
        |route| route.public == "read",
        Some(&registry),
    );
    for mut request in [
        call(
            "read",
            json!({"action":"evidence","operation":"experiment_run"}),
        ),
        call("evidence", json!({"action":"experiment_run"})),
        call("plan", json!({"action":"experiment_run"})),
    ] {
        assert!(
            decode(&mut request, &evidence_only).is_err(),
            "{} {:?}",
            request.name,
            request.arguments
        );
    }
    for (name, args, needs_approval) in [
        (
            "read",
            json!({"action":"evidence","operation":"budget_close","reason":"finished"}),
            true,
        ),
        ("plan", json!({"action":"experiment_run"}), true),
        ("plan", json!({"action":"experiment_status"}), false),
        (
            "plan",
            json!({"action":"research_resume","reference":"artifact://sample"}),
            false,
        ),
    ] {
        let mut request = call(name, args.clone());
        decode(&mut request, &projected).unwrap();
        assert_eq!(
            approval::needs_approval(&registry, &request),
            needs_approval
        );
        let read_grant = approval::PermissionRule {
            tool: "read".into(),
            effect: approval::Effect::Allow,
            command_prefix: vec![],
            paths: vec![],
        };
        assert!(!read_grant.matches(&request, dir.path()));
        encode(&mut request);
        assert_eq!((request.name.as_str(), request.arguments), (name, args));
    }
}

#[test]
fn profile_withholds_optional_controllers_and_readonly_checks_their_native_operations() {
    // Experience and preview are gated controllers, not valid entries in explicit profile
    // tool lists. Test the configured restriction against the ordinary open catalog.
    let restricted_profile = "provider='openai'\nmodel_profile='toolcap'\n[model_profiles.toolcap]\nprovider='openai'\nmodel='test'\ntools=['read','edit']";
    for (overlay, enabled) in [(restricted_profile, false), ("", true)] {
        with_default_agent(overlay, |agent| {
            // The fixture disables improvement; install the same local store the feature normally opens.
            agent.experience = Some(Arc::new(Experience::open(agent.layout().unwrap()).unwrap()));
            let owners = agent.catalog();
            assert_eq!(owners.iter().any(|name| name == "experience"), enabled);
            assert_eq!(owners.iter().any(|name| name == "edit_preview"), enabled);
            assert_eq!(owners.iter().any(|name| name == "evidence"), enabled);
            let mut projected = agent.schemas(&owners).unwrap();
            project_with(
                &mut projected,
                |route| route_eligible(agent, route),
                Some(&agent.ext),
            );
            let inventory = agent.available_tool_names();
            assert_eq!(inventory.iter().any(|name| name == "plan"), enabled);
            assert!(!inventory.iter().any(|name| matches!(
                name.as_str(),
                "evidence" | "experience" | "edit_preview" | "research" | "autoresearch"
            )));
            agent.set_approval(Approval::Readonly);
            for (group, owner, args, readonly) in [
                (
                    "memory",
                    "experience",
                    json!({"action":"experience","operation":"ledger"}),
                    true,
                ),
                (
                    "memory",
                    "experience",
                    json!({"action":"experience","operation":"run","id":"existing"}),
                    false,
                ),
                (
                    "edit",
                    "edit_preview",
                    json!({"action":"preview","path":"example.rs","content":"fn x() {}","check":"syntax"}),
                    true,
                ),
                (
                    "edit",
                    "edit_preview",
                    json!({"action":"preview","path":"example.rs","content":"fn x() {}","check":"type"}),
                    false,
                ),
                (
                    "read",
                    "evidence",
                    json!({"action":"evidence","operation":"capture","path":"tmp.txt"}),
                    true,
                ),
                (
                    "plan",
                    "evidence",
                    json!({"action":"experiment_run"}),
                    false,
                ),
            ] {
                let mut request = call(group, args.clone());
                let decoded = decode(&mut request, &projected);
                if enabled {
                    decoded.unwrap();
                    assert_eq!(request.name, owner);
                    assert_eq!(
                        agent.authorize_call(&request, &mut NullUi).is_ok(),
                        readonly
                    );
                    encode(&mut request);
                    assert_eq!((request.name.as_str(), request.arguments), (group, args));
                } else {
                    assert!(decoded.is_err());
                }
            }
        });
    }
}
