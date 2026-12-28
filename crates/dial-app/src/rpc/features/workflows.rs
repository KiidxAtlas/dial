//! Working modes and side conversations through the same owners as the terminal.
use super::{coded, decode_params as parse};
use crate::agent::Agent;
use crate::agent::modes::btw::SideSnapshot;
use crate::agent::modes::goal::{Edit, PreparedEdit};
use crate::config::paths::Layout;
use crate::side::SideThreadState;
use anyhow::Result;
use dial_protocol::ErrorCode;
use serde::Deserialize;
use serde_json::{Value, json};
use std::num::NonZeroU64;

fn nonempty<'a>(text: &'a str, field: &str) -> Result<&'a str> {
    let text = text.trim();
    if text.is_empty() {
        return Err(coded(
            ErrorCode::InvalidParams,
            format!("{field} must not be empty"),
        ));
    }
    Ok(text)
}

pub(in crate::rpc) fn nonempty_param<'a>(params: &'a Value, field: &str) -> Result<&'a str> {
    nonempty(params[field].as_str().unwrap_or_default(), field)
}

fn tier_support(config: &crate::config::Config) -> Value {
    use crate::config::working_modes::{FLEX_PROVIDERS, PRIORITY_PROVIDERS, ULTRAFAST_PROVIDERS};
    let provider = config.selection().provider;
    json!({
        "provider": provider,
        "fast": PRIORITY_PROVIDERS.contains(&provider.as_str()),
        "ultra": ULTRAFAST_PROVIDERS.contains(&provider.as_str()),
        "slow": FLEX_PROVIDERS.contains(&provider.as_str()),
    })
}

/// Session modes, including the persistent goal coordinator.
pub(in crate::rpc) fn modes(agent: &Agent<'_>) -> Value {
    let config = agent.effective_config();
    json!({"plan":agent.plan_mode(), "modes":agent.modes(),
        "advisor":{"enabled":agent.advisor_enabled(),"completion_only":agent.advisor_completion_only(),"model":agent.advisor_model()},
        "external_thinking":agent.external_thinking_enabled(),
        "tier_support":tier_support(config),
        "settings":{"turn_optimizer":config.experimental.turn_optimizer,"fast_mode":config.fast_mode,
            "slow_mode":config.slow_mode,"service_tier":config.service_tier,"extended_context":config.extended_context,
            "laya":false,"model_profile":config.model_profile},
        "profiles":config.model_profiles.iter().map(|(name, profile)| json!({"name":name,"provider":profile.provider,"model":profile.model})).collect::<Vec<_>>()})
}

#[derive(Debug, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
enum ModeRequest {
    Vibe { enabled: Toggle },
    Skillful { enabled: Option<Toggle> },
    Plan { enabled: bool },
    Advisor { state: AdvisorState },
    ExternalThinking { enabled: bool },
    Drafter { enabled: Toggle },
    Fast { state: FastState },
    Slow { enabled: Toggle },
    ExtendedContext { enabled: Toggle },
    Profile { name: String },
    Laya { enabled: bool },
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Toggle {
    Explicit(bool),
    Flip(Flip),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Flip {
    Toggle,
}

impl Toggle {
    fn resolve(&self, current: bool) -> bool {
        match self {
            Self::Explicit(enabled) => *enabled,
            Self::Flip(Flip::Toggle) => !current,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum AdvisorState {
    On,
    Completion,
    Off,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum FastState {
    On,
    Ultra,
    Off,
    Toggle,
}

/// Decode once; persistent settings are planned against both effective and saved config.
#[derive(Deserialize)]
#[serde(transparent)]
pub(in crate::rpc) struct ModeChange(ModeRequest);

pub(in crate::rpc) type ModeSettings = (
    crate::config::settings_store::Scope,
    Vec<crate::config::settings_store::Change>,
);

/// Plan persistent preferences without publishing them. The actor must refuse active workers,
/// save through settings_store and adopt through its normal settings rebuild boundary.
pub(in crate::rpc) fn mode_settings(
    config: &crate::config::Config,
    request: &ModeChange,
) -> Result<Option<ModeSettings>> {
    use crate::config::settings_store::{Change, Scope};
    use crate::config::working_modes::{fast_plan, slow_plan};
    let boolean = |path: &str, enabled| {
        vec![Change::Set {
            path: path.into(),
            value: toml::Value::Boolean(enabled),
        }]
    };
    Ok(match &request.0 {
        ModeRequest::Drafter { enabled } => Some((
            Scope::Project,
            boolean(
                "experimental.turn_optimizer",
                enabled.resolve(config.experimental.turn_optimizer),
            ),
        )),
        ModeRequest::ExtendedContext { enabled } => Some((
            Scope::Global,
            boolean("extended_context", enabled.resolve(config.extended_context)),
        )),
        ModeRequest::Profile { name } => Some((
            Scope::Project,
            vec![
                crate::config::working_modes::profile_change(config, name)
                    .map_err(|error| coded(ErrorCode::InvalidParams, error))?,
            ],
        )),
        ModeRequest::Laya { enabled } => {
            return Err(coded(
                ErrorCode::Refused,
                format!(
                    "Cannot set laya.enabled={enabled}: Laya is retired. Assign or clear the Omni decision role."
                ),
            ));
        }
        ModeRequest::Fast { state } => {
            let action = match state {
                FastState::On => "on",
                FastState::Ultra => "ultra",
                FastState::Off => "off",
                FastState::Toggle => "toggle",
            };
            let provider = config.selection().provider;
            let plan = fast_plan(config, &provider, action)?;
            let off = matches!(state, FastState::Off)
                || matches!(state, FastState::Toggle)
                    && (config.fast_mode
                        || matches!(config.service_tier.as_str(), "priority" | "ultrafast"));
            if plan.changes.is_empty() && !off {
                return Err(coded(ErrorCode::Refused, plan.note));
            }
            Some((Scope::Global, plan.changes))
        }
        ModeRequest::Slow { enabled } => {
            let enabled = enabled.resolve(config.slow_mode);
            let provider = config.selection().provider;
            let plan = slow_plan(config, &provider, if enabled { "on" } else { "off" })?;
            if enabled && plan.changes.is_empty() {
                return Err(coded(ErrorCode::Refused, plan.note));
            }
            Some((Scope::Global, plan.changes))
        }
        _ => None,
    })
}

/// Idle-only mode transition; no persistent settings or approval policy are changed.
pub(in crate::rpc) fn set_mode(agent: &mut Agent<'_>, request: ModeChange) -> Result<Value> {
    match request.0 {
        ModeRequest::Advisor { state } => match state {
            AdvisorState::On => agent.set_advisor(true),
            AdvisorState::Off => agent.set_advisor(false),
            AdvisorState::Completion => agent.set_advisor_completion_only(),
        },
        ModeRequest::ExternalThinking { enabled } => {
            agent.set_external_thinking(enabled);
        }
        ModeRequest::Drafter { .. }
        | ModeRequest::Fast { .. }
        | ModeRequest::Slow { .. }
        | ModeRequest::ExtendedContext { .. }
        | ModeRequest::Profile { .. }
        | ModeRequest::Laya { .. } => {
            return Err(coded(
                ErrorCode::Refused,
                "persistent modes require settings adoption",
            ));
        }
        ModeRequest::Vibe { enabled } => {
            agent.set_vibe(enabled.resolve(agent.modes().vibe))?;
        }
        ModeRequest::Skillful { enabled } => {
            agent.set_skillful(
                enabled.map(|value| value.resolve(agent.modes().skillful != Some(false))),
            )?;
        }
        ModeRequest::Plan { enabled } => {
            agent.set_plan_mode(enabled);
        }
    }
    Ok(json!({"state":modes(agent), "notices":[]}))
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum GoalRequest {
    Get {},
    Set {
        objective: String,
        token_budget: Option<u64>,
    },
    Guided {
        idea: String,
    },
    Pause {},
    Resume {},
    Drop {},
    Budget {
        token_budget: Option<u64>,
    },
}

/// Whether `params` is a valid read-only `goal { action: "get" }` query.
pub(in crate::rpc) fn is_goal_get(params: &Value) -> bool {
    matches!(parse::<GoalRequest>(params), Ok(GoalRequest::Get {}))
}

/// An edit to an existing goal, which can wait for the running turn. Setting or guiding a goal
/// starts a turn of its own, so those stay with the agent.
pub(in crate::rpc) fn queueable_goal_edit(params: &Value) -> Option<Result<Edit<'static>>> {
    let budget = |tokens| NonZeroU64::new(tokens).ok_or_else(invalid_budget);
    Some(Ok(match parse::<GoalRequest>(params).ok()? {
        GoalRequest::Pause {} => Edit::Pause,
        GoalRequest::Resume {} => Edit::Resume,
        GoalRequest::Drop {} => Edit::Drop,
        GoalRequest::Budget { token_budget } => match token_budget.map(budget).transpose() {
            Ok(tokens) => Edit::Budget(tokens),
            Err(error) => return Some(Err(error)),
        },
        GoalRequest::Get {} | GoalRequest::Set { .. } | GoalRequest::Guided { .. } => return None,
    }))
}

fn invalid_budget() -> anyhow::Error {
    coded(
        ErrorCode::InvalidParams,
        "token_budget must be positive or null",
    )
}

/// Prepare the transition once. The actor uses the result for admission, then commits it.
pub(in crate::rpc) fn prepare_goal(
    agent: &Agent<'_>,
    params: &Value,
) -> Result<Option<PreparedEdit>> {
    let request = parse::<GoalRequest>(params)?;
    goal_edit(&request)?
        .map(|edit| {
            edit.prepare(&agent.modes().goal)
                .map_err(|e| coded(ErrorCode::Refused, e))
        })
        .transpose()
}

fn goal_edit(request: &GoalRequest) -> Result<Option<Edit<'_>>> {
    let budget = |value: Option<u64>| {
        value
            .map(|tokens| NonZeroU64::new(tokens).ok_or_else(invalid_budget))
            .transpose()
    };
    Ok(Some(match request {
        GoalRequest::Get {} => return Ok(None),
        GoalRequest::Set {
            objective,
            token_budget,
        } => Edit::Set {
            objective: nonempty(objective, "objective")?,
            token_budget: budget(*token_budget)?,
        },
        GoalRequest::Guided { idea } => Edit::Guided(nonempty(idea, "idea")?),
        GoalRequest::Pause {} => Edit::Pause,
        GoalRequest::Resume {} => Edit::Resume,
        GoalRequest::Drop {} => Edit::Drop,
        GoalRequest::Budget { token_budget } => Edit::Budget(budget(*token_budget)?),
    }))
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum SideRequest {
    List {},
    Ask {
        question: String,
        #[serde(default)]
        new: bool,
    },
    Open {
        thread_id: String,
    },
    Answer {},
    Cancel {
        instance: Option<String>,
        session_id: Option<String>,
    },
}

/// Side operations may run while the main agent is busy, but only with its frozen snapshot.
/// The caller owns session binding and drains events on a regular tick even with no requests.
pub(in crate::rpc) fn side(
    state: &mut SideThreadState,
    snapshot: Option<&SideSnapshot>,
    params: &Value,
) -> Result<Value> {
    match parse::<SideRequest>(params)? {
        SideRequest::List {} => Ok(side_projection(state)),
        SideRequest::Ask { question, new } => {
            let question = nonempty(&question, "question")?;
            if state.busy() {
                return Err(coded(ErrorCode::Busy, "a side answer is still streaming"));
            }
            let snapshot =
                snapshot.ok_or_else(|| coded(ErrorCode::Busy, "no side snapshot available"))?;
            if snapshot.requires_compute_lock() {
                return Err(coded(
                    ErrorCode::Refused,
                    "RPC side inference requires an independent foreground compute lease for this configuration; local side inference with compute locks is not supported",
                ));
            }
            let message = state
                .start(snapshot, question, new)
                .map_err(|error| coded(ErrorCode::Refused, error))?;
            Ok(json!({"message":message,"state":side_projection(state)}))
        }
        SideRequest::Open { thread_id } => {
            let id = nonempty(&thread_id, "thread_id")?;
            if !state.threads().iter().any(|thread| thread.id == id) {
                return Err(coded(ErrorCode::NotFound, "side thread not found"));
            }
            state.open(id)?;
            Ok(side_projection(state))
        }
        SideRequest::Answer {} => Ok(
            json!({"answer":state.last_answer().map_err(|error| coded(ErrorCode::NotFound, error))?}),
        ),
        SideRequest::Cancel {
            instance,
            session_id,
        } => {
            match (session_id.as_deref(), instance.as_deref()) {
                (None, None) => {}
                (Some(session), Some(instance)) if state.matches_stream(session, instance) => {}
                _ => {
                    return Err(coded(
                        ErrorCode::Refused,
                        "the reviewed side answer is no longer running",
                    ));
                }
            }
            Ok(json!({"cancelled":state.cancel()}))
        }
    }
}

pub(in crate::rpc) fn side_projection(state: &SideThreadState) -> Value {
    json!({"open_thread_id":state.open_thread(), "threads":state.threads(), "streaming":state.streaming().map(|(thread,question,answer)| json!({"thread_id":thread,"question":question,"answer":answer,"instance":state.streaming_instance().map(|id| id.to_string())}))})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PromoteRequest {
    thread_id: String,
}

/// Forks an answered side thread at its saved ancestry without changing the main session.
pub(in crate::rpc) fn promote(
    state: &mut SideThreadState,
    agent: &Agent<'_>,
    layout: &Layout,
    params: &Value,
) -> Result<Value> {
    let request = parse::<PromoteRequest>(params)?;
    let id = nonempty(&request.thread_id, "thread_id")?;
    state.bind(agent.session())?;
    if state.busy() {
        return Err(coded(
            ErrorCode::Busy,
            "wait for the side answer before promotion",
        ));
    }
    if !state.threads().iter().any(|thread| thread.id == id) {
        return Err(coded(ErrorCode::NotFound, "side thread not found"));
    }
    let session = state
        .promote(agent, layout, id)
        .map_err(|error| coded(ErrorCode::Refused, error))?;
    Ok(json!({"thread_id":id, "session_id":session}))
}

#[cfg(test)]
mod tests;
