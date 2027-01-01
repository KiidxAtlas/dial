//! Bounded unified diffs for edit and write results: real hunks with a little context, so the model and
//! the transcript see exactly which lines changed, and separate edits in one file stay separate hunks.
use similar::{Algorithm, ChangeTag, TextDiff};
use std::time::Duration;

const MAX_ROWS: usize = 60;
const MAX_BYTES: usize = 8192;
/// Unchanged lines shown around each change.
const CONTEXT: usize = 2;
/// A pathological input gets a coarser (still correct) diff instead of stalling the edit.
const DIFF_TIMEOUT: Duration = Duration::from_millis(200);

/// A [`preview`] without its source rows: the totals, hunk positions and notices. Every source row
/// starts with ` `, `+` or `-`, so nothing else is dropped.
pub(super) fn outline(preview: &str) -> String {
    preview
        .split_inclusive('\n')
        .filter(|line| !line.starts_with([' ', '+', '-']))
        .collect()
}

pub(super) fn preview(before: &str, after: &str) -> String {
    if before == after {
        return String::new();
    }
    let diff = TextDiff::configure()
        .algorithm(Algorithm::Myers)
        .timeout(DIFF_TIMEOUT)
        .diff_lines(before, after);
    let (mut added, mut removed) = (0, 0);
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => added += 1,
            ChangeTag::Delete => removed += 1,
            ChangeTag::Equal => {}
        }
    }
    let mut out = format!("\nchange preview (+{added} -{removed} lines)\n");
    let mut rows = 0;
    for group in diff.grouped_ops(CONTEXT) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        let (old, new) = (
            first.old_range().start..last.old_range().end,
            first.new_range().start..last.new_range().end,
        );
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            old.start + 1,
            old.len(),
            new.start + 1,
            new.len()
        ));
        for op in &group {
            for change in diff.iter_changes(op) {
                let line = change.value().trim_end_matches(['\n', '\r']);
                if rows == MAX_ROWS || out.len() + line.len() + 2 > MAX_BYTES {
                    out.push_str(
                        "[diff preview truncated; read the changed region for full content]\n",
                    );
                    return out;
                }
                out.push(match change.tag() {
                    ChangeTag::Delete => '-',
                    ChangeTag::Insert => '+',
                    ChangeTag::Equal => ' ',
                });
                out.push_str(line);
                out.push('\n');
                rows += 1;
            }
        }
    }
    // Emptying or creating a file already shows every line; a newline note would only mislead.
    if !before.is_empty() && !after.is_empty() && before.ends_with('\n') != after.ends_with('\n') {
        out.push_str(if after.ends_with('\n') {
            "[final newline added]\n"
        } else {
            "[final newline removed]\n"
        });
    }
    out
}

/// Lines added and removed between two texts, counted the same way as [`preview`].
pub fn line_counts(before: &str, after: &str) -> (usize, usize) {
    if before == after {
        return (0, 0);
    }
    let diff = TextDiff::configure()
        .algorithm(Algorithm::Myers)
        .timeout(DIFF_TIMEOUT)
        .diff_lines(before, after);
    let (mut added, mut removed) = (0, 0);
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => added += 1,
            ChangeTag::Delete => removed += 1,
            ChangeTag::Equal => {}
        }
    }
    (added, removed)
}

/// The totals in a [`preview`]'s `change preview (+A -R lines)` header; they count the whole
/// change even when the hunks below were cut short.
pub(super) fn preview_counts(preview: &str) -> Option<(usize, usize)> {
    let rest = preview.split("change preview (+").nth(1)?;
    let (added, rest) = rest.split_once(" -")?;
    let (removed, _) = rest.split_once(" lines)")?;
    Some((added.parse().ok()?, removed.parse().ok()?))
}

/// One file's entry in a result's `line_counts` data, which clients show beside the file.
pub(crate) fn line_count_entry(
    path: &std::path::Path,
    (added, removed): (usize, usize),
) -> serde_json::Value {
    serde_json::json!({"path": path.to_string_lossy(), "added": added, "removed": removed})
}

#[cfg(test)]
mod tests;
