//! Match a leading wake phrase in local STT output without changing the request that follows it.

use super::{WakeChat, WakeRoute};

pub(super) enum Phrase<'a> {
    Unaddressed,
    Ambiguous,
    Addressed(Option<WakeChat>, &'a str),
}

pub(super) fn request<'a>(heard: &'a str, name: Option<&str>, chats: &[WakeChat]) -> Phrase<'a> {
    let mut heard_words = words(heard);
    if !heard_words
        .next()
        .is_some_and(|(hey, _)| matches!(hey.as_str(), "hey" | "hay"))
    {
        return Phrase::Unaddressed;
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

    // Prefer the longest name, then built-ins, then Identities, then Companion titles.
    let dial = ["dial", "dyal", "dyle", "die al"]
        .into_iter()
        .map(matched_end)
        .max()
        .unwrap_or(0);
    let mut best = (matched_end("companion"), 2);
    if !chats.iter().any(|chat| chat.route == WakeRoute::Dial) {
        best = best.max((dial, 2)).max((name.map_or(0, matched_end), 1));
    }
    let mut target = None;
    let mut ambiguous = false;
    for chat in chats {
        let candidate = match chat.route {
            WakeRoute::Dial => (dial, 2),
            WakeRoute::Identity => (matched_end(&chat.title), 1),
            WakeRoute::Companion => (matched_end(&chat.title), 0),
        };
        if candidate > best {
            (best, target, ambiguous) = (candidate, Some(chat), false);
        } else if candidate == best {
            ambiguous = true;
        }
    }
    if best.0 == 0 {
        return Phrase::Unaddressed;
    }
    if ambiguous {
        return Phrase::Ambiguous;
    }
    let rest = heard[best.0..].trim();
    let request = if rest.chars().any(char::is_alphanumeric) {
        rest.trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, ',' | '.' | ':' | ';' | '!' | '?' | '-' | '–' | '—')
        })
    } else {
        ""
    };
    Phrase::Addressed(target.cloned(), request)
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
