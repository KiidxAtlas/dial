use super::super::{decode, encode, project, project_history, project_with};
use super::search_schema;
use crate::{
    config::types::Config,
    llm::ToolCall,
    storage::{memory_backend, session::session_search_tool},
    tools::surface::catalog::validate_arguments,
};
use serde_json::{Value, json};

fn call(arguments: Value) -> ToolCall {
    ToolCall {
        id: "memory-test".into(),
        name: "memory".into(),
        arguments,
        malformed_arguments: false,
    }
}

fn with_history(test: impl FnOnce(&crate::tools::integrations::ext::Registry, Value)) {
    use crate::tools::integrations::ext::Registry;

    let home = tempfile::tempdir().unwrap();
    let config = Config {
        user_dir: home.path().join("user"),
        project_root: home.path().join("project"),
        state_dir: home.path().join("state"),
        integrations: vec!["archive".into()],
        ..Config::default()
    };
    let registry = Registry::standard(&config, Vec::new());
    let history = registry.get("history").unwrap().schema();
    test(&registry, history);
}

#[test]
fn session_id_refusal_only_suggests_an_offered_history_lookup() {
    with_history(|registry, history| {
        let args = json!({"action":"session","id":"abc123","max_bytes":1024});
        for offered in [true, false] {
            let mut tools = vec![history.clone(), session_search_tool::schema_owned()];
            project_with(
                &mut tools,
                |route| offered || route.action != "history",
                Some(registry),
            );
            let mut request = call(args.clone());
            let error = decode(&mut request, &tools).unwrap_err();
            assert!(error.contains("query"), "{error}");
            let example = error
                .find('{')
                .map(|start| &error[start..=error.rfind('}').unwrap()]);
            assert_eq!(example.is_some(), offered, "{error}");
            assert_eq!(request.arguments, args);
            if let Some(example) = example {
                let mut corrected = call(serde_json::from_str(example).unwrap());
                corrected.arguments["id"] = json!("abc123");
                decode(&mut corrected, &tools).unwrap();
                assert_eq!(
                    corrected.arguments,
                    json!({"source":"sessions","action":"session","id":"abc123"})
                );
            }
        }
    });
}

#[test]
fn grouped_history_lowers_recent_failures_to_the_archive_owner() {
    with_history(|registry, history| {
        let mut schemas = vec![history];
        project_with(&mut schemas, |_| true, Some(registry));
        let mut request = call(json!({"action":"history","operation":"failures","limit":100}));
        decode(&mut request, &schemas).unwrap();
        assert_eq!(request.name, "history");
        assert_eq!(
            request.arguments,
            json!({"source":"sessions","action":"failures","limit":100})
        );
    });
}

#[test]
fn grouped_session_preserves_owner_only_fields_and_search_cannot_select_another_bank() {
    let raw =
        json!({"action":"session","query":"","history":true,"entry_id":"last","all_branches":true});
    for owner in [false, true] {
        let mut schemas = vec![
            search_schema(),
            if owner {
                session_search_tool::schema_owned()
            } else {
                session_search_tool::schema()
            },
        ];
        project(&mut schemas);
        let mut snippets = call(
            json!({"action":"session","query":"compiler","session_id":"abc123", "roles":["user"], "context":2,"exclude_current":true,"exclude_tools":true,"group_by_session":true}),
        );
        let original = snippets.arguments.clone();
        decode(&mut snippets, &schemas).unwrap();
        assert_eq!(snippets.name, "session_search");
        encode(&mut snippets);
        assert_eq!(snippets.arguments, original);
        let mut request = call(raw.clone());
        let decoded = decode(&mut request, &schemas);
        if owner {
            decoded.unwrap();
            assert_eq!(request.name, "session_search");
            assert_eq!(
                request.arguments,
                json!({"query":"","history":true,"entry_id":"last","all_branches":true})
            );
            encode(&mut request);
            assert_eq!(request.arguments, raw);
        } else {
            assert!(decoded.is_err());
        }
        for field in [
            json!({"scope":"global"}),
            json!({"history":true}),
            json!({"project":"*"}),
        ] {
            let mut request = json!({"action":"search","query":"compiler invariant"});
            request
                .as_object_mut()
                .unwrap()
                .extend(field.as_object().unwrap().clone());
            assert!(decode(&mut call(request), &schemas).is_err());
        }
        let mut search = call(json!({"action":"search","query":"compiler invariant"}));
        decode(&mut search, &schemas).unwrap();
        assert_eq!(search.name, super::SEARCH_OWNER);
        assert_eq!(search.arguments, json!({"query":"compiler invariant"}));
    }
}

#[test]
fn grouped_session_byte_budget_is_independent_of_result_limit() {
    let mut schemas = vec![search_schema(), session_search_tool::schema_owned()];
    project(&mut schemas);
    let args = json!({"action":"session","query":"compiler invariant","max_bytes":1024});
    let mut valid = call(args.clone());
    decode(&mut valid, &schemas).unwrap();
    assert_eq!(valid.name, "session_search");
    assert_eq!(
        valid.arguments,
        json!({"query":args["query"],"max_bytes":1024})
    );

    let mut invalid = args.clone();
    invalid["max_bytes"] = json!(0);
    let mut request = call(invalid.clone());
    let error = decode(&mut request, &schemas).unwrap_err();
    assert!(error.contains("Omit `max_bytes`"), "{error}");
    assert!(
        error.contains("`limit` limits the number of results, not bytes"),
        "{error}"
    );
    assert_eq!(request.name, "memory");
    assert_eq!(request.arguments, invalid);

    let mut corrected = call(json!({"action":"session","query":args["query"],"limit":3}));
    decode(&mut corrected, &schemas).unwrap();
    assert_eq!(corrected.name, "session_search");
    assert_eq!(
        corrected.arguments,
        json!({"query":args["query"],"limit":3})
    );

    let mut project_search = call(json!({"action":"search","query":"fact","max_bytes":1024}));
    decode(&mut project_search, &schemas).unwrap();
    assert_eq!(project_search.arguments["max_bytes"], 1024);
}

#[test]
fn grouped_fact_save_keeps_native_nested_items_and_rejects_operation_injection() {
    let mut config = Config::default();
    config.memory.backend = crate::config::memory_backend::MemoryBackendId::Semantic;
    let mut native = memory_backend::schema(&config.memory).unwrap();
    // A provenance or controller facade can offer codebase alongside factual operations.
    native["function"]["parameters"]["properties"]["store"] =
        json!({"type":"string","enum":["codebase"]});
    let mut schemas = vec![native];
    project(&mut schemas);
    let invalid = json!({"action":"save","items":[{"scope":"project"}]});
    assert!(validate_arguments(&schemas[0], &invalid).is_err());
    for invalid in [
        json!({"action":"save","items":[{"content":"rule"}],"operation":"forget"}),
        json!({"action":"recall","query":"rule","store":"codebase"}),
    ] {
        assert!(decode(&mut call(invalid), &schemas).is_err());
    }
    let mut save = call(json!({"action":"save","items":[{"content":"rule","scope":"global"}]}));
    decode(&mut save, &schemas).unwrap();
    assert_eq!(
        save.arguments,
        json!({"action":"retain","items":[{"content":"rule","scope":"global"}]})
    );
}

#[test]
fn grouped_remember_rejects_global_scope_but_save_keeps_it() {
    let mut config = Config::default();
    config.memory.backend = crate::config::memory_backend::MemoryBackendId::Semantic;
    let mut schemas = vec![memory_backend::schema(&config.memory).unwrap()];
    project(&mut schemas);
    for scope in ["project", "global"] {
        let mut request =
            call(json!({"action":"remember","items":[{"content":"rule","scope":scope}]}));
        let result = decode(&mut request, &schemas);
        if scope == "project" {
            result.unwrap();
            assert_eq!(request.arguments["action"], "retain");
            assert_eq!(request.arguments["items"][0]["scope"], "project");
        } else {
            assert!(result.is_err());
        }
    }
    let mut save = call(json!({"action":"save","items":[{"content":"rule","scope":"global"}]}));
    decode(&mut save, &schemas).unwrap();
    assert_eq!(save.arguments["items"][0]["scope"], "global");
}

#[test]
fn old_fact_save_history_round_trips_without_changing_bank_scope() {
    let mut config = Config::default();
    config.memory.backend = crate::config::memory_backend::MemoryBackendId::Semantic;
    let mut schemas = vec![memory_backend::schema(&config.memory).unwrap()];
    project(&mut schemas);
    for scope in ["project", "global"] {
        let native = json!({"action":"retain","items":[{"content":"compiler rule","scope":scope}]});
        let mut messages = [json!({"role":"assistant","tool_calls":[{
            "id":"saved-call", "type":"function", "function":{"name":"memory","arguments":native.to_string()}
        }]})];
        project_history(&mut messages);
        let function = &messages[0]["tool_calls"][0]["function"];
        let args: Value = serde_json::from_str(function["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(function["name"], "memory");
        assert_eq!(args["action"], "save");
        let mut request = call(args);
        decode(&mut request, &schemas).unwrap();
        assert_eq!(request.arguments, native);
    }
}

#[test]
fn codebase_only_and_folded_memory_use_the_same_public_operation() {
    use crate::config::paths::Layout;
    use crate::tools::{
        integrations::ext::Registry,
        knowledge::{codebase, provenance},
    };
    use std::sync::Arc;

    let project_dir = tempfile::tempdir().unwrap();
    let user_dir = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project_dir.path(), user_dir.path().to_path_buf()).unwrap();
    let mut registry = Registry::new();
    registry.register_native(codebase::tool(
        Arc::new(codebase::Codebase::open(&layout).unwrap()),
        "test".into(),
    ));
    for owner in ["codebase_memory", "memory"] {
        if owner == "memory" {
            registry.register_native(provenance::tool(
                Arc::new(provenance::ProvenanceMemory::open(&layout).unwrap()),
                "test",
            ));
        }
        let mut schemas = vec![registry.get(owner).unwrap().schema()];
        project_with(&mut schemas, |_| true, Some(&registry));
        let args = json!({"action":"codebase","operation":"recall","query":"router"});
        let mut request = call(args.clone());
        decode(&mut request, &schemas).unwrap();
        assert_eq!(request.name, owner);
        assert_eq!(request.arguments["action"], "recall");
        assert_eq!(
            request.arguments.get("store").and_then(Value::as_str),
            (owner == "memory").then_some("codebase")
        );
        encode(&mut request);
        assert_eq!(request.arguments, args);
        assert!(
            decode(
                &mut call(json!({"action":"codebase","operation":"retain"})),
                &schemas
            )
            .is_err()
        );
        assert!(decode(&mut call(json!({"action":"codebase","operation":"recall","items":[{"content":"not a codebase field"}]})), &schemas).is_err());
    }
}

#[test]
fn memory_search_obeys_group_denial_without_inheriting_group_grants() {
    use crate::agent::safety::approval::{Effect, PermissionRule};
    let mut schemas = vec![search_schema()];
    project(&mut schemas);
    let mut request = call(json!({"action":"search","query":"compiler invariant"}));
    decode(&mut request, &schemas).unwrap();
    let root = tempfile::tempdir().unwrap();
    for (tool, effect, expected) in [
        ("memory", Effect::Deny, true),
        ("memory", Effect::Allow, false),
        ("memory_search", Effect::Deny, true),
        ("session_search", Effect::Deny, false),
    ] {
        let rule = PermissionRule {
            tool: tool.into(),
            effect,
            command_prefix: vec![],
            paths: vec![],
        };
        assert_eq!(rule.matches(&request, root.path()), expected, "{tool}");
    }
}
