//! Turn-local request policy. Settings are operator owned; observations never admit candidates.
use crate::config::adaptive::Phase;

use crate::{
    config::types::Config as AppConfig,
    learn::task_policy::Kind,
    llm::profiles::{ModelProfile, ReasoningApi, ReasoningEffort},
    tools::surface::families::is_file_search,
};
use serde::Serialize;
use serde_json::{Value, json};

/// Controller observations used by the opt-in native output-effort experiment.
#[derive(Clone, Copy, Debug)]
pub(crate) enum OutputEffortSignal {
    Routine,
    CheckFailure,
    RewritePressure,
    /// The request phase is `Recovery`: the last tool call failed or the previous reply was
    /// malformed, an unexpected result to reason about instead of continuing the routine plan.
    Recovery,
}

pub(crate) fn experimental_output_effort(
    config: &AppConfig,
    profile: &ModelProfile,
    signal: OutputEffortSignal,
) -> Option<ReasoningEffort> {
    if !config.experimental.adaptive_output_effort
        || config.thinking_auto
        || profile.provider != "anthropic"
        || !matches!(
            profile.capabilities.reasoning,
            ReasoningApi::AnthropicBudget | ReasoningApi::AnthropicAdaptive
        )
        || config
            .active_model_profile()
            .is_some_and(|p| p.reasoning_effort.is_some())
    {
        return None;
    }
    let requested = match signal {
        OutputEffortSignal::Routine => ReasoningEffort::Low,
        OutputEffortSignal::CheckFailure
        | OutputEffortSignal::RewritePressure
        | OutputEffortSignal::Recovery => ReasoningEffort::High,
    };
    profile
        .capabilities
        .reasoning_efforts
        .contains(&requested)
        .then_some(requested)
}

/// Downshift only controller-selected effort on the disposable request profile.
/// Never turn reasoning off or substitute an undeclared provider setting.
pub(crate) fn reduce_review_effort(
    profile: &mut ModelProfile,
    follow_up: bool,
) -> Option<ReasoningEffort> {
    let current = profile.reasoning_effort?;
    let target = if follow_up {
        ReasoningEffort::Minimal
    } else {
        ReasoningEffort::Low
    };
    let reduced = profile
        .capabilities
        .reasoning_efforts
        .iter()
        .copied()
        .filter(|&level| level > ReasoningEffort::None && level < current)
        .min_by_key(|&level| (level < target, level))?;
    profile.reasoning_effort = Some(reduced);
    Some(reduced)
}

/// Facts a settled tool call carries from the controller: whether it succeeded, whether an
/// execution transaction committed paths (`Execution::changed_paths`), and whether it was a
/// recognized check. Tool names never establish a mutation.
#[derive(Clone, Copy, Debug)]
pub struct Settled {
    pub succeeded: bool,
    pub committed: bool,
    pub check: bool,
}

#[derive(Debug)]
pub struct State {
    pub phase: Phase,
    pub reason: String,
    mutated: bool,
    resume_phase: Phase,
    stalled_rounds: u8,
    execution_ready: bool,
}
impl State {
    pub fn begin(kind: Kind, objective: &str) -> Self {
        let words = objective.to_lowercase();
        let exploration = words
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| matches!(w, "brainstorm" | "alternatives" | "compare" | "design"));
        let phase = if exploration {
            Phase::Exploration
        } else if kind == Kind::General {
            Phase::General
        } else {
            Phase::Investigation
        };
        Self {
            phase,
            reason: format!("initial {} task", kind.label()),
            mutated: false,
            resume_phase: phase,
            stalled_rounds: 0,
            execution_ready: false,
        }
    }
    /// Settle once per batch. A successful sibling never masks a failed check.
    pub(crate) fn finish_round(&mut self, productive: bool, failed: bool) {
        self.execution_ready = productive && !failed;
        if failed {
            self.stalled_rounds = self.stalled_rounds.saturating_add(1);
        } else if productive {
            self.stalled_rounds = 0;
        }
    }

    /// A request can spend a productive round only once. Neutral bookkeeping
    /// neither earns execution nor clears unresolved failure pressure.
    pub(crate) fn progress_effort(
        &mut self,
        config: &AppConfig,
        profile: &ModelProfile,
        interrupted: bool,
    ) -> Option<(ReasoningEffort, &'static str)> {
        let ready = std::mem::take(&mut self.execution_ready);
        let local = config.local_main_model();
        if !config.adaptive.enabled
            || !config.adaptive.reasoning
            || config.adaptive.phase != Phase::Auto
            || (local
                && (!config.local_profile_applies()
                    || config.assistance.local.thinking
                        != crate::config::types::LocalThinking::Phase))
            || !matches!(
                profile.capabilities.reasoning,
                ReasoningApi::OpenaiEffort | ReasoningApi::OpenaiResponses
            )
        {
            return None;
        }
        let supported = &profile.capabilities.reasoning_efforts;
        let current = profile.reasoning_effort?;
        if current == ReasoningEffort::None {
            return None;
        }
        // Only the local phase policy can switch reasoning off. On other effort
        // routes spend one productive batch on a cheaper, still reasoning request.
        if !local
            || profile.capabilities.reasoning != ReasoningApi::OpenaiEffort
            || !supported.contains(&ReasoningEffort::None)
        {
            if !ready || interrupted {
                return None;
            }
            let target = match self.phase {
                Phase::Investigation => ReasoningEffort::Low,
                Phase::Editing | Phase::Verification => ReasoningEffort::Minimal,
                _ => return None,
            };
            return (target < current && supported.contains(&target))
                .then_some((target, "lower effort after a productive tool round"));
        }
        if interrupted {
            return Some((ReasoningEffort::None, "act after interrupted reasoning"));
        }
        if self.stalled_rounds >= 2 {
            return [ReasoningEffort::High, ReasoningEffort::Medium]
                .into_iter()
                .find(|effort| *effort > current && supported.contains(effort))
                .map(|effort| (effort, "reconsider repeated stalled or failed rounds"));
        }
        if self.stalled_rounds == 1 && supported.contains(&ReasoningEffort::Low) {
            return Some((ReasoningEffort::Low, "reason about the observed failure"));
        }
        (ready && !matches!(self.phase, Phase::Recovery | Phase::Exploration)).then_some((
            ReasoningEffort::None,
            "execute after a productive tool round",
        ))
    }

    pub fn recover(&mut self, reason: &str) {
        self.execution_ready = false;
        if self.phase != Phase::Recovery {
            self.resume_phase = self.phase;
        }
        self.phase = Phase::Recovery;
        self.reason = reason.into();
    }
    /// Settled controller facts for a completed call. Committed paths are recorded as history
    /// before the call's own verdict or check role is applied, so a later read still resumes
    /// editing after a failed or verified write. A `bash` call without a commit is never a mutation.
    pub fn observe(&mut self, name: &str, settled: Settled) {
        if settled.committed {
            self.mutated = true;
        }
        if !settled.succeeded {
            self.recover("last tool failed; correct the observed failure");
            if settled.committed {
                self.resume_phase = Phase::Editing;
            }
            return;
        }
        if settled.check {
            self.phase = Phase::Verification;
            self.reason = "a recognized check ran; inspect its evidence".into();
        } else if settled.committed {
            self.phase = Phase::Editing;
            self.reason = "a source mutation succeeded; continue focused implementation".into();
        } else if matches!(name, "read" | "ast_search") || is_file_search(name) {
            self.phase = if self.mutated {
                Phase::Editing
            } else {
                Phase::Investigation
            };
            self.reason = if self.mutated {
                "inspected implementation evidence after an edit"
            } else {
                "a source observation succeeded"
            }
            .into();
        } else if name == "bash" && self.phase == Phase::Recovery {
            // A successful shell operation need not be an edit or a recognized check.
            // Resume the prior work instead of keeping a stale failure label.
            self.phase = self.resume_phase;
            self.reason = "a shell operation succeeded; resume the prior task phase".into();
        }
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Selection {
    pub enabled: bool,
    pub task: String,
    pub phase: Phase,
    pub reason: String,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub sampling_source: String,
    pub max_tokens: u32,
    pub context_bytes: usize,
    pub reasoning_effort: Option<ReasoningEffort>,
    pub reasoning_source: String,
    #[serde(skip)]
    pub profile: Option<ModelProfile>,
}
/// Baseline request controls and execution context before adaptive policy is applied.
pub struct Request<'a> {
    pub kind: Kind,
    pub temperature: f64,
    pub tokens: u32,
    pub base_profile: Option<&'a ModelProfile>,
    pub recovering_output: bool,
    pub hermetic: bool,
    /// The local model's own sampling applies, so no phase preset replaces it.
    pub model_sampling: bool,
}

pub fn select(config: &AppConfig, state: &State, request: Request<'_>) -> Selection {
    let Request {
        kind,
        temperature,
        tokens,
        base_profile,
        recovering_output,
        hermetic,
        model_sampling,
    } = request;
    let settings = &config.adaptive;
    let enabled = settings.enabled && !hermetic;
    let phase = if enabled && settings.phase != Phase::Auto {
        settings.phase
    } else {
        state.phase
    };
    let local = config.endpoint.is_none() && config.provider.as_deref().is_none_or(|p| p == "mlx");
    let mut profile = base_profile.cloned();
    if enabled && profile.is_none() && local {
        profile = Some(ModelProfile {
            provider: "mlx".into(),
            model: config.model.clone(),
            capabilities: crate::llm::profiles::ModelCapabilities {
                temperature: true,
                top_p: true,
                seed: true,
                ..Default::default()
            },
            ..Default::default()
        });
    }
    let temp_supported = profile
        .as_ref()
        .is_some_and(|p| p.capabilities.temperature && p.thinking != Some(true));
    let mut effective_temp = if profile.is_none() {
        if local { Some(temperature) } else { None }
    } else if temp_supported {
        Some(
            profile
                .as_ref()
                .and_then(|p| p.temperature)
                .unwrap_or(temperature),
        )
    } else {
        None
    };
    let mut top_p = profile.as_ref().and_then(|p| p.top_p);
    let mut sampling_source = if !temp_supported {
        "unchanged; sampling capability unverified or unsupported"
    } else if settings.pin_sampling {
        "operator pinned baseline sampling"
    } else {
        "baseline sampling"
    }
    .to_owned();
    if enabled && settings.sampling && !settings.pin_sampling && !model_sampling && temp_supported {
        if profile.as_ref().is_some_and(|p| p.temperature.is_some()) {
            sampling_source = "explicit model-profile temperature".into();
        } else {
            effective_temp = Some(match phase {
                Phase::Investigation => settings.investigation_temperature,
                Phase::Editing => settings.editing_temperature,
                Phase::Verification => settings.verification_temperature,
                Phase::Recovery => settings.recovery_temperature,
                Phase::Exploration => settings.exploration_temperature,
                _ => temperature,
            });
            if let Some(p) = profile.as_mut() {
                p.temperature = effective_temp;
            }
            sampling_source = "experimental operator-enabled phase preset".into();
        }
        if let Some(p) = profile.as_mut()
            && p.capabilities.top_p
            && p.top_p.is_none()
        {
            p.top_p = Some(match phase {
                Phase::Editing | Phase::Recovery => 0.9,
                Phase::Verification => 0.8,
                Phase::Exploration => 1.0,
                _ => 0.95,
            });
            top_p = p.top_p;
        }
    }
    // A local model keeps its thinking controls unless phase thinking was explicitly selected.
    let phase_reasoning = settings.reasoning
        && (!config.local_main_model()
            || config.assistance.local.thinking == crate::config::types::LocalThinking::Phase);
    let mut reasoning_source = "provider default or explicit profile".to_owned();
    if enabled
        && phase_reasoning
        && let Some(p) = profile.as_mut()
        && p.reasoning_effort.is_none()
        && p.thinking.is_none()
        && matches!(
            p.capabilities.reasoning,
            ReasoningApi::OpenaiEffort
                | ReasoningApi::OpenaiResponses
                | ReasoningApi::AnthropicAdaptive
                | ReasoningApi::GeminiLevel
                | ReasoningApi::OllamaThink
        )
    {
        let preferences = match phase {
            Phase::Editing | Phase::Verification | Phase::Recovery | Phase::General => [
                ReasoningEffort::Low,
                ReasoningEffort::Minimal,
                ReasoningEffort::Medium,
            ],
            Phase::Exploration => [
                ReasoningEffort::High,
                ReasoningEffort::Medium,
                ReasoningEffort::Low,
            ],
            _ => [
                ReasoningEffort::Medium,
                ReasoningEffort::Low,
                ReasoningEffort::High,
            ],
        };
        p.reasoning_effort = preferences
            .into_iter()
            .find(|e| p.capabilities.reasoning_efforts.contains(e));
        if p.reasoning_effort.is_some() {
            reasoning_source = "phase preference within declared model capabilities".into();
        }
    }
    let explicit_output = base_profile.is_some_and(|p| p.max_tokens.is_some());
    let reasoning_model = profile.as_ref().is_some_and(|p| {
        p.capabilities.reasoning != ReasoningApi::None && p.thinking != Some(false)
    });
    let phase_tokens = match phase {
        Phase::Investigation => settings.investigation_tokens,
        Phase::Verification => settings.verification_tokens,
        Phase::Recovery => settings.recovery_tokens,
        Phase::Exploration => settings.exploration_tokens,
        _ => tokens,
    };
    let max_tokens = if enabled
        && settings.output_limits
        && !recovering_output
        && !explicit_output
        && !reasoning_model
    {
        tokens.min(phase_tokens)
    } else {
        tokens
    };
    let context_bytes = if enabled {
        match phase {
            Phase::Verification => 2048,
            Phase::Recovery => 3072,
            _ => 4096,
        }
    } else {
        4096
    };
    Selection {
        enabled,
        task: kind.label().into(),
        phase,
        reason: if enabled && settings.phase != Phase::Auto {
            "operator pinned phase".into()
        } else {
            state.reason.clone()
        },
        temperature: effective_temp,
        top_p,
        sampling_source,
        max_tokens,
        context_bytes,
        reasoning_effort: profile.as_ref().and_then(|p| p.reasoning_effort),
        reasoning_source,
        profile,
    }
}
pub fn report(config: &AppConfig, control: &Value) -> Value {
    json!({"config":config.adaptive,"last_request":control["adaptive_policy"],"history":control["adaptive_history"],"scope":"request settings and observed execution metrics; no automatic sampler promotion or accuracy certification"})
}
fn on_off(value: &Value) -> &'static str {
    if value.as_bool() == Some(true) {
        "on"
    } else {
        "off"
    }
}
fn yes_no(value: &Value) -> &'static str {
    if value.as_bool() == Some(true) {
        "yes"
    } else {
        "no"
    }
}
/// Request-owned local controls only; never expose arbitrary profile/template data or credentials.
pub fn local_request_settings(
    request: &crate::llm::Chat,
    profile: Option<&ModelProfile>,
    local: &Value,
    source: &str,
) -> Value {
    let temperature = if profile.is_none_or(|p| p.capabilities.temperature) {
        profile
            .and_then(|p| p.temperature)
            .or(Some(request.temperature))
    } else {
        None
    };
    let sampling = profile.and_then(|p| p.local_sampling.as_ref());
    let thinking = local["thinking"].as_bool().or_else(|| {
        profile.and_then(|p| p.thinking).or_else(|| {
            sampling
                .and_then(|s| s.chat_template_kwargs.as_ref())
                .and_then(|kwargs| kwargs.get("enable_thinking"))
                .and_then(Value::as_bool)
        })
    });
    // An output allowance left to the serving host is not sent (the same condition the wire
    // builders use), so it is not a Dial value.
    let max_tokens = if profile.is_some_and(ModelProfile::inherits_output_limit) {
        Value::Null
    } else {
        json!(request.max_tokens)
    };
    // A profile pin is written first on the wire and wins; otherwise the local profile's record
    // names the penalty this request sends and where it came from.
    let repetition = sampling
        .and_then(|s| s.repetition_penalty)
        .map(|value| (value, "profile"))
        .or_else(|| {
            local["repetition_penalty"].as_f64().map(|value| {
                (
                    value,
                    local["repetition_penalty_source"]
                        .as_str()
                        .unwrap_or("model"),
                )
            })
        });
    json!({
        "temperature": temperature,
        "top_p": profile.and_then(|p| p.top_p),
        "top_k": sampling.and_then(|s| s.top_k),
        "min_p": sampling.and_then(|s| s.min_p),
        "thinking": thinking,
        "reasoning_effort": profile.and_then(|p| p.reasoning_effort),
        "thinking_budget": profile.and_then(|p| p.thinking_budget),
        "max_tokens": max_tokens,
        "loop_penalty": local["loop_penalty"],
        "context_window": profile.and_then(|p| p.context_window),
        "sampling_source": source,
        "repetition_penalty": repetition.map(|(value, _)| value),
        "repetition_penalty_source": repetition.map(|(_, source)| source),
        // Server-reported values for fields this request omits; null entries were not reported.
        "provider_defaults": local["server_defaults"],
    })
}

/// Compact live label or detailed change notice. Null means delegated, not a measured default.
pub fn render_request_settings(settings: &Value, compact: bool) -> Option<String> {
    if !settings.is_object() {
        return None;
    }
    let number = |key: &str| {
        settings[key]
            .as_number()
            .map(ToString::to_string)
            .unwrap_or_else(|| "unset".into())
    };
    // A null field is omitted from the request, so the provider's own setting applies: shown as the
    // value the server reported for it, or only as whose setting it is when the server reports none.
    let provider = &settings["provider_defaults"];
    let delegated = |key: &str, unreported: &str| match (&settings[key], &provider[key]) {
        (Value::Number(sent), _) => sent.to_string(),
        (_, Value::Number(reported)) => format!("{reported} (provider)"),
        (_, Value::String(reported)) => format!("{reported} (provider)"),
        _ => unreported.into(),
    };
    let thinking = match settings["thinking"].as_bool() {
        Some(true) => "on",
        Some(false) => "off",
        None => "model default",
    };
    if compact {
        // The live label names only what this request decides: a value Dial sends, or one the
        // server reported. Pure delegation ("provider", "model default") says nothing at a glance.
        let mut parts = Vec::new();
        for (label, key) in [("temp", "temperature"), ("out", "max_tokens")] {
            let value = delegated(key, "");
            if !value.is_empty() {
                parts.push(format!("{label} {value}"));
            }
            if key == "temperature" && settings["thinking"].is_boolean() {
                parts.push(format!("think {thinking}"));
            }
        }
        return (!parts.is_empty()).then(|| parts.join(" · "));
    }
    let short = format!(
        "temp {} · think {thinking} · out {}",
        delegated("temperature", "provider"),
        delegated("max_tokens", "provider")
    );
    // The repetition penalty Dial sends: a profile pin, else the shipped baseline or loop-recovery
    // value the local profile reports for this request. Named by where it came from.
    let repeat = match (
        &settings["repetition_penalty"],
        settings["repetition_penalty_source"].as_str(),
    ) {
        (Value::Number(value), Some(source)) => format!("{value} ({source})"),
        _ => "unset".into(),
    };
    Some(format!(
        "{short}\nTop-p {} · top-k {} · min-p {} · repeat penalty {repeat}\nSampling selection: {}; server enforcement unconfirmed\nReasoning effort {} · thinking budget {} · loop penalty {}\nDial-side requested controls, not confirmed backend behavior. Unset fields may be provider defaults, not confirmed unsent. /policy shows the last request.",
        delegated("top_p", "unset"),
        delegated("top_k", "unset"),
        delegated("min_p", "unset"),
        settings["sampling_source"]
            .as_str()
            .unwrap_or("unconfirmed"),
        settings["reasoning_effort"]
            .as_str()
            .unwrap_or("model default"),
        number("thinking_budget"),
        if settings["loop_penalty"].as_bool() == Some(true) {
            "on"
        } else {
            "off"
        },
    ))
}

/// The user-adjustable request controls that differ between two requests, as one readable line
/// (`thinking on → off · temp 0.6 → 0.2`). Derived budgets and provider reports are not controls.
pub fn request_settings_diff(before: &Value, after: &Value) -> Option<String> {
    const CONTROLS: &[(&str, &str)] = &[
        ("temperature", "temp"),
        ("top_p", "top-p"),
        ("top_k", "top-k"),
        ("min_p", "min-p"),
        ("thinking", "thinking"),
        ("reasoning_effort", "effort"),
        ("thinking_budget", "thinking budget"),
        ("max_tokens", "output limit"),
        ("loop_penalty", "loop penalty"),
        ("context_window", "context window"),
    ];
    let show = |value: &Value| match value {
        Value::Null => "default".to_owned(),
        Value::Bool(true) => "on".to_owned(),
        Value::Bool(false) => "off".to_owned(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let changes: Vec<_> = CONTROLS
        .iter()
        .filter(|(key, _)| before[*key] != after[*key])
        .map(|(key, label)| format!("{label} {} → {}", show(&before[*key]), show(&after[*key])))
        .collect();
    (!changes.is_empty()).then(|| changes.join(" · "))
}

pub fn render(value: &Value) -> String {
    let last = &value["last_request"];
    let s = &last["selection"];
    if !s.is_object() {
        return format!(
            "Adaptive policy {} · phase sampling {} · baseline pinned {}\nNo request policy recorded yet. /settings → Model → Adaptive policy.",
            on_off(&value["config"]["enabled"]),
            on_off(&value["config"]["sampling"]),
            yes_no(&value["config"]["pin_sampling"])
        );
    }
    let effective = render_request_settings(&s["effective"], false)
        .map(|text| {
            format!(
                "\nLocal request settings (Dial-side requested; backend not confirmed):\n{text}"
            )
        })
        .unwrap_or_default();
    format!(
        "Adaptive policy {} · phase sampling {} · baseline pinned {}\nLast request: {} → {}\n{}\nTemperature {} · top_p {} · output {}\nSampling selection: {} (server enforcement unconfirmed)\nReasoning: {} · {}\nLast execution: {}{effective}\n/settings → Model → Adaptive policy: enable, sampling, pin baseline, phase and budgets.\nExperimental phase presets; observed outcomes do not automatically promote sampler settings.",
        on_off(&value["config"]["enabled"]),
        on_off(&value["config"]["sampling"]),
        yes_no(&value["config"]["pin_sampling"]),
        s["task"].as_str().unwrap_or("unknown"),
        s["phase"].as_str().unwrap_or("unknown"),
        s["reason"].as_str().unwrap_or(""),
        s["temperature"]
            .as_f64()
            .map(|x| x.to_string())
            .unwrap_or("unverified/provider-controlled".into()),
        s["top_p"]
            .as_f64()
            .map(|x| x.to_string())
            .unwrap_or("provider default".into()),
        s["max_tokens"]
            .as_u64()
            .map(|x| format!("{x} tokens"))
            .unwrap_or("provider default".into()),
        s["sampling_source"].as_str().unwrap_or("unconfirmed"),
        s["reasoning_effort"].as_str().unwrap_or("provider default"),
        s["reasoning_source"].as_str().unwrap_or("unknown"),
        last["result"]
    )
}

#[cfg(test)]
mod tests;
