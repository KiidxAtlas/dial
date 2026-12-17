use super::*;
use serde_json::json;

const DIALECTS: [ToolDialect; 4] = [
    ToolDialect::Mistral,
    ToolDialect::LlamaJson,
    ToolDialect::DeepSeek,
    ToolDialect::Kimi,
];

fn object(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

fn plain() -> Map<String, Value> {
    object(json!({"path": "src/lib.rs", "line": 3}))
}

/// Arguments whose strings hold every delimiter this module writes, plus JSON escapes.
fn hostile() -> Map<String, Value> {
    object(json!({
        "text": "```json\n}\n```<｜tool▁call▁end｜><|tool_call_end|>[TOOL_CALLS]]</s>",
        "quote": "say \"hi\" \\ back",
        "newline": "a\nb",
        "nested": {"list": [1, true, null, "]}"]}
    }))
}

fn single(name: &str, arguments: Value) -> Vec<(String, Value)> {
    vec![(name.to_string(), arguments)]
}

#[test]
fn example_is_a_complete_call_and_decodes_to_it() {
    for dialect in DIALECTS {
        assert_eq!(
            decode(dialect, example(dialect)),
            Some(single(
                "example_function_name",
                json!({"example_parameter_1": "value_1"})
            )),
            "{dialect:?}"
        );
    }
}

#[test]
fn example_starts_with_an_opener_the_stream_consumers_watch() {
    for dialect in DIALECTS {
        let starts = dialect
            .openers()
            .iter()
            .any(|marker| example(dialect).starts_with(marker));
        assert!(starts, "{dialect:?}");
    }
}

#[test]
fn encode_round_trips_plain_and_hostile_arguments() {
    for dialect in DIALECTS {
        for arguments in [plain(), hostile(), Map::new()] {
            let text = encode(dialect, "edit_file-2.v1", &arguments).unwrap();
            assert_eq!(
                decode(dialect, &text),
                Some(single("edit_file-2.v1", Value::Object(arguments.clone()))),
                "{dialect:?} {text}"
            );
        }
    }
}

#[test]
fn concatenated_canonical_blocks_decode_in_order() {
    for dialect in DIALECTS {
        let first = encode(dialect, "read", &plain()).unwrap();
        let second = encode(dialect, "edit", &hostile()).unwrap();
        for joiner in ["\n", " ", "\n\n"] {
            let text = format!("{first}{joiner}{second}");
            assert_eq!(
                decode(dialect, &text),
                Some(vec![
                    ("read".into(), Value::Object(plain())),
                    ("edit".into(), Value::Object(hostile())),
                ]),
                "{dialect:?} joiner {joiner:?}"
            );
        }
    }
}

#[test]
fn surrounding_whitespace_is_allowed_and_prose_is_not() {
    for dialect in DIALECTS {
        let block = encode(dialect, "read", &plain()).unwrap();
        assert!(
            decode(dialect, &format!("  \n{block}\n\t")).is_some(),
            "{dialect:?}"
        );
        assert!(
            decode(dialect, &format!("Let me check. {block}")).is_none(),
            "{dialect:?} prefix"
        );
        assert!(
            decode(dialect, &format!("{block} Done.")).is_none(),
            "{dialect:?} suffix"
        );
    }
}

#[test]
fn malformed_blocks_refuse_as_a_whole() {
    let cases: [(ToolDialect, &str); 20] = [
        (ToolDialect::Mistral, ""),
        (ToolDialect::Mistral, "   "),
        (
            ToolDialect::Mistral,
            r#"[TOOL_CALLS][{"name":"read","arguments":{}}"#,
        ),
        (ToolDialect::Mistral, r#"[TOOL_CALLS][]"#),
        (
            ToolDialect::Mistral,
            r#"[TOOL_CALLS][{"name":"read","arguments":{},"name":"edit"}]"#,
        ),
        (
            ToolDialect::Mistral,
            r#"[TOOL_CALLS][{"name":"read","arguments":"{}"}]"#,
        ),
        (
            ToolDialect::Mistral,
            r#"[TOOL_CALLS][{"name":"read","arguments":{},"extra":1}]"#,
        ),
        (ToolDialect::Mistral, r#"[TOOL_CALLS]read{}"#),
        (ToolDialect::Mistral, r#"[TOOL_CALLS]read[ARGS][]"#),
        (ToolDialect::Mistral, r#"[TOOL_CALLS]read bad[ARGS]{}"#),
        (ToolDialect::Mistral, r#"[TOOL_CALLS][ARGS]{}"#),
        (ToolDialect::LlamaJson, r#"{"name":"read","parameters":{}}"#),
        (
            ToolDialect::LlamaJson,
            r#"<|python_tag|>{"name":"read","parameters":{},"name":"edit"}"#,
        ),
        (
            ToolDialect::LlamaJson,
            r#"<|python_tag|>{"name":"read","arguments":{}}"#,
        ),
        (
            ToolDialect::LlamaJson,
            r#"<|python_tag|>{"name":"read","parameters":[]}"#,
        ),
        (
            ToolDialect::LlamaJson,
            r#"<|python_tag|>{"name":"read bad","parameters":{}}"#,
        ),
        (
            ToolDialect::DeepSeek,
            "<｜tool▁calls▁begin｜><｜tool▁call▁begin｜>function<｜tool▁sep｜>read\n```json\n{}\n```<｜tool▁call▁end｜>",
        ),
        (
            ToolDialect::DeepSeek,
            "<｜tool▁calls▁begin｜><｜tool▁calls▁end｜>",
        ),
        (
            ToolDialect::Kimi,
            "<|tool_calls_section_begin|><|tool_call_begin|>functions.read:0<|tool_call_argument_begin|>{}<|tool_call_end|>",
        ),
        (
            ToolDialect::Kimi,
            "<|tool_calls_section_begin|><|tool_call_begin|>read:0<|tool_call_argument_begin|>{}<|tool_call_end|><|tool_calls_section_end|>",
        ),
    ];
    for (dialect, text) in cases {
        assert_eq!(decode(dialect, text), None, "{dialect:?} {text}");
    }
}

#[test]
fn llama_end_tokens_are_optional_and_nothing_else_follows() {
    let body = r#"{"name":"read","parameters":{"path":"a"}}"#;
    let cases = [
        (format!("<|python_tag|>{body}"), true),
        (format!("<|python_tag|>{body}<|eom_id|>"), true),
        (format!("<|python_tag|>{body}<|eot_id|>"), true),
        (format!("<|python_tag|>{body}<|eot_id|>tail"), false),
        (format!("<|python_tag|>{body}<|eom_id|><|eot_id|>"), false),
    ];
    for (text, accepted) in cases {
        assert_eq!(
            decode(ToolDialect::LlamaJson, &text).is_some(),
            accepted,
            "{text}"
        );
    }
}

#[test]
fn mistral_alternate_form_decodes_with_one_call_per_block() {
    let cases = [
        (
            "[TOOL_CALLS]read[ARGS]{\"path\":\"a\"}",
            vec![("read", json!({"path": "a"}))],
        ),
        (
            "[TOOL_CALLS]read[ARGS]{}[TOOL_CALLS]edit[ARGS]{\"line\":3}",
            vec![("read", json!({})), ("edit", json!({"line": 3}))],
        ),
        // Whitespace after the marker, in both forms.
        (
            "[TOOL_CALLS] [{\"name\":\"read\",\"arguments\":{\"path\":\"a\"}}]",
            vec![("read", json!({"path": "a"}))],
        ),
        (
            "[TOOL_CALLS] read[ARGS]{}\n[TOOL_CALLS]\nedit[ARGS]{\"line\":3}",
            vec![("read", json!({})), ("edit", json!({"line": 3}))],
        ),
    ];
    for (text, expected) in cases {
        let expected: Vec<(String, Value)> =
            expected.into_iter().map(|(n, a)| (n.into(), a)).collect();
        assert_eq!(decode(ToolDialect::Mistral, text), Some(expected), "{text}");
    }
}

#[test]
fn truncated_canonical_blocks_refuse() {
    for dialect in DIALECTS {
        let block = encode(dialect, "read", &hostile()).unwrap();
        for end in 1..block.len() {
            if !block.is_char_boundary(end) {
                continue;
            }
            assert_eq!(
                decode(dialect, &block[..end]),
                None,
                "{dialect:?} cut at {end}"
            );
        }
    }
}

#[test]
fn encode_refuses_names_that_cannot_be_written_back() {
    let long = "x".repeat(MAX_NAME_BYTES + 1);
    let names = [
        "",
        "read file",
        "a:b",
        "a<b",
        "tool\n",
        "a\"b",
        long.as_str(),
    ];
    for dialect in DIALECTS {
        for name in names {
            assert!(
                encode(dialect, name, &plain()).is_err(),
                "{dialect:?} {name:?}"
            );
        }
    }
}

#[test]
fn kimi_index_accepts_digits_only() {
    let good =
        "<|tool_call_begin|>functions.read:12<|tool_call_argument_begin|>{}<|tool_call_end|>";
    let bad = "<|tool_call_begin|>functions.read:<|tool_call_argument_begin|>{}<|tool_call_end|>";
    assert!(decode(ToolDialect::Kimi, good).is_some());
    assert_eq!(decode(ToolDialect::Kimi, bad), None);
}

#[test]
fn bare_calls_decode_without_their_section_wrapper() {
    let deepseek =
        "<｜tool▁call▁begin｜>function<｜tool▁sep｜>read\n```json\n{}\n```<｜tool▁call▁end｜>";
    assert_eq!(
        decode(ToolDialect::DeepSeek, deepseek),
        Some(single("read", json!({})))
    );
    let kimi = "<|tool_call_begin|>functions.read:0<|tool_call_argument_begin|>{}<|tool_call_end|>";
    assert_eq!(
        decode(ToolDialect::Kimi, kimi),
        Some(single("read", json!({})))
    );
}

#[test]
fn a_section_takes_whitespace_between_its_calls_and_before_its_close() {
    let section = |dialect: ToolDialect, gap: &str| match dialect {
        ToolDialect::DeepSeek => {
            let call = |name: &str| {
                format!(
                    "<｜tool▁call▁begin｜>function<｜tool▁sep｜>{name}\n```json\n{{}}\n```<｜tool▁call▁end｜>"
                )
            };
            format!(
                "<｜tool▁calls▁begin｜>{}{gap}{}{gap}<｜tool▁calls▁end｜>",
                call("read"),
                call("edit")
            )
        }
        _ => {
            let call = |name: &str| {
                format!(
                    "<|tool_call_begin|>functions.{name}:0<|tool_call_argument_begin|>{{}}<|tool_call_end|>"
                )
            };
            format!(
                "<|tool_calls_section_begin|>{gap}{}{gap}{}{gap}<|tool_calls_section_end|>",
                call("read"),
                call("edit")
            )
        }
    };
    for dialect in [ToolDialect::DeepSeek, ToolDialect::Kimi] {
        for gap in ["", "\n", " \n\t"] {
            assert_eq!(
                decode(dialect, &section(dialect, gap)),
                Some(vec![("read".into(), json!({})), ("edit".into(), json!({}))]),
                "{dialect:?} gap {gap:?}"
            );
        }
        assert_eq!(
            decode(dialect, &section(dialect, " and ")),
            None,
            "{dialect:?}"
        );
    }
}

#[test]
fn other_dialects_have_no_token_format() {
    let block = encode(ToolDialect::Kimi, "read", &plain()).unwrap();
    for dialect in [
        ToolDialect::Qwen3,
        ToolDialect::Qwen3Coder,
        ToolDialect::Inkling,
    ] {
        assert_eq!(decode(dialect, &block), None, "{dialect:?}");
        assert_eq!(example(dialect), "", "{dialect:?}");
        assert!(encode(dialect, "read", &plain()).is_err(), "{dialect:?}");
    }
}
