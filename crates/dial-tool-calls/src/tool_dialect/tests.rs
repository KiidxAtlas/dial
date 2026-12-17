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
fn tojson_uses_python_separators() {
    assert_eq!(
        tojson(&json!({"a": [1, "x"], "b": {"c": null}})).unwrap(),
        r#"{"a": [1, "x"], "b": {"c": null}}"#
    );
}
