//! Best-effort window metadata and explicit OCR for retained replay frames.
use super::Frame;
use crate::tools::fs::{audio, visual};
use crate::tools::integrations::ext::ToolContext;
use image::DynamicImage;
use serde::Serialize;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};

const LABEL_CHARS: usize = 160;
const OCR_WORDS: usize = 200;

/// Metadata sampled near one capture. All names are untrusted; absent metadata is not inferred.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct FocusContext {
    #[serde(skip_serializing_if = "Option::is_none")]
    app: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    control: Option<String>,
}

impl FocusContext {
    pub fn new(app: Option<&str>, title: Option<&str>, control: Option<&str>) -> Self {
        Self {
            app: app.and_then(bounded_label),
            title: title.and_then(bounded_label),
            control: control.and_then(bounded_label),
        }
    }

    pub fn label(&self) -> Option<String> {
        let parts: Vec<_> = [
            ("app", &self.app),
            ("window", &self.title),
            ("focused control", &self.control),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.as_ref().map(|value| format!("{key}: {value:?}")))
        .collect();
        (!parts.is_empty()).then(|| parts.join("; "))
    }
}

fn bounded_label(value: &str) -> Option<String> {
    let mut label: String = value
        .split_whitespace()
        .flat_map(|word| word.chars().chain(std::iter::once(' ')))
        // In addition to control characters, drop directional formatting that can spoof labels.
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                )
        })
        .take(LABEL_CHARS)
        .collect();
    let normalized = label.trim();
    if normalized.is_empty() {
        return None;
    }
    if normalized.len() != label.len() {
        label = normalized.to_owned();
    }
    Some(label)
}

/// Run the existing local coordinate OCR provider only after the media execution gates pass.
/// The provider receives the decoded pixels of this exact retained JPEG, not a fresh screenshot.
pub(super) fn ocr(
    frame: &Frame,
    ctx: Option<&ToolContext<'_>>,
    cancel: &AtomicBool,
) -> Result<Value, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("screen replay OCR cancelled".into());
    }
    let ctx = ctx.ok_or(
        "screen replay OCR requires explicit confirmation and execution-controller authorization",
    )?;
    audio::authorize(
        ctx,
        "read",
        "Run installed local Tesseract outside the shell sandbox on this retained replay frame? The image is sent to Tesseract in memory; no installation or network requested.",
    )
    .map_err(|error| format!("{error:#}"))?;
    if cancel.load(Ordering::Acquire) {
        return Err("screen replay OCR cancelled".into());
    }
    visual::recognize_image(
        &DynamicImage::ImageRgb8(frame.rgb()?),
        "eng",
        OCR_WORDS,
        cancel,
    )
    .map_err(|error| format!("{error:#}"))
}

#[cfg(test)]
mod tests;
