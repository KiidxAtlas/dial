//! Advisory evidence for the shared settlement path. No stored source, output, or commands.
use super::{PROBE_WARN, ToolCall};
use crate::runtime::{
    execution::{ObservationKind, ToolStatus},
    tool_output::ToolOutput,
};
use serde_json::Value;
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Default)]
pub(in crate::agent) struct ProbeGuard {
    last: Option<u64>,
    streak: u8,
    // Compare only adjacent cells, on the same named assertion and saved bytes.
    checks: Vec<(u64, u64, bool)>,
    conflict_reported: bool,
}

fn key(value: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    hash.finish()
}

impl ProbeGuard {
    pub(in crate::agent) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(in crate::agent) fn observe(
        &mut self,
        call: &ToolCall,
        output: &ToolOutput,
    ) -> Option<&'static str> {
        if !matches!(
            ToolStatus::from_output(output),
            ToolStatus::Ok | ToolStatus::Error
        ) || output.text.len() > 32 * 1024
            || output.execution.namespace_reset.is_some()
            || output
                .execution
                .output
                .as_ref()
                .is_some_and(|o| o.omitted_bytes.unwrap_or_default() > 0)
        {
            self.clear();
            return None;
        }
        let probe = match call.name.as_str() {
            "eval"
                if output
                    .execution
                    .observation
                    .as_ref()
                    .is_some_and(|o| o.kind == ObservationKind::Wait && o.satisfied) =>
            {
                let Some(data) = output.data.as_ref() else {
                    self.clear();
                    return None;
                };
                if data["dial_callback_files"]["changed"]["count"]
                    .as_u64()
                    .is_some_and(|count| count > 0)
                {
                    self.clear();
                    return None;
                }
                if self.conflict(&data["checks"]) {
                    self.last = None;
                    return Some(
                        "\n<dial-notice kind=\"runtime_conflict\">Different runtimes disagree on a named check of the same bytes. Compare the harness, inputs and engine semantics; use the requested consumer before changing the artifact. A substitute cannot settle it.</dial-notice>",
                    );
                }
                eval_probe(call, output, data)
            }
            "bash" => {
                self.checks.clear();
                self.conflict_reported = false;
                shell_probe(call, output)
            }
            _ => {
                self.clear();
                return None;
            }
        };
        if self.last != probe || probe.is_none() {
            self.last = probe;
            self.streak = 1;
            return None;
        }
        self.streak = self.streak.saturating_add(1);
        (self.streak == PROBE_WARN).then_some("\n<dial-notice kind=\"probe_stall\">Same discrepancy, no new result. Test one competing explanation on a known input. Prefer the intended consumer on the saved artifact; isolate fallback differences or report the gap.</dial-notice>")
    }

    fn conflict(&mut self, checks: &Value) -> bool {
        let mut conflict = false;
        let mut next = Vec::new();
        for check in checks.as_array().into_iter().flatten().take(32) {
            let (Some(name), Some(path), Some(digest), Some(runtime), Some(passed)) = (
                check["name"].as_str(),
                check["source"]["path"].as_str(),
                check["source"]["sha256"].as_str(),
                check["runtime"].as_str(),
                check["passed"].as_bool(),
            ) else {
                continue;
            };
            let subject = key((name, path, digest));
            let backend = key(runtime);
            conflict |= self
                .checks
                .iter()
                .any(|&(s, b, p)| s == subject && b != backend && p != passed);
            next.push((subject, backend, passed));
        }
        self.checks = next;
        let reported = std::mem::replace(&mut self.conflict_reported, conflict);
        conflict && !reported
    }
}

fn discrepancy(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim().to_ascii_lowercase();
        matches!(line.as_str(), "false" | "fail" | "failed")
            || line.starts_with("fail:")
            || line.starts_with("fail ")
            || line.starts_with("mismatch:")
            || line.starts_with("assertionerror")
            || (line.contains("expected") && (line.contains("got") || line.contains("actual")))
    })
}

fn eval_probe(call: &ToolCall, output: &ToolOutput, data: &Value) -> Option<u64> {
    let code = call.arguments["code"]
        .as_str()
        .filter(|c| c.len() <= 32 * 1024)?;
    let checks = data["checks"].as_array()?;
    let failed = checks.iter().any(|c| c["passed"] == false);
    if !failed
        && (!checks.is_empty()
            || !(output.is_error
                || data["value"] == false
                || ["stdout", "stderr", "value"]
                    .iter()
                    .any(|k| data[k].as_str().is_some_and(discrepancy))))
    {
        return None;
    }
    // Preserve input literals (including numbers), operations and every observed value.
    // Ignore commentary and diagnostic presentation, not values within strings.
    let backend = crate::agent::verify::eval_checks::backend(output);
    let shape = probe_shape(code, if backend == "python" { "#" } else { "//" });
    Some(key((
        backend,
        shape,
        &data["stdout"],
        &data["stderr"],
        &data["value"],
        &data["error"],
        checks,
        &data["dial_callback_files"],
    )))
}

fn probe_shape(code: &str, comment: &str) -> String {
    let mut shape = String::new();
    let mut quote = None;
    let mut escaped = false;
    for line in code.lines() {
        if quote.is_none() && line.trim_start().starts_with(comment) {
            continue;
        }
        for ch in line.chars() {
            if let Some(q) = quote {
                if !escaped && ch == q {
                    quote = None;
                }
                escaped = !escaped && ch == '\\';
            } else if matches!(ch, '\'' | '"' | '`') {
                quote = Some(ch);
            } else if ch.is_whitespace() {
                continue;
            }
            shape.push(ch);
        }
        if quote.is_some() {
            shape.push('\n');
        }
    }
    let expression = shape.trim_end_matches(';');
    // Switching log channels doesn't change the inspected expression.
    if comment == "//" {
        for prefix in ["console.log(", "console.debug(", "console.error("] {
            if let Some(body) = expression
                .strip_prefix(prefix)
                .and_then(|s| s.strip_suffix(')'))
            {
                return body.to_owned();
            }
        }
    }
    expression.to_owned()
}

fn shell_probe(call: &ToolCall, output: &ToolOutput) -> Option<u64> {
    let p = output.execution.process.as_ref()?;
    if !p.started
        || !p.output_complete
        || p.signal.is_some()
        || p.cancelled
        || p.timed_out
        || p.exit_code? == 127
    {
        return None;
    }
    let text = output.text.split("\n<dial-notice").next()?;
    if !discrepancy(text) {
        return None;
    }
    let args = &call.arguments;
    let command = args["command"].as_str().filter(|s| s.len() <= 32 * 1024)?;
    let mut words = crate::agent::safety::approval::shell_words(command)?;
    words.retain(|w| !matches!(w.as_str(), "--verbose" | "--quiet"));
    Some(key((
        words,
        &args["cwd"],
        &args["session"],
        text,
        p.exit_code,
    )))
}
