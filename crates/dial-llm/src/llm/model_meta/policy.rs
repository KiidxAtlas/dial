//! Resolved provider policy. Transport mechanics consume these decisions; provider descriptors
//! and exact-model catalog records remain the source of capabilities, never name heuristics.
use super::{
    catalog::ModelMetadata,
    model_config::ApiProtocol,
    profiles::{ModelProfile, OutputLimit, StructuredOutput, ThinkingFormat},
};
use serde::Deserialize;
use std::{borrow::Cow, collections::BTreeMap, sync::LazyLock};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ProviderPolicy {
    protocol: Option<ApiProtocol>,
    service_tiers: Vec<String>,
    fast_tier: Option<String>,
    structured_output: Option<StructuredOutput>,
    /// Chat Completions thinking controls; unset is OpenAI `reasoning_effort`.
    thinking_format: Option<ThinkingFormat>,
    /// Exact model ids on this provider whose thinking controls differ from `thinking_format`.
    model_thinking_formats: BTreeMap<String, ThinkingFormat>,
    /// `false` when the host serves streamed usage without, and does not document,
    /// `stream_options.include_usage`.
    stream_usage: Option<bool>,
    /// `false` when the host rejects an assistant `reasoning_content` field in history.
    replay_reasoning_content: Option<bool>,
    /// The host requires tool-call ids of exactly nine ASCII letters and digits (Mistral).
    nine_char_tool_ids: bool,
    /// How the host names a bare catalog model id on the wire; unset sends it unchanged.
    wire_model_id: Option<WireModelId>,
    /// The output allowance field the host documents; unset is `max_tokens`.
    output_limit: Option<OutputLimit>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policies {
    schema_version: u32,
    default_image_edge: u32,
    providers: BTreeMap<String, ProviderPolicy>,
}
static POLICIES: LazyLock<Policies> = LazyLock::new(|| {
    let policies: Policies = serde_json::from_str(include_str!("policy.json"))
        .expect("bundled provider policy must be valid");
    assert_eq!(
        policies.schema_version, 1,
        "unsupported provider policy version"
    );
    assert!(policies.default_image_edge > 0);
    policies
});
pub fn protocol(provider: &str) -> ApiProtocol {
    POLICIES
        .providers
        .get(provider)
        .and_then(|policy| policy.protocol)
        .or_else(|| super::catalog::builtin_provider(provider).map(|provider| provider.protocol))
        .unwrap_or(ApiProtocol::ChatCompletions)
}
pub fn service_tier<'a>(provider: &str, tier: &'a str) -> Option<&'a str> {
    POLICIES
        .providers
        .get(provider)
        .is_some_and(|policy| policy.service_tiers.iter().any(|allowed| allowed == tier))
        .then_some(tier)
}
pub fn fast_mode(provider: &str, tier: &str) -> bool {
    POLICIES
        .providers
        .get(provider)
        .and_then(|policy| policy.fast_tier.as_deref())
        == Some(tier)
}
pub fn structured_output(provider: &str) -> StructuredOutput {
    POLICIES
        .providers
        .get(provider)
        .and_then(|policy| policy.structured_output)
        .unwrap_or(StructuredOutput::Disabled)
}
pub fn image_edge() -> u32 {
    POLICIES.default_image_edge
}
/// Chat Completions thinking controls for an exact provider model: an exact-model entry, else the
/// provider's format, else OpenAI `reasoning_effort`.
pub fn thinking_format(provider: &str, model: &str) -> ThinkingFormat {
    POLICIES
        .providers
        .get(provider)
        .and_then(|policy| {
            policy
                .model_thinking_formats
                .get(model)
                .copied()
                .or(policy.thinking_format)
        })
        .unwrap_or_default()
}

/// How a host names a bare catalog model id on the wire, when its public id is not the wire id.
/// Ids that already carry a namespace (`/`) are the host's own names and are sent unchanged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WireModelId {
    #[default]
    Raw,
    /// Fireworks resource names: `accounts/fireworks/models/<id>` with version dots spelled `p`
    /// (`kimi-k2.6` is `kimi-k2p6`); a `-fast` id is its serving-path router under
    /// `accounts/fireworks/routers/`.
    Fireworks,
    /// ClinePass subscription models live in the gateway's `cline-pass/` namespace.
    ClinePass,
}
impl WireModelId {
    pub fn apply(self, model: &str) -> Cow<'_, str> {
        if self == Self::Raw || model.is_empty() || model.contains('/') {
            return Cow::Borrowed(model);
        }
        match self {
            Self::Raw => Cow::Borrowed(model),
            Self::ClinePass => Cow::Owned(format!("cline-pass/{model}")),
            Self::Fireworks => {
                let bytes = model.as_bytes();
                let digit =
                    |i: Option<usize>| i.and_then(|i| bytes.get(i)).is_some_and(u8::is_ascii_digit);
                let id: String = model
                    .char_indices()
                    .map(|(i, c)| {
                        if c == '.' && digit(i.checked_sub(1)) && digit(Some(i + 1)) {
                            'p'
                        } else {
                            c
                        }
                    })
                    .collect();
                let namespace = if id.ends_with("-fast") {
                    "routers"
                } else {
                    "models"
                };
                Cow::Owned(format!("accounts/fireworks/{namespace}/{id}"))
            }
        }
    }
}

/// Chat Completions wire rules for one route, resolved from provider policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChatWire {
    /// Send `stream_options.include_usage` on streamed requests.
    pub stream_usage: bool,
    /// Keep `reasoning_content` on replayed assistant messages.
    pub replay_reasoning_content: bool,
    /// Rewrite tool-call ids to nine ASCII letters and digits.
    pub nine_char_tool_ids: bool,
    /// The wire spelling of a bare catalog model id.
    pub wire_model_id: WireModelId,
    /// The field that carries the output allowance.
    pub output_limit: OutputLimit,
}
impl Default for ChatWire {
    fn default() -> Self {
        Self {
            stream_usage: true,
            replay_reasoning_content: true,
            nine_char_tool_ids: false,
            wire_model_id: WireModelId::Raw,
            output_limit: OutputLimit::MaxTokens,
        }
    }
}
impl ChatWire {
    /// The rules for the profiled provider when policy records it, else for the built-in
    /// provider whose endpoint serves `url` (so an unprofiled request to a known host still
    /// follows that host's rules). Unknown hosts keep the OpenAI defaults.
    pub fn for_route(provider: Option<&str>, url: &str) -> Self {
        let recorded = provider.and_then(|id| POLICIES.providers.get(id));
        let policy = recorded.or_else(|| {
            super::catalog::providers_for_url(url)
                .into_iter()
                .find_map(|builtin| POLICIES.providers.get(builtin.id.as_str()))
        });
        let Some(policy) = policy else {
            return Self::default();
        };
        Self {
            stream_usage: policy.stream_usage.unwrap_or(true),
            replay_reasoning_content: policy.replay_reasoning_content.unwrap_or(true),
            nine_char_tool_ids: policy.nine_char_tool_ids,
            wire_model_id: policy.wire_model_id.unwrap_or_default(),
            output_limit: policy.output_limit.unwrap_or_default(),
        }
    }
}

/// Initial local allowance when neither the operator nor the model declares a limit.
/// This is not a model maximum: truncation recovery can ask for more.
pub fn local_output_fallback(context_window: u32) -> u32 {
    (context_window / 4).clamp(1024, 32_768)
}

/// One resolution used by request budgeting and capability consumers. Operator profiles take
/// precedence over live metadata, which takes precedence over exact catalog records.
#[derive(Debug, Clone)]
pub struct ResolvedModel {
    pub context_window: u32,
    /// Absent when the only value available is the internal minimum, not a known limit.
    pub stated_context_window: Option<u32>,
    pub max_output_tokens: u32,
    /// The output maximum an operator profile, live metadata or exact catalog record states;
    /// `None` when `max_output_tokens` is only the context-derived fallback.
    pub stated_max_output_tokens: Option<u32>,
    pub vision: Option<bool>,
    /// Native audio/video input; `None` is unknown, which never sends media natively.
    pub audio: Option<bool>,
    pub video: Option<bool>,
    pub tools: Option<bool>,
}
impl ResolvedModel {
    pub fn resolve(
        provider: &str,
        model: &str,
        profile: Option<&ModelProfile>,
        metadata: &ModelMetadata,
        context_fallback: u32,
    ) -> Self {
        let exact = super::catalog::bundled_model(provider, model);
        let stated_context_window = profile
            .and_then(|profile| profile.context_window)
            .filter(|window| *window > 0)
            .or_else(|| (context_fallback > 0).then_some(context_fallback))
            .or_else(|| exact.as_ref().and_then(|model| model.context_window));
        let context_window = stated_context_window.unwrap_or(1);
        let stated_max_output_tokens = profile
            .and_then(|profile| profile.max_tokens)
            .filter(|limit| *limit > 0)
            .or(metadata.max_output_tokens.filter(|limit| *limit > 0))
            .or_else(|| exact.as_ref().and_then(|model| model.max_output_tokens));
        let max_output_tokens =
            stated_max_output_tokens.unwrap_or_else(|| (context_window / 8).clamp(1024, 8192));
        Self {
            context_window,
            stated_context_window,
            max_output_tokens,
            stated_max_output_tokens,
            vision: profile
                .and_then(|profile| profile.capabilities.vision)
                .or(metadata.vision)
                .or_else(|| exact.as_ref().map(|model| model.vision)),
            audio: profile
                .and_then(|profile| profile.capabilities.audio)
                .or(metadata.audio)
                .or_else(|| exact.as_ref().map(|model| model.audio)),
            video: profile
                .and_then(|profile| profile.capabilities.video)
                .or(metadata.video)
                .or_else(|| exact.as_ref().map(|model| model.video)),
            tools: profile
                .and_then(|profile| profile.capabilities.tools)
                .or(metadata.tools)
                .or_else(|| exact.as_ref().and_then(|model| model.metadata().tools)),
        }
    }
    pub fn output_budget(&self, requested: u32) -> u32 {
        if requested == 0 {
            self.max_output_tokens
        } else {
            requested
        }
    }
}

#[cfg(test)]
mod tests;
