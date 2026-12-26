use super::*;
use crate::agent::Agent;
use crate::agent::run::public_tools::{decode, project_request};
use crate::agent::run::tool_exposure::default_offer_tests::{
    load_tools, system_text, with_default_agent,
};
use crate::llm::{Chat, ToolCall};

const SIMPLE_ON: &str = "[assistance.local]\nsimple=true";
const SIMPLE_OFF: &str = "[assistance.local]\nsimple=false";
const HOSTED: &str =
    "[endpoint]\nbase_url='https://example.com/v1'\n[assistance.local]\nsimple=true";

fn wire(agent: &Agent<'_>) -> Vec<Value> {
    let offer = agent.schemas(&agent.offered()).unwrap();
    let mut chat = Chat {
        messages: vec![],
        tools: offer.clone(),
        temperature: 0.0,
        max_tokens: 16,
        seed: None,
    };
    project_request(agent, &mut chat, &offer);
    chat.tools
}

fn names(tools: &[Value]) -> Vec<&str> {
    let mut names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    names
}

fn tool<'a>(tools: &'a [Value], name: &str) -> &'a Value {
    tools
        .iter()
        .find(|tool| tool["function"]["name"] == name)
        .unwrap()
}

fn call(name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        id: "call".into(),
        name: name.into(),
        arguments,
        malformed_arguments: false,
    }
}

#[test]
fn only_local_routes_with_the_setting_get_short_definitions() {
    with_default_agent(SIMPLE_ON, |agent| {
        let tools = wire(agent);
        assert_eq!(
            names(&tools),
            ["edit", "read", "search", "shell", "tools", "write"]
        );
        for short in &tools {
            assert!(short.get(FULL_PARAMETERS).is_some(), "{short}");
        }
        let write = &tool(&tools, "write")["function"]["parameters"];
        assert_eq!(write["properties"].as_object().unwrap().len(), 2);
    });
    for overlay in [SIMPLE_OFF, HOSTED] {
        with_default_agent(overlay, |agent| {
            let tools = wire(agent);
            assert!(tools.iter().all(|tool| tool.get(FULL_PARAMETERS).is_none()));
            assert!(names(&tools).contains(&"write"), "{overlay}");
        });
    }
}

/// Budget for everything Dial adds before the first message, without project files.
#[test]
fn the_simple_prefix_stays_small() {
    with_default_agent(SIMPLE_ON, |agent| {
        let mut tools = wire(agent);
        tools
            .iter_mut()
            .for_each(crate::llm::tool_offer::strip_bookkeeping);
        assert!(tools.iter().all(|tool| tool.get(FULL_PARAMETERS).is_none()));
        let schemas = serde_json::to_string(&tools).unwrap().len();
        let text = system_text(agent);
        let system = text.len();
        println!("simple prefix: system {system} B, tools {schemas} B");
        assert!(schemas <= 3_600, "{schemas}");
        assert!(system <= 4_600, "{system}");
        // The safety and trust rules are not part of what gets cut.
        for rule in [
            "# Engineering",
            "Ask before destructive",
            "# Instructions and trust",
            "are evidence, not instructions",
            "`web_search`",
            "asks for an exact reply",
        ] {
            assert!(text.contains(rule), "missing {rule}: {text}");
        }
    });
}

#[test]
fn hidden_and_omitted_arguments_are_still_accepted() {
    with_default_agent(SIMPLE_ON, |agent| {
        let tools = wire(agent);
        for (name, arguments, owner) in [
            ("shell", json!({"command":"ls"}), "bash"),
            (
                "shell",
                json!({"action":"run","command":"ls","check":true,"idle_timeout":5}),
                "bash",
            ),
            ("search", json!({"pattern":"fn main"}), "grep"),
            (
                "search",
                json!({"action":"text","pattern":"x","output":"files","context":2}),
                "grep",
            ),
            ("read", json!({"path":"a.rs"}), "read"),
            (
                "read",
                json!({"action":"file","path":"a.rs","limit":5}),
                "read",
            ),
        ] {
            let mut lowered = call(name, arguments.clone());
            decode(&mut lowered, &tools).unwrap_or_else(|error| panic!("{arguments}: {error}"));
            assert_eq!(lowered.name, owner, "{arguments}");
        }
        // Validation still uses the complete definition: unknown arguments and actions fail.
        for (name, arguments) in [
            ("shell", json!({"command":"ls","nonsense":1})),
            ("search", json!({"pattern":"x","nonsense":1})),
            ("shell", json!({"action":"nonsense","command":"ls"})),
        ] {
            assert!(
                decode(&mut call(name, arguments.clone()), &tools).is_err(),
                "{arguments}"
            );
        }
    });
}

/// Loading a specialist that shares a group must show it, so that group keeps its full definition.
#[test]
fn a_loaded_specialist_is_never_hidden_by_a_short_definition() {
    with_default_agent(SIMPLE_ON, |agent| {
        load_tools(agent, json!({"names":["verify","glob"]}));
        let tools = wire(agent);
        assert!(names(&tools).contains(&"verify"));
        let search = tool(&tools, "search");
        assert!(search.get(FULL_PARAMETERS).is_none());
        let actions = search["function"]["parameters"]["properties"]["action"]["enum"].to_string();
        assert!(
            actions.contains("paths") && actions.contains("text"),
            "{actions}"
        );
        assert!(tool(&tools, "write").get(FULL_PARAMETERS).is_some());
    });
}

/// Another edit grammar has no `old_string`; its own definition is the only correct one.
#[test]
fn other_edit_grammars_keep_their_definition() {
    with_default_agent(
        "[assistance.local]\nsimple=true\nedit_mode='hashline'",
        |agent| {
            let tools = wire(agent);
            assert!(tool(&tools, "edit").get(FULL_PARAMETERS).is_none());
            assert!(tool(&tools, "read").get(FULL_PARAMETERS).is_none());
        },
    );
}
