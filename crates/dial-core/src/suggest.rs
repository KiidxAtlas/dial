//! "Did you mean" matching shared by the command line, settings and tool-argument errors.

/// Optimal-string-alignment distance: Levenshtein plus adjacent transpositions, so `modles` is one
/// edit from `models`.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut before_last: Vec<usize> = vec![0; b.len() + 1];
    let mut last: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0; b.len() + 1];
    let mut previous_char = None;
    for (i, ca) in a.chars().enumerate() {
        current[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let mut best = (last[j + 1] + 1)
                .min(current[j] + 1)
                .min(last[j] + usize::from(ca != cb));
            if j > 0 && previous_char == Some(cb) && ca == b[j - 1] {
                best = best.min(before_last[j - 1] + 1);
            }
            current[j + 1] = best;
        }
        previous_char = Some(ca);
        std::mem::swap(&mut before_last, &mut last);
        std::mem::swap(&mut last, &mut current);
    }
    last[b.len()]
}

/// The candidate nearest to `input`, ignoring ASCII case, within `limit` edits. On equal
/// distances the candidate closest in length wins (`modle` is `model` misspelled, not `mode` with an
/// extra letter), then the alphabetically first, so declaration order never matters.
pub fn closest<'a>(
    input: &str,
    candidates: impl IntoIterator<Item = &'a str>,
    limit: usize,
) -> Option<&'a str> {
    let input = input.to_ascii_lowercase();
    let length = input.chars().count();
    candidates
        .into_iter()
        .map(|candidate| {
            (
                edit_distance(&input, &candidate.to_ascii_lowercase()),
                candidate.chars().count().abs_diff(length),
                candidate,
            )
        })
        .filter(|&(distance, _, _)| distance <= limit)
        .min()
        .map(|(_, _, candidate)| candidate)
}

#[cfg(test)]
mod tests;
