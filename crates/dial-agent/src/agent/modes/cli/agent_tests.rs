use std::path::PathBuf;

use super::Launch;
use crate::agent::{Agent, Backend, ProviderKind, Version};
use crate::config::types::Config;

/// Build a hermetic agent over an unreachable endpoint. These tests inspect offered
/// tools and the system prompt only, so no model request is made.
fn with_agent<T>(f: impl FnOnce(&mut Agent<'_>) -> T) -> T {
    let config = Config::default();
    let backend = Backend::new(
        ProviderKind::Endpoint {
            base_url: "http://127.0.0.1:9/v1".into(),
            model: "test".into(),
            api_key: None,
        },
        PathBuf::new(),
        5,
    );
    let workspace = tempfile::tempdir().unwrap();
    let version = Version {
        id: 0,
        parent: None,
        kind: "config".into(),
        harness: config.harness.clone(),
        adapter: None,
        status: "active".into(),
    };
    let mut agent =
        Agent::hermetic(&config, backend, &version, workspace.path(), None, None).unwrap();
    f(&mut agent)
}

#[test]
fn system_prompt_flag_replaces_the_guidance_in_the_system_message() {
    with_agent(|agent| {
        agent
            .set_launch(Launch {
                system_prompt: Some("LAUNCH_PROMPT_MARKER".into()),
                ..Launch::default()
            })
            .unwrap();
        let text = serde_json::to_string(&agent.system_messages()).unwrap();
        assert!(text.contains("LAUNCH_PROMPT_MARKER"), "{text}");
    });
}

#[test]
fn tools_allowlist_removes_unlisted_tools_from_the_offered_set() {
    with_agent(|agent| {
        agent
            .set_launch(Launch {
                tools: Some(["read".to_string()].into_iter().collect()),
                ..Launch::default()
            })
            .unwrap();
        let names = agent.offered();
        assert!(!names.iter().any(|n| n == "bash"), "{names:?}");
        assert!(!names.iter().any(|n| n == "find"), "{names:?}");
        assert!(!names.iter().any(|n| n == "task"), "{names:?}");
    });
}

#[test]
fn no_skills_withholds_the_skill_tools_and_catalog() {
    with_agent(|agent| {
        agent
            .set_launch(Launch {
                skills: Some(Default::default()),
                ..Launch::default()
            })
            .unwrap();
        assert!(!agent.offered().iter().any(|n| n == "skill"));
        let text = serde_json::to_string(&agent.system_messages()).unwrap();
        assert!(!text.contains("## Skills"), "{text}");
    });
}

#[test]
fn deferred_tools_are_checked_before_changing_launch_or_prompt() {
    with_agent(|agent| {
        let prior = agent.parts.overrides.0.clone();
        let error = agent
            .set_launch(Launch {
                tools: Some(["mcp__demo__invented".into()].into()),
                deferred_tools: ["mcp__demo__invented".into(), "extension_invented".into()].into(),
                system_prompt: Some("must not apply".into()),
                ..Default::default()
            })
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("mcp__demo__invented") && error.contains("extension_invented"),
            "{error}"
        );
        assert!(agent.modes.launch.tools.is_none());
        assert_eq!(agent.parts.overrides.0, prior);
    });
}

#[test]
fn registered_deferred_tools_are_allowed_without_bypassing_approval() {
    use crate::tools::integrations::ext::{Tool, ToolContext};
    struct DynamicTool;
    impl Tool for DynamicTool {
        fn name(&self) -> &str {
            "mcp__demo__FetchItem"
        }
        fn schema(&self) -> serde_json::Value {
            serde_json::json!({"type":"function", "function":{"name":self.name(), "parameters":{"type":"object"}}})
        }
        fn needs_approval(&self, _: &serde_json::Value) -> bool {
            true
        }
        fn call(
            &self,
            _: &ToolContext,
            _: &serde_json::Value,
        ) -> crate::runtime::tool_output::ToolOutput {
            panic!("name validation must not execute a tool")
        }
    }
    with_agent(|agent| {
        agent.ext.register(std::sync::Arc::new(DynamicTool));
        agent
            .set_launch(Launch {
                tools: Some(["mcp__demo__FetchItem".into()].into()),
                deferred_tools: ["mcp__demo__FetchItem".into()].into(),
                ..Default::default()
            })
            .unwrap();
        assert!(agent.tool_eligible("mcp__demo__FetchItem"));
        assert!(!agent.offered().contains(&"bash".into()));
        assert!(
            agent
                .ext
                .get("mcp__demo__FetchItem")
                .unwrap()
                .needs_approval(&serde_json::json!({}))
        );
        // RPC swaps writers; ACP also forks/replaces the tool session. Both retain launch restrictions.
        let next_tools = agent.fresh_session_tools();
        agent.replace_session_tools(next_tools);
        agent
            .swap_session(crate::storage::session::Session::ephemeral())
            .unwrap();
        assert!(agent.tool_eligible("mcp__demo__FetchItem"));
        assert!(!agent.offered().contains(&"bash".into()));
    });
}

#[test]
fn no_tools_survives_protocol_session_switches() {
    with_agent(|agent| {
        agent
            .set_launch(Launch {
                tools: Some(Default::default()),
                ..Default::default()
            })
            .unwrap();
        agent
            .swap_session(crate::storage::session::Session::ephemeral())
            .unwrap();
        assert!(!agent.offered().contains(&"read".into()));
        assert!(!agent.offered().contains(&"bash".into()));
        assert!(agent.modes.launch.deferred_tools.is_empty());
    });
}

#[test]
fn read_only_launch_roots_survive_session_preparation_without_becoming_write_grants() {
    with_agent(|agent| {
        let extra = tempfile::tempdir().unwrap();
        let path = extra.path().join("reference.txt");
        std::fs::write(&path, "reference").unwrap();
        agent
            .set_launch(Launch {
                read_only_dirs: vec![extra.path().to_path_buf()],
                ..Launch::default()
            })
            .unwrap();
        assert!(agent.workspace.resolve_read(path.to_str().unwrap()).is_ok());
        assert!(agent.workspace.resolve(path.to_str().unwrap()).is_err());
        let session = crate::storage::session::Session::ephemeral();
        let prepared = agent.prepare_session_workspace(&session).unwrap();
        agent.swap_session_prepared(session, prepared);
        assert!(agent.workspace.resolve_read(path.to_str().unwrap()).is_ok());
        assert!(agent.workspace.additional_roots().is_empty());
        assert!(agent.workspace.resolve(path.to_str().unwrap()).is_err());
        agent.set_launch(Launch::default()).unwrap();
        assert!(
            agent
                .workspace
                .resolve_read(path.to_str().unwrap())
                .is_err()
        );
    });
}

#[test]
fn scoped_plan_view_excludes_siblings_on_the_offer_and_at_native_admission() {
    with_agent(|agent| {
        // Use the action surface, but keep the isolated hermetic fixture and no model request.
        agent.hermetic = false;
        agent
            .set_launch(Launch {
                tools: Some(["plan.view".to_owned()].into()),
                ..Default::default()
            })
            .unwrap();
        use crate::agent::run::public_tools::{
            decode, offers_action, project_with, route_eligible,
        };
        use serde_json::json;
        let mut offer = agent.schemas(&agent.offered()).unwrap();
        project_with(
            &mut offer,
            |route| route_eligible(agent, route),
            Some(&agent.ext),
        );
        assert!(offers_action(&offer, "plan", "view", "todo"));
        assert!(!offers_action(&offer, "plan", "finish", "finish"));
        assert!(
            !agent
                .offered_for_children()
                .iter()
                .any(|name| name == "todo")
        );
        let call = |name: &str, arguments| crate::llm::ToolCall {
            id: "test".into(),
            name: name.into(),
            arguments,
            malformed_arguments: false,
        };
        let mut view = call("plan", json!({"action":"view"}));
        decode(&mut view, &offer).unwrap();
        assert!(agent.scope_allows_call(&view));
        let mut backend = agent.backend.take().unwrap();
        let mut ui = crate::agent::NullUi;
        let before = agent.todo.snapshot();
        let result = agent.dispatch(&mut backend, &view, &mut ui);
        assert!(!result.is_error, "{}", result.text);
        let mut malformed = view;
        malformed.malformed_arguments = true;
        for refused in [
            malformed,
            call(
                "todo",
                json!({"op":"set","tasks":[{"content":"not authorized"}]}),
            ),
        ] {
            let result = agent.dispatch(&mut backend, &refused, &mut ui);
            assert!(result.is_error, "{}", result.text);
            assert_eq!(agent.todo.snapshot(), before);
        }

        for (name, args) in [
            ("plan", json!({"action":"create","tasks":[]})),
            ("plan.view", json!({"op":"set"})),
            ("todo", json!({"op":"state_patch"})),
        ] {
            let mut denied = call(name, args);
            assert!(decode(&mut denied, &offer).is_err() || !agent.scope_allows_call(&denied));
        }
        for args in [
            json!({"op":"append"}),
            json!({"done":true}),
            json!({"op":[]}),
        ] {
            assert!(!agent.scope_allows_call(&call("todo", args)));
        }
    });
}

#[test]
fn scoped_search_keeps_native_modes_distinct_in_offer_and_dispatch() {
    use crate::agent::run::public_tools::{decode, offers_action, project_with, route_eligible};
    use serde_json::json;
    for (selected, other, structural) in [("text", "structure", false), ("structure", "text", true)]
    {
        with_agent(|agent| {
            agent.hermetic = false;
            agent
                .set_launch(Launch {
                    tools: Some([format!("search.{selected}")].into()),
                    ..Default::default()
                })
                .unwrap();
            let mut wire = agent.schemas(&agent.offered()).unwrap();
            project_with(
                &mut wire,
                |route| route_eligible(agent, route),
                Some(&agent.ext),
            );
            assert!(offers_action(&wire, "search", selected, "grep"));
            assert!(!offers_action(&wire, "search", other, "grep"));
            let call = |name: &str, arguments| crate::llm::ToolCall {
                id: "test".into(),
                name: name.to_owned(),
                arguments,
                malformed_arguments: false,
            };
            let mut allowed = call(
                "search",
                json!({"action": selected, "pattern": "fn example() {}"}),
            );
            decode(&mut allowed, &wire).unwrap();
            assert!(agent.scope_allows_call(&allowed));
            let mut backend = agent.backend.take().unwrap();
            let mut ui = crate::agent::NullUi;
            for denied in [
                call(
                    "grep",
                    json!({"pattern":"fn example() {}", "ast": !structural}),
                ),
                call("grep", json!({"pattern":"fn example() {}", "ast": "true"})),
                call("ast_search", json!({"pattern":"fn example() {}"})),
            ] {
                let output = agent.dispatch(&mut backend, &denied, &mut ui);
                assert!(
                    output.is_error && output.text.contains("withheld"),
                    "{}",
                    output.text
                );
            }
        });
    }
}
