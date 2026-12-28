//! Read-only knowledge projections for native RPC. Do not forward arbitrary arguments to
//! terminal command handlers: some can launch servers or write data.
use super::coded;
use crate::agent::Agent;
use crate::config::{paths::Layout, types::Config};
use crate::storage::{experience::Experience, redact::redact_text};
use crate::tools::knowledge::{codebase::Codebase, history};
use anyhow::Result;
use dial_protocol::ErrorCode;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, VecDeque},
    sync::atomic::AtomicBool,
};

const MAX_ARGUMENT: usize = 1000;
const MAX_REPLY_TEXT: usize = 64 * 1024;
const MAX_CITATIONS: usize = 16;
const MAX_LINEAGE_NODES: usize = 32;
const MAX_LINEAGE_EDGES: usize = 64;
const MAX_LINEAGE_DEPTH: usize = 3;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Report {
    Stats {
        #[serde(default)]
        range: String,
    },
    History {
        #[serde(default)]
        args: String,
    },
    Understanding {
        #[serde(default)]
        query: String,
    },
    Experience {},
    Changelog {
        #[serde(default)]
        args: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionRead {
    session_id: String,
    view: SessionView,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum SessionView {
    Memory {
        #[serde(default)]
        query: String,
    },
    Trace {},
    Ledger {},
    Inspect {
        reference: String,
    },
    Lineage {
        references: Vec<String>,
    },
}

fn request<T: DeserializeOwned>(params: &Value) -> Result<T> {
    serde_json::from_value(params.clone())
        .map_err(|_| coded(ErrorCode::InvalidParams, "Invalid knowledge read arguments"))
}

fn argument(text: &str) -> Result<&str> {
    if text.len() > MAX_ARGUMENT || text.chars().any(char::is_control) {
        return Err(coded(
            ErrorCode::InvalidParams,
            "Knowledge query exceeds the input budget or contains control characters",
        ));
    }
    Ok(text.trim())
}

fn unavailable(_: anyhow::Error) -> anyhow::Error {
    // Filesystem/SQLite errors may include private paths and record contents.
    coded(
        ErrorCode::Failed,
        "Saved report unavailable; this view did not create or refresh it",
    )
}

fn bounded_text(text: &str) -> String {
    let mut safe: String = redact_text(text)
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect();
    if safe.len() > MAX_REPLY_TEXT {
        safe.truncate(safe.floor_char_boundary(MAX_REPLY_TEXT));
        safe.push_str("\n[Shared report truncated]");
    }
    safe
}

pub(in crate::rpc) fn report(layout: &Layout, config: &Config, params: &Value) -> Result<Value> {
    let text = match request(params)? {
        Report::Stats { range } => {
            let range = argument(&range)?;
            let totals = crate::stats::ReportRange::parse(range)
                .map_err(|_| {
                    coded(
                        ErrorCode::InvalidParams,
                        "Expected a statistics range such as 7d",
                    )
                })?
                .cached_project_totals(layout)
                .map_err(unavailable)?;
            format!(
                "Cached runtime totals for this project (no transcript sync)\nRequests: {} · errors: {} · complete usage: {}\nInput: {} · output: {} · cache read: {} · cache write: {} · reasoning: {}\nPriced request cost: ${:.4} ({} priced; {} subscription)",
                totals.requests,
                totals.errors,
                totals.reported,
                totals.input,
                totals.output,
                totals.cache_read,
                totals.cache_write,
                totals.reasoning,
                totals.cost_usd,
                totals.priced_requests,
                totals.subscription_requests
            )
        }
        Report::History { args } => {
            if !(config.codebase.enabled && config.codebase.history) {
                return Err(coded(
                    ErrorCode::Refused,
                    "Code history is disabled for this project",
                ));
            }
            let query = history::parse_request(argument(&args)?).map_err(|_| {
                coded(
                    ErrorCode::InvalidParams,
                    "Use /code-history [query] or /code-history show <id>",
                )
            })?;
            if query == history::Request::Clear {
                return Err(coded(
                    ErrorCode::Refused,
                    "Shared code history cannot clear stored diffs",
                ));
            }
            let store = history::ChangeHistory::open_read_only(layout).map_err(unavailable)?;
            match query {
                history::Request::Search {
                    query,
                    path,
                    branch,
                } => history::render_list(
                    &store
                        .search(&query, path.as_deref(), branch.as_deref(), 30)
                        .map_err(unavailable)?,
                ),
                history::Request::Show(id) => {
                    let (version, diff) =
                        store.show(id).map_err(unavailable)?.ok_or_else(|| {
                            coded(
                                ErrorCode::NotFound,
                                "Recorded version not found in this project",
                            )
                        })?;
                    history::render_version(&version, &diff)
                }
                history::Request::Clear => unreachable!("refused before opening history"),
            }
        }
        Report::Understanding { query } => {
            let query = argument(&query)?;
            if matches!(query.split_whitespace().next(), Some("clear" | "build")) {
                return Err(coded(
                    ErrorCode::Refused,
                    "Shared understanding only inspects saved records",
                ));
            }
            let result = Codebase::open_read_only(layout)
                .and_then(|store| store.understanding(query, &AtomicBool::new(false)))
                .map_err(unavailable)?;
            crate::tools::knowledge::codebase::render_understanding(&result, 40)
        }
        Report::Experience {} => Experience::open_read_only(layout)
            .and_then(|store| store.inspect())
            .map(|report| crate::storage::experience::render(&report))
            .map_err(unavailable)?,
        Report::Changelog { args } => {
            let args = argument(&args)?;
            crate::changelog::parse_view(args)
                .map_err(|usage| coded(ErrorCode::InvalidParams, usage))?;
            crate::changelog::render(args)
        }
    };
    Ok(json!({"text":bounded_text(&text)}))
}

pub(in crate::rpc) fn session(agent: &Agent<'_>, params: &Value) -> Result<Value> {
    let query: SessionRead = request(params)?;
    let session = agent.session();
    if query.session_id != session.id() {
        return Err(coded(
            ErrorCode::NotFound,
            "Knowledge view requires the active session",
        ));
    }
    let text = match query.view {
        SessionView::Memory { query } => {
            let query = argument(&query)?;
            let view = agent.project_memory_view(query).map_err(|_| {
                coded(
                    ErrorCode::Refused,
                    "Project memory is unavailable or denied by recall policy",
                )
            })?;
            if view["available"] != true {
                "Saved project facts are off for this project; global and model-backed memory are not read here.".to_owned()
            } else {
                let mut text =
                    String::from("Saved project facts (unverified; global memory not included)\n");
                if let Some(facts) = view["facts"].as_array() {
                    if facts.is_empty() {
                        text.push_str("No matching facts.\n");
                    }
                    for fact in facts.iter().filter_map(Value::as_str) {
                        text.push_str("\n· ");
                        text.push_str(fact);
                    }
                }
                if view["truncated"] == true {
                    text.push_str("\n[More project facts available; narrow the query]");
                }
                text
            }
        }
        SessionView::Trace {} => match session.latest_run() {
            Some(run) => {
                let status = match run.terminal {
                    Some(end) => format!(
                        "{} · effects unknown: {} · step limit: {}",
                        end.outcome.label(),
                        end.effects_unknown,
                        end.step_limit
                    ),
                    None => "no recorded ending; outcome and effects unknown".into(),
                };
                format!(
                    "Latest run for this session: {}\n{status}\nNo dashboard or raw transcript was opened.",
                    run.run_id
                )
            }
            None => "No recorded run for this session. No dashboard was opened.".into(),
        },
        SessionView::Ledger {} => {
            let control = session.control_state();
            let ledger = &control["investigation_ledger"];
            let count = |key| ledger[key].as_array().map_or(0, Vec::len);
            format!(
                "Investigation notes for this session\n{} observations · {} hypotheses\nCounts only; a hypothesis is not a verified result.",
                count("observations"),
                count("hypotheses")
            )
        }
        SessionView::Inspect { reference } => citations(agent, vec![reference], 0)?,
        SessionView::Lineage { references } => citations(agent, references, MAX_LINEAGE_DEPTH)?,
    };
    Ok(json!({"session_id": session.id(), "text":bounded_text(&text)}))
}

fn citation(reference: &str) -> bool {
    reference.strip_prefix("artifact://").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn citations(agent: &Agent<'_>, references: Vec<String>, depth: usize) -> Result<String> {
    if !(1..=MAX_CITATIONS).contains(&references.len()) || references.iter().any(|r| !citation(r)) {
        return Err(coded(
            ErrorCode::InvalidParams,
            "Give 1 to 16 full artifact:// citations",
        ));
    }
    let store = agent.workspace().artifacts().ok_or_else(|| {
        coded(
            ErrorCode::NotFound,
            "This project has no saved evidence store",
        )
    })?;
    let mut text = String::from(
        "Where saved evidence came from. Its content and original sources were not opened, so they may have changed since.\n",
    );
    let mut queue: VecDeque<_> = references.into_iter().map(|r| (r, 0)).collect();
    let mut seen = BTreeSet::new();
    let mut truncated = false;
    let mut edges = 0;
    while let Some((reference, level)) = queue.pop_front() {
        if seen.contains(&reference) {
            continue;
        }
        if seen.len() >= MAX_LINEAGE_NODES {
            truncated = true;
            break;
        }
        seen.insert(reference.clone());
        match store.evidence_record(&reference) {
            Ok(record) => {
                let parents = &record.evidence.context.parents;
                let parent_count = parents.len();
                let basis = match parent_count {
                    0 => "no linked evidence".to_owned(),
                    1 => "based on 1 other record".to_owned(),
                    count => format!("based on {count} other records"),
                };
                text.push_str(&format!("\n{reference} · saved record intact · {basis}\n"));
                if level < depth {
                    for parent in parents.iter().filter(|r| citation(r)) {
                        if edges == MAX_LINEAGE_EDGES {
                            truncated = true;
                            break;
                        }
                        text.push_str(&format!("  based on {parent}\n"));
                        queue.push_back((parent.clone(), level + 1));
                        edges += 1;
                    }
                } else if depth > 0 {
                    truncated |= parent_count > 0;
                }
            }
            Err(_) => text.push_str(&format!(
                "\n{reference} · saved record missing or damaged\n"
            )),
        }
    }
    if truncated {
        text.push_str("\n[More sources exist than are shown here]");
    }
    Ok(text)
}

#[cfg(test)]
mod tests;
