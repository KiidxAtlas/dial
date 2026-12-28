//! Security scans over plain RPC. The operations and stored scans are those of `/security`
//! (`crate::security::ops`). Reading reports and recording a decision run off the agent; a scan
//! runs reviewer tasks on it.
use super::super::{coded, decode_params, decode_params_or_empty};
use crate::agent::Agent;
use crate::config::types::Config;
use crate::security::{contracts::Disposition, ops};
use anyhow::Result;
use dial_protocol::ErrorCode;
use serde::Deserialize;
use serde_json::{Value, json};

fn refused(error: anyhow::Error) -> anyhow::Error {
    coded(ErrorCode::Refused, format!("{error:#}"))
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Report {
    scan: Option<String>,
}

/// `security_report`: stored scans newest first, or one scan's findings and coverage gaps.
pub(in crate::rpc) fn report(config: &Config, params: &Value) -> Result<Value> {
    let args: Report = decode_params_or_empty(params)?;
    let env = ops::Env::from_config(config);
    match args.scan {
        None => Ok(json!({"scans": ops::scan_list(&env).map_err(refused)?})),
        Some(id) => ops::scan_report(&env, &id).map_err(refused),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decide {
    scan: String,
    finding: String,
    status: String,
}

/// `security_disposition`: records what was decided about one finding; no file changes.
pub(in crate::rpc) fn disposition(config: &Config, params: &Value) -> Result<Value> {
    let args: Decide = decode_params(params)?;
    if Disposition::parse(&args.status).is_none() {
        return Err(coded(
            ErrorCode::InvalidParams,
            "status must be open, false_positive, accepted_risk, fixed or wont_fix",
        ));
    }
    let env = ops::Env::from_config(config);
    let request = json!({"scan": args.scan, "finding": args.finding, "status": args.status});
    ops::run(&env, "disposition", &request, None).map_err(refused)?;
    ops::scan_report(&env, &args.scan).map_err(refused)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scan {
    /// Compare HEAD with this revision; the whole repository when absent.
    base: Option<String>,
    #[serde(default)]
    include: Vec<String>,
    confirm: bool,
}

/// The operation arguments of one `security_scan` request.
pub(in crate::rpc) fn scan_args(params: &Value) -> Result<Value> {
    let args: Scan = decode_params(params)?;
    if !args.confirm {
        return Err(coded(
            ErrorCode::Refused,
            "security_scan runs paid model work; it needs confirm: true",
        ));
    }
    Ok(match args.base.as_deref().map(str::trim) {
        Some("") => return Err(coded(ErrorCode::InvalidParams, "base must not be blank")),
        Some(base) => {
            json!({"target": "ref_diff", "base": base, "head": "HEAD", "include": args.include})
        }
        None if args.include.is_empty() => json!({"target": "repository"}),
        None => json!({"target": "scoped_path", "include": args.include}),
    })
}

/// `security_scan`: runs a scan to its end and returns its report. A cancelled scan returns its
/// report too, with status `cancelled`.
pub(in crate::rpc) fn scan(config: &Config, agent: &mut Agent<'_>, args: &Value) -> Result<Value> {
    let env = ops::Env::from_config(config);
    let mut reviewer = crate::app::AgentReviewer::new(agent);
    let run = ops::run_scan(&env, args, &mut reviewer).map_err(refused)?;
    ops::scan_report(&env, &run.scan.id).map_err(refused)
}

#[cfg(test)]
mod tests;
