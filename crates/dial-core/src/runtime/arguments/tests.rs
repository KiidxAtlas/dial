use super::*;
use serde_json::json;

fn edit() -> Value {
    json!({"type":"object","properties":{"path":{"type":"string"},"old_string":{"type":"string"},
        "new_string":{"type":"string"},"limit":{"type":"integer","minimum":1},"replace_all":{"type":"boolean"}},
        "required":["path","old_string","new_string"],"additionalProperties":false})
}

#[test]
fn field_problems_use_declared_names_and_exact_schema_types_only() {
    let schema = edit();
    assert_eq!(
        field_problem(&schema, &json!({"private-key":"secret"})).unwrap(),
        json!({"field":"path","expected":"string","cause":"missing_required","next":"supply_required_field"})
    );
    let mut args = json!({"path":"x","old_string":"secret","new_string":"","limit":2.5});
    assert_eq!(field_problem(&schema, &args).unwrap()["field"], "limit");
    args["limit"] = json!(2.0);
    assert!(field_problem(&schema, &args).is_none());
}

#[test]
fn accepts_valid_and_rejects_each_form_defect() {
    let p = edit();
    assert!(
        validate(
            &p,
            &json!({"path":"a","old_string":"b","new_string":"c","limit":3,"replace_all":true})
        )
        .is_ok()
    );
    assert!(
        validate(&p, &json!({"path":"a","new_string":"c"}))
            .unwrap_err()
            .contains("missing")
    );
    assert!(
        validate(&p, &json!({"path":"a","old_string":2,"new_string":"c"}))
            .unwrap_err()
            .contains("string")
    );
    assert!(
        validate(
            &p,
            &json!({"path":"a","old_string":"b","new_string":"c","extra":1})
        )
        .unwrap_err()
        .contains("unexpected property")
    );
    assert!(
        validate(
            &p,
            &json!({"path":"a","old_string":"b","new_string":"c","limit":0})
        )
        .unwrap_err()
        .contains(">=")
    );
    assert!(
        validate(
            &p,
            &json!({"path":"a","old_string":"b","new_string":"c","limit":1.5})
        )
        .unwrap_err()
        .contains("integer")
    );
    assert!(validate(&p, &json!("path")).is_err());
}

#[test]
fn invalid_calls_include_schema_guidance_without_submitted_values() {
    let args = json!({"path":"private-user-value", "old_string":3, "new_string":"c"});
    let before = args.clone();
    let error = validate(&edit(), &args).unwrap_err();
    assert!(!error.contains("private-user-value"));
    assert_eq!(args, before);
    let error = validate(&edit(), &json!("private-user-value")).unwrap_err();
    assert!(error.contains("JSON object") && error.contains("Argument guide"));
    assert!(!error.contains("private-user-value"));
}

#[test]
fn argument_guide_is_bounded_for_large_schemas() {
    let mut properties = serde_json::Map::new();
    for n in 0..100 {
        properties.insert(
            format!("{n:03}{}", "x".repeat(1000)),
            json!({"type":"string"}),
        );
    }
    let guide = argument_guide(&json!({"properties":properties}));
    assert!(guide.len() < 2000);
    assert_eq!(guide.matches("(optional)").count(), 12);
    assert!(guide.contains("more fields"));
    assert!(argument_guide(&json!({})).is_empty());
}

#[test]
fn bare_schemas_keep_every_parameter_and_help_restores_explanations() {
    let full = json!({"type":"object","properties":{
        "action":{"type":"string","enum":["start","wait"],"description":"what to do"},
        "ready":{"type":"object","description":"readiness","properties":{"log":{"type":"string","description":"regex"}}},
        "tasks":{"type":"array","items":{"type":"object","description":"one task","properties":{"content":{"type":"string","description":"text"}}}}
    },"required":["action"]});
    let mut bare = full.clone();
    strip_property_descriptions(&mut bare);
    assert!(!bare.to_string().contains("description"), "{bare}");
    assert_eq!(
        bare["properties"].as_object().unwrap().len(),
        3,
        "nothing hidden"
    );
    assert_eq!(
        bare["properties"]["action"]["enum"],
        json!(["start", "wait"])
    );
    assert_eq!(bare["required"], json!(["action"]));
    let help = parameter_help(&full);
    assert!(
        help.contains("- action (string, required) one of \"start\"|\"wait\": what to do"),
        "{help}"
    );
    assert!(help.contains("- ready (object): readiness"), "{help}");
    assert!(parameter_help(&json!({})).is_empty());
}

#[test]
fn unknown_keys_get_did_you_mean_and_guide_shows_enum_choices() {
    let schema = json!({
        "type": "object",
        "properties": {
            "action": {"type": "string", "enum": ["status", "diff", "log"]},
            "ignore_case": {"type": "boolean"}
        },
        "required": ["action"],
        "additionalProperties": false
    });
    let err = validate(&schema, &json!({"action": "status", "ignoreCase": true})).unwrap_err();
    assert!(
        err.contains("did you mean `ignore_case` instead of `ignoreCase`?"),
        "{err}"
    );
    assert!(err.contains("\"status\"|\"diff\"|\"log\""), "{err}");
}

#[test]
fn prose_words_keep_apostrophes_and_plain_backslashes() {
    assert_eq!(
        split_prose_words("don't panic now"),
        ["don't", "panic", "now"]
    );
    assert_eq!(split_prose_words(r"C:\dir a\b"), [r"C:\dir", r"a\b"]);
    assert_eq!(
        split_prose_words(r#"one 'two words' "three \" four" five\ six"#),
        ["one", "two words", "three \" four", "five six"]
    );
    assert_eq!(split_prose_words("it's 'open"), ["it's", "'open"]);
    // The shell-style splitter keeps its existing semantics.
    assert_eq!(split_words(r"a\b"), ["ab"]);
}
