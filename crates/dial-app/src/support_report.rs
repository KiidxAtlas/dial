//! The diagnostic report every client offers for a bug report: versions, the saved model and safety
//! settings, memory readiness and which optional capabilities are set up. It leaves out
//! conversations, endpoints and installed paths; remaining text is redacted.
use crate::config::paths::{self, Layout};
use crate::config::types::Config;
use crate::setup::deps::{self, Env, Status};
use serde::Serialize;
use std::path::Path;

/// Plain text to paste into a bug report. A configuration that cannot be read is reported as such.
pub fn text(layout: &Layout, config: &anyhow::Result<Config>) -> String {
    let mut lines = vec![
        format!("Dial: {}", crate::build_info::VERSION),
        format!(
            "Platform: {} {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
    ];
    match config {
        Ok(config) => {
            let model = config.model.trim();
            lines.push(format!(
                "Provider: {}",
                config.provider.as_deref().unwrap_or("not set")
            ));
            lines.push(format!(
                "Model: {}",
                if model.is_empty() { "not set" } else { model }
            ));
            lines.push(format!("Approval setting: {}", name(&config.approval)));
            lines.push(format!("Sandbox setting: {}", name(&config.sandbox.mode)));
            // The rest of the memory text lists every backend, which says nothing about this one.
            lines.extend(
                crate::setup::memory::doctor_text(config)
                    .lines()
                    .take_while(|line| !line.starts_with("Backends"))
                    .map(str::to_owned),
            );
        }
        Err(error) => lines.push(format!("Settings could not be read: {error:#}")),
    }
    let rows = deps::report(&Env::for_layout(layout));
    for (label, status) in [
        ("Capabilities ready", Status::Ready),
        ("Not set up", Status::Missing),
        ("Not available on this computer", Status::Unavailable),
    ] {
        let ids: Vec<&str> = rows
            .iter()
            .filter(|row| row.status == status)
            .map(|row| row.id)
            .collect();
        if !ids.is_empty() {
            lines.push(format!("{label}: {}", ids.join(", ")));
        }
    }
    let home = paths::home_dir();
    let folders = [
        (Some(layout.project_root.as_path()), "<project>"),
        (Some(layout.user_dir.as_path()), "<dial home>"),
        (home.as_deref(), "~"),
    ];
    scrub(&lines.join("\n"), &folders)
}

/// The name a setting has in the configuration file.
fn name(value: &impl Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_owned())
}

/// Redact credentials, then replace each folder, which can name the user or a private project.
fn scrub(text: &str, folders: &[(Option<&Path>, &str)]) -> String {
    let mut text = crate::storage::redact::redact_text(text).into_owned();
    let mut folders: Vec<(String, &str)> = folders
        .iter()
        // A filesystem root would match every path.
        .filter_map(|(path, label)| path.filter(|p| p.parent().is_some()).map(|p| (p, *label)))
        .map(|(path, label)| (path.display().to_string(), label))
        .collect();
    // Longest first, so a folder inside another keeps its own label.
    folders.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
    for (path, label) in folders {
        text = text.replace(&path, label);
    }
    text
}

#[cfg(test)]
mod tests;
