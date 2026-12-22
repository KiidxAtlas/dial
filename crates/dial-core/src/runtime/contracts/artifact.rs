//! Canonical artifact identity and metadata contract shared across storage, tools, RPC, and UI.
//!
//! Callers identify artifacts through typed metadata rather than parsing filenames, Markdown links,
//! or tool-output prefixes. Storage and privacy classes remain explicit and non-interchangeable.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

/// Opaque identifier for a retained artifact (typically a lowercase hex SHA-256 digest).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ArtifactId(String);

impl ArtifactId {
    /// Construct a validated artifact identifier (non-empty ASCII identifier, up to 256 bytes).
    ///
    /// # Errors
    /// Returns an error if `value` is empty, oversized, or contains unsafe characters.
    pub fn new(value: impl Into<String>) -> Result<Self> {
        let value = value.into();
        ensure!(
            !value.is_empty() && value.len() <= 256,
            "artifact id must contain 1..=256 bytes"
        );
        ensure!(
            value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':')),
            "artifact id contains invalid characters"
        );
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// How an artifact entered Dial.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactOrigin {
    WorkspaceFile,
    UserAttachment,
    ToolOutput,
    Screenshot,
    Audio,
    GeneratedImage,
    Document,
    Diff,
    VerificationReport,
    BenchmarkResult,
}

/// Explicit storage and privacy class. Distinct classes are never silently equated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyClass {
    WorkspacePublic,
    UserSupplied,
    SessionPrivate,
    CredentialRestricted,
    Ephemeral,
}

/// Where an artifact's bytes live.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ArtifactLocation {
    Spool { uri: String },
    Workspace { relative_path: String },
    ExternalRef { uri: String },
}

/// Monotonic or content-hash version descriptor for freshness checks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ArtifactVersion {
    Sha256 { digest: String },
    Revision { value: u64 },
}

/// Canonical metadata for any Dial artifact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactMeta {
    pub id: ArtifactId,
    pub content_type: String,
    pub size: u64,
    pub origin: ArtifactOrigin,
    pub privacy: PrivacyClass,
    pub location: ArtifactLocation,
    pub version: ArtifactVersion,
}

impl ArtifactMeta {
    /// Validate metadata bounds without reading or authorizing access to underlying bytes.
    ///
    /// # Errors
    /// Returns an error if `content_type`, `location`, or `version` violate structural bounds.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.content_type.trim().is_empty() && self.content_type.len() <= 256,
            "artifact content_type must contain 1..=256 bytes"
        );
        match &self.location {
            ArtifactLocation::Spool { uri } | ArtifactLocation::ExternalRef { uri } => {
                ensure!(
                    !uri.trim().is_empty() && uri.len() <= 4096,
                    "artifact location uri must contain 1..=4096 bytes"
                );
            }
            ArtifactLocation::Workspace { relative_path } => {
                ensure!(
                    !relative_path.is_empty() && relative_path.len() <= 4096,
                    "artifact relative_path must contain 1..=4096 bytes"
                );
                ensure!(
                    !relative_path.starts_with('/') && !relative_path.contains(".."),
                    "artifact workspace path must be relative without parent traversal"
                );
            }
        }
        if let ArtifactVersion::Sha256 { digest } = &self.version {
            ensure!(
                digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
                "artifact sha256 version must be 64 hex characters"
            );
        }
        Ok(())
    }

    /// Canonical reference URI (`artifact://<id>`).
    pub fn uri(&self) -> String {
        format!("artifact://{}", self.id.as_str())
    }
}

#[cfg(test)]
mod tests;
