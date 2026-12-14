//! What a delegated session did, read from its journal: the tool it is running, its last tool
//! calls, its latest check verdict, the files it changed and its last words. Everything here is
//! session output, so it is kept short and handed to Companion only as untrusted data.

use dial_desktop_companion::mind::Progress;
use serde_json::Value;
use std::collections::{HashSet, VecDeque};

/// Tool calls kept for the "recent tools" fact and to find the running one.
const KEPT_TOOLS: usize = 8;
/// File names kept; the total is counted separately.
const KEPT_FILES: usize = 8;
/// Characters of session text kept per fact before the renderer clips it further.
const KEPT_TEXT: usize = 400;

#[derive(Debug)]
struct ToolCall {
    key: String,
    label: String,
    summary: String,
    phase: String,
    seq: u64,
}

/// Facts accumulated from one session journal, fed record by record as it grows.
#[derive(Debug, Default)]
pub(super) struct JournalProgress {
    seq: u64,
    cwd: Option<String>,
    tools: VecDeque<ToolCall>,
    /// The latest non-tool step that is still going ("thinking", "writing a reply").
    activity: Option<(String, u64)>,
    /// How the latest turn ended, cleared when a new user turn starts.
    turn_end: Option<(String, u64)>,
    verdict: Option<String>,
    files: VecDeque<String>,
    files_total: usize,
    last_text: Option<String>,
    user_turns: u64,
    turn: Option<String>,
    checkpoint: Option<u64>,
    session: Option<String>,
    admitted: Option<String>,
    awaiting_user: bool,
    seen_runs: HashSet<String>,
    children: HashSet<String>,
    report: Option<String>,
    outcome: Option<(String, String)>,
}

/// The facts one look at a journal yields, before live state from the engine is added.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Snapshot {
    /// The running tool with a short argument summary, or the latest other step.
    pub step: Option<String>,
    pub progress: Progress,
    pub user_turns: u64,
    /// Durable run id, or the original user record id on legacy engines.
    pub turn: Option<String>,
    pub admitted: Option<String>,
    pub children_running: bool,
    pub tool_running: bool,
    pub outcome: Option<(String, String)>,
}

impl JournalProgress {
    /// Feed one complete journal line. Records that cannot matter are skipped before parsing.
    pub(super) fn feed(&mut self, line: &[u8]) {
        let Ok(text) = std::str::from_utf8(line) else {
            return;
        };
        // State patches may be large. Only admission and settlement controls carry
        // lifecycle authority; ordinary restored state can contain older summaries.
        if text.contains("\"role\":\"dial_state\"")
            && !text.contains("\"run_start\"")
            && !text.contains("\"settled_turn\"")
        {
            return;
        }
        let relevant = text.contains("\"runtime\"")
            || text.contains("\"session\"")
            || text.contains("\"role\"");
        if !relevant {
            return;
        }
        let Ok(record) = serde_json::from_str::<Value>(text) else {
            return;
        };
        self.seq += 1;
        match record["type"].as_str() {
            Some("session") => {
                self.session = record["id"].as_str().map(str::to_owned);
                if let Some(cwd) = record["cwd"].as_str() {
                    self.cwd = Some(cwd.to_owned());
                }
            }
            Some("message") if record["message"]["role"] == "dial_state" => {
                let message = &record["message"];
                let start = &message["run_start"];
                if let Some(run) = start["run_id"].as_str()
                    && start["version"] == 1
                    && start["session_id"].as_str() == self.session.as_deref()
                    && !run.is_empty()
                    && !self.seen_runs.contains(run)
                {
                    self.begin_turn(run.to_owned());
                    self.admitted = Some(run.to_owned());
                    self.awaiting_user = true;
                }
                if message["settled_turn"] == true {
                    let data = message["patch"]
                        .get("turn_summary")
                        .unwrap_or(&message["state"]["turn_summary"]);
                    if data["run_id"].as_str() == self.admitted.as_deref()
                        && (self.admitted.is_none() || data["run_receipt_version"] == 1)
                    {
                        self.complete(data, "");
                    }
                }
            }
            Some("message") if record["message"]["role"] == "user" => {
                let message = &record["message"];
                if message.get("dial_worker_result").is_some()
                    || [
                        "dial_transient",
                        "dial_portable_rules",
                        "dial_context_notes",
                        "dial_context_rollover",
                        "dial_companion_notice",
                    ]
                    .iter()
                    .any(|key| message[*key] == true)
                {
                    return;
                }
                if !self.awaiting_user {
                    self.begin_turn(
                        record["id"].as_str().map_or_else(
                            || format!("ordinal:{}", self.user_turns + 1),
                            str::to_owned,
                        ),
                    );
                    self.admitted = None;
                }
                self.awaiting_user = false;
                self.checkpoint = message["dial_checkpoint"]["turn"].as_u64();
            }
            Some("message") if self.user_turns != 0 && record["message"]["role"] == "assistant" => {
                if let Some(text) = record["message"]["content"]
                    .as_str()
                    .filter(|t| !t.trim().is_empty())
                {
                    self.report = Some(clip(text, 4000));
                }
            }
            Some("runtime") => self.runtime(&record["node"]),
            _ => {}
        }
    }

    pub(super) fn superseded(&self, run: &str) -> bool {
        self.turn.as_deref() != Some(run) && self.seen_runs.contains(run)
    }

    fn begin_turn(&mut self, id: String) {
        self.user_turns += 1;
        self.seen_runs.insert(id.clone());
        self.turn = Some(id);
        self.checkpoint = None;
        self.tools.clear();
        self.last_text = None;
        self.verdict = None;
        self.files.clear();
        self.files_total = 0;
        self.report = None;
        self.outcome = None;
        self.turn_end = None;
        self.activity = None;
    }

    fn runtime(&mut self, node: &Value) {
        let result = &node["result"];
        let phase = result["phase"].as_str().unwrap_or("running");
        let running = phase == "running";
        match node["kind"].as_str() {
            Some("worker") => {
                if let Some(id) = node["id"].as_str() {
                    if matches!(phase, "running" | "queued" | "starting") {
                        self.children.insert(id.to_owned());
                    } else if super::delegation_outcome(phase, None).is_some() {
                        self.children.remove(id);
                    }
                }
            }
            Some("tool") => self.tool(node, phase),
            Some("reasoning") => self.activity_step(running, "thinking"),
            Some("inference") => self.activity_step(running, "waiting for the model"),
            Some("assistant") => {
                self.activity_step(running, "writing a reply");
                if let Some(text) = result["text"].as_str().filter(|t| !t.trim().is_empty()) {
                    self.last_text = Some(clip(text, KEPT_TEXT));
                    if self.user_turns != 0 {
                        self.report = Some(clip(text, 4000));
                    }
                }
            }
            // A runtime presentation is only a fallback on journals without durable runs.
            Some("completion")
                if self.admitted.is_none() && node["result"]["data"]["run_id"].is_null() =>
            {
                self.complete(&node["result"]["data"], phase)
            }
            _ => {}
        }
    }

    fn complete(&mut self, data: &Value, phase: &str) {
        if self.outcome.is_some() {
            return;
        }
        if self
            .checkpoint
            .zip(data["checkpoint_turn"].as_u64())
            .is_some_and(|(current, end)| current != end)
        {
            return;
        }
        for path in data["changed_files"].as_array().into_iter().flatten() {
            if let Some(path) = path.as_str().or_else(|| path["path"].as_str()) {
                self.file(path);
            }
        }
        let outcome = data["outcome"]
            .as_str()
            .or_else(|| data["changeset"]["outcome"].as_str())
            .unwrap_or(phase);
        let outcome = if data["step_limit"] == true && outcome == "completed" {
            "incomplete"
        } else {
            outcome
        };
        let mut end = format!("turn ended ({outcome})");
        if let Some(error) = data["error"].as_str().filter(|e| !e.trim().is_empty()) {
            end.push_str(": ");
            end.push_str(&clip(error, 160));
        }
        if self.user_turns != 0 && self.outcome.is_none() {
            self.outcome = super::delegation_outcome(
                outcome,
                data["error"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .or(self.report.as_deref()),
            );
        }
        self.turn_end = Some((end, self.seq));
        self.activity = None;
        // A finished turn runs nothing; a tool still marked running was cut off.
        for tool in &mut self.tools {
            if tool.phase == "running" || tool.phase == "needs_input" {
                tool.phase = "interrupted".into();
            }
        }
    }
    fn activity_step(&mut self, running: bool, step: &str) {
        if running {
            self.activity = Some((step.to_owned(), self.seq));
        } else if self.activity.as_ref().is_some_and(|(s, _)| s == step) {
            self.activity = None;
        }
    }

    fn tool(&mut self, node: &Value, phase: &str) {
        let label = node["label"].as_str().unwrap_or("tool").to_owned();
        let key = node["call_id"]
            .as_str()
            .or_else(|| node["id"].as_str())
            .unwrap_or_default()
            .to_owned();
        let presentation = &node["presentation"];
        let target = presentation["target"].as_str().unwrap_or_default();
        let summary = if target.trim().is_empty() {
            label.clone()
        } else {
            format!("{label}: {}", clip(target, 80))
        };
        let seq = self.seq;
        match self.tools.iter_mut().find(|tool| tool.key == key) {
            Some(tool) => {
                tool.phase = phase.to_owned();
                tool.summary = summary;
                tool.seq = seq;
            }
            None => {
                self.tools.push_back(ToolCall {
                    key,
                    label: label.clone(),
                    summary,
                    phase: phase.to_owned(),
                    seq,
                });
                while self.tools.len() > KEPT_TOOLS {
                    self.tools.pop_front();
                }
            }
        }
        if phase == "running" || phase == "needs_input" {
            return;
        }
        let result = &node["result"];
        let changed = result["execution"]["changed_paths"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str);
        for path in changed {
            self.file(path);
        }
        if let Some(verdict) = verdict(&label, target, presentation, result, phase) {
            self.verdict = Some(verdict);
        }
    }

    fn file(&mut self, path: &str) {
        let path = match &self.cwd {
            Some(cwd) => path
                .strip_prefix(cwd.as_str())
                .map(|rest| rest.trim_start_matches('/'))
                .filter(|rest| !rest.is_empty())
                .unwrap_or(path),
            None => path,
        };
        if let Some(at) = self.files.iter().position(|seen| seen == path) {
            let seen = self.files.remove(at).unwrap_or_default();
            self.files.push_back(seen);
            return;
        }
        self.files_total += 1;
        self.files.push_back(path.to_owned());
        while self.files.len() > KEPT_FILES {
            self.files.pop_front();
        }
    }

    pub(super) fn snapshot(&self) -> Snapshot {
        let waiting = |tool: &&ToolCall| tool.phase == "running" || tool.phase == "needs_input";
        let running: Vec<&ToolCall> = self.tools.iter().filter(waiting).collect();
        let step = if let Some(latest) = running.iter().max_by_key(|tool| tool.seq) {
            let more = running.len() - 1;
            let verb = if latest.phase == "needs_input" {
                "waiting for input on"
            } else {
                "running"
            };
            Some(if more > 0 {
                format!("{verb} {} (+{more} more running)", latest.summary)
            } else {
                format!("{verb} {}", latest.summary)
            })
        } else {
            let last_tool = self
                .tools
                .back()
                .map(|tool| (format!("after {}", tool.summary), tool.seq));
            [self.activity.clone(), self.turn_end.clone(), last_tool]
                .into_iter()
                .flatten()
                .max_by_key(|(_, seq)| *seq)
                .map(|(step, _)| step)
        };
        let pending = running
            .iter()
            .rev()
            .find(|tool| tool.phase == "needs_input" || tool.label == "ask")
            .map(|tool| format!("question: {}", tool.summary));
        let recent_tools = self
            .tools
            .iter()
            .rev()
            .take(3)
            .rev()
            .map(|tool| {
                let outcome = match tool.phase.as_str() {
                    "completed" | "answered" => "ok",
                    other => other,
                };
                format!("{} → {outcome}", tool.summary)
            })
            .collect();
        Snapshot {
            step,
            user_turns: self.user_turns,
            turn: self.turn.clone(),
            admitted: self.admitted.clone(),
            children_running: !self.children.is_empty(),
            tool_running: !running.is_empty(),
            outcome: self
                .outcome
                .clone()
                .filter(|(state, _)| state != "done" || self.children.is_empty()),
            progress: Progress {
                recent_tools,
                verdict: self.verdict.clone(),
                files_modified: self.files.iter().cloned().collect(),
                files_total: self.files_total,
                pending,
                last_text: self.last_text.clone(),
            },
        }
    }
}

fn clip(text: &str, limit: usize) -> String {
    let plain = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match plain.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &plain[..end]),
        None => plain,
    }
}

/// Words that make a shell command a check, test or build.
const CHECK_WORDS: &[&str] = &[
    "test",
    "check",
    "build",
    "clippy",
    "lint",
    "tsc",
    "typecheck",
    "pytest",
    "vitest",
    "jest",
    "fmt",
];

/// A finished `verify` call, or a shell command that runs a check, as one verdict line.
fn verdict(
    label: &str,
    target: &str,
    presentation: &Value,
    result: &Value,
    phase: &str,
) -> Option<String> {
    let name = clip(target, 60);
    if label == "verify" {
        let counts = &result["data"]["counts"];
        let passed = counts["passed"].as_u64();
        let failed = counts["failed"].as_u64();
        let first = result["data"]["results"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| item["status"].as_str().is_some_and(|s| s != "passed"))
            .and_then(|item| item["name"].as_str())
            .map(|name| clip(name, 100));
        let ok = phase == "completed" && failed.unwrap_or(0) == 0;
        let first = first.or_else(|| {
            (!ok)
                .then(|| first_error(result["text"].as_str()?))
                .flatten()
        });
        return Some(render("verify", &name, ok, passed, failed, first));
    }
    let shell = matches!(label, "bash" | "shell" | "run") || presentation["tone"] == "shell";
    let lowered = target.to_ascii_lowercase();
    if !shell || !CHECK_WORDS.iter().any(|word| lowered.contains(word)) {
        return None;
    }
    let text = result["text"].as_str().unwrap_or_default();
    let exit = result["data"]["process"]["exit_code"]
        .as_i64()
        .or_else(|| result["execution"]["process"]["exit_code"].as_i64())
        .or_else(|| exit_line(text));
    let (passed, failed) = counts(text);
    let ok = match exit {
        Some(code) => code == 0 && failed.unwrap_or(0) == 0,
        None => phase == "completed" && failed.unwrap_or(0) == 0,
    };
    let first = (!ok).then(|| first_failure(text)).flatten();
    Some(render("run", &name, ok, passed, failed, first))
}

fn render(
    kind: &str,
    name: &str,
    ok: bool,
    passed: Option<u64>,
    failed: Option<u64>,
    first: Option<String>,
) -> String {
    let mut line = format!("{kind} {name}: {}", if ok { "passed" } else { "failed" });
    if passed.is_some() || failed.is_some() {
        let count = |n: Option<u64>| n.map_or_else(|| "unknown".to_owned(), |n| n.to_string());
        line.push_str(&format!(
            " ({} passed, {} failed)",
            count(passed),
            count(failed)
        ));
    }
    if let Some(first) = first {
        line.push_str("; first failure: ");
        line.push_str(&first);
    }
    line
}

fn exit_line(text: &str) -> Option<i64> {
    text.lines().rev().find_map(|line| {
        line.trim()
            .strip_prefix("[exit code: ")?
            .strip_suffix(']')?
            .parse()
            .ok()
    })
}

/// The number before `word` in `segment`, as in "12 passed".
fn number_before(segment: &str, word: &str) -> Option<u64> {
    let at = segment.find(word)?;
    segment[..at]
        .split_whitespace()
        .last()?
        .trim_matches(|c: char| !c.is_ascii_digit())
        .parse()
        .ok()
}

/// Pass and fail counts summed over cargo, node, pytest and vitest summary lines.
fn counts(text: &str) -> (Option<u64>, Option<u64>) {
    let (mut passed, mut failed) = (None::<u64>, None::<u64>);
    let add = |slot: &mut Option<u64>, n: Option<u64>| {
        if let Some(n) = n {
            *slot = Some(slot.unwrap_or(0) + n);
        }
    };
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("test result:") {
            add(&mut passed, number_before(rest, " passed"));
            add(&mut failed, number_before(rest, " failed"));
        } else if let Some(n) = line
            .strip_prefix("ℹ pass ")
            .or_else(|| line.strip_prefix("# pass "))
        {
            add(&mut passed, n.trim().parse().ok());
        } else if let Some(n) = line
            .strip_prefix("ℹ fail ")
            .or_else(|| line.strip_prefix("# fail "))
        {
            add(&mut failed, n.trim().parse().ok());
        } else if line.starts_with("Tests ") || (line.starts_with('=') && line.contains(" in ")) {
            // vitest "Tests  3 failed | 9 passed (12)"; pytest "=== 1 failed, 9 passed in 0.1s ==="
            add(&mut passed, number_before(line, " passed"));
            add(&mut failed, number_before(line, " failed"));
        }
    }
    (passed, failed)
}

/// The first failing test name in the output, else the first error line.
fn first_failure(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        let name = line
            .strip_prefix("---- ")
            .and_then(|rest| rest.strip_suffix(" stdout ----"))
            .or_else(|| {
                line.strip_prefix("test ")
                    .and_then(|rest| rest.strip_suffix(" ... FAILED"))
            })
            .or_else(|| {
                line.strip_prefix("✖ ")
                    .map(|rest| rest.split(" (").next().unwrap_or(rest))
            })
            .or_else(|| {
                line.strip_prefix("FAILED ")
                    .map(|rest| rest.split(" - ").next().unwrap_or(rest))
            })
            .or_else(|| {
                line.strip_prefix("× ")
                    .or_else(|| line.strip_prefix("FAIL "))
            });
        if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
            return Some(clip(name, 100));
        }
    }
    first_error(text)
}

fn first_error(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| {
            let lower = line.to_ascii_lowercase();
            lower.starts_with("error") || lower.contains("error:") || lower.contains("panicked at")
        })
        .map(|line| clip(line, 140))
}

#[cfg(test)]
#[path = "progress_tests.rs"]
mod tests;
