use super::*;
use serde_json::json;

const SAMPLE: &[ActionContract] = &[
    ActionContract {
        action: "commit",
        required: &["message"],
        optional: &["all", "vcs", "cwd"],
        note: "",
    },
    ActionContract {
        action: "diff",
        required: &[],
        optional: &["staged", "base", "head", "path", "paths"],
        note: "head requires base",
    },
];

fn sample_schema() -> Value {
    json!({
        "function": {
            "parameters": {
                "properties": {
                    "action": {"type": "string", "enum": ["commit", "diff", "scroll"]},
                    "dx": {"type": "number", "description": "scroll/wheel: horizontal pixels."}
                }
            }
        }
    })
}

#[test]
fn appends_contract_on_argument_error() {
    let out = append_contract(
        "git",
        &sample_schema(),
        &json!({"action": "commit"}),
        SAMPLE,
        "missing required argument \"message\"".into(),
    );
    assert!(out.contains(
        "Contract for git(action=\"commit\"): required: message; optional: all, vcs, cwd"
    ));
}

#[test]
fn skips_contract_on_runtime_error() {
    let out = append_contract(
        "git",
        &sample_schema(),
        &json!({"action": "commit", "message": "hi"}),
        SAMPLE,
        "fatal: nothing to commit, working tree clean".into(),
    );
    assert_eq!(out, "fatal: nothing to commit, working tree clean");
}

#[test]
fn suggests_closest_action_for_typo() {
    let out = append_contract(
        "git",
        &sample_schema(),
        &json!({"action": "comit"}),
        SAMPLE,
        "unknown git action \"comit\"".into(),
    );
    assert!(out.contains("Did you mean `commit`?"));
    assert!(out.contains("Valid actions: commit, diff, scroll"));
}

#[test]
fn falls_back_to_schema_description_fields() {
    let out = append_contract(
        "browser",
        &sample_schema(),
        &json!({"action": "scroll"}),
        SAMPLE,
        "invalid dx value".into(),
    );
    assert!(out.contains("Contract for browser(action=\"scroll\"): relevant fields: dx"));
}

#[test]
fn avoids_duplicate_contract() {
    let first = append_contract(
        "git",
        &sample_schema(),
        &json!({"action": "diff"}),
        SAMPLE,
        "diff `head` requires `base`".into(),
    );
    let second = append_contract(
        "git",
        &sample_schema(),
        &json!({"action": "diff"}),
        SAMPLE,
        first.clone(),
    );
    assert_eq!(first, second);
}
