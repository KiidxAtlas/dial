//! Explicit `--image` attachments for one print turn. Typed references are expanded exactly as
//! interactive input is; the explicit image files are appended as `dial_images` entries.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result};
use serde_json::Value;

use crate::agent::window::context::expand_message;
use crate::llm::images::user_attachment;

/// The user text and message for a print turn that carries explicit image files.
pub(crate) struct PreparedTurn {
    pub text: String,
    pub message: Value,
    pub warnings: Vec<String>,
}

/// One user turn with explicit image files and inline image bytes, shared by `--image` print runs
/// and the RPC `send` method. Typed `@file` references expand exactly as in the terminal.
pub(crate) fn prepare_attached_turn(
    root: &Path,
    prompt: &str,
    images: &[PathBuf],
    inline: &[&[u8]],
    media: &[PathBuf],
    interrupt: &AtomicBool,
) -> Result<PreparedTurn> {
    let (mut message, warnings) = expand_message(root, prompt, interrupt);
    let mut attached = message
        .get("dial_images")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for path in images {
        let mut image = user_attachment(root, path)
            .with_context(|| format!("attaching image {}", path.display()))?;
        if let Some(existing) = attached.iter_mut().find(|existing| {
            existing["root"] == image["root"]
                && existing["path"] == image["path"]
                && existing["sha256"] == image["sha256"]
        }) {
            existing["show_path"] = Value::Bool(true);
        } else {
            image["show_path"] = Value::Bool(true);
            attached.push(image);
        }
    }
    for (index, bytes) in inline.iter().enumerate() {
        let image = crate::llm::images::inline_attachment(bytes)
            .with_context(|| format!("attaching inline image {}", index + 1))?;
        if !attached.contains(&image) {
            attached.push(image);
        }
    }
    if !attached.is_empty() {
        message["dial_images"] = Value::Array(attached);
    }
    let media = media
        .iter()
        .map(|path| {
            crate::llm::media::attachment(root, path)
                .with_context(|| format!("attaching {}", path.display()))
        })
        .collect::<Result<Vec<_>>>()?;
    if !media.is_empty() {
        message["dial_media"] = Value::Array(media);
    }
    let text = message
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Ok(PreparedTurn {
        text,
        message,
        warnings,
    })
}

#[cfg(test)]
mod tests;
