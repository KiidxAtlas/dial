//! Resolving anchors to edits and applying them to lines.

use crate::patch::Anchor;
use crate::text::truncate_chars;
use std::collections::BTreeMap;

/// Longest line a preview row shows before it is cut.
pub const PREVIEW_LINE_CAP: usize = 240;

#[derive(Debug, Clone)]
pub struct Edit {
    /// Replace: first line (1-based). Insert: gap (after line `lo`, 0 = head).
    pub lo: usize,
    /// Replace: last line (inclusive). Insert: unused.
    pub hi: usize,
    pub insert: bool,
    pub lines: Vec<String>,
}

/// Translate base-snapshot coordinates onto the current file, or return the
/// base ranges (1-based inclusive) that changed under an anchor.
pub fn translate(
    edits: &mut [Edit],
    map: &[Option<usize>],
    cur_len: usize,
) -> Result<(), Vec<(usize, usize)>> {
    let base_len = map.len();
    let mut blocked = Vec::new();
    for edit in edits.iter_mut() {
        if edit.insert {
            let g = edit.lo;
            let ok = if base_len == 0 {
                cur_len == 0
            } else if g == 0 {
                map[0] == Some(0)
            } else if g == base_len {
                cur_len > 0 && map[base_len - 1] == Some(cur_len - 1)
            } else {
                matches!((map[g - 1], map[g]), (Some(x), Some(y)) if y == x + 1)
            };
            if ok {
                edit.lo = if g == 0 {
                    0
                } else {
                    map[g - 1].map_or(0, |x| x + 1)
                };
            } else {
                blocked.push((g.max(1), (g + 1).min(base_len.max(1))));
            }
        } else {
            let (a, b) = (edit.lo, edit.hi);
            let contiguous = (a..=b).all(|i| map[i - 1].is_some())
                && (a..b).all(|i| map[i] == map[i - 1].map(|x| x + 1));
            match (contiguous, map[a - 1], map[b - 1]) {
                (true, Some(x), Some(y)) => {
                    edit.lo = x + 1;
                    edit.hi = y + 1;
                }
                _ => blocked.push((a, b)),
            }
        }
    }
    if blocked.is_empty() {
        Ok(())
    } else {
        Err(blocked)
    }
}

pub fn check_overlap(edits: &[Edit]) -> Result<(), String> {
    let mut replaces: Vec<&Edit> = edits.iter().filter(|e| !e.insert).collect();
    replaces.sort_by_key(|e| e.lo);
    for pair in replaces.windows(2) {
        if pair[1].lo <= pair[0].hi {
            return Err(format!(
                "overlapping edits: lines {}-{} and {}-{} intersect; combine them into one operation",
                pair[0].lo, pair[0].hi, pair[1].lo, pair[1].hi
            ));
        }
    }
    for insert in edits.iter().filter(|e| e.insert) {
        let g = insert.lo;
        // The gap after line g lies strictly inside a replaced range a..=b when a <= g < b.
        let idx = replaces.partition_point(|r| r.lo <= g);
        if idx > 0 && replaces[idx - 1].hi > g {
            return Err(format!(
                "an insertion after line {g} falls inside the replaced lines {}-{}; put it before or after that range",
                replaces[idx - 1].lo,
                replaces[idx - 1].hi
            ));
        }
    }
    Ok(())
}

pub struct Applied {
    pub lines: Vec<String>,
    pub seen: Vec<bool>,
    /// Changed regions in new numbering: `(first, last)`; `last == first - 1` for a pure deletion.
    pub regions: Vec<(usize, usize)>,
    pub added: usize,
    pub removed: usize,
}

pub fn apply_edits(cur: &[String], cur_seen: &[bool], edits: &[Edit]) -> Applied {
    let mut inserts: BTreeMap<usize, Vec<&Edit>> = BTreeMap::new();
    let mut replaces: BTreeMap<usize, &Edit> = BTreeMap::new();
    for edit in edits {
        if edit.insert {
            inserts.entry(edit.lo).or_default().push(edit);
        } else {
            replaces.insert(edit.lo, edit);
        }
    }
    let mut out = Applied {
        lines: Vec::new(),
        seen: Vec::new(),
        regions: Vec::new(),
        added: 0,
        removed: 0,
    };
    let emit = |out: &mut Applied, body: &[String]| {
        let first = out.lines.len() + 1;
        out.lines.extend(body.iter().cloned());
        out.seen.extend(std::iter::repeat_n(true, body.len()));
        out.added += body.len();
        out.regions.push((first, first + body.len() - 1));
    };
    let mut i = 1;
    loop {
        if let Some(list) = inserts.get(&(i - 1)) {
            for edit in list {
                emit(&mut out, &edit.lines);
            }
        }
        if i > cur.len() {
            break;
        }
        if let Some(edit) = replaces.get(&i) {
            out.removed += edit.hi - edit.lo + 1;
            emit(&mut out, &edit.lines);
            i = edit.hi + 1;
        } else {
            out.lines.push(cur[i - 1].clone());
            out.seen.push(cur_seen[i - 1]);
            i += 1;
        }
    }
    out
}

// ------------------------------------------------------------------ preview

/// `regions` with `context` rows around each, clamped to the file; spans that touch are merged.
fn wanted_spans(len: usize, regions: &[(usize, usize)], context: usize) -> Vec<(usize, usize)> {
    let mut wanted: Vec<(usize, usize)> = Vec::new();
    for &(first, last) in regions {
        if len == 0 {
            continue;
        }
        let lo = first.saturating_sub(context).max(1);
        let hi = (last + context).min(len);
        if lo > hi {
            continue;
        }
        match wanted.last_mut() {
            Some(prev) if lo <= prev.1 + 1 => prev.1 = prev.1.max(hi),
            _ => wanted.push((lo, hi)),
        }
    }
    wanted
}

pub fn preview_rows<S: AsRef<str>>(
    lines: &[S],
    regions: &[(usize, usize)],
    context: usize,
    max_rows: usize,
) -> (String, Vec<(usize, usize)>) {
    let wanted = wanted_spans(lines.len(), regions, context);
    render_rows(lines, &wanted, &[], max_rows)
}

/// Rows kept at each end of a block whose middle [`preview_edit`] leaves out.
const AUTHORED_EDGE: usize = 1;

/// [`preview_rows`] for an edit whose author already has the new text: the middle of each changed
/// region becomes one [`authored_gap`] line, while its edges and the context keep their numbers.
/// Only for lines saved exactly as sent.
pub fn preview_edit<S: AsRef<str>>(
    lines: &[S],
    regions: &[(usize, usize)],
    context: usize,
    max_rows: usize,
) -> (String, Vec<(usize, usize)>) {
    let gaps: Vec<(usize, usize)> = regions
        .iter()
        // A gap of one row would save nothing.
        .filter(|&&(first, last)| last + 1 >= first + 2 * AUTHORED_EDGE + 2)
        .map(|&(first, last)| (first + AUTHORED_EDGE, last - AUTHORED_EDGE))
        .collect();
    render_rows(
        lines,
        &wanted_spans(lines.len(), regions, context),
        &gaps,
        max_rows,
    )
}

const GAP_PREFIX: &str = "… lines ";
const GAP_SUFFIX: &str = " are as you sent them";

/// The inclusive rows a [`preview_edit`] line leaves out. Source rows always start with a number,
/// so no file content reads as a gap.
pub fn authored_gap(line: &str) -> Option<(usize, usize)> {
    let (first, last) = line
        .strip_prefix(GAP_PREFIX)?
        .strip_suffix(GAP_SUFFIX)?
        .split_once('-')?;
    let (first, last) = (first.parse().ok()?, last.parse().ok()?);
    (first <= last).then_some((first, last))
}

/// Number the `wanted` spans, up to `max_rows` rows. Each of `gaps` inside them is one line and
/// no row. Returns the text and the rows shown in full.
fn render_rows<S: AsRef<str>>(
    lines: &[S],
    wanted: &[(usize, usize)],
    gaps: &[(usize, usize)],
    max_rows: usize,
) -> (String, Vec<(usize, usize)>) {
    let mut text = String::new();
    let mut rows = 0;
    let mut shown = Vec::new();
    let mut omitted = 0;
    let mut gaps = gaps.iter().peekable();
    for (index, &(lo, hi)) in wanted.iter().enumerate() {
        if rows >= max_rows {
            omitted += hi - lo + 1;
            continue;
        }
        if index > 0 {
            text.push_str("…\n");
        }
        let mut n = lo;
        while n <= hi {
            if let Some(&(first, last)) = gaps.next_if(|gap| gap.0 == n) {
                text.push_str(&format!("{GAP_PREFIX}{first}-{last}{GAP_SUFFIX}\n"));
                n = last + 1;
                continue;
            }
            if rows == max_rows {
                omitted += hi - n + 1;
                break;
            }
            let (shown_text, cut) = truncate_chars(lines[n - 1].as_ref(), PREVIEW_LINE_CAP);
            text.push_str(&format!(
                "{n}:{shown_text}{}\n",
                if cut { " …[line truncated]" } else { "" }
            ));
            if !cut {
                shown.push((n, n));
            }
            rows += 1;
            n += 1;
        }
    }
    if omitted > 0 {
        text.push_str(&format!(
            "[preview truncated; {omitted} more changed/context lines not shown]\n"
        ));
    }
    (text, shown)
}

/// Where an anchor lands in the snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolved {
    /// Replace lines `.0..=.1` (1-based, inclusive).
    Replace(usize, usize),
    /// Insert after line `.0` (0 = at the head).
    Insert(usize),
}

/// The snapshot an anchor is resolved against, and the policy for which of its lines may be
/// touched. Dial enforces that every anchored line was shown to the model by a read; a plain text
/// edit (see [`crate::apply`]) allows every line.
pub trait AnchorTarget {
    /// Lines in the snapshot.
    fn line_count(&self) -> usize;
    /// `path#TAG`, prefixed to resolution errors.
    fn label(&self) -> String;
    /// Last line of the block that starts at `line` (an `N*` anchor), or why there is none.
    fn block_end(&self, line: usize) -> Result<usize, String>;
    /// Refuse an anchor over lines `a..=b` that may not be touched.
    fn check_seen(&mut self, a: usize, b: usize) -> Result<(), String>;
    /// Refuse an insertion at the gap beside `line` (with `neighbour` on its other side) that may
    /// not be touched.
    fn check_gap(&mut self, line: usize, neighbour: Option<usize>) -> Result<(), String>;
    /// Record a non-fatal repair, such as a `>N*` that fell back to `>N`.
    fn warn(&mut self, warning: String);
}

/// Resolve `anchor` against `job`'s snapshot: a replaced range or an insertion gap (after line
/// `g`, 0 = before the first line). Every line the anchor depends on is checked through
/// [`AnchorTarget::check_seen`] / [`AnchorTarget::check_gap`].
pub fn resolve_anchor<T: AnchorTarget + ?Sized>(
    job: &mut T,
    anchor: &Anchor,
) -> Result<Resolved, String> {
    let len = job.line_count();
    let out_of_range = |job: &T, n: usize| {
        format!(
            "{}: line {n} is beyond the end of the file ({len} lines)",
            job.label()
        )
    };
    Ok(match *anchor {
        Anchor::Range(a, b) => {
            if b > len {
                return Err(out_of_range(job, b));
            }
            job.check_seen(a, b)?;
            Resolved::Replace(a, b)
        }
        Anchor::Block(n) => {
            if n > len {
                return Err(out_of_range(job, n));
            }
            let end = job
                .block_end(n)
                .map_err(|e| format!("{}: {e}", job.label()))?;
            job.check_seen(n, end)?;
            Resolved::Replace(n, end)
        }
        Anchor::Before(n) => {
            if len == 0 {
                if n != 1 {
                    return Err(out_of_range(job, n));
                }
                return Ok(Resolved::Insert(0));
            }
            if n > len {
                return Err(out_of_range(job, n));
            }
            let neighbour = (n > 1).then(|| n - 1);
            job.check_gap(n, neighbour)?;
            Resolved::Insert(n - 1)
        }
        Anchor::After(n) => {
            if n > len {
                return Err(out_of_range(job, n));
            }
            job.check_gap(n, (n < len).then_some(n + 1))?;
            Resolved::Insert(n)
        }
        Anchor::AfterBlock(n) => {
            if n > len {
                return Err(out_of_range(job, n));
            }
            match job.block_end(n) {
                Ok(end) => {
                    job.check_seen(n, end)?;
                    Resolved::Insert(end)
                }
                Err(reason) => {
                    job.warn(format!("`>{n}*` did not resolve to a block ({reason}); inserting after line {n} only"));
                    job.check_seen(n, n)?;
                    Resolved::Insert(n)
                }
            }
        }
        Anchor::Tail => {
            // An EOF anchor refers to the final row, not just to the snapshot tag.
            if len > 0 {
                job.check_seen(len, len)?;
            }
            Resolved::Insert(len)
        }
    })
}

/// Most rows the `removed` report lists, and the longest line it shows.
pub(crate) const DROPPED_MAX_ROWS: usize = 12;
pub(crate) const DROPPED_LINE_CAP: usize = 160;

/// Tell the model which existing lines its replacements deleted. `PUT N.=M` replaces N through M
/// inclusive, and an off-by-one silently destroys a neighbouring line; seeing the loss in the very
/// result of the edit lets the model repair it in one step instead of discovering it at the next build.
/// Lines whose text survives in the replacement (moved or re-indented) are not reported. A rewrite
/// of three or more lines that keeps none of them is deliberate, so it is not reported either: the
/// report is for short ranges (an insert written as a replace) and partial overlaps (an edge line
/// lost while its neighbours were kept).
pub fn dropped_report(cur: &[String], edits: &[Edit]) -> String {
    let mut rows: Vec<String> = Vec::new();
    let mut total = 0;
    for edit in edits.iter().filter(|e| !e.insert) {
        let hi = edit.hi.min(cur.len());
        let range = edit.lo..=hi;
        let survives = |old: &String| {
            old.trim().is_empty() || edit.lines.iter().any(|new| new.trim() == old.trim())
        };
        let kept = range.clone().filter(|&n| survives(&cur[n - 1])).count();
        let short = (hi + 1).saturating_sub(edit.lo) <= 2;
        if kept == 0 && !short {
            continue;
        }
        for n in range {
            let old = &cur[n - 1];
            if survives(old) {
                continue;
            }
            total += 1;
            if rows.len() < DROPPED_MAX_ROWS {
                let (shown, cut) = truncate_chars(old, DROPPED_LINE_CAP);
                rows.push(format!("  {n}: {shown}{}\n", if cut { " …" } else { "" }));
            }
        }
    }
    if rows.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "removed lines not in your new text (old numbering; `PUT N.=M` is inclusive, use `PUT >N:` to only add):\n",
    );
    rows.iter().for_each(|row| out.push_str(row));
    if total > rows.len() {
        out.push_str(&format!("  …and {} more\n", total - rows.len()));
    }
    out
}
