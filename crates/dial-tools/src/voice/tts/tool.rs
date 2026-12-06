//! Agent-facing text-to-speech tool.
use super::speak;
use crate::voice::VoiceEnv;
use anyhow::{Result, ensure};
use serde_json::Value;
use std::sync::{Arc, atomic::AtomicBool};

/// Both the internal owner and its public selector are reserved for interactive speech.
pub fn is_speech_tool(name: &str) -> bool {
    use crate::config::tools::selectors::{SPEECH_SPEAK, equivalent_owner};
    let (family, _, owner) = SPEECH_SPEAK;
    name.eq_ignore_ascii_case(owner)
        || name.eq_ignore_ascii_case(family)
        || equivalent_owner(name) == Some(owner)
}

pub fn schema() -> Value {
    serde_json::json!({"type":"function","function":{"name":"tts","description":"Speak a short message aloud using the configured text-to-speech backend.","parameters":{"type":"object","properties":{"text":{"type":"string","description":"Text to speak aloud"}},"required":["text"],"additionalProperties":false}}})
}

pub fn execute(env: &VoiceEnv, args: &Value, cancel: &Arc<AtomicBool>) -> Result<String> {
    let text = args["text"].as_str().unwrap_or("").trim();
    ensure!(!text.is_empty(), "tts requires a non-empty text field");
    ensure!(text.len() <= 16_000, "tts text exceeds 16000 bytes");
    speak(env, text, cancel)?;
    if cancel.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok("Speech was stopped before it finished.".into());
    }
    Ok("Speech played successfully.".into())
}
