use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::fs;
use std::path::Path;

#[derive(Debug, Deserialize)]
struct ReleaseKeys {
    desktop: DesktopKeys,
}

#[derive(Debug, Deserialize)]
struct DesktopKeys {
    minisign_pubkey: String,
    windows_publisher: String,
}

#[derive(Debug, Deserialize)]
struct TauriReleaseConfig {
    plugins: Option<TauriPlugins>,
}

#[derive(Debug, Deserialize)]
struct TauriPlugins {
    updater: Option<TauriUpdater>,
}

#[derive(Debug, Deserialize)]
struct TauriUpdater {
    pubkey: Option<String>,
}

fn check_contains(path: &Path, needle: &str, label: &str, drift: &mut Vec<String>) -> Result<()> {
    if !path.is_file() {
        return Ok(());
    }
    let text =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    if !text.contains(needle) {
        drift.push(format!(
            "{}: missing expected {label} from infra/release/keys.json",
            path.display()
        ));
    }
    Ok(())
}

pub fn run(root: &Path, _check_only: bool) -> Result<()> {
    let keys_path = root.join("infra/release/keys.json");
    let raw = fs::read_to_string(&keys_path)
        .with_context(|| format!("failed to read {}", keys_path.display()))?;
    let keys: ReleaseKeys = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse {}", keys_path.display()))?;

    let mut drift = Vec::new();

    // 1. Desktop Tauri release config pubkey.
    let tauri_release_path = root.join("apps/desktop/src-tauri/tauri.release.conf.json");
    if tauri_release_path.is_file() {
        let tauri_raw = fs::read_to_string(&tauri_release_path)
            .with_context(|| format!("failed to read {}", tauri_release_path.display()))?;
        let tauri: TauriReleaseConfig = serde_json::from_str(&tauri_raw)
            .with_context(|| format!("failed to parse {}", tauri_release_path.display()))?;
        let actual = tauri
            .plugins
            .and_then(|p| p.updater)
            .and_then(|u| u.pubkey)
            .unwrap_or_default();
        if actual != keys.desktop.minisign_pubkey {
            drift.push(format!(
                "{}: plugins.updater.pubkey does not match infra/release/keys.json",
                tauri_release_path.display()
            ));
        }
    }

    // 2. Canonical combined installers inside infra/release/installers/.
    let sh_path = root.join("infra/release/installers/install-all.sh");
    check_contains(
        &sh_path,
        &keys.desktop.minisign_pubkey,
        "desktop.minisign_pubkey",
        &mut drift,
    )?;

    let ps1_path = root.join("infra/release/installers/install-all.ps1");
    check_contains(
        &ps1_path,
        &keys.desktop.minisign_pubkey,
        "desktop.minisign_pubkey",
        &mut drift,
    )?;
    check_contains(
        &ps1_path,
        &keys.desktop.windows_publisher,
        "desktop.windows_publisher",
        &mut drift,
    )?;

    // 3. Sibling dial-web repo installers when checked out side-by-side.
    if let Some(parent) = root.parent() {
        let web_sh = parent.join("dial-web/public/install.sh");
        let web_ps1 = parent.join("dial-web/public/install.ps1");
        check_contains(
            &web_sh,
            &keys.desktop.minisign_pubkey,
            "desktop.minisign_pubkey",
            &mut drift,
        )?;
        check_contains(
            &web_ps1,
            &keys.desktop.minisign_pubkey,
            "desktop.minisign_pubkey",
            &mut drift,
        )?;
        check_contains(
            &web_ps1,
            &keys.desktop.windows_publisher,
            "desktop.windows_publisher",
            &mut drift,
        )?;
    }

    if !drift.is_empty() {
        bail!("release key drift detected:\n  - {}", drift.join("\n  - "));
    }
    println!("release-sync: all release signing keys and installers match infra/release/keys.json");
    Ok(())
}
