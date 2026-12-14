//! Presentation only: bind a wake to the engine that actually accepted it. A click
//! cannot supply a project, session, prompt or command to run on that engine.
use super::{Inner, Shared, Tab, chats::Chats, web};
use crate::{engine::Update, tabs::ActivityState, voice::Phase};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, State, Webview, ipc::Channel};

#[cfg(test)]
mod tests;

pub(in crate::app) const LABEL: &str = "voice-island";
const WIDTH: f64 = 300.;
const HEIGHT: f64 = 60.;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Debug)]
enum Stage {
    Listening,
    Thinking,
    Working,
    Speaking,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub(in crate::app) struct View {
    generation: u32,
    title: String,
    stage: Stage,
    preview: Option<String>,
}

struct Target {
    tab: u64,
    session: Option<String>,
    title: String,
    listening: bool,
}

#[derive(Default)]
pub(in crate::app) struct Island {
    generation: u32,
    target: Option<Target>,
    shown: Option<View>,
    updates: Option<Channel<Option<View>>>,
}

impl Island {
    pub(in crate::app) fn observe(&mut self, chats: &Chats, tab: &Tab, update: &Update) {
        let Update::Message(dial_client::Message::Event(event)) = update else {
            return;
        };
        if !tab.model.voice.wake_word
            || !tab.model.voice.listening
            || !chats.matches(tab)
            || tab.session().is_none()
            || event.session_id() != tab.session()
        {
            return;
        }
        match event.kind.as_str() {
            // A bare wake has no confirmed destination until the request arrives.
            "live_wake" if event.body["active"] == true => {
                self.start(tab, "Dial".into(), true);
            }
            // The queue can drain a frame before the engine starts a turn. Wait for
            // acceptance rather than flashing the island for an unsent utterance.
            "live_transcript"
                if event.body["utterance_id"].is_u64()
                    && event.body["text"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty()) =>
            {
                self.accept(tab, chats.title().into());
            }
            _ => {}
        }
    }

    pub(super) fn accept(&mut self, tab: &Tab, title: String) {
        self.start(tab, title, false);
    }

    fn start(&mut self, tab: &Tab, title: String, listening: bool) {
        self.generation = self.generation.wrapping_add(1);
        self.target = Some(Target {
            tab: tab.id,
            session: tab
                .session()
                .filter(|_| !tab.opening_session())
                .map(str::to_owned),
            title: super::session::one_line(&title, 80),
            listening,
        });
    }

    // Tab IDs are process-wide. Resolve only in the foreground project's live tabs.
    fn index(&self, tabs: &super::Tabs) -> Option<usize> {
        let target = self.target.as_ref()?;
        tabs.position(|tab| {
            target.tab == tab.id
                && target
                    .session
                    .as_deref()
                    .is_none_or(|id| tab.check_scope(Some(id)).is_ok())
        })
    }
}

pub(super) fn accept_chat(inner: &mut Inner, root: &str) {
    if let Some(chats) = inner.collab_chats.get(root)
        && let Some(tab) = inner.sessions.tabs().iter().find(|tab| chats.matches(tab))
    {
        inner.island.accept(tab, chats.title().into());
    }
}

fn stage(tab: &Tab, listening: bool, pending: bool) -> Option<Stage> {
    let voice = &tab.model.voice;
    if listening {
        return voice.wake_active.then_some(Stage::Listening);
    }
    if voice.playback_pending() {
        return Some(Stage::Speaking);
    }
    match tab.activity_state() {
        ActivityState::NeedsApproval
        | ActivityState::NeedsAnswer
        | ActivityState::WaitingForBackground => Some(Stage::Working),
        ActivityState::Running if tab.model.tool_stats().running > 0 => Some(Stage::Working),
        ActivityState::Running | ActivityState::Queued => Some(Stage::Thinking),
        _ if pending || voice.phase == Phase::Thinking || !voice.queued.is_empty() => {
            Some(Stage::Thinking)
        }
        _ => None,
    }
}

/// Called after reducing a frame, never while handling unverified microphone data.
pub(in crate::app) fn refresh(inner: &mut Inner) -> Option<Option<View>> {
    let island = &mut inner.island;
    let tabs = inner.sessions.tabs();
    let view = island.index(tabs).and_then(|index| {
        let tab = tabs.iter().nth(index)?;
        let target = island.target.as_mut()?;
        if target.session.is_none() && !tab.opening_session() {
            target.session = tab.session().map(str::to_owned);
        }
        let pending = inner
            .sessions
            .root()
            .and_then(|root| inner.collab_chats.get(root))
            .is_some_and(|chat| chat.matches(tab) && chat.pending.is_some());
        let stage = stage(tab, target.listening, pending)?;
        Some(View {
            generation: island.generation,
            title: target.title.clone(),
            preview: if stage == Stage::Listening {
                tab.model.voice.wake_preview().map(str::to_owned)
            } else {
                None
            },
            stage,
        })
    });
    if view.is_none() {
        island.target = None;
    }
    if island.shown == view {
        return None;
    }
    island.shown.clone_from(&view);
    Some(view)
}

pub(in crate::app) fn install(app: &tauri::App) -> tauri::Result<()> {
    web::build_panel(app, LABEL, "island.html", "Dial Voice", WIDTH, HEIGHT)
}

pub(in crate::app) fn present(app: &AppHandle, view: Option<View>) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(window) = handle.get_webview_window(LABEL) else {
            return;
        };
        let updates = {
            let shared = handle.state::<Shared>();
            let inner = shared.lock();
            if inner.island.shown != view {
                return;
            }
            inner.island.updates.clone()
        };
        let Some(updates) = updates else { return };
        let generation = view.as_ref().map(|v| v.generation);
        let sent = updates.send(view).is_ok();
        let _ = handle.emit_to(
            tauri::EventTarget::webview("main"),
            "voice-island",
            generation.filter(|_| sent),
        );
        if generation.is_none() || !sent {
            let _ = window.hide();
            return;
        }
        if window.is_visible().unwrap_or(false) {
            return;
        }
        if let Some(display) = handle
            .get_webview_window("main")
            .and_then(|main| main.current_monitor().ok().flatten())
            .or_else(|| window.primary_monitor().ok().flatten())
        {
            let area = display.work_area();
            let scale = display.scale_factor();
            let _ = window.set_position(PhysicalPosition::new(
                area.position.x
                    + (area.size.width.saturating_sub((WIDTH * scale) as u32) / 2) as i32,
                area.position.y + (16. * scale) as i32,
            ));
        }
        #[cfg(target_os = "macos")]
        let _ = web::macos::show(&handle, LABEL);
        #[cfg(not(target_os = "macos"))]
        let _ = window.show();
    });
}

#[tauri::command]
pub(in crate::app) fn voice_island_subscribe(
    webview: Webview,
    shared: State<'_, Shared>,
    updates: Channel<Option<View>>,
) -> Result<(), String> {
    if webview.label() != LABEL {
        return Err("Only the voice island can subscribe".into());
    }
    let view = {
        let mut inner = shared.lock();
        inner.island.updates = Some(updates);
        inner.island.shown.clone()
    };
    present(webview.app_handle(), view);
    Ok(())
}

#[tauri::command]
pub(in crate::app) fn voice_island_action(
    webview: Webview,
    shared: State<'_, Shared>,
    generation: u32,
    open: bool,
) -> Result<(), String> {
    if webview.label() != LABEL && (webview.label() != "main" || open) {
        return Err("Unavailable in this window".into());
    }
    if !act(&mut shared.lock(), generation, open) {
        return Ok(());
    }
    shared.poke();
    if open {
        super::focus_desktop(webview.app_handle())?;
    }
    Ok(())
}

fn act(inner: &mut Inner, generation: u32, open: bool) -> bool {
    if generation != inner.island.generation || inner.island.shown.is_none() {
        return false;
    }
    if open {
        let Some(index) = inner.island.index(inner.sessions.tabs()) else {
            return false;
        };
        inner.sessions.tabs_mut().switch(index);
    }
    inner.island.target = None;
    true
}
