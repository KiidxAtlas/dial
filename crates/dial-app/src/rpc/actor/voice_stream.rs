//! The live session's voice: one continuous microphone (opened on start, closed only on mute,
//! stop or the end of the session), the ordered queue of what it heard, and one ordered
//! playback lane that prepares committed read-outs a phrase ahead of playback.
//!
//! Speech heard while a turn runs is handed to that turn as steering (a user message it sees
//! at its next model request) and answered at once with a short side reply from the
//! conversation model; the turn itself is never cancelled.
use super::*;
use crate::voice::{
    live::{BargeTrigger, ListenEvent, LiveSession, PlaybackEnvelope},
    speakable::speakable,
    tts::Audio,
};
use dial_protocol::companion_envelope::{envelope_body, strip_envelope, visible_partial};
use std::collections::HashMap;

mod wake_word;

const WAKE_FOLLOW_UP: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(in crate::rpc) struct WakeWord {
    revision: u64,
    pending: Option<(Instant, Option<WakeChat>)>,
    active: Arc<AtomicBool>,
    /// Synchronous response to a standby-only semantic hold. Never authorizes a turn.
    bare_wake: Arc<AtomicBool>,
}

#[derive(Clone, Copy, Default, PartialEq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum WakeRoute {
    #[default]
    #[serde(skip)]
    Companion,
    Dial,
    Identity,
}

#[derive(Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::rpc) struct WakeChat {
    id: String,
    title: String,
    #[serde(default)]
    current: bool,
    #[serde(default)]
    route: WakeRoute,
}

impl WakeChat {
    pub(in crate::rpc) fn parse(value: &Value) -> Result<Vec<Self>> {
        let chats: Vec<Self> = serde_json::from_value(value.clone()).map_err(|_| {
            coded(
                ErrorCode::InvalidParams,
                "expected wake_chats with id and title",
            )
        })?;
        let mut ids = std::collections::HashSet::new();
        if chats.iter().any(|chat| {
            chat.id.is_empty()
                || chat.id.len() > 64
                || !ids.insert(&chat.id)
                || chat.title.trim().is_empty()
                || chat.title.chars().count() > 80
        }) {
            return Err(coded(
                ErrorCode::InvalidParams,
                "invalid wake chat id or title",
            ));
        }
        Ok(chats)
    }
}

impl WakeWord {
    fn active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    fn show(&mut self, emit: impl FnOnce(Value), active: bool) {
        if self.active.swap(active, Ordering::Relaxed) != active {
            emit(json!({"event":"live_wake","active":active}));
        }
    }

    fn observe(&mut self, out: &Sender, now: Instant, ids: &Mutex<HashMap<u64, HeardUtterance>>) {
        // The deadline limits when speech can start, not how long it can take to
        // finish or transcribe. Include speech already underway when STT recognized the wake.
        if self.active()
            && let Some((deadline, _)) = &self.pending
            && now > *deadline
            && !live_state(ids).values().any(|heard| {
                heard.wake.is_some_and(|onset| {
                    onset.revision == self.revision && (heard.addressed || onset.at <= *deadline)
                })
            })
        {
            self.show(
                |event| {
                    out.emit(event);
                },
                false,
            );
        }
    }

    pub(in crate::rpc) fn reset(&mut self, out: &Sender) {
        self.reset_with(|event| {
            out.emit(event);
        });
    }

    fn reset_with(&mut self, emit: impl FnOnce(Value)) {
        self.revision += 1;
        self.pending = None;
        self.show(emit, false);
    }

    fn admit<'a>(
        &mut self,
        out: &Sender,
        now: Instant,
        onset: WakeOnset,
        text: &'a str,
        phrase: wake_word::Phrase<'a>,
    ) -> Option<&'a str> {
        if onset.revision != self.revision || !text.chars().any(char::is_alphanumeric) {
            return None;
        }
        let pending = self
            .pending
            .take()
            .filter(|(deadline, _)| onset.at <= *deadline);
        let (target, request) = match (phrase, pending) {
            (wake_word::Phrase::Addressed(chat, request), _) => (chat, request),
            (wake_word::Phrase::Unaddressed, Some((_, target))) => (target, text.trim()),
            _ => {
                self.show(
                    |event| {
                        out.emit(event);
                    },
                    false,
                );
                return None;
            }
        };
        // A bare named Companion switches chats now. Desktop routes instead keep
        // listening here until there is a request to hand off.
        let remote = target.filter(|chat| chat.route != WakeRoute::Companion || !chat.current);
        if request.is_empty()
            && remote
                .as_ref()
                .is_none_or(|chat| chat.route != WakeRoute::Companion)
        {
            self.pending = Some((now + WAKE_FOLLOW_UP, remote));
            self.show(
                |event| {
                    out.emit(event);
                },
                true,
            );
            return None;
        }
        if let Some(chat) = remote {
            // A dismissal ends standby's prompt, not a task in another chat.
            let words = control_words(request);
            if is_stop(&words) || is_dismiss(&words) {
                self.show(
                    |event| {
                        out.emit(event);
                    },
                    false,
                );
                return None;
            }
            self.revision += 1;
            self.active.store(false, Ordering::Relaxed);
            out.emit(json!({"event":"live_wake","active":false,"chat_id":chat.id,
                "chat_title":chat.title,"text":request}));
            return None;
        }
        self.show(
            |event| {
                out.emit(event);
            },
            false,
        );
        Some(request)
    }

    /// Clear a detector cue whose utterance produced no wake request or follow-up window.
    fn settle(&mut self, out: &Sender, onset: Option<WakeOnset>, addressed: bool) {
        if addressed
            && self.pending.is_none()
            && onset.is_some_and(|onset| onset.revision == self.revision)
        {
            self.show(
                |event| {
                    out.emit(event);
                },
                false,
            );
        }
    }
}

#[derive(Clone, Copy)]
struct WakeOnset {
    at: Instant,
    revision: u64,
}

struct HeardUtterance {
    id: u64,
    wake: Option<WakeOnset>,
    previewed: bool,
    hearing_started: Option<Instant>,
    /// The detector heard “Hey Dial” open this utterance before it ended.
    addressed: bool,
}

impl HeardUtterance {
    fn preview(&mut self, now: Instant) {
        if !self.previewed
            && let Some(started) = self.hearing_started
        {
            eprintln!(
                "voice hearing_to_preview_ms={}",
                now.duration_since(started).as_millis()
            );
        }
        self.previewed = true;
    }
}

const PROGRESS_INTERVAL: Duration = Duration::from_secs(5);
/// A side reply later than this is no longer a reply to what was just said.
const SIDE_REPLY_DEADLINE: Duration = Duration::from_secs(10);
/// Displayed side replies are clipped to this many characters.
const SIDE_REPLY_CHARS: usize = 300;

fn timing_start() -> Option<Instant> {
    std::env::var_os("DIAL_VOICE_TIMINGS")
        .is_some_and(|value| value == "1")
        .then(Instant::now)
}

#[derive(Default)]
pub(in crate::rpc) struct Control {
    stopped: AtomicBool,
    /// The playback lane ended (or never started): nothing more will be read aloud.
    finished: AtomicBool,
    progress: Mutex<Arc<AtomicBool>>,
    acknowledgment: Mutex<Arc<AtomicBool>>,
    final_attempt: Mutex<Arc<AtomicBool>>,
    final_committed: AtomicBool,
    /// Why the user's speech stopped this playback.
    talk_over: Mutex<Option<BargeTrigger>>,
    // Per playback lane, not the last transcript: speech may steer, wait, or be ignored.
    turn_started: Mutex<Option<Instant>>,
    interrupted: Mutex<Option<Instant>>,
}

impl Control {
    pub(in crate::rpc) fn attempt(&self) -> Arc<AtomicBool> {
        live_state(&self.final_attempt).clone()
    }

    fn progress(&self) -> Arc<AtomicBool> {
        live_state(&self.progress).clone()
    }

    fn discard_attempt(&self) {
        let mut attempt = live_state(&self.final_attempt);
        attempt.store(true, Ordering::SeqCst);
        if !self.stopped.load(Ordering::SeqCst) {
            *attempt = Arc::default();
        }
    }

    pub(in crate::rpc) fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.progress().store(true, Ordering::SeqCst);
        live_state(&self.acknowledgment).store(true, Ordering::SeqCst);
        self.attempt().store(true, Ordering::SeqCst);
    }

    /// Stop what is being read aloud now, but keep the lane: the turn goes on and its final
    /// reply still plays.
    pub(in crate::rpc) fn interrupt(&self, trigger: Option<BargeTrigger>) {
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        if let Some(trigger) = trigger {
            *live_state(&self.talk_over) = Some(trigger);
        }
        {
            let mut progress = live_state(&self.progress);
            progress.store(true, Ordering::SeqCst);
            *progress = Arc::default();
        }
        {
            let mut acknowledgment = live_state(&self.acknowledgment);
            acknowledgment.store(true, Ordering::SeqCst);
            *acknowledgment = Arc::default();
        }
        self.discard_attempt();
    }

    /// Something is being, or is about to be, read aloud.
    fn playing(&self) -> bool {
        !self.stopped.load(Ordering::SeqCst) && !self.finished.load(Ordering::SeqCst)
    }
}

/// The turn running in a live session, as the session microphone sees it: what it was asked,
/// what it is doing, how to steer it, and the playback lane its side replies share.
pub(in crate::rpc) struct TurnBrief {
    id: u64,
    goal: String,
    step: Option<String>,
    steering: Arc<Mutex<Steering>>,
    /// The conversation model, when it may answer on the side. A configuration that needs an
    /// exclusive compute lease for inference gets no side replies.
    model: Option<Arc<crate::config::types::Config>>,
    lane: Option<Arc<Lane>>,
    /// Heard speech handed to the turn, with the exact text queued for it.
    steered: Vec<(Utterance, String)>,
    /// Only the latest uninterrupted side request can still answer. Independent of
    /// playback cancellation: its deadline must never silence progress or the final.
    side_cancel: Option<Arc<AtomicBool>>,
    /// Side replies already said during this turn.
    said: Vec<String>,
}

impl TurnBrief {
    fn cancel_side(&mut self) {
        if let Some(cancel) = self.side_cancel.take() {
            cancel.store(true, Ordering::SeqCst);
        }
    }
}

/// A turn started in a live session: speech heard from now on steers it.
pub(in crate::rpc) fn begin_turn(
    live: &Mutex<LiveState>,
    stream: Option<&Stream>,
    goal: &str,
    model: &crate::config::types::Config,
    steering: &Arc<Mutex<Steering>>,
) {
    let mut state = live_state(live);
    if state.session.is_none() {
        return;
    }
    state.turn_seq += 1;
    state.turn = Some(TurnBrief {
        id: state.turn_seq,
        goal: goal.trim().to_owned(),
        step: None,
        steering: steering.clone(),
        model: (!model.requires_compute_lock()).then(|| Arc::new(model.clone())),
        lane: stream.map(|stream| stream.lane.clone()),
        steered: Vec::new(),
        side_cancel: None,
        said: Vec::new(),
    });
}

/// The turn returned. Steering it never took (said after its last model request) goes back to
/// the front of the queue as the next turn, so nothing heard is lost. Side replies that are
/// still being written are dropped: the turn has answered.
pub(in crate::rpc) fn end_turn(live: &Mutex<LiveState>, out: &Sender) {
    let mut state = live_state(live);
    let Some(mut turn) = state.turn.take() else {
        return;
    };
    turn.cancel_side();
    let mut missed = Vec::new();
    {
        let mut steering = live_state(&turn.steering);
        for (utterance, queued) in turn.steered {
            if let Some(index) = steering.spoken.iter().position(|text| *text == queued) {
                steering.spoken.remove(index);
                missed.push(utterance);
            }
        }
    }
    if !missed.is_empty() {
        for utterance in missed.into_iter().rev() {
            state.utterances.push_front(utterance);
        }
        emit_queue(&state, out);
    }
}

/// Stop what is being read aloud. The running turn's own playback is interrupted so its final
/// reply still plays; anything else (a worker update, a reply already final) is stopped.
fn interrupt_playback(state: &mut LiveState, trigger: Option<BargeTrigger>) {
    if let Some(turn) = state.turn.as_mut() {
        turn.cancel_side();
    }
    let Some(control) = state.speech.clone() else {
        return;
    };
    if trigger.is_some()
        && let Some(now) = timing_start()
    {
        live_state(&control.interrupted).get_or_insert(now);
    }
    let turn_lane = state
        .turn
        .as_ref()
        .and_then(|turn| turn.lane.as_ref())
        .is_some_and(|lane| Arc::ptr_eq(&lane.control, &control));
    if turn_lane && !control.final_committed.load(Ordering::SeqCst) {
        control.interrupt(trigger);
    } else {
        state.speech = None;
        if let Some(trigger) = trigger {
            *live_state(&control.talk_over) = Some(trigger);
        }
        control.stop();
    }
}

/// Keep only spoken text and a clock, never synthesized audio or the echo reference.
pub(in crate::rpc) struct Bookmark {
    text: String,
    phrase: std::ops::Range<usize>,
    started: Instant,
    duration: Option<Duration>,
    elapsed: Option<Duration>,
}

impl Bookmark {
    fn resume(&self) -> &str {
        let remaining = &self.text[self.phrase.start..];
        let Some(total) = self.duration else {
            return remaining;
        };
        let elapsed = self.elapsed.unwrap_or_else(|| self.started.elapsed());
        let fraction = (elapsed.as_secs_f64() / total.as_secs_f64()).min(1.0);
        let position = (fraction * self.phrase.len() as f64) as usize;
        let prefix = &remaining[..remaining.floor_char_boundary(position)];
        prefix
            .match_indices(['.', '!', '?'])
            .rev()
            .find_map(|(i, _)| {
                let rest = &remaining[i + 1..];
                (rest.starts_with(char::is_whitespace) && !rest.trim().is_empty())
                    .then(|| rest.trim_start())
            })
            .unwrap_or(remaining)
    }
}

fn control_words(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn is_stop(words: &str) -> bool {
    let words = words
        .strip_prefix("please ")
        .or_else(|| words.strip_suffix(" please"))
        .unwrap_or(words);
    matches!(
        words,
        "stop" | "stop talking" | "stop speaking" | "stop reading" | "wait actually"
    )
}

fn is_dismiss(words: &str) -> bool {
    matches!(words, "never mind" | "nevermind")
}

/// Only whole, admitted utterances control playback. Corrections still go through
/// ordinary steering, including its queue and Identity checks.
fn playback_control(
    live: &Arc<Mutex<LiveState>>,
    state: &mut LiveState,
    out: &Sender,
    text: &str,
) -> bool {
    let words = control_words(text);
    match words.as_str() {
        words if is_stop(words) => interrupt_playback(state, None),
        words if is_dismiss(words) => {
            if let Some(turn) = state.turn.as_mut() {
                turn.cancel_side();
            }
            stop_speech(state);
            state.bookmark = None;
        }
        "continue" | "short version" => {
            let Some(mark) = &state.bookmark else {
                return false;
            };
            let Some(session) = state.session.clone().filter(|s| !s.is_muted()) else {
                return true;
            };
            if state.mic_closed
                || state.capture.is_some()
                || (state.reply_surface.speaker_toggle()
                    && !state.spoken_replies.load(Ordering::SeqCst))
            {
                return true;
            }
            let text = if words == "continue" {
                mark.resume().to_owned()
            } else {
                short_version(&mark.text)
            };
            interrupt_playback(state, None);
            if let Some(lane) = state
                .turn
                .as_ref()
                .and_then(|turn| turn.lane.as_ref())
                .filter(|lane| lane.audible())
            {
                lane.enqueue(clip(text, Some("side_reply"), &lane.control.progress()));
            } else {
                let control = Arc::new(Control::default());
                let cancel = control.attempt();
                state.speech = Some(control.clone());
                let (live, audio, out) = (live.clone(), state.audio.clone(), out.clone());
                thread::spawn(move || {
                    let _audio = live_state(&audio);
                    read_aloud(&live, &control, &session, &text, &cancel, |event| {
                        out.emit(event);
                    });
                });
            }
        }
        _ => {
            if words.starts_with("wait actually ") {
                interrupt_playback(state, None);
            }
            return false;
        }
    }
    true
}

/// Hand heard speech to the running turn. False when no turn can take it (none runs, or its
/// steering queue is full); the caller then queues it as a turn of its own.
fn steer(
    live: &Arc<Mutex<LiveState>>,
    state: &mut LiveState,
    out: &Sender,
    utterance: u64,
    text: &str,
) -> bool {
    let generation = state.session_seq;
    let Some(turn) = state.turn.as_mut() else {
        return false;
    };
    if live_state(&turn.steering).enqueue_spoken(text).is_err() {
        return false;
    }
    let heard = Utterance {
        id: utterance,
        text: text.to_owned(),
    };
    turn.steered.push((heard, text.to_owned()));
    interrupt_playback(state, None);
    out.emit(
        json!({"event":"live_utterance","utterance_id":utterance,"text":text,
        "queued":false,"steered":true}),
    );
    if let Some(turn) = state.turn.as_mut()
        && let Some(side) = SideReply::new(turn, live, out, generation, utterance, text)
    {
        side.spawn();
    }
    true
}

/// A short spoken answer to speech heard during a turn, from the conversation model, given the
/// utterance and a compact summary of the turn rather than its whole context.
struct SideReply {
    cancel: Arc<AtomicBool>,
    live: Arc<Mutex<LiveState>>,
    out: Sender,
    model: Arc<crate::config::types::Config>,
    turn: u64,
    generation: u64,
    utterance: u64,
    heard: String,
    goal: String,
    step: Option<String>,
    said: Vec<String>,
}

impl SideReply {
    fn new(
        turn: &mut TurnBrief,
        live: &Arc<Mutex<LiveState>>,
        out: &Sender,
        generation: u64,
        utterance: u64,
        text: &str,
    ) -> Option<Self> {
        let model = turn.model.clone()?;
        Some(Self {
            cancel: turn.side_cancel.insert(Arc::default()).clone(),
            live: live.clone(),
            out: out.clone(),
            model,
            turn: turn.id,
            generation,
            utterance,
            heard: text.to_owned(),
            goal: turn.goal.clone(),
            step: turn.step.clone(),
            said: turn.said.clone(),
        })
    }

    fn spawn(self) {
        let _ = thread::Builder::new()
            .name("live-side-reply".into())
            .spawn(move || self.run());
    }

    fn run(self) {
        if self.cancel.load(Ordering::SeqCst) {
            return;
        }
        let deadline = self.cancel.clone();
        let _ = thread::Builder::new().spawn(move || {
            thread::sleep(SIDE_REPLY_DEADLINE);
            deadline.store(true, Ordering::SeqCst);
        });
        let prompt = side_prompt(&self.goal, self.step.as_deref(), &self.said, &self.heard);
        let reply = crate::agent::modes::btw::SideRequest::private(&self.model, &[], &prompt)
            .and_then(|request| request.run(self.cancel.clone(), &mut |_| {}));
        self.complete(reply);
    }

    fn complete(self, reply: Result<String>) {
        let mut state = live_state(&self.live);
        if state.session_seq != self.generation || self.cancel.load(Ordering::SeqCst) {
            return;
        }
        // The turn already answered: its reply covers what was said.
        let Some(turn) = state.turn.as_mut().filter(|turn| turn.id == self.turn) else {
            return;
        };
        turn.side_cancel = None;
        let text = match reply {
            Ok(text) => brief_reply(&text),
            Err(error) => {
                self.out.emit(json!({"event":"live_error","utterance_id":self.utterance,
                    "phase":"side_reply","message":format!("could not answer on the side: {error:#}")}));
                return;
            }
        };
        if text.is_empty() {
            return;
        }
        turn.said.push(text.clone());
        // The turn has not read the speech yet: tell it what was already said, so its own
        // reply acts on it instead of repeating it.
        if let Some((heard, queued)) = turn
            .steered
            .iter_mut()
            .find(|(heard, _)| heard.id == self.utterance)
        {
            let mut steering = live_state(&turn.steering);
            if let Some(pending) = steering.spoken.iter_mut().find(|text| **text == *queued) {
                let noted = format!(
                    "{}\n\n(Said aloud while you worked. You already replied: \"{text}\". Act on it; don't repeat that reply.)",
                    heard.text
                );
                pending.clone_from(&noted);
                *queued = noted;
            }
        }
        let spoken = turn
            .lane
            .as_ref()
            .is_some_and(|lane| lane.audible() && lane.aside(&text));
        self.out.emit(
            json!({"event":"live_side_reply","utterance_id":self.utterance,
            "text":text,"spoken":spoken}),
        );
    }
}

fn clip_chars(text: &str, limit: usize) -> String {
    dial_core::text::truncate_chars(text.trim(), limit)
}

fn side_prompt(goal: &str, step: Option<&str>, said: &[String], heard: &str) -> String {
    let mut prompt = String::from(
        "You are on a voice call with the user and are in the middle of working on their request. \
They just spoke while you were busy. Your work keeps going and will read their words before its \
next step, so do not stop, restart or redo it. Reply out loud in one or two short sentences, like \
a person on a call: respond to what they actually said. Answer a quick question if you can, or say \
how you will take a change of plan into account. Do not claim results you do not have, do not \
recap the task, and use no Markdown or lists.\n\n",
    );
    prompt.push_str(&format!("Their request: {}\n", clip_chars(goal, 600)));
    if let Some(step) = step {
        prompt.push_str(&format!(
            "What you are doing right now: {}\n",
            clip_chars(step, 200)
        ));
    }
    for earlier in said {
        prompt.push_str(&format!(
            "You already said earlier in this task: {earlier}\n"
        ));
    }
    prompt.push_str(&format!("What they just said: {}", clip_chars(heard, 600)));
    prompt
}

/// An extractive summary keeps the opening and conclusion without sending the clip
/// back to a provider or asking the agent to run another turn.
fn short_version(text: &str) -> String {
    let text = text.trim();
    let mut boundaries = text
        .match_indices(['.', '!', '?'])
        .map(|(i, _)| i + 1)
        .filter(|&end| text[end..].starts_with(char::is_whitespace));
    let Some(first) = boundaries.next() else {
        return brief_reply(text);
    };
    let Some(last) = boundaries.next_back() else {
        return brief_reply(text);
    };
    let half = SIDE_REPLY_CHARS / 2 - 2;
    format!(
        "{} {}",
        clip_chars(&text[..first], half),
        clip_chars(&text[last..], half)
    )
}

/// At most two sentences of the model's reply.
fn brief_reply(text: &str) -> String {
    let text = text.trim();
    let mut end = text.len();
    let mut sentences = 0;
    for (index, c) in text.char_indices() {
        let after = index + c.len_utf8();
        if matches!(c, '.' | '!' | '?')
            && text[after..].chars().next().is_none_or(char::is_whitespace)
        {
            sentences += 1;
            if sentences == 2 {
                end = after;
                break;
            }
        }
    }
    clip_chars(&text[..end], SIDE_REPLY_CHARS)
}

/// One utterance the session microphone heard, waiting for its turn.
#[derive(Clone)]
pub(in crate::rpc) struct Utterance {
    id: u64,
    text: String,
}

/// The session microphone. Dropping it closes the capture; what it already heard is still
/// transcribed and queued unless the session ended ([`LiveState::session_seq`] moved on).
pub(in crate::rpc) struct Mic {
    listener: crate::voice::live::Listener,
    id: u64,
    held: Option<String>,
}

impl Mic {
    pub(in crate::rpc) fn send_held(&self, token: &str) -> bool {
        self.held.as_deref() == Some(token) && self.listener.send_held(token.to_owned())
    }

    pub(in crate::rpc) fn cancel_and_wait(self) -> bool {
        self.listener.cancel_and_wait()
    }
}

/// Open the session microphone when the client asked for continuous listening and the
/// session is unmuted. One per session: a second call while it is open does nothing.
pub(in crate::rpc) fn open_mic(
    live: &Arc<Mutex<LiveState>>,
    state: &mut LiveState,
    out: &Sender,
    busy: &Arc<AtomicBool>,
) -> Result<bool> {
    let Some(session) = state.session.clone() else {
        return Ok(false);
    };
    if !state.listening || state.mic_closed || state.mic.is_some() {
        return Ok(state.mic.is_some());
    }
    anyhow::ensure!(
        !crate::computer::replay::capture_paused(),
        "Resume capture in Desktop’s privacy menu first"
    );
    state.mic_test = None;
    state.mic_seq += 1;
    let (mic, generation) = (state.mic_seq, state.session_seq);
    let (weak, out, busy) = (Arc::downgrade(live), out.clone(), busy.clone());
    let ids = Mutex::new(HashMap::new());
    let events = Arc::new(move |event| {
        if let Some(live) = weak.upgrade() {
            heard(&live, &out, &busy, mic, generation, &ids, event);
        }
    });
    let listener = if state.reply_surface.speaker_toggle() {
        session.listen_with_previews(state.playback.clone(), events)?
    } else {
        session.listen(state.playback.clone(), events)?
    };
    if let Some(wake) = &mut state.wake_word {
        wake.active = listener.follow_up_flag();
        wake.bare_wake = listener.bare_wake_flag();
    }
    state.mic = Some(Mic {
        listener,
        id: mic,
        held: None,
    });
    Ok(true)
}

/// Close the session microphone (mute, stop, session end). Reported once with `reason`.
pub(in crate::rpc) fn close_mic(state: &mut LiveState, out: &Sender, reason: &str) {
    if let Some(wake) = &mut state.wake_word {
        wake.reset(out);
        // Standby cancels capture and suppresses callbacks after mute.
        state.hearing.clear();
    }
    if let Some(mic) = state.mic.take() {
        if state.wake_word.is_some() {
            mic.listener.cancel();
        } else {
            drop(mic.listener);
        }
        out.emit(json!({"event":"live_listening","listening":false,"reason":reason}));
    }
}

/// `mic_test`: start, read or stop the microphone level check. It never keeps or sends audio.
pub(in crate::rpc) fn mic_test(
    state: &mut LiveState,
    action: &str,
    saved: &crate::config::voice::SttConfig,
) -> Result<Value> {
    use crate::voice::capture::mic_test::MicTest;
    match action {
        "start" | "read" if crate::computer::replay::capture_paused() => {
            state.mic_test = None;
            return Err(coded(
                ErrorCode::Refused,
                "Resume capture in Desktop’s privacy menu first",
            ));
        }
        "start" if state.mic.is_some() || state.capture.is_some() => {
            return Err(coded(
                ErrorCode::Refused,
                "The microphone is in use by voice mode",
            ));
        }
        "start" => state.mic_test = Some(MicTest::start(saved.clone())),
        "read" => {}
        "stop" => state.mic_test = None,
        _ => {
            return Err(coded(
                ErrorCode::InvalidParams,
                "mic_test action must be start, read or stop",
            ));
        }
    }
    let status = state
        .mic_test
        .as_mut()
        .map(|test| test.read(saved))
        .unwrap_or_default();
    let round = |level: f32| (f64::from(level) * 10_000.0).round() / 10_000.0;
    Ok(json!({
        "listening": status.running,
        "source": status.source,
        "level": status.reading.map(|r| round(r.rms)),
        "threshold": status.reading.map(|r| round(r.threshold)),
        "speech": status.reading.is_some_and(|r| r.speech),
        "problem": status.problem,
    }))
}

/// Stop the live session's voice: microphone, queued speech and transcriptions in flight.
pub(in crate::rpc) fn end_live(state: &mut LiveState, out: &Sender, reason: &str) {
    end_listening(state, out, reason);
    stop_speech(state);
}

/// End microphone input without cancelling audio the turn already owns.
pub(in crate::rpc) fn end_listening(state: &mut LiveState, out: &Sender, reason: &str) {
    if let Some(turn) = state.turn.as_mut() {
        turn.cancel_side();
    }
    state.session_seq += 1;
    state.hearing.clear();
    state
        .pending_images
        .retain(|image| image.utterance_id.is_none());
    state.bookmark = None;
    state.turn = None;
    close_mic(state, out, reason);
    if !state.utterances.is_empty() {
        state.utterances.clear();
        emit_queue(state, out);
    }
}

fn emit_queue(state: &LiveState, out: &Sender) {
    let queued: Vec<_> = state
        .utterances
        .iter()
        .map(|u| json!({"utterance_id":u.id,"text":u.text}))
        .collect();
    out.emit(json!({"event":"live_queue","queued":queued}));
}

fn round(value: f32) -> f64 {
    (f64::from(value) * 1000.0).round() / 1000.0
}

/// One event from the session microphone. Ordinary continuous listening steers or queues each
/// transcript; standby admits only a local wake request and never talks over playback.
fn heard(
    live: &Arc<Mutex<LiveState>>,
    out: &Sender,
    busy: &AtomicBool,
    mic: u64,
    generation: u64,
    ids: &Mutex<HashMap<u64, HeardUtterance>>,
    event: ListenEvent,
) {
    let mut state = live_state(live);
    if state.session_seq != generation {
        return;
    }
    let current = state.mic.as_ref().is_some_and(|open| open.id == mic);
    let now = Instant::now();
    let wake_playback = if state.wake_word.is_some() {
        let audible = state.playback.audible();
        if state.mic_closed || state.mic_seq != mic {
            return;
        }
        if let Some(wake) = &mut state.wake_word {
            wake.observe(out, now, ids);
        }
        Some(audible)
    } else {
        None
    };
    match event {
        ListenEvent::Recovering { attempt } if current => {
            // Keep ownership so stop/mute can cancel the retry and Opened can restore status.
            if let Some(wake) = &mut state.wake_word {
                wake.reset(out);
            }
            out.emit(json!({"event":"live_listening","listening":false,
                "reason":"recovering","attempt":attempt}));
        }
        ListenEvent::Opened { source, talk_over } if current => {
            out.emit(
                json!({"event":"live_listening","listening":true,"source":source,
                "talk_over":talk_over}),
            );
        }
        ListenEvent::Level(level) if current => {
            out.emit(json!({"event":"live_level","level":round(level.rms),
                "speech":wake_playback.is_none() && level.speech}));
        }
        ListenEvent::Hearing { id, over_playback } => {
            state.utterance_seq += 1;
            let utterance = state.utterance_seq;
            if let Some(audible) = wake_playback {
                if !audible
                    && over_playback.is_none()
                    && let Some(wake) = &state.wake_word
                {
                    let revision = wake.revision;
                    state.hearing.insert(utterance);
                    live_state(ids).insert(
                        id,
                        HeardUtterance {
                            id: utterance,
                            previewed: false,
                            hearing_started: timing_start(),
                            addressed: false,
                            wake: Some(WakeOnset { at: now, revision }),
                        },
                    );
                }
                return;
            }
            state.hearing.insert(utterance);
            live_state(ids).insert(
                id,
                HeardUtterance {
                    id: utterance,
                    previewed: false,
                    hearing_started: timing_start(),
                    addressed: false,
                    wake: None,
                },
            );
            let mut event = json!({"event":"live_hearing","utterance_id":utterance,"hearing":true});
            if let Some(trigger) = over_playback {
                event["over_playback"] = json!(true);
                if state
                    .session
                    .as_ref()
                    .is_some_and(LiveSession::talk_over_enabled)
                {
                    // Talking stops what is being read aloud; turns and delegated work go on.
                    interrupt_playback(&mut state, Some(trigger));
                }
            }
            out.emit(event);
        }
        ListenEvent::Heard { id } => {
            if current && let Some(mic) = &mut state.mic {
                mic.held = None;
            }
            if wake_playback.is_none()
                && let Some(utterance) = live_state(ids).get(&id)
            {
                out.emit(
                    json!({"event":"live_hearing","utterance_id":utterance.id,"hearing":false}),
                );
            }
        }
        ListenEvent::WakeCandidate { id, text } if wake_playback.is_some() => {
            let onset = live_state(ids).get(&id).and_then(|heard| heard.wake);
            let phrase = wake_word::request(&text, wake_name(&state), &state.wake_chats);
            let Some(wake) = state.wake_word.as_mut() else {
                return;
            };
            // An incomplete thought can open standby or switch to a named chat,
            // never submit text. Drop unrelated background audio before the next wake.
            let discard = match onset {
                Some(onset) if wake_playback == Some(false) && onset.revision == wake.revision => {
                    match phrase {
                        wake_word::Phrase::Addressed(_, "") => {
                            wake.admit(out, now, onset, &text, phrase);
                            true
                        }
                        wake_word::Phrase::Addressed(..) => false,
                        _ => wake
                            .pending
                            .as_ref()
                            .is_none_or(|(deadline, _)| onset.at > *deadline),
                    }
                }
                _ => true,
            };
            wake.bare_wake.store(discard, Ordering::SeqCst);
        }
        ListenEvent::WakeHeard { id } if wake_playback == Some(false) => {
            // Show at once that Dial heard its name. The transcript still decides the route.
            let mut ids = live_state(ids);
            if let Some(wake) = &mut state.wake_word
                && let Some(heard) = ids.get_mut(&id)
                && heard
                    .wake
                    .is_some_and(|onset| onset.revision == wake.revision)
            {
                heard.addressed = true;
                drop(ids);
                wake.show(
                    |event| {
                        out.emit(event);
                    },
                    true,
                );
            }
        }
        ListenEvent::Held { id, draft } if current && wake_playback.is_none() => {
            let utterance = live_state(ids).get(&id).map(|heard| heard.id);
            if utterance == Some(state.utterance_seq)
                && let Some(mic) = &mut state.mic
            {
                let (token, text) = draft.unzip();
                mic.held = token;
                out.emit(
                    json!({"event":"live_voice_preview", "utterance_id":utterance,
                    "text":text.unwrap_or_default(), "held_token":mic.held}),
                );
            }
        }
        ListenEvent::Preview { id, text, token } if current && wake_playback.is_none() => {
            let mut ids = live_state(ids);
            if let Some(heard) = ids.get_mut(&id)
                && heard.id == state.utterance_seq
            {
                heard.preview(now);
                let utterance = heard.id;
                drop(ids);
                if let Some(mic) = &mut state.mic {
                    mic.held.clone_from(&token);
                }
                out.emit(
                    json!({"event":"live_voice_preview","utterance_id":utterance,"text":text,"held_token":token}),
                );
            }
        }
        ListenEvent::Preview { id, text, .. } if wake_playback == Some(false) => {
            // Only the first outstanding utterance can consume the open window.
            // A later recording could be background speech while final STT is busy.
            let mut ids = live_state(ids);
            if let Some(wake) = &state.wake_word
                && wake.active()
                && let Some((&first, heard)) = ids.iter_mut().min_by_key(|(_, h)| h.id)
                && first == id
                && heard.wake.is_some_and(|onset| {
                    onset.revision == wake.revision
                        && (heard.addressed
                            || wake
                                .pending
                                .as_ref()
                                .is_some_and(|(deadline, _)| onset.at <= *deadline))
                })
            {
                heard.preview(now);
                let (utterance, addressed) = (heard.id, heard.addressed);
                drop(ids);
                // A request spoken with its wake phrase previews without the phrase.
                let text = match addressed
                    .then(|| wake_word::request(&text, wake_name(&state), &state.wake_chats))
                {
                    Some(wake_word::Phrase::Addressed(_, request)) => request,
                    _ => text.as_str(),
                };
                out.emit(
                    json!({"event":"live_wake_preview", "utterance_id":utterance,"text":text}),
                );
            }
        }
        ListenEvent::Transcript { id, text } => {
            let Some(HeardUtterance {
                id: utterance,
                wake,
                previewed,
                hearing_started,
                addressed,
            }) = live_state(ids).remove(&id)
            else {
                return;
            };
            if !state.hearing.remove(&utterance) {
                return;
            }
            if previewed && state.wake_word.as_ref().is_some_and(WakeWord::active) {
                out.emit(json!({"event":"live_wake_preview", "utterance_id":utterance,"text":""}));
            }
            let text = match (wake_playback, wake, text) {
                (None, None, text) => text,
                (Some(false), Some(onset), Ok(text)) => {
                    let phrase = wake_word::request(&text, wake_name(&state), &state.wake_chats);
                    let Some(wake) = state.wake_word.as_mut() else {
                        return;
                    };
                    let Some(request) = wake.admit(out, now, onset, &text, phrase) else {
                        wake.settle(out, Some(onset), addressed);
                        return;
                    };
                    Ok(request.to_owned())
                }
                // Wake standby reports only accepted speech, not background transcripts.
                (_, onset, _) => {
                    if let Some(wake) = state.wake_word.as_mut() {
                        wake.settle(out, onset, addressed);
                    }
                    return;
                }
            };
            match text {
                Ok(text) if !text.trim().is_empty() => {
                    if let Some(started) = hearing_started {
                        eprintln!(
                            "voice hearing_to_final_ms={}",
                            now.duration_since(started).as_millis()
                        );
                    }
                    if playback_control(live, &mut state, out, &text) {
                        // Settle the client's pending recognition without creating a chat message.
                        out.emit(json!({"event":"live_utterance","utterance_id":utterance,
                            "text":"","queued":false}));
                        return;
                    }
                    // A possible Identity address must be resolved before a new turn, never as
                    // steering for the Identity that is already answering.
                    let addressed = state.listen_params["resolve_voice_identity"] == true
                        && super::super::identity_context::voice_address(&text).is_some();
                    // Otherwise, steer the running turn unless earlier speech is already queued.
                    // Wake requests always take their own turn with the active Identity.
                    if busy.load(Ordering::SeqCst)
                        && !addressed
                        && wake_playback.is_none()
                        && state.utterances.is_empty()
                        && steer(live, &mut state, out, utterance, &text)
                    {
                        return;
                    }
                    let queued = busy.load(Ordering::SeqCst)
                        || !state.utterances.is_empty()
                        || state.speech.as_ref().is_some_and(|c| c.playing());
                    state.utterances.push_back(Utterance {
                        id: utterance,
                        text: text.clone(),
                    });
                    out.emit(json!({"event":"live_utterance","utterance_id":utterance,
                        "text":text,"queued":queued}));
                    emit_queue(&state, out);
                }
                // Noise without words: nothing to send.
                Ok(_) => {
                    out.emit(json!({"event":"live_utterance","utterance_id":utterance,
                        "text":"","queued":false}));
                }
                Err(message) => {
                    out.emit(json!({"event":"live_error","utterance_id":utterance,
                        "message":format!("could not transcribe what you said: {message}")}));
                }
            }
        }
        ListenEvent::Closed { error } if current => {
            state.mic = None;
            if let Some(wake) = &mut state.wake_word {
                wake.reset(out);
            }
            let mut event = json!({"event":"live_listening","listening":false,
                "reason":if error.is_some() { "error" } else { "stopped" }});
            if let Some(error) = error {
                event["message"] = json!(error);
            }
            out.emit(event);
        }
        _ => {}
    }
}
/// The selected Identity's spoken name, which a wake phrase may address.
fn wake_name(state: &LiveState) -> Option<&str> {
    let identity = &state.listen_params["identity_context"];
    identity["address_name"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .or_else(|| identity["name"].as_str())
}

/// The next heard utterance as an engine turn, once the agent is idle and nothing is being
/// read aloud (talking over a reply stops it, so speech never waits behind audio for long).
/// IDs are separate from client RPC ids so no unsolicited response is sent to a client.
pub(in crate::rpc) fn next_utterance(live: &Mutex<LiveState>, out: &Sender) -> Option<Value> {
    let mut state = live_state(live);
    if state.session.is_none()
        || !state.hearing.is_empty()
        || state.speech.as_ref().is_some_and(|c| c.playing())
    {
        return None;
    }
    let utterance = state.utterances.pop_front()?;
    emit_queue(&state, out);
    Some(
        json!({"id":format!("utterance:{}", utterance.id), "method":"live_listen",
        "_voice_session":state.session_seq,"_voice_revision":state.utterance_seq,
        "_utterance":utterance.id,"_heard":utterance.text,"params":state.listen_params}),
    )
}

/// Internal retry: release the actor's busy slot without reporting a completed turn.
#[derive(Debug)]
pub(super) struct Deferred;

impl std::fmt::Display for Deferred {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("speech resumed before voice dispatch")
    }
}

/// The channel, compute lease and Identity resolution can all delay admission. Check again
/// under the same lock as image consumption. Already finalized turns retain FIFO order.
pub(super) fn admit_dispatch(state: &mut LiveState, out: &Sender, request: &Value) -> Result<()> {
    let Some(id) = request["_utterance"].as_u64() else {
        return Ok(());
    };
    anyhow::ensure!(
        request["_voice_session"] == state.session_seq,
        "voice capture cancelled"
    );
    if request["_voice_revision"] != state.utterance_seq || !state.hearing.is_empty() {
        state.utterances.push_front(Utterance {
            id,
            text: request["_heard"]
                .as_str()
                .context("missing voice transcript")?
                .to_owned(),
        });
        emit_queue(state, out);
        return Err(anyhow::Error::msg(Deferred));
    }
    Ok(())
}

/// The `live_listen` options a recording keeps for the turn it becomes.
pub(in crate::rpc) fn listen_params(params: &Value) -> Value {
    Value::Object(
        [
            "client_context",
            "identity_context",
            "resolve_voice_identity",
        ]
        .into_iter()
        .filter_map(|key| params.get(key).map(|value| (key.to_owned(), value.clone())))
        .collect(),
    )
}

/// The outcome of a turn started from heard speech, in place of a response.
pub(in crate::rpc) fn emit_turn_done(out: &Sender, id: u64, result: Result<Value>) {
    let request_id = json!(format!("utterance:{id}"));
    let mut event = Sender::result_frame(&request_id, result, out.protocol());
    // Written as one literal so the schema test's event scan sees this event name.
    let header = json!({"event":"live_turn_done","utterance_id":id,"request_id":request_id});
    let frame = event.as_object_mut().expect("result frame");
    frame.remove("id");
    frame.extend(header.as_object().expect("event header").clone());
    out.emit(event);
}

/// Session switches must not turn speech meant for the previous chat into a new prompt.
/// The microphone stays open: it belongs to the live session, not the chat.
pub(in crate::rpc) fn end_session_audio(live: &Mutex<LiveState>, out: &Sender) {
    let mut state = live_state(live);
    stop_speech(&mut state);
    state.bookmark = None;
    if let Some(wake) = &mut state.wake_word {
        wake.reset(out);
    }
    if state.reply_surface.speaker_toggle() {
        set_spoken_replies(&mut state, false);
    }
    state.turn = None;
    state.hearing.clear();
    if !state.utterances.is_empty() {
        state.utterances.clear();
        emit_queue(&state, out);
    }
    state.listen_params = Value::Null;
    state.pending_images.clear();
    state.accepted_image_ids.clear();
}

/// One structured `live_playback` record per clip, so a stop or truncation can be traced to its
/// reason. Played samples are estimated from the wall clock (external players expose no playout
/// position) and capped at the clip length; lengths are known only for linear PCM.
fn playback_event(
    reason: &str,
    envelope: &PlaybackEnvelope,
    elapsed: Option<Duration>,
    trigger: Option<BargeTrigger>,
) -> Value {
    let (total, rate) = envelope.clip_samples().unzip();
    let played = match (elapsed, total, rate) {
        (None, ..) => Some(0),
        (Some(_), Some(total), _) if reason == "clip_end" => Some(total),
        (Some(elapsed), total, Some(rate)) => {
            let played = (elapsed.as_secs_f64() * f64::from(rate)) as u64;
            Some(total.map_or(played, |total| played.min(total)))
        }
        _ => None,
    };
    // Each read-out is one clip, so `clip` is always 0.
    let mut event = json!({"event":"live_playback","reason":reason,"clip":0,
        "samples_played":played,"samples_total":total,"sample_rate":rate,
        "underruns":envelope.underruns()});
    if let Some(trigger) = trigger {
        let round = |value: f32| (f64::from(value) * 1000.0).round() / 1000.0;
        event["rms"] = json!(round(trigger.rms));
        event["threshold"] = json!(round(trigger.threshold));
        event["voiced_ms"] = json!(trigger.voiced_ms);
    }
    event
}

/// A clip that never reached the player: discarded before playback, or not synthesized.
fn not_played(reason: &str) -> Value {
    playback_event(reason, &PlaybackEnvelope::default(), None, None)
}

fn begin_playback(
    live: &Mutex<LiveState>,
    emit: impl FnOnce(Value),
) -> (Arc<crate::voice::live::Playback>, Arc<PlaybackEnvelope>) {
    let mut state = live_state(live);
    if let Some(wake) = &mut state.wake_word {
        wake.reset_with(emit);
    }
    let playback = state.playback.clone();
    let envelope = playback.begin();
    (playback, envelope)
}

fn play(
    live: &Mutex<LiveState>,
    control: &Control,
    session: &LiveSession,
    audio: Audio,
    clip: &Clip,
    emit: &(impl Fn(Value) + Sync),
) -> Result<()> {
    // The session microphone hears this clip; its envelope is the echo reference.
    let (playback, envelope) = begin_playback(live, emit);
    let cancel = &clip.cancel;
    audio.seed_playback_envelope(&envelope);
    let started = Instant::now();
    {
        let mut state = live_state(live);
        if state.listening && !cancel.load(Ordering::SeqCst) {
            let duration = envelope
                .clip_samples()
                .filter(|(n, _)| *n > 0)
                .map(|(n, rate)| Duration::from_secs_f64(n as f64 / f64::from(rate)));
            state.bookmark = Some(Bookmark {
                text: clip.text.clone(),
                phrase: clip.phrase.clone(),
                started,
                duration,
                elapsed: None,
            });
        }
        if clip.created.is_some() {
            *live_state(&control.interrupted) = None;
        }
    }
    // A player invocation is a proxy, not evidence that a speaker produced sound.
    let call = clip
        .created
        .filter(|_| !cancel.load(Ordering::SeqCst))
        .map(|created| {
            let now = Instant::now();
            let turn = live_state(&control.turn_started).take();
            (created, now, turn)
        });
    let result = session.play(audio, cancel, Some(&envelope));
    let returned = Instant::now();
    playback.end();
    if let Some((created, called, turn)) = call {
        eprintln!(
            "voice clip_to_play_call_ms={}",
            called.duration_since(created).as_millis()
        );
        if let Some(turn) = turn {
            eprintln!(
                "voice turn_to_first_play_call_ms={}",
                called.duration_since(turn).as_millis()
            );
        }
        if cancel.load(Ordering::SeqCst)
            && let Some(interrupted) = *live_state(&control.interrupted)
            && (called..=returned).contains(&interrupted)
        {
            eprintln!(
                "voice interrupt_to_player_return_ms={}",
                returned.duration_since(interrupted).as_millis()
            );
        }
    }
    if let Some(mark) = live_state(live)
        .bookmark
        .as_mut()
        .filter(|mark| mark.started == started)
    {
        mark.elapsed = Some(if cancel.load(Ordering::SeqCst) {
            started.elapsed()
        } else {
            Duration::ZERO
        });
    }
    // Only a stopped clip can have been stopped by the user's speech.
    let trigger = if cancel.load(Ordering::SeqCst) {
        *live_state(&control.talk_over)
    } else {
        None
    };
    let reason = if trigger.is_some() {
        "barge_in"
    } else if cancel.load(Ordering::SeqCst) {
        if control.stopped.load(Ordering::SeqCst) {
            "stopped"
        } else {
            "superseded"
        }
    } else if result.is_err() {
        "error"
    } else {
        "clip_end"
    };
    emit(playback_event(
        reason,
        &envelope,
        Some(started.elapsed()),
        trigger,
    ));
    result
}

/// The closing `live_speech`, marked when the user's speech stopped it. The mark is consumed:
/// a reply that plays after an interruption ends unmarked.
fn speech_ended(control: &Control, cancelled: bool) -> Value {
    let mut event = json!({"event":"live_speech","speaking":false,"cancelled":cancelled});
    if cancelled && live_state(&control.talk_over).take().is_some() {
        event["talk_over"] = json!(true);
    }
    event
}

/// Explicit read-outs (including worker announcements) play in the same lane; the session
/// microphone stays open, so talking over one stops it like a reply.
pub(in crate::rpc) fn read_aloud(
    live: &Mutex<LiveState>,
    control: &Control,
    session: &LiveSession,
    text: &str,
    cancel: &Arc<AtomicBool>,
    emit: impl Fn(Value) + Sync,
) {
    emit(json!({"event":"live_speech","speaking":true}));
    let text = speakable(text, session.speech_limit());
    let result = with_prepared(
        session,
        std::iter::once(clip(text, None, cancel)),
        |ready| {
            let mut result = Ok(());
            for (clip, prepared) in ready {
                if clip.cancel.load(Ordering::SeqCst) {
                    emit(not_played("skipped"));
                    break;
                }
                let played = match prepared {
                    Ok(audio) => play(live, control, session, audio, &clip, &emit),
                    Err(error) => {
                        emit(not_played("error"));
                        Err(error)
                    }
                };
                result = result.and(played);
            }
            result
        },
    );
    let cancelled = cancel.load(Ordering::SeqCst);
    emit(speech_ended(control, cancelled));
    control.finished.store(true, Ordering::SeqCst);
    if !cancelled && let Err(error) = result {
        emit(json!({"event":"live_error","message":format!("{error:#}")}));
    }
}

/// Deduplicate the whole read-out, then narrow the synthesized range at handoff.
/// Keep all the text for Continue and Short version, never just the audio in flight.
#[derive(Clone)]
struct Clip {
    text: String,
    phrase: std::ops::Range<usize>,
    // None for a final reply or explicit read-out; otherwise the aside it belongs to
    // (`progress` or `side_reply`), reported as the events' `phase`.
    phase: Option<&'static str>,
    cancel: Arc<AtomicBool>,
    created: Option<Instant>,
}

fn clip(text: String, phase: Option<&'static str>, cancel: &Arc<AtomicBool>) -> Clip {
    Clip {
        phrase: 0..text.len(),
        text,
        phase,
        cancel: cancel.clone(),
        created: timing_start(),
    }
}

/// One turn's playback lane: progress updates, side replies and the final reply play here in
/// order. Shared by the turn's [`Stream`] and the side replies of its [`TurnBrief`].
pub(in crate::rpc) struct Lane {
    live: Arc<Mutex<LiveState>>,
    control: Arc<Control>,
    out: Sender,
    session: LiveSession,
    spoken_replies: Option<Arc<AtomicBool>>,
    audio: Arc<Mutex<()>>,
    queue: Mutex<PlaybackQueue>,
    /// The final reply was handed over (or the turn ended): nothing else joins the lane.
    closed: AtomicBool,
    /// Something was queued, so the lane reports when it finishes.
    used: AtomicBool,
}

#[derive(Default)]
struct PlaybackQueue {
    sender: Option<mpsc::Sender<Clip>>,
    last: Option<(String, Arc<AtomicBool>)>,
}

#[derive(PartialEq, Eq)]
enum Enqueue {
    Queued,
    Duplicate,
    Closed,
}

impl Lane {
    fn audible(&self) -> bool {
        !self.control.stopped.load(Ordering::SeqCst)
            && self.spoken_replies.as_ref().map_or_else(
                || !self.session.is_muted(),
                |enabled| enabled.load(Ordering::SeqCst),
            )
            && !self.closed.load(Ordering::SeqCst)
    }

    fn enqueue(&self, clip: Clip) -> Enqueue {
        let mut queue = live_state(&self.queue);
        if self.closed.load(Ordering::SeqCst) {
            return Enqueue::Closed;
        }
        if queue
            .last
            .as_ref()
            .is_some_and(|(text, cancel)| text == &clip.text && !cancel.load(Ordering::SeqCst))
        {
            return Enqueue::Duplicate;
        }
        let last = (clip.text.clone(), clip.cancel.clone());
        let sender = queue.sender.get_or_insert_with(|| {
            let (send, receive) = mpsc::channel();
            let (live, session, control, audio, out) = (
                self.live.clone(),
                self.session.clone(),
                self.control.clone(),
                self.audio.clone(),
                self.out.clone(),
            );
            // A client must not start a delegation announcement in the gaps between clips.
            out.emit(json!({"event":"live_speech_queue","delta":1}));
            thread::spawn(move || {
                drain(&live, &session, &control, &audio, &out, receive);
                out.emit(json!({"event":"live_speech_queue","delta":-1}));
            });
            send
        });
        if sender.send(clip).is_err() {
            return Enqueue::Closed;
        }
        queue.last = Some(last);
        self.used.store(true, Ordering::SeqCst);
        Enqueue::Queued
    }

    /// Read a side reply in the same lane as progress and the final reply.
    fn aside(&self, text: &str) -> bool {
        let text = speakable(text, self.session.speech_limit().min(SIDE_REPLY_CHARS));
        if text.is_empty() {
            return false;
        }
        let cancel = self.control.progress();
        self.enqueue(clip(text, Some("side_reply"), &cancel)) == Enqueue::Queued
    }

    fn close(&self) {
        let mut queue = live_state(&self.queue);
        self.closed.store(true, Ordering::SeqCst);
        queue.sender.take();
    }
}

pub(in crate::rpc) struct Stream {
    lane: Arc<Lane>,
    companion: Option<CompanionAck>,
}

struct CompanionAck {
    delivered: Option<String>,
    opening_speech_queued: Option<bool>,
    acknowledged_in_batch: bool,
}

/// Identify the handoff envelope before returning it to Desktop. Desktop still validates the
/// plan and is the only owner that can schedule it.
fn delegates(text: &str) -> bool {
    envelope_body(text)
        .and_then(|body| serde_json::from_str::<Value>(&body).ok())
        .is_some_and(|plan| plan["action"] == "delegate")
}

impl Stream {
    pub(in crate::rpc) fn start(
        live: &Arc<Mutex<LiveState>>,
        out: &Sender,
        desktop: Option<(bool, &Config)>,
    ) -> Option<Self> {
        let mut state = live_state(live);
        stop_speech(&mut state);
        let session = if let Some(session) = state.session.as_mut() {
            if let Some((_, config)) = desktop {
                session
                    .update_speaker(&crate::voice::VoiceEnv::from_config(config))
                    .ok()?;
            }
            session.clone()
        } else {
            let (_, config) = desktop?;
            let env = crate::voice::VoiceEnv::from_config(config);
            // An invalid live voice override must not disable typed acknowledgments.
            crate::voice::live::start(&env, None, Some(""))
                .or_else(|_| crate::voice::live::start(&env, Some(""), Some("")))
                .ok()?
        };
        let control = Arc::new(Control {
            turn_started: Mutex::new(timing_start()),
            ..Control::default()
        });
        if state.capture.is_some() || (desktop.is_none() && session.is_muted()) {
            control.stop();
        } else {
            state.speech = Some(control.clone());
        }
        Some(Self {
            lane: Arc::new(Lane {
                live: live.clone(),
                control,
                out: out.clone(),
                session,
                spoken_replies: desktop.map(|_| state.spoken_replies.clone()),
                audio: state.audio.clone(),
                queue: Mutex::default(),
                closed: AtomicBool::new(false),
                used: AtomicBool::new(false),
            }),
            companion: desktop
                .filter(|(companion, _)| *companion)
                .map(|_| CompanionAck {
                    delivered: None,
                    opening_speech_queued: None,
                    acknowledged_in_batch: false,
                }),
        })
    }

    pub(in crate::rpc) fn speaker_flag(&self) -> Option<Arc<AtomicBool>> {
        self.lane.spoken_replies.clone()
    }

    fn audible(&self) -> bool {
        self.lane.audible()
    }

    pub(in crate::rpc) fn discard_attempt(&mut self) {
        self.lane.control.discard_attempt();
    }

    pub(in crate::rpc) fn before_tool_batch(
        &mut self,
        lead: &str,
        opening_speech: Option<&str>,
        interrupt: &AtomicBool,
    ) {
        self.discard_attempt();
        let pending = self.needs_ack();
        if let Some(ack) = &mut self.companion {
            ack.acknowledged_in_batch = false;
            ack.opening_speech_queued = None;
        }
        if pending {
            self.acknowledge_work(lead, opening_speech, interrupt);
        }
    }

    fn needs_ack(&self) -> bool {
        self.companion
            .as_ref()
            .is_some_and(|ack| ack.delivered.is_none())
    }

    fn publish_ack(&mut self, text: String, spoken: bool) {
        let Some(ack) = &mut self.companion else {
            return;
        };
        self.lane.out.emit(json!({
            "event":"notice", "kind":"companion_ack", "message":text, "spoken":spoken
        }));
        ack.acknowledged_in_batch = true;
        ack.delivered = Some(text);
    }

    fn acknowledge_work(
        &mut self,
        lead: &str,
        opening_speech: Option<&str>,
        interrupt: &AtomicBool,
    ) {
        if !self.needs_ack() || interrupt.load(Ordering::SeqCst) {
            return;
        }
        let lead = visible_partial(lead);
        let limit = self.lane.session.speech_limit().min(200);
        let opening = opening_speech
            .map(str::trim)
            .filter(|text| text.chars().count() <= 200)
            .map(|text| speakable(text, limit))
            .filter(|text| !text.is_empty());
        let is_opening = opening.is_some();
        let text = opening.unwrap_or_else(|| speakable(lead, limit.min(180)));
        if text.is_empty() {
            return;
        }
        let live = self.lane.live.clone();
        let mut state = live_state(&live);
        let cancel = if is_opening {
            self.lane.control.progress()
        } else {
            live_state(&self.lane.control.acknowledgment).clone()
        };
        let spoken = self.audible()
            && state.capture.is_none()
            && !interrupt.load(Ordering::SeqCst)
            && self
                .lane
                .enqueue(clip(text.clone(), Some("progress"), &cancel))
                == Enqueue::Queued;
        if is_opening {
            if spoken {
                state.last_progress = Some(Instant::now());
            }
            if let Some(ack) = &mut self.companion {
                ack.opening_speech_queued = Some(spoken);
            }
        }
        if !interrupt.load(Ordering::SeqCst) {
            self.publish_ack(text, spoken);
        }
    }

    fn already_acknowledged(&self, text: &str) -> bool {
        self.companion
            .as_ref()
            .and_then(|ack| ack.delivered.as_deref())
            == Some(text)
    }

    fn final_speech(&self, text: &str) -> String {
        // Desktop strips the handoff envelope from the transcript; speech must match it.
        let text = strip_envelope(text);
        let limit = self.lane.session.speech_limit();
        let Some(ack) = self
            .companion
            .as_ref()
            .and_then(|ack| ack.delivered.as_deref())
        else {
            return speakable(text, limit);
        };
        let spoken = speakable(text, limit.saturating_add(ack.chars().count()));
        let rest = spoken
            .strip_prefix(ack)
            .filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
            .unwrap_or(&spoken);
        speakable(rest.trim_start(), limit)
    }

    /// The turn started a tool: the step a side reply describes.
    pub(in crate::rpc) fn step(&self, name: &str, summary: &str) {
        let mut state = live_state(&self.lane.live);
        if let Some(turn) = state.turn.as_mut().filter(|turn| {
            turn.lane
                .as_ref()
                .is_some_and(|lane| Arc::ptr_eq(lane, &self.lane))
        }) {
            let summary = summary.trim();
            turn.step = Some(if summary.is_empty() {
                name.to_owned()
            } else {
                format!("{name}: {summary}")
            });
        }
    }

    pub(in crate::rpc) fn progress(&mut self, text: &str, interrupt: &AtomicBool) -> &'static str {
        if text.is_empty() || text.chars().count() > 200 {
            return "Speech dropped: supply between 1 and 200 characters.";
        }
        let text = speakable(text, self.lane.session.speech_limit().min(200));
        if text.is_empty() {
            return "Speech dropped: no speakable text.";
        }
        if let Some(queued) = self
            .companion
            .as_mut()
            .and_then(|ack| ack.opening_speech_queued.take())
        {
            return if queued {
                "Queued for speech."
            } else {
                "Acknowledgment delivered as text."
            };
        }
        if self.already_acknowledged(&text)
            || self
                .companion
                .as_ref()
                .is_some_and(|ack| ack.acknowledged_in_batch)
        {
            return "That acknowledgment was already delivered.";
        }
        let mut state = live_state(&self.lane.live);
        if !self.audible() || state.capture.is_some() || interrupt.load(Ordering::SeqCst) {
            return "Speech dropped: live voice is muted or stopped.";
        }
        let now = Instant::now();
        if state
            .last_progress
            .is_some_and(|last| now.duration_since(last) < PROGRESS_INTERVAL)
        {
            return "Speech dropped: live progress is limited to one update every 5 seconds.";
        }
        let cancel = self.lane.control.progress();
        match self.lane.enqueue(clip(text, Some("progress"), &cancel)) {
            Enqueue::Queued => {
                state.last_progress = Some(now);
                "Queued for speech."
            }
            Enqueue::Duplicate => "Speech dropped: identical to the previous line.",
            Enqueue::Closed => "Speech dropped: live playback is unavailable.",
        }
    }

    pub(in crate::rpc) fn finish(mut self, final_text: &str, interrupt: &AtomicBool) -> bool {
        if self.companion.is_some() && delegates(final_text) {
            self.acknowledge_work(final_text, None, interrupt);
        }
        // Linearize the playback promise with live_mute/stop/abort.
        let live = self.lane.live.clone();
        let _state = live_state(&live);
        if !self.audible() || interrupt.load(Ordering::SeqCst) {
            return false;
        }
        let text = self.final_speech(final_text);
        // The whole reply plays after any clips already in the lane, without cancelling them.
        let queued_final = !text.is_empty()
            && self
                .lane
                .enqueue(clip(text, None, &self.lane.control.attempt()))
                == Enqueue::Queued;
        self.lane
            .control
            .final_committed
            .store(queued_final, Ordering::SeqCst);
        self.lane.close();
        queued_final
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // Even if the turn fails before producing a final reply, let accepted lines drain.
        // User cancellation already stops the playback control independently of the turn.
        self.lane.close();
        if !self.lane.used.load(Ordering::SeqCst) {
            // Nothing was queued for speech: heard utterances need not wait for it.
            self.lane.control.finished.store(true, Ordering::SeqCst);
        }
    }
}

/// Hand off each prepared clip before starting the next one, so synthesis runs ahead of playback
/// without adding a second playback lane or getting more than one clip ahead.
fn with_prepared<T>(
    session: &LiveSession,
    clips: impl Iterator<Item = Clip> + Send,
    play: impl FnOnce(mpsc::Receiver<(Clip, Result<Audio>)>) -> T,
) -> T {
    thread::scope(|scope| {
        let (send, ready) = mpsc::sync_channel(0);
        scope.spawn(move || {
            for mut clip in clips {
                let phrases = if clip.phase.is_none() {
                    crate::voice::speakable::speech_phrases(&clip.text)
                } else {
                    vec![clip.text.as_str()]
                };
                let mut offset = 0;
                for phrase in phrases {
                    if offset > 0 && clip.cancel.load(Ordering::SeqCst) {
                        break;
                    }
                    clip.phrase = offset..offset + phrase.len();
                    offset = clip.phrase.end;
                    let started = timing_start();
                    let audio = session.synthesize(phrase, &clip.cancel);
                    let failed = audio.is_err();
                    if let Some(started) = started
                        && !failed
                        && !clip.cancel.load(Ordering::SeqCst)
                    {
                        eprintln!("voice synthesis_ms={}", started.elapsed().as_millis());
                    }
                    if send.send((clip.clone(), audio)).is_err() {
                        return;
                    }
                    if failed {
                        break;
                    }
                }
            }
        });
        play(ready)
    })
}

fn drain(
    live: &Mutex<LiveState>,
    session: &LiveSession,
    control: &Control,
    audio: &Mutex<()>,
    out: &Sender,
    queue: mpsc::Receiver<Clip>,
) {
    let clips = std::iter::from_fn(move || {
        while !control.stopped.load(Ordering::SeqCst) {
            match queue.recv_timeout(Duration::from_millis(50)) {
                Ok(clip) => return Some(clip),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        None
    });
    with_prepared(session, clips, |ready| {
        let _audio = live_state(audio);
        let mut final_open = false;
        let mut final_error = None;
        let aside_emit = |phase: &str, mut event: Value| {
            if event["event"] != "live_level" {
                event["phase"] = json!(phase);
            }
            out.emit(event);
        };
        // The aside (progress or side reply) whose `live_speech` is open.
        let mut aside_open: Option<&'static str> = None;
        let mut aside_error = None;
        for (clip, prepared) in ready {
            let emit = |event| match clip.phase {
                Some(phase) => aside_emit(phase, event),
                None => {
                    out.emit(event);
                }
            };
            if clip.cancel.load(Ordering::SeqCst) {
                emit(not_played("skipped"));
            } else {
                match clip.phase {
                    Some(phase) if aside_open.is_none() => {
                        emit(json!({"event":"live_speech","speaking":true}));
                        aside_open = Some(phase);
                    }
                    None if !final_open => {
                        emit(json!({"event":"live_speech","speaking":true}));
                        final_open = true;
                    }
                    _ => {}
                }
                let result = match prepared {
                    Ok(audio) => play(live, control, session, audio, &clip, &emit),
                    Err(error) => {
                        emit(not_played("error"));
                        Err(error)
                    }
                };
                let cancelled = clip.cancel.load(Ordering::SeqCst);
                if !cancelled && let Err(error) = result {
                    let event = json!({"event":"live_error","message":format!("{error:#}")});
                    if clip.phase.is_some() {
                        aside_error = Some(event);
                    } else {
                        final_error = Some(event);
                    }
                }
                if cancelled
                    && clip.phase.is_none()
                    && final_open
                    && !control.stopped.load(Ordering::SeqCst)
                {
                    // Interrupted, not stopped: this read-out ends now and the final reply
                    // opens its own when it comes.
                    out.emit(speech_ended(control, true));
                    final_open = false;
                }
            }
            if let Some(phase) = clip.phase
                && aside_open == Some(phase)
            {
                let cancelled = clip.cancel.load(Ordering::SeqCst);
                aside_emit(phase, speech_ended(control, cancelled));
                if let Some(event) = aside_error.take()
                    && !cancelled
                {
                    aside_emit(phase, event);
                }
                aside_open = None;
            }
        }
        if let Some(phase) = aside_open {
            // A stop can close the synthesis lane before it hands off the last aside clip.
            aside_emit(phase, speech_ended(control, true));
        }
        if !final_open && control.final_committed.load(Ordering::SeqCst) {
            // A stop can race a committed final before synthesis starts. Still complete
            // the playback pair so the client does not wait for an event that never comes.
            out.emit(json!({"event":"live_speech","speaking":true}));
            final_open = true;
        }
        if final_open {
            out.emit(speech_ended(
                control,
                control.stopped.load(Ordering::SeqCst),
            ));
        }
        if !control.stopped.load(Ordering::SeqCst)
            && let Some(event) = final_error
        {
            out.emit(event);
        }
    });
    control.finished.store(true, Ordering::SeqCst);
}

#[cfg(all(test, unix))]
mod tests;
