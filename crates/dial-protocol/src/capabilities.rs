//! Canonical cross-platform capability probe contract shared by Engine, CLI/TUI, and Desktop.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Whether a capability is ready, degraded, unsupported, missing prerequisites, or not yet known.
///
/// Unknown capabilities stay `Unknown` until established by a probe or explicit declaration.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityState {
    Available,
    Degraded,
    RequiresSetup,
    Unsupported,
    #[default]
    Unknown,
}

/// Execution environment to which a capability probe or resolution applies.
///
/// Availability on `Host` does not establish availability inside `Sandbox`, `Container`,
/// `Remote`, `GuestVm`, or a specific `Worker`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvironmentScope {
    Host,
    Sandbox,
    Container,
    Remote,
    GuestVm,
    Worker,
}

/// Declared or probed model capabilities. Every field defaults to [`CapabilityState::Unknown`];
/// model names never silently promote a field to [`CapabilityState::Available`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelCapabilities {
    pub supports_tools: CapabilityState,
    pub supports_parallel_calls: CapabilityState,
    pub supports_images: CapabilityState,
    pub supports_reasoning_control: CapabilityState,
}

/// Structured status of one platform or runtime capability, with optional backend and remediation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityStatus {
    pub state: CapabilityState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
}

impl CapabilityStatus {
    pub fn available(backend: impl Into<String>) -> Self {
        Self {
            state: CapabilityState::Available,
            backend: Some(backend.into()),
            detail: None,
            remediation: None,
        }
    }

    pub fn degraded(
        backend: impl Into<String>,
        detail: impl Into<String>,
        remediation: Option<String>,
    ) -> Self {
        Self {
            state: CapabilityState::Degraded,
            backend: Some(backend.into()),
            detail: Some(detail.into()),
            remediation,
        }
    }

    pub fn requires_setup(detail: impl Into<String>, remediation: impl Into<String>) -> Self {
        Self {
            state: CapabilityState::RequiresSetup,
            backend: None,
            detail: Some(detail.into()),
            remediation: Some(remediation.into()),
        }
    }

    pub fn unsupported(detail: impl Into<String>) -> Self {
        Self {
            state: CapabilityState::Unsupported,
            backend: None,
            detail: Some(detail.into()),
            remediation: None,
        }
    }

    pub fn unknown(detail: Option<String>) -> Self {
        Self {
            state: CapabilityState::Unknown,
            backend: None,
            detail,
            remediation: None,
        }
    }
}

/// Scoped capability resolution shared by tool availability, prompts, providers, setup, and benchmarks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedCapabilities {
    pub scope: EnvironmentScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelCapabilities>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub runtimes: BTreeMap<String, CapabilityStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<PlatformCapabilities>,
}

/// Unified host capability snapshot exposed over `platform_capabilities` RPC and merged with
/// Desktop host capabilities (`webview_capture`, `vm_hypervisor`, `notifications`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformCapabilities {
    pub os: String,
    pub arch: String,
    pub sandbox: CapabilityStatus,
    pub pty: CapabilityStatus,
    pub local_inference: CapabilityStatus,
    pub webview_capture: CapabilityStatus,
    pub vm_hypervisor: CapabilityStatus,
    pub service_manager: CapabilityStatus,
    pub notifications: CapabilityStatus,
    /// Optional external `dial-learn` plugin capability slot.
    pub learn: CapabilityStatus,
}
