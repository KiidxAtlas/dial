//! LF normalization, snapshot tags and line splitting.

use sha2::{Digest, Sha256};
use std::path::Path;

/// Normalize a raw file, removing only its first metadata BOM.
pub fn normalize(text: &str) -> String {
    normalize_body(text.strip_prefix('\u{feff}').unwrap_or(text)).into_owned()
}
/// Editable text may itself begin with a literal BOM; do not strip it twice.
pub fn normalize_body(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains("\r\n") {
        std::borrow::Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

/// Four uppercase hex characters from the SHA-256 of LF-normalized content.
pub fn tag_of(lf: &str) -> String {
    let digest = Sha256::digest(lf.as_bytes());
    format!("{:02X}{:02X}", digest[0], digest[1])
}

/// Lines of LF content. A final newline does not start another line.
pub fn split_lines(lf: &str) -> Vec<&str> {
    lf.split_terminator('\n').collect()
}

/// Join lines with `\n`, adding a final newline when `trailing_newline` and there are lines.
pub fn join_lines(lines: &[String], trailing_newline: bool) -> String {
    let mut out = lines.join("\n");
    if trailing_newline && !lines.is_empty() {
        out.push('\n');
    }
    out
}

/// The longest prefix of `text` within `cap` bytes, cut on a char boundary, and whether it was cut.
pub fn truncate_chars(text: &str, cap: usize) -> (&str, bool) {
    let prefix = &text[..text.floor_char_boundary(cap.min(text.len()))];
    (prefix, prefix.len() < text.len())
}

/// The lowercase extension of `path`, which selects the block heuristic's comment and literal rules.
pub fn ext_of(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}
