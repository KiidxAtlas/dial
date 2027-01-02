//! Open engines: one `dial rpc` process per session that is running.
//!
//! An engine serves one session at a time and refuses to switch while a turn runs, and a session
//! is written by a single process. So when the user opens another session while the one on screen
//! is working, that engine keeps going in the background and a second one opens the other
//! session. Clicking a running session goes back to the engine that owns it; resuming it
//! elsewhere would fork it. A background engine closes once its turn is over.

use crate::engine::{Command, Engine, NewSessionSetup, QuestionRef, Update};
use crate::model::Model;
use dial_client::{Message, RequestId};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Weak};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalLoadFailure {
    pub session_id: String,
    pub provider: String,
    pub model_id: String,
    pub error: String,
}

#[cfg(test)]
mod tests;
mod work;

/// A tab can serve successive sessions and turns. Only an admitted run can be detached.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct DetachTarget {
    pub tab: u64,
    pub session: String,
    pub run: String,
}

/// Refusal for a call made for a session that is no longer the one shown.
pub const SCOPE_CHANGED: &str = "The active session changed while this side answer was in progress; open that session to see it.";

type ReconnectOutcome = (
    Tab,
    Option<String>,
    Option<mpsc::Receiver<Result<(), String>>>,
);

type EditReply = tauri::async_runtime::Sender<Result<bool, String>>;
pub type EditReceipt = tauri::async_runtime::Receiver<Result<bool, String>>;

type RegistrationOutcome =
    Result<Result<serde_json::Value, crate::engine::RpcFailure>, mpsc::RecvTimeoutError>;

/// The engine refused a host tool registration because its actor was busy, so nothing was
/// registered. An unsupported method, an existing registration or a pending reply is final.
fn refused_as_busy(outcome: &RegistrationOutcome) -> bool {
    use crate::engine::RpcFailure;
    match outcome {
        Ok(Err(RpcFailure::Coded { code, .. })) => code == "busy",
        Ok(Err(RpcFailure::Message(message))) => message.starts_with("agent busy"),
        _ => false,
    }
}

pub type NewSessionReply = Sender<Result<String, String>>;

enum NewSessionAttempt {
    RetryOnBusy(NewSessionSetup),
    NeedsWorker {
        refusal: String,
        setup: NewSessionSetup,
    },
    StartingWorker,
}

/// A model, reasoning or session change. It waits here while a turn runs.
struct SessionEdit {
    command: Command,
    reply: EditReply,
    request: Option<RequestId>,
}

impl QueuedPreset {
    fn shown(&self) -> PendingChanges {
        let (model, thinking) = self.main.as_ref().map_or((None, None), |main| {
            (
                Some(PendingModel {
                    provider: main.provider.clone(),
                    model_id: main.model.clone(),
                }),
                main.thinking.clone(),
            )
        });
        PendingChanges {
            model,
            thinking,
            preset: Some(self.name.clone().unwrap_or_default()),
            changes: Vec::new(),
        }
    }
}

impl PendingChanges {
    fn add(&mut self, session: &str, command: &Command) {
        if edit_session(command) != Some(session) {
            return;
        }
        match command {
            Command::SetModel {
                provider, model_id, ..
            } => {
                self.model = Some(PendingModel {
                    provider: provider.clone(),
                    model_id: model_id.clone(),
                });
                self.thinking = None;
            }
            Command::SetThinking { level, .. } => self.thinking = Some(level.clone()),
            Command::ChangeSession { method, params, .. } => self.changes.push(PendingChange {
                method,
                params: params.clone(),
            }),
            _ => {}
        }
    }

    fn overlay(&mut self, preset: PendingChanges) {
        if preset.model.is_some() {
            (self.model, self.thinking) = (preset.model, preset.thinking);
        }
        self.preset = preset.preset;
    }
}

impl SessionEdit {
    fn finish(self, result: Result<bool, String>) {
        let _ = self.reply.try_send(result);
    }
}

/// A preset waiting for the turn. It runs before `edits`: queueing one with a main model drops the
/// model and reasoning picks made before it, so any still queued were made after it.
struct QueuedPreset {
    session: String,
    name: Option<String>,
    roles: serde_json::Value,
    main: Option<crate::engine::PresetModel>,
    reply: Sender<Result<serde_json::Value, crate::engine::RpcFailure>>,
}

/// Changes the user made that the engine has not confirmed yet. The UI shows these values at
/// once; the applied ones stay in the rest of the snapshot.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingChanges {
    pub model: Option<PendingModel>,
    /// A level, or `default` for the model's own.
    pub thinking: Option<String>,
    pub preset: Option<String>,
    pub changes: Vec<PendingChange>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingModel {
    pub provider: String,
    pub model_id: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct PendingChange {
    pub method: &'static str,
    pub params: serde_json::Value,
}

fn edit_session(command: &Command) -> Option<&str> {
    match command {
        Command::SetModel { session_id, .. }
        | Command::SetThinking { session_id, .. }
        | Command::ChangeSession { session_id, .. } => Some(session_id),
        _ => None,
    }
}

/// Whether `later` makes the queued `earlier` pointless.
fn replaces(later: &Command, earlier: &Command) -> bool {
    match (later, earlier) {
        // A different model resets effort. Repeated effort picks replace the previous one.
        (Command::SetModel { .. }, Command::SetModel { .. } | Command::SetThinking { .. })
        | (Command::SetThinking { .. }, Command::SetThinking { .. }) => true,
        (
            Command::ChangeSession { method, params, .. },
            Command::ChangeSession {
                method: old_method,
                params: old,
                ..
            },
        ) => match *method {
            "plan" | "restart_model" => method == old_method,
            "set_mode" => method == old_method && params["mode"] == old["mode"],
            "set_session_review_threshold" => {
                method == old_method && params["signal"] == old["signal"]
            }
            "add_dir" | "remove_dir" => {
                matches!(*old_method, "add_dir" | "remove_dir") && params["path"] == old["path"]
            }
            "remove_permission_rule" => method == old_method && params["index"] == old["index"],
            _ => method == old_method && params == old,
        },
        _ => false,
    }
}

type PresentationResult = Result<(), String>;
pub type PresentationReceipt = tauri::async_runtime::Receiver<PresentationResult>;

enum Presentation {
    Pending {
        question: QuestionRef,
        request: Option<RequestId>,
        waiters: Vec<tauri::async_runtime::Sender<PresentationResult>>,
    },
    Accepted(QuestionRef),
}

impl Presentation {
    fn question(&self) -> &QuestionRef {
        match self {
            Self::Pending { question, .. } | Self::Accepted(question) => question,
        }
    }
}

/// One engine and what it showed.
pub struct Tab {
    pub model: Model,
    pub id: u64,
    /// `None` in the design preview.
    pub engine: Option<Engine>,
    work: work::Work,
    pub(crate) companion_private: bool,
    /// The user was told this background tab is waiting for them.
    alerted: bool,
    notified: HashSet<(NoticeKind, String)>,
    turn_ended: bool,
    pub(crate) opening: Option<(String, Option<RequestId>)>,
    /// A fresh session has no destination id until the engine opens it.
    creating: bool,
    new_session_reply: Option<NewSessionReply>,
    new_session_attempt: Option<NewSessionAttempt>,
    // A fresh engine has no journal id until Ready. Never bind its input to a later switch.
    startup_key: String,
    startup_session: Option<String>,
    restore_target: Option<String>,
    reconnect_reply: Option<Sender<Result<(), String>>>,
    turn_queued: bool,
    /// Failed before the RPC had an id, so the conversation still has the previous outcome.
    rejected_session: Option<String>,
    compacting: bool,
    settings_writes: usize,
    preset_reply: Option<Sender<Result<serde_json::Value, crate::engine::RpcFailure>>>,
    queued_preset: Option<QueuedPreset>,
    /// What the running preset shows until it settles: its name, model and effort.
    running_preset: Option<PendingChanges>,
    /// Edits belong to this tab's journal, including while its turn runs in the background.
    edits: Vec<SessionEdit>,
    editing: Option<SessionEdit>,
    /// Confirmed picks still missing from `current_model`, until the follow-up `state` reply.
    confirmed: Vec<Command>,
    local_load_failure: Option<LocalLoadFailure>,
    presentation: Option<Presentation>,
    /// The engine refused to open this session because it was still busy (with work Desktop
    /// did not see as a turn); the app opens it in a second engine instead of failing.
    busy_refusal: Option<String>,
    /// A fallback worker gets one attempt. A busy journal must not spawn workers forever.
    resume_fallback: bool,
    /// The engine confirmed the requested session id does not exist in this project (`not_found`).
    missing_resume: Option<String>,
    /// `set_host_tools` occupies the engine's actor slot until it is applied. A prompt sent in
    /// that window is refused as busy, so prompts and compaction wait for it first.
    host_tools: Option<crate::engine::RpcReply>,
    // Stand-in lifetime for tabs without a worker (preview and routing tests).
    lifetime: Arc<AtomicBool>,
}

impl Tab {
    pub fn new(model: Model, engine: Option<Engine>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        Self {
            model,
            id,
            engine,
            work: Default::default(),
            companion_private: false,
            alerted: false,
            notified: HashSet::new(),
            turn_ended: false,
            opening: None,
            creating: false,
            new_session_reply: None,
            new_session_attempt: None,
            startup_key: format!("startup:{id}"),
            startup_session: None,
            restore_target: None,
            reconnect_reply: None,
            turn_queued: false,
            rejected_session: None,
            compacting: false,
            settings_writes: 0,
            preset_reply: None,
            queued_preset: None,
            running_preset: None,
            edits: Vec::new(),
            editing: None,
            confirmed: Vec::new(),
            local_load_failure: None,
            presentation: None,
            busy_refusal: None,
            resume_fallback: false,
            missing_resume: None,
            host_tools: None,
            lifetime: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(crate) fn session(&self) -> Option<&str> {
        self.model.conversation.session_id()
    }

    pub fn startup_draft_key(&self) -> Option<&str> {
        (!self.startup_key.is_empty()
            && (self.session().is_none()
                || self.opening.is_some()
                || self.session() == self.startup_session.as_deref()))
        .then_some(&self.startup_key)
    }

    pub fn inherit_unbound_draft(&mut self, previous: &Tab) {
        if previous.session().is_none() && previous.startup_key.starts_with("startup:") {
            self.startup_key.clone_from(&previous.startup_key);
        }
    }

    pub fn reconnect_target(&self) -> Option<&str> {
        self.restore_target.as_deref().or_else(|| self.session())
    }

    /// Session id that should show a read-only preview while opening or recovering history.
    pub fn preview_target(&self) -> Option<&str> {
        self.opening_id().or_else(|| {
            if self.model.history_loading() {
                self.session()
            } else {
                None
            }
        })
    }

    pub fn restore_on_connect(&mut self, id: String) -> Result<(), String> {
        self.enqueue(Command::Resume(id.clone()))?;
        self.restore_target = Some(id);
        Ok(())
    }

    pub(crate) fn confirm_reconnect(&mut self) -> mpsc::Receiver<Result<(), String>> {
        let (tx, rx) = mpsc::channel();
        self.reconnect_reply = Some(tx);
        rx
    }

    fn interrupted_open(&mut self) {
        // Reconnect must resume the interrupted target rather than the previous journal.
        if let Some((target, _)) = self.opening.take() {
            self.restore_target = Some(target);
        }
        if let Some(reply) = self.new_session_reply.take() {
            let _ = reply.send(Err(
                "Dial disconnected before confirming the new chat".into()
            ));
        }
        self.creating = false;
        self.new_session_attempt = None;
        self.turn_queued = false;
        self.compacting = false;
    }

    pub(crate) fn detach_target(&self) -> Option<DetachTarget> {
        (self.model.conversation.turn_running()
            && self.engine.as_ref().is_some_and(|engine| {
                engine.detach_flag().is_some() && !engine.mutating_session()
            })
            && !self.transitioning()
            && !self.installing_runtime()
            && self.settings_writes == 0
            && !self.model.applying_saved_settings()
            && !self.companion_private)
            .then_some(())?;
        Some(DetachTarget {
            tab: self.id,
            session: self.session()?.to_owned(),
            run: self.model.conversation.turn_run_id()?.to_owned(),
        })
    }

    /// The turn ended since the last `Tabs::session_notices`.
    pub(crate) fn turn_just_ended(&self) -> bool {
        self.turn_ended
    }

    pub fn protects_work(&self) -> bool {
        self.busy()
            || self.waiting()
            || self.transitioning()
            || self.installing_runtime()
            // A spawned New Chat still owes its caller Ready or failure, even off screen.
            || self.new_session_attempt.is_some()
            || self.engine.as_ref().is_some_and(Engine::mutating_session)
            || self.settings_writes != 0
            || self.model.applying_saved_settings()
    }

    fn installing_runtime(&self) -> bool {
        self.engine.as_ref().is_some_and(Engine::installing_runtime)
    }

    /// What a session started from the one on screen keeps: its model and reasoning level and, for
    /// a fresh start in the same work, its folders, plan mode and approval mode.
    pub fn new_session_setup(&self, same_work: bool, plan_mode: bool) -> NewSessionSetup {
        let keep_from = self.session().map(str::to_owned);
        NewSessionSetup {
            keep_folders: same_work && keep_from.is_some(),
            keep_from,
            plan_mode: same_work && plan_mode,
            approval: self.model.approval.clone().filter(|_| same_work),
        }
    }

    /// Another worker reads the source from its journal, which an unused chat does not have yet.
    fn setup_for_worker(&self, setup: NewSessionSetup) -> NewSessionSetup {
        if self.model.conversation.entries().is_empty() {
            NewSessionSetup {
                keep_from: None,
                keep_folders: false,
                ..setup
            }
        } else {
            setup
        }
    }

    /// A tab whose new worker opens a fresh session as soon as it connects.
    fn starting_session(
        engine: Engine,
        setup: NewSessionSetup,
        reply: Option<NewSessionReply>,
    ) -> Result<Self, String> {
        let mut tab = Self::new(Model::starting(), Some(engine));
        tab.enqueue(Command::NewSession(setup))?;
        tab.new_session_attempt = Some(NewSessionAttempt::StartingWorker);
        tab.new_session_reply = reply;
        Ok(tab)
    }

    pub fn enqueue(&mut self, command: Command) -> Result<(), String> {
        let opening = match &command {
            Command::Resume(id) => Some(id.clone()),
            _ => None,
        };
        let starts_turn = matches!(
            command,
            Command::Send { .. } | Command::Retry { .. } | Command::CompanionNotice(_)
        );
        let creates = matches!(command, Command::NewSession(_) | Command::ForkSession(_));
        self.engine
            .as_ref()
            .ok_or("Dial is not connected")?
            .enqueue(command)?;
        if creates || opening.is_some() {
            self.startup_key.clear();
            if let Some(id) = &opening
                && self.session().is_none()
            {
                self.startup_key.clone_from(id);
                self.startup_session = Some(id.clone());
            }
        }
        if let Some(id) = opening {
            self.resume_fallback = false;
            self.opening = Some((id, None));
        }
        self.restore_target = None;
        self.turn_queued |= starts_turn;
        self.creating |= creates;
        Ok(())
    }

    pub(crate) fn enqueue_resume_fallback(&mut self, id: String) -> Result<(), String> {
        self.enqueue(Command::Resume(id))?;
        self.resume_fallback = true;
        Ok(())
    }

    pub fn enqueue_saved_settings(&mut self) -> Result<(), String> {
        let engine = self.engine.as_ref().ok_or("Dial is not connected")?;
        engine.enqueue(Command::GetSettings)?;
        if self
            .model
            .saved_settings(self.turn_queued)
            .contains(&Command::ApplySettings)
            && let Err(error) = engine.enqueue(Command::ApplySettings)
        {
            self.model.apply(Update::RequestFailed {
                command: Command::ApplySettings,
                error: error.clone(),
            });
            return Err(error);
        }
        Ok(())
    }

    pub fn write_settings(
        &mut self,
        write: crate::engine::SettingsWrite,
        scope: crate::engine::SettingScope,
    ) -> Result<crate::engine::RpcReply, String> {
        let reply = self
            .engine
            .as_ref()
            .ok_or("Dial is not connected")?
            .write_settings(write, scope)?;
        self.settings_writes += 1;
        Ok(reply)
    }

    /// Apply a preset, or keep it until the running turn ends. A replaced preset replies `false`.
    pub fn apply_preset(
        &mut self,
        session: String,
        name: Option<String>,
        roles: serde_json::Value,
        main: Option<crate::engine::PresetModel>,
    ) -> Result<crate::engine::RpcReply, String> {
        self.check_scope(Some(&session))?;
        let engine = self.engine.as_ref().ok_or("Dial is not connected")?;
        if self.model.recovering
            || self.reconnect_reply.is_some()
            || self.new_session_attempt.is_some()
            || engine.installing_runtime()
            || engine.mutating_session()
            || self.model.voice.prevents_restart()
        {
            return Err("Wait for the session to settle before applying a preset".into());
        }
        if main.is_some() {
            self.drop_edits(|command| {
                matches!(
                    command,
                    Command::SetModel { .. } | Command::SetThinking { .. }
                )
            });
        }
        let (reply, receiver) = mpsc::channel();
        if let Some(replaced) = self.queued_preset.replace(QueuedPreset {
            session,
            name,
            roles,
            main,
            reply,
        }) {
            let _ = replaced.reply.send(Ok(false.into()));
        }
        self.start_preset();
        Ok(receiver)
    }

    /// Hand the queued preset to an idle worker.
    fn start_preset(&mut self) {
        if self.busy()
            || self.compacting
            || self.editing.is_some()
            || self.preset_reply.is_some()
            || self.settings_writes != 0
            || !self.model.can_send()
        {
            return;
        }
        let Some(preset) = self.queued_preset.take() else {
            return;
        };
        if self.session() != Some(preset.session.as_str()) {
            let _ = preset.reply.send(Err(SCOPE_CHANGED.into()));
            return;
        }
        let shown = preset.shown();
        let sent = self
            .engine
            .as_ref()
            .ok_or_else(|| "Dial is not connected".to_owned())
            .and_then(|engine| engine.apply_preset(preset.session, preset.roles, preset.main));
        match sent {
            Ok(()) => {
                self.preset_reply = Some(preset.reply);
                self.running_preset = Some(shown);
            }
            Err(error) => {
                let _ = preset.reply.send(Err(error.into()));
            }
        }
    }

    fn drop_edits(&mut self, matches: impl Fn(&Command) -> bool) {
        for edit in std::mem::take(&mut self.edits) {
            if matches(&edit.command) {
                edit.finish(Ok(false));
            } else {
                self.edits.push(edit);
            }
        }
    }

    /// Queue a change behind the running turn. An idle tab returns the command to send now.
    pub fn queue_edit(
        &mut self,
        command: Command,
    ) -> Result<(Option<Command>, EditReceipt), String> {
        if self.opening_session() || self.model.recovering {
            return Err("Wait for the conversation to open".into());
        }
        if edit_session(&command).is_none_or(|id| self.session() != Some(id)) {
            return Err(SCOPE_CHANGED.into());
        }
        if matches!(command, Command::SetModel { .. }) {
            self.local_load_failure = None;
        }
        self.drop_edits(|queued| replaces(&command, queued));
        let (reply, receipt) = tauri::async_runtime::channel(1);
        self.edits.push(SessionEdit {
            command,
            reply,
            request: None,
        });
        Ok((self.next_edit(), receipt))
    }

    /// Withdraw a change that has not been sent. Returns whether it was still queued.
    pub fn cancel_edit(&mut self, command: &Command) -> bool {
        let before = self.edits.len();
        self.drop_edits(|queued| queued == command);
        self.edits.len() != before
    }

    /// The changes to show ahead of the engine, in the order they apply.
    pub fn pending_changes(&self) -> Option<PendingChanges> {
        let session = self.session()?;
        let mut shown = PendingChanges::default();
        let edits = self.edits.iter().map(|edit| &edit.command);
        for command in self
            .confirmed
            .iter()
            .chain(self.editing.as_ref().map(|edit| &edit.command))
        {
            shown.add(session, command);
        }
        if let Some(preset) = &self.running_preset {
            shown.overlay(preset.clone());
        }
        if let Some(preset) = self.queued_preset.as_ref().filter(|p| p.session == session) {
            shown.overlay(preset.shown());
        }
        for command in edits {
            shown.add(session, command);
        }
        (shown != PendingChanges::default()).then_some(shown)
    }

    /// Enqueue on the owner, and settle the receipt if the worker has already gone away.
    pub(crate) fn dispatch_edit(&mut self, command: Command) -> Result<(), String> {
        debug_assert!(
            self.editing
                .as_ref()
                .is_some_and(|edit| edit.command == command)
        );
        let result = self
            .engine
            .as_ref()
            .ok_or_else(|| "Dial is not connected".to_owned())
            .and_then(|engine| engine.enqueue(command));
        if let Err(error) = &result {
            let observed = self.settle_edit(Some(error));
            self.edits.clear(); // No later edit can reach this worker either.
            if observed {
                return Ok(());
            } // The receipt caller reports the failure.
        }
        result
    }

    fn next_edit(&mut self) -> Option<Command> {
        self.start_preset();
        if self.busy()
            || self.compacting
            || self.editing.is_some()
            || self.preset_reply.is_some()
            || self.queued_preset.is_some()
        {
            return None;
        }
        // Calls such as `plan` do not name their session, so never send one to another chat.
        while self.edits.first().is_some_and(|edit| {
            edit_session(&edit.command).is_none_or(|id| self.session() != Some(id))
        }) {
            self.edits.remove(0).finish(Err(SCOPE_CHANGED.into()));
        }
        if self.edits.is_empty() {
            return None;
        }
        let next = self.edits.remove(0);
        if matches!(next.command, Command::SetModel { .. }) {
            self.local_load_failure = None;
        }
        let command = next.command.clone();
        self.editing = Some(next);
        Some(command)
    }

    fn settle_edit(&mut self, error: Option<&str>) -> bool {
        let Some(edit) = self.editing.take() else {
            return false;
        };
        if let Command::SetModel {
            session_id,
            provider,
            model_id,
            ..
        } = &edit.command
        {
            if self.session() == Some(session_id.as_str())
                && crate::engine::managed_local_provider(provider)
            {
                if let Some(error) = error {
                    self.local_load_failure = Some(LocalLoadFailure {
                        session_id: session_id.clone(),
                        provider: provider.clone(),
                        model_id: model_id.clone(),
                        error: error.to_owned(),
                    });
                } else if !self.model.prepare_local_model_supported {
                    self.model.toast = Some("Model selected. This engine loads it on the first prompt. Update Dial engine to load it on selection.".into());
                }
            }
            if error.is_some() {
                self.drop_orphaned_effort();
            }
        }
        if error.is_none() {
            match &edit.command {
                Command::ChangeSession {
                    method: "remove_permission_rule",
                    params,
                    ..
                } => self.shift_rule_removals(params["index"].as_u64()),
                Command::ChangeSession { .. } => {}
                command => self.confirmed.push(command.clone()),
            }
        }
        let observed = !edit.reply.is_closed();
        edit.finish(error.map_or(Ok(true), |error| Err(error.into())));
        observed && error.is_some()
    }

    /// Don't apply effort picked for a model that failed to load to the old model. A model still
    /// queued replaced every earlier effort, so what follows it is its own.
    fn drop_orphaned_effort(&mut self) {
        if !self
            .edits
            .iter()
            .any(|edit| matches!(edit.command, Command::SetModel { .. }))
        {
            self.drop_edits(|command| matches!(command, Command::SetThinking { .. }));
        }
    }

    /// Rules are removed by position, so a removal moves the later ones still queued.
    fn shift_rule_removals(&mut self, removed: Option<u64>) {
        let Some(removed) = removed else { return };
        for edit in &mut self.edits {
            if let Command::ChangeSession {
                method: "remove_permission_rule",
                params,
                ..
            } = &mut edit.command
                && let Some(index) = params["index"].as_u64().filter(|index| *index > removed)
            {
                params["index"] = (index - 1).into();
            }
        }
    }

    /// Record the reply of an in-flight `set_host_tools` registration.
    pub(crate) fn registering_host_tools(&mut self, reply: crate::engine::RpcReply) {
        self.host_tools = Some(reply);
    }

    /// Wait (bounded) for an in-flight host tool registration before a prompt. A registration the
    /// engine refused as busy never applied, so the chat would silently lack Desktop's tools (the
    /// agent cannot find `identity_manage` and falls back to other routes). The engine is idle
    /// now that a prompt may be sent, so register once more.
    fn settle_host_tools(&mut self) {
        self.settle_host_tools_with(|engine| engine.and_then(crate::identities::agent::register));
    }

    /// [`Tab::settle_host_tools`] with the registration call supplied; returns whether the chat
    /// ends with its host tools registered or still pending.
    fn settle_host_tools_with(
        &mut self,
        register: impl FnOnce(Option<&Engine>) -> Option<crate::engine::RpcReply>,
    ) -> bool {
        let Some(reply) = self.host_tools.take() else {
            return true;
        };
        let wait = std::time::Duration::from_secs(5);
        if !refused_as_busy(&reply.recv_timeout(wait)) {
            return true;
        }
        let retried = register(self.engine.as_ref()).map(|retry| retry.recv_timeout(wait));
        if retried.as_ref().is_none_or(refused_as_busy) {
            eprintln!(
                "dial-desktop: Identity tools are unavailable in this chat: the engine stayed busy"
            );
            return false;
        }
        true
    }

    pub fn submit_prompt(&mut self, command: Command) -> Result<crate::engine::RpcReply, String> {
        if self.transitioning() || !self.model.can_send() {
            return Err("Dial is not ready to accept a prompt".into());
        }
        self.settle_host_tools();
        let reply = self
            .engine
            .as_ref()
            .ok_or("Dial is not connected")?
            .submit(command)?;
        self.turn_queued = true;
        Ok(reply)
    }

    /// Keep the worker alive while compaction runs, even if its project is parked.
    pub fn submit_compact(
        &mut self,
        method: Option<String>,
        instructions: Option<String>,
    ) -> Result<crate::engine::RpcReply, String> {
        if self.transitioning() {
            return Err("Wait for the conversation to finish opening or working".into());
        }
        self.settle_host_tools();
        let command = self.model.compact(method, instructions)?;
        let reply = self
            .engine
            .as_ref()
            .ok_or("Dial is not connected")?
            .submit(command)?;
        self.compacting = true;
        Ok(reply)
    }

    pub fn open_question(&self) -> Option<QuestionRef> {
        let question = QuestionRef::of(self.model.conversation.question()?)?;
        self.check_scope(Some(&question.session_id)).ok()?;
        Some(question)
    }

    /// A single request per open question, shared by both UI surfaces. `None` means that
    /// this worker has already confirmed presentation.
    pub fn present_question(
        &mut self,
        question: &QuestionRef,
    ) -> Result<Option<PresentationReceipt>, String> {
        if self.open_question().as_ref() != Some(question) {
            return Err("That question is no longer open".into());
        }
        let (reply, receipt) = tauri::async_runtime::channel(1);
        match self.presentation.as_mut() {
            Some(Presentation::Accepted(accepted)) if accepted == question => return Ok(None),
            Some(Presentation::Pending {
                question: pending,
                waiters,
                ..
            }) if pending == question => {
                waiters.retain(|waiter| !waiter.is_closed());
                waiters.push(reply);
            }
            _ => {
                self.engine
                    .as_ref()
                    .ok_or("Dial is not connected")?
                    .enqueue(Command::QuestionPresented(question.clone()))?;
                self.presentation = Some(Presentation::Pending {
                    question: question.clone(),
                    request: None,
                    waiters: vec![reply],
                });
            }
        }
        Ok(Some(receipt))
    }

    pub fn submit_answer(&self, command: Command) -> Result<crate::engine::RpcReply, String> {
        let Command::AnswerQuestion { question, .. } = &command else {
            unreachable!("expected a question answer")
        };
        if self.open_question().as_ref() != Some(question) {
            return Err("That question is no longer open".into());
        }
        if !matches!(&self.presentation, Some(Presentation::Accepted(accepted)) if accepted == question)
        {
            return Err("Dial has not acknowledged this question's presentation".into());
        }
        self.engine
            .as_ref()
            .ok_or("Dial is not connected")?
            .submit(command)
    }

    fn settle_presentation(&mut self, result: PresentationResult) {
        if let Some(Presentation::Pending {
            question, waiters, ..
        }) = self.presentation.take()
        {
            if result.is_ok() {
                self.presentation = Some(Presentation::Accepted(question));
            }
            for waiter in waiters {
                let _ = waiter.try_send(result.clone());
            }
        }
    }

    fn observe_presentation(&mut self, update: &Update) -> Option<PresentationResult> {
        match update {
            Update::Connected(_)
            | Update::ConnectFailed(_)
            | Update::Message(Message::Disconnected { .. }) => {
                self.settle_presentation(Err(
                    "Dial disconnected before confirming question presentation".into(),
                ));
            }
            Update::Requested {
                command: Command::QuestionPresented(sent),
                id,
            } => {
                if let Some(Presentation::Pending {
                    question, request, ..
                }) = &mut self.presentation
                    && question == sent
                {
                    *request = Some(*id);
                }
            }
            Update::RequestFailed {
                command: Command::QuestionPresented(sent),
                error,
            } if matches!(&self.presentation, Some(Presentation::Pending { question, request: None, .. }) if question == sent) =>
            {
                self.settle_presentation(Err(error.clone()));
            }
            Update::Message(Message::Response { id, method, result })
                if method == "question_presented"
                    && matches!(&self.presentation, Some(Presentation::Pending { request: Some(request), .. }) if request == id) =>
            {
                let result = match result {
                    Ok(value) if value["presented"].as_bool() == Some(true) => Ok(()),
                    Ok(_) => Err("Dial did not confirm question presentation".into()),
                    Err(error) => Err(error.message.clone()),
                };
                return Some(result);
            }
            _ => {}
        }
        None
    }

    pub fn apply(&mut self, update: Update) -> Vec<Command> {
        let presentation_result = self.observe_presentation(&update);
        if let Update::Connected(ready) = &update
            && self.startup_session.is_none()
        {
            self.startup_session = Some(ready.session_id.clone());
        }
        let mut handled_edit_error = false;
        match &update {
            Update::Requested { command, id } => {
                if let Some(edit) = self
                    .editing
                    .as_mut()
                    .filter(|edit| &edit.command == command)
                {
                    edit.request = Some(*id);
                }
            }
            Update::Message(Message::Response { id, result, .. })
                if self.editing.as_ref().and_then(|edit| edit.request) == Some(*id) =>
            {
                let refused_busy = result
                    .as_ref()
                    .is_err_and(|error| error.code.as_deref() == Some("busy"));
                if refused_busy
                    && (self.busy() || self.compacting)
                    && let Some(mut edit) = self.editing.take()
                {
                    // Another turn began first (a goal continuing, say). Nothing ran; wait again,
                    // unless a newer pick replaced this one meanwhile.
                    edit.request = None;
                    if self
                        .edits
                        .iter()
                        .any(|later| replaces(&later.command, &edit.command))
                    {
                        edit.finish(Ok(false));
                    } else {
                        self.edits.insert(0, edit);
                    }
                    handled_edit_error = true;
                } else {
                    handled_edit_error =
                        self.settle_edit(result.as_ref().err().map(|err| err.message.as_str()));
                }
            }
            Update::Message(Message::Response { method, .. }) if method == "state" => {
                self.confirmed.clear();
            }
            Update::RequestFailed {
                command: Command::State,
                ..
            } => self.confirmed.clear(),
            Update::RequestFailed { command, error }
                if self
                    .editing
                    .as_ref()
                    .is_some_and(|edit| &edit.command == command) =>
            {
                handled_edit_error = self.settle_edit(Some(error));
            }
            Update::ConnectFailed(_) | Update::Message(Message::Disconnected { .. }) => {
                self.edits.clear();
                self.editing = None;
                self.confirmed.clear();
                self.queued_preset = None;
                self.running_preset = None;
                self.local_load_failure = None;
            }
            _ => {}
        }
        let update = match update {
            Update::PresetSettled(result) => {
                let changed_model = self
                    .running_preset
                    .take()
                    .is_some_and(|preset| preset.model.is_some());
                if result.is_err() && changed_model {
                    self.drop_orphaned_effort();
                }
                if let Some(reply) = self.preset_reply.take() {
                    let _ = reply.send(result.map(|_| true.into()));
                }
                return self.next_edit().into_iter().collect();
            }
            other => other,
        };
        match &update {
            Update::SettingsWritten { changed } => {
                self.settings_writes = self.settings_writes.saturating_sub(1);
                return if *changed {
                    self.model.saved_settings(self.turn_queued)
                } else {
                    self.next_edit().into_iter().collect()
                };
            }
            Update::ConnectFailed(_) | Update::Message(Message::Disconnected { .. }) => {
                self.settings_writes = 0;
                self.preset_reply = None;
            }
            _ => {}
        }
        let mut reconnected = None;
        let mut created = None;
        let mut retry_new_session = false;
        match &update {
            Update::Requested {
                command: Command::NewSession(_),
                ..
            } => self.creating = true,
            Update::RequestFailed {
                command: Command::NewSession(_),
                error,
            } => {
                self.creating = false;
                self.new_session_attempt = None;
                created = Some(Err(error.clone()));
            }
            Update::Message(Message::Response { method, result, .. })
                if method == "new_session" =>
            {
                self.creating = false;
                let attempt = self.new_session_attempt.take();
                if let Err(error) = result
                    && error.code.as_deref() == Some("busy")
                    && let Some(NewSessionAttempt::RetryOnBusy(setup)) = attempt
                {
                    self.new_session_attempt = Some(NewSessionAttempt::NeedsWorker {
                        refusal: error.message.clone(),
                        setup,
                    });
                    retry_new_session = true;
                } else {
                    created = Some(match result {
                        Ok(value) => value["session_id"]
                            .as_str()
                            .map(str::to_owned)
                            .ok_or_else(|| "Dial did not return a new chat ID".into()),
                        Err(error) => Err(error.message.clone()),
                    });
                }
            }
            Update::Message(Message::Response { method, .. }) if method == "fork_session" => {
                self.creating = false;
            }
            Update::RequestFailed {
                command: Command::ForkSession(_),
                ..
            } => self.creating = false,
            Update::Connected(ready) if !self.opening_session() => {
                if matches!(
                    self.new_session_attempt,
                    Some(NewSessionAttempt::StartingWorker)
                ) {
                    self.new_session_attempt = None;
                }
                created = Some(Ok(ready.session_id.clone()));
                reconnected = Some(Ok(None));
            }
            Update::Requested {
                command: Command::Resume(target),
                id,
            } => {
                if let Some((_, request)) =
                    self.opening.as_mut().filter(|(wanted, _)| wanted == target)
                {
                    *request = Some(*id);
                }
            }
            Update::Message(Message::Response { id, result, .. })
                if self
                    .opening
                    .as_ref()
                    .is_some_and(|(_, request)| *request == Some(*id)) =>
            {
                let (target, _) = self.opening.take().expect("checked above");
                match result {
                    Ok(value) => {
                        self.restore_target = None;
                        reconnected =
                            Some(if value["session_id"].as_str() == Some(target.as_str()) {
                                Ok(Some(target))
                            } else {
                                Err(
                                    "The replacement engine did not reopen the requested session"
                                        .into(),
                                )
                            });
                    }
                    Err(error) => {
                        reconnected = Some(Err(error.message.clone()));
                        if self.reconnect_reply.is_none()
                            && !self.resume_fallback
                            && error.code.as_deref() == Some("busy")
                        {
                            self.busy_refusal = Some(target);
                        } else if error.code.as_deref() == Some("not_found") {
                            self.missing_resume = Some(target);
                        }
                    }
                }
            }
            Update::RequestFailed {
                command: Command::Resume(target),
                error,
            } if self
                .opening
                .as_ref()
                .is_some_and(|(wanted, _)| wanted == target) =>
            {
                self.opening = None;
                reconnected = Some(Err(error.clone()));
            }
            Update::Requested {
                command: Command::Send { .. } | Command::Retry { .. } | Command::CompanionNotice(_),
                ..
            }
            | Update::RequestFailed {
                command: Command::Send { .. } | Command::Retry { .. } | Command::CompanionNotice(_),
                ..
            } => {
                self.turn_queued = false;
                self.rejected_session = if matches!(update, Update::RequestFailed { .. }) {
                    self.session().map(str::to_owned)
                } else {
                    None
                };
                self.turn_ended = false;
            }
            Update::RequestFailed {
                command: Command::Compact { .. },
                ..
            } => self.compacting = false,
            Update::Message(Message::Response { method, .. }) if method == "compact" => {
                self.compacting = false
            }
            Update::ConnectFailed(error) => {
                self.interrupted_open();
                reconnected = Some(Err(error.clone()));
            }
            Update::Message(Message::Disconnected { .. }) => {
                self.interrupted_open();
                reconnected = Some(Err(
                    "The replacement engine disconnected before reopening the session".into(),
                ));
            }
            _ => {}
        }
        let was_running = self.model.conversation.turn_running();
        // A queued resume refreshes history on success. Don't start paging through
        // the same project for the temporary session as well.
        let connecting_to_saved = matches!(update, Update::Connected(_)) && self.opening.is_some();
        let failed_open = reconnected.as_ref().is_some_and(Result::is_err)
            && matches!(
                update,
                Update::Message(Message::Response { .. }) | Update::RequestFailed { .. }
            );
        let mut follow = self.model.apply(update);
        if connecting_to_saved {
            follow.retain(|command| !matches!(command, Command::ListSessions));
        } else if failed_open
            && !follow
                .iter()
                .any(|command| matches!(command, Command::ListSessions))
        {
            follow.push(Command::ListSessions);
        }
        if let Some(result) = created
            && let Some(reply) = self.new_session_reply.take()
        {
            let result = result.and_then(|id| {
                if self.session() == Some(id.as_str()) {
                    Ok(id)
                } else {
                    Err("Dial did not activate the new chat".into())
                }
            });
            let _ = reply.send(result);
        }
        if self
            .presentation
            .as_ref()
            .is_some_and(|state| self.open_question().as_ref() != Some(state.question()))
        {
            self.settle_presentation(Err("That question is no longer open".into()));
        } else if let Some(result) = presentation_result {
            self.settle_presentation(result);
        }
        if handled_edit_error {
            self.model.toast = None; // The command caller reports its own awaited failure.
        }
        if let Some(result) = reconnected
            && let Some(reply) = self.reconnect_reply.take()
        {
            let result = result.and_then(|expected| {
                if expected
                    .as_deref()
                    .is_none_or(|id| self.session() == Some(id))
                {
                    Ok(())
                } else {
                    Err("The replacement engine did not activate the requested session".into())
                }
            });
            let _ = reply.send(result);
        }
        if self.busy_refusal.is_some() || retry_new_session {
            // The app retries in another engine; the refusal is not the user's error.
            self.model.toast = None;
        }
        follow.extend(self.next_edit());
        if self
            .local_load_failure
            .as_ref()
            .is_some_and(|failure| self.session() != Some(failure.session_id.as_str()))
        {
            self.local_load_failure = None;
        }
        if self.model.conversation.turn_running() {
            self.turn_ended = false;
            self.rejected_session = None;
        } else if was_running {
            self.turn_ended = true;
        } else if self.rejected_session.as_deref() != self.session() {
            self.rejected_session = None;
        }
        follow
    }

    pub(crate) fn owns(&self, id: &str) -> bool {
        self.session() == Some(id)
            || self
                .opening
                .as_ref()
                .is_some_and(|(wanted, _)| wanted == id)
    }

    pub fn opening_session(&self) -> bool {
        self.creating || self.opening.is_some()
    }

    /// Whether a call made for `expected` may reach this engine now. A session change still queued
    /// (`opening`, `creating`) refuses it, since the engine may already be on the new session.
    pub fn check_scope(&self, expected: Option<&str>) -> Result<(), String> {
        if self.opening_session() || self.session() != expected {
            return Err(SCOPE_CHANGED.into());
        }
        Ok(())
    }

    /// The session this engine refused to open while busy, once.
    pub fn take_busy_refusal(&mut self) -> Option<String> {
        self.busy_refusal.take()
    }

    /// The session id the engine confirmed missing (`not_found`) on resume, once.
    pub(crate) fn take_missing_resume(&mut self) -> Option<String> {
        self.missing_resume.take()
    }
    /// The session this tab is opening, if any.
    pub fn opening_id(&self) -> Option<&str> {
        self.opening.as_ref().map(|(id, _)| id.as_str())
    }

    pub fn local_load_failure(&self) -> Option<&LocalLoadFailure> {
        self.local_load_failure.as_ref()
    }

    /// The model being switched now (not one deferred until the current turn ends).
    pub fn loading_local_model(&self) -> Option<String> {
        let Command::SetModel {
            provider, model_id, ..
        } = &self.editing.as_ref()?.command
        else {
            return None;
        };
        if !self.model.prepare_local_model_supported
            || !crate::engine::managed_local_provider(provider)
        {
            return None;
        }
        Some(
            self.model
                .models
                .iter()
                .find(|row| &row.provider == provider && &row.model_id == model_id)
                .map_or_else(
                    || crate::model::display_model_name(model_id),
                    |row| row.label.clone(),
                ),
        )
    }

    pub fn transitioning(&self) -> bool {
        self.opening_session()
            || self.preset_reply.is_some()
            || self.queued_preset.is_some()
            || self.reconnect_reply.is_some()
            || self.turn_queued
            || self.compacting
            || self.editing.is_some()
            || !self.edits.is_empty()
    }

    fn busy(&self) -> bool {
        self.turn_queued || self.model.conversation.turn_running()
    }

    fn waiting(&self) -> bool {
        !self.model.conversation.pending_approvals().is_empty()
            || self.model.conversation.question().is_some()
    }

    /// Resolve only this engine's current turn. A queued dispatch has no request id yet,
    /// and must mask the last reply just as a new request does in Conversation.
    pub(crate) fn activity_state(&self) -> ActivityState {
        use crate::model::Connection;
        use ActivityState::*;
        let conversation = &self.model.conversation;
        if matches!(
            self.model.connection(),
            Connection::Ended | Connection::Failed(_)
        ) {
            Unknown
        } else if !conversation.pending_approvals().is_empty() {
            NeedsApproval
        } else if conversation.question().is_some() {
            NeedsAnswer
        } else if conversation.waiting_for_background() {
            WaitingForBackground
        } else if conversation.turn_running() {
            Running
        } else if self.turn_queued {
            Queued
        } else if self.rejected_session.is_some() {
            Failed
        } else {
            conversation
                .turn_outcome()
                .map_or(Idle, ActivityState::from_outcome)
        }
    }
}

/// Where a request to open a session goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The tab on screen can take it.
    Here,
    /// Tab `n` already has that session open: show it.
    Switch(usize),
    /// The tab on screen is busy: open it in a new engine.
    Spawn,
    /// The old worker has not finished releasing the journal yet.
    Closing,
    /// Another Dial process holds the session; resuming it would fork a copy.
    Elsewhere,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ActivityState {
    Queued,
    Running,
    WaitingForBackground,
    NeedsApproval,
    NeedsAnswer,
    Done,
    Failed,
    Cancelled,
    Unknown,
    Idle,
}

impl ActivityState {
    pub(crate) fn from_outcome(phase: &str) -> Self {
        match phase {
            "completed" | "answered" | "done" => Self::Done,
            "needs_input" => Self::NeedsAnswer,
            "failed" | "incomplete" | "blocked" => Self::Failed,
            "interrupted" | "cancelled" | "canceled" | "aborted" => Self::Cancelled,
            _ => Self::Unknown,
        }
    }

    pub(crate) fn waiting(self) -> bool {
        matches!(self, Self::NeedsApproval | Self::NeedsAnswer)
    }
}

/// What a session is doing in some tab, for the sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activity {
    pub title: String,
    pub(crate) state: ActivityState,
}

impl Activity {
    pub fn waiting(&self) -> bool {
        self.state.waiting()
    }

    pub fn running(&self) -> bool {
        self.waiting()
            || matches!(
                self.state,
                ActivityState::Queued
                    | ActivityState::Running
                    | ActivityState::WaitingForBackground
            )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoticeKind {
    Approval,
    Question,
    Finished,
}

#[derive(Debug, PartialEq, Eq)]
pub struct SessionNotice {
    pub session_id: String,
    pub kind: NoticeKind,
}

/// The open tabs; one is on screen.
pub struct Tabs {
    mux: dial_client::state::tabs::TabSet<Tab>,
    // The tab id distinguishes repeated retirements of the same journal.
    closing: HashMap<String, (u64, Weak<AtomicBool>)>,
}

impl Tabs {
    pub fn new(tab: Tab) -> Self {
        let mut mux = dial_client::state::tabs::TabSet::default();
        mux.push_active(tab);
        Self {
            mux,
            closing: HashMap::new(),
        }
    }

    pub fn active(&self) -> &Tab {
        self.mux
            .active_tab()
            .expect("Desktop always has an active tab")
    }

    pub fn active_mut(&mut self) -> &mut Tab {
        let index = self.active_index();
        &mut self.mux.tabs_mut()[index]
    }

    pub fn protects_work(&self) -> bool {
        self.iter().any(Tab::protects_work)
    }

    /// Number of sessions that closing this window would interrupt, including background tabs.
    pub(crate) fn active_session_count(&self) -> usize {
        self.mux
            .tabs()
            .iter()
            .filter(|tab| tab.protects_work() || tab.model.voice.prevents_restart())
            .count()
    }

    pub fn check_model_removal(&self, model: &str) -> Result<(), String> {
        if self.protects_work() {
            return Err("Wait for running sessions before removing a model.".into());
        }
        if self.iter().any(|tab| {
            tab.model
                .current_model
                .as_ref()
                .is_some_and(|current| current.model_id == model)
                || tab
                    .model
                    .models
                    .iter()
                    .any(|row| row.model_id == model && row.configured)
        }) {
            return Err("Switch away from this model and remove it from Dial’s configuration before deleting it.".into());
        }
        Ok(())
    }

    pub fn active_index(&self) -> usize {
        self.mux
            .active_index()
            .expect("Desktop always has an active tab")
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.mux.tabs().len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Tab> {
        self.mux.tabs().iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Tab> {
        self.mux.tabs_mut().iter_mut()
    }

    /// Every tab, for shutdown.
    pub fn into_tabs(self) -> Vec<Tab> {
        self.mux.into_tabs()
    }

    /// Where opening session `id` goes.
    pub fn route_resume(&self, id: &str) -> Route {
        match self.mux.session_index(id, Tab::owns) {
            Some(index) => Route::Switch(index),
            None if self
                .closing
                .get(id)
                .is_some_and(|(_, owner)| owner.strong_count() > 0) =>
            {
                Route::Closing
            }
            None if self
                .active()
                .model
                .sessions
                .iter()
                .any(|s| s.id == id && s.open_elsewhere) =>
            {
                Route::Elsewhere
            }
            None => self.route_new(),
        }
    }

    /// Where starting a fresh session goes.
    pub fn route_new(&self) -> Route {
        let tab = self.active();
        if tab.protects_work()
            || tab.model.voice.prevents_restart()
            || tab.model.voice.playback_pending()
            || matches!(
                tab.model.connection(),
                crate::model::Connection::Ended | crate::model::Connection::Failed(_)
            )
        {
            Route::Spawn
        } else {
            Route::Here
        }
    }

    /// Why sessions `ids` cannot be deleted from here: another tab is running one of them.
    pub fn delete_refusal(&self, ids: &[String]) -> Option<String> {
        self.mux
            .tabs()
            .iter()
            .enumerate()
            .find(|(index, tab)| *index != self.active_index() && ids.iter().any(|id| tab.owns(id)))
            .map(|(_, tab)| {
                format!(
                    "“{}” is still running; open it and stop it before deleting",
                    tab.model.title()
                )
            })
    }

    /// Each engine caches its own sidebar and may still be receiving an older page.
    pub fn sync_deletions(&mut self) {
        if self.mux.tabs().len() < 2 {
            return;
        }
        let deleted: HashSet<_> = self
            .mux
            .tabs()
            .iter()
            .flat_map(|t| t.model.deleted.iter().cloned())
            .collect();
        if deleted.is_empty() {
            return;
        }
        for tab in self.mux.tabs_mut() {
            tab.model.sessions.retain(|s| !deleted.contains(&s.id));
            tab.model.deleted.extend(deleted.iter().cloned());
        }
    }

    /// Show tab `index`.
    pub fn switch(&mut self, index: usize) {
        if index != self.active_index() && index < self.mux.tabs().len() {
            // Keep the sidebar until the newly visible engine refreshes its list.
            self.mux.tabs_mut()[index].model.sessions = self.active().model.sessions.clone();
        }
        if let Some(tab) = self.mux.select(index) {
            tab.alerted = false;
        }
    }

    /// Add `tab` and show it. It starts with the sidebar the user was looking at.
    pub fn open(&mut self, mut tab: Tab) {
        if tab.model.sessions.is_empty() {
            tab.model.sessions = self.active().model.sessions.clone();
        }
        self.mux.push_active(tab);
    }

    /// Spawn a fresh worker tab and make it active, optionally resuming `resume` on connect.
    pub fn open_worker(
        &mut self,
        spawn: &dyn Fn() -> Option<Engine>,
        resume: Option<String>,
        preview_notice: &str,
    ) -> Result<(), String> {
        let engine = spawn().ok_or_else(|| preview_notice.to_owned())?;
        let mut tab = Tab::new(Model::starting(), Some(engine));
        if let Some(id) = resume {
            tab.enqueue_resume_fallback(id)?;
        }
        self.open(tab);
        Ok(())
    }

    /// Replace the active tab with a fresh engine, preserving its reconnect target, sidebar list,
    /// and unbound draft. Returns `(retired_tab, reconnect_target, optional_confirm_rx)`.
    pub fn reconnect_active(
        &mut self,
        spawn_after: impl FnOnce(Option<Weak<AtomicBool>>) -> Option<Engine>,
        confirm: bool,
        preview_notice: &str,
    ) -> Result<ReconnectOutcome, String> {
        let active = self.active_mut();
        if active.protects_work() {
            return Err("Wait for the current session to finish before reconnecting".into());
        }
        let target = active.reconnect_target().map(str::to_owned);
        let previous = active.engine.as_ref().map(Engine::lifetime);
        let engine = spawn_after(previous).ok_or_else(|| preview_notice.to_owned())?;
        let mut tab = Tab::new(Model::starting(), Some(engine));
        if let Some(id) = target.clone() {
            tab.restore_on_connect(id)?;
        }
        let reply = confirm.then(|| tab.confirm_reconnect());
        tab.model.sessions = active.model.sessions.clone();
        if target.is_none() {
            tab.inherit_unbound_draft(active);
        }
        let old = std::mem::replace(active, tab);
        Ok((old, target, reply))
    }

    /// Retry a busy-engine refusal without replacing a worker that still owns a session.
    /// Returns an error message only if fallback failed.
    pub fn retry_busy_refusal(
        &mut self,
        spawn: &dyn Fn() -> Option<Engine>,
        allow_work: bool,
        preview_notice: &str,
    ) -> Option<String> {
        let refused = self.active_mut().take_busy_refusal();
        for tab in self.iter_mut() {
            tab.take_busy_refusal();
        }
        let new_session_error = self.retry_new_session_refusals(spawn, allow_work, preview_notice);
        let Some(id) = refused else {
            return new_session_error;
        };
        let result = match self.route_resume(&id) {
            Route::Switch(index) => {
                self.switch(index);
                Ok(())
            }
            Route::Here | Route::Spawn if allow_work => {
                self.open_worker(spawn, Some(id), preview_notice)
            }
            Route::Here | Route::Spawn => {
                Err("Dial Desktop is restarting; try again after restart".into())
            }
            Route::Closing | Route::Elsewhere => {
                Err("That session is in use; try opening it again in a moment".into())
            }
        };
        result
            .err()
            .map(|error| format!("Could not open the session: {error}"))
            .or(new_session_error)
    }

    fn retry_new_session_refusals(
        &mut self,
        spawn: &dyn Fn() -> Option<Engine>,
        allow_work: bool,
        preview_notice: &str,
    ) -> Option<String> {
        let mut failure = None;
        for index in 0..self.mux.tabs().len() {
            let shown = index == self.active_index();
            let tab = &mut self.mux.tabs_mut()[index];
            let Some(NewSessionAttempt::NeedsWorker { refusal, setup }) = tab
                .new_session_attempt
                .take_if(|attempt| matches!(attempt, NewSessionAttempt::NeedsWorker { .. }))
            else {
                continue;
            };
            let reply = tab.new_session_reply.take();
            if !shown && reply.is_none() {
                continue;
            }
            let setup = tab.setup_for_worker(setup);
            if let Some(engine) = allow_work.then(spawn).flatten() {
                let fresh = match Tab::starting_session(engine, setup, reply) {
                    Ok(fresh) => fresh,
                    Err(error) => {
                        failure = Some(error);
                        continue;
                    }
                };
                if shown {
                    self.open(fresh);
                } else {
                    self.add_background(fresh);
                }
            } else {
                let detail = if allow_work {
                    preview_notice
                } else {
                    "Dial Desktop is restarting; try again after restart"
                };
                let error = format!("Could not start a new chat: {refusal} ({detail})");
                if let Some(reply) = reply {
                    let _ = reply.send(Err(error));
                } else {
                    failure = Some(error);
                }
            }
        }
        failure
    }

    /// Start a new session in this project: spawn a fresh worker if the active tab is busy, or
    /// enqueue `Command::NewSession` on the active tab otherwise. `spawn` starts a worker that
    /// defers its own session, since `setup` replaces it.
    pub fn start_new_session(
        &mut self,
        only_if_idle: bool,
        setup: NewSessionSetup,
        spawn: &dyn Fn() -> Option<Engine>,
        preview_notice: &str,
        reply: Option<NewSessionReply>,
    ) -> Result<(), String> {
        if only_if_idle && self.active().protects_work() {
            return Err("Finish the chat’s current work before moving it".into());
        }
        if self.active().opening_session() {
            return Err("Wait for the conversation to open".into());
        }
        if self.route_new() == Route::Spawn {
            let setup = self.active().setup_for_worker(setup);
            let engine = spawn().ok_or_else(|| preview_notice.to_owned())?;
            self.open(Tab::starting_session(engine, setup, reply)?);
            return Ok(());
        }
        let tab = self.active_mut();
        tab.enqueue(Command::NewSession(setup.clone()))?;
        tab.new_session_attempt = (!only_if_idle).then_some(NewSessionAttempt::RetryOnBusy(setup));
        tab.new_session_reply = reply;
        Ok(())
    }

    /// Forking switches the receiving worker to the new chat. Never send it to a worker that
    /// still has foreground work to protect, and never duplicate a source still doing work.
    pub fn duplicate_session(
        &mut self,
        session_id: String,
        spawn: impl FnOnce() -> Option<Engine>,
        preview_notice: &str,
    ) -> Result<(), String> {
        match self.route_resume(&session_id) {
            Route::Switch(index) if self.mux.tabs()[index].protects_work() => {
                return Err("Wait for that chat to finish before duplicating".into());
            }
            Route::Closing => {
                return Err("That chat is still closing. Try again in a moment.".into());
            }
            // The engine copies a chat another process holds from its saved history.
            _ => {}
        }
        let command = Command::ForkSession(session_id);
        if self.route_new() == Route::Spawn {
            let engine = spawn().ok_or_else(|| preview_notice.to_owned())?;
            let mut tab = Tab::new(Model::starting(), Some(engine));
            tab.enqueue(command)?;
            self.open(tab);
        } else {
            self.active_mut().enqueue(command)?;
        }
        Ok(())
    }

    /// Route a background prompt to `session_id`: enqueue on an existing local tab or spawn a
    /// background worker that resumes `session_id` before sending.
    pub fn send_background(
        &mut self,
        session_id: String,
        build: impl FnOnce(bool) -> Command,
        spawn: &dyn Fn() -> Option<Engine>,
        preview_notice: &str,
        open_elsewhere: &str,
    ) -> Result<(), String> {
        match self.route_resume(&session_id) {
            Route::Switch(index) => {
                let tab = self.get_mut(index).ok_or("That session closed")?;
                if tab.protects_work() || !tab.model.can_send() {
                    // `savedTypes.ts` recognizes this wording and holds the save until the turn ends.
                    return Err(
                        "Dial is still working on the last one; try again when it finishes".into(),
                    );
                }
                let structured = tab.model.type_context_supported;
                tab.enqueue(build(structured))
            }
            Route::Closing => Err("Dial is just finishing up; try again in a moment".into()),
            Route::Elsewhere => Err(open_elsewhere.into()),
            Route::Here | Route::Spawn => {
                let engine = spawn().ok_or_else(|| preview_notice.to_owned())?;
                let mut tab = Tab::new(Model::starting(), Some(engine));
                tab.enqueue(Command::Resume(session_id))?;
                tab.enqueue(build(false))?;
                self.add_background(tab);
                Ok(())
            }
        }
    }

    /// Add `tab` behind the one on screen: it works in the background and closes when done.
    pub fn add_background(&mut self, mut tab: Tab) {
        if tab.model.sessions.is_empty() {
            tab.model.sessions = self.active().model.sessions.clone();
        }
        self.mux.push_background(tab);
    }

    pub(crate) fn position(&self, predicate: impl FnMut(&Tab) -> bool) -> Option<usize> {
        self.iter().position(predicate)
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut Tab> {
        self.mux.tabs_mut().get_mut(index)
    }

    /// Detach an idle tab after its replacement is on screen (or if it was already in the
    /// background). The caller shuts it down before removing its journal.
    pub(crate) fn detach_background(&mut self, index: usize) -> Tab {
        assert_ne!(index, self.active_index());
        let tab = self
            .mux
            .remove(index)
            .expect("background tab index must exist");
        if let Some(id) = tab.session() {
            let lifetime = tab
                .engine
                .as_ref()
                .map_or_else(|| Arc::downgrade(&tab.lifetime), Engine::lifetime);
            self.closing.insert(id.to_owned(), (tab.id, lifetime));
        }
        tab
    }

    /// Close background tabs with nothing left to do and return them for shutdown.
    #[cfg(test)]
    pub fn close_idle(&mut self) -> Vec<Tab> {
        self.close_idle_except(&[])
    }

    pub fn close_idle_except(&mut self, retained: &[u64]) -> Vec<Tab> {
        let mut released = Vec::new();
        self.closing.retain(|id, (tab, owner)| {
            let alive = owner.strong_count() > 0;
            if !alive {
                released.push((id.clone(), *tab));
            }
            alive
        });
        let mut closed = Vec::new();
        let mut index = 0;
        while index < self.mux.tabs().len() {
            if index != self.active_index()
                && !retained.contains(&self.mux.tabs()[index].id)
                && !self.mux.tabs()[index].protects_work()
                && !self.mux.tabs()[index].model.voice.playback_pending()
                // Closing the engine would end the watch it is waiting on.
                && !self.mux.tabs()[index].model.conversation.watching()
            {
                closed.push(self.detach_background(index));
            } else {
                index += 1;
            }
        }
        for tab in self.mux.tabs_mut() {
            for (id, retired) in &released {
                tab.model.mask_retiring_session(id, *retired);
            }
            for (id, (retiring, _)) in &self.closing {
                tab.model.mask_retiring_session(id, *retiring);
            }
            if !released.is_empty()
                && let Some(engine) = &tab.engine
            {
                engine.send(Command::ListSessionsAfterRetirement(released.clone()));
            }
        }
        closed
    }

    /// Messages for things that happened in background tabs since `before`, which holds each
    /// tab's busy state from before the latest updates.
    /// Tabs in `quiet` work for Companion and report there instead.
    pub fn background_news(&mut self, before: &[bool], quiet: &[u64]) -> Vec<String> {
        let mut news = Vec::new();
        let active = self.active_index();
        for (index, tab) in self.iter_mut().enumerate() {
            if index == active || quiet.contains(&tab.id) {
                continue;
            }
            let title = tab.model.title();
            let state = tab.activity_state();
            if before.get(index) == Some(&true) && !tab.busy() {
                match state {
                    ActivityState::Unknown
                        if matches!(
                            tab.model.connection(),
                            crate::model::Connection::Ended | crate::model::Connection::Failed(_)
                        ) =>
                    {
                        news.push(format!("“{title}” lost its engine connection"));
                    }
                    ActivityState::Done => news.push(format!("“{title}” finished")),
                    ActivityState::Failed => news.push(format!("“{title}” failed")),
                    ActivityState::Cancelled => news.push(format!("“{title}” stopped")),
                    _ => {}
                }
            }
            if state.waiting() && !tab.alerted {
                news.push(format!("“{title}” is waiting for you"));
            }
            tab.alerted = state.waiting();
        }
        news
    }

    /// Each tab's busy state, to pass to [`Tabs::background_news`] after the next updates.
    pub fn busy_states(&self) -> Vec<bool> {
        self.iter().map(Tab::busy).collect()
    }

    /// Native alerts are emitted only for new requests and live-to-idle turns, not on every poll.
    pub fn session_notices(&mut self) -> Vec<SessionNotice> {
        let mut notices = Vec::new();
        for tab in self.mux.tabs_mut() {
            let turn_ended = std::mem::take(&mut tab.turn_ended);
            let Some(session_id) = tab.session().map(str::to_owned) else {
                continue;
            };
            if !matches!(
                tab.model.connection,
                Some(crate::model::Connection::Live { .. })
            ) {
                tab.notified.clear();
                continue;
            }
            let conversation = &tab.model.conversation;
            let mut pending = HashSet::new();
            for approval in conversation.pending_approvals() {
                pending.insert((NoticeKind::Approval, approval.request.approval_id.clone()));
            }
            if let Some(id) = conversation
                .question()
                .and_then(|question| question["question_id"].as_str())
            {
                pending.insert((NoticeKind::Question, id.to_owned()));
            }
            for kind in [NoticeKind::Approval, NoticeKind::Question] {
                if pending
                    .difference(&tab.notified)
                    .any(|(new, _)| *new == kind)
                {
                    notices.push(SessionNotice {
                        session_id: session_id.clone(),
                        kind,
                    });
                }
            }
            tab.notified = pending;
            if turn_ended && tab.activity_state() == ActivityState::Done {
                notices.push(SessionNotice {
                    session_id,
                    kind: NoticeKind::Finished,
                });
            }
        }
        notices
    }

    /// What each open session is doing, by session id.
    pub fn activity(&self) -> HashMap<String, Activity> {
        self.mux
            .tabs()
            .iter()
            .filter_map(|tab| {
                let id = tab.session()?;
                Some((
                    id.to_owned(),
                    Activity {
                        title: tab.model.title(),
                        state: tab.activity_state(),
                    },
                ))
            })
            .collect()
    }
}
