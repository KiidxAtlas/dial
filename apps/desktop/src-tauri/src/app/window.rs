//! Native window lifecycle. Keep the last *normal* bounds, not the dimensions of a maximized
//! or full-screen window. Coordinates are logical offsets in the monitor's usable work area.
use super::{SessionHost, Shared};
use crate::tabs::DetachTarget;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, LogicalSize, Manager, PhysicalPosition, Window};
use tauri_plugin_dialog::{
    DialogExt, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
};

pub(super) const MIN_WIDTH: f64 = 640.;
pub(super) const MIN_HEIGHT: f64 = 520.;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Placement {
    monitor: Option<String>,
    width: f64,
    height: f64,
    x: Option<f64>,
    y: Option<f64>,
    maximized: bool,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            monitor: None,
            width: 1380.,
            height: 880.,
            x: None,
            y: None,
            maximized: false,
        }
    }
}

impl Placement {
    pub(super) fn load(path: Option<&Path>) -> Self {
        path.and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    // Center an unsaved window; clamp one from a larger, moved or disconnected screen.
    fn fit(&self, width: f64, height: f64, frame_w: f64, frame_h: f64) -> (f64, f64, f64, f64) {
        let max_w = (width - frame_w).max(1.);
        let max_h = (height - frame_h).max(1.);
        let w = self.width.clamp(MIN_WIDTH.min(max_w), max_w);
        let h = self.height.clamp(MIN_HEIGHT.min(max_h), max_h);
        let x = self.x.unwrap_or((max_w - w) / 2.).clamp(0., max_w - w);
        let y = self.y.unwrap_or((max_h - h) / 2.).clamp(0., max_h - h);
        (w, h, x, y)
    }

    pub(super) fn restore(&self, window: &Window) {
        let monitor = window
            .available_monitors()
            .unwrap_or_default()
            .into_iter()
            .find(|m| self.monitor.is_some() && m.name() == self.monitor.as_ref())
            .or_else(|| window.primary_monitor().ok().flatten());
        if let Some(m) = monitor {
            let scale = m.scale_factor();
            let area = m.work_area();
            let (frame_w, frame_h) = window
                .outer_size()
                .ok()
                .zip(window.inner_size().ok())
                .map(|(o, i)| {
                    (
                        o.width.saturating_sub(i.width),
                        o.height.saturating_sub(i.height),
                    )
                })
                .unwrap_or_default();
            let current_scale = window.scale_factor().unwrap_or(scale);
            let (w, h, x, y) = self.fit(
                f64::from(area.size.width) / scale,
                f64::from(area.size.height) / scale,
                f64::from(frame_w) / current_scale,
                f64::from(frame_h) / current_scale,
            );
            // Set position in desktop physical coordinates: different monitors may have different scales.
            let _ = window.set_position(PhysicalPosition::new(
                area.position.x.saturating_add((x * scale).round() as i32),
                area.position.y.saturating_add((y * scale).round() as i32),
            ));
            let _ =
                window.set_min_size(Some(LogicalSize::new(w.min(MIN_WIDTH), h.min(MIN_HEIGHT))));
            let _ = window.set_size(LogicalSize::new(w, h));
        }
        if self.maximized {
            let _ = window.maximize();
        }
    }

    pub(super) fn observe(&mut self, window: &Window) {
        if window.is_minimized().unwrap_or(true) || window.is_fullscreen().unwrap_or(true) {
            return;
        }
        let Ok(maximized) = window.is_maximized() else {
            return;
        };
        self.maximized = maximized;
        if maximized {
            return;
        }
        let (Ok(size), Ok(Some(m))) = (window.inner_size(), window.current_monitor()) else {
            return;
        };
        if size.width == 0 || size.height == 0 {
            return;
        }
        let scale = m.scale_factor();
        self.width = f64::from(size.width) / scale;
        self.height = f64::from(size.height) / scale;
        self.monitor = m.name().cloned();
        let origin = m.work_area().position;
        let pos = window.outer_position().ok();
        self.x = pos.map(|p| (f64::from(p.x) - f64::from(origin.x)) / scale);
        self.y = pos.map(|p| (f64::from(p.y) - f64::from(origin.y)) / scale);
    }

    pub(super) fn save(&self, path: Option<&Path>) {
        let Some(path) = path else { return };
        fn write(p: &Path, placement: &Placement) -> std::io::Result<()> {
            let dir = p.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
            std::fs::create_dir_all(dir)?;
            let file = tempfile::NamedTempFile::new_in(dir)?;
            serde_json::to_writer(file.as_file(), placement)?;
            file.persist(p)?;
            Ok(())
        }
        if let Err(e) = write(path, self) {
            eprintln!("dial-desktop: could not save window placement: {e}");
        }
    }
}

/// Work owned by this process that exit or installing an app update would interrupt.
#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Inventory {
    sessions: usize,
    detachable: Option<DetachTarget>,
    voice_busy: bool,
    shells: usize,
    apps: usize,
    scheduler: bool,
    download: bool,
    host_setup: bool,
}

impl Inventory {
    fn sessions(host: &SessionHost) -> Self {
        Self {
            sessions: host.active_session_count(),
            voice_busy: host.voice_busy(),
            detachable: host.tabs().active().detach_target(),
            ..Self::default()
        }
    }

    fn current(app: &AppHandle) -> Self {
        let shared = app.state::<Shared>();
        let sessions = Self::sessions(&shared.lock().sessions);
        let shells = shared.terminals().open_ids().len();
        Self {
            sessions: sessions.sessions,
            detachable: sessions.detachable,
            voice_busy: sessions.voice_busy,
            shells,
            ..Self::services(app)
        }
    }

    fn can_detach(&self) -> bool {
        self.detachable.is_some()
            && *self
                == Self {
                    sessions: 1,
                    detachable: self.detachable.clone(),
                    ..Self::default()
                }
    }

    pub(super) fn services(app: &AppHandle) -> Self {
        Self {
            apps: app.state::<crate::app_runner::AppRunner>().open_count(),
            scheduler: app.state::<crate::scheduler::Scheduler>().running(),
            download: app.state::<crate::model_library::Downloads>().running(),
            host_setup: crate::app_runner::host::setup_busy(),
            ..Self::default()
        }
    }

    /// Updates may quit during install on Windows, bypassing normal quit consent. Do not
    /// interrupt these services: ask the user to finish or stop them before retrying.
    pub(super) fn allow_update(self) -> Result<(), String> {
        if self == Self::default() {
            return Ok(());
        }
        Err(self
            .message_for("Finish or stop this work before installing the update, then try again:"))
    }

    fn message(&self) -> String {
        self.message_for("Quitting this window will interrupt:")
    }

    fn message_for(&self, heading: &str) -> String {
        let mut lines = vec![heading.to_owned()];
        for (n, label) in [
            (self.sessions, "active session"),
            (self.shells, "terminal session"),
            (self.apps, "App panel connection"),
        ] {
            if n > 0 {
                lines.push(format!("• {n} {label}{}", if n == 1 { "" } else { "s" }));
            }
        }
        for (on, label) in [
            (self.scheduler, "Background scheduler"),
            (self.download, "Model download"),
            (self.host_setup, "App host setup"),
        ] {
            if on {
                lines.push(format!("• {label}"));
            }
        }
        lines.join("\n")
    }
}

#[derive(Default)]
enum Consent {
    #[default]
    None,
    Asking,
    Granted(Inventory),
    Detach(Inventory),
}

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    Exit,
    Wait,
    Ask,
}

impl Consent {
    fn allows_detach(&self, current: &Inventory) -> bool {
        matches!(self, Self::Detach(old) if old == current && current.can_detach())
    }

    /// Repeated native requests share one prompt. If new work appeared during confirmation,
    /// show the updated inventory rather than consuming consent for different work.
    fn request(&mut self, work: &Inventory) -> Decision {
        if matches!(self, Self::Asking) {
            return Decision::Wait;
        }
        if *work == Inventory::default()
            || matches!(self, Self::Granted(old) | Self::Detach(old) if old == work)
        {
            return Decision::Exit;
        }
        *self = Self::Asking;
        Decision::Ask
    }
}

// The main native window can own additional webviews (e.g. a browser pane).
pub(super) fn focus_desktop(app: &AppHandle) -> Result<(), String> {
    let window = app
        .get_window("main")
        .ok_or("The project window is closed")?;
    window
        .show()
        .and_then(|_| window.unminimize())
        .and_then(|_| window.set_focus())
        .map_err(|error| error.to_string())
}

pub(super) enum Request {
    Close,
    Quit,
}

const BACKGROUND: &str = "Run in Background";
const QUIT: &str = "Quit Dial";
const DETACH: &str = "Detach and Quit";

#[derive(Debug, PartialEq, Eq)]
enum Choice {
    Quit,
    Detach,
    Background,
    Cancel,
}

impl Request {
    fn offers_background(&self, inventory: &Inventory) -> bool {
        matches!(self, Self::Close) && !inventory.voice_busy && *inventory != Inventory::default()
    }

    fn choice(&self, inventory: &Inventory, result: MessageDialogResult) -> Choice {
        match result {
            MessageDialogResult::Custom(label) if label == QUIT => Choice::Quit,
            MessageDialogResult::Custom(label) if label == DETACH && inventory.can_detach() => {
                Choice::Detach
            }
            MessageDialogResult::Custom(label)
                if label == BACKGROUND && self.offers_background(inventory) =>
            {
                Choice::Background
            }
            MessageDialogResult::Ok if !self.offers_background(inventory) => Choice::Quit,
            _ => Choice::Cancel,
        }
    }
}

#[derive(Default)]
pub(super) struct Quit(Arc<Mutex<Consent>>);
impl Quit {
    /// Recheck the selected worker under the same lock as `take_workers`. By this point
    /// the other services have already stopped, so only session state remains live.
    pub(super) fn detach_if_confirmed(&self, host: &SessionHost) {
        let current = Inventory::sessions(host);
        let consent = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if consent.allows_detach(&current)
            && let Some(flag) = host
                .tabs()
                .active()
                .engine
                .as_ref()
                .and_then(crate::engine::Engine::detach_flag)
        {
            flag.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    pub(super) fn prevent(&self, window: &Window, request: Request) -> bool {
        let inventory = Inventory::current(window.app_handle());
        match self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .request(&inventory)
        {
            Decision::Exit => return false,
            Decision::Wait => return true,
            Decision::Ask => {}
        }
        let state = self.0.clone();
        let app = window.app_handle().clone();
        let mut message = inventory.message();
        let buttons = if inventory.can_detach() {
            message.push_str("\n\nDetach and Quit leaves this chat running with its current permissions for up to 24 hours. Reopen this project with the same launch options to review decisions or stop work. Desktop-only tools will be unavailable while detached.");
            MessageDialogButtons::YesNoCancelCustom(QUIT.into(), DETACH.into(), "Cancel".into())
        } else if request.offers_background(&inventory) {
            #[cfg(target_os = "macos")]
            let restore = "Click Dial in the Dock";
            #[cfg(not(target_os = "macos"))]
            let restore = "Restore the minimized window";
            message.push_str(&format!("\n\nRun in Background keeps this work running with the same permissions. {restore} to review requests or stop work."));
            MessageDialogButtons::YesNoCancelCustom(QUIT.into(), BACKGROUND.into(), "Cancel".into())
        } else {
            MessageDialogButtons::OkCancelCustom(QUIT.into(), "Keep working".into())
        };
        // A quit request may come from the Dock while the main window is hidden.
        if matches!(request, Request::Quit) {
            let _ = focus_desktop(&app);
        }
        let main = window.clone();
        app.dialog()
            .message(message)
            .title("Quit Dial?")
            .parent(window)
            .kind(MessageDialogKind::Warning)
            .buttons(buttons)
            .show_with_result(move |result| {
                let choice = request.choice(&inventory, result);
                *state.lock().unwrap_or_else(|e| e.into_inner()) = if choice == Choice::Quit {
                    Consent::Granted(inventory.clone())
                } else {
                    Consent::None
                };
                match choice {
                    Choice::Quit => app.exit(0),
                    Choice::Detach => {
                        if Inventory::current(&app) != inventory {
                            app.dialog()
                                .message("Active work changed. Review it before quitting again.")
                                .parent(&main)
                                .show(|_| {});
                            return;
                        }
                        *state.lock().unwrap_or_else(|e| e.into_inner()) =
                            Consent::Detach(inventory);
                        app.exit(0);
                    }
                    // Keep the same process-owned workers, pending requests and unsaved views.
                    // Without a Dock reopen event the minimized window is the return path.
                    Choice::Background => {
                        if Inventory::current(&app) != inventory {
                            app.dialog()
                                .message("Active work changed. Review it before closing again.")
                                .parent(&main)
                                .show(|_| {});
                            return;
                        }
                        #[cfg(target_os = "macos")]
                        let result = main.hide();
                        #[cfg(not(target_os = "macos"))]
                        let result = main.minimize();
                        if let Err(error) = result {
                            app.dialog()
                                .message(format!("Could not background the window: {error}"))
                                .parent(&main)
                                .show(|_| {});
                        }
                    }
                    Choice::Cancel => {}
                }
            });
        true
    }
}

/// The macOS default Quit item invokes NSApplication.terminate: directly, outside Tauri's
/// cancellable ExitRequested path. Keep the native menus but route that item (and Cmd-Q)
/// through the same exit request as a close button.
#[cfg(target_os = "macos")]
pub(super) fn menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, MenuItem};
    let menu = Menu::default(app)?;
    if let Some(sub) = menu.items()?.first().and_then(|m| m.as_submenu()).cloned() {
        for (i, item) in sub.items()?.iter().enumerate() {
            if let Some(predefined) = item.as_predefined_menuitem() {
                let title = predefined.text()?;
                if title == "Quit" || title.starts_with("Quit ") {
                    let quit = MenuItem::with_id(app, QUIT_ID, title, true, Some("Cmd+Q"))?;
                    sub.remove_at(i)?;
                    sub.insert(&quit, i)?;
                    break;
                }
            }
        }
    }
    add_commands(app, &menu)?;
    Ok(menu)
}

/// Menu item ids that do not run a page command.
#[cfg(any(target_os = "macos", windows))]
pub(super) const QUIT_ID: &str = "dial-quit";
#[cfg(any(target_os = "macos", windows))]
pub(super) const SHOW_ID: &str = "dial-show";

/// Act on an item of the app menu or the menu bar icon's menu; Tauri reports both here.
#[cfg(any(target_os = "macos", windows))]
pub(super) fn menu_event(app: &AppHandle, id: &str) {
    use tauri::Emitter as _;
    if id == QUIT_ID {
        app.exit(0);
    } else if id == SHOW_ID {
        let _ = focus_desktop(app);
    } else if let Some(command) = menu_command(id) {
        let _ = focus_desktop(app);
        let _ = app.emit_to("main", "menu-command", command);
    }
}

/// Prefixes the ids of menu items that run one of the page's own commands (`commands.ts`).
#[cfg(any(target_os = "macos", windows))]
pub(super) const COMMAND_PREFIX: &str = "command:";

/// The page's command for a menu item id, or `None` for the app's own items.
#[cfg(any(target_os = "macos", windows))]
pub(super) fn menu_command(id: &str) -> Option<&str> {
    id.strip_prefix(COMMAND_PREFIX)
}

/// Menu title, command id, item label and accelerator, in menu order. An empty id is a separator.
/// The page sees a key first, so an accelerator only fires for keys the page left alone.
#[cfg(target_os = "macos")]
const COMMANDS: &[(&str, &str, &str, &str)] = &[
    ("File", "new", "New Chat", "Cmd+N"),
    ("File", "folder", "Open Folder…", ""),
    ("File", "project-window", "Open Project in New Window…", ""),
    ("File", "quick-open", "Quick Open…", "Cmd+P"),
    ("File", "", "", ""),
    ("Edit", "", "", ""),
    ("Edit", "find", "Find in Chat", "Cmd+F"),
    ("Edit", "search-sessions", "Search Chats", "Cmd+Shift+F"),
    ("View", "palette", "Command Palette…", "Cmd+K"),
    ("View", "", "", ""),
    ("View", "sidebar", "Toggle Sidebar", "Cmd+B"),
    ("View", "changes", "Changes", ""),
    ("View", "files", "Files", "Cmd+Shift+E"),
    ("View", "terminal", "Terminal", "Ctrl+Backquote"),
    ("View", "browser", "Browser", "Cmd+Shift+B"),
    ("View", "", "", ""),
    ("View", "zoom-in", "Zoom In", "Cmd+="),
    ("View", "zoom-out", "Zoom Out", "Cmd+-"),
    ("View", "zoom-reset", "Actual Size", "Cmd+0"),
    ("View", "", "", ""),
    ("Window", "", "", ""),
    ("Window", "next-session", "Next Chat", "Cmd+Shift+]"),
    ("Window", "prev-session", "Previous Chat", "Cmd+Shift+["),
    ("Help", "shortcuts", "Keyboard Shortcuts", "Cmd+/"),
    ("Help", "health", "Health & Setup", ""),
];

/// Put [`COMMANDS`] into Tauri's default menus. File and View start with them; the rest end with them.
#[cfg(target_os = "macos")]
fn add_commands(app: &AppHandle, menu: &tauri::menu::Menu<tauri::Wry>) -> tauri::Result<()> {
    use tauri::menu::{MenuItem, PredefinedMenuItem};
    let item = |id: &str, label: &str, keys: &str| {
        let keys = (!keys.is_empty()).then_some(keys);
        MenuItem::with_id(app, format!("{COMMAND_PREFIX}{id}"), label, true, keys)
    };
    for (index, kind) in menu.items()?.iter().enumerate() {
        let Some(sub) = kind.as_submenu() else {
            continue;
        };
        if index == 0 {
            // After About and its separator, where macOS apps keep Settings.
            sub.insert(&item("settings", "Settings…", "Cmd+,")?, 2)?;
            sub.insert(&PredefinedMenuItem::separator(app)?, 3)?;
            continue;
        }
        let title = sub.text()?;
        let start = if matches!(title.as_str(), "File" | "View") {
            0
        } else {
            sub.items()?.len()
        };
        let commands = COMMANDS.iter().filter(|(menu, ..)| *menu == title);
        for (offset, (_, id, label, keys)) in commands.enumerate() {
            let at = start + offset;
            if id.is_empty() {
                sub.insert(&PredefinedMenuItem::separator(app)?, at)?;
            } else {
                sub.insert(&item(id, label, keys)?, at)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
