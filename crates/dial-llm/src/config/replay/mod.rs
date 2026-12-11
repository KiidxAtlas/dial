//! `[replay]`: the opt-in screen replay buffer, like a game recorder's instant replay. While it
//! is on, the engine keeps the last `seconds` of the main screen at one frame per second in
//! memory only, so an agent can look back at something that already happened.

use serde::{Deserialize, Serialize};

/// Shortest and longest history the buffer may hold, in seconds.
pub const MIN_SECONDS: u64 = 10;
pub const MAX_SECONDS: u64 = 600;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ReplayConfig {
    /// Keep recording the screen into the in-memory buffer. Off by default: it needs screen
    /// recording permission and sees everything on the screen.
    pub enabled: bool,
    /// How much history to keep, at one frame per second.
    pub seconds: u64,
    /// Keep what the computer played (system audio) alongside the screen.
    pub audio: bool,
    /// Also keep the microphone while screen replay is on. Independent of system audio.
    pub microphone: bool,
}

impl Default for ReplayConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            seconds: 120,
            audio: false,
            microphone: false,
        }
    }
}

#[cfg(test)]
mod tests;
