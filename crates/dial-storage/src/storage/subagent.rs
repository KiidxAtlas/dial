//! Subagent (worker) transcripts: one JSONL file per job under
//! `<state_dir>/subagents/<parent session>/`. `dial-agent` writes them; this module owns the
//! location so export, dump and pack can read them without depending on the agent crate.
//!
//! Symlinks are never followed: a planted link must not pull files from outside the state tree.

use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::Value;

use crate::config::paths::Layout;

/// Directory holding transcripts for one parent session.
pub fn transcript_dir(layout: &Layout, parent_session: &str) -> PathBuf {
    layout
        .state_dir
        .join("subagents")
        .join(safe_component(parent_session))
}

/// Maps arbitrary text to a single path-safe component; empty input becomes `session`.
pub fn safe_component(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "session".to_owned()
    } else {
        cleaned
    }
}

/// Regular `.jsonl` transcript files for a parent session, sorted by file name.
pub fn transcript_files(layout: &Layout, parent_session: &str) -> Result<Vec<PathBuf>> {
    let dir = transcript_dir(layout, parent_session);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error).with_context(|| format!("reading {}", dir.display()));
        }
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry?.path();
        let meta =
            fs::symlink_metadata(&path).with_context(|| format!("checking {}", path.display()))?;
        if meta.is_file() && path.extension().is_some_and(|ext| ext == "jsonl") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// Every message record of one transcript, oldest first, with its header's `id` as the title.
#[derive(Debug, Clone, PartialEq)]
pub struct Worker {
    pub title: String,
    pub messages: Vec<Value>,
}

/// Reads complete message records from one pinned transcript prefix, even while it is growing.
pub fn read_worker(path: &Path) -> Result<Worker> {
    let file =
        crate::platform::fs::open_nofollow_nonblocking(&fs::OpenOptions::new().read(true), path)
            .with_context(|| format!("opening {}", path.display()))?;
    let metadata = file.metadata()?;
    anyhow::ensure!(
        metadata.is_file(),
        "not a transcript file: {}",
        path.display()
    );
    let mut reader = BufReader::new(file.take(metadata.len()));
    let mut title = None;
    let mut messages = Vec::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        reader
            .read_until(b'\n', &mut line)
            .with_context(|| format!("reading {}", path.display()))?;
        if line.last() != Some(&b'\n') {
            break;
        }
        let Ok(record) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        match record["type"].as_str() {
            Some("header") => {
                title = record["id"].as_str().map(str::to_owned);
            }
            Some("message") => messages.push(record["message"].clone()),
            _ => {}
        }
    }
    let title = title.unwrap_or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("subagent")
            .to_owned()
    });
    Ok(Worker { title, messages })
}

/// Every worker transcript of a parent session, in stable file-name order.
pub fn workers(layout: &Layout, parent_session: &str) -> Result<Vec<Worker>> {
    transcript_files(layout, parent_session)?
        .iter()
        .map(|path| read_worker(path))
        .collect()
}

#[cfg(test)]
mod tests;
