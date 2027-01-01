use super::default_offer_tests::{load_tools, with_default_agent as with_agent};
use super::*;
use crate::llm::tool_offer::{self, Exposure};

const HOSTED: &str = "[endpoint]\nbase_url='https://example.com/v1'";

fn request(agent: &Agent<'_>, messages: Vec<Value>) -> (Vec<Value>, Chat) {
    let offer = agent.schemas(&agent.offered()).unwrap();
    let chat = Chat {
        messages,
        tools: offer.clone(),
        temperature: 0.0,
        max_tokens: 16,
        seed: None,
    };
    (offer, chat)
}

fn name(schema: &Value) -> &str {
    schema["function"]["name"].as_str().unwrap()
}

#[test]
fn compact_requests_reduce_fixed_bytes_without_changing_tool_contracts() {
    use crate::agent::run::public_tools;
    use crate::runtime::arguments::strip_property_descriptions;

    for unattended in [false, true] {
        let measure = |enabled, compact| {
            let overlay =
                format!("{HOSTED}\n[efficiency]\nenabled={enabled}\ncompact_requests={compact}");
            with_agent(&overlay, |agent| {
                agent.modes.launch.unattended = unattended;
                agent.rebuild_system();
                let (offer, mut chat) = request(agent, agent.system_messages());
                let prompt = chat
                    .messages
                    .iter()
                    .filter_map(|m| m["content"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(prompt.contains("Eval launchers:"));
                assert!(prompt.contains("`dial.cases(name, predicate, yes, no)`"));
                assert!(!prompt.contains("Counterexample search in eval:"));
                public_tools::project_request(agent, &mut chat, &offer);
                let routes: Vec<_> = chat
                    .tools
                    .iter()
                    .map(|t| t[tool_offer::PUBLIC_ROUTES].clone())
                    .collect();
                for tool in &mut chat.tools {
                    tool_offer::strip_bookkeeping(tool);
                }
                let bytes = serde_json::to_vec(&chat.tools).unwrap().len();
                let shell = chat.tools.iter().find(|t| name(t) == "shell").unwrap();
                assert!(
                    shell["function"]["parameters"]["properties"]["check"]["description"]
                        .is_string()
                );
                assert!(agent.parameter_help("edit").unwrap().contains("input"));
                for tool in &mut chat.tools {
                    tool["function"]["description"] = Value::Null;
                    let params = &mut tool["function"]["parameters"];
                    strip_property_descriptions(params);
                    // Removing help can make shared properties identical. As in dispatch,
                    // restore definitions factored into the group before comparing.
                    if params["oneOf"].is_array() {
                        let common = params["properties"].clone();
                        for branch in params["oneOf"].as_array_mut().unwrap() {
                            strip_property_descriptions(branch);
                            for (key, prop) in
                                branch["properties"].as_object_mut().into_iter().flatten()
                            {
                                if prop.as_object().is_some_and(|p| p.is_empty()) {
                                    *prop = common[key].clone();
                                }
                            }
                        }
                    }
                }
                (prompt.len(), bytes, routes, chat.tools)
            })
        };
        let (system, schemas, routes, tools) = measure(true, false);
        let (short, projected, offered, contracts) = measure(true, true);
        eprintln!(
            "unattended={unattended}: system {system} -> {short}, schemas {schemas} -> {projected} bytes"
        );
        if unattended {
            let names: Vec<_> = contracts.iter().map(name).collect();
            assert_eq!(names, ["shell", "edit", "eval", "read", "tools", "write"]);
            assert!(
                short + 400 < system,
                "task catalog not compact: {short} vs {system}"
            );
            assert!(
                projected <= 6_780,
                "compact tool definitions grew: {projected}"
            );
            assert!(
                short + projected <= 12_000,
                "compact task request grew: {short} + {projected}"
            );
        } else {
            assert_eq!(offered, routes);
            assert_eq!(contracts.len(), tools.len());
        }
        // Whatever stays offered keeps the same arguments and validation.
        for after in &contracts {
            let before = tools.iter().find(|tool| name(tool) == name(after)).unwrap();
            assert_eq!(before, after, "{}", name(after));
        }
        // The task index should offset naming the tools a compact offer defers.
        assert!(short <= system + 100 && projected + 100 < schemas);
        assert_eq!(measure(false, true), measure(false, false));
    }
}

#[test]
fn coding_core_shell_defaults_to_run_but_still_rejects_unknown_actions() {
    use crate::agent::run::public_tools;
    for coding in [false, true] {
        with_agent(
            &format!("{HOSTED}\n[assistance]\ncoding_core={coding}"),
            |agent| {
                let (offer, mut chat) = request(agent, vec![]);
                public_tools::project_request(agent, &mut chat, &offer);
                let shell = chat
                    .tools
                    .iter()
                    .find(|tool| name(tool) == "shell")
                    .unwrap();
                let params = &shell["function"]["parameters"];
                let args = json!({"command":"echo ok"});
                assert_eq!(
                    crate::runtime::schema::validate(params, &args).is_ok(),
                    coding
                );
                let mut call = crate::llm::ToolCall {
                    id: "call".into(),
                    name: "shell".into(),
                    arguments: args.clone(),
                    malformed_arguments: false,
                };
                public_tools::decode(&mut call, &chat.tools).unwrap();
                assert_eq!(call.name, "bash");
                assert_eq!(call.arguments, args);
                call.name = "shell".into();
                call.arguments["action"] = json!("unknown");
                assert!(public_tools::decode(&mut call, &chat.tools).is_err());
            },
        );
    }
}

/// What a deferring wire sends for each tool: its definition and whether it is deferred. Marks
/// for callability are harness bookkeeping and never reach the provider.
fn sent(tools: &[Value]) -> Vec<(Value, bool)> {
    tools
        .iter()
        .map(|tool| (tool["function"].clone(), tool_offer::mark_of(tool).deferred))
        .collect()
}

fn loaded_history(text: &str) -> Vec<Value> {
    vec![
        json!({"role":"user","content":"inspect the symbol"}),
        json!({"role":"assistant","content":"","tool_calls":[{"id":"call-load","type":"function","function":{"name":"tool_search","arguments":"{}"}}]}),
        json!({"role":"tool","tool_call_id":"call-load","content":text}),
    ]
}

#[test]
fn a_tool_load_changes_no_definition_on_a_deferring_route() {
    with_agent(HOSTED, |agent| {
        let (offer, mut before) = request(agent, loaded_history("pending"));
        agent
            .wire_tool_surface(Exposure::Deferred, &offer, &mut before)
            .unwrap();
        let core = agent.stable_core_tools();
        for tool in &before.tools {
            let mark = tool_offer::mark_of(tool);
            let core_tool = core.iter().any(|entry| entry == name(tool));
            assert_eq!(mark.deferred, !core_tool, "{}", name(tool));
            assert_eq!(mark.callable, core_tool, "{}", name(tool));
        }
        let candidate = before
            .tools
            .iter()
            .map(name)
            .find(|tool| {
                ["lsp", "git"].contains(tool) && agent.tool_readiness(tool).automatic_candidate()
            })
            .expect("a deferred specialist is ready")
            .to_owned();
        let output = load_tools(agent, json!({"names":[candidate]}));
        assert!(!output.is_error, "{}", output.text);
        let (offer, mut after) = request(agent, loaded_history(&output.text));
        agent
            .wire_tool_surface(Exposure::Deferred, &offer, &mut after)
            .unwrap();
        assert_eq!(
            sent(&before.tools),
            sent(&after.tools),
            "loading changes callability only"
        );
        assert!(
            after
                .tools
                .iter()
                .any(|tool| name(tool) == candidate && tool_offer::mark_of(tool).callable)
        );
        assert_eq!(tool_offer::references(&after.messages[2]), [candidate]);
        // History contracts and admission still see exactly the offered tools.
        assert_eq!(*tool_offer::callable(&after.tools), offer[..]);
    });
}

#[test]
fn narrowing_and_unloads_keep_the_deferred_surface() {
    with_agent(HOSTED, |agent| {
        let output = load_tools(agent, json!({"names":["lsp"]}));
        assert!(!output.is_error, "{}", output.text);
        let (offer, mut full) = request(agent, loaded_history(&output.text));
        agent
            .wire_tool_surface(Exposure::Deferred, &offer, &mut full)
            .unwrap();
        // A synthetic narrow offer exercises wire compatibility independently of its cause.
        let (offer, mut gated) = request(agent, loaded_history(&output.text));
        gated
            .tools
            .retain(|tool| matches!(name(tool), "todo" | "finish"));
        agent
            .wire_tool_surface(Exposure::Deferred, &offer, &mut gated)
            .unwrap();
        assert_eq!(sent(&full.tools), sent(&gated.tools));
        let callable = tool_offer::callable(&gated.tools);
        let callable: Vec<&str> = callable.iter().map(name).collect();
        assert_eq!(callable, ["finish", "todo"]);
        // Unloading keeps the referenced definition in place and makes it uncallable.
        let output = load_tools(agent, json!({"unload":["lsp"]}));
        assert!(!output.is_error, "{}", output.text);
        let (offer, mut unloaded) = request(agent, loaded_history("loaded earlier"));
        agent
            .wire_tool_surface(Exposure::Deferred, &offer, &mut unloaded)
            .unwrap();
        assert_eq!(sent(&full.tools), sent(&unloaded.tools));
        let lsp = unloaded
            .tools
            .iter()
            .find(|tool| name(tool) == "lsp")
            .unwrap();
        assert!(!tool_offer::mark_of(lsp).callable);
    });
}

#[test]
fn allowed_tools_routes_keep_mode_tools_and_narrow_by_callability() {
    with_agent(HOSTED, |agent| {
        let (offer, mut full) = request(agent, vec![json!({"role":"user","content":"x"})]);
        agent
            .wire_tool_surface(Exposure::AllowedTools, &offer, &mut full)
            .unwrap();
        let exit_plan = full
            .tools
            .iter()
            .find(|tool| name(tool) == "exit_plan")
            .expect("exit_plan stays in the array outside plan mode");
        assert!(!tool_offer::mark_of(exit_plan).callable);
        assert!(
            full.tools
                .iter()
                .all(|tool| !tool_offer::mark_of(tool).deferred)
        );
        assert_eq!(*tool_offer::callable(&full.tools), offer[..]);
        let (offer, mut gated) = request(agent, vec![json!({"role":"user","content":"x"})]);
        gated.tools.retain(|tool| name(tool) == "todo");
        agent
            .wire_tool_surface(Exposure::AllowedTools, &offer, &mut gated)
            .unwrap();
        let functions = |tools: &[Value]| -> Vec<Value> {
            tools.iter().map(|tool| tool["function"].clone()).collect()
        };
        assert_eq!(functions(&full.tools), functions(&gated.tools));
        assert_eq!(tool_offer::allowed_names(&gated.tools), Some(vec!["todo"]));
    });
}

#[test]
fn overflow_never_expands_the_accounted_contract_or_bypasses_mode_restrictions() {
    with_agent(HOSTED, |agent| {
        agent.select_tools(&["bash".into()], &[]).unwrap();
        agent.lean_tools = true;
        agent.modes.goal.interview = true;
        assert!(agent.offered().iter().any(|name| name == "goal"));
        agent.plan_mode = true;
        let (offer, chat) = request(agent, loaded_history("loaded earlier"));
        assert!(offer.iter().any(|tool| name(tool) == "exit_plan"));
        assert!(!offer.iter().any(|tool| name(tool) == "bash"));
        for exposure in [Exposure::Deferred, Exposure::AllowedTools] {
            let mut gated = chat.clone();
            gated.tools.retain(|tool| name(tool) == "todo");
            let accounted = gated.tools.clone();
            assert!(!accounted.is_empty());
            agent
                .wire_tool_surface(exposure, &offer, &mut gated)
                .unwrap();
            assert_eq!(gated.tools, accounted, "{exposure:?}");
        }
        // With discovery itself disallowed, dropping the only selected search capability
        // would make it unreachable. Neither a pin nor an active goal widens this allowlist.
        agent.plan_mode = false;
        agent.modes.launch.tools = Some(["grep".to_owned()].into());
        let restricted = agent.offered();
        assert!(restricted.iter().any(|name| name == "grep"));
        assert!(
            !restricted
                .iter()
                .any(|name| name == "bash" || name == "goal")
        );
    });
}

#[test]
fn plain_routes_and_hermetic_runs_are_unchanged() {
    with_agent(HOSTED, |agent| {
        let (offer, mut chat) = request(agent, loaded_history("text"));
        let before = chat.clone();
        agent
            .wire_tool_surface(Exposure::Plain, &offer, &mut chat)
            .unwrap();
        assert_eq!(chat.tools, before.tools);
        assert_eq!(chat.messages, before.messages);
        agent.hermetic = true;
        for exposure in [Exposure::Deferred, Exposure::AllowedTools] {
            agent
                .wire_tool_surface(exposure, &offer, &mut chat)
                .unwrap();
            assert_eq!(chat.tools, before.tools);
        }
    });
}

#[test]
fn compact_task_runs_can_load_what_their_offer_defers() {
    with_agent(
        &format!("{HOSTED}\n[efficiency]\nenabled=true\ncompact_requests=true"),
        |agent| {
            agent.modes.launch.unattended = true;
            let offered = agent.offered();
            assert!(!offered.iter().any(|tool| tool == "grep"));
            let loadable = agent.discoverable_tools(&offered);
            for tool in ["grep", "verify", "bg"] {
                assert!(loadable.iter().any(|(name, _)| name == tool), "{tool}");
            }
            load_tools(agent, json!({"names":["grep"]}));
            assert!(agent.offered().iter().any(|tool| tool == "grep"));
        },
    );
}

#[test]
fn minimal_unattended_keeps_explicit_loads_and_attended_defaults() {
    let attended = with_agent(HOSTED, |agent| agent.offered());
    with_agent(
        &format!("{HOSTED}\n[efficiency]\nminimal_unattended=true"),
        |agent| {
            assert_eq!(agent.offered(), attended);
            agent.modes.launch.unattended = true;
            let offered = agent.offered();
            assert!(!offered.iter().any(|tool| tool == "eval"));
            for tool in ["eval", "verify", "grep"] {
                assert!(
                    agent
                        .discoverable_tools(&offered)
                        .iter()
                        .any(|(name, _)| name == tool)
                );
            }
            load_tools(agent, json!({"names":["eval"]}));
            assert!(agent.offered().iter().any(|tool| tool == "eval"));
        },
    );
}
