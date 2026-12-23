//! Companion chat state shared by every companion surface (native macOS panel and portable widget):
//! voice mode, the model picker and the live turn status. No AppKit or webview code lives here.

use super::{Command, Inner, Shared, Tab};
use crate::{
    model::{Connection, Model, ModelOption},
    voice::Phase,
};
use serde::Serialize;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::app) struct Menu {
    pub choices: Vec<ModelOption>,
    /// `(provider, model_id)` in force for the Companion chat, once it has started.
    pub current: Option<(String, String)>,
}

/// The Companion chat's models; before that chat has started, the project window's list.
pub(super) fn model_menu(shared: &Shared, root: &str) -> Result<Menu, String> {
    let mut inner = shared.lock();
    if inner.sessions.root() != Some(root) {
        return Err("The project changed".into());
    }
    let Inner {
        sessions,
        collab_chats,
        ..
    } = &mut *inner;
    let tabs = sessions.tabs_mut();
    let chat = collab_chats.get(root);
    let collab = chat.and_then(|chat| tabs.iter_mut().find(|tab| chat.matches(tab)));
    let current = collab.as_ref().and_then(|tab| {
        let current = tab.model.current_model.as_ref()?;
        Some((current.provider.clone(), current.model_id.clone()))
    });
    let choices = match collab {
        Some(tab) if !tab.model.models.is_empty() => tab.model.models.to_vec(),
        _ => tabs.active().model.models.to_vec(),
    };
    Ok(Menu { choices, current })
}

/// How long the widget trusts a pick the chat has not reported yet (a failed switch reverts).
const PICK_CONFIRM_SECONDS: u64 = 20;

/// A model picked in the companion, applied to the Companion chat once its session is open.
#[derive(Default)]
pub(super) struct ModelPick {
    pending: Option<(String, String)>,
    /// The latest pick and its label, shown at once and until the chat reports that model.
    chosen: Option<Chosen>,
    shown: Option<Option<String>>,
}

struct Chosen {
    provider: String,
    model_id: String,
    label: String,
    until: u64,
}

/// The label a model list gives `provider/model_id`, or a readable name for the ID.
pub(super) fn model_label(tabs: &crate::tabs::Tabs, provider: &str, model_id: &str) -> String {
    tabs.iter()
        .find_map(|tab| {
            tab.model
                .models
                .iter()
                .find(|m| m.provider == provider && m.model_id == model_id)
                .map(|m| m.label.clone())
        })
        .unwrap_or_else(|| crate::model::display_model_name(model_id))
}

impl ModelPick {
    /// Keep the chat's tab until the pick is applied and the chat has reported it.
    pub fn retains_tab(&self) -> bool {
        self.pending.is_some() || self.chosen.is_some()
    }

    pub fn request(&mut self, provider: String, model_id: String, label: String) {
        self.remember(&provider, &model_id, label);
        self.pending = Some((provider, model_id));
    }

    fn remember(&mut self, provider: &str, model_id: &str, label: String) {
        self.chosen = Some(Chosen {
            provider: provider.to_owned(),
            model_id: model_id.to_owned(),
            label,
            until: super::now() + PICK_CONFIRM_SECONDS,
        });
    }

    /// Forget what the surface shows so the next observation republishes it.
    pub fn reshow(&mut self) {
        self.shown = None;
    }

    pub fn choose(
        &mut self,
        tab: &mut Tab,
        provider: String,
        model_id: String,
        label: String,
    ) -> Result<(), String> {
        match tab.session().map(str::to_owned) {
            Some(session) if !tab.opening_session() => {
                apply(tab, session, provider.clone(), model_id.clone())?;
                self.remember(&provider, &model_id, label);
                Ok(())
            }
            _ => {
                self.request(provider, model_id, label);
                Ok(())
            }
        }
    }

    /// Applies a deferred pick when the chat is ready; returns the chip label when it changed.
    pub fn observe(&mut self, tab: Option<&mut Tab>, ready: bool) -> Option<Option<String>> {
        let current = match tab {
            Some(tab) => {
                if ready
                    && let Some(session) = tab.session().map(str::to_owned)
                    && let Some((provider, model_id)) = self.pending.take()
                    && let Err(error) = apply(tab, session, provider, model_id)
                {
                    tab.model.toast = Some(format!("Companion could not switch models: {error}"));
                    self.chosen = None;
                }
                Some(tab.model.current_model.as_ref().map(|current| {
                    let label = tab
                        .model
                        .models
                        .iter()
                        .find(|m| m.provider == current.provider && m.model_id == current.model_id)
                        .map_or_else(
                            || crate::model::display_model_name(&current.model_id),
                            |m| m.label.clone(),
                        );
                    (current.provider.clone(), current.model_id.clone(), label)
                }))
            }
            None => None,
        };
        if let Some(chosen) = &self.chosen {
            let reported =
                current
                    .as_ref()
                    .and_then(Option::as_ref)
                    .is_some_and(|(provider, model_id, _)| {
                        *provider == chosen.provider && *model_id == chosen.model_id
                    });
            let waiting = self.pending.is_some();
            if reported || (!waiting && super::now() >= chosen.until) {
                self.chosen = None;
            }
        }
        let label = match (&self.chosen, current) {
            (Some(chosen), _) => Some(chosen.label.clone()),
            (None, Some(current)) => current.map(|(_, _, label)| label),
            // No chat tab: keep what the surface shows.
            (None, None) => return None,
        };
        if self.shown.as_ref() == Some(&label) {
            return None;
        }
        self.shown = Some(label.clone());
        Some(label)
    }
}

fn apply(
    tab: &mut Tab,
    session_id: String,
    provider: String,
    model_id: String,
) -> Result<(), String> {
    let command = Command::SetModel {
        session_id,
        provider,
        model_id,
        inventory: false,
    };
    let (next, receipt) = tab.select_model_setting(command)?;
    drop(receipt); // Companion reports failures through the tab, not the awaited bridge.
    if let Some(command) = next {
        tab.dispatch_model_edit(command)?;
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Voice {
    requested: bool,
    owns_voice: bool,
    /// Widget generation owning a pending or running push-to-talk session.
    ptt: Option<u32>,
    pub(super) speak_replies: bool,
    pub(super) wake_word: bool,
    shown: Option<VoiceView>,
    pending_images: Vec<crate::engine::LiveImage>,
}

impl Voice {
    pub(super) fn with_spoken_replies(speak_replies: bool) -> Self {
        Self {
            speak_replies,
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct VoiceView {
    pub label: Option<&'static str>,
    pub problem: Option<String>,
}

impl Voice {
    pub fn retains_tab(&self) -> bool {
        self.requested || self.owns_voice
    }

    /// A frame can arrive after endpointing, but never while we only have a startup request.
    pub(super) fn accepts_image(&self, model: &Model, id: u64) -> bool {
        self.owns_voice && !self.requested && model.voice.accepts_image(id)
    }

    pub fn set_images(
        &mut self,
        tab: &Tab,
        images: Vec<crate::engine::LiveImage>,
    ) -> Result<(), String> {
        if self.requested {
            self.pending_images = images;
        } else if self.owns_voice {
            super::super::stage_voice_images(tab, images)?;
        }
        Ok(())
    }

    pub(super) fn press(&mut self, tab: &mut Tab, generation: u32) -> Result<(), String> {
        if self.ptt == Some(generation) && self.owns_voice && tab.model.voice.push_to_talk {
            return tab.enqueue(Command::LiveMicrophone(true));
        }
        if self.retains_tab() || tab.model.voice.prevents_restart() {
            return Err("Stop voice mode before using hold to talk".into());
        }
        self.wake_word = false;
        self.ptt = Some(generation);
        self.requested = true;
        Ok(())
    }

    pub(super) fn release(
        &mut self,
        tab: Option<&mut Tab>,
        generation: u32,
        disarm: bool,
    ) -> Result<(), String> {
        if self.ptt != Some(generation) {
            return Ok(());
        }
        // A release before the engine is ready must withdraw the request. Once
        // live_start is queued, close in FIFO order even before the start ACK.
        let tab = tab.filter(|tab| tab.model.voice.push_to_talk);
        if disarm || self.requested || tab.is_none() {
            self.stop_listening(tab);
        } else if let Some(tab) = tab {
            tab.enqueue(Command::LiveMicrophone(false))?;
        }
        Ok(())
    }

    pub fn toggle(&mut self, tab: &mut Tab) -> Result<(), String> {
        if self.requested || self.owns_voice {
            self.stop_inner(Some(tab), true);
            return Ok(());
        }
        if tab.model.voice.active() {
            return Err("Stop voice mode in the Companion chat first".into());
        }
        if tab.model.voice.prevents_restart() {
            return Err("Wait for voice mode to stop first".into());
        }
        self.requested = true;
        Ok(())
    }

    pub fn request(&mut self) {
        self.ptt = None;
        self.requested = true;
    }

    pub fn stop(&mut self, tab: Option<&mut Tab>) {
        self.stop_inner(tab, false);
    }

    pub(super) fn stop_listening(&mut self, tab: Option<&mut Tab>) {
        self.stop_inner(tab, true);
    }

    fn stop_inner(&mut self, tab: Option<&mut Tab>, keep_playback: bool) {
        self.ptt = None;
        self.requested = false;
        self.pending_images.clear();
        let owned = std::mem::take(&mut self.owns_voice);
        self.shown = None;
        if owned && let Some(tab) = tab {
            let commands = if keep_playback {
                tab.model.voice.stop_listening()
            } else {
                tab.model.voice.stop()
            };
            for command in commands {
                let _ = tab.enqueue(command);
            }
        }
    }

    fn start(
        &mut self,
        tab: &mut Tab,
        prepare: &mut dyn FnMut(&mut Command, &Tab),
    ) -> Result<(), String> {
        if self.ptt.is_some() && !tab.model.live_mic_control_supported {
            return Err("Update the Dial engine to use hold to talk".into());
        }
        if self.ptt.is_some() && (self.wake_word || tab.model.voice.prevents_restart()) {
            return Err("Stop voice mode before using hold to talk".into());
        }
        if tab.protects_work() || !tab.model.can_send() {
            return Err("Wait for the Companion chat to finish first".into());
        }
        super::super::stage_voice_images(tab, std::mem::take(&mut self.pending_images))?;
        match tab.model.start_companion_voice(self.wake_word)? {
            Some(mut command) => {
                let muted = !self.speak_replies;
                tab.model.voice.mute(muted);
                if let Command::LiveStart { muted: initial, .. } = &mut command {
                    *initial = Some(muted);
                }
                prepare(&mut command, tab);
                match tab.enqueue(command) {
                    Ok(()) => {
                        tab.model.voice.push_to_talk = self.ptt.is_some();
                        self.owns_voice = true;
                        Ok(())
                    }
                    Err(error) => {
                        tab.model.voice.reset();
                        Err(error)
                    }
                }
            }
            None => Err("Wait for voice mode to stop first".into()),
        }
    }

    pub fn observe(
        &mut self,
        mut tab: Option<&mut Tab>,
        ready: bool,
        allow_work: bool,
        prepare: &mut dyn FnMut(&mut Command, &Tab),
    ) -> Option<VoiceView> {
        let mut problem = None;
        if self.requested && allow_work {
            match tab.as_deref_mut() {
                Some(tab)
                    if self.wake_word && tab.model.voice.wake_word && tab.model.voice.active() =>
                {
                    // The main composer opened the same wake session while the request waited.
                    self.requested = false;
                    self.pending_images.clear();
                }
                // A resumed engine can be connected while still applying saved settings.
                // Keep the mic armed until the tab can actually accept the first listen.
                Some(tab)
                    if ready
                        && matches!(tab.model.connection(), Connection::Live { .. })
                        && (tab.protects_work()
                            || !tab.model.can_send()
                            || tab.model.voice.stopping()) => {}
                Some(tab) if ready => {
                    self.requested = false;
                    problem = self.start(tab, prepare).err();
                }
                Some(tab)
                    if matches!(tab.model.connection(), Connection::Starting)
                        || tab.opening_session() => {}
                _ => {
                    self.requested = false;
                    problem = Some("Could not open the Companion chat for voice mode".into());
                }
            }
        }
        let voice = tab.as_ref().map(|tab| &tab.model.voice);
        if self.owns_voice {
            problem = problem.or_else(|| voice.and_then(|voice| voice.problem.clone()));
            self.owns_voice = voice.is_some_and(|voice| voice.active());
            if self.ptt.is_some() && !voice.is_some_and(|voice| voice.push_to_talk) {
                self.owns_voice = false;
            }
        }
        if !self.retains_tab() {
            self.ptt = None;
        }
        let label = if self.requested {
            if self.wake_word {
                Some("Waiting to arm wake word…")
            } else {
                Some("Opening Companion chat")
            }
        } else {
            voice.and_then(|voice| match voice.phase {
                Phase::Off => None,
                _ if voice.mic_pending == Some(crate::voice::MicPending::Recovering) => {
                    Some("Reconnecting microphone…")
                }
                Phase::Waiting => Some("Waiting for microphone…"),
                Phase::Starting => Some("Starting voice mode"),
                Phase::Listening if voice.wake_word => Some(wake_status(voice)),
                Phase::Listening => Some("Microphone listening"),
                Phase::Thinking => Some("Processing voice message"),
                Phase::Speaking => Some("Speaking reply"),
                Phase::Paused => Some("Voice paused"),
            })
        };
        let view = VoiceView { label, problem };
        if self.shown.as_ref() == Some(&view) {
            return None;
        }
        // A start refusal while Off must not be redisplayed on every engine update.
        self.shown = Some(VoiceView {
            label,
            problem: view.problem.clone(),
        });
        Some(view)
    }
}

// Project the engine's wake gate, not ordinary audio activity in the room.
fn wake_status(voice: &crate::voice::Voice) -> &'static str {
    if !voice.listening {
        if voice.problem.is_some() {
            "Microphone unavailable"
        } else {
            "Waiting for microphone…"
        }
    } else if voice.wake_standby() {
        "Wake word standby · say “Hey Dial”"
    } else {
        "Listening for your request…"
    }
}

/// Spoken widget replies share the Companion engine, but never start a live microphone session.
#[derive(Default)]
pub(super) struct Speech {
    pending: std::collections::VecDeque<String>,
    playing: bool,
    request_id: Option<dial_client::RequestId>,
    problem: Option<String>,
}

impl Speech {
    pub fn request(&mut self, text: String) {
        if !text.trim().is_empty() {
            self.pending.push_back(text);
        }
    }

    pub fn retains_tab(&self) -> bool {
        !self.pending.is_empty() || self.playing
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    fn owns_event(&self, body: &serde_json::Value) -> bool {
        self.request_id.is_some_and(|id| {
            // Older engines do not identify explicit playback; accept their untagged events.
            body["speech_request_id"].is_null()
                || body["speech_request_id"].as_u64() == Some(id.get())
        })
    }

    pub fn engine_update(&mut self, update: &crate::engine::Update) {
        use crate::engine::Update;
        use dial_client::Message;
        match update {
            Update::Requested {
                command: Command::LiveSpeak(Some(_)),
                id,
            } if self.playing => {
                self.request_id = Some(*id);
            }
            Update::RequestFailed {
                command: Command::LiveSpeak(Some(_)),
                error,
            } if self.playing => {
                self.playing = false;
                self.request_id = None;
                self.problem = Some(format!("Could not read aloud: {error}"));
            }
            Update::Message(Message::Response {
                id,
                result: Err(error),
                ..
            }) if self.request_id == Some(*id) => {
                self.playing = false;
                self.request_id = None;
                self.problem = Some(format!("Could not read aloud: {error}"));
            }
            Update::Message(Message::Event(event))
                if event.kind == "live_error" && self.owns_event(&event.body) =>
            {
                let error = event.body["message"].as_str().unwrap_or("speech failed");
                self.playing = false;
                self.request_id = None;
                self.problem = Some(format!("Could not read aloud: {error}"));
            }
            Update::Message(Message::Event(event))
                if event.kind == "live_speech"
                    && event.body["speaking"] == false
                    && self.owns_event(&event.body) =>
            {
                self.playing = false;
                // `live_error`, if any, follows the ending event.
            }
            Update::ConnectFailed(_) | Update::Message(Message::Disconnected { .. }) => {
                self.pending.clear();
                self.playing = false;
                self.request_id = None;
            }
            _ => {}
        }
    }

    pub fn stop(&mut self, tab: Option<&mut Tab>) {
        self.pending.clear();
        self.problem = None;
        self.request_id = None;
        if std::mem::take(&mut self.playing)
            && let Some(tab) = tab
        {
            let _ = tab.enqueue(Command::LiveSpeak(None));
        }
    }

    pub fn observe(
        &mut self,
        tab: Option<&mut Tab>,
        ready: bool,
        allow_work: bool,
    ) -> Option<String> {
        let problem = self.problem.take();
        if !allow_work || self.pending.is_empty() || self.playing {
            return problem;
        }
        self.request_id = None;
        match tab {
            Some(tab) if ready => {
                if tab.protects_work()
                    || tab.model.voice.reading
                    || !tab.model.voice.idle_for_notice()
                {
                    return problem;
                }
                let command = tab.model.read_aloud(self.pending.pop_front());
                match command.and_then(|command| tab.enqueue(command)) {
                    Ok(()) => {
                        self.playing = true;
                        problem
                    }
                    Err(error) => Some(error),
                }
            }
            Some(tab)
                if matches!(tab.model.connection(), Connection::Starting)
                    || tab.opening_session() =>
            {
                problem
            }
            _ => {
                self.pending.clear();
                Some("Could not open the Companion chat to speak".into())
            }
        }
    }
}

pub(super) fn stop_voice(shared: &Shared, root: &str) {
    let mut inner = shared.lock();
    let Inner {
        sessions,
        collab_chats,
        ..
    } = &mut *inner;
    if let Some(chat) = collab_chats.get_mut(root) {
        let tab = sessions
            .project_mut(root)
            .and_then(|tabs| tabs.iter_mut().find(|tab| chat.tab == tab.id));
        let mut tab = tab;
        chat.speech.stop(tab.as_deref_mut());
        chat.voice.stop(tab);
    }
    drop(inner);
    shared.poke();
}

/// An approval the Companion chat is waiting on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::app) struct Approval {
    pub id: String,
    pub tool: String,
    pub summary: String,
}

/// What the Companion chat is doing right now, for the companion's live line.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::app) struct Live {
    /// A turn runs (or the chat waits on the user); the primary button becomes Stop.
    pub working: bool,
    /// Audio can be stopped even when no microphone session is active.
    pub reading: bool,
    /// A wake-word microphone can remain armed while typing in the widget.
    pub wake_word: bool,
    pub push_to_talk: bool,
    /// One line: the tool running, "Thinking…", "Writing…".
    pub activity: Option<String>,
    #[serde(skip)]
    pub(super) tool_running: bool,
    /// The answer text streamed so far in this turn.
    pub partial: Option<String>,
    /// The latest recognized utterance while voice mode is active, separate from the reply.
    pub transcript: Option<String>,
    pub speech_preview: Option<String>,
    pub hearing_id: Option<u64>,
    pub utterance_images: bool,
    pub accepted_voice_images: Vec<String>,
    pub approval: Option<Approval>,
    /// The open question; answerable from the companion when it is a single question.
    pub question: Option<Question>,
    /// The latest image artifact produced during this turn.
    pub image: Option<String>,
}

/// A question the Companion chat asked, as the companion shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::app) struct Question {
    pub id: String,
    pub text: String,
    /// Up to four suggested answers; the user can also reply in their own words.
    pub options: Vec<String>,
    /// One question, answerable from the companion. Otherwise it is answered in the Companion chat.
    pub answerable: bool,
}

const MAX_OPTIONS: usize = 4;

/// Companion's own work as the companion and Companion chat show it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MindView {
    /// Research running (first) and queued.
    pub tasks: Vec<dial_desktop_companion::mind::Task>,
    /// Real Dial sessions Companion spun up or is tracking.
    pub delegations: Vec<dial_desktop_companion::mind::Delegation>,
    /// Latest delegation follow-up delivered to this project's Companion chat.
    pub delegation_notice: Option<String>,
    /// Shared goals, decisions, and notes.
    pub notes: Vec<dial_desktop_companion::mind::SavedNote>,
    pub leads: Vec<dial_desktop_companion::mind::SavedLead>,
    /// Things that change the project or the world, waiting for the user's OK.
    pub proposals: Vec<dial_desktop_companion::mind::SavedProposal>,
    /// Recent read-only reports to review without another model turn.
    pub findings: Vec<dial_desktop_companion::mind::Finding>,
    pub episodes: Vec<(u64, String)>,
    pub check_in_at: Option<u64>,
    /// Held by the user: no research starts on its own.
    pub held: bool,
    pub steps_left: u32,
}

const PARTIAL_LIMIT: usize = 4000;

pub(super) fn one_line(text: &str, max: usize) -> String {
    let plain = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = plain.chars();
    let head: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// Keep the end of a long streamed answer, cut at a character boundary.
fn tail(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_owned();
    }
    let skip = count - max;
    format!("…{}", text.chars().skip(skip).collect::<String>())
}

/// The one answerable item of an `ask` request: its id, unless there are several questions.
pub(super) fn single_item(request: &serde_json::Value) -> Option<&str> {
    match request["questions"].as_array()?.as_slice() {
        [item] if !item["multi"].as_bool().unwrap_or_default() => item["id"].as_str(),
        _ => None,
    }
}

fn question(request: &serde_json::Value) -> Question {
    let first = request["questions"]
        .as_array()
        .and_then(|items| items.first());
    let text = first
        .and_then(|item| item["question"].as_str())
        .or_else(|| request["question"].as_str())
        .map_or_else(
            || "Companion has a question.".to_owned(),
            |text| one_line(text, 200),
        );
    let answerable =
        single_item(request).is_some() && crate::engine::QuestionRef::of(request).is_some();
    let options = first
        .filter(|_| answerable)
        .and_then(|item| item["options"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|option| option["label"].as_str().map(str::trim))
        .filter(|label| !label.is_empty())
        .take(MAX_OPTIONS)
        .map(str::to_owned)
        .collect();
    Question {
        id: request["question_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        text,
        options,
        answerable,
    }
}

fn turn_image(turn: &[&dial_client::Entry]) -> Option<String> {
    turn.iter().find_map(|entry| {
        let dial_client::Entry::Tool(tool) = entry else {
            return None;
        };
        let outcome = tool.result.as_ref()?;
        if outcome.succeeded() != Some(true) {
            return None;
        }
        let data = outcome.data.as_ref()?;
        data["artifact"]["uri"]
            .as_str()
            .into_iter()
            .chain(
                data["dial_images"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|image| image["uri"].as_str()),
            )
            .find(|uri| {
                uri.strip_prefix("artifact://").is_some_and(|id| {
                    id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
            })
            .map(str::to_owned)
    })
}

impl Live {
    pub(super) fn of(model: &Model, busy: bool) -> Self {
        use dial_client::Entry;
        let conversation = &model.conversation;
        let approval = conversation
            .pending_approvals()
            .first()
            .map(|pending| Approval {
                id: pending.request.approval_id.clone(),
                tool: pending.request.tool.clone(),
                summary: one_line(&pending.request.summary, 160),
            });
        let question = conversation.question().map(question);
        let working =
            busy || conversation.turn_running() || approval.is_some() || question.is_some();
        let turn: Vec<&Entry> = conversation
            .entries()
            .iter()
            .rev()
            .take_while(|entry| !matches!(entry, Entry::User(_)))
            .collect();
        let image = turn_image(&turn);
        let transcript = model
            .voice
            .heard
            .as_ref()
            .map(|text| tail(text, PARTIAL_LIMIT));
        let speech_preview = model
            .voice
            .speech_preview
            .as_deref()
            .map(|text| tail(text, PARTIAL_LIMIT));
        let hearing_id = model
            .voice
            .hearing_id()
            .filter(|id| (1..=super::super::MAX_JS_INTEGER).contains(id));
        let utterance_images = model.live_utterance_images_supported;
        if !working {
            return Self {
                hearing_id,
                speech_preview,
                utterance_images,
                wake_word: model.voice.wake_word,
                push_to_talk: model.voice.push_to_talk,
                image,
                transcript,
                accepted_voice_images: model.accepted_voice_images.clone(),
                ..Self::default()
            };
        }
        let running_tool = turn.iter().find_map(|entry| match entry {
            Entry::Tool(tool) if tool.result.is_none() => Some(tool),
            _ => None,
        });
        let streaming = turn.iter().find_map(|entry| match entry {
            Entry::Assistant(reply) if reply.streaming && !reply.abandoned => Some(reply),
            _ => None,
        });
        // The plan block at the end of a reply is for the host, not the user.
        let acknowledgment = turn.iter().find_map(|entry| match entry {
            Entry::Notice(notice) if notice.kind.as_deref() == Some("companion_ack") => {
                Some(notice.message.as_str())
            }
            _ => None,
        });
        let partial = turn
            .iter()
            .find_map(|entry| match entry {
                Entry::Assistant(reply) if !reply.abandoned => {
                    let text = dial_desktop_companion::mind::visible_partial(&reply.text).trim();
                    (!text.is_empty()).then(|| tail(text, PARTIAL_LIMIT))
                }
                _ => None,
            })
            .or_else(|| acknowledgment.map(str::to_owned));
        let activity = if approval.is_some() {
            Some("Waiting for your approval".to_owned())
        } else if question.is_some() {
            Some("Waiting for your answer".to_owned())
        } else if model.voice.phase == Phase::Listening {
            Some(if model.voice.wake_word {
                wake_status(&model.voice).to_owned()
            } else if model.voice.hearing {
                "Hearing you…".to_owned()
            } else {
                "Microphone listening".to_owned()
            })
        } else if let Some(tool) = running_tool {
            let label = tool
                .card
                .as_ref()
                .map(|card| format!("{} {}", card.label, card.target))
                .filter(|label| !label.trim().is_empty())
                .or_else(|| (!tool.summary.trim().is_empty()).then(|| tool.summary.clone()))
                .unwrap_or_else(|| tool.name.clone());
            let progress = tool
                .progress
                .as_deref()
                .map(|p| format!(" · {}", one_line(p, 60)));
            Some(one_line(
                &format!("{}{}", label.trim(), progress.unwrap_or_default()),
                90,
            ))
        } else if streaming.is_some_and(|reply| !reply.text.is_empty()) {
            Some("Writing…".to_owned())
        } else {
            Some("Thinking…".to_owned())
        };
        Self {
            hearing_id,
            speech_preview,
            utterance_images,
            working,
            reading: false,
            activity,
            tool_running: running_tool.is_some(),
            partial,
            transcript,
            accepted_voice_images: model.accepted_voice_images.clone(),
            wake_word: model.voice.wake_word,
            push_to_talk: model.voice.push_to_talk,
            approval,
            question,
            image,
        }
    }
}

#[cfg(test)]
mod wake_tests;

#[cfg(test)]
mod tests {
    use super::{Tab, Voice, VoiceView, one_line, tail};
    use crate::model::Model;

    #[test]
    fn live_text_is_bounded_without_splitting_characters() {
        assert_eq!(one_line("  a\n b  ", 10), "a b");
        assert_eq!(one_line("ééé", 2), "éé…");
        assert_eq!(tail("abcdé", 3), "…cdé");
        assert_eq!(tail("abc", 3), "abc");
    }

    #[test]
    fn one_question_is_answerable_in_place_with_its_options() {
        use serde_json::json;
        let ids = json!({ "question_id": "q1", "generation": 3, "session_id": "s" });
        let mut single = ids.clone();
        single["questions"] = json!([{ "id": "who", "question": "Who first?",
            "options": [{ "label": "Indie devs" }, { "label": " " }, { "label": "Teams" }] }]);
        let shown = super::question(&single);
        assert_eq!(
            (shown.id.as_str(), shown.text.as_str()),
            ("q1", "Who first?")
        );
        assert_eq!(shown.options, ["Indie devs", "Teams"]);
        assert!(shown.answerable);
        assert_eq!(super::single_item(&single), Some("who"));

        let mut several = ids.clone();
        several["questions"] =
            json!([{ "id": "a", "question": "A?" }, { "id": "b", "question": "B?" }]);
        let mut multi = ids;
        multi["questions"] =
            json!([{ "id": "a", "question": "A?", "multi": true, "options": [{ "label": "x" }] }]);
        for request in [several, multi] {
            let shown = super::question(&request);
            assert!(!shown.answerable && shown.options.is_empty());
        }
        // Without the engine identity, the answer could not be routed.
        let orphan = json!({ "questions": [{ "id": "a", "question": "A?" }] });
        assert!(!super::question(&orphan).answerable);
    }

    #[test]
    fn latest_successful_tool_image_ignores_failed_results_and_remote_urls() {
        use dial_client::{Entry, ToolEntry, ToolOutcome};
        use serde_json::json;
        let uri = format!("artifact://{}", "a".repeat(64));
        let image = |uri: &str, ok: bool| {
            Entry::Tool(Box::new(ToolEntry {
                result: Some(ToolOutcome {
                    text: String::new(),
                    is_error: !ok,
                    outcome_known: true,
                    status: None,
                    effects: None,
                    changed_paths: vec![],
                    observed_paths: vec![],
                    process: None,
                    data: Some(json!({"artifact":{"uri": uri}})),
                }),
                ..ToolEntry::default()
            }))
        };
        let failed = image(&uri, false);
        let remote = image("https://example.com/evidence.png", true);
        let valid = image(&uri, true);
        assert_eq!(super::turn_image(&[&failed, &remote]), None);
        assert_eq!(super::turn_image(&[&failed, &remote, &valid]), Some(uri));
    }

    #[test]
    fn idle_chat_has_no_live_status() {
        assert_eq!(
            super::Live::of(&Model::starting(), false),
            super::Live::default()
        );
        let busy = super::Live::of(&Model::starting(), true);
        assert!(busy.working);
        assert_eq!(busy.activity.as_deref(), Some("Thinking…"));
    }

    #[test]
    fn companion_reports_listening_instead_of_thinking_during_capture() {
        let mut model = Model::starting();
        model.voice.phase = crate::voice::Phase::Listening;
        model.voice.listening = true;
        let live = super::Live::of(&model, true);
        assert!(live.working);
        assert_eq!(live.activity.as_deref(), Some("Microphone listening"));
        model.voice.hearing_changed(1, true);
        assert_eq!(
            super::Live::of(&model, true).activity.as_deref(),
            Some("Hearing you…")
        );
    }

    #[test]
    fn recognized_phrase_shows_before_the_reply_and_clears_on_voice_stop() {
        use crate::engine::Update;
        use dial_client::{Event, Message};
        use serde_json::json;

        let mut model = Model::starting();
        model.voice.phase = crate::voice::Phase::Listening;
        model.voice.listening = true;
        let event = Event {
            kind: "live_transcript".into(),
            body: json!({"text": "What did we decide?", "utterance_id": 5}),
        };
        model.apply(Update::Message(Message::Event(event)));
        let live = super::Live::of(&model, false);
        assert_eq!(live.transcript.as_deref(), Some("What did we decide?"));
        assert!(live.partial.is_none());
        let _ = model.voice.stop();
        assert!(super::Live::of(&model, false).transcript.is_none());
    }

    #[test]
    fn restart_defers_voice_without_consuming_the_request() {
        let mut voice = Voice::default();
        let mut tab = Tab::new(Model::starting(), None);
        voice.request();
        let mut prepare =
            |_: &mut crate::engine::Command, _: &Tab| panic!("unexpected voice command");
        assert_eq!(
            voice.observe(Some(&mut tab), true, false, &mut prepare),
            Some(VoiceView {
                label: Some("Opening Companion chat"),
                problem: None,
            })
        );
        assert!(voice.retains_tab());
        assert!(!tab.model.voice.active());
        // Once allowed, it attempts to start and reports that the fixture has no live engine.
        assert!(
            voice
                .observe(Some(&mut tab), true, true, &mut prepare)
                .unwrap()
                .problem
                .is_some()
        );
        assert!(!voice.retains_tab());
    }

    #[test]
    fn cancelling_during_startup_releases_the_tab_and_does_not_start_voice_later() {
        let mut voice = Voice::default();
        let mut tab = Tab::new(Model::starting(), None);
        voice.request();
        assert!(voice.retains_tab());
        assert_eq!(
            voice
                .observe(Some(&mut tab), false, true, &mut |_, _| {})
                .unwrap()
                .label,
            Some("Opening Companion chat")
        );
        assert!(
            voice
                .observe(Some(&mut tab), false, true, &mut |_, _| {})
                .is_none()
        );
        voice.toggle(&mut tab).unwrap();
        assert!(!voice.retains_tab());
        assert_eq!(
            voice
                .observe(Some(&mut tab), true, true, &mut |_, _| {})
                .unwrap(),
            VoiceView {
                label: None,
                problem: None
            }
        );
        assert!(!tab.model.voice.active());
    }

    #[test]
    fn widget_playback_releases_its_tab_and_ignores_tagged_events_from_old_requests() {
        use crate::engine::{Command, Update};
        use dial_client::{Event, Message};
        use serde_json::json;

        let mut speech = super::Speech::default();
        let event = |kind: &str, body| {
            Update::Message(Message::Event(Event {
                kind: kind.into(),
                body,
            }))
        };
        speech.request("Greeting".into());
        assert!(speech.retains_tab());
        speech.stop(None);
        assert!(!speech.retains_tab());

        // Settle the actual engine notifications after a successful enqueue.
        speech.playing = true;
        let id = Event {
            kind: "fixture".into(),
            body: json!({"request_id":2}),
        }
        .request_id()
        .unwrap();
        speech.engine_update(&Update::Requested {
            command: Command::LiveSpeak(Some("Reply".into())),
            id,
        });
        speech.engine_update(&event(
            "live_speech",
            json!({"speech_request_id":1,"speaking":false}),
        ));
        speech.engine_update(&event(
            "live_error",
            json!({"speech_request_id":1,"message":"old failure"}),
        ));
        assert!(speech.retains_tab() && speech.problem.is_none());
        speech.engine_update(&event(
            "live_speech",
            json!({"speech_request_id":2,"speaking":false}),
        ));
        assert!(!speech.retains_tab());
        speech.engine_update(&event(
            "live_error",
            json!({"speech_request_id":2,"message":"missing backend"}),
        ));
        assert_eq!(
            speech.problem.as_deref(),
            Some("Could not read aloud: missing backend")
        );

        speech.request("Next reply".into());
        speech.engine_update(&Update::ConnectFailed("unavailable".into()));
        assert!(!speech.retains_tab());
    }

    #[test]
    fn busy_microphone_defers_widget_playback_without_reordering_it() {
        let mut speech = super::Speech::default();
        speech.request("First reply".into());
        speech.request("Second reply".into());
        let mut tab = Tab::new(Model::starting(), None);
        tab.model.voice.start(None);
        assert!(speech.observe(Some(&mut tab), true, true).is_none());
        assert_eq!(speech.pending.pop_front().as_deref(), Some("First reply"));
        assert_eq!(speech.pending.pop_front().as_deref(), Some("Second reply"));
    }

    #[test]
    fn dismissing_collab_only_stops_voice_the_companion_started() {
        let mut tab = Tab::new(Model::starting(), None);
        assert!(tab.model.voice.start(None).is_some());
        let mut voice = Voice::default();
        voice.stop(Some(&mut tab));
        assert!(tab.model.voice.active());
        voice.owns_voice = true;
        voice.stop(Some(&mut tab));
        assert!(!tab.model.voice.active());
        assert!(!voice.retains_tab());
    }
}

#[cfg(test)]
mod image_tests;
