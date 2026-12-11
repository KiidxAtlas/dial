//! Desktop's opt-in for local wake-word standby. Capture and recognition stay in `dial rpc`.

use super::{
    Inner, Request, Shared, home_of, is_active, load_prefs, route_locked, save_prefs, web,
};
use tauri::{AppHandle, Manager, State, Webview};

#[cfg(test)]
mod tests;

pub(super) fn attach_names(
    command: &mut crate::engine::Command,
    model: &crate::model::Model,
    catalog: &super::chats::Catalog,
) {
    if model.live_wake_chats_supported
        && let crate::engine::Command::LiveStart {
            wake_word: true,
            wake_chats,
            ..
        } = command
    {
        *wake_chats = catalog.wake_chats();
    }
}

pub(super) fn refresh_names(
    chats: &super::chats::Chats,
    tabs: &crate::tabs::Tabs,
) -> Result<(), String> {
    if let Some(engine) = tabs
        .iter()
        .find(|tab| {
            chats.matches(tab) && tab.model.live_wake_chats_supported && tab.model.voice.wake_word
        })
        .and_then(|tab| tab.engine.as_ref())
    {
        engine.rpc(
            "live_identity",
            serde_json::json!({"wake_chats":chats.catalog().wake_chats()}),
        )?;
    }
    Ok(())
}

pub(in crate::app) struct Destination {
    catalog: super::chats::Catalog,
    tab: u64,
    session: String,
    capture_generation: u64,
    id: String,
    text: String,
}

pub(in crate::app) fn destination(
    chats: &super::chats::Chats,
    tab: &crate::tabs::Tab,
    update: &crate::engine::Update,
) -> Option<Destination> {
    use crate::engine::Update;
    let Update::Message(dial_client::Message::Event(event)) = update else {
        return None;
    };
    let session = tab.session()?;
    if event.kind != "live_wake"
        || event.session_id() != Some(session)
        || !tab.model.live_wake_chats_supported
        || !tab.model.voice.wake_standby()
        || !chats.matches(tab)
    {
        return None;
    }
    let id = event.body["chat_id"].as_str()?;
    let title = event.body["chat_title"].as_str()?;
    let text = event.body["text"].as_str()?;
    chats
        .catalog()
        .wake_destination(id, title)
        .then(|| Destination {
            catalog: chats.catalog().clone(),
            tab: tab.id,
            session: session.into(),
            capture_generation: tab.model.voice.capture_generation(),
            id: id.into(),
            text: text.into(),
        })
}

impl Destination {
    fn source<'a>(&self, inner: &'a Inner, root: &str) -> Option<&'a crate::tabs::Tab> {
        let chats = inner.collab_chats.get(root)?;
        if inner.sessions.root() != Some(root) || chats.catalog() != &self.catalog {
            return None;
        }
        inner.sessions.tabs().iter().find(|tab| {
            tab.id == self.tab && tab.session() == Some(self.session.as_str()) && chats.matches(tab)
        })
    }
}

/// Keep the current selection until its engine confirms microphone release. If the user
/// changes projects/chats or resumes capture while the stop is in flight, discard the wake.
pub(in crate::app) fn begin_handoff(
    app: &AppHandle,
    shared: &Shared,
    inner: &mut Inner,
    root: &str,
    wake: Destination,
) -> Result<(), String> {
    if !enabled(shared)
        || !wake.source(inner, root).is_some_and(|tab| {
            tab.model.voice.wake_standby()
                && tab.model.voice.capture_generation() == wake.capture_generation
        })
    {
        return Ok(());
    }
    let generation = web::generation(app, root);
    let Some(reply) = yield_capture_locked(inner, root)? else {
        return Ok(());
    };
    let stop_generation = wake.capture_generation.wrapping_add(1);
    if let Some(chats) = inner.collab_chats.get_mut(root) {
        chats.wake_handoff = Some(stop_generation);
    }
    let (app, root) = (app.clone(), root.to_owned());
    tauri::async_runtime::spawn(async move {
        let stopped = super::super::rpc_reply(reply, Some(std::time::Duration::from_secs(5))).await;
        let shared = app.state::<Shared>();
        let result = (|| {
            let mut inner = shared.lock();
            // Keep a widget's background tab alive until the reply has been checked, even
            // if the normal model reducer has already consumed the stop acknowledgement.
            if let Some(source) = inner
                .collab_chats
                .get_mut(&root)
                .and_then(|chats| chats.by_id_mut(wake.catalog.selected_id()))
                && source.wake_handoff == Some(stop_generation)
            {
                source.wake_handoff = None;
            }
            if !enabled(&shared)
                || generation != web::generation(&app, &root)
                || !wake.source(&inner, &root).is_some_and(|tab| {
                    !tab.model.voice.active()
                        && tab.model.voice.capture_generation() == stop_generation
                })
                || inner
                    .sessions
                    .tabs()
                    .iter()
                    .any(|tab| tab.id != wake.tab && tab.model.voice.prevents_restart())
            {
                return Ok(());
            }
            confirm_release(stopped)?;
            inner.sessions.allow_work()?;
            super::change_chat_locked(
                &app,
                &shared,
                &mut inner,
                &root,
                false,
                wake.catalog.selected_id(),
                super::chats::Action::Select,
                Some(&wake.id),
                None,
                false,
            )?;
            let sent = if wake.text.is_empty() {
                Ok(())
            } else {
                let prompt = crate::engine::Command::Send {
                    text: wake.text,
                    images: vec![],
                    inline_images: vec![],
                    media: vec![],
                    type_context: None,
                    client_context: None,
                    identity_context: None,
                };
                let browser = app.state::<crate::browser::Browser>().current();
                route_locked(
                    &shared,
                    &mut inner,
                    &root,
                    Request::Send(Box::new(prompt)),
                    Some((browser, &app.state::<super::Store>())),
                )
            };
            let armed = arm_locked(&shared, &mut inner, &root);
            sent.and(armed)
        })();
        if let Err(error) = result {
            super::super::toast(&app, &error);
        }
        shared.poke();
    });
    Ok(())
}

fn confirm_release(result: Result<serde_json::Value, String>) -> Result<(), String> {
    let result = result?;
    if result["live"] == false && result["stopped"] == true && result["capture_released"] == true {
        Ok(())
    } else {
        Err("Dial did not confirm that the previous Companion microphone stopped".into())
    }
}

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
