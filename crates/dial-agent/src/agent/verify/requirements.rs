//! Declared requirement coverage: observed current evidence, never a claim of full correctness.
use super::{
    evidence::{Ledger, Revision},
    visual::Review,
};
use crate::config::types::VerificationConfig;
use serde_json::{Value, json};

pub(in crate::agent) fn snapshot(
    config: &VerificationConfig,
    ledger: &Ledger,
    revision: Revision,
    visual: &Review,
) -> Value {
    let mut covered = 0;
    let requirements: Vec<_> = config.requirements.iter().map(|(id, requirement)| {
        let checks: Vec<_> = requirement.checks.iter().map(|name| {
            let matching: Vec<_> = config.commands.iter().filter(|check| &check.name == name).collect();
            // Validation normally enforces this; callers constructing Config directly also fail closed.
            let status = match matching.as_slice() {
                [check] => ledger.current_status(&check.command, revision),
                _ => "invalid_contract",
            };
            json!({"name":name,"status":status})
        }).collect();
        let pixels = !requirement.visual || match requirement.visual_target.as_deref() {
            Some(target) => visual.rendered_target_observed(revision, target),
            None => visual.rendered_observed(revision),
        };
        let has_evidence = requirement.visual || !checks.is_empty();
        let observed = has_evidence && pixels && checks.iter().all(|check| check["status"] == "passed");
        covered += usize::from(observed);
        json!({"id":id,"coverage":if observed {"observed"} else {"uncovered"},
            "checks":checks,"deliverables":requirement.deliverables,
            "visual_target":requirement.visual_target,
            "visual":if !requirement.visual {"not_required"} else if pixels {"observed"} else {"missing"}})
    }).collect();
    json!({
        "coverage":if requirements.is_empty() {"not_independently_assessed"}
            else if covered == requirements.len() {"declared_requirements_observed"} else {"requirements_uncovered"},
        "declared":requirements.len(),"observed":covered,"revision":revision,"requirements":requirements,
        "authority":"Operator-declared evidence mapping. Does not establish that the contract covers the entire user request or that the checks are sufficient."
    })
}

/// Strict mode checks only the operator's declared contract. No model-generated requirement
/// or evaluator opinion can create a new completion obligation.
pub(in crate::agent) fn strict_blocker(
    config: &VerificationConfig,
    ledger: &Ledger,
    revision: Revision,
    visual: &Review,
) -> Option<String> {
    if !config.strict_requirements || config.requirements.is_empty() {
        return None;
    }
    let coverage = snapshot(config, ledger, revision, visual);
    let missing = coverage["requirements"]
        .as_array()?
        .iter()
        .filter(|requirement| requirement["coverage"] != "observed")
        .filter_map(|requirement| requirement["id"].as_str())
        .collect::<Vec<_>>();
    (!missing.is_empty()).then(|| format!(
        "Declared outcome evidence is missing, failed or stale for: {}. Run the configured checks and obtain required rendered pixels at the current edits, or report the concrete blocker/incomplete outcome. This contract does not grant execution permission.", missing.join(", ")
    ))
}

/// Project operator-owned acceptance separately from the model's claimed status and citations.
/// No mapping is explicitly unassessed, rather than silently inventing a machine-checkable task.
pub(in crate::agent) fn deliverable_acceptance(coverage: &Value, id: &str) -> Value {
    let contracts: Vec<&Value> = coverage["requirements"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|requirement| {
            requirement["deliverables"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|candidate| candidate.as_str() == Some(id)))
        })
        .collect();
    let status = if contracts.is_empty() {
        "unassessed"
    } else if contracts
        .iter()
        .all(|requirement| requirement["coverage"] == "observed")
    {
        "observed"
    } else {
        "needs_verification"
    };
    json!({"status":status,"requirements":contracts,
        "authority":"operator_contract_controller_observations_not_model_claims"})
}

/// Claimed satisfaction cannot bypass a mapped contract by citing another check or arbitrary text.
/// Confirmed cancellation/removal is handled by the obligation owner, not by this evidence gate.
pub(in crate::agent) fn deliverable_blocker(coverage: &Value, working: &Value) -> Option<String> {
    let missing: Vec<String> = working["deliverables"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["status"] == "satisfied")
        .filter_map(|item| item["id"].as_str())
        .filter(|id| deliverable_acceptance(coverage, id)["status"] == "needs_verification")
        .map(str::to_owned)
        .collect();
    (!missing.is_empty()).then(|| format!(
        "Deliverable acceptance evidence is missing, failed or stale for: {}. Observe the operator-declared requirements or report incomplete work; citations and claimed satisfaction do not replace the contract.",
        missing.join(", ")
    ))
}

#[derive(Default)]
struct Criteria<'a> {
    rules: Vec<(usize, Position, Vec<&'a str>)>,
    checklist: bool,
    output: Option<usize>,
    single_newline: Option<(usize, &'a str)>,
    constraints: Vec<usize>,
}

fn criteria(request: &str) -> Criteria<'_> {
    let mut result = Criteria::default();
    let mut fenced = false;
    for (index, raw) in request.lines().enumerate() {
        let line = raw.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let line = line.trim_start_matches(['-', '+', '*', '#', ' ']);
        if (result.output.is_none() || result.single_newline.is_none())
            && super::targets::names_data_output(line)
        {
            result.output.get_or_insert(index + 1);
            if result.single_newline.is_none()
                && let Some(path) = single_newline_output(line)
            {
                result.single_newline = Some((index + 1, path));
            }
        }
        if result.constraints.len() < 8
            && line.split_whitespace().any(|word| {
                matches!(
                    word.to_ascii_lowercase().as_str(),
                    "must" | "only" | "without" | "never" | "ensure" | "exactly" | "required"
                )
            })
        {
            result.constraints.push(index + 1);
        }
        let Some((label, value)) = line.split_once(':') else {
            continue;
        };
        let position = match label.trim().to_ascii_lowercase().as_str() {
            "requirements" | "success criteria" | "acceptance criteria" | "constraints" => {
                result.checklist = true;
                continue;
            }
            "first line" | "header" => Position::First,
            "last line" | "footer" => Position::Last,
            "required line" | "exit" => Position::Any,
            _ => continue,
        };
        if value.len() <= 256
            && let Some(options) = literal_options(value.trim())
        {
            result.rules.push((index + 1, position, options));
            if result.rules.len() == 16 {
                break;
            }
        }
    }
    result
}

// Bind the suffix to an explicit output token, never to another file on the same line.
fn single_newline_output(line: &str) -> Option<&str> {
    static OUTPUT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)(?:^|[.!?;]\s+)(?:please\s+)?(?:write|save|create|export|generate)\s+",
            r"(?:[^.!?;]{1,256}?\s+(?:to|in|as|into)\s+)?",
            r#"[`'"]?([^\s,`'"]+\.[a-z0-9]+)[`'"]?,?\s+"#,
            r"(?:followed by|ending with|with)\s+(?:a single|exactly one|one)\s+",
            r"(?:trailing |final )?newline(?:[.!?;]|$)"
        ))
        .expect("valid output newline constraint")
    });
    Some(OUTPUT.captures(line)?.get(1)?.as_str())
}

/// Refer to a delivery by request line, never by copying untrusted text into a notice.
pub(in crate::agent) fn output_line(request: &str) -> Option<usize> {
    criteria(request).output
}

/// Reference the admitted request by line, not by replaying its contents as guidance.
pub(in crate::agent) fn artifact_plan(request: &str, method: Option<&str>) -> Option<String> {
    let criteria = criteria(request);
    let output = criteria.output?;
    if let Some(method) = method {
        return Some(format!(
            "Save and check the output at request line {output} together: {method}. Inspect unknown inputs first. Once inputs are known, combine setup, creation and verification in one fail-fast operation where safe. Reread the saved result; assert source-derived values, valid variations and isolated near misses. After required checks pass, report the result briefly unless asked for detail."
        ));
    }
    let constraints = criteria.constraints;
    let literals: Vec<_> = criteria.rules.iter().map(|rule| rule.0).collect();
    Some(format!(
        "Artifact check plan: output candidate at request line {output}; constraint hints {constraints:?}, literal rules {literals:?}. Before writing, derive expected results independently from the full request. Build one small executable check: run the intended consumer on the saved file with a valid case and a one-condition near miss together where applicable. Assert exact type, order and values; fail nonzero with AssertionError: input, expected, actual. Correct the first mismatch and rerun unchanged. Once required checks pass on current inputs, finish without redundant probes."
    ))
}

/// Advisory only: the request may name inputs as well as outputs. Never expose file
/// contents or repeat potentially sensitive instructions in completion notices.
pub(in crate::agent) fn request_review(
    workspace: &crate::tools::Workspace,
    request: &str,
    unattended: bool,
) -> Option<String> {
    let Criteria {
        rules,
        checklist,
        single_newline,
        ..
    } = criteria(request);
    let review = "Compare the saved result with each requirement in the original request, not your paraphrase. Check exact alternatives and punctuation separately from runtime behavior. Fix mismatches and rerun checks, or disclose what remains unverified.";
    let fallback = || (unattended && checklist).then(|| review.to_owned());
    if let Some((number, path)) = single_newline
        && let Some(text) = workspace.verification_text(std::path::Path::new(path))
        && !text
            .strip_suffix("\r\n")
            .or_else(|| text.strip_suffix('\n'))
            .is_some_and(|body| !body.ends_with(['\r', '\n']))
    {
        return Some(format!(
            "The saved output at request line {number} does not end with exactly one newline. Check the final bytes (a literal backslash and n is not a newline). {review}"
        ));
    }
    if rules.is_empty() {
        return fallback();
    }
    let texts: Vec<_> = super::targets::requested_paths(workspace, request)
        .into_iter()
        .filter_map(|target| workspace.verification_text(std::path::Path::new(&target.path)))
        .collect();
    if texts.is_empty() {
        return fallback();
    }
    let mut gaps = Vec::new();
    for (number, position, options) in rules {
        let found = texts.iter().any(|text| {
            let mut lines = text.lines();
            match position {
                Position::First => lines.next().is_some_and(|s| options.contains(&s)),
                Position::Last => lines.next_back().is_some_and(|s| options.contains(&s)),
                Position::Any => lines.any(|s| options.contains(&s)),
            }
        });
        if !found {
            gaps.push(number.to_string());
        }
    }
    if gaps.is_empty() {
        return fallback();
    }
    Some(format!(
        "No inspected file matched the literal line constraint(s) at request line(s) {}. {review}",
        gaps.join(", ")
    ))
}

enum Position {
    First,
    Last,
    Any,
}

/// Only quoted literals or compact tokens, not descriptions or example sentences.
fn literal_options(value: &str) -> Option<Vec<&str>> {
    value
        .split(" or ")
        .map(|part| {
            let part = part.trim();
            if let Some(quote @ ('`' | '\'' | '"')) = part.chars().next() {
                let literal = part.strip_prefix(quote)?.strip_suffix(quote)?;
                return (!literal.contains(quote) && !literal.is_empty()).then_some(literal);
            }
            (!part.is_empty() && !part.contains(char::is_whitespace) && !part.ends_with('.'))
                .then_some(part)
        })
        .collect()
}

#[cfg(test)]
mod tests;
