//! Workspace content search (`git grep` with bounded walk fallback).

use super::{GrepMatch, MAX_READ, decode_text, git_prefix, resolve, walk_files_with_limits};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

/// Longest line text a content search returns.
const GREP_TEXT: usize = 200;
/// Most matching lines a content search returns from one file.
const GREP_PER_FILE: usize = 20;
/// Bytes the non-Git content search reads at most, across all files.
const GREP_WALK_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Default, serde::Serialize)]
pub struct GrepResult {
    pub matches: Vec<GrepMatch>,
    /// At least one matching line was omitted by a global or per-file result limit.
    pub truncated: bool,
    /// Some content could not be searched, even if we found no matches.
    pub partial: bool,
}

/// Lines containing `query` (case-insensitive, literal), up to `limit`: `git grep` over tracked and
/// non-ignored files in a repository, else a bounded walk that skips build folders and reads text
/// files up to [`MAX_READ`].
pub fn grep(root: &Path, query: &str, limit: usize) -> Result<GrepResult, String> {
    let root = root
        .canonicalize()
        .map_err(|e| format!("The project folder is unavailable: {e}"))?;
    let query = query.trim();
    if query.is_empty() {
        return Ok(GrepResult::default());
    }
    let cap = limit.clamp(1, 500);
    if git_prefix(&root).is_some()
        && let Some(found) = git_grep(&root, query, cap)
    {
        return Ok(found);
    }
    Ok(walk_grep(&root, query, cap))
}

fn grep_match(path: String, line: u64, text: &str) -> GrepMatch {
    let text = text.trim_end_matches('\r').trim_start();
    let text = match text.char_indices().nth(GREP_TEXT) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    };
    GrepMatch { path, line, text }
}

/// `git grep`, read as it streams and stopped at `cap`; `None` when Git fails.
fn git_grep(root: &Path, query: &str, cap: usize) -> Option<GrepResult> {
    use std::io::BufRead;
    let mut child = crate::launcher::without_console(&mut Command::new("git"))
        .arg("-C")
        .arg(root)
        // Paths relative to the workspace and no column field, whatever the user's settings.
        .args(["-c", "grep.fullName=false", "-c", "grep.column=false"])
        .args([
            "grep",
            "-n",
            "-I",
            "-i",
            "-F",
            "--untracked",
            "--no-color",
            "-z",
            "-e",
            query,
            "--",
            ".",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let reader = std::io::BufReader::new(child.stdout.take()?);
    let mut out = GrepResult::default();
    let mut per_file: HashMap<String, usize> = HashMap::new();
    for line in reader.split(b'\n') {
        let Ok(line) = line else {
            out.partial = true;
            break;
        };
        let mut parts = line.splitn(3, |&b| b == 0);
        let (Some(path), Some(number), Some(text)) = (parts.next(), parts.next(), parts.next())
        else {
            out.partial = true;
            continue;
        };
        let (Ok(path), Some(number)) = (
            std::str::from_utf8(path),
            std::str::from_utf8(number)
                .ok()
                .and_then(|n| n.parse().ok()),
        ) else {
            out.partial = true;
            continue;
        };
        if out.matches.len() >= cap {
            out.truncated = true;
            break;
        }
        let seen = per_file.entry(path.to_owned()).or_default();
        if *seen >= GREP_PER_FILE {
            out.truncated = true;
            continue;
        }
        if resolve(root, path).is_err() {
            out.partial = true;
            continue;
        }
        *seen += 1;
        out.matches.push(grep_match(
            path.to_owned(),
            number,
            &String::from_utf8_lossy(text),
        ));
    }
    let stopped = out.truncated && out.matches.len() == cap;
    if stopped || out.partial {
        let _ = child.kill();
    }
    let status = child.wait().ok()?;
    // 1 means no match; anything else without results is a failure the walk may cover.
    if !stopped && !matches!(status.code(), Some(0 | 1)) {
        if out.matches.is_empty() {
            return None;
        }
        out.partial = true;
    }
    Some(out)
}

/// The content search for folders outside Git.
fn walk_grep(root: &Path, query: &str, cap: usize) -> GrepResult {
    let needle = query.to_lowercase();
    let (paths, partial) = walk_files_with_limits(root);
    let mut out = GrepResult {
        partial,
        ..Default::default()
    };
    let mut budget = GREP_WALK_BYTES;
    for path in paths {
        if budget == 0 {
            out.partial = true;
            break;
        }
        let Ok(file) = resolve(root, &path) else {
            out.partial = true;
            continue;
        };
        let mut bytes = Vec::new();
        let limit = MAX_READ.min(budget);
        let Ok(read) = fs::File::open(&file).and_then(|f| f.take(limit).read_to_end(&mut bytes))
        else {
            out.partial = true;
            continue;
        };
        if read as u64 == limit && fs::metadata(&file).map_or(true, |m| m.len() > limit) {
            out.partial = true;
        }
        budget = budget.saturating_sub(read as u64);
        if let Some(text) = decode_text(&bytes, true) {
            let mut found = 0;
            for (i, line) in text.lines().enumerate() {
                if line.to_lowercase().contains(&needle) {
                    if out.matches.len() >= cap {
                        out.truncated = true;
                        return out;
                    }
                    if found >= GREP_PER_FILE {
                        out.truncated = true;
                        break;
                    }
                    out.matches
                        .push(grep_match(path.clone(), i as u64 + 1, line));
                    found += 1;
                }
            }
        }
    }
    out
}
