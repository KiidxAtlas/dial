//! `read` of an `http(s)` URL. The network path is `web_fetch`'s: the guarded [`Client`] and the
//! network gate. Selectors, archive members, and document handlers then work as they do for local
//! files, and the result is framed as untrusted web content.

mod pages;
use super::content;
use super::documents as web_documents;
use super::fetch::{Client, Response};
use super::pipeline::{self, Rendered};
use super::untrusted;
use crate::config::types::WebConfig;
use crate::tools::fs::{documents, select};
use crate::tools::opt_bool;
use crate::tools::{Workspace, opt_u64, req_str};
pub(in crate::tools) use pages::Pages;
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

/// The most a URL read downloads: the same cap as a local document read.
const MAX_URL_BYTES: usize = documents::MAX_INPUT as usize;

const READ_ACCEPT: &str = "text/html, text/plain, text/markdown, application/json, application/pdf, application/zip, application/x-tar, application/octet-stream;q=0.5, */*;q=0.1";

/// Whether a `read` path is an `http://` or `https://` URL (the scheme is case-insensitive).
pub fn is_url(input: &str) -> bool {
    let bytes = input.as_bytes();
    bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"http://")
        || bytes.len() >= 8 && bytes[..8].eq_ignore_ascii_case(b"https://")
}

/// Read a URL through the shared network path.
pub(in crate::tools) fn read(
    ws: &Workspace,
    args: &Value,
    cancel: &AtomicBool,
    budget: usize,
) -> Result<(String, Value), String> {
    window(&Client::new(), ws, args, cancel, budget, None)
}

pub(super) fn window(
    client: &Client,
    ws: &Workspace,
    args: &Value,
    cancel: &AtomicBool,
    budget: usize,
    discovery: Option<&WebConfig>,
) -> Result<(String, Value), String> {
    let input = req_str(args, "path")?;
    if let Some(reason) = ws.web_network_block() {
        return Err(format!(
            "read of a URL is unavailable: network access is disabled ({reason})"
        ));
    }
    let offset = opt_u64(args, "offset")?.unwrap_or(1);
    let limit = opt_u64(args, "limit")?.unwrap_or(select::DEFAULT_READ_LINES as u64);
    if offset == 0 || limit == 0 {
        return Err("offset and limit must be >=1".into());
    }
    let mut target = split_url(input)?;
    if args.get("offset").is_some_and(|v| !v.is_null()) && target.selector.selects_lines() {
        return Err("use offset or a line selector, not both".into());
    }
    if !target.selector.symbols.is_empty() {
        return Err("`:sym=` applies to local source files; URLs take line ranges".into());
    }
    if cancel.load(std::sync::atomic::Ordering::Acquire) {
        return Err("read of a URL was cancelled".into());
    }
    target.selector.raw |= opt_bool(args, "raw")?;
    let raw = target.selector.raw;
    let fresh = opt_bool(args, "fresh")?;
    let discovery = discovery.filter(|_| target.member.is_none());
    let max_chars = match opt_u64(args, "max_chars")? {
        Some(0) => return Err("max_chars must be at least 1".into()),
        Some(n) => n.min(super::MAX_CHARS_LIMIT as u64) as usize,
        None if discovery.is_some() => super::DEFAULT_MAX_CHARS,
        None => usize::MAX,
    };
    let readers = discovery.map(|cfg| (&cfg.reader_chain, cfg.jina_reader));
    let key = serde_json::json!([target.url, target.member, raw, readers]).to_string();
    let start = Instant::now();
    let (page, cached) = if let Some(hit) = ws.web_pages.lookup(&key, fresh) {
        (hit, true)
    } else {
        let page = if let Some(config) = discovery {
            pipeline::render(client, config, ws, target.url, raw, super::HTML_ACCEPT)?
        } else {
            direct(ws, client, &target, cancel)?
        };
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Err("read of a URL was cancelled".into());
        }
        let page = Arc::new(page);
        ws.web_pages.insert(
            key,
            page.clone(),
            client.reuse_for().saturating_sub(start.elapsed()),
        );
        (page, false)
    };
    let total = page.text.lines().count();
    let spans = select::plan_spans(
        &target.selector,
        offset.min(usize::MAX as u64) as usize,
        limit.min(select::MAX_READ_LINES as u64) as usize,
        total,
    );
    let mut source = format!("{} (HTTP {}, {})", page.url, page.status, page.media);
    if page.url != target.url {
        source.push_str(&format!(", requested URL {}", target.url));
    }
    if source.len() > budget / 4 {
        source.truncate(source.floor_char_boundary(budget / 4));
        source.push('…');
    }
    let room = budget.saturating_sub(untrusted(&source, "").len() + 320);
    let (shown, last, clipped) = pages::rows(&page.text, spans, room, max_chars);
    let next = last.filter(|n| *n < total).map(|n| n + 1);
    let incomplete = page.truncated || page.status == 206;
    let partial = clipped || next.is_some() || incomplete;
    let artifact = if (partial || discovery.is_none()) && !client.reuse_for().is_zero() {
        ws.artifacts()
            .and_then(|store| store.retain(&page.text).ok())
    } else {
        None
    };
    let mut text = untrusted(&source, &shown);
    text.push_str(&format!(
        "\n[{}; {total} lines",
        if cached { "cached" } else { "fetched" }
    ));
    if let Some(n) = next {
        text.push_str(&format!("; next offset={n}"));
    }
    if clipped {
        text.push_str("; line clipped: increase budget/max_chars");
    }
    if incomplete {
        text.push_str("; partial download; remaining content not downloaded");
    }
    if let Some(uri) = &artifact {
        text.push_str(&format!("; untrusted text: {uri}"));
    }
    text.push(']');
    if text.len() > budget {
        return Err("URL read needs a larger output budget".into());
    }
    Ok((
        text,
        serde_json::json!({
            "status":if partial { "partial" } else { "complete" },
            "cached":cached, "http_status":page.status, "total_lines":total,
            "next_offset":next, "line_clipped":clipped, "download_partial":incomplete,
            "artifact":artifact, "fetch":discovery.is_some()
        }),
    ))
}

fn direct(
    ws: &Workspace,
    client: &Client,
    target: &Target<'_>,
    cancel: &AtomicBool,
) -> Result<Rendered, String> {
    let response =
        client.send_limited_until(target.url, READ_ACCEPT, &[], None, MAX_URL_BYTES, cancel)?;
    if cancel.load(std::sync::atomic::Ordering::Acquire) {
        return Err("read of a URL was cancelled".into());
    }
    if !(200..300).contains(&response.status) {
        return Err(response.status_error());
    }
    if response.truncated {
        return Err(format!(
            "{} is larger than {} MiB; download it and read the local copy",
            response.url,
            MAX_URL_BYTES / (1024 * 1024)
        ));
    }
    let url = response.url.clone();
    let status = response.status;
    let media = response
        .media_type
        .clone()
        .unwrap_or_else(|| "unknown type".into());
    let text = page_text(
        ws,
        client,
        response,
        target.member,
        target.selector.raw,
        cancel,
    )?;
    Ok(Rendered {
        text,
        url,
        status,
        media,
        truncated: false,
    })
}

/// The text of a downloaded page: an archive listing or member, a converted document, or the
/// content's own rendering. Archives and documents are parsed in isolated workers.
fn page_text(
    ws: &Workspace,
    client: &Client,
    response: Response,
    member: Option<&str>,
    raw: bool,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let path = response
        .url
        .split(['?', '#'])
        .next()
        .unwrap_or(response.url.as_str());
    if let Some(format) = documents::kind(path).filter(|format| documents::is_archive(format)) {
        return documents::read_archive_bytes(
            &response.url,
            path,
            format,
            member,
            &response.body,
            cancel,
        );
    }
    if member.is_some() {
        return Err("a :member selector applies only to archives".into());
    }
    if let Some(kind) = web_documents::kind_of(
        &response.url,
        response.media_type.as_deref(),
        &response.body,
    ) {
        return web_documents::convert(ws, client, response, kind);
    }
    content::render(&response, raw)
}

/// A URL argument split into the URL, an archive member, and the read selector.
struct Target<'a> {
    url: &'a str,
    member: Option<&'a str>,
    selector: select::Selector,
}

/// Split `input` into the URL and its selector or archive member. Both are recognised only after
/// the authority, so a port such as `:8080` stays part of the URL.
fn split_url(input: &str) -> Result<Target<'_>, String> {
    // Never strip a numeric suffix from a signed query, timestamp or fragment.
    if input.contains(['?', '#']) {
        return Ok(Target {
            url: input,
            member: None,
            selector: select::Selector::default(),
        });
    }
    let authority = input.find("://").map_or(0, |i| i + 3);
    let path_start = input[authority..]
        .find(['/', '?', '#'])
        .map_or(input.len(), |i| authority + i);
    let (base, selector) = select::split_selector(&input[path_start..])?;
    let url = &input[..path_start + base.len()];
    let archive_end = url[path_start..]
        .char_indices()
        .rev()
        .filter(|(_, c)| *c == ':')
        .find_map(|(i, _)| {
            let end = path_start + i;
            documents::kind(&url[..end])
                .is_some_and(documents::is_archive)
                .then_some(end)
        });
    Ok(match archive_end {
        Some(end) => Target {
            url: &url[..end],
            member: Some(&url[end + 1..]),
            selector,
        },
        None => Target {
            url,
            member: None,
            selector,
        },
    })
}

#[cfg(test)]
mod tests;
