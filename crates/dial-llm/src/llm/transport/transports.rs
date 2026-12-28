//! Route a single chat exchange to a provider adapter or a standard HTTP proxy.
use super::model_config::ApiProtocol;
use super::profiles::ModelProfile;
use super::{Chat, Endpoint, Reply, StreamEvent};
use anyhow::{Result, bail};
use serde_json::Value;
#[cfg(test)]
use std::sync::{Arc, atomic::AtomicBool};

/// One resolved provider route for an extended transport.
pub(in crate::llm) struct Route<'a> {
    pub protocol: ApiProtocol,
    /// Structurally validated base URL (selection base, or the OAuth grant's plan endpoint).
    pub base_url: &'a str,
    pub model: &'a str,
    /// API key / bearer credential from config, env, saved key or OAuth access token.
    pub auth: Option<&'a str>,
    /// Stable account identity for OAuth grants; never secret credential material.
    pub account_id: Option<&'a str>,
    /// Operator custom headers followed by OAuth-provided headers.
    pub headers: &'a [(&'a str, &'a str)],
    /// Google Cloud project from an OAuth grant (Vertex project fallback).
    pub project_id: Option<&'a str>,
    /// Whether operator policy allows HTTP endpoints.
    pub allow_insecure: bool,
    /// Workspace directory for transports that run a local agent process (`agy`).
    pub cwd: Option<&'a std::path::Path>,
    /// Durable owner conversation id, when the caller has one.
    pub session_id: Option<&'a str>,
    /// Stable id for this logical request across transport retries.
    pub request_id: Option<&'a str>,
    /// Live approval mode for transports that run a local agent process (`agy`).
    pub approval: Option<&'a crate::config::types::LiveApproval>,
}

pub(in crate::llm) type OnText<'a, 'b> = &'a mut Option<&'b mut dyn FnMut(&str) -> bool>;

/// One attempt, including the exact request profile, cancellation flag and event sinks.
/// Keep these together when a route rewrites the endpoint or substitutes a shaped chat.
pub(in crate::llm) struct Exchange<'a, 'b> {
    pub req: &'a Chat,
    pub limits: super::Limits,
    pub profile: Option<&'a ModelProfile>,
    /// Reasoning markers of the local model's own chat template (`template_framing`).
    pub framing: Option<&'a crate::llm::markup::ReasoningFraming>,
    pub on_text: OnText<'a, 'b>,
    pub on_event: &'a mut dyn FnMut(&StreamEvent) -> bool,
}

impl<'a, 'b> Exchange<'a, 'b> {
    #[cfg(test)]
    pub(in crate::llm) fn test(
        req: &'a Chat,
        timeout_secs: u64,
        on_text: OnText<'a, 'b>,
        on_event: &'a mut dyn FnMut(&StreamEvent) -> bool,
    ) -> Self {
        Self {
            req,
            limits: super::Limits {
                timeout_secs,
                interrupt: Arc::new(AtomicBool::new(false)),
            },
            profile: None,
            framing: None,
            on_text,
            on_event,
        }
    }

    /// A route-specific chat may live only for the duration of the send.
    pub(in crate::llm) fn with_chat<'c>(self, req: &'c Chat) -> Exchange<'c, 'b>
    where
        'a: 'c,
    {
        Exchange {
            req,
            limits: self.limits,
            profile: self.profile,
            framing: self.framing,
            on_text: self.on_text,
            on_event: self.on_event,
        }
    }

    /// For adapters that can retry before publishing output. Both attempts share cancellation.
    pub(in crate::llm) fn reborrow(&mut self) -> Exchange<'_, 'b> {
        Exchange {
            req: self.req,
            limits: super::Limits {
                timeout_secs: self.limits.timeout_secs,
                interrupt: self.limits.interrupt.clone(),
            },
            profile: self.profile,
            framing: self.framing,
            on_text: self.on_text,
            on_event: self.on_event,
        }
    }

    pub(in crate::llm) fn extended(self, route: &Route<'_>) -> Result<Reply> {
        match route.protocol {
            ApiProtocol::Bedrock => super::bedrock::exchange(route, self),
            ApiProtocol::Vertex => super::vertex::exchange_gemini(route, self),
            ApiProtocol::VertexAnthropic => super::vertex::exchange_anthropic(route, self),
            ApiProtocol::AzureResponses => super::azure::exchange(route, self),
            ApiProtocol::Copilot => super::copilot::exchange(route, self),
            ApiProtocol::GitlabDuo => super::gitlab_duo::exchange(route, self),
            ApiProtocol::GitlabDuoAgent => super::gitlab_duo_agent::exchange(route, self),
            ApiProtocol::FactoryDroid => super::factory_droid::exchange(route, self),
            ApiProtocol::DevinAgent => super::devin::exchange(route, self),
            ApiProtocol::Cursor => super::cursor::exchange(route, self),
            ApiProtocol::AgyAcp => super::agy::exchange(route, self),
            other => bail!("{} is served by the built-in transports", other.as_str()),
        }
    }
}

/// Model-selected proxy protocols. The URL is always the full request URL, including
/// Factory's Gemini endpoint (which must not receive a Google model path).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::llm) enum Wire {
    ChatCompletions,
    Responses,
    Anthropic,
    Gemini,
}

impl Wire {
    /// Copilot and Duo use bearer auth even for Messages. Factory supplies its own
    /// Authorization header and passes no credential to the underlying protocol.
    pub(in crate::llm) fn proxy(
        self,
        endpoint: Endpoint<'_>,
        call: Exchange<'_, '_>,
    ) -> Result<Reply> {
        match self {
            Self::ChatCompletions => super::provider::exchange(endpoint, call),
            Self::Responses => super::responses::exchange_api(endpoint, call, None),
            Self::Gemini => super::gemini::exchange_at(endpoint, call, None),
            Self::Anthropic => {
                let mut headers = endpoint.headers.to_vec();
                let bearer;
                if let Some(token) = endpoint.auth {
                    bearer = format!("Bearer {token}");
                    headers.push(("Authorization", &bearer));
                }
                super::provider::anthropic_exchange(
                    Endpoint {
                        auth: None,
                        headers: &headers,
                        ..endpoint
                    },
                    call,
                    None,
                )
            }
        }
    }
}

/// Body hook applied after Dial builds the Messages body.
pub(in crate::llm) type AnthropicShape<'a> = &'a dyn Fn(&mut Value) -> Result<()>;

/// Request URL for `protocol` at `base` (used when an OAuth grant overrides the base URL).
pub(in crate::llm) fn route_url(
    protocol: ApiProtocol,
    base: &str,
    allow_insecure: bool,
) -> Result<String> {
    let completions = super::provider::endpoint_url(base, allow_insecure)?;
    Ok(match protocol {
        ApiProtocol::ChatCompletions => completions,
        ApiProtocol::Anthropic => super::provider::anthropic_url(base, allow_insecure)?,
        ApiProtocol::Responses => {
            completions.trim_end_matches("/chat/completions").to_owned() + "/responses"
        }
        _ => base.trim_end_matches('/').to_owned(),
    })
}

#[cfg(test)]
mod tests;
