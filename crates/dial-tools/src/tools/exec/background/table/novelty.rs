//! Tells new output from a status line printed over and over. `waiting for server (12s)` every
//! few seconds is not progress, so it must not hide that a job is stuck.

use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};

/// Distinct recent lines remembered; a longer cycle counts as new output.
const REMEMBERED: usize = 32;
/// Longer lines are always new, which bounds the kept partial line.
const MAX_LINE: usize = 1024;

#[derive(Default)]
pub(super) struct Novelty {
    recent: VecDeque<u64>,
    partial: Vec<u8>,
    /// The current line outgrew `MAX_LINE`; skip to its end.
    skipping: bool,
}

impl Novelty {
    /// Whether `chunk` says anything not said recently.
    pub(super) fn push(&mut self, chunk: &[u8]) -> bool {
        let end = |byte: &u8| matches!(byte, b'\n' | b'\r');
        // Text added to an unfinished line, such as one dot per test, is progress.
        let mut novel = !chunk.is_empty() && !chunk.iter().any(end);
        for part in chunk.split_inclusive(end) {
            let complete = part.last().is_some_and(end);
            if !self.skipping {
                if self.partial.len() + part.len() > MAX_LINE {
                    self.partial.clear();
                    self.skipping = true;
                    novel = true;
                } else {
                    self.partial.extend_from_slice(part);
                }
            }
            if complete {
                if !std::mem::take(&mut self.skipping) {
                    novel |= self.line();
                }
                self.partial.clear();
            }
        }
        novel
    }

    fn line(&mut self) -> bool {
        let line = self.partial.trim_ascii();
        if line.is_empty() {
            return false;
        }
        // Counters and clocks change in a repeated line. `40%` and `3/20` report real progress.
        let measured = line.contains(&b'%')
            || line
                .windows(3)
                .any(|w| w[0].is_ascii_digit() && w[1] == b'/' && w[2].is_ascii_digit());
        let mut hasher = DefaultHasher::new();
        let mut in_number = false;
        for &byte in line {
            let digit = byte.is_ascii_digit();
            if measured || !digit {
                byte.hash(&mut hasher);
            } else if !in_number {
                b'0'.hash(&mut hasher);
            }
            in_number = digit;
        }
        let key = hasher.finish();
        if self.recent.contains(&key) {
            return false;
        }
        if self.recent.len() == REMEMBERED {
            self.recent.pop_front();
        }
        self.recent.push_back(key);
        true
    }
}

#[cfg(test)]
mod tests;
