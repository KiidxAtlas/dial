//! The model reply envelope shared by Engine voice and the Desktop Companion.

use std::borrow::Cow;

const FENCE: &str = "```collab";

/// The reply without its trailing `collab` envelope, for transcripts and speech. A reply
/// without one is returned unchanged.
pub fn strip_envelope(reply: &str) -> &str {
    trailing_plan(reply).map_or(reply, |(visible, _)| visible)
}

/// The JSON body of the reply's trailing `collab` envelope, if it has one.
pub fn envelope_body(reply: &str) -> Option<Cow<'_, str>> {
    trailing_plan(reply).map(|(_, body)| body)
}

pub fn trailing_plan(reply: &str) -> Option<(&str, Cow<'_, str>)> {
    let trimmed = reply.trim_end();
    if let Some(start) = trimmed.rfind(FENCE)
        && let Some(body) = trimmed[start + FENCE.len()..].strip_suffix("```")
        && !body.contains("```")
    {
        let body = body.trim();
        let body = json_object(body).unwrap_or(Cow::Borrowed(body));
        return Some((trimmed[..start].trim_end(), body));
    }
    bare_envelope(trimmed)
}

/// A trailing envelope the model wrote without a fence: `collab{...}`, optionally in inline
/// backticks or with the fence on one line (`` ```collab {...}``` ``). It must end the reply,
/// start a line or follow whitespace, and hold a JSON object, so ordinary prose that mentions
/// `collab` stays visible.
fn bare_envelope(trimmed: &str) -> Option<(&str, Cow<'_, str>)> {
    let end = trimmed.trim_end_matches('`');
    if !end.ends_with('}') {
        return None;
    }
    let mut search = end;
    while let Some(at) = search.rfind("collab") {
        search = &end[..at];
        let body = end[at + "collab".len()..].trim_start();
        if !body.starts_with('{') {
            continue;
        }
        let before = end[..at].trim_end_matches('`');
        let opening = at - before.len();
        let closing = trimmed.len() - end.len();
        if opening != closing || !(before.is_empty() || before.ends_with(char::is_whitespace)) {
            continue;
        }
        if let Some(body) = json_object(body) {
            return Some((before.trim_end(), body));
        }
    }
    None
}

/// `body` as a JSON object, retrying with typographic quotes made straight when only they
/// keep it from parsing (`{“action”: “”}`).
fn json_object(body: &str) -> Option<Cow<'_, str>> {
    let is_object = |text: &str| {
        serde_json::from_str::<serde_json::Value>(text).is_ok_and(|value| value.is_object())
    };
    if is_object(body) {
        return Some(Cow::Borrowed(body));
    }
    let straight: String = body
        .chars()
        .map(|c| match c {
            '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{201f}' => '"',
            c => c,
        })
        .collect();
    (straight != body && is_object(&straight)).then_some(Cow::Owned(straight))
}

/// The visible part of a reply still streaming: everything before a `collab` fence, or before
/// an unfenced `collab{` envelope at a line or word start.
pub fn visible_partial(text: &str) -> &str {
    let fenced = text.split(FENCE).next().unwrap_or_default();
    let mut cut = fenced.len();
    let mut from = 0;
    while let Some(at) = fenced[from..].find("collab").map(|i| i + from) {
        from = at + "collab".len();
        let before = fenced[..at].trim_end_matches('`');
        if (before.is_empty() || before.ends_with(char::is_whitespace))
            && fenced[from..].trim_start().starts_with('{')
        {
            cut = before.len();
            break;
        }
    }
    &fenced[..cut]
}
