//! Request-local repetition signal. Keep word and phrase fingerprints, not reasoning text.
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};

const EXACT_WORDS: usize = 10;
const SHORT_WORDS: usize = 8;
const WINDOW: usize = 2048;
const MIN_OCCURRENCES: usize = 4;
const MIN_LETTER_WORDS: usize = 5;

#[derive(Default)]
pub(super) struct Phrases {
    word: DefaultHasher,
    in_word: bool,
    has_letter: bool,
    exact: PhraseWindow<EXACT_WORDS>,
    short: PhraseWindow<SHORT_WORDS>,
}

#[derive(Default)]
struct PhraseWindow<const WORDS: usize> {
    words: VecDeque<(u64, bool)>,
    recent: VecDeque<Option<u64>>,
    occurrences: HashMap<u64, VecDeque<usize>>,
    position: usize,
    since_hit: Option<usize>,
    dense_hit: Option<usize>,
}

impl Phrases {
    pub(super) fn push(&mut self, delta: &str, threshold: usize) {
        for ch in delta.chars() {
            if ch.is_alphanumeric() {
                self.in_word = true;
                self.has_letter |= ch.is_alphabetic();
                for lower in ch.to_lowercase() {
                    lower.hash(&mut self.word);
                }
            } else if self.in_word {
                let word = std::mem::take(&mut self.word).finish();
                let has_letter = std::mem::take(&mut self.has_letter);
                self.in_word = false;
                let threshold = threshold.max(MIN_OCCURRENCES);
                self.exact.push(word, has_letter, threshold);
                self.short.push(word, has_letter, threshold);
            }
        }
    }

    pub(super) fn repeated(&self) -> bool {
        self.exact.repeated()
    }

    pub(super) fn short_repeated(&self) -> bool {
        self.short.repeated()
    }

    pub(super) fn dense_short_repeat(&self) -> bool {
        self.short
            .dense_hit
            .is_some_and(|hit| self.short.position - hit < SHORT_WORDS)
    }
}

impl<const WORDS: usize> PhraseWindow<WORDS> {
    fn repeated(&self) -> bool {
        self.since_hit.is_some_and(|age| age < WINDOW)
    }

    fn push(&mut self, word: u64, has_letter: bool, threshold: usize) {
        if self.words.len() == WORDS {
            self.words.pop_front();
        }
        self.words.push_back((word, has_letter));
        if self.words.len() < WORDS {
            return;
        }
        self.since_hit = self
            .since_hit
            .filter(|&age| age + 1 < WINDOW)
            .map(|age| age + 1);
        self.position += 1;
        if self.recent.len() == WINDOW
            && let Some(Some(old)) = self.recent.pop_front()
        {
            let hits = self
                .occurrences
                .get_mut(&old)
                .expect("fingerprint in window");
            hits.pop_front();
            if hits.is_empty() {
                self.occurrences.remove(&old);
            }
        }
        let fingerprint = (self.words.iter().filter(|(_, letter)| *letter).count()
            >= MIN_LETTER_WORDS)
            .then(|| {
                let mut hash = DefaultHasher::new();
                for (word, _) in &self.words {
                    word.hash(&mut hash);
                }
                hash.finish()
            });
        // Greedily count disjoint occurrences so a short echo can't inflate the count.
        let fingerprint = fingerprint.filter(|fingerprint| {
            let hits = self.occurrences.entry(*fingerprint).or_default();
            if hits.back().is_some_and(|last| self.position - last < WORDS) {
                return false;
            }
            hits.push_back(self.position);
            if hits.len() >= threshold {
                self.since_hit = Some(0);
            }
            // Twice the usual matches, occupying at least half the recent words.
            let dense = threshold.saturating_mul(2);
            if WORDS == SHORT_WORDS
                && hits.len() >= dense
                && self.position - hits[hits.len() - dense] + WORDS <= 2 * dense * WORDS
            {
                self.dense_hit = Some(self.position);
            }
            true
        });
        self.recent.push_back(fingerprint);
    }
}
