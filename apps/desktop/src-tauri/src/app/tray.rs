//! Dial's icon in the macOS menu bar and the Windows notification area.
//!
//! Linux has none: the tray library panics where its optional system package is missing.

use super::window;
use std::fs::File;
use std::path::PathBuf;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager};

/// Held until this process exits.
struct Owner {
    _lock: File,
}

/// Every project window is its own process, but the icon should appear once. The process holding
/// `lock` shows it; the others wait, so one of them takes over when that process exits.
pub(super) fn install(app: &AppHandle, lock: PathBuf) -> std::io::Result<()> {
    let app = app.clone();
    std::thread::Builder::new()
        .name("dial-tray".into())
        .spawn(move || {
            let lock = match dial_core::platform::lock::locked(&lock) {
                Ok(lock) => lock,
                Err(error) => return eprintln!("dial-desktop: no menu bar icon: {error:#}"),
            };
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || match build(&handle) {
                Ok(()) => {
                    handle.manage(Owner { _lock: lock });
                }
                Err(error) => eprintln!("dial-desktop: no menu bar icon: {error}"),
            });
        })
        .map(|_| ())
}

fn build(app: &AppHandle) -> tauri::Result<()> {
    let item = |id: &str, label: &str| MenuItem::with_id(app, id, label, true, None::<&str>);
    let command = |id: &str, label: &str| item(&format!("{}{id}", window::COMMAND_PREFIX), label);
    let menu = Menu::with_items(
        app,
        &[
            &item(window::SHOW_ID, "Open Dial")?,
            &command("new", "New Chat")?,
            &command("settings", "Settings…")?,
            &PredefinedMenuItem::separator(app)?,
            &item(window::QUIT_ID, "Quit Dial")?,
        ],
    )?;
    let tray = TrayIconBuilder::with_id("dial").tooltip("Dial").menu(&menu);
    // macOS recolours a template image to suit the menu bar.
    #[cfg(target_os = "macos")]
    let tray = tray.icon_templated(tauri::image::Image::from_bytes(include_bytes!(
        "../../icons/menu-bar.png"
    ))?);
    // On Windows a click opens the app and a right-click opens the menu.
    #[cfg(windows)]
    let tray = tray
        .icon(tauri::image::Image::from_bytes(include_bytes!(
            "../../icons/32x32.png"
        ))?)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = window::focus_desktop(tray.app_handle());
            }
        });
    tray.build(app)?;
    Ok(())
}
