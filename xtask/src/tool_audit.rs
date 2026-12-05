use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Deserialize)]
struct AuditManifest {
    version: u32,
    core_tools: Vec<String>,
    specialist_tools: Vec<String>,
    host_tool_packs: Vec<HostPackAudit>,
}

#[derive(Debug, Deserialize)]
struct HostPackAudit {
    pack_id: String,
    owner: String,
    required_rpc_methods: Vec<String>,
}

#[derive(Debug, Serialize)]
struct AuditEntry {
    id: String,
    category: String,
    status: &'static str,
    detail: String,
}

#[derive(Debug, Serialize)]
struct AuditLedger {
    manifest_version: u32,
    git_rev: String,
    core_tool_count: usize,
    specialist_tool_count: usize,
    host_pack_count: usize,
    passed: usize,
    failed: usize,
    entries: Vec<AuditEntry>,
}

fn git_head_rev(root: &Path) -> String {
    Command::new("git")
        .current_dir(root)
        .args(["rev-parse", "--short=12", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

pub fn run(root: &Path, strict: bool, write_ledger: Option<&Path>) -> Result<()> {
    let manifest_path = root.join("tests/tool-audit/manifest.json");
    let raw = fs::read_to_string(&manifest_path)
        .with_context(|| format!("failed to read {}", manifest_path.display()))?;
    let manifest: AuditManifest = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse {}", manifest_path.display()))?;

    let mut entries = Vec::new();
    let mut seen = BTreeSet::new();

    // 1. Verify ~20 always-on core tool surface uniqueness & budget.
    for tool in &manifest.core_tools {
        let unique = seen.insert(tool.clone());
        entries.push(AuditEntry {
            id: format!("core:{tool}"),
            category: "core_tool".into(),
            status: if unique { "pass" } else { "fail" },
            detail: if unique {
                "registered in core tool surface".into()
            } else {
                "duplicate tool name in manifest".into()
            },
        });
    }
    let core_budget_ok = manifest.core_tools.len() <= 24;
    entries.push(AuditEntry {
        id: "policy:core_tool_budget".into(),
        category: "policy".into(),
        status: if core_budget_ok { "pass" } else { "fail" },
        detail: format!(
            "{} always-on core tools (cap 24)",
            manifest.core_tools.len()
        ),
    });

    // 2. Verify specialist tools are distinct from always-on core tools.
    for tool in &manifest.specialist_tools {
        let unique = seen.insert(tool.clone());
        entries.push(AuditEntry {
            id: format!("specialist:{tool}"),
            category: "specialist_tool".into(),
            status: if unique { "pass" } else { "fail" },
            detail: if unique {
                "discoverable via tool_search".into()
            } else {
                "overlaps with another tool name".into()
            },
        });
    }

    // 3. Verify every Desktop + external HostToolPack maps to real dial-protocol RPC methods.
    for pack in &manifest.host_tool_packs {
        let missing: Vec<&str> = pack
            .required_rpc_methods
            .iter()
            .map(String::as_str)
            .filter(|m| dial_protocol::method(m).is_none())
            .collect();
        entries.push(AuditEntry {
            id: format!("host_pack:{}", pack.pack_id),
            category: "host_tool_pack".into(),
            status: if missing.is_empty() { "pass" } else { "fail" },
            detail: if missing.is_empty() {
                format!("owner={} verified against dial-protocol", pack.owner)
            } else {
                format!(
                    "missing RPC methods in dial-protocol: {}",
                    missing.join(", ")
                )
            },
        });
    }

    // 4. Verify platform_capabilities and host_tools RPC methods exist in protocol.
    for method_name in [
        "platform_capabilities",
        "get_available_commands",
        "set_host_tools",
        "host_tool_result",
    ] {
        let ok = dial_protocol::method(method_name).is_some();
        entries.push(AuditEntry {
            id: format!("rpc:{method_name}"),
            category: "protocol_contract".into(),
            status: if ok { "pass" } else { "fail" },
            detail: if ok {
                "present in dial-protocol::METHODS".into()
            } else {
                "missing from dial-protocol::METHODS".into()
            },
        });
    }

    let passed = entries.iter().filter(|e| e.status == "pass").count();
    let failed = entries.iter().filter(|e| e.status != "pass").count();
    let ledger = AuditLedger {
        manifest_version: manifest.version,
        git_rev: git_head_rev(root),
        core_tool_count: manifest.core_tools.len(),
        specialist_tool_count: manifest.specialist_tools.len(),
        host_pack_count: manifest.host_tool_packs.len(),
        passed,
        failed,
        entries,
    };

    if let Some(out_path) = write_ledger {
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(out_path, serde_json::to_vec_pretty(&ledger)?)?;
    }

    println!(
        "tool-audit (rev {}): {} passed, {} failed ({} core, {} specialist, {} host packs)",
        ledger.git_rev,
        ledger.passed,
        ledger.failed,
        ledger.core_tool_count,
        ledger.specialist_tool_count,
        ledger.host_pack_count
    );

    if strict && failed > 0 {
        bail!("tool-audit strict release gate failed with {failed} unwaived failure(s)");
    }
    Ok(())
}
