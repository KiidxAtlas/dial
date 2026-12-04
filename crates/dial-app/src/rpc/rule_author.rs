//! `rule_author`: the native RPC counterpart to `/rule <complaint>`. `draft` runs the same
//! ephemeral, tool-free authoring turns as the terminal command without appending to the
//! conversation. It returns the exact rule file for review; `save` writes only that reviewed
//! draft, once, to the chosen project or user rules directory. Drafts are bound to the session
//! and RPC connection.
use super::{ErrorCode, coded};
use crate::agent::Agent;
use crate::agent::modes::rule_author::{Candidate, Evaluation, MAX_ATTEMPTS, build_prompt};
use anyhow::Result;
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub(crate) const METHOD: &str = "rule_author";
const TTL: Duration = Duration::from_secs(600);
pub(crate) const MAX_TEXT: usize = 4096;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Draft {
        session_id: String,
        complaint: String,
        #[serde(default)]
        amend: Option<Amend>,
    },
    Save {
        session_id: String,
        token: String,
        scope: Scope,
        #[serde(default)]
        overwrite: bool,
        confirm: bool,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Amend {
    token: String,
    text: String,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Scope {
    Project,
    Global,
}

struct Pending {
    session: String,
    epoch: String,
    generation: u64,
    expires: Instant,
    token: String,
    complaint: String,
    candidate: Candidate,
}

#[derive(Default)]
pub(super) struct Review(Option<Pending>);

impl Review {
    pub(super) fn run(&mut self, agent: &mut Agent<'_>, request: &Value) -> Result<Value> {
        let (Some(epoch), Some(generation)) = (
            request["_rule_epoch"].as_str(),
            request["_rule_generation"].as_u64(),
        ) else {
            return Err(coded(
                ErrorCode::Refused,
                "Rule review requires a local controller lease",
            ));
        };
        let action: Action = serde_json::from_value(request["params"].clone()).map_err(|_| {
            coded(
                ErrorCode::InvalidParams,
                "Expected a rule draft or a confirmed save of a reviewed draft",
            )
        })?;
        let session = match &action {
            Action::Draft { session_id, .. } | Action::Save { session_id, .. } => {
                session_id.clone()
            }
        };
        if session != agent.session().id() {
            return Err(coded(
                ErrorCode::Conflict,
                "session_id is not the active session",
            ));
        }
        if agent.maintenance_has_live_work() {
            return Err(coded(ErrorCode::Busy, "author a stream rule between turns"));
        }
        let live = |pending: &Pending, token: &str| {
            pending.session == session
                && pending.epoch == epoch
                && pending.generation == generation
                && pending.expires > Instant::now()
                && pending.token == token
        };
        match action {
            Action::Draft {
                complaint, amend, ..
            } => {
                let complaint = complaint.trim().to_owned();
                if complaint.is_empty() || complaint.len() > MAX_TEXT {
                    return Err(coded(
                        ErrorCode::InvalidParams,
                        "complaint must contain 1..=4096 bytes",
                    ));
                }
                let (mut feedback, previous) = match amend {
                    Some(amend) => {
                        let text = amend.text.trim();
                        if text.is_empty() || text.len() > MAX_TEXT {
                            return Err(coded(
                                ErrorCode::InvalidParams,
                                "amendment must contain 1..=4096 bytes",
                            ));
                        }
                        let pending = self
                            .0
                            .take()
                            .filter(|pending| {
                                live(pending, &amend.token) && pending.complaint == complaint
                            })
                            .ok_or_else(stale)?;
                        (
                            format!("User requested this amendment before saving:\n{text}\n"),
                            Some(pending.candidate.json),
                        )
                    }
                    None => (String::new(), None),
                };
                self.0 = None;
                let mut matched = None;
                let mut unmatched = None;
                for attempt in 1..=MAX_ATTEMPTS {
                    let prompt = build_prompt(&complaint, &feedback, previous.as_deref());
                    let reply = agent
                        .rule_generate(&prompt)
                        .map_err(|error| coded(ErrorCode::Failed, format!("{error:#}")))?;
                    match agent.rule_evaluate(&reply) {
                        Evaluation::Invalid(reason) => {
                            feedback.push_str(&format!(
                                "Attempt {attempt} failed: invalid rule ({reason})\n"
                            ));
                        }
                        Evaluation::Unmatched(candidate) => {
                            feedback.push_str(&format!(
                                "Attempt {attempt} failed validation: the candidate did not match any assistant output in this conversation.\nFailed candidate:\n{}\n",
                                candidate.json
                            ));
                            unmatched = Some(candidate);
                        }
                        Evaluation::Matched(candidate) => {
                            matched = Some(candidate);
                            break;
                        }
                    }
                }
                let is_match = matched.is_some();
                let Some(candidate) = matched.or(unmatched) else {
                    return Ok(json!({
                        "session_id": session,
                        "drafted": false,
                        "reason": "The model did not return a valid stream rule.",
                    }));
                };
                let target = |global: bool| {
                    agent.rule_target(&candidate.name, global).ok().map(
                        |path| json!({"path": path.display().to_string(), "exists": path.exists()}),
                    )
                };
                let (project, global) = (target(false), target(true));
                let mut nonce = [0; 16];
                SystemRandom::new()
                    .fill(&mut nonce)
                    .map_err(|_| coded(ErrorCode::Failed, "Rule review randomness unavailable"))?;
                let token = dial_core::hex(&nonce);
                let reply = json!({
                    "session_id": session,
                    "drafted": true,
                    "token": token,
                    "name": candidate.name,
                    "markdown": candidate.markdown(),
                    "matched": is_match,
                    "project": project,
                    "global": global,
                });
                self.0 = Some(Pending {
                    session,
                    epoch: epoch.to_owned(),
                    generation,
                    expires: Instant::now() + TTL,
                    token,
                    complaint,
                    candidate,
                });
                Ok(reply)
            }
            Action::Save {
                token,
                scope,
                overwrite,
                confirm,
                ..
            } => {
                if !confirm {
                    return Err(coded(
                        ErrorCode::Refused,
                        "explicit confirmation is required to save a stream rule",
                    ));
                }
                if !self.0.as_ref().is_some_and(|pending| live(pending, &token)) {
                    return Err(stale());
                }
                let global = matches!(scope, Scope::Global);
                let pending = self.0.as_ref().expect("checked draft");
                let path = agent
                    .rule_target(&pending.candidate.name, global)
                    .map_err(|error| coded(ErrorCode::Refused, format!("{error:#}")))?;
                if path.exists() && !overwrite {
                    // The draft stays reviewable so the controller can confirm an overwrite.
                    return Err(coded(
                        ErrorCode::Conflict,
                        format!("{} already exists; review an overwrite", path.display()),
                    ));
                }
                let pending = self.0.take().expect("checked draft");
                let saved = agent
                    .rule_save(&pending.candidate, global, overwrite)
                    .map_err(|error| coded(ErrorCode::Failed, format!("{error:#}")))?;
                Ok(json!({
                    "session_id": session,
                    "saved": true,
                    "name": pending.candidate.name,
                    "path": saved.path.display().to_string(),
                    "active": saved.active,
                }))
            }
        }
    }
}

fn stale() -> anyhow::Error {
    coded(
        ErrorCode::Conflict,
        "This rule draft is no longer current; run /rule again to review a fresh draft.",
    )
}
