//! Bounded detectors for runaway repeated reasoning and output.
//!
//! Five signals:
//! - exact suffix cycle (every model): a byte-identical unit repeated back-to-back at the end of the
//!   stream. Units are at least two characters; short units (≤ 60) need four repeats covering 180
//!   characters; long units need three repeats covering 1024 characters; the unit must contain a letter
//!   or a pictograph, so separators, indentation, table borders and digit runs never count.
//! - circling (every model): the same code block or statements keep coming back with new filler between
//!   them, so no exact cycle forms. See [`CirclingDetector`].
//! - hesitation pivots (every model, reasoning stream): spaced second-guessing pivots ("wait",
//!   "actually", "hold on", "let me double-check") recurring without committing to an action.
//! - near-duplicate and progress-stall paragraphs (semantic; gemini, deepseek and xai only).
//! - reasoning-summary header runaway (gemini only), see [`GeminiHeaderRunDetector`].
//!
//! Memory is bounded: the exact tail is capped, and the circling and semantic windows hold fixed counts.
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::LazyLock;

use regex::Regex;

use super::identity::{Axis, Family, Identity};

const EXACT_TAIL_WINDOW: usize = 4096;
const EXACT_MAX_UNIT: usize = 1024;
const EXACT_CHECK_STRIDE: usize = 128;
const EXACT_SHORT_MAX_UNIT: usize = 60;
const EXACT_SHORT_MIN_REPEATED_CHARS: usize = 180;
const EXACT_LONG_MIN_REPEATED_CHARS: usize = 1024;
const SEGMENT_CHAR_CAP: usize = 700;
const SEGMENT_MIN_NORM_CHARS: usize = 60;
const SEGMENT_WINDOW: usize = 16;
const SEGMENT_SIMILARITY: f64 = 0.8;
const SEGMENT_MIN_COUNT: usize = 8;
const SEGMENT_MIN_CLUSTER: usize = 4;
const LEX_NOVELTY_WINDOW: usize = 8;
const LEX_STALL_NOVELTY_FLOOR: f64 = 0.2;
const LEX_STALL_MIN_RUN: usize = 8;

/// Statements the circling detector remembers.
const CIRCLE_WINDOW: usize = 120;
/// Code blocks it remembers.
const CIRCLE_BLOCK_WINDOW: usize = 24;
/// Characters kept of one line, and of one code block; longer ones are compared by their start.
const CIRCLE_LINE_CAP: usize = 400;
const CIRCLE_BLOCK_CAP: usize = 4_000;
/// Quotes of one code block that end the reply.
const CIRCLE_BLOCK_TIMES: usize = 3;
/// Occurrences that make a statement recurring.
const CIRCLE_TIMES: usize = 4;
/// A quoted block needs two lines and this many characters, so a repeated command is not a loop.
const CIRCLE_MIN_BLOCK_CHARS: usize = 40;
const CIRCLE_MIN_STATEMENT_CHARS: usize = 12;
/// Fewer words is a label such as `Severity: high`, not a statement.
const CIRCLE_MIN_STATEMENT_WORDS: usize = 4;
const CIRCLE_MIN_RECURRING_STATEMENTS: usize = 3;
/// Least share of remembered statements, in percent, that repeats an earlier one.
const CIRCLE_MIN_REPEAT_PERCENT: usize = 15;
/// Characters of repeated text kept as evidence of a loop.
const EVIDENCE_CHAR_CAP: usize = 1_200;

/// Default spaced hesitation pivots within [`HESITATION_WINDOW_CHARS`] before the detector trips.
pub const DEFAULT_HESITATION_MAX_PIVOTS: usize = 10;
/// Minimum characters between counted hesitation pivots (~40 tokens).
const HESITATION_PIVOT_SPACING_CHARS: usize = 160;
/// Rolling character span over which hesitation pivots accumulate (~1,200 tokens). Older pivots
/// expire so long, productive reasoning spans do not trip on occasional normal revisions.
const HESITATION_WINDOW_CHARS: usize = 4_800;
/// Sliding character window kept to detect hesitation pivots across chunk boundaries.
const HESITATION_TAIL_CAP: usize = 128;
/// Maximum pivot phrases kept in loop evidence.
const HESITATION_EXCERPT_LIMIT: usize = 10;

/// Reasoning-summary headers in one generation before the gemini header runaway trips.
pub(crate) const GEMINI_HEADER_RUNAWAY_THRESHOLD: usize = 36;

/// Which detectors run for a model. The exact cycle and circling detectors run for every model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopPolicy {
    pub semantic: bool,
    pub header: bool,
}

impl LoopPolicy {
    /// Loop-prone families get the semantic detectors; gemini also gets the header runaway.
    fn for_family(family: Option<Family>) -> Self {
        Self {
            semantic: matches!(
                family,
                Some(Family::Gemini | Family::DeepSeek | Family::Xai)
            ),
            header: family == Some(Family::Gemini),
        }
    }
}

/// Which signal ended a reply. The names are recorded in loop records and benchmark reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopKind {
    ExactCycle,
    CodeBlock,
    Statements,
    Paragraphs,
    HeaderRun,
    /// The agent's session review saw one phrase return throughout a long reasoning span.
    Phrase,
    /// Repeated spaced hesitation pivots ("wait", "actually", "let me double-check") in reasoning.
    Hesitation,
}

/// What a detector saw repeating.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoopEvidence {
    pub kind: LoopKind,
    /// The repeated text, at most [`EVIDENCE_CHAR_CAP`] characters. Statements are lowercase words,
    /// one statement per line. Unredacted: redact it before storing or displaying it.
    pub repeated: String,
}

impl LoopEvidence {
    pub fn new(kind: LoopKind, repeated: &str) -> Self {
        Self {
            kind,
            repeated: split_at_chars(repeated.trim(), EVIDENCE_CHAR_CAP)
                .0
                .to_owned(),
        }
    }
}

/// `DIAL_NO_THINKING_LOOP_GUARD=1` disables every stream loop detector.
pub(crate) fn disabled_by_env() -> bool {
    std::env::var("DIAL_NO_THINKING_LOOP_GUARD").is_ok_and(|value| value == "1")
}

/// The detectors for `model`. `None` means the kill switch is set.
pub fn policy_for(model: &str) -> Option<LoopPolicy> {
    policy_with(model, disabled_by_env())
}

fn policy_with(model: &str, disabled: bool) -> Option<LoopPolicy> {
    if disabled {
        return None;
    }
    let family = Identity::new(model).family(Axis::LoopDetectors);
    Some(LoopPolicy::for_family(family))
}

#[derive(Debug)]
pub struct ThinkingLoopGuard {
    tail: Vec<char>,
    since_check: usize,
    z: Vec<usize>,
    circling: CirclingDetector,
    hesitation: Option<HesitationDetector>,
    semantic: Option<SemanticDetector>,
    evidence: Option<LoopEvidence>,
}

/// A letter, or a character in the emoji/pictograph blocks (`\p{L}` or `\p{Extended_Pictographic}`).
fn meaningful(ch: char) -> bool {
    ch.is_alphabetic() || matches!(ch as u32, 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0x1F000..=0x1FAFF)
}

impl ThinkingLoopGuard {
    pub fn new(semantic: bool) -> Self {
        Self {
            tail: Vec::new(),
            since_check: 0,
            z: Vec::new(),
            circling: CirclingDetector::default(),
            hesitation: None,
            semantic: semantic.then(SemanticDetector::default),
            evidence: None,
        }
    }

    /// Enables spaced hesitation-pivot detection with the default threshold.
    #[must_use]
    pub fn with_hesitation(self) -> Self {
        self.with_hesitation_limit(DEFAULT_HESITATION_MAX_PIVOTS)
    }

    /// Enables spaced hesitation-pivot detection with a custom pivot threshold inside the rolling
    /// window. `0` leaves the detector disabled.
    #[must_use]
    pub fn with_hesitation_limit(mut self, max_pivots: usize) -> Self {
        self.hesitation = (max_pivots > 0).then(|| HesitationDetector::new(max_pivots));
        self
    }

    /// What repeated, once `push` or `flush` has returned a reason.
    pub fn take_evidence(&mut self) -> Option<LoopEvidence> {
        self.evidence.take()
    }

    /// Feed newly streamed reasoning or text. Returns a reason on the first loop verdict.
    pub fn push(&mut self, delta: &str) -> Option<String> {
        if delta.is_empty() {
            return None;
        }
        let added = delta.chars().count();
        self.tail.extend(delta.chars());
        if self.tail.len() > 2 * EXACT_TAIL_WINDOW {
            let excess = self.tail.len() - EXACT_TAIL_WINDOW;
            self.tail.drain(..excess);
        }
        self.since_check += added;
        if self.since_check >= EXACT_CHECK_STRIDE || added >= EXACT_CHECK_STRIDE {
            self.since_check = 0;
            if let Some(hit) = self.exact_hit() {
                return Some(hit);
            }
        }
        if let Some(hit) = self.circling.push(delta) {
            self.evidence = self.circling.evidence.take();
            return Some(hit);
        }
        if let Some(hesitation) = &mut self.hesitation
            && let Some(hit) = hesitation.push(delta)
        {
            self.evidence = hesitation.evidence.take();
            return Some(hit);
        }
        let semantic = self.semantic.as_mut()?;
        let hit = semantic.push(delta)?;
        self.evidence = Some(LoopEvidence::new(LoopKind::Paragraphs, &semantic.last));
        Some(hit)
    }

    /// Final check when a thinking block or text stream ends: the exact cycle and the
    /// unterminated last line always, then any buffered trailing paragraph, which may complete a
    /// duplicate cluster.
    pub fn flush(&mut self) -> Option<String> {
        if let Some(hit) = self.exact_hit() {
            return Some(hit);
        }
        if let Some(hit) = self.circling.flush() {
            self.evidence = self.circling.evidence.take();
            return Some(hit);
        }
        if let Some(hesitation) = &mut self.hesitation
            && let Some(hit) = hesitation.flush()
        {
            self.evidence = hesitation.evidence.take();
            return Some(hit);
        }
        let semantic = self.semantic.as_mut()?;
        let hit = semantic.flush()?;
        self.evidence = Some(LoopEvidence::new(LoopKind::Paragraphs, &semantic.last));
        Some(hit)
    }

    fn exact_hit(&mut self) -> Option<String> {
        let start = self.tail.len().saturating_sub(EXACT_TAIL_WINDOW);
        let (len, times) = exact_cycle(&self.tail[start..], &mut self.z)?;
        let unit: String = self.tail[self.tail.len() - len..].iter().collect();
        self.evidence = Some(LoopEvidence::new(LoopKind::ExactCycle, &unit));
        Some(format!(
            "repeated an exact {len}-character cycle {times}× back-to-back"
        ))
    }
}

/// Z-function over the reversed window. Returns `(unit_len, count)`
/// for the first qualifying suffix cycle, shortest unit first.
fn exact_cycle(text: &[char], z: &mut Vec<usize>) -> Option<(usize, usize)> {
    let n = text.len();
    if n < EXACT_SHORT_MIN_REPEATED_CHARS {
        return None;
    }
    let max_unit = EXACT_MAX_UNIT.min(n / 3);
    z.clear();
    z.resize(max_unit + 1, 0);
    let reversed = |k: usize| text[n - 1 - k];
    let (mut left, mut right) = (0usize, 0usize);
    for i in 1..=max_unit {
        let mut zi = if i <= right {
            (right - i + 1).min(z[i - left])
        } else {
            0
        };
        while i + zi < n && reversed(zi) == reversed(i + zi) {
            zi += 1;
        }
        z[i] = zi;
        if i + zi > right + 1 {
            left = i;
            right = i + zi - 1;
        }
    }
    for len in 2..=max_unit {
        let count = 1 + z[len] / len;
        let (min_count, min_chars) = if len <= EXACT_SHORT_MAX_UNIT {
            (4, EXACT_SHORT_MIN_REPEATED_CHARS)
        } else {
            (3, EXACT_LONG_MIN_REPEATED_CHARS)
        };
        if count < min_count || len * count < min_chars {
            continue;
        }
        if text[n - len..].iter().copied().any(meaningful) {
            return Some((len, count));
        }
    }
    None
}

/// Finds a model going round in circles with different filler in between: quoting one code block
/// over and over, or restating the same few sentences. Lines are compared by their words, without a
/// leading `12:` line number. Headings, tables, bullets, indented text and short labels are ignored,
/// and code only counts as a whole block, so generated files and structured reports do not look like
/// loops. Sentences written without spaces between words are not counted.
#[derive(Debug, Default)]
struct CirclingDetector {
    pending: String,
    pending_chars: usize,
    /// The open code block's lines so far.
    block: Option<String>,
    /// The same lines as the model wrote them.
    raw_block: String,
    evidence: Option<LoopEvidence>,
    blocks: Recent,
    statements: Recent,
}

/// How often each of the most recent items occurs among them.
#[derive(Debug, Default)]
struct Recent {
    order: VecDeque<String>,
    counts: HashMap<String, usize>,
}

impl Recent {
    /// Adds `item` and returns its count among the last `cap` items.
    fn add(&mut self, item: String, cap: usize) -> usize {
        *self.counts.entry(item.clone()).or_default() += 1;
        self.order.push_back(item.clone());
        if self.order.len() > cap
            && let Some(oldest) = self.order.pop_front()
            && let Some(count) = self.counts.get_mut(&oldest)
        {
            *count -= 1;
            if *count == 0 {
                self.counts.remove(&oldest);
            }
        }
        self.counts.get(&item).copied().unwrap_or(0)
    }
}

impl CirclingDetector {
    fn push(&mut self, delta: &str) -> Option<String> {
        for ch in delta.chars() {
            if ch == '\n' {
                if let Some(hit) = self.flush() {
                    return Some(hit);
                }
            } else if self.pending_chars < CIRCLE_LINE_CAP {
                self.pending.push(ch);
                self.pending_chars += 1;
            }
        }
        None
    }

    /// Ends the current line.
    fn flush(&mut self) -> Option<String> {
        self.pending_chars = 0;
        let line = std::mem::take(&mut self.pending);
        if line.trim_start().starts_with("```") {
            return match self.block.take() {
                Some(block) => self.close_block(block),
                None => {
                    self.block = Some(String::new());
                    self.raw_block.clear();
                    None
                }
            };
        }
        let Some(block) = &mut self.block else {
            return self.state(&line);
        };
        if self.raw_block.len() < CIRCLE_BLOCK_CAP {
            self.raw_block.push_str(&line);
            self.raw_block.push('\n');
        }
        let words = line_words(&line);
        if !words.is_empty() && block.len() < CIRCLE_BLOCK_CAP {
            if !block.is_empty() {
                block.push('\n');
            }
            block.push_str(&words);
        }
        None
    }

    fn close_block(&mut self, block: String) -> Option<String> {
        if !block.contains('\n') || block.chars().count() < CIRCLE_MIN_BLOCK_CHARS {
            return None;
        }
        let count = self.blocks.add(block, CIRCLE_BLOCK_WINDOW);
        if count < CIRCLE_BLOCK_TIMES {
            return None;
        }
        self.evidence = Some(LoopEvidence::new(LoopKind::CodeBlock, &self.raw_block));
        Some(format!(
            "went in circles: quoted the same code block {count} times"
        ))
    }

    fn state(&mut self, line: &str) -> Option<String> {
        if is_layout_line(line) {
            return None;
        }
        let words = line_words(line);
        if words.chars().count() < CIRCLE_MIN_STATEMENT_CHARS
            || words.split(' ').count() < CIRCLE_MIN_STATEMENT_WORDS
            || self.statements.add(words, CIRCLE_WINDOW) < CIRCLE_TIMES
        {
            return None;
        }
        let Recent { order, counts } = &self.statements;
        // In the order they were first said, so the evidence is the same on every run.
        let mut recurring: Vec<&str> = Vec::new();
        for statement in order {
            if counts[statement] >= CIRCLE_TIMES && !recurring.contains(&statement.as_str()) {
                recurring.push(statement);
            }
        }
        let repeats = order.len() - counts.len();
        if recurring.len() < CIRCLE_MIN_RECURRING_STATEMENTS
            || repeats * 100 < order.len() * CIRCLE_MIN_REPEAT_PERCENT
        {
            return None;
        }
        self.evidence = Some(LoopEvidence::new(
            LoopKind::Statements,
            &recurring.join("\n"),
        ));
        Some(format!(
            "went in circles: {} statements each came back {CIRCLE_TIMES} or more times",
            recurring.len()
        ))
    }
}

/// Headings, tables, quotes, bullets, tags, bold titles and indented text: the shape of a document,
/// which repeats legitimately.
fn is_layout_line(line: &str) -> bool {
    let trimmed = line.trim();
    line.starts_with("  ")
        || line.starts_with('\t')
        || trimmed.starts_with(['|', '#', '>', '<'])
        || ["- ", "* ", "+ "]
            .iter()
            .any(|bullet| trimmed.starts_with(bullet))
        || (trimmed.starts_with("**") && trimmed.ends_with("**"))
}

/// The lowercase words of a line joined by single spaces, without a leading `12:` line number.
fn line_words(line: &str) -> String {
    let trimmed = line.trim_start();
    let unnumbered = trimmed.trim_start_matches(|c: char| c.is_ascii_digit());
    let text = match unnumbered.strip_prefix(':') {
        Some(rest) if unnumbered.len() < trimmed.len() => rest,
        _ => trimmed,
    };
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

static HESITATION_PIVOT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:\bwait(?:[,!?.:\-—–]|\s+a\s+(?:sec(?:ond)?|minute|moment)\b)|\b(?:hold on|on second thought|let me (?:reconsider|re-?read|re-?check|check again|think again|double[- ]check))\b|\bactually,\s*(?:wait|no|hold on|never ?mind)\b)",
    )
    .expect("static regex")
});

/// Counts spaced self-interruption pivots ("wait,", "hold on", "let me double-check",
/// "let me reconsider", "actually, wait") inside a rolling window of a reasoning stream.
/// Ordinary prose ("that's actually fun", "hmm", "wait for") and sparse revisions over long
/// productive reasoning spans do not trip it.
#[derive(Debug)]
struct HesitationDetector {
    max_pivots: usize,
    tail: String,
    tail_start_char: usize,
    pivots: VecDeque<(usize, String)>,
    evidence: Option<LoopEvidence>,
}

impl Default for HesitationDetector {
    fn default() -> Self {
        Self::new(DEFAULT_HESITATION_MAX_PIVOTS)
    }
}

impl HesitationDetector {
    fn new(max_pivots: usize) -> Self {
        Self {
            max_pivots: max_pivots.max(1),
            tail: String::new(),
            tail_start_char: 0,
            pivots: VecDeque::new(),
            evidence: None,
        }
    }
    fn push(&mut self, delta: &str) -> Option<String> {
        self.tail.push_str(delta);
        if let Some(hit) = self.scan(false) {
            return Some(hit);
        }
        self.trim_tail();
        None
    }

    fn flush(&mut self) -> Option<String> {
        self.scan(true)
    }

    fn scan(&mut self, flushing: bool) -> Option<String> {
        while let Some(m) = HESITATION_PIVOT.find(&self.tail) {
            if !flushing
                && m.end() == self.tail.len()
                && self
                    .tail
                    .chars()
                    .last()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_')
            {
                // A trailing word may continue in the next chunk (e.g. "re-read" + "ing").
                break;
            }
            let pivot_pos = self.tail_start_char + self.tail[..m.start()].chars().count();
            let matched = m.as_str().to_lowercase();
            let consumed_chars = self.tail[..m.end()].chars().count();
            self.tail_start_char += consumed_chars;
            self.tail.drain(..m.end());

            let spaced = self.pivots.back().is_none_or(|(prev, _)| {
                pivot_pos.saturating_sub(*prev) >= HESITATION_PIVOT_SPACING_CHARS
            });
            if spaced {
                self.pivots.push_back((pivot_pos, matched));
                while self.pivots.front().is_some_and(|(oldest, _)| {
                    pivot_pos.saturating_sub(*oldest) > HESITATION_WINDOW_CHARS
                }) {
                    self.pivots.pop_front();
                }
                if self.pivots.len() >= self.max_pivots {
                    let samples: Vec<&str> = self
                        .pivots
                        .iter()
                        .take(HESITATION_EXCERPT_LIMIT)
                        .map(|(_, text)| text.as_str())
                        .collect();
                    self.evidence =
                        Some(LoopEvidence::new(LoopKind::Hesitation, &samples.join(", ")));
                    return Some(format!(
                        "hesitated in circles: {} spaced second-guessing pivots in reasoning",
                        self.pivots.len()
                    ));
                }
            }
        }
        None
    }

    fn trim_tail(&mut self) {
        let total = self.tail.chars().count();
        if total > HESITATION_TAIL_CAP {
            let drop_chars = total - HESITATION_TAIL_CAP;
            let byte_idx = self
                .tail
                .char_indices()
                .nth(drop_chars)
                .map_or(self.tail.len(), |(i, _)| i);
            self.tail.drain(..byte_idx);
            self.tail_start_char += drop_chars;
        }
    }
}

static BOUNDARY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n\s*\n").expect("static regex"));

/// Concrete-anchor pattern. `\w` and `\b` are ASCII here, as in JavaScript without the `u` flag.
static ANCHOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"`[^`]+`",
        r"|(?-u:\b)[A-Za-z0-9_]{2,}\.[A-Za-z][A-Za-z0-9_]{0,4}(?-u:\b)",
        r"|[A-Za-z0-9_-]+(?:/[A-Za-z0-9_-]+){2,}",
        r"|(?-u:\b)[A-Za-z0-9_]+_[A-Za-z0-9_]+(?-u:\b)",
        r"|(?-u:\b)[a-z]+[A-Z][A-Za-z0-9_]*(?-u:\b)",
        r"|(?-u:\b)[A-Z][a-z]+[A-Z][A-Za-z0-9_]*(?-u:\b)",
    ))
    .expect("static regex")
});

/// Near-duplicate paragraph and progress-stall detection over blank-line-separated segments.
#[derive(Debug, Default)]
struct SemanticDetector {
    pending: String,
    fingerprints: VecDeque<HashSet<String>>,
    vocab: VecDeque<HashSet<String>>,
    anchors: VecDeque<HashSet<String>>,
    lex_stall_run: usize,
    count: usize,
    /// The segment examined last.
    last: String,
}

impl SemanticDetector {
    fn push(&mut self, delta: &str) -> Option<String> {
        self.pending.push_str(delta);
        loop {
            let boundary = BOUNDARY.find(&self.pending).map(|m| (m.start(), m.end()));
            let raw = if let Some((start, end)) = boundary {
                let raw = self.pending[..start].to_string();
                self.pending.drain(..end);
                raw
            } else if self.pending.chars().count() > SEGMENT_CHAR_CAP {
                // A runaway segment without a boundary is forced out in capped pieces.
                let (head, rest) = split_at_chars(&self.pending, SEGMENT_CHAR_CAP);
                let raw = head.to_string();
                self.pending = rest.to_string();
                raw
            } else {
                return None;
            };
            if let Some(hit) = self.consume_capped(&raw) {
                return Some(hit);
            }
        }
    }

    fn flush(&mut self) -> Option<String> {
        let rest = std::mem::take(&mut self.pending);
        self.consume_capped(&rest)
    }

    fn consume_capped(&mut self, raw: &str) -> Option<String> {
        let mut rest = raw;
        while !rest.is_empty() {
            let (chunk, tail) = split_at_chars(rest, SEGMENT_CHAR_CAP);
            if let Some(hit) = self.consume(chunk) {
                return Some(hit);
            }
            rest = tail;
        }
        None
    }

    fn consume(&mut self, raw: &str) -> Option<String> {
        self.last = raw.to_owned();
        let segment = strip_code_and_titles(raw);
        let normalized = normalize_segment(&segment);
        if normalized.len() < SEGMENT_MIN_NORM_CHARS {
            return None;
        }

        // (a) Near-duplicate trigram cluster: the same paragraph with cosmetic wording drift.
        let fingerprint = trigram_shingles(&normalized);
        let cluster = 1 + self
            .fingerprints
            .iter()
            .filter(|prev| jaccard(&fingerprint, prev) >= SEGMENT_SIMILARITY)
            .count();

        // (b) Progress-lexicon stall: low novelty and no new concrete anchor.
        let words: HashSet<String> = normalized
            .split(' ')
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect();
        let novelty = {
            let prior: HashSet<&str> = self.vocab.iter().flatten().map(String::as_str).collect();
            if prior.is_empty() {
                1.0
            } else {
                words.iter().filter(|w| !prior.contains(w.as_str())).count() as f64
                    / words.len() as f64
            }
        };
        // Canonicalize so `Foo`, Foo and FOO are one anchor and cannot pose as new.
        let anchors: HashSet<String> = ANCHOR
            .find_iter(&segment)
            .map(|m| m.as_str().replace('`', "").to_lowercase())
            .collect();
        let new_anchor = anchors
            .iter()
            .any(|a| self.anchors.iter().all(|seen| !seen.contains(a)));

        if novelty <= LEX_STALL_NOVELTY_FLOOR && !new_anchor {
            self.lex_stall_run += 1;
        } else {
            self.lex_stall_run = 0;
        }

        push_bounded(&mut self.fingerprints, fingerprint, SEGMENT_WINDOW);
        push_bounded(&mut self.vocab, words, LEX_NOVELTY_WINDOW);
        push_bounded(&mut self.anchors, anchors, LEX_NOVELTY_WINDOW);
        self.count += 1;

        if self.count >= SEGMENT_MIN_COUNT {
            if cluster >= SEGMENT_MIN_CLUSTER {
                return Some(format!(
                    "{cluster} near-identical segments within the last {SEGMENT_WINDOW}"
                ));
            }
            if self.lex_stall_run >= LEX_STALL_MIN_RUN {
                return Some(format!(
                    "{} low-information segments recycling recent wording",
                    self.lex_stall_run
                ));
            }
        }
        None
    }
}

fn push_bounded<T>(window: &mut VecDeque<T>, item: T, cap: usize) {
    window.push_back(item);
    if window.len() > cap {
        window.pop_front();
    }
}

/// Splits after `n` characters (not bytes).
fn split_at_chars(text: &str, n: usize) -> (&str, &str) {
    let index = text.char_indices().nth(n).map_or(text.len(), |(i, _)| i);
    text.split_at(index)
}

/// Drops code lines, markdown headings and bold titles: per-thought formatting, not chain of
/// The code-line lookahead is applied per line here, as the regex crate lacks lookahead.
fn strip_code_and_titles(segment: &str) -> String {
    segment
        .split('\n')
        .filter(|line| !is_stripped_line(line))
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_stripped_line(line: &str) -> bool {
    let trimmed = line.trim_start_matches([' ', '\t']);
    if trimmed.starts_with("```") {
        return true;
    }
    // Indented (two or more spaces, or a tab) and not a list item.
    let indented = line.starts_with("  ") || line.starts_with('\t');
    if indented && !is_list_marker(trimmed) {
        return true;
    }
    // Any line ending in a code punctuation character.
    if line
        .trim_end_matches([' ', '\t'])
        .ends_with(['{', '}', '[', ']', '(', ';', ',', '>'])
    {
        return true;
    }
    // Markdown heading: one to six hashes, then a space or tab.
    let hashes = trimmed.len() - trimmed.trim_start_matches('#').len();
    if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with([' ', '\t']) {
        return true;
    }
    // Bold title: `**...**` or `***...***`, at least one character inside.
    let bold = trimmed.trim_end_matches([' ', '\t']);
    bold.starts_with("**") && bold.ends_with("**") && bold.chars().count() >= 5
}

fn is_list_marker(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some('-' | '*' | '+') => chars.next().is_some_and(|c| c == ' ' || c == '\t'),
        Some(c) if c.is_ascii_digit() => {
            let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
            let mut after = rest.chars();
            matches!(after.next(), Some('.' | ')'))
                && after.next().is_some_and(|c| c == ' ' || c == '\t')
        }
        _ => false,
    }
}

/// Lowercase, non-alphanumerics become separators, and tokens without a letter are dropped.
fn normalize_segment(segment: &str) -> String {
    let mapped: String = segment
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                c
            } else {
                ' '
            }
        })
        .collect();
    mapped
        .split_whitespace()
        .filter(|token| token.bytes().any(|b| b.is_ascii_lowercase()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Word-trigram shingles; fewer than three words yields the whole segment as one shingle.
fn trigram_shingles(normalized: &str) -> HashSet<String> {
    let words: Vec<&str> = normalized.split(' ').filter(|w| !w.is_empty()).collect();
    match words.len() {
        0 => HashSet::new(),
        1 | 2 => HashSet::from([words.join(" ")]),
        _ => words.windows(3).map(|w| w.join(" ")).collect(),
    }
}

fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let (small, large) = if a.len() < b.len() { (a, b) } else { (b, a) };
    let intersection = small.iter().filter(|x| large.contains(*x)).count();
    let union = a.len() + b.len() - intersection;
    if union == 0 {
        0.0
    } else {
        intersection as f64 / union as f64
    }
}

/// Counts reasoning-summary header lines (`## Title`, `**Title**`) in a generation. Gemini can emit
/// dozens of these with no tool call, so a long run ends the attempt.
#[derive(Debug, Default)]
pub struct GeminiHeaderRunDetector {
    pending: String,
    count: usize,
    fired: bool,
}

impl GeminiHeaderRunDetector {
    /// Returns the header count the first time the threshold is reached, then `None` for good.
    pub fn push(&mut self, delta: &str) -> Option<usize> {
        if self.fired {
            return None;
        }
        self.pending.push_str(delta);
        while let Some(newline) = self.pending.find('\n') {
            let header = is_reasoning_summary_header(self.pending[..newline].trim());
            self.pending.drain(..=newline);
            if header {
                self.count += 1;
                if self.count >= GEMINI_HEADER_RUNAWAY_THRESHOLD {
                    self.fired = true;
                    return Some(self.count);
                }
            }
        }
        None
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Whether a trimmed line is a reasoning-summary header: `/^#{1,6}[ \t]+\S/` or `/^\*{2,3}.+\*{2,3}$/`.
fn is_reasoning_summary_header(line: &str) -> bool {
    let hashes = line.len() - line.trim_start_matches('#').len();
    if (1..=6).contains(&hashes) {
        let rest = &line[hashes..];
        let after = rest.trim_start_matches([' ', '\t']);
        if after.len() < rest.len() && after.chars().next().is_some_and(|c| !c.is_whitespace()) {
            return true;
        }
    }
    line.starts_with("**") && line.ends_with("**") && line.chars().count() >= 5
}

#[cfg(test)]
mod tests;
