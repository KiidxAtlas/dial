//! Controller access to the session's background process registry and the separate durable-job namespace.
use super::coded;
use crate::tools::integrations::ext::Tool;
use anyhow::Result;
use dial_protocol::ErrorCode;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub(in crate::rpc) fn handle(
    background: Option<&Arc<dyn Tool>>,
    method: &str,
    params: &Value,
    layout: &crate::config::paths::Layout,
) -> Result<Value> {
    let unavailable = || {
        coded(
            ErrorCode::NotFound,
            "background job control is unavailable in this session",
        )
    };
    match method {
        "list_jobs" => {
            let mut result = if let Some(background) = background {
                list(background.as_ref(), params["output"] == true)
            } else if params["include_persistent"] == true {
                json!({"jobs": []})
            } else {
                return Err(unavailable());
            };
            // Separate arrays keep older name-only stop controls scoped to session jobs.
            if params["include_persistent"] == true {
                match crate::tools::exec::background::durable::discover(
                    &layout.user_dir,
                    &layout.project_root,
                ) {
                    Ok(rows) => result["persistent_jobs"] = json!(rows),
                    Err(error) => result["persistent_error"] = json!(error.to_string()),
                }
            }
            Ok(result)
        }
        "stop_job" => {
            let name = params["name"]
                .as_str()
                .filter(|name| !name.is_empty())
                .ok_or_else(|| coded(ErrorCode::InvalidParams, "stop_job requires params.name"))?;
            let background = background.ok_or_else(unavailable)?;
            let stopped = if let Some(instance) = params.get("instance") {
                let instance = instance
                    .as_str()
                    .and_then(|id| id.parse::<u64>().ok())
                    .filter(|&id| id > 0)
                    .ok_or_else(|| coded(ErrorCode::InvalidParams, "invalid job instance"))?;
                background.kill_reviewed_job(name, instance)
            } else if params.get("session_id").is_none() {
                background.kill_job(name)
            } else {
                return Err(coded(
                    ErrorCode::InvalidParams,
                    "reviewed job stop requires an instance",
                ));
            }
            .map_err(|error| coded(ErrorCode::NotFound, error))?;
            Ok(json!({"name": name, "stopped": stopped}))
        }
        _ => Err(super::unknown_method()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PersistentLog {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PersistentStop {
    name: String,
    pin: String,
    confirm: bool,
}

pub(in crate::rpc) fn persistent(
    method: &str,
    params: &Value,
    layout: &crate::config::paths::Layout,
) -> Result<Value> {
    use crate::tools::exec::background::durable;
    match method {
        "persistent_job_log" => {
            let args = PersistentLog::deserialize(params)
                .ok()
                .filter(|args| durable::valid_name(&args.name))
                .ok_or_else(|| {
                    coded(
                        ErrorCode::InvalidParams,
                        "expected an exact durable job name",
                    )
                })?;
            let log = durable::log(&layout.user_dir, &layout.project_root, &args.name)
                .map_err(|error| coded(ErrorCode::Refused, format!("{error:#}")))?;
            Ok(
                json!({"name":args.name,"text":log.text,"final_observation":log.final_observation,"is_error":log.is_error}),
            )
        }
        "stop_persistent_job" => {
            let args = PersistentStop::deserialize(params)
                .ok()
                .filter(|args| durable::valid_name(&args.name) && durable::valid_pin(&args.pin))
                .ok_or_else(|| {
                    coded(
                        ErrorCode::InvalidParams,
                        "expected exact durable job name, listed pin and confirm",
                    )
                })?;
            if !args.confirm {
                return Err(coded(
                    ErrorCode::Refused,
                    "confirm stopping this exact durable job",
                ));
            }
            let stop_requested = durable::stop(
                &layout.user_dir,
                &layout.project_root,
                &args.name,
                &args.pin,
            )
            .map_err(|error| coded(ErrorCode::Refused, format!("{error:#}")))?;
            Ok(json!({"name":args.name,"stop_requested":stop_requested}))
        }
        _ => Err(super::unknown_method()),
    }
}

/// Output a `list_jobs` row carries with `output:true`: the private watch pane's newest
/// [`JOB_LINES`](crate::cli::watch::state::JOB_LINES) rows, each and in total further bounded so a
/// dashboard poll stays small.
const OUTPUT_LINES: usize = crate::cli::watch::state::JOB_LINES;
const OUTPUT_LINE_BYTES: usize = 2 * 1024;
const OUTPUT_BYTES: usize = 64 * 1024;

fn list(background: &dyn Tool, output: bool) -> Value {
    let jobs: Vec<Value> = background
        .jobs_view(None)
        .map(|view| view.jobs)
        .unwrap_or_default()
        .into_iter()
        .map(|job| {
            let mut row = json!({
                "name": job.name,
                "instance": job.instance.to_string(),
                "command": job.command,
                "status": job.status,
                "running": job.running,
                "stop_requested": job.stop_requested,
                "terminal": job.terminal,
                "elapsed_secs": job.elapsed_secs,
            });
            if let Some(activity) = job.activity {
                row["activity"] = json!(activity);
            }
            if let Some(typical) = job.typical_secs {
                row["typical_secs"] = json!(typical);
            }
            if output {
                // A read-only peek at the newest rows; it never consumes the job's output.
                let screen = background
                    .jobs_view(Some(&job.name))
                    .map(|view| view.screen)
                    .unwrap_or_default();
                row["output"] = json!(output_tail(&screen));
            }
            row
        })
        .collect();
    json!({"jobs": jobs})
}

fn output_tail(lines: &[String]) -> Vec<String> {
    let mut end = lines.len();
    while end > 0 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    let mut total = 0;
    let mut tail: Vec<String> = lines[end.saturating_sub(OUTPUT_LINES)..end]
        .iter()
        .rev()
        .map(|line| dial_core::text::truncate_bytes_with(line, OUTPUT_LINE_BYTES, "…"))
        .take_while(|line| {
            total += line.len();
            total <= OUTPUT_BYTES
        })
        .collect();
    tail.reverse();
    tail
}

#[cfg(test)]
mod output_tests;
