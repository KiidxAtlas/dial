//! Strip presentation markup from assistant answers before passing them to speech engines.
pub fn speakable(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut in_fence = false;
    for line in reply_body(text).lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let cleaned = strip_inline(strip_block_markers(trimmed));
        let cleaned = cleaned.trim();
        if cleaned.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(cleaned);
        if out.chars().count() >= max_chars {
            break;
        }
    }
    truncate_at_sentence(out, max_chars)
}

/// The completion controller's rejected verification report prefixes a diagnostic to a copy
/// of the candidate Markdown. It can reach both the turn response and read-aloud in saved chats.
/// Recognize that specific report, not an assistant reply that happens to mention failed checks.
fn reply_body(text: &str) -> &str {
    let Some((diagnostic, reply)) = text.trim_start().split_once("\n\n") else {
        return text;
    };
    let reason = diagnostic
        .strip_prefix("Incomplete: ")
        .or_else(|| diagnostic.strip_prefix("Blocked: "));
    if reason.is_some_and(|reason| {
        reason.starts_with("focused checks failed and have not passed since. Blocking checks: ")
    }) {
        reply
    } else {
        text
    }
}

/// Split only committed, cleaned replies. Keep a short opening breath, then batch
/// sentences so a long answer doesn't need a player and synth request for every line.
/// Each slice is an exact, ordered part of `text`, including any trailing whitespace.
pub fn speech_phrases(text: &str) -> Vec<&str> {
    let total = text.chars().count();
    if total < 140 {
        return vec![text];
    }
    let mut phrases = Vec::new();
    let mut start = 0;
    let mut count = 0;
    for (i, (at, c)) in text.char_indices().enumerate() {
        count += 1;
        let minimum = if phrases.is_empty() { 32 } else { 180 };
        if count < minimum || !c.is_whitespace() || total - i <= 32 {
            continue;
        }
        let before = text[start..at].trim_end_matches(['"', '”', ')', ']']);
        if sentence_end(before) || (count >= minimum + 80 && before.ends_with([',', ';', '—'])) {
            let end = at + c.len_utf8();
            phrases.push(&text[start..end]);
            start = end;
            count = 0;
        }
    }
    phrases.push(&text[start..]);
    phrases
}

fn sentence_end(before: &str) -> bool {
    if !before.ends_with('.') {
        return before.ends_with(['!', '?', '。', '！', '？']);
    }
    let word = before.split_whitespace().next_back().unwrap_or_default();
    !matches!(
        word,
        "Dr." | "Mr." | "Mrs." | "Ms." | "Prof." | "vs." | "No."
    ) && !matches!(word.as_bytes(), [b'A'..=b'Z', b'.'])
        && !word.ends_with("e.g.")
        && !word.ends_with("i.e.")
}

/// Keep a continuous clip, but finish at a natural pause when a reply exceeds the budget.
/// A period inside a filename or version is not the end of a sentence.
fn truncate_at_sentence(mut out: String, max_chars: usize) -> String {
    if let Some((end, _)) = out.char_indices().nth(max_chars) {
        let mut sentence = None;
        let mut clause = None;
        let mut word = None;
        for (i, (at, c)) in out.char_indices().take(max_chars + 1).enumerate() {
            if !c.is_whitespace() {
                continue;
            }
            word = Some(at);
            if i >= max_chars / 2 {
                let before = out[..at].trim_end_matches(['"', '”', ')', ']']);
                if sentence_end(before) {
                    sentence = Some(at);
                } else if before.ends_with([',', ':', ';', '—']) {
                    clause = Some(at);
                }
            }
        }
        out.truncate(sentence.or(clause).or(word).unwrap_or(end));
        out.truncate(out.trim_end().len());
    }
    out
}

/// Render developer terms only for the synthesizer. Keep the original text for visible
/// acknowledgments, transcript matching and playback deduplication.
pub(super) fn pronunciation(text: &str, max_chars: usize) -> String {
    let mut spoken = String::with_capacity(text.len());
    let mut spare = max_chars.saturating_sub(text.chars().count());
    for part in text.split_inclusive(char::is_whitespace) {
        let start = part.trim_start_matches(['(', '[', '“', '"', '`']);
        let token = start
            .trim_end()
            .trim_end_matches(['.', ',', '!', '?', ';', ':', ')', ']', '”', '"', '`']);
        spoken.push_str(&part[..part.len() - start.len()]);
        let offset = spoken.len();
        speak_token(token, &mut spoken);
        // Never sacrifice the end of a reply to spell out a term near the start.
        let available = spare + token.chars().count();
        if let Some(left) = available.checked_sub(spoken[offset..].chars().count()) {
            spare = left;
        } else {
            spoken.truncate(offset);
            spoken.push_str(token);
        }
        spoken.push_str(&start[token.len()..]);
    }
    truncate_at_sentence(spoken, max_chars)
}

fn speak_token(token: &str, spoken: &mut String) {
    if token.starts_with("http://") || token.starts_with("https://") {
        spoken.push_str("link");
        return;
    }
    if let Some(option) = token
        .strip_prefix("--")
        .filter(|s| s.starts_with(char::is_alphabetic))
    {
        let (key, value) = option.split_at(option.find('=').unwrap_or(option.len()));
        spoken.push_str("dash dash ");
        spoken.push_str(&key.replace('-', " "));
        spoken.push_str(value);
        return;
    }
    // A source citation can include either platform's separators and a line number.
    let (path, line) = match token.rsplit_once(':') {
        Some((path, line))
            if line
                .split('-')
                .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) =>
        {
            (path, Some(line))
        }
        _ => (token, None),
    };
    if let Some((name, ext)) = path
        .rsplit(['/', '\\'])
        .next()
        .and_then(|file| file.rsplit_once('.'))
        && !name.is_empty()
        && matches!(
            ext,
            "rs" | "toml"
                | "md"
                | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "json"
                | "py"
                | "go"
                | "cpp"
                | "css"
                | "html"
                | "yaml"
                | "yml"
        )
    {
        speak_identifier(name, spoken);
        spoken.push_str(" dot ");
        speak_identifier(ext, spoken);
        if let Some(line) = line {
            if let Some((first, last)) = line.split_once('-') {
                spoken.push_str(" lines ");
                spoken.push_str(first);
                spoken.push_str(" through ");
                spoken.push_str(last);
            } else {
                spoken.push_str(" line ");
                spoken.push_str(line);
            }
        }
    } else {
        speak_identifier(token, spoken);
    }
}

fn speak_identifier(token: &str, spoken: &mut String) {
    spoken.push_str(match token {
        "API" => "A P I",
        "CLI" => "C L I",
        "UI" => "U I",
        "RPC" => "R P C",
        "URL" => "U R L",
        "HTTP" => "H T T P",
        "HTTPS" => "H T T P S",
        "JSON" | "json" => "Jason",
        "SQL" => "S Q L",
        "TTS" => "T T S",
        "STT" => "S T T",
        "CPU" => "C P U",
        "GPU" => "G P U",
        "LLM" => "L L M",
        "SDK" => "S D K",
        "UTF-8" => "U T F eight",
        "CI" => "C I",
        "PR" => "P R",
        "SSH" => "S S H",
        "HTML" => "H T M L",
        "CSS" => "C S S",
        "rs" => "R S",
        "js" => "J S",
        "ts" => "T S",
        "md" => "M D",
        _ if token.contains('_')
            && token
                .split('_')
                .all(|s| !s.is_empty() && s.chars().all(char::is_alphanumeric)) =>
        {
            spoken.push_str(&token.replace('_', " "));
            return;
        }
        _ => token,
    });
}

/// Drop leading Markdown headings, quotes and list markers, but keep punctuation in prose.
fn strip_block_markers(mut line: &str) -> &str {
    loop {
        let after_hashes = line.trim_start_matches('#');
        if after_hashes.len() < line.len()
            && (after_hashes.is_empty() || after_hashes.starts_with(' '))
        {
            line = after_hashes.trim_start();
        } else if let Some(rest) = line.strip_prefix('>') {
            line = rest.trim_start();
        } else if let Some(rest) = strip_list_marker(line) {
            line = rest.trim_start();
        } else {
            return line;
        }
    }
}

fn strip_list_marker(line: &str) -> Option<&str> {
    if let Some(rest) = line.strip_prefix(['-', '+', '*']) {
        return rest.starts_with([' ', '\t']).then_some(rest);
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let rest = line[digits..].strip_prefix(['.', ')'])?;
        return rest.starts_with([' ', '\t']).then_some(rest);
    }
    None
}

/// Remove inline markdown from one line. `*` and `_` are emphasis only at word edges, so identifiers
/// such as `snake_case` and arithmetic such as `2*3` survive. An unclosed `[` or `![` is kept as
/// plain text instead of swallowing the rest of the line.
fn strip_inline(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut cleaned = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '`' => {}
            '*' | '_' => {
                let end = chars[i..]
                    .iter()
                    .position(|&n| n != c)
                    .map_or(chars.len(), |p| i + p);
                let inside_word = i > 0
                    && chars[i - 1].is_alphanumeric()
                    && chars.get(end).is_some_and(|n| n.is_alphanumeric());
                if inside_word {
                    cleaned.extend(&chars[i..end]);
                }
                i = end;
                continue;
            }
            '[' => {
                if let Some(close) = find_from(&chars, i + 1, ']') {
                    let next = skip_target(&chars, close + 1);
                    if next > close + 1 {
                        cleaned.extend(&chars[i + 1..close]);
                        i = next;
                        continue;
                    }
                }
                cleaned.push(c);
            }
            '!' if chars.get(i + 1) == Some(&'[') => {
                if let Some(close) = find_from(&chars, i + 2, ']') {
                    let next = skip_target(&chars, close + 1);
                    if next > close + 1 {
                        i = next;
                        continue;
                    }
                }
                cleaned.push(c);
            }
            _ => cleaned.push(c),
        }
        i += 1;
    }
    cleaned
}

/// Index of the first `target` at or after `from`.
fn find_from(chars: &[char], from: usize, target: char) -> Option<usize> {
    chars
        .get(from..)?
        .iter()
        .position(|&c| c == target)
        .map(|p| from + p)
}

/// Skip a `(target)` link destination starting at `at`, returning the index after it. Without a
/// closing `)` nothing is skipped, so the text stays visible.
fn skip_target(chars: &[char], at: usize) -> usize {
    if chars.get(at) == Some(&'(')
        && let Some(close) = find_from(chars, at + 1, ')')
    {
        return close + 1;
    }
    at
}

#[cfg(test)]
mod tests;
