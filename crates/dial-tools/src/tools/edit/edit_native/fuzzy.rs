//! Contains third-party MIT-licensed code; see THIRD_PARTY_NOTICES.
//! Pure string algorithms only; Dial owns path authority, witnesses and filesystem transactions.
//! Text/sequence matching primitives shared by `replace`, `patch`, and
//! `sloppy`: Levenshtein similarity, whole-block fuzzy search,
//! line-sequence placement, and context-line placement.

use std::collections::HashMap;

use super::{
    error::EditError,
    text::{
        adjust_indentation, count_leading_whitespace, is_non_empty_line, js_trim, js_trim_end,
        js_trim_start, normalize_for_fuzzy, normalize_unicode, utf16_len,
    },
};

/// Default similarity threshold for fuzzy matching.
pub const DEFAULT_FUZZY_THRESHOLD: f64 = 0.95;
/// Threshold for sequence-based fuzzy matching.
pub const SEQUENCE_FUZZY_THRESHOLD: f64 = 0.92;
/// Fallback threshold for line-based matching without indentation depth.
pub const FALLBACK_THRESHOLD: f64 = 0.8;
/// Threshold for context-line fuzzy matching.
pub const CONTEXT_FUZZY_THRESHOLD: f64 = 0.8;
/// Minimum normalized pattern length for partial matching.
pub const PARTIAL_MATCH_MIN_LENGTH: usize = 6;
/// Minimum pattern-to-line ratio for ambiguous substring matching.
pub const PARTIAL_MATCH_MIN_RATIO: f64 = 0.3;
/// Number of surrounding lines in occurrence previews.
pub const OCCURRENCE_PREVIEW_CONTEXT: usize = 5;
/// Maximum displayed line length in occurrence previews.
pub const OCCURRENCE_PREVIEW_MAX_LEN: usize = 80;
/// Occurrence previews and indices recorded before truncation.
pub const MAX_RECORDED_MATCHES: usize = 5;
/// A fuzzy hit at or above this confidence can dominate weaker siblings.
pub const DOMINANT_FUZZY_MIN_CONFIDENCE: f64 = 0.97;
/// Minimum confidence gap for a dominant fuzzy hit.
pub const DOMINANT_FUZZY_DELTA: f64 = 0.08;
/// Threshold for the final character-level sequence fallback.
pub const CHARACTER_MATCH_THRESHOLD: f64 = 0.92;

/// A located block of text.
#[derive(Debug, Clone, PartialEq)]
pub struct FuzzyMatch {
    pub actual_text: String,
    /// Byte offset of the match start in the searched content.
    pub start_index: usize,
    /// 1-indexed line of the match start.
    pub start_line: u32,
    pub confidence: f64,
}

/// Outcome of [`find_match`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MatchOutcome {
    pub matched: Option<FuzzyMatch>,
    pub closest: Option<FuzzyMatch>,
    pub occurrences: Option<usize>,
    pub occurrence_lines: Option<Vec<u32>>,
    pub occurrence_previews: Option<Vec<String>>,
    pub fuzzy_matches: Option<usize>,
    pub dominant_fuzzy: Option<bool>,
}

/// A byte range excluded from matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExcludedRange {
    pub start_index: usize,
    pub end_index: usize,
}

/// Knobs for [`find_match`].
#[derive(Debug, Clone, Default)]
pub struct FindMatchOptions<'a> {
    pub allow_fuzzy: bool,
    /// Defaults to [`DEFAULT_FUZZY_THRESHOLD`].
    pub threshold: Option<f64>,
    pub excluded_ranges: &'a [ExcludedRange],
}

/// Strategy which located a line sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SequenceMatchStrategy {
    Exact,
    TrimTrailing,
    Trim,
    CommentPrefix,
    Unicode,
    Prefix,
    Substring,
    Fuzzy,
    FuzzyDominant,
    Character,
}

/// Result of a line-sequence search.
#[derive(Debug, Clone, PartialEq)]
pub struct SequenceSearchResult {
    pub index: Option<usize>,
    pub confidence: f64,
    pub match_count: Option<usize>,
    pub match_indices: Option<Vec<usize>>,
    pub strategy: Option<SequenceMatchStrategy>,
}

/// Strategy which located a context line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextMatchStrategy {
    Exact,
    Trim,
    Unicode,
    Prefix,
    Substring,
    Fuzzy,
}

/// Result of a context-line search.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextLineResult {
    pub index: Option<usize>,
    pub confidence: f64,
    pub match_count: Option<usize>,
    pub match_indices: Option<Vec<usize>>,
    pub strategy: Option<ContextMatchStrategy>,
}

#[derive(Debug, Default)]
struct IndexedMatches {
    first_match: Option<usize>,
    match_count: usize,
    match_indices: Vec<usize>,
}

fn collect_indexed_matches(
    start: usize,
    end_inclusive: usize,
    mut predicate: impl FnMut(usize) -> bool,
) -> IndexedMatches {
    let mut matches = IndexedMatches::default();
    if start > end_inclusive {
        return matches;
    }
    for index in start..=end_inclusive {
        if !predicate(index) {
            continue;
        }
        matches.first_match.get_or_insert(index);
        matches.match_count += 1;
        if matches.match_indices.len() < MAX_RECORDED_MATCHES {
            matches.match_indices.push(index);
        }
    }
    matches
}

fn sequence_result(
    matches: &IndexedMatches,
    confidence: f64,
    strategy: SequenceMatchStrategy,
    ambiguous: bool,
) -> Option<SequenceSearchResult> {
    Some(SequenceSearchResult {
        index: Some(matches.first_match?),
        confidence,
        match_count: ambiguous.then_some(matches.match_count),
        match_indices: ambiguous.then(|| matches.match_indices.clone()),
        strategy: Some(strategy),
    })
}

fn context_result(
    matches: &IndexedMatches,
    confidence: f64,
    strategy: ContextMatchStrategy,
) -> Option<ContextLineResult> {
    Some(ContextLineResult {
        index: Some(matches.first_match?),
        confidence,
        match_count: Some(matches.match_count),
        match_indices: Some(matches.match_indices.clone()),
        strategy: Some(strategy),
    })
}

const fn no_sequence_match(confidence: f64, match_count: Option<usize>) -> SequenceSearchResult {
    SequenceSearchResult {
        index: None,
        confidence,
        match_count,
        match_indices: None,
        strategy: None,
    }
}

const fn no_context_match(confidence: f64) -> ContextLineResult {
    ContextLineResult {
        index: None,
        confidence,
        match_count: None,
        match_indices: None,
        strategy: None,
    }
}

#[allow(
    clippy::suspicious_operation_groupings,
    reason = "paired index bounds are intentional"
)]
fn levenshtein_chars(a: &[char], b: &[char]) -> usize {
    if a == b {
        return 0;
    }
    let mut start = 0;
    let shared_limit = a.len().min(b.len());
    while start < shared_limit && a[start] == b[start] {
        start += 1;
    }
    let mut a_end = a.len();
    let mut b_end = b.len();
    while a_end > start && b_end > start && a[a_end - 1] == b[b_end - 1] {
        a_end -= 1;
        b_end -= 1;
    }
    let mut longer = &a[start..a_end];
    let mut shorter = &b[start..b_end];
    if longer.is_empty() {
        return shorter.len();
    }
    if shorter.is_empty() {
        return longer.len();
    }
    if shorter.len() > longer.len() {
        std::mem::swap(&mut longer, &mut shorter);
    }

    let mut row: Vec<usize> = (0..=shorter.len()).collect();
    for (line, &a_char) in longer.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = line + 1;
        for (column, &b_char) in shorter.iter().enumerate() {
            let cell = column + 1;
            let above = row[cell];
            row[cell] = if a_char == b_char {
                diagonal
            } else {
                (above + 1).min(row[cell - 1] + 1).min(diagonal + 1)
            };
            diagonal = above;
        }
    }
    row[shorter.len()]
}

/// Levenshtein edit distance over Unicode scalar values.
///
/// The TypeScript source used UTF-16 code units. Rust deliberately uses
/// Unicode scalar values, so astral characters count as one element.
pub fn levenshtein_distance(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    levenshtein_chars(&a_chars, &b_chars)
}

/// [`levenshtein_distance`] over pre-collected chars, or `None` above `max`.
///
/// Only the `2·max + 1` diagonals that can stay within `max` are computed,
/// so the cost is O(len·max) instead of O(len²).
pub fn levenshtein_within(a: &[char], b: &[char], max: usize) -> Option<usize> {
    if a == b {
        return Some(0);
    }
    let shared = a
        .iter()
        .zip(b)
        .take_while(|(left, right)| left == right)
        .count();
    let (a, b) = (&a[shared..], &b[shared..]);
    let shared = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(left, right)| left == right)
        .count();
    let (a, b) = (&a[..a.len() - shared], &b[..b.len() - shared]);
    let (longer, shorter) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let (rows, columns) = (longer.len(), shorter.len());
    if rows - columns > max {
        return None;
    }
    if columns == 0 {
        return Some(rows);
    }
    // No distance exceeds `rows`; capping keeps `over` from overflowing.
    let max = max.min(rows);
    let over = max + 1;
    let mut previous: Vec<usize> = (0..=columns).map(|column| column.min(over)).collect();
    let mut current = vec![over; columns + 1];
    for row in 1..=rows {
        let low = row.saturating_sub(max).max(1);
        let high = (row + max).min(columns);
        current[0] = row.min(over);
        if low > 1 {
            current[low - 1] = over;
        }
        let mut row_min = current[0];
        let character = longer[row - 1];
        for column in low..=high {
            let substitute = previous[column - 1] + usize::from(character != shorter[column - 1]);
            let value = substitute
                .min(previous[column] + 1)
                .min(current[column - 1] + 1)
                .min(over);
            current[column] = value;
            row_min = row_min.min(value);
        }
        if high < columns {
            current[high + 1] = over;
        }
        if row_min > max {
            return None;
        }
        std::mem::swap(&mut previous, &mut current);
    }
    let distance = previous[columns];
    (distance <= max).then_some(distance)
}

/// [`levenshtein_distance`] from one fixed pattern to many texts.
///
/// Myers' bit-parallel algorithm with Hyyrö's 64-row blocks costs
/// O(text · ⌈pattern / 64⌉) word operations once the pattern's character
/// masks are built.
pub struct PatternDistance {
    len: usize,
    words: usize,
    /// Masks for ASCII characters, `words` per code point.
    ascii: Vec<u64>,
    other: HashMap<char, Vec<u64>>,
    zeros: Vec<u64>,
    /// The last pattern row's bit in the last word.
    last_bit: u64,
}

impl PatternDistance {
    pub fn new(pattern: &[char]) -> Self {
        let len = pattern.len();
        let words = len.div_ceil(64).max(1);
        let mut ascii = vec![0; 128 * words];
        let mut other: HashMap<char, Vec<u64>> = HashMap::new();
        for (row, &character) in pattern.iter().enumerate() {
            let (word, bit) = (row / 64, 1u64 << (row % 64));
            if character.is_ascii() {
                ascii[character as usize * words + word] |= bit;
            } else {
                other.entry(character).or_insert_with(|| vec![0; words])[word] |= bit;
            }
        }
        let last_bit = 1u64 << (len.saturating_sub(1) % 64);
        Self {
            len,
            words,
            ascii,
            other,
            zeros: vec![0; words],
            last_bit,
        }
    }

    /// Edit distance between the pattern and `text`.
    pub fn distance(&self, text: &[char]) -> usize {
        if self.len == 0 {
            return text.len();
        }
        let words = self.words;
        // Vertical deltas between adjacent rows: all +1 in column 0.
        let mut positive = vec![!0u64; words];
        let mut negative = vec![0u64; words];
        let mut score = self.len;
        for &character in text {
            let masks = if character.is_ascii() {
                &self.ascii[character as usize * words..][..words]
            } else {
                self.other
                    .get(&character)
                    .map_or(&self.zeros[..], Vec::as_slice)
            };
            // Global distance: the top row grows by one per text character.
            let (mut carry_positive, mut carry_negative) = (true, false);
            for word in 0..words {
                let (vertical_positive, vertical_negative) = (positive[word], negative[word]);
                let mut equal = masks[word];
                let vertical = equal | vertical_negative;
                if carry_negative {
                    equal |= 1;
                }
                let horizontal = ((equal & vertical_positive).wrapping_add(vertical_positive)
                    ^ vertical_positive)
                    | equal;
                let mut horizontal_positive = vertical_negative | !(horizontal | vertical_positive);
                let mut horizontal_negative = vertical_positive & horizontal;
                let high = if word + 1 == words {
                    self.last_bit
                } else {
                    1 << 63
                };
                let out_positive = horizontal_positive & high != 0;
                let out_negative = horizontal_negative & high != 0;
                horizontal_positive = (horizontal_positive << 1) | u64::from(carry_positive);
                horizontal_negative = (horizontal_negative << 1) | u64::from(carry_negative);
                positive[word] = horizontal_negative | !(vertical | horizontal_positive);
                negative[word] = horizontal_positive & vertical;
                (carry_positive, carry_negative) = (out_positive, out_negative);
            }
            if carry_positive {
                score += 1;
            } else if carry_negative {
                score -= 1;
            }
        }
        score
    }
}

/// Similarity in `[0, 1]`: `1 - distance / max_len`.
pub fn similarity(a: &str, b: &str) -> f64 {
    let max_len = a.chars().count().max(b.chars().count());
    if max_len == 0 {
        return 1.0;
    }
    1.0 - levenshtein_distance(a, b) as f64 / max_len as f64
}

fn format_preview_window(lines: &[&str], center_index: usize) -> String {
    let start = center_index.saturating_sub(OCCURRENCE_PREVIEW_CONTEXT);
    let end = lines
        .len()
        .min(center_index + OCCURRENCE_PREVIEW_CONTEXT + 1);
    lines[start..end]
        .iter()
        .enumerate()
        .map(|(offset, line)| {
            let truncated = if utf16_len(line) > OCCURRENCE_PREVIEW_MAX_LEN {
                let mut units = 0;
                let mut text = String::new();
                for ch in line.chars() {
                    let width = ch.len_utf16();
                    if units + width > OCCURRENCE_PREVIEW_MAX_LEN - 1 {
                        break;
                    }
                    text.push(ch);
                    units += width;
                }
                text.push('…');
                text
            } else {
                (*line).to_owned()
            };
            format!("  {} | {truncated}", start + offset + 1)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn overlaps_excluded(start: usize, end: usize, ranges: &[ExcludedRange]) -> bool {
    ranges
        .iter()
        .any(|range| start < range.end_index && end > range.start_index)
}

fn find_exact_match_outcome(
    content: &str,
    target: &str,
    excluded_ranges: &[ExcludedRange],
) -> Option<MatchOutcome> {
    let mut first_index = None;
    let mut occurrences = 0;
    let mut recorded_indices = Vec::new();
    let mut search_start = 0;
    while search_start <= content.len().saturating_sub(target.len()) {
        let Some(relative) = content[search_start..].find(target) else {
            break;
        };
        let index = search_start + relative;
        let end_index = index + target.len();
        if !overlaps_excluded(index, end_index, excluded_ranges) {
            first_index.get_or_insert(index);
            occurrences += 1;
            if recorded_indices.len() < MAX_RECORDED_MATCHES {
                recorded_indices.push(index);
            }
        }
        // Advance past the whole match, as `str::match_indices` does in the replace-all path,
        // so both paths count the same spans and a count above one means distinct replaceable spans.
        search_start = end_index;
    }
    let first_index = first_index?;
    if occurrences > 1 {
        let content_lines: Vec<&str> = content.split('\n').collect();
        let mut occurrence_lines = Vec::with_capacity(recorded_indices.len());
        let mut occurrence_previews = Vec::with_capacity(recorded_indices.len());
        for index in recorded_indices {
            let line_number = content[..index]
                .bytes()
                .filter(|byte| *byte == b'\n')
                .count()
                + 1;
            occurrence_lines.push(line_number as u32);
            occurrence_previews.push(format_preview_window(&content_lines, line_number - 1));
        }
        return Some(MatchOutcome {
            occurrences: Some(occurrences),

            occurrence_lines: Some(occurrence_lines),
            occurrence_previews: Some(occurrence_previews),
            ..MatchOutcome::default()
        });
    }
    let start_line = content[..first_index]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count() as u32
        + 1;
    Some(MatchOutcome {
        matched: Some(FuzzyMatch {
            actual_text: target.to_owned(),
            start_index: first_index,
            start_line,
            confidence: 1.0,
        }),
        ..MatchOutcome::default()
    })
}

fn relative_indent_depths_into(indents: &[Option<usize>], out: &mut Vec<usize>) {
    out.clear();
    let min_indent = indents.iter().flatten().copied().min().unwrap_or(0);
    let indent_unit = indents
        .iter()
        .flatten()
        .filter_map(|&indent| indent.checked_sub(min_indent))
        .filter(|&step| step > 0)
        .min()
        .unwrap_or(1);
    out.extend(indents.iter().map(|indent| match indent {
        None => 0,
        Some(_) if indent_unit == 0 => 0,
        Some(indent) => ((indent - min_indent) as f64 / indent_unit as f64).round() as usize,
    }));
}

fn relative_indent_depths(lines: &[&str]) -> Vec<usize> {
    let indents: Vec<Option<usize>> = lines
        .iter()
        .map(|line| is_non_empty_line(line).then(|| count_leading_whitespace(line)))
        .collect();
    let mut depths = Vec::with_capacity(lines.len());
    relative_indent_depths_into(&indents, &mut depths);
    depths
}

fn normalize_lines(lines: &[&str], include_depth: bool) -> Vec<String> {
    let depths = include_depth.then(|| relative_indent_depths(lines));
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let trimmed = js_trim(line);
            let prefix = depths
                .as_ref()
                .map_or_else(|| "|".to_owned(), |values| format!("{}|", values[index]));
            if trimmed.is_empty() {
                prefix
            } else {
                prefix + &normalize_for_fuzzy(trimmed)
            }
        })
        .collect()
}

fn line_offsets(lines: &[&str]) -> Vec<usize> {
    let mut offsets = Vec::with_capacity(lines.len());
    let mut offset = 0;
    for (index, line) in lines.iter().enumerate() {
        offsets.push(offset);
        offset += line.len() + usize::from(index + 1 < lines.len());
    }
    offsets
}

#[derive(Debug)]
struct BestFuzzyMatch {
    best: Option<FuzzyMatch>,
    above_threshold_count: usize,
    above_threshold_lines: Vec<u32>,
    second_best_score: f64,
}

fn digit_count(mut n: usize) -> usize {
    let mut digits = 1;
    while n >= 10 {
        n /= 10;
        digits += 1;
    }
    digits
}

fn best_fuzzy_match_core(
    content_lines: &[&str],
    target_lines: &[&str],
    offsets: &[usize],
    threshold: f64,
    include_depth: bool,
    excluded_ranges: &[ExcludedRange],
) -> BestFuzzyMatch {
    let target_normalized = normalize_lines(target_lines, include_depth);
    // Normalize each content line's trimmed body once up front; `include_depth` only varies the
    // short `<depth>|` prefix per window, so both passes share O(N) normalization and exact
    // length-difference upper-bound pruning.
    let content_bodies: Vec<String> = content_lines
        .iter()
        .map(|line| {
            let trimmed = js_trim(line);
            if trimmed.is_empty() {
                String::new()
            } else {
                normalize_for_fuzzy(trimmed)
            }
        })
        .collect();
    let content_body_chars: Vec<usize> = content_bodies
        .iter()
        .map(|body| body.chars().count())
        .collect();
    let content_indents: Vec<Option<usize>> = if include_depth {
        content_lines
            .iter()
            .map(|line| is_non_empty_line(line).then(|| count_leading_whitespace(line)))
            .collect()
    } else {
        Vec::new()
    };
    let mut depths_buf: Vec<usize> =
        Vec::with_capacity(if include_depth { target_lines.len() } else { 0 });
    let content_normalized = (!include_depth).then(|| {
        content_bodies
            .iter()
            .map(|body| {
                let mut line = String::with_capacity(body.len() + 1);
                line.push('|');
                line.push_str(body);
                line
            })
            .collect::<Vec<_>>()
    });
    let target_chars: Vec<usize> = target_normalized
        .iter()
        .map(|line| line.chars().count())
        .collect();
    let mut best = None;
    let mut best_score = -1.0;
    let mut second_best_score = -1.0;
    let mut above_threshold_count = 0;
    let mut above_threshold_lines: Vec<u32> = Vec::new();
    let width = target_lines.len();
    for start in 0..=content_lines.len() - width {
        let start_index = offsets[start];
        let end_line = start + width - 1;
        let end_index = (offsets[end_line] + content_lines[end_line].len()).max(start_index + 1);
        if overlaps_excluded(start_index, end_index, excluded_ranges) {
            continue;
        }
        let window = &content_lines[start..start + width];
        if include_depth {
            relative_indent_depths_into(&content_indents[start..start + width], &mut depths_buf);
        }
        // Edit distance is at least the length difference, so this bounds the window's score from
        // above. A window that cannot reach the threshold or the second-best score cannot change
        // the best match, the second-best score or the above-threshold count: skip the full
        // Levenshtein comparison.
        let bound = target_chars
            .iter()
            .enumerate()
            .map(|(j, &a)| {
                let prefix_len = if include_depth {
                    digit_count(depths_buf[j]) + 1
                } else {
                    1
                };
                let b = content_body_chars[start + j] + prefix_len;
                let longest = a.max(b);
                if longest == 0 {
                    1.0
                } else {
                    1.0 - a.abs_diff(b) as f64 / longest as f64
                }
            })
            .sum::<f64>()
            / width as f64;
        if bound + 1e-9 < threshold && bound + 1e-9 < second_best_score {
            continue;
        }
        let owned_window;
        let window_normalized: &[String] = match &content_normalized {
            Some(all) => &all[start..start + width],
            None => {
                owned_window = depths_buf
                    .iter()
                    .enumerate()
                    .map(|(j, &depth)| format!("{depth}|{}", content_bodies[start + j]))
                    .collect::<Vec<_>>();
                &owned_window
            }
        };
        let score = target_normalized
            .iter()
            .zip(window_normalized)
            .map(|(target, actual)| similarity(target, actual))
            .sum::<f64>()
            / target_lines.len() as f64;
        if score >= threshold {
            above_threshold_count += 1;
            if above_threshold_lines.len() < MAX_RECORDED_MATCHES {
                above_threshold_lines.push(start as u32 + 1);
            }
        }
        if score > best_score {
            second_best_score = best_score;
            best_score = score;
            best = Some(FuzzyMatch {
                actual_text: window.join("\n"),
                start_index,
                start_line: start as u32 + 1,
                confidence: score,
            });
        } else if score > second_best_score {
            second_best_score = score;
        }
    }
    BestFuzzyMatch {
        best,
        above_threshold_count,
        above_threshold_lines,
        second_best_score,
    }
}

fn best_fuzzy_match(
    content: &str,
    target: &str,
    threshold: f64,
    excluded_ranges: &[ExcludedRange],
) -> BestFuzzyMatch {
    let content_lines: Vec<&str> = content.split('\n').collect();
    let target_lines: Vec<&str> = target.split('\n').collect();
    if target.is_empty() || target_lines.len() > content_lines.len() {
        return BestFuzzyMatch {
            best: None,
            above_threshold_count: 0,
            above_threshold_lines: Vec::new(),
            second_best_score: 0.0,
        };
    }
    let offsets = line_offsets(&content_lines);
    let mut result = best_fuzzy_match_core(
        &content_lines,
        &target_lines,
        &offsets,
        threshold,
        true,
        excluded_ranges,
    );
    if result
        .best
        .as_ref()
        .is_some_and(|best| best.confidence < threshold && best.confidence >= FALLBACK_THRESHOLD)
    {
        let without_depth = best_fuzzy_match_core(
            &content_lines,
            &target_lines,
            &offsets,
            threshold,
            false,
            excluded_ranges,
        );
        if without_depth.best.as_ref().is_some_and(|candidate| {
            result
                .best
                .as_ref()
                .is_none_or(|best| candidate.confidence > best.confidence)
        }) {
            result = without_depth;
        }
    }
    result
}

/// Locate `target` in `content`: exact first, then deterministic normalized tiers, then fuzzy
/// Levenshtein search when allowed. Excluded ranges are invisible to all passes.
pub fn find_match(content: &str, target: &str, options: &FindMatchOptions<'_>) -> MatchOutcome {
    if target.is_empty() {
        return MatchOutcome::default();
    }
    if let Some(exact) = find_exact_match_outcome(content, target, options.excluded_ranges) {
        return exact;
    }
    if options.allow_fuzzy
        && let Some(tiered) =
            find_deterministic_tier_match(content, target, options.excluded_ranges)
    {
        return MatchOutcome {
            matched: Some(tiered.clone()),
            closest: Some(tiered),
            ..MatchOutcome::default()
        };
    }
    let threshold = options.threshold.unwrap_or(DEFAULT_FUZZY_THRESHOLD);
    let result = best_fuzzy_match(content, target, threshold, options.excluded_ranges);
    let Some(best) = result.best else {
        return MatchOutcome::default();
    };
    if options.allow_fuzzy && best.confidence >= threshold {
        if result.above_threshold_count == 1 {
            return MatchOutcome {
                matched: Some(best.clone()),
                closest: Some(best),
                ..MatchOutcome::default()
            };
        }
        if result.above_threshold_count > 1
            && best.confidence >= DOMINANT_FUZZY_MIN_CONFIDENCE
            && best.confidence - result.second_best_score >= DOMINANT_FUZZY_DELTA
        {
            return MatchOutcome {
                matched: Some(best.clone()),
                closest: Some(best),
                fuzzy_matches: Some(result.above_threshold_count),
                dominant_fuzzy: Some(true),
                ..MatchOutcome::default()
            };
        }
    }
    MatchOutcome {
        closest: Some(best),
        fuzzy_matches: Some(result.above_threshold_count),
        occurrence_lines: Some(result.above_threshold_lines),
        ..MatchOutcome::default()
    }
}

/// Deterministic multi-tier fallback before Levenshtein fuzzy search:
/// 1. Trailing-whitespace trimmed exact
/// 2. Leading+trailing whitespace trimmed (indentation-flexible exact)
/// 3. Internal ASCII whitespace collapsed
/// 4. Unicode/fuzzy-normalized line exact
/// 5. Stripped accidental `LINE:` / `LINE|` prefixes copied from `read` output
///
/// Each tier succeeds only when it finds a unique non-excluded match.
fn find_deterministic_tier_match(
    content: &str,
    target: &str,
    excluded_ranges: &[ExcludedRange],
) -> Option<FuzzyMatch> {
    let target_lines: Vec<&str> = target.split('\n').collect();
    if target_lines.is_empty() || target_lines.iter().all(|line| js_trim(line).is_empty()) {
        return None;
    }
    let content_spans = line_byte_spans(content);
    if content_spans.len() < target_lines.len() {
        return None;
    }

    if let Some(hit) = find_unique_line_tier(
        content,
        &content_spans,
        &target_lines,
        excluded_ranges,
        |line| js_trim_end(line).to_owned(),
    ) {
        return Some(hit);
    }
    if let Some(hit) = find_unique_line_tier(
        content,
        &content_spans,
        &target_lines,
        excluded_ranges,
        |line| js_trim(line).to_owned(),
    ) {
        return Some(hit);
    }
    if let Some(hit) = find_unique_line_tier(
        content,
        &content_spans,
        &target_lines,
        excluded_ranges,
        collapse_ascii_whitespace,
    ) {
        return Some(hit);
    }
    if let Some(hit) = find_unique_line_tier(
        content,
        &content_spans,
        &target_lines,
        excluded_ranges,
        |line| normalize_for_fuzzy(js_trim(line)),
    ) {
        return Some(hit);
    }
    if let Some(stripped) = strip_line_number_prefixes(&target_lines) {
        let stripped_refs: Vec<&str> = stripped.iter().map(String::as_str).collect();
        if let Some(hit) = find_unique_line_tier(
            content,
            &content_spans,
            &stripped_refs,
            excluded_ranges,
            |line| js_trim(line).to_owned(),
        ) {
            return Some(hit);
        }
    }
    None
}

fn line_byte_spans(content: &str) -> Vec<(usize, usize, &str)> {
    let mut spans = Vec::new();
    let mut start = 0usize;
    for part in content.split('\n') {
        let end = start + part.len();
        spans.push((start, end, part));
        start = end.saturating_add(1);
    }
    spans
}

fn collapse_ascii_whitespace(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_ws = false;
    for ch in js_trim(line).chars() {
        if ch.is_ascii_whitespace() {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    out
}

/// If every non-empty line starts with `<digits>:` or `<digits>|` (accidental copy from `read`
/// output), strip that prefix and return the cleaned lines.
fn strip_line_number_prefixes(lines: &[&str]) -> Option<Vec<String>> {
    let mut stripped_any = false;
    let mut out = Vec::with_capacity(lines.len());
    for &line in lines {
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            out.push(String::new());
            continue;
        }
        let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let rest = &trimmed[digits..];
        let body = rest.strip_prefix(':').or_else(|| rest.strip_prefix('|'))?;
        stripped_any = true;
        out.push(body.to_owned());
    }
    stripped_any.then_some(out)
}

fn find_unique_line_tier(
    content: &str,
    content_spans: &[(usize, usize, &str)],
    target_lines: &[&str],
    excluded_ranges: &[ExcludedRange],
    normalize: fn(&str) -> String,
) -> Option<FuzzyMatch> {
    let normalized_target: Vec<String> = target_lines.iter().map(|line| normalize(line)).collect();
    let window = normalized_target.len();
    let mut found: Option<FuzzyMatch> = None;
    for start_idx in 0..=content_spans.len().saturating_sub(window) {
        let byte_start = content_spans[start_idx].0;
        let byte_end = content_spans[start_idx + window - 1].1;
        if excluded_ranges
            .iter()
            .any(|range| byte_start < range.end_index && byte_end > range.start_index)
        {
            continue;
        }
        let matched = (0..window).all(|offset| {
            normalize(content_spans[start_idx + offset].2) == normalized_target[offset]
        });
        if !matched {
            continue;
        }
        if found.is_some() {
            // Ambiguous under this tier: let stricter/subsequent tiers decide.
            return None;
        }
        found = Some(FuzzyMatch {
            actual_text: content[byte_start..byte_end].to_owned(),
            start_index: byte_start,
            start_line: (start_idx + 1) as u32,
            confidence: 0.99,
        });
    }
    found
}

fn matches_at<T>(
    lines: &[T],
    pattern: &[T],
    index: usize,
    mut compare: impl FnMut(&T, &T) -> bool,
) -> bool {
    pattern
        .iter()
        .enumerate()
        .all(|(offset, expected)| compare(&lines[index + offset], expected))
}

fn fuzzy_score_at(lines: &[String], pattern: &[String], index: usize, min_score: f64) -> f64 {
    let count = pattern.len();
    let mut total = 0.0;
    for (offset, pat) in pattern.iter().enumerate() {
        let line = &lines[index + offset];
        if line == pat {
            total += 1.0;
            continue;
        }
        let remaining = count - offset - 1;
        let line_len = line.chars().count();
        let pat_len = pat.chars().count();
        let max_len = line_len.max(pat_len);
        let upper_bound = if max_len == 0 {
            1.0
        } else {
            1.0 - line_len.abs_diff(pat_len) as f64 / max_len as f64
        };
        if (total + upper_bound + remaining as f64) / (count as f64) < min_score {
            return total / count as f64;
        }
        if upper_bound > 0.0 {
            total += similarity(line, pat);
        }
        if (total + remaining as f64) / (count as f64) < min_score {
            return total / count as f64;
        }
    }
    total / count as f64
}

fn norm_starts_with(line: &str, pattern: &str) -> bool {
    if pattern.is_empty() {
        line.is_empty()
    } else {
        line.starts_with(pattern)
    }
}

fn norm_includes(line: &str, pattern: &str) -> bool {
    let pattern_len = pattern.chars().count();
    let line_len = line.chars().count();
    if pattern.is_empty() {
        return line.is_empty();
    }
    pattern_len >= PARTIAL_MATCH_MIN_LENGTH
        && line.contains(pattern)
        && pattern_len as f64 / line_len.max(1) as f64 >= PARTIAL_MATCH_MIN_RATIO
}

fn strip_comment_prefix(line: &str) -> &str {
    let trimmed = js_trim_start(line);
    let without = if let Some(rest) = trimmed.strip_prefix("/*") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("*/") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("//") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix('*') {
        rest
    } else if let Some(rest) = trimmed.strip_prefix('#') {
        rest
    } else if let Some(rest) = trimmed.strip_prefix(';') {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("/ ") {
        rest
    } else {
        trimmed
    };
    js_trim_start(without)
}

/// Every pass reports how many places match, so callers can tell a unique match from the first
/// of several. Treating duplicate exact matches as unique let line hints and context-free
/// fallbacks silently edit the wrong occurrence.
fn run_sequence_passes(
    lines: &[&str],
    pattern: &[&str],
    from: usize,
    to: usize,
    allow_fuzzy: bool,
    normalized: &mut Option<(Vec<String>, Vec<String>)>,
) -> Option<SequenceSearchResult> {
    let exact = collect_indexed_matches(from, to, |index| {
        matches_at(lines, pattern, index, |a, b| a == b)
    });
    if let Some(result) = sequence_result(&exact, 1.0, SequenceMatchStrategy::Exact, true) {
        return Some(result);
    }
    let trailing = collect_indexed_matches(from, to, |index| {
        matches_at(lines, pattern, index, |a, b| {
            js_trim_end(a) == js_trim_end(b)
        })
    });
    if let Some(result) =
        sequence_result(&trailing, 0.99, SequenceMatchStrategy::TrimTrailing, true)
    {
        return Some(result);
    }
    let trimmed = collect_indexed_matches(from, to, |index| {
        matches_at(lines, pattern, index, |a, b| js_trim(a) == js_trim(b))
    });
    if let Some(result) = sequence_result(&trimmed, 0.98, SequenceMatchStrategy::Trim, true) {
        return Some(result);
    }
    let comments = collect_indexed_matches(from, to, |index| {
        matches_at(lines, pattern, index, |a, b| {
            strip_comment_prefix(a) == strip_comment_prefix(b)
        })
    });
    if let Some(result) =
        sequence_result(&comments, 0.975, SequenceMatchStrategy::CommentPrefix, true)
    {
        return Some(result);
    }
    let unicode = collect_indexed_matches(from, to, |index| {
        matches_at(lines, pattern, index, |a, b| {
            normalize_unicode(a) == normalize_unicode(b)
        })
    });
    if let Some(result) = sequence_result(&unicode, 0.97, SequenceMatchStrategy::Unicode, true) {
        return Some(result);
    }
    if !allow_fuzzy {
        return None;
    }
    let (lines_normalized, pattern_normalized) = normalized.get_or_insert_with(|| {
        (
            lines.iter().map(|line| normalize_for_fuzzy(line)).collect(),
            pattern
                .iter()
                .map(|line| normalize_for_fuzzy(line))
                .collect(),
        )
    });
    let prefix = collect_indexed_matches(from, to, |index| {
        matches_at(lines_normalized, pattern_normalized, index, |a, b| {
            norm_starts_with(a, b)
        })
    });
    if let Some(result) = sequence_result(&prefix, 0.965, SequenceMatchStrategy::Prefix, true) {
        return Some(result);
    }
    let substring = collect_indexed_matches(from, to, |index| {
        matches_at(lines_normalized, pattern_normalized, index, |a, b| {
            norm_includes(a, b)
        })
    });
    sequence_result(&substring, 0.94, SequenceMatchStrategy::Substring, true)
}

/// Locate `pattern` lines through the exact-to-character fallback ladder.
pub fn seek_sequence(
    lines: &[&str],
    pattern: &[&str],
    start: usize,
    eof: bool,
    allow_fuzzy: bool,
) -> SequenceSearchResult {
    if pattern.is_empty() {
        return SequenceSearchResult {
            index: Some(start),
            confidence: 1.0,
            match_count: None,
            match_indices: None,
            strategy: Some(SequenceMatchStrategy::Exact),
        };
    }
    if pattern.len() > lines.len() {
        return no_sequence_match(0.0, None);
    }
    let max_start = lines.len() - pattern.len();
    let search_start = if eof { max_start } else { start };
    let mut normalized: Option<(Vec<String>, Vec<String>)> = None;
    if let Some(result) = run_sequence_passes(
        lines,
        pattern,
        search_start,
        max_start,
        allow_fuzzy,
        &mut normalized,
    ) {
        return result;
    }
    if eof
        && search_start > start
        && let Some(result) = run_sequence_passes(
            lines,
            pattern,
            start,
            max_start,
            allow_fuzzy,
            &mut normalized,
        )
    {
        return result;
    }
    if !allow_fuzzy {
        return no_sequence_match(0.0, None);
    }
    let (lines_normalized, pattern_normalized) = normalized.get_or_insert_with(|| {
        (
            lines.iter().map(|line| normalize_for_fuzzy(line)).collect(),
            pattern
                .iter()
                .map(|line| normalize_for_fuzzy(line))
                .collect(),
        )
    });

    let mut best_score = 0.0;
    let mut second_best_score = 0.0;
    let mut best_index = None;
    let mut fuzzy_matches = IndexedMatches::default();
    let fuzzy_bail = SEQUENCE_FUZZY_THRESHOLD - DOMINANT_FUZZY_DELTA;
    let mut score_range = |from: usize, to: usize| {
        if from > to {
            return;
        }
        for index in from..=to {
            let score = fuzzy_score_at(lines_normalized, pattern_normalized, index, fuzzy_bail);
            if score >= SEQUENCE_FUZZY_THRESHOLD {
                fuzzy_matches.first_match.get_or_insert(index);
                fuzzy_matches.match_count += 1;
                if fuzzy_matches.match_indices.len() < MAX_RECORDED_MATCHES {
                    fuzzy_matches.match_indices.push(index);
                }
            }
            if score > best_score {
                second_best_score = best_score;
                best_score = score;
                best_index = Some(index);
            } else if score > second_best_score {
                second_best_score = score;
            }
        }
    };
    score_range(search_start, max_start);
    if eof && search_start > start {
        score_range(start, search_start - 1);
    }
    if let Some(index) = best_index.filter(|_| best_score >= SEQUENCE_FUZZY_THRESHOLD) {
        let dominant = fuzzy_matches.match_count > 1
            && best_score >= DOMINANT_FUZZY_MIN_CONFIDENCE
            && best_score - second_best_score >= DOMINANT_FUZZY_DELTA;
        return SequenceSearchResult {
            index: Some(index),
            confidence: best_score,
            match_count: Some(if dominant {
                1
            } else {
                fuzzy_matches.match_count
            }),
            match_indices: Some(fuzzy_matches.match_indices),
            strategy: Some(if dominant {
                SequenceMatchStrategy::FuzzyDominant
            } else {
                SequenceMatchStrategy::Fuzzy
            }),
        };
    }

    let pattern_text = pattern.join("\n");
    let content_text = lines.get(start..).unwrap_or_default().join("\n");
    let outcome = find_match(
        &content_text,
        &pattern_text,
        &FindMatchOptions {
            allow_fuzzy: true,
            threshold: Some(CHARACTER_MATCH_THRESHOLD),
            excluded_ranges: &[],
        },
    );
    if let Some(matched) = outcome.matched {
        let line_index = start
            + content_text[..matched.start_index]
                .bytes()
                .filter(|byte| *byte == b'\n')
                .count();
        return SequenceSearchResult {
            index: Some(line_index),
            confidence: matched.confidence,
            match_count: Some(outcome.occurrences.or(outcome.fuzzy_matches).unwrap_or(1)),
            match_indices: None,
            strategy: Some(SequenceMatchStrategy::Character),
        };
    }
    no_sequence_match(best_score, outcome.occurrences.or(outcome.fuzzy_matches))
}

/// Best-scoring placement of `pattern` regardless of threshold.
pub fn find_closest_sequence_match(
    lines: &[&str],

    pattern: &[&str],
    start: Option<usize>,
    eof: bool,
) -> (Option<usize>, f64, SequenceMatchStrategy) {
    let start = start.unwrap_or(0);
    if pattern.is_empty() {
        return (Some(start), 1.0, SequenceMatchStrategy::Exact);
    }
    if pattern.len() > lines.len() {
        return (None, 0.0, SequenceMatchStrategy::Fuzzy);
    }
    let max_start = lines.len() - pattern.len();
    let search_start = if eof { max_start } else { start };
    let lines_normalized: Vec<String> =
        lines.iter().map(|line| normalize_for_fuzzy(line)).collect();
    let pattern_normalized: Vec<String> = pattern
        .iter()
        .map(|line| normalize_for_fuzzy(line))
        .collect();
    let mut best_index = None;
    let mut best_score = 0.0;
    if search_start <= max_start {
        for index in search_start..=max_start {
            let score = fuzzy_score_at(&lines_normalized, &pattern_normalized, index, best_score);
            if score > best_score {
                best_score = score;
                best_index = Some(index);
            }
        }
    }
    if eof && search_start > start {
        for index in start..search_start {
            let score = fuzzy_score_at(&lines_normalized, &pattern_normalized, index, best_score);
            if score > best_score {
                best_score = score;
                best_index = Some(index);
            }
        }
    }
    (best_index, best_score, SequenceMatchStrategy::Fuzzy)
}

/// Locate a single `@@ context` line at or after `start_from`.
pub fn find_context_line(
    lines: &[&str],
    context: &str,
    start_from: usize,
    allow_fuzzy: bool,
    skip_function_fallback: bool,
) -> ContextLineResult {
    if lines.is_empty() || start_from >= lines.len() {
        return no_context_match(0.0);
    }
    let end = lines.len() - 1;
    let trimmed_context = js_trim(context);
    let exact = collect_indexed_matches(start_from, end, |index| lines[index] == context);
    if let Some(result) = context_result(&exact, 1.0, ContextMatchStrategy::Exact) {
        return result;
    }
    let trimmed = collect_indexed_matches(start_from, end, |index| {
        js_trim(lines[index]) == trimmed_context
    });
    if let Some(result) = context_result(&trimmed, 0.99, ContextMatchStrategy::Trim) {
        return result;
    }
    let normalized_context = normalize_unicode(context);
    let unicode = collect_indexed_matches(start_from, end, |index| {
        normalize_unicode(lines[index]) == normalized_context
    });
    if let Some(result) = context_result(&unicode, 0.98, ContextMatchStrategy::Unicode) {
        return result;
    }
    if !allow_fuzzy {
        return no_context_match(0.0);
    }
    let context_normalized = normalize_for_fuzzy(context);
    if !context_normalized.is_empty() {
        let prefix = collect_indexed_matches(start_from, end, |index| {
            normalize_for_fuzzy(lines[index]).starts_with(&context_normalized)
        });
        if let Some(result) = context_result(&prefix, 0.96, ContextMatchStrategy::Prefix) {
            return result;
        }
    }
    if context_normalized.chars().count() >= PARTIAL_MATCH_MIN_LENGTH {
        let context_len = context_normalized.chars().count();
        let all_substrings: Vec<(usize, f64)> = (start_from..lines.len())
            .filter_map(|index| {
                let normalized = normalize_for_fuzzy(lines[index]);
                normalized.contains(&context_normalized).then(|| {
                    (
                        index,
                        context_len as f64 / normalized.chars().count().max(1) as f64,
                    )
                })
            })
            .collect();
        let match_indices: Vec<usize> = all_substrings
            .iter()
            .take(MAX_RECORDED_MATCHES)
            .map(|(index, _)| *index)
            .collect();
        if all_substrings.len() == 1 {
            return ContextLineResult {
                index: Some(all_substrings[0].0),
                confidence: 0.94,
                match_count: Some(1),
                match_indices: Some(match_indices),
                strategy: Some(ContextMatchStrategy::Substring),
            };
        }
        let qualifying: Vec<usize> = all_substrings
            .iter()
            .filter_map(|(index, ratio)| (*ratio >= PARTIAL_MATCH_MIN_RATIO).then_some(*index))
            .collect();
        if let Some(&first) = qualifying.first() {
            return ContextLineResult {
                index: Some(first),
                confidence: 0.94,
                match_count: Some(qualifying.len()),
                match_indices: Some(match_indices),
                strategy: Some(ContextMatchStrategy::Substring),
            };
        }
        if all_substrings.len() > 1 {
            return ContextLineResult {
                index: Some(all_substrings[0].0),
                confidence: 0.94,
                match_count: Some(all_substrings.len()),
                match_indices: Some(match_indices),
                strategy: Some(ContextMatchStrategy::Substring),
            };
        }
    }

    let mut best_index = None;
    let mut best_score = 0.0;
    let mut fuzzy_matches = IndexedMatches::default();
    for (index, &line) in lines.iter().enumerate().skip(start_from) {
        let score = similarity(&normalize_for_fuzzy(line), &context_normalized);
        if score >= CONTEXT_FUZZY_THRESHOLD {
            fuzzy_matches.first_match.get_or_insert(index);
            fuzzy_matches.match_count += 1;
            if fuzzy_matches.match_indices.len() < MAX_RECORDED_MATCHES {
                fuzzy_matches.match_indices.push(index);
            }
        }
        if score > best_score {
            best_score = score;
            best_index = Some(index);
        }
    }
    if let Some(index) = best_index.filter(|_| best_score >= CONTEXT_FUZZY_THRESHOLD) {
        return ContextLineResult {
            index: Some(index),
            confidence: best_score,
            match_count: Some(fuzzy_matches.match_count),
            match_indices: Some(fuzzy_matches.match_indices),
            strategy: Some(ContextMatchStrategy::Fuzzy),
        };
    }
    if !skip_function_fallback && trimmed_context.ends_with("()") {
        let base = trimmed_context
            .strip_suffix("()")
            .unwrap_or(trimmed_context);
        let with_paren = format!("{base}(");
        let result = find_context_line(lines, &with_paren, start_from, allow_fuzzy, true);
        if result.index.is_some() || result.match_count.unwrap_or(0) > 0 {
            return result;
        }
        return find_context_line(lines, base, start_from, allow_fuzzy, true);
    }
    no_context_match(best_score)
}

fn first_different_line<'a>(old_lines: &'a [&str], new_lines: &'a [&str]) -> (&'a str, &'a str) {
    for index in 0..old_lines.len().max(new_lines.len()) {
        let old = old_lines.get(index).copied().unwrap_or("");
        let new = new_lines.get(index).copied().unwrap_or("");
        if old != new {
            return (old, new);
        }
    }
    (
        old_lines.first().copied().unwrap_or(""),
        new_lines.first().copied().unwrap_or(""),
    )
}

/// Format `EditMatchError.formatMessage` byte-for-byte.
pub fn format_match_error(
    path: &str,
    search_text: &str,
    closest: Option<&FuzzyMatch>,
    allow_fuzzy: bool,
    threshold: f64,
    fuzzy_matches: Option<usize>,
) -> String {
    let Some(closest) = closest else {
        return if allow_fuzzy {
            format!("Could not find a close enough match in {path}.")
        } else {
            format!(
                "Could not find the exact text in {path}. The old text must match exactly including \
				 all whitespace and newlines."
            )
        };
    };
    let similarity_percent = (closest.confidence * 100.0).round() as i64;
    let threshold_percent = (threshold * 100.0).round() as i64;
    let search_lines: Vec<&str> = search_text.split('\n').collect();
    let actual_lines: Vec<&str> = closest.actual_text.split('\n').collect();
    let (old_line, new_line) = first_different_line(&search_lines, &actual_lines);
    let hint = if allow_fuzzy {
        if fuzzy_matches.is_some_and(|count| count > 1) {
            format!(
                "Found {} high-confidence matches. Provide more context to make it unique.",
                fuzzy_matches.unwrap_or(0)
            )
        } else {
            format!("Closest match was below the {threshold_percent}% similarity threshold.")
        }
    } else {
        "Fuzzy matching is disabled. Enable 'Edit fuzzy match' in settings to accept high-confidence \
		 matches."
			.to_owned()
    };
    let heading = if allow_fuzzy {
        format!("Could not find a close enough match in {path}.")
    } else {
        format!("Could not find the exact text in {path}.")
    };
    format!(
        "{heading}\n\nClosest match ({similarity_percent}% similar) at line {}:\n  - {old_line}\n  \
		 + {new_line}\n{hint}",
        closest.start_line
    )
}

/// Format `formatOccurrenceError` byte-for-byte.
pub fn format_occurrence_error(path: &str, outcome: &MatchOutcome) -> String {
    let occurrences = outcome.occurrences.unwrap_or(0);
    let previews = outcome
        .occurrence_previews
        .as_ref()
        .map_or_else(String::new, |items| items.join("\n\n"));
    let more = if occurrences > MAX_RECORDED_MATCHES {
        format!(" (showing first {MAX_RECORDED_MATCHES} of {occurrences})")
    } else {
        String::new()
    };
    format!(
        "Found {occurrences} occurrences in {path}{more}:\n\n{previews}\n\nAdd more context lines \
		 to disambiguate."
    )
}

/// Result of [`replace_text`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaceResult {
    pub content: String,
    pub count: usize,
    pub notes: Vec<String>,
}

/// What [`replace_text`] did.
#[derive(Debug, Clone, PartialEq)]
pub enum ReplaceOutcome {
    /// At least one replacement.
    Replaced(ReplaceResult),
    /// Nothing replaced: the search found several exact occurrences, no
    /// match, or only a match the replacement leaves unchanged. Callers
    /// format their error from it instead of searching again.
    Missed(MatchOutcome),
    /// A located match already has exactly the requested replacement.
    NoChange,
}

#[derive(Debug)]
struct Replacement {
    start: usize,
    end: usize,
    text: String,
}
fn normalization_note(old: &str, matched: &FuzzyMatch) -> Option<String> {
    if old == matched.actual_text {
        return None;
    }
    let old_rows: Vec<_> = old.lines().collect();
    let actual: Vec<_> = matched.actual_text.lines().collect();
    let last = matched.start_line as usize + actual.len().saturating_sub(1);
    if old_rows.len() == actual.len()
        && old_rows
            .iter()
            .zip(&actual)
            .all(|(a, b)| a.trim() == b.trim())
    {
        let shifts: Vec<isize> = old_rows
            .iter()
            .zip(&actual)
            .filter(|(a, _)| !a.trim().is_empty())
            .map(|(a, b)| {
                count_leading_whitespace(b) as isize - count_leading_whitespace(a) as isize
            })
            .collect();
        let shift = shifts
            .first()
            .copied()
            .filter(|value| shifts.iter().all(|other| other == value));
        let indent = shift.map_or(String::new(), |value| {
            format!(
                "; source has {} spaces {} indentation",
                value.unsigned_abs(),
                if value >= 0 { "more" } else { "less" }
            )
        });
        Some(format!(
            "Matched text differing only in whitespace at lines {}-{last}{indent}",
            matched.start_line
        ))
    } else {
        Some(format!(
            "Used normalized/fuzzy source match at lines {}-{last} (confidence {:.3})",
            matched.start_line, matched.confidence
        ))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ReplaceScope {
    Single,
    All,
    ExactAll,
}

/// Find and replace text using the same exact/fuzzy behavior as `replaceText`.
///
/// `content` is the edit pipeline's editable text, in which only `\r\n` pairs were collapsed; it
/// is used as given so that every offset passed to `witness` addresses that same text, and a lone
/// `\r` (or the `\r` left from `\r\r\n`) in an untouched line is preserved. `old_text` and
/// `new_text` get the same CRLF-only normalization.
pub fn replace_text(
    content: &str,
    old_text: &str,
    new_text: &str,
    fuzzy: bool,
    scope: ReplaceScope,
    threshold: Option<f64>,
    witness: &dyn Fn(usize, usize) -> Result<(), EditError>,
) -> Result<ReplaceOutcome, EditError> {
    if old_text.is_empty() {
        return Err(EditError::apply("oldText must not be empty."));
    }
    let threshold = threshold.unwrap_or(DEFAULT_FUZZY_THRESHOLD);
    let normalized_content = std::borrow::Cow::Borrowed(content);
    let normalized_old = crate::tools::edit::hashline::normalize_body(old_text);
    let normalized_new = crate::tools::edit::hashline::normalize_body(new_text);
    if scope != ReplaceScope::Single {
        let exact_count = normalized_content
            .match_indices(normalized_old.as_ref())
            .count();
        if exact_count > 0 {
            if exact_count > 4096 {
                return Err(EditError::apply("replace_all exceeds 4096 occurrences"));
            }
            for (at, _) in normalized_content.match_indices(normalized_old.as_ref()) {
                witness(at, at + normalized_old.len())?;
            }
            if normalized_old == normalized_new {
                return Ok(ReplaceOutcome::NoChange);
            }
            let remaining = content.len() - exact_count * normalized_old.len();
            if remaining.saturating_add(exact_count.saturating_mul(normalized_new.len()))
                > crate::tools::edit::edit_transaction::MAX_FILE
            {
                return Err(EditError::apply("edited file exceeds 4 MiB"));
            }
            return Ok(ReplaceOutcome::Replaced(ReplaceResult {
                content: normalized_content
                    .replace(normalized_old.as_ref(), normalized_new.as_ref()),
                count: exact_count,
                notes: Vec::new(),
            }));
        }
        if scope == ReplaceScope::ExactAll {
            return Ok(ReplaceOutcome::Missed(MatchOutcome::default()));
        }
        let mut replacements: Vec<Replacement> = Vec::new();
        let mut notes = Vec::new();
        loop {
            let excluded: Vec<ExcludedRange> = replacements
                .iter()
                .map(|replacement| ExcludedRange {
                    start_index: replacement.start,
                    end_index: replacement.end,
                })
                .collect();
            let outcome = find_match(
                &normalized_content,
                normalized_old.as_ref(),
                &FindMatchOptions {
                    allow_fuzzy: fuzzy,
                    threshold: Some(threshold),
                    excluded_ranges: &excluded,
                },
            );
            let should_use_closest = fuzzy
                && outcome
                    .closest
                    .as_ref()
                    .is_some_and(|matched| matched.confidence >= threshold)
                && outcome.fuzzy_matches.is_none_or(|count| count <= 1);
            let matched = outcome
                .matched
                .as_ref()
                .or_else(|| outcome.closest.as_ref().filter(|_| should_use_closest));
            let adjusted = matched.map(|matched| {
                adjust_indentation(
                    normalized_old.as_ref(),
                    &matched.actual_text,
                    normalized_new.as_ref(),
                )
            });
            let (Some(matched), Some(adjusted)) = (matched, adjusted) else {
                if replacements.is_empty() {
                    return Ok(ReplaceOutcome::Missed(outcome));
                }
                break;
            };
            // Even unchanged matches must pass the source authority boundary.
            witness(
                matched.start_index,
                (matched.start_index + matched.actual_text.len()).min(normalized_content.len()),
            )?;
            if adjusted == matched.actual_text {
                if replacements.is_empty() {
                    return Ok(ReplaceOutcome::NoChange);
                }
                break;
            }
            if matched.actual_text.is_empty() {
                return Err(EditError::apply(
                    "fuzzy replacement cannot consume an empty source window",
                ));
            }
            if let Some(note) = normalization_note(normalized_old.as_ref(), matched) {
                notes.push(note);
            }
            if replacements.len() >= 4096 {
                return Err(EditError::apply(
                    "replace_all exceeds 4096 fuzzy placements",
                ));
            }
            replacements.push(Replacement {
                start: matched.start_index,
                end: matched.start_index + matched.actual_text.len(),
                text: adjusted,
            });
        }
        replacements.sort_by_key(|replacement| replacement.start);
        let mut output = String::with_capacity(normalized_content.len());
        let mut source_index = 0;
        for replacement in &replacements {
            output.push_str(&normalized_content[source_index..replacement.start]);
            output.push_str(&replacement.text);
            source_index = replacement.end;
        }
        output.push_str(&normalized_content[source_index..]);
        return Ok(ReplaceOutcome::Replaced(ReplaceResult {
            content: output,
            count: replacements.len(),
            notes,
        }));
    }

    let outcome = find_match(
        &normalized_content,
        normalized_old.as_ref(),
        &FindMatchOptions {
            allow_fuzzy: fuzzy,
            threshold: Some(threshold),
            excluded_ranges: &[],
        },
    );
    let matched = match &outcome.matched {
        Some(matched) if outcome.occurrences.is_none_or(|count| count <= 1) => matched,
        _ => return Ok(ReplaceOutcome::Missed(outcome)),
    };
    witness(
        matched.start_index,
        matched.start_index + matched.actual_text.len(),
    )?;
    let adjusted = adjust_indentation(
        normalized_old.as_ref(),
        &matched.actual_text,
        normalized_new.as_ref(),
    );
    if adjusted == matched.actual_text {
        return Ok(ReplaceOutcome::NoChange);
    }
    let mut output = String::with_capacity(
        normalized_content.len() - matched.actual_text.len() + adjusted.len(),
    );
    output.push_str(&normalized_content[..matched.start_index]);
    output.push_str(&adjusted);
    output.push_str(&normalized_content[matched.start_index + matched.actual_text.len()..]);
    Ok(ReplaceOutcome::Replaced(ReplaceResult {
        content: output,
        count: 1,
        notes: normalization_note(normalized_old.as_ref(), matched)
            .into_iter()
            .collect(),
    }))
}
