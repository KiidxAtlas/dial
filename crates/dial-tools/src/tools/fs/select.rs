//! Line selection shared by both `read` modes.
//!
//! A read is described by a path that may end in a selector, plus optional
//! `offset`/`limit` arguments:
//!
//! | selector          | lines                                   |
//! |-------------------|-----------------------------------------|
//! | `path:50-200`     | 50 through 200                          |
//! | `path:50+150`     | 150 lines starting at 50                |
//! | `path:50-`        | from 50, at most `limit` lines          |
//! | `path:-60`        | the last 60 lines                       |
//! | `path:5-16,960-973` | several ranges, in file order         |
//! | `path:raw[:...]`  | verbatim rows without line anchors      |
//!
//! A file that really is named like a selector (`weird:5`) is read literally.
//! [`plan_spans`] turns a selector into concrete line spans for a file of known
//! length and [`footer`] states which lines were returned and how to continue.

use crate::tools::Workspace;

pub(in crate::tools) const MAX_READ_OUTPUT: usize = 48 * 1024;
/// Bytes kept free of rows for a read's header and footer when its rows are limited to a byte budget.
pub(in crate::tools) const READ_FOOTER_RESERVE: usize = 1024;
pub(in crate::tools) const MAX_READ_LINE: usize = 2000;
pub(in crate::tools) const DEFAULT_READ_LINES: usize = 2000;
pub(in crate::tools) const MAX_READ_LINES: usize = 10_000;
pub(in crate::tools) const READ_CONTEXT_PREFIX: &str = "[Context: syntax; not edit witnesses] ";
pub(in crate::tools) const PARTIAL_COVERAGE_PREFIX: &str = "[Read coverage: partial; ";

/// Reserve room for metadata without taking away row space as the budget grows.
pub(in crate::tools) fn row_budget(budget: usize) -> usize {
    const SMALL_METADATA_RESERVE: usize = 128;
    const SMALL_ROW_BUDGET: usize = READ_FOOTER_RESERVE - SMALL_METADATA_RESERVE;
    budget.saturating_sub(READ_FOOTER_RESERVE).max(
        budget
            .saturating_sub(SMALL_METADATA_RESERVE)
            .min(SMALL_ROW_BUDGET),
    )
}

/// A trailing `:`-selector parsed off a read path.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Selector {
    pub raw: bool,
    /// 1-based `(start, inclusive end)`; `None` end = open-ended.
    pub ranges: Vec<(usize, Option<usize>)>,
    /// Last N lines.
    pub tail: Option<usize>,
    /// Declarations named by `:sym=NAME`; [`resolve_symbols`] turns them into `ranges`.
    pub symbols: Vec<String>,
}

impl Selector {
    pub(in crate::tools) fn selects_lines(&self) -> bool {
        !self.ranges.is_empty() || self.tail.is_some() || !self.symbols.is_empty()
    }
}

/// Parsed ranges (merged, sorted) or a tail count. `None`: not a selector.
type Parsed = (Vec<(usize, Option<usize>)>, Option<usize>);

fn parse_ranges(seg: &str) -> Result<Option<Parsed>, String> {
    if seg.is_empty() {
        return Ok(None);
    }
    let number = |s: &str| -> Option<usize> { s.strip_prefix('L').unwrap_or(s).parse().ok() };
    if let Some(rest) = seg.strip_prefix('-') {
        return match rest.parse::<usize>() {
            Ok(0) => Err("tail selector `:-N` needs N >= 1".to_owned()),
            Ok(n) => Ok(Some((Vec::new(), Some(n)))),
            Err(_) => Ok(None),
        };
    }
    let mut out = Vec::new();
    for part in seg.split(',') {
        let (a, b) = if let Some((a, c)) = part.split_once('+') {
            match (number(a), number(c)) {
                (Some(a), Some(c)) if c >= 1 => (a, Some(a.saturating_add(c - 1))),
                (Some(_), Some(_)) => return Err("`A+C` needs C >= 1".to_owned()),
                _ => return Ok(None),
            }
        } else if let Some((a, b)) = part.split_once("..").or_else(|| part.split_once('-')) {
            match (
                number(a),
                if b.is_empty() {
                    Some(None)
                } else {
                    number(b).map(Some)
                },
            ) {
                (Some(a), Some(b)) => (a, b),
                _ => return Ok(None),
            }
        } else if let Some((a, c)) = part.split_once('~') {
            // `N~C`: line N with C lines of context on each side.
            match (number(a), c.parse::<usize>().ok()) {
                (Some(0), Some(_)) => {
                    return Err("line selector 0 is invalid; lines are 1-based. Use :1".to_owned());
                }
                (Some(a), Some(c)) => (a.saturating_sub(c).max(1), Some(a.saturating_add(c))),
                _ => return Ok(None),
            }
        } else {
            match number(part) {
                Some(a) => (a, None),
                None => return Ok(None),
            }
        };
        if a == 0 {
            return Err("line selector 0 is invalid; lines are 1-based. Use :1".to_owned());
        }
        if b.is_some_and(|b| b < a) {
            return Err(format!("range {part:?} ends before it starts"));
        }
        out.push((a, b));
    }
    out.sort_unstable_by_key(|r| r.0);
    let mut merged: Vec<(usize, Option<usize>)> = Vec::new();
    for (a, b) in out {
        match merged.last_mut() {
            Some(last) if last.1.is_none_or(|end| a <= end.saturating_add(1)) => {
                last.1 = match (last.1, b) {
                    (Some(x), Some(y)) => Some(x.max(y)),
                    _ => None,
                };
            }
            _ => merged.push((a, b)),
        }
    }
    Ok(Some((merged, None)))
}

/// Split `file.rs:50-100`, `file.rs:raw`, `file.rs:raw:5-9`, `file.rs:-30`, `file.rs:812~15`
/// and `file.rs:sym=NAME` into path and selector. Unrecognized trailing text stays in the path.
pub fn split_selector(input: &str) -> Result<(&str, Selector), String> {
    let mut rest = input;
    let mut sel = Selector::default();
    for _ in 0..2 {
        let Some(i) = rest.rfind(':') else { break };
        let seg = &rest[i + 1..];
        if seg == "raw" && !sel.raw {
            sel.raw = true;
            rest = &rest[..i];
            continue;
        }
        if !sel.selects_lines()
            && let Some(names) = parse_symbols(seg)?
        {
            sel.symbols = names;
            rest = &rest[..i];
            continue;
        }
        if !sel.selects_lines()
            && let Some((mut ranges, tail)) = parse_ranges(seg)?
        {
            rest = &rest[..i];
            // Accept `path:START:END` (colon-separated line range) as an alias for `path:START-END`.
            // Literal existing filenames still win in `split_target` before we get here.
            if tail.is_none()
                && let [(end, None)] = ranges.as_slice()
                && let Some(prev) = rest.rfind(':')
                && prev > 0
            {
                let start_seg = &rest[prev + 1..];
                let parsed = start_seg
                    .strip_prefix('L')
                    .unwrap_or(start_seg)
                    .parse::<usize>()
                    .ok();
                if let Some(start) = parsed {
                    if start == 0 {
                        return Err(
                            "line selector 0 is invalid; lines are 1-based. Use :1".to_owned()
                        );
                    }
                    if *end < start {
                        return Err(format!("range \"{start}:{end}\" ends before it starts"));
                    }
                    ranges = vec![(start, Some(*end))];
                    rest = &rest[..prev];
                }
            }
            sel.ranges = ranges;
            sel.tail = tail;
            continue;
        }
        // A numeric start followed by range punctuation is an attempted selector, not
        // arbitrary colon-containing path text. Literal existing filenames still win
        // in split_target before we get here.
        let start = seg.strip_prefix('L').unwrap_or(seg);
        let digits = start.bytes().take_while(u8::is_ascii_digit).count();
        if !sel.selects_lines()
            && digits > 0
            && start[digits..].starts_with(['-', '+', '.', ',', '~'])
        {
            return Err(format!(
                "Invalid line selector {seg:?}: use numeric 1-based lines, e.g. :25-50, :25+20 or :25~10. Correct the selector or use separate offset/limit arguments; do not retry this path unchanged."
            ));
        }
        break;
    }
    Ok((rest, sel))
}

/// Prefix of a symbol selector: `path:sym=NAME` reads the declaration named NAME.
pub(in crate::tools) const SYMBOL_PREFIX: &str = "sym=";

/// `sym=NAME[,NAME…]` names (each may be qualified as `Parent.name`). `None`: not a symbol selector.
fn parse_symbols(seg: &str) -> Result<Option<Vec<String>>, String> {
    let Some(list) = seg
        .strip_prefix(SYMBOL_PREFIX)
        .or_else(|| seg.strip_prefix("symbol="))
    else {
        return Ok(None);
    };
    let names: Vec<String> = list
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    if names.is_empty() {
        return Err("`:sym=` needs a declaration name, e.g. `:sym=parse_config`".to_owned());
    }
    if names.len() > 8 {
        return Err("`:sym=` accepts at most 8 names; split the read".to_owned());
    }
    if let Some(bad) = names.iter().find(|name| {
        !name
            .chars()
            .all(|c| c.is_alphanumeric() || "_.$".contains(c))
    }) {
        return Err(format!(
            "`:sym=` name {bad:?} is not an identifier; use the declaration's name (or `Parent.name`)"
        ));
    }
    Ok(Some(names))
}

/// The path and selector of a `read` argument. A literal file name wins over
/// selector interpretation.
pub(in crate::tools) fn split_target<'a>(
    ws: &Workspace,
    input: &'a str,
) -> Result<(&'a str, Selector), String> {
    if ws.resolve_read(input).is_ok_and(|p| p.exists()) {
        return Ok((input, Selector::default()));
    }
    if let Some(path) = crate::llm::images::raster_selector(input) {
        return Ok((path, Selector::default()));
    }
    split_selector(input)
}

/// Concrete 1-based inclusive lines to return.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tools) struct Span {
    pub start: usize,
    pub end: usize,
    /// The end was chosen by `limit`, so the file may continue past it.
    pub bounded: bool,
}

/// Spans for a file of `len` lines (`usize::MAX` when not yet known, which is
/// valid for everything except a tail selector). Spans starting past the end
/// are dropped; explicit ends are clipped to the file.
pub(in crate::tools) fn plan_spans(
    sel: &Selector,
    offset: usize,
    limit: usize,
    len: usize,
) -> Vec<Span> {
    let bounded_end = |start: usize| start.saturating_add(limit.max(1) - 1).min(len);
    if let Some(n) = sel.tail {
        let n = n.min(MAX_READ_LINES);
        return if len == 0 {
            Vec::new()
        } else {
            vec![Span {
                start: len.saturating_sub(n) + 1,
                end: len,
                bounded: false,
            }]
        };
    }
    if !sel.selects_lines() {
        let start = offset.max(1);
        return if start <= len {
            vec![Span {
                start,
                end: bounded_end(start),
                bounded: true,
            }]
        } else {
            Vec::new()
        };
    }
    sel.ranges
        .iter()
        .filter(|&&(a, _)| a <= len)
        .map(|&(a, b)| match b {
            Some(b) => Span {
                start: a,
                end: b.min(len),
                bounded: false,
            },
            None => Span {
                start: a,
                end: bounded_end(a),
                bounded: true,
            },
        })
        .collect()
}

/// Logical selection before the default page size or renderer limits are applied.
pub(in crate::tools) fn requested_spans(
    sel: &Selector,
    offset: usize,
    limit: Option<usize>,
    len: usize,
) -> Vec<Span> {
    if let Some(n) = sel.tail {
        return (len > 0)
            .then(|| Span {
                start: len.saturating_sub(n) + 1,
                end: len,
                bounded: false,
            })
            .into_iter()
            .collect();
    }
    plan_spans(sel, offset, limit.unwrap_or(usize::MAX), len)
}

/// Subtract sorted displayed runs from a selection without enumerating unseen lines.
pub(in crate::tools) fn missing_ranges(
    requested: &[Span],
    displayed: &[(usize, usize)],
) -> Vec<(usize, usize)> {
    let mut missing = Vec::new();
    for &Span { start, end, .. } in requested {
        let mut cursor = start;
        let first = displayed.partition_point(|&(_, b)| b < start);
        for &(a, b) in &displayed[first..] {
            if a > end || cursor > end {
                break;
            }
            if a > cursor {
                missing.push((cursor, a - 1));
            }
            cursor = cursor.max(b + 1);
        }
        if cursor <= end {
            missing.push((cursor, end));
        }
    }
    missing
}

/// Coverage describes renderer output, not authorization to edit or visibility after compaction.
#[derive(serde::Serialize)]
pub(in crate::tools) struct LineCoverage {
    pub status: &'static str,
    pub source_sha256: String,
    pub total_lines: usize,
    pub requested_ranges: Vec<(usize, usize)>,
    pub shown_ranges: Vec<(usize, usize)>,
    pub clipped_ranges: Vec<(usize, usize)>,
    pub missing_ranges: Vec<(usize, usize)>,
    /// At least one range list has more runs than the receipt's bounded prefix.
    pub ranges_truncated: bool,
    /// Legacy selector for the first unseen run, if unambiguous.
    pub next: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery: Option<ReadRecovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_shown: Option<bool>,
}

/// A bounded description of follow-up reads, not a retry policy or an edit witness. Each
/// follow-up still goes through normal admission and may observe a newer source revision.
#[derive(serde::Serialize)]
pub(in crate::tools) struct ReadRecovery {
    pub retry_unchanged: bool,
    pub steps: Vec<RecoveryStep>,
}

#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(in crate::tools) enum RecoveryStep {
    ContinueUnseen {
        range: (usize, usize),
        args: RecoveryPath,
    },
    RetryWithBudget {
        range: (usize, usize),
        args: BudgetReadArgs,
    },
    /// The existing lossless `format: text` reader; this does not witness the line for edits.
    ReadExactLine { line: usize, args: ExactLineArgs },
    /// An exact hex window for a raw line too large for the lossless line reader. Byte ranges
    /// are half-open, and the read may page the range under its ordinary hex output cap.
    ReadExactBytes {
        line: usize,
        byte_range: (usize, usize),
        args: RecoveryPath,
    },
    Unknown {
        range: (usize, usize),
        reason: RecoveryUnknown,
    },
}

#[derive(serde::Serialize)]
pub(in crate::tools) struct RecoveryPath {
    pub path: String,
}

#[derive(serde::Serialize)]
pub(in crate::tools) struct BudgetReadArgs {
    pub path: String,
    pub budget: usize,
}

#[derive(serde::Serialize)]
pub(in crate::tools) struct ExactLineArgs {
    pub path: String,
    pub format: &'static str,
    pub offset: usize,
    pub limit: usize,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::tools) enum RecoveryUnknown {
    AmbiguousTarget,
    Projection,
    EditorBuffer,
}

/// Verify a generated continuation using literal-file precedence. A selector-like
/// literal or an alternate interpretation must not be recommended as this file's next page.
pub(in crate::tools) fn checked_continuation(
    ws: &Workspace,
    path: &str,
    suffix: &str,
) -> Option<String> {
    checked_line_target(ws, path, suffix, false)
}

pub(in crate::tools) fn checked_line_target(
    ws: &Workspace,
    path: &str,
    suffix: &str,
    raw: bool,
) -> Option<String> {
    let mode = if raw { "raw:" } else { "" };
    let target = format!("{path}:{mode}{suffix}");
    let expanded = ws.expand_file_handle(&target).ok()?;
    if super::outline::target(ws, &target).is_some()
        || expanded.contains('?') // A document query can take precedence over line selection.
        || super::binary::split_bytes_selector(ws, &expanded).is_some()
        || (expanded != target && ws.resolve_read(&expanded).is_ok_and(|p| p.exists()))
    {
        return None;
    }
    let (base, selector) = split_target(ws, &target).ok()?;
    (base == path && selector.selects_lines() && selector.raw == raw).then_some(target)
}

/// Append a line or extend the preceding run when reads emit neighboring rows.
pub(in crate::tools) fn push_line(ranges: &mut Vec<(usize, usize)>, n: usize) {
    if let Some((_, end)) = ranges.last_mut()
        && *end + 1 == n
    {
        *end = n;
    } else {
        ranges.push((n, n));
    }
}

fn describe_spans(shown: &[(usize, usize)]) -> String {
    let parts: Vec<String> = shown
        .iter()
        .map(|&(a, b)| {
            if a == b {
                a.to_string()
            } else {
                format!("{a}-{b}")
            }
        })
        .collect();
    parts.join(", ")
}

/// The selector text that continues a read cut short at line `from`: the rest of the span it
/// stopped in and every later span, so a capped multi-range read does not lose its later ranges
/// and a bounded range does not turn open-ended. `None` when nothing requested remains.
pub(in crate::tools) fn resume(spans: &[Span], from: usize, len: usize) -> Option<String> {
    let parts: Vec<String> = spans
        .iter()
        .filter(|span| span.end.min(len) >= from)
        .map(|span| {
            let start = span.start.max(from);
            if span.bounded {
                format!("{start}-")
            } else {
                format!("{start}-{}", span.end.min(len))
            }
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(","))
}

/// Trailing status line, or empty when nothing needs saying.
///
/// `shown` are the line spans actually returned and `len` the file's total
/// lines. `capped` is set when the byte budget (the model-facing output limit) cut the read short;
/// `next` is the selector (after `rel:`) for the lines not returned that the model may want.
/// Anchored output states its range and the total whenever it is not the
/// whole file read without a selector; raw output stays verbatim and only says
/// how to continue.
pub(in crate::tools) fn footer(
    rel: &str,
    sel: &Selector,
    shown: &[(usize, usize)],
    len: usize,
    next: Option<&str>,
    capped: bool,
) -> String {
    let mut parts = Vec::new();
    let last = shown.last().map_or(0, |s| s.1);
    if capped {
        parts.push(format!(
            "output truncated at the byte budget after line {last} of {len}"
        ));
    } else if !sel.raw && !shown.is_empty() && (sel.selects_lines() || shown != [(1, len)]) {
        parts.push(format!("lines {} of {len}", describe_spans(shown)));
    }
    if let Some(next) = next {
        // A raw read continues raw; dropping `:raw` would switch the next page to anchored rows.
        let mode = if sel.raw { "raw:" } else { "" };
        parts.push(format!("continue with `{rel}:{mode}{next}`"));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("[{}]\n", parts.join("; "))
    }
}

/// What to say when a read selects no lines at all.
pub(in crate::tools) fn empty_read(len: usize) -> String {
    if len == 0 {
        "(empty file)".to_owned()
    } else {
        format!("(no lines in that range; file has {len} lines)")
    }
}

#[cfg(test)]
mod tests;
