use super::*;

fn call(name: &str, args: Value) -> ToolCall {
    ToolCall {
        id: "call".into(),
        name: name.into(),
        arguments: args,
        malformed_arguments: false,
    }
}

#[test]
fn exact_search_routes_only_to_the_owner_actually_offered() {
    let mut tools = crate::tools::schemas(&["glob"], Default::default()).unwrap();
    project(&mut tools);
    crate::tools::surface::catalog::Catalog::validate_schemas(&tools).unwrap();
    assert_eq!(tools[0]["function"]["name"], "search");
    let mut paths = call("search", json!({"action":"paths","pattern":"*.rs"}));
    decode(&mut paths, &tools).unwrap();
    assert_eq!(paths.name, "glob");
    assert_eq!(paths.arguments, json!({"pattern":"*.rs"}));
    for (name, args) in [
        ("search", json!({"action":"text","pattern":"value"})),
        ("search.paths", json!({"action":"text","pattern":"value"})),
        ("search", json!({"pattern":"*.rs"})),
        ("search", json!({"action":"paths"})),
    ] {
        let mut rejected = call(name, args.clone());
        assert!(decode(&mut rejected, &tools).is_err());
        assert_eq!(rejected.name, name);
        assert_eq!(rejected.arguments, args);
    }
}

#[test]
fn path_lookup_recovers_glob_alias_without_overriding_a_pattern() {
    let mut tools = crate::tools::schemas(&["glob", "grep"], Default::default()).unwrap();
    project(&mut tools);
    for (name, args) in [
        (
            "search",
            json!({"action":"paths","path":"benchmarks","glob":"**/*.sh"}),
        ),
        (
            "search.paths",
            json!({"path":"benchmarks","glob":"**/*.sh"}),
        ),
        (
            "search.paths",
            json!({"path":"benchmarks","pattern":"**/*.sh","glob":"**/*.sh"}),
        ),
    ] {
        let mut request = call(name, args);
        decode(&mut request, &tools).unwrap();
        assert_eq!(request.name, "glob");
        assert_eq!(
            request.arguments,
            json!({"path":"benchmarks","pattern":"**/*.sh"})
        );
    }
    let args = json!({"pattern":"**/*.rs","glob":"**/*.sh"});
    let mut conflicting = call("search.paths", args.clone());
    let error = decode(&mut conflicting, &tools).unwrap_err();
    assert!(
        error.contains("conflicting `pattern` and `glob`"),
        "{error}"
    );
    assert_eq!(conflicting.arguments, args);

    let mut text = call("search.text", json!({"pattern":"needle","glob":"**/*.sh"}));
    decode(&mut text, &tools).unwrap();
    assert_eq!(text.arguments, json!({"pattern":"needle","glob":"**/*.sh"}));
}

#[test]
fn factored_group_preserves_owner_types_and_closed_branches_on_the_wire() {
    let mut tools = crate::tools::schemas(&["glob", "grep"], Default::default()).unwrap();
    project(&mut tools);
    let params = parameters(&tools[0]);
    for (arguments, accepted) in [
        (json!({"action":"paths","pattern":"*.rs"}), true),
        (
            json!({"action":"text","pattern":"abc","literal":true}),
            true,
        ),
        (json!({"action":"paths","pattern":7}), false),
        (
            json!({"action":"paths","pattern":"*.rs","literal":true}),
            false,
        ),
        (json!({"action":"text"}), false),
    ] {
        assert_eq!(
            crate::runtime::schema::validate(params, &arguments).is_ok(),
            accepted,
            "wire: {arguments}"
        );
        assert_eq!(
            decode(&mut call("search", arguments.clone()), &tools).is_ok(),
            accepted,
            "owner: {arguments}"
        );
    }
}

/// xAI answers HTTP 400 for the whole request when any property schema is `false`.
#[test]
fn hosted_requests_carry_no_false_property_schemas_and_still_accept_each_launch_form() {
    fn forbidden(value: &Value, path: &str, found: &mut Vec<String>) {
        match value {
            Value::Object(object) => {
                for (key, value) in object {
                    let path = format!("{path}/{key}");
                    if key == "properties"
                        && let Some(properties) = value.as_object()
                    {
                        found.extend(
                            properties
                                .iter()
                                .filter(|(_, schema)| schema.is_boolean())
                                .map(|(name, _)| format!("{path}/{name}")),
                        );
                    }
                    forbidden(value, &path, found);
                }
            }
            Value::Array(items) => {
                for (index, value) in items.iter().enumerate() {
                    forbidden(value, &format!("{path}/{index}"), found);
                }
            }
            _ => {}
        }
    }

    let config = crate::config::types::Config::default();
    let mut tools: Vec<_> = crate::tools::exec::background::tools(&config)
        .iter()
        .map(|tool| tool.schema())
        .collect();
    tools.push(crate::agent::workers::subagents::schema(&config));
    project(&mut tools);
    let mut authored = Vec::new();
    forbidden(&json!(tools), "", &mut authored);
    assert!(!authored.is_empty(), "the offers must exercise the rewrite");

    let chat = crate::llm::Chat {
        messages: vec![json!({"role":"user","content":"x"})],
        tools,
        temperature: 0.0,
        max_tokens: 16,
        seed: None,
    };
    let body = crate::llm::responses::request("grok-4", &chat, None).unwrap();
    let mut sent = Vec::new();
    forbidden(&body["tools"], "", &mut sent);
    assert_eq!(sent, Vec::<String>::new());

    let offered = body["tools"][0]["tools"].as_array().unwrap();
    for (name, arguments) in [
        (
            "jobs",
            json!({"action":"start","command":"echo test","cwd":"."}),
        ),
        (
            "jobs",
            json!({"action":"start","name":"probe","call":{"name":"read","arguments":{}}}),
        ),
        (
            "agent",
            json!({"action":"start","role":"scout","task":"a","scope":"b","deliverable":"c"}),
        ),
        (
            "agent",
            json!({"action":"start","tasks":[{"role":"scout","task":"a"}]}),
        ),
    ] {
        let tool = offered.iter().find(|tool| tool["name"] == name).unwrap();
        crate::runtime::schema::validate(&tool["parameters"], &arguments)
            .unwrap_or_else(|error| panic!("{name} {arguments}: {error}"));
    }
}

#[test]
fn grok_jobs_offer_has_one_object_root_without_changing_dispatch() {
    let mut tools: Vec<_> = crate::tools::exec::background::tools(&Default::default())
        .iter()
        .map(|tool| tool.schema())
        .collect();
    project(&mut tools);
    let chat = crate::llm::Chat {
        messages: vec![json!({"role":"user","content":"hello"})],
        tools,
        temperature: 0.0,
        max_tokens: 16,
        seed: None,
    };
    let jobs = |model| {
        let body = crate::llm::responses::request(model, &chat, None).unwrap();
        body["tools"][0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "jobs")
            .unwrap()["parameters"]
            .clone()
    };
    let params = jobs("grok-4.7");
    assert_eq!(params["type"], "object");
    for keyword in ["oneOf", "anyOf"] {
        assert!(params.get(keyword).is_none(), "unexpected {keyword}");
    }
    for key in ["action", "command", "call"] {
        assert!(params["properties"].get(key).is_some(), "missing {key}");
    }
    assert!(jobs("gpt-5")["oneOf"].is_array());
    let mut invalid = call("jobs", json!({"action":"start"}));
    assert!(decode(&mut invalid, &chat.tools).is_err());
}

#[test]
fn grouped_projection_cannot_gain_an_owner_or_weaken_its_schema_through_a_hook() {
    let offer = crate::tools::schemas(&["glob"], Default::default()).unwrap();
    let mut rewritten = crate::tools::schemas(&["glob", "grep"], Default::default()).unwrap();
    rewritten[0]["function"]["parameters"]["required"] = json!([]);
    limit_to_offer(&mut rewritten, &offer);
    project(&mut rewritten);
    for args in [
        json!({"action":"paths"}),
        json!({"action":"text","pattern":"x"}),
    ] {
        assert!(decode(&mut call("search", args), &rewritten).is_err());
    }
    assert!(
        decode(
            &mut call("search.paths", json!({"pattern":"*.rs"})),
            &rewritten
        )
        .is_ok()
    );
}

#[test]
fn normalized_legacy_calls_and_callbacks_require_the_exact_callable_wire_action() {
    let names = ["bash".to_owned()];
    let mut scopes = crate::tools::schemas(&["bash"], Default::default()).unwrap();
    project(&mut scopes);
    let shell = scopes.pop().unwrap();
    let mut deferred = shell.clone();
    tool_offer::mark(
        &mut deferred,
        tool_offer::Mark {
            callable: false,
            deferred: true,
        },
    );
    let route = routes()
        .find(|route| route.public == "shell" && route.action == "run")
        .unwrap();
    for (sent, callable) in [
        (vec![shell], true),
        (vec![deferred], false),
        (vec![], false),
    ] {
        for spelling in ["run_command", "functions.execute_command:2", "bash"] {
            let mut legacy = call(spelling, json!({"command":"printf test"}));
            legacy.name =
                super::super::tool_compat::canonical_name(&legacy.name, &names).into_owned();
            assert_eq!(
                verify_native_offer(&legacy, &sent).is_ok(),
                callable,
                "{spelling}"
            );
        }
        with_callback_offer(&sent, || {
            assert_eq!(callback_owner_available("bash"), callable);
            assert_eq!(callback_route_available(route), callable);
        });
        assert!(
            callback_route_available(route),
            "request scope must not leak"
        );
    }
}

#[test]
fn every_projected_function_name_is_reserved_at_registration() {
    let from_routes: BTreeSet<_> = routes().map(|route| route.public).collect();
    let reserved: BTreeSet<_> = crate::config::tools::selectors::PUBLIC_FAMILIES
        .iter()
        .copied()
        .collect();
    assert_eq!(from_routes, reserved);
}

#[test]
fn public_action_inventory_rejects_undeclared_owner_collisions() {
    let mut actions: BTreeMap<_, Vec<&Route>> = BTreeMap::new();
    for route in routes() {
        actions
            .entry((route.public, route.action))
            .or_default()
            .push(route);
    }
    assert!(!actions.is_empty());
    for ((family, action), routes) in actions {
        if let [route] = routes.as_slice() {
            assert!(
                !(family == "plan"
                    && route.owner == "evidence"
                    && research::evidence_control(action)),
                "missing native owner for {family}.{action}"
            );
            continue;
        }
        // These controls deliberately support both a facade and a direct owner.
        let known_pair = matches!(routes.as_slice(), [facade, native] if
            (research::schema_owner(facade) == Some(native.owner)
                && native.owner != "evidence"
                && facade.owner_action == Some(("action", action)))
            || (family == "git"
                && facade.owner == "git"
                && native.owner != "git"
                && execution::schema_owner(facade) == native.owner
                && facade.owner_action.is_none()
                && native.owner_action.is_none())
            || ((family, action) == ("memory", "codebase")
                && facade.owner == "memory"
                && native.owner == memory::schema_owner(facade)
                && facade.owner_action == Some(("store", "codebase"))
                && native.owner_action.is_none()));
        assert!(
            known_pair,
            "undeclared owner collision for {family}.{action}: {routes:?}"
        );
    }
}

#[test]
fn rewriting_an_owner_action_enum_cannot_grant_a_sibling_action() {
    let schema = crate::agent::workers::subagents::schema(&crate::config::types::Config::default());
    let mut rewritten = vec![schema.clone()];
    rewritten[0]["function"]["parameters"]["properties"]["action"]["enum"] = json!(["run"]);
    limit_to_offer(&mut rewritten, &[schema]);
    project(&mut rewritten);
    assert!(offers_action(&rewritten, "agent", "run", "task"));
    for (owner, args) in [
        ("task", json!({"action":"start"})),
        ("agent", json!({"action":"start"})),
    ] {
        assert!(decode(&mut call(owner, args), &rewritten).is_err());
    }
}

#[test]
fn removing_the_notebook_text_shape_withholds_notes_write_from_every_spelling() {
    let notes = crate::agent::window::context_notes::schema("context_notes").unwrap();
    let mut rewritten = vec![notes.clone()];
    rewritten[0]["function"]["parameters"]["properties"] = json!({});
    limit_to_offer(&mut rewritten, &[notes]);
    project(&mut rewritten);
    let mut read = call("plan", json!({"action":"notes_read"}));
    assert!(decode(&mut read, &rewritten).is_ok());
    assert!(verify_native_offer(&read, &rewritten).is_ok());
    for (name, args) in [
        ("plan", json!({"action":"notes_write","text":"private"})),
        ("plan.notes_write", json!({"text":"private"})),
        ("context_notes", json!({"text":"private"})),
    ] {
        let mut write = call(name, args);
        assert!(
            decode(&mut write, &rewritten)
                .and_then(|()| verify_native_offer(&write, &rewritten))
                .is_err()
        );
    }
}

fn schema_keywords(schema: &Value, found: &mut std::collections::BTreeSet<String>) {
    let Some(schema) = schema.as_object() else {
        return;
    };
    for (keyword, value) in schema {
        found.insert(keyword.clone());
        match (keyword.as_str(), value) {
            ("enum" | "const" | "default" | "required", _) => {}
            ("properties" | "patternProperties" | "$defs", Value::Object(schemas)) => {
                for schema in schemas.values() {
                    schema_keywords(schema, found);
                }
            }
            (_, Value::Array(schemas)) => {
                for schema in schemas {
                    schema_keywords(schema, found);
                }
            }
            (_, schema) => schema_keywords(schema, found),
        }
    }
}

fn built_in_offer(agent: &mut crate::agent::Agent<'_>) -> crate::llm::Chat {
    let names = agent.public_catalog_candidates();
    let tools = agent.public_tool_schemas(&names).unwrap();
    assert!(
        tools.len() > 10,
        "the check must cover the built-in catalog"
    );
    crate::llm::Chat {
        messages: vec![json!({"role":"user","content":"x"})],
        tools,
        temperature: 0.0,
        max_tokens: 16,
        seed: None,
    }
}

/// The keywords built-in definitions send to hosted providers. This is the reviewed baseline, not
/// proof that every provider takes them: one that refuses costs a retry with simpler schemas.
/// Before adding a keyword, check the providers' documented subsets or drop it from the hosted copy
/// (`project_remote_parameters`).
#[test]
fn hosted_built_in_schemas_add_no_unreviewed_keywords() {
    const REVIEWED: &[&str] = &[
        "additionalProperties",
        "anyOf",
        "const",
        "default",
        "description",
        "enum",
        "exclusiveMinimum",
        "if",
        "items",
        "maxItems",
        "maxLength",
        "maxProperties",
        "maximum",
        "minItems",
        "minLength",
        "minProperties",
        "minimum",
        "not",
        "oneOf",
        "pattern",
        "properties",
        "required",
        "then",
        "type",
        "uniqueItems",
    ];
    use crate::agent::run::tool_exposure::default_offer_tests::{with_agent, with_default_agent};
    let check = |agent: &mut crate::agent::Agent<'_>| {
        let body = crate::llm::responses::request("grok-4", &built_in_offer(agent), None).unwrap();
        let mut found = std::collections::BTreeSet::new();
        for tool in body["tools"].as_array().unwrap() {
            for tool in tool["tools"].as_array().unwrap_or(&vec![tool.clone()]) {
                schema_keywords(&tool["parameters"], &mut found);
            }
        }
        found.retain(|keyword| !REVIEWED.contains(&keyword.as_str()));
        assert!(found.is_empty(), "unreviewed schema keywords: {found:?}");
    };
    with_default_agent("", check);
    with_agent("", check);
}

/// After a refusal the whole built-in catalog is resent with basic keywords only, and no tool or
/// argument name is lost.
#[test]
fn a_schema_refusal_resends_every_built_in_tool_in_basic_form() {
    use crate::llm::fake;
    fn argument_names(parameters: &Value) -> std::collections::BTreeSet<String> {
        let mut names: std::collections::BTreeSet<_> = parameters["properties"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, schema)| **schema != json!(false))
            .map(|(name, _)| name.clone())
            .collect();
        for keyword in ["oneOf", "anyOf", "allOf"] {
            for branch in parameters[keyword].as_array().into_iter().flatten() {
                names.extend(argument_names(branch));
            }
        }
        names
    }
    crate::agent::run::tool_exposure::default_offer_tests::with_default_agent("", |agent| {
        let chat = built_in_offer(agent);
        let server = fake::serve(vec![
            fake::json(
                400,
                &json!({"error":{"message":"property schema is not supported"}}),
            ),
            fake::json(
                200,
                &json!({"choices":[{"finish_reason":"stop","message":{"content":"ok"}}]}),
            ),
        ]);
        let mut backend = crate::llm::provider::Backend::new(
            crate::llm::provider::ProviderKind::Endpoint {
                base_url: format!("{}/v1", server.url),
                model: "test".into(),
                api_key: None,
            },
            std::path::PathBuf::new(),
            5,
        );
        assert_eq!(backend.chat(None, &chat, 5, None).unwrap().text, "ok");
        let sent = fake::body(&server.requests()[1]);
        let sent = sent["tools"].as_array().unwrap();
        assert_eq!(sent.len(), chat.tools.len());
        let mut found = std::collections::BTreeSet::new();
        for (sent, authored) in sent.iter().zip(&chat.tools) {
            let (sent, authored) = (&sent["function"], &authored["function"]);
            assert_eq!(sent["name"], authored["name"]);
            assert_eq!(
                argument_names(&sent["parameters"]),
                argument_names(&authored["parameters"]),
                "{}",
                sent["name"]
            );
            schema_keywords(&sent["parameters"], &mut found);
        }
        for keyword in &found {
            assert!(
                [
                    "description",
                    "enum",
                    "items",
                    "properties",
                    "required",
                    "type"
                ]
                .contains(&keyword.as_str()),
                "{keyword}"
            );
        }
    });
}
