//! Native WebView + production Desktop bridge + real Engine. Only the confirmation sheet is stubbed.
#[path = "../tests/fixtures/scripted_provider.rs"]
mod provider;
#[path = "../tests/fixtures/write_call.rs"]
mod tool_fixture;

use dial_desktop::{
    app::{self, Source},
    launcher::EngineOrigin,
};
use serde_json::json;
use std::{fs, net::TcpListener, path::PathBuf, sync::Arc, thread, time::Duration};
use tauri::Manager;

const FILE: &str = "notes 日本語.txt";
const ORIGINAL: &[u8] = b"one\r\ntwo\r\n";
const UPDATED: &[u8] = b"updated\n";

// Replace only the in-app confirmation in this example, never grant a native OS permission.
#[tauri::command]
fn message(title: String, message: String) -> Result<&'static str, String> {
    if title == "Restore checkpointed file"
        && message
            == format!("Restore {FILE} to its state before this turn? Only this file will change.")
    {
        Ok("Restore file")
    } else {
        Err(format!("Unexpected confirmation: {title}: {message}"))
    }
}

#[cfg(target_os = "macos")]
fn check_companion_panel(app: &tauri::AppHandle) -> Result<(), String> {
    use objc2::{ClassType, runtime::NSObjectProtocol};
    use objc2_app_kit::{
        NSFloatingWindowLevel, NSPanel, NSWindowCollectionBehavior, NSWindowStyleMask,
    };
    use tauri_nspanel::{ManagerExt, WebviewPanelManager};

    if app.try_state::<WebviewPanelManager<tauri::Wry>>().is_none() {
        return Err("Companion panel manager not installed".into());
    }
    let panel = app
        .get_webview_panel("companion-widget")
        .map_err(|err| format!("No native Companion panel: {err:?}"))?;
    let window = panel.as_panel();
    let expected_spaces = NSWindowCollectionBehavior::CanJoinAllSpaces
        | NSWindowCollectionBehavior::Stationary
        | NSWindowCollectionBehavior::FullScreenAuxiliary
        | NSWindowCollectionBehavior::IgnoresCycle;
    if !window.isKindOfClass(NSPanel::class())
        || !window
            .styleMask()
            .contains(NSWindowStyleMask::NonactivatingPanel)
        || window.collectionBehavior() != expected_spaces
        || window.level() != NSFloatingWindowLevel
        || !window.isFloatingPanel()
        || window.hidesOnDeactivate()
        || !window.becomesKeyOnlyIfNeeded()
        || !window.canBecomeKeyWindow()
        || window.canBecomeMainWindow()
        || window.isKeyWindow()
    {
        return Err("Unexpected AppKit configuration or keyboard focus on Companion open".into());
    }
    Ok(())
}

fn main() {
    let engine = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .expect("supply the absolute Engine path"),
    );
    assert!(
        engine.is_absolute() && engine.is_file(),
        "invalid Engine path"
    );
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project 日本語 with spaces");
    let home = root.path().join("home");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&home).unwrap();
    let file = project.join(FILE);
    fs::write(&file, ORIGINAL).unwrap();
    let engine_home = root.path().join("engine");
    fs::create_dir(&engine_home).unwrap();
    // The example is not the Desktop executable and cannot serve its unrelated Browser MCP bridge.
    fs::write(engine_home.join("config.toml"), "approval = 'ask'\nintegrations = []\n[assistance]\ncompact_tools = false\n[improve]\nenabled = false\n[verification]\nenabled = false\n[mcp.dial_desktop]\nenabled = false\n").unwrap();
    // SAFETY: Set fixture paths before starting any threads or creating a WebView.
    unsafe {
        for (key, path) in [
            ("HOME", home.clone()),
            ("USERPROFILE", home),
            ("APPDATA", root.path().join("roaming")),
            ("LOCALAPPDATA", root.path().join("local")),
            ("XDG_CONFIG_HOME", root.path().join("config")),
            ("XDG_DATA_HOME", root.path().join("data")),
            ("XDG_CACHE_HOME", root.path().join("cache")),
            ("WEBVIEW2_USER_DATA_FOLDER", root.path().join("webview")),
            ("DIAL_HOME", engine_home.clone()),
            ("DIAL_SUBSCRIPTION_AUTH_HOME", engine_home),
        ] {
            std::env::set_var(key, path);
        }
        std::env::set_var("DIAL_NO_BROWSER", "1");
        std::env::set_var("NO_PROXY", "127.0.0.1");
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let tool_results = Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::new()));
    let observed_results = tool_results.clone();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let provider = thread::spawn(move || {
        provider::scripted_provider(
            listener,
            [
                tool_fixture::write_call("denied", FILE, "must not be written"),
                json!({"role":"assistant","content":"Denied turn finished."}),
                json!({"role":"assistant","tool_calls":[{"index":0,"id":"read-notes","type":"function","function":{
                    "name":"read","arguments":json!({"path":FILE}).to_string()
                }}]}),
                tool_fixture::write_call("allowed", FILE, "updated\n"),
                json!({"role":"assistant","content":"Approved turn finished."}),
            ],
            None,
            Some("Deny the fixture edit"),
            move |request| {
                if let Some(messages) = request["messages"].as_array() {
                    let mut results = observed_results.lock().unwrap();
                    for message in messages {
                        if message["role"] == "tool"
                            && let Some(id @ ("read-notes" | "allowed")) =
                                message["tool_call_id"].as_str()
                            && let Some(text) = message["content"].as_str()
                        {
                            results
                                .insert(id.to_owned(), text.chars().take(800).collect::<String>());
                        }
                    }
                }
            },
        )
    });
    let source = Source::Engine {
        program: engine,
        origin: EngineOrigin::Flag,
        args: [
            "--endpoint",
            &endpoint,
            "--model",
            "scripted",
            "--sandbox",
            "off",
        ]
        .map(Into::into)
        .into(),
    };
    let last = Arc::new(std::sync::Mutex::new(String::from("waiting for page load")));
    let progress = last.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(100));
        eprintln!(
            "Desktop review smoke timed out: {}",
            progress.lock().unwrap()
        );
        std::process::exit(1);
    });
    let state = std::sync::Mutex::new(
        [
            "before-companion",
            "companion-open",
            "before-deny",
            "after-deny",
            "before-allow",
            "after-allow",
            "after-restore",
        ]
        .into_iter(),
    );
    let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let finished = completed.clone();
    let code = app::run_review_smoke(
        source,
        project.canonicalize().unwrap(),
        root.path().join("desktop-data"),
        Box::new(move |builder| {
            builder
                .on_page_load(|window, payload| {
                    if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                        window.eval(include_str!("review_smoke/drive.js")).unwrap();
                    }
                })
                .on_document_title_changed(move |window, title| {
                    let Some(phase) = title.strip_prefix("review-smoke:") else {
                        return;
                    };
                    *last.lock().unwrap() = phase.to_owned();
                    let result = (|| {
                        if phase.starts_with("error:") {
                            return Err(phase.to_owned());
                        }
                        let want = state.lock().unwrap().next();
                        if Some(phase) != want {
                            return Err(format!("expected {want:?}, got {phase}"));
                        }
                        if matches!(phase, "before-companion" | "companion-open") {
                            let widget = window.get_webview_window("companion-widget").ok_or("missing Companion window")?;
                            let monitor = window.current_monitor().map_err(|e| e.to_string())?.ok_or("missing main monitor")?;
                            let area = monitor.work_area();
                            if phase == "before-companion" {
                                widget.set_position(tauri::PhysicalPosition::new(area.position.x - 2000, area.position.y)).map_err(|e| e.to_string())?;
                            } else {
                                let pos = widget.outer_position().map_err(|e| e.to_string())?;
                                let size = widget.outer_size().map_err(|e| e.to_string())?;
                                if !widget.is_visible().map_err(|e| e.to_string())? || pos.x < area.position.x || pos.y < area.position.y || pos.x + size.width as i32 > area.position.x + area.size.width as i32 || pos.y + size.height as i32 > area.position.y + area.size.height as i32 {
                                    return Err(format!("Companion not on project display: {pos:?}, {size:?}, {area:?}"));
                                }
                                #[cfg(target_os = "macos")]
                                check_companion_panel(window.app_handle())?;
                            }
                        }
                        let want = if phase == "after-allow" {
                            UPDATED
                        } else {
                            ORIGINAL
                        };
                        let bytes = fs::read(&file).map_err(|e| e.to_string())?;
                        if bytes != want {
                            if phase == "after-allow" {
                                let results = tool_results.lock().unwrap();
                                return Err(format!("{phase}: unexpected file bytes {bytes:?}; scripted read/write results: {results:?}"));
                            }
                            return Err(format!("{phase}: unexpected file bytes {bytes:?}"));
                        }
                        Ok(())
                    })();
                    match result {
                        Err(e) => {
                            eprintln!("Desktop review smoke: {e}");
                            window.app_handle().exit(1);
                        }
                        Ok(()) if phase == "after-restore" => {
                            finished.store(true, std::sync::atomic::Ordering::Relaxed);
                            window.app_handle().exit(0);
                        }
                        Ok(()) => window.eval("window.reviewSmokeContinue()").unwrap(),
                    }
                })
        }),
        tauri::plugin::Builder::new("dialog")
            .invoke_handler(tauri::generate_handler![message])
            .build(),
    )
    .unwrap();
    assert_eq!(code, 0, "Desktop review smoke failed");
    assert!(
        completed.load(std::sync::atomic::Ordering::Relaxed),
        "window exited before restore"
    );
    provider.join().unwrap();
    println!("Desktop: approval, review and exact restore passed");
}
