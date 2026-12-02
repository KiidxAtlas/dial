//! Role-specific readiness, distinct from catalog discovery and route availability.
use super::ModelEntry;
use crate::config::{paths::Layout, types::Config};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{Arc, atomic::AtomicBool},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Chat,
    Image,
    Embedding,
    Decision,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadinessState {
    Ready,
    NeedsSetup,
    Unverified,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    Metadata,
    Runtime,
    Route,
    Probe,
    Declared,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vision: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_to_image: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_edit: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_judgment: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_message_steering: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dimension: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Readiness {
    pub state: ReadinessState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
    /// Unix time in seconds, set by the caller when the role is explicitly verified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Capabilities>,
}

impl Readiness {
    pub fn new(state: ReadinessState, evidence: Evidence) -> Self {
        Self {
            state,
            reason_code: None,
            detail: None,
            evidence: Some(evidence),
            checked_at: None,
            capabilities: None,
        }
    }

    pub fn reason(mut self, code: &str, detail: impl Into<String>) -> Self {
        self.reason_code = Some(code.into());
        self.detail = Some(detail.into());
        self
    }

    pub fn with_capabilities(mut self, capabilities: Capabilities) -> Self {
        self.capabilities = Some(capabilities);
        self
    }
}

pub type RoleReadiness = BTreeMap<Role, Readiness>;

/// Inputs resolved by the RPC owner, rather than trusted from the requester.
pub struct VerifyContext<'a> {
    pub role: Role,
    pub entry: &'a ModelEntry,
    pub config: &'a Config,
    pub layout: &'a Layout,
    pub cancel: Arc<AtomicBool>,
}

/// Operation probe registered by the composition root. Do not expose provider response text,
/// paths, credentials or endpoints in returned readiness. Observe cancellation during the probe.
pub type RoleVerifier = fn(&VerifyContext<'_>) -> Readiness;

/// A caller-owned registry avoids process-global mutation and lets tests register fake probes.
#[derive(Default)]
pub struct RoleVerifiers(BTreeMap<Role, RoleVerifier>);

impl RoleVerifiers {
    pub fn register(&mut self, role: Role, verifier: RoleVerifier) {
        self.0.insert(role, verifier);
    }

    pub fn get(&self, role: Role) -> Option<RoleVerifier> {
        self.0.get(&role).copied()
    }
}
