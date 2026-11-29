//! Transient UI context attached by a client (such as Dial Desktop) to a `send` request.
//!
//! Carries bounded display metadata (voice mode, active panel, focused file/diff, active browser
//! tab). The engine never treats display metadata as user instructions or permission grants.

use dial_agent::agent::{ClientBrowserFocus, ClientContext, ClientFileFocus};
use serde_json::Value;

const MAX_PANEL_BYTES: usize = 64;
const MAX_PATH_BYTES: usize = 512;
const MAX_SELECTION_BYTES: usize = 2048;
const MAX_URL_BYTES: usize = 1024;
const MAX_TITLE_BYTES: usize = 256;

/// Parse and bound optional `params.client_context`. Absent or `null` returns `Ok(None)`.
pub(crate) fn parse(params: &Value) -> Result<Option<ClientContext>, String> {
    let Some(raw) = params.get("client_context") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let Some(obj) = raw.as_object() else {
        return Err("client_context must be an object or null".to_owned());
    };
    let voice_mode = match obj.get("voice_mode") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err("client_context.voice_mode must be a boolean".to_owned()),
    };
    let active_panel = parse_opt_string(obj.get("active_panel"), "active_panel", MAX_PANEL_BYTES)?;
    let active_file = parse_file(obj.get("active_file"))?;
    let browser = parse_browser(obj.get("browser"))?;
    let ctx = ClientContext {
        voice_mode,
        active_panel,
        active_file,
        browser,
    };
    Ok((!ctx.is_empty()).then_some(ctx))
}

fn parse_opt_string(
    value: Option<&Value>,
    field: &str,
    max_bytes: usize,
) -> Result<Option<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if trimmed.len() > max_bytes {
                return Err(format!("client_context.{field} exceeds {max_bytes} bytes"));
            }
            Ok(Some(trimmed.to_owned()))
        }
        Some(_) => Err(format!("client_context.{field} must be a string")),
    }
}

fn parse_file(value: Option<&Value>) -> Result<Option<ClientFileFocus>, String> {
    let Some(raw) = value else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let Some(obj) = raw.as_object() else {
        return Err("client_context.active_file must be an object".to_owned());
    };
    let Some(path) = parse_opt_string(obj.get("path"), "active_file.path", MAX_PATH_BYTES)? else {
        return Err("client_context.active_file.path must be a non-empty string".to_owned());
    };
    let lines = match obj.get("lines") {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) if items.len() == 2 => {
            let start = items[0]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&n| n >= 1)
                .ok_or_else(|| "client_context.active_file.lines[0] must be >= 1".to_owned())?;
            let end = items[1]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&n| n >= start)
                .ok_or_else(|| {
                    "client_context.active_file.lines[1] must be >= lines[0]".to_owned()
                })?;
            Some((start, end))
        }
        Some(_) => {
            return Err("client_context.active_file.lines must be [start, end]".to_owned());
        }
    };
    let selection = parse_opt_string(
        obj.get("selection"),
        "active_file.selection",
        MAX_SELECTION_BYTES,
    )?;
    let dirty = match obj.get("dirty") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(flag)) => Some(*flag),
        Some(_) => return Err("client_context.active_file.dirty must be a boolean".to_owned()),
    };
    Ok(Some(ClientFileFocus {
        path,
        lines,
        selection,
        dirty,
    }))
}

fn parse_browser(value: Option<&Value>) -> Result<Option<ClientBrowserFocus>, String> {
    let Some(raw) = value else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let Some(obj) = raw.as_object() else {
        return Err("client_context.browser must be an object".to_owned());
    };
    let Some(url) = parse_opt_string(obj.get("url"), "browser.url", MAX_URL_BYTES)? else {
        return Err("client_context.browser.url must be a non-empty string".to_owned());
    };
    let title = parse_opt_string(obj.get("title"), "browser.title", MAX_TITLE_BYTES)?;
    let visible = match obj.get("visible") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(flag)) => Some(*flag),
        Some(_) => return Err("client_context.browser.visible must be a boolean".to_owned()),
    };
    Ok(Some(ClientBrowserFocus {
        url,
        title,
        visible,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn absent_or_null_returns_none() {
        assert_eq!(parse(&json!({"text": "hi"})).unwrap(), None);
        assert_eq!(
            parse(&json!({"text": "hi", "client_context": null})).unwrap(),
            None
        );
        assert_eq!(
            parse(&json!({"text": "hi", "client_context": {}})).unwrap(),
            None
        );
    }

    #[test]
    fn parses_full_client_context() {
        let parsed = parse(&json!({
            "client_context": {
                "voice_mode": true,
                "active_panel": "changes",
                "active_file": {
                    "path": "src/App.vue",
                    "lines": [12, 30],
                    "selection": "const x = 1;",
                    "dirty": true
                },
                "browser": {
                    "url": "http://localhost:1420/settings",
                    "title": "Settings",
                    "visible": true
                }
            }
        }))
        .unwrap()
        .unwrap();
        assert!(parsed.voice_mode);
        assert_eq!(parsed.active_panel.as_deref(), Some("changes"));
        let file = parsed.active_file.unwrap();
        assert_eq!(file.path, "src/App.vue");
        assert_eq!(file.lines, Some((12, 30)));
        assert_eq!(file.selection.as_deref(), Some("const x = 1;"));
        assert_eq!(file.dirty, Some(true));
        let browser = parsed.browser.unwrap();
        assert_eq!(browser.url, "http://localhost:1420/settings");
        assert_eq!(browser.title.as_deref(), Some("Settings"));
        assert_eq!(browser.visible, Some(true));
    }

    #[test]
    fn rejects_invalid_fields_and_oversize_values() {
        assert!(parse(&json!({"client_context": "bad"})).is_err());
        assert!(parse(&json!({"client_context": {"voice_mode": "yes"}})).is_err());
        assert!(parse(&json!({"client_context": {"active_file": {"path": ""}}})).is_err());
        assert!(
            parse(&json!({"client_context": {"active_file": {"path": "a.rs", "lines": [5, 2]}}}))
                .is_err()
        );
        let big = "x".repeat(MAX_SELECTION_BYTES + 1);
        assert!(
            parse(&json!({"client_context": {"active_file": {"path": "a.rs", "selection": big}}}))
                .is_err()
        );
        assert!(
            parse(&json!({"client_context": {"browser": {"url": "http://x", "visible": "yes"}}}))
                .is_err()
        );
    }
}
