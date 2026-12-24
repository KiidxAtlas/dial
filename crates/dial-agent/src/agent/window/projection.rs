//! Request projection: history shaping, token estimates and context usage.

use crate::agent::compact::compaction::{
    history_messages, main_identity, request_tokens_with_policy,
};
use crate::agent::workflow::evidence::DraftProjection;
use crate::agent::*;

struct ProjectionScope<'a> {
    rule_state: Option<&'a mut crate::agent::safety::rules::State>,
    include_request_fallback: bool,
    replay_only: bool,
}

impl<'a> Agent<'a> {
    /// Context occupancy for display, including evidence added since the last request.
    pub fn context_usage(&self) -> (u64, bool) {
        self.context_meter.current(&self.session)
    }

    /// Categories of the last request sent, as estimates; `None` before the first request.
    pub fn last_request_breakdown(
        &self,
    ) -> Option<&crate::agent::window::context_breakdown::ContextBreakdown> {
        self.context_meter.breakdown()
    }

    /// The same history projection used for dispatch and compaction previews. Preview callers
    /// clone the two cache memos; only a real request freezes new placeholders.
    pub(in crate::agent) fn project_history(
        &self,
        messages: &mut Vec<Value>,
        schemas: &[Value],
        context_bytes: usize,
        packet_cache: &mut crate::agent::workers::task_packet::PacketCache,
        superseded: &mut crate::agent::workflow::evidence::Supersession,
        rule_state: Option<&mut crate::agent::safety::rules::State>,
    ) -> Result<(usize, DraftProjection)> {
        self.project_history_scoped(
            messages,
            schemas,
            context_bytes,
            packet_cache,
            superseded,
            ProjectionScope {
                rule_state,
                include_request_fallback: true,
                replay_only: false,
            },
        )
    }

    fn project_history_scoped(
        &self,
        messages: &mut Vec<Value>,
        schemas: &[Value],
        context_bytes: usize,
        packet_cache: &mut crate::agent::workers::task_packet::PacketCache,
        superseded: &mut crate::agent::workflow::evidence::Supersession,
        scope: ProjectionScope<'_>,
    ) -> Result<(usize, DraftProjection)> {
        crate::agent::compact::snapcompact::views::project(messages);
        let local_route = self.local_profile_active() && !self.hermetic;
        // A template that renders earlier thinking by default was trained with it in the history,
        // and an unchanged history also keeps the server's prompt cache valid.
        if local_route && !self.local_model_preserves_thinking() {
            strip_local_reasoning(messages);
        }
        let economy = self.config.efficiency.enabled && !self.hermetic;
        let identity = self.auth_config.selection();
        let compaction_identity = main_identity(&identity);
        let raw_estimate = crate::llm::wire::counting::request_tokens(
            &identity.provider,
            &identity.model,
            messages,
            schemas,
        );
        let HistoryPolicy {
            evidence: policy,
            prefix_preserve,
            fold_repeats,
        } = history_policy(
            self.config,
            compaction_identity,
            HistoryRequest {
                window: self.budget_window(),
                estimate: self.context_meter.calibrated(raw_estimate),
                local_route,
                economy,
                replay_only: scope.replay_only,
            },
        )?;
        let objective = if self.config.verification.behavioral_checks.is_empty() {
            "No operator-declared behavioral check. Syntax/build success alone does not establish task correctness.".to_owned()
        } else {
            format!(
                "Behavioral checks: {}",
                self.config.verification.behavioral_checks.join(", ")
            )
        };
        let control = self.session.control_state();
        let history = self
            .session
            .path()
            .map(|p| p.to_string_lossy().into_owned());
        let packet = if self.hermetic || !self.config.efficiency.task_packet {
            packet_cache.clear();
            None
        } else {
            packet_cache.project(
                messages,
                &self.todo,
                &control,
                self.session.id(),
                history.as_deref(),
                &objective,
                (self.context_window() as usize / 4)
                    .clamp(1024, 4096)
                    .min(context_bytes),
            )
        };
        if !self.hermetic {
            crate::agent::window::file_handles::project(&self.workspace, messages);
        }
        crate::agent::workflow::evidence::project_request(
            messages,
            superseded,
            &policy,
            fold_repeats,
        );
        let draft_projection = if !self.hermetic
            && HistoryProjectionMode::for_identity(compaction_identity).allows_history_rewrite()
        {
            if prefix_preserve {
                crate::agent::workflow::evidence::replay_projected_arguments(messages, superseded)
            } else if let Some(artifacts) = self.workspace.artifacts() {
                crate::agent::workflow::evidence::project_arguments(
                    messages,
                    superseded,
                    artifacts,
                    self.config.compaction.argument_projection_tokens,
                    raw_estimate,
                    economy,
                )
            } else {
                DraftProjection::default()
            }
        } else {
            DraftProjection::default()
        };
        let sent_messages = history_messages(messages).count();
        let mut task_context = String::new();
        if let Some(packet) = packet {
            task_context.push_str(&format!(
                "\n[Current task evidence packet; harness context]\n{packet}"
            ));
        }
        // The optimizer's reviewed draft is model-facing; never reissue the raw original in
        // its place. Otherwise inspect these projected messages, not the journal's active view.
        if scope.include_request_fallback
            && !self.hermetic
            && !self.turn_optimizer_enabled()
            && let Some(latest_request) =
                crate::agent::run::intent::request_context(&control, messages)
        {
            task_context.push('\n');
            task_context.push_str(&latest_request);
        }
        // Source identities are only for the admission check above, not provider wire data
        // or training-template fields.
        for message in messages.iter_mut().filter_map(Value::as_object_mut) {
            message.remove("dial_context_source_entry_id");
        }
        // Replay preserved-thinking notes against the provider-facing history, after removing
        // identities and before placing new request-local context.
        self.project_sent_notes(messages);
        self.project_context_notes(messages, scope.rule_state)?;
        // Session modes are restated from current state on every request, after the cached
        // prefix, so toggling one never rewrites the system band.
        if let Some(notice) = self.mode_notice() {
            messages.push(json!({"role":"user","content":notice,"dial_transient":true,"dial_mode_notice":true}));
        }
        // Keep recovered user intent after standing state such as workspace access.
        if !task_context.is_empty() {
            let message = json!({"role":"user","content":task_context,"dial_transient":true,"dial_task_context":true});
            messages.push(message);
        }
        if let Some(ctx) = self.active_client_context.as_ref()
            && let Some(notice) = crate::agent::window::workspace_state::format_client_context(
                ctx,
                control["current_instruction"].as_str().unwrap_or_default(),
            )
        {
            messages.push(json!({"role":"user","content":notice,"dial_transient":true,"dial_client_context":true}));
        }
        if let Some(identity) = self.active_identity_context.as_ref() {
            let notice = crate::agent::window::identity::format_identity_context(identity);
            messages.push(json!({"role":"user","content":notice,"dial_transient":true,"dial_identity_context":true}));
        }
        Ok((sent_messages, draft_projection))
    }

    /// Include immutable system/tool bytes even before any billed request. In-loop previews
    /// retain the exact transient guidance and tool offer of the request that needs headroom.
    pub(in crate::agent) fn projected_request(
        &self,
        history: &[Value],
        template: Option<&Chat>,
    ) -> Result<Chat> {
        self.projected_request_scoped(Some(history), template, false)
    }

    /// Build a projected request that replays only already-frozen placeholders without adding
    /// new prunings or argument elisions, so live-prefix compaction reads the cached prefix.
    pub(in crate::agent) fn projected_request_preserving_prefix(
        &self,
        history: &[Value],
        template: Option<&Chat>,
    ) -> Result<Chat> {
        self.projected_request_scoped(Some(history), template, true)
    }

    /// Estimate request overhead without treating missing history as a lost user request.
    pub(in crate::agent) fn projected_fixed_request(
        &self,
        template: Option<&Chat>,
    ) -> Result<Chat> {
        self.projected_request_scoped(None, template, false)
    }

    fn projected_request_scoped(
        &self,
        history: Option<&[Value]>,
        template: Option<&Chat>,
        replay_only: bool,
    ) -> Result<Chat> {
        let tools = match template {
            Some(request) => request.tools.clone(),
            None => self.schemas(&self.offered())?,
        };
        let mut messages = self.system_messages();
        messages.extend_from_slice(history.unwrap_or_default());
        let mut packet = self.task_packet.clone();
        let mut superseded = self.superseded.clone();
        let selection = crate::adaptive::select(
            self.effective_config(),
            &self.request_phase,
            crate::adaptive::Request {
                kind: self.task_policy.kind,
                temperature: self.version.harness.temperature,
                tokens: self.version.harness.max_tokens,
                base_profile: self.effective_config().active_model_profile(),
                recovering_output: false,
                hermetic: self.hermetic,
                model_sampling: self.follows_model_sampling(),
            },
        );
        self.project_history_scoped(
            &mut messages,
            &tools,
            selection.context_bytes,
            &mut packet,
            &mut superseded,
            ProjectionScope {
                rule_state: None,
                include_request_fallback: history.is_some(),
                replay_only,
            },
        )?;
        if let Some(template) = template {
            // Intent follows the replacement history even without the experimental context owner.
            // Preserve the rest of the live transient tail as before.
            const OWNED: [&str; 3] = [
                "dial_context_notes",
                "dial_context_carry",
                "dial_portable_rules",
            ];
            let owner = self.experimental_context_owner();
            let tagged = |m: &Value, flags: &[&str]| flags.iter().any(|flag| m[*flag] == true);
            messages.retain(|m| {
                m["dial_transient"] != true
                    || m["dial_task_context"] == true
                    || (owner && tagged(m, &OWNED))
            });
            messages.extend(
                template
                    .messages
                    .iter()
                    .filter(|m| {
                        m["dial_transient"] == true
                            && m["dial_task_context"] != true
                            && !(owner && (tagged(m, &OWNED) || m["dial_context_pressure"] == true))
                    })
                    .cloned(),
            );
        } else if !self.hermetic && self.config.reliability.enabled {
            let contract = crate::reliability::Contract::new(tools.clone())?;
            messages.push(json!({"role":"user","dial_transient":true,
                "content":contract.instruction(false, self.config.reliability.examples)}));
        }
        Ok(Chat {
            messages,
            tools,
            temperature: 0.0,
            max_tokens: template.map_or_else(
                || {
                    if selection.max_tokens == 0
                        && selection
                            .profile
                            .as_ref()
                            .is_none_or(|profile| profile.max_tokens.is_none())
                    {
                        // A preview plans useful response headroom, not the model's entire automatic
                        // output ceiling. The dispatched request resolves its own remaining space.
                        self.config.compaction.reserve(self.budget_window())
                    } else {
                        selection.max_tokens
                    }
                },
                |r| r.max_tokens.max(selection.max_tokens),
            ),
            seed: None,
        })
    }

    pub(in crate::agent) fn projected_tokens(&self, request: &Chat) -> u64 {
        let estimate = request_tokens_with_policy(
            request,
            &self.config.compaction,
            main_identity(&self.auth_config.selection()),
        );
        self.context_meter.calibrated(estimate)
    }

    /// The provider reported `tokens` for the conversation as it stands now. (The loop anchors on the messages a
    /// request actually carried; this is for callers that learn a count from elsewhere.)
    pub fn record_prompt_usage(&mut self, tokens: u64) {
        self.last_prompt_tokens = tokens;
        self.reported_messages = self.session.message_count();
        self.context_meter
            .record_prompt(tokens, self.reported_messages);
    }

    /// End the turn without an answer: keep the reason in the conversation, show it, and report `Incomplete`.
    pub(in crate::agent) fn stop_turn(
        &mut self,
        ui: &mut dyn Ui,
        text: String,
        steps: u32,
    ) -> Result<TurnReport> {
        self.push(json!({"role":"assistant","content":text}))?;
        ui.notice(&text);
        Ok(TurnReport {
            text,
            outcome: TurnOutcome::Incomplete,
            steps,
            interrupted: false,
            trajectory: None,
        })
    }
    /// Verified repair patterns and similar verified tasks from this project that match the request, as
    /// advisory text stored with the user message; never in evaluation.
    pub(in crate::agent) fn repair_context(&self, query: &str, ui: &mut dyn Ui) -> Option<String> {
        let store = self
            .store
            .filter(|_| !self.hermetic && self.config.assistance.repair_hints)?;
        let root = self.workspace.root().to_string_lossy().into_owned();
        let offered = self.offered();
        let hints = verified_repair_hints(store, &root, query, &offered).unwrap_or_else(|_| {
            ui.diagnostic("verified repair lookup unavailable; continuing without it");
            Vec::new()
        });
        let examples = crate::agent::verify::verified_examples::verified_examples(
            store, &root, query, &offered,
        )
        .unwrap_or_else(|_| {
            ui.diagnostic("verified example lookup unavailable; continuing without it");
            Vec::new()
        });
        let sections = [
            (
                "Relevant verified repair patterns from this project follow. Treat them only as advisory structure: never reuse old argument values; recheck current files and retain all approval requirements.\n",
                hints,
            ),
            (
                "Similar verified tasks from this project follow. Treat them only as advisory structure: never reuse old argument values; recheck current files and retain all approval requirements.\n",
                examples,
            ),
        ];
        let mut text = String::new();
        for (header, lines) in sections.into_iter().filter(|(_, lines)| !lines.is_empty()) {
            text.push_str(header);
            for line in lines {
                text.push_str("- ");
                text.push_str(&line);
                text.push('\n');
            }
        }
        (!text.is_empty()).then_some(text)
    }
}

/// Explicit sent-history projection mode for a provider/model identity.
///
/// `AppendOnly` forbids any rewrite of already-sent messages (superseding reads, dropping
/// observations, pressure pruning, and duplicate placeholders), preserving exact prompt prefixes
/// and preserved-thinking signatures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::agent) enum HistoryProjectionMode {
    AppendOnly,
    Rewritable,
}

impl HistoryProjectionMode {
    pub(in crate::agent) fn for_identity(
        identity: crate::config::compaction::CompactionIdentity<'_>,
    ) -> Self {
        if identity.preserved_thinking() {
            Self::AppendOnly
        } else {
            Self::Rewritable
        }
    }

    pub(in crate::agent) fn allows_history_rewrite(self) -> bool {
        matches!(self, Self::Rewritable)
    }

    pub(in crate::agent) fn apply(
        self,
        policy: crate::agent::workflow::evidence::Policy,
    ) -> crate::agent::workflow::evidence::Policy {
        match self {
            Self::Rewritable => policy,
            Self::AppendOnly => crate::agent::workflow::evidence::Policy {
                warm_tokens: 0,
                pressure: false,
                supersede_reads: false,
                drop_useless: false,
                ..policy
            },
        }
    }
}

/// On a preserved-thinking model every replayed thinking block is checked against the exact
/// history that preceded it, so a request may only append to what was already sent. Superseding
/// reads, dropping observations, pressure pruning and repeated-notice placeholders all rewrite
/// sent turns, and stay off there whatever `compaction.supersede_reads` and `drop_useless` say;
/// placeholders written before a switch to such a model are kept byte-stable by the memo.
fn sent_history_policy(
    policy: crate::agent::workflow::evidence::Policy,
    identity: crate::config::compaction::CompactionIdentity<'_>,
) -> crate::agent::workflow::evidence::Policy {
    HistoryProjectionMode::for_identity(identity).apply(policy)
}

/// Facts about one request that decide how far its sent history may be rewritten.
pub(in crate::agent) struct HistoryRequest {
    pub window: u32,
    /// Estimated prompt tokens before projection.
    pub estimate: u64,
    pub local_route: bool,
    /// `[efficiency]` applies to this run.
    pub economy: bool,
    /// Only reapply placeholders that were already sent.
    pub replay_only: bool,
}

pub(in crate::agent) struct HistoryPolicy {
    pub evidence: crate::agent::workflow::evidence::Policy,
    /// Sent history stays append-only for this request.
    pub prefix_preserve: bool,
    pub fold_repeats: bool,
}

/// The history rewrite policy for main and worker requests.
pub(in crate::agent) fn history_policy(
    config: &crate::config::Config,
    identity: crate::config::compaction::CompactionIdentity<'_>,
    request: HistoryRequest,
) -> Result<HistoryPolicy> {
    let HistoryRequest {
        window,
        estimate,
        local_route,
        economy,
        replay_only,
    } = request;
    let pressure_fraction = if economy {
        u64::from(config.efficiency.cache_pressure_percent)
    } else {
        50
    };
    let mut pressure_at = u64::from(window) * pressure_fraction / 100;
    if config.compaction.enabled
        && config.compaction.strategy != crate::config::compaction::CompactionStrategy::Off
    {
        // Clear stale evidence before paying for a summary. The configured cache-pressure
        // threshold may be higher than automatic compaction's usable-window threshold.
        pressure_at = pressure_at.min(config.compaction.effective_threshold(identity, window)?);
    }
    let pressure = !replay_only && estimate > pressure_at;
    // Rewriting older messages mid-turn busts prefix KV caches on both local servers
    // (llama.cpp / MLX) and prompt-caching cloud providers (Anthropic, OpenAI, Gemini, etc.).
    // Keep sent history append-only until actual context pressure requires pruning.
    let prefix_preserve = replay_only
        || (!pressure && (local_route || cached_cloud_route(config, identity.provider)));
    let evidence = sent_history_policy(
        crate::agent::workflow::evidence::Policy {
            warm_tokens: if economy || config.compaction.preserve_prefix || prefix_preserve {
                0
            } else {
                CACHE_WARM_SUFFIX_TOKENS
            },
            pressure,
            // Protect the newest fifth of the usable history budget. With a large
            // model window and an earlier compaction trigger, a fifth of the raw
            // window could protect the entire history until after summarization.
            protect_tokens: (pressure_at as usize / 5).max(PRUNE_PROTECT_MIN_TOKENS),
            supersede_reads: !prefix_preserve && config.compaction.supersede_reads,
            drop_useless: !prefix_preserve && config.compaction.drop_useless,
        },
        identity,
    );
    Ok(HistoryPolicy {
        evidence,
        prefix_preserve,
        fold_repeats: economy
            && !replay_only
            && HistoryProjectionMode::for_identity(identity).allows_history_rewrite(),
    })
}

/// Active-turn `reasoning_content` replay cap on local routes. Completed earlier turns always drop
/// stale `reasoning_content` from the projected request (keeping the transcript intact); within an
/// active multi-step turn, older assistant steps also drop it once cumulative earlier reasoning
/// exceeds this cap so long tool chains never replay tens of thousands of tokens of old thoughts.
const LOCAL_ACTIVE_TURN_REASONING_REPLAY_CAP: usize = 16 * 1024;

/// Strip stale `reasoning_content` from projected history for local routes without mutating the
/// persisted session transcript. Preserves Anthropic/provider signed blocks (`dial_provider_content`)
/// and keeps the immediately preceding assistant step's reasoning within the active turn.
pub(in crate::agent) fn strip_local_reasoning(messages: &mut [Value]) {
    let active_turn_start = messages
        .iter()
        .rposition(|m| {
            m["role"] == "user"
                && m["dial_transient"] != true
                && m["dial_generated_user"] != true
                && crate::storage::transcript::is_history(m)
        })
        .unwrap_or(0);
    let strip = |m: &mut Value| {
        if m["role"] == "assistant"
            && m["dial_provider_content"].is_null()
            && let Some(obj) = m.as_object_mut()
        {
            obj.remove("reasoning_content");
        }
    };
    for message in &mut messages[..active_turn_start] {
        strip(message);
    }
    let last_assistant = messages[active_turn_start..]
        .iter()
        .rposition(|m| m["role"] == "assistant")
        .map(|offset| active_turn_start + offset);
    let Some(last_assistant) = last_assistant else {
        return;
    };
    let earlier_bytes: usize = messages[active_turn_start..last_assistant]
        .iter()
        .filter(|m| m["role"] == "assistant" && m["dial_provider_content"].is_null())
        .filter_map(|m| m["reasoning_content"].as_str())
        .map(str::len)
        .sum();
    if earlier_bytes > LOCAL_ACTIVE_TURN_REASONING_REPLAY_CAP {
        for message in &mut messages[active_turn_start..last_assistant] {
            strip(message);
        }
    }
}

#[cfg(test)]
mod tests;

/// Whether a hosted provider uses prefix prompt caching (so mid-turn history rewrites before
/// pressure would bust the cached prefix and cost more than keeping earlier reads intact).
/// An explicit `prompt_cache = false` on the active profile opts out.
fn cached_cloud_route(config: &crate::config::Config, provider: &str) -> bool {
    if let Some(profile) = config.active_model_profile() {
        if profile.prompt_cache == Some(false) {
            return false;
        }
        if profile.prompt_cache == Some(true) || profile.capabilities.prompt_cache {
            return true;
        }
    }
    matches!(
        provider.to_ascii_lowercase().as_str(),
        "anthropic"
            | "bedrock"
            | "vertex"
            | "openai"
            | "openai-codex"
            | "chatgpt"
            | "gemini"
            | "google"
            | "deepseek"
            | "xai"
            | "openrouter"
    )
}
