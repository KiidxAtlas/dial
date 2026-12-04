use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::fs;
use std::path::Path;

const REQUIRED_PLATFORMS: &[&str] = &["macos", "linux", "windows"];
const REQUIRED_CAPABILITIES: &[&str] = &[
    "sandbox",
    "pty",
    "local_inference",
    "webview_capture",
    "vm_hypervisor",
    "service_manager",
    "notifications",
    "learn",
];

pub fn run(root: &Path) -> Result<()> {
    let path = root.join("infra/compatibility/matrix.json");
    let raw =
        fs::read_to_string(&path).with_context(|| format!("failed to read {}", path.display()))?;
    let doc: Value = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse {}", path.display()))?;
    let platforms = doc
        .get("platforms")
        .and_then(Value::as_object)
        .context("infra/compatibility/matrix.json missing top-level `platforms` object")?;

    let mut errors = Vec::new();
    for os in REQUIRED_PLATFORMS {
        let Some(entry) = platforms.get(*os).and_then(Value::as_object) else {
            errors.push(format!("missing platform `{os}` in matrix.json"));
            continue;
        };
        for cap in REQUIRED_CAPABILITIES {
            if !entry.contains_key(*cap) {
                errors.push(format!("platform `{os}` missing capability `{cap}`"));
            }
        }
    }
    if !errors.is_empty() {
        bail!(
            "compatibility matrix violations:\n  - {}",
            errors.join("\n  - ")
        );
    }
    println!(
        "compatibility: infra/compatibility/matrix.json covers {} platforms x {} capabilities",
        REQUIRED_PLATFORMS.len(),
        REQUIRED_CAPABILITIES.len()
    );
    Ok(())
}
