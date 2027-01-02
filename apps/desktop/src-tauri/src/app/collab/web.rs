//! The project-scoped Companion window on every supported desktop platform.

use super::{Shared, Update, home_of, session};
use serde::Serialize;
use std::sync::{Mutex, MutexGuard, PoisonError};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalRect, LogicalSize, Manager, PhysicalPosition, Url,
    Webview, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent, ipc::Channel,
    webview::NewWindowResponse,
};
use tauri_plugin_global_shortcut::{GlobalShortcut, ShortcutState};

#[cfg(target_os = "macos")]
pub(super) mod macos;
mod ptt;

pub(in crate::app) const LABEL: &str = "companion-widget";
const PAGE: &str = "companion.html";
const LIVE_KEY: &str = "CommandOrControl+Alt+Shift+L";
const PILL: LogicalSize<f64> = LogicalSize::new(124.0, 40.0);
const REPLY: LogicalSize<f64> = LogicalSize::new(420.0, 448.0);

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::app) struct View {
    revision: u32,
    generation: Option<u32>,
    reply: Option<(u32, String)>,
    expanded: bool,
    live: session::Live,
    /// The voice mode state label, while voice mode runs.
    voice: Option<String>,
    /// A one-off problem to show (voice start refusal), with the revision it arrived in.
    notice: Option<(u32, String)>,
    /// The Companion chat's model label; `None` is the engine default.
    model: Option<String>,
    /// The project folder's name, for the badge.
    project: Option<String>,
    speak_replies: bool,
    chats: Option<super::chats::Catalog>,
    /// Whether this platform supports one-click region screenshot attachment.
    can_capture: bool,
    capture_paused: bool,
    global_live_key: bool,
    ptt_armed: bool,
    ptt_held: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    toggle_live: bool,
    /// Companion's own agenda and leads.
    mind: Option<session::MindView>,
}

#[derive(Default)]
struct Companion {
    root: Option<String>,
    view: View,
    placement: Placement,
    updates: Option<Channel<View>>,
    /// The user folded the widget: new replies leave it folded.
    folded: bool,
    ptt_since: Option<std::time::Instant>,
    #[cfg(target_os = "macos")]
    capture: Option<dial_desktop_companion::CaptureRequest>,
    #[cfg(target_os = "macos")]
    screen_pixels: Option<(u32, u32)>,
    #[cfg(target_os = "macos")]
    marker_until: Option<std::time::Instant>,
}

impl Companion {
    fn bump(&mut self) -> u32 {
        self.view.revision = self.view.revision.wrapping_add(1);
        self.view.revision
    }

    fn reset(&mut self, root: Option<&str>) {
        #[cfg(target_os = "macos")]
        if let Some(capture) = self.capture.take() {
            capture.cancel();
        }
        #[cfg(target_os = "macos")]
        self.clear_point();
        let revision = self.bump();
        self.ptt_since = None;
        self.root = root.map(str::to_owned);
        self.view = View {
            revision,
            generation: root.map(|_| revision),
            project: root.map(project_name),
            capture_paused: self.view.capture_paused,
            global_live_key: root.is_some() && self.view.global_live_key,
            can_capture: cfg!(target_os = "macos"),
            ..View::default()
        };
    }

    fn open(&mut self, root: &str, greeting: &str, prefs: super::Prefs) {
        self.reset(Some(root));
        self.view.reply = Some((self.view.revision, greeting.into()));
        self.view.expanded = !prefs.collapsed;
        self.folded = prefs.collapsed;
        self.view.speak_replies = prefs.speak_replies;
    }

    fn owner(&self, generation: u32) -> Result<&str, String> {
        self.root
            .as_deref()
            .filter(|_| self.view.generation == Some(generation))
            .ok_or_else(|| "This Companion widget is no longer active".into())
    }

    fn screen_change_owner(&self, generation: u32) -> Result<&str, String> {
        let root = self.owner(generation)?;
        if !self.view.expanded || self.view.capture_paused {
            return Err("Screen comparison is not active".into());
        }
        Ok(root)
    }

    fn set_capture_paused(&mut self, paused: bool) {
        if self.view.capture_paused != paused {
            self.view.capture_paused = paused;
            #[cfg(target_os = "macos")]
            if paused {
                if let Some(capture) = &self.capture {
                    capture.cancel();
                }
                self.screen_pixels = None;
            }
            self.bump();
            self.publish();
        }
    }

    fn speech_allowed(&self, generation: u32, revision: u32) -> bool {
        self.owner(generation).is_ok()
            && self.view.speak_replies
            && self
                .view
                .reply
                .as_ref()
                .is_some_and(|(id, _)| *id == revision)
    }

    #[cfg(target_os = "macos")]
    fn clear_point(&mut self) {
        self.screen_pixels = None;
        self.marker_until = None;
    }

    #[cfg(target_os = "macos")]
    fn begin_capture(
        &mut self,
        generation: u32,
        mode: dial_desktop_companion::CaptureMode,
    ) -> Result<dial_desktop_companion::CaptureRequest, String> {
        self.owner(generation)?;
        if self.view.capture_paused {
            return Err("Resume capture in the privacy menu first".into());
        }
        if self.capture.is_some() {
            return Err("Finish or cancel the screenshot first".into());
        }
        self.clear_point();
        let request = dial_desktop_companion::CaptureRequest::with_mode(mode);
        self.capture = Some(request.clone());
        Ok(request)
    }

    #[cfg(target_os = "macos")]
    fn finish_capture(
        &mut self,
        generation: u32,
        request: &dial_desktop_companion::CaptureRequest,
    ) -> Result<bool, String> {
        self.owner(generation)?;
        if !self
            .capture
            .as_ref()
            .is_some_and(|current| current.same(request))
        {
            return Err("That screenshot selection is no longer active".into());
        }
        self.capture = None;
        Ok(!request.cancelled())
    }

    // Send a one-shot edge, never a persisted command that could replay on subscribe.
    fn live_key_event(&mut self) -> Option<View> {
        if !self.view.global_live_key || self.view.generation.is_none() {
            return None;
        }
        self.bump();
        Some(View {
            toggle_live: true,
            ..self.view.clone()
        })
    }

    fn publish(&self) {
        if let Some(channel) = &self.updates {
            let _ = channel.send(self.view.clone());
        }
    }
}

fn project_name(root: &str) -> String {
    std::path::Path::new(root).file_name().map_or_else(
        || root.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

#[derive(Default)]
struct Widget(Mutex<Companion>);

impl Widget {
    fn lock(&self) -> MutexGuard<'_, Companion> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

// Only the bundled companion, or that exact asset on the configured development server.
fn page_allowed(url: &Url, dev_url: Option<&Url>, page: &str) -> bool {
    url.path().strip_prefix('/') == Some(page)
        && url.query().is_none()
        && url.fragment().is_none()
        && (dev_url.is_some_and(|dev| url.origin() == dev.origin())
            || (matches!(url.scheme(), "http" | "https")
                && url.host_str() == Some("tauri.localhost")
                && url.port().is_none())
            || (url.scheme() == "tauri"
                && url.host_str() == Some("localhost")
                && url.port().is_none()))
}

pub(in crate::app) fn install(app: &tauri::App) -> tauri::Result<()> {
    app.manage(Widget::default());
    // A missing hotkey backend must not prevent Desktop from starting. The plugin
    // uses X11 on Linux; don't advertise an XWayland grab as system-wide.
    if !cfg!(target_os = "linux")
        || (std::env::var_os("DISPLAY").is_some() && std::env::var_os("WAYLAND_DISPLAY").is_none())
    {
        let _ = app
            .handle()
            .plugin(tauri_plugin_global_shortcut::Builder::new().build());
    }
    build_panel(app, LABEL, PAGE, "Dial Companion", PILL.width, PILL.height)
}

pub(super) fn build_panel(
    app: &tauri::App,
    label: &'static str,
    page: &'static str,
    title: &str,
    width: f64,
    height: f64,
) -> tauri::Result<()> {
    let dev_url = if tauri::is_dev() {
        app.config().build.dev_url.clone()
    } else {
        None
    };
    let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App(page.into()))
        .title(title)
        .visible(false)
        .focused(false)
        .decorations(false)
        .resizable(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .inner_size(width, height)
        .on_navigation(move |url| page_allowed(url, dev_url.as_ref(), page))
        .on_new_window(|_, _| NewWindowResponse::Deny);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.transparent(true).focusable(label == LABEL);
    #[cfg(target_os = "macos")]
    let builder = builder
        // Wry uses this to disable WebKit's opaque page backing on macOS.
        .background_color(tauri::window::Color(0, 0, 0, 0))
        .accept_first_mouse(true)
        .initialization_script("window.__dialCompanionPanel = true;");
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    let widget = builder.build()?;
    #[cfg(target_os = "macos")]
    if let Err(error) = macos::install(app.handle(), &widget) {
        let _ = widget.destroy();
        return Err(error);
    }
    #[cfg(target_os = "macos")]
    crate::display_rate::follow_screen(&widget);

    Ok(())
}

// Resolve placement when the user opens the widget, after resizing: monitors may have
// changed since setup, and resizing a hidden macOS window can move its top edge.
fn place_on_project_display(
    app: &AppHandle,
    widget: &WebviewWindow,
    first: bool,
    expanded: bool,
) -> tauri::Result<()> {
    let monitor = app
        .get_webview_window("main")
        .and_then(|main| main.current_monitor().ok().flatten());
    let Some(monitor) = monitor.or(widget.primary_monitor()?) else {
        return Ok(());
    };
    let area = monitor.work_area();
    // Hidden GTK windows can still report 1x1; use the requested size on the target display.
    let size = widget_size(expanded).to_physical::<u32>(monitor.scale_factor());
    let origin = area.position;
    let dx = area.size.width.saturating_sub(size.width) as i32;
    let dy = area.size.height.saturating_sub(size.height) as i32;
    if !first
        && let Ok(pos) = widget.outer_position()
        && (origin.x..=origin.x + dx).contains(&pos.x)
        && (origin.y..=origin.y + dy).contains(&pos.y)
    {
        return Ok(());
    }
    let inset = (20.0 * monitor.scale_factor()).round() as i32;
    widget.set_position(PhysicalPosition::new(
        origin.x + (dx - inset).max(0),
        origin.y + inset.min(dy),
    ))
}

fn widget_size(expanded: bool) -> LogicalSize<f64> {
    if expanded { REPLY } else { PILL }
}

// The native window survives hide/reopen independently of the project view. Remember
// where the pill sits within the panel so clamping and dragging are both reversible.
struct Placement {
    expanded: bool,
    offset: LogicalPosition<f64>,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            expanded: false,
            offset: LogicalPosition::new(REPLY.width - PILL.width, 0.0),
        }
    }
}

impl Placement {
    fn reposition(
        &mut self,
        pos: LogicalPosition<f64>,
        area: Option<LogicalRect<f64, f64>>,
        expanded: bool,
    ) -> LogicalPosition<f64> {
        if self.expanded == expanded {
            return pos;
        }
        let sign = if expanded { -1.0 } else { 1.0 };
        let mut next =
            LogicalPosition::new(pos.x + sign * self.offset.x, pos.y + sign * self.offset.y);
        if let Some(area) = area {
            let size = widget_size(expanded);
            let origin = area.position;
            next.x = next
                .x
                .clamp(origin.x, origin.x + (area.size.width - size.width).max(0.0));
            next.y = next.y.clamp(
                origin.y,
                origin.y + (area.size.height - size.height).max(0.0),
            );
        }
        if expanded {
            self.offset.x = (pos.x - next.x).clamp(0.0, REPLY.width - PILL.width);
            self.offset.y = (pos.y - next.y).clamp(0.0, REPLY.height - PILL.height);
        }
        self.expanded = expanded;
        next
    }

    #[cfg(target_os = "macos")]
    fn resize(&mut self, window: &WebviewWindow, expanded: bool) -> tauri::Result<()> {
        macos::resize(window.app_handle(), self, expanded)
    }

    #[cfg(not(target_os = "macos"))]
    fn resize(&mut self, window: &WebviewWindow, expanded: bool) -> tauri::Result<()> {
        let monitor = window.current_monitor();
        let pos = window.outer_position();
        window.set_size(widget_size(expanded))?;
        if self.expanded != expanded
            && let (Ok(Some(monitor)), Ok(pos)) = (monitor, pos)
        {
            let scale = monitor.scale_factor();
            let area = monitor.work_area();
            let bounds = LogicalRect {
                position: area.position.to_logical(scale),
                size: area.size.to_logical(scale),
            };
            let next = self.reposition(pos.to_logical(scale), Some(bounds), expanded);
            // Some compositors don't permit positioning; resizing must still work there.
            let _ = window.set_position(next.to_physical::<i32>(scale));
        } else {
            self.expanded = expanded;
        }
        Ok(())
    }
}

#[cfg(test)]
mod placement_tests;

pub(super) fn active(app: &AppHandle, root: &str) -> bool {
    app.try_state::<Widget>()
        .is_some_and(|state| state.lock().root.as_deref() == Some(root))
}

pub(super) fn generation(app: &AppHandle, root: &str) -> Option<u32> {
    let state = app.try_state::<Widget>()?;
    let widget = state.lock();
    (widget.root.as_deref() == Some(root))
        .then_some(widget.view.generation)
        .flatten()
}

fn speak(app: &AppHandle, root: &str, generation: u32, revision: u32, text: String) {
    let state = app.state::<Widget>();
    let current = || state.lock().speech_allowed(generation, revision);
    if let Err(error) = super::speak(&app.state::<Shared>(), root, text, || {
        current()
            .then_some(())
            .ok_or_else(|| "Companion playback is no longer current".into())
    }) && current()
    {
        show(
            app,
            root,
            Update {
                problem: Some(error),
                ..Update::default()
            },
        );
    }
}

fn register_live_key(app: &AppHandle) -> bool {
    let Some(keys) = app.try_state::<GlobalShortcut<tauri::Wry>>() else {
        return false;
    };
    if keys.is_registered(LIVE_KEY) {
        return true;
    }
    let held = std::sync::atomic::AtomicBool::new(false);
    keys.on_shortcut(LIVE_KEY, move |app, _, event| {
        let pressed = event.state == ShortcutState::Pressed;
        if held.swap(pressed, std::sync::atomic::Ordering::Relaxed) || !pressed {
            return;
        }
        let state = app.state::<Widget>();
        let mut widget = state.lock();
        if let Some(edge) = widget.live_key_event()
            && let Some(channel) = &widget.updates
        {
            let _ = channel.send(edge);
        }
    })
    .is_ok()
}

fn release_live_key(app: &AppHandle) {
    if let Some(keys) = app.try_state::<GlobalShortcut<tauri::Wry>>()
        && keys.is_registered(LIVE_KEY)
    {
        let _ = keys.unregister(LIVE_KEY);
    }
}

pub(super) fn set(app: &AppHandle, root: &str, enabled: bool) -> Result<bool, String> {
    if !enabled {
        super::stop(app);
        return Ok(false);
    }
    let window = app
        .get_webview_window(LABEL)
        .ok_or("The Companion widget could not be opened")?;
    let shared = app.state::<Shared>();
    let prefs = super::load_prefs(home_of(&shared));
    let speak_replies = prefs.speak_replies;
    let (greeting, voice_active) = super::opening_greeting(&shared, root);
    let inner = shared.lock();
    let paused = inner.capture_paused;
    let catalog = inner
        .collab_chats
        .get(root)
        .map(|chats| chats.catalog().clone());
    drop(inner);
    let state = app.state::<Widget>();
    let mut widget = state.lock();
    if widget.root.as_deref() == Some(root) {
        return Ok(true);
    }
    let expanded = !prefs.collapsed;
    let first = widget.view.revision == 0;
    if first {
        // Ignore the hidden window's arbitrary starting position before first placement.
        widget.placement.expanded = expanded;
    }
    widget
        .placement
        .resize(&window, expanded)
        .map_err(|err| err.to_string())?;
    place_on_project_display(app, &window, first, expanded).map_err(|err| err.to_string())?;
    #[cfg(target_os = "macos")]
    macos::show(app, LABEL).map_err(|err| err.to_string())?;
    #[cfg(not(target_os = "macos"))]
    window.show().map_err(|err| err.to_string())?;
    drop(widget);
    ptt::disarm(app, None)?;
    let registered = register_live_key(app);
    let mut widget = state.lock();
    widget.open(root, &greeting, prefs);
    widget.view.global_live_key = registered;
    widget.view.capture_paused = paused;
    widget.view.chats = catalog;
    let revision = widget.view.revision;
    widget.publish();
    drop(widget);
    #[cfg(target_os = "macos")]
    macos::hide_unused(app);
    super::companion_opened(app, root, speak_replies);
    if speak_replies && !voice_active {
        speak(app, root, revision, revision, greeting);
    }
    super::republish(&shared, root);
    Ok(true)
}

/// Hide the widget; returns the project it showed.
pub(super) fn stop(app: &AppHandle) -> Option<String> {
    let (Some(window), Some(state)) = (app.get_webview_window(LABEL), app.try_state::<Widget>())
    else {
        return None;
    };
    let mut widget = state.lock();
    let root = widget.root.clone()?;
    widget.reset(None);
    widget.publish();
    drop(widget);
    ptt::unregister(app);
    release_live_key(app);
    #[cfg(target_os = "macos")]
    macos::hide_unused(app);
    let _ = window.hide();
    Some(root)
}

pub(in crate::app) fn window_event(app: &AppHandle, event: &WindowEvent) {
    if let WindowEvent::CloseRequested { api, .. } = event {
        api.prevent_close();
        super::stop(app);
        closed(app);
    }
}

fn closed(app: &AppHandle) {
    let _ = app.emit_to(
        tauri::EventTarget::webview("main"),
        "collab-widget-closed",
        (),
    );
}

pub(in crate::app) fn destroy(app: &AppHandle) {
    let _ = ptt::disarm(app, None);
    release_live_key(app);
    #[cfg(target_os = "macos")]
    macos::hide_point();
    for label in [LABEL, super::island::LABEL] {
        #[cfg(target_os = "macos")]
        macos::restore_window(app, label);
        if let Some(window) = app.get_webview_window(label) {
            let _ = window.destroy();
        }
    }
}

/// Apply one Companion chat update to the widget. Runs on the UI thread.
pub(super) fn show(app: &AppHandle, root: &str, update: Update) {
    let (Some(window), Some(state)) = (app.get_webview_window(LABEL), app.try_state::<Widget>())
    else {
        return;
    };
    let mut widget = state.lock();
    if widget.root.as_deref() != Some(root)
        || update.chat_id.as_deref().is_some_and(|id| {
            !widget
                .view
                .chats
                .as_ref()
                .is_some_and(|chats| chats.selected_id() == id)
        })
    {
        return;
    }
    let revision = widget.bump();
    let generation = widget.view.generation;
    let folded = widget.folded;
    let speech = update.widget_speech.filter(|_| widget.view.speak_replies);
    let Companion {
        view, placement, ..
    } = &mut *widget;
    if update.clear {
        view.reply = None;
        view.live = session::Live::default();
        view.notice = None;
        if view.expanded {
            view.expanded = placement.resize(&window, false).is_err();
        }
    }
    let had_prompt = view.live.approval.is_some() || view.live.question.is_some();
    if let Some(live) = update.live {
        view.live = live;
    }
    if let Some(reply) = update.reply {
        view.reply = Some((revision, reply));
    }
    if let Some(voice) = update.voice {
        view.voice = voice.label.map(str::to_owned);
        view.notice = voice.problem.map(|problem| (revision, problem));
    }
    if let Some(problem) = update.problem {
        view.notice = Some((revision, problem));
    }
    if let Some(model) = update.model {
        view.model = model;
    }
    if let Some(mind) = update.mind {
        view.mind = Some(mind);
    }
    // A folded widget stays folded while replies stream; the fold bar shows that one arrived.
    // Only a new approval or question, which needs an answer, unfolds it.
    let needs_answer =
        !had_prompt && (view.live.approval.is_some() || view.live.question.is_some());
    let wants_room = view.reply.is_some()
        || view.live.partial.is_some()
        || view.live.transcript.is_some()
        || view.live.image.is_some()
        || view.live.approval.is_some()
        || view.live.question.is_some();
    if (needs_answer || (wants_room && !folded)) && !view.expanded {
        view.expanded = placement.resize(&window, true).is_ok();
    }
    widget.publish();
    drop(widget);
    if update.clear {
        let _ = ptt::disarm(app, generation);
    }
    if let (Some(text), Some(generation)) = (speech, generation) {
        speak(app, root, generation, revision, text);
    }
}

fn check_label(webview: &Webview) -> Result<(), String> {
    if webview.label() == LABEL {
        Ok(())
    } else {
        Err("Only the Companion widget can do this".into())
    }
}

pub(in crate::app) fn permits(label: &str, command: &str) -> bool {
    if label == super::island::LABEL {
        return matches!(command, "voice_island_subscribe" | "voice_island_action");
    }
    if label == crate::overlay::LABEL {
        return command == "desktop_overlay_subscribe";
    }
    label != LABEL
        || matches!(
            command,
            "collab_widget_subscribe"
                | "collab_widget_chat_change"
                | "collab_widget_image"
                | "collab_widget_send"
                | "collab_widget_expand"
                | "collab_widget_drag"
                | "collab_widget_focus_editor"
                | "collab_widget_abort"
                | "collab_widget_approve"
                | "collab_widget_answer"
                | "collab_widget_autonomy"
                | "collab_widget_draft"
                | "collab_widget_research"
                | "collab_widget_open"
                | "collab_widget_close"
                | "collab_widget_voice"
                | "collab_widget_ptt"
                | "voice_setup"
                | "collab_widget_models"
                | "collab_widget_choose_model"
                | "collab_widget_prefs"
                | "collab_widget_open_url"
                | "collab_widget_capture"
                | "collab_widget_screen_change"
                | "collab_widget_point"
                | "collab_widget_cancel_capture"
        )
}

pub(in crate::app) fn restrict(
    handle: impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool,
) -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool {
    move |invoke| {
        if !permits(
            invoke.message.webview_ref().label(),
            invoke.message.command(),
        ) {
            invoke
                .resolver
                .reject("This command is not available to the Companion widget");
            return true;
        }
        handle(invoke)
    }
}

#[tauri::command]
pub(in crate::app) fn collab_widget_subscribe(
    webview: Webview,
    app: AppHandle,
    updates: Channel<View>,
) -> Result<(), String> {
    check_label(&webview)?;
    ptt::disarm(&app, None)?;
    let state = app.try_state::<Widget>().ok_or("No Companion widget")?;
    let mut widget = state.lock();
    updates
        .send(widget.view.clone())
        .map_err(|err| err.to_string())?;
    widget.updates = Some(updates);
    Ok(())
}

pub(super) fn chat_catalog(
    app: &AppHandle,
    root: &str,
    chats: &super::chats::Catalog,
    switched: bool,
) {
    let Some(state) = app.try_state::<Widget>() else {
        return;
    };
    let mut widget = state.lock();
    if widget.root.as_deref() != Some(root) {
        return;
    }
    if switched {
        let expanded = widget.view.expanded;
        let speak = widget.view.speak_replies;
        widget.reset(Some(root));
        widget.view.expanded = expanded;
        widget.view.speak_replies = speak;
    } else {
        widget.bump();
    }
    widget.view.chats = Some(chats.clone());
    widget.publish();
    drop(widget);
    if switched {
        // The switch already stopped the previous chat under the window lock.
        let handle = app.clone();
        tauri::async_runtime::spawn_blocking(move || ptt::unregister(&handle));
    }
    #[cfg(target_os = "macos")]
    if switched {
        macos::hide_unused(app);
    }
}

#[tauri::command]
pub(in crate::app) async fn collab_widget_chat_change(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    expected: String,
    action: super::chats::Action,
    chat_id: Option<String>,
    title: Option<String>,
) -> Result<(), String> {
    let root = owner(&webview, &app, generation)?;
    super::change_chat(
        &app,
        &app.state::<Shared>(),
        &root,
        Some(generation),
        &expected,
        action,
        chat_id.as_deref(),
        title.as_deref(),
    )
    .await
}

#[tauri::command]
pub(in crate::app) fn collab_widget_drag(
    webview: Webview,
    app: AppHandle,
    generation: u32,
) -> Result<(), String> {
    check_label(&webview)?;
    let state = app.try_state::<Widget>().ok_or("No Companion widget")?;
    state.lock().owner(generation)?;
    webview
        .window()
        .start_dragging()
        .map_err(|err| err.to_string())
}

/// The project the widget's current generation belongs to.
pub(in crate::app) fn owner(
    webview: &Webview,
    app: &AppHandle,
    generation: u32,
) -> Result<String, String> {
    check_label(webview)?;
    let state = app.try_state::<Widget>().ok_or("No Companion widget")?;
    let root = state.lock().owner(generation)?.to_owned();
    Ok(root)
}

#[tauri::command]
pub(in crate::app) fn collab_widget_focus_editor(
    webview: Webview,
    app: AppHandle,
    generation: u32,
) -> Result<(), String> {
    owner(&webview, &app, generation)?;
    #[cfg(target_os = "macos")]
    return macos::focus_editor(&app).map_err(|err| err.to_string());
    #[cfg(not(target_os = "macos"))]
    Err("Native Companion keyboard focus is only available on macOS".into())
}

#[tauri::command]
pub(in crate::app) async fn collab_widget_image(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    uri: String,
) -> Result<crate::attachments::ImageFile, String> {
    let root = owner(&webview, &app, generation)?;
    let reply = super::image_request(&app.state::<Shared>(), &root, &uri)?;
    let image = super::super::read_image_reply(reply, uri).await?;
    owner(&webview, &app, generation)?;
    Ok(image)
}

#[tauri::command]
pub(in crate::app) async fn collab_widget_send(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    text: String,
    images: Option<Vec<String>>,
    guide: Option<bool>,
    instruction: Option<String>,
) -> Result<(), String> {
    let guide = guide.unwrap_or_default();
    let instruction = instruction.unwrap_or_default();
    let live = (guide || !instruction.is_empty())
        .then_some(crate::engine::LivePrompt { guide, instruction });
    let screen = live.is_some() && images.as_ref().is_some_and(|files| !files.is_empty());
    let current = || {
        let root = owner(&webview, &app, generation)?;
        if screen {
            super::super::privacy::allow_capture(&app.state::<Shared>())?;
            app.state::<Widget>()
                .lock()
                .screen_change_owner(generation)?;
        }
        Ok::<_, String>(root)
    };
    let root = current()?;
    let images = images.unwrap_or_default();
    if images.len() > 4 {
        return Err("Attach at most 4 images".into());
    }
    let images =
        tauri::async_runtime::spawn_blocking(move || super::super::save_pasted_images(&images))
            .await
            .map_err(|err| format!("Could not stage Companion attachments: {err}"))??;
    super::send_prompt(&app, &root, text, images, live, || current().map(|_| ()))
}

#[tauri::command]
pub(in crate::app) async fn collab_widget_abort(
    webview: Webview,
    app: AppHandle,
    generation: u32,
) -> Result<(), String> {
    let root = owner(&webview, &app, generation)?;
    super::abort(&app.state::<Shared>(), &root, || {
        owner(&webview, &app, generation).map(|_| ())
    })
    .await
}

#[tauri::command]
pub(in crate::app) async fn collab_widget_approve(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    approval_id: String,
    decision: String,
) -> Result<(), String> {
    let root = owner(&webview, &app, generation)?;
    // The widget offers only one-off answers; standing grants stay in the project window.
    if !matches!(decision.as_str(), "allow" | "deny") {
        return Err("Answer standing approvals in the Companion chat".into());
    }
    super::approve(
        &app.state::<Shared>(),
        &root,
        approval_id,
        &decision,
        || owner(&webview, &app, generation).map(|_| ()),
    )
    .await
}

#[tauri::command]
pub(in crate::app) async fn collab_widget_answer(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    question_id: String,
    choice: Option<String>,
    text: Option<String>,
) -> Result<(), String> {
    let root = owner(&webview, &app, generation)?;
    super::answer(
        &app.state::<Shared>(),
        &root,
        question_id,
        choice,
        text,
        || owner(&webview, &app, generation).map(|_| ()),
    )
    .await
}

#[tauri::command]
pub(in crate::app) fn collab_widget_autonomy(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    enabled: bool,
) -> Result<(), String> {
    let root = owner(&webview, &app, generation)?;
    super::set_autonomy(&app.state::<Shared>(), &root, enabled)
}

#[tauri::command]
pub(in crate::app) fn collab_widget_draft(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    drafting: bool,
) -> Result<(), String> {
    let root = owner(&webview, &app, generation)?;
    super::set_draft(&app.state::<Shared>(), &root, 1, drafting)
}

#[tauri::command]
pub(in crate::app) fn collab_widget_research(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    topic: Option<String>,
) -> Result<(), String> {
    let root = owner(&webview, &app, generation)?;
    super::start_research_topic(&app.state::<Shared>(), &root, topic)
}

#[tauri::command]
pub(in crate::app) fn collab_widget_open(
    webview: Webview,
    app: AppHandle,
    generation: u32,
) -> Result<(), String> {
    let root = owner(&webview, &app, generation)?;
    super::open_in_desktop(&app, &root)
}

#[tauri::command]
pub(in crate::app) fn collab_widget_close(
    webview: Webview,
    app: AppHandle,
    generation: u32,
) -> Result<(), String> {
    owner(&webview, &app, generation)?;
    super::stop(&app);
    closed(&app);
    Ok(())
}

#[cfg(test)]
mod image_tests;

fn image_utterance(
    images: &[super::super::VoiceImageInput],
    update_only: bool,
) -> Result<Option<u64>, String> {
    let id = images.iter().find_map(|image| image.utterance_id);
    if id.is_some() && (!update_only || images.len() != 1) {
        return Err("Send one live frame at a time while voice is active".into());
    }
    Ok(id)
}

fn utterance_tab<'a>(
    shared: &Shared,
    inner: &'a mut super::Inner,
    root: &str,
    id: u64,
) -> Result<Option<&'a crate::tabs::Tab>, String> {
    super::super::privacy::allow_capture(shared)?;
    let (chat, tabs) = super::active_chat(inner, root)?;
    let tab = tabs.iter().find(|tab| {
        tab.id == chat.tab
            && chat
                .session
                .as_deref()
                .is_some_and(|session| tab.session() == Some(session))
            && !tab.transitioning()
            && chat.voice.accepts_image(&tab.model, id)
    });
    if tab.is_some_and(|tab| !tab.model.live_utterance_images_supported) {
        return Err("Update the Dial engine to send images with individual utterances".into());
    }
    Ok(tab)
}

#[tauri::command]
pub(in crate::app) fn collab_widget_ptt(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    enabled: bool,
) -> Result<(), String> {
    check_label(&webview)?;
    if enabled {
        ptt::arm(&app, generation)
    } else {
        ptt::disarm(&app, Some(generation))
    }
}

#[tauri::command]
pub(in crate::app) async fn collab_widget_voice(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    images: Option<Vec<super::super::VoiceImageInput>>,
    update_only: Option<bool>,
) -> Result<(), String> {
    let root = owner(&webview, &app, generation)?;
    let shared = app.state::<Shared>();
    let Some(images) = images else {
        return super::toggle_voice(&shared, &root, || {
            owner(&webview, &app, generation).map(drop)
        });
    };
    if let Some(id) = image_utterance(&images, update_only == Some(true))? {
        // Do not queue a frame with startup attachments. Pin the exact capture across
        // image preparation; even the same utterance number can recur in another chat.
        let scope = |tab: &crate::tabs::Tab| {
            (
                tab.id,
                tab.session().map(str::to_owned),
                tab.model.voice.capture_generation(),
            )
        };
        let Some(expected) = utterance_tab(&shared, &mut shared.lock(), &root, id)?.map(scope)
        else {
            return Ok(());
        };
        let images = super::super::prepare_voice_images(images, 1).await?;
        let path = images[0].path.clone();
        let stage = || {
            let mut inner = shared.lock();
            owner(&webview, &app, generation)?;
            let Some(tab) =
                utterance_tab(&shared, &mut inner, &root, id)?.filter(|tab| scope(tab) == expected)
            else {
                return Ok(false);
            };
            super::super::stage_voice_images(tab, images)?;
            Ok(true)
        };
        let staged = stage();
        if !matches!(staged, Ok(true)) {
            let _ = std::fs::remove_file(path);
        }
        return staged.map(drop);
    }
    let images = super::super::prepare_voice_images(images, 4).await?;
    let mut inner = shared.lock();
    owner(&webview, &app, generation)?;
    if update_only != Some(true) {
        super::route_locked(
            &shared,
            &mut inner,
            &root,
            super::Request::Voice(super::load_prefs(home_of(&shared)).speak_replies),
            None,
        )?;
    }
    let (chat, tabs) = super::active_chat(&mut inner, &root)?;
    if let Some(tab) = tabs
        .iter_mut()
        .find(|tab| tab.id == chat.tab || chat.matches(tab))
    {
        chat.voice.set_images(tab, images)?;
    }
    drop(inner);
    shared.poke();
    Ok(())
}

#[tauri::command]
pub(in crate::app) fn collab_widget_models(
    webview: Webview,
    app: AppHandle,
    generation: u32,
) -> Result<session::Menu, String> {
    let root = owner(&webview, &app, generation)?;
    session::model_menu(&app.state::<Shared>(), &root)
}

#[tauri::command]
pub(in crate::app) fn collab_widget_choose_model(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    provider: String,
    model_id: String,
) -> Result<(), String> {
    let root = owner(&webview, &app, generation)?;
    super::choose_model(&app.state::<Shared>(), &root, provider, model_id)
}

#[tauri::command]
pub(in crate::app) fn collab_widget_prefs(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    speak_replies: bool,
) -> Result<(), String> {
    let root = owner(&webview, &app, generation)?;
    let shared = app.state::<Shared>();
    let mut inner = shared.lock();
    set_spoken_replies(
        &app,
        &shared,
        &mut inner,
        &root,
        Some(generation),
        speak_replies,
    )?;
    drop(inner);
    shared.poke();
    Ok(())
}

/// The widget and Companion's main-window composer control the same preference and engine.
pub(in crate::app) fn set_spoken_replies(
    app: &AppHandle,
    shared: &Shared,
    inner: &mut crate::app::Inner,
    root: &str,
    generation: Option<u32>,
    speak_replies: bool,
) -> Result<(), String> {
    let state = app.try_state::<Widget>();
    let mut widget = state.as_ref().map(|state| state.lock());
    if let Some(generation) = generation {
        let owner = widget
            .as_ref()
            .ok_or("No Companion widget")?
            .owner(generation)?;
        if owner != root {
            return Err("This Companion widget is no longer active".into());
        }
    }
    super::active_chat(inner, root)?;
    let home = home_of(shared);
    super::save_prefs(
        home,
        super::Prefs {
            speak_replies,
            ..super::load_prefs(home)
        },
    )?;
    let result = super::set_speech_output_locked(inner, root, speak_replies);
    if let Some(widget) = widget
        .as_mut()
        .filter(|widget| widget.root.as_deref() == Some(root))
    {
        widget.bump();
        widget.view.speak_replies = speak_replies;
        widget.publish();
    }
    result
}

#[tauri::command]
pub(in crate::app) fn collab_widget_expand(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    expanded: bool,
    remember: Option<bool>,
) -> Result<(), String> {
    check_label(&webview)?;
    if !expanded {
        ptt::disarm(&app, Some(generation))?;
    }
    let state = app.try_state::<Widget>().ok_or("No Companion widget")?;
    let mut widget = state.lock();
    widget.owner(generation)?;
    if widget.view.expanded != expanded {
        let window = app.get_webview_window(LABEL).ok_or("No Companion window")?;
        widget
            .placement
            .resize(&window, expanded)
            .map_err(|err| err.to_string())?;
        widget.bump();
        widget.view.expanded = expanded;
        widget.publish();
    }
    if remember == Some(true) {
        widget.folded = !expanded;
    }
    drop(widget);
    // Only the fold button remembers; opening a menu or attaching an image unfolds for now.
    if remember == Some(true) {
        let shared = app.state::<Shared>();
        let home = home_of(&shared);
        let prefs = super::load_prefs(home);
        if prefs.collapsed == expanded {
            super::save_prefs(
                home,
                super::Prefs {
                    collapsed: !expanded,
                    ..prefs
                },
            )?;
        }
    }
    Ok(())
}

fn external_url_allowed(raw: &str) -> Result<Url, String> {
    let parsed = Url::parse(raw.trim()).map_err(|_| "Invalid link".to_owned())?;
    if matches!(parsed.scheme(), "http" | "https") {
        Ok(parsed)
    } else {
        Err("Only http and https links can be opened from the widget".into())
    }
}

#[tauri::command]
pub(in crate::app) fn collab_widget_open_url(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    url: String,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    owner(&webview, &app, generation)?;
    let parsed = external_url_allowed(&url)?;
    app.opener()
        .open_url(parsed.as_str(), None::<&str>)
        .map_err(|err| format!("Could not open link: {err}"))
}

pub(in crate::app) fn check_screen_frame(frame: &str) -> Result<(), String> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    if frame.len() > 480 * 1024
        || !STANDARD
            .decode(frame)
            .is_ok_and(|bytes| bytes.starts_with(&[0xff, 0xd8, 0xff]))
    {
        return Err("Expected a small base64 JPEG frame".into());
    }
    Ok(())
}

// Check both owners under the same locks used for enqueue, shared before widget.
fn screen_change_engine<'a>(
    shared: &Shared,
    inner: &'a super::Inner,
    widget: &Companion,
    generation: u32,
) -> Result<(u64, &'a crate::engine::Engine), String> {
    inner.sessions.allow_work()?;
    if inner.sessions.root() != Some(widget.screen_change_owner(generation)?) {
        return Err(crate::tabs::SCOPE_CHANGED.into());
    }
    crate::app::privacy::allow_capture(shared)?;
    let tab = inner.sessions.tabs().active();
    Ok((tab.id, tab.engine.as_ref().ok_or("Dial is not connected")?))
}

/// Compare transient browser frames without staging attachments or starting a chat.
#[tauri::command]
pub(in crate::app) async fn collab_widget_screen_change(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    before: String,
    after: String,
) -> Result<String, String> {
    check_label(&webview)?;
    check_screen_frame(&before)?;
    check_screen_frame(&after)?;
    let shared = app.state::<Shared>();
    let state = app.try_state::<Widget>().ok_or("No Companion widget")?;
    let params = serde_json::json!({"before": before, "after": after});
    let (expected, reply) = {
        let inner = shared.lock();
        let widget = state.lock();
        let (id, engine) = screen_change_engine(&shared, &inner, &widget, generation)?;
        (id, engine.rpc("live_screen_change", params)?)
    };
    let result = crate::app::rpc_reply(reply, Some(std::time::Duration::from_secs(8)))
        .await
        .map_err(|_| "Local screen comparison unavailable")?;
    {
        let inner = shared.lock();
        let widget = state.lock();
        if screen_change_engine(&shared, &inner, &widget, generation)?.0 != expected {
            return Err(crate::tabs::SCOPE_CHANGED.into());
        }
    }
    match result["label"].as_str() {
        Some(label @ ("error" | "success" | "navigation" | "other")) => Ok(label.to_owned()),
        _ => Err("Invalid screen comparison response".into()),
    }
}

#[tauri::command]
pub(in crate::app) async fn collab_widget_capture(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    mode: String,
) -> Result<Option<String>, String> {
    check_label(&webview)?;
    #[cfg(target_os = "macos")]
    {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use dial_desktop_companion::CaptureMode;
        let mode = match mode.as_str() {
            "region" => CaptureMode::Region,
            "window" => CaptureMode::Window,
            "screen" => CaptureMode::Screen,
            _ => return Err("Unknown screenshot mode".into()),
        };
        let state = app.try_state::<Widget>().ok_or("No Companion widget")?;
        let shared = app.state::<Shared>();
        crate::app::privacy::allow_capture(&shared)?;
        let request = state.lock().begin_capture(generation, mode)?;
        macos::hide_unused(&app);
        let picker = request.clone();
        let result = tauri::async_runtime::spawn_blocking(move || picker.run()).await;
        let mut widget = state.lock();
        if !widget.finish_capture(generation, &request)? {
            return Ok(None);
        }
        let image = result.map_err(|err| format!("Screenshot capture failed: {err}"))??;
        crate::app::privacy::allow_capture(&shared)?;
        if mode == CaptureMode::Screen
            && let Some(bytes) = &image
        {
            widget.screen_pixels = png::Decoder::new(std::io::Cursor::new(bytes))
                .read_header_info()
                .ok()
                .map(|info| (info.width, info.height));
        }
        drop(widget);
        Ok(image.map(|png| STANDARD.encode(png)))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = mode;
        owner(&webview, &app, generation)?;
        Err("Screen capture is only supported on macOS".into())
    }
}

/// Reconcile local and sibling-window privacy changes on the Desktop privacy tick.
pub(in crate::app) fn sync_capture(app: &AppHandle) {
    let Some(state) = app.try_state::<Widget>() else {
        return;
    };
    let paused = app.state::<Shared>().lock().capture_paused;
    ptt::check_deadline(app, &state, paused);
    let mut widget = state.lock();
    widget.set_capture_paused(paused);
    #[cfg(target_os = "macos")]
    if widget
        .marker_until
        .is_some_and(|until| paused || std::time::Instant::now() >= until)
    {
        widget.marker_until = None;
        drop(widget);
        macos::hide_unused(app);
    }
}

#[tauri::command]
pub(in crate::app) fn collab_widget_point(
    webview: Webview,
    app: AppHandle,
    generation: u32,
    x: Option<f64>,
    y: Option<f64>,
) -> Result<(), String> {
    check_label(&webview)?;
    let state = app.try_state::<Widget>().ok_or("No Companion widget")?;
    let widget = state.lock();
    widget.owner(generation)?;
    #[cfg(target_os = "macos")]
    {
        let mut widget = widget;
        if (x, y) == (None, None) {
            widget.clear_point();
            macos::hide_point();
            return Ok(());
        }
        crate::app::privacy::allow_capture(&app.state::<Shared>())?;
        let pixels = widget
            .screen_pixels
            .ok_or("Capture the main display before pointing")?;
        macos::point(pixels, x, y)?;
        widget.marker_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(3));
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        if (x, y) == (None, None) {
            return Ok(());
        }
        Err("Screen annotations are only supported on macOS".into())
    }
}

#[tauri::command]
pub(in crate::app) fn collab_widget_cancel_capture(
    webview: Webview,
    app: AppHandle,
    generation: u32,
) -> Result<(), String> {
    check_label(&webview)?;
    let state = app.try_state::<Widget>().ok_or("No Companion widget")?;
    let widget = state.lock();
    widget.owner(generation)?;
    #[cfg(target_os = "macos")]
    {
        let mut widget = widget;
        if let Some(capture) = &widget.capture {
            capture.cancel();
        }
        widget.clear_point();
        drop(widget);
        macos::hide_unused(&app);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefs(speak_replies: bool) -> super::super::Prefs {
        super::super::Prefs {
            speak_replies,
            collapsed: false,
            ..super::super::Prefs::default()
        }
    }

    #[test]
    fn only_the_current_unmuted_reply_can_be_routed_to_playback() {
        let mut widget = Companion::default();
        widget.open("project", "Greeting", prefs(true));
        let generation = widget.view.generation.unwrap();
        assert!(widget.speech_allowed(generation, generation));
        let reply = widget.bump();
        widget.view.reply = Some((reply, "Fresh reply".into()));
        assert!(!widget.speech_allowed(generation, generation));
        assert!(widget.speech_allowed(generation, reply));
        widget.view.speak_replies = false;
        assert!(!widget.speech_allowed(generation, reply));
        widget.reset(None);
        widget.open("project", "New greeting", prefs(true));
        assert!(!widget.speech_allowed(generation, reply));
    }

    #[test]
    fn reopening_replaces_the_old_reply_with_a_fresh_greeting() {
        let mut widget = Companion::default();
        widget.open("first", "Hello", prefs(false));
        let old = widget.view.generation.unwrap();
        assert_eq!(widget.view.reply, Some((old, "Hello".into())));
        assert_eq!(widget.owner(old).unwrap(), "first");
        widget.reset(None);
        assert!(widget.view.reply.is_none());
        widget.open("first", "Welcome back", prefs(true));
        assert!(widget.owner(old).is_err());
        let new = widget.view.generation.unwrap();
        assert_eq!(widget.view.reply, Some((new, "Welcome back".into())));
        assert!(widget.view.expanded && widget.view.speak_replies);
    }

    #[test]
    fn image_request_generation_cannot_follow_the_widget_to_another_project() {
        let mut widget = Companion::default();
        widget.open("first", "Hello", prefs(false));
        let original = widget.view.generation.unwrap();
        assert_eq!(widget.owner(original).unwrap(), "first");

        widget.open("second", "Hello", prefs(false));
        assert!(widget.owner(original).is_err());
        assert_eq!(
            widget.owner(widget.view.generation.unwrap()).unwrap(),
            "second"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn privacy_pause_revokes_screen_points_and_pending_capture_across_chats() {
        use dial_desktop_companion::CaptureMode;
        let mut widget = Companion::default();
        widget.open("project", "Hello", prefs(false));
        let generation = widget.view.generation.unwrap();
        widget.screen_pixels = Some((1600, 1200));
        widget.set_capture_paused(true);
        assert!(widget.screen_pixels.is_none());
        assert_eq!(
            serde_json::to_value(&widget.view).unwrap()["capturePaused"],
            true
        );
        widget.reset(Some("project"));
        let next = widget.view.generation.unwrap();
        assert!(widget.begin_capture(next, CaptureMode::Screen).is_err());
        widget.set_capture_paused(false);
        assert!(
            widget
                .begin_capture(generation, CaptureMode::Screen)
                .is_err()
        );
        let capture = widget.begin_capture(next, CaptureMode::Screen).unwrap();
        widget.set_capture_paused(true);
        assert!(!widget.finish_capture(next, &capture).unwrap());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn closing_cancels_capture_and_a_late_result_cannot_clear_a_new_picker() {
        use dial_desktop_companion::CaptureMode;
        let mut widget = Companion::default();
        widget.open("project", "Hello", prefs(false));
        let old = widget.view.generation.unwrap();
        let capture = widget.begin_capture(old, CaptureMode::Window).unwrap();
        assert!(widget.begin_capture(old, CaptureMode::Region).is_err());
        widget.reset(None);
        assert_eq!(capture.run(), Ok(None)); // Cancelled before touching the OS picker.
        widget.open("project", "Hello", prefs(false));
        let new = widget.view.generation.unwrap();
        let current = widget.begin_capture(new, CaptureMode::Region).unwrap();
        assert!(widget.finish_capture(old, &capture).is_err());
        assert!(widget.finish_capture(new, &capture).is_err());
        current.cancel();
        assert!(!widget.finish_capture(new, &current).unwrap());
        assert!(widget.capture.is_none());
    }

    #[test]
    fn widget_cannot_navigate_elsewhere_or_invoke_other_app_commands() {
        for (url, expected) in [
            ("http://tauri.localhost/companion.html", true),
            ("tauri://localhost/companion.html", true),
            ("http://localhost:1420/companion.html", true),
            ("http://tauri.localhost/collab.html", false),
            ("http://tauri.localhost/index.html", false),
            ("http://tauri.localhost:9999/companion.html", false),
            ("https://example.com/companion.html", false),
        ] {
            let dev = Url::parse("http://localhost:1420").unwrap();
            assert_eq!(
                page_allowed(&Url::parse(url).unwrap(), Some(&dev), PAGE),
                expected,
                "{url}"
            );
        }
        assert!(permits(LABEL, "collab_widget_send"));
        assert!(permits(LABEL, "collab_widget_image"));
        assert!(!permits(LABEL, "read_transcript_image"));
        assert!(!permits(LABEL, "read_transcript_video"));
        assert!(!permits(LABEL, "open_transcript_video"));
        assert!(!permits(LABEL, "save_transcript_video"));
        assert!(permits(LABEL, "collab_widget_abort"));
        assert!(permits(LABEL, "collab_widget_approve"));
        assert!(permits(LABEL, "collab_widget_research"));
        assert!(permits(LABEL, "collab_widget_open_url"));
        assert!(permits(LABEL, "collab_widget_capture"));
        assert!(permits(LABEL, "collab_widget_screen_change"));
        assert!(permits(LABEL, "collab_widget_point"));
        assert!(permits(LABEL, "collab_widget_cancel_capture"));
        assert!(!permits(LABEL, "send_prompt"));
        assert!(!permits(LABEL, "approve"));
        assert!(!permits(LABEL, "collab_reset"));
        assert!(permits("main", "send_prompt"));
        let island = crate::app::collab::island::LABEL;
        assert!(permits(island, "voice_island_subscribe"));
        assert!(permits(island, "voice_island_action"));
        for command in [
            "collab_widget_subscribe",
            "send_prompt",
            "approve",
            "voice_start",
        ] {
            assert!(!permits(island, command));
        }

        assert!(external_url_allowed("https://example.com/docs").is_ok());
        assert!(external_url_allowed("http://localhost:3000").is_ok());
        assert!(external_url_allowed("file:///etc/passwd").is_err());
        assert!(external_url_allowed("javascript:alert(1)").is_err());
        assert!(external_url_allowed("data:text/html,hi").is_err());
    }
}
