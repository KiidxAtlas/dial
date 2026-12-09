//! The `todo` tool: the live task list the agent keeps while working on a multi-step job.
//!
//! State machine: `pending -> in_progress -> completed | abandoned`; any open task may instead be
//! `blocked` with a reason. Whenever a task is pending, exactly one task is `in_progress`: closing
//! the active task starts the earliest pending one, so the list always says what the agent is doing
//! now and the common step ("done, next") is a single call. Tasks may carry a phase label that
//! groups them in the rendered list. The list is session state; `snapshot`/`restore` persist it.
//! Resolved work does not pile up: every mutation prunes closed tasks beyond a short recent tail.
use crate::runtime::tool_output::ToolOutput;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub const MAX_TASKS: usize = 50;
pub const MAX_CONTENT_CHARS: usize = 200;
pub const MAX_PHASE_CHARS: usize = 60;
pub const MAX_FINDING_CHARS: usize = 4_000;
pub const MAX_REASON_CHARS: usize = 4_000;
const MAX_LATE_FINDINGS: usize = 8;

/// How many completed or abandoned tasks stay listed as context; older closed tasks are pruned.
pub const KEEP_CLOSED: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    InProgress,
    Completed,
    Abandoned,
    Blocked,
}

impl Status {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "pending" => Some(Self::Pending),
            "in_progress" => Some(Self::InProgress),
            "completed" => Some(Self::Completed),
            "abandoned" => Some(Self::Abandoned),
            _ => None,
        }
    }

    fn marker(self) -> &'static str {
        match self {
            Self::Pending => "[ ]",
            Self::InProgress => "[~]",
            Self::Completed => "[x]",
            Self::Abandoned => "[-]",
            Self::Blocked => "[!]",
        }
    }

    /// Work the agent still owes: everything not completed or abandoned.
    pub fn is_open(self) -> bool {
        matches!(self, Self::Pending | Self::InProgress | Self::Blocked)
    }
}

/// Planning records are not user-authored acceptance criteria. Durable required deliverables
/// belong to `working_state`; optional follow-ups never block delivery or start automatically.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Step,
    FollowUp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    /// Stable identity for a step created by `record_finding`, independent of its list position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    pub content: String,
    pub status: Status,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    /// Why a blocked task is blocked or why a task was abandoned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// A concrete question to resolve before implementation, rather than an implementation step.
    #[serde(default)]
    pub investigation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    late_findings: Vec<LateFinding>,
    // Controller provenance: persisted separately from model-visible and UI task records.
    #[serde(skip)]
    instruction_entry: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LateFinding {
    finding: String,
    evidence: Vec<String>,
    follow_up: String,
    // Older snapshots contain only the title. Do not guess which task it referred to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    follow_up_id: Option<String>,
}

impl LateFinding {
    fn same_observation(&self, other: &Self) -> bool {
        self.finding == other.finding
            && self.evidence == other.evidence
            && self.follow_up == other.follow_up
    }

    fn validate(&mut self) -> Result<(), String> {
        self.finding = clean_text(&self.finding, MAX_FINDING_CHARS, "finding")?;
        if !(1..=4).contains(&self.evidence.len()) {
            return Err("record_finding needs 1-4 evidence references".into());
        }
        for reference in &mut self.evidence {
            *reference = clean_text(reference, 240, "evidence reference")?;
        }
        self.follow_up = clean_text(&self.follow_up, MAX_CONTENT_CHARS, "task content")?;
        Ok(())
    }
}

impl Task {
    pub(in crate::agent) fn belongs_to_instruction(&self, entry: Option<&str>) -> bool {
        self.instruction_entry.as_deref() == entry
    }

    /// `N. content`, with the blocker or abandonment reason when there is one.
    pub fn label(&self, number: usize) -> String {
        let kind = if self.kind == Kind::FollowUp {
            " [optional follow-up]"
        } else {
            ""
        };
        let label = format!("{number}. {}{kind}", self.content);
        match (&self.note, self.status) {
            (Some(note), Status::Blocked) => format!("{label} (blocked: {note})"),
            (Some(note), Status::Abandoned) => format!("{label} (dropped: {note})"),
            _ => label,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TodoList {
    tasks: Vec<Task>,
}

fn fail(text: impl Into<String>) -> ToolOutput {
    ToolOutput {
        execution: Default::default(),
        data: None,
        text: text.into(),
        is_error: true,
    }
}

/// One line, control characters dropped, whitespace collapsed. Task text is model-written and is
/// rendered back into prompts and terminals, so it must not carry newlines or escape sequences.
fn clean_text(raw: &str, limit: usize, what: &str) -> Result<String, String> {
    let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    if text.is_empty() {
        return Err(format!("{what} must not be empty"));
    }
    if text.chars().count() > limit {
        return Err(format!(
            "{what} is {} chars; the limit is {limit}. Shorten it",
            text.chars().count()
        ));
    }
    Ok(text)
}

fn check_tasks(tasks: &[Task]) -> Result<(), String> {
    if tasks.len() > MAX_TASKS {
        return Err(format!(
            "{} tasks; the limit is {MAX_TASKS}. Merge or drop finished work",
            tasks.len()
        ));
    }
    let active = tasks
        .iter()
        .filter(|t| t.status == Status::InProgress)
        .count();
    if active > 1 {
        return Err(format!(
            "{active} tasks are in_progress; at most one task may be in_progress at a time"
        ));
    }
    let mut by_id = HashMap::new();
    for (slot, task) in tasks.iter().enumerate() {
        if let Some(id) = task.id.as_deref()
            && (id.len() != 32
                || !id.bytes().all(|byte| byte.is_ascii_hexdigit())
                || by_id.insert(id, (slot, task)).is_some())
        {
            return Err("invalid or duplicate plan step ID".into());
        }
    }
    let mut linked = HashSet::new();
    for (slot, task) in tasks.iter().enumerate() {
        for late in &task.late_findings {
            if let Some(id) = late.follow_up_id.as_deref()
                && (!linked.insert(id)
                    || !by_id.get(id).is_some_and(|&(target, step)| {
                        target > slot && step.kind == Kind::Step && step.content == late.follow_up
                    }))
            {
                return Err("invalid late-finding follow-up link".into());
            }
        }
    }
    Ok(())
}

const OPS_HINT: &str = "Use one call such as {\"op\":\"set\",\"tasks\":[{\"content\":\"...\"}]}, {\"op\":\"done\"}, or {\"op\":\"view\"}.";
const TOP_KEYS: &[&str] = &["op", "tasks", "index", "reason", "finding", "evidence"];
const ITEM_KEYS: &[&str] = &["content", "status", "phase", "investigation", "kind"];

/// Parse `tasks` for `set`/`append`. A task without `phase` inherits the phase of the task before it
/// (`inherited` for the first), so a phase is named once at the head of its group.
fn parse_items(args: &Value, op: &str, mut inherited: Option<String>) -> Result<Vec<Task>, String> {
    let items = args.get("tasks").and_then(Value::as_array).ok_or_else(|| {
        format!("op \"{op}\" needs \"tasks\": [{{\"content\": ..., \"phase\": ...}}]")
    })?;
    let mut tasks = Vec::with_capacity(items.len().min(MAX_TASKS + 1));
    for (i, item) in items.iter().enumerate() {
        let n = i + 1;
        if let Some(key) = item
            .as_object()
            .and_then(|obj| obj.keys().find(|key| !ITEM_KEYS.contains(&key.as_str())))
        {
            return Err(format!(
                "task {n}: unknown key {key:?}. Allowed keys: content, status, phase, investigation, kind. Example: {{\"content\":\"...\"}}"
            ));
        }
        let raw = item
            .get("content")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("task {n}: missing string \"content\""))?;
        let content = clean_text(raw, MAX_CONTENT_CHARS, "task content")
            .map_err(|e| format!("task {n}: {e}"))?;
        let status = match item.get("status") {
            None | Some(Value::Null) => Status::Pending,
            Some(v) => v.as_str().and_then(Status::parse)
                .ok_or_else(|| format!("task {n}: status must be pending, in_progress, completed or abandoned (use op=block for blockers)"))?,
        };
        if let Some(raw) = item.get("phase").and_then(Value::as_str) {
            inherited = Some(
                clean_text(raw, MAX_PHASE_CHARS, "phase").map_err(|e| format!("task {n}: {e}"))?,
            );
        }
        let investigation = match item.get("investigation") {
            None | Some(Value::Null) => false,
            Some(value) => value.as_bool().ok_or("investigation must be a boolean")?,
        };
        let kind = match item.get("kind").filter(|value| !value.is_null()) {
            None => Kind::Step,
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|_| format!("task {n}: kind must be step or follow_up"))?,
        };
        tasks.push(Task {
            content,
            id: None,
            status,
            kind,
            phase: inherited.clone(),
            note: None,
            investigation,
            finding: None,
            evidence: Vec::new(),
            late_findings: Vec::new(),
            instruction_entry: None,
        });
    }
    Ok(tasks)
}

/// The 0-based slot `index` names, or the active task when `index` is absent and `active` allows it.
fn target(args: &Value, tasks: &[Task], op: &str, active: bool) -> Result<usize, String> {
    match args.get("index") {
        None | Some(Value::Null) if active => {
            if let Some(slot) = tasks.iter().position(|t| t.status == Status::InProgress) {
                return Ok(slot);
            }
            let mut open = tasks
                .iter()
                .enumerate()
                .filter(|(_, t)| t.status.is_open())
                .map(|(slot, _)| slot);
            match (open.next(), open.next()) {
                (Some(slot), None) => Ok(slot),
                _ => Err(format!(
                    "no task is in_progress; give op \"{op}\" an \"index\" (example: {{\"op\":\"{op}\",\"index\":1}})"
                )),
            }
        }
        None | Some(Value::Null) => Err(format!(
            "op \"{op}\" needs \"index\": the task number shown in the list"
        )),
        Some(value) => {
            let index = value
                .as_u64()
                .ok_or("\"index\" must be a positive integer (the number shown in the list)")?;
            usize::try_from(index)
                .ok()
                .and_then(|i| i.checked_sub(1))
                .filter(|i| *i < tasks.len())
                .ok_or_else(|| format!("no task {index}: the list has {} task(s)", tasks.len()))
        }
    }
}

fn reason(args: &Value) -> Result<Option<String>, String> {
    match args.get("reason").and_then(Value::as_str) {
        None => Ok(None),
        Some(raw) => clean_text(raw, MAX_REASON_CHARS, "reason").map(Some),
    }
}

fn finding(args: &Value) -> Result<(Option<String>, Vec<String>), String> {
    let answer = args
        .get("finding")
        .filter(|value| !value.is_null())
        .map(|value| {
            clean_text(
                value.as_str().ok_or("finding must be a string")?,
                MAX_FINDING_CHARS,
                "finding",
            )
        })
        .transpose()?;
    let evidence = match args.get("evidence").filter(|value| !value.is_null()) {
        None => Vec::new(),
        Some(value) => {
            let refs = value
                .as_array()
                .filter(|refs| !refs.is_empty() && refs.len() <= 4)
                .ok_or("evidence must contain 1-4 string references")?;
            refs.iter()
                .map(|reference| {
                    clean_text(
                        reference
                            .as_str()
                            .ok_or("evidence references must be strings")?,
                        240,
                        "evidence reference",
                    )
                })
                .collect::<Result<Vec<_>, _>>()?
        }
    };
    Ok((answer, evidence))
}

impl TodoList {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn tasks(&self) -> &[Task] {
        &self.tasks
    }

    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    /// Whether any task is still owed (pending, in progress or blocked).
    pub fn has_open(&self) -> bool {
        self.tasks.iter().any(|t| t.status.is_open())
    }

    /// Only execution steps can block a completion claim. Follow-ups are retained separately.
    pub fn blocked_steps(&self) -> impl Iterator<Item = &Task> {
        self.tasks
            .iter()
            .filter(|task| task.status == Status::Blocked && task.kind == Kind::Step)
    }

    /// `(closed, total)`: completed or abandoned tasks against all tasks.
    pub fn progress(&self) -> (usize, usize) {
        (
            self.tasks.iter().filter(|t| !t.status.is_open()).count(),
            self.tasks.len(),
        )
    }

    fn follow_up_label(&self, late: &LateFinding) -> String {
        late.follow_up_id
            .as_ref()
            .and_then(|id| {
                self.tasks
                    .iter()
                    .position(|task| task.id.as_ref() == Some(id))
            })
            .map_or_else(
                || late.follow_up.clone(),
                |slot| format!("{}. {}", slot + 1, late.follow_up),
            )
    }

    /// Checkbox list, one numbered task per line: `[ ]` pending, `[~]` in progress, `[x]` done,
    /// `[-]` abandoned, `[!]` blocked. Phased tasks are grouped under `Phase:` headings and indented;
    /// numbering is global so it always matches `index`. Empty string for an empty list.
    pub fn render(&self) -> String {
        let phased = self.tasks.iter().any(|t| t.phase.is_some());
        let mut out = Vec::with_capacity(self.tasks.len() * 2);
        let mut current: Option<&str> = None;
        for (i, task) in self.tasks.iter().enumerate() {
            if phased && (i == 0 || task.phase.as_deref() != current) {
                current = task.phase.as_deref();
                out.push(format!("{}:", current.unwrap_or("Other")));
            }
            let indent = if phased { "  " } else { "" };
            out.push(format!(
                "{indent}{} {}",
                task.status.marker(),
                task.label(i + 1)
            ));
            if let Some(finding) = &task.finding {
                out.push(format!(
                    "{indent}  Finding: {finding} [{}]",
                    task.evidence.join("; ")
                ));
            }
            for late in &task.late_findings {
                out.push(format!(
                    "{indent}  Late finding: {} [{}] → {}",
                    late.finding,
                    late.evidence.join("; "),
                    self.follow_up_label(late)
                ));
            }
        }
        out.join("\n")
    }

    /// Complete the active progress entry without an index or a proof payload.
    pub fn completion_hint(&self) -> Option<Value> {
        self.tasks
            .iter()
            .any(|t| t.status == Status::InProgress)
            .then(|| json!({"op":"done"}))
    }

    /// Current step plus a bounded tail of investigation findings. Ordinary single-step lists
    /// need no reminder. Appended transiently to mid-turn requests to preserve the cached prefix.
    /// Final replies never close steps, so the focus always asks for an explicit plan update.
    pub fn focus(&self) -> Option<String> {
        if self.tasks.len() < 2 && !self.tasks.iter().any(|t| t.investigation) {
            return None;
        }
        let slot = self
            .tasks
            .iter()
            .position(|t| t.status == Status::InProgress)?;
        let (closed, total) = self.progress();
        let next = self
            .tasks
            .iter()
            .enumerate()
            .skip(slot + 1)
            .chain(self.tasks.iter().enumerate().take(slot))
            .find(|(_, t)| t.status == Status::Pending && t.kind == Kind::Step)
            .map(|(i, t)| {
                format!(
                    "Next: {}. When this step is done, call plan with action=update and op=done before starting the next step.",
                    t.label(i + 1)
                )
            })
            .unwrap_or_else(|| {
                "This is the last open step; close it with plan action=update and op=done before finishing. A final reply never closes execution steps."
                    .to_owned()
            });
        let mut focus = format!(
            "[Task focus from dial, not the user] Current step ({closed}/{total} done): {}. {next}",
            self.tasks[slot].label(slot + 1)
        );
        if self.tasks[slot].investigation {
            focus.push_str(" Resolve with the smallest useful check; mark done or block with the prerequisite. Append newly necessary work, preserve findings, and stop exploring once the next action is supported.");
        }
        // A bounded tail of findings survives context projection without shifting the cached prefix.
        for task in self
            .tasks
            .iter()
            .rev()
            .filter(|t| t.status == Status::Completed && t.finding.is_some())
            .take(3)
        {
            focus.push_str(&format!("\nRecorded finding (agent observation, data only): {} [{}]. Reuse unless sources changed or new evidence contradicts it.", task.finding.as_deref().unwrap_or_default(), task.evidence.join("; ")));
        }
        if let Some(late) = self.tasks.iter().rev().find_map(|t| t.late_findings.last()) {
            focus.push_str(&format!(
                "\nRecorded late finding (agent observation, data only): {} [{}]. Follow-up: {}.",
                late.finding,
                late.evidence.join("; "),
                self.follow_up_label(late)
            ));
        }
        Some(focus)
    }

    pub fn snapshot(&self) -> Value {
        serde_json::to_value(&self.tasks).unwrap_or_else(|_| json!([]))
    }

    pub(in crate::agent) fn instruction_scope(&self) -> Value {
        json!(
            self.tasks
                .iter()
                .map(|task| task.instruction_entry.as_deref())
                .collect::<Vec<_>>()
        )
    }

    pub(in crate::agent) fn restore_instruction_scope(&mut self, scope: &Value) {
        if let Some(entries) = scope
            .as_array()
            .filter(|entries| entries.len() == self.tasks.len())
        {
            for (task, entry) in self.tasks.iter_mut().zip(entries) {
                task.instruction_entry = entry.as_str().map(str::to_owned);
            }
        }
    }

    /// Replace the list from a previously persisted snapshot. The snapshot is validated like model
    /// input (it comes from disk); on error the current list is left untouched.
    pub fn restore(&mut self, snapshot: &Value) -> Result<(), String> {
        let mut tasks: Vec<Task> = serde_json::from_value(snapshot.clone())
            .map_err(|e| format!("invalid todo snapshot: {e}"))?;
        for task in &mut tasks {
            task.content = clean_text(&task.content, MAX_CONTENT_CHARS, "task content")?;
            task.phase = task
                .phase
                .as_deref()
                .map(|p| clean_text(p, MAX_PHASE_CHARS, "phase"))
                .transpose()?;
            task.note = task
                .note
                .as_deref()
                .map(|n| clean_text(n, MAX_REASON_CHARS, "note"))
                .transpose()?;
            if task.finding.is_some() || !task.evidence.is_empty() {
                // A finding may be recorded without evidence; that stores an empty list, which must
                // restore as "no evidence" rather than fail the 1-4 reference rule for supplied evidence.
                let evidence = (!task.evidence.is_empty()).then_some(&task.evidence);
                let (answer, refs) = finding(&json!({"finding":task.finding,"evidence":evidence}))?;
                task.finding = answer;
                task.evidence = refs;
            }
            if task.late_findings.len() > MAX_LATE_FINDINGS
                || (!task.late_findings.is_empty() && task.status != Status::Completed)
            {
                return Err("invalid late findings on restored task".into());
            }
            for late in &mut task.late_findings {
                late.validate()?;
            }
        }
        prune_closed(&mut tasks);
        check_tasks(&tasks)?;
        self.tasks = tasks;
        Ok(())
    }

    /// Accept the lenient shapes models send: `findings` is `finding`, `task` is `index`,
    /// `done: true` is `op: done`, and a missing `op` is inferred from `tasks`. A `note` becomes
    /// the `finding` of done or the `reason` of drop/block. Other stray keys (a top-level
    /// `status`/`phase`, unknown task fields) change nothing the op does, so they are dropped and
    /// named in the returned notes rather than failing the call. Only `done: true` beside a
    /// different op is refused: the two requests contradict each other.
    pub(in crate::agent) fn normalize_arguments(
        args: &Value,
        plan_empty: bool,
    ) -> Result<(Value, Vec<String>), String> {
        let Some(map) = args.as_object() else {
            return Err(format!("todo arguments must be a JSON object. {OPS_HINT}"));
        };
        let mut map = map.clone();
        map.retain(|_, value| !value.is_null());
        if let Some(value) = map.remove("findings") {
            map.entry("finding".to_string()).or_insert(value);
        }
        if !map.contains_key("index")
            && map.get("task").is_some_and(Value::is_u64)
            && let Some(value) = map.remove("task")
        {
            map.insert("index".to_string(), value);
        }
        if map.get("done") == Some(&Value::Bool(true))
            && map.get("op").is_none_or(|op| op == "done")
        {
            map.remove("done");
            map.insert("op".to_string(), json!("done"));
        }
        if map.contains_key("done") {
            let op = map.get("op").and_then(Value::as_str).unwrap_or("done");
            return Err(format!(
                "unknown key \"done\" beside op \"{op}\": send one op. Corrected call: {{\"op\":\"done\"}} to close the active task, or {}",
                json!({ "op": op })
            ));
        }
        let op = map.get("op").and_then(Value::as_str).map(str::to_owned);
        // A single task written at the top level of set/append.
        if matches!(op.as_deref(), Some("set" | "append") | None)
            && !map.contains_key("tasks")
            && map.get("content").is_some_and(Value::is_string)
        {
            let mut item = serde_json::Map::new();
            for key in ITEM_KEYS {
                if let Some(value) = map.remove(*key) {
                    item.insert((*key).to_string(), value);
                }
            }
            map.insert("tasks".to_string(), Value::Array(vec![Value::Object(item)]));
        }
        if let Some(note) = map.remove("note").or_else(|| map.remove("notes")) {
            let slot = match op.as_deref() {
                Some("drop" | "block") => "reason",
                _ => "finding",
            };
            map.entry(slot.to_string()).or_insert(note);
        }
        let mut ignored: Vec<String> = Vec::new();
        map.retain(|key, _| {
            let keep = TOP_KEYS.contains(&key.as_str());
            if !keep {
                ignored.push(key.clone());
            }
            keep
        });
        if let Some(items) = map.get_mut("tasks").and_then(Value::as_array_mut) {
            for (i, item) in items.iter_mut().enumerate() {
                if let Some(fields) = item.as_object_mut() {
                    fields.retain(|key, _| {
                        let keep = ITEM_KEYS.contains(&key.as_str());
                        if !keep {
                            ignored.push(format!("tasks[{}].{key}", i + 1));
                        }
                        keep
                    });
                }
            }
        }
        if !map.contains_key("op") {
            let op = if !map.contains_key("tasks") {
                return Err(format!("missing \"op\". {OPS_HINT}"));
            } else if plan_empty {
                "set"
            } else {
                "append"
            };
            map.insert("op".to_string(), serde_json::json!(op));
        }
        let notes = if ignored.is_empty() {
            Vec::new()
        } else {
            vec![format!(
                "Ignored {} (not todo fields; allowed: op, tasks, index, reason, finding, evidence).",
                ignored.join(", ")
            )]
        };
        Ok((Value::Object(map), notes))
    }
    pub fn call(&mut self, args: &Value) -> ToolOutput {
        self.call_for_instruction(args, None)
    }

    /// Scope authored or explicitly resumed work to the admitted instruction. Automatic
    /// advancement and unrelated operations must not re-adopt items from an earlier request.
    pub(in crate::agent) fn call_for_instruction(
        &mut self,
        args: &Value,
        entry: Option<&str>,
    ) -> ToolOutput {
        let (args, notes) = match Self::normalize_arguments(args, self.tasks.is_empty()) {
            Ok(normalized) => normalized,
            Err(error) => {
                let mut output = fail(error);
                output.data = Some(json!({"call_form": {"kind": "invalid_arguments"}}));
                return output;
            }
        };
        let mut output = self.call_normalized(&args, entry);
        if !notes.is_empty() {
            output.text = format!("{} {}", notes.join(" "), output.text);
        }
        output
    }

    fn call_normalized(&mut self, args: &Value, entry: Option<&str>) -> ToolOutput {
        let args = args.clone();
        let Some(op) = args.get("op").and_then(Value::as_str) else {
            return fail(format!("missing \"op\". {OPS_HINT}"));
        };
        if op == "view" {
            let text = if self.tasks.is_empty() {
                "No tasks.".to_string()
            } else {
                self.summary()
            };
            return ToolOutput {
                execution: Default::default(),
                data: Some(serde_json::json!({"tasks": self.snapshot()})),
                text,
                is_error: false,
            };
        }
        let mut next = self.tasks.clone();
        let event = match Self::apply(&mut next, op, &args, entry) {
            Ok(event) => event,
            Err(error) => {
                let mut output = fail(format!(
                    "{error}\nNo tasks were changed. Current plan:\n{}\nUse op=done to close the active step, or op=record_finding to append to a completed step.",
                    self.summary()
                ));
                output.data = Some(
                    serde_json::json!({"tasks": self.snapshot(), "completion": self.completion_hint()}),
                );
                return output;
            }
        };
        // Prune before the cap check so accumulated closed work cannot crowd out new tasks; the
        // summary below renders the pruned list, keeping the numbering the model will cite next.
        let archived = prune_closed(&mut next);
        if let Err(error) = check_tasks(&next) {
            return fail(error);
        }
        let started = advance(&mut next);
        self.tasks = next;
        if self.tasks.is_empty() {
            return ToolOutput {
                execution: Default::default(),
                data: Some(serde_json::json!({"tasks": self.snapshot()})),
                text: "Todo list cleared.".into(),
                is_error: false,
            };
        }
        let mut text = event;
        if !archived.is_empty() {
            // The listed numbers shift when closed work is archived; say so, so the next call
            // cites the renumbered list instead of the indices it used before this one.
            text.push_str(&format!(
                " Archived {} oldest closed task(s) from the list ({}); remaining tasks are renumbered.",
                archived.len(),
                archived.join("; ")
            ));
        }
        if let Some(slot) = started {
            text.push_str(&format!(" Started {}.", self.tasks[slot].label(slot + 1)));
        }
        text.push('\n');
        text.push_str(&self.summary());
        ToolOutput {
            execution: Default::default(),
            data: Some(
                serde_json::json!({"tasks": self.snapshot(), "completion": self.completion_hint()}),
            ),
            text,
            is_error: false,
        }
    }

    /// Apply one mutating op to `tasks`; the returned sentence says what changed.
    fn apply(
        tasks: &mut Vec<Task>,
        op: &str,
        args: &Value,
        entry: Option<&str>,
    ) -> Result<String, String> {
        let scope = |task: &mut Task| {
            if task.kind == Kind::Step {
                task.instruction_entry = entry.map(str::to_owned);
            }
        };
        match op {
            "set" => {
                let mut replacement = parse_items(args, op, None)?;
                if replacement.is_empty() {
                    // An explicitly empty full list resets the plan, as before.
                    tasks.clear();
                    return Ok("Todo list cleared.".into());
                }
                replacement.iter_mut().for_each(scope);
                // A replan replaces ordinary unfinished work, not observations or the steps
                // created to act on them. Keep their order and instruction scope.
                tasks.retain(|task| task.status == Status::Completed || task.id.is_some());
                tasks.extend(replacement);
                Ok(format!(
                    "Planned {} task(s), including retained steps.",
                    tasks.len()
                ))
            }
            "append" => {
                let mut added = parse_items(args, op, tasks.last().and_then(|t| t.phase.clone()))?;
                if added.is_empty() {
                    return Err("op \"append\" needs at least one task".into());
                }
                let first = tasks.len() + 1;
                let count = added.len();
                added.iter_mut().for_each(scope);
                tasks.extend(added);
                Ok(if count == 1 {
                    format!("Added task {first}.")
                } else {
                    format!("Added tasks {first}-{}.", first + count - 1)
                })
            }
            "record_finding" => {
                let slot = target(args, tasks, op, false)?;
                let parent = &tasks[slot];
                if parent.status != Status::Completed {
                    return Err("record_finding targets a completed step".into());
                }
                let (answer, evidence) = finding(args)?;
                let answer = answer.ok_or("record_finding needs a finding")?;
                if evidence.is_empty() {
                    return Err("record_finding needs 1-4 evidence references".into());
                }
                let mut added = parse_items(args, op, parent.phase.clone())?;
                if added.len() != 1
                    || added[0].status != Status::Pending
                    || added[0].kind != Kind::Step
                {
                    return Err(
                        "record_finding needs exactly one pending execution step in tasks".into(),
                    );
                }
                let mut late = LateFinding {
                    finding: answer,
                    evidence,
                    follow_up: added[0].content.clone(),
                    follow_up_id: None,
                };
                if parent
                    .late_findings
                    .iter()
                    .any(|prior| prior.same_observation(&late))
                {
                    return Ok(format!(
                        "Task {} already has this late finding and follow-up.",
                        slot + 1
                    ));
                }
                if parent.late_findings.len() >= MAX_LATE_FINDINGS {
                    return Err(format!(
                        "Task {} already has the maximum of {MAX_LATE_FINDINGS} late findings",
                        slot + 1
                    ));
                }
                let id = format!("{:032x}", rand::random::<u128>());
                late.follow_up_id = Some(id.clone());
                added[0].id = Some(id);
                tasks[slot].late_findings.push(late);
                added.iter_mut().for_each(scope);
                tasks.extend(added);
                Ok(format!(
                    "Recorded a late finding on task {} and added task {}.",
                    slot + 1,
                    tasks.len()
                ))
            }
            "start" => {
                let slot = match args.get("index") {
                    None | Some(Value::Null) => tasks
                        .iter()
                        .position(|t| t.status == Status::Pending && t.kind == Kind::Step)
                        .ok_or_else(|| {
                            "no pending task to start; give op \"start\" an \"index\"".to_string()
                        })?,
                    _ => target(args, tasks, op, false)?,
                };
                if !tasks[slot].late_findings.is_empty() {
                    return Err(
                        "task has recorded late findings; work on its follow-up instead".into(),
                    );
                }
                if tasks[slot].status == Status::InProgress {
                    // Restarting the active task would only erase its finding and evidence.
                    return Ok(format!(
                        "Task {} is already in progress; nothing changed. Use op=done when it is finished.",
                        slot + 1
                    ));
                }
                let paused = tasks
                    .iter()
                    .position(|t| t.status == Status::InProgress)
                    .filter(|p| *p != slot);
                let mut event = String::new();
                if let Some(p) = paused {
                    tasks[p].status = Status::Pending;
                    event.push_str(&format!("Paused {}. ", p + 1));
                }
                let task = &mut tasks[slot];
                scope(task);
                task.status = Status::InProgress;
                task.note = None;
                task.finding = None;
                task.evidence.clear();
                event.push_str(&format!("Started {}.", task.label(slot + 1)));
                Ok(event)
            }
            "done" | "drop" | "block" => {
                let slot = target(args, tasks, op, true)?;
                let why = reason(args)?;
                let task = &mut tasks[slot];
                let (status, verb) = match op {
                    "done" => (Status::Completed, "Completed"),
                    "drop" => (Status::Abandoned, "Dropped"),
                    _ => (Status::Blocked, "Blocked"),
                };
                if status != Status::Completed && !task.late_findings.is_empty() {
                    return Err(
                        "task has recorded late findings; update its follow-up instead".into(),
                    );
                }
                if status == Status::Blocked && why.is_none() {
                    return Err(
                        "op \"block\" needs \"reason\": the concrete missing prerequisite".into(),
                    );
                }
                let adopt_blocker = status == Status::Blocked
                    && task.kind == Kind::Step
                    && !task.belongs_to_instruction(entry);
                if task.status == status && !adopt_blocker {
                    return Ok(format!(
                        "Task {} was already {}.",
                        slot + 1,
                        verb.to_lowercase()
                    ));
                }
                if status == Status::Completed
                    && (args.get("finding").is_some() || args.get("evidence").is_some())
                {
                    let (answer, refs) = finding(args)?;
                    task.finding = answer;
                    task.evidence = refs;
                }
                if status == Status::Blocked {
                    scope(task);
                }
                task.status = status;
                task.note = if status == Status::Completed {
                    None
                } else {
                    why
                };
                let because = task
                    .note
                    .as_deref()
                    .map(|note| format!(": {note}"))
                    .unwrap_or_default();
                Ok(format!("{verb} {}. {}{because}.", slot + 1, task.content))
            }
            other => Err(format!(
                "unknown op {other:?}: use set, append, record_finding, start, done, drop, block or view"
            )),
        }
    }

    fn summary(&self) -> String {
        let (closed, total) = self.progress();
        let blocked = self
            .tasks
            .iter()
            .filter(|t| t.status == Status::Blocked)
            .count();
        let blocked = if blocked > 0 {
            format!(", {blocked} blocked")
        } else {
            String::new()
        };
        format!("{closed}/{total} done{blocked}\n{}", self.render())
    }
}

/// Keep the list pointing at current work: with nothing in progress, start the earliest pending task.
fn advance(tasks: &mut [Task]) -> Option<usize> {
    if tasks.iter().any(|t| t.status == Status::InProgress) {
        return None;
    }
    let slot = tasks
        .iter()
        .position(|t| t.status == Status::Pending && t.kind == Kind::Step)?;
    tasks[slot].status = Status::InProgress;
    Some(slot)
}

/// Drop the oldest closed tasks once more than [`KEEP_CLOSED`] are listed, so resolved work makes
/// room for what is current. Open tasks are never touched; the newest closed tasks stay visible.
/// Returns the content of each dropped task, oldest first.
fn prune_closed(tasks: &mut Vec<Task>) -> Vec<String> {
    let closed = tasks.iter().filter(|t| !t.status.is_open()).count();
    if closed <= KEEP_CLOSED {
        return Vec::new();
    }
    let mut drop = closed - KEEP_CLOSED;
    let mut archived = Vec::with_capacity(drop);
    tasks.retain(|t| {
        if t.status.is_open() || drop == 0 {
            true
        } else {
            drop -= 1;
            archived.push(t.content.clone());
            false
        }
    });
    archived
}

/// The `todo` ops that read or write the durable working state (formerly the `working_state`
/// tool) and the `working_state` action each one stands for.
pub const STATE_OPS: [(&str, &str); 3] = [
    ("state_view", "view"),
    ("state_update", "update"),
    ("state_patch", "patch"),
];

/// A `todo` call naming a state op, as the equivalent `working_state` arguments: `action` from
/// the op and the `state` object's fields at the top level. Every other key is carried over
/// unchanged, so validating the result against the working-state schema refuses it. `None` for
/// planning ops.
pub fn state_call(args: &Value) -> Option<Value> {
    let op = args.get("op").and_then(Value::as_str)?;
    let action = STATE_OPS.iter().find(|(name, _)| *name == op)?.1;
    let mut legacy = serde_json::Map::new();
    legacy.insert("action".into(), json!(action));
    for (key, value) in args.as_object()? {
        match (key.as_str(), value) {
            ("op", _) => {}
            ("state", Value::Object(fields)) => {
                legacy.extend(fields.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
            _ => {
                legacy.insert(key.clone(), value.clone());
            }
        }
    }
    Some(Value::Object(legacy))
}

/// The operation a todo call requests, including the accepted `done: true` shorthand. Guards that
/// classify raw todo calls use this so shorthand and canonical calls are treated alike.
pub fn requested_op(args: &Value) -> Option<&str> {
    args.get("op")
        .and_then(Value::as_str)
        .or_else(|| (args.get("done") == Some(&Value::Bool(true))).then_some("done"))
}

/// The `state` object's shape, validated on use against the working-state contract
/// (`working_state::schema`) rather than spelled out in the always-offered schema.
const STATE_DESCRIPTION: &str =
    "goal, decisions, constraints, open_work, evidence, claims, deliverables";

pub fn schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "todo",
            "description": "Plan long work once. Use 1-based indices. done closes the active step and starts the next. Before acting on a late dependency, use record_finding with the completed step's index, finding, evidence and tasks:[{content: next action}]. Pair updates with the next real tool call. Final replies never close steps. state_* retains deliverables across compaction.",
            "parameters": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "op": {"type": "string", "enum": ["set", "append", "start", "done", "drop", "block", "view", "state_view", "state_update", "state_patch", "record_finding"]},
                    "tasks": {
                        "type": "array",
                        "description": "For set (replace ordinary unfinished work; empty resets), append, or record_finding (one pending step)." ,
                        "items": {
                            "type": "object",
                            "properties": {
                                "content": {"type": "string"},
                                "status": {"type": "string", "enum": ["pending", "in_progress", "completed", "abandoned"]},
                                "kind": {"type":"string", "enum":["step","follow_up"], "description":"Execution step (default) or optional follow-up. Follow-ups never block completion or start automatically. Required deliverables belong in state, not planning text."},
                                "phase": {"type": "string"},
                                "investigation": {"type": "boolean", "description": "Legacy label; same lifecycle."}
                            }
                        }
                    },
                    "index": {"type": "integer", "minimum": 1, "description": "1-based task number. start defaults to the first pending task; done/drop/block to the in-progress or only open task."},
                    "reason": {"type": "string", "maxLength": MAX_REASON_CHARS, "description": "block (required) and drop: why, with evidence."},
                    "finding": {"type": "string", "maxLength": MAX_FINDING_CHARS, "description": "Optional answer, ruled-out hypotheses or remaining uncertainty."},
                    "evidence": {"type": "array", "items": {"type": "string"}, "minItems": 1, "maxItems": 4, "description": "Optional file:line, check or artifact references (240 chars each), or an earlier call that already did the step; observations, not proof."},
                    "expected_revision": {"type": "integer", "minimum": 0},
                    "state": {"type": "object", "description": STATE_DESCRIPTION}
                }
            }
        }
    })
}

#[cfg(test)]
mod tests;
