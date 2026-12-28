use super::super::{decode, decode_routed, encode, project, project_with};
use crate::agent::run::calls::validate;
use crate::agent::safety::approval::needs_approval;
use crate::agent::workflow::{exploration, todo};
use crate::agent::{outcome::completion, verify::revert_edit};
use crate::config::types::{Config, EditMode};
use crate::llm::ToolCall;
use crate::tools::edit::{ast, editing};
use crate::tools::integrations::ext::Registry;
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;

fn call(name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        id: "planning-test".into(),
        name: name.into(),
        arguments,
        malformed_arguments: false,
    }
}

#[test]
fn todo_routes_have_one_canonical_public_action_per_operation() {
    let mut schemas = vec![todo::schema()];
    project(&mut schemas);

    for (original, action) in [
        (
            json!({"op":"set","tasks":[{"content":"Review results"}]}),
            "create",
        ),
        (json!({"op":"view"}), "view"),
        (json!({"op":"done"}), "update"),
        (
            json!({"op":"record_finding","index":1,"finding":"New dependency","evidence":["pickup.py:4"],"tasks":[{"content":"Preserve pickup"}]}),
            "update",
        ),
        (
            json!({"op":"state_patch","expected_revision":0,"state":{"goal":"Review results"}}),
            "update",
        ),
    ] {
        let mut routed = call("todo", original.clone());
        encode(&mut routed);
        assert_eq!(routed.name, "plan");
        assert_eq!(routed.arguments["action"], action);
        decode(&mut routed, &schemas).unwrap();
        assert_eq!(routed.name, "todo");
        assert_eq!(routed.arguments, original);
    }

    for args in [
        json!({"action":"update","op":"set","tasks":[{"content":"Review results"}]}),
        json!({"action":"update","op":"view"}),
        json!({"action":"update","op":" Set ","tasks":[{"content":"Review results"}]}),
        json!({"action":"update","tasks":[{"content":"Review results"}]}),
        json!({"action":"view","op":"done"}),
    ] {
        let mut routed = call("plan", args.clone());
        assert!(decode(&mut routed, &schemas).is_err(), "{args}");
    }
}

#[test]
fn public_todo_guidance_uses_the_public_selectors() {
    let mut schemas = vec![todo::schema()];
    project(&mut schemas);
    let description = schemas[0]["function"]["description"].as_str().unwrap();
    assert!(
        description.contains(r#"{"action":"create","tasks"#),
        "{description}"
    );
    assert!(!description.contains(r#""op":"set""#), "{description}");

    let mut create = call(
        "plan",
        json!({"action":"create","tasks":[{"content":"Review results"}]}),
    );
    decode(&mut create, &schemas).unwrap();
    assert_eq!(create.name, "todo");
    assert_eq!(create.arguments["op"], "set");
    let mut redundant = call(
        "plan",
        json!({"action":"create","op":"set","tasks":[{"content":"Review results"}]}),
    );
    assert_eq!(
        decode(&mut redundant, &schemas).unwrap_err(),
        "plan.create: cannot override the owner's selector"
    );

    let ext = Registry::default();
    for route in super::ROUTES.iter().filter(|route| route.owner == "todo") {
        let schema = super::super::route_schema(&todo::schema(), route, &ext);
        let description = schema["function"]["description"].as_str().unwrap();
        assert!(!description.contains(r#""op":"set""#), "{description}");
    }
}

#[test]
fn legacy_todo_defaults_never_assume_the_plan_state_or_bypass_a_withheld_action() {
    use super::super::verify_native_offer;

    let mut full = vec![todo::schema()];
    project(&mut full);
    let mut create_only = vec![todo::schema()];
    project_with(&mut create_only, |route| route.action == "create", None);
    let mut plan = todo::TodoList::default();
    for content in ["first", "second"] {
        let mut implicit = call("todo", json!({"content":content}));
        assert!(verify_native_offer(&implicit, &full).is_ok());
        assert!(verify_native_offer(&implicit, &create_only).is_err());
        encode(&mut implicit);
        assert_eq!(implicit.name, "todo", "history has no pre-call plan state");
        assert!(!plan.call(&implicit.arguments).is_error);
    }
    let mut done = call("todo", json!({"op":null,"done":true,"note":"verified"}));
    assert!(verify_native_offer(&done, &full).is_ok());
    assert!(verify_native_offer(&done, &create_only).is_err());
    encode(&mut done);
    assert_eq!(
        done.arguments,
        json!({"action":"update","op":"done","finding":"verified"})
    );
    decode(&mut done, &full).unwrap();
    assert!(!plan.call(&done.arguments).is_error);
    assert_eq!(plan.snapshot()[0]["content"], "first");
    assert_eq!(plan.snapshot()[1]["content"], "second");
}

#[test]
fn a_refusal_identifies_only_the_exact_offered_owner_without_lowering_the_call() {
    for (name, args, offer_update, expected) in [
        (
            "plan",
            json!({"action":"update","op":"done","finding":42}),
            true,
            Some(("update", "todo")),
        ),
        (
            "plan.update",
            json!({"op":"done","finding":42}),
            true,
            Some(("update", "todo")),
        ),
        (
            "plan",
            json!({"action":"update","op":"done","finding":42}),
            false,
            None,
        ),
        (
            "plan.update",
            json!({"action":"create","op":"done"}),
            true,
            None,
        ),
        (
            "plan",
            json!({"action":"finish","outcome":"blocked"}),
            true,
            Some(("finish", "finish")),
        ),
    ] {
        let mut schemas = vec![todo::schema(), completion::schema()];
        project_with(
            &mut schemas,
            |route| route.action != "update" || offer_update,
            None,
        );
        let mut rejected = call(name, args.clone());
        let refusal = decode_routed(&mut rejected, &schemas).expect_err("the call must be refused");
        assert_eq!(
            refusal.route.map(|route| (route.action, route.owner)),
            expected,
            "{name}: {args}"
        );
        if expected == Some(("finish", "finish")) {
            for field in ["outcome", "summary", "reason"] {
                assert!(refusal.reason.contains(field), "{}", refusal.reason);
            }
        }
        assert_eq!(rejected.name, name);
        assert_eq!(rejected.arguments, args);
    }
}

#[test]
fn plan_actions_retain_owner_requirements_and_lifecycle() {
    let finish = completion::schema();
    let mut schemas = vec![
        todo::schema(),
        finish.clone(),
        exploration::schema("checkpoint").unwrap(),
    ];
    project(&mut schemas);

    let mut plan = todo::TodoList::new();
    for (args, valid) in [
        (json!({"action":"create"}), false),
        (
            json!({"action":"create","tasks":[{"content":"Review results"}]}),
            true,
        ),
        (json!({"action":"update","op":"block","index":1}), false),
        (json!({"action":"update","op":"done","index":1}), true),
        (json!({"action":"view"}), true),
    ] {
        let mut routed = call("plan", args.clone());
        let accepted = decode(&mut routed, &schemas).is_ok() && {
            assert_eq!(routed.name, "todo");
            !plan.call(&routed.arguments).is_error
        };
        assert_eq!(accepted, valid, "{args}");
    }
    assert_eq!(plan.progress(), (1, 1));

    for (args, valid) in [
        (json!({"action":"finish","outcome":"answered"}), false),
        (
            json!({"action":"finish","outcome":"blocked","summary":"Unfinished"}),
            false,
        ),
        (
            json!({"action":"finish","outcome":"answered","summary":"Reviewed"}),
            true,
        ),
    ] {
        let mut routed = call("plan", args.clone());
        let accepted = decode(&mut routed, &schemas).is_ok() && {
            assert_eq!(routed.name, "finish");
            validate(&finish["function"]["parameters"], &routed.arguments).is_ok()
                && completion::Finish::parse(&routed.arguments).is_ok()
        };
        assert_eq!(accepted, valid, "{args}");
    }

    let mut checkpoint = exploration::Lifecycle::default();
    let cancel = AtomicBool::new(false);
    for (args, valid) in [
        (json!({"action":"checkpoint","operation":"start"}), false),
        (
            json!({"action":"checkpoint","operation":"rewind","report":"No active checkpoint"}),
            false,
        ),
        (
            json!({"action":"checkpoint","operation":"start","goal":"Review results"}),
            true,
        ),
    ] {
        let mut routed = call("plan", args.clone());
        let accepted = decode(&mut routed, &schemas).is_ok() && {
            assert_eq!(routed.name, "checkpoint");
            !checkpoint
                .request(&routed, "test-owner", String::new(), String::new(), &cancel)
                .is_error
        };
        assert_eq!(accepted, valid, "{args}");
    }
    assert!(matches!(
        checkpoint.pending,
        Some(exploration::Request::Checkpoint { .. })
    ));
    let mut checkpoint = exploration::Lifecycle::restore(
        &json!({"exploration":{"active":{
            "owner_id":"test-owner","entry_id":"start","message_count":2,
            "started_at":"2026-12-01T00:00:00Z","goal":"Review results"
        }}}),
        "test-owner",
    );
    let mut rewind = call(
        "plan",
        json!({"action":"checkpoint","operation":"rewind","report":"Reviewed"}),
    );
    decode(&mut rewind, &schemas).unwrap();
    let output = checkpoint.request(&rewind, "test-owner", String::new(), String::new(), &cancel);
    assert!(!output.is_error, "{}", output.text);
    let receipt = output.data.unwrap();
    assert_eq!(receipt["requested"], true);
    assert_eq!(receipt["rewound"], false);
    assert!(checkpoint.requested_rewind());
}

#[test]
fn edit_actions_retain_native_grammar_and_mutation_approval() {
    let mut registry = Registry::new();
    for tool in ast::tools(&Config::default()) {
        registry.register(tool);
    }
    let offered = editing::schema(EditMode::Hashline);
    let structural = registry.get("ast_edit").unwrap().schema();
    let revert = revert_edit::schema();
    let mut schemas = vec![offered, structural, revert.clone()];
    project(&mut schemas);
    let parameters = &schemas[0]["function"]["parameters"];
    let description = schemas[0]["function"]["description"].as_str().unwrap();
    // Hashline names the other accepted forms in prose; the offered fields stay its own.
    assert!(description.contains("Also accepts"));
    assert!(parameters["properties"].get("old_string").is_none());
    assert!(parameters["properties"].get("input").is_some());
    assert!(parameters["properties"].get("old_string").is_none());
    assert!(parameters["properties"].get("new_string").is_none());
    assert!(parameters["properties"].get("edits").is_none());

    for (native, mode) in [
        (
            json!({"path":"a.rs","old_string":"old","new_string":"new"}),
            EditMode::Replace,
        ),
        (
            json!({"path":"a.rs","old_string":"old","new_string":"new","replace_all":true,"expected_sha256":"a".repeat(64)}),
            EditMode::Replace,
        ),
        (
            json!({"path":"a.rs","edits":[{"op":"update","diff":"-old\n+new"}]}),
            EditMode::Patch,
        ),
        (
            json!({"input":"*** Begin Patch\n*** Update File: a.rs\n@@\n-old\n+new\n*** End Patch\n"}),
            EditMode::ApplyPatch,
        ),
        (
            json!({"input":"[a.rs#TAG]\nPUT 1.=1:\n+new"}),
            EditMode::Hashline,
        ),
    ] {
        let mut routed = call("edit", native);
        encode(&mut routed);
        assert_eq!(routed.arguments["action"], "modify");
        if matches!(mode, EditMode::Hashline | EditMode::ApplyPatch) {
            validate(parameters, &routed.arguments).unwrap();
        } else {
            assert!(validate(parameters, &routed.arguments).is_err());
        }
        decode(&mut routed, &schemas).unwrap();
        assert_eq!(routed.name, "edit");
        assert_eq!(
            editing::effective_mode(EditMode::Hashline, &routed.arguments),
            mode
        );
        assert!(
            validate(
                &editing::schema(mode)["function"]["parameters"],
                &routed.arguments
            )
            .is_ok()
        );
        assert!(needs_approval(&registry, &routed));
    }

    for (args, owner, needs) in [
        (
            json!({"action":"structural","pattern":"old()","rewrite":"new()"}),
            "ast_edit",
            false,
        ),
        (
            json!({"action":"structural","pattern":"old()","rewrite":"new()","dry_run":false}),
            "ast_edit",
            true,
        ),
        (
            json!({"action":"structural","apply_token":"preview"}),
            "ast_edit",
            true,
        ),
        (
            json!({"action":"revert","path":"a.rs","to":"turn_start"}),
            "revert_edit",
            true,
        ),
    ] {
        let mut routed = call("edit", args);
        decode(&mut routed, &schemas).unwrap();
        assert_eq!(routed.name, owner);
        assert_eq!(needs_approval(&registry, &routed), needs);
    }
    for args in [
        json!({"action":"modify"}),
        json!({"action":"revert"}),
        json!({"action":"modify","input":"[a.rs#TAG]\nPUT 1.=1:\n+new","expected_sha256":"a".repeat(64)}),
        json!({"action":"modify","path":"a.rs","old_string":"old","new_string":"new","edits":[]}),
        json!({"action":"modify","path":"a.rs","old_string":"old","new_string":"new","expected_sha256":"a".repeat(64)}),
        json!({"action":"modify","path":"a.rs","old_string":"old","new_string":"new","replace_all":false,"expected_sha256":"a".repeat(64)}),
        json!({"action":"modify","path":"a.rs","old_string":"old","new_string":"new","replace_all":true,"expected_sha256":"x".repeat(64)}),
        json!({"action":"modify","path":"a.rs","old_string":"old","new_string":"new","replace_all":true,"expected_sha256":null}),
    ] {
        assert!(validate(parameters, &args).is_err(), "{args}");
        let mut rejected = call("edit", args.clone());
        assert!(decode(&mut rejected, &schemas).is_err(), "{args}");
        assert_eq!(rejected.arguments, args);
    }

    let mut withheld = vec![editing::schema(EditMode::Hashline)];
    project(&mut withheld);
    let mut apply = call(
        "edit",
        json!({"action":"structural","apply_token":"preview"}),
    );
    assert!(decode(&mut apply, &withheld).is_err());

    // A valid exact edit cannot opt into an unavailable action on the same public tool.
    let mut structural_only = vec![registry.get("ast_edit").unwrap().schema()];
    project(&mut structural_only);
    let mut guarded = call(
        "edit.modify",
        json!({"path":"a.rs","old_string":"old","new_string":"new","replace_all":true,"expected_sha256":"a".repeat(64)}),
    );
    assert!(decode(&mut guarded, &structural_only).is_err());
}

#[test]
fn planning_mode_and_context_owner_gate_each_public_action() {
    use super::super::route_eligible;
    use crate::agent::run::tool_exposure::default_offer_tests::with_default_agent;

    for notebook in [false, true] {
        with_default_agent(
            &format!("[compaction]\nexperimental_context_management={notebook}"),
            |agent| {
                for (plan_mode, goal_mode, expected) in [
                    (false, false, [notebook, notebook, notebook, false, false]),
                    (true, false, [notebook, false, false, false, true]),
                    (false, true, [notebook, notebook, notebook, true, false]),
                ] {
                    agent.plan_mode = plan_mode;
                    agent.modes.goal.interview = goal_mode;
                    // Include potentially stale native schemas: only the exact current route
                    // policy may expose them, even when another plan action remains callable.
                    let names = ["todo", "context_notes", "new_context", "goal", "exit_plan"];
                    let mut schemas = agent.schemas(&names.map(str::to_owned)).unwrap();
                    project_with(
                        &mut schemas,
                        |route| route_eligible(agent, route),
                        Some(&agent.ext),
                    );
                    assert!(decode(&mut call("plan.view", json!({})), &schemas).is_ok());
                    for ((action, args, owner), expected) in [
                        ("notes_read", json!({}), "context_notes"),
                        ("notes_write", json!({"text":""}), "context_notes"),
                        ("new_context", json!({}), "new_context"),
                        ("goal_create", json!({"objective":"Verify results"}), "goal"),
                        ("exit_plan", json!({"plan":"Verify results"}), "exit_plan"),
                    ]
                    .into_iter()
                    .zip(expected)
                    {
                        let mut routed = call(&format!("plan.{action}"), args.clone());
                        let decoded = decode(&mut routed, &schemas);
                        assert_eq!(decoded.is_ok(), expected, "{action}: {decoded:?}");
                        if expected {
                            assert_eq!(routed.name, owner);
                            assert_eq!(
                                routed.arguments.get("op").and_then(Value::as_str),
                                (action == "goal_create").then_some("create")
                            );
                        }
                        if owner == "context_notes" && action == "notes_write" && !expected {
                            assert!(decode(&mut call(owner, args), &schemas).is_err());
                        }
                    }
                }
                agent.modes.goal.start("Original goal", None);
                agent.goal_tool(&json!({"op":"drop"})).unwrap();
                assert!(
                    agent
                        .goal_tool(&json!({"op":"create","objective":"Replacement"}))
                        .is_err()
                );
                assert_eq!(
                    agent.modes.goal.goal.as_ref().unwrap().objective,
                    "Original goal"
                );
            },
        );
    }
}

#[test]
fn grouped_notebook_actions_keep_native_read_and_mutation_distinct() {
    let mut schemas = vec![crate::agent::window::context_notes::schema("context_notes").unwrap()];
    project(&mut schemas);
    for (args, action) in [
        (json!({}), "notes_read"),
        (json!({"text":""}), "notes_write"),
    ] {
        let mut routed = call("context_notes", args.clone());
        encode(&mut routed);
        assert_eq!(routed.arguments["action"], action);
        decode(&mut routed, &schemas).unwrap();
        assert_eq!(routed.name, "context_notes");
        assert_eq!(routed.arguments, args);
    }
    for (action, args) in [
        ("notes_read", json!({"text":"inject"})),
        ("notes_write", json!({})),
    ] {
        assert!(decode(&mut call(&format!("plan.{action}"), args), &schemas).is_err());
    }
}

#[test]
fn public_edit_preserves_grammar_and_normalizes_aliases_and_optional_nulls() {
    let mut schemas = vec![editing::schema(EditMode::Hashline)];
    project(&mut schemas);
    let description = schemas[0]["function"]["description"].as_str().unwrap();
    assert!(
        description.contains("PUT N.=M:") && description.contains("CUT N.=M"),
        "projected edit lost its configured grammar: {description}"
    );
    // Optional nulls on sibling fields are stripped, while explicit `expected_sha256: null`
    // remains rejected so guarded replace-all never silently degrades.
    let mut with_nulls = call(
        "edit",
        json!({
            "action": "modify",
            "input": "[a.rs#TAG]\nPUT 1.=1:\n+new",
            "verify": null,
            "acceptance": null,
            "allow_syntax_errors": null,
        }),
    );
    decode(&mut with_nulls, &schemas).unwrap();
    assert_eq!(with_nulls.name, "edit");
    assert_eq!(with_nulls.arguments["input"], "[a.rs#TAG]\nPUT 1.=1:\n+new");

    let mut aliased = call(
        "edit",
        json!({
            "action": "modify",
            "file_path": "a.rs",
            "oldString": "old",
            "newString": "",
            "replaceAll": null,
        }),
    );
    decode(&mut aliased, &schemas).unwrap();
    assert_eq!(aliased.arguments["path"], "a.rs");
    assert_eq!(aliased.arguments["old_string"], "old");
    assert_eq!(aliased.arguments["new_string"], "");

    let mut null_sha = call(
        "edit",
        json!({
            "action": "modify",
            "path": "a.rs",
            "old_string": "old",
            "new_string": "new",
            "replace_all": true,
            "expected_sha256": null,
        }),
    );
    assert!(decode(&mut null_sha, &schemas).is_err());

    // Explicit `edits: null` or `path: null` must not misdetect Patch/Replace mode and block
    // `patch` -> `input` aliasing.
    let mut patch_with_null_edits = call(
        "edit",
        json!({
            "action": "modify",
            "patch": "[a.rs#TAG]\nPUT 1.=1:\n+new",
            "edits": null,
            "path": null,
        }),
    );
    decode(&mut patch_with_null_edits, &schemas).unwrap();
    assert_eq!(
        patch_with_null_edits.arguments["input"],
        "[a.rs#TAG]\nPUT 1.=1:\n+new"
    );
}

#[test]
fn public_edit_offers_only_selected_mode_while_accepting_every_edit_method() {
    let payloads = [
        (
            EditMode::Hashline,
            json!({"action":"modify","input":"[a.rs#TAG]\nPUT 1.=1:\n+new"}),
        ),
        (
            EditMode::Replace,
            json!({"action":"modify","path":"a.rs","old_string":"old","new_string":"new"}),
        ),
        (
            EditMode::Patch,
            json!({"action":"modify","path":"a.rs","edits":[{"op":"update","diff":"-old\n+new"}]}),
        ),
        (
            EditMode::ApplyPatch,
            json!({"action":"modify","input":"*** Begin Patch\n*** Update File: a.rs\n@@\n-old\n+new\n*** End Patch\n"}),
        ),
    ];

    for offered_mode in [
        EditMode::Hashline,
        EditMode::Replace,
        EditMode::Patch,
        EditMode::ApplyPatch,
    ] {
        let mut schemas = vec![editing::schema(offered_mode)];
        project(&mut schemas);
        let props = schemas[0]["function"]["parameters"]["properties"]
            .as_object()
            .unwrap();
        let description = schemas[0]["function"]["description"].as_str().unwrap();
        assert_eq!(
            description.contains("Also accepts"),
            offered_mode == EditMode::Hashline,
            "{offered_mode:?}"
        );
        match offered_mode {
            EditMode::Hashline | EditMode::ApplyPatch => {
                assert!(props.contains_key("input"), "{offered_mode:?}");
                assert!(!props.contains_key("old_string"), "{offered_mode:?}");
                assert!(!props.contains_key("edits"), "{offered_mode:?}");
                assert!(
                    !description.contains("Exact replace-all:"),
                    "{offered_mode:?}"
                );
            }
            EditMode::Replace => {
                assert!(props.contains_key("old_string"), "{offered_mode:?}");
                assert!(props.contains_key("new_string"), "{offered_mode:?}");
                assert!(!props.contains_key("input"), "{offered_mode:?}");
                assert!(!props.contains_key("edits"), "{offered_mode:?}");
                assert!(
                    description.contains("Exact replace-all:"),
                    "{offered_mode:?}"
                );
            }
            EditMode::Patch => {
                assert!(props.contains_key("edits"), "{offered_mode:?}");
                assert!(!props.contains_key("input"), "{offered_mode:?}");
                assert!(!props.contains_key("old_string"), "{offered_mode:?}");
                assert!(
                    !description.contains("Exact replace-all:"),
                    "{offered_mode:?}"
                );
            }
        }
        for (expected_mode, payload) in &payloads {
            let mut routed = call("edit", payload.clone());
            decode(&mut routed, &schemas).unwrap_or_else(|err| {
                panic!("offered {offered_mode:?} rejected {expected_mode:?}: {err}")
            });
            assert_eq!(routed.name, "edit");
            assert_eq!(
                editing::effective_mode(offered_mode, &routed.arguments),
                *expected_mode
            );
        }
    }
}

#[test]
fn patch_text_accepts_a_path_only_when_it_names_the_same_single_file() {
    const HASHLINE: &str = "[a.rs#1234]\nPUT 1.=1:\n+new";
    const TWO_FILES: &str = "[a.rs#1234]\nPUT 1.=1:\n+new\n[b.rs#1234]\nPUT 1.=1:\n+new";
    const APPLY_PATCH: &str =
        "*** Begin Patch\n*** Update File: a.rs\n@@\n-old\n+new\n*** End Patch\n";
    for offered in [EditMode::Hashline, EditMode::Replace] {
        let mut schemas = vec![editing::schema(offered)];
        project(&mut schemas);
        for (input, key, path, accepted) in [
            (HASHLINE, "path", "a.rs", true),
            (HASHLINE, "path", "./a.rs", true),
            (HASHLINE, "file_path", "a.rs", true),
            (APPLY_PATCH, "path", "a.rs", true),
            (HASHLINE, "path", "b.rs", false),
            (APPLY_PATCH, "path", "b.rs", false),
            (TWO_FILES, "path", "a.rs", false),
        ] {
            let mut arguments = json!({"action":"modify","input":input});
            arguments[key] = json!(path);
            let mut routed = call("edit", arguments);
            let result = decode(&mut routed, &schemas);
            assert_eq!(
                result.is_ok(),
                accepted,
                "{offered:?} {key}={path} {input:?}: {result:?}"
            );
            if accepted {
                assert_eq!(routed.arguments, json!({"input":input}));
            }
        }
        // A conflicting grammar is still refused rather than half applied.
        let mut mixed = call(
            "edit",
            json!({"action":"modify","input":HASHLINE,"path":"a.rs","old_string":"x","new_string":"y"}),
        );
        assert!(decode(&mut mixed, &schemas).is_err());
    }
}

#[test]
fn a_shell_check_sent_as_verify_becomes_the_acceptance_check() {
    let check = json!({"name":"unittest","command":"python3 test_calc.py -v"});
    let edit = json!({"action":"modify","input":"[a.rs#1234]\nPUT 1.=1:\n+new"});
    let replace = json!({"action":"modify","path":"a.rs","old_string":"x","new_string":"y"});
    let with = |base: &Value, verify: Value| {
        let mut arguments = base.clone();
        arguments["verify"] = verify;
        arguments
    };
    for offered in [EditMode::Hashline, EditMode::Replace] {
        let mut schemas = vec![editing::schema(offered)];
        project(&mut schemas);
        for base in [&edit, &replace] {
            for (verify, name, targets) in [
                (check.clone(), "unittest", None),
                (json!([check]), "unittest", None),
                (
                    json!({"name":"unittest","command":"python3 test_calc.py -v","allow_syntax_errors":false}),
                    "unittest",
                    None,
                ),
                (json!({"command":"python3 test_calc.py -v"}), "check", None),
                (
                    json!(["test_a.py", check]),
                    "unittest",
                    Some(json!(["test_a.py"])),
                ),
            ] {
                let mut routed = call("edit", with(base, verify.clone()));
                decode(&mut routed, &schemas).unwrap_or_else(|e| panic!("{verify}: {e}"));
                assert_eq!(
                    routed.arguments["acceptance"],
                    json!({"name":name,"command":"python3 test_calc.py -v"}),
                    "{verify}"
                );
                assert_eq!(routed.arguments.get("verify"), targets.as_ref(), "{verify}");
            }
            for verify in [
                json!({"name":"no command"}),
                json!({"command":"  "}),
                json!({"command":"true","cwd":"/"}),
                json!({"command":"true","allow_syntax_errors":true}),
                json!([check, check]),
            ] {
                let mut routed = call("edit", with(base, verify.clone()));
                assert!(decode(&mut routed, &schemas).is_err(), "{verify}");
            }
            let mut both = with(base, check.clone());
            both["acceptance"] = json!({"name":"other","command":"false"});
            assert!(decode(&mut call("edit", both), &schemas).is_err());
        }
    }
    // A call without `action`, and `write`, are normalized against the native schema instead.
    let write = crate::tools::schemas(&["write"], EditMode::Hashline)
        .unwrap()
        .remove(0);
    for (name, schema, base) in [
        (
            "edit",
            editing::schema(EditMode::Hashline),
            json!({"input":"[a.rs#1234]\nPUT 1.=1:\n+new"}),
        ),
        ("write", write, json!({"path":"a.rs","content":"x"})),
    ] {
        let mut arguments = with(&base, check.clone());
        crate::agent::run::tool_compat::normalize(
            name,
            &schema["function"]["parameters"],
            &mut arguments,
        );
        assert_eq!(arguments["acceptance"], check, "{name}");
        assert!(arguments.get("verify").is_none(), "{name}");
    }
    // Plain test names keep their meaning.
    let mut schemas = vec![editing::schema(EditMode::Hashline)];
    project(&mut schemas);
    let mut names = call("edit", with(&edit, json!(["test_a.py"])));
    decode(&mut names, &schemas).unwrap();
    assert_eq!(names.arguments["verify"], json!(["test_a.py"]));
    assert!(names.arguments.get("acceptance").is_none());
}
