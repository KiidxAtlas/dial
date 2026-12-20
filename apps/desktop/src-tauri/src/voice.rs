//! Hands-free voice mode, like a phone call with the agent.
//!
//! The engine owns the microphone for the whole live session: it hears, recognizes, queues and
//! speaks. Desktop starts, mutes and stops the session and renders its state from engine
//! events (`live_listening`, `live_level`, `live_hearing`, `live_utterance`, `live_queue`,
//! `live_transcript`, `live_turn_done`, `live_speech`). It never asks the engine to listen.
//! Speech that steers a running turn (`live_utterance` with `steered`) and Companion's
//! `live_side_reply` to it are shown in the conversation by the model, not tracked here.

use crate::engine::Command;
use serde::Serialize;
use serde_json::Value;

#[cfg(test)]
mod tests;

/// Asked of the agent while voice mode is on, unless the user set `voice.live.instructions`.
pub const SPOKEN_STYLE: &str = "You are talking with the user out loud; your final answer is \
spoken. Sound like a person on a call: lead with the answer, use contractions and everyday words, \
and keep most replies to two to four short sentences. Say the one or two things that matter, not \
everything you checked. Describe file paths, IDs, commands and long numbers instead of reading \
them out, unless asked. No Markdown, tables, code blocks or lists unless asked. Don't open by \
recapping or grading their message, and don't end every reply with an offer or a question; ask \
only when you need an answer. Keep working with tools as usual.";

/// Where the conversation is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    #[default]
    Off,
    /// `live_start` sent.
    Starting,
    /// Capture requested, but the worker has not confirmed samples yet.
    Waiting,
    /// The microphone is open and nothing else is happening.
    Listening,
    /// The agent is working on what it heard.
    Thinking,
    /// Something is being read aloud.
    Speaking,
    /// The microphone is closed (by the user, or because it failed).
    Paused,
}

/// A capture worker is requested, but no samples from it are confirmed yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MicPending {
    Opening,
    Recovering,
}

#[derive(Debug, Default)]
pub struct Voice {
    pub phase: Phase,
    /// Replies are shown as text instead of read aloud.
    pub muted: bool,
    // A widget may choose text replies before the engine acknowledges live_start.
    startup_mute: Option<bool>,
    /// What the microphone last heard and sent.
    pub heard: Option<String>,
    /// Why the microphone closed, when it was not the user's choice.
    pub problem: Option<String>,
    /// The microphone level, 0 to 100 on a perceptual scale.
    pub level: u8,
    /// Recent voiced activity in a confirmed utterance, not the endpoint wait.
    pub hearing: bool,
    capturing_utterance: Option<u64>,
    pub speech_preview: Option<String>,
    pub held_token: Option<String>,
    /// Something is being read aloud: a reply, an update, or one asked for with "Read aloud".
    pub reading: bool,
    /// Model speech lanes still draining, including the gaps while a clip is synthesized.
    speech_lanes: usize,
    /// The session microphone is open.
    pub listening: bool,
    pub mic_pending: Option<MicPending>,
    pub mic_attempt: Option<u64>,
    pub source: Option<String>,
    /// This live session accepts only a wake phrase and its request.
    pub wake_word: bool,
    /// Only the physical shortcut may reopen this session's microphone.
    pub push_to_talk: bool,
    /// A wake phrase without a request opened the engine's follow-up window.
    pub wake_active: bool,
    /// Tentative local recognition only. Never part of `heard` or the turn queue.
    wake_preview: Option<(u64, String)>,
    /// Changes when this tab starts, stops or resets a capture session.
    capture_generation: u64,
    /// Heard speech waiting, in order, to be sent once Dial is free.
    pub queued: Vec<String>,
    /// `live_stop` submitted but not acknowledged.
    stopping: bool,
    /// The heard utterance whose turn is running.
    turn: Option<u64>,
    /// An update read with [`Voice::announce`] is playing.
    announcing: bool,
    /// Heard utterances that had to wait for Dial (reported `queued`), until their turn starts.
    waited: Vec<u64>,
    /// Capture ended but the recognized words have not started or joined a turn yet.
    pending_utterances: std::collections::HashSet<u64>,
}

impl Voice {
    pub fn active(&self) -> bool {
        self.phase != Phase::Off
    }

    pub fn capture_requested(&self) -> bool {
        self.listening || self.mic_pending.is_some()
    }

    pub fn reopening(&mut self) {
        if self.active() && !self.capture_requested() {
            self.mic_pending = Some(MicPending::Opening);
            self.problem = None;
            self.settle();
        }
    }

    pub fn stopping(&self) -> bool {
        self.stopping
    }

    pub fn prevents_restart(&self) -> bool {
        self.active() || self.stopping
    }

    pub fn wake_standby(&self) -> bool {
        self.wake_word && self.listening && !self.wake_active
    }

    pub fn capture_generation(&self) -> u64 {
        self.capture_generation
    }

    pub fn hearing_id(&self) -> Option<u64> {
        self.capturing_utterance
    }

    pub fn accepts_image(&self, id: u64) -> bool {
        matches!(
            self.phase,
            Phase::Listening | Phase::Thinking | Phase::Speaking
        ) && !self.stopping
            && self.listening
            && (self.capturing_utterance == Some(id) || self.pending_utterances.contains(&id))
    }

    pub fn wake_changed(&mut self, active: bool) {
        self.wake_active = self.wake_word && self.listening && active;
        self.wake_preview = None;
    }

    pub fn preview_wake(&mut self, id: u64, text: &str) {
        if self.wake_active
            && self
                .wake_preview
                .as_ref()
                .is_none_or(|(last, _)| id >= *last)
        {
            self.wake_preview = Some((id, text.trim().to_owned()));
        }
    }

    pub fn wake_preview(&self) -> Option<&str> {
        self.wake_preview
            .as_ref()
            .map(|(_, text)| text.as_str())
            .filter(|text| !text.is_empty())
    }

    /// Playback outlives the turn that queued it, including synthesis between clips.
    pub fn playback_pending(&self) -> bool {
        self.reading || self.speech_lanes != 0
    }

    /// Nothing in voice mode would be talked over or delayed by another turn on this engine:
    /// speech said during that turn is queued by the engine, never lost.
    pub fn idle_for_notice(&self) -> bool {
        if self.speech_lanes != 0 {
            return false;
        }
        if !self.active() {
            return !self.stopping;
        }
        !self.stopping
            && !self.wake_active
            && matches!(self.phase, Phase::Listening | Phase::Paused)
            && self.capturing_utterance.is_none()
            && self.pending_utterances.is_empty()
            && !self.reading
            && !self.announcing
            && self.turn.is_none()
            && self.queued.is_empty()
    }

    /// Read a short update (a delegated session finished or needs the user) aloud. The
    /// microphone stays open, so talking over it stops it like a reply. `None` while replies are
    /// muted, something is already being read, or the user is talking.
    pub fn announce(&mut self, text: &str) -> Option<Command> {
        (self.active()
            && self.phase != Phase::Starting
            && !self.muted
            && !self.stopping
            && !self.announcing
            && !self.reading
            && self.speech_lanes == 0
            && self.capturing_utterance.is_none())
        .then(|| {
            self.announcing = true;
            self.reading = true;
            self.settle();
            Command::LiveSpeak(Some(text.to_owned()))
        })
    }

    /// The update from [`Voice::announce`] started or stopped being read (or failed to).
    pub fn announcement_speech(&mut self, speaking: bool) {
        if !self.announcing {
            return;
        }
        self.reading = speaking;
        self.announcing = speaking;
        self.settle();
    }

    pub fn stopped(&mut self) {
        self.stopping = false;
    }

    /// Start voice mode, or reopen a closed microphone. `instructions` go to `live_start`.
    #[cfg(test)]
    pub fn start(&mut self, instructions: Option<String>) -> Option<Command> {
        self.start_with_wake_word(instructions, false)
    }

    pub fn start_with_wake_word(
        &mut self,
        instructions: Option<String>,
        wake_word: bool,
    ) -> Option<Command> {
        match self.phase {
            Phase::Off if !self.stopping => {
                *self = Self {
                    phase: Phase::Starting,
                    mic_pending: Some(MicPending::Opening),
                    wake_word,
                    capture_generation: self.capture_generation.wrapping_add(1),
                    speech_lanes: self.speech_lanes,
                    ..Self::default()
                };
                Some(Command::LiveStart {
                    instructions,
                    muted: None,
                    client_context: None,
                    identity_context: None,
                    resolve_voice_identity: wake_word,
                    wake_word,
                    wake_chats: vec![],
                })
            }
            Phase::Paused if !self.stopping && !self.push_to_talk => {
                self.problem = None;
                Some(Command::LiveMicrophone(true))
            }
            _ => None,
        }
    }

    /// The keyboard shortcut interrupts playback first. Panel buttons instead send
    /// an explicit intent so a phase change in flight cannot toggle capture.
    pub fn tap(&mut self) -> Option<Command> {
        if self.phase == Phase::Speaking {
            return Some(Command::LiveSpeak(None));
        }
        self.microphone(!self.capture_requested())
    }

    pub fn send_held(&self, token: String) -> Option<Command> {
        (self.active()
            && self.listening
            && self.mic_pending.is_none()
            && !self.stopping
            && !self.wake_word
            && !self.push_to_talk
            && self.hearing_id().is_some()
            && self.speech_preview.is_some()
            && self.held_token.as_ref() == Some(&token))
        .then_some(Command::LiveSendHeld(token))
    }

    pub fn microphone(&self, open: bool) -> Option<Command> {
        (matches!(
            self.phase,
            Phase::Waiting | Phase::Listening | Phase::Paused | Phase::Speaking | Phase::Thinking
        ) && !self.stopping
            && !self.push_to_talk
            && self.capture_requested() != open)
            .then_some(Command::LiveMicrophone(open))
    }

    /// Mute (or unmute) spoken replies. The microphone keeps listening.
    pub fn mute(&mut self, muted: bool) -> Option<Command> {
        if self.phase == Phase::Starting {
            self.startup_mute = Some(muted);
            self.muted = muted;
            return None;
        }
        self.active().then(|| {
            self.muted = muted;
            Command::LiveMute(muted)
        })
    }

    /// End voice mode; the engine closes the microphone and drops speech not yet sent. A turn
    /// already running continues.
    pub fn stop(&mut self) -> Vec<Command> {
        if !self.active() {
            return Vec::new();
        }
        *self = Self {
            stopping: true,
            capture_generation: self.capture_generation.wrapping_add(1),
            speech_lanes: self.speech_lanes,
            ..Self::default()
        };
        vec![Command::LiveStop]
    }

    /// Close the microphone without interrupting replies already being read aloud.
    pub fn stop_listening(&mut self) -> Vec<Command> {
        let reading = self.reading;
        let mut commands = self.stop();
        commands.fill(Command::LiveStopListening);
        self.reading = reading;
        commands
    }

    /// The connection ended, and the engine's live session with it.
    pub fn reset(&mut self) {
        *self = Self {
            capture_generation: self.capture_generation.wrapping_add(1),
            ..Self::default()
        };
    }

    /// Stop the turn started from what was heard, because it was misheard. The microphone stays
    /// open and anything said since stays queued.
    pub fn cancel(&mut self, turn_running: bool) -> Option<Command> {
        (self.phase == Phase::Thinking && self.turn.is_some() && turn_running).then(|| {
            self.turn = None;
            self.problem = None;
            self.settle();
            Command::Abort
        })
    }

    /// `live_start` answered.
    pub fn started(&mut self, result: Result<&Value, String>) -> Vec<Command> {
        if self.phase != Phase::Starting {
            return Vec::new();
        }
        match result {
            Ok(session) => {
                let engine_muted = session["muted"].as_bool().unwrap_or_default();
                // The ACK reports intent, not audio. Only live_listening confirms samples,
                // and may already have arrived (including failure or recovery).
                self.muted = self.startup_mute.take().unwrap_or(engine_muted);
                if session["listening"] != true && self.mic_pending == Some(MicPending::Opening) {
                    self.mic_pending = None;
                    self.problem = Some("Update the Dial engine to talk hands-free".into());
                }
                self.phase = Phase::Listening;
                self.settle();
                let mut commands = Vec::new();
                if self.muted != engine_muted {
                    commands.push(Command::LiveMute(self.muted));
                }
                commands
            }
            Err(error) => {
                self.listening_changed(false, Some("error"), Some(&error));
                self.wake_word = false;
                self.push_to_talk = false;
                self.phase = Phase::Off;
                Vec::new()
            }
        }
    }

    /// `live_listening`: the session microphone opened or closed.
    pub fn listening_changed(
        &mut self,
        listening: bool,
        reason: Option<&str>,
        message: Option<&str>,
    ) {
        // A restart may report the old worker closing before acknowledging this start.
        if !self.active() || (self.phase == Phase::Starting && reason == Some("restarted")) {
            return;
        }
        self.mic_pending =
            (!listening && reason == Some("recovering")).then_some(MicPending::Recovering);
        self.mic_attempt = None;
        self.listening = listening;
        self.source = None;
        if listening {
            self.problem = None;
        } else {
            self.wake_changed(false);
            self.hearing = false;
            self.capturing_utterance = None;
            self.speech_preview = None;
            self.held_token = None;
            self.pending_utterances.clear();
            self.level = 0;
            self.problem =
                (reason == Some("error")).then(|| hint(message.unwrap_or("the microphone closed")));
        }
        self.settle();
    }

    /// `live_level`: the microphone level. `rms` near 0.25 is loud speech.
    pub fn heard_level(&mut self, rms: f64, speech: bool) {
        if self.active() && self.listening {
            self.level = ((rms.max(0.0) / 0.25).sqrt().min(1.0) * 100.0).round() as u8;
            self.hearing = self.capturing_utterance.is_some() && speech;
        }
    }

    /// `live_hearing`: an utterance began or ended.
    pub fn hearing_changed(&mut self, id: u64, hearing: bool) {
        if self.active() && self.listening {
            if hearing {
                // Older captures can drain after the mic has reopened.
                if self.capturing_utterance.is_none_or(|current| current <= id) {
                    self.capturing_utterance = Some(id);
                    self.speech_preview = None;
                    self.held_token = None;
                    self.hearing = true;
                }
            } else if self.capturing_utterance == Some(id) {
                self.capturing_utterance = None;
                self.speech_preview = None;
                self.held_token = None;
                self.hearing = false;
                self.level = 0;
            }
        }
    }

    pub fn hearing_utterance(&mut self, id: u64) {
        if self.active() && self.listening {
            self.pending_utterances.insert(id);
        }
    }

    pub fn utterance_resolved(&mut self, id: u64) {
        self.pending_utterances.remove(&id);
    }

    /// `live_queue`: heard speech waiting to be sent, in order.
    pub fn queue_changed(&mut self, queued: Vec<String>) {
        if self.active() {
            self.queued = queued;
            self.settle();
        }
    }

    /// `live_utterance`: speech was heard and recognized; `queued` when it must wait for Dial.
    pub fn utterance(&mut self, utterance: u64, queued: bool) {
        if self.active() && queued && !self.waited.contains(&utterance) {
            self.waited.push(utterance);
        }
    }

    /// `live_transcript` for heard speech: its turn started. Returns whether it repeats what
    /// was heard last; noise recognized as words tends to come back as the same phrase, so the
    /// caller stops a repeat instead of answering it again. Speech that waited in the queue is
    /// the user's next request, never treated as a repeat.
    pub fn transcript(&mut self, utterance: u64, text: &str) -> bool {
        self.utterance_resolved(utterance);
        let waited = self.waited.iter().position(|id| *id == utterance);
        let was_queued = waited.map(|i| self.waited.remove(i)).is_some();
        if !self.active() {
            return false;
        }
        let repeated = !self.wake_word
            && !was_queued
            && self
                .heard
                .as_deref()
                .is_some_and(|last| same_words(last, text));
        self.heard = Some(text.to_owned());
        self.turn = Some(utterance);
        self.problem = None;
        if repeated {
            self.problem = Some("Heard the same thing twice, so that turn was stopped".into());
        }
        self.settle();
        repeated
    }

    /// `live_turn_done`: the turn started from heard speech finished.
    pub fn turn_done(&mut self, utterance: u64, result: Result<&Value, String>) {
        if self.turn != Some(utterance) {
            return;
        }
        self.turn = None;
        if let Err(error) = result
            && !error.contains("cancelled")
            && !error.contains("aborted")
        {
            self.problem = Some(format!("Couldn't answer the voice message: {error}"));
        }
        self.settle();
    }

    pub fn speech_queue_changed(&mut self, delta: i64) {
        match delta {
            1 => self.speech_lanes = self.speech_lanes.saturating_add(1),
            -1 => self.speech_lanes = self.speech_lanes.saturating_sub(1),
            _ => {}
        }
    }

    /// `live_speech`: something started or stopped being read aloud.
    /// Also tracks "Read aloud" outside voice mode.
    pub fn speech(&mut self, speaking: bool) {
        self.reading = speaking;
        if !speaking {
            self.announcing = false;
        }
        self.settle();
    }

    /// The phase follows from what the engine reported.
    fn settle(&mut self) {
        if matches!(self.phase, Phase::Off | Phase::Starting) {
            return;
        }
        self.phase = if self.reading {
            Phase::Speaking
        } else if self.turn.is_some() {
            Phase::Thinking
        } else if self.listening {
            Phase::Listening
        } else if self.mic_pending.is_some() {
            Phase::Waiting
        } else {
            Phase::Paused
        };
    }
}

const NOT_CAUGHT: &str = "No speech detected. Check the microphone input";
const NOT_RECOGNIZED: &str =
    "Heard speech but couldn't recognize the words. Try again or check Settings → Voice";

/// A recording failure as the next thing to try.
fn hint(error: &str) -> String {
    let lower = error.to_lowercase();
    if lower.contains("wake-word standby unavailable")
        && (lower.contains("requires speech recognition to be enabled")
            || lower.contains("mlx whisper model setup is incomplete")
            || needs_setup(&lower))
    {
        return "Click the Companion microphone to finish dictation setup for wake-word standby."
            .into();
    }
    if lower.contains("voice.stt.enabled") {
        "Turn on Dictation with Set up voice to talk to Dial".into()
    } else if lower.contains("no api key for") {
        format!(
            "The recognition backend needs an audio API key. Choose Set up voice to use local dictation instead. ({error})"
        )
    } else if lower.contains("no speech detected") || lower.contains("too short") {
        NOT_CAUGHT.into()
    } else if lower.contains("transcription backend returned no text") {
        NOT_RECOGNIZED.into()
    } else if lower.contains("no microphone audio") || lower.contains("permission") {
        "No microphone audio. Check the input device and Dial's microphone permission".into()
    } else if needs_setup(&lower) {
        "Voice needs a working speech recognizer. Choose Set up voice to repair local dictation."
            .into()
    } else {
        error.to_owned()
    }
}

/// Whether a (lowercased) voice failure reads as a missing speech-to-text or read-aloud tool.
fn needs_setup(lower: &str) -> bool {
    let tool = [
        "whisper",
        "piper",
        "espeak",
        "ffmpeg",
        "sox",
        "speech-to-text",
        "transcrib",
    ]
    .iter()
    .any(|t| lower.contains(t));
    let missing = [
        "not installed",
        "not found",
        "no such file",
        "missing",
        "cannot find",
        "is not set up",
        "does not exist",
        "needs voice.stt.whisper_cpp_model",
        "no speech-to-text backend:",
    ]
    .iter()
    .any(|m| lower.contains(m));
    tool && missing
}

/// The same words, ignoring case and punctuation.
fn same_words(a: &str, b: &str) -> bool {
    let words = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let a = words(a);
    !a.is_empty() && a == words(b)
}
