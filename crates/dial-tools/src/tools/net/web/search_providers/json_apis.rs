//! REST search APIs that answer with JSON: Brave, Tavily, Exa, Serper, Kagi, Jina, Bing, Google CSE,
//! Firecrawl, Parallel and Z.AI.
//! Each builder is pure and each parser maps a fixed response shape to [`Parsed`].

use super::super::fetch::percent_encode;
use super::super::html::decode_entities;
use super::super::search::SearchResult;
use super::{HttpRequest, Parsed, Query, Recency, iso_date};
use serde_json::{Value, json};

pub(super) const BRAVE_URL: &str = "https://api.search.brave.com/res/v1/web/search";
pub(super) const TAVILY_URL: &str = "https://api.tavily.com/search";
pub(super) const EXA_URL: &str = "https://api.exa.ai/search";
pub(super) const SERPER_URL: &str = "https://google.serper.dev/search";
pub(super) const KAGI_URL: &str = "https://kagi.com/api/v1/search";
pub(super) const JINA_URL: &str = "https://s.jina.ai";
pub const BING_URL: &str = "https://api.bing.microsoft.com/v7.0/search";
const GOOGLE_URL: &str = "https://www.googleapis.com/customsearch/v1";
pub(super) const FIRECRAWL_URL: &str = "https://api.firecrawl.dev/v2/search";
pub(super) const PARALLEL_URL: &str = "https://api.parallel.ai/v1beta/search";
const ZAI_URL: &str = "https://api.z.ai/api/paas/v4/web_search";

/// Result count within a provider's accepted range.
pub(super) fn count(limit: usize, max: usize) -> usize {
    limit.clamp(1, max)
}

pub fn brave(query: &Query, key: &str) -> HttpRequest {
    let mut url = format!(
        "{BRAVE_URL}?q={}&count={}&extra_snippets=true&text_decorations=false&safesearch=moderate",
        percent_encode(query.text),
        count(query.limit, 20)
    );
    if let Some(recency) = query.recency {
        url.push_str(match recency {
            Recency::Day => "&freshness=pd",
            Recency::Week => "&freshness=pw",
            Recency::Month => "&freshness=pm",
            Recency::Year => "&freshness=py",
        });
    }
    HttpRequest::get(
        url,
        vec![
            ("Accept", "application/json".into()),
            ("X-Subscription-Token", key.to_owned()),
        ],
    )
}

pub fn parse_brave(value: &Value) -> Result<Parsed, String> {
    let results = optional_array(value, "/web/results")
        .iter()
        .filter_map(|item| {
            let mut parts = vec![text(item, "description").unwrap_or_default()];
            parts.extend(strings(item, "extra_snippets"));
            result(
                text(item, "title").map(|title| plain(&title)),
                text(item, "url"),
                plain(&join_parts(parts)),
            )
        })
        .collect();
    Ok(Parsed {
        answer: None,
        results,
    })
}

pub fn tavily(query: &Query, key: &str) -> HttpRequest {
    let mut body = json!({
        "query": query.text,
        "search_depth": "basic",
        "max_results": count(query.limit, 20),
        "include_answer": "advanced",
        "include_raw_content": false,
    });
    if let Some(recency) = query.recency {
        body["time_range"] = json!(recency.name());
    }
    native_domains(&mut body, query, "include_domains", "exclude_domains");
    HttpRequest::post(
        TAVILY_URL,
        vec![("Authorization", format!("Bearer {key}"))],
        body,
    )
}

pub fn parse_tavily(value: &Value) -> Result<Parsed, String> {
    let results = array(value, "/results", "Tavily")?
        .iter()
        .filter_map(|item| {
            result(
                text(item, "title"),
                text(item, "url"),
                text(item, "content").unwrap_or_default(),
            )
        })
        .collect();
    Ok(Parsed {
        answer: text(value, "/answer"),
        results,
    })
}

/// Narrows a request to whole hosts where the provider filters natively. A path entry is never sent
/// natively, because a host-level filter would change its meaning; the post-filter enforces it.
fn native_domains(body: &mut Value, query: &Query, include_key: &str, exclude_key: &str) {
    if let Some(hosts) = query.filter.native_include() {
        body[include_key] = json!(hosts);
    }
    let excluded = query.filter.native_exclude();
    if !excluded.is_empty() {
        body[exclude_key] = json!(excluded);
    }
}

pub fn exa(query: &Query, key: &str) -> HttpRequest {
    let mut body = json!({
        "query": query.text,
        "numResults": count(query.limit, 20),
        "type": "auto",
        "contents": {"summary": {"query": query.text}},
    });
    if let Some(intent) = query.intent {
        if intent == super::super::strategy::Intent::Quick {
            body["type"] = json!("lite");
        }
        body["contents"] = json!({"highlights": true});
    }
    if let Some(recency) = query.recency {
        let start = iso_date(query.today - recency.days());
        body["startPublishedDate"] = json!(format!("{start}T00:00:00.000Z"));
    }
    native_domains(&mut body, query, "includeDomains", "excludeDomains");
    HttpRequest::post(EXA_URL, vec![("x-api-key", key.to_owned())], body)
}

/// Exa returns a per-result summary; the answer joins the first three of them.
pub fn parse_exa(value: &Value) -> Result<Parsed, String> {
    let items = array(value, "/results", "Exa")?;
    let results = items
        .iter()
        .filter_map(|item| {
            let passages = join_parts(strings(item, "highlights"));
            let mut snippet = if passages.is_empty() {
                text(item, "summary")
                    .or_else(|| text(item, "text"))
                    .unwrap_or_default()
            } else {
                passages
            };
            if let Some(date) = item["publishedDate"].as_str().and_then(|s| s.get(..10))
                && date.bytes().enumerate().all(|(i, b)| {
                    if matches!(i, 4 | 7) {
                        b == b'-'
                    } else {
                        b.is_ascii_digit()
                    }
                })
            {
                snippet = format!("[{date}] {snippet}");
            }
            result(text(item, "title"), text(item, "url"), snippet)
        })
        .collect();
    let summaries: Vec<String> = items
        .iter()
        .filter(|item| text(item, "url").is_some())
        .filter_map(|item| {
            let summary = text(item, "summary")?;
            let title = text(item, "title")
                .or_else(|| text(item, "url"))
                .unwrap_or_else(|| "Untitled".to_owned());
            Some(format!("**{title}**: {summary}"))
        })
        .take(3)
        .collect();
    Ok(Parsed {
        answer: (!summaries.is_empty()).then(|| summaries.join("\n\n")),
        results,
    })
}

pub fn serper(query: &Query, key: &str) -> HttpRequest {
    let mut body = json!({"q": query.text, "num": count(query.limit, 20)});
    if let Some(recency) = query.recency {
        body["tbs"] = json!(match recency {
            Recency::Day => "qdr:d",
            Recency::Week => "qdr:w",
            Recency::Month => "qdr:m",
            Recency::Year => "qdr:y",
        });
    }
    HttpRequest::post(SERPER_URL, vec![("X-API-KEY", key.to_owned())], body)
}

pub fn parse_serper(value: &Value) -> Result<Parsed, String> {
    let results = optional_array(value, "/organic")
        .iter()
        .filter_map(|item| {
            result(
                text(item, "title"),
                text(item, "link"),
                text(item, "snippet").unwrap_or_default(),
            )
        })
        .collect();
    let answer_box = value.get("answerBox");
    let answer = answer_box.and_then(|note| text(note, "answer").or_else(|| text(note, "snippet")));
    Ok(Parsed { answer, results })
}

pub fn kagi(query: &Query, key: &str) -> HttpRequest {
    let mut body = json!({
        "query": query.text,
        "workflow": "search",
        "limit": count(query.limit, 40),
    });
    if let Some(recency) = query.recency {
        body["filters"] = json!({"after": iso_date(query.today - recency.days())});
    }
    HttpRequest::post(
        KAGI_URL,
        vec![
            ("Authorization", format!("Bearer {key}")),
            ("Accept", "application/json".into()),
        ],
        body,
    )
}

pub fn parse_kagi(value: &Value) -> Result<Parsed, String> {
    let mut results = Vec::new();
    for (bucket, tag) in [("search", ""), ("news", "[News] ")] {
        for item in optional_array(value, &format!("/data/{bucket}")) {
            let title = text(item, "title").map(|title| format!("{tag}{title}"));
            results.extend(result(
                title,
                text(item, "url"),
                text(item, "snippet").unwrap_or_default(),
            ));
        }
    }
    let answer = value
        .pointer("/data/direct_answer")
        .and_then(Value::as_array)
        .and_then(|answers| answers.first())
        .and_then(|first| text(first, "snippet").or_else(|| text(first, "title")));
    Ok(Parsed { answer, results })
}

/// Jina's reader search answers with a bare array, or an envelope `{code, data}` on some plans.
pub fn jina(query: &Query, key: &str) -> HttpRequest {
    HttpRequest::get(
        format!(
            "{JINA_URL}/{}?count={}",
            percent_encode(query.text),
            count(query.limit, 20)
        ),
        vec![
            ("Accept", "application/json".into()),
            ("Authorization", format!("Bearer {key}")),
            ("X-Respond-With", "no-content".into()),
            ("X-Retain-Images", "none".into()),
        ],
    )
}

pub fn parse_jina(value: &Value) -> Result<Parsed, String> {
    let items = match value {
        Value::Array(items) => items,
        Value::Object(_) => {
            if let Some(code) = value.get("code").and_then(Value::as_i64)
                && code != 200
            {
                return Err(format!("Jina reported failure code {code}"));
            }
            value
                .get("data")
                .and_then(Value::as_array)
                .ok_or("the Jina response has no data array")?
        }
        _ => return Err("the Jina response is neither an array nor an object".into()),
    };
    let results = items
        .iter()
        .filter_map(|item| {
            let snippet = text(item, "description")
                .or_else(|| text(item, "content"))
                .unwrap_or_default();
            result(text(item, "title"), text(item, "url"), snippet)
        })
        .collect();
    Ok(Parsed {
        answer: None,
        results,
    })
}

/// `endpoint` is the public Bing API or an https Azure resource (validated by the caller).
pub fn bing(query: &Query, key: &str, endpoint: &str) -> HttpRequest {
    let mut url = format!(
        "{endpoint}?q={}&count={}",
        percent_encode(query.text),
        count(query.limit, 20)
    );
    if let Some(recency) = query.recency {
        let freshness: String = match recency {
            Recency::Day => "Day".into(),
            Recency::Week => "Week".into(),
            Recency::Month => "Month".into(),
            // Bing has no year bucket; an explicit date range is its equivalent.
            Recency::Year => format!(
                "{}..{}",
                iso_date(query.today - recency.days()),
                iso_date(query.today)
            ),
        };
        url.push_str(&format!("&freshness={freshness}"));
    }
    HttpRequest::get(url, vec![("Ocp-Apim-Subscription-Key", key.to_owned())])
}

pub fn parse_bing(value: &Value) -> Result<Parsed, String> {
    let results = optional_array(value, "/webPages/value")
        .iter()
        .filter_map(|item| {
            result(
                text(item, "name"),
                text(item, "url"),
                text(item, "snippet").unwrap_or_default(),
            )
        })
        .collect();
    Ok(Parsed {
        answer: None,
        results,
    })
}

/// Google Programmable Search (Custom Search JSON API). The key travels in the query string to the
/// googleapis.com origin only; nothing in this module echoes the URL.
pub fn google(query: &Query, key: &str, cx: &str) -> HttpRequest {
    let mut url = format!(
        "{GOOGLE_URL}?key={}&cx={}&q={}&num={}",
        percent_encode(key),
        percent_encode(cx),
        percent_encode(query.text),
        count(query.limit, 10)
    );
    if let Some(recency) = query.recency {
        url.push_str(match recency {
            Recency::Day => "&dateRestrict=d1",
            Recency::Week => "&dateRestrict=w1",
            Recency::Month => "&dateRestrict=m1",
            Recency::Year => "&dateRestrict=y1",
        });
    }
    HttpRequest::get(url, Vec::new())
}

pub fn parse_google(value: &Value) -> Result<Parsed, String> {
    let results = optional_array(value, "/items")
        .iter()
        .filter_map(|item| {
            result(
                text(item, "title"),
                text(item, "link"),
                text(item, "snippet").unwrap_or_default(),
            )
        })
        .collect();
    Ok(Parsed {
        answer: None,
        results,
    })
}

/// Firecrawl search. Recency maps to Google-style `tbs` buckets; results are scraped-free (metadata only).
pub fn firecrawl(query: &Query, key: &str) -> HttpRequest {
    let mut body = json!({
        "query": query.text,
        "limit": count(query.limit, 20),
        "sources": ["web"],
    });
    if let Some(recency) = query.recency {
        body["tbs"] = json!(match recency {
            Recency::Day => "qdr:d",
            Recency::Week => "qdr:w",
            Recency::Month => "qdr:m",
            Recency::Year => "qdr:y",
        });
    }
    HttpRequest::post(
        FIRECRAWL_URL,
        vec![("Authorization", format!("Bearer {key}"))],
        body,
    )
}

/// v2 answers `{success, data: {web: [...]}}`; v1 answered `data` as the bare array. A reply with
/// `success: false` is a failure, not an empty result set.
pub fn parse_firecrawl(value: &Value) -> Result<Parsed, String> {
    if value.get("success").and_then(Value::as_bool) == Some(false) {
        let reason = text(value, "error").unwrap_or_else(|| "no reason given".into());
        return Err(format!("Firecrawl reported failure: {reason}"));
    }
    let items = match value.pointer("/data/web") {
        Some(web) => web.as_array(),
        None => value.get("data").and_then(Value::as_array),
    }
    .ok_or("the Firecrawl response has no data.web array")?;
    let results = items
        .iter()
        .filter_map(|item| {
            result(
                text(item, "title"),
                text(item, "url"),
                text(item, "description")
                    .or_else(|| text(item, "snippet"))
                    .unwrap_or_default(),
            )
        })
        .collect();
    Ok(Parsed {
        answer: None,
        results,
    })
}

/// Parallel search (beta). The query doubles as the objective; excerpts supply the snippet.
pub fn parallel(query: &Query, key: &str) -> HttpRequest {
    let objective = match query.recency {
        Some(recency) => format!(
            "{} (prefer sources from the past {})",
            query.text,
            recency.name()
        ),
        None => query.text.to_owned(),
    };
    HttpRequest::post(
        PARALLEL_URL,
        vec![
            ("x-api-key", key.to_owned()),
            ("parallel-beta", "search-extract-2025-10-10".into()),
        ],
        json!({
            "objective": objective,
            "search_queries": [query.text],
            "max_results": count(query.limit, 20),
            "excerpts": {"max_chars_per_result": 600},
        }),
    )
}

pub fn parse_parallel(value: &Value) -> Result<Parsed, String> {
    let results = array(value, "/results", "Parallel")?
        .iter()
        .filter_map(|item| {
            result(
                text(item, "title"),
                text(item, "url"),
                join_parts(strings(item, "excerpts")),
            )
        })
        .collect();
    Ok(Parsed {
        answer: None,
        results,
    })
}

/// Z.AI web search (`search-prime` engine).
pub fn zai(query: &Query, key: &str) -> HttpRequest {
    let mut body = json!({
        "search_engine": "search-prime",
        "search_query": query.text,
        "count": count(query.limit, 50),
    });
    if let Some(recency) = query.recency {
        body["search_recency_filter"] = json!(match recency {
            Recency::Day => "oneDay",
            Recency::Week => "oneWeek",
            Recency::Month => "oneMonth",
            Recency::Year => "oneYear",
        });
    }
    HttpRequest::post(
        ZAI_URL,
        vec![("Authorization", format!("Bearer {key}"))],
        body,
    )
}

pub fn parse_zai(value: &Value) -> Result<Parsed, String> {
    if let Some(message) = text(value, "/error/message") {
        return Err(format!("Z.AI reported an error: {message}"));
    }
    let results = array(value, "/search_result", "Z.AI")?
        .iter()
        .filter_map(|item| {
            result(
                text(item, "title"),
                text(item, "link"),
                text(item, "content").unwrap_or_default(),
            )
        })
        .collect();
    Ok(Parsed {
        answer: None,
        results,
    })
}

/// A required array; a missing one means the response shape is not what this provider documents.
pub(super) fn array<'a>(
    value: &'a Value,
    pointer: &str,
    api: &str,
) -> Result<&'a Vec<Value>, String> {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("the {api} response has no {pointer} array"))
}

/// An array that the API omits when there are no results.
pub(super) fn optional_array<'a>(value: &'a Value, pointer: &str) -> &'a [Value] {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

pub(super) fn text(value: &Value, key: &str) -> Option<String> {
    let field = if key.starts_with('/') {
        value.pointer(key)
    } else {
        value.get(key)
    };
    field
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn strings(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::trim).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn join_parts(parts: Vec<String>) -> String {
    parts
        .iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Strip markup (Brave wraps matches in `<strong>`) and decode entities.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for character in text.chars() {
        match character {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(character),
            _ => {}
        }
    }
    decode_entities(&out).trim().to_owned()
}

/// A result needs an http(s) URL; the URL stands in for a missing title.
pub(super) fn result(
    title: Option<String>,
    url: Option<String>,
    snippet: String,
) -> Option<SearchResult> {
    let url = url?;
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    Some(SearchResult {
        title: title.unwrap_or_else(|| url.clone()),
        url,
        snippet,
    })
}

#[cfg(test)]
mod tests;
