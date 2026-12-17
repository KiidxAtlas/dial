//! Desktop-wide capture interlock. A private marker, inherited by path by each RPC worker,
//! also covers new sessions and agent rebuilds. Never rewrite project or global preferences.
use super::{Shared, Tabs, collab, engine, launcher, main_only, rpc_reply};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State, Webview};

#[cfg(test)]
mod tests;

pub(super) fn marker(shared: &Shared) -> Option<PathBuf> {
    launcher::app_dir(shared.home.as_deref().map(Path::new)).map(|dir| dir.join("capture.paused"))
}

fn set_marker(path: &Path, paused: bool) -> std::io::Result<()> {
    if paused {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match std::fs::File::create_new(path) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e),
            _ => Ok(()),
        }
    } else {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

pub(super) fn allow_capture(shared: &Shared) -> Result<(), String> {
    if marker(shared).is_some_and(|path| path.try_exists().unwrap_or(true)) {
        return Err("Resume capture in the composer’s privacy menu first".into());
    }
    Ok(())
}

#[tauri::command]
pub(super) fn capture_paused(shared: State<'_, Shared>) -> bool {
    allow_capture(&shared).is_err()
}

enum Check {
    Replay,
    Voice { listening: bool },
}

impl Check {
    fn confirmed(&self, value: &serde_json::Value, paused: bool) -> bool {
        match self {
            Self::Replay => {
                value["capture_paused"] == paused && (!paused || value["recording"] == false)
            }
            Self::Voice { listening } => {
                value["live"] == false && (!listening || value["capture_released"] == true)
            }
        }
    }
}

fn reconcile(tabs: &mut Tabs, paused: bool, checks: &mut Checks) {
    for tab in tabs.iter_mut() {
        let Some(engine) = &tab.engine else { continue };
        if paused {
            let listening = tab.model.voice.capture_requested();
            for command in tab.model.voice.stop_listening() {
                checks.push((Check::Voice { listening }, engine.submit(command)));
            }
        }
        checks.push((
            Check::Replay,
            engine.rpc("replay_status", serde_json::json!({})),
        ));
    }
}

#[tauri::command]
pub(super) async fn set_capture_paused(
    webview: Webview,
    shared: State<'_, Shared>,
    paused: bool,
) -> Result<(), String> {
    main_only(&webview, "change capture privacy")?;
    let mut checks = Vec::new();
    {
        let mut inner = shared.lock();
        let path = marker(&shared).ok_or("Desktop privacy storage is unavailable")?;
        set_marker(&path, paused)
            .map_err(|err| format!("Could not change capture privacy: {err}"))?;
        apply(&shared, &mut inner, paused, &mut checks)?;
    }
    collab::web::sync_capture(webview.app_handle());
    shared.poke();
    confirm(checks, paused).await
}

type Checks = Vec<(Check, Result<engine::RpcReply, String>)>;

fn apply(
    shared: &Shared,
    inner: &mut super::Inner,
    paused: bool,
    checks: &mut Checks,
) -> Result<(), String> {
    inner.capture_paused = paused;
    if paused {
        collab::wake::clear_requests(inner);
    }
    reconcile(inner.sessions.tabs_mut(), paused, checks);
    for (_, tabs) in inner.sessions.parked_mut() {
        reconcile(tabs, paused, checks);
    }
    if !paused && let Some(root) = inner.sessions.root().map(str::to_owned) {
        collab::wake::arm_locked(shared, inner, &root)?;
    }
    Ok(())
}

/// Project windows run in separate processes. Reconcile every local worker when a sibling
/// changes the interlock, without waiting for the webview to be visible or focused.
pub(super) fn sync(app: &AppHandle) {
    let shared = app.state::<Shared>();
    let mut checks = Vec::new();
    let (paused, result) = {
        let mut inner = shared.lock();
        let paused = allow_capture(&shared).is_err();
        if inner.capture_paused == paused {
            return;
        }
        (paused, apply(&shared, &mut inner, paused, &mut checks))
    };
    shared.poke();
    let _ = app.emit_to("main", "capture-privacy", paused);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = result.and(confirm(checks, paused).await) {
            super::toast(
                &app,
                &format!("Capture change not confirmed in this window: {error}"),
            );
        }
    });
}

async fn confirm(checks: Checks, paused: bool) -> Result<(), String> {
    // Queue everything before waiting. An older, busy or disconnected worker cannot
    // prevent a stop in another worker, and absence of a reply is never confirmation.
    let deadline = Instant::now() + Duration::from_secs(10);
    for (check, reply) in checks {
        let result = rpc_reply(
            reply?,
            Some(deadline.saturating_duration_since(Instant::now())),
        )
        .await?;
        if !check.confirmed(&result, paused) {
            return Err(
                "An engine did not confirm capture state. Check for engine updates.".into(),
            );
        }
    }
    Ok(())
}
