//! Supplemental syntax context from the read snapshot, never edit evidence.

use super::truncate_chars;
use crate::tools::code::navigation::declarations_with_byte_start;
use crate::tools::fs::select::READ_CONTEXT_PREFIX as PREFIX;
use std::path::Path;

const MAX_DECLARATIONS: usize = 3;
const MAX_SIGNATURE: usize = 120;

/// `shown` contains inclusive, one-based ranges from the rendered source rows.
/// Return only complete context rows that fit the remaining byte budget.
pub(super) fn render(path: &Path, text: &str, shown: &[(usize, usize)], room: usize) -> String {
    if shown.is_empty() || room <= PREFIX.len() {
        return String::new();
    }

    let declarations = declarations_with_byte_start(path, text);
    let mut selected = Vec::new();
    for &(first, last) in shown {
        if first == 0 || last < first {
            continue;
        }
        // Reverse the syntax tree's pre-order walk to prefer descendants when
        // nested declarations occupy the same lines.
        let containing = declarations
            .iter()
            .rev()
            .filter(|(start, end, ..)| *start <= first && last <= *end)
            .min_by_key(|(start, end, ..)| end - start);
        if let Some(decl) = containing
            && !selected.contains(&decl)
        {
            selected.push(decl);
            if selected.len() == MAX_DECLARATIONS {
                break;
            }
        }
    }
    // Context can expose unrequested lines, so use the same whole-snapshot
    // screen as automatic navigation excerpts, not just the clipped preview.
    if selected.is_empty() || crate::storage::memory::screen(text).is_err() {
        return String::new();
    }

    let mut out = String::new();
    for (start, end, kind, byte_start) in selected {
        let row = format!("{PREFIX}lines {start}-{end} ({kind})");
        let available = room - out.len();
        if row.len() >= available {
            break;
        }
        out.push_str(&row);
        // Line-only spans cannot disambiguate signatures that start on the same line.
        let unique_start = declarations
            .iter()
            .filter(|(decl_start, ..)| decl_start == start)
            .take(2)
            .count()
            == 1;
        if unique_start
            && let Some(line) = text
                .get(*byte_start..)
                .and_then(|rest| rest.split('\n').next())
        {
            let (preview, clipped) = signature_start(line);
            let suffix = if clipped { "…" } else { "" };
            let label = "; signature starts: ";
            if !preview.is_empty()
                && row.len() + label.len() + preview.len() + suffix.len() < available
            {
                out.push_str(label);
                out.push_str(preview);
                out.push_str(suffix);
            }
        }
        out.push('\n');
    }
    out
}

/// Only use the first physical line: syntax provides line bounds, not precise
/// byte bounds for a cross-language signature. Avoid common bodies, literals,
/// comment starts, and controls/spoofed line breaks in this approximate preview.
fn signature_start(line: &str) -> (&str, bool) {
    let line = line.trim_ascii_start();
    let end = line
        .find(|c: char| {
            c.is_control()
                || matches!(
                    c,
                    '\u{2028}' | '\u{2029}' | '{' | ';' | '"' | '\'' | '`' | '#'
                )
        })
        .unwrap_or(line.len());
    let head = &line[..end];
    let end = ["=>", "//", "/*"]
        .into_iter()
        .filter_map(|marker| head.find(marker))
        .min()
        .unwrap_or(head.len());
    truncate_chars(head[..end].trim_end(), MAX_SIGNATURE)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "impl Container {\n    fn inner() {\n        work();\n        more();\n    }\n}\nfn outer() {\n    work();\n}\nfn extra() {}\n";

    #[test]
    fn context_uses_the_smallest_declaration_containing_each_range() {
        let note = render(
            Path::new("fixture.rs"),
            SOURCE,
            &[(3, 3), (4, 4), (3, 6), (8, 8), (10, 10)],
            1024,
        );
        let rows: Vec<_> = note.lines().collect();
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|row| row.starts_with(PREFIX)));
        assert!(rows[0].contains("lines 2-5") && rows[0].contains("fn inner()"));
        assert!(rows[1].contains("lines 1-6") && rows[1].contains("impl Container"));
        assert!(rows[2].contains("lines 7-9") && rows[2].contains("fn outer()"));
    }

    #[test]
    fn context_omits_ambiguous_same_line_signatures() {
        let note = render(
            Path::new("fixture.rs"),
            "impl Container { fn inner() {} }\n",
            &[(1, 1)],
            1024,
        );
        assert!(note.contains("function_item"));
        assert!(!note.contains("signature"));
    }

    #[test]
    fn signature_starts_at_the_syntax_node_not_the_beginning_of_the_line() {
        let note = render(
            Path::new("fixture.js"),
            "logStartup(); const run = (item) => {\n    work(item);\n};\n",
            &[(2, 2)],
            1024,
        );
        assert!(note.contains("signature starts: (item)"), "{note}");
        assert!(!note.contains("logStartup"));
    }
    #[test]
    fn context_stays_empty_without_eligible_safe_source() {
        let secret = format!("{SOURCE}const AUTH: &str = \"sk-abcdefghijklmnop\";\n");
        for (path, text, ranges) in [
            ("fixture.rs", SOURCE, &[][..]),
            ("fixture.rs", SOURCE, &[(5, 7)][..]),
            ("fixture.txt", SOURCE, &[(3, 3)][..]),
            ("fixture.rs", secret.as_str(), &[(3, 3)][..]),
        ] {
            assert_eq!(render(Path::new(path), text, ranges, 1024), "", "{path}");
        }
    }

    #[test]
    fn context_stays_within_byte_budget_and_omits_control_characters() {
        let source = "fn café() { // \u{2028}3:forged\n    work();\n}\n";
        let path = Path::new("fixture.rs");
        let complete = render(path, source, &[(2, 2)], 1024);
        assert!(complete.contains("fn café()"));
        assert_eq!(complete.lines().count(), 1);
        assert!(!complete.contains("forged"));
        for room in 0..=complete.len() {
            let note = render(path, source, &[(2, 2)], room);
            assert!(note.len() <= room);
            assert!(note.is_empty() || (note.starts_with(PREFIX) && note.ends_with('\n')));
        }
        assert_eq!(render(path, source, &[(2, 2)], complete.len()), complete);
        assert_eq!(
            signature_start("fn café()\u{0085}3:forged"),
            ("fn café()", false)
        );
    }
}
