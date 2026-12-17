//! Only an explicit Collaborate opt-in registers the shortcut. Release never
//! depends on webview focus or a round trip through the renderer.
use super::{Companion, Shared, Widget};
use crate::app::{Inner, collab, privacy};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcut, ShortcutState};

pub(super) const KEY: &str = "CommandOrControl+Alt+Shift+V";
const MAX_HOLD: Duration = Duration::from_secs(60);

impl Companion {
    pub(super) fn ptt_owner(&self, generation: u32) -> Result<&str, String> {
        let root = self.owner(generation)?;
        if !self.view.expanded || self.view.capture_paused {
            return Err("Expand Companion and resume capture to use hold to talk".into());
        }
        Ok(root)
    }

    fn publish_ptt(&mut self, armed: bool, held: bool, error: Option<String>) {
        self.view.ptt_armed = armed;
        self.view.ptt_held = held;
        self.ptt_since = held.then(Instant::now);
        let revision = self.bump();
        if let Some(error) = error {
            self.view.notice = Some((revision, error));
        }
        self.publish();
    }
}

fn available(shared: &Shared, inner: &Inner, root: &str) -> Result<(), String> {
    privacy::allow_capture(shared)?;
    inner.sessions.allow_work()?;
    if inner.sessions.root() != Some(root) {
        return Err(crate::tabs::SCOPE_CHANGED.into());
    }
    if inner.capture_paused || collab::wake::enabled(shared) {
        return Err("Resume capture and turn off wake word before using hold to talk".into());
    }
    Ok(())
}

pub(super) fn arm(app: &AppHandle, generation: u32) -> Result<(), String> {
    let state = app.state::<Widget>();
    state.lock().ptt_owner(generation)?;
    let keys = app
        .try_state::<GlobalShortcut<tauri::Wry>>()
        .ok_or("Global shortcuts are unavailable on this desktop")?;
    // Never call the plugin under the window or widget mutex: the callback can
    // be waiting for either lock.
    if !keys.is_registered(KEY) {
        keys.on_shortcut(KEY, |app, _, event| {
            edge(app, event.state == ShortcutState::Pressed)
        })
        .map_err(|error| format!("Could not register hold to talk: {error}"))?;
    }
    let shared = app.state::<Shared>();
    let result = (|| {
        let mut inner = shared.lock();
        let mut widget = state.lock();
        let root = widget.ptt_owner(generation)?;
        if widget.view.ptt_armed {
            return Ok(());
        }
        available(&shared, &inner, root)?;
        if inner
            .sessions
            .tabs()
            .iter()
            .any(|tab| tab.model.voice.prevents_restart())
            || inner
                .collab_chats
                .get(root)
                .is_some_and(|chat| chat.voice.retains_tab())
        {
            return Err("Stop voice mode before using hold to talk".into());
        }
        // Warm the chat without starting a microphone or sending a turn.
        collab::route_locked(&shared, &mut inner, root, collab::Request::Peek, None)?;
        widget.publish_ptt(true, false, None);
        Ok(())
    })();
    if result.is_err() {
        unregister(app);
    }
    shared.poke();
    result
}

pub(super) fn unregister(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if handle.state::<Widget>().lock().view.ptt_armed {
            return;
        }
        if let Some(keys) = handle.try_state::<GlobalShortcut<tauri::Wry>>()
            && keys.is_registered(KEY)
        {
            let _ = keys.unregister(KEY);
        }
    });
}

fn press(
    shared: &Shared,
    inner: &mut Inner,
    widget: &Companion,
    generation: u32,
) -> Result<(), String> {
    let root = widget.ptt_owner(generation)?;
    available(shared, inner, root)?;
    let (chat, tabs) = collab::active_chat(inner, root)?;
    if chat.pending.is_some()
        || tabs.iter().any(|tab| {
            !chat.matches(tab) && tab.id != chat.tab && tab.model.voice.prevents_restart()
        })
    {
        return Err("Wait for the other chat or microphone to finish first".into());
    }
    let tab = tabs
        .iter_mut()
        .find(|tab| chat.matches(tab) || (chat.tab == tab.id && tab.opening_session()))
        .ok_or("Re-enable hold to talk to reconnect the Companion chat")?;
    chat.tab = tab.id;
    chat.voice.speak_replies = widget.view.speak_replies;
    chat.voice.press(tab, generation)
}

fn release(inner: &mut Inner, root: &str, generation: u32, disarm: bool) -> Result<(), String> {
    // Release is not new work: never gate it on permissions, engine readiness,
    // foreground project, or a successful live_start response.
    if let Some(chat) = inner.collab_chats.get_mut(root) {
        let tab = inner
            .sessions
            .project_mut(root)
            .and_then(|tabs| tabs.iter_mut().find(|tab| chat.tab == tab.id));
        return chat.voice.release(tab, generation, disarm);
    }
    Ok(())
}

fn edge(app: &AppHandle, pressed: bool) {
    let shared = app.state::<Shared>();
    let state = app.state::<Widget>();
    let mut inner = shared.lock();
    let mut widget = state.lock();
    let Some(generation) = widget.view.generation else {
        return;
    };
    if !widget.view.ptt_armed || widget.view.ptt_held == pressed {
        return;
    }
    let result = if pressed {
        press(&shared, &mut inner, &widget, generation)
    } else {
        widget
            .owner(generation)
            .and_then(|root| release(&mut inner, root, generation, false))
    };
    widget.publish_ptt(true, pressed && result.is_ok(), result.err());
    drop(widget);
    drop(inner);
    shared.poke();
}

pub(super) fn disarm(app: &AppHandle, expected: Option<u32>) -> Result<(), String> {
    let Some(state) = app.try_state::<Widget>() else {
        return Ok(());
    };
    let shared = app.state::<Shared>();
    let mut inner = shared.lock();
    let mut widget = state.lock();
    if let Some(generation) = expected {
        widget.owner(generation)?;
    }
    if !widget.view.ptt_armed {
        return Ok(());
    }
    if let Some(generation) = widget.view.generation {
        release(&mut inner, widget.owner(generation)?, generation, true)?;
    }
    widget.publish_ptt(false, false, None);
    drop(widget);
    drop(inner);
    shared.poke();
    unregister(app);
    Ok(())
}

/// Bound capture even when the desktop loses key-up (sleep, keyboard removal).
/// Reuse the privacy tick rather than polling a device or adding a timer.
pub(super) fn check_deadline(app: &AppHandle, state: &Widget, paused: bool) {
    let widget = state.lock();
    if widget.view.ptt_armed
        && (paused
            || widget
                .ptt_since
                .is_some_and(|start| start.elapsed() >= MAX_HOLD))
    {
        let generation = widget.view.generation;
        drop(widget);
        let _ = disarm(app, generation);
    }
}
