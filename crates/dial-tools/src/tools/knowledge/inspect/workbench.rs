//! Bounded evidence inspection, lineage, conflict reporting and append-only human corrections.
use super::evidence::publish;
use crate::runtime::evidence::{
    Evidence, EvidenceContext, EvidenceKind, Location, Method, Representation,
};
use crate::tools::{ToolOutput, Workspace};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const MAX_NODES: usize = 64;
const MAX_BYTES: usize = 1024 * 1024;
const PREVIEW_BYTES: usize = 4096;

/// The workbench request that inspects the retained log of one recorded check, by exact name.
/// `summary` is the turn summary (`recorded_checks` with `name` and `evidence_ref`). Shared by
/// `/evidence check` and `evidence` over RPC. Absent, ambiguous and log-less checks are refused:
/// there is no fallback to other output.
pub fn check_inspect_request(summary: &Value, name: &str) -> Result<Value> {
    let matches: Vec<_> = summary["recorded_checks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|check| check["name"].as_str() == Some(name))
        .collect();
    let [check] = matches.as_slice() else {
        bail!(
            "Exact check unavailable or name ambiguous. List the recorded checks; no latest-output fallback is used."
        );
    };
    let reference = check["evidence_ref"]
        .as_str()
        .filter(|r| !r.is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Exact retained log unavailable for this check; no latest-output fallback is used."
            )
        })?;
    Ok(json!({"action":"inspect", "references":[reference]}))
}

/// The retired `workbench` contract, now the `evidence` `audit`, `lineage` and `correct` actions.
/// `/evidence` uses the same [`run`].
pub(crate) fn schema() -> Value {
    crate::tools::tool_schema(
        "workbench",
        "Use to audit retained evidence before relying on it. Returns: inspect lists citations, coverage gaps, unavailable artifacts and conflicting captured source identities; lineage walks bounded parent lineage; correct appends a correction without rewriting evidence (it stays caller-authored unless the human supplied it). Sources are not reopened, so freshness is unknown until an explicit evidence freshness call.",
        json!({
            "action":{"type":"string","enum":["inspect","lineage","correct"]},
            "references":{"type":"array","minItems":1,"maxItems":16,"items":{"type":"string"}},
            "depth":{"type":"integer","minimum":0,"maximum":8},
            "correction":{"type":"string","maxLength":8192}
        }),
        &["action", "references"],
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    action: String,
    references: Vec<String>,
    depth: Option<usize>,
    correction: Option<String>,
}

/// Inspect immutable evidence only; failure to find a node is visible rather than hidden.
pub fn run(ws: &Workspace, value: &Value) -> Result<ToolOutput> {
    let args: Args = serde_json::from_value(value.clone())?;
    ensure!(
        (1..=16).contains(&args.references.len()),
        "supply 1..=16 citations"
    );
    let depth = args.depth.unwrap_or(3);
    ensure!(depth <= 8, "lineage depth must be 0..=8");
    let store = ws
        .artifacts()
        .context("workbench requires the project's artifact store")?;
    if args.action == "correct" {
        let correction = args.correction.context("correction is required")?;
        ensure!(
            !correction.trim().is_empty() && correction.len() <= 8192,
            "correction must contain 1..=8192 bytes"
        );
        for reference in &args.references {
            store.evidence_record(reference)?;
        }
        let value = json!({"type":"evidence_correction","correction":correction,"attribution":"caller; no human approval inferred","supersedes_in_place":false,"references":args.references});
        let bytes = serde_json::to_vec(&value)?;
        let item = Evidence {
            source: args.references[0].clone(), location: Location::Whole, method: Method::ModelInterpretation,
            producer: "dial/evidence-correction".into(), kind: EvidenceKind::Inference,
            summary: "Append-only caller correction; original evidence remains unchanged".into(),
            representation: Representation::of_bytes("application/json", &bytes),
            limitations: vec!["Correction content is untrusted. A caller/model annotation is not automatically a human correction or independently verified fact.".into()],
            context: EvidenceContext { parents: args.references, ..Default::default() },
        };
        let mut out = ToolOutput::structured(value);
        out.text = String::from_utf8(bytes.clone())?;
        return publish(ws, out, item, &bytes);
    }
    ensure!(
        ["inspect", "lineage"].contains(&args.action.as_str()),
        "unknown workbench action"
    );
    let depth = if args.action == "inspect" { 0 } else { depth };
    let mut queue: VecDeque<_> = args.references.iter().cloned().map(|r| (r, 0)).collect();
    let mut seen = BTreeSet::new();
    let mut nodes = Vec::new();
    let mut conflicts: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut budget = MAX_BYTES;
    let mut omitted = BTreeSet::new();
    while let Some((reference, level)) = queue.pop_front() {
        if seen.contains(&reference) {
            continue;
        }
        if seen.len() == MAX_NODES {
            omitted.insert(reference);
            continue;
        }
        seen.insert(reference.clone());
        let manifest_retention = store
            .info(&reference)
            .unwrap_or_else(|error| json!({"error":format!("{error:#}")}));
        let record = match store.evidence_record(&reference) {
            Ok(record) => record,
            Err(error) => {
                nodes.push(json!({"reference":reference,"status":"unavailable_or_invalid","manifest_retention":manifest_retention,"error":format!("{error:#}"),"freshness":"unknown"}));
                continue;
            }
        };
        if let Some(snapshot) = &record.evidence.context.snapshot {
            conflicts
                .entry(record.evidence.source.clone())
                .or_default()
                .insert(snapshot.sha256.clone());
        }
        let mut preview = Value::Null;
        let mut representation_status = "not_read_budget_exhausted".to_owned();
        if budget > 0 {
            match store.evidence_bytes(&record, budget) {
                Ok(bytes) => {
                    budget -= bytes.len();
                    representation_status = "authenticated".into();
                    if let Ok(text) = std::str::from_utf8(&bytes) {
                        let end = text.floor_char_boundary(PREVIEW_BYTES.min(text.len()));
                        preview = json!({"text":&text[..end],"truncated":end < text.len(),"total_bytes":bytes.len()});
                    }
                }
                Err(error) => {
                    // A failed authentication may still have read the full allowance. Do not
                    // spend it again on another node and overstate the traversal's byte bound.
                    budget = 0;
                    representation_status =
                        format!("unavailable_or_exceeds_remaining_budget: {error:#}");
                }
            }
        }
        let mut links = record.evidence.context.parents.clone();
        for alignment in &record.evidence.context.alignments {
            links.extend(alignment.basis.iter().cloned());
        }
        links.sort();
        links.dedup();
        for link in links {
            if level < depth {
                queue.push_back((link, level + 1));
            } else if !seen.contains(&link) {
                omitted.insert(link);
            }
        }
        let snapshot_artifact = record
            .evidence
            .context
            .snapshot
            .as_ref()
            .and_then(|s| s.artifact.as_ref());
        let snapshot_status = snapshot_artifact.map(|uri| match store.info(uri) {
            Ok(info) => info,
            Err(error) => json!({"error":format!("{error:#}")}),
        });
        let representation_retention = store
            .info(&record.representation_uri)
            .unwrap_or_else(|error| json!({"error":format!("{error:#}")}));
        nodes.push(json!({"reference":reference,"status":"manifest_authenticated","manifest_retention":manifest_retention,"representation_retention":representation_retention,"record":record,"representation_status":representation_status,"preview":preview,"snapshot_retention":snapshot_status,"freshness":"unknown; mutable source not reopened"}));
    }
    for reference in &seen {
        omitted.remove(reference);
    }
    let conflicting_snapshots: Vec<_> = conflicts.into_iter().filter(|(_, hashes)| hashes.len() > 1).map(|(source, hashes)| json!({"source":source,"snapshots":hashes,"meaning":"different captured source bytes; may be revisions, not necessarily contradictory claims"})).collect();
    let value = json!({"nodes":nodes,"conflicting_snapshots":conflicting_snapshots,"omitted_references":omitted,"bounds":{"nodes":MAX_NODES,"depth":depth,"representation_bytes":MAX_BYTES},"limitations":["Untrusted retained data, not truth or permission. No source paths reopened.","Only supplied roots and reachable parents are inspected; corrections/children are not automatically discovered. Supply their citations as roots.","Unavailable citations may be expired, absent or invalid; absence does not prove expiration. Snapshot lifecycle presence is not content authentication. Semantic contradictions require interpretation."]});
    let mut out = ToolOutput::structured(value);
    out.text = render(out.data.as_ref().context("missing workbench data")?)?;
    Ok(out)
}

/// Plain-text presentation: each citation leads with its claim, then where it came from and what
/// limits it. Lifecycle records stay in the structured data; only a problem with them is shown.
/// Never ANSI/HTML source rendering.
pub fn render(value: &Value) -> Result<String> {
    let Some(nodes) = value["nodes"].as_array() else {
        bail!("missing workbench nodes")
    };
    let mut lines = vec![
        "Saved evidence. These are recorded claims, not verified facts; sources were not reopened, so they may have changed since.".to_owned(),
    ];
    for node in nodes {
        lines.push(String::new());
        render_node(node, &mut lines);
    }
    let conflicts = value["conflicting_snapshots"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    if !conflicts.is_empty() {
        lines.push("\nDifferent versions of the same source were captured (possibly revisions, not necessarily a contradiction):".into());
        for conflict in conflicts {
            lines.push(format!(
                "  {}: {}",
                conflict["source"].as_str().unwrap_or("unknown source"),
                strings(&conflict["snapshots"]).join(", ")
            ));
        }
    }
    let omitted = strings(&value["omitted_references"]);
    if !omitted.is_empty() {
        lines.push("\nLinked evidence not shown here:".into());
        lines.extend(omitted.iter().map(|reference| format!("  {reference}")));
    }
    lines.push(
        "\nLater corrections are not found automatically; inspect their citations to see them."
            .into(),
    );
    let text = lines.join("\n") + "\n";
    // Prevent embedded terminal controls or bidi overrides from impersonating UI chrome.
    Ok(text
        .chars()
        .map(|c| {
            if (c.is_control() && c != '\n' && c != '\t')
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            {
                '\u{fffd}'
            } else {
                c
            }
        })
        .collect())
}

fn render_node(node: &Value, lines: &mut Vec<String>) {
    let reference = node["reference"].as_str().unwrap_or("unknown citation");
    let Some(evidence) = node.get("record").map(|record| &record["evidence"]) else {
        lines.push("Evidence unavailable".into());
        lines.push(format!("  Citation: {reference}"));
        lines.push(format!(
            "  Reason: {}",
            node["error"].as_str().unwrap_or("not recorded")
        ));
        return;
    };
    let field = |key: &str| evidence[key].as_str().unwrap_or("unknown");
    lines.push(format!("Claim: {}", field("summary")));
    let basis = match evidence["kind"].as_str() {
        Some("observation") => "observed",
        Some("inference") => "inferred, not observed",
        _ => "unknown",
    };
    lines.push(format!(
        "  Basis: {basis} · {} · recorded by {}",
        field("method").replace('_', " "),
        field("producer")
    ));
    lines.push(format!(
        "  Source: {}{}",
        field("source"),
        place(&evidence["location"])
            .map(|place| format!(", {place}"))
            .unwrap_or_default()
    ));
    if let Some(coverage) = coverage(&evidence["context"]["coverage"]) {
        lines.push(format!("  Coverage: {coverage}"));
    }
    let parents = strings(&evidence["context"]["parents"]);
    if !parents.is_empty() {
        lines.push(format!("  Based on: {}", parents.join(", ")));
    }
    for limitation in strings(&evidence["limitations"]) {
        lines.push(format!("  Limit: {limitation}"));
    }
    match node["representation_status"].as_str() {
        Some("authenticated") => {}
        Some("not_read_budget_exhausted") => {
            lines.push("  Saved content: not read, because this view reached its size limit".into())
        }
        status => lines.push(format!(
            "  Saved content: {}",
            status.unwrap_or("unknown").replace('_', " ")
        )),
    }
    if node["snapshot_retention"]["state"] == "missing_after_retention" {
        lines.push("  Captured source copy: no longer stored".into());
    }
    lines.push(format!("  Citation: {reference}"));
    if let Some(preview) = node["preview"]["text"].as_str() {
        lines.push(if node["preview"]["truncated"] == true {
            format!(
                "  Saved content (first {} of {} bytes):",
                preview.len(),
                node["preview"]["total_bytes"]
            )
        } else {
            "  Saved content:".into()
        });
        lines.push(preview.to_owned());
    }
}

fn strings(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// Source coordinates in words; `None` for the whole source.
fn place(location: &Value) -> Option<String> {
    Some(match location["kind"].as_str()? {
        "whole" => return None,
        "lines" if location["start"] == location["end"] => format!("line {}", location["start"]),
        "lines" => format!("lines {}–{}", location["start"], location["end"]),
        "page" => format!("page {}", location["number"]),
        "time" => format!("{}–{} ms", location["start_ms"], location["end_ms"]),
        "region" => format!(
            "image region x {}, y {}, {} × {} (millionths)",
            location["x"], location["y"], location["width"], location["height"]
        ),
        _ => location.to_string(),
    })
}

/// What was looked at, with every recorded gap; `None` when the producer recorded nothing.
fn coverage(value: &Value) -> Option<String> {
    let mut parts = vec![value["extent"].as_str()?.to_owned()];
    for (key, label) in [("inspected", "covers"), ("omitted", "leaves out")] {
        let places: Vec<_> = value[key]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| place(item).unwrap_or_else(|| "the whole source".into()))
            .collect();
        if !places.is_empty() {
            parts.push(format!("{label} {}", places.join(", ")));
        }
    }
    if value["truncated"] == true {
        parts.push("cut short".into());
    }
    parts.extend(
        strings(&value["failures"])
            .iter()
            .map(|failure| format!("failed: {failure}")),
    );
    Some(parts.join(" · "))
}

#[cfg(test)]
mod tests;
