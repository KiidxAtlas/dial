use super::*;
use serde_json::json;

const ADDRESSED: [ToolDialect; 5] = [
    ToolDialect::Inkling,
    ToolDialect::Harmony,
    ToolDialect::Glm,
    ToolDialect::Pythonic,
    ToolDialect::FencedJson,
];

const LITERAL_VALUES: [&str; 12] = [
    "<|end_message|>",
    "<|call|>",
    "</tool_call>",
    "</arg_key>",
    "a</arg_value>b",
    "[get_weather(city=\"x\")]",
    "<|message|>",
    "a\"b\\c\nd\te\r",
    "héllo 🚀",
    "[1, 2]",
    "```",
    "```json\n{\"name\": \"x\", \"arguments\": {}}\n```",
];

fn map(value: Value) -> Map<String, Value> {
    value
        .as_object()
        .cloned()
        .expect("test arguments are an object")
}

fn one(name: &str, arguments: Value) -> Vec<(String, Value)> {
    vec![(name.to_owned(), arguments)]
}

fn frame(d: ToolDialect) -> String {
    encode(d, "get_weather", &map(json!({"city": "Paris"}))).unwrap()
}

#[test]
fn examples_read_back_as_their_call() {
    for d in ADDRESSED {
        let expected = one("get_weather", json!({"city": "Paris"}));
        assert_eq!(decode(d, example(d)), Some(expected.clone()), "{d:?}");
        let written = encode(d, "get_weather", &map(json!({"city": "Paris"}))).unwrap();
        assert_eq!(decode(d, &written), Some(expected), "{d:?} encoded frame");
    }
}

#[test]
fn values_round_trip_exactly() {
    let samples = [
        json!({}),
        json!({"city": "Paris", "days": 3, "ratio": -1.5, "big": 1e300, "neg": -7}),
        json!({"flag": true, "off": false, "none": null, "list": [1, "two", [3]], "obj": {"k": {"deep": []}}}),
        json!({"numeric_text": "42", "json_text": "{\"a\": 1}", "bool_text": "true", "null_text": "null"}),
        json!({"spaces": "  padded  ", "empty": ""}),
    ];
    for d in ADDRESSED {
        for value in samples
            .iter()
            .cloned()
            .chain(LITERAL_VALUES.map(|v| json!({"text": v})))
        {
            let arguments = map(value.clone());
            let written = encode(d, "get_weather", &arguments)
                .unwrap_or_else(|e| panic!("{d:?} refused {value}: {e}"));
            assert_eq!(
                decode(d, &written),
                Some(one("get_weather", value)),
                "{d:?}"
            );
        }
    }
}

#[test]
fn refuses_what_would_change_on_replay() {
    let refused: [(ToolDialect, &str, Value); 9] = [
        (
            ToolDialect::Pythonic,
            "get_weather",
            json!({"big": u64::MAX}),
        ),
        (ToolDialect::Pythonic, "get_weather", json!({"bad key": 1})),
        (ToolDialect::Pythonic, "get_weather", json!({"$top": 1})),
        (ToolDialect::Pythonic, "9lives", json!({})),
        (ToolDialect::Inkling, "fs.read", json!({})),
        (ToolDialect::Harmony, "get weather", json!({})),
        (ToolDialect::Glm, "", json!({})),
        (ToolDialect::Glm, "get<weather", json!({})),
        (ToolDialect::Glm, "get_weather", json!({"": 1})),
    ];
    for (d, name, value) in refused {
        assert!(
            encode(d, name, &map(value.clone())).is_err(),
            "{d:?} wrote {name:?} {value}"
        );
    }
}

#[test]
fn accepts_dotted_names_where_the_reader_takes_them() {
    for d in [
        ToolDialect::Harmony,
        ToolDialect::Glm,
        ToolDialect::Pythonic,
        ToolDialect::FencedJson,
    ] {
        let written = encode(d, "fs.read-file", &map(json!({"p": 1}))).unwrap();
        assert_eq!(
            decode(d, &written),
            Some(one("fs.read-file", json!({"p": 1}))),
            "{d:?}"
        );
    }
}

#[test]
fn runs_of_frames_read_back_in_order() {
    for d in ADDRESSED {
        let first = encode(d, "get_weather", &map(json!({"city": "Paris"}))).unwrap();
        let second = encode(d, "get_time", &map(json!({"zone": "UTC"}))).unwrap();
        let run = format!("{first}\n{second}\n");
        assert_eq!(
            decode(d, &run),
            Some(vec![
                ("get_weather".into(), json!({"city": "Paris"})),
                ("get_time".into(), json!({"zone": "UTC"})),
            ]),
            "{d:?}"
        );
    }
}

#[test]
fn prose_partial_and_malformed_frames_are_not_calls() {
    for d in ADDRESSED {
        let f = frame(d);
        let truncated = &f[..f.len() - 1];
        let cases = [
            format!("Sure. {f}"),
            format!("{f} Done."),
            format!("{f} and {f}"),
            format!("{f}{f}x"),
            format!("Example: {f}"),
            truncated.to_owned(),
            format!("{truncated}\n{f}"),
            String::new(),
            "   \n".to_owned(),
        ];
        for text in cases {
            assert_eq!(decode(d, &text), None, "{d:?} read {text:?}");
        }
    }
}

#[test]
fn literal_tags_in_prose_are_not_calls() {
    let prose = [
        "Use <|message_model|> to call tools.",
        "<|channel|>commentary to=functions.x is the format",
        "<|start|>assistant then text",
        "<tool_call>get_weather</tool_call> described",
        "<|python_start|>[get_weather(city=\"x\")]",
        "```json\n{\"name\": \"x\", \"arguments\": {}}\n```\nthen words",
        "[get_weather(city=\"x\")] and words",
    ];
    for d in ADDRESSED {
        for text in prose {
            assert_eq!(decode(d, text), None, "{d:?} read {text:?}");
        }
    }
}

#[test]
fn inkling_rejects_mismatched_or_extra_fields() {
    let mismatched =
        r#"<|message_model|>a<|content_invoke_tool_json|>{"name":"b","args":{}}<|end_message|>"#;
    let extra = r#"<|message_model|>a<|content_invoke_tool_json|>{"name":"a","args":{},"x":1}<|end_message|>"#;
    assert_eq!(decode(ToolDialect::Inkling, mismatched), None);
    assert_eq!(decode(ToolDialect::Inkling, extra), None);
}

#[test]
fn harmony_reads_only_commentary_calls() {
    let analysis = r#"<|channel|>analysis to=functions.a<|message|>{}<|call|>"#;
    let array_args = r#"<|channel|>commentary to=functions.a<|message|>[1]<|call|>"#;
    let no_channel = r#"to=functions.a<|message|>{}<|call|>"#;
    for text in [analysis, array_args, no_channel] {
        assert_eq!(decode(ToolDialect::Harmony, text), None, "{text}");
    }
    let accepted = [
        r#"<|start|>assistant<|channel|>commentary to=functions.a<|message|>{}<|call|>"#,
        r#"to=functions.a<|channel|>commentary json<|message|>{}<|call|>"#,
        r#"<|start|>assistant to=functions.a<|channel|>commentary<|message|>{}<|call|>"#,
    ];
    for text in accepted {
        assert_eq!(
            decode(ToolDialect::Harmony, text),
            Some(one("a", json!({}))),
            "{text}"
        );
    }
    // A frame cut off before its call end, anywhere, never runs.
    let truncated = [
        r#"<|channel|>commentary to=functions.a<|message|>{}"#,
        r#"to=functions.a<|channel|>commentary<|message|>{}<|call|"#,
        r#"<|channel|>commentary to=functions.a<|message|>{"k": 1"#,
    ];
    for text in truncated {
        assert_eq!(decode(ToolDialect::Harmony, text), None, "{text}");
    }
}

#[test]
fn glm_rejects_duplicate_keys_and_unclosed_blocks() {
    let duplicate = "<tool_call>a\n<arg_key>k</arg_key>\n<arg_value>1</arg_value>\n<arg_key>k</arg_key>\n<arg_value>2</arg_value>\n</tool_call>";
    let unclosed = "<tool_call>a\n<arg_key>k</arg_key>\n<arg_value>1</arg_value>\n";
    assert_eq!(decode(ToolDialect::Glm, duplicate), None);
    assert_eq!(decode(ToolDialect::Glm, unclosed), None);
    assert_eq!(
        decode(ToolDialect::Glm, "<tool_call>a</tool_call>"),
        Some(one("a", json!({})))
    );
}

#[test]
fn glm_reads_raw_values_as_strings_and_json_as_typed() {
    let raw = "<tool_call>a\n<arg_key>city</arg_key>\n<arg_value>\nParis\n</arg_value>\n<arg_key>n</arg_key>\n<arg_value>3</arg_value>\n</tool_call>";
    assert_eq!(
        decode(ToolDialect::Glm, raw),
        Some(one("a", json!({"city": "Paris", "n": 3})))
    );
}

#[test]
fn glm_types_values_by_the_offered_schema() {
    let function = json!({"name": "a", "parameters": {"type": "object", "properties": {
        "text": {"type": "string"},
        "note": {"type": ["string", "null"]},
        "n": {"type": "integer"},
        "any": {}
    }}});
    let functions = BTreeMap::from([("a", &function)]);
    let value = |key: &str, raw: &str| {
        let text = format!(
            "<tool_call>a\n<arg_key>{key}</arg_key>\n<arg_value>{raw}</arg_value>\n</tool_call>"
        );
        decode_offered(ToolDialect::Glm, &text, &functions).unwrap()[0].1[key].clone()
    };
    // A declared string keeps unquoted text exactly; a JSON string is the form this module writes.
    for (raw, expected) in [
        ("42", json!("42")),
        ("true", json!("true")),
        ("{\"a\":1}", json!("{\"a\":1}")),
        ("    return x\n", json!("    return x\n")),
        ("\"Paris\"", json!("Paris")),
        (" \"a\\u003c/arg_value>\"\n", json!("a</arg_value>")),
        ("null", json!("null")),
    ] {
        assert_eq!(value("text", raw), expected, "text {raw:?}");
    }
    assert_eq!(value("note", "null"), Value::Null);
    assert_eq!(value("note", " 7 "), json!(" 7 "));
    // Other declared types and undeclared keys stay JSON, or trimmed text when not JSON.
    assert_eq!(value("n", " 3 "), json!(3));
    assert_eq!(value("any", "[1]"), json!([1]));
    assert_eq!(value("any", " Paris "), json!("Paris"));
    assert_eq!(value("undeclared", "false"), json!(false));
}

#[test]
fn pythonic_takes_the_dashes_and_dots_of_tool_and_parameter_names() {
    let arguments = json!({"max-results": 5, "user.name": "x"});
    let written = encode(
        ToolDialect::Pythonic,
        "mcp__my-server__list-items",
        &map(arguments.clone()),
    )
    .unwrap();
    assert_eq!(
        written,
        "[mcp__my-server__list-items(max-results=5, user.name=\"x\")]"
    );
    assert_eq!(
        decode(ToolDialect::Pythonic, &written),
        Some(one("mcp__my-server__list-items", arguments))
    );
}

#[test]
fn pythonic_offer_must_be_callable() {
    let tool = |name: &str, key: &str| {
        json!({"type": "function", "function": {"name": name, "parameters": {
            "type": "object", "properties": {key: {"type": "string"}}
        }}})
    };
    let callable = [tool("mcp__my-server__list-items", "max-results")];
    assert!(check_offer(ToolDialect::Pythonic, &callable).is_ok());
    for (name, key) in [("9lives", "q"), ("get weather", "q"), ("read", "$top")] {
        let offer = [tool(name, key)];
        assert!(
            check_offer(ToolDialect::Pythonic, &offer).is_err(),
            "{name} {key}"
        );
        // The JSON forms can write any key, and names they cannot write fail on replay as before.
        assert!(check_offer(ToolDialect::FencedJson, &offer).is_ok());
    }
}

#[test]
fn pythonic_wrapper_must_be_matched_and_non_empty() {
    let call = "[get_weather(city=\"Paris\")]";
    let wrapped = format!("<|python_start|>{call}<|python_end|>");
    assert_eq!(
        decode(ToolDialect::Pythonic, &wrapped),
        Some(one("get_weather", json!({"city": "Paris"})))
    );
    let half_open = format!("<|python_start|>{call}");
    let half_close = format!("{call}<|python_end|>");
    for text in [
        half_open.as_str(),
        half_close.as_str(),
        "[]",
        "[get_weather(1)]",
    ] {
        assert_eq!(decode(ToolDialect::Pythonic, text), None, "{text}");
    }
    let many = "[a(x=1), b()]\n[c(y=\"s\")]";
    assert_eq!(
        decode(ToolDialect::Pythonic, many),
        Some(vec![
            ("a".into(), json!({"x": 1})),
            ("b".into(), json!({})),
            ("c".into(), json!({"y": "s"})),
        ])
    );
}

#[test]
fn fenced_requires_exactly_name_and_object_arguments() {
    let extra = "```json\n{\"name\":\"a\",\"arguments\":{},\"id\":1}\n```";
    let array = "```json\n{\"name\":\"a\",\"arguments\":[1]}\n```";
    let other_language = "```python\n{\"name\":\"a\",\"arguments\":{}}\n```";
    for text in [extra, array, other_language] {
        assert_eq!(decode(ToolDialect::FencedJson, text), None, "{text}");
    }
}
