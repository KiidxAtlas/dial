//! Main-window Live frames belong only to the visible chat and its current worker.
use super::{
    Inner, SessionScope, Shared, Tab, check_worker_scope, collab, main_only, privacy, rpc_reply,
};
use std::time::Duration;
use tauri::{State, Webview};

pub(super) fn live_tab<'a>(
    shared: &Shared,
    inner: &'a Inner,
    root: &str,
    scope: &SessionScope,
) -> Result<&'a Tab, String> {
    inner.sessions.allow_work()?;
    check_worker_scope(inner, root, scope).map_err(|error| error.to_string())?;
    privacy::allow_capture(shared)?;
    let tab = inner.sessions.tabs().active();
    if scope.session_id.is_none() || tab.transitioning() || collab::is_active(inner) {
        return Err(crate::tabs::SCOPE_CHANGED.into());
    }
    Ok(tab)
}

pub(super) fn prompt_tab(
    shared: &Shared,
    inner: &Inner,
    root: &str,
    scope: &SessionScope,
    guide: bool,
) -> Result<(), String> {
    let tab = live_tab(shared, inner, root, scope)?;
    tab.model.check_guide(guide)
}

/// The frame is deleted on scope changes, privacy pauses and enqueue failures.
pub(super) async fn stage(data: String) -> Result<tempfile::TempPath, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let paths = super::save_pasted_images(&[data])?;
        let path = tempfile::TempPath::try_from_path(&paths[0]).map_err(|e| e.to_string())?;
        if !matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("png" | "jpg")
        ) {
            return Err("Expected a PNG or JPEG screen frame".into());
        }
        Ok(path)
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(super) async fn voice_frame(
    shared: &Shared,
    root: &str,
    scope: &SessionScope,
    id: u64,
    data: String,
) -> Result<(), String> {
    let generation = {
        let inner = shared.lock();
        let tab = live_tab(shared, &inner, root, scope)?;
        if !tab.model.live_utterance_images_supported {
            return Err("Update the Dial engine to send images with individual utterances".into());
        }
        if !tab.model.voice.accepts_image(id) {
            return Ok(());
        }
        tab.model.voice.capture_generation()
    };
    let mut path = stage(data).await?;
    let inner = shared.lock();
    let tab = live_tab(shared, &inner, root, scope)?;
    if tab.model.live_utterance_images_supported
        && tab.model.voice.capture_generation() == generation
        && tab.model.voice.accepts_image(id)
    {
        super::stage_voice_images(
            tab,
            vec![super::LiveImage {
                id: format!("live-screen-{generation}-{id}"),
                path: path.to_string_lossy().into_owned(),
                utterance_id: Some(id),
            }],
        )?;
        path.disable_cleanup(true);
    }
    Ok(())
}

#[tauri::command]
pub(super) async fn live_screen_snapshot(
    webview: Webview,
    shared: State<'_, Shared>,
    workspace_root: String,
    session_id: String,
    engine_id: u64,
) -> Result<String, String> {
    main_only(&webview, "capture the main display")?;
    let scope = SessionScope {
        session_id: Some(session_id),
        engine_id: Some(engine_id),
    };
    live_tab(&shared, &shared.lock(), &workspace_root, &scope)?;
    #[cfg(target_os = "macos")]
    {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use dial_desktop_companion::{CaptureMode, CaptureRequest};
        let png = tauri::async_runtime::spawn_blocking(|| {
            CaptureRequest::with_mode(CaptureMode::Screen)
                .run()
                .map(|png| png.map(|bytes| STANDARD.encode(bytes)))
        })
        .await
        .map_err(|e| e.to_string())??
        .ok_or("Screen capture cancelled")?;
        live_tab(&shared, &shared.lock(), &workspace_root, &scope)?;
        Ok(png)
    }
    #[cfg(not(target_os = "macos"))]
    Err("Native display capture is only supported on macOS".into())
}

#[tauri::command]
pub(super) async fn live_screen_change(
    webview: Webview,
    shared: State<'_, Shared>,
    workspace_root: String,
    session_id: String,
    engine_id: u64,
    before: String,
    after: String,
) -> Result<String, String> {
    main_only(&webview, "compare screen frames")?;
    collab::web::check_screen_frame(&before)?;
    collab::web::check_screen_frame(&after)?;
    let scope = SessionScope {
        session_id: Some(session_id),
        engine_id: Some(engine_id),
    };
    let params = serde_json::json!({"before": before, "after": after});
    let reply = {
        let inner = shared.lock();
        let tab = live_tab(&shared, &inner, &workspace_root, &scope)?;
        tab.engine
            .as_ref()
            .ok_or("Dial is not connected")?
            .rpc("live_screen_change", params)?
    };
    let result = rpc_reply(reply, Some(Duration::from_secs(8)))
        .await
        .map_err(|_| "Local screen comparison unavailable")?;
    live_tab(&shared, &shared.lock(), &workspace_root, &scope)?;
    match result["label"].as_str() {
        Some(label @ ("error" | "success" | "navigation" | "other")) => Ok(label.to_owned()),
        _ => Err("Invalid screen comparison response".into()),
    }
}
