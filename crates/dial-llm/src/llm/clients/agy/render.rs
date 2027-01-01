//! Translation between Dial's chat messages and ACP content, and the text Dial shows for
//! `agy`'s tool activity, plans, and permission requests.
use super::{Chat, PERMISSION_QUESTION};
use crate::llm::{ProviderTool, ProviderToolResult};
use anyhow::{Result, ensure};
pub(super) use dial_core::text::content_text as message_text;
use serde_json::{Value, json};

/// Bound on a permission question's detail block.
const MAX_DETAIL_CHARS: usize = 4000;
/// Bound on one provider tool's recorded result text.
const MAX_TOOL_RESULT_CHARS: usize = 16_000;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct PermissionOption {
    pub id: String,
    pub name: String,
    pub kind: String,
}

/// Text of an ACP content block (`{"type":"text","text":…}`).
pub(super) fn content_text(content: &Value) -> String {
    match content["type"].as_str() {
        Some("text") | None => content["text"].as_str().unwrap_or_default().to_owned(),
        _ => String::new(),
    }
}

/// ACP blocks for one Dial user message: text parts and inline data-URL images.
fn blocks(content: &Value) -> Vec<Value> {
    let parts = match content {
        Value::String(text) => return vec![json!({"type": "text", "text": text})],
        Value::Array(parts) => parts,
        _ => return Vec::new(),
    };
    parts
        .iter()
        .filter_map(|part| match part["type"].as_str() {
            Some("text") => part["text"]
                .as_str()
                .map(|text| json!({"type": "text", "text": text})),
            Some("image_url") => image(part["image_url"]["url"].as_str()?),
            _ => None,
        })
        .collect()
}

fn image(url: &str) -> Option<Value> {
    let (header, data) = url.strip_prefix("data:")?.split_once(',')?;
    let mime = header.strip_suffix(";base64")?;
    Some(json!({"type": "image", "mimeType": mime, "data": data}))
}

fn role(message: &Value) -> &str {
    message["role"].as_str().unwrap_or_default()
}

/// The new user turn: user messages after the last assistant message. With `history`, a new
/// `agy` session also receives earlier conversation text, bounded to that many characters.
pub(super) fn prompt(req: &Chat, history: Option<usize>) -> Result<Vec<Value>> {
    let start = req
        .messages
        .iter()
        .rposition(|message| role(message) == "assistant")
        .map_or(0, |index| index + 1);
    let mut prompt: Vec<Value> = req.messages[start..]
        .iter()
        .filter(|message| role(message) == "user")
        .flat_map(|message| blocks(&message["content"]))
        .collect();
    if prompt.is_empty()
        && let Some(last) = req.messages.iter().rev().find(|m| role(m) == "user")
    {
        prompt = blocks(&last["content"]);
    }
    ensure!(
        !prompt.is_empty(),
        "Antigravity CLI needs a user message to send"
    );
    if let Some(limit) = history {
        let earlier: Vec<String> = req.messages[..start]
            .iter()
            .filter(|message| matches!(role(message), "user" | "assistant"))
            .map(|message| format!("{}: {}", role(message), message_text(&message["content"])))
            .filter(|line| line.len() > "user: ".len())
            .collect();
        if earlier.iter().any(|line| line.starts_with("assistant: ")) {
            let text = tail_chars(&earlier.join("\n\n"), limit);
            prompt.insert(
                0,
                json!({"type": "text", "text": format!("Earlier in this conversation (continued from Dial):\n\n{text}\n\n---\n")}),
            );
        }
    }
    Ok(prompt)
}

/// The whole request as one text prompt (side requests), keeping the most recent text.
pub(super) fn transcript(req: &Chat, limit: usize) -> String {
    let text = req
        .messages
        .iter()
        .map(|message| {
            let text = message_text(&message["content"]);
            match role(message) {
                "system" | "developer" => format!("Instructions:\n{text}"),
                "user" => format!("User:\n{text}"),
                "assistant" => format!("Assistant:\n{text}"),
                other => format!("{other}:\n{text}"),
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    tail_chars(&text, limit)
}

/// The last `limit` characters of `text`.
pub(super) fn tail_chars(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        return text.to_owned();
    }
    let skip = count - limit;
    format!("…{}", text.chars().skip(skip).collect::<String>())
}

fn head_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    format!("{}…", text.chars().take(limit).collect::<String>())
}

pub(super) fn tool_title(tool: &Value) -> String {
    tool["title"]
        .as_str()
        .or_else(|| tool["name"].as_str())
        .filter(|title| !title.trim().is_empty())
        .unwrap_or("a tool")
        .to_owned()
}

/// Bound on structured search results projected from a provider web search.
const MAX_SEARCH_RESULTS: usize = 20;
/// Bound on the fallback snippet attached to parsed markdown search sources.
const MAX_SEARCH_SNIPPET_CHARS: usize = 240;

/// Dial's tool name for an ACP tool `kind`, so the transcript labels, folds and counts `agy`'s
/// tools like Dial's own tools of that kind.
fn tool_name(kind: &str) -> &'static str {
    match kind {
        "read" => "read",
        "edit" | "delete" | "move" => "edit",
        "search" => "grep",
        "execute" => "bash",
        "fetch" => "web_fetch",
        "think" => "think",
        _ => "tool",
    }
}

fn is_web_search(update: &Value) -> bool {
    if let Some(name) = update["name"].as_str()
        && matches!(
            name.to_ascii_lowercase().as_str(),
            "search_web" | "web_search" | "google_search"
        )
    {
        return true;
    }
    if let Some(title) = update["title"].as_str() {
        let lower = title.to_ascii_lowercase();
        if [
            "search_web",
            "web_search",
            "web search",
            "search web",
            "search the web",
            "searching the web",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
        {
            return true;
        }
    }
    let has_query = update["rawInput"]["query"]
        .as_str()
        .is_some_and(|q| !q.trim().is_empty());
    if !has_query {
        return false;
    }
    match update["kind"].as_str().unwrap_or_default() {
        "fetch" => true,
        "search" => {
            let has_locations = update["locations"]
                .as_array()
                .is_some_and(|items| !items.is_empty());
            let has_fs_key = update["rawInput"].as_object().is_some_and(|obj| {
                [
                    "path",
                    "paths",
                    "pattern",
                    "glob",
                    "dir",
                    "directory",
                    "cwd",
                    "search_path",
                    "SearchPath",
                ]
                .iter()
                .any(|key| obj.contains_key(*key))
            });
            !has_locations && !has_fs_key
        }
        _ => false,
    }
}

fn tool_name_for(update: &Value) -> &'static str {
    if is_web_search(update) {
        "web_search"
    } else {
        tool_name(update["kind"].as_str().unwrap_or_default())
    }
}

/// What the tool acts on, shown as its expandable arguments.
fn tool_arguments(tool: &Value, name: &str) -> Value {
    let mut arguments = serde_json::Map::new();
    let paths: Vec<&str> = tool["locations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|location| location["path"].as_str())
        .collect();
    if !paths.is_empty() {
        arguments.insert("paths".into(), json!(paths));
    }
    if name == "web_search"
        && let Some(query) = tool["rawInput"]["query"]
            .as_str()
            .map(str::trim)
            .filter(|query| !query.is_empty())
    {
        arguments.insert("query".into(), json!(query));
    }
    if let Some(input) = tool.get("rawInput").filter(|input| !input.is_null()) {
        arguments.insert("input".into(), input.clone());
    }
    Value::Object(arguments)
}

fn is_http_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://"))
        && !url.chars().any(|ch| ch.is_whitespace() || ch == '\\')
}

fn search_summary_snippet(text: &str) -> String {
    let body = text
        .split_once("\nSources:\n")
        .map_or(text, |(before, _)| before);
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed == "---"
            || (trimmed.starts_with("The search for ")
                && trimmed.ends_with("returned the following summary:"))
        {
            continue;
        }
        return head_chars(trimmed, MAX_SEARCH_SNIPPET_CHARS);
    }
    String::new()
}

fn parse_markdown_links(text: &str, snippet: &str) -> Vec<Value> {
    let mut results = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut rest = text;
    while let Some(open_bracket) = rest.find('[') {
        rest = &rest[open_bracket + 1..];
        let Some(close_bracket) = rest.find("](") else {
            break;
        };
        let raw_title = &rest[..close_bracket];
        let title = raw_title
            .rsplit_once('[')
            .map_or(raw_title, |(_, tail)| tail)
            .trim();
        let after_paren = &rest[close_bracket + 2..];
        let Some(close_paren) = after_paren.find(')') else {
            break;
        };
        let url = after_paren[..close_paren].trim();
        rest = &after_paren[close_paren + 1..];
        if !title.is_empty()
            && !title.contains('\n')
            && !title.contains(']')
            && is_http_url(url)
            && seen.insert(url.to_owned())
        {
            results.push(json!({
                "title": title,
                "url": url,
                "snippet": snippet,
            }));
            if results.len() == MAX_SEARCH_RESULTS {
                break;
            }
        }
    }
    results
}

fn search_evidence_data(update: &Value, text: &str) -> Option<Value> {
    let mut results = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if let Some(items) = update["rawOutput"]["results"].as_array() {
        for item in items {
            let Some(url) = item["url"].as_str().map(str::trim) else {
                continue;
            };
            if !is_http_url(url) || !seen.insert(url.to_owned()) {
                continue;
            }
            let title = item["title"]
                .as_str()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .unwrap_or(url);
            let snippet = item["snippet"]
                .as_str()
                .or_else(|| item["description"].as_str())
                .map(str::trim)
                .unwrap_or_default();
            results.push(json!({
                "title": title,
                "url": url,
                "snippet": head_chars(snippet, MAX_SEARCH_SNIPPET_CHARS),
            }));
            if results.len() == MAX_SEARCH_RESULTS {
                break;
            }
        }
    }
    if results.is_empty() {
        let snippet = search_summary_snippet(text);
        if let Some((_, sources)) = text.split_once("\nSources:\n") {
            results = parse_markdown_links(sources, &snippet);
        } else if let Some(sources) = text.strip_prefix("Sources:\n") {
            results = parse_markdown_links(sources, &snippet);
        }
        if results.is_empty() {
            results = parse_markdown_links(text, &snippet);
        }
    }
    if results.is_empty() {
        return None;
    }
    Some(json!({
        "provider": "antigravity",
        "note": Value::Null,
        "cached": false,
        "intent": "research",
        "results": results,
    }))
}

/// A settled tool's result: its text and diff content, else its raw output.
fn tool_result_text(update: &Value) -> String {
    let mut parts = Vec::new();
    for item in update["content"].as_array().into_iter().flatten() {
        match item["type"].as_str() {
            Some("content") => {
                let text = content_text(&item["content"]);
                if !text.is_empty() {
                    parts.push(text);
                }
            }
            Some("diff") => {
                let mut diff = format!("{}\n", item["path"].as_str().unwrap_or("file"));
                for line in item["oldText"].as_str().unwrap_or_default().lines() {
                    diff.push_str(&format!("-{line}\n"));
                }
                for line in item["newText"].as_str().unwrap_or_default().lines() {
                    diff.push_str(&format!("+{line}\n"));
                }
                parts.push(diff.trim_end().to_owned());
            }
            _ => {}
        }
    }
    if parts.is_empty() {
        match &update["rawOutput"] {
            Value::Null => {}
            Value::String(text) => parts.push(text.clone()),
            other => parts.push(other.to_string()),
        }
    }
    head_chars(&parts.join("\n\n"), MAX_TOOL_RESULT_CHARS)
}

/// Apply one `tool_call` / `tool_call_update` to the turn's tools. Returns the tool when its row
/// should appear (first seen, still running) or settle (`result` set); `None` for intermediate
/// updates and repeats.
pub(super) fn tool_update(tools: &mut Vec<ProviderTool>, update: &Value) -> Option<ProviderTool> {
    let id = update["toolCallId"].as_str().unwrap_or_default();
    let status = update["status"].as_str().unwrap_or_default();
    let index = match tools.iter().position(|tool| tool.id == id) {
        Some(index) => index,
        None => {
            let name = tool_name_for(update).to_owned();
            let arguments = tool_arguments(update, &name);
            tools.push(ProviderTool {
                id: id.to_owned(),
                name,
                summary: tool_title(update),
                arguments,
                result: None,
            });
            let index = tools.len() - 1;
            if !matches!(status, "completed" | "failed") {
                return Some(tools[index].clone());
            }
            index
        }
    };
    let tool = &mut tools[index];
    if tool.result.is_some() || !matches!(status, "completed" | "failed") {
        return None;
    }
    let text = tool_result_text(update);
    let data = (status == "completed" && tool.name == "web_search")
        .then(|| search_evidence_data(update, &text))
        .flatten();
    tool.result = Some(ProviderToolResult {
        text,
        is_error: status == "failed",
        data,
    });
    Some(tool.clone())
}

/// The agent's plan as a short checklist.
pub(super) fn plan(update: &Value) -> String {
    let entries: Vec<String> = update["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let content = entry["content"].as_str()?;
            let mark = match entry["status"].as_str() {
                Some("completed") => "x",
                Some("in_progress") => "~",
                _ => " ",
            };
            Some(format!("[{mark}] {content}"))
        })
        .collect();
    if entries.is_empty() {
        String::new()
    } else {
        format!("\n[agy] plan:\n{}\n", entries.join("\n"))
    }
}

pub(super) fn permission_options(params: &Value) -> Vec<PermissionOption> {
    params["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|option| {
            Some(PermissionOption {
                id: option["optionId"].as_str()?.to_owned(),
                name: option["name"]
                    .as_str()
                    .or_else(|| option["optionId"].as_str())?
                    .to_owned(),
                kind: option["kind"].as_str().unwrap_or_default().to_owned(),
            })
        })
        .collect()
}

pub(super) fn reject_option(options: &[PermissionOption]) -> Option<String> {
    options
        .iter()
        .find(|option| option.kind == "reject_once")
        .or_else(|| {
            options
                .iter()
                .find(|option| option.kind.starts_with("reject"))
        })
        .map(|option| option.id.clone())
}

/// `ask` arguments for one permission request.
pub(super) fn permission_question(params: &Value, options: &[PermissionOption]) -> Value {
    let tool = &params["toolCall"];
    let mut detail = Vec::new();
    if let Some(kind) = tool["kind"].as_str() {
        detail.push(format!("Kind: {kind}"));
    }
    let paths: Vec<&str> = tool["locations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|location| location["path"].as_str())
        .collect();
    if !paths.is_empty() {
        detail.push(format!("Paths: {}", paths.join(", ")));
    }
    for item in tool["content"].as_array().into_iter().flatten() {
        if item["type"] == "diff" {
            detail.push(format!(
                "New content of {}:\n{}",
                item["path"].as_str().unwrap_or("file"),
                item["newText"].as_str().unwrap_or_default()
            ));
        }
    }
    if let Some(input) = tool.get("rawInput").filter(|input| !input.is_null()) {
        detail.push(format!("Input: {input}"));
    }
    let question = format!(
        "Antigravity wants to: {}\n\n{}",
        tool_title(tool),
        head_chars(&detail.join("\n"), MAX_DETAIL_CHARS)
    );
    let recommended = options
        .iter()
        .position(|option| option.kind == "allow_once")
        .unwrap_or(0);
    json!({"questions": [{
        "id": PERMISSION_QUESTION,
        "header": "Antigravity permission",
        "question": question.trim_end(),
        "options": options.iter().map(|option| json!({"label": option.name})).collect::<Vec<_>>(),
        "recommended": recommended,
    }]})
}

/// The option the user chose for parked call `call_id`. `None` when this request does not answer
/// it; an answer without a recognised choice (cancelled, custom text) rejects.
pub(super) fn permission_answer(
    req: &Chat,
    call_id: &str,
    options: &[PermissionOption],
) -> Option<String> {
    let answer = req
        .messages
        .iter()
        .rev()
        .find(|message| role(message) == "tool" && message["tool_call_id"] == call_id)?;
    let text = message_text(&answer["content"]);
    let chosen = text
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .find(|value| value["id"] == PERMISSION_QUESTION)
        .and_then(|value| value["selectedOptions"][0].as_str().map(str::to_owned))
        .and_then(|label| options.iter().find(|option| option.name == label))
        .map(|option| option.id.clone());
    chosen.or_else(|| reject_option(options))
}

/// `id<TAB>label` rows from `agy models`; other lines (progress, errors) are skipped.
pub(super) fn model_rows(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let (id, label) = line.split_once('\t')?;
            let id = id.trim();
            let valid = !id.is_empty()
                && id
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'));
            valid.then(|| (id.to_owned(), label.trim().to_owned()))
        })
        .collect()
}
