//! Match a leading wake phrase in local STT output without changing the request that follows it.

/// Returns the optional destination and the untouched request. An empty request is a bare wake.
pub(super) fn request<'a, 'title, T: PartialEq>(
    heard: &'a str,
    name: Option<&str>,
    chats: impl IntoIterator<Item = (T, &'title str)>,
) -> Option<(Option<T>, &'a str)> {
    let mut heard_words = words(heard);
    let (hey, _) = heard_words.next()?;
    if !matches!(hey.as_str(), "hey" | "hay") {
        return None;
    }
    let matched_end = |name: &str| {
        let mut end = 0;
        let mut heard = heard_words.clone();
        for (expected, _) in words(name) {
            match heard.next() {
                Some((word, at)) if word == expected => end = at,
                _ => return 0,
            }
        }
        end
    };

    // Preserve built-ins and the active Identity on equal matches. Otherwise, use the
    // longest whole-word name, refusing ties rather than sending to an arbitrary chat.
    let local = ["dial", "dyal", "dyle", "die al", "companion"]
        .into_iter()
        .chain(name)
        .map(matched_end)
        .max()
        .unwrap_or(0);
    let (mut end, mut target, mut ambiguous) = (local, None, false);
    for (id, title) in chats {
        let candidate = matched_end(title);
        if candidate > end {
            (end, target, ambiguous) = (candidate, Some(id), false);
        } else if candidate == end && candidate > local && target.as_ref() != Some(&id) {
            ambiguous = true;
        }
    }
    (end > 0 && !ambiguous).then(|| {
        let rest = heard[end..].trim();
        let request = if rest.chars().any(char::is_alphanumeric) {
            rest.trim_start_matches(|c: char| {
                c.is_whitespace()
                    || matches!(c, ',' | '.' | ':' | ';' | '!' | '?' | '-' | '–' | '—')
            })
        } else {
            ""
        };
        (target, request)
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
