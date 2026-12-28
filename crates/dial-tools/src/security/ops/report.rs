//! The structured security results clients show: a scan list and one scan's report. Text output in
//! [`super`] and these values read the same stored scans.

use std::path::Path;

use serde_json::{Value, json};

use crate::security::contracts::{Finding, Scan, ScanStatus};
use crate::security::scan;
use crate::security::store::Store;

/// Findings, most severe first; equal severities keep their stored order.
pub fn by_severity(scan: &Scan) -> Vec<&Finding> {
    let mut findings: Vec<&Finding> = scan.findings.iter().collect();
    findings.sort_by_key(|finding| finding.severity as u8);
    findings
}

/// One scan without its findings. `interrupted` marks a scan recorded as running whose process is
/// gone: it will not finish.
pub fn summary(store: &Store, scan: &Scan) -> Value {
    let interrupted = scan.status == ScanStatus::Running
        && !scan::is_active(&scan.id)
        && !store.scan_claimed(&scan.id);
    json!({
        "id": scan.id,
        "status": scan.status,
        "interrupted": interrupted,
        "target": scan.target_kind,
        "created_at": scan.created_at,
        "completed_at": scan.completed_at,
        "revision": scan.revision,
        "findings": scan.findings.len(),
        "open": scan.findings.iter()
            .filter(|finding| finding.disposition == crate::security::contracts::Disposition::Open)
            .count(),
        "not_reviewed": scan.not_reviewed.len(),
    })
}

/// One scan's full report. Finding paths are relative to the repository; `project_path` is the same
/// file relative to `project_root`, or null when it lies outside that folder.
pub fn report(store: &Store, scan: &Scan, project_root: &Path) -> Value {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let inside = real(project_root)
        .strip_prefix(real(Path::new(store.repository_root())))
        .map(Path::to_path_buf)
        .ok();
    let project_path = |path: &str| -> Option<String> {
        let relative = Path::new(path).strip_prefix(inside.as_ref()?).ok()?;
        Some(relative.to_string_lossy().into_owned())
    };
    let findings: Vec<Value> = by_severity(scan)
        .into_iter()
        .map(|finding| {
            json!({
                "id": finding.id,
                "title": finding.title,
                "severity": finding.severity,
                "confidence": finding.confidence,
                "category": finding.category,
                "disposition": finding.disposition,
                "description": finding.description,
                "locations": finding.locations.iter()
                    .map(|at| json!({
                        "path": at.path,
                        "project_path": project_path(&at.path),
                        "line": at.start_line,
                    }))
                    .collect::<Vec<_>>(),
                "validation": finding.validation_status,
                "validation_summary": finding.validation_summary,
            })
        })
        .collect();
    json!({
        "scan": summary(store, scan),
        "findings": findings,
        "not_reviewed": scan.not_reviewed,
    })
}

#[cfg(test)]
mod tests;
