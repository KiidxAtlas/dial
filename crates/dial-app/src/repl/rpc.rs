//! Project the existing, turn-correlated native RPC events into the print stdout contract.
//! `dial-client` owns correlation and the caller decides which turn's frames reach this adapter.
use super::{PrintUi, ToolResultText};
use crate::agent::TurnReport;
use anyhow::Context;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

impl PrintUi {
    pub fn rpc_event(&mut self, kind: &str, body: &Value) {
        let str = |field: &str| body[field].as_str().unwrap_or_default();
        let count = |field: &str| body[field].as_u64();
        let call_id = body["call_id"].as_str();
        let seconds = body["seconds"].as_f64().unwrap_or_default();
        let name = str("name");
        match kind {
            "text" => self.text_delta(str("delta")),
            "reasoning" => self.reasoning_delta(str("delta")),
            "tool_arguments" => self.tool_arguments_delta(
                count("index").unwrap_or_default(),
                str("id"),
                name,
                str("delta"),
            ),
            "tool_call" => match call_id {
                Some(id) => self.tool_call_with_id(id, name, str("summary"), body.get("arguments")),
                None => self.tool_call(name, str("summary")),
            },
            "tool_output" => self.tool_output_event(call_id, name, str("delta")),
            "tool_result" => self.render_tool_result(
                call_id,
                name,
                ToolResultText::from_rpc(body),
                body["is_error"].as_bool().unwrap_or_default(),
                body.get("data"),
            ),
            "tool_timing" => {
                if let Some(id) = call_id {
                    self.tool_timing(id, name, seconds);
                }
            }
            "notice" => self.notice(str("message")),
            "background" => {
                if let Some(name) = body["name"].as_str() {
                    self.background_notice(&format!("{name}: {}", str("message")));
                } else {
                    self.background_notice(str("message"));
                }
            }
            "panel" => self.extension_panel(str("title"), str("markdown")),
            "todo" => self.todo_snapshot(&body["tasks"]),
            "usage" => self.usage(count("prompt_tokens"), count("output_tokens"), seconds),
            "cached_usage" => self.cached_usage(count("read_tokens"), count("write_tokens")),
            "usage_breakdown" => {
                self.usage_breakdown = json!({"total":body["total"],"turn":body["turn"]})
            }
            "efficiency" => self.efficiency(&body["report"]),
            "result_review" => {
                self.event(|| json!({"type":"result_review","review":body["review"]}))
            }
            "policy_explanation" => self.render_policy_explanation(
                str("call_id"),
                str("tool"),
                &body["explanation"],
                str("message"),
            ),
            "question" if body["input"] == "unsupported" => {
                self.unsupported_question(&body["request"]);
            }
            // These and future state/interactive events are not part of print's stdout protocol.
            _ => {}
        }
    }

    pub fn rpc_approval(&mut self, tool: &str) -> bool {
        if self.check_output().is_err() {
            self.denied = true;
            return false;
        }
        if self.allowed.iter().any(|name| name == tool) {
            return true;
        }
        self.denied = true;
        self.notice(&format!("Tool {tool} was denied. Use --allow {tool} to approve this tool, or --yes to approve all tools."));
        false
    }

    pub fn rpc_finish(
        &mut self,
        result: Result<&Value, &str>,
        session: &str,
        elapsed: Duration,
        output_last_message: Option<&Path>,
    ) -> anyhow::Result<i32> {
        let (report, body) = match result {
            Ok(body) => match decode_report(body) {
                Ok(report) => (report, body),
                Err(error) => return self.finish_rpc_error(&error.to_string(), session, elapsed),
            },
            Err(error) => return self.finish_rpc_error(error, session, elapsed),
        };
        self.completed = body["completed"].as_bool();
        if let Some(usage) = body.get("usage").filter(|usage| usage.is_object()) {
            self.usage_breakdown = usage.clone();
        }
        if self.efficiency.is_null() {
            self.efficiency = body["efficiency"].clone();
        }
        if let Some(trace) = body
            .pointer("/metrics/tool_trace")
            .filter(|trace| trace.is_object())
        {
            self.tool_trace = Some(trace.clone());
        }
        self.structured = body.get("structured").cloned();
        self.schema_error = body["schema_error"].as_str().map(str::to_owned);
        let mut output_error = None;
        if let Some(why) = &self.schema_error {
            eprintln!("error: no valid answer for --output-schema: {why}");
        } else if let Some(path) = output_last_message
            && let Err(error) = crate::cli::print_output::write_last_message(path, &report.text)
        {
            let message = format!("{error:#}");
            eprintln!("error: {message}");
            output_error = Some(message);
        }
        self.finish(
            Some(&report),
            output_error.as_deref(),
            Some(session),
            elapsed,
        )
    }

    fn finish_rpc_error(
        &mut self,
        error: &str,
        session: &str,
        elapsed: Duration,
    ) -> anyhow::Result<i32> {
        eprintln!("error: {error}");
        self.finish(None, Some(error), Some(session), elapsed)
    }
}

fn decode_report(body: &Value) -> anyhow::Result<TurnReport> {
    // Only the common turn terminal fields matter here. Other fields of `send` remain independent.
    #[derive(Deserialize)]
    struct Terminal {
        text: String,
        outcome: crate::agent::TurnOutcome,
        steps: u32,
        interrupted: bool,
    }
    let terminal = Terminal::deserialize(body).context("invalid engine turn result")?;
    Ok(TurnReport {
        text: terminal.text,
        outcome: terminal.outcome,
        steps: terminal.steps,
        interrupted: terminal.interrupted,
        trajectory: None,
    })
}
