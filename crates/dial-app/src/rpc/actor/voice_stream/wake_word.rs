//! Match a leading wake phrase in local STT output without changing the request that follows it.

/// `Some("")` is a bare wake phrase; `None` means no wake phrase was spoken.
pub(super) fn request<'a>(heard: &'a str, name: Option<&str>) -> Option<&'a str> {
    let mut heard_words = words(heard);
    let (hey, _) = heard_words.next()?;
    if !matches!(hey.as_str(), "hey" | "hay") {
        return None;
    }

    // Prefer the longer match (an Identity might be called "Dial Assistant"). Match
    // whole words only: edit-distance guesses can mistake ordinary speech for a wake phrase.
    let mut end = 0;
    let mut consider = |name: &str| {
        let mut candidate = 0;
        let mut heard = heard_words.clone();
        for (expected, _) in words(name) {
            match heard.next() {
                Some((word, at)) if word == expected => candidate = at,
                _ => return,
            }
        }
        end = end.max(candidate);
    };
    for alias in ["dial", "dyal", "dyle", "die al"].into_iter().chain(name) {
        consider(alias);
    }
    (end > 0).then(|| {
        let rest = heard[end..].trim();
        if rest.chars().any(char::is_alphanumeric) {
            rest.trim_start_matches(|c: char| {
                c.is_whitespace()
                    || matches!(c, ',' | '.' | ':' | ';' | '!' | '?' | '-' | '–' | '—')
            })
        } else {
            ""
        }
    })
}

fn words(text: &str) -> impl Iterator<Item = (String, usize)> + Clone + '_ {
    let mut offset = 0;
    std::iter::from_fn(move || {
        offset += text[offset..].find(char::is_alphanumeric)?;
        let word = &text[offset..];
        let len = word
            .find(|c: char| !c.is_alphanumeric())
            .unwrap_or(word.len());
        offset += len;
        Some((word[..len].to_lowercase(), offset))
    })
}

#[cfg(test)]
mod tests;
