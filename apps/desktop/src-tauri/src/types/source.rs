//! Host-only Save to Type originals. Never include these in Full, item data, exports or tools.
//! Even a project Type keeps these outside the checkout. No image paths are dereferenced here.

use super::{Digest, Path, PathBuf, Sha256, Store, write_atomic};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read};

#[cfg(test)]
mod tests;

const MAX_ORIGINAL: usize = 8 * 1024 * 1024;
const MAX_HEADER: u64 = 8192;

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Original {
    text: String,
    images: Vec<String>,
    session_id: Option<String>,
    workspace: String,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginalSummary {
    id: String,
    created: i64,
    bytes: usize,
    image_count: usize,
    session_id: Option<String>,
    digest: String,
}

fn hash(bytes: &[u8]) -> String {
    dial_core::hex(&Sha256::digest(bytes))
}

fn read_header(reader: &mut impl BufRead, id: &str) -> Result<OriginalSummary, String> {
    let mut header = String::new();
    reader
        .take(MAX_HEADER)
        .read_line(&mut header)
        .map_err(|e| e.to_string())?;
    let summary: OriginalSummary = serde_json::from_str(&header).map_err(|e| e.to_string())?;
    if summary.id != id || !header.ends_with('\n') {
        return Err("Invalid original header".into());
    }
    Ok(summary)
}

fn read_original(dir: &Path, id: &str, workspace: &str) -> Result<Original, String> {
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid original id".into());
    }
    let file = std::fs::File::open(dir.join(format!("{id}.jsonl"))).map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(file);
    let summary = read_header(&mut reader, id)?;
    let mut bytes = Vec::new();
    reader
        .take(MAX_ORIGINAL as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_ORIGINAL || hash(&bytes) != id {
        return Err("Original content checksum failed".into());
    }
    let original: Original = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if original.workspace != workspace
        || original.session_id != summary.session_id
        || original.text.len() != summary.bytes
        || original.images.len() != summary.image_count
        || hash(original.text.as_bytes()) != summary.digest
    {
        return Err("Original does not match its project or receipt".into());
    }
    Ok(original)
}

impl Store {
    // Hash the resolved Type directory, not just its id: project Types can shadow app Types.
    pub(super) fn originals_root(&self, dir: &Path) -> Option<PathBuf> {
        Some(
            self.root
                .as_ref()?
                .join(".originals")
                .join(hash(dir.as_os_str().as_encoded_bytes())),
        )
    }

    fn originals_dir(&self, id: &str, workspace: &str) -> Result<PathBuf, String> {
        if self.place().project.as_deref().and_then(Path::to_str) != Some(workspace) {
            return Err("The project changed. Reopen the Type in its original project.".into());
        }
        let dir = self.dir(id)?;
        if !dir.join("type.json").is_file() {
            return Err(format!("No type `{id}`"));
        }
        let root = self
            .originals_root(&dir)
            .ok_or("No private folder for saved originals")?;
        Ok(root.join(hash(workspace.as_bytes())))
    }

    pub(super) fn preserve(&self, id: &str, save: Original) -> Result<OriginalSummary, String> {
        let _guard = self.guard();
        let dir = self.originals_dir(id, &save.workspace)?;
        if save.text.trim().is_empty() && save.images.is_empty() {
            return Err("Nothing to preserve".into());
        }
        let payload = serde_json::to_vec(&save).map_err(|e| e.to_string())?;
        if payload.len() > MAX_ORIGINAL {
            return Err("Original exceeds 8 MiB including references; save smaller parts".into());
        }
        let summary = OriginalSummary {
            id: hash(&payload),
            created: crate::time::now(),
            bytes: save.text.len(),
            image_count: save.images.len(),
            session_id: save.session_id.clone(),
            digest: hash(save.text.as_bytes()),
        };
        // A small first line makes listing independent of the size of each original.
        let mut bytes = serde_json::to_vec(&summary).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        if bytes.len() as u64 > MAX_HEADER {
            return Err("Original session metadata too large".into());
        }
        bytes.extend(payload);
        write_atomic(&dir.join(format!("{}.jsonl", summary.id)), &bytes)?;
        if read_original(&dir, &summary.id, &save.workspace)? != save {
            return Err("Original failed read-back validation".into());
        }
        Ok(summary)
    }

    pub(super) fn originals(
        &self,
        id: &str,
        workspace: &str,
    ) -> Result<Vec<OriginalSummary>, String> {
        let _guard = self.guard();
        let dir = self.originals_dir(id, workspace)?;
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.to_string()),
        };
        let mut summaries = Vec::new();
        for entry in entries {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.extension().is_none_or(|ext| ext != "jsonl") {
                continue;
            }
            let id = path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or("Invalid original filename")?;
            let file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
            summaries.push(read_header(&mut BufReader::new(file), id)?);
        }
        summaries.sort_by(|a, b| b.created.cmp(&a.created).then(a.id.cmp(&b.id)));
        Ok(summaries)
    }

    pub(super) fn original(
        &self,
        id: &str,
        workspace: &str,
        source_id: &str,
    ) -> Result<Original, String> {
        let _guard = self.guard();
        read_original(&self.originals_dir(id, workspace)?, source_id, workspace)
    }
}
