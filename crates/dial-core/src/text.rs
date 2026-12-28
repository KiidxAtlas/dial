//! Shared message text extraction, UTF-8-safe clipping, truncation, and single-line folding.
//!
//! All byte-budget helpers cut on UTF-8 character boundaries using
//! `str::floor_char_boundary` / `str::ceil_char_boundary`, and character-budget helpers
//! count Unicode scalar values (`char`). Callers that need a specific ellipsis or
//! omission marker pass it explicitly so surface-specific contracts stay intact.

use serde_json::Value;

/// Plain text of a message's `content`, preserving empty text parts and ignoring media.
pub fn content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Text from the stored message body, without substituting draft or display metadata.
pub fn message_text(message: &Value) -> String {
    content_text(&message["content"])
}

/// Conservative byte-based token estimate (`bytes / 4`, rounded up). Never billed usage.
pub const fn estimate_tokens_from_bytes(bytes: u64) -> u64 {
    bytes.div_ceil(4)
}

/// Longest prefix of `text` that fits in `max_bytes`, cut on a UTF-8 char boundary.
pub fn truncate_bytes(text: &str, max_bytes: usize) -> &str {
    &text[..text.floor_char_boundary(max_bytes.min(text.len()))]
}

/// Longest UTF-8 suffix that fits in `max_bytes`.
pub fn tail_bytes(text: &str, max_bytes: usize) -> &str {
    &text[text.ceil_char_boundary(text.len().saturating_sub(max_bytes))..]
}

/// Truncate `text` to at most `max_bytes` of source content, appending `marker` when cut.
pub fn truncate_bytes_with(text: &str, max_bytes: usize, marker: &str) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    format!("{}{marker}", truncate_bytes(text, max_bytes))
}

/// Truncate `text` so the returned string fits in `max_bytes` including `marker` when cut.
/// If `max_bytes` is smaller than `marker.len()`, returns the longest valid prefix of `marker`.
pub fn clip_bytes_to(text: &str, max_bytes: usize, marker: &str) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let Some(budget) = max_bytes.checked_sub(marker.len()) else {
        return truncate_bytes(marker, max_bytes).to_owned();
    };
    format!("{}{marker}", truncate_bytes(text, budget))
}

/// First `max_chars` Unicode scalar values of `text`.
pub fn take_chars(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((index, _)) => &text[..index],
        None => text,
    }
}

/// Truncate `text` to at most `max_chars` Unicode scalar values, appending `…` when cut.
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    truncate_chars_with(text, max_chars, "…")
}

/// Truncate `text` to at most `max_chars` Unicode scalar values, appending `marker` when cut.
pub fn truncate_chars_with(text: &str, max_chars: usize, marker: &str) -> String {
    match text.char_indices().nth(max_chars) {
        Some((index, _)) => format!("{}{marker}", &text[..index]),
        None => text.to_owned(),
    }
}

/// Truncate `text` so the returned string has at most `max_chars` Unicode scalar values
/// including `marker` when cut.
pub fn clip_chars_to(text: &str, max_chars: usize, marker: &str) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let marker_chars = marker.chars().count();
    let keep = max_chars.saturating_sub(marker_chars);
    if keep == 0 && max_chars < marker_chars {
        return take_chars(marker, max_chars).to_owned();
    }
    format!("{}{marker}", take_chars(text, keep))
}

/// Trim surrounding whitespace and fold line breaks (`\r\n`, `\r`, `\n`) to single spaces.
pub fn fold_line_breaks(text: &str) -> String {
    text.trim().replace("\r\n", " ").replace(['\r', '\n'], " ")
}

/// Collapse every whitespace run to a single ASCII space and trim.
pub fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Single-line preview of `text`: trimmed, line breaks folded to spaces, and truncated to
/// at most `max_chars` Unicode scalar values plus `…` when cut.
pub fn clip_single_line(text: &str, max_chars: usize) -> String {
    let folded = fold_line_breaks(text);
    truncate_chars(&folded, max_chars)
}

/// Keep the head and tail of `text` within `max_bytes` of kept source bytes, split on UTF-8
/// character boundaries. `head_bytes` is the byte budget for the prefix; the remaining
/// `max_bytes.saturating_sub(head_bytes)` bytes go to the suffix.
///
/// `format_omitted` receives the omitted byte count (`tail_start - head_end`) and returns
/// the separator inserted between head and tail.
pub fn clip_middle_bytes(
    text: &str,
    max_bytes: usize,
    head_bytes: usize,
    format_omitted: impl FnOnce(usize) -> String,
) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let head_budget = head_bytes.min(max_bytes);
    let tail_budget = max_bytes.saturating_sub(head_budget);
    let head = truncate_bytes(text, head_budget);
    let tail = tail_bytes(text, tail_budget);
    let marker = format_omitted(text.len() - head.len() - tail.len());
    format!("{head}{marker}{tail}")
}

#[cfg(test)]
mod tests;

/// The words every client shows for a recorded check status (`CheckStatus` in snake case).
/// Unrecognized statuses are returned unchanged.
pub fn check_status_label(status: &str) -> &str {
    match status {
        "code_failed" => "failed",
        "failed_unknown_cause" => "failed, cause unknown",
        "environment_unavailable" => "environment unavailable",
        "permission_denied" => "permission denied",
        "timed_out" => "timed out",
        "not_run" | "not_observed" => "not run",
        other => other,
    }
}
