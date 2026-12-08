//! Non-image files travel as references to private workspace copies, not base64 in the RPC frame.
use super::{MAX_IMAGE_BYTES, MAX_IMAGES, STANDARD};
use base64::Engine as _;
use serde::Deserialize;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use tempfile::TempDir;

#[derive(Deserialize)]
pub(crate) struct Document {
    name: String,
    path: Option<String>,
    data: Option<String>,
    /// For video and audio: what to prepare from it before sending (the user's one approval).
    #[serde(default)]
    prepare: Option<Prepare>,
}

/// `frames` also attaches evenly spaced video frames; `transcript` only transcribes speech, for a
/// model that cannot view images; `native` sends the file itself to a model that takes that kind
/// of input, falling back to `frames` when the file is too large to send inline.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Prepare {
    Frames,
    Transcript,
    Native,
}

impl Document {
    /// For an engine whose model is not known yet: frames and a transcript instead of native media.
    pub(crate) fn without_native(mut self) -> Self {
        if self.prepare == Some(Prepare::Native) {
            self.prepare = Some(Prepare::Frames);
        }
        self
    }
}

/// Containers the engine sends natively (`dial_llm::media::media_type`); others get frames.
fn native_type(name: &str) -> bool {
    let ext = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase());
    matches!(
        ext.as_deref(),
        Some(
            "mp4"
                | "m4v"
                | "mov"
                | "webm"
                | "mpeg"
                | "mpg"
                | "mp3"
                | "wav"
                | "m4a"
                | "aac"
                | "flac"
                | "ogg"
                | "opus"
                | "aiff"
                | "aif"
        )
    )
}

/// Largest clip sent natively; the engine refuses more (`dial_llm::media::MAX_MEDIA_BYTES`).
pub(crate) const MAX_NATIVE_BYTES: u64 = 14 * 1024 * 1024;

/// A staged batch: the prompt, the private folder (kept once submitted) and frames to attach.
pub(crate) struct Staged {
    pub text: String,
    pub folder: Option<TempDir>,
    pub frames: Vec<String>,
    /// Workspace-relative copies the model receives natively (RPC `media`).
    pub media: Vec<String>,
}

/// Names appear in a model-facing path. Never interpret clipboard names as paths or markup.
fn copy_name(index: usize, name: &str) -> String {
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or("");
    let clean = |s: &str, max: usize| -> String {
        s.chars()
            .take(max)
            .map(|c| {
                if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    let (stem, ext) = leaf.rsplit_once('.').unwrap_or((leaf, ""));
    let stem = clean(stem, 40);
    let ext = clean(ext, 12);
    format!(
        "{}-{}{}{}",
        index + 1,
        if stem.is_empty() { "file" } else { &stem },
        if ext.is_empty() { "" } else { "." },
        ext
    )
    .trim_end_matches('.')
    .to_owned()
}

fn copy(doc: Document, dest: &Path) -> Result<(), String> {
    let too_large = || format!("{} exceeds the 64 MiB attachment limit", doc.name);
    let save = |e: io::Error| format!("Could not attach {}: {e}", doc.name);
    let mut output = File::create_new(dest).map_err(save)?;
    match (doc.path, doc.data) {
        (Some(path), None) => {
            let path = Path::new(&path);
            super::validate_path(path)?;
            let file = File::open(path).map_err(save)?;
            let meta = file.metadata().map_err(save)?;
            if !meta.is_file() {
                return Err(format!("Not a regular file: {}", doc.name));
            }
            if meta.len() > MAX_IMAGE_BYTES
                || io::copy(&mut file.take(MAX_IMAGE_BYTES + 1), &mut output).map_err(save)?
                    > MAX_IMAGE_BYTES
            {
                return Err(too_large());
            }
        }
        (None, Some(data)) => {
            if data.len() > (MAX_IMAGE_BYTES as usize).div_ceil(3) * 4 {
                return Err(too_large());
            }
            let bytes = STANDARD
                .decode(data)
                .map_err(|_| format!("Could not decode {}", doc.name))?;
            if bytes.len() > MAX_IMAGE_BYTES as usize {
                return Err(too_large());
            }
            output.write_all(&bytes).map_err(save)?;
        }
        _ => return Err("An attachment must have exactly one source".into()),
    }
    Ok(())
}

/// A fresh directory cannot collide with an existing attachment or a project-supplied symlink.
/// The caller keeps it only once the prompt is submitted. Until then, errors roll back the batch.
#[cfg(test)]
pub(crate) fn stage(
    root: &Path,
    text: String,
    docs: Vec<Document>,
) -> Result<(String, Option<TempDir>), String> {
    stage_prepared(root, text, docs, None).map(|staged| (staged.text, staged.folder))
}

/// [`stage`], also preparing video and audio the user asked for (see [`super::media`]).
/// `dial_home` locates the whisper.cpp model; `None` skips transcripts.
pub(crate) fn stage_prepared(
    root: &Path,
    text: String,
    docs: Vec<Document>,
    dial_home: Option<&Path>,
) -> Result<Staged, String> {
    if docs.is_empty() {
        return Ok(Staged {
            text,
            folder: None,
            frames: Vec::new(),
            media: Vec::new(),
        });
    }
    if docs.len() > MAX_IMAGES {
        return Err(format!("Attach at most {MAX_IMAGES} files to one prompt"));
    }
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let folder = builder
        .prefix(".dial-attachments-")
        .tempdir_in(root)
        .map_err(|e| format!("Could not store attachments in the open project: {e}"))?;
    // Keep private inputs out of ordinary `git add .`, without editing the user's ignore rules.
    File::create_new(folder.path().join(".gitignore"))
        .and_then(|mut f| f.write_all(b"*\n"))
        .map_err(|e| e.to_string())?;
    let relative = folder.path().file_name().unwrap().to_string_lossy();
    let mut prompt = text;
    if !prompt.is_empty() {
        prompt.push_str("\n\n");
    }
    prompt.push_str("Attached files (read these workspace copies as needed):");
    let mut frames = Vec::new();
    let mut media = Vec::new();
    for (i, doc) in docs.into_iter().enumerate() {
        let name = copy_name(i, &doc.name);
        let prepare = doc.prepare.zip(super::media::kind(&doc.name));
        let dest = folder.path().join(&name);
        copy(doc, &dest)?;
        prompt.push_str(&format!("\n- `{relative}/{name}`"));
        let Some((mut prepare, kind)) = prepare else {
            continue;
        };
        if prepare == Prepare::Native {
            let size = fs::metadata(&dest).map(|m| m.len()).unwrap_or(u64::MAX);
            if native_type(&name) && size > 0 && size <= MAX_NATIVE_BYTES {
                media.push(format!("{relative}/{name}"));
                if kind == super::media::Kind::Video {
                    prompt.push_str("\n  - Sent to the model as video input: original recording.");
                }
                continue;
            }
            // Too large, or a container the engine does not send: a smaller copy goes instead.
            let what = if kind == super::media::Kind::Audio {
                "audio"
            } else {
                "video"
            };
            match super::media::fit(&dest, kind, MAX_NATIVE_BYTES) {
                Ok(fitted) => {
                    let copy = format!("{relative}/{}", fitted.path.file_name().unwrap_or_default().to_string_lossy());
                    prompt.push_str(&format!("\n  - Sent to the model as {what} input: `{copy}`, {}.", fitted.summary));
                    media.push(copy);
                    continue;
                }
                Err(why) => prompt.push_str(&format!(
                    "\n  - Not sent as {what} input ({} MiB at most, and a smaller copy could not be made: {why}); frames and a transcript follow instead.",
                    MAX_NATIVE_BYTES / (1024 * 1024)
                )),
            }
            prepare = Prepare::Frames;
        }
        let room = super::media::MAX_SHEETS.saturating_sub(frames.len());
        let want = if prepare == Prepare::Frames {
            super::media::SHEETS_PER_VIDEO.min(room)
        } else {
            0
        };
        let shown = |path: &Path| {
            format!(
                "{relative}/{}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )
        };
        let prepared = super::media::prepare(&dest, kind, want, &shown, dial_home);
        for note in &prepared.notes {
            prompt.push_str(&format!("\n  - {note}"));
        }
        frames.extend(
            prepared
                .frames
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned()),
        );
    }
    Ok(Staged {
        text: prompt,
        folder: Some(folder),
        frames,
        media,
    })
}

#[cfg(test)]
mod tests;
