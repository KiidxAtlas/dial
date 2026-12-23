//! Memory and session notices shown in the transcript, and the retry notice bookkeeping.

use crate::llm::catalog;
use serde_json::Value;

/// Where each provider's credential comes from, keyed by base URL: a saved key and/or a named
/// environment variable. Covers discovered built-in endpoints and configured ones; configured wins.
pub(in crate::app) fn credential_sources(
    user_dir: &std::path::Path,
    config: &crate::config::types::Config,
    discovered: &[catalog::ProviderStatus],
) -> std::collections::BTreeMap<String, crate::ui::overlay::providers::CredentialSource> {
    let built_in = discovered
        .iter()
        .filter_map(|p| p.base_url.clone())
        .map(|url| (url, None));
    let configured = config
        .providers
        .values()
        .filter(|spec| !spec.base_url.trim().is_empty())
        .map(|spec| (spec.base_url.clone(), spec.api_key_env.clone()));
    let mut sources = std::collections::BTreeMap::new();
    for (url, env_name) in built_in.chain(configured) {
        let saved = catalog::credential_token(user_dir, &url)
            .ok()
            .flatten()
            .is_some();
        let env_name = env_name.or_else(|| catalog::known_key_env(&url).map(str::to_owned));
        let env = env_name.map(|name| crate::ui::overlay::providers::EnvCredential {
            set: std::env::var(&name).is_ok_and(|value| !value.is_empty()),
            name,
        });
        sources.insert(
            url,
            crate::ui::overlay::providers::CredentialSource { saved, env },
        );
    }
    sources
}

/// The `/memory` status in plain words: what Dial remembers (newest first), then the backend, whether
/// it is working, why not, notes from the backend, and what to do next.
pub(in crate::app) fn memory_status_text(value: &Value) -> String {
    let backend = value.get("backend").and_then(Value::as_str).unwrap_or("");
    let active = value.get("active").and_then(Value::as_bool).unwrap_or(true);
    let (label, noun) = match backend {
        "off" => ("Off", ""),
        "provenance" => ("Remembered facts", "fact"),
        "local" => ("Rollout summaries (local)", "lesson"),
        "hindsight" => ("Hindsight service", ""),
        "sharpshooter" => ("Project decisions", ""),
        "semantic" => ("Semantic facts", "fact"),
        _ => ("unknown", ""),
    };
    let mut lines = Vec::new();
    if active && !noun.is_empty() {
        lines.extend(remembered_lines(value, noun));
        if let Some(user) = value.get("userFacts").and_then(Value::as_u64) {
            lines.push(format!("User-wide facts (all projects): {user}"));
        }
        lines.push(String::new());
    }
    lines.push(format!("Backend: {label}"));
    lines.push(format!("Active: {}", if active { "yes" } else { "no" }));
    let error = value.get("error").and_then(Value::as_str);
    // An inactive backend's generic message repeats the reason below with a fixed next step.
    if (noun.is_empty() || backend == "off")
        && (active || error.is_none())
        && let Some(message) = value.get("message").and_then(Value::as_str)
    {
        lines.push(message.to_owned());
    }
    if let Some(embedding) = value.get("embedding") {
        let state = embedding.get("state").and_then(Value::as_str).unwrap_or("");
        let line = match (state, embedding.get("model").and_then(Value::as_str)) {
            ("on", Some(model)) => match embedding.get("embedded").and_then(Value::as_u64) {
                Some(embedded) => format!("Embeddings: on ({model}, {embedded} facts embedded)"),
                None => format!("Embeddings: on ({model})"),
            },
            _ => {
                let reason = embedding
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("not configured");
                format!("Embeddings: off — {reason}")
            }
        };
        lines.push(line);
        if state != "on" && !reason_names_next_step(embedding) {
            lines.push(
                "  Recall by meaning: assign the embedding role (Alt+M) or run /setup embeddings."
                    .to_owned(),
            );
        }
    }
    if let Some(probe) = value.get("reachability").and_then(Value::as_str) {
        lines.push(format!("Service probe: {probe}"));
    }
    if let Some(error) = error {
        lines.push(format!("Why: {error}"));
    }
    for note in value
        .get("notes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        lines.push(format!("Note: {note}"));
    }
    if backend == "off" {
        lines.push("Next: choose a backend in /settings → Memory or with /setup memory".to_owned());
    } else if !active {
        lines.push(format!("Next: {}", memory_next_step(error.unwrap_or(""))));
    } else if !noun.is_empty() {
        let clear = if backend == "semantic" {
            "/memory clear forgets project facts (/memory clear user: user-wide)"
        } else {
            "/memory clear forgets project facts"
        };
        lines.push(format!("Next: {clear} · /memory help · /settings → Memory"));
    }
    lines.join("\n")
}

/// Whether a backend's embedding reason already says what to do (it mentions a role or a command).
fn reason_names_next_step(embedding: &Value) -> bool {
    embedding
        .get("reason")
        .and_then(Value::as_str)
        .is_some_and(|reason| reason.contains("Alt+M") || reason.contains("/setup"))
}

/// Where to fix an inactive memory backend: the Roles view when a model role is missing, settings
/// otherwise.
fn memory_next_step(reason: &str) -> &'static str {
    if reason.contains("/roles") || reason.contains(" role") {
        "assign the role in /roles (Alt+M)"
    } else {
        "/settings → Memory, or choose another backend with /setup memory"
    }
}

/// The "memory is paused" notice, due after a startup or rebuild only when the backend or its open
/// error differs from the last one reported (`last` remembers it).
pub(in crate::app) fn memory_notice_due(
    last: &mut Option<(String, Option<String>)>,
    backend: &str,
    error: Option<String>,
) -> Option<String> {
    let state = (backend.to_owned(), error);
    if last.as_ref() == Some(&state) {
        return None;
    }
    let notice = state.1.as_deref().map(|reason| {
        if reason.contains("/roles") || reason.contains("/settings") {
            format!("Memory is paused: {reason}.")
        } else {
            format!(
                "Memory is paused: {reason}. Next: {}.",
                memory_next_step(reason)
            )
        }
    });
    *last = Some(state);
    notice
}

/// The remembered items for a backend that stores facts or lessons: a count heading, then one row per
/// item (newest first), or an empty-state line that says how items get recorded.
fn remembered_lines(value: &Value, noun: &str) -> Vec<String> {
    let count = value.get("count").and_then(Value::as_u64).unwrap_or(0);
    let truncated = value
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if count == 0 {
        let how = if noun == "lesson" {
            "Dial learns from past sessions for this project."
        } else {
            "Dial records facts as sessions run."
        };
        return vec![format!("No remembered {noun}s yet."), how.to_owned()];
    }
    let shown = if truncated {
        format!("{count}+")
    } else {
        count.to_string()
    };
    let plural = if count == 1 && !truncated { "" } else { "s" };
    if value.get("recent").is_none() {
        // Backends that report only a count (semantic) list nothing, so make no "newest first" claim.
        return vec![format!(
            "{shown} remembered {noun}{plural} in this project."
        )];
    }
    let mut lines = vec![format!("{shown} remembered {noun}{plural}, newest first:")];
    for item in value
        .get("recent")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let content = item.get("content").and_then(Value::as_str).unwrap_or("");
        let content = content.split_whitespace().collect::<Vec<_>>().join(" ");
        let content: String = if content.chars().count() > 110 {
            format!("{}…", content.chars().take(109).collect::<String>())
        } else {
            content
        };
        match item.get("updated_at").and_then(Value::as_i64) {
            Some(then) => lines.push(format!("  {}  {content}", memory_age(then))),
            None => lines.push(format!("  {content}")),
        }
    }
    lines
}

/// `/memory view`: every saved fact per bank (most recently updated first) with the reference and
/// revision that `/memory forget`/`update`/`history` take, then the auto-retain state.
pub(in crate::app) fn memory_view_text(value: &Value) -> String {
    let view = &value["view"];
    let mut lines = Vec::new();
    let mut any = false;
    for bank in view["banks"].as_array().into_iter().flatten() {
        let global = bank["scope"] == "global";
        let title = if global {
            "User-wide facts (all projects)"
        } else {
            "Project facts"
        };
        let total = bank["total"].as_u64().unwrap_or(0);
        let facts = bank["facts"].as_array().map_or(&[][..], Vec::as_slice);
        if !lines.is_empty() {
            lines.push(String::new());
        }
        if total == 0 {
            lines.push(format!("{title}: none yet"));
            continue;
        }
        any = true;
        let shown = facts.len();
        lines.push(if bank["truncated"] == true {
            // A backend that cannot count beyond the page reports total == shown.
            let total = if total as usize > shown {
                total.to_string()
            } else {
                format!("{shown}+")
            };
            format!("{title}: {total} (newest {shown} shown)")
        } else {
            format!("{title}: {total}")
        });
        // Each row's label columns: ref, `r` + revision, age.
        let rows: Vec<([String; 3], &Value)> = facts
            .iter()
            .map(|fact| {
                let cells = [
                    fact["ref"].as_str().unwrap_or("?").to_owned(),
                    format!("r{}", fact["revision"].as_i64().unwrap_or(0)),
                    fact["updated"].as_i64().map(memory_age).unwrap_or_default(),
                ];
                (cells, fact)
            })
            .collect();
        let mut widths = [0usize; 3];
        for (cells, _) in &rows {
            for (width, cell) in widths.iter_mut().zip(cells) {
                *width = (*width).max(cell.chars().count());
            }
        }
        let [refs, revisions, ages] = widths;
        for ([reference, revision, age], fact) in &rows {
            let content = fact["content"].as_str().unwrap_or("");
            let content = content.split_whitespace().collect::<Vec<_>>().join(" ");
            let prefix = format!("  {reference:>refs$}  {revision:<revisions$}  {age:>ages$}  ");
            lines.push(format!("{prefix}{content}"));
            if let Some(source) = fact["source"].as_str().filter(|s| !s.is_empty()) {
                // Under the fact text.
                let indent = prefix.chars().count();
                lines.push(format!("{:indent$}source: {source}", ""));
            }
        }
    }
    if let Some(retain) = view.get("autoRetain").filter(|retain| retain.is_object()) {
        let pending = retain["pendingTurns"].as_u64().unwrap_or(0);
        let state = match (retain["state"].as_str(), retain["role"].as_str()) {
            (Some("on"), Some(role)) => format!("on (extracts with the {role} role)"),
            (Some("paused"), _) => {
                "paused: assign the memory or small role in Alt+M to save facts automatically"
                    .to_owned()
            }
            (Some(state), _) => state.to_owned(),
            (None, _) => "unknown".to_owned(),
        };
        lines.push(String::new());
        lines.push(format!(
            "Auto-retain: {state} · {pending} turn{} waiting",
            if pending == 1 { "" } else { "s" }
        ));
    } else {
        lines.push(String::new());
    }
    let semantic = value["backend"] == "semantic";
    lines.push(match (semantic, any) {
        (true, true) => "Next: /memory forget <ref> <revision> · /memory update <ref> <revision> <text> · /memory history <ref>".to_owned(),
        (true, false) => "Next: /memory save <text> saves a fact now; auto-retain adds facts between turns.".to_owned(),
        (false, _) => "Next: /memory search <words> · /memory clear [project|global] · the agent corrects facts with its memory tools".to_owned(),
    });
    lines.join("\n")
}

/// Relative age of a unix timestamp in seconds: `just now`, `5m ago`, `2h ago`, `3d ago`.
pub(in crate::app) fn memory_age(then: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(then, |d| d.as_secs() as i64);
    match (now - then).max(0) {
        0..=59 => "just now".into(),
        secs @ 60..=3599 => format!("{}m ago", secs / 60),
        secs @ 3600..=86399 => format!("{}h ago", secs / 3600),
        secs => format!("{}d ago", secs / 86400),
    }
}

/// A provider retry notice: `"<reason>: <cause>; retrying in 3.4s (attempt 4/10)"`.
pub(in crate::app) struct RetryNotice {
    pub(in crate::app) cause: String,
    pub(in crate::app) max: String,
    pub(in crate::app) attempt: u32,
    pub(in crate::app) delay: std::time::Duration,
}

impl RetryNotice {
    pub(in crate::app) fn parse(message: &str) -> Option<Self> {
        let (head, tail) = message.rsplit_once("; retrying in ")?;
        let (delay, attempts) = tail.split_once("s (attempt ")?;
        let delay = std::time::Duration::try_from_secs_f64(delay.parse().ok()?).ok()?;
        let (attempt, max) = attempts.strip_suffix(')')?.split_once('/')?;
        let attempt = attempt.parse::<u32>().ok()?;
        let maximum = max.trim().parse::<u32>().ok()?;
        // The provider reports the upcoming attempt, not the one that just failed.
        if attempt < 2 || attempt > maximum {
            return None;
        }
        let cause = head
            .split_once(": ")
            .map_or(head, |(_, cause)| cause)
            .trim();
        Some(Self {
            cause: cause.to_owned(),
            max: max.trim().to_owned(),
            attempt,
            delay,
        })
    }

    /// The cause without the provider's `(after 1.0s)` attempt timing, which changes every
    /// attempt; two attempts with the same key failed the same way.
    pub(in crate::app) fn cause_key(&self) -> &str {
        match self.cause.rsplit_once(" (after ") {
            Some((head, tail)) if tail.ends_with("s)") => head,
            _ => &self.cause,
        }
    }

    /// The transcript note for this attempt, given the cause already explained this turn.
    /// The first failure is explained in full; later attempts are noted only when the cause
    /// changes (the status line shows each wait). `stop_key` is empty when interrupt is unbound.
    pub(in crate::app) fn note_text(
        &self,
        explained: Option<&str>,
        stop_key: &str,
    ) -> Option<String> {
        let stop = if stop_key.trim().is_empty() {
            "interrupt"
        } else {
            stop_key
        };
        match explained {
            None => Some(format!(
                "The model request failed ({}). Dial allows up to {} total attempts; /retry skips the wait, {stop} stops.",
                self.cause, self.max
            )),
            Some(previous) if previous != self.cause_key() => Some(format!(
                "Attempt {} of {} failed differently ({}).",
                self.attempt - 1,
                self.max,
                self.cause
            )),
            Some(_) => None,
        }
    }

    /// The one line that closes a retry explanation once the request finally succeeds.
    pub(in crate::app) fn recovered_text(attempt: u32) -> String {
        format!("The model request succeeded on attempt {attempt}; the turn continues.")
    }
}
