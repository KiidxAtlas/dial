//! A bounded line diff that maps unchanged lines of a snapshot onto the current text.

use crate::text::split_lines;
use std::collections::HashMap;

/// Longest combined input the line diff accepts.
pub const MAX_DIFF_LINES: usize = 12_000;
/// Largest edit distance the Myers diff explores.
pub const MAX_DIFF_D: usize = 1000;

/// Matched (a_index, b_index) pairs of a shortest edit script, or `None` when
/// the scripts exceed `max_d` edits.
pub fn myers(a: &[u32], b: &[u32], max_d: usize) -> Option<Vec<(usize, usize)>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    if n == 0 || m == 0 {
        return Some(Vec::new());
    }
    let max = ((n + m) as usize).min(max_d);
    let off = max as isize + 1;
    let mut v = vec![0isize; 2 * max + 3];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    for d in 0..=max as isize {
        trace.push(v[(off - d - 1) as usize..=(off + d + 1) as usize].to_vec());
        let mut k = -d;
        while k <= d {
            let idx = (off + k) as usize;
            let mut x = if k == -d || (k != d && v[idx - 1] < v[idx + 1]) {
                v[idx + 1]
            } else {
                v[idx - 1] + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x >= n && y >= m {
                return Some(backtrack(&trace, n, m, d));
            }
            k += 2;
        }
    }
    None
}

pub(crate) fn backtrack(
    trace: &[Vec<isize>],
    n: isize,
    m: isize,
    last_d: isize,
) -> Vec<(usize, usize)> {
    let (mut x, mut y) = (n, m);
    let mut pairs = Vec::new();
    for d in (0..=last_d).rev() {
        let w = &trace[d as usize];
        let get = |k: isize| w[(k + d + 1) as usize];
        let k = x - y;
        let prev_k = if k == -d || (k != d && get(k - 1) < get(k + 1)) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = get(prev_k);
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            pairs.push((x as usize, y as usize));
        }
        if d > 0 {
            x = prev_x;
            y = prev_y;
        }
    }
    pairs.reverse();
    pairs
}

pub(crate) fn intern_line<'a>(ids: &mut HashMap<&'a str, u32>, text: &'a str) -> u32 {
    let next = ids.len() as u32;
    *ids.entry(text).or_insert(next)
}

/// For every line of `before`, the 0-based index of the identical line of `after` it maps to.
/// `None` overall when the change is too large to map safely.
pub fn unchanged_line_map(before: &str, after: &str) -> Option<Vec<Option<usize>>> {
    let old: Vec<String> = split_lines(before).into_iter().map(str::to_owned).collect();
    let new: Vec<String> = split_lines(after).into_iter().map(str::to_owned).collect();
    line_map(&old, &new)
}

/// For every base line, the index of the identical current line it maps to.
/// `None` means the unmatched middle is too different to map safely.
pub fn line_map(base: &[String], cur: &[String]) -> Option<Vec<Option<usize>>> {
    // Large files remain recoverable when the changed middle is small: common prefix/suffix
    // detection is linear and Myers sees only the unmatched region below.
    let mut prefix = 0;
    while prefix < base.len() && prefix < cur.len() && base[prefix] == cur[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < base.len() - prefix
        && suffix < cur.len() - prefix
        && base[base.len() - 1 - suffix] == cur[cur.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let mut map = vec![None; base.len()];
    for (i, slot) in map.iter_mut().enumerate().take(prefix) {
        *slot = Some(i);
    }
    for s in 0..suffix {
        map[base.len() - 1 - s] = Some(cur.len() - 1 - s);
    }
    let (bm, cm) = (
        &base[prefix..base.len() - suffix],
        &cur[prefix..cur.len() - suffix],
    );
    let mut ids: HashMap<&str, u32> = HashMap::new();
    let a: Vec<u32> = bm.iter().map(|t| intern_line(&mut ids, t)).collect();
    let b: Vec<u32> = cm.iter().map(|t| intern_line(&mut ids, t)).collect();
    if a.len() + b.len() > MAX_DIFF_LINES {
        return None;
    }
    for (ai, bi) in myers(&a, &b, MAX_DIFF_D)? {
        map[prefix + ai] = Some(prefix + bi);
    }
    Some(map)
}

/// Changed regions as half-open 0-based `(base_start, base_end, cur_start, cur_end)`.
pub fn hunks(map: &[Option<usize>], cur_len: usize) -> Vec<(usize, usize, usize, usize)> {
    let mut out = Vec::new();
    let (mut prev_b, mut prev_c) = (0usize, 0usize); // next unmatched positions
    for (bi, slot) in map.iter().enumerate() {
        if let Some(ci) = *slot {
            if bi > prev_b || ci > prev_c {
                out.push((prev_b, bi, prev_c, ci));
            }
            prev_b = bi + 1;
            prev_c = ci + 1;
        }
    }
    if map.len() > prev_b || cur_len > prev_c {
        out.push((prev_b, map.len(), prev_c, cur_len));
    }
    out
}
