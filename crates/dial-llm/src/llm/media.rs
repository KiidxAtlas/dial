//! Native audio and video input. A user-attached clip is kept as a small reference (`dial_media`
//! on the user message, like `dial_images`) and sent as inline data only to a route whose model
//! declares that kind of input and whose wire can carry it. Every other route gets a short note,
//! so a later model switch never sends media to a model that cannot take it.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Component, Path};

/// Largest clip sent inline. Providers bound the whole request (Gemini inline data ~20 MB), and
/// base64 adds a third; larger files go through frames and a transcript instead.
pub const MAX_MEDIA_BYTES: u64 = 14 * 1024 * 1024;
/// Rough wire cost: Gemini counts ~300 tokens a second of video and 32 of audio; at common
/// bitrates both come to under one token per this many bytes.
const BYTES_PER_TOKEN: u64 = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Audio,
    Video,
}

impl MediaKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Video => "video",
        }
    }
}

/// Which native media a route accepts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MediaInput {
    pub audio: bool,
    pub video: bool,
}

impl MediaInput {
    pub fn accepts(self, kind: MediaKind) -> bool {
        match kind {
            MediaKind::Audio => self.audio,
            MediaKind::Video => self.video,
        }
    }
}

/// The kind and MIME type named by a file's extension.
pub fn media_type(path: &Path) -> Option<(MediaKind, &'static str)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "mp4" | "m4v" => (MediaKind::Video, "video/mp4"),
        "mov" => (MediaKind::Video, "video/quicktime"),
        "webm" => (MediaKind::Video, "video/webm"),
        "mpeg" | "mpg" => (MediaKind::Video, "video/mpeg"),
        "mp3" => (MediaKind::Audio, "audio/mp3"),
        "wav" => (MediaKind::Audio, "audio/wav"),
        "m4a" => (MediaKind::Audio, "audio/mp4"),
        "aac" => (MediaKind::Audio, "audio/aac"),
        "flac" => (MediaKind::Audio, "audio/flac"),
        "ogg" | "opus" => (MediaKind::Audio, "audio/ogg"),
        "aiff" | "aif" => (MediaKind::Audio, "audio/aiff"),
        _ => return None,
    })
}

fn read_inside(root: &Path, path: &Path) -> Result<Vec<u8>> {
    ensure!(
        !path.is_absolute()
            && !path
                .components()
                .any(|p| matches!(p, Component::ParentDir | Component::Prefix(_))),
        "media must stay inside the project"
    );
    let root = root.canonicalize().context("project root is unavailable")?;
    let real = root
        .join(path)
        .canonicalize()
        .context("media file is unavailable")?;
    ensure!(
        real.starts_with(&root),
        "media resolves outside the project"
    );
    let file = fs::File::open(real).context("media file cannot be opened")?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_MEDIA_BYTES,
        "media must be a regular file no larger than {} MiB",
        MAX_MEDIA_BYTES / (1024 * 1024)
    );
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_MEDIA_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_MEDIA_BYTES,
        "media exceeds {} MiB",
        MAX_MEDIA_BYTES / (1024 * 1024)
    );
    Ok(bytes)
}

/// Reference to a project file the user attached as native media. `path` is relative to `root`.
pub fn attachment(root: &Path, path: &Path) -> Result<Value> {
    let (kind, mime) = media_type(path).context("not a supported audio or video file")?;
    let root = root.canonicalize()?;
    let bytes = read_inside(&root, path)?;
    ensure!(!bytes.is_empty(), "media file is empty");
    Ok(json!({
        "root": root,
        "path": path,
        "kind": kind.as_str(),
        "mime": mime,
        "bytes": bytes.len(),
        "sha256": format!("{:x}", Sha256::digest(&bytes)),
    }))
}

fn kind_of(reference: &Value) -> Option<MediaKind> {
    match reference["kind"].as_str()? {
        "audio" => Some(MediaKind::Audio),
        "video" => Some(MediaKind::Video),
        _ => None,
    }
}

/// Estimated tokens of one reference, for context budgeting before the provider counts it.
pub fn estimate_tokens(reference: &Value) -> u64 {
    reference["bytes"]
        .as_u64()
        .unwrap_or(MAX_MEDIA_BYTES)
        .div_ceil(BYTES_PER_TOKEN)
        .max(256)
}

/// Estimated tokens of a message's `dial_media`.
pub fn message_tokens(message: &Value) -> u64 {
    message
        .get("dial_media")
        .and_then(Value::as_array)
        .map_or(0, |items| items.iter().map(estimate_tokens).sum())
}

/// Bytes the reference names, checked against its recorded hash.
pub fn verified_bytes(reference: &Value) -> Result<Vec<u8>> {
    let root = reference["root"]
        .as_str()
        .context("media reference has no project root")?;
    let path = reference["path"]
        .as_str()
        .context("media reference has no path")?;
    let bytes = read_inside(Path::new(root), Path::new(path))?;
    ensure!(
        reference["sha256"].as_str() == Some(format!("{:x}", Sha256::digest(&bytes)).as_str()),
        "file changed since it was attached; attach it again"
    );
    Ok(bytes)
}

/// The portable content part: OpenAI-style `input_audio` for sound, a `video_url` data URL for
/// video. Gemini maps both to inline data; Chat Completions routes (OpenRouter) take them as is.
pub fn part(reference: &Value) -> Result<Value> {
    let kind = kind_of(reference).context("media reference has no kind")?;
    let mime = reference["mime"]
        .as_str()
        .context("media reference has no type")?;
    let data = STANDARD.encode(verified_bytes(reference)?);
    Ok(match kind {
        MediaKind::Audio => {
            let format = mime.strip_prefix("audio/").unwrap_or("wav");
            json!({"type":"input_audio","input_audio":{"data":data,"format":format}})
        }
        MediaKind::Video => {
            json!({"type":"video_url","video_url":{"url":format!("data:{mime};base64,{data}")}})
        }
    })
}

/// Split a part from [`part`] into its MIME type and base64 data, for wires that send inline blobs.
pub fn inline_data(block: &Value) -> Result<(String, &str)> {
    match block["type"].as_str() {
        Some("input_audio") => {
            let data = block["input_audio"]["data"]
                .as_str()
                .context("audio part has no data")?;
            let mime = block["input_audio"]["format"]
                .as_str()
                .map(|format| format!("audio/{format}"))
                .context("audio part has no format")?;
            Ok((mime, data))
        }
        Some("video_url") => {
            let url = block["video_url"]["url"]
                .as_str()
                .context("video part has no URL")?;
            let (mime, data) = url
                .strip_prefix("data:")
                .and_then(|url| url.split_once(";base64,"))
                .context("only inline base64 video can be sent")?;
            Ok((mime.to_owned(), data))
        }
        _ => bail!("not an audio or video part"),
    }
}

fn label(reference: &Value) -> String {
    reference["path"]
        .as_str()
        .and_then(|path| Path::new(path).file_name()?.to_str().map(str::to_owned))
        .unwrap_or_else(|| "file".into())
}

/// Request copy with each message's `dial_media` replaced by native parts where `input` accepts
/// them, else by a one-line note. `None` when no message carries media.
pub fn prepare(
    req: &super::Chat,
    input: MediaInput,
    notice: &mut dyn FnMut(&str),
) -> Option<super::Chat> {
    if !req.messages.iter().any(|m| m.get("dial_media").is_some()) {
        return None;
    }
    let mut prepared = req.clone();
    for message in &mut prepared.messages {
        let Some(references) = message.as_object_mut().and_then(|m| m.remove("dial_media")) else {
            continue;
        };
        let mut parts = Vec::new();
        for reference in references.as_array().into_iter().flatten() {
            let name = json!(label(reference));
            let Some(kind) = kind_of(reference) else {
                continue;
            };
            if !input.accepts(kind) {
                parts.push(json!({"type":"text","text":format!(
                    "[Attached {} {name} not sent: this model does not take {} input]",
                    kind.as_str(),
                    kind.as_str()
                )}));
                continue;
            }
            match part(reference) {
                Ok(media) => {
                    parts.push(json!({"type":"text","text":format!("[Attached {} file: {name}]", kind.as_str())}));
                    parts.push(media);
                }
                Err(error) => {
                    notice(&format!("{} {name} not sent: {error}", kind.as_str()));
                    parts.push(json!({"type":"text","text":format!("[Attached {} {name} unavailable: {error}]", kind.as_str())}));
                }
            }
        }
        if parts.is_empty() {
            continue;
        }
        let mut content = match message.get("content") {
            Some(Value::Array(existing)) => existing.clone(),
            Some(Value::String(text)) if !text.is_empty() => {
                vec![json!({"type":"text","text":text})]
            }
            _ => Vec::new(),
        };
        content.extend(parts);
        message["content"] = if content.iter().all(|p| p["type"] == "text") {
            json!(
                content
                    .iter()
                    .filter_map(|p| p["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n")
            )
        } else {
            Value::Array(content)
        };
    }
    Some(prepared)
}

#[cfg(test)]
mod tests;
