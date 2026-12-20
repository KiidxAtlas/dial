//! Active model route: the live backend, the configuration that resolved it (auth identity and
//! context planning), its loaded-window cap, and any temporary fallback or context promotion. These
//! change together, so a fallback is never retained without its cooldown and the configured primary
//! stays restorable. A promotion has no cooldown: it holds until the user switches models.
use crate::agent::run::turn::join_turn_usage;
use crate::agent::*;

/// A temporary fallback installed in place of the configured primary.
struct Fallback {
    /// The primary returns at the first request boundary after this instant.
    until: Instant,
    /// The primary's loaded-window cap, restored together with the primary configuration.
    primary_cap: Option<u32>,
    /// Whether this fallback has produced a reply. Set on its first reply, which is announced once.
    served: bool,
}

/// How long a fallback stays installed after the primary could not be rebuilt at restore time.
const PRIMARY_RESTORE_RETRY: Duration = Duration::from_secs(5 * 60);

/// A larger-window model installed in place of the configured primary by context promotion. It
/// becomes the route's primary: fallbacks fail over from it and return to it, never to the model it
/// replaced, until the user switches models (`reset`).
struct Promoted {
    /// The configuration that resolved the promoted backend.
    config: Config,
}

/// Session-lifetime owner of the active model route. Its state lives as long as the backend it
/// describes: a turn end, verification or stop-hook reentry neither drops a retained fallback nor
/// forgets its cooldown.
#[derive(Default)]
pub(in crate::agent) struct ActiveRoute {
    /// Fallback candidates tried in the current failure episode, as an index into the primary's list.
    tried: usize,
    fallback: Option<Fallback>,
    promoted: Option<Promoted>,
    /// Last bounded selection receipt in this process; never restored from current defaults.
    receipt: Option<Value>,
    /// Last observed main request in this engine session; not a readiness guarantee.
    last_request: Option<Value>,
    turn_requests: MainRequestCounts,
    turn_results: MainRequestResults,
}

/// Counts at the primary inference boundary, after request hooks. Attempts, not proof of delivery.
#[derive(Default, serde::Serialize)]
struct MainRequestCounts {
    local_or_lan: u64,
    remote: u64,
    messages: usize,
    tool_results: usize,
    tool_schemas: usize,
}

/// Only observed outcomes, not attempts interrupted before a result was available.
#[derive(Default, serde::Serialize)]
struct MainRequestResults {
    succeeded: u64,
    unsuccessful: u64,
    last_success: Option<String>,
}

impl MainRequestResults {
    fn observe(&mut self, succeeded: bool, provider: &str, model: &str) {
        if !succeeded {
            self.unsuccessful += 1;
            return;
        }
        self.succeeded += 1;
        // Never journal an endpoint, account, or free-form route description here.
        let safe = |s: &str| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._:/".contains(&b))
                && !s.contains("//")
        };
        self.last_success = (safe(provider) && safe(model)).then(|| {
            crate::storage::redact::redact_text(&format!("{provider}/{model}")).into_owned()
        });
    }
}

impl ActiveRoute {
    pub(in crate::agent) fn begin_turn(&mut self) {
        self.turn_requests = MainRequestCounts::default();
        self.turn_results = MainRequestResults::default();
    }

    pub(in crate::agent) fn note_attempt(&mut self, backend: &Backend, request: &Chat) {
        let counts = &mut self.turn_requests;
        if backend.local_inference() {
            counts.local_or_lan += 1;
        } else {
            counts.remote += 1;
        }
        counts.messages += request.messages.len();
        counts.tool_results += request
            .messages
            .iter()
            .filter(|m| m["role"] == "tool")
            .count();
        counts.tool_schemas += request.tools.len();
    }

    pub(in crate::agent) fn turn_receipt(&self, journaled: bool) -> Value {
        json!({"attempts":self.turn_requests,"results":self.turn_results,
            "transcript":if journaled { "on_disk" } else { "in_memory" }})
    }

    /// Forgets the route. Used when the primary itself is replaced (model switch, session change).
    pub(in crate::agent) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Whether a temporary fallback is installed in place of the primary.
    pub(in crate::agent) fn on_fallback(&self) -> bool {
        self.fallback.is_some()
    }

    /// Whether an installed fallback is still inside its cooldown at `now`.
    pub(in crate::agent) fn cooling_at(&self, now: Instant) -> bool {
        self.fallback
            .as_ref()
            .is_some_and(|fallback| now < fallback.until)
    }

    /// Whether the primary must return at `now`: a fallback is installed and its cooldown has passed.
    pub(in crate::agent) fn restore_due_at(&self, now: Instant) -> bool {
        self.on_fallback() && !self.cooling_at(now)
    }
}

impl Agent<'_> {
    /// The installed main route, which can differ from the configured primary during fallback.
    pub fn active_model_config(&self) -> &Config {
        &self.auth_config
    }

    pub fn last_main_request(&self) -> Option<&Value> {
        self.route.last_request.as_ref()
    }

    pub(in crate::agent) fn observe_main_request(&mut self, succeeded: bool) {
        let selection = self.auth_config.selection();
        self.route
            .turn_results
            .observe(succeeded, &selection.provider, &selection.model_name());
        self.route.last_request = Some(json!({
            "provider": selection.provider, "model": selection.model, "succeeded": succeeded
        }));
    }

    /// Current-process recorded cause only. Legacy history is not reconstructed on load.
    pub fn main_model_explanation(&self) -> Option<&str> {
        self.route.receipt.as_ref()?.get("explanation")?.as_str()
    }

    /// A projection on the existing branch-aware control record, not a second routing ledger.
    /// A receipt publication failure must not change provider selection; it leaves evidence unavailable.
    pub(in crate::agent) fn record_main_model_route(&mut self, reason: &str) {
        let model = self.auth_config.selection().display_name();
        // Leave one character for the preview helper's truncation ellipsis.
        let explanation =
            crate::agent::window::prompt::truncate_chars(&format!("{model}: {reason}"), 767);
        let receipt = json!({"version":1,"model":model,"explanation":explanation});
        let mut state = self.session.control_state();
        state["main_model_route"] = receipt.clone();
        self.route.receipt = self.session.set_control_state(state).ok().map(|()| receipt);
    }

    /// Installs `config` as the live route in one step. The backend is built and bound to this
    /// session and to the turn's usage scope before anything is replaced, so a failed construction
    /// leaves the previous route untouched. The resolved configuration, loaded-window cap and
    /// per-route caches change with the backend.
    pub(in crate::agent) fn install_route(
        &mut self,
        backend: &mut Backend,
        config: &Config,
        context_cap: Option<u32>,
    ) -> Result<()> {
        let mut next = make_backend(config)?.with_session_id(self.session.id().to_owned());
        join_turn_usage(&self.usage_scope, &mut next);
        let resolved = session_auth_config(config, &next, &mut self.session)?;
        let previous = std::mem::replace(backend, next);
        self.auth_config = resolved;
        // The armed prefix belonged to the previous route. Warming resumes at the next turn's
        // sync, so a mid-turn fallback or promotion never replays under the old route.
        self.cache_warm = None;
        self.context_cap = context_cap;
        // A learned memory ceiling belonged to the previous route's server and model.
        self.memory_ceiling = None;
        self.role_backends.clear();
        self.subagent_backend = None;
        self.route.receipt = None;
        drop(previous);
        Ok(())
    }

    /// Restores the configured primary once a fallback's cooldown has elapsed. Runs before the
    /// request is prepared, so compaction and the request are sized for the route that answers it.
    /// Returns whether the route changed. A primary that cannot be rebuilt (credentials or
    /// configuration changed meanwhile) must not fail a turn the working fallback can answer: the
    /// fallback stays installed and the restore is tried again after another cooldown.
    pub(in crate::agent) fn restore_primary_if_due(
        &mut self,
        backend: &mut Backend,
        ui: &mut dyn Ui,
    ) -> bool {
        if self.effective_config().retry.fallback_revert
            == crate::config::types::FallbackRevert::Never
        {
            return false;
        }
        if !self.route.restore_due_at(Instant::now()) {
            return false;
        }
        let primary_cap = self.route.fallback.as_ref().and_then(|f| f.primary_cap);
        let primary = self.primary_config();
        let from = route_name(&self.auth_config.selection());
        if let Err(error) = self.install_route(backend, &primary, primary_cap) {
            if let Some(fallback) = &mut self.route.fallback {
                fallback.until = Instant::now() + PRIMARY_RESTORE_RETRY;
            }
            ui.diagnostic(&format!(
                "Fallback cooldown elapsed, but the primary model could not be rebuilt ({error:#}); staying on the fallback and retrying in {} minutes",
                PRIMARY_RESTORE_RETRY.as_secs() / 60
            ));
            return false;
        }
        self.route.fallback = None;
        self.route.tried = 0;
        self.record_main_model_route("Primary restored after provider-error fallback cooldown; not a worker missing-assignment default");
        self.request_phase
            .recover("fallback cooldown elapsed; returning to the primary model");
        ui.event(
            &crate::agent::ui::ui_event::UiEvent::new(
                crate::agent::ui::ui_event::EventKind::Model,
                "Fallback cooldown elapsed; returning to the primary model",
            )
            .with_detail(switch_detail(
                Some(from),
                &primary.selection(),
                crate::agent::ui::ui_event::SwitchReason::Restore,
            )),
        );
        true
    }

    /// The configuration a fallback fails over from and returns to: the promoted model when context
    /// promotion replaced the configured one, else the session's effective configuration.
    fn primary_config(&self) -> Config {
        match &self.route.promoted {
            Some(promoted) => promoted.config.clone(),
            None => self.effective_config().clone(),
        }
    }

    /// Switches to a configured larger-window model instead of compacting. Applies only when
    /// `[compaction.promotion]` is enabled and the session is not hermetic. The first target (see
    /// `fallback::promotion_targets`) that differs from the live model, has a strictly larger
    /// window, can be constructed, and holds `request_tokens` plus the output reserve `output_tokens`
    /// is installed; an `overflow` retry judges the hard window only, while a threshold promotion
    /// must also raise the history budget (the economy cap can hold it level). Replaces any active
    /// fallback and never returns to the earlier model on a timer: only a user model switch resets
    /// it. Returns whether the route changed; false leaves it untouched for compaction to run.
    pub(in crate::agent) fn try_promote_context(
        &mut self,
        backend: &mut Backend,
        request_tokens: u64,
        output_tokens: u32,
        overflow: bool,
        ui: &mut dyn Ui,
    ) -> bool {
        let policy = &self.config.compaction;
        if self.hermetic || !policy.enabled || !policy.promotion.enabled {
            return false;
        }
        let live = self.auth_config.selection();
        let current = self.context_window();
        let economy = self.config.efficiency.enabled && !self.hermetic;
        let budget = self.budget_window();
        let base = self.primary_config();
        let targets = crate::llm::fallback::promotion_targets(&base, "default", &live);
        for target in &targets {
            let next_config = base.with_selection(target);
            let window = next_config.context_window;
            if window <= current
                || (!overflow
                    && crate::agent::base::helpers::capped_window(
                        window,
                        self.config.efficiency.history_token_cap,
                        economy,
                    ) <= budget)
                || request_tokens
                    > crate::agent::compact::compaction::prompt_budget(
                        &self.config.compaction,
                        window,
                        output_tokens,
                    )
            {
                continue;
            }
            if let Err(build_error) = self.install_route(backend, &next_config, None) {
                ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                    crate::agent::ui::ui_event::EventKind::Model,
                    format!(
                        "Promotion target {}/{} could not be constructed ({build_error:#}); trying the next target",
                        target.provider, target.model
                    ),
                ));
                continue;
            }
            self.route.fallback = None;
            self.route.tried = 0;
            self.route.promoted = Some(Promoted {
                config: next_config,
            });
            self.record_main_model_route(&format!(
                "Context promotion from {}/{}: request about {request_tokens} tokens, larger window {window} (previous {current}); not provider-error fallback",
                live.provider, live.model
            ));
            self.compaction_runtime.cancel();
            self.request_phase
                .recover("switching to a larger-window model");
            ui.event(
                &crate::agent::ui::ui_event::UiEvent::new(
                    crate::agent::ui::ui_event::EventKind::Model,
                    format!(
                        "Context needs about {request_tokens} tokens; promoting from {}/{} ({current} tokens) to {}/{} ({window} tokens) instead of compacting",
                        live.provider, live.model, target.provider, target.model
                    ),
                )
                .with_detail(switch_detail(
                    Some(route_name(&live)),
                    target,
                    crate::agent::ui::ui_event::SwitchReason::Promotion,
                )),
            );
            return true;
        }
        false
    }

    /// Moves to the next configured fallback after a failure that `should_fallback` accepts.
    /// Returns false when no remaining candidate can be constructed; the route is then unchanged.
    pub(in crate::agent) fn fail_over(
        &mut self,
        backend: &mut Backend,
        error: &anyhow::Error,
        ui: &mut dyn Ui,
    ) -> bool {
        let primary = self.primary_config();
        let failed = route_name(&self.auth_config.selection());
        let selected = primary.selection();
        let fallbacks = crate::llm::fallback::fallback_models(&primary, "default", &selected);
        // A failure on the primary starts a new episode; a failure on a fallback continues the chain.
        let primary_cap = match &self.route.fallback {
            Some(active) => active.primary_cap,
            None => {
                self.route.tried = 0;
                self.context_cap
            }
        };
        let cooldown = error
            .downcast_ref::<llm::HttpError>()
            .and_then(|http| http.retry_after)
            .unwrap_or(Duration::from_secs(5 * 60));
        while let Some(next) = fallbacks.get(self.route.tried) {
            self.route.tried += 1;
            let next_config = primary.with_selection(next);
            if let Err(build_error) = self.install_route(backend, &next_config, None) {
                ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                    crate::agent::ui::ui_event::EventKind::Model,
                    format!(
                        "Configured fallback {}/{} could not be constructed ({build_error:#}); trying the next fallback",
                        next.provider, next.model
                    ),
                ));
                continue;
            }
            self.route.fallback = Some(Fallback {
                until: Instant::now() + cooldown,
                primary_cap,
                served: false,
            });
            self.record_main_model_route(&format!(
                "Provider-error fallback from {}; configured main fallback candidate {} selected; not a worker missing-assignment default",
                selected.display_name(), self.route.tried
            ));
            self.request_phase
                .recover("switching to a configured fallback model");
            ui.event(
                &crate::agent::ui::ui_event::UiEvent::new(
                    crate::agent::ui::ui_event::EventKind::Model,
                    format!(
                        "Primary model failed; continuing with configured fallback {}/{}",
                        next.provider, next.model
                    ),
                )
                .with_detail(switch_detail(
                    Some(failed),
                    next,
                    crate::agent::ui::ui_event::SwitchReason::Fallback,
                )),
            );
            return true;
        }
        false
    }

    /// Whether [`Self::fail_over`] still has a configured candidate to move to after a failure,
    /// so the provider should hand such failures back quickly instead of retrying them at length.
    pub(in crate::agent) fn fallback_ready(&self) -> bool {
        let primary = self.primary_config();
        let fallbacks =
            crate::llm::fallback::fallback_models(&primary, "default", &primary.selection());
        let tried = if self.route.fallback.is_some() {
            self.route.tried
        } else {
            0
        };
        fallbacks.len() > tried
    }

    /// Says so when a fallback retained from an earlier request or turn is still the live route.
    pub(in crate::agent) fn report_retained_fallback(&self, ui: &mut dyn Ui) {
        if self.route.fallback.is_none() {
            return;
        }
        let active = self.auth_config.selection();
        if self.effective_config().retry.fallback_revert
            == crate::config::types::FallbackRevert::Never
        {
            ui.diagnostic(&format!(
                "Continuing on fallback {}/{}; retry.fallback_revert = \"never\" keeps it until you switch models.",
                active.provider, active.model
            ));
        } else if self.route.cooling_at(Instant::now()) {
            ui.diagnostic(&format!(
                "Continuing on fallback {}/{} until its cooldown ends; the configured primary returns afterwards.",
                active.provider, active.model
            ));
        }
    }

    /// Records that the installed fallback produced a reply. The first such reply announces that the
    /// fallback served the request; later replies are silent.
    pub(in crate::agent) fn note_fallback_served(&mut self, ui: &mut dyn Ui) {
        let Some(fallback) = self.route.fallback.as_mut() else {
            return;
        };
        if fallback.served {
            return;
        }
        fallback.served = true;
        let active = self.auth_config.selection();
        ui.event(&crate::agent::ui::ui_event::UiEvent::new(
            crate::agent::ui::ui_event::EventKind::Model,
            format!(
                "Fallback {}/{} answered this request",
                active.provider, active.model
            ),
        ));
    }
}

/// `provider/model`, the way route events name a model.
pub(in crate::agent) fn route_name(selection: &crate::llm::model_config::ModelSelection) -> String {
    format!("{}/{}", selection.provider, selection.model)
}

/// The structured detail of a route change from `from` to `to`.
pub(in crate::agent) fn switch_detail(
    from: Option<String>,
    to: &crate::llm::model_config::ModelSelection,
    reason: crate::agent::ui::ui_event::SwitchReason,
) -> crate::agent::ui::ui_event::EventDetail {
    crate::agent::ui::ui_event::EventDetail::ModelSwitch {
        from,
        to: route_name(to),
        reason,
    }
}

#[cfg(test)]
mod tests;
