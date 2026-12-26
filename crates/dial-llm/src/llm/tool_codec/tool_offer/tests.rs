use super::*;

#[test]
fn branch_projection_preserves_only_shared_constraints_and_ordered_choices() {
    let paths = json!({"type":"array", "items":{"type":"string", "enum":["b", "a"]}, "description":" Paths "});
    let files = json!({"type":"array", "items":{"type":"string", "enum":["a", "c"]}, "description":"Files"});
    assert_eq!(
        widen_combinator_property(&[&paths, &files, &paths]),
        json!({"type":"array", "items":{"type":"string", "enum":["b", "a", "c"]}, "description":"Paths | Files"})
    );
    let numbers = json!({"type":"array", "items":{"type":"integer"}});
    assert_eq!(
        widen_combinator_property(&[&paths, &numbers]),
        json!({"description":"Paths"})
    );
    assert_eq!(widen_combinator_property(&[]), json!({}));
}

#[test]
fn root_union_branches_state_the_object_type_the_root_requires() {
    let mut eval = json!({"type":"object","properties":{"code":{"anyOf":[{"minLength":1}]}},"anyOf":[
        {"required":["code"]},
        {"required":["action"],"properties":{"action":{"enum":["reset"]}}},
        {"$ref":"#/$defs/a"},
        {"type":"object"},
    ]});
    type_root_branches(&mut eval);
    assert_eq!(
        eval,
        json!({"type":"object","properties":{"code":{"anyOf":[{"minLength":1}]}},"anyOf":[
            {"type":"object","required":["code"]},
            {"type":"object","required":["action"],"properties":{"action":{"enum":["reset"]}}},
            {"$ref":"#/$defs/a"},
            {"type":"object"},
        ]})
    );
    for untouched in [
        json!({"anyOf":[{"required":["a"]}]}),
        json!({"type":"object","properties":{}}),
        Value::Null,
    ] {
        let mut schema = untouched.clone();
        type_root_branches(&mut schema);
        assert_eq!(schema, untouched);
    }
}

#[test]
fn remote_projection_drops_forbidden_properties_but_not_other_booleans() {
    let mut schema = json!({"type":"object","additionalProperties":false,
        "properties":{
            "properties":{"type":"object","properties":{"gone":false,"any":true}},
            "flag":{"type":"boolean","default":false,"enum":[false]},
            "list":{"type":"array","items":{"properties":{"gone":false}}}
        },
        "oneOf":[{"type":"object","properties":{"action":{}},"oneOf":[
            {"required":["command"],"not":{"required":["call"]}},
            {"required":["call"],"properties":{"command":false,"cwd":false}}
        ]}],
        "not":{"properties":{"kept":false}}
    });
    project_remote_parameters("gpt-5", &mut schema);
    assert_eq!(
        schema,
        json!({"type":"object","additionalProperties":false,
            "properties":{
                "properties":{"type":"object","properties":{"any":true}},
                "flag":{"type":"boolean","default":false,"enum":[false]},
                "list":{"type":"array","items":{"properties":{}}}
            },
            "oneOf":[{"type":"object","properties":{"action":{}},"oneOf":[
                {"type":"object","required":["command"],"not":{"required":["call"]}},
                {"type":"object","required":["call"],"properties":{}}
            ]}],
            "not":{"properties":{"kept":false}}
        })
    );
}

fn tool(name: &str) -> Value {
    json!({"type":"function","function":{"name":name,"description":name,"parameters":{"type":"object"}}})
}

fn marked(name: &str, callable: bool, deferred: bool) -> Value {
    let mut schema = tool(name);
    mark(&mut schema, Mark { callable, deferred });
    schema
}

fn chat(tools: Vec<Value>, messages: Vec<Value>) -> Chat {
    Chat {
        messages,
        tools,
        temperature: 0.0,
        max_tokens: 16,
        seed: None,
    }
}

fn names(tools: &[Value]) -> Vec<&str> {
    tools
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap())
        .collect()
}

fn surface() -> Vec<Value> {
    vec![
        tool("read"),
        marked("exit_plan", false, false),
        marked("lsp", true, true),
        marked("git", false, true),
    ]
}

#[test]
fn callable_mark_leaves_an_ordinary_schema_unchanged() {
    let mut schema = tool("read");
    mark(&mut schema, Mark::CALLABLE);
    assert_eq!(schema, tool("read"));
    mark(
        &mut schema,
        Mark {
            callable: false,
            deferred: true,
        },
    );
    assert!(!mark_of(&schema).callable && mark_of(&schema).deferred);
    mark(&mut schema, Mark::CALLABLE);
    assert_eq!(schema, tool("read"));
}

#[test]
fn unmarked_requests_are_borrowed_for_every_exposure() {
    let req = chat(
        vec![tool("read")],
        vec![json!({"role":"user","content":"x"})],
    );
    for exposure in [Exposure::Plain, Exposure::Deferred, Exposure::AllowedTools] {
        assert!(matches!(normalize(&req, exposure), Cow::Borrowed(_)));
    }
}

#[test]
fn plain_sends_exactly_the_callable_tools_without_marks_or_references() {
    let req = chat(
        surface(),
        vec![json!({"role":"tool","tool_call_id":"a","content":"loaded",REFERENCES:["lsp"]})],
    );
    let plain = normalize(&req, Exposure::Plain);
    assert_eq!(plain.tools, vec![tool("read"), tool("lsp")]);
    assert_eq!(plain.tools, *callable(&req.tools));
    assert!(plain.messages[0].get(REFERENCES).is_none());
    assert_eq!(plain.messages[0]["content"], "loaded");
}

#[test]
fn deferred_keeps_the_marked_surface_and_references() {
    let req = chat(
        surface(),
        vec![json!({"role":"tool","tool_call_id":"a","content":"loaded",REFERENCES:["lsp"]})],
    );
    let deferred = normalize(&req, Exposure::Deferred);
    assert!(matches!(deferred, Cow::Borrowed(_)));
    assert_eq!(references(&deferred.messages[0]), ["lsp"]);
    // A surface whose every tool is deferred is rejected by the API: send the plain form.
    let all_deferred = chat(vec![marked("lsp", true, true)], Vec::new());
    assert_eq!(
        normalize(&all_deferred, Exposure::Deferred).tools,
        vec![tool("lsp")]
    );
}

#[test]
fn allowed_tools_sends_offered_tools_and_names_the_callable_ones() {
    let req = chat(
        surface(),
        vec![json!({"role":"tool","tool_call_id":"a","content":"loaded",REFERENCES:["lsp"]})],
    );
    let allowed = normalize(&req, Exposure::AllowedTools);
    assert_eq!(names(&allowed.tools), ["read", "exit_plan", "lsp"]);
    assert_eq!(allowed_names(&allowed.tools), Some(vec!["read", "lsp"]));
    assert!(allowed.messages[0].get(REFERENCES).is_none());
    // Nothing narrowed: no `allowed_tools` at all.
    assert_eq!(allowed_names(&[tool("read"), tool("lsp")]), None);
}

#[test]
fn references_alone_require_a_plain_copy_without_changing_the_source() {
    let mut req = chat(
        vec![tool("read")],
        vec![json!({"content":"ok", REFERENCES:["read"]})],
    );
    req.seed = Some(42);
    for exposure in [Exposure::Plain, Exposure::AllowedTools] {
        let sent = normalize(&req, exposure);
        assert_eq!(sent.messages, [json!({"content":"ok"})]);
        assert_eq!(sent.tools, req.tools);
        assert_eq!(sent.seed, Some(42));
    }
    assert_eq!(references(&req.messages[0]), ["read"]);
}
