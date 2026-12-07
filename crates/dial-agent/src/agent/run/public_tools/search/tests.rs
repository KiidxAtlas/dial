use super::super::{decode, encode, offers_action, project, project_with};
use crate::agent::run::tool_exposure::default_offer_tests::with_default_agent;
use crate::agent::safety::approval::{Effect, PermissionRule};
use crate::agent::{Agent, Ui};
use crate::llm::{ToolCall, tool_offer};
use crate::runtime::tool_output::ToolOutput;
use crate::tools::ToolStatus;
use serde_json::{Value, json};

fn call(name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        id: "search-fixture".into(),
        name: name.into(),
        arguments,
        malformed_arguments: false,
    }
}

fn run(agent: &mut Agent<'_>, call: &ToolCall) -> ToolOutput {
    struct NoPrompt;
    impl Ui for NoPrompt {
        fn approve(&mut self, _: &str, _: &str) -> crate::agent::Decision {
            panic!("search should preserve its owner's authorization")
        }
    }
    let mut backend = agent.backend.take().unwrap();
    let output = agent.dispatch(&mut backend, call, &mut NoPrompt);
    agent.backend = Some(backend);
    output
}

fn deny(agent: &mut Agent<'_>, owner: &str) {
    agent.always.push(PermissionRule {
        effect: Effect::Deny,
        tool: owner.into(),
        command_prefix: vec![],
        paths: vec![],
    });
}

#[test]
fn structure_and_text_are_closed_branches_with_native_grep_compatibility() {
    with_default_agent("", |agent| {
        std::fs::write(
            agent.workspace.root().join("sample.rs"),
            "fn main() { foo(42); }\n",
        )
        .unwrap();
        let grep = agent.schemas(&["grep".into()]).unwrap();
        let mut grouped = grep.clone();
        project(&mut grouped);
        assert!(offers_action(&grouped, "search", "structure", "grep"));
        assert!(offers_action(&grouped, "search", "text", "grep"));
        for args in [
            json!({"action":"text","pattern":"foo($A)","ast":true}),
            json!({"action":"text","pattern":"foo","lang":"rust"}),
            json!({"action":"structure","pattern":"foo($A)","ast":false}),
            json!({"action":"structure","pattern":"foo($A)","literal":true}),
            json!({"action":"structure","pattern":"foo($A)","cursor":"1"}),
        ] {
            let mut rejected = call("search", args.clone());
            assert!(decode(&mut rejected, &grouped).is_err(), "accepted {args}");
            assert_eq!(rejected.arguments, args);
        }
        let mut structural = call(
            "search.structure",
            json!({"pattern":"foo($A)","lang":"rust","path":"sample.rs"}),
        );
        decode(&mut structural, &grouped).unwrap();
        assert_eq!(structural.name, "grep");
        assert_eq!(structural.arguments["ast"], true);
        let output = run(agent, &structural);
        assert!(!output.is_error, "{}", output.text);
        assert!(output.text.contains("42"));
        assert!(
            !output.data.unwrap()["source_observations"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let mut text = call(
            "search.text",
            json!({"pattern":"foo", "literal":true, "path":"sample.rs"}),
        );
        decode(&mut text, &grouped).unwrap();
        assert_eq!(text.name, "grep");
        let output = run(agent, &text);
        assert!(!output.is_error, "{}", output.text);
        assert!(
            output.text.contains("\n1:fn main() { foo(42); }\n"),
            "{}",
            output.text
        );
        for ast in [Value::Bool(true), Value::Bool(false), Value::Null] {
            let mut native = call("grep", json!({"pattern":"foo", "ast":ast}));
            if ast.is_null() {
                native.arguments.as_object_mut().unwrap().remove("ast");
            }
            let original = native.arguments.clone();
            decode(&mut native, &grep).unwrap();
            decode(&mut native, &grouped).unwrap();
            assert_eq!(native.arguments, original);
            encode(&mut native);
            assert_eq!(
                native.arguments["action"],
                if ast == true { "structure" } else { "text" }
            );
            assert!(native.arguments.get("ast").is_none());
            decode(&mut native, &grouped).unwrap();
            assert_eq!(native.name, "grep");
            assert_eq!(native.arguments["ast"] == true, ast == true);
        }
        deny(agent, "ast_search");
        assert_eq!(
            ToolStatus::from_output(&run(agent, &structural)),
            ToolStatus::Blocked
        );
        let mut text = call("search.text", json!({"pattern":"foo","literal":true}));
        decode(&mut text, &grouped).unwrap();
        assert!(!run(agent, &text).is_error);
    });
}

#[test]
fn image_search_requires_its_own_callable_offer_and_native_authority() {
    let args = json!({"mode":"text","query":"red sunset","path":".","limit":3});
    let image = || call("search.image", args.clone());
    with_default_agent("", |agent| {
        assert!(!agent.ext.contains("image_search"));
        let mut offer = agent.schemas(&["grep".into(), "find".into()]).unwrap();
        project(&mut offer);
        assert!(decode(&mut image(), &offer).is_err());
    });
    with_default_agent(
        "[vision.image_embedding]\nprovider='mlx'\nmodel='fixture-vectors'",
        |agent| {
            let mut native = agent
                .schemas(&["grep".into(), "find".into(), "image_search".into()])
                .unwrap();
            tool_offer::mark(
                &mut native[2],
                tool_offer::Mark {
                    callable: false,
                    deferred: true,
                },
            );
            let mut deferred = native.clone();
            project(&mut deferred);
            assert!(!offers_action(&deferred, "search", "image", "image_search"));
            assert!(decode(&mut image(), &deferred).is_err());
            assert!(decode(&mut call("image_search", args.clone()), &deferred).is_err());
            tool_offer::mark(
                &mut native[2],
                tool_offer::Mark {
                    callable: true,
                    deferred: false,
                },
            );
            project_with(&mut native, |_| true, Some(&agent.ext));
            assert!(offers_action(&native, "search", "image", "image_search"));
            assert!(
                decode(
                    &mut call(
                        "search.ranked",
                        json!({"mode":"text", "query":"sunset", "image":"x.png"})
                    ),
                    &native
                )
                .is_err()
            );
            let mut output = image();
            decode(&mut output, &native).unwrap();
            assert_eq!(output.name, "image_search");
            assert_eq!(output.arguments, args);
            encode(&mut output);
            assert_eq!(output.name, "search");
            assert_eq!(output.arguments["action"], "image");
            decode(&mut output, &native).unwrap();
            // This exercises the native permission boundary without starting any embedding model.
            deny(agent, "image_search");
            assert_eq!(
                ToolStatus::from_output(&run(agent, &output)),
                ToolStatus::Blocked
            );
        },
    );
}

#[test]
fn public_ranked_history_preserves_the_sources_the_native_call_used() {
    with_default_agent("", |agent| {
        let mut schemas = agent.schemas(&["find".to_owned()]).unwrap();
        project(&mut schemas);
        for (legacy, expected) in [
            (json!({"query":"example"}), json!(["workspace"])),
            (
                json!({"mode":"code_context","query":"example"}),
                json!(["workspace"]),
            ),
            (json!({"mode":"exact","query":"example"}), Value::Null),
            (json!({"mode":"path","query":"example"}), Value::Null),
            (
                json!({"query":"example","sources":["project_memory"]}),
                json!(["project_memory"]),
            ),
        ] {
            let mut history_call = call("find", legacy);
            encode(&mut history_call);
            assert_eq!(history_call.name, "search");
            assert_eq!(history_call.arguments["action"], "ranked");
            decode(&mut history_call, &schemas).unwrap();
            assert_eq!(history_call.arguments["sources"], expected);
        }
        let mut request = call("search", json!({"action":"ranked","query":"example"}));
        decode(&mut request, &schemas).unwrap();
        assert_eq!(
            request.arguments["sources"],
            json!(["workspace", "project_memory"])
        );
    });
}
