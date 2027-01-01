//! Bounded whole-file write requests and machine-readable persistence receipts.
use crate::tools::{
    ToolOutput, Workspace, edit::edit_transaction::Change, opt_bool, present, req_str,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
pub(super) const MAX_FILES: usize = 64;
pub(super) const MAX_TOTAL: usize = 8 * 1024 * 1024;

/// One validated destination's opt-in semantics, kept next to its transaction snapshot.
pub(crate) struct Policy {
    pub path: std::path::PathBuf,
    pub idempotent: bool,
    pub exact_sha256: Option<String>,
}

pub(in crate::tools) fn entries(args: &Value) -> Result<Vec<&Value>, String> {
    let object = args
        .as_object()
        .ok_or("write arguments must be an object")?;
    let batch = present(args, "files");
    let allowed: &[&str] = if batch {
        &[
            "files",
            "action",
            "verify",
            "acceptance",
            "allow_syntax_errors",
            "receipt",
        ]
    } else {
        &[
            "path",
            "content",
            "source",
            "encoding",
            "action",
            "if_absent",
            "expected_sha256",
            "idempotent",
            "executable",
            "receipt",
            "verify",
            "acceptance",
            "allow_syntax_errors",
        ]
    };
    let unexpected: Vec<&str> = object
        .iter()
        .filter(|(key, value)| !value.is_null() && !allowed.contains(&key.as_str()))
        .map(|(key, _)| key.as_str())
        .collect();
    if !unexpected.is_empty() {
        return Err(format!(
            "write contains unknown fields or mixes single-file and batch arguments: {}",
            unexpected.join(", ")
        ));
    }
    if present(args, "action") {
        let action = req_str(args, "action")?;
        if !matches!(action, "create" | "write" | "overwrite") {
            return Err(format!(
                "write action must be create, write or overwrite (got {action})"
            ));
        }
    }
    opt_bool(args, "receipt")?;
    let entries = if batch {
        let files = args["files"].as_array().ok_or("files must be an array")?;
        if files.is_empty() || files.len() > MAX_FILES {
            return Err(format!("files requires 1..{MAX_FILES} entries"));
        }
        files.iter().collect()
    } else {
        vec![args]
    };
    for entry in &entries {
        let object = entry
            .as_object()
            .ok_or("each write entry must be an object")?;
        if batch
            && object.iter().any(|(key, value)| {
                !value.is_null()
                    && !matches!(
                        key.as_str(),
                        "path"
                            | "content"
                            | "source"
                            | "if_absent"
                            | "expected_sha256"
                            | "idempotent"
                            | "executable"
                    )
            })
        {
            return Err("batch entries accept path, content/source, if_absent, expected_sha256, idempotent and executable only; binary and remote batches are unsupported".into());
        }
        let path = req_str(entry, "path")?;
        if batch && path.starts_with("ssh://") {
            return Err("remote writes cannot be batched".into());
        }
        if present(entry, "content") == present(entry, "source") {
            return Err("supply exactly one of content or source for each write".into());
        }
        if present(entry, "content") {
            req_str(entry, "content")?;
        }
        if present(entry, "source") {
            let source = entry["source"]
                .as_object()
                .ok_or("source must be an artifact object")?;
            if source.iter().any(|(key, value)| {
                !value.is_null() && !matches!(key.as_str(), "artifact" | "sha256")
            }) {
                return Err("source accepts only artifact and sha256".into());
            }
            let uri = req_str(&entry["source"], "artifact")?;
            if !uri.starts_with("artifact://") {
                return Err("source.artifact must be an immutable artifact:// reference".into());
            }
            validate_hash(req_str(&entry["source"], "sha256")?)?;
        }
        opt_bool(entry, "if_absent")?;
        opt_bool(entry, "idempotent")?;
        opt_bool(entry, "executable")?;
        if present(entry, "expected_sha256") {
            validate_hash(req_str(entry, "expected_sha256")?)?;
            if entry["if_absent"] == true {
                return Err("if_absent and expected_sha256 are mutually exclusive".into());
            }
        }
    }
    Ok(entries)
}

pub(in crate::tools) fn targets(args: &Value) -> Result<Vec<String>, String> {
    if present(args, "files") {
        if present(args, "path") {
            return Err("write cannot mix path and files".into());
        }
        let files = args["files"].as_array().ok_or("files must be an array")?;
        if files.is_empty() || files.len() > MAX_FILES {
            return Err(format!("files requires 1..{MAX_FILES} entries"));
        }
        files
            .iter()
            .map(|entry| req_str(entry, "path").map(str::to_owned))
            .collect()
    } else {
        Ok(vec![req_str(args, "path")?.to_owned()])
    }
}

fn validate_hash(hash: &str) -> Result<(), String> {
    if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("sha256 must contain exactly 64 hexadecimal digits".into());
    }
    Ok(())
}

pub(in crate::tools) fn artifact_bytes(
    ws: &Workspace,
    entry: &Value,
    limit: usize,
) -> Result<Vec<u8>, String> {
    let source = &entry["source"];
    let uri = req_str(source, "artifact")?;
    let expected = req_str(source, "sha256")?;
    validate_hash(expected)?;
    let bytes = ws
        .artifacts()
        .ok_or("source requires an artifact store")?
        .exact_bytes(uri, limit)
        .map_err(|error| format!("reading write source: {error:#}"))?;
    let actual = dial_core::sha256_hex(&bytes);
    if !actual.eq_ignore_ascii_case(expected)
        || !crate::storage::artifact::artifact_id(uri)
            .is_ok_and(|id| id.eq_ignore_ascii_case(&actual))
    {
        return Err("artifact source SHA-256 mismatch; nothing was written".into());
    }
    Ok(bytes)
}

pub(in crate::tools) fn plan(
    ws: &Workspace,
    args: &Value,
) -> Result<(Vec<Change>, Vec<Policy>), String> {
    let mut paths = BTreeSet::new();
    let mut total = 0usize;
    let mut changes = Vec::new();
    let mut policies = Vec::new();
    for entry in entries(args)? {
        let path = ws.resolve(req_str(entry, "path")?)?;
        if !paths.insert(path.clone())
            || paths.iter().any(|other| {
                other != &path && (path.starts_with(other) || other.starts_with(&path))
            })
        {
            return Err("write destinations duplicate or overlap; nothing was written".into());
        }
        let mut resolved = entry.clone();
        let exact_sha256 = if present(entry, "source") {
            let bytes = artifact_bytes(ws, entry, 1024 * 1024)?;
            let text = String::from_utf8(bytes).map_err(|_| "text write source is not UTF-8; use encoding=base64 for a single new binary file")?;
            resolved["content"] = json!(text);
            Some(req_str(&entry["source"], "sha256")?.to_ascii_lowercase())
        } else {
            None
        };
        total = total
            .checked_add(req_str(&resolved, "content")?.len())
            .ok_or("write size overflow")?;
        if total > MAX_TOTAL {
            return Err("write batch exceeds the 8 MiB total limit".into());
        }
        // Preserve source so write_plan knows not to strip display-like bytes from artifacts.
        let mut planned = super::files::write_plan(ws, &resolved)?;
        let mut change = planned
            .pop()
            .ok_or("write planner produced no destination")?;
        change.exact = exact_sha256.is_some();
        policies.push(Policy {
            path,
            idempotent: entry["idempotent"] == true,
            exact_sha256,
        });
        changes.push(change);
    }
    Ok((changes, policies))
}

pub(super) fn preconditions(entry: &Value, change: &Change) -> Result<(), String> {
    if entry["if_absent"] == true && change.before.is_some() {
        return Err(
            "if_absent precondition failed: destination exists; nothing was written".into(),
        );
    }
    if present(entry, "expected_sha256") {
        let expected = req_str(entry, "expected_sha256")?;
        let matches = change.before.as_ref().is_some_and(|before| {
            crate::tools::edit::edit_source::revision_hex(&before.text)
                .eq_ignore_ascii_case(expected)
        });
        if !matches {
            return Err("expected_sha256 precondition failed; nothing was written".into());
        }
    }
    Ok(())
}

pub(crate) fn receipt(ws: &Workspace, change: &Change, outcome: &str) -> Value {
    let after = change.after.as_deref().unwrap_or_default();
    json!({"path":ws.rel(&change.path),"outcome":outcome,"changed":outcome != "unchanged",
        "bytes":after.len(),"lines":crate::tools::edit::hashline::split_lines(&crate::tools::edit::hashline::normalize(after)).len(),
        "sha256":crate::tools::edit::edit_source::revision_hex(after),
        "tag":crate::tools::edit::hashline::tag_of(&crate::tools::edit::hashline::normalize(after))})
}

/// Post-commit evidence only: compare the admitted snapshot with the final (possibly
/// repaired) revision before interpreting it. Never read disk for an editor-owned write.
pub(crate) fn saved_structure(ws: &Workspace, policy: &Policy, receipt: &Value) -> Option<Value> {
    const LIMIT: u64 = 256 * 1024;
    if receipt["changed"] != true
        || receipt["bytes"].as_u64()? > LIMIT
        || ws.client_files().is_some()
    {
        return None;
    }
    let format = policy.path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(format.as_str(), "json" | "csv" | "tsv") {
        return None;
    }
    let bytes =
        crate::tools::knowledge::evidence::source::read_bounded(ws, policy.path.to_str()?, LIMIT);
    // A digest mismatch invalidates the read-back, not the syntax of either revision.
    // Keep `valid` as the combined verdict for existing receipt consumers.
    let mut check = json!({"format":format,"scope":"structure_only"});
    let Ok(bytes) = bytes else {
        check["detail"] = json!("read-back unavailable; inspect destination");
        return Some(check);
    };
    let matches = dial_core::sha256_hex(&bytes) == receipt["sha256"].as_str()?;
    check["bytes_match"] = json!(matches);
    if !matches {
        check["valid"] = json!(false);
        check["detail"] = json!("SHA-256 mismatch; re-read destination before editing");
        return Some(check);
    }
    let result = structure(&format, &bytes);
    check["valid"] = json!(result.is_ok());
    check["detail"] = json!(result.unwrap_or_else(|error| error));
    Some(check)
}

fn structure(format: &str, bytes: &[u8]) -> Result<String, String> {
    if format == "json" {
        let value = serde_json::from_slice::<Value>(bytes)
            .map_err(|e| format!("JSON parse error at {}:{}", e.line(), e.column()))?;
        return Ok(match value {
            Value::Object(fields) => format!("object, {} keys", fields.len()),
            Value::Array(items) => format!("array, {} items", items.len()),
            _ => "scalar".into(),
        });
    }
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(if format == "tsv" { b'\t' } else { b',' })
        .has_headers(false)
        .from_reader(bytes);
    let mut record = csv::StringRecord::new();
    let mut count = 0;
    let mut width = 0;
    while reader.read_record(&mut record).map_err(|e| e.to_string())? {
        count += 1;
        width = record.len();
    }
    if count == 0 {
        return Err("no records; check source".into());
    }
    Ok(format!("{count} records × {width} fields"))
}

pub(in crate::tools) fn output(
    ws: &Workspace,
    args: &Value,
    execution: &crate::tools::edit::editing::Execution<'_>,
) -> Result<ToolOutput, String> {
    crate::tools::edit::editing::verify_targets(args)?;
    crate::tools::edit::editing::acceptance_check(args)?;
    let execution = crate::tools::edit::editing::Execution {
        syntax: crate::tools::edit::editing::syntax_gate(ws, args)?,
        ..*execution
    };
    let (changes, policies) = plan(ws, args)?;
    crate::tools::edit::editing::finish_write_with(ws, changes, &execution, &policies, args)
}

pub(in crate::tools) fn schema(description: &str) -> Value {
    let mut properties = json!({
        "path":{"type":"string","description":"Workspace path (or ssh://host/path for remote UTF-8 writes); creates parent directories."},
        "content":{"type":"string","description":"Full file text (or base64 string with encoding=base64)."},
        "source":{"type":"object","description":"Exact bytes from an immutable artifact:// URI; pass either source or content.","properties":{
            "artifact":{"type":"string","description":"Immutable artifact://SHA256 reference."},
            "sha256":{"type":"string","minLength":64,"maxLength":64,"description":"Expected 64-hex SHA-256 matching the artifact."}},"required":["artifact","sha256"],"additionalProperties":false},
        "if_absent":{"type":"boolean","description":"Require missing destination, even on retries; not with expected_sha256."},
        "expected_sha256":{"type":"string","minLength":64,"maxLength":64,"description":"Require this existing revision; still read first; not with if_absent or encoding."},
        "idempotent":{"type":"boolean","description":"Witnessed equal bytes succeed unchanged; no progress credit."},
        "executable":{"type":"boolean","description":"Mark file executable (chmod +x on Unix)."}
    });
    let mut entry_properties = properties.clone();
    for property in entry_properties.as_object_mut().unwrap().values_mut() {
        property.as_object_mut().unwrap().remove("description");
    }
    let entry = json!({"type":"object","properties":entry_properties,"required":["path"],"additionalProperties":false});
    properties["files"] = json!({"type":"array","minItems":1,"maxItems":MAX_FILES,"items":entry,
        "description":"Local UTF-8 batch instead of path/content/source. Rollback transaction, not crash-atomic; no binary/SSH batches."});
    properties["encoding"] = json!({"type":"string","enum":["base64"],"description":"Single NEW binary file: base64 content or raw artifact source; parent must exist. Not with verify, acceptance, allow_syntax_errors, expected_sha256 or idempotent."});
    properties["action"] = json!({"type":"string","enum":["create","write","overwrite"],"description":"Optional no-op action alias; write creates or overwrites by default."});
    properties["receipt"] = json!({"type":"boolean","description":"Compact text receipt; structured data always returned."});
    properties["allow_syntax_errors"] =
        json!({"type":"boolean","description":"Only for a parser dialect gap in valid code."});
    properties["verify"] = crate::tools::edit::editing::verify_property();
    properties["acceptance"] = crate::tools::edit::editing::acceptance_property();
    let mut schema = crate::tools::tool_schema("write", description, properties, &[]);
    schema["function"]["parameters"]["minProperties"] = json!(1);
    schema
}

#[cfg(test)]
mod tests;
