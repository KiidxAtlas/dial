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
