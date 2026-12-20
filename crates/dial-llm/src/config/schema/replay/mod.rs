//! Screen replay setting declarations. Defaults derive from typed configuration fields.
use super::*;

pub(super) static DECLARATIONS: &[SettingDef] = &[
    field!(
        "replay.enabled",
        replay.enabled,
        TO,
        "Screen replay",
        "Screen replay",
        "Keep the last few minutes of your screen in memory (never written to disk) so you can ask an agent about something that already happened. Agents look back with read sys://screen. Needs screen recording permission. Off by default.",
        Kind::Bool,
    ),
    field!(
        "replay.desktop_only",
        replay.desktop_only,
        TO,
        "Screen replay",
        "Record replay only in Desktop",
        "Avoid duplicate capture when running Dial Desktop and the terminal together. Standalone terminal and RPC sessions won't record or receive replay. Restart existing terminal sessions to apply.",
        Kind::Bool,
    ),
    field!(
        "replay.seconds",
        replay.seconds,
        TO,
        "Screen replay",
        "History length",
        "Seconds of screen history the replay buffer keeps.",
        Kind::Int {
            min: 10,
            max: 600,
            step: 10,
        },
    ),
    field!(
        "replay.fps",
        replay.fps,
        TO,
        "Screen replay",
        "Frames per second",
        "Maximum captures per second, 1..10. After three seconds without screen or focus changes, replay checks once a second. Brief changes between checks can be missed.",
        Kind::Int {
            min: 1,
            max: 10,
            step: 1,
        },
    ),
    field!(
        "replay.audio",
        replay.audio,
        TO,
        "Screen replay",
        "Replay sound",
        "Keep what the computer played (system audio) for the same history. Agents get a transcript with read sys://screen; a saved replay attaches the sound too. Needs screen replay on. Off by default.",
        Kind::Bool,
    ),
    field!(
        "replay.microphone",
        replay.microphone,
        TO,
        "Screen replay",
        "Replay microphone",
        "Continuously record your microphone while screen replay is on, for transcripts and replay attachments. Requires microphone access. Turning this off clears the microphone history. Off by default.",
        Kind::Bool,
    ),
];
