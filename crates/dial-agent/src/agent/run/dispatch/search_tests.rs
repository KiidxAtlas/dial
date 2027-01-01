use super::*;
use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
use crate::tools::integrations::ext::Tool;

struct Probe(&'static str);
impl Tool for Probe {
    fn name(&self) -> &str {
        self.0
    }
    fn schema(&self) -> Value {
        json!({"type":"function","function":{"name":self.0,"description":"Perform an operation.","parameters":{
            "type":"object", "title":"metadataonlyquux", "default":{"sample":"defaultonlyquux"},
            "required":["settings"],
            "properties":{
                "action":{"type":"string","enum":["spectrographyquux"]},
                "settings":{"type":"array","items":{"type":"object","properties":{
                    "target":{"description":"Analyze fluorometryquux measurements", "type":"string"},
                    "chromatographyquux":{"type":"string"}
                }}}
            }
        }}})
    }
    fn needs_approval(&self, _: &Value) -> bool {
        true
    }
    fn call(&self, _: &ToolContext, _: &Value) -> ToolOutput {
        panic!("tool_search must never execute discovered tools")
    }
}

fn dispatch_query(agent: &mut Agent<'_>, query: &str) -> ToolOutput {
    dispatch_query_with_load(agent, query, false)
}

fn dispatch_query_with_load(agent: &mut Agent<'_>, query: &str, load: bool) -> ToolOutput {
    let arguments = if load {
        json!({"query":query,"load":true})
    } else {
        json!({"query":query})
    };
    dispatch_discovery(agent, arguments)
}

fn discover_on_wire(agent: &mut Agent<'_>, schemas: &[Value], arguments: Value) -> Value {
    use crate::agent::run::public_tools::{decode, with_callback_offer};
    let mut call = ToolCall {
        id: "public-discover".into(),
        name: "tools".into(),
        arguments,
        malformed_arguments: false,
    };
    decode(&mut call, schemas).unwrap();
    let output = with_callback_offer(schemas, || dispatch_discovery(agent, call.arguments));
    assert!(!output.is_error, "{}", output.text);
    serde_json::from_str(&output.text).unwrap()
}

fn dispatch_discovery(agent: &mut Agent<'_>, arguments: Value) -> ToolOutput {
    struct Quiet;
    impl Ui for Quiet {}
    let mut backend = agent.backend.take().unwrap();
    let output = agent.dispatch(
        &mut backend,
        &ToolCall {
            id: "search-regression".into(),
            name: "tool_search".into(),
            arguments,
            malformed_arguments: false,
        },
        &mut Quiet,
    );
    agent.backend = Some(backend);
    output
}

fn search(agent: &mut Agent<'_>, query: &str) -> Vec<Value> {
    let output = dispatch_query(agent, query);
    assert!(!output.is_error, "{}", output.text);
    let value: Value = serde_json::from_str(&output.text).unwrap();
    if value["listing"] == true {
        // A strict miss returns non-activated partial matches beside the catalog page.
        for entry in value["search_matches"].as_array().unwrap() {
            assert_eq!(entry["enabled_next_round"], false, "{entry}");
        }
        Vec::new()
    } else {
        serde_json::from_value(value).unwrap()
    }
}

/// One listing page as parsed JSON; a refusal fails the caller.
fn listing(agent: &mut Agent<'_>, query: &str) -> Value {
    let output = dispatch_query(agent, query);
    assert!(!output.is_error, "{query}: {}", output.text);
    serde_json::from_str(&output.text).unwrap()
}

/// Walks `*` and each returned `next_query` until the listing reports no next page.
fn listing_pages(agent: &mut Agent<'_>) -> Vec<Value> {
    let mut pages = Vec::new();
    let mut query = "*".to_owned();
    loop {
        let page = listing(agent, &query);
        pages.push(page.clone());
        assert!(pages.len() <= 100, "listing did not terminate");
        match page["next_query"].as_str() {
            Some(next) => query = next.to_owned(),
            None => return pages,
        }
    }
}

fn all_entries(agent: &mut Agent<'_>) -> Vec<Value> {
    listing_pages(agent)
        .iter()
        .flat_map(|page| page["tools"].as_array().unwrap().clone())
        .collect()
}

/// Leaked names are test-only and give the probes the `&'static str` the fixture requires.
fn register_probes(agent: &mut Agent<'_>, prefix: &str, count: usize) {
    for index in 0..count {
        let name: &'static str = Box::leak(format!("{prefix}{index:02}").into_boxed_str());
        agent.ext.try_register(Arc::new(Probe(name))).unwrap();
    }
}

#[test]
fn parameter_capabilities_are_searchable_without_changing_display_or_executing() {
    with_agent("", |agent| {
        agent
            .ext
            .try_register(Arc::new(Probe("mcp__lab__operate")))
            .unwrap();
        for query in ["fluorometryquux", "spectrographyquux", "chromatographyquux"] {
            let matches = search(agent, query);
            assert_eq!(matches.len(), 1, "{query}: {matches:?}");
            assert_eq!(matches[0]["name"], "mcp__lab__operate");
            assert_eq!(matches[0]["description"], "Perform an operation.");
            assert_eq!(matches[0]["enabled_next_round"], true);
        }
        for query in ["metadataonlyquux", "defaultonlyquux"] {
            assert!(search(agent, query).is_empty(), "{query}");
        }
    });
}

#[test]
fn discovery_indexes_native_parameter_help_without_expanding_offered_schemas() {
    crate::agent::run::tool_exposure::default_offer_tests::with_default_agent("", |agent| {
        let schemas = agent.schemas(&["find".into()]).unwrap();
        assert!(!schemas[0].to_string().contains("basename"));
        let matches = search(agent, "basename");
        assert_eq!(
            matches.first().map(|entry| &entry["name"]),
            Some(&json!("search.ranked"))
        );
        assert!(
            !agent.schemas(&["find".into()]).unwrap()[0]
                .to_string()
                .contains("basename")
        );
    });
}

#[test]
fn discovery_routes_a_conversation_lookup_past_generic_documentation_matches() {
    struct Docs;
    impl Tool for Docs {
        fn name(&self) -> &str {
            "mcp__docs__lookup"
        }
        fn schema(&self) -> Value {
            json!({"type":"function","function":{"name":self.name(),
                "description":"Look up current library documentation and code examples for the project.",
                "parameters":{"type":"object","properties":{}}}})
        }
        fn needs_approval(&self, _: &Value) -> bool {
            true
        }
        fn call(&self, _: &ToolContext, _: &Value) -> ToolOutput {
            panic!("discovery must not execute the tool")
        }
    }

    crate::agent::run::tool_exposure::default_offer_tests::with_default_agent("", |agent| {
        agent.ext.try_register(Arc::new(Docs)).unwrap();
        let before = agent.offered();
        assert!(!before.iter().any(|name| name == "session_search"));
        for query in [
            "look up a previous conversation in this project",
            "archived conversation",
            "Find earlier transcripts!",
        ] {
            let matches = search(agent, query);
            assert_eq!(matches.len(), 1, "{query}: {matches:?}");
            assert_eq!(matches[0]["name"], "memory.session", "{query}");
            assert_eq!(matches[0]["enabled_next_round"], false);
        }
        assert_eq!(agent.offered(), before);
        for query in ["current library documentation", " MCP__DOCS__LOOKUP "] {
            let matches = search(agent, query);
            assert_eq!(matches[0]["name"], "mcp__docs__lookup", "{query}");
        }
        assert_eq!(agent.offered(), before);

        let query = "look up a previous conversation in this project";
        let output = dispatch_query_with_load(agent, query, true);
        assert!(!output.is_error, "{}", output.text);
        let matches: Vec<Value> = serde_json::from_str(&output.text).unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0]["name"], "memory.session");
        assert_eq!(matches[0]["enabled_next_round"], true);
        assert!(agent.offered().contains(&"session_search".to_owned()));
        assert!(!agent.offered().contains(&"mcp__docs__lookup".to_owned()));

        agent.modes.launch.tools = Some(
            ["tool_search", "mcp__docs__lookup"]
                .map(str::to_owned)
                .into(),
        );
        assert!(!agent.tool_eligible("session_search"));
        let before = agent.offered();
        let output = dispatch_query_with_load(agent, query, true);
        assert!(!output.is_error, "{}", output.text);
        let fallback: Value = serde_json::from_str(&output.text).unwrap();
        assert_eq!(fallback["listing"], true, "{fallback}");
        assert_eq!(agent.offered(), before);
        assert!(!output.text.contains("memory.session"));
    });
}

#[test]
fn exact_name_beats_parameter_matches_and_activation_stays_bounded() {
    with_agent(
        "[assistance]\ncompact_tools=false\nlean_local=true",
        |agent| {
            for name in [
                "fluorometryquux",
                "mcp__lab__operate",
                "native_probe",
                "other_probe",
                "last_probe",
            ] {
                agent.ext.try_register(Arc::new(Probe(name))).unwrap();
            }
            let exact = search(agent, "  FLUOROMETRYQUUX  ");
            assert_eq!(exact.len(), 1);
            assert_eq!(exact[0]["name"], "fluorometryquux");
            let matches = search(agent, "spectrographyquux");
            assert_eq!(matches.len(), 5);
            assert_eq!(
                matches
                    .iter()
                    .map(|entry| entry["name"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                [
                    "fluorometryquux",
                    "last_probe",
                    "mcp__lab__operate",
                    "native_probe",
                    "other_probe"
                ]
            );
            assert_eq!(agent.discovered_tools().len(), 3);
            assert_eq!(
                matches
                    .iter()
                    .filter(|entry| entry["enabled_next_round"] == true)
                    .count(),
                3
            );
        },
    );
}

#[test]
fn discovery_results_state_load_status_and_the_exact_next_action() {
    with_agent(
        "[assistance]\ncompact_tools=false\nlean_local=true",
        |agent| {
            for name in [
                "fluorometryquux",
                "mcp__lab__operate",
                "native_probe",
                "other_probe",
                "last_probe",
            ] {
                agent.ext.try_register(Arc::new(Probe(name))).unwrap();
            }
            let matches = search(agent, "spectrographyquux");
            assert_eq!(matches.len(), 5);
            for entry in &matches {
                let (status, next) = if entry["enabled_next_round"] == true {
                    ("loaded_next_request", "exact name on the next request")
                } else {
                    ("not_loaded", "action:load")
                };
                assert_eq!(entry["status"], status, "{entry:?}");
                assert!(
                    entry["next"]
                        .as_str()
                        .is_some_and(|text| text.contains(next)),
                    "{entry:?}"
                );
            }
            assert_eq!(
                matches
                    .iter()
                    .filter(|e| e["status"] == "loaded_next_request")
                    .count(),
                3
            );
        },
    );
}

#[test]
fn parameter_help_cannot_bypass_tool_eligibility() {
    for mode in ["allowlist", "plan"] {
        with_agent("", |agent| {
            agent
                .ext
                .try_register(Arc::new(Probe("mcp__lab__operate")))
                .unwrap();
            if mode == "allowlist" {
                agent.modes.launch.tools = Some(["tool_search".to_owned()].into());
            } else {
                agent.plan_mode = true;
            }
            assert!(!agent.tool_eligible("mcp__lab__operate"), "{mode}");
            assert!(search(agent, "fluorometryquux").is_empty(), "{mode}");
            let matches = search(agent, "mcp__lab__operate");
            assert!(
                matches
                    .iter()
                    .all(|entry| entry["name"] != "mcp__lab__operate"),
                "{mode}: {matches:?}"
            );
            assert!(
                !agent
                    .discovered_tools()
                    .contains(&"mcp__lab__operate".to_owned())
            );
        });
    }
}

#[test]
fn schema_index_is_bounded_and_ignores_unrelated_metadata() {
    let schema = json!({"function":{"description":"x".repeat(100_000),"parameters":{
        "properties":{"capability":{"description":"🦀".repeat(100_000), "enum":["enumvalue"]}},
        "examples":["exampleonlyquux"], "$defs":{"ignored":{"description":"definitiononlyquux"}}
    }}});
    let text = search_index::text(&schema);
    assert!(text.chars().count() <= 8192);
    assert!(text.contains("capability"));
    assert!(text.contains("enumvalue"));
    assert!(!text.contains("exampleonlyquux"));
    assert!(!text.contains("definitiononlyquux"));
}

#[test]
fn listing_pages_cover_the_eligible_catalog_once_in_sorted_order() {
    with_agent(
        "[assistance]\ncompact_tools=false\nlean_local=true",
        |agent| {
            register_probes(agent, "listprobe_", 20);
            let expected = agent.public_discovery(false);
            let pages = listing_pages(agent);
            assert!(pages.len() > 1, "fixture must span several pages");
            assert_eq!(pages.len(), expected.len().div_ceil(16));
            let mut seen = Vec::new();
            for (index, page) in pages.iter().enumerate() {
                assert_eq!(page["page"].as_u64(), Some(index as u64));
                assert_eq!(page["total"].as_u64(), Some(expected.len() as u64));
                let tools = page["tools"].as_array().unwrap();
                assert!(!tools.is_empty() && tools.len() <= 16, "page {index}");
                seen.extend(
                    tools
                        .iter()
                        .map(|tool| tool["name"].as_str().unwrap().to_owned()),
                );
            }
            assert!(
                seen.windows(2).all(|pair| pair[0] < pair[1]),
                "pages must be sorted with no overlap: {seen:?}"
            );
            assert_eq!(seen.len(), expected.len());
            assert_eq!(
                seen.iter()
                    .cloned()
                    .collect::<std::collections::BTreeSet<_>>(),
                expected.keys().cloned().collect()
            );
        },
    );
}

#[test]
fn malformed_or_out_of_range_listing_cursors_are_refused_without_activation() {
    with_agent(
        "[assistance]\ncompact_tools=false\nlean_local=true",
        |agent| {
            register_probes(agent, "listprobe_", 20);
            let total = listing(agent, "*")["total"].as_u64().unwrap();
            let past_end = format!("*:{}", total.div_ceil(16));
            for query in [
                "*:",
                "*:x",
                "*:-1",
                "*: 1",
                "*:1x",
                "*:+1",
                "*:99999999999999999999999999",
                past_end.as_str(),
            ] {
                let output = dispatch_query(agent, query);
                assert!(output.is_error, "{query}: {}", output.text);
                assert!(
                    output.text.contains("listing cursor"),
                    "{query}: {}",
                    output.text
                );
            }
            assert!(agent.discovered_tools().is_empty());
        },
    );
}

#[test]
fn listing_reports_status_and_never_activates_or_grants_eligibility() {
    with_agent(
        "[assistance]\ncompact_tools=false\nlean_local=true",
        |agent| {
            register_probes(agent, "listprobe_", 20);
            let offered_before = agent.offered();
            for entry in all_entries(agent) {
                let name = entry["name"].as_str().unwrap();
                let loaded = offered_before.contains(&agent.public_discovery(false)[name].owner);
                let (status, next) = if loaded {
                    (
                        "offered",
                        if entry.get("operation").is_some() {
                            "operation arguments"
                        } else {
                            "exact name"
                        },
                    )
                } else {
                    ("not_loaded", "action:load")
                };
                assert_eq!(entry["enabled_next_round"], loaded, "{entry:?}");
                assert_eq!(entry["status"], status, "{entry:?}");
                assert!(entry["next"].as_str().unwrap().contains(next), "{entry:?}");
            }
            assert!(agent.discovered_tools().is_empty());
            assert_eq!(agent.offered(), offered_before);
            // An exact search activates one tool; the later listing must report exactly that state.
            let matched = search(agent, "listprobe_07");
            assert_eq!(matched[0]["name"], "listprobe_07");
            let entry = all_entries(agent)
                .into_iter()
                .find(|entry| entry["name"] == "listprobe_07")
                .unwrap();
            assert_eq!(entry["status"], "offered");
            assert_eq!(entry["enabled_next_round"], true);
        },
    );
}

#[test]
fn listing_only_shows_tools_eligible_under_the_current_boundary() {
    for mode in ["allowlist", "plan"] {
        with_agent("", |agent| {
            agent
                .ext
                .try_register(Arc::new(Probe("mcp__lab__operate")))
                .unwrap();
            register_probes(agent, "listprobe_", 3);
            if mode == "allowlist" {
                agent.modes.launch.tools = Some(["tool_search".to_owned()].into());
            } else {
                agent.plan_mode = true;
            }
            let entries = all_entries(agent);
            assert!(
                entries
                    .iter()
                    .any(|entry| entry["name"] == "tools.discover"),
                "{mode}: {entries:?}"
            );
            for entry in &entries {
                let name = entry["name"].as_str().unwrap();
                assert!(
                    agent.tool_eligible(&agent.public_discovery(false)[name].owner),
                    "{mode}: {name}"
                );
                assert!(
                    name != "mcp__lab__operate" && !name.starts_with("listprobe_"),
                    "{mode}: {name}"
                );
            }
            assert!(agent.discovered_tools().is_empty(), "{mode}");
        });
    }
}

#[test]
fn grouped_discovery_exposes_and_loads_only_eligible_owners() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_default_agent;
    with_default_agent("", |agent| {
        // Give the group exactly one allowed operation. Explicit load must not add grep/find or
        // make them callable merely because the provider sees the family name `search`.
        agent.modes.launch.tools = Some(["tool_search", "glob"].map(str::to_owned).into());
        let listed = all_entries(agent);
        let paths = listed
            .iter()
            .find(|entry| entry["name"] == "search.paths")
            .unwrap();
        assert_eq!(paths["tool"], "search");
        assert_eq!(paths["operation"], json!({"action":"paths"}));
        assert!(listed.iter().all(|entry| !matches!(
            entry["name"].as_str(),
            Some("glob" | "search.text" | "search.ranked")
        )));
        let before = agent.offered();
        let refused = dispatch_query_with_load(agent, "select:search.text", true);
        assert!(!refused.is_error, "{}", refused.text);
        let result: Value = serde_json::from_str(&refused.text).unwrap();
        assert_eq!(result[0]["status"], "unavailable");
        assert_eq!(agent.offered(), before);
        assert_eq!(search(agent, "search")[0]["name"], "search.paths");
        let names = vec!["search.paths".to_owned()];
        assert_eq!(agent.selection_owners(&names).unwrap(), vec!["glob"]);
        assert!(agent.selection_owners(&["search.text".into()]).is_err());
        assert!(agent.available_tool_names().contains(&"search".to_owned()));
        assert!(!agent.available_tool_names().contains(&"glob".to_owned()));
    });
}

#[test]
fn shared_discovery_help_is_local_to_one_result_and_keeps_action_contracts() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_default_agent;
    with_default_agent("[assistance]\nlean_local=true", |agent| {
        let query = "select:jobs.wait,jobs.output,jobs.kill";
        let result = dispatch_discovery(agent, json!({"query":query,"load":false}));
        assert!(!result.is_error);
        let rows: Vec<Value> = serde_json::from_str(&result.text).unwrap();
        eprintln!("shared discovery: {} bytes", result.text.len());
        assert_eq!(rows.len(), 3);
        for row in &rows {
            let single = dispatch_discovery(
                agent,
                json!({"query":format!("select:{}",row["name"].as_str().unwrap()),"load":false}),
            );
            let original: Value = serde_json::from_str(&single.text).unwrap();
            assert_eq!(original[0]["description"], rows[0]["description"]);
            let mut expanded = row.clone();
            expanded["description"] = rows[0]["description"].clone();
            assert_eq!(expanded, original[0]);
        }
        assert!(
            rows[1]["description"]
                .as_str()
                .unwrap()
                .contains("jobs.wait")
        );
        assert_ne!(rows[1]["description"], rows[0]["description"]);
        assert!(!agent.offered().contains(&"bg".to_owned()));
    });
}

#[test]
fn qualified_discovery_loads_shared_owners_and_refuses_partial_unloads_atomically() {
    use crate::agent::run::tool_exposure::default_offer_tests::{load_tools, with_default_agent};

    with_default_agent("[assistance]\nlean_local=true", |agent| {
        assert!(!agent.offered().contains(&"bg".to_owned()));
        let listed = search(agent, "jobs.wait");
        assert_eq!(listed[0]["name"], "jobs.wait");
        assert_eq!(listed[0]["enabled_next_round"], false);
        let state = agent.session.control_state();
        // Mixing a valid dotted label with an unavailable name must fail atomically.
        let atomic_fail = load_tools(agent, json!({"names":["jobs.wait", "no_such_tool"]}));
        assert!(atomic_fail.is_error, "{}", atomic_fail.text);
        assert_eq!(
            agent.session.control_state()["enabled_tools"],
            state["enabled_tools"]
        );
        assert!(!agent.offered().contains(&"bg".to_owned()));

        // Loading an eligible dotted label resolves its shared owner and reports unlocked actions.
        let discover = dispatch_query_with_load(agent, "select:jobs.wait", true);
        assert!(!discover.is_error, "{}", discover.text);
        assert!(agent.offered().contains(&"bg".to_owned()));
        assert!(agent.enabled_tools.contains("bg"));

        // Unloading a single dotted operation still refuses atomically so sibling actions aren't silently dropped.
        let unload = load_tools(agent, json!({"unload":["jobs.wait"]}));
        assert!(unload.is_error, "{}", unload.text);
        assert!(agent.enabled_tools.contains("bg"));

        // Explicit load with a dotted label also succeeds and surfaces call shapes.
        let unload_owner = load_tools(agent, json!({"unload":["bg"]}));
        assert!(!unload_owner.is_error, "{}", unload_owner.text);
        assert!(!agent.enabled_tools.contains("bg"));
        let load = load_tools(agent, json!({"names":["jobs.wait"]}));
        assert!(!load.is_error, "{}", load.text);
        assert!(load.text.contains("Call shapes:"), "{}", load.text);
        assert!(agent.enabled_tools.contains("bg"));
    });
}

#[test]
fn grouped_discovery_is_passive_unless_load_is_explicit() {
    use crate::agent::run::public_tools::project;

    with_agent("[assistance]\nlean_local=true", |agent| {
        let mut schemas = agent.schemas(&["tool_search".to_owned()]).unwrap();
        project(&mut schemas);
        agent
            .ext
            .try_register(Arc::new(Probe("passive_probe")))
            .unwrap();
        assert!(!agent.offered().contains(&"passive_probe".into()));
        for explicit in [false, true] {
            let mut arguments = json!({"action":"discover","query":"passive_probe"});
            if explicit {
                arguments["load"] = json!(true);
            }
            let matched = discover_on_wire(agent, &schemas, arguments);
            assert!(matched[0].get("call").is_none(), "{matched}");
            assert_eq!(matched[0]["enabled_next_round"], explicit);
            assert_eq!(agent.offered().contains(&"passive_probe".into()), explicit);
        }
        // Loading earlier in this request does not make the new tool callable on its wire.
        let query = json!({"action":"discover","query":"passive_probe"});
        let same_request = discover_on_wire(agent, &schemas, query.clone());
        assert!(same_request[0].get("call").is_none(), "{same_request}");
        let mut next_schemas = agent.schemas(&agent.offered()).unwrap();
        project(&mut next_schemas);
        let next_request = discover_on_wire(agent, &next_schemas, query);
        assert_eq!(
            next_request[0]["call"],
            json!({
                "tool":"passive_probe", "arguments":{}, "required_arguments":["settings"]
            })
        );
    });
}

#[test]
fn exact_discovery_hints_use_only_the_callable_public_action() {
    use crate::agent::run::public_tools::{offers_action, project_with};
    use crate::agent::run::tool_exposure::default_offer_tests::{load_tools, with_default_agent};
    with_default_agent("", |agent| {
        let loaded = load_tools(agent, json!({"names":["search.paths"]}));
        assert!(!loaded.is_error, "{}", loaded.text);
        let before = agent.offered();
        let mut schemas = agent.schemas(&before).unwrap();
        // Discover is offered, but load was withheld from this request despite sharing its owner.
        project_with(
            &mut schemas,
            |route| route.action != "load",
            Some(&agent.ext),
        );
        assert!(
            offers_action(&schemas, "search", "paths", "glob"),
            "{before:?}"
        );
        for (query, tool, action, required) in [
            ("  SEARCH.PATHS  ", "search", "paths", "pattern"),
            ("tools.discover", "tools", "discover", "query"),
        ] {
            let matched =
                discover_on_wire(agent, &schemas, json!({"action":"discover","query":query}));
            assert_eq!(matched.as_array().unwrap().len(), 1, "{query}: {matched}");
            assert_eq!(
                matched[0]["call"],
                json!({
                    "tool":tool, "arguments":{"action":action}, "required_arguments":[required]
                }),
                "{query}"
            );
        }
        for query in ["tools.load", "search", "basename", "select:search.paths"] {
            let matched =
                discover_on_wire(agent, &schemas, json!({"action":"discover","query":query}));
            let entries = matched.as_array().unwrap();
            assert!(!entries.is_empty(), "{query}");
            assert!(
                entries.iter().all(|entry| entry.get("call").is_none()),
                "{query}: {matched}"
            );
        }
        assert_eq!(agent.offered(), before);
    });
}

#[test]
fn discovery_projects_action_parameters_and_does_not_let_a_collision_activate_a_native_tool() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_default_agent;
    with_default_agent("", |agent| {
        let collision = agent
            .ext
            .try_register(Arc::new(Probe("search")))
            .unwrap_err();
        assert!(collision.to_string().contains("rename the extension"));
        assert!(agent.ext.owner("search").is_none());
        let shown = search(agent, "search");
        assert!(shown.iter().all(|entry| entry["tool"] == "search"));
        let load = search(agent, "tools.load").pop().unwrap();
        let params = load["parameters"].as_str().unwrap();
        assert!(
            params.contains("action*: load") && params.contains("names*: array"),
            "{params}"
        );
        assert!(!params.contains("query"), "{params}");
        let listed = all_entries(agent);
        assert!(listed.iter().all(|entry| entry["name"] != "search"));
        assert!(!agent.enabled_tools.contains("search"));
    });
}

#[test]
fn withheld_facade_operation_refuses_native_qualified_and_conflicting_calls() {
    use crate::agent::run::public_tools;
    with_agent("", |agent| {
        // A flattened family schema may contain a sibling even when the selected action was
        // withheld. The provider-visible request, not the facade's full schema, owns admission.
        let mut tools = agent.schemas(&["bg".into(), "tool_search".into()]).unwrap();
        public_tools::project_with(
            &mut tools,
            |route| route.action != "watch",
            Some(&agent.ext),
        );
        for (name, arguments, error) in [
            (
                "jobs",
                json!({"action":"watch","after_secs":60}),
                "not offered",
            ),
            ("jobs.watch", json!({"after_secs":60}), "not offered"),
            (
                "bg",
                json!({"action":"watch","after_secs":60}),
                "not offered",
            ),
            (
                "jobs.list",
                json!({"action":"watch","after_secs":60}),
                "conflicting",
            ),
        ] {
            let mut call = ToolCall {
                id: "withheld".into(),
                name: name.into(),
                arguments: arguments.clone(),
                malformed_arguments: false,
            };
            let why = public_tools::decode(&mut call, &tools).unwrap_err();
            assert!(why.contains(error), "{name}: {why}");
            assert_eq!(call.name, name);
            assert_eq!(call.arguments, arguments);
        }
        for (name, arguments, owner) in [
            ("jobs.list", json!({}), "bg"),
            (
                "functions.tools.discover:0",
                json!({"query":"*"}),
                "tool_search",
            ),
        ] {
            let mut call = ToolCall {
                id: "available".into(),
                name: name.into(),
                arguments,
                malformed_arguments: false,
            };
            public_tools::decode(&mut call, &tools).unwrap();
            assert_eq!(call.name, owner);
        }
    });
}

#[test]
fn ordinary_queries_that_resemble_listing_syntax_still_search() {
    with_agent("", |agent| {
        register_probes(agent, "listprobe_", 2);
        for query in ["*x", "a*", "list*"] {
            let output = dispatch_query(agent, query);
            assert!(!output.is_error, "{query}: {}", output.text);
            let value: Value = serde_json::from_str(&output.text).unwrap();
            assert!(
                value.is_array() || value["search_matches"] == json!([]),
                "{query}: {value}"
            );
        }
    });
}

#[test]
fn search_miss_returns_bounded_eligible_catalog_without_loading_tools() {
    with_agent(
        "[assistance]\ncompact_tools=false\nlean_local=true",
        |agent| {
            register_probes(agent, "fallback_probe_", 20);
            let before = agent.offered();
            // Use an absent token: words like "no" or "such" legitimately rank catalog prose.
            let page = listing(agent, "zqjxvnomatchzz");
            assert_eq!(page["search_matches"], json!([]));
            assert_eq!(page["listing"], true);
            assert_eq!(page["page"], 0);
            assert!(page["tools"].as_array().unwrap().len() <= discovery::TOOL_LIST_PAGE);
            assert!(page["next_query"].is_string());
            for entry in page["tools"].as_array().unwrap() {
                assert!(agent.tool_eligible(entry["name"].as_str().unwrap()));
            }
            assert_eq!(agent.offered(), before);
            assert!(agent.discovered_tools().is_empty());
        },
    );
}

#[test]
fn discovery_reports_readiness_without_executing_or_hiding_unknown_tools() {
    with_agent(
        "[assistance]\ncompact_tools=false\nlean_local=true",
        |agent| {
            agent
                .ext
                .try_register(Arc::new(Probe("mcp__lab__operate")))
                .unwrap();
            let before = agent.offered();
            let entries = all_entries(agent);
            assert_eq!(agent.offered(), before);
            let probe = entries
                .iter()
                .find(|entry| entry["name"] == "mcp__lab__operate")
                .unwrap();
            assert_eq!(probe["readiness"]["state"], "unknown");
            let read = entries
                .iter()
                .find(|entry| entry["name"] == "read.file")
                .unwrap();
            assert_eq!(read["readiness"]["state"], "ready");
            let matches = search(agent, "mcp__lab__operate");
            assert_eq!(matches[0]["readiness"]["state"], "unknown");
            assert_eq!(matches[0]["enabled_next_round"], true);
        },
    );
}

struct ReadinessProbe(&'static str, crate::tools::surface::catalog::Readiness);
impl Tool for ReadinessProbe {
    fn name(&self) -> &str {
        self.0
    }
    fn schema(&self) -> Value {
        Probe(self.0).schema()
    }
    fn readiness(&self, _: &Config) -> crate::tools::surface::catalog::Readiness {
        self.1.clone()
    }
    fn needs_approval(&self, _: &Value) -> bool {
        true
    }
    fn call(&self, _: &ToolContext, _: &Value) -> ToolOutput {
        panic!("discovery must not execute or probe readiness tools")
    }
}

#[test]
fn capability_search_prefers_ready_ties_before_activation_and_result_caps() {
    use crate::tools::surface::catalog::Readiness;
    with_agent(
        "[assistance]\ncompact_tools=false\nlean_local=true",
        |agent| {
            for index in 0..10 {
                let name = Box::leak(format!("cap_{index:02}").into_boxed_str());
                let readiness = if index == 9 {
                    Readiness::Ready
                } else {
                    Readiness::MissingPrerequisite {
                        reason: "fixture prerequisite missing".into(),
                    }
                };
                agent
                    .ext
                    .try_register(Arc::new(ReadinessProbe(name, readiness)))
                    .unwrap();
            }
            let entries = search(agent, "spectrographyquux");
            assert_eq!(entries.len(), 8);
            assert_eq!(entries[0]["name"], "cap_09");
            assert_eq!(entries[0]["readiness"]["state"], "ready");
            assert_eq!(entries[0]["enabled_next_round"], true);
            assert_eq!(entries[1]["name"], "cap_00");
            assert_eq!(entries[1]["readiness"]["state"], "missing_prerequisite");
            assert_eq!(entries[2]["name"], "cap_01");
            assert_eq!(
                entries
                    .iter()
                    .filter(|entry| entry["enabled_next_round"] == true)
                    .count(),
                3
            );
            assert_eq!(agent.discovered_tools(), ["cap_09", "cap_00", "cap_01"]);
            let listed = all_entries(agent);
            assert_eq!(
                listed
                    .iter()
                    .filter(|entry| entry["name"].as_str().unwrap().starts_with("cap_"))
                    .count(),
                10
            );
        },
    );
}

#[test]
fn exact_blocked_name_remains_discoverable_but_cannot_bypass_eligibility() {
    use crate::tools::surface::catalog::Readiness;
    for (readiness, expected) in [
        (
            Readiness::MissingPrerequisite {
                reason: "fixture prerequisite missing".into(),
            },
            "missing_prerequisite",
        ),
        (
            Readiness::Unsupported {
                reason: "fixture platform unsupported".into(),
            },
            "unsupported",
        ),
    ] {
        with_agent(
            "[assistance]\ncompact_tools=false\nlean_local=true",
            |agent| {
                agent
                    .ext
                    .try_register(Arc::new(ReadinessProbe("blocked_probe", readiness)))
                    .unwrap();
                let entries = search(agent, "  BLOCKED_PROBE  ");
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0]["name"], "blocked_probe");
                assert_eq!(entries[0]["readiness"]["state"], expected);
                assert_eq!(entries[0]["enabled_next_round"], true);
                assert!(agent.offered().contains(&"blocked_probe".to_owned()));
                agent.modes.launch.tools = Some(["tool_search".to_owned()].into());
                assert!(!agent.tool_eligible("blocked_probe"));
                let entries = search(agent, "blocked_probe");
                assert!(
                    entries.iter().all(|entry| {
                        let name = entry["name"].as_str().unwrap();
                        name != "blocked_probe" && agent.public_discovery(false).contains_key(name)
                    }),
                    "{entries:?}"
                );
                assert!(!agent.offered().contains(&"blocked_probe".to_owned()));
            },
        );
    }
}

#[test]
fn explicit_loading_keeps_large_eligible_selections_and_complete_receipts() {
    with_agent(
        "[assistance]\ncompact_tools=false\nlean_local=true",
        |agent| {
            register_probes(agent, "many_", 70);
            let names: Vec<_> = (0..70).map(|index| format!("many_{index:02}")).collect();
            // `names` is bounded at 32 per call (the model-facing contract); a large selection
            // arrives over several calls, each with a complete receipt, and all of it stays offered.
            for batch in names.chunks(32) {
                let output = crate::agent::run::tool_exposure::default_offer_tests::load_tools(
                    agent,
                    json!({"names":batch}),
                );
                assert!(!output.is_error, "{}", output.text);
                let entries = output.data.as_ref().unwrap()["tools"].as_array().unwrap();
                assert_eq!(entries.len(), batch.len());
                for (entry, name) in entries.iter().zip(batch) {
                    assert_eq!(entry["name"], *name);
                    assert_eq!(entry["enabled_next_round"], true);
                }
            }
            let offered = agent.offered();
            for name in &names {
                assert!(offered.contains(name), "{name}");
            }
            let output = crate::agent::run::tool_exposure::default_offer_tests::load_tools(
                agent,
                json!({"names":names}),
            );
            assert!(
                output.is_error,
                "names beyond the declared bound are refused"
            );
        },
    );
}

#[cfg(unix)]
#[test]
fn exact_builtin_lookups_do_not_wait_for_connecting_mcp_servers() {
    // `sleep` never answers `initialize`, so the server stays connecting until its budget ends.
    let servers: crate::config::types::Config = toml::from_str(
        "[mcp.slow]\nprogram=\"/bin/sleep\"\nargs=[\"30\"]\nconnect_timeout_secs=5\n",
    )
    .unwrap();
    with_agent("", |agent| {
        let mut config = agent.config.clone();
        config.mcp = servers.mcp;
        agent.ext.attach_connecting_mcp(&config);
        assert!(
            agent.ext.mcp_connecting().is_some(),
            "fixture must be connecting"
        );
        for query in ["read.file", "select:read.file,grep", "select:search.text"] {
            let output = dispatch_query(agent, query);
            assert!(!output.is_error, "{query}: {}", output.text);
            assert!(agent.ext.mcp_connecting().is_some(), "{query} waited");
        }
        for name in ["read.file", "grep", "search"] {
            assert!(!agent.awaits_mcp(name), "{name}");
        }
        assert!(agent.awaits_mcp("mcp__slow__run"));

        let output = dispatch_query(agent, "select:mcp__slow__run");
        assert!(
            agent.ext.mcp_connecting().is_none(),
            "an unknown name waits"
        );
        let result: Value = serde_json::from_str(&output.text).unwrap();
        assert_eq!(result[0]["status"], "unavailable");
        let next = result[0]["next"].as_str().unwrap();
        assert!(next.contains("unavailable servers: slow"), "{next}");
    });
}

#[test]
fn an_excluded_builtin_is_reported_as_excluded_not_unknown() {
    with_agent("", |agent| {
        agent.modes.launch.tools = Some(["tool_search", "glob"].map(str::to_owned).into());
        let output = dispatch_query(agent, "select:search.text,no_such_tool");
        let result: Value = serde_json::from_str(&output.text).unwrap();
        assert!(
            result[0]["next"]
                .as_str()
                .unwrap()
                .contains("allowlist excludes it")
        );
        assert!(
            result[1]["next"]
                .as_str()
                .unwrap()
                .contains("not an eligible tool name")
        );
    });
}
