//! Hands-free voice mode, like a phone call with the agent.
//!
//! The engine records, recognizes and speaks; this only sequences its live voice requests:
//! `live_start`, then `live_listen` (one utterance, run as a turn) and, once the reply has been
//! read aloud (`live_speech` false), `live_listen` again. Companion can also request another
//! listen after silence or a recoverable recognition failure.

use crate::engine::Command;
use dial_client::RequestId;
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
    /// The microphone is recording one utterance.
    Listening,
    /// The agent is working on what it heard.
    Thinking,
    /// The reply is being read aloud.
    Speaking,
    /// Waiting for the user to tap to talk (after a stop, silence or a failure).
    Paused,
}

#[derive(Debug, Default)]
pub struct Voice {
    pub phase: Phase,
    pub muted: bool,
    // A widget may choose text replies before the engine acknowledges live_start.
    startup_mute: Option<bool>,
    /// What the microphone last heard.
    pub heard: Option<String>,
    /// Why voice mode paused, when it was not the user's choice.
    pub problem: Option<String>,
    /// The microphone while listening, 0 to 100 on a perceptual scale.
    pub level: u8,
    /// The engine is recording an utterance (it detected speech that has not ended).
    pub hearing: bool,
    /// Something is being read aloud: a voice reply or one asked for with "Read aloud".
    pub reading: bool,
    /// `live_stop` submitted but not acknowledged; a preceding listen may still become a turn.
    stopping: bool,
    /// The `live_listen` request in flight; kept after a stop so its late reply is recognized.
    listen: Option<RequestId>,
    /// Engine-owned recording waiting for its transcript, possibly while the old turn finishes.
    barge_in: Option<RequestId>,
    /// That request's speech was recognized, so it now runs as a turn the conversation shows.
    transcribed: bool,
    /// The reply to the current utterance finished being read aloud.
    spoke: bool,
    /// A hands-free `live_listen` was queued after a pause and not yet requested.
    relisten: bool,
    /// A short update (a delegated session finished or needs the user) is being read aloud
    /// between utterances; the microphone stays closed until it ends.
    announcing: bool,
    /// An idle recording was ended to make room for that update; listen again after it.
    resume_after_announcement: bool,
    /// The next `live_listen` keeps the microphone open while the voice turn runs.
    monitor_wanted: bool,
    /// That request, until the engine answers whether the microphone is open.
    monitor: Option<RequestId>,
    /// The microphone is open while a turn runs: speech stops playback, never the turn.
    pub monitoring: bool,
    /// What the user said while the turn ran, shown as queued until it is sent after it.
    pub queued: Option<String>,
}

impl Voice {
    pub fn active(&self) -> bool {
        self.phase != Phase::Off
    }

    pub fn prevents_restart(&self) -> bool {
        self.active() || self.listen.is_some() || self.barge_in.is_some() || self.stopping
    }

    /// A wake-up uses the same engine as live capture. Never stop or race a pending listen.
    pub fn idle_for_notice(&self) -> bool {
        matches!(self.phase, Phase::Off | Phase::Paused)
            && self.listen.is_none()
            && self.barge_in.is_none()
            && !self.stopping
            && !self.relisten
            && !self.announcing
            && !self.reading
    }

    /// Unlike `announce`, this never tries to make room by aborting a recording.
    pub fn announce_if_mic_free(&mut self, text: &str) -> Option<Command> {
        (self.active() && !self.muted && self.idle_for_notice())
            .then(|| self.announce(text).ok())
            .flatten()
    }

    /// Hands-free listening that has heard nothing yet, so ending it loses no speech.
    /// False while the user is talking or their transcript is pending.
    pub fn listening_for_speech(&self) -> bool {
        self.active()
            && self.phase == Phase::Listening
            && self.barge_in.is_none()
            && self.listen.is_some()
            && !self.transcribed
            && !self.hearing
            && !self.stopping
    }

    /// End a recording that has heard nothing to make room for an update read with
    /// [`Voice::announce`]; once the update has been read, listen again once. `None` while the
    /// user is talking, a transcript is pending, or replies are muted (text only).
    pub fn make_room_for_notice(&mut self) -> Option<Command> {
        (!self.muted
            && !self.announcing
            && !self.relisten
            && !self.resume_after_announcement
            && self.listening_for_speech())
        .then(|| {
            self.resume_after_announcement = true;
            Command::Abort
        })
    }

    /// The update a recording was ended for will not be read aloud: listen again instead.
    /// `None` until that recording has settled, or when nothing was ended for an update.
    pub fn resume_after_notice(&mut self) -> Option<Command> {
        if self.announcing
            || !self.resume_after_announcement
            || !self.active()
            || self.phase != Phase::Paused
            || self.listen.is_some()
            || self.stopping
        {
            return None;
        }
        self.resume_after_announcement = false;
        self.problem = None;
        Some(Command::LiveListen {
            client_context: None,
            identity_context: None,
        })
    }

    /// While a voice turn runs (or its reply is read), keep the microphone open so the user can
    /// talk. Speech stops playback only; its transcript is queued (`queued_speech`) and sent
    /// after the turn, never as an abort. `None` while muted (text replies keep the mic closed),
    /// stopping, or already listening.
    pub fn keep_listening(&mut self) -> Option<Command> {
        (self.active()
            && !self.muted
            && !self.stopping
            && matches!(self.phase, Phase::Thinking | Phase::Speaking)
            && self.transcribed
            && self.listen.is_some()
            && self.barge_in.is_none()
            && self.queued.is_none()
            && !self.monitor_wanted
            && self.monitor.is_none()
            && !self.monitoring)
            .then(|| {
                self.monitor_wanted = true;
                Command::LiveListen {
                    client_context: None,
                    identity_context: None,
                }
            })
    }

    pub fn owns_monitor(&self, id: RequestId) -> bool {
        self.monitor == Some(id)
    }

    /// The engine answered the request from [`Voice::keep_listening`]. A refusal (an older
    /// engine, talk-over turned off) leaves the microphone closed until the turn ends.
    pub fn monitor_replied(&mut self, id: RequestId, open: bool) {
        if self.monitor == Some(id) {
            self.monitor = None;
            self.monitoring = open && self.active() && !self.muted;
        }
    }

    /// `live_monitor`: the microphone kept open during the turn closed.
    pub fn monitor_ended(&mut self) {
        self.monitoring = false;
    }

    /// `live_queued`: what was said during the turn, waiting to be sent once it ends.
    pub fn queued_speech(&mut self, id: RequestId, text: &str) {
        if !self.active() || self.barge_in != Some(id) {
            return;
        }
        self.queued = Some(text.to_owned());
        self.phase = Phase::Thinking;
        self.hearing = false;
        self.level = 0;
    }

    pub fn stopped(&mut self) {
        self.stopping = false;
    }

    /// A hands-free caller may retry after silence or a recoverable recognition failure.
    /// Setup and repeated-noise pauses wait for the user.
    pub fn may_listen_again(&self) -> bool {
        self.phase == Phase::Paused
            && self.listen.is_none()
            && !self.stopping
            && !self.relisten
            && !self.announcing
            && !self.resume_after_announcement
            && self.problem.as_deref().is_none_or(|problem| {
                problem == NOT_CAUGHT || (!self.muted && retryable_recognition_problem(problem))
            })
    }

    /// Read `text` aloud between utterances, without treating it as a reply or listening over it.
    /// `Ok` reads it now. `Err(Some(Abort))` first ends a recording that has heard nothing; ask
    /// again once it settles. `Err(None)` means not now (speech, a turn, or a stop in progress).
    // The error only ever carries `Abort`; boxing it would add noise to every caller.
    #[allow(clippy::result_large_err)]
    pub fn announce(&mut self, text: &str) -> Result<Command, Option<Command>> {
        if !self.active() || self.announcing || self.stopping || self.relisten {
            return Err(None);
        }
        match self.phase {
            Phase::Paused if self.listen.is_none() => {
                self.announcing = true;
                self.reading = true;
                Ok(Command::LiveSpeak(Some(text.to_owned())))
            }
            Phase::Listening if self.listening_for_speech() && !self.resume_after_announcement => {
                self.resume_after_announcement = true;
                Err(Some(Command::Abort))
            }
            _ => Err(None),
        }
    }

    /// The update from [`Voice::announce`] started or stopped being read (or failed to).
    pub fn announcement_speech(&mut self, speaking: bool) -> Vec<Command> {
        if !self.announcing {
            return Vec::new();
        }
        self.reading = speaking;
        if speaking {
            return Vec::new();
        }
        self.announcing = false;
        if std::mem::take(&mut self.resume_after_announcement)
            && self.phase == Phase::Paused
            && self.listen.is_none()
            && !self.stopping
        {
            self.problem = None;
            return vec![Command::LiveListen {
                client_context: None,
                identity_context: None,
            }];
        }
        Vec::new()
    }

    /// Listen again after a retryable pause, for a caller that keeps voice on hands-free.
    pub fn listen_again(&mut self) -> Option<Command> {
        self.may_listen_again().then(|| {
            self.relisten = true;
            self.problem = None;
            Command::LiveListen {
                client_context: None,
                identity_context: None,
            }
        })
    }

    /// Start voice mode, or talk again while paused. `instructions` go to `live_start`.
    pub fn start(&mut self, instructions: Option<String>) -> Option<Command> {
        match self.phase {
            Phase::Off if !self.stopping => {
                *self = Self {
                    listen: self.listen,
                    phase: Phase::Starting,
                    ..Self::default()
                };
                Some(Command::LiveStart { instructions })
            }
            Phase::Paused if self.listen.is_none() => {
                self.problem = None;
                Some(Command::LiveListen {
                    client_context: None,
                    identity_context: None,
                })
            }
            _ => None,
        }
    }

    /// The main control: interrupt a reply being read to talk, or stop recording.
    pub fn tap(&mut self, turn_running: bool) -> Option<Command> {
        match self.phase {
            Phase::Speaking if !turn_running && self.listen.is_none() => {
                Some(Command::LiveListen {
                    client_context: None,
                    identity_context: None,
                })
            }
            Phase::Listening
                if self.barge_in.is_some() || (self.listen.is_some() && !self.transcribed) =>
            {
                Some(Command::Abort)
            }
            Phase::Paused => self.start(None),
            _ => None,
        }
    }

    pub fn mute(&mut self, muted: bool) -> Option<Command> {
        if self.phase == Phase::Starting {
            self.startup_mute = Some(muted);
            self.muted = muted;
            return None;
        }
        self.active().then(|| {
            self.muted = muted;
            if muted {
                // The engine closes the microphone kept open during the turn.
                self.monitoring = false;
            }
            Command::LiveMute(muted)
        })
    }

    /// End voice mode; a recording still running is cancelled. A turn already running continues.
    pub fn stop(&mut self) -> Vec<Command> {
        if !self.active() {
            return Vec::new();
        }
        let commands = vec![Command::LiveStop];
        *self = Self {
            stopping: true,
            listen: self.listen,
            barge_in: self.barge_in,
            transcribed: self.transcribed,
            ..Self::default()
        };
        commands
    }

    /// The connection ended, and the engine's live session with it.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn owns_barge_capture(&self, id: RequestId) -> bool {
        self.barge_in == Some(id)
    }

    /// `live_level`: the microphone while recording. `rms` near 0.25 is loud speech.
    pub fn heard_level(&mut self, rms: f64, speech: bool) {
        if self.phase == Phase::Listening {
            self.level = ((rms.max(0.0) / 0.25).sqrt().min(1.0) * 100.0).round() as u8;
            self.hearing = speech;
        }
    }

    /// Stop the turn started from what was heard, because it was misheard; voice waits for a tap.
    /// Speech queued during that turn is cancelled with it.
    pub fn cancel(&mut self, turn_running: bool) -> Option<Command> {
        (self.phase == Phase::Thinking && self.transcribed && turn_running).then(|| {
            self.phase = Phase::Paused;
            self.problem = None;
            self.queued = None;
            self.monitoring = false;
            Command::Abort
        })
    }

    /// A command went out as request `id`.
    pub fn requested(&mut self, command: &Command, id: RequestId) {
        if matches!(command, Command::LiveListen { .. }) {
            // `Requested` arrives after the command went out, so the turn's listen may already
            // have settled. The request from `keep_listening` is still the in-turn microphone,
            // never a new recording: taking over `listen` would start a second recording that a
            // delegation notice then aborts again.
            if std::mem::take(&mut self.monitor_wanted) {
                self.monitor = Some(id);
                return;
            }
            self.listen = Some(id);
            self.monitor = None;
            self.monitoring = false;
            self.relisten = false;
            self.transcribed = false;
            self.spoke = false;
            self.resume_after_announcement = false;
            if self.active() {
                self.phase = Phase::Listening;
                self.problem = None;
                self.level = 0;
                self.hearing = false;
            }
        }
    }

    /// `live_start` answered.
    pub fn started(&mut self, result: Result<&Value, String>) -> Vec<Command> {
        if self.phase != Phase::Starting {
            return Vec::new();
        }
        match result {
            Ok(session) => {
                let engine_muted = session["muted"].as_bool().unwrap_or_default();
                self.phase = Phase::Listening;
                self.muted = self.startup_mute.take().unwrap_or(engine_muted);
                let mut commands = Vec::new();
                if self.muted != engine_muted {
                    commands.push(Command::LiveMute(self.muted));
                }
                commands.push(Command::LiveListen {
                    client_context: None,
                    identity_context: None,
                });
                commands
            }
            Err(error) => {
                self.phase = Phase::Off;
                self.problem = Some(error);
                Vec::new()
            }
        }
    }

    /// No request ID was assigned, so no `live_listen` response will settle the mic.
    pub fn listen_not_sent(&mut self, error: &str) {
        if std::mem::take(&mut self.monitor_wanted) {
            return;
        }
        self.relisten = false;
        if self.active() && self.listen.is_none() {
            self.phase = Phase::Paused;
            self.problem = Some(hint(error));
        }
    }

    /// The engine interrupted playback and kept its microphone open. A prior turn can still
    /// finish, but it no longer owns the voice phase or the decision to listen again.
    pub fn barged_in(&mut self, id: RequestId) {
        if !self.active() || self.phase == Phase::Starting || self.muted || self.stopping {
            return;
        }
        self.barge_in = Some(id);
        self.monitor = None;
        self.monitoring = false;
        self.announcing = false;
        self.resume_after_announcement = false;
        self.relisten = false;
        self.reading = false;
        self.phase = Phase::Listening;
        self.problem = None;
        self.hearing = true;
        self.level = 0;
    }

    pub fn barge_transcript(&mut self, id: RequestId, text: &str) -> Option<(RequestId, bool)> {
        if self.barge_in != Some(id) {
            return None;
        }
        self.barge_in = None;
        self.listen = Some(id);
        self.transcribed = false;
        self.spoke = false;
        // Speech queued during a busy turn is the user's next request, never a misheard repeat
        // to abort.
        if self.queued.take().is_some() {
            self.heard = None;
        }
        self.transcript(text)
    }

    pub fn settle_barge_capture(&mut self, id: RequestId) -> bool {
        if self.barge_in == Some(id) {
            self.barge_in = None;
            self.listen = Some(id);
            self.transcribed = false;
        }
        self.listen == Some(id)
    }

    /// `live_transcript`: the listen request whose speech is now a turn, to show as a prompt, and
    /// whether it repeats what was heard last. Noise recognized as words tends to come back as the
    /// same phrase every time, so a repeat stops the loop instead of answering it again.
    pub fn transcript(&mut self, text: &str) -> Option<(RequestId, bool)> {
        let id = self.listen.filter(|_| !self.transcribed)?;
        self.transcribed = true;
        self.resume_after_announcement = false;
        self.level = 0;
        self.hearing = false;
        let mut repeated = false;
        if self.active() {
            repeated = self
                .heard
                .as_deref()
                .is_some_and(|last| same_words(last, text));
            self.heard = Some(text.to_owned());
            self.phase = Phase::Thinking;
            if repeated {
                self.phase = Phase::Paused;
                self.problem =
                    Some("Heard the same thing twice, so voice paused. Tap to talk".into());
            }
        }
        Some((id, repeated))
    }

    /// Whether `id` is a listen request that ended before any speech was recognized: its reply
    /// is a recording problem for this panel, not a turn for the conversation.
    pub fn owns_failed_listen(&self, id: RequestId, failed: bool) -> bool {
        failed && ((self.listen == Some(id) && !self.transcribed) || self.monitor == Some(id))
    }

    /// `live_listen` answered: the turn it ran finished, or recording failed.
    pub fn listened(
        &mut self,
        id: RequestId,
        result: Result<&Value, (Option<&str>, String)>,
    ) -> Vec<Command> {
        if self.listen != Some(id) {
            return Vec::new();
        }
        self.listen = None;
        let transcribed = std::mem::take(&mut self.transcribed);
        self.monitoring = false;
        // A `keep_listening` request already sent stays a monitor; `requested` consumes the flag.
        if !self.active() || self.barge_in.is_some() {
            return Vec::new();
        }
        self.level = 0;
        self.hearing = false;
        match result {
            Err((code, error)) => {
                self.phase = Phase::Paused;
                let stopped = code == Some("aborted") || error.contains("cancelled");
                // A stop the user asked for is not a problem; a reason already given stays.
                if !stopped && !transcribed {
                    self.problem = Some(hint(&error));
                } else if !stopped && self.problem.is_none() {
                    self.problem = Some(format!("Couldn't answer the voice message: {error}"));
                }
                Vec::new()
            }
            Ok(turn) if turn["interrupted"] == true => {
                self.phase = Phase::Paused;
                Vec::new()
            }
            // Engines before `live_transcript` cannot be followed hands-free.
            Ok(_) if !transcribed => {
                self.phase = Phase::Paused;
                self.problem = Some("Update the Dial engine to talk hands-free".into());
                Vec::new()
            }
            Ok(turn)
                if !turn["playback_started"].as_bool().unwrap_or(!self.muted) || self.spoke =>
            {
                vec![Command::LiveListen {
                    client_context: None,
                    identity_context: None,
                }]
            }
            Ok(_) => {
                self.phase = Phase::Speaking;
                Vec::new()
            }
        }
    }

    /// `live_speech`: a reply started or stopped being read aloud.
    pub fn speech(&mut self, speaking: bool, turn_running: bool) -> Vec<Command> {
        if self.barge_in.is_some() {
            return Vec::new();
        }
        self.reading = speaking;
        // While listening, a read-out ending is the previous reply being cut off.
        if !matches!(self.phase, Phase::Thinking | Phase::Speaking) {
            return Vec::new();
        }
        if speaking {
            self.phase = Phase::Speaking;
            return Vec::new();
        }
        self.spoke = true;
        if turn_running || self.listen.is_some() {
            // The turn's answer settles it; `listened` then listens again.
            return Vec::new();
        }
        vec![Command::LiveListen {
            client_context: None,
            identity_context: None,
        }]
    }
}

const NOT_CAUGHT: &str = "No speech detected. Check the microphone input, then tap to try again";
const NOT_RECOGNIZED: &str =
    "Heard speech but couldn't recognize the words. Try again or check Settings → Voice";

fn retryable_recognition_problem(problem: &str) -> bool {
    problem == NOT_RECOGNIZED
        || problem.contains("transcription request failed:")
        || problem.contains("transcription failed (HTTP 5")
}

/// A recording failure as the next thing to try.
fn hint(error: &str) -> String {
    let lower = error.to_lowercase();
    if lower.contains("voice.stt.enabled") {
        "Turn on Dictation in Settings → Voice to talk to Dial".into()
    } else if lower.contains("no api key for") {
        format!(
            "The OpenAI recognition program needs an audio API key. For local transcription, choose whisper.cpp or MLX Whisper under Settings → Voice → Recognition program. macOS say only reads replies. ({error})"
        )
    } else if lower.contains("no speech detected") || lower.contains("too short") {
        NOT_CAUGHT.into()
    } else if lower.contains("transcription backend returned no text") {
        NOT_RECOGNIZED.into()
    } else if lower.contains("no microphone audio") || lower.contains("permission") {
        "No microphone audio. Check the input device and Dial's microphone permission".into()
    } else if needs_setup(&lower) {
        "Voice needs a working speech recognizer. Set up whisper.cpp in Settings → Health & setup, then choose it under Settings → Voice → Recognition program. macOS say only reads replies.".into()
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

#[cfg(test)]
mod hint_tests {
    use super::hint;

    #[test]
    fn a_missing_speech_tool_points_at_health_and_setup() {
        assert!(hint("whisper-cli not found on PATH").contains("Health & setup"));
        assert!(hint("Piper is not installed").contains("Health & setup"));
        assert_eq!(
            hint("the model file was not found"),
            "the model file was not found"
        );
        assert!(hint("no speech detected").contains("microphone input"));
        assert!(hint("whisper.cpp model /example does not exist").contains("Health & setup"));
        assert!(hint("whisper.cpp needs voice.stt.whisper_cpp_model").contains("Health & setup"));
        assert!(hint("no speech-to-text backend: set whisper.cpp").contains("Health & setup"));
    }
}
