//! Safe HTTP(S) fetching and readable text extraction for Identity reference links.

use reqwest::blocking::Client;
use std::collections::HashSet;
use std::io::Read;
use std::time::Duration;

const FETCH_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_DOWNLOAD_BYTES: u64 = 2 * 1024 * 1024;
const MAX_EXTRACTED_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedPage {
    pub title: Option<String>,
    pub content: String,
}

/// Validate and normalize a user-entered HTTP(S) URL.
pub fn normalize_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a URL".into());
    }
    if trimmed.len() > 2048 {
        return Err("URL is too long".into());
    }
    let with_scheme = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_owned()
    } else if !trimmed.contains("://") && trimmed.contains('.') {
        format!("https://{trimmed}")
    } else {
        return Err("Only http:// and https:// links are supported".into());
    };
    if with_scheme.chars().any(char::is_whitespace) {
        return Err("URL cannot contain spaces".into());
    }
    Ok(with_scheme)
}

/// Download a page and extract clean readable text so an Identity can internalize its content.
pub fn fetch_url(url: &str) -> Result<FetchedPage, String> {
    let url = normalize_url(url)?;
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let client = Client::builder()
        .timeout(FETCH_TIMEOUT)
        .redirect(reqwest::redirect::Policy::limited(5))
        .user_agent("DialDesktop/0.4 (+https://github.com/KiidxAtlas/dial)")
        .build()
        .map_err(|e| format!("Could not initialize HTTP client: {e}"))?;
    let response = client
        .get(&url)
        .header(
            "Accept",
            "text/markdown, text/plain, text/html;q=0.9, application/json;q=0.8, */*;q=0.5",
        )
        .send()
        .map_err(|e| format!("Could not fetch {url}: {e}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("Server returned HTTP {}", status.as_u16()));
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut body = Vec::new();
    response
        .take(MAX_DOWNLOAD_BYTES)
        .read_to_end(&mut body)
        .map_err(|e| format!("Could not read response body: {e}"))?;
    let raw_text = String::from_utf8_lossy(&body);
    let looks_html = content_type.contains("html")
        || (content_type.is_empty() && raw_text.trim_start().starts_with('<'));
    if looks_html {
        Ok(extract_html(&raw_text))
    } else {
        Ok(FetchedPage {
            title: None,
            content: clip_utf8(raw_text.trim(), MAX_EXTRACTED_BYTES),
        })
    }
}

/// Extract readable text and `<title>` from HTML without external DOM dependencies.
/// When the page marks its main content or article, only that region is kept, so site
/// navigation, promotions and footers outside it never reach the model. An `<article>` wins
/// over `<main>` only when it holds most of main's text; otherwise it is likely a teaser card.
pub fn extract_html(page: &str) -> FetchedPage {
    const MIN_CONTENT: usize = 500;
    let main = element(page, "main")
        .map(html_text)
        .filter(|t| t.len() >= MIN_CONTENT);
    let article = element(page, "article")
        .map(html_text)
        .filter(|t| t.len() >= MIN_CONTENT);
    let content = match (article, main) {
        (Some(article), Some(main)) if article.len() * 2 >= main.len() => article,
        (_, Some(main)) => main,
        (Some(article), None) => article,
        (None, None) => html_text(page),
    };
    FetchedPage {
        title: extract_title(page),
        content: clip_utf8(&content, MAX_EXTRACTED_BYTES),
    }
}

fn html_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len().min(32 * 1024));
    let bytes = html.as_bytes();
    let mut i = 0;
    let mut skip_until: Option<&'static str> = None;
    let mut in_pre = false;

    while i < bytes.len() && out.len() < MAX_EXTRACTED_BYTES {
        if let Some(end_tag) = skip_until {
            if let Some(pos) = find_ascii_ci(&html[i..], end_tag) {
                i += pos + end_tag.len();
                skip_until = None;
                continue;
            } else {
                break;
            }
        }
        if bytes[i] == b'<' {
            if html[i..].starts_with("<!--") {
                if let Some(end) = html[i + 4..].find("-->") {
                    i += 4 + end + 3;
                    continue;
                }
                break;
            }
            if let Some(gt) = html[i..].find('>') {
                let tag_raw = html[i + 1..i + gt].trim();
                let closing = tag_raw.starts_with('/');
                let name = tag_raw
                    .trim_start_matches('/')
                    .split(|c: char| c.is_whitespace() || c == '/')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                i += gt + 1;
                if !closing {
                    match name.as_str() {
                        "script" => {
                            skip_until = Some("</script>");
                            continue;
                        }
                        "style" => {
                            skip_until = Some("</style>");
                            continue;
                        }
                        "noscript" => {
                            skip_until = Some("</noscript>");
                            continue;
                        }
                        "svg" => {
                            skip_until = Some("</svg>");
                            continue;
                        }
                        "head" => {
                            skip_until = Some("</head>");
                            continue;
                        }
                        "nav" | "aside" | "footer" | "form" => {
                            skip_until = Some(match name.as_str() {
                                "nav" => "</nav>",
                                "aside" => "</aside>",
                                "footer" => "</footer>",
                                _ => "</form>",
                            });
                            continue;
                        }
                        "h1" => push_block(&mut out, "# "),
                        "h2" => push_block(&mut out, "## "),
                        "h3" => push_block(&mut out, "### "),
                        "h4" => push_block(&mut out, "#### "),
                        "h5" | "h6" => push_block(&mut out, "##### "),
                        "li" => push_block(&mut out, "- "),
                        "p" | "div" | "section" | "article" | "main" | "blockquote" | "tr" => {
                            push_newline(&mut out);
                        }
                        "br" => out.push('\n'),
                        "pre" => {
                            in_pre = true;
                            push_block(&mut out, "```\n");
                        }
                        "td" | "th" => out.push_str(" | "),
                        _ => {}
                    }
                } else {
                    match name.as_str() {
                        "pre" => {
                            if in_pre {
                                in_pre = false;
                                if !out.ends_with('\n') {
                                    out.push('\n');
                                }
                                out.push_str("```\n");
                            }
                        }
                        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "div" | "section"
                        | "article" | "li" | "tr" | "blockquote" => {
                            push_newline(&mut out);
                        }
                        _ => {}
                    }
                }
                continue;
            }
        }
        // A stray '<' without a closing '>' must not leave the scanner at the same byte.
        if bytes[i] == b'<' {
            out.push('<');
            i += 1;
            continue;
        }
        let next_lt = html[i..]
            .find('<')
            .map(|off| i + off)
            .unwrap_or(bytes.len());
        let text = decode_entities(&html[i..next_lt]);
        if in_pre {
            out.push_str(&text);
        } else {
            append_collapsed_whitespace(&mut out, &text);
        }
        i = next_lt;
    }

    clean_reference_text(&normalize_blank_lines(&out))
}

fn element<'a>(html: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let close = format!("</{tag}");
    let starts = |at: usize, needle: &str| {
        html.as_bytes()[at..]
            .get(..needle.len())
            .is_some_and(|b| b.eq_ignore_ascii_case(needle.as_bytes()))
    };
    let is_tag_at = |at: usize, name: &str| {
        starts(at, name)
            && html[at + name.len()..].starts_with(|c: char| c == '>' || c.is_whitespace())
    };
    let mut start = 0;
    let begin = loop {
        let at = start + find_ascii_ci(&html[start..], &open)?;
        if is_tag_at(at, &open) {
            break at;
        }
        start = at + open.len();
    };
    let mut depth = 0usize;
    let mut at = begin;
    while let Some(off) = html[at..].find('<') {
        at += off;
        if is_tag_at(at, &open) {
            depth += 1;
        } else if is_tag_at(at, &close) {
            depth -= 1;
            if depth == 0 {
                return Some(
                    &html[begin..at + html[at..].find('>').map_or(close.len(), |gt| gt + 1)],
                );
            }
        }
        at += 1;
    }
    None
}

/// Remove page chrome from reference text, including snapshots saved before extraction
/// improved: punctuation-only lines, a navigation-like prefix before the first top-level
/// heading, and repeated prose, headings and multi-line blocks. Fenced code stays verbatim.
pub(super) fn clean_reference_text(text: &str) -> String {
    const RUN: usize = 6;
    let lines: Vec<&str> = text.lines().collect();
    let mut keep = vec![true; lines.len()];
    let mut fenced = vec![false; lines.len()];
    let mut fence: Option<char> = None;
    for (n, raw) in lines.iter().enumerate() {
        let line = raw.trim();
        if let Some(marker) = fence {
            fenced[n] = true;
            if line.starts_with(marker) && line.trim_matches(marker).trim().is_empty() {
                fence = None;
            }
        } else if line.starts_with("```") || line.starts_with("~~~") {
            fenced[n] = true;
            fence = line.chars().next();
        } else if !line.is_empty()
            && !line.chars().any(char::is_alphanumeric)
            && !line.starts_with('|')
        {
            keep[n] = false;
        }
    }

    // Menus before the title: drop them when the prefix is mostly short link-like lines.
    if let Some(h1) = lines.iter().position(|l| l.starts_with("# ")) {
        let prefix: Vec<&str> = lines[..h1]
            .iter()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect();
        let short = prefix.iter().filter(|l| l.len() < 60).count();
        if prefix.len() >= 5 && short * 10 >= prefix.len() * 7 && !fenced[..h1].contains(&true) {
            keep[..h1].fill(false);
        }
    }

    let norm = |n: usize| lines[n].split_whitespace().collect::<Vec<_>>().join(" ");
    // Repeated blocks of short lines (a footer rendered twice): drop later copies, extending
    // each match as far as the copy continues. Runs before single-line dedupe so both copies
    // still line up.
    let body: Vec<usize> = (0..lines.len())
        .filter(|&n| keep[n] && !fenced[n] && !lines[n].trim().is_empty())
        .collect();
    let mut windows = std::collections::HashMap::new();
    let mut n = 0;
    while n + RUN <= body.len() {
        let key: Vec<String> = body[n..n + RUN].iter().map(|&i| norm(i)).collect();
        match windows.get(&key) {
            Some(&first) if first + RUN <= n => {
                let mut len = RUN;
                while n + len < body.len()
                    && first + len < n
                    && norm(body[n + len]) == norm(body[first + len])
                {
                    len += 1;
                }
                for &i in &body[n..n + len] {
                    keep[i] = false;
                }
                n += len;
            }
            _ => {
                windows.entry(key).or_insert(n);
                n += 1;
            }
        }
    }

    let mut seen = HashSet::new();
    for n in 0..lines.len() {
        if !keep[n] || fenced[n] {
            continue;
        }
        let line = norm(n);
        if line.len() >= 24 && !line.starts_with('|') && !seen.insert(line) {
            keep[n] = false;
        }
    }

    let kept: Vec<&str> = lines
        .iter()
        .zip(keep)
        .filter_map(|(l, k)| k.then_some(*l))
        .collect();
    normalize_blank_lines(&kept.join("\n"))
}

fn extract_title(html: &str) -> Option<String> {
    let start = find_ascii_ci(html, "<title")?;
    let after_open = html[start..].find('>')? + start + 1;
    let end = find_ascii_ci(&html[after_open..], "</title>")? + after_open;
    let decoded = decode_entities(&html[after_open..end]);
    let compact: String = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
    (!compact.is_empty()).then_some(compact)
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    h.windows(n.len()).position(|w| w.eq_ignore_ascii_case(n))
}

fn push_newline(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn push_block(out: &mut String, prefix: &str) {
    if !out.is_empty() {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.ends_with("\n\n") {
            out.push('\n');
        }
    }
    out.push_str(prefix);
}

fn append_collapsed_whitespace(out: &mut String, text: &str) {
    let mut prev_space = out.ends_with([' ', '\n', '\t']);
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
}

fn normalize_blank_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank_run = 0usize;
    for line in text.lines() {
        let trimmed = line.trim_end();
        if trimmed.trim().is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !out.is_empty() {
                out.push('\n');
            }
        } else {
            blank_run = 0;
            out.push_str(trimmed);
            out.push('\n');
        }
    }
    out.trim().to_owned()
}

fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';').filter(|&idx| idx <= 10) {
            let entity = &after[..semi];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" => Some('\''),
                "nbsp" => Some(' '),
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                "hellip" => Some('…'),
                "bull" => Some('•'),
                "times" => Some('×'),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn clip_utf8(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}
