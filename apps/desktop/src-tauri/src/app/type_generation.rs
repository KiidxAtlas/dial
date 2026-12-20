//! A separate engine per approved Type request. Never send the prompt to a chat engine.
use super::{PREVIEW_NOTICE, Shared, main_only};
use dial_client::{Client, Launch, Message};
use serde_json::json;
use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{Emitter, EventTarget, State, Webview};

#[derive(Default)]
pub(super) struct Generation(Mutex<Option<(String, Arc<AtomicBool>)>>);

const FAILED: &str = "Generation failed. Check the default model and provider in Settings.";
const CANCELLED: &str = "Generation cancelled.";

#[tauri::command]
pub(super) fn types_cancel_generation(
    webview: Webview,
    generation: State<'_, Generation>,
    request_id: String,
) -> Result<(), String> {
    main_only(&webview, "cancel Type generation")?;
    let slot = generation.0.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((id, cancel)) = slot.as_ref()
        && id == &request_id
    {
        cancel.store(true, Ordering::Release);
    }
    Ok(())
}

#[tauri::command]
pub(super) async fn types_generate(
    webview: Webview,
    shared: State<'_, Shared>,
    generation: State<'_, Generation>,
    prompt: String,
    request_id: String,
) -> Result<String, String> {
    main_only(&webview, "generate Type text")?;
    if prompt.trim().is_empty()
        || prompt.len() > 32768
        || request_id.trim().is_empty()
        || request_id.len() > 128
    {
        return Err("Expected a request ID and a nonblank prompt up to 32 KiB.".into());
    }
    let program = shared.program().ok_or(PREVIEW_NOTICE)?;
    let home = shared
        .home
        .as_deref()
        .ok_or("Could not locate your home folder")?;
    let mut launch = Launch::new(program)
        .arg("--text-generation")
        .current_dir(home);
    if let Some(dir) = &shared.dial_home {
        launch = launch.env("DIAL_HOME", dir.as_os_str());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut slot = generation.0.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_some() {
            return Err("Another Type is already generating text.".into());
        }
        *slot = Some((request_id.clone(), cancel.clone()));
    }
    let result = tauri::async_runtime::spawn_blocking(move || {
        let mut client = Client::connect(&launch, Duration::from_secs(10))
            .map_err(|_| "Could not start isolated generation. Check for Dial engine updates.")?;
        let result = complete(&mut client, &prompt, &cancel, |delta| {
            webview
                .emit_to(
                    EventTarget::webview("main"),
                    "type-generation",
                    json!({"requestId":request_id,"delta":delta}),
                )
                .is_ok()
        });
        let _ = client.shutdown(Duration::from_secs(2));
        result
    })
    .await;
    let (_, cancelled) = generation
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .ok_or(CANCELLED)?;
    if cancelled.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    result.map_err(|_| FAILED)?.map_err(str::to_owned)
}

fn complete(
    client: &mut Client,
    prompt: &str,
    cancel: &AtomicBool,
    emit: impl Fn(&str) -> bool,
) -> Result<String, &'static str> {
    if !client.supports("generate_text") {
        return Err("Update the Dial engine to generate Type text.");
    }
    if cancel.load(Ordering::Acquire) {
        return Err(CANCELLED);
    }
    let id = client
        .request("generate_text", json!({"prompt":prompt}))
        .map_err(|_| FAILED)?;
    let deadline = Instant::now() + Duration::from_secs(180);
    while !cancel.load(Ordering::Acquire) {
        if Instant::now() >= deadline {
            return Err("Text generation timed out.");
        }
        match client.poll(Duration::from_millis(50)) {
            None => continue,
            Some(Message::Event(event)) if event.kind == "text" => {
                if !cancel.load(Ordering::Acquire)
                    && !emit(event.body["delta"].as_str().ok_or(FAILED)?)
                {
                    return Err(CANCELLED);
                }
            }
            Some(Message::Response {
                id: reply, result, ..
            }) if id == reply => {
                let value = result.map_err(|error| match error.code.as_deref() {
                    Some("refused") => {
                        "Choose a default text model, not a provider-managed agent, in Settings."
                    }
                    _ => FAILED,
                })?;
                return value["text"].as_str().map(str::to_owned).ok_or(FAILED);
            }
            _ => return Err(FAILED),
        }
    }
    Err(CANCELLED)
}
