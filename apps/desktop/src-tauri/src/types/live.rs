//! The agent's eyes and hands on a Type's app while it is open in the window: open it, wait until
//! it has loaded, run a script inside it and read what it logged.
//!
//! The app runs in a sandboxed frame the main webview hosts (`AppFrame.vue`), which keeps a small
//! registry, `window.__dialTypes`: each call here is a fixed script evaluated in the main webview
//! that asks that registry, which talks to the frame by `postMessage`.

use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, Runtime};

use super::Store;

const POLL: Duration = Duration::from_millis(100);
/// How long a script inside the app may run.
const RUN_LIMIT: Duration = Duration::from_secs(15);
/// How long an app may take to load after it is opened or changed.
const LOAD_LIMIT: Duration = Duration::from_secs(10);

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Status {
    /// The app's frame is mounted and visible.
    pub open: bool,
    /// Its page finished loading (and the runtime said so).
    pub loaded: bool,
    /// The app version (`Full::app_version`) the frame shows.
    pub version: String,
    data_version: String,
    generation: u64,
    pub preview: bool,
    pub checks: Value,
    #[serde(skip)]
    logs: Vec<Log>,
}

impl Status {
    pub fn console(&self, all: bool) -> String {
        format_logs(&self.logs, all)
    }
}

#[derive(Debug, Deserialize)]
struct Log {
    level: String,
    text: String,
}

/// Evaluate `call` (an expression on `h`, the registry, giving a JSON string) in the main webview.
fn host<R: Runtime>(app: &AppHandle<R>, call: &str) -> Result<Value, String> {
    let view = app
        .get_webview("main")
        .ok_or("The Dial window is not open")?;
    let script = format!(
        "(() => {{ const h = window.__dialTypes; if (!h) return JSON.stringify({{error: 'The Desktop Type host is not ready'}}); return {call}; }})()"
    );
    let raw = crate::browser::eval_view_raw(&view, &script, Duration::from_secs(5))?;
    let value = crate::browser::unwrap_json(&raw)?;
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        return Err(error.to_owned());
    }
    Ok(value)
}

pub fn status<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<Status, String> {
    let value = host(app, &format!("h.status({})", json!(id)))?;
    serde_json::from_value(value).map_err(|e| format!("Unreadable status: {e}"))
}

fn versions<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<(String, String), String> {
    let full = app.state::<Store>().get(id)?;
    if !full.has_app {
        return Err("This Type has no app yet; write one with types_update".into());
    }
    Ok((full.app_version, full.data_version))
}

/// Wait for acknowledgement of the exact data snapshot, not just the HTML load event.
fn wait_loaded<R: Runtime>(
    app: &AppHandle<R>,
    id: &str,
    key: &str,
    visible: bool,
    limit: Duration,
) -> Result<Status, String> {
    let want = versions(app, id)?;
    let start = Instant::now();
    loop {
        let mut now = status(app, key)?;
        if (!visible || now.open) && now.loaded {
            if now.version == want.0 && now.data_version == want.1 {
                if versions(app, id)? != want {
                    return Err("The Type changed while loading; retry with the latest data".into());
                }
                now.logs = logs(app, key)?;
                return Ok(now);
            }
            if key != id {
                return Err("The Type changed during preview; retry with the latest data".into());
            }
        }
        if start.elapsed() >= limit {
            return Err(if visible && !now.open {
                "The Type is not visible. Show Dial Desktop and close any overlay".into()
            } else {
                "The Type's app did not acknowledge the current app and data in time".into()
            });
        }
        thread::sleep(POLL);
    }
}

fn logs<R: Runtime>(app: &AppHandle<R>, key: &str) -> Result<Vec<Log>, String> {
    serde_json::from_value(host(app, &format!("h.logs({})", json!(key)))?)
        .map_err(|e| format!("Unreadable console: {e}"))
}

/// Never switch sessions for inspection. A viewport request always gets a fresh,
/// read-only frame; otherwise prefer the user's live view, including its scroll.
fn inspect<R: Runtime, T>(
    app: &AppHandle<R>,
    id: &str,
    viewport: Option<&str>,
    pixels: bool,
    read: impl FnOnce(&str, &Status) -> Result<T, String>,
) -> Result<T, String> {
    let narrow = match viewport {
        Some("narrow") => true,
        Some("desktop") => false,
        None if status(app, id)?.open => {
            let now = wait_loaded(app, id, id, true, LOAD_LIMIT)?;
            return read(id, &now);
        }
        None => false,
        Some(_) => return Err("Expected viewport desktop or narrow".into()),
    };
    let started = host(
        app,
        &format!("h.preview({}, {narrow}, {pixels})", json!(id)),
    )?;
    let key = started["key"].as_str().ok_or("Preview did not start")?;
    let result = wait_loaded(app, id, key, pixels, LOAD_LIMIT).and_then(|now| read(key, &now));
    let closed = host(app, &format!("h.close({})", json!(key)));
    result.and_then(|value| closed.map(|_| value))
}

pub fn capture<R: Runtime, T>(
    app: &AppHandle<R>,
    id: &str,
    viewport: Option<&str>,
    read: impl FnOnce(&Status) -> Result<T, String>,
) -> Result<T, String> {
    inspect(app, id, viewport, true, |key, now| {
        let value = read(now)?;
        let after = status(app, key)?;
        if !after.open
            || !after.loaded
            || after.generation != now.generation
            || after.preview != now.preview
            || versions(app, id)? != (now.version.clone(), now.data_version.clone())
        {
            return Err("The Type changed during capture; retry with the latest data".into());
        }
        Ok(value)
    })
}

fn format_logs(logs: &[Log], all: bool) -> String {
    let shown: Vec<String> = logs
        .iter()
        .filter(|l| all || matches!(l.level.as_str(), "error" | "warn"))
        .map(|l| format!("[{}] {}", l.level, l.text))
        .collect();
    if shown.is_empty() {
        return if all {
            "Console: nothing logged.".into()
        } else {
            "Console: no errors or warnings.".into()
        };
    }
    let skipped = shown.len().saturating_sub(30);
    let mut out = String::from("Console:\n");
    if skipped > 0 {
        out.push_str(&format!("({skipped} earlier lines left out)\n"));
    }
    out.push_str(&shown[skipped..].join("\n"));
    out
}

/// Show type `id` in the window and wait for its app.
pub fn open<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<String, String> {
    app.emit("type-open", id).map_err(|e| e.to_string())?;
    let start = Instant::now();
    loop {
        match wait_loaded(app, id, id, true, Duration::from_millis(500)) {
            Ok(now) => {
                return Ok(format!(
                    "Opened it; the app has loaded. {}",
                    now.console(false)
                ));
            }
            Err(e) if e.contains("no app yet") => return Ok(format!("Opened it. {e}.")),
            Err(e) if start.elapsed() >= LOAD_LIMIT => return Err(e),
            Err(_) => {}
        }
    }
}

/// Send a validated DOM operation to the Type's frame.
pub fn run<R: Runtime>(app: &AppHandle<R>, id: &str, operation: &Value) -> Result<String, String> {
    if operation["action"] == "inspect" {
        return inspect(app, id, None, false, |key, now| {
            let text = interact(app, key, operation)?;
            let source = if now.preview {
                "Read-only offline preview"
            } else {
                "Live Type"
            };
            Ok(format!("{source}. {}\n{text}", now.console(false)))
        });
    }
    if !status(app, id)?.open {
        return Err("Click and fill require a visible live app; open it with types_open".into());
    }
    wait_loaded(app, id, id, true, LOAD_LIMIT)?;
    interact(app, id, operation)
}

fn interact<R: Runtime>(app: &AppHandle<R>, id: &str, operation: &Value) -> Result<String, String> {
    let started = host(app, &format!("h.run({}, {})", json!(id), operation))?;
    let key = started
        .get("key")
        .and_then(Value::as_u64)
        .ok_or("The app did not take the script")?;
    let start = Instant::now();
    let done = loop {
        let answer = host(app, &format!("h.result({key})"))?;
        if answer.get("pending").is_none() {
            break answer;
        }
        if start.elapsed() > RUN_LIMIT {
            return Err(format!(
                "The script did not finish within {} s. {}",
                RUN_LIMIT.as_secs(),
                format_logs(&logs(app, id)?, false)
            ));
        }
        thread::sleep(POLL);
    };
    let logs: Vec<Log> = done
        .get("logs")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let console = format_logs(&logs, true).replacen("Console:", "Console while it ran:", 1);
    if done.get("ok").and_then(Value::as_bool) != Some(true) {
        let error = done
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("The script failed");
        return Err(format!("{error}\n{console}"));
    }
    let value = done.get("value").cloned().unwrap_or(Value::Null);
    let mut text = serde_json::to_string_pretty(&value).unwrap_or_default();
    if text.len() > 20_000 {
        let mut end = 20_000;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\n[clipped]");
    }
    Ok(format!("Result:\n{text}\n{console}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_shows_problems_first_and_keeps_the_latest() {
        let log = |level: &str, text: &str| Log {
            level: level.into(),
            text: text.into(),
        };
        assert_eq!(
            format_logs(&[log("log", "hi")], false),
            "Console: no errors or warnings."
        );
        assert_eq!(
            format_logs(&[log("log", "hi"), log("error", "boom")], false),
            "Console:\n[error] boom"
        );
        let many: Vec<Log> = (0..35).map(|n| log("warn", &n.to_string())).collect();
        let out = format_logs(&many, true);
        assert!(out.starts_with("Console:\n(5 earlier lines left out)\n[warn] 5\n"));
        assert!(out.ends_with("[warn] 34"));
    }
}
