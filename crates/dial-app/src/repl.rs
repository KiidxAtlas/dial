//! Headless output rendering for a client-driven turn. Interactive input belongs to `app`/`tui`.
use std::io::{self, IsTerminal, Write};

mod rpc;

pub struct TerminalUi {
    color: bool,
    streamed: bool,
    turn_streamed: bool,
    writer: Result<crate::output::StdoutWriter, io::Error>,
    write_error: Option<io::Error>,
}
impl Default for TerminalUi {
    fn default() -> Self {
        Self::new()
    }
}
impl TerminalUi {
    pub fn new() -> Self {
        Self {
            color: io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none(),
            streamed: false,
            turn_streamed: false,
            writer: crate::output::StdoutWriter::new(),
            write_error: None,
        }
    }
    pub fn check_output(&self) -> anyhow::Result<()> {
        if let Some(error) = &self.write_error {
            return Err(io::Error::new(error.kind(), error.to_string()).into());
        }
        match &self.writer {
            Err(error) => Err(io::Error::new(error.kind(), error.to_string()).into()),
            Ok(writer) => match writer.failure() {
                Some(error) => Err(error.into()),
                None => Ok(()),
            },
        }
    }
    /// Print mode's exit drain: wait (bounded) until this UI's queued stdout has reached the reader.
    pub fn drain_output(&self) -> io::Result<()> {
        match &self.writer {
            Ok(writer) => writer.drain(Some(std::time::Duration::from_secs(5))),
            Err(error) => Err(io::Error::new(error.kind(), error.to_string())),
        }
    }
    fn write_text(&mut self, bytes: &[u8]) {
        if self.check_output().is_err() {
            return;
        }
        if let Ok(writer) = &self.writer
            && let Err(error) = writer.text(bytes)
        {
            self.write_error = Some(error);
        }
    }
    fn write_json(&mut self, value: &serde_json::Value) -> io::Result<()> {
        match &self.writer {
            Ok(writer) => writer.json(value),
            Err(error) => Err(io::Error::new(error.kind(), error.to_string())),
        }
    }
    fn dim(&self, text: &str) -> String {
        if self.color {
            format!("\x1b[2m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }
    pub fn finish_line(&mut self) {
        if self.streamed {
            self.write_text(b"\n");
            self.streamed = false;
        }
    }
    pub fn turn_streamed(&self) -> bool {
        self.turn_streamed
    }

    fn display_tool_result(&mut self, name: &str, text: &ToolResultText<'_>, is_error: bool) {
        let mark = if is_error { "✗" } else { "✓" };
        eprintln!(
            "{}",
            self.dim(&format!("{mark} {name}\n{}", text.preview()))
        );
    }
}

#[derive(serde::Deserialize)]
struct TextClip {
    prefix_bytes: usize,
    prefix_before_line_end: bool,
    total_lines: usize,
}

struct ToolResultText<'a> {
    text: &'a str,
    source_bytes: usize,
    clip: Option<TextClip>,
}

impl<'a> ToolResultText<'a> {
    fn from_rpc(body: &'a serde_json::Value) -> Self {
        let text = body["text"].as_str().unwrap_or_default();
        Self {
            text,
            source_bytes: body["text_bytes"]
                .as_u64()
                .and_then(|bytes| usize::try_from(bytes).ok())
                .unwrap_or(text.len()),
            clip: body
                .get("text_clip")
                .and_then(|clip| serde::Deserialize::deserialize(clip).ok()),
        }
    }

    fn preview(&self) -> String {
        const MAX_LINES: usize = 6;
        const MAX_LINE_BYTES: usize = 160;
        let clipped = self.clip.as_ref().and_then(|clip| {
            self.text
                .get(..clip.prefix_bytes)
                .map(|prefix| (prefix, clip.prefix_before_line_end, clip.total_lines))
        });
        let (text, before_line_end, count) =
            clipped.unwrap_or_else(|| (self.text, false, self.text.lines().count()));
        let partial_last = clipped.is_some() && !before_line_end && !text.ends_with('\n');
        let mut lines = text
            .lines()
            .chain((before_line_end && text.ends_with('\n')).then_some(""))
            .peekable();
        let mut shown = Vec::new();
        while shown.len() < MAX_LINES {
            let Some(line) = lines.next() else { break };
            // A partial line is safe to display only if all of its visible bytes are present.
            if partial_last && line.len() <= MAX_LINE_BYTES && lines.peek().is_none() {
                break;
            }
            shown.push(format!(
                "  {}",
                crate::agent::truncate(line, MAX_LINE_BYTES)
            ));
        }
        let more = count.saturating_sub(shown.len());
        let mut preview = shown.join("\n");
        if more > 0 {
            preview.push_str(&format!("\n  … {more} more lines"));
        }
        preview
    }
}
impl TerminalUi {
    fn text_delta(&mut self, text: &str) {
        self.write_text(text.as_bytes());
        self.streamed = true;
        self.turn_streamed = true;
    }
    fn tool_call(&mut self, name: &str, summary: &str) {
        self.finish_line();
        let first = summary.lines().next().unwrap_or("");
        eprintln!(
            "{}",
            self.dim(&format!("● {name} {}", crate::agent::truncate(first, 140)))
        );
    }
    fn notice(&mut self, message: &str) {
        self.finish_line();
        eprintln!("{}", self.dim(&format!("· {message}")));
    }
}

/// The stdout protocol for a non-interactive turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum OutputFormat {
    #[default]
    Text,
    Json,
    StreamJson,
}

/// Carries a headless turn's status through the existing application entry point.
#[derive(Debug)]
pub struct PrintExit(pub i32);
impl std::fmt::Display for PrintExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "turn exited with status {}", self.0)
    }
}
impl std::error::Error for PrintExit {}

pub struct PrintUi {
    format: OutputFormat,
    approval: Option<String>,
    terminal: TerminalUi,
    allowed: Vec<String>,
    denied: bool,
    text: String,
    calls: Vec<serde_json::Value>,
    prompt_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
    completed: Option<bool>,
    efficiency: serde_json::Value,
    tool_trace: Option<serde_json::Value>,
    usage_breakdown: serde_json::Value,
    write_error: Option<io::Error>,
    print_thoughts: bool,
    reasoning: String,
    /// `--output-schema`: the raw answer is held back from stdout; the validated JSON is printed.
    structured_mode: bool,
    structured: Option<serde_json::Value>,
    /// `--output-schema` rejection reason: reported in the result's `error` field without changing the exit code.
    schema_error: Option<String>,
}

impl PrintUi {
    /// Records a denial and explains how to lift it. Shared by name- and id-based results.
    fn note_denial(&mut self, name: &str, text: &str, is_error: bool) {
        if is_error && text.starts_with("denied") {
            self.denied = true;
            if text.starts_with("denied by a permission rule") {
                self.notice(&format!("Tool {name} was denied by a permission rule. Change that rule to permit it; --allow and --yes do not override deny rules."));
            } else if !text.starts_with("denied by the user") {
                self.notice(&format!("Tool {name} was denied. Use --approval ask --allow {name} to leave readonly mode and approve this tool."));
            }
        }
    }
    pub fn new(format: OutputFormat, allowed: Vec<String>) -> Self {
        Self {
            format,
            approval: None,
            terminal: TerminalUi::new(),
            allowed,
            denied: false,
            text: String::new(),
            calls: Vec::new(),
            prompt_tokens: 0,
            output_tokens: 0,
            write_error: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            completed: None,
            efficiency: serde_json::Value::Null,
            tool_trace: None,
            usage_breakdown: serde_json::Value::Null,
            print_thoughts: false,
            reasoning: String::new(),
            structured_mode: false,
            structured: None,
            schema_error: None,
        }
    }
    /// `--print-thoughts`: write the turn's reasoning to stdout ahead of the answer (text mode only).
    pub fn set_print_thoughts(&mut self, enabled: bool) {
        self.print_thoughts = enabled;
    }
    pub fn set_structured_mode(&mut self, enabled: bool) {
        self.structured_mode = enabled;
    }
    /// Check before starting inference and after finishing output; failures remain latched.
    pub fn check_output(&self) -> anyhow::Result<()> {
        if let Some(error) = &self.write_error {
            return Err(io::Error::new(error.kind(), error.to_string()).into());
        }
        self.terminal.check_output()
    }

    fn emit(&mut self, value: serde_json::Value) {
        if self.write_error.is_some() {
            return;
        }
        let result = self.terminal.write_json(&value);
        if let Err(error) = result {
            self.write_error = Some(error);
        }
    }

    fn event(&mut self, value: impl FnOnce() -> serde_json::Value) {
        if self.format == OutputFormat::StreamJson {
            self.emit(value());
        }
    }

    /// Text mode streams tool output to stderr. Stream-json carries it with `call_id` when the
    /// dispatch had one, so each delta stays attributable to its call.
    fn tool_output_event(&mut self, call_id: Option<&str>, name: &str, text: &str) {
        if self.format == OutputFormat::Text {
            eprint!("{text}");
            if let Err(error) = io::stderr().flush() {
                self.write_error = Some(error);
            }
        }
        self.event(|| {
            let mut value = serde_json::json!({"type":"tool_output","name":name,"delta":text});
            if let Some(id) = call_id.filter(|id| !id.is_empty()) {
                value["call_id"] = serde_json::json!(id);
            }
            value
        });
    }

    fn todo_snapshot(&mut self, tasks: &serde_json::Value) {
        self.event(|| serde_json::json!({"type":"todo","tasks":tasks}));
    }

    fn unsupported_question<T: serde::Serialize>(&mut self, request: &T) {
        self.event(
            || serde_json::json!({"type":"question","request":request,"input":"unsupported"}),
        );
    }

    fn render_policy_explanation<T: serde::Serialize>(
        &mut self,
        call_id: &str,
        tool: &str,
        explanation: &T,
        message: &str,
    ) {
        if self.format == OutputFormat::Text {
            self.notice(&format!("{tool}: {message}"));
        }
        self.event(|| serde_json::json!({"type":"policy_explanation", "call_id":call_id, "tool":tool, "explanation":explanation, "message":message}));
    }

    fn render_tool_result(
        &mut self,
        call_id: Option<&str>,
        name: &str,
        text: ToolResultText<'_>,
        is_error: bool,
        data: Option<&serde_json::Value>,
    ) {
        let call = match call_id {
            Some(id) => self.calls.iter_mut().find(|call| call["call_id"] == id),
            None => self
                .calls
                .iter_mut()
                .rev()
                .find(|call| call["name"] == name),
        };
        let seconds = call.map_or(0.0, |call| {
            call["is_error"] = is_error.into();
            call["seconds"].as_f64().unwrap_or(0.0)
        });
        self.note_denial(name, text.text, is_error);
        if self.format == OutputFormat::Text {
            self.terminal.display_tool_result(name, &text, is_error);
        }
        self.event(|| {
            let mut event = serde_json::json!({
                "type":"tool_result", "name":name, "is_error":is_error, "seconds":seconds,
                "text":crate::agent::safety::guard::clip_middle_with_source_len(text.text, 16_384, text.source_bytes),
                "data":data,
            });
            if let Some(call_id) = call_id {
                event["call_id"] = serde_json::json!(call_id);
            }
            event
        });
    }
    pub fn system(
        &mut self,
        session: &str,
        model: &str,
        approval: &str,
        cwd: &std::path::Path,
        tools: &[String],
    ) {
        self.approval = (!approval.is_empty()).then(|| approval.to_owned());
        if self.format == OutputFormat::Text && !approval.is_empty() {
            eprintln!("Approval: {approval}");
        }
        self.event(|| serde_json::json!({"type":"system", "session_id":session, "model":model, "approval":approval, "cwd":cwd, "tools":tools}));
    }

    pub fn finish(
        &mut self,
        report: Option<&crate::agent::TurnReport>,
        error: Option<&str>,
        session: Option<&str>,
        duration: std::time::Duration,
    ) -> anyhow::Result<i32> {
        self.check_output()?;
        let interrupted = report.is_some_and(|r| r.interrupted);
        let text = report.map_or(self.text.as_str(), |r| r.text.as_str());
        let code = if error.is_some() {
            1
        } else if self.denied {
            3
        } else if interrupted
            || text.trim().is_empty()
            || (self.completed == Some(false)
                && !report.is_some_and(|r| r.outcome == crate::agent::TurnOutcome::Answered))
            || report.is_some_and(|r| {
                !matches!(
                    r.outcome,
                    crate::agent::TurnOutcome::Completed | crate::agent::TurnOutcome::Answered
                )
            })
        {
            2
        } else {
            0
        };
        if self.format == OutputFormat::Text {
            self.terminal.finish_line();
            if self.print_thoughts && !self.reasoning.trim().is_empty() {
                self.terminal
                    .write_text(self.reasoning.trim_end().as_bytes());
                self.terminal.write_text(b"\n");
            }
            if !self.terminal.turn_streamed() && !text.is_empty() {
                self.terminal.write_text(text.as_bytes());
                self.terminal.write_text(b"\n");
            }
        } else {
            let mut result = serde_json::json!({
                "type":"result", "ok":code == 0, "text":text,
                "steps":report.map_or(0, |r| r.steps), "interrupted":interrupted,
                "outcome":report.map(|r| r.outcome),
                "usage":{"prompt_tokens":self.prompt_tokens, "output_tokens":self.output_tokens, "cache_read_tokens":self.cache_read_tokens, "cache_write_tokens":self.cache_write_tokens, "total":self.usage_breakdown["total"], "turn":self.usage_breakdown["turn"]},
                "efficiency":self.efficiency,
                "duration_ms":duration.as_millis(), "tool_calls":self.calls, "session_id":session,
            });
            if let Some(approval) = &self.approval {
                result["approval"] = approval.as_str().into();
            }
            if let Some(error) = error.or(self.schema_error.as_deref()) {
                result["error"] = error.into();
                // A report and an error together mean the turn finished but delivery to -o failed.
                // Clients can save `text` themselves instead of running the turn a second time.
                if report.is_some() && self.schema_error.is_none() {
                    result["error_kind"] = "output_file".into();
                }
            }
            if let Some(value) = &self.structured {
                result["structured"] = value.clone();
            }
            if let Some(trace) = &self.tool_trace {
                result["tool_trace"] = trace.clone();
            }
            self.emit(result);
        }
        self.terminal.drain_output()?;
        self.check_output()?;
        Ok(code)
    }
}

impl PrintUi {
    fn reasoning_delta(&mut self, text: &str) {
        self.reasoning.push_str(text);
        self.event(|| serde_json::json!({"type":"reasoning","delta":text}));
    }
    fn tool_arguments_delta(&mut self, index: u64, id: &str, name: &str, delta: &str) {
        self.event(|| serde_json::json!({"type":"tool_arguments","index":index,"id":id,"name":name,"delta":delta}));
    }
    fn cached_usage(&mut self, read: Option<u64>, write: Option<u64>) {
        if let Some(read) = read {
            self.cache_read_tokens = Some(self.cache_read_tokens.unwrap_or(0).saturating_add(read));
        }
        if let Some(write) = write {
            self.cache_write_tokens =
                Some(self.cache_write_tokens.unwrap_or(0).saturating_add(write));
        }
        self.event(
            || serde_json::json!({"type":"cached_usage","read_tokens":read,"write_tokens":write}),
        );
    }
    fn background_notice(&mut self, message: &str) {
        if self.format == OutputFormat::Text {
            eprintln!("background: {message}");
        }
        self.event(|| serde_json::json!({"type":"background","message":message}));
    }
    fn extension_panel(&mut self, title: &str, markdown: &str) {
        if self.format == OutputFormat::Text {
            eprintln!("{title}\n{markdown}");
        }
        self.event(|| serde_json::json!({"type":"panel","title":title,"markdown":markdown}));
    }
    fn text_delta(&mut self, text: &str) {
        if self.format != OutputFormat::Text {
            self.text.push_str(text);
        }
        if self.format == OutputFormat::Text && !self.structured_mode {
            self.terminal.text_delta(text);
        }
        self.event(|| serde_json::json!({"type":"text", "delta":text}));
    }
    fn tool_call(&mut self, name: &str, summary: &str) {
        if self.format != OutputFormat::Text {
            self.calls.push(serde_json::json!({"name":name, "summary":summary, "is_error":false, "seconds":0.0}));
        }
        if self.format == OutputFormat::Text {
            self.terminal.tool_call(name, summary);
        }
        self.event(|| serde_json::json!({"type":"tool_call", "name":name, "summary":summary}));
    }
    fn tool_timing(&mut self, call_id: &str, _name: &str, seconds: f64) {
        if let Some(call) = self.calls.iter_mut().find(|c| c["call_id"] == call_id) {
            call["seconds"] = seconds.into();
        }
    }
    fn tool_call_with_id(
        &mut self,
        call_id: &str,
        name: &str,
        summary: &str,
        arguments: Option<&serde_json::Value>,
    ) {
        if self.format != OutputFormat::Text {
            self.calls.push(serde_json::json!({"call_id":call_id,"name":name,"summary":summary,"is_error":false,"seconds":0.0}));
        }
        if self.format == OutputFormat::Text {
            self.terminal.tool_call(name, summary);
        }
        self.event(|| {
            let mut event = serde_json::json!({"type":"tool_call","call_id":call_id,"name":name,"summary":summary});
            if let Some(args) = arguments {
                event["arguments"] = args.clone();
            }
            event
        });
    }
    fn notice(&mut self, message: &str) {
        if self.format == OutputFormat::Text {
            self.terminal.notice(message);
        } else {
            eprintln!("dial: {message}");
        }
        self.event(|| serde_json::json!({"type":"notice", "message":message}));
    }
    fn usage(&mut self, prompt: Option<u64>, output: Option<u64>, seconds: f64) {
        self.prompt_tokens += prompt.unwrap_or(0);
        self.output_tokens += output.unwrap_or(0);
        self.event(|| serde_json::json!({"type":"usage", "prompt_tokens":prompt, "output_tokens":output, "seconds":seconds}));
    }
    fn efficiency(&mut self, report: &serde_json::Value) {
        self.efficiency = report.clone();
        self.event(|| serde_json::json!({"type":"efficiency","report":report}));
    }
}

#[cfg(test)]
mod tests;
