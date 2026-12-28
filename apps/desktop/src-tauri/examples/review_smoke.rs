//! Native WebView + production Desktop bridge + real Engine and in-app confirmation.
//! The app then quits during a turn, and a second process checks what a relaunch brings back.
#[path = "../tests/fixtures/scripted_provider.rs"]
mod provider;
#[path = "../tests/fixtures/write_call.rs"]
mod tool_fixture;

use dial_desktop::{
    app::{self, Source},
    launcher::EngineOrigin,
};
use serde_json::json;
use std::{
    fs,
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};
use tauri::Manager;

const FILE: &str = "notes 日本語.txt";
const ORIGINAL: &[u8] = b"one\r\ntwo\r\n";
const UPDATED: &[u8] = b"updated\n";
/// Holds the fixture directory in the relaunched process.
const RELAUNCH: &str = "DIAL_REVIEW_SMOKE_RELAUNCH";
/// Typed before quitting, restored and sent after the relaunch. Matches `drive.js`.
const DRAFT: &str = "Unsent draft 日本語, finished later";
/// Longest acceptable time from starting the app to a usable message box, in milliseconds.
/// `DIAL_LAUNCH_MS` replaces it, for example on slow shared runners.
const LAUNCH_BUDGET_MS: u64 = 1_000;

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

/// Deliver a real key press through AppKit; page scripts cannot trigger native key handling.
#[cfg(target_os = "macos")]
fn press(window: &tauri::WebviewWindow, key: &str) -> Result<(), String> {
    use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSWindow};
    use objc2_foundation::{NSPoint, NSString};

    let (text, code, flags) = match key {
        "key-space" => (" ", 49, NSEventModifierFlags::empty()),
        // Wry turns on `tabFocusesLinks`, so plain Tab reaches buttons, unlike in Safari.
        "key-tab" => ("\t", 48, NSEventModifierFlags::empty()),
        "key-enter" => ("\r", 36, NSEventModifierFlags::empty()),
        "key-escape" => ("\u{1b}", 53, NSEventModifierFlags::empty()),
        _ => return Err(format!("unknown key {key}")),
    };
    let handle = window.ns_window().map_err(|e| e.to_string())?;
    // SAFETY: Title changes arrive on the main thread while Tauri keeps this NSWindow alive.
    let native = unsafe { &*handle.cast::<NSWindow>() };
    let text = NSString::from_str(text);
    for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            kind, NSPoint::new(0., 0.), flags, 0., native.windowNumber(), None, &text, &text, false, code,
        )
        .ok_or("could not create a key event")?;
        native.sendEvent(&event);
    }
    Ok(())
}

fn main() {
    if let Some(root) = std::env::var_os(RELAUNCH) {
        return run(Path::new(&root), true);
    }
    let root = tempfile::tempdir().unwrap();
    run(root.path(), false);
    let relaunched = std::process::Command::new(std::env::current_exe().unwrap())
        .args(std::env::args_os().skip(1))
        .env(RELAUNCH, root.path())
        .status()
        .unwrap();
    assert!(relaunched.success(), "relaunch failed: {relaunched}");
}

fn run(root: &Path, relaunched: bool) {
    let engine = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .expect("supply the absolute Engine path"),
    );
    assert!(
        engine.is_absolute() && engine.is_file(),
        "invalid Engine path"
    );
    let project = root.join("project 日本語 with spaces");
    let home = root.join("home");
    let file = project.join(FILE);
    let engine_home = root.join("engine");
    if !relaunched {
        fs::create_dir(&project).unwrap();
        fs::create_dir(&home).unwrap();
        fs::write(&file, ORIGINAL).unwrap();
        fs::create_dir(&engine_home).unwrap();
        // The example is not the Desktop executable and cannot serve its unrelated Browser MCP bridge.
        fs::write(engine_home.join("config.toml"), "approval = 'ask'\nintegrations = []\n[assistance]\ncompact_tools = false\n[improve]\nenabled = false\n[verification]\nenabled = false\n[mcp.dial_desktop]\nenabled = false\n").unwrap();
    }
    // SAFETY: Set fixture paths before starting any threads or creating a WebView.
    unsafe {
        for (key, path) in [
            ("HOME", home.clone()),
            ("USERPROFILE", home),
            ("APPDATA", root.join("roaming")),
            ("LOCALAPPDATA", root.join("local")),
            ("XDG_CONFIG_HOME", root.join("config")),
            ("XDG_DATA_HOME", root.join("data")),
            ("XDG_CACHE_HOME", root.join("cache")),
            ("WEBVIEW2_USER_DATA_FOLDER", root.join("webview")),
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
    let (stalled, stalling) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let (replies, stall, first_prompt) = if relaunched {
        let mut pieces = vec![
            "A stable paragraph to select.\n\n".to_owned(),
            "```text\n".into(),
        ];
        pieces.extend((1..=60).map(|n| format!("streamed line {n}\n")));
        pieces.push("```\n\nStream finished.".into());
        // Its first request must be the restored draft: the interrupted turn is never replayed.
        (vec![json!(pieces)], None, DRAFT)
    } else {
        (
            vec![
                tool_fixture::write_call("denied", FILE, "must not be written"),
                json!({"role":"assistant","content":"Denied turn finished."}),
                json!({"role":"assistant","tool_calls":[{"index":0,"id":"read-notes","type":"function","function":{
                    "name":"read","arguments":json!({"path":FILE}).to_string()
                }}]}),
                tool_fixture::write_call("allowed", FILE, "updated\n"),
                json!({"role":"assistant","content":"Approved turn finished."}),
            ],
            Some((stalled, released)),
            "Deny the fixture edit",
        )
    };
    let provider = thread::spawn(move || {
        provider::scripted_provider(
            listener,
            replies,
            stall,
            Some(first_prompt),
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
    let phases = if relaunched {
        let mut phases = vec!["launched", "resumed", "streamed"];
        if cfg!(target_os = "macos") {
            phases.extend(["key-space", "key-tab", "key-enter", "key-escape"]);
        }
        phases.push("relaunch-done");
        phases
    } else {
        vec![
            "launched",
            "before-companion",
            "companion-open",
            "before-deny",
            "after-deny",
            "narrow",
            "zoom",
            "before-allow",
            "full-size",
            "after-allow",
            "after-restore",
            "quit-during-turn",
        ]
    };
    let last_phase = *phases.last().unwrap();
    let state = std::sync::Mutex::new(phases.into_iter());
    let stalling = std::sync::Mutex::new(stalling);
    let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let finished = completed.clone();
    let launch_budget = std::env::var("DIAL_LAUNCH_MS").map_or(LAUNCH_BUDGET_MS, |ms| {
        ms.parse()
            .expect("DIAL_LAUNCH_MS must be a whole number of milliseconds")
    });
    let started = Instant::now();
    let code = app::run_review_smoke(
        source,
        project.canonicalize().unwrap(),
        root.join("desktop-data"),
        Box::new(move |builder| {
            let setup = started.elapsed();
            let loaded = Arc::new(std::sync::OnceLock::new());
            let page = Arc::clone(&loaded);
            builder
                .on_page_load(move |window, payload| {
                    if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                        page.get_or_init(|| started.elapsed());
                        window
                            .eval(format!(
                                "window.reviewSmokeRelaunched = {relaunched};\n{}",
                                include_str!("review_smoke/drive.js")
                            ))
                            .unwrap();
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
                        if phase == "launched" {
                            let elapsed = started.elapsed();
                            let loaded = *loaded.get().ok_or("prompt reported before page load")?;
                            let ms = elapsed.as_secs_f64() * 1000.0;
                            println!("Desktop launch: {ms:.2} ms (budget {launch_budget} ms); setup {setup:.2?}, webview and page {:.2?}, prompt {:.2?}", loaded - setup, elapsed - loaded);
                            if !relaunched && elapsed > Duration::from_millis(launch_budget) {
                                return Err(format!("launch took {ms:.2} ms, over the {launch_budget} ms budget"));
                            }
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
                        #[cfg(target_os = "macos")]
                        if phase.starts_with("key-") {
                            press(&window, phase)?;
                        }
                        if phase == "quit-during-turn" {
                            stalling.lock().unwrap().recv_timeout(Duration::from_secs(10)).map_err(|e| format!("the turn to interrupt never reached the model: {e}"))?;
                        }
                        // The smallest window the app allows, then its largest zoom step.
                        let resized = match phase {
                            "narrow" => window.set_size(tauri::LogicalSize::new(640., 520.)),
                            "zoom" => window.set_zoom(1.5),
                            "full-size" => window
                                .set_zoom(1.0)
                                .and_then(|()| window.set_size(tauri::LogicalSize::new(1380., 880.))),
                            _ => Ok(()),
                        };
                        resized.map_err(|e| e.to_string())?;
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
                        Ok(()) if phase == last_phase => {
                            finished.store(true, std::sync::atomic::Ordering::Relaxed);
                            window.app_handle().exit(0);
                        }
                        Ok(()) => window.eval("window.reviewSmokeContinue()").unwrap(),
                    }
                })
        }),
    )
    .unwrap();
    assert_eq!(code, 0, "Desktop review smoke failed");
    assert!(
        completed.load(std::sync::atomic::Ordering::Relaxed),
        "window exited before its last phase"
    );
    if !relaunched {
        release.send(()).unwrap();
    }
    provider.join().unwrap();
    println!(
        "Desktop: {} passed",
        if relaunched {
            "draft, resume, streaming and Identity keyboard use after a relaunch"
        } else {
            "approval, review and exact restore"
        }
    );
}
