//! Canonical cross-platform capability probe contract shared by Engine, CLI/TUI, and Desktop.

use serde::{Deserialize, Serialize};

/// Whether a host capability is ready, degraded, unsupported, or missing prerequisites.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityState {
    Available,
    Degraded,
    RequiresSetup,
    Unsupported,
}

/// Structured status of one platform capability, with optional backend name and remediation.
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
