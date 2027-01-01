use super::*;
use serde_json::json;

#[test]
fn arguments_are_normalized_and_unreadable_ones_flagged() {
    let cases = [
        ("missing", None, json!({}), false),
        ("null", Some(json!(null)), json!({}), false),
        ("object", Some(json!({"a": 1})), json!({"a": 1}), false),
        ("blank string", Some(json!("  ")), json!({}), false),
        (
            "encoded object",
            Some(json!("{'a': 1,}")),
            json!({"a": 1}),
            false,
        ),
        ("cut off", Some(json!("{\"a\": ")), json!("{\"a\": "), true),
        ("scalar", Some(json!(3)), json!(null), true),
    ];
    for (label, raw, value, malformed) in cases {
        assert_eq!(
            normalize_arguments(raw.as_ref()),
            (value, malformed),
            "{label}"
        );
    }
}

#[test]
fn leading_instructions_merge_and_kept_ones_end_the_prefix() {
    let messages = [
        json!({"role": "system", "content": "a"}),
        json!({"role": "developer", "content": "b"}),
        json!({"role": "system", "content": "now", "transient": true}),
        json!({"role": "user", "content": "hi"}),
        json!({"role": "system", "content": "late"}),
    ];
    let out = single_system_prefix(&messages, |m| m["transient"] == true).unwrap();
    assert_eq!(
        out,
        [
            json!({"role": "system", "content": "a\n\nb"}),
            json!({"role": "user", "content": "now", "transient": true}),
            json!({"role": "user", "content": "hi"}),
            json!({"role": "user", "content": "late"}),
        ]
    );
    let parts = [json!({"role": "system", "content": [{"type": "text", "text": "x"}]})];
    assert!(single_system_prefix(&parts, |_| false).is_err());
}

#[test]
fn trailing_calls_must_be_complete_well_formed_and_last() {
    let call = "<tool_call>{\"name\": \"ls\", \"arguments\": {}}</tool_call>";
    assert_eq!(
        extract_trailing(&format!("I should list.\n{call}\n")).map(|c| c.len()),
        Some(1)
    );
    assert!(extract_trailing(&format!("{call} then more thoughts")).is_none());
    assert!(extract_trailing("<tool_call>{\"name\": \"ls\", \"arguments\": ").is_none());
    assert!(extract_trailing("no calls here").is_none());
}

#[test]
fn only_the_final_contiguous_calls_are_trailing() {
    let call = |name: &str| {
        format!("<tool_call>{{\"name\": \"{name}\", \"arguments\": {{}}}}</tool_call>")
    };
    let names = |text: &str| {
        extract_trailing(text).map(|calls| calls.into_iter().map(|c| c.name).collect::<Vec<_>>())
    };
    let (rm, ls, cat) = (call("rm"), call("ls"), call("cat"));
    assert_eq!(
        names(&format!("{rm}\nNo, that is destructive. Look first.\n{ls}")),
        Some(vec!["ls".into()])
    );
    assert_eq!(
        names(&format!("Try {rm} or not.\nBoth reads:\n{ls}\n\n{cat}\n")),
        Some(vec!["ls".into(), "cat".into()])
    );
    assert_eq!(
        names(&format!("{ls}{cat}")),
        Some(vec!["ls".into(), "cat".into()])
    );
    // Section markers wrap calls; they do not separate or invent them.
    let kimi = |name: &str| {
        format!(
            "<|tool_call_begin|>functions.{name}:0<|tool_call_argument_begin|>{{}}<|tool_call_end|>"
        )
    };
    let section =
        |calls: &str| format!("<|tool_calls_section_begin|>{calls}<|tool_calls_section_end|>");
    assert_eq!(
        names(&format!(
            "{}Actually no.{}",
            section(&kimi("rm")),
            section(&format!("{}{}", kimi("ls"), kimi("cat")))
        )),
        Some(vec!["ls".into(), "cat".into()])
    );
    assert_eq!(names(&format!("{rm} never mind {}", section(""))), None);
}

#[test]
fn untyped_argument_text_follows_the_offered_schema() {
    let tools = [
        json!({"type": "function", "function": {"name": "t", "parameters": {
            "type": "object",
            "properties": {
                "text": {"type": "string"},
                "count": {"type": "integer"},
                "ratio": {"type": "number"},
                "flag": {"type": "boolean"},
                "list": {"type": "array"},
                "maybe": {"type": ["integer", "null"]},
                "either": {"anyOf": [{"type": "string"}, {"type": "array"}]},
                "mode": {"enum": [1, 2]},
                "linked": {"$ref": "#/$defs/x"},
            },
        }}}),
    ];
    let cases = [
        ("text", "{\"a\": 1}", json!("{\"a\": 1}")),
        ("text", "42", json!("42")),
        ("count", "\n42\n", json!(42)),
        ("count", "4.5", json!("4.5")),
        ("count", "many", json!("many")),
        ("ratio", "2", json!(2)),
        ("flag", "true", json!(true)),
        ("flag", "False", json!(false)),
        ("flag", "yes", json!("yes")),
        ("list", "[1, 2]", json!([1, 2])),
        ("list", "{\"a\": 1}", json!("{\"a\": 1}")),
        ("maybe", "None", json!(null)),
        ("either", "[\"a\"]", json!(["a"])),
        ("either", "7", json!("7")),
        ("mode", "2", json!(2)),
        ("linked", "3", json!("3")),
        ("unknown", "3", json!("3")),
        ("unknown", "[3]", json!([3])),
    ];
    for (key, raw, expected) in cases {
        let qwen = format!(
            "<tool_call><function=t><parameter={key}>{raw}</parameter></function></tool_call>"
        );
        let glm =
            format!("<tool_call>t<arg_key>{key}</arg_key><arg_value>{raw}</arg_value></tool_call>");
        for text in [qwen, glm] {
            let (_, calls) = extract_for(&text, &tools).unwrap();
            assert_eq!(calls[0].arguments[key], expected, "{text}");
            let calls = extract_trailing_for(&text, &tools).unwrap();
            assert_eq!(calls[0].arguments[key], expected, "{text}");
        }
    }
    let text = "<function=other><parameter=count>42</parameter></function>";
    let (_, calls) = extract_for(text, &tools).unwrap();
    assert_eq!(calls[0].arguments["count"], "42", "another tool's schema");
}
