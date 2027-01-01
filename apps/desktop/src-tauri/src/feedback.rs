//! Post-update user feedback submission to the hosted Dial feedback endpoint.
//!
//! Sends only the fields the user explicitly enters in the feedback dialog, plus the Desktop
//! version and host OS/architecture. Never runs automatically.

use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;

const DEFAULT_ENDPOINT: &str = "https://dial.rootatlas.dev/api/feedback";
const ENDPOINT_ENV: &str = "DIAL_FEEDBACK_URL";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_IMPROVE_CHARS: usize = 4_000;
const MAX_WORKING_WELL_CHARS: usize = 2_000;
const MAX_CONTACT_CHARS: usize = 200;
const MAX_CAMPAIGN_CHARS: usize = 64;
const MAX_SENTIMENT_CHARS: usize = 64;
const MAX_FOCUS_AREAS: usize = 12;
const MAX_FOCUS_AREA_CHARS: usize = 64;

/// User-entered feedback sent from the Desktop UI.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackSubmission {
    pub campaign: String,
    #[serde(default)]
    pub sentiment: Option<String>,
    #[serde(default)]
    pub focus_areas: Vec<String>,
    #[serde(default)]
    pub improve: String,
    #[serde(default)]
    pub working_well: Option<String>,
    #[serde(default)]
    pub contact: Option<String>,
}

/// JSON payload posted to the feedback endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackPayload {
    pub campaign: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sentiment: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub focus_areas: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub improve: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub working_well: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact: Option<String>,
    pub app_version: String,
    pub os: String,
    pub arch: String,
}

fn trim_non_empty(
    value: Option<&str>,
    max_chars: usize,
    label: &str,
) -> Result<Option<String>, String> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > max_chars {
        return Err(format!(
            "{label} is too long (maximum {max_chars} characters)."
        ));
    }
    Ok(Some(trimmed.to_owned()))
}

/// Validate and normalize a user submission into the outbound JSON payload.
pub fn build_payload(submission: FeedbackSubmission) -> Result<FeedbackPayload, String> {
    let campaign = trim_non_empty(Some(&submission.campaign), MAX_CAMPAIGN_CHARS, "Campaign")?
        .unwrap_or_else(|| "manual".to_owned());
    let sentiment = trim_non_empty(
        submission.sentiment.as_deref(),
        MAX_SENTIMENT_CHARS,
        "Sentiment",
    )?;
    let improve = trim_non_empty(Some(&submission.improve), MAX_IMPROVE_CHARS, "Feedback")?;
    let working_well = trim_non_empty(
        submission.working_well.as_deref(),
        MAX_WORKING_WELL_CHARS,
        "What's working well",
    )?;
    let contact = trim_non_empty(submission.contact.as_deref(), MAX_CONTACT_CHARS, "Contact")?;

    if submission.focus_areas.len() > MAX_FOCUS_AREAS {
        return Err(format!(
            "Too many focus areas selected (maximum {MAX_FOCUS_AREAS})."
        ));
    }
    let mut focus_areas = Vec::with_capacity(submission.focus_areas.len());
    for area in &submission.focus_areas {
        if let Some(clean) = trim_non_empty(Some(area), MAX_FOCUS_AREA_CHARS, "Focus area")?
            && !focus_areas.contains(&clean)
        {
            focus_areas.push(clean);
        }
    }

    if sentiment.is_none() && focus_areas.is_empty() && improve.is_none() && working_well.is_none()
    {
        return Err("Enter a note or pick an option before sending.".into());
    }

    Ok(FeedbackPayload {
        campaign,
        sentiment,
        focus_areas,
        improve,
        working_well,
        contact,
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
    })
}

fn resolve_endpoint(override_url: Option<&str>) -> Result<String, String> {
    let raw = override_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_ENDPOINT);
    if !raw.starts_with("https://") && !raw.starts_with("http://") {
        return Err("Feedback endpoint must use http:// or https://.".into());
    }
    if raw.chars().any(char::is_whitespace) {
        return Err("Feedback endpoint cannot contain spaces.".into());
    }
    Ok(raw.to_owned())
}

fn post_feedback(endpoint: &str, payload: &FeedbackPayload) -> Result<(), String> {
    dial_core::install_tls_provider();
    let body = serde_json::to_vec(payload)
        .map_err(|e| format!("Could not encode feedback payload: {e}"))?;
    let client = Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(format!(
            "DialDesktop/{} (+https://dial.rootatlas.dev)",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .map_err(|e| format!("Could not initialize HTTP client: {e}"))?;
    let response = client
        .post(endpoint)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::ACCEPT, "application/json")
        .body(body)
        .send()
        .map_err(|e| format!("Could not reach the feedback server: {e}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "The feedback server returned HTTP {}.",
            status.as_u16()
        ));
    }
    Ok(())
}

/// Submit user feedback to the hosted Dial feedback endpoint.
#[tauri::command]
pub async fn submit_feedback(submission: FeedbackSubmission) -> Result<(), String> {
    let payload = build_payload(submission)?;
    let override_url = std::env::var(ENDPOINT_ENV).ok();
    let endpoint = resolve_endpoint(override_url.as_deref())?;
    tauri::async_runtime::spawn_blocking(move || post_feedback(&endpoint, &payload))
        .await
        .map_err(|e| format!("Feedback task failed: {e}"))?
}

#[cfg(test)]
mod tests;
