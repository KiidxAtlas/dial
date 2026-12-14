//! Desktop's opt-in for local wake-word standby. Capture and recognition stay in `dial rpc`.

use super::{Inner, Request, Shared, home_of, load_prefs, route_locked, save_prefs, web};
use crate::engine::{Command, WakeChat};
use crate::identities::Store;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager, State, Webview};

#[cfg(test)]
mod tests;

// Keep the wire ID within 64 bytes without tying a pending request to list order.
fn identity_route(id: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(id));
    format!("identity:{digest:.32}")
}

fn names(catalog: &super::chats::Catalog, store: Option<&Store>) -> Vec<WakeChat> {
    let mut names = catalog.wake_chats();
    names.push(WakeChat {
        id: "dial".into(),
        title: "Dial".into(),
        current: false,
        route: Some("dial"),
    });
    if let Some(store) = store
        && let Ok(rows) = store.list()
    {
        names.extend(rows.into_iter().map(|row| WakeChat {
            id: identity_route(&row.id),
            title: row.address_name.unwrap_or(row.name),
            current: false,
            route: Some("identity"),
        }));
    }
    names
}

pub(super) fn attach_names(
    command: &mut Command,
    catalog: &super::chats::Catalog,
    store: Option<&Store>,
) {
    if let Command::LiveStart {
        wake_word: true,
        wake_chats,
        ..
    } = command
    {
        *wake_chats = names(catalog, store);
    }
}

pub(in crate::app) fn watch_identities(app: &AppHandle) {
    use tauri::Listener;
    let handle = app.clone();
    app.listen(crate::identities::CHANGED, move |_| {
        // Identity edits can originate in a host call holding the window lock.
        let app = handle.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let shared = app.state::<Shared>();
            let inner = shared.lock();
            if let Some(root) = inner.sessions.root()
                && let Some(chats) = inner.collab_chats.get(root)
                && let Err(error) =
                    refresh_names(chats, inner.sessions.tabs(), &app.state::<Store>())
            {
                drop(inner);
                super::super::toast(&app, &error);
            }
        });
    });
}

pub(super) fn refresh_names(
    chats: &super::chats::Chats,
    tabs: &crate::tabs::Tabs,
    store: &Store,
) -> Result<(), String> {
    if let Some(engine) = tabs
        .iter()
        .find(|tab| {
            chats.matches(tab) && tab.model.live_wake_routes_supported && tab.model.voice.wake_word
        })
        .and_then(|tab| tab.engine.as_ref())
    {
        engine.rpc(
            "live_identity",
            serde_json::json!({"wake_chats":names(chats.catalog(), Some(store))}),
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
    title: String,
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
        || !tab.model.live_wake_routes_supported
        || !tab.model.voice.wake_word
        || !tab.model.voice.listening
        || event.body["active"] != false
        || !chats.matches(tab)
    {
        return None;
    }
    let id = event.body["chat_id"].as_str()?;
    let title = event.body["chat_title"].as_str()?;
    let text = event.body["text"].as_str()?;
    (chats.catalog().wake_destination(id, title)
        || (!text.trim().is_empty() && (id == "dial" || id.starts_with("identity:"))))
    .then(|| Destination {
        title: title.into(),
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

fn selected_prompt(
    store: &Store,
    root: &str,
    inner: &Inner,
    id: &str,
    title: &str,
    text: String,
) -> Result<Command, String> {
    let tab = inner.sessions.tabs().active();
    let identity = if id == "dial" && title == "Dial" {
        if super::is_active(inner) || !tab.model.identity_context_supported {
            None
        } else {
            super::super::session_identity(store, Some(root), tab.session(), None)
                .and_then(|selected| store.build_rpc_context(&selected))
        }
    } else {
        if !tab.model.identity_context_supported {
            return Err("This chat does not support Identities".into());
        }
        Some(
            store
                .addressed_identity(title, true)
                .filter(|identity| identity_route(&identity.id) == id)
                .ok_or("The addressed Identity changed or is ambiguous. Please try again.")?,
        )
    };
    let mut command = super::text_command(text);
    if let Command::Send {
        identity_context, ..
    } = &mut command
    {
        *identity_context = identity;
    }
    Ok(command)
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
    // Resolve the selected session and submit under the same lock. The standby
    // recorder stays put and never gets a second copy of the request.
    if wake.id == "dial" || wake.id.starts_with("identity:") {
        inner.sessions.allow_work()?;
        let store = app.state::<Store>();
        let mut command = selected_prompt(&store, root, inner, &wake.id, &wake.title, wake.text)?;
        let tab = inner.sessions.tabs().active();
        if tab.model.client_context_supported
            && let Command::Send { client_context, .. } = &mut command
        {
            *client_context = super::super::build_client_context(
                true,
                inner.last_ui_focus.clone(),
                app.state::<crate::browser::Browser>().current(),
            );
        }
        let reported =
            super::prepare_active_commands(inner, &store, std::slice::from_mut(&mut command), true);
        let reply = inner
            .sessions
            .tabs_mut()
            .active_mut()
            .submit_prompt(command)?;
        super::mark_active_delivered(inner, &reported);
        let tab = inner.sessions.tabs().active();
        let title = if wake.id == "dial" {
            tab.model.title()
        } else {
            wake.title
        };
        inner.island.accept(tab, title);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(error) = super::super::rpc_reply(reply, None).await {
                super::super::toast(&app, &error);
            }
        });
        return Ok(());
    }
    let generation = web::generation(app, root);
    let Some((handoff, reply)) = yield_to_chat_locked(inner, root)? else {
        return Ok(());
    };
    let stop_generation = handoff.generation;
    let (app, root) = (app.clone(), root.to_owned());
    tauri::async_runtime::spawn(async move {
        let stopped = super::super::rpc_reply(reply, Some(std::time::Duration::from_secs(5))).await;
        let shared = app.state::<Shared>();
        let result = (|| {
            let mut inner = shared.lock();
            if !handoff.finish(&mut inner, &root) {
                return Ok(());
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
                let prompt = super::text_command(wake.text);
                let browser = app.state::<crate::browser::Browser>().current();
                let result = route_locked(
                    &shared,
                    &mut inner,
                    &root,
                    Request::Send(Box::new(prompt)),
                    Some((browser, &app.state::<super::Store>())),
                );
                if result.is_ok() {
                    super::island::accept_chat(&mut inner, &root);
                }
                result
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

pub(in crate::app) fn confirm_release(
    result: Result<serde_json::Value, String>,
) -> Result<(), String> {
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

/// Arm once on opt-in, project open or Companion navigation. Leave an already-open
/// wake session (including a deliberately paused one) alone.
pub(in crate::app) fn arm_locked(
    shared: &Shared,
    inner: &mut Inner,
    root: &str,
) -> Result<(), String> {
    let prefs = load_prefs(home_of(shared));
    inner.wake_enabled = prefs.wake_word;
    if !prefs.wake_word || super::super::privacy::allow_capture(shared).is_err() {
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
    if chat.wake_handoff.is_some() {
        return Ok(());
    }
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

/// Cancel deferred starts too, including parked Companion chats. The caller stops every
/// tab directly and waits for the engine replies rather than relying on the selected chat.
pub(in crate::app) fn clear_requests(inner: &mut Inner) {
    for chat in inner
        .collab_chats
        .values_mut()
        .flat_map(|chats| chats.iter_mut())
    {
        chat.voice.stop_listening(None);
        chat.voice.wake_word = false;
        chat.wake_handoff = None;
    }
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
fn yield_capture_locked(
    inner: &mut Inner,
    root: &str,
) -> Result<Option<crate::engine::RpcReply>, String> {
    stop_locked(inner, root, true)
}

/// Keep the Companion engine alive until the foreground chat receives its stop reply.
pub(in crate::app) struct VoiceYield {
    chat: String,
    generation: u64,
}

pub(in crate::app) fn yield_to_chat_locked(
    inner: &mut Inner,
    root: &str,
) -> Result<Option<(VoiceYield, crate::engine::RpcReply)>, String> {
    let Some(chats) = inner.collab_chats.get(root) else {
        return Ok(None);
    };
    if chats.wake_handoff.is_some() {
        return Err("Wait for the Companion microphone to stop".into());
    }
    let Some(tab) = inner
        .sessions
        .tabs()
        .iter()
        .find(|tab| chats.matches(tab) || tab.id == chats.tab)
    else {
        // Cancel pending standby even if it has no capture to release yet.
        yield_capture_locked(inner, root)?;
        return Ok(None);
    };
    let (tab, generation) = (tab.id, tab.model.voice.capture_generation().wrapping_add(1));
    let Some(reply) = yield_capture_locked(inner, root)? else {
        return Ok(None);
    };
    let chats = inner
        .collab_chats
        .get_mut(root)
        .expect("wake recorder owner");
    chats.tab = tab;
    chats.wake_handoff = Some(generation);
    Ok(Some((
        VoiceYield {
            chat: chats.selected_id().into(),
            generation,
        },
        reply,
    )))
}

impl VoiceYield {
    pub(in crate::app) fn finish(self, inner: &mut Inner, root: &str) -> bool {
        let Some(chats) = inner.collab_chats.get_mut(root) else {
            return false;
        };
        let selected = chats.selected_id() == self.chat;
        let Some(chat) = chats.by_id_mut(&self.chat) else {
            return false;
        };
        if chat.wake_handoff != Some(self.generation) {
            return false;
        }
        chat.wake_handoff = None;
        selected && inner.sessions.root() == Some(root)
    }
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
    webview: Webview,
    shared: State<'_, Shared>,
    enabled: bool,
) -> Result<bool, String> {
    crate::app::main_only(&webview, "change Companion's wake word setting")?;
    let mut inner = shared.lock();
    if enabled {
        super::super::privacy::allow_capture(&shared)?;
    }
    let changed = set(home_of(&shared), enabled)?;
    if changed {
        if enabled {
            if let Some(root) = inner.sessions.root().map(str::to_owned)
                && let Err(error) = arm_locked(&shared, &mut inner, &root)
            {
                set(home_of(&shared), false)?;
                inner.wake_enabled = false;
                return Err(error);
            }
        } else {
            let roots = inner.collab_chats.keys().cloned().collect::<Vec<_>>();
            for root in roots {
                disarm_locked(&mut inner, &root);
            }
        }
    }
    inner.wake_enabled = enabled;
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
