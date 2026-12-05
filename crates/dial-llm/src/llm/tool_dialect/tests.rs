use super::*;
use serde_json::json;

const BOTH: [ToolDialect; 2] = [ToolDialect::Qwen3, ToolDialect::Qwen3Coder];

fn read_tool() -> Value {
    json!({"type":"function","function":{
        "name":"read","description":"Read a file.",
        "parameters":{"type":"object","properties":{"path":{"type":"string","description":"File path"}},"required":["path"]}
    }})
}

fn edit_tool() -> Value {
    json!({"type":"function","function":{
        "name":"edit","description":"Edit a file.",
        "parameters":{"type":"object","properties":{
            "path":{"type":"string"},
            "line":{"type":"integer"},
            "ratio":{"type":"number"},
            "dry_run":{"type":"boolean"},
            "mode":{"type":"string","enum":["replace","append"]},
            "options":{"type":"object"},
            "lines":{"type":"array","items":{"type":"string"}}
        },"required":["path"]}
    }})
}

fn call(name: &str, arguments: Value) -> Value {
    json!({"id":"c1","type":"function","function":{"name":name,"arguments":arguments.to_string()}})
}

fn request(messages: Value, tools: Value) -> Value {
    json!({"messages":messages,"tools":tools,"tool_choice":"auto","parallel_tool_calls":true,"temperature":0.2})
}

fn last_content(body: &Value) -> String {
    body["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .and_then(|message| message["content"].as_str())
        .unwrap()
        .to_string()
}

fn lifted(dialect: ToolDialect, text: &str, tools: &[Value]) -> Reply {
    let mut reply = Reply {
        text: text.into(),
        finish_reason: "stop".into(),
        ..Default::default()
    };
    dialect.lift(&mut reply, tools);
    reply
}

#[test]
fn serde_spelling_is_kebab_case() {
    let cases = [
        (ToolDialect::Qwen3, "\"qwen3\""),
        (ToolDialect::Qwen3Coder, "\"qwen3-coder\""),
    ];
    for (dialect, spelling) in cases {
        assert_eq!(serde_json::to_string(&dialect).unwrap(), spelling);
        assert_eq!(
            serde_json::from_str::<ToolDialect>(spelling).unwrap(),
            dialect
        );
    }
}

#[test]
fn hermes_projection_writes_catalog_calls_and_grouped_results() {
    let mut second = call("read", json!({"path":"b.rs"}));
    second["id"] = json!("c2");
    let mut body = request(
        json!([
            {"role":"system","content":"Be brief."},
            {"role":"user","content":"Read a.rs and b.rs"},
            {"role":"assistant","content":"Reading.","tool_calls":[
                call("read", json!({"path":"a.rs"})),
                second
            ]},
            {"role":"tool","tool_call_id":"c1","content":"alpha"},
            {"role":"tool","tool_call_id":"c2","content":"beta"},
            {"role":"user","content":"Summarize."}
        ]),
        json!([read_tool()]),
    );
    ToolDialect::Qwen3.project(&mut body).unwrap();
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(body["tools"], json!([]));
    assert!(body.get("tool_choice").is_none());
    let system = messages[0]["content"].as_str().unwrap();
    assert!(system.starts_with("Be brief.\n\n# Tools"));
    assert!(system.contains(&tojson(&read_tool()).unwrap()));
    assert_eq!(
        messages[2]["content"],
        "Reading.\n<tool_call>\n{\"name\": \"read\", \"arguments\": {\"path\": \"a.rs\"}}\n</tool_call>\n<tool_call>\n{\"name\": \"read\", \"arguments\": {\"path\": \"b.rs\"}}\n</tool_call>"
    );
    assert_eq!(
        messages[3],
        json!({"role":"user","content":"<tool_response>\nalpha\n</tool_response>\n<tool_response>\nbeta\n</tool_response>"})
    );
    assert_eq!(messages[4], json!({"role":"user","content":"Summarize."}));
    assert!(
        messages
            .iter()
            .all(|m| m.get("tool_calls").is_none() && m.get("tool_call_id").is_none())
    );
}

#[test]
fn parallel_result_replay_uses_call_ids_not_completion_order() {
    let first = call("read", json!({"path":"first"}));
    let mut second = call("read", json!({"path":"second"}));
    second["id"] = json!("c2");
    let messages = json!([
        {"role":"assistant","content":null,"tool_calls":[first, second]},
        {"role":"tool","tool_call_id":"c2","content":"B"},
        {"role":"tool","tool_call_id":"c1","content":"A"}
    ]);
    for &dialect in ToolDialect::ALL {
        let mut body = request(messages.clone(), json!([]));
        dialect.project(&mut body).unwrap();
        assert_eq!(
            last_content(&body),
            "<tool_response>\nA\n</tool_response>\n<tool_response>\nB\n</tool_response>",
            "{dialect:?}"
        );
        for id in ["unknown", "c2"] {
            let mut bad = messages.clone();
            bad[2]["tool_call_id"] = json!(id);
            let mut body = request(bad, json!([]));
            let before = body.clone();
            assert!(dialect.project(&mut body).is_err(), "{dialect:?}: {id}");
            assert_eq!(body, before);
        }
    }
}

#[test]
fn coder_projection_writes_xml_calls_and_keeps_typed_arguments() {
    let mut body = request(
        json!([
            {"role":"user","content":"Change it"},
            {"role":"assistant","content":"","tool_calls":[call("edit", json!({
                "path":"src/a.rs","line":42,"dry_run":false,"options":{"a":1},"lines":["x"]
            }))]},
            {"role":"tool","tool_call_id":"c1","content":"ok"}
        ]),
        json!([edit_tool()]),
    );
    ToolDialect::Qwen3Coder.project(&mut body).unwrap();
    let messages = body["messages"].as_array().unwrap();
    let system = messages[0]["content"].as_str().unwrap();
    assert!(system.contains("<name>edit</name>"));
    assert!(system.contains("<type>integer</type>"));
    assert!(system.contains("<json_schema>"));
    // Parameter order follows the argument map, so each rendered parameter is checked separately.
    let call = messages[2]["content"].as_str().unwrap();
    assert!(call.starts_with("<tool_call>\n<function=edit>\n"));
    for block in [
        "<parameter=path>\nsrc/a.rs\n</parameter>\n",
        "<parameter=line>\n42\n</parameter>\n",
        "<parameter=dry_run>\nfalse\n</parameter>\n",
        "<parameter=options>\n{\"a\": 1}\n</parameter>\n",
        "<parameter=lines>\n[\"x\"]\n</parameter>\n",
    ] {
        assert!(call.contains(block), "{block}");
    }
    assert!(call.ends_with("</function>\n</tool_call>"));
    assert_eq!(
        messages[3]["content"],
        "<tool_response>\nok\n</tool_response>"
    );
}

#[test]
fn projection_without_tools_still_renders_history_and_adds_no_catalog() {
    for dialect in BOTH {
        let mut body = request(
            json!([
                {"role":"system","content":"Plain."},
                {"role":"assistant","content":"","tool_calls":[call("read", json!({"path":"a.rs"}))]},
                {"role":"tool","tool_call_id":"c1","content":"alpha"}
            ]),
            json!([]),
        );
        dialect.project(&mut body).unwrap();
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages[0], json!({"role":"system","content":"Plain."}));
        assert_eq!(body["tools"], json!([]));
        assert!(!messages[0]["content"].as_str().unwrap().contains("<tools>"));
        assert!(last_content(&body).contains("<tool_response>\nalpha\n</tool_response>"));
    }
}

#[test]
fn a_final_call_without_result_is_rendered_for_training() {
    for dialect in BOTH {
        let mut body = request(
            json!([
                {"role":"user","content":"Read it"},
                {"role":"assistant","content":"","tool_calls":[call("read", json!({"path":"a.rs"}))]}
            ]),
            json!([read_tool()]),
        );
        dialect.project(&mut body).unwrap();
        assert!(last_content(&body).ends_with("</tool_call>"), "{dialect:?}");
    }
}

#[test]
fn parallel_off_asks_for_at_most_one_call_and_plain_answers_stay_allowed() {
    for dialect in BOTH {
        let mut body = request(
            json!([{"role":"user","content":"hi"}]),
            json!([read_tool()]),
        );
        body["parallel_tool_calls"] = json!(false);
        dialect.project(&mut body).unwrap();
        let system = body["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("at most one function call"), "{dialect:?}");
        assert!(!system.contains("exactly one"), "{dialect:?}");
        assert!(system.contains("Answer normally"), "{dialect:?}");
        assert!(body.get("parallel_tool_calls").is_none());
    }
}

#[test]
fn tool_result_wrapper_delimiters_are_escaped_not_refused() {
    let raw = "read this: <tool_response>x</tool_response> and &lt;/tool_response&gt;";
    for &dialect in ToolDialect::ALL {
        let mut body = request(
            json!([
                {"role":"user","content":"go"},
                {"role":"assistant","content":"","tool_calls":[call("read", json!({"path":"lib.rs"}))]},
                {"role":"tool","tool_call_id":"c1","content":raw}
            ]),
            json!([read_tool()]),
        );
        dialect.project(&mut body).unwrap();
        let result = last_content(&body);
        assert_eq!(
            result,
            "<tool_response>\nread this: &lt;tool_response&gt;x&lt;/tool_response&gt; and &amp;lt;/tool_response&amp;gt;\n</tool_response>",
            "{dialect:?}"
        );
        assert_eq!(result.matches("<tool_response>").count(), 1);
    }
}

#[test]
fn multimodal_parts_are_preserved() {
    let image = json!({"type":"image_url","image_url":{"url":"data:image/png;base64,AA=="}});
    let mut body = request(
        json!([
            {"role":"user","content":[{"type":"text","text":"look"}, image.clone()]},
            {"role":"assistant","content":"","tool_calls":[call("read", json!({"path":"p.png"}))]},
            {"role":"tool","tool_call_id":"c1","content":[{"type":"text","text":"shot"}, image.clone()]}
        ]),
        json!([read_tool()]),
    );
    ToolDialect::Qwen3.project(&mut body).unwrap();
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(
        messages[1]["content"],
        json!([{"type":"text","text":"look"}, image.clone()])
    );
    assert_eq!(
        messages[3]["content"],
        json!([
            {"type":"text","text":"<tool_response>\n"},
            {"type":"text","text":"shot"},
            image,
            {"type":"text","text":"\n</tool_response>"}
        ])
    );
}

#[test]
fn unrepresentable_requests_fail_and_leave_the_body_unchanged() {
    let image = json!({"type":"image_url","image_url":{"url":"x"}});
    let cases: [(&str, ToolDialect, Value, Value); 11] = [
        (
            "pythonic tool name that is not a callee",
            ToolDialect::Pythonic,
            json!([{"role":"user","content":"hi"}]),
            json!([{"type":"function","function":{"name":"9lives","parameters":{}}}]),
        ),
        (
            "pythonic parameter that is not a keyword",
            ToolDialect::Pythonic,
            json!([{"role":"user","content":"hi"}]),
            json!([{"type":"function","function":{"name":"read","parameters":{
                "type":"object","properties":{"$top":{"type":"integer"}}
            }}}]),
        ),
        (
            "assistant image beside calls",
            ToolDialect::Qwen3,
            json!([
                {"role":"assistant","content":[image.clone()],"tool_calls":[call("read", json!({"path":"a"}))]}
            ]),
            json!([read_tool()]),
        ),
        (
            "unknown content part",
            ToolDialect::Qwen3,
            json!([
                {"role":"user","content":[{"type":"input_audio","input_audio":{}}]}
            ]),
            json!([]),
        ),
        (
            "unknown role",
            ToolDialect::Qwen3,
            json!([{"role":"function","content":"x"}]),
            json!([]),
        ),
        (
            "arguments not JSON",
            ToolDialect::Qwen3,
            json!([
                {"role":"assistant","content":"","tool_calls":[{"id":"c","type":"function","function":{"name":"read","arguments":"{oops"}}]}
            ]),
            json!([read_tool()]),
        ),
        (
            "arguments not an object",
            ToolDialect::Qwen3,
            json!([
                {"role":"assistant","content":"","tool_calls":[{"id":"c","type":"function","function":{"name":"read","arguments":"[1]"}}]}
            ]),
            json!([read_tool()]),
        ),
        (
            "coder value holds parameter close",
            ToolDialect::Qwen3Coder,
            json!([
                {"role":"assistant","content":"","tool_calls":[call("read", json!({"path":"a</parameter>b"}))]}
            ]),
            json!([read_tool()]),
        ),
        (
            "coder value holds function close",
            ToolDialect::Qwen3Coder,
            json!([
                {"role":"assistant","content":"","tool_calls":[call("read", json!({"path":"a</function>b"}))]}
            ]),
            json!([read_tool()]),
        ),
        (
            "coder call name with space",
            ToolDialect::Qwen3Coder,
            json!([
                {"role":"assistant","content":"","tool_calls":[call("bad name", json!({}))]}
            ]),
            json!([read_tool()]),
        ),
        (
            "coder tool name with space",
            ToolDialect::Qwen3Coder,
            json!([
                {"role":"user","content":"hi"}
            ]),
            json!([{"type":"function","function":{"name":"bad name","parameters":{}}}]),
        ),
    ];
    for (label, dialect, messages, tools) in cases {
        let mut body = request(messages, tools);
        let before = body.clone();
        assert!(dialect.project(&mut body).is_err(), "{label}");
        assert_eq!(body, before, "{label}");
    }
}

#[test]
fn hermes_values_with_closing_tags_in_json_strings_are_representable() {
    let mut body = request(
        json!([
            {"role":"user","content":"go"},
            {"role":"assistant","content":"","tool_calls":[call("read", json!({"path":"</tool_call>"}))]}
        ]),
        json!([read_tool()]),
    );
    ToolDialect::Qwen3.project(&mut body).unwrap();
    let reply = lifted(ToolDialect::Qwen3, &last_content(&body), &[read_tool()]);
    assert_eq!(
        reply.tool_calls[0].arguments,
        json!({"path":"</tool_call>"})
    );
}

#[test]
fn hermes_lifts_only_a_full_run_of_offered_calls() {
    let tools = [read_tool()];
    let ok = "<tool_call>\n{\"name\": \"read\", \"arguments\": {\"path\": \"a.rs\"}}\n</tool_call>";
    let cases: [(&str, String, bool); 12] = [
        ("single call", ok.into(), true),
        ("two calls", format!("{ok}\n{ok}"), true),
        ("prose before", format!("Let me check.\n{ok}"), false),
        ("prose after", format!("{ok}\nDone."), false),
        ("plain answer", "The file is ready.".into(), false),
        ("empty", String::new(), false),
        ("unoffered name", ok.replace("read", "write"), false),
        (
            "extra key",
            ok.replace("\"arguments\"", "\"id\": 1, \"arguments\""),
            false,
        ),
        (
            "arguments as string",
            r#"<tool_call>{"name": "read", "arguments": "{\"path\": \"a.rs\"}"}</tool_call>"#
                .into(),
            false,
        ),
        (
            "missing required",
            r#"<tool_call>{"name": "read", "arguments": {}}</tool_call>"#.into(),
            false,
        ),
        (
            "truncated",
            r#"<tool_call>{"name": "read", "arguments": {"path": "a.rs"}}"#.into(),
            false,
        ),
        ("example in fence", format!("```\n{ok}\n```"), false),
    ];
    for (label, text, expect) in cases {
        let before = Reply {
            text: text.clone(),
            finish_reason: "stop".into(),
            ..Default::default()
        };
        let reply = lifted(ToolDialect::Qwen3, &text, &tools);
        assert_eq!(!reply.tool_calls.is_empty(), expect, "{label}");
        if !expect {
            assert_eq!(reply, before, "{label} must leave the reply untouched");
        }
    }
}

#[test]
fn lift_respects_finish_reason_and_structured_calls() {
    let tools = [read_tool()];
    let text =
        "<tool_call>\n{\"name\": \"read\", \"arguments\": {\"path\": \"a.rs\"}}\n</tool_call>";
    for (finish, expect) in [
        ("stop", true),
        ("", true),
        ("tool_calls", true),
        ("length", false),
        ("refusal", false),
    ] {
        let mut reply = Reply {
            text: text.into(),
            finish_reason: finish.into(),
            ..Default::default()
        };
        ToolDialect::Qwen3.lift(&mut reply, &tools);
        assert_eq!(!reply.tool_calls.is_empty(), expect, "finish {finish:?}");
    }
    let mut reply = Reply {
        text: text.into(),
        finish_reason: "tool_calls".into(),
        tool_calls: vec![ToolCall {
            id: "s".into(),
            name: "read".into(),
            arguments: json!({}),
            malformed_arguments: false,
        }],
        ..Default::default()
    };
    let before = reply.clone();
    ToolDialect::Qwen3.lift(&mut reply, &tools);
    assert_eq!(reply, before);
}

#[test]
fn plain_answers_are_never_lifted() {
    let tools = [read_tool()];
    for dialect in BOTH {
        for text in [
            "The file is ready.",
            "I can read it if you want, no call needed.",
            "Use <tool_call> syntax to call tools.",
            "",
        ] {
            let reply = lifted(dialect, text, &tools);
            assert!(reply.tool_calls.is_empty(), "{dialect:?} {text:?}");
            assert_eq!(reply.text, text);
            assert!(!reply.text_calls_lifted);
        }
    }
}

#[test]
fn coder_lifts_only_exact_typed_offered_calls() {
    let tools = [edit_tool()];
    let param = |key: &str, value: &str| format!("<parameter={key}>\n{value}\n</parameter>\n");
    let call_with =
        |params: &str| format!("<tool_call>\n<function=edit>\n{params}</function>\n</tool_call>");
    let valid =
        call_with(&(param("path", "a.rs") + &param("line", "42") + &param("mode", "append")));
    let cases: [(&str, String, bool); 16] = [
        ("valid typed call", valid.clone(), true),
        ("two calls", format!("{valid}\n{valid}"), true),
        ("prose before", format!("Sure.\n{valid}"), false),
        ("prose after", format!("{valid}\nDone."), false),
        ("plain answer", "No edit is needed.".into(), false),
        (
            "integer not integer",
            call_with(&(param("path", "a") + &param("line", "4.2"))),
            false,
        ),
        (
            "boolean not boolean",
            call_with(&(param("path", "a") + &param("dry_run", "True"))),
            false,
        ),
        (
            "enum violation",
            call_with(&(param("path", "a") + &param("mode", "delete"))),
            false,
        ),
        (
            "object given array",
            call_with(&(param("path", "a") + &param("options", "[1]"))),
            false,
        ),
        (
            "unterminated array",
            call_with(&(param("path", "a") + &param("lines", "{"))),
            false,
        ),
        (
            "duplicate parameter",
            call_with(&(param("path", "a") + &param("path", "b"))),
            false,
        ),
        (
            "undeclared parameter",
            call_with(&(param("path", "a") + &param("color", "red"))),
            false,
        ),
        ("missing required", call_with(&param("line", "1")), false),
        (
            "value without newlines",
            call_with("<parameter=path>a.rs</parameter>\n"),
            false,
        ),
        (
            "value holds function close",
            call_with(&param("path", "a</function>b")),
            false,
        ),
        ("unknown function", valid.replace("edit", "remove"), false),
    ];
    for (label, text, expect) in cases {
        let reply = lifted(ToolDialect::Qwen3Coder, &text, &tools);
        assert_eq!(!reply.tool_calls.is_empty(), expect, "{label}");
    }
}

#[test]
fn coder_keeps_literal_strings_and_types_parsed_values() {
    let tools = [edit_tool()];
    let text = "<tool_call>\n<function=edit>\n<parameter=path>\n  007 \n</parameter>\n<parameter=line>\n 42\n</parameter>\n<parameter=ratio>\n0.5\n</parameter>\n<parameter=mode>\nreplace\n</parameter>\n<parameter=options>\n{\"k\": [true]}\n</parameter>\n</function>\n</tool_call>";
    let reply = lifted(ToolDialect::Qwen3Coder, text, &tools);
    assert_eq!(
        reply.tool_calls[0].arguments,
        json!({"path":"  007 ","line":42,"ratio":0.5,"mode":"replace","options":{"k":[true]}})
    );
    assert_eq!(reply.finish_reason, "tool_calls");
    assert!(reply.text.is_empty());
    assert!(reply.text_calls_lifted);
}

#[test]
fn coder_replay_round_trips_for_every_argument_type() {
    let cases = [
        json!({"path":"src/a.rs"}),
        json!({"path":"  padded\n","line":42,"ratio":0.5,"dry_run":false,"mode":"append","options":{"a":[1,"two"]},"lines":["x","y\n"]}),
        json!({"path":""}),
        json!({"path":"{\"not\": \"json\"}","lines":[]}),
        json!({"path":"multi\nline\n\nvalue"}),
    ];
    for arguments in cases {
        let mut first = request(
            json!([{"role":"user","content":"go"},{"role":"assistant","content":"","tool_calls":[call("edit", arguments.clone())]}]),
            json!([edit_tool()]),
        );
        ToolDialect::Qwen3Coder.project(&mut first).unwrap();
        let rendered = last_content(&first);
        let reply = lifted(ToolDialect::Qwen3Coder, &rendered, &[edit_tool()]);
        assert_eq!(reply.tool_calls.len(), 1, "{arguments}");
        assert_eq!(reply.tool_calls[0].arguments, arguments);

        let mut replay = request(
            json!([{"role":"user","content":"go"},{"role":"assistant","content":"","tool_calls":[call("edit", reply.tool_calls[0].arguments.clone())]}]),
            json!([edit_tool()]),
        );
        ToolDialect::Qwen3Coder.project(&mut replay).unwrap();
        assert_eq!(last_content(&replay), rendered, "{arguments}");
    }
}

#[test]
fn tojson_uses_python_separators() {
    assert_eq!(
        tojson(&json!({"a": [1, "x"], "b": {"c": null}})).unwrap(),
        r#"{"a": [1, "x"], "b": {"c": null}}"#
    );
}

/// The catalog, replay, lift and schema gate share one registry. Adding a dialect opts it into
/// these invariants even before it gets its own provider fixture.
#[test]
fn every_dialect_round_trips_calls_and_rejects_invalid_or_unoffered_arguments() {
    let tools = [edit_tool()];
    for &dialect in ToolDialect::ALL {
        let arguments = json!({"path":"007", "line":2, "lines":["a", "b"], "dry_run":false});
        let block = dialect
            .call_block(&call("edit", arguments.clone()))
            .unwrap();
        assert!(
            dialect
                .openers()
                .iter()
                .any(|start| block.starts_with(start)),
            "{dialect:?}: {block}"
        );
        let reply = lifted(dialect, &block, &tools);
        assert_eq!(reply.tool_calls.len(), 1, "{dialect:?}: {block}");
        assert_eq!(reply.tool_calls[0].arguments, arguments, "{dialect:?}");
        let twice = format!("{block}\n{block}");
        assert_eq!(
            lifted(dialect, &twice, &tools).tool_calls.len(),
            2,
            "{dialect:?}"
        );
        let bad = dialect
            .call_block(&call("edit", json!({"path":"a", "lines":[false]})))
            .unwrap();
        for rejected in [
            bad,
            format!("For example:\n{block}"),
            format!("{block}\nDone."),
            block
                .trim_end_matches(char::is_whitespace)
                .chars()
                .skip(1)
                .collect(),
        ] {
            let reply = lifted(dialect, &rejected, &tools);
            assert!(reply.tool_calls.is_empty(), "{dialect:?}: {rejected}");
            assert_eq!(reply.text, rejected);
        }
        assert!(
            lifted(dialect, &block, &[read_tool()])
                .tool_calls
                .is_empty()
        );
        assert!(lifted(dialect, &block, &[]).tool_calls.is_empty());
    }
}

fn remote_tool() -> Value {
    json!({"type":"function","function":{
        "name":"mcp__my-server__list-items",
        "parameters":{"type":"object","properties":{"max-results":{"type":"integer"}}}
    }})
}

#[test]
fn pythonic_calls_and_replays_tools_with_dashed_names() {
    let arguments = json!({"max-results": 5});
    let history = json!([
        {"role":"user","content":"go"},
        {"role":"assistant","content":"","tool_calls":[call("mcp__my-server__list-items", arguments.clone())]},
        {"role":"tool","tool_call_id":"c1","content":"ok"}
    ]);
    let mut body = request(history.clone(), json!([remote_tool()]));
    ToolDialect::Pythonic.project(&mut body).unwrap();
    let block = body["messages"][2]["content"].as_str().unwrap();
    assert_eq!(block, "[mcp__my-server__list-items(max-results=5)]");
    assert_eq!(ToolDialect::Pythonic.call_start(block), Some(true));
    let reply = lifted(ToolDialect::Pythonic, block, &[remote_tool()]);
    assert_eq!(reply.tool_calls.len(), 1);
    assert_eq!(reply.tool_calls[0].arguments, arguments);
    // The call stays in history after its tool is no longer offered.
    let mut later = request(history, json!([]));
    ToolDialect::Pythonic.project(&mut later).unwrap();
}

#[test]
fn glm_string_parameters_keep_unquoted_values_literally() {
    let pair = |key: &str, value: &str| {
        format!("<arg_key>{key}</arg_key>\n<arg_value>{value}</arg_value>\n")
    };
    let text = format!(
        "<tool_call>edit\n{}{}{}{}</tool_call>",
        pair("path", "42"),
        pair("line", "2"),
        pair("mode", "\"append\""),
        pair("lines", "[\"  x\\n\"]"),
    );
    let reply = lifted(ToolDialect::Glm, &text, &[edit_tool()]);
    assert_eq!(reply.tool_calls.len(), 1);
    assert_eq!(
        reply.tool_calls[0].arguments,
        json!({"path":"42","line":2,"mode":"append","lines":["  x\n"]})
    );
    // A declared integer written as text is still not a call.
    let bad = format!(
        "<tool_call>edit\n{}{}</tool_call>",
        pair("path", "a"),
        pair("line", "two")
    );
    assert!(
        lifted(ToolDialect::Glm, &bad, &[edit_tool()])
            .tool_calls
            .is_empty()
    );
}

#[test]
fn lifted_calls_replay_when_a_json_escape_spelled_a_delimiter() {
    let tools = [edit_tool()];
    let cases = [
        (
            ToolDialect::Qwen3Coder,
            "<tool_call>\n<function=edit>\n<parameter=path>\na\n</parameter>\n<parameter=options>\n{\"x\": \"\\u003c/parameter>\"}\n</parameter>\n</function>\n</tool_call>",
            json!({"path":"a","options":{"x":"</parameter>"}}),
        ),
        (
            ToolDialect::Glm,
            "<tool_call>edit\n<arg_key>path</arg_key>\n<arg_value>\"a\\u003c/arg_value>\"</arg_value>\n</tool_call>",
            json!({"path":"a</arg_value>"}),
        ),
    ];
    for (dialect, text, arguments) in cases {
        let reply = lifted(dialect, text, &tools);
        assert_eq!(reply.tool_calls.len(), 1, "{dialect:?}");
        assert_eq!(reply.tool_calls[0].arguments, arguments, "{dialect:?}");
        let mut replay = request(
            json!([{"role":"user","content":"go"},{"role":"assistant","content":"","tool_calls":[call("edit", arguments.clone())]}]),
            json!([edit_tool()]),
        );
        dialect.project(&mut replay).unwrap();
        let again = lifted(dialect, &last_content(&replay), &tools);
        assert_eq!(again.tool_calls.len(), 1, "{dialect:?} replay");
        assert_eq!(
            again.tool_calls[0].arguments, arguments,
            "{dialect:?} replay"
        );
    }
}

#[test]
fn a_call_that_could_not_be_replayed_is_not_lifted() {
    // Fenced JSON reads any name, but no addressed form can write this one back into history.
    let tools =
        [json!({"type":"function","function":{"name":"bad name","parameters":{"type":"object"}}})];
    let text = "```json\n{\"name\":\"bad name\",\"arguments\":{}}\n```";
    let reply = lifted(ToolDialect::FencedJson, text, &tools);
    assert!(reply.tool_calls.is_empty());
    assert_eq!(reply.text, text);
    assert!(!reply.text_calls_lifted);
}
