//! Per-action parameter contracts appended to argument/usage errors on flat multi-action tools.
//!
//! Flat multi-action schemas (`browser`, `git`, `lsp`, `dap`, `data`, `evidence`) keep upfront
//! schemas compact by putting only `action` in top-level `required`. When a call fails due to a
//! missing/invalid parameter or unknown action, appending the single failing action's exact
//! contract gives the model an immediate, one-line fix without dumping the entire schema.

use serde_json::Value;

/// Required and optional parameters for one action of a multi-action tool.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ActionContract {
    pub action: &'static str,
    pub required: &'static [&'static str],
    pub optional: &'static [&'static str],
    pub note: &'static str,
}

/// Append a concise per-action contract or valid-action hint to `error` when `error` reflects an
/// argument/usage mistake. Pure runtime failures (network errors, missing files, non-zero process
/// exits) are returned unchanged.
pub(crate) fn append_contract(
    tool: &str,
    schema: &Value,
    args: &Value,
    contracts: &[ActionContract],
    mut error: String,
) -> String {
    if error.contains("\nContract for ") || error.contains("\nContract:") {
        return error;
    }
    let schema_actions = schema_action_enum(schema);
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let Some(action) = action else {
        if looks_like_argument_error(&error) {
            let valid = all_actions(contracts, &schema_actions);
            if !valid.is_empty() {
                error.push_str(&format!("\nValid {tool} actions: {}", valid.join(", ")));
            }
        }
        return error;
    };

    if let Some(contract) = contracts.iter().find(|c| c.action == action) {
        if looks_like_argument_error(&error) {
            error.push_str(&format_contract(tool, contract));
        }
        return error;
    }

    if schema_actions.iter().any(|candidate| candidate == action) {
        if looks_like_argument_error(&error) {
            let inferred = infer_schema_fields(schema, action);
            if !inferred.is_empty() {
                error.push_str(&format!(
                    "\nContract for {tool}(action={action:?}): relevant fields: {}",
                    inferred.join(", ")
                ));
            }
        }
        return error;
    }

    let valid = all_actions(contracts, &schema_actions);
    if !valid.is_empty() {
        let mut suggestion = String::new();
        if let Some(closest) = closest_match(action, &valid) {
            suggestion = format!(" Did you mean `{closest}`?");
        }
        error.push_str(&format!(
            "\nUnknown {tool} action {action:?}.{suggestion} Valid actions: {}",
            valid.join(", ")
        ));
    }
    error
}

fn format_contract(tool: &str, c: &ActionContract) -> String {
    let req = if c.required.is_empty() {
        "(none)".to_string()
    } else {
        c.required.join(", ")
    };
    let mut out = format!(
        "\nContract for {tool}(action={:?}): required: {req}",
        c.action
    );
    if !c.optional.is_empty() {
        out.push_str(&format!("; optional: {}", c.optional.join(", ")));
    }
    if !c.note.is_empty() {
        out.push_str(&format!(" ({})", c.note));
    }
    out
}

fn schema_action_enum(schema: &Value) -> Vec<String> {
    schema["function"]["parameters"]["properties"]["action"]["enum"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn all_actions<'a>(contracts: &'a [ActionContract], schema_actions: &'a [String]) -> Vec<&'a str> {
    if !schema_actions.is_empty() {
        schema_actions.iter().map(String::as_str).collect()
    } else {
        contracts.iter().map(|c| c.action).collect()
    }
}

/// Extract parameter names whose schema description explicitly scopes them to `action`
/// (e.g. `"open/navigate: HTTP(S) URL..."` or `"scroll/wheel: horizontal pixels"`).
fn infer_schema_fields(schema: &Value, action: &str) -> Vec<String> {
    let Some(props) = schema["function"]["parameters"]["properties"].as_object() else {
        return Vec::new();
    };
    let mut fields = Vec::new();
    for (name, spec) in props {
        if name == "action" {
            continue;
        }
        let Some(desc) = spec.get("description").and_then(Value::as_str) else {
            continue;
        };
        let mentions_action = desc.split(':').next().is_some_and(|prefix| {
            prefix
                .split(['/', ',', ' ', ';'])
                .any(|token| token.trim() == action)
        });
        if mentions_action {
            fields.push(name.clone());
        }
    }
    fields
}

/// True when `error` reads like a missing/malformed argument or invalid action usage rather than
/// a runtime/I/O/network failure.
pub(crate) fn looks_like_argument_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    [
        "missing required",
        "is required",
        "requires ",
        "needs ",
        "must be ",
        "must have ",
        "invalid ",
        "unknown field",
        "unknown action",
        "unsupported ",
        "cannot combine",
        "conflicts with",
        "expected ",
        "missing field",
        "non-empty",
        "argument",
        "at least one",
        "at most ",
        "specify ",
        "provide ",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn closest_match<'a>(input: &str, candidates: &[&'a str]) -> Option<&'a str> {
    let input_lower = input.to_ascii_lowercase();
    let max_dist = (input_lower.len() / 2).clamp(1, 3);
    candidates
        .iter()
        .filter_map(|&cand| {
            let d = levenshtein(&input_lower, &cand.to_ascii_lowercase());
            (d <= max_dist).then_some((d, cand))
        })
        .min_by_key(|&(d, cand)| (d, cand))
        .map(|(_, cand)| cand)
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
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
}
