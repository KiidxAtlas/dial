//! Which lines of a snapshot have been shown, and how that carries across a change.

use crate::diff::line_map;
use crate::text::split_lines;

/// Sorted, merged, 1-based inclusive line ranges.
#[derive(Debug, Clone, Default)]
pub struct Seen(pub Vec<(usize, usize)>);

impl Seen {
    pub fn from_ranges(ranges: &[(usize, usize)]) -> Seen {
        let mut seen = Seen::default();
        for &(a, b) in ranges {
            seen.0.push((a, b));
        }
        seen.normalize();
        seen
    }

    pub fn normalize(&mut self) {
        self.0.retain(|&(a, b)| a >= 1 && a <= b);
        self.0.sort_unstable();
        let mut out: Vec<(usize, usize)> = Vec::with_capacity(self.0.len());
        for &(s, e) in &self.0 {
            match out.last_mut() {
                Some(last) if s <= last.1.saturating_add(1) => last.1 = last.1.max(e),
                _ => out.push((s, e)),
            }
        }
        self.0 = out;
    }

    pub fn add(&mut self, a: usize, b: usize) {
        self.0.push((a, b));
        self.normalize();
    }

    /// First sub-range of `a..=b` that is not covered.
    pub fn first_unseen(&self, a: usize, b: usize) -> Option<(usize, usize)> {
        let mut pos = a;
        let first = self.0.partition_point(|&(_, end)| end < pos);
        for &(s, e) in &self.0[first..] {
            if s > pos {
                return Some((pos, (s - 1).min(b)));
            }
            if e >= b {
                return None;
            }
            pos = e + 1;
        }
        (pos <= b).then_some((pos, b))
    }

    pub fn unseen_ranges(&self, a: usize, b: usize) -> Vec<(usize, usize)> {
        let mut ranges = Vec::new();
        let mut pos = a;
        while pos <= b {
            let Some((lo, hi)) = self.first_unseen(pos, b) else {
                break;
            };
            ranges.push((lo, hi));
            if hi == b {
                break;
            }
            pos = hi + 1;
        }
        ranges
    }

    pub fn flags(&self, len: usize) -> Vec<bool> {
        let mut flags = vec![false; len];
        for &(a, b) in &self.0 {
            for flag in flags.iter_mut().take(b.min(len)).skip(a - 1) {
                *flag = true;
            }
        }
        flags
    }
}

pub fn ranges_from_flags(flags: &[bool]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, &flag) in flags.iter().enumerate() {
        match (flag, start) {
            (true, None) => start = Some(i + 1),
            (false, Some(s)) => {
                out.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push((s, flags.len()));
    }
    out
}

/// Witnessed lines of `before` that the edit line map matches, unchanged, in `after`, as ranges of
/// `after`. Empty when nothing was witnessed or the change is too large to map safely.
pub fn carried_witnesses(before: &str, prior: &Seen, after: &str) -> Vec<(usize, usize)> {
    if prior.0.is_empty() {
        return Vec::new();
    }
    let old: Vec<String> = split_lines(before).into_iter().map(str::to_owned).collect();
    let new: Vec<String> = split_lines(after).into_iter().map(str::to_owned).collect();
    let Some(map) = line_map(&old, &new) else {
        return Vec::new();
    };
    let seen = prior.flags(old.len());
    let mut flags = vec![false; new.len()];
    for (base, current) in map.into_iter().enumerate() {
        if let Some(current) = current {
            flags[current] = seen[base];
        }
    }
    ranges_from_flags(&flags)
}

pub fn transition_flags(before: &str, after: &str, prior: &[bool]) -> Vec<bool> {
    let old_count = split_lines(before).len();
    let new_count = split_lines(after).len();
    if prior.len() == old_count && prior.iter().all(|seen| *seen) {
        return vec![true; new_count];
    }
    if before == after {
        return (0..new_count)
            .map(|n| prior.get(n).copied().unwrap_or(false))
            .collect();
    }
    let old: Vec<String> = split_lines(before).into_iter().map(str::to_owned).collect();
    let new: Vec<String> = split_lines(after).into_iter().map(str::to_owned).collect();
    let mut flags = vec![true; new.len()];
    if let Some(map) = line_map(&old, &new) {
        for (bi, ci) in map.into_iter().enumerate() {
            if let Some(ci) = ci {
                flags[ci] = prior.get(bi).copied().unwrap_or(false);
            }
        }
    } else {
        flags.fill(false);
    }
    flags
}
