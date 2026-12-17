//! Model-context projection leaves append-only evidence untouched on disk.
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
mod arguments;
mod duplicates;
pub(in crate::agent) use arguments::project_arguments;
/// Provider-neutral wire estimate, never billed usage. Include structured text, tool calls,
/// native replay and images just as request sizing does; metadata is not model context.
pub(in crate::agent) fn estimate(message: &Value) -> usize {
    usize::try_from(crate::llm::wire::estimate(message)).unwrap_or(usize::MAX)
}

/// Which results were already replaced, by supersession or by pruning. A result is replaced at most once:
/// deciding again every step from a suffix that only ever grows would flip it back and forth, and each flip
/// rewrites the conversation prefix a provider or local server may have cached.
#[derive(Clone, Default)]
pub struct Supersession {
    replaced: HashSet<String>,
    pruned: HashSet<String>,
    resolved: HashMap<String, String>,
    arguments: HashMap<String, Value>,
    argument_boundary: u64,
    seen_results: HashSet<String>,
    duplicates: HashMap<String, duplicates::Projection>,
}

impl Supersession {
    /// Whether the model still sees this result in full, without any projection placeholder.
    pub fn holds_full(&self, id: &str) -> bool {
        !self.replaced.contains(id)
            && !self.pruned.contains(id)
            && !self.resolved.contains_key(id)
            && !self.duplicates.contains_key(id)
    }

    #[cfg(test)]
    pub(in crate::agent) fn mark_replaced(&mut self, id: impl Into<String>) {
        self.replaced.insert(id.into());
    }
}

/// How aggressively `project` may rewrite older messages.
#[derive(Clone, Copy)]
pub struct Policy {
    /// Replace a superseded read only while no more than this many estimated tokens follow it.
    pub warm_tokens: usize,
    /// The context is filling up: superseding and pruning are allowed regardless of what follows.
    pub pressure: bool,
    /// Results inside the newest this-many tokens are never pruned.
    pub protect_tokens: usize,
    /// `[compaction] supersede_reads`: allow replacing older reads of a resource that a later result repeats.
    pub supersede_reads: bool,
    /// `[compaction] drop_useless`: allow pruning observations that no longer carry needed evidence.
    pub drop_useless: bool,
}

#[cfg(test)]
impl Policy {
    fn calm() -> Self {
        Policy {
            warm_tokens: 10_000,
            pressure: false,
            protect_tokens: usize::MAX,
            supersede_reads: true,
            drop_useless: true,
        }
    }
}

#[cfg(test)]
pub(in crate::agent) fn project(messages: &mut [Value], memo: &mut Supersession, policy: &Policy) {
    project_request(messages, memo, policy, false);
}

/// Build the model-facing view of the session without touching the stored evidence:
///  * a user message's persisted `dial_recall` is folded into that same message, ahead of the user's text, so the
///    notes recalled for a turn stay byte-identical on every later request instead of being inserted before the
///    whole conversation;
///  * a successful observation of a resource+range, or an identical read-only call and result, that a later
///    result repeats becomes a short placeholder,
///    but only while the text after it is small (`warm_tokens`) or the context is under `pressure`. Replacing a
///    read buried under a long warm suffix would force that whole suffix to be prefilled again for little saving.
///    Mutations and unresolved errors stay verbatim. Resolved read-only failures keep their identity,
///    outcome and original artifact pointer; placeholders never change once written.
pub(in crate::agent) fn project_request(
    messages: &mut [Value],
    memo: &mut Supersession,
    policy: &Policy,
    fold_repeats: bool,
) {
    duplicates::project_duplicates(messages, memo, fold_repeats);
    let Policy {
        warm_tokens,
        pressure,
        supersede_reads,
        ..
    } = *policy;
    for message in messages.iter_mut() {
        // Reapply frozen duplicate pointers even if efficiency settings or model routing changed.
        if let Some(pointer) = message["tool_call_id"]
            .as_str()
            .and_then(|id| memo.duplicates.get(id))
        {
            message["content"] = json!(pointer.text);
        }
        let Some(recall) = message
            .as_object_mut()
            .and_then(|m| m.remove("dial_recall"))
            .and_then(|v| v.as_str().map(str::to_owned))
        else {
            continue;
        };
        // Reference material leads and the user's own words follow, as long-context guidance
        // recommends; the projection is deterministic, so the folded message stays byte-stable.
        let recall = recall.trim();
        match &mut message["content"] {
            Value::String(text) => *text = format!("{recall}\n\n{text}"),
            Value::Array(parts) => parts.insert(0, json!({"type":"text","text":recall})),
            other => *other = json!(recall),
        }
    }
    // A preserved prefix cannot admit new replacements. Avoid estimating every message,
    // parsing calls and serializing observation bodies when there is also nothing frozen
    // to reapply (duplicate pointers and recall were already handled above).
    if !pressure
        && warm_tokens == 0
        && !supersede_reads
        && memo.replaced.is_empty()
        && memo.pruned.is_empty()
        && memo.resolved.is_empty()
    {
        for message in messages {
            crate::llm::messages::canonicalize(message);
        }
        return;
    }
    // Only exact duplicates of explicitly tagged harness notices are projected.
    let mut reminders = HashSet::new();
    for message in messages.iter_mut().rev() {
        if let Some(kind) = message["dial_reminder"].as_str() {
            let key = (kind.to_owned(), message["content"].to_string());
            const PLACEHOLDER: &str =
                "[Repeated harness notice; identical guidance retained later]";
            if !reminders.insert(key)
                && (pressure || warm_tokens > 0)
                && message["content"]
                    .as_str()
                    .is_some_and(|text| text.len() > PLACEHOLDER.len())
            {
                message["content"] = json!(PLACEHOLDER);
            }
        }
    }
    let mut suffix = vec![0usize; messages.len()];
    let mut running = 0usize;
    for i in (0..messages.len()).rev() {
        suffix[i] = running;
        running = running.saturating_add(estimate(&messages[i]));
    }
    let calls = observation_calls(messages);
    condense_resolved_failures(messages, memo, policy, &suffix, &calls);
    // Keep a visible explanation for every pointer. Pruning its anchor in this same
    // pass would orphan the delta now and expand the cached prefix on the next request.
    let anchors: HashSet<_> = messages
        .iter()
        .filter_map(|message| {
            let id = message["tool_call_id"].as_str()?;
            Some(memo.duplicates.get(id)?.anchor.clone())
        })
        .collect();
    let mut latest: HashSet<String> = HashSet::new();
    let mut stale = vec![false; messages.len()];
    for i in (0..messages.len()).rev() {
        let id = result_id(&messages[i]);
        if memo.duplicates.contains_key(&id) || anchors.contains(&id) {
            continue;
        }
        // Failed or unknown-effect results neither supersede earlier success nor lose diagnostics.
        if !successful(&messages[i]) {
            continue;
        }
        let Some(key) = observation_key(&messages[i], &calls) else {
            continue;
        };
        if !latest.contains(&key) {
            latest.insert(key);
            continue;
        }
        stale[i] = true;
        // A result already dropped for space keeps that one placeholder; rewriting it would change cached text.
        if memo.pruned.contains(&id) {
            continue;
        }
        // Exact successful duplicates lose no unique evidence, even with conservative defaults.
        let exact_duplicate = messages[i]["dial_evidence"]["observation"]
            .as_str()
            .is_none();
        let supersede = memo.replaced.contains(&id)
            || (pressure && exact_duplicate)
            || (supersede_reads && (pressure || suffix[i] <= warm_tokens));
        if !supersede || !messages[i]["dial_evidence"]["artifact"].is_string() {
            continue;
        }
        let artifact = messages[i]["dial_evidence"]["artifact"]
            .as_str()
            .unwrap_or("unavailable");
        let placeholder = format!(
            "[Superseded observation: a newer result for the same resource appears later in this conversation. Original evidence: {artifact}]"
        );
        // A pointer must actually save context. Images may still make a short text result large.
        if !memo.replaced.contains(&id)
            && messages[i]["dial_images"]
                .as_array()
                .is_none_or(Vec::is_empty)
            && messages[i]["content"]
                .as_str()
                .is_none_or(|text| text.len() <= placeholder.len())
        {
            continue;
        }
        if !id.is_empty() {
            memo.replaced.insert(id);
        }
        messages[i]["content"] = json!(placeholder);
        if let Some(object) = messages[i].as_object_mut() {
            object.remove("dial_images");
        }
    }
    prune(messages, memo, &suffix, &stale, policy, &calls, &anchors);
    for message in messages {
        crate::llm::messages::canonicalize(message);
    }
}

/// Net tokens that `project` would free under `policy`, measured by projecting a copy with a fresh memo so the
/// answer matches a real projection. Both sides are canonicalized. Test-only: production has no duplicate projection.
#[cfg(test)]
pub fn reclaimable_tokens(messages: &[Value], memo: &Supersession, policy: &Policy) -> usize {
    let mut before = messages.to_vec();
    for message in &mut before {
        crate::llm::messages::canonicalize(message);
    }
    let mut after = messages.to_vec();
    project(&mut after, &mut memo.clone(), policy);
    let total = |list: &[Value]| list.iter().map(estimate).sum::<usize>();
    total(&before).saturating_sub(total(&after))
}

/// Tools whose results are observations of the project, not changes to it, and whose full text is retrievable from
/// an artifact. Mutation results, todo and memory updates, and artifact:// reads themselves are never dropped. Bounded
/// read-only investigation tools (data, documents, media, traces, timelines) are observations too: their text is
/// retained like any other result, so under pressure an old one is as recoverable as a `read`. Tools that also
/// record state (`workbench correct`, `evidence`, `research`, `investigate`) are deliberately absent.
const OBSERVATIONS: &[&str] = &[
    "read",
    "grep",
    "glob",
    "find",
    "lsp",
    "ast_search",
    "dep_source",
    "web_fetch",
    "web_search",
    "data",
    "database",
    "document",
    "network_inspect",
    "runtime_inspect",
    "audio",
    "visual",
    "video",
    "inspect",
];
/// A result smaller than this is not worth a placeholder and a retrieval round trip.
const PRUNE_MIN_TOKENS: usize = 1_000;
/// New prunes are applied together only once the net tokens they remove, pointers included, reach this much.
/// Context keeps growing under pressure, so pruning each result the moment it crossed the protected tail rewrote
/// the cached prefix on nearly every step; batching pays that cache break once per batch.
const PRUNE_BATCH_MIN_TOKENS: usize = 8_000;

fn result_id(message: &Value) -> String {
    message["tool_call_id"]
        .as_str()
        .or_else(|| message["dial_evidence"]["artifact"].as_str())
        .unwrap_or("")
        .to_owned()
}

/// Old sessions may lack execution metadata. Explicit failures and uncertain effects always win.
fn successful(message: &Value) -> bool {
    message["role"] == "tool"
        && message["dial_evidence"]["is_error"] != true
        && message["is_error"] != true
        && message["dial_effects"] != "unknown"
        && message["dial_execution"]["effects"] != "unknown"
        && message["dial_execution_status"]
            .as_str()
            .is_none_or(|status| status == "ok")
        && message["dial_execution"]["status"]
            .as_str()
            .is_none_or(|status| status == "ok")
}

/// LSP shares a tool name for queries and mutations; never classify by name alone.
fn observation_calls(messages: &[Value]) -> HashMap<String, Value> {
    let mut calls = HashMap::new();
    for call in messages
        .iter()
        .flat_map(|message| message["tool_calls"].as_array().into_iter().flatten())
    {
        let (Some(id), Some(name)) = (call["id"].as_str(), call["function"]["name"].as_str())
        else {
            continue;
        };
        if !OBSERVATIONS.contains(&name) {
            continue;
        }
        let arguments = match &call["function"]["arguments"] {
            Value::String(text) => serde_json::from_str::<Value>(text).ok(),
            value @ Value::Object(_) => Some(value.clone()),
            _ => None,
        };
        let Some(arguments) = arguments.filter(Value::is_object) else {
            continue;
        };
        if name == "lsp"
            && !matches!(
                arguments["action"].as_str(),
                Some(
                    "definition"
                        | "references"
                        | "hover"
                        | "implementation"
                        | "type_definition"
                        | "document_symbols"
                        | "workspace_symbols"
                        | "diagnostics"
                        | "rename_preview"
                        | "code_actions"
                        | "code_action_resolve"
                        | "status"
                        | "capabilities"
                )
            )
        {
            continue;
        }
        // An artifact:// read is the retrieval of already-archived evidence; pruning it would only point back
        // at the archive the model just asked to see.
        if name == "read"
            && arguments["path"]
                .as_str()
                .into_iter()
                .chain(
                    arguments["paths"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str),
                )
                .any(|path| path.starts_with("artifact://"))
        {
            continue;
        }
        calls.insert(id.to_owned(), json!([name, arguments]));
    }
    calls
}

fn observation_key(message: &Value, calls: &HashMap<String, Value>) -> Option<String> {
    if let Some(key) = message["dial_evidence"]["observation"].as_str() {
        return Some(json!(["resource", key]).to_string());
    }
    // Untagged results need positive success evidence, a retained original and an exact payload match.
    // Do not guess equivalence from search terms, mutable paths or a hash collision.
    if message["dial_evidence"]["is_error"] != false
        || !message["dial_evidence"]["artifact"].is_string()
        || message.get("dial_images").is_some()
        || message.get("dial_provider_content").is_some()
        || estimate(message) < PRUNE_MIN_TOKENS
    {
        return None;
    }
    let call = calls.get(message["tool_call_id"].as_str()?)?;
    Some(json!(["exact", call, message["content"].as_str()?]).to_string())
}

/// Only exact read-only retries establish resolution here. A later arbitrary pass, shell output,
/// observation key, worker claim or unknown-effect result cannot discharge a diagnostic.
fn condense_resolved_failures(
    messages: &mut [Value],
    memo: &mut Supersession,
    policy: &Policy,
    suffix: &[usize],
    calls: &HashMap<String, Value>,
) {
    let mut successes: HashMap<String, String> = HashMap::new();
    for i in (0..messages.len()).rev() {
        let id = result_id(&messages[i]);
        let Some(call) = calls.get(&id) else { continue };
        let key = call.to_string();
        let explicit_success = messages[i]["dial_execution_status"] == "ok"
            || messages[i]["dial_execution"]["status"] == "ok";
        let known_effects = |message: &Value| {
            ["none", "known"].iter().any(|effect| {
                message["dial_effects"] == *effect
                    || message["dial_execution"]["effects"] == *effect
            })
        };
        if successful(&messages[i])
            && messages[i]["dial_evidence"]["is_error"] == false
            && explicit_success
            && known_effects(&messages[i])
        {
            successes.insert(key, id);
            continue;
        }
        let message = &mut messages[i];
        if message["role"] != "tool"
            || message["dial_evidence"]["is_error"] != true
            || !known_effects(message)
            || message["dial_effects"] == "unknown"
            || message["dial_execution"]["effects"] == "unknown"
            || message.get("dial_images").is_some()
            || message.get("dial_provider_content").is_some()
        {
            continue;
        }
        let Some(artifact) = message["dial_evidence"]["artifact"].as_str() else {
            continue;
        };
        let placeholder = memo.resolved.get(&id).cloned().or_else(|| {
            if !policy.drop_useless
                || !(policy.pressure || suffix[i] <= policy.warm_tokens)
                || suffix[i] <= policy.protect_tokens
            {
                return None;
            }
            let success = successes.get(&key)?;
            Some(format!("[Historical failed read-only attempt {id}; exact retry succeeded in tool result {success}. This does not verify other work. Original diagnostic: {artifact}; retrieve with read]"))
        });
        let Some(placeholder) = placeholder else {
            continue;
        };
        if !memo.resolved.contains_key(&id)
            && message["content"]
                .as_str()
                .is_none_or(|text| text.len() <= placeholder.len())
        {
            continue;
        }
        memo.resolved.insert(id, placeholder.clone());
        message["content"] = json!(placeholder);
    }
}

/// Under context pressure, replace old large observation results with a pointer to their full text. A result is
/// pruned only when its pointer is strictly smaller, and only once the net tokens of all candidates clear
/// `PRUNE_BATCH_MIN_TOKENS`, so the cached prefix is rewritten once per batch and never grows.
fn prune(
    messages: &mut [Value],
    memo: &mut Supersession,
    suffix: &[usize],
    stale: &[bool],
    policy: &Policy,
    calls: &HashMap<String, Value>,
    anchors: &HashSet<String>,
) {
    let Policy {
        pressure,
        protect_tokens,
        drop_useless,
        ..
    } = *policy;
    let fresh = |i: usize, message: &Value| {
        pressure
            && estimate(message) >= PRUNE_MIN_TOKENS
            && suffix[i] > protect_tokens
            && !anchors.contains(&result_id(message))
    };
    // Gross size is not savings: only the reduction from the real replacement counts toward the batch.
    let batch: usize = messages
        .iter()
        .enumerate()
        .filter(|(i, message)| {
            (drop_useless || stale[*i])
                && !memo.duplicates.contains_key(&result_id(message))
                && !memo.pruned.contains(&result_id(message))
                && fresh(*i, message)
        })
        .filter_map(|(_, message)| {
            let pruned = pruned_form(message, calls)?;
            Some(estimate(message).saturating_sub(estimate(&pruned)))
        })
        .sum();
    let prune_new = batch >= PRUNE_BATCH_MIN_TOKENS;
    for i in 0..messages.len() {
        let id = result_id(&messages[i]);
        if memo.duplicates.contains_key(&id) {
            continue;
        }
        let already = memo.pruned.contains(&id);
        // Only candidates are measured; the gross history is never copied for every step.
        if !already && !(prune_new && fresh(i, &messages[i]) && (drop_useless || stale[i])) {
            continue;
        }
        let Some(pruned) = pruned_form(&messages[i], calls) else {
            continue;
        };
        // A new prune must shrink the request, images included. A result already pruned keeps its placeholder.
        if !already && estimate(&messages[i]) <= estimate(&pruned) {
            continue;
        }
        if !id.is_empty() {
            memo.pruned.insert(id);
        }
        messages[i] = pruned;
    }
}

/// The one placeholder for a pruned result. Eligibility, net-savings measurement and the applied text all go
/// through `pruned_form`, so a pointer is never counted toward a batch that would not actually be written.
fn prune_pointer(tool: &str, bytes: usize, artifact: &str) -> String {
    format!(
        "[Older {tool} result omitted to save context ({bytes} bytes). Full output: {artifact}; retrieve with read]"
    )
}

/// The message as it would be sent once pruned, or `None` when the result is not prunable at all. Images are
/// removed with the content they accompany, so their cost counts toward the net saving.
fn pruned_form(message: &Value, calls: &HashMap<String, Value>) -> Option<Value> {
    if message["role"] != "tool" || !successful(message) {
        return None;
    }
    let artifact = message["dial_evidence"]["artifact"].as_str()?;
    let tool = calls.get(&result_id(message))?[0].as_str()?;
    let bytes = message["content"].as_str().map_or(0, str::len);
    let mut pruned = message.clone();
    pruned["content"] = json!(prune_pointer(tool, bytes, artifact));
    if let Some(object) = pruned.as_object_mut() {
        object.remove("dial_images");
    }
    Some(pruned)
}

/// Compact bounded location summary for the compaction summarizer so folding a large `read`,
/// `grep`, `find` or `glob` preserves exact file paths and line ranges instead of blinding
/// post-compaction turns. Returns `None` for unstructured text (keeping `prune_pointer` exact).
fn summarize_locations(tool: &str, text: &str) -> Option<String> {
    const MAX_ITEMS: usize = 8;
    const MAX_BYTES: usize = 240;
    let mut items: Vec<String> = Vec::new();
    let mut overflow = 0usize;
    match tool {
        "read" => {
            let mut current_path: Option<String> = None;
            let mut first_line: Option<u32> = None;
            let mut last_line: Option<u32> = None;
            let flush = |items: &mut Vec<String>,
                         overflow: &mut usize,
                         path: &mut Option<String>,
                         first: &mut Option<u32>,
                         last: &mut Option<u32>| {
                if let Some(p) = path.take() {
                    let entry = match (first.take(), last.take()) {
                        (Some(a), Some(b)) if a == b => format!("{p}:{a}"),
                        (Some(a), Some(b)) => format!("{p}:{a}-{b}"),
                        _ => p,
                    };
                    if items.len() < MAX_ITEMS {
                        items.push(entry);
                    } else {
                        *overflow += 1;
                    }
                }
            };
            for line in text.lines() {
                if let Some(inner) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
                    && let Some((path, tag)) = inner.rsplit_once('#')
                    && !path.is_empty()
                    && tag.len() == 4
                    && tag.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    flush(
                        &mut items,
                        &mut overflow,
                        &mut current_path,
                        &mut first_line,
                        &mut last_line,
                    );
                    let decoded = if path.starts_with('"') {
                        serde_json::from_str::<String>(path).unwrap_or_else(|_| path.to_owned())
                    } else {
                        path.to_owned()
                    };
                    current_path = Some(decoded);
                    continue;
                }
                if current_path.is_some()
                    && let Some((num, _)) = line.split_once(':')
                    && !num.is_empty()
                    && let Ok(n) = num.parse::<u32>()
                    && n > 0
                {
                    first_line.get_or_insert(n);
                    last_line = Some(n);
                }
            }
            flush(
                &mut items,
                &mut overflow,
                &mut current_path,
                &mut first_line,
                &mut last_line,
            );
        }
        "grep" | "find" => {
            let mut counts: Vec<(String, usize)> = Vec::new();
            let mut index: HashMap<String, usize> = HashMap::new();
            for line in text.lines() {
                if line.starts_with('[') {
                    continue;
                }
                let found = line.char_indices().find_map(|(i, c)| {
                    if !matches!(c, ':' | '-') || i == 0 {
                        return None;
                    }
                    let rest = &line[i + 1..];
                    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                    if digits == 0 || !rest[digits..].starts_with([':', '-']) {
                        return None;
                    }
                    Some(&line[..i])
                });
                let Some(raw) = found else {
                    continue;
                };
                let clean = raw
                    .strip_prefix("@f")
                    .and_then(|rest| rest.split_once('('))
                    .and_then(|(_, inner)| inner.strip_suffix(')'))
                    .unwrap_or(raw);
                if let Some(&pos) = index.get(clean) {
                    counts[pos].1 += 1;
                } else if counts.len() < MAX_ITEMS {
                    index.insert(clean.to_owned(), counts.len());
                    counts.push((clean.to_owned(), 1));
                } else {
                    overflow += 1;
                }
            }
            items = counts
                .into_iter()
                .map(|(path, count)| format!("{path} ({count})"))
                .collect();
        }
        "glob" => {
            let mut total = 0usize;
            for line in text.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('[') {
                    continue;
                }
                // Skip synthetic single-line blobs without path separators or extensions.
                if !trimmed.contains('/') && !trimmed.contains('.') {
                    continue;
                }
                total += 1;
                if items.len() < 6 {
                    items.push(trimmed.to_owned());
                }
            }
            overflow = total.saturating_sub(items.len());
        }
        _ => return None,
    }
    if items.is_empty() {
        return None;
    }
    let mut out = String::new();
    for (idx, item) in items.iter().enumerate() {
        let sep = if idx == 0 { "" } else { ", " };
        if !out.is_empty() && out.len() + sep.len() + item.len() > MAX_BYTES {
            overflow += items.len() - idx;
            break;
        }
        out.push_str(sep);
        out.push_str(item);
    }
    if out.is_empty() {
        return None;
    }
    if overflow > 0 {
        out.push_str(&format!(" (+{overflow} more)"));
    }
    Some(out)
}

fn summarizer_pruned_form(message: &Value, calls: &HashMap<String, Value>) -> Option<Value> {
    if message["role"] != "tool" || !successful(message) {
        return None;
    }
    let artifact = message["dial_evidence"]["artifact"].as_str()?;
    let tool = calls.get(&result_id(message))?[0].as_str()?;
    let text = message["content"].as_str().unwrap_or("");
    let bytes = text.len();
    let pointer = match summarize_locations(tool, text) {
        Some(locations) => format!(
            "[Older {tool} result omitted to save context ({bytes} bytes). Locations: {locations}. Full output: {artifact}; retrieve with read]"
        ),
        None => prune_pointer(tool, bytes, artifact),
    };
    let mut pruned = message.clone();
    pruned["content"] = json!(pointer);
    if let Some(object) = pruned.as_object_mut() {
        object.remove("dial_images");
    }
    Some(pruned)
}

/// The history a summarizer reads before it folds older turns. Every eligible old observation takes a
/// compact pointer (preserving file/range locations when present), because the fold replaces that
/// turn with a summary and the full output stays retrievable from its artifact. The rule is stateless:
/// the same history always yields the same summarizer input, and results below `PRUNE_MIN_TOKENS` or
/// without an artifact are kept.
pub(in crate::agent) fn summarizer_view(messages: &[Value]) -> Vec<Value> {
    let calls = observation_calls(messages);
    messages
        .iter()
        .map(|message| {
            if estimate(message) < PRUNE_MIN_TOKENS {
                return message.clone();
            }
            summarizer_pruned_form(message, &calls)
                .filter(|pruned| estimate(pruned) < estimate(message))
                .unwrap_or_else(|| message.clone())
        })
        .collect()
}
pub fn working_schema() -> Value {
    super::working_state::schema()
}
#[cfg(test)]
mod tests;

#[cfg(test)]
mod reminder_tests;

#[cfg(test)]
mod resolved_tests;
