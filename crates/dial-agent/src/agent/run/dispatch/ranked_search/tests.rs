use super::*;
use crate::agent::run::public_tools::{decode, project};
use crate::agent::run::tool_exposure::default_offer_tests::with_default_agent;
use crate::agent::safety::approval::{Effect, PermissionRule};
use crate::tools::knowledge::provenance::Scope;

struct NoPrompt;
impl Ui for NoPrompt {
    fn approve(&mut self, _: &str, _: &str) -> crate::agent::Decision {
        panic!("an auxiliary read must not prompt")
    }
}

fn run_wire(
    agent: &mut Agent<'_>,
    name: &str,
    arguments: Value,
    memory_offered: bool,
) -> ToolOutput {
    let mut call = ToolCall {
        id: "ranked-search".into(),
        name: name.into(),
        arguments,
        malformed_arguments: false,
    };
    if name != "find" {
        let mut owners = vec!["find".to_owned(), "grep".to_owned(), "glob".to_owned()];
        if memory_offered {
            owners.push("memory".into());
        }
        let mut schemas = agent.schemas(&owners).unwrap();
        project(&mut schemas);
        if let Err(error) = decode(&mut call, &schemas) {
            return ToolOutput::err(error);
        }
    }
    let mut backend = agent.backend.take().unwrap();
    let out = agent.dispatch_from_reusing(
        &mut backend,
        &call,
        CallProvenance::Structured,
        &mut NoPrompt,
        None,
        memory_offered,
    );
    agent.backend = Some(backend);
    out.0
}

fn run(agent: &mut Agent<'_>, arguments: Value, memory_offered: bool) -> ToolOutput {
    run_wire(agent, "find", arguments, memory_offered)
}

#[test]
fn sources_are_scoped_and_a_refused_source_does_not_mask_workspace_evidence() {
    with_default_agent("[memory]\nbackend='provenance'", |agent| {
        std::fs::write(
            agent.workspace.root().join("parser.rs"),
            "pub fn froxtle_parser() {}\n",
        )
        .unwrap();
        let memory = agent.memory.as_ref().unwrap();
        for (scope, fact) in [
            (Scope::Project, "froxtle project convention"),
            (Scope::Global, "froxtle global preference"),
        ] {
            memory
                .retain(scope, fact, "fixture", agent.session.id(), None)
                .unwrap();
        }
        let args = json!({"action":"ranked", "query":"froxtle", "related":false});
        let legacy = run(agent, json!({"query":"froxtle"}), true);
        assert!(legacy.text.contains("parser.rs"));
        assert!(!legacy.text.contains("project convention"));
        let combined = run_wire(agent, "search", args.clone(), true);
        assert!(!combined.is_error, "{}", combined.text);
        let data = combined.data.unwrap();
        assert_eq!(data["search"]["sources"]["workspace"]["status"], "ok");
        let facts = &data["search"]["sources"]["project_memory"]["result"]["items"];
        assert_eq!(facts.as_array().unwrap().len(), 1);
        assert_eq!(facts[0]["content"], "froxtle project convention");
        assert!(!combined.text.contains("global preference"));

        for (name, args) in [
            (
                "search",
                json!({"action":"ranked", "query":"froxtle", "sources":["workspace"]}),
            ),
            ("search.ranked", json!({"mode":"exact", "query":"froxtle"})),
            ("search.text", json!({"pattern":"froxtle", "literal":true})),
            ("search.paths", json!({"pattern":"*.rs"})),
        ] {
            let out = run_wire(agent, name, args, true);
            assert!(!out.is_error, "{name}: {}", out.text);
            assert!(out.text.contains("parser.rs"), "{name}: {}", out.text);
            assert!(
                !out.text.contains("project convention"),
                "{name}: {}",
                out.text
            );
        }

        for (memory_offered, rule, status) in [
            (false, None, "unavailable"),
            (true, Some(("memory", Effect::Deny)), "refused"),
            (true, Some(("memory_search", Effect::Ask)), "refused"),
        ] {
            agent.always.clear();
            if let Some((tool, effect)) = rule {
                agent.always.push(PermissionRule {
                    effect,
                    tool: tool.into(),
                    command_prefix: vec![],
                    paths: vec![],
                });
            }
            let out = run_wire(agent, "search", args.clone(), memory_offered);
            assert!(!out.is_error, "{}", out.text);
            assert!(out.text.contains("parser.rs"));
            assert!(!out.text.contains("project convention"));
            let data = out.data.unwrap();
            assert_eq!(data["search"]["partial"], true);
            assert_eq!(
                data["search"]["sources"]["project_memory"]["status"],
                status
            );
        }
        let refused_only = run(
            agent,
            json!({"query":"froxtle", "sources":["project_memory"]}),
            false,
        );
        assert!(refused_only.is_error);
        let exact = run(
            agent,
            json!({"query":"froxtle", "mode":"exact", "sources":["project_memory"]}),
            true,
        );
        assert!(exact.is_error);
        assert!(!exact.text.contains("project convention"));
    });
}
