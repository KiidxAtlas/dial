//! Desktop's opt-in for local wake-word standby. Capture and recognition stay in `dial rpc`.

use super::{
    Inner, Request, Shared, home_of, is_active, load_prefs, route_locked, save_prefs, web,
};
use tauri::{AppHandle, State, Webview};

#[cfg(test)]
mod tests;

pub(in crate::app) fn enabled(shared: &Shared) -> bool {
    load_prefs(home_of(shared)).wake_word
}

/// Arm once when a Companion surface opens or switches chats. An already-open wake session
/// (including a deliberately paused one) is left alone.
pub(in crate::app) fn arm_locked(
    shared: &Shared,
    inner: &mut Inner,
    root: &str,
) -> Result<(), String> {
    let prefs = load_prefs(home_of(shared));
    if !prefs.wake_word {
        return Ok(());
    }
    if inner.sessions.root() != Some(root) {
        return Err("The project changed".into());
    }
    inner.sessions.allow_work()?;
    let Inner {
        collab_chats,
        sessions,
        ..
    } = inner;
    let chat = collab_chats
        .entry(root.into())
        .or_insert_with(|| super::chats::Chats::load(home_of(shared), root));
    if let Some(tab) = sessions
        .tabs_mut()
        .iter_mut()
        .find(|tab| chat.matches(tab) || tab.id == chat.tab)
    {
        if tab.model.voice.wake_word || (chat.voice.wake_word && chat.voice.retains_tab()) {
            return Ok(());
        }
        // If an ungated call is open, do not carry on transcribing in that mode after opting in.
        // A paused mic stays off; an open one waits for the stop ACK before starting locally.
        let paused = tab.model.voice.phase == crate::voice::Phase::Paused;
        if tab.model.voice.active() {
            chat.voice.stop_listening(Some(tab));
            for command in tab.model.voice.stop_listening() {
                tab.enqueue(command)?;
            }
        }
        if !paused {
            chat.voice.wake_word = true;
            chat.voice.speak_replies = prefs.speak_replies;
            chat.voice.request();
        }
        return Ok(());
    }
    route_locked(
        shared,
        inner,
        root,
        Request::Voice(prefs.speak_replies),
        None,
    )
}

/// Stop both pending and running wake standby without interrupting playback or turns.
pub(in crate::app) fn disarm_locked(inner: &mut Inner, root: &str) {
    let _ = yield_capture_locked(inner, root);
}

/// A new project's listener has no echo reference for the previous project's playback.
pub(in crate::app) fn leave_locked(inner: &mut Inner, root: &str) {
    let _ = stop_locked(inner, root, false);
}

/// When starting another microphone, await this stop acknowledgement before opening it.
pub(in crate::app) fn yield_capture_locked(
    inner: &mut Inner,
    root: &str,
) -> Result<Option<crate::engine::RpcReply>, String> {
    stop_locked(inner, root, true)
}

fn stop_locked(
    inner: &mut Inner,
    root: &str,
    keep_playback: bool,
) -> Result<Option<crate::engine::RpcReply>, String> {
    let Inner {
        collab_chats,
        sessions,
        ..
    } = inner;
    let Some(chat) = collab_chats.get_mut(root) else {
        return Ok(None);
    };
    let tab = sessions.project_mut(root).and_then(|tabs| {
        tabs.iter_mut()
            .find(|tab| chat.matches(tab) || tab.id == chat.tab)
    });
    if chat.voice.wake_word {
        chat.voice.stop_listening(None);
        chat.voice.wake_word = false;
    }
    let Some(tab) = tab else {
        return Ok(None);
    };
    let Some(engine) = &tab.engine else {
        return Ok(None);
    };
    if !tab.model.voice.wake_word {
        return if !keep_playback && tab.model.voice.playback_pending() {
            engine
                .submit(crate::engine::Command::LiveSpeak(None))
                .map(Some)
        } else {
            Ok(None)
        };
    }
    let stop = if keep_playback {
        tab.model.voice.stop_listening()
    } else {
        tab.model.voice.stop()
    };
    stop.into_iter()
        .next()
        .map(|command| engine.submit(command))
        .transpose()
}

#[tauri::command]
pub(in crate::app) fn companion_wake_word(
    webview: Webview,
    shared: State<'_, Shared>,
) -> Result<bool, String> {
    crate::app::main_only(&webview, "read Companion's wake word setting")?;
    Ok(enabled(&shared))
}

#[tauri::command]
pub(in crate::app) fn set_companion_wake_word(
    app: AppHandle,
    webview: Webview,
    shared: State<'_, Shared>,
    enabled: bool,
) -> Result<bool, String> {
    crate::app::main_only(&webview, "change Companion's wake word setting")?;
    let mut inner = shared.lock();
    let changed = set(home_of(&shared), enabled)?;
    if changed {
        if enabled {
            if let Some(root) = inner.sessions.root().map(str::to_owned)
                && (is_active(&inner) || web::active(&app, &root))
                && let Err(error) = arm_locked(&shared, &mut inner, &root)
            {
                inner.sessions.tabs_mut().active_mut().model.toast = Some(error);
            }
        } else {
            let roots = inner.collab_chats.keys().cloned().collect::<Vec<_>>();
            for root in roots {
                disarm_locked(&mut inner, &root);
            }
        }
    }
    drop(inner);
    shared.poke();
    Ok(enabled)
}

fn set(home: Option<&std::path::Path>, enabled: bool) -> Result<bool, String> {
    let mut prefs = load_prefs(home);
    if prefs.wake_word == enabled {
        return Ok(false);
    }
    prefs.wake_word = enabled;
    save_prefs(home, prefs)?;
    Ok(true)
}
