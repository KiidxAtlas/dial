//! Model-context projection leaves append-only evidence untouched on disk.
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
mod arguments;
mod duplicates;
pub(in crate::agent) use arguments::{
    DraftProjection, project_arguments, replay_projected_arguments,
};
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
    arguments: HashMap<String, arguments::ProjectedArgument>,
    argument_boundary: u64,
    seen_results: HashSet<String>,
    short_advice: HashMap<String, String>,
    failure_previews: HashMap<String, [u8; 32]>,
    duplicates: HashMap<String, duplicates::Projection>,
}

impl Supersession {
    /// Whether the model still sees this result in full, without any projection placeholder.
    pub fn holds_full(&self, id: &str) -> bool {
        !self.replaced.contains(id)
            && !self.pruned.contains(id)
            && !self.resolved.contains_key(id)
            && !self.failure_previews.contains_key(id)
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
///    Mutations and unresolved errors aren't discarded. New retained command failures may show
///    a diagnostic preview. Resolved read-only failures keep their identity,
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
    let mut anchors: HashSet<_> = messages
        .iter()
        .filter_map(|message| {
            let id = message["tool_call_id"].as_str()?;
            Some(memo.duplicates.get(id)?.anchor.clone())
        })
        .collect();
    anchors.extend(read_reuse_anchors(messages, memo));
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

fn observation_arguments(call: &Value) -> Option<Value> {
    match &call["function"]["arguments"] {
        Value::String(text) => serde_json::from_str(text).ok(),
        value @ Value::Object(_) => Some(value.clone()),
        _ => None,
    }
}

pub(super) fn artifact_reads(arguments: &Value) -> impl Iterator<Item = &str> {
    arguments["path"]
        .as_str()
        .into_iter()
        .chain(
            arguments["paths"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
        .filter_map(|path| {
            let key = path.strip_prefix("artifact://")?;
            // Strip a range selector but keep the scheme.
            Some(
                key.find(':')
                    .map_or(path, |end| &path[.."artifact://".len() + end]),
            )
        })
}

/// LSP shares a tool name for queries and mutations; never classify by name alone.
fn observation_calls(messages: &[Value]) -> HashMap<String, Value> {
    observation_calls_with_recovery(messages, |_, _| {})
}

fn observation_calls_with_recovery<'a>(
    messages: &'a [Value],
    mut recovery: impl FnMut(&'a str, &str),
) -> HashMap<String, Value> {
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
        let Some(arguments) = observation_arguments(call).filter(Value::is_object) else {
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
        if name == "read" {
            let mut retrieves = false;
            for path in artifact_reads(&arguments) {
                retrieves = true;
                recovery(id, path);
            }
            if retrieves {
                continue;
            }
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

/// Collect `tool_call_id`s cited by still-visible `ReadReuse` pointers or `[Read delta]` notes,
/// so neither `supersede_reads` nor `prune` leaves a dangling reference behind.
fn read_reuse_anchors(messages: &[Value], memo: &Supersession) -> HashSet<String> {
    let mut out = HashSet::new();
    for message in messages {
        if message["role"] != "tool" {
            continue;
        }
        let id = result_id(message);
        if !id.is_empty()
            && (memo.duplicates.contains_key(&id)
                || memo.replaced.contains(&id)
                || memo.pruned.contains(&id)
                || memo.resolved.contains_key(&id))
        {
            continue;
        }
        let Some(text) = message["content"].as_str() else {
            continue;
        };
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("[Unchanged read] ")
                && let Some(after) = rest
                    .strip_prefix("Fresh read succeeded; same rows in still-visible tool call ")
                    .or_else(|| rest.strip_prefix("Source SHA-256 revalidated; requested rows are already in visible tool call(s) "))
                && let Some((ids, _)) = after.split_once(". ")
            {
                out.extend(ids.split(", ").filter(|id| !id.is_empty()).map(str::to_owned));
            }
            if let Some(rows) = line
                .strip_prefix("[Rows ")
                .and_then(|s| s.strip_suffix(']'))
                && let Some((_, id)) = rows.split_once(" already visible in ")
                && !id.is_empty()
            {
                out.insert(id.to_owned());
            }
            let Some(mut rest) = line
                .strip_prefix("[Read delta] ")
                .or_else(|| line.strip_prefix("[Read reuse] "))
            else {
                continue;
            };
            while let Some(pos) = rest.find("(call ") {
                let after = &rest[pos + "(call ".len()..];
                let Some(end) = after.find(')') else {
                    break;
                };
                let call_id = &after[..end];
                if !call_id.is_empty() {
                    out.insert(call_id.to_owned());
                }
                rest = &after[end + 1..];
            }
        }
    }
    out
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

/// The one placeholder for a pruned result with a retained artifact. Eligibility, net-savings
/// measurement and the applied text all go through `pruned_form`, so a pointer is never counted
/// toward a batch that would not actually be written.
fn prune_pointer(tool: &str, bytes: usize, artifact: &str) -> String {
    format!(
        "[Older {tool} result omitted to save context ({bytes} bytes). Full output: {artifact}; retrieve with read]"
    )
}

/// Placeholder for a large read-only observation that was kept inline without a saved artifact.
fn prune_rerun_pointer(tool: &str, bytes: usize) -> String {
    format!(
        "[Older {tool} result omitted to save context ({bytes} bytes); re-run {tool} if needed]"
    )
}

/// The message as it would be sent once pruned, or `None` when the result is not prunable at all. Images are
/// removed with the content they accompany, so their cost counts toward the net saving.
fn pruned_form(message: &Value, calls: &HashMap<String, Value>) -> Option<Value> {
    if message["role"] != "tool" || !successful(message) {
        return None;
    }
    let tool = calls.get(&result_id(message))?[0].as_str()?;
    let bytes = message["content"].as_str().map_or(0, str::len);
    let placeholder = match message["dial_evidence"]["artifact"].as_str() {
        Some(artifact) => prune_pointer(tool, bytes, artifact),
        None => prune_rerun_pointer(tool, bytes),
    };
    let mut pruned = message.clone();
    pruned["content"] = json!(placeholder);
    if let Some(object) = pruned.as_object_mut() {
        object.remove("dial_images");
    }
    Some(pruned)
}

// Each distinct term votes once. Keep both ends of long requests, since the
// concrete question often follows pasted context. Never score raw byte lengths
// as word lengths: short identifiers and non-Latin terms are common.
#[derive(Default)]
struct LineQuery(HashMap<String, u64>);

fn query_words(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|word| {
        (2..=64).contains(&word.chars().take(65).count()) && word.chars().any(char::is_alphabetic)
    })
}

impl LineQuery {
    fn new(request: &str) -> Self {
        let mut terms = HashMap::new();
        let mut words = query_words(request);
        for _ in 0..u64::BITS / 2 {
            for word in [words.next(), words.next_back()].into_iter().flatten() {
                let bit = 1u64 << terms.len();
                terms.entry(word.to_lowercase()).or_insert(bit);
            }
        }
        Self(terms)
    }

    fn hits(&self, body: &str) -> u32 {
        query_words(&body.to_lowercase())
            .filter_map(|word| self.0.get(word))
            .fold(0u64, |mask, bit| mask | bit)
            .count_ones()
    }

    fn score(&self, body: &str) -> Option<(u32, std::cmp::Reverse<usize>)> {
        if self.0.len() < 2 || body.len() > 4096 {
            return None;
        }
        let hits = self.hits(body);
        (hits >= 2).then_some((hits, std::cmp::Reverse(body.len())))
    }
}

/// Shadow only: propose one contiguous observation with its neighbours, not
/// disconnected matching lines. Never trade a diagnostic for a lexical hit.
/// The caller records only whether a candidate existed, not its contents.
pub(in crate::agent) fn shadow_preview<'a>(
    request: &str,
    text: &'a str,
    limit: usize,
) -> Option<&'a str> {
    shadow_preview_plan(request, text, limit).map(|(group, _)| group)
}

/// Keep the proposed end budget alongside the group so offline replays measure
/// the same trade as the shadow counter. Neither changes the model's preview.
fn shadow_preview_plan<'a>(request: &str, text: &'a str, limit: usize) -> Option<(&'a str, usize)> {
    use crate::tools::code::diagnostics;
    // Bound extra work independently of artifact size and model window.
    if limit < 1024 || text.len() <= limit || text.len() > 256 * 1024 || request.is_empty() {
        return None;
    }
    let query = LineQuery::new(request);
    if query.0.len() < 2 {
        return None;
    }
    // clip_evidence can pull diagnostics from outside clip_middle's omitted
    // region. Abstain even for diagnostics crossing either clipping boundary.
    if text.lines().any(diagnostics::is_diagnostic) {
        return None;
    }
    let ends = |budget: usize| {
        let head = crate::agent::safety::guard::middle_clip_prefix_len(text, budget);
        let tail = text.ceil_char_boundary(text.len() - (budget - budget / 3));
        (head, tail)
    };
    let (head, tail) = ends(limit);
    let middle = &text[head..tail];
    // Only complete rows. Reserve at most one eighth of the existing model's
    // preview for the group, leaving both ends and the omission notices room.
    let (_, middle) = middle.split_once('\n')?;
    let (middle, _) = middle.rsplit_once('\n')?;
    let budget = (limit / 8).min(2048);
    let mut best = None;
    let mut rows = middle.split_inclusive('\n').peekable();
    let mut offset = 0;
    let mut previous = 0;
    while let Some(row) = rows.next() {
        let end = offset + row.len();
        let group = &middle[previous..end + rows.peek().map_or(0, |next| next.len())];
        if group.len() <= budget
            && let Some(score) = query.score(row)
            && best.is_none_or(|(prior, _)| score > prior)
        {
            best = Some((score, group));
        }
        previous = offset;
        offset = end;
    }
    let (score, group) = best?;
    // Paying for a group by trimming the ends can evict a better match. A
    // partial boundary row counts too: err on the side of keeping the preview.
    if text[..head]
        .lines()
        .chain(text[tail..].lines())
        .any(|line| {
            query
                .score(line)
                .is_some_and(|visible| visible.0 >= score.0)
        })
    {
        return None;
    }
    // Try saving an additional eighth only if both trimmed edges carry no
    // request terms. Otherwise pay just for the group and separators, or
    // abstain. Protect even a single identifier on a partially removed row.
    let expendable = |start: usize, end: usize| {
        let left = text[..start].rfind('\n').map_or(0, |pos| pos + 1);
        let right = text[end..].find('\n').map_or(text.len(), |pos| end + pos);
        text[left..right]
            .lines()
            .all(|row| row.len() <= 4096 && query.hits(row) == 0)
    };
    let remaining = limit - group.len() - 32;
    [remaining - limit / 8, remaining]
        .into_iter()
        .find(|&budget| {
            let (new_head, new_tail) = ends(budget);
            expendable(new_head, head) && expendable(tail, new_tail)
        })
        .map(|budget| (group, budget))
}

/// Compact bounded location summary for the compaction summarizer so folding a large `read`,
/// `grep`, `find` or `glob` preserves exact file paths and line ranges instead of blinding
/// post-compaction turns. Returns `None` for unstructured text (keeping `prune_pointer` exact).
fn summarize_locations(tool: &str, text: &str, query: &LineQuery) -> Option<String> {
    const MAX_ITEMS: usize = 8;
    const MAX_BYTES: usize = 240;
    let mut best = None;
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
                // Only exact match rows with a positive source line, never context rows.
                if clean.len() <= MAX_BYTES
                    && !clean.contains(char::is_control)
                    && let Some((number, body)) = line[raw.len()..]
                        .strip_prefix(':')
                        .and_then(|s| s.split_once(':'))
                    && let Ok(number) = number.parse::<std::num::NonZeroU32>()
                    && let Some(score) = query.score(body)
                    && best.is_none_or(|(prior, _, _)| score > prior)
                {
                    best = Some((score, clean, number));
                }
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
    // Spend unused space only. A hint must never evict a location or replace the archive.
    if let Some((_, path, number)) = best {
        let hint = format!("; query match: {path}:{number}");
        if out.len() + hint.len() <= MAX_BYTES {
            out.push_str(&hint);
        }
    }
    Some(out)
}

fn summarizer_pruned_form(
    message: &Value,
    calls: &HashMap<String, Value>,
    query: &LineQuery,
) -> Option<Value> {
    if message["role"] != "tool" || !successful(message) {
        return None;
    }
    let artifact = message["dial_evidence"]["artifact"].as_str()?;
    let tool = calls.get(&result_id(message))?[0].as_str()?;
    let text = message["content"].as_str().unwrap_or("");
    let bytes = text.len();
    let pointer = match summarize_locations(tool, text, query) {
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
    let mut query = LineQuery::default();
    messages
        .iter()
        .map(|message| {
            if message["role"] == "user" {
                query = LineQuery::new(message["content"].as_str().unwrap_or_default());
            }
            if estimate(message) < PRUNE_MIN_TOKENS {
                return message.clone();
            }
            summarizer_pruned_form(message, &calls, &query)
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
