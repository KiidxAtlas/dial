//! Investigates a saved loop record (`<state dir>/loops/*.json`).
//!
//! Without `--url` nothing is sent: the recorded reply is run through the same detector Dial uses,
//! which gives the same answer every time and shows where the repetition began.
//!
//! With `--url` the recorded request is sent again, unchanged and with one thing changed at a time.
//! Servers may answer the same request differently each time, so compare the loop rates over many
//! trials; a single replay proves nothing. Replies are only read: no tool call is ever executed.
//!
//! ```sh
//! cargo run --locked -p dial-llm --example loop_probe -- RECORD.json
//! cargo run --locked -p dial-llm --example loop_probe -- RECORD.json \
//!     --url http://127.0.0.1:1234/v1 --trials 10 --vary baseline,effort=none,no-notices
//! ```
use anyhow::{Context, Result, bail, ensure};
use dial_llm::llm::thinking_loop::{LoopEvidence, ThinkingLoopGuard, policy_for};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::time::{Duration, Instant};

const USAGE: &str =
    "usage: loop_probe RECORD.json [--url BASE_URL] [--trials N] [--vary A,B,...] [--timeout SECS]
variants: baseline, effort=LEVEL, temperature=N, no-notices, no-history, no-tools";

struct Options {
    record: String,
    url: Option<String>,
    trials: u32,
    vary: Vec<String>,
    timeout: Duration,
}

fn options() -> Result<Options> {
    let mut args = std::env::args().skip(1);
    let mut options = Options {
        record: args.next().context(USAGE)?,
        url: None,
        trials: 10,
        vary: vec!["baseline".into(), "effort=none".into(), "no-notices".into()],
        timeout: Duration::from_secs(180),
    };
    while let Some(flag) = args.next() {
        let value = args.next().context(USAGE)?;
        match flag.as_str() {
            "--url" => options.url = Some(value.trim_end_matches('/').to_owned()),
            "--trials" => options.trials = value.parse()?,
            "--vary" => options.vary = value.split(',').map(str::to_owned).collect(),
            "--timeout" => options.timeout = Duration::from_secs(value.parse()?),
            _ => bail!("{USAGE}"),
        }
    }
    ensure!(options.trials > 0, "--trials must be at least 1");
    Ok(options)
}

fn guard(model: &str) -> ThinkingLoopGuard {
    ThinkingLoopGuard::new(policy_for(model).is_some_and(|policy| policy.semantic))
        .with_hesitation()
}

/// The character offset, reason and evidence of the first stop in `reply`.
fn first_stop(model: &str, reply: &str) -> Option<(usize, String, Option<LoopEvidence>)> {
    let mut guard = guard(model);
    for (at, ch) in reply.chars().enumerate() {
        if let Some(reason) = guard.push(ch.encode_utf8(&mut [0; 4])) {
            return Some((at + 1, reason, guard.take_evidence()));
        }
    }
    let reason = guard.flush()?;
    Some((reply.chars().count(), reason, guard.take_evidence()))
}

fn clip(text: &str, chars: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(chars) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

fn inspect(record: &Value) {
    let text = |key: &str| record[key].as_str().unwrap_or_default();
    let model = text("model");
    let reply = text("reply");
    println!("model     {model}");
    println!("stop      {} ({})", record["stop"], text("kind"));
    println!("reason    {}", text("reason"));
    println!("repeated  {}", clip(text("repeated"), 200));
    println!("next      {}", record["next"]);
    let request = &record["request"];
    if let Some(body) = request.as_object() {
        println!("\nSettings as sent:");
        for (key, value) in body {
            if !["messages", "tools", "input", "instructions", "system"].contains(&key.as_str()) {
                println!("  {key}: {value}");
            }
        }
    }
    println!("\nLast messages before the reply:");
    let messages = request["messages"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    for message in &messages[messages.len().saturating_sub(5)..] {
        let content = match &message["content"] {
            Value::String(text) => text.clone(),
            Value::Null => message["tool_calls"].to_string(),
            other => other.to_string(),
        };
        println!(
            "  {}: {}",
            message["role"].as_str().unwrap_or("?"),
            clip(&content, 160)
        );
    }
    println!(
        "\nDetector on the recorded reply ({} characters):",
        reply.chars().count()
    );
    match first_stop(model, reply) {
        Some((at, reason, evidence)) => {
            println!("  stops at character {at}: {reason}");
            let first_line = evidence
                .as_ref()
                .and_then(|evidence| {
                    evidence
                        .repeated
                        .lines()
                        .find(|line| !line.trim().is_empty())
                })
                .map(str::trim)
                .unwrap_or_default();
            // Statement evidence is normalized to lowercase words, so it may not match verbatim.
            if let Some(byte) = reply.find(first_line).filter(|_| !first_line.is_empty()) {
                println!(
                    "  the repeated text first appears at character {}",
                    reply[..byte].chars().count()
                );
            }
        }
        None => println!(
            "  no stop. A session review stopped it, or its start was cut from the record."
        ),
    }
}

/// The recorded request with one thing changed.
fn vary(request: &Value, variant: &str) -> Result<Value> {
    let mut body = request.clone();
    body["stream"] = json!(true);
    let messages = body["messages"].as_array_mut().context("messages")?;
    let is_user = |message: &Value| message["role"] == "user";
    let is_notice = |message: &Value| {
        is_user(message)
            && message["content"].as_str().is_some_and(|text| {
                [
                    "<dial-notice",
                    "Session behavior review",
                    "Dial interrupted",
                    "Dial recovery",
                ]
                .iter()
                .any(|start| text.starts_with(start))
            })
    };
    match variant.split_once('=').unwrap_or((variant, "")) {
        ("baseline", _) => {}
        ("no-notices", _) => messages.retain(|message| !is_notice(message)),
        ("no-history", _) => {
            // System messages and the latest real request, without the work since.
            let last = messages
                .iter()
                .rposition(|message| is_user(message) && !is_notice(message))
                .context("the request has no user message")?;
            let mut at = 0;
            messages.retain(|message| {
                let keep = at == last || message["role"] == "system";
                at += 1;
                keep
            });
        }
        ("no-tools", _) => {
            let body = body.as_object_mut().context("request body")?;
            for key in ["tools", "tool_choice", "parallel_tool_calls"] {
                body.remove(key);
            }
        }
        ("effort", level) if !level.is_empty() => body["reasoning_effort"] = json!(level),
        ("temperature", value) => body["temperature"] = json!(value.parse::<f64>()?),
        _ => bail!("unknown variant {variant:?}\n{USAGE}"),
    }
    Ok(body)
}

/// Sends one request and reads the reply until it ends, loops or runs out of time.
fn trial(url: &str, model: &str, body: &Value, timeout: Duration) -> Result<(&'static str, usize)> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build()
        .into();
    let started = Instant::now();
    let mut response = agent
        .post(format!("{url}/chat/completions"))
        .send_json(body)?;
    if !response.status().is_success() {
        let detail = response.body_mut().read_to_string().unwrap_or_default();
        bail!("HTTP {}: {}", response.status(), clip(&detail, 300));
    }
    // As in Dial, reasoning and answer text are watched separately.
    let mut guards = [guard(model), guard(model)];
    let (mut chars, mut called, mut finished) = (0, false, false);
    for line in BufReader::new(response.body_mut().as_reader()).lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) if started.elapsed() >= timeout => return Ok(("timeout", chars)),
            Err(error) => return Err(error.into()),
        };
        let Some(data) = line.strip_prefix("data:").map(str::trim) else {
            continue;
        };
        if data == "[DONE]" {
            finished = true;
            break;
        }
        let event: Value = serde_json::from_str(data).context("stream event")?;
        ensure!(event["error"].is_null(), "server error: {}", event["error"]);
        let choice = &event["choices"][0];
        let delta = &choice["delta"];
        let reasoning = delta["reasoning_content"]
            .as_str()
            .or_else(|| delta["reasoning"].as_str());
        for (guard, text) in guards
            .iter_mut()
            .zip([reasoning, delta["content"].as_str()])
        {
            let Some(text) = text else { continue };
            chars += text.chars().count();
            if guard.push(text).is_some() {
                return Ok(("loop", chars));
            }
        }
        called |= delta["tool_calls"].is_array();
        finished |= choice["finish_reason"].is_string();
    }
    ensure!(finished, "the stream ended before the reply did");
    if guards.iter_mut().any(|guard| guard.flush().is_some()) {
        return Ok(("loop", chars));
    }
    Ok((if called { "tool_call" } else { "answer" }, chars))
}

/// 95% Wilson interval of a rate, in percent. It stays honest for few trials.
fn interval(hits: u32, trials: u32) -> (f64, f64) {
    let (n, z) = (f64::from(trials), 1.96_f64);
    let rate = f64::from(hits) / n;
    let scale = 1.0 + z * z / n;
    let middle = (rate + z * z / (2.0 * n)) / scale;
    let half = z * (rate * (1.0 - rate) / n + z * z / (4.0 * n * n)).sqrt() / scale;
    (
        ((middle - half) * 100.0).max(0.0),
        ((middle + half) * 100.0).min(100.0),
    )
}

fn main() -> Result<()> {
    let options = options()?;
    let record: Value = serde_json::from_slice(
        &std::fs::read(&options.record).with_context(|| options.record.clone())?,
    )?;
    ensure!(record["version"] == 1, "not a version 1 loop record");
    inspect(&record);
    let Some(url) = &options.url else {
        return Ok(());
    };
    ensure!(
        record["request"]["messages"].is_array(),
        "only chat-completions requests can be replayed"
    );
    if record["redactions"].as_u64() != Some(0) {
        println!("\nNote: secrets were removed from this record, so the replay is not identical.");
    }
    let model = record["model"].as_str().unwrap_or_default();
    let bodies = options
        .vary
        .iter()
        .map(|variant| vary(&record["request"], variant))
        .collect::<Result<Vec<_>>>()?;
    let mut results = vec![(BTreeMap::<&str, u32>::new(), 0usize); bodies.len()];
    // One trial of each variant per round, so a change in server load affects all of them alike.
    for round in 1..=options.trials {
        for ((body, variant), result) in bodies.iter().zip(&options.vary).zip(&mut results) {
            let (outcome, chars) = trial(url, model, body, options.timeout)
                .with_context(|| format!("{variant}, trial {round}"))?;
            eprintln!(
                "{round}/{} {variant}: {outcome}, {chars} characters",
                options.trials
            );
            *result.0.entry(outcome).or_default() += 1;
            result.1 += chars;
        }
    }
    println!("\nReplays, {} per variant:", options.trials);
    for (variant, (outcomes, chars)) in options.vary.iter().zip(&results) {
        let loops = outcomes.get("loop").copied().unwrap_or(0);
        let (low, high) = interval(loops, options.trials);
        println!(
            "  {variant}: {loops} loops (95% interval {low:.0}-{high:.0}%), {} characters on average, {outcomes:?}",
            chars / options.trials as usize
        );
    }
    println!("Intervals that overlap do not show a difference; add trials.");
    Ok(())
}
