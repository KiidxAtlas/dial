use super::*;
use std::collections::HashMap;

fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let map: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    move |key| map.get(key).cloned()
}

#[test]
fn project_resolution_follows_variable_precedence() {
    type Vars = &'static [(&'static str, &'static str)];
    let cases: &[(&str, Vars, Option<&str>)] = &[
        (
            "an explicit project wins and is trimmed",
            &[
                ("COREWEAVE_PROJECT", " team/proj "),
                ("WANDB_INFERENCE_PROJECT", "other/inf"),
                ("WANDB_PROJECT", "wb"),
                ("WANDB_ENTITY", "ent"),
            ],
            Some("team/proj"),
        ),
        (
            "the inference project is second when the first is blank",
            &[
                ("WANDB_INFERENCE_PROJECT", "other/inf"),
                ("COREWEAVE_PROJECT", "  "),
            ],
            Some("other/inf"),
        ),
        (
            "a W&B project with a slash is used verbatim",
            &[("WANDB_PROJECT", "team/proj"), ("WANDB_ENTITY", "ignored")],
            Some("team/proj"),
        ),
        (
            "a bare W&B project gets its entity",
            &[("WANDB_PROJECT", "proj"), ("WANDB_ENTITY", "ent")],
            Some("ent/proj"),
        ),
        ("a missing entity", &[("WANDB_PROJECT", "proj")], None),
        (
            "a blank project",
            &[("WANDB_PROJECT", " "), ("WANDB_ENTITY", "ent")],
            None,
        ),
        ("nothing set", &[], None),
    ];
    for (case, vars, expected) in cases {
        assert_eq!(resolve_project(env(vars)).as_deref(), *expected, "{case}");
    }
}

#[test]
fn endpoint_match_ignores_trailing_slashes_only() {
    assert!(is_endpoint("https://api.inference.wandb.ai/v1"));
    assert!(is_endpoint("https://api.inference.wandb.ai/v1/"));
    assert!(!is_endpoint("https://api.inference.wandb.ai"));
    assert!(!is_endpoint("https://api.inference.wandb.ai/v2"));
    assert!(!is_endpoint("https://example.com/v1"));
}

#[test]
fn project_header_is_openai_project() {
    assert_eq!(PROJECT_HEADER, "OpenAI-Project");
}
