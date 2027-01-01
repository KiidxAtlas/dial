//! Hashline: line-anchored reads and patch-style edits for language-model tools.
//!
//! A read shows `[path#TAG]` followed by `LINE:TEXT` rows. TAG is four uppercase hex characters of
//! the SHA-256 of the LF-normalized whole file, so a patch written against an old read is detected
//! instead of applied to the wrong lines. A patch is one or more `[path#TAG]` sections of
//! operations whose line numbers all refer to that tagged snapshot, never to earlier operations of
//! the same patch:
//!
//! ```text
//! [src/main.rs#3FA9]
//! PUT 4.=4:
//! +    let total = a + b;
//! PUT >9:
//! +    println!("{total}");
//! CUT 12.=14 @tmp
//! PUT <2 @tmp
//! ```
//!
//! | Operation | Meaning |
//! |---|---|
//! | `PUT N.=M:` + `+` rows | replace lines N..=M |
//! | `PUT <N:` / `PUT >N:` / `PUT >$:` | insert before N / after N / at the end |
//! | `PUT N*:` / `PUT >N*:` | replace the block starting at N / insert after it |
//! | `CUT N.=M` / `CUT N*` (`@name`) | delete, keeping the lines in a register |
//! | `PUT >N @name` | paste a register |
//! | `REM` / `MV new/path` | delete / rename the file (left to the caller) |
//!
//! Every `+` row is literal final content (`+` alone is a blank line). Operations in one section
//! may not overlap.
//!
//! ```
//! let text = "fn main() {\n    let a = 1;\n}\n";
//! let read = dial_hashline::render("src/main.rs", text);
//! let tag = dial_hashline::tag_of(text);
//! assert!(read.starts_with(&format!("[src/main.rs#{tag}]\n1:fn main() {{\n")));
//!
//! let patch = format!("[src/main.rs#{tag}]\nPUT >2:\n+    println!(\"{{a}}\");\n");
//! let sections = dial_hashline::parse(&patch).unwrap();
//! let mut registers = dial_hashline::Registers::default();
//! let edited = dial_hashline::apply(&sections[0], text, &mut registers).unwrap();
//! assert_eq!(edited, "fn main() {\n    let a = 1;\n    println!(\"{a}\");\n}\n");
//! ```
//!
//! The pieces underneath ([`parse_patch`], [`resolve_anchor`] with an [`AnchorTarget`],
//! [`apply_edits`], [`line_map`] and [`translate`] for rebasing onto a changed file, [`Seen`] for
//! tracking which lines a model was shown, [`recovery::check`] to refuse a rebase that landed in
//! the wrong construct) are public for tools that enforce their own policy.

mod apply;
mod block;
mod diff;
mod patch;
pub mod recovery;
mod seen;
mod text;

use std::collections::HashMap;

pub use apply::{
    AnchorTarget, Applied, Edit, PREVIEW_LINE_CAP, Resolved, apply_edits, authored_gap,
    check_overlap, dropped_report, preview_edit, preview_rows, resolve_anchor, translate,
};
pub use block::{block_end, indent_of, is_blank};
pub use diff::{MAX_DIFF_D, MAX_DIFF_LINES, hunks, line_map, myers, unchanged_line_map};
pub use patch::{
    Anchor, Op, OpKind, Section, Src, is_body_terminator, parse_anchor, parse_header, parse_patch,
    proposed_sources, targets,
};
pub use seen::{Seen, carried_witnesses, ranges_from_flags, transition_flags};
pub use text::{
    ext_of, join_lines, normalize, normalize_body, split_lines, tag_of, truncate_chars,
};

/// Largest patch text accepted, in bytes.
pub const MAX_INPUT: usize = 256 * 1024;

/// Parse a patch into its sections. Alias of [`parse_patch`].
pub fn parse(input: &str) -> Result<Vec<Section>, String> {
    parse_patch(input)
}

/// `text` as a hashline read: the `[path#TAG]` header, then one `LINE:TEXT` row per line.
pub fn render(path: &str, text: &str) -> String {
    let lf = normalize(text);
    let mut out = format!("[{path}#{}]\n", tag_of(&lf));
    for (index, line) in split_lines(&lf).into_iter().enumerate() {
        out.push_str(&format!("{}:{line}\n", index + 1));
    }
    out
}

/// Cut/paste registers shared by the sections of a patch (and, if the caller keeps them, by later
/// patches).
#[derive(Debug, Clone, Default)]
pub struct Registers {
    /// The anonymous register, filled by `CUT` without `@name`.
    pub anon: Option<Vec<String>>,
    /// Named registers, filled by `CUT ... @name`.
    pub named: HashMap<String, Vec<String>>,
}

impl Registers {
    /// The lines held by register `name` (`None` is the anonymous register).
    pub fn get(&self, name: &Option<String>) -> Result<Vec<String>, String> {
        match name {
            Some(n) => self.named.get(n).cloned().ok_or_else(|| {
                let mut known: Vec<&String> = self.named.keys().collect();
                known.sort();
                format!("unknown register @{n}; it must be filled by an earlier `CUT ... @{n}` (known: {known:?})")
            }),
            None => self
                .anon
                .clone()
                .ok_or_else(|| "the anonymous register is empty; run a `CUT` without @name earlier in this call".to_owned()),
        }
    }
}

/// A whole text with no restriction on which lines may be anchored.
struct Plain<'a> {
    label: String,
    ext: String,
    lines: &'a [String],
}

impl AnchorTarget for Plain<'_> {
    fn line_count(&self) -> usize {
        self.lines.len()
    }
    fn label(&self) -> String {
        self.label.clone()
    }
    fn block_end(&self, line: usize) -> Result<usize, String> {
        block_end(self.lines, line, &self.ext)
    }
    fn check_seen(&mut self, _a: usize, _b: usize) -> Result<(), String> {
        Ok(())
    }
    fn check_gap(&mut self, _line: usize, _neighbour: Option<usize>) -> Result<(), String> {
        Ok(())
    }
    fn warn(&mut self, _warning: String) {}
}

/// Apply one section's `PUT`/`CUT` operations to `text`, returning the new text (LF line endings,
/// ending in a newline when `text` did or was empty).
///
/// The section's tag must be the tag of `text` (an empty tag skips the check); a stale tag is
/// refused rather than applied at shifted line numbers. `REM` and `MV` are file operations and are
/// left to the caller ([`Section::rem`], [`Section::mv`]). Block anchors use the built-in
/// bracket/indentation/Markdown heuristic, chosen by the extension of [`Section::path`].
pub fn apply(section: &Section, text: &str, registers: &mut Registers) -> Result<String, String> {
    let lf = normalize(text);
    let tag = tag_of(&lf);
    if !section.tag.is_empty() && section.tag != tag {
        return Err(format!(
            "{}: tag #{} does not match the current text (#{tag}); read it again",
            section.path, section.tag
        ));
    }
    let lines: Vec<String> = split_lines(&lf).into_iter().map(str::to_owned).collect();
    let mut target = Plain {
        label: format!("{}#{tag}", section.path),
        ext: ext_of(std::path::Path::new(&section.path)),
        lines: &lines,
    };
    let mut edits = Vec::new();
    for op in &section.ops {
        let located = |e: String| format!("line {}: {e}", op.line_no);
        match &op.kind {
            OpKind::Put { anchor, src } => {
                let body = match src {
                    Src::Body(body) => body.clone(),
                    Src::Register(name) => registers.get(name).map_err(located)?,
                };
                edits.push(
                    match resolve_anchor(&mut target, anchor).map_err(located)? {
                        Resolved::Replace(lo, hi) => Edit {
                            lo,
                            hi,
                            insert: false,
                            lines: body,
                        },
                        Resolved::Insert(gap) => Edit {
                            lo: gap,
                            hi: gap,
                            insert: true,
                            lines: body,
                        },
                    },
                );
            }
            OpKind::Cut { anchor, name } => {
                let Resolved::Replace(lo, hi) =
                    resolve_anchor(&mut target, anchor).map_err(located)?
                else {
                    return Err(located("CUT takes N.=M or N*".to_owned()));
                };
                let captured = lines[lo - 1..hi].to_vec();
                match name {
                    Some(name) => {
                        registers.named.insert(name.clone(), captured);
                    }
                    None => registers.anon = Some(captured),
                }
                edits.push(Edit {
                    lo,
                    hi,
                    insert: false,
                    lines: Vec::new(),
                });
            }
        }
    }
    check_overlap(&edits)?;
    let applied = apply_edits(&lines, &vec![true; lines.len()], &edits);
    Ok(join_lines(
        &applied.lines,
        lf.is_empty() || lf.ends_with('\n'),
    ))
}

/// The README examples, compiled and run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;

#[cfg(test)]
mod tests;
