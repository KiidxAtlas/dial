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
