//! Stable machine error codes for failed RPC requests (protocol 2 `error.code`).

use serde::{Deserialize, Serialize};

/// Stable machine code of a failed request (protocol 2 `error.code`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// Another operation owns the session, or a queue is full. Retry after it settles.
    Busy,
    /// The request is malformed or a value is out of range. Retrying unchanged fails again.
    InvalidParams,
    /// The targeted turn, approval or question is not (or no longer) pending.
    NotPending,
    /// The named session, model or other target does not exist.
    NotFound,
    /// A session-change hook or policy vetoed the request.
    Refused,
    /// The target changed since the client read it (a stale review token), or the change overlaps
    /// other work and needs explicit confirmation. Re-read, then retry deliberately.
    Conflict,
    /// The endpoint does not serve this method.
    UnknownMethod,
    /// `hello` asked only for versions this build does not serve.
    UnsupportedProtocolVersion,
    /// The engine hit an internal fault (for example the actor panicked).
    InternalError,
    /// Any other failure; read the message.
    Failed,
}

impl ErrorCode {
    /// Every code, in documentation order.
    pub const ALL: &'static [ErrorCode] = &[
        Self::Busy,
        Self::InvalidParams,
        Self::NotPending,
        Self::NotFound,
        Self::Refused,
        Self::Conflict,
        Self::UnknownMethod,
        Self::UnsupportedProtocolVersion,
        Self::InternalError,
        Self::Failed,
    ];

    /// The wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::InvalidParams => "invalid_params",
            Self::NotPending => "not_pending",
            Self::NotFound => "not_found",
            Self::Refused => "refused",
            Self::Conflict => "conflict",
            Self::UnknownMethod => "unknown_method",
            Self::UnsupportedProtocolVersion => "unsupported_protocol_version",
            Self::InternalError => "internal_error",
            Self::Failed => "failed",
        }
    }

    /// Parses a wire code. A code from a newer engine maps to [`ErrorCode::Failed`], so a client
    /// keeps working and falls back to the message.
    pub fn parse(code: &str) -> Self {
        Self::ALL
            .iter()
            .copied()
            .find(|known| known.as_str() == code)
            .unwrap_or(Self::Failed)
    }
}

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
