//! Local d1-Omni typed decisions via llama.cpp System One. This is never a chat route.
pub mod runtime;
use crate::config::{omni, types::Config};
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Only inline, turn-owned media. Never allow paths or URLs the server could fetch.
#[derive(Default)]
pub struct Media<'a> {
    pub images: &'a [String],
    pub audio: &'a [String],
}

#[derive(Debug)]
pub struct Choice {
    pub label: String,
    pub confidence: Option<f64>,
}

pub fn selected(config: &Config) -> bool {
    config
        .role_selection("decision")
        .is_some_and(|s| s.provider == omni::PROVIDER)
}

/// Canonicalize localhost to a literal address, without DNS, credentials, proxy or redirects.
pub fn endpoint(config: &Config) -> Result<String> {
    let role = config
        .role_selection("decision")
        .context("no decision role")?;
    ensure!(
        role.provider == omni::PROVIDER && role.model == omni::MODEL,
        "expected the d1-Omni-2B decision role"
    );
    let base = role
        .base_url
        .as_deref()
        .unwrap_or(omni::DEFAULT_ENDPOINT)
        .trim_end_matches('/');
    let (host, port) = base
        .strip_prefix("http://")
        .and_then(|s| s.rsplit_once(':'))
        .context("Omni requires a loopback HTTP endpoint with a port")?;
    let host = match host {
        "localhost" | "127.0.0.1" => "127.0.0.1",
        "[::1]" => "[::1]",
        _ => anyhow::bail!("Omni requires a loopback address"),
    };
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|p| *p > 0)
        .context("invalid Omni port")?;
    Ok(format!("http://{host}:{port}"))
}

fn media_ok(data: &str, formats: &[&str]) -> bool {
    data.split_once(",").is_some_and(|(prefix, payload)| {
        formats.contains(&prefix)
            && !payload.is_empty()
            && payload
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    })
}

/// Reject oversized inputs rather than silently dropping the end of a correction or constraint.
pub fn choose(
    config: &Config,
    instructions: &str,
    criteria: &[(&str, &str)],
    state: &str,
    media: Media<'_>,
    timeout_secs: u64,
    cancel: Arc<AtomicBool>,
) -> Result<Choice> {
    ensure!(!cancel.load(Ordering::SeqCst), "decision cancelled");
    let base = endpoint(config)?;
    ensure!(
        state.len() <= 64 * 1024 && instructions.len() <= 8192,
        "decision context too large"
    );
    ensure!(
        media.images.len() <= 2
            && media.audio.len() <= 1
            && media
                .images
                .iter()
                .chain(media.audio)
                .map(String::len)
                .sum::<usize>()
                <= 12 * 1024 * 1024,
        "decision media too large"
    );
    ensure!(
        media.images.iter().all(|s| media_ok(
            s,
            &[
                "data:image/jpeg;base64",
                "data:image/png;base64",
                "data:image/webp;base64"
            ]
        )) && media
            .audio
            .iter()
            .all(|s| media_ok(s, &["data:audio/wav;base64"])),
        "unsupported decision media"
    );
    let options: Map<String, Value> = criteria
        .iter()
        .map(|&(id, detail)| (id.to_owned(), json!(detail)))
        .collect();
    ensure!(
        options.len() == criteria.len() && options.len() >= 2 && !options.contains_key(""),
        "invalid decision options"
    );
    let mut body = json!({"model":omni::MODEL, "state":state, "questions":{"choice":{"type":"choice","instructions":instructions,"criteria":options}}});
    if !media.images.is_empty() {
        body["images"] = json!(media.images);
    }
    if !media.audio.is_empty() {
        body["files"] = json!(media.audio);
    }
    if runtime::managed(config) {
        runtime::verify_default(&cancel)
            .context("Expected d1-Omni-2B on port 8080; check dial omni start")?;
    }
    let agent = super::agent_with(
        if timeout_secs == 0 {
            45
        } else {
            timeout_secs.min(45)
        },
        false,
        Some(cancel.clone()),
        None,
    );
    let mut response = agent
        .post(format!("{base}/v1/systemone"))
        .send_json(body)
        .context("Omni unavailable; start llama-server with d1-Omni-2B")?;
    ensure!(
        response.status().is_success(),
        "Omni returned HTTP {}",
        response.status()
    );
    let raw = response
        .body_mut()
        .with_config()
        .limit(65536)
        .read_to_string()?;
    ensure!(!cancel.load(Ordering::SeqCst), "decision cancelled");
    let reply: Value = serde_json::from_str(&raw).context("invalid Omni reply")?;
    let answer = &reply["answers"]["choice"];
    let label = answer["choice"]
        .as_str()
        .filter(|s| criteria.iter().any(|(id, _)| id == s))
        .context("Omni returned an unlisted choice")?;
    let confidence = answer
        .get("confidence")
        .or_else(|| answer["probabilities"].get(label))
        .map(|v| {
            v.as_f64()
                .filter(|p| (0.0..=1.0).contains(p))
                .context("invalid Omni confidence")
        })
        .transpose()?;
    Ok(Choice {
        label: label.to_owned(),
        confidence,
    })
}

#[cfg(test)]
mod tests;
