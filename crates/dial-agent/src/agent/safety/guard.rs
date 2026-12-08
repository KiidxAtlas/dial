//! Loop-level safeguards that keep a weak or confused model productive: how tool results enter
//! the conversation, what to do when a generation runs out of output tokens, and noticing a model
//! that repeats a failing call.

use crate::llm::{Reply, ToolCall};

/// Argument identity for one tool call. This is the only normalizer: duplicate detection, result
/// matching and execution-side identity all read through it.
pub(in crate::agent) fn normalized_arguments(call: &ToolCall) -> serde_json::Value {
    normalize_arguments(&call.name, &call.arguments)
}

/// Removes only top-level harness metadata: presentation keys (`i`, `__intent`, legacy `_intent`)
/// and, for bash, the waiting timeout. Nested fields are application payload and are never
/// removed, so `{"filter":{"i":1}}` and `{"filter":{"i":2}}` remain distinct calls.
fn normalize_arguments(name: &str, arguments: &serde_json::Value) -> serde_json::Value {
    let mut args = arguments.clone();
    if let Some(object) = args.as_object_mut() {
        object.remove("i");
        object.remove("__intent");
        object.remove("_intent");
        if name == "bash" {
            object.remove("timeout");
            if let Some(command) = object.get("command").and_then(|v| v.as_str())
                // Expansions and escapes depend on quoting; keep them exact.
                // This fingerprint never changes the executed command.
                && !command.contains(['*', '?', '[', ']', '~', '#', '!', '\\', '$', '`'])
                && let Some(words) = crate::agent::safety::approval::shell_words(command)
            {
                object.insert("command".into(), serde_json::json!(words));
            }
        }
    }
    args
}

/// A tool call repeated with identical arguments across consecutive assistant turns.
/// Stateless: the streak is recounted from the request's own history each
/// turn, so nothing persists across sessions and a redirect never has to be stored.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::agent) struct RepeatedToolCall {
    pub tool_name: String,
    pub count: usize,
    pub result_id: Option<String>,
    /// Identity of the streak's call set. A reply whose calls produce the same key repeats it.
    key: String,
    /// One entry per call of the streak's newest turn, each paired with the newest result in the
    /// streak that came from running it (see [`executed_result`]).
    earlier: Vec<EarlierCall>,
}

/// The answer to one repeated call: the text shown to the model and the earlier call it names.
/// The controller records that reference in history as a typed `duplicate` origin.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::agent) struct DuplicateAnswer {
    pub text: String,
    pub call_id: String,
}

#[derive(Debug, PartialEq, Eq)]
struct EarlierCall {
    name: String,
    arguments: serde_json::Value,
    /// The executed call whose result is referenced. Without one, the repeat cannot be withheld.
    id: Option<String>,
}

/// Sorted canonical `[name, arguments]` pairs: the identity of one assistant turn's call set.
fn call_key(calls: &[(String, String, serde_json::Value)]) -> String {
    let mut parts: Vec<String> = calls
        .iter()
        .map(|(_, name, args)| {
            serde_json::json!([name, identity_arguments(name, args)]).to_string()
        })
        .collect();
    parts.sort();
    serde_json::to_string(&parts).unwrap_or_default()
}

/// Whether a tool message recorded no execution (a duplicate answer, retry-barrier refusal or
/// skip). New records carry `dial_result_origin` (null when the call ran), and that typed value
/// alone decides. Records without the key predate it and fall back to the prose leads. Quoting an
/// unexecuted result as "the earlier result" nests references and truncates the real diagnostic.
fn unexecuted_message(message: &serde_json::Value) -> bool {
    match message.get("dial_result_origin") {
        Some(origin) => !origin.is_null(),
        None => message["content"]
            .as_str()
            .is_some_and(unexecuted_reference_prose),
    }
}

/// Legacy-only: recognizes the leads of records written before `dial_result_origin`.
fn unexecuted_reference_prose(text: &str) -> bool {
    text.starts_with(crate::agent::prompts::recovery::DUPLICATE_RESULT_LEAD)
        || text
            .strip_prefix("invalid tool call: ")
            .unwrap_or(text)
            .starts_with(crate::agent::run::engine::RETRY_BARRIER_LEAD)
}

/// The newest executed result ID for this call in the streak. `turns` is newest first.
fn executed_result(
    messages: &[serde_json::Value],
    turns: &[Vec<(String, String, serde_json::Value)>],
    name: &str,
    canonical: &serde_json::Value,
) -> Option<String> {
    for turn in turns {
        let Some((id, _, _)) = turn.iter().find(|(_, other, args)| {
            other == name && identity_arguments(other, args) == *canonical
        }) else {
            continue;
        };
        let answer = result_message(messages, id);
        let resolved = match answer.and_then(typed_duplicate_target) {
            Some(target) => referenced_result(messages, target, name, canonical),
            None => answer
                .filter(|message| !unexecuted_message(message))
                .map(|_| id.clone()),
        };
        if let Some(executed) = resolved {
            return Some(executed);
        }
    }
    None
}

/// The call a typed duplicate answer names, when it is a `duplicate` origin.
fn typed_duplicate_target(message: &serde_json::Value) -> Option<&str> {
    let origin = message.get("dial_result_origin")?;
    (origin["kind"].as_str() == Some("duplicate"))
        .then(|| origin["call_id"].as_str())
        .flatten()
}

/// Follows a duplicate's reference to the executed result it names. Refused (`None`) unless the
/// target answer exists in `messages`, its call has the same tool name and canonical arguments as
/// the repeated call, and that answer itself executed. A missing, mismatched or unexecuted target is
/// never treated as an execution. The target may lie outside the current streak.
fn referenced_result(
    messages: &[serde_json::Value],
    target: &str,
    name: &str,
    canonical: &serde_json::Value,
) -> Option<String> {
    let (target_name, target_arguments) = call_signature(messages, target)?;
    if target_name != name || target_arguments != *canonical {
        return None;
    }
    let answer = result_message(messages, target)?;
    if unexecuted_message(answer) {
        return None;
    }
    Some(target.to_owned())
}

/// Tool name and canonical arguments of the newest assistant call with `id`.
fn call_signature(messages: &[serde_json::Value], id: &str) -> Option<(String, serde_json::Value)> {
    messages
        .iter()
        .rev()
        .filter(|message| message["role"].as_str() == Some("assistant"))
        .filter_map(|message| message["tool_calls"].as_array())
        .find_map(|calls| {
            calls
                .iter()
                .find(|call| call["id"].as_str() == Some(id))
                .map(|call| {
                    let name = call["function"]["name"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let arguments = identity_arguments(&name, &call_arguments(&call["function"]));
                    (name, arguments)
                })
        })
}

/// The newest tool message that answers `id`.
fn result_message<'a>(
    messages: &'a [serde_json::Value],
    id: &str,
) -> Option<&'a serde_json::Value> {
    messages.iter().rev().find(|message| {
        message["role"].as_str() == Some("tool") && message["tool_call_id"].as_str() == Some(id)
    })
}

/// Canonical identity of a call's arguments: the top-level normalizer, then object keys sorted at
/// every depth so key order never changes identity. Sorting never removes a field.
fn identity_arguments(name: &str, arguments: &serde_json::Value) -> serde_json::Value {
    sorted_keys(&normalize_arguments(name, arguments))
}

fn sorted_keys(value: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::Array(items) => Value::Array(items.iter().map(sorted_keys).collect()),
        Value::Object(map) => {
            let sorted: std::collections::BTreeMap<&String, &Value> = map.iter().collect();
            sorted
                .into_iter()
                .map(|(key, value)| (key.clone(), sorted_keys(value)))
                .collect::<serde_json::Map<String, Value>>()
                .into()
        }
        other => other.clone(),
    }
}

fn call_arguments(function: &serde_json::Value) -> serde_json::Value {
    match function["arguments"].as_str() {
        Some(raw) => {
            serde_json::from_str(raw).unwrap_or_else(|_| serde_json::Value::String(raw.to_owned()))
        }
        None => function["arguments"].clone(),
    }
}

impl RepeatedToolCall {
    /// Walks assistant turns from the newest backwards. A turn with no calls, or one whose calls are
    /// all exempt, ends the streak. Identical canonical call sets extend it; the first difference ends it.
    pub(in crate::agent) fn detect(
        messages: &[serde_json::Value],
        threshold: usize,
        exempt: &[&str],
    ) -> Option<Self> {
        let mut streak_key: Option<String> = None;
        let mut turns: Vec<Vec<(String, String, serde_json::Value)>> = Vec::new();
        for message in messages.iter().rev() {
            if message["role"].as_str() != Some("assistant") {
                continue;
            }
            let Some(calls) = message["tool_calls"]
                .as_array()
                .filter(|calls| !calls.is_empty())
            else {
                break;
            };
            let parsed = parsed_calls(calls);
            if parsed
                .iter()
                .all(|(_, name, _)| exempt.contains(&name.as_str()))
            {
                break;
            }
            let key = call_key(&parsed);
            match &streak_key {
                Some(existing) if *existing != key => break,
                Some(_) => {}
                None => streak_key = Some(key),
            }
            turns.push(parsed);
        }
        let count = turns.len();
        if count < threshold || count == 0 {
            return None;
        }
        let newest = &turns[0];
        let earlier: Vec<EarlierCall> = newest
            .iter()
            .map(|(_, name, args)| {
                let arguments = identity_arguments(name, args);
                let id = executed_result(messages, &turns, name, &arguments);
                EarlierCall {
                    name: name.clone(),
                    arguments,
                    id,
                }
            })
            .collect();
        let lead = earlier
            .iter()
            .find(|call| !exempt.contains(&call.name.as_str()))
            .unwrap_or(&earlier[0]);
        Some(Self {
            tool_name: lead.name.clone(),
            count,
            result_id: lead.id.clone(),
            key: streak_key.unwrap_or_default(),
            earlier,
        })
    }

    /// When the reply's calls repeat this streak exactly (same call set, every call well formed),
    /// returns one synthetic result per call, in order. Each names the earlier identical call and
    /// its result, so the repeat is answered without running again. `None` lets the calls run.
    pub(in crate::agent) fn short_circuit(
        &self,
        calls: &[ToolCall],
    ) -> Option<Vec<DuplicateAnswer>> {
        if calls.is_empty() || calls.iter().any(|call| call.malformed_arguments) {
            return None;
        }
        let parsed: Vec<(String, String, serde_json::Value)> = calls
            .iter()
            .map(|call| (call.id.clone(), call.name.clone(), call.arguments.clone()))
            .collect();
        if call_key(&parsed) != self.key {
            return None;
        }
        let mut unmatched: Vec<&EarlierCall> = self.earlier.iter().collect();
        parsed
            .iter()
            .map(|(_, name, args)| {
                let canonical = identity_arguments(name, args);
                let at = unmatched
                    .iter()
                    .position(|earlier| earlier.name == *name && earlier.arguments == canonical)?;
                let earlier = unmatched.remove(at);
                // No recoverable executed result: refuse the whole short circuit so the call runs.
                let id = earlier.id.as_ref()?;
                Some(DuplicateAnswer {
                    text: crate::agent::prompts::recovery::duplicate_call_result(name, id),
                    call_id: id.clone(),
                })
            })
            .collect()
    }
}

/// `(id, name, arguments)` for each call of one assistant message.
fn parsed_calls(calls: &[serde_json::Value]) -> Vec<(String, String, serde_json::Value)> {
    calls
        .iter()
        .map(|call| {
            let name = call["function"]["name"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let id = call["id"].as_str().unwrap_or_default().to_owned();
            (id, name, call_arguments(&call["function"]))
        })
        .collect()
}

/// The newest assistant turns cycling through the same short sequence of call sets
/// (A, B, A, B, ...). [`RepeatedToolCall`] sees only identical consecutive turns, so a model
/// alternating between two or three calls escapes it. Advisory only: nothing is refused.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::agent) struct CallCycle {
    pub period: usize,
    pub turns: usize,
    /// Tool names of one cycle, newest turn first.
    pub tools: Vec<String>,
}

impl CallCycle {
    /// Full cycles required before the pattern is reported.
    const MIN_CYCLES: usize = 3;
    /// Longest cycle looked for; longer ones are rarely loops and often legitimate work.
    const MAX_PERIOD: usize = 3;

    /// Walks assistant turns from the newest backwards, as [`RepeatedToolCall::detect`] does: a
    /// turn with no calls, or with only exempt calls, ends the window.
    pub(in crate::agent) fn detect(
        messages: &[serde_json::Value],
        exempt: &[&str],
    ) -> Option<Self> {
        let window = Self::MAX_PERIOD * Self::MIN_CYCLES;
        let mut turns: Vec<(String, Vec<String>)> = Vec::new();
        for message in messages.iter().rev() {
            if turns.len() == window {
                break;
            }
            if message["role"].as_str() != Some("assistant") {
                continue;
            }
            let Some(calls) = message["tool_calls"]
                .as_array()
                .filter(|calls| !calls.is_empty())
            else {
                break;
            };
            let parsed = parsed_calls(calls);
            if parsed
                .iter()
                .all(|(_, name, _)| exempt.contains(&name.as_str()))
            {
                break;
            }
            let names = parsed.iter().map(|(_, name, _)| name.clone()).collect();
            turns.push((call_key(&parsed), names));
        }
        (2..=Self::MAX_PERIOD).find_map(|period| {
            let span = period * Self::MIN_CYCLES;
            let recent = turns.get(..span)?;
            let cycles = (period..span).all(|i| recent[i].0 == recent[i - period].0);
            // Identical turns are a period-one repeat, owned by `RepeatedToolCall`.
            let varied = recent[..period].iter().any(|(key, _)| *key != recent[0].0);
            (cycles && varied).then(|| Self {
                period,
                turns: span,
                tools: recent[..period]
                    .iter()
                    .map(|(_, names)| names.join("+"))
                    .collect(),
            })
        })
    }

    pub(in crate::agent) fn guidance(&self) -> String {
        format!(
            "<dial-notice kind=\"tool_call_cycle\">\n{} rounds cycled through {} identical call sets ({}). Use the results, choose a different justified step, or answer with limits.\n</dial-notice>",
            self.turns,
            self.period,
            self.tools.join(" → ")
        )
    }
}

/// One identical call returning an identical result, recurring among otherwise varied turns
/// (A, B, A, C, A, D, ...). [`RepeatedToolCall`] sees only consecutive repeats and [`CallCycle`]
/// only strict short periods, so an irregular revisit escapes both. The full result is part of
/// the identity: rerunning a check whose output changed after an edit is progress, not a loop.
/// Advisory only: nothing is refused.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::agent) struct RecurringCall {
    pub tool_name: String,
    pub count: usize,
    pub turns: usize,
    result_id: String,
}

impl RecurringCall {
    /// Newest call-bearing turns examined.
    const WINDOW: usize = 10;
    /// Occurrences within the window that make a recurrence.
    const MIN_REPEATS: usize = 6;

    /// Walks assistant turns from the newest backwards, as [`RepeatedToolCall::detect`] does: a
    /// turn with no calls, or with only exempt calls, ends the window. A call counts once per turn.
    pub(in crate::agent) fn detect(
        messages: &[serde_json::Value],
        exempt: &[&str],
    ) -> Option<Self> {
        let mut turns = 0;
        // Borrow result bodies: do not copy large outputs or rescan history for every call.
        let mut results = std::collections::HashMap::new();
        let mut counts: Vec<(String, &serde_json::Value, String, String, usize)> = Vec::new();
        for message in messages.iter().rev() {
            if turns == Self::WINDOW {
                break;
            }
            if message["role"] == "user" && message["dial_transient"] != true {
                break;
            }
            if message["role"] == "tool" {
                if let (Some(id), Some(content)) =
                    (message["tool_call_id"].as_str(), message.get("content"))
                    && !content.is_null()
                    && !unexecuted_message(message)
                {
                    results.entry(id).or_insert(content);
                }
                continue;
            }
            if message["role"].as_str() != Some("assistant") {
                continue;
            }
            let Some(calls) = message["tool_calls"]
                .as_array()
                .filter(|calls| !calls.is_empty())
            else {
                break;
            };
            let parsed = parsed_calls(calls);
            if parsed
                .iter()
                .all(|(_, name, _)| exempt.contains(&name.as_str()))
            {
                break;
            }
            turns += 1;
            let mut seen: Vec<String> = Vec::new();
            for (id, name, args) in &parsed {
                if exempt.contains(&name.as_str()) {
                    continue;
                }
                let Some(&result) = results.get(id.as_str()) else {
                    continue;
                };
                let arguments = identity_arguments(name, args);
                let key = serde_json::json!([name, arguments]).to_string();
                if seen.contains(&key) {
                    continue;
                }
                match counts
                    .iter_mut()
                    .find(|entry| entry.0 == key && entry.1 == result)
                {
                    Some(entry) => entry.4 += 1,
                    None => counts.push((key.clone(), result, name.clone(), id.clone(), 1)),
                }
                seen.push(key);
            }
        }
        counts
            .into_iter()
            .filter(|entry| entry.4 >= Self::MIN_REPEATS)
            .max_by_key(|entry| entry.4)
            .map(|(_, _, tool_name, result_id, count)| Self {
                tool_name,
                count,
                turns,
                result_id,
            })
    }

    pub(in crate::agent) fn guidance(&self) -> String {
        format!(
            "<dial-notice kind=\"recurring_tool_call\">\n`{}` returned the same result for an identical call {} times in {} rounds. {} Use it, change approach, or answer with limits.\n</dial-notice>",
            crate::agent::prompts::recovery::quoted(&self.tool_name),
            self.count,
            self.turns,
            crate::agent::prompts::recovery::prior_result(Some(&self.result_id)),
        )
    }

    pub(in crate::agent) fn event(&self) -> String {
        format!(
            "Tool call `{}` recurred {}x with the same result; redirecting the model",
            self.tool_name, self.count
        )
    }
}

#[cfg(test)]
mod repeated_tool_call_tests;

/// Repeated narration can disguise a loop even when the model varies its calls.
/// This is feedback, not a stop condition: repeated wording alone does not prove
/// the tools failed to make progress. Result/failure guards enforce those stops.
#[derive(Default)]
pub(in crate::agent) struct NarrationGuard {
    seen: std::collections::VecDeque<(u64, u32)>,
    promises: std::collections::HashMap<&'static str, u32>,
}

impl NarrationGuard {
    pub fn observe(&mut self, reply: &Reply) -> Option<String> {
        let lower = reply
            .text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        let promise = ["i'll", "i will", "next", "now", "going to"]
            .iter()
            .any(|marker| {
                lower.starts_with(&format!("{marker} ")) || lower.contains(&format!(" {marker} "))
            });
        if promise && !reply.tool_calls.is_empty() {
            let words: Vec<_> = lower.split(|c: char| !c.is_alphabetic()).collect();
            let category = if ["verify", "verification", "check", "test"]
                .iter()
                .any(|word| words.contains(word))
            {
                Some("verification")
            } else if ["inspect", "read", "search"]
                .iter()
                .any(|word| words.contains(word))
            {
                Some("inspection")
            } else {
                None
            };
            if let Some(category) = category
                && !promise_fulfilled_by_calls(category, &reply.tool_calls)
            {
                let count = self.promises.entry(category).or_default();
                *count = count.saturating_add(1);
                if *count >= 3 && (*count).is_multiple_of(3) {
                    return Some(format!(
                        "<dial-notice kind=\"repeated_promise\">\nAnnounced {category} {count} times without doing it. Make that call or name the blocker.\n</dial-notice>"
                    ));
                }
            }
        }
        use std::hash::{Hash, Hasher};
        let text = reply.text.split_whitespace().collect::<Vec<_>>().join(" ");
        if reply.tool_calls.is_empty() || text.len() < 64 {
            return None;
        }
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hash);
        let key = hash.finish();
        if let Some((_, count)) = self.seen.iter_mut().find(|(seen, _)| *seen == key) {
            *count = count.saturating_add(1);
            return (*count >= 3 && (*count).is_multiple_of(3)).then(|| format!("<dial-notice kind=\"repeated_explanation\">\nSame explanation {count} times. Use prior evidence, take a different step or name the blocker. If repeating a call, say what changed or what it tests.\n</dial-notice>"));
        }
        if self.seen.len() == 32 {
            self.seen.pop_front();
        }
        self.seen.push_back((key, 1));
        None
    }

    pub fn progress(&mut self) {
        self.seen.clear();
        self.promises.clear();
    }
}

/// Whether the reply's own tool calls match the action it just announced, so announcing an
/// inspection while reading files or announcing verification while running checks does not count
/// as an unfulfilled promise.
fn promise_fulfilled_by_calls(category: &str, calls: &[ToolCall]) -> bool {
    match category {
        "verification" => calls
            .iter()
            .any(|call| matches!(call.name.as_str(), "verify" | "bash" | "eval")),
        "inspection" => calls
            .iter()
            .any(crate::agent::behavior::research::is_observation),
        _ => false,
    }
}

/// A tool call that failed this many times with identical arguments earns a warning.
const REPEAT_LIMIT: u32 = 3;
const FAILURE_LIMIT: u32 = 4;
/// Length stops that repeat past this many nudges get stronger guidance; they never end the turn.
pub const MAX_LENGTH_NUDGES: u32 = 2;
/// Ceiling for a raised per-call output budget when no source states the model's output maximum.
const UNSTATED_RAISED_BUDGET: u32 = 32768;
/// Context kept free for the system prompt growth and the next tool result when raising the budget.
const CONTEXT_MARGIN: u64 = 1024;

/// Keep the beginning and the end of an oversized tool result and say how much was dropped. The end
/// matters: build and test verdicts, exit codes and "continue with ..." footers are printed last.
pub fn clip_middle(text: &str, max: usize) -> String {
    clip_middle_with_source_len(text, max, text.len())
}

/// Clip to a smaller budget after an upstream middle clip. The upstream budget must be at
/// least `max` so the head and tail are still present. Omission counts describe the source.
pub fn clip_middle_with_source_len(text: &str, max: usize, source_len: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let head_end = middle_clip_prefix_len(text, max);
    let tail_start = text.ceil_char_boundary(text.len() - (max - max / 3));
    format!(
        "{}\n[... {} of {} bytes omitted from the middle; fetch what you need with a narrower call (read a line range, grep, or pipe through head/tail) ...]\n{}",
        &text[..head_end],
        source_len.saturating_sub(head_end + (text.len() - tail_start)),
        source_len,
        &text[tail_start..]
    )
}

/// Length of the unchanged text prefix when the middle is clipped to a byte budget.
pub fn middle_clip_prefix_len(text: &str, max: usize) -> usize {
    if text.len() <= max {
        text.len()
    } else {
        text.floor_char_boundary(max / 3)
    }
}

/// Clip a tool result for the model. Like [`clip_middle`], but diagnostic lines (errors, panics,
/// failed tests; see [`crate::tools::code::diagnostics`]) from the omitted middle are kept between the two
/// ends, within a quarter of `max`, so a long build log still shows the first error and its location.
pub fn clip_evidence(text: &str, max: usize) -> String {
    use crate::tools::code::diagnostics;
    if text.len() <= max {
        return text.to_owned();
    }
    let head_end = text.floor_char_boundary(max / 4);
    let tail_start = text.floor_char_boundary(text.len() - max / 2);
    let budget = max - max / 4 - max / 2;
    let middle = &text[head_end..tail_start];
    let (mut kept, mut lines, mut overflow) = (String::new(), 0usize, 0usize);
    for line in middle
        .lines()
        .filter(|line| diagnostics::is_diagnostic(line))
    {
        let line = diagnostics::shorten(line);
        if kept.len() + line.len() + 1 > budget {
            overflow += 1;
            continue;
        }
        kept.push_str(&line);
        kept.push('\n');
        lines += 1;
    }
    if lines == 0 {
        return clip_middle(text, max);
    }
    let more = if overflow > 0 {
        format!(" ({overflow} more not shown)")
    } else {
        String::new()
    };
    format!(
        "{}\n[... {} of {} bytes omitted from the middle; {lines} diagnostic line(s) from it follow{more}. Fetch other parts with a narrower call ...]\n{kept}[... end of kept diagnostics ...]\n{}",
        &text[..head_end],
        tail_start - head_end,
        text.len(),
        &text[tail_start..]
    )
}

/// Detects the same tool call failing again and again, which a confused model does until its step
/// budget is gone.
#[derive(Default)]
pub struct RepeatGuard {
    failures: std::collections::HashMap<String, u32>,
}

impl RepeatGuard {
    fn key(call: &ToolCall) -> String {
        // Rephrasing a completion claim is not recovery from a rejected step closure.
        if call.name == "todo"
            && crate::agent::workflow::todo::requested_op(&call.arguments) == Some("done")
        {
            let index = call
                .arguments
                .get("index")
                .or_else(|| call.arguments.get("task"));
            return format!(
                "todo\u{0}done\u{0}{}",
                index.unwrap_or(&serde_json::Value::Null)
            );
        }
        // Rewording task descriptions cannot fix a plan containing precompleted investigations.
        if call.name == "todo"
            && matches!(
                crate::agent::workflow::todo::requested_op(&call.arguments),
                Some("set" | "append")
            )
            && call.arguments["tasks"].as_array().is_some_and(|tasks| {
                tasks
                    .iter()
                    .any(|task| task["investigation"] == true && task["status"] == "completed")
            })
        {
            return "todo\u{0}precompleted-investigation".into();
        }
        format!("{}\u{0}{}", call.name, normalized_arguments(call))
    }
    /// Keep failures across intervening reads. Only success for this exact call resets its count.
    /// Failures never end the turn: guidance is stated when the repeat starts and again at each
    /// further multiple of `FAILURE_LIMIT`, in stronger words.
    pub fn observe(&mut self, call: &ToolCall, failed: bool) -> Option<String> {
        let key = Self::key(call);
        if !failed {
            self.failures.remove(&key);
            return None;
        }
        let count = self.failures.entry(key).or_default();
        *count += 1;
        let count = *count;
        if call.name == "read" {
            return Some(format!(
                "[Read recovery: this exact call has now failed {count} times with the same arguments. Use the diagnostic to correct the path or numeric selector (offset/limit is also supported), or locate the file once with a scoped glob/grep. Reuse context already returned and request only missing lines. Do not retry unchanged, even after other reads; continue the task with the corrected call.]"
            ));
        }
        if count < REPEAT_LIMIT {
            return None;
        }
        if count.is_multiple_of(FAILURE_LIMIT) {
            return Some(Self::escalation(call, count));
        }
        Some(format!(
            "[This exact call has now failed {count} times with the same arguments this turn. Do not issue it again unchanged: change the arguments or the approach. Reading another file does not reset this count.]"
        ))
    }

    /// Stronger guidance for an identical call that keeps failing. The identical retry is withheld
    /// rather than run, so the model is told what to do instead. The turn itself is never ended.
    fn escalation(call: &ToolCall, count: u32) -> String {
        if call.name == "todo"
            && crate::agent::workflow::todo::requested_op(&call.arguments) == Some("done")
        {
            return format!(
                "[Escalation: `todo done` for the same target has failed {count} times this turn. Rewording the completion claim is not recovery. Deliver the report, satisfy the reported check, or block the step with a concrete reason. The turn continues.]"
            );
        }
        format!(
            "[Escalation: `{}` with the same arguments has failed {count} times this turn, and the feedback so far has not changed the call. Identical retries are withheld, not run. Choose a different tool or different arguments that the error text supports, or report the blocker in your answer. The turn continues.]",
            call.name
        )
    }
}
/// Steps a turn may spend. A step is a model call that did work; when a reply is unusable (cut off, unreadable
/// call, a tool call written as plain text) the retry is refunded, up to `free` times, so a few bad generations do
/// not eat the budget meant for real work. Evaluation runs get no refunds: their budget is what they measure.
///
/// Steps given back unconditionally are bounded separately: a turn whose recoveries keep starting steps without
/// ever receiving a model reply (a compaction that frees nothing, flapping fallbacks) stops at
/// [`StepBudget::MAX_STEPS_WITHOUT_REPLY`] instead of looping forever when the step limit is unlimited or refunded.
pub struct StepBudget {
    max: u32,
    spent: u32,
    free: u32,
    without_reply: u32,
}

impl StepBudget {
    /// Refunds a normal turn may use. Bounded so a model that can only produce unusable replies still stops.
    pub const FREE_RETRIES: u32 = 8;
    /// Consecutive steps that may start without any model reply. Productive steps always receive a reply, so this
    /// is not a global step limit; it only bounds recovery that never reaches the model.
    pub const MAX_STEPS_WITHOUT_REPLY: u32 = 24;

    pub fn new(max: u32, free: u32) -> Self {
        StepBudget {
            max,
            spent: 0,
            free,
            without_reply: 0,
        }
    }

    /// Consumed work steps, excluding refunded retries (not the raw generation count).
    pub fn spent(&self) -> u32 {
        self.spent
    }

    /// The finite step limit, or zero when unlimited.
    pub fn limit(&self) -> u32 {
        self.max
    }

    /// The step just admitted is the last of a finite budget of at least two. A one-step budget
    /// is all action, so it has no separate wrap-up step.
    pub fn on_last_step(&self) -> bool {
        self.max >= 2 && self.spent == self.max
    }

    /// Start a step; false once a finite budget is used up. Zero means unlimited.
    pub fn begin(&mut self) -> bool {
        if self.max != 0 && self.spent >= self.max {
            return false;
        }
        self.spent = self.spent.saturating_add(1);
        self.without_reply = self.without_reply.saturating_add(1);
        true
    }

    /// A model reply (usable or not) arrived in the current step.
    pub fn replied(&mut self) {
        self.without_reply = 0;
    }

    /// Whether recovery has started more consecutive steps without a reply than any legitimate sequence needs.
    pub fn stalled_without_reply(&self) -> bool {
        self.without_reply > Self::MAX_STEPS_WITHOUT_REPLY
    }

    /// Give back the current step if a free retry remains; false when the retry is charged as a real step.
    #[must_use = "a refused refund means the retry spends a real step"]
    pub fn refund(&mut self) -> bool {
        if self.free == 0 || self.spent == 0 {
            return false;
        }
        self.free -= 1;
        self.spent -= 1;
        true
    }
    /// Give the step back unconditionally. For retries that were not the model's doing (compacting after the
    /// server rejected the prompt size); the caller bounds how often that can happen, and
    /// [`StepBudget::stalled_without_reply`] bounds a sequence of them that never reaches the model.
    pub fn give_back(&mut self) {
        self.spent = self.spent.saturating_sub(1);
    }
}

/// Tools whose failure always means the call itself was wrong (a bad path, text that is not in the file). A
/// failing `bash` or `kernel` result is ordinary task feedback, so those are never counted as a stalled call.
const CALL_TOOLS: &[&str] = &[
    "read",
    "edit",
    "write",
    "glob",
    "grep",
    "ast_edit",
    "ast_search",
];
/// The same tool failing this many calls in a row, whatever its arguments, earns a warning. The warning
/// repeats with stronger wording at each further multiple of this count. Failures never end the turn.
const STREAK_WARN: u32 = 5;
/// Rounds of tool calls in which every call failed. Warnings repeat at each further multiple of this count.
const ROUND_WARN: u32 = 4;

/// Guidance from a stall check, delivered to the model in the same turn. No variant ends the turn.
pub enum Stall {
    None,
    Warn(String),
}

/// `RepeatGuard` only sees the same call failing again. A model that is lost changes its guess each time, so these
/// count failures regardless of arguments: one tool failing call after call (reading a file in between does not
/// help), and whole rounds in which nothing worked.
#[derive(Default)]
pub struct StallGuard {
    streaks: std::collections::HashMap<String, u32>,
    failed_rounds: u32,
}

impl StallGuard {
    /// Consecutive failures of `tool` so far, before the current call is counted.
    pub fn streak(&self, tool: &str) -> u32 {
        self.streaks.get(tool).copied().unwrap_or(0)
    }
    pub fn call(&mut self, call: &ToolCall, failed: bool) -> Stall {
        if !CALL_TOOLS.contains(&call.name.as_str()) {
            return Stall::None;
        }
        if !failed {
            self.streaks.remove(&call.name);
            return Stall::None;
        }
        let count = self.streaks.entry(call.name.clone()).or_default();
        *count += 1;
        let (count, name) = (*count, &call.name);
        if count == STREAK_WARN {
            Stall::Warn(format!(
                "[`{name}` failed {count} times in a row. Inspect the diagnostic and current target; correct the call, change approach, or report the blocker.]"
            ))
        } else if count > STREAK_WARN && count % STREAK_WARN == 0 {
            Stall::Warn(format!(
                "[Escalation: `{name}` failed {count} times in a row. {} Inspect the exact target before one corrected call, or take a different supported step.]",
                crate::agent::prompts::recovery::prior_result(Some(&call.id)),
            ))
        } else {
            Stall::None
        }
    }

    /// One round of tool calls finished; `all_failed` is true when every call in it errored.
    pub fn round(&mut self, all_failed: bool) -> Stall {
        if !all_failed {
            self.failed_rounds = 0;
            return Stall::None;
        }
        self.failed_rounds += 1;
        let rounds = self.failed_rounds;
        if rounds == ROUND_WARN {
            Stall::Warn(format!(
                "{rounds} rounds failed completely. Inspect the errors and current state; change approach or report the blocker."
            ))
        } else if rounds > ROUND_WARN && rounds.is_multiple_of(ROUND_WARN) {
            Stall::Warn(format!(
                "[Escalation: all calls failed for {rounds} rounds. Run one small known-good probe before changing approach, or report the blocker.]"
            ))
        } else {
            Stall::None
        }
    }
}

/// Single lookups in a row, each its own model round, before the model is told to batch them.
/// Read/search alternation is the common waste, so the advice comes early and repeats per streak.
const SERIAL_WARN: u32 = 3;
/// Lone edits that were each followed by a lone edit or check in the next round before the model
/// is told to send them together. After an edit lands, its receipt is the only new evidence, so
/// the follow-on was usually decided already; two occurrences separate a habit from one fix.
const SPLIT_WARN: u32 = 2;
/// Consecutive rounds whose only work call was a shell command that is not a read-only lookup
/// (those count toward [`SERIAL_WARN`]) before the model is told to chain or batch them.
const SHELL_WARN: u32 = 3;
/// Session-state calls that ride along with real work; they do not make a lone lookup a batch.
const BOOKKEEPING_TOOLS: &[&str] = &["todo"];
/// Tools that only observe the project: they neither change what a command would print nor
/// depend on one another unless the model chooses so.
const OBSERVING_TOOLS: &[&str] = &[
    "read",
    "grep",
    "glob",
    "find",
    "ast_search",
    "dep_source",
    "todo",
    "skill",
];

/// Whether `call` only observes the project ([`OBSERVING_TOOLS`] or a memory read).
fn observing(call: &ToolCall) -> bool {
    OBSERVING_TOOLS.contains(&call.name.as_str())
        || crate::storage::memory_backend::call_action(&call.name, &call.arguments)
            .is_some_and(crate::storage::memory_backend::reads)
}

/// Native pagination requires a token from a previous result. Native multi-target requests
/// already collected their known work. Neither is evidence of needless serial lookup rounds.
fn batched_or_paged_lookup(call: &ToolCall) -> bool {
    fn multiple<'a>(targets: impl Iterator<Item = &'a str>) -> bool {
        let mut targets = targets.filter(|target| !target.is_empty());
        targets
            .next()
            .is_some_and(|first| targets.any(|target| target != first))
    }
    match call.name.as_str() {
        "read" => multiple(
            call.arguments["paths"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_str),
        ),
        "grep" | "glob" => {
            call.arguments["cursor"]
                .as_str()
                .is_some_and(|token| !token.is_empty())
                || call.arguments["path"]
                    .as_str()
                    .is_some_and(|scope| multiple(scope.split(';').map(str::trim)))
        }
        _ => false,
    }
}

/// Wasted motion: repeating a shell command without an observed intervening mutation, or spending
/// one model round per independent lookup. Guidance is advisory: the guard cannot certify external
/// state or reuse a check pass from command identity alone.
#[derive(Default)]
pub struct PaceGuard {
    /// Complete shell call identities that finished since the project last (possibly) changed.
    current: std::collections::HashSet<String>,
    serial: u32,
    /// The previous round's only work call was an edit that landed.
    after_edit: bool,
    /// Rounds since the last batch whose only work call was an edit or check sent right after
    /// such an edit, and whether the latest round reached the advice interval.
    split: u32,
    split_due: bool,
    /// Consecutive rounds whose only work call was a non-lookup shell command.
    shell: u32,
}

impl PaceGuard {
    /// Observe one finished call; returns guidance when it repeats a still-current shell command.
    pub fn call(
        &mut self,
        call: &ToolCall,
        output: &crate::runtime::tool_output::ToolOutput,
    ) -> Option<String> {
        use crate::runtime::execution::ToolStatus;
        let observing = observing(call);
        if call.name != "bash" {
            if !observing || !output.execution.changed_paths.is_empty() {
                self.current.clear();
            }
            return None;
        }
        let command = call.arguments["command"]
            .as_str()
            .unwrap_or_default()
            .trim();
        let heads = crate::tools::exec::bash_interceptor::pipeline_heads(command);
        // A shared producer, separator or directory prefix is not a repeated observation:
        // downstream filters and preceding shell state can change the result. Keep the complete
        // command, working directory and named session rather than matching individual heads.
        let identity = serde_json::json!({
            "command": command,
            "cwd": call.arguments.get("cwd"),
            "session": call.arguments.get("session"),
        })
        .to_string();
        let repeated = self.current.contains(&identity);
        // Only commands known not to write can leave earlier results current.
        if heads.is_empty()
            || !output.execution.changed_paths.is_empty()
            || heads
                .iter()
                .any(|(head, _)| !crate::agent::safety::approval::safe_bash(head))
        {
            self.current.clear();
        }
        let complete = matches!(
            output.execution.status,
            None | Some(ToolStatus::Ok | ToolStatus::Error)
        ) && output
            .process_outcome()
            .is_none_or(|p| p.started && !p.timed_out && !p.cancelled && p.output_complete);
        if complete && heads.iter().any(|(head, _)| !only_sets_shell_state(head)) {
            self.current.insert(identity);
        }
        repeated.then(|| {
            format!(
                "[`{command}` already ran earlier this turn with no observed intervening mutation. Inspect its recorded outcome and captured output (`read` can read a retained artifact:// URI) instead of rerunning solely to reconfirm. Filters may have discarded producer output; repeat for a different projection, changed inputs/environment or a specific unresolved requirement. This advisory does not certify a passing or still-current check and does not waive required gates.]"
            )
        })
    }

    /// Observe one round and return the default batch-capable caller's advisory, if due.
    pub fn round(&mut self, calls: &[ToolCall]) -> Option<String> {
        self.observe_round(calls, true);
        self.lookup_advice(false, true)
    }

    /// Track the evidence requested, not just the number of tool envelopes. Selector identity
    /// is literal: two ranges of one file are useful independent requests, as are two files.
    /// `edits_landed` is false when an `edit`/`write` in the round failed: its follow-on is a
    /// recovery that needed the failure, not a call that could have shared the response.
    pub(in crate::agent) fn observe_round(&mut self, calls: &[ToolCall], edits_landed: bool) {
        let mut work = calls
            .iter()
            .filter(|call| !BOOKKEEPING_TOOLS.contains(&call.name.as_str()));
        let (only, batch) = match (work.next(), work.next()) {
            (Some(only), None) => (Some(only), false),
            (first, _) => (None, first.is_some()),
        };
        let lookup = only.is_some_and(|only| {
            (!batched_or_paged_lookup(only) && observing(only))
                || (only.name == "bash"
                    && only.arguments["command"]
                        .as_str()
                        .is_some_and(crate::agent::safety::approval::safe_bash))
        });
        self.serial = if lookup {
            self.serial.saturating_add(1)
        } else {
            0
        };
        let edit = only.is_some_and(|only| matches!(only.name.as_str(), "edit" | "write"));
        let check = only.is_some_and(|only| matches!(only.name.as_str(), "bash" | "verify"));
        let follows = self.after_edit && (edit || check);
        if follows {
            self.split = self.split.saturating_add(1);
        } else if batch || calls.is_empty() {
            // A batch shows the habit is not fixed; an empty round starts a new task.
            self.split = 0;
        }
        self.split_due = follows && self.split.is_multiple_of(SPLIT_WARN);
        self.after_edit = edit && edits_landed;
        self.shell = if check && !lookup && only.is_some_and(|only| only.name == "bash") {
            self.shell.saturating_add(1)
        } else {
            0
        };
    }

    /// Advice for the request after several lone shell commands in consecutive responses.
    /// Advisory only: each command may have needed the previous output.
    pub(in crate::agent) fn shell_advice(&self, single_call: bool) -> Option<String> {
        (self.shell != 0
            && self.shell.is_multiple_of(SHELL_WARN)
            && !self.split_due
            && !single_call)
            .then(|| {
                format!(
                    "[{} responses in a row each ran a single shell command.{}]",
                    self.shell,
                    crate::agent::prompts::recovery::SPLIT_SHELL
                )
            })
    }

    /// Advice for the request after a lone edit was again followed by a lone edit or check.
    /// Advisory only: the follow-on may have needed the edit's receipt.
    pub(in crate::agent) fn split_advice(&self, single_call: bool) -> Option<String> {
        (self.split_due && !single_call).then(|| {
            format!(
                "[{} single edits were each followed by a lone edit or check in the next response.{}]",
                self.split,
                crate::agent::prompts::recovery::SPLIT_EDITS
            )
        })
    }

    /// Render for the request that will receive the advice, not the one that produced the
    /// evidence: retries can change the call limit and the callable tool set.
    pub(in crate::agent) fn lookup_advice(
        &self,
        single_call: bool,
        has_read: bool,
    ) -> Option<String> {
        use crate::agent::prompts::recovery;
        if self.serial == 0
            || !self.serial.is_multiple_of(SERIAL_WARN)
            || (single_call && !has_read)
        {
            return None;
        }
        let read = if has_read {
            recovery::KNOWN_READ_TARGETS
        } else {
            ""
        };
        let other = if single_call {
            ""
        } else {
            recovery::KNOWN_LOOKUPS
        };
        Some(format!(
            "[{} rounds in a row each made a single lookup.{read}{other} Wait for a result when it determines the next target or argument; do not guess.]",
            self.serial
        ))
    }
}

/// Heads that only change the shell's own state (`cd crates/x`, `export A=1`, `A=1`) or close a
/// compound command (`done`, `fi`) print nothing worth reusing; repeating them is not a rerun.
fn only_sets_shell_state(head: &str) -> bool {
    const STATE: &[&str] = &[
        "cd", "pushd", "popd", "export", "unset", "set", "shopt", "alias", "umask", "true", ":",
        "done", "fi", "esac", "then", "else", "do",
    ];
    let mut words = head.split_whitespace();
    let Some(first) = words.next() else {
        return true;
    };
    if STATE.contains(&first) {
        return true;
    }
    let assignment = |word: &str| {
        word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty()
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !name.starts_with(|c: char| c.is_ascii_digit())
        })
    };
    assignment(first) && words.all(assignment)
}

/// Successful edits to one file, with no passing check in between, before the model is asked to
/// reconsider its approach. The note repeats at each further multiple.
const EDIT_CHURN_WARN: u32 = 3;
/// Consecutive Eval cells of one code shape before the advisory repeats.
const EVAL_CHURN_WARN: u32 = 3;
const LARGE_REWRITE_BYTES: usize = 4096;

/// Many small variations of one fix to the same file (a "doom loop"). Each edit is a novel
/// mutation, so [`RepeatedToolCall`], [`CallCycle`] and the recovery ledger all see progress; this
/// counts committed edits per path instead, and a passing check clears every count. Focused edits
/// stay available; after the warning, another large whole-file write needs a passing check.
#[derive(Default)]
pub struct EditChurnGuard {
    edits: std::collections::HashMap<String, u32>,
    /// Mutations that failed without committing anything, per path. Repeated failures are thrash too.
    failed: std::collections::HashMap<String, u32>,
    large_unchecked_noted: bool,
}

impl EditChurnGuard {
    /// Rewrite pressure: committed churn or repeated failed attempts on one file.
    pub fn has_pressure(&self) -> bool {
        self.edits
            .values()
            .chain(self.failed.values())
            .any(|count| *count >= EDIT_CHURN_WARN)
    }
    /// A failed `edit`/`write` that committed nothing. It adds pressure only; it never withholds a write.
    pub fn observe_failed(&mut self, path: &str) {
        *self.failed.entry(path.to_owned()).or_default() += 1;
    }
    /// A controller checkpoint before the first large unchecked write, not a claim that the
    /// model's algorithm was tested. The next generation sees it without losing the write.
    pub fn first_large_write_notice(
        &mut self,
        path: &str,
        bytes: usize,
        executed_checks: u64,
    ) -> Option<String> {
        if bytes < LARGE_REWRITE_BYTES || executed_checks > 0 || self.large_unchecked_noted {
            return None;
        }
        self.large_unchecked_noted = true;
        Some(format!(
            "<dial-notice kind=\"large_unchecked_generation\">Admitted {bytes}-byte write to {path:?} before any executed check. Before another large write, run a small independent known-answer or round-trip check; repair localized failures with edit.</dial-notice>"
        ))
    }
    /// Only the explicitly checked paths lose rewrite pressure; a passing unrelated check
    /// does not certify every file touched this turn.
    pub fn checked_paths(&mut self, paths: &[String]) {
        for path in paths {
            self.edits.remove(path);
            self.failed.remove(path);
        }
    }
    /// Avoid regenerating a large file repeatedly while its implementation remains unverified.
    /// A focused edit can still repair a failed check; unrelated files are unaffected.
    pub fn rewrite_rejection(&self, path: &str, bytes: usize) -> Option<String> {
        (bytes >= LARGE_REWRITE_BYTES && self.edits.get(path).copied().unwrap_or(0) >= EDIT_CHURN_WARN)
            .then(|| format!(
                "Large rewrite of `{path}` withheld after repeated unverified changes; no bytes were written. Isolate the first divergence with a minimal known-answer or round-trip check, then repair the affected lines with edit. A passing foreground bash check with check_paths naming this file, or a fresh passing verify pass, permits another full write. Do not copy the implementation to another path to bypass this checkpoint."
            ))
    }
    /// Observe one settled call. `changed` holds the workspace-relative paths it committed;
    /// `check_passed` is true when the call was a passing check.
    pub fn observe(&mut self, changed: &[String], check_passed: bool) -> Option<String> {
        if check_passed {
            self.edits.clear();
            self.failed.clear();
            return None;
        }
        let paths: std::collections::BTreeSet<&String> = changed.iter().collect();
        let churned: Vec<String> = paths
            .into_iter()
            .filter_map(|path| {
                let count = self.edits.entry(path.clone()).or_default();
                *count += 1;
                count
                    .is_multiple_of(EDIT_CHURN_WARN)
                    .then(|| format!("`{path}` ({count} edits)"))
            })
            .collect();
        (!churned.is_empty()).then(|| {
            format!(
                "[Edit churn: {} changed repeatedly this turn with no passing check in between. Run a minimal known-answer or round-trip check and isolate the first divergent value before another rewrite. Repair the affected lines with edit; another large whole-file write is withheld until a passing check. Focused edits and work on other files remain available.]",
                churned.join(", ")
            )
        })
    }
}

/// Eval cells that repeat the same code shape back to back. Numbers and whitespace are not
/// progress: `print(1)` and `print( 2 )` are one attempt varied. A passing check, a committed
/// source change or a different cell resets the streak. Advisory only, like [`EditChurnGuard`].
#[derive(Default)]
pub struct EvalChurnGuard {
    last: Option<String>,
    streak: u32,
}

impl EvalChurnGuard {
    /// Observe one settled `eval` cell. `passed` is true when the cell passed a check.
    pub fn observe(&mut self, arguments: &serde_json::Value, passed: bool) -> Option<String> {
        if passed {
            self.clear();
            return None;
        }
        let Some(code) = arguments["code"].as_str() else {
            self.clear();
            return None;
        };
        let key = format!(
            "{}\0{}",
            arguments["language"].as_str().unwrap_or_default(),
            normalize_code_shape(code)
        );
        if self.last.as_deref() == Some(key.as_str()) {
            self.streak += 1;
        } else {
            self.last = Some(key);
            self.streak = 1;
        }
        (self.streak >= EVAL_CHURN_WARN && self.streak.is_multiple_of(EVAL_CHURN_WARN)).then(|| {
            format!(
                "[Eval churn: {} Eval cells in a row repeat the same code with no passing check or source change in between. Re-running an equivalent cell produces no new information. Change the hypothesis, isolate the first divergent value in one cell, or repair the source before another run.]",
                self.streak
            )
        })
    }

    /// Progress: a passing check or a committed source change.
    pub fn clear(&mut self) {
        self.last = None;
        self.streak = 0;
    }
}

/// Digit runs collapse to `0`. Whitespace survives only between two word characters, so spacing
/// around punctuation and line breaks varies without changing the shape of one attempt.
fn normalize_code_shape(code: &str) -> String {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut shape = String::with_capacity(code.len());
    let mut pending_space = false;
    let mut in_digits = false;
    for c in code.chars() {
        if c.is_whitespace() {
            pending_space = true;
            in_digits = false;
            continue;
        }
        if std::mem::take(&mut pending_space) && shape.chars().last().is_some_and(word) && word(c) {
            shape.push(' ');
        }
        if c.is_ascii_digit() {
            if !std::mem::replace(&mut in_digits, true) {
                shape.push('0');
            }
            continue;
        }
        in_digits = false;
        shape.push(c);
    }
    shape
}

/// What to do after a generation stopped because it hit the output token limit.
#[derive(Debug, PartialEq, Eq)]
pub enum LengthAction {
    /// Discard the reply and ask again with a larger output budget.
    Retry { max_tokens: u32 },
    /// Keep going: record `partial` (if any) as the assistant turn, then send `message` as the user.
    Nudge {
        partial: Option<String>,
        message: String,
    },
    /// Recovery made no progress within its own bound, independent of the tool-step budget.
    Incomplete(String),
}

/// The most a raised output budget may reach: the model's stated output maximum, or a conservative
/// default when none is stated.
fn raise_ceiling(model_max: Option<u32>) -> u32 {
    model_max
        .filter(|limit| *limit > 0)
        .unwrap_or(UNSTATED_RAISED_BUDGET)
}

/// Double the output budget, bounded by the ceiling and what the context window can still spare.
fn larger_budget(current: u32, window: u32, prompt_tokens: u64, ceiling: u32) -> Option<u32> {
    let spare = u64::from(window)
        .saturating_sub(prompt_tokens)
        .saturating_sub(CONTEXT_MARGIN);
    let next = u64::from(current.saturating_mul(2).min(ceiling)).min(spare) as u32;
    (next > current).then_some(next)
}

/// Why `current` is the largest budget this request can get, in model-facing words.
fn limit_reason(current: u32, model_max: Option<u32>) -> &'static str {
    match model_max.filter(|limit| *limit > 0) {
        Some(limit) if current >= limit => "the most this model allows",
        None if current >= UNSTATED_RAISED_BUDGET => {
            "the most Dial requests when the model states no output maximum"
        }
        _ => "the most the remaining context window leaves room for",
    }
}

/// A reasoning model can spend its whole budget thinking and return no answer, or cut a tool call off
/// mid-argument. Treating either as a finished reply ends the turn with nothing useful.
pub fn recover_from_length(
    current: u32,
    window: u32,
    prompt_tokens: u64,
    model_max: Option<u32>,
    reply: &Reply,
    nudges: u32,
) -> LengthAction {
    if let Some(max_tokens) =
        larger_budget(current, window, prompt_tokens, raise_ceiling(model_max))
    {
        return LengthAction::Retry { max_tokens };
    }
    // The shared engine bounds nonproductive nudges independently of the productive step budget.
    // Useful partial answers can continue without imposing a total work limit.
    let escalated = nudges >= MAX_LENGTH_NUDGES;
    let nudge = |partial: Option<String>, text: &str| LengthAction::Nudge {
        partial,
        message: if escalated {
            format!(
                "[Escalation: {nudges} replies in a row hit the output limit ({current} tokens) without finishing. Make the next reply short: take one concrete action, or give the answer in a few sentences.]\n{text}"
            )
        } else {
            text.into()
        },
    };
    if !reply.tool_calls.is_empty() {
        return nudge(
            None,
            &format!(
                "Your last tool call was cut off at the {current}-token output limit, {}; nothing ran.",
                limit_reason(current, model_max)
            ),
        );
    }
    if reply.text.trim().is_empty() {
        return nudge(
            None,
            "You used the whole output limit on thinking and produced no answer. Think less: take the next action or answer directly.",
        );
    }
    nudge(
        Some(reply.text.clone()),
        "Your reply was cut off by the output limit. Continue exactly where you stopped.",
    )
}

#[cfg(test)]
mod tests;
