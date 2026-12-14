use super::super::{decode, encode, project};
use crate::{
    agent::safety::approval::is_read_only,
    config::types::Config,
    llm::ToolCall,
    tools::{self, integrations::ext::Registry, surface::catalog::validate_arguments},
};
use serde_json::json;

#[test]
fn grouped_read_keeps_native_bounds_nested_requirements_and_inspection_policy() {
    let mut registry = Registry::new();
    let config = Config::default();
    for tool in tools::fs::visual::tools(&config)
        .into_iter()
        .chain(tools::knowledge::deps::tools(&config))
    {
        registry.register(tool);
    }
    let mut schemas = vec![
        registry.get("inspect").unwrap().schema(),
        registry.get("dep_source").unwrap().schema(),
    ];
    project(&mut schemas);
    assert_eq!(schemas.len(), 1);
    assert_eq!(schemas[0]["function"]["name"], "read");

    let incomplete_region = json!({"action":"inspect","kind":"visual","operation":"regions",
        "path":"diagram.png","regions":[{"id":"crop","x":5,"y":9,"height":4}]});
    assert!(validate_arguments(&schemas[0], &incomplete_region).is_err());
    assert!(validate_arguments(&schemas[0], &json!({"action":"dependency"})).is_err());
    let mut repaired = ToolCall {
        id: "read-repair".into(),
        name: "read".into(),
        arguments: json!({"action":"inspect","kind":"visual","operation":"regions",
            "path":"diagram.png","regions":[{"id":"crop","x":"5.00","y":9,"height":4,"width":3}]}),
        malformed_arguments: false,
    };
    assert!(
        super::super::decode_routed(&mut repaired, &schemas)
            .map_err(|error| error.reason)
            .unwrap()
    );
    assert_eq!(repaired.name, "inspect");
    assert_eq!(repaired.arguments["regions"][0]["x"], 5);

    for (public, owner, own, read_only) in [
        (
            json!({"action":"inspect","kind":"visual","operation":"regions","path":"diagram.png",
            "regions":[{"id":"crop","x":5,"y":9,"height":4,"width":3}]}),
            "inspect",
            json!({"kind":"visual","action":"regions","path":"diagram.png",
            "regions":[{"id":"crop","x":5,"y":9,"height":4,"width":3}]}),
            true,
        ),
        (
            json!({"action":"inspect","kind":"visual","operation":"ocr","path":"diagram.png"}),
            "inspect",
            json!({"kind":"visual","action":"ocr","path":"diagram.png"}),
            false,
        ),
        (
            json!({"action":"dependency","name":"serde","ecosystem":"cargo","path":"src/lib.rs:1-5"}),
            "dep_source",
            json!({"name":"serde","ecosystem":"cargo","path":"src/lib.rs:1-5"}),
            true,
        ),
    ] {
        validate_arguments(&schemas[0], &public).unwrap();
        let mut call = ToolCall {
            id: "read-test".into(),
            name: "read".into(),
            arguments: public.clone(),
            malformed_arguments: false,
        };
        decode(&mut call, &schemas).unwrap();
        assert_eq!((call.name.as_str(), &call.arguments), (owner, &own));
        assert_eq!(
            is_read_only(&registry, &call.name, &call.arguments),
            read_only
        );
        use crate::agent::safety::approval::{Effect, PermissionRule};
        let root = tempfile::tempdir().unwrap();
        for (tool, effect, expected) in [
            ("read", Effect::Deny, true),
            ("read", Effect::Allow, false),
            (owner, Effect::Deny, true),
        ] {
            let rule = PermissionRule {
                tool: tool.into(),
                effect,
                command_prefix: vec![],
                paths: vec![],
            };
            assert_eq!(
                rule.matches(&call, root.path()),
                expected,
                "{tool} {public}"
            );
        }
        encode(&mut call);
        assert_eq!((call.name.as_str(), call.arguments), ("read", public));
    }
}
