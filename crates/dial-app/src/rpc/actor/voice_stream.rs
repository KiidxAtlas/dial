//! One ordered playback lane, with synthesis of the remaining clip during first-clip playback.
use super::*;
use crate::voice::{
    live::{BargeTrigger, LiveSession, PlaybackEnvelope},
    speakable::speakable,
    tts::{Audio, FirstSentence, split_clips},
};

const PROGRESS_INTERVAL: Duration = Duration::from_secs(5);
const PROGRESS_GRACE: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(in crate::rpc) struct Control {
    stopped: AtomicBool,
    progress: Arc<AtomicBool>,
    final_attempt: Mutex<Arc<AtomicBool>>,
    final_committed: AtomicBool,
}

impl Control {
    pub(in crate::rpc) fn attempt(&self) -> Arc<AtomicBool> {
        live_state(&self.final_attempt).clone()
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
        self.progress.store(true, Ordering::SeqCst);
        self.attempt().store(true, Ordering::SeqCst);
    }
}

/// One confirmed interruption, kept until the controller can admit the next turn.
/// IDs are separate from client RPC ids so no unsolicited response is sent to a client.
pub(in crate::rpc) struct BargeIn {
    id: u64,
    result: Option<Result<String>>,
}

pub(in crate::rpc) fn ready_listen(live: &Mutex<LiveState>) -> Option<Value> {
    let state = live_state(live);
    let barge = state
        .barge_in
        .as_ref()
        .filter(|barge| barge.result.is_some())?;
    Some(
        json!({"id":format!("barge-in:{}", barge.id), "method":"live_listen",
        "_barge_in":barge.id,"params":state.listen_params}),
    )
}

fn take_listen(state: &mut LiveState, id: u64) -> Option<(BargeIn, bool)> {
    let barge = state.barge_in.take_if(|barge| barge.id == id)?;
    let cancelled = state
        .capture
        .take()
        .is_none_or(|cancel| cancel.load(Ordering::SeqCst));
    Some((barge, cancelled))
}

pub(in crate::rpc) fn heard(live: &Mutex<LiveState>, id: u64) -> Result<String> {
    let (barge, cancelled) =
        take_listen(&mut live_state(live), id).context("no barge-in recording is pending")?;
    if cancelled {
        anyhow::bail!("voice capture cancelled");
    }
    barge.result.context("barge-in recording did not finish")?
}

pub(in crate::rpc) fn settle_listen(live: &Mutex<LiveState>, id: u64) {
    take_listen(&mut live_state(live), id);
}

/// The `live_listen` options a recording keeps for the turn it becomes.
pub(in crate::rpc) fn listen_params(params: &Value) -> Value {
    Value::Object(
        ["client_context", "identity_context"]
            .into_iter()
            .filter_map(|key| params.get(key).map(|value| (key.to_owned(), value.clone())))
            .collect(),
    )
}

/// A `live_listen` while a turn runs keeps the microphone open without starting a turn. Speech
/// stops playback, never the turn, and is recorded like a talk-over, so the controller sends it
/// once the turn ends (`ready_listen`). The capture uses the talk-over microphone choice, so a
/// Bluetooth headset microphone is never opened only to monitor. Listening ends when the turn
/// does, or on stop, mute or abort, with a `live_monitor` event.
pub(in crate::rpc) fn listen_during_turn(
    live: &Arc<Mutex<LiveState>>,
    out: &Sender,
    busy: &Arc<AtomicBool>,
    params: &Value,
) -> Result<Value> {
    let (session, cancel) = {
        let mut state = live_state(live);
        let session = state
            .session
            .clone()
            .context("no live voice session is active")?;
        anyhow::ensure!(
            !session.is_muted(),
            coded(
                ErrorCode::Refused,
                "replies are muted; the microphone opens once the turn ends"
            )
        );
        anyhow::ensure!(
            state.barge_in_events && session.barge_in_enabled(),
            coded(
                ErrorCode::Busy,
                "agent busy; talking during a turn needs voice.live.barge_in"
            )
        );
        anyhow::ensure!(
            state.turn_monitor.is_none() && state.barge_in.is_none() && state.capture.is_none(),
            coded(ErrorCode::Busy, "the microphone is already listening")
        );
        state.listen_params = listen_params(params);
        let cancel = Arc::new(AtomicBool::new(false));
        state.turn_monitor = Some(cancel.clone());
        (session, cancel)
    };
    let (live, out, busy) = (live.clone(), out.clone(), busy.clone());
    thread::spawn(move || monitor_turn(&live, &out, &busy, &session, &cancel));
    Ok(json!({"monitoring":true}))
}

fn monitor_turn(
    live: &Mutex<LiveState>,
    out: &Sender,
    busy: &AtomicBool,
    session: &LiveSession,
    cancel: &Arc<AtomicBool>,
) {
    // A clip being played has its own talk-over monitor; wait instead of opening a second capture.
    let playing = || {
        let audio = live_state(live).audio.clone();
        matches!(audio.try_lock(), Err(std::sync::TryLockError::WouldBlock))
    };
    let ours = |state: &LiveState| {
        state
            .turn_monitor
            .as_ref()
            .is_some_and(|monitor| Arc::ptr_eq(monitor, cancel))
    };
    loop {
        if cancel.load(Ordering::SeqCst) || !busy.load(Ordering::SeqCst) {
            break;
        }
        if playing() {
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        let segment = AtomicBool::new(false);
        let done = AtomicBool::new(false);
        let request = std::cell::Cell::new(None);
        let result = thread::scope(|scope| {
            scope.spawn(|| {
                while !done.load(Ordering::SeqCst) {
                    if cancel.load(Ordering::SeqCst) || !busy.load(Ordering::SeqCst) || playing() {
                        segment.store(true, Ordering::SeqCst);
                        return;
                    }
                    thread::sleep(Duration::from_millis(50));
                }
            });
            let result = session.monitor_playback(
                &PlaybackEnvelope::default(),
                &segment,
                cancel,
                |_| {
                    let mut state = live_state(live);
                    if segment.load(Ordering::SeqCst)
                        || cancel.load(Ordering::SeqCst)
                        || !ours(&state)
                        || state.capture.is_some()
                        || state.barge_in.is_some()
                        || session.is_muted()
                    {
                        return None;
                    }
                    let capture = Arc::new(AtomicBool::new(false));
                    state.barge_in_seq += 1;
                    let id = state.barge_in_seq;
                    state.barge_in = Some(BargeIn { id, result: None });
                    state.capture = Some(capture.clone());
                    state.turn_monitor = None;
                    // Talking stops what is being read aloud; the turn keeps running.
                    stop_speech(&mut state);
                    request.set(Some(id));
                    out.emit(
                        json!({"event":"live_speech","speaking":false,"cancelled":true,
                        "barge_in_id":id}),
                    );
                    Some(capture)
                },
                &mut |level| {
                    let id = request.get().expect("confirmed before recording");
                    let state = live_state(live);
                    if state.barge_in.as_ref().is_none_or(|barge| barge.id != id) {
                        return;
                    }
                    let rms = (f64::from(level.rms) * 1000.0).round() / 1000.0;
                    out.emit(
                        json!({"event":"live_level","level":rms,"speech":level.speech,
                        "barge_in_id":id,"request_id":format!("barge-in:{id}")}),
                    );
                },
            );
            done.store(true, Ordering::SeqCst);
            result
        });
        if let Some(id) = request.get() {
            let mut state = live_state(live);
            if let Some(barge) = state.barge_in.as_mut().filter(|barge| barge.id == id) {
                barge.result = result;
            }
            return;
        }
        // Paused for playback: listen again once it ends. Otherwise there is no usable
        // microphone (or only a Bluetooth headset's), so the turn runs with it closed.
        if !(segment.load(Ordering::SeqCst) && ours(&live_state(live))) {
            break;
        }
    }
    let reason = if cancel.load(Ordering::SeqCst) {
        "stopped"
    } else if !busy.load(Ordering::SeqCst) {
        "turn_ended"
    } else {
        "unavailable"
    };
    let mut state = live_state(live);
    if ours(&state) {
        state.turn_monitor = None;
    }
    drop(state);
    out.emit(json!({"event":"live_monitor","listening":false,"reason":reason}));
}

/// While the turn runs, show what a finished talk-over recording heard; it is sent once the
/// turn ends (`ready_listen`).
pub(in crate::rpc) fn announce_queued(live: &Mutex<LiveState>, out: &Sender) {
    let mut state = live_state(live);
    let Some((id, text)) = state
        .barge_in
        .as_ref()
        .and_then(|barge| match &barge.result {
            Some(Ok(text)) if !text.trim().is_empty() => Some((barge.id, text.clone())),
            _ => None,
        })
    else {
        return;
    };
    if state.queued_shown == Some(id) {
        return;
    }
    state.queued_shown = Some(id);
    drop(state);
    out.emit(json!({"event":"live_queued","barge_in_id":id,"text":text}));
}

pub(in crate::rpc) fn emit_listen_done(out: &Sender, id: u64, result: Result<Value>) {
    let request_id = json!(format!("barge-in:{id}"));
    let mut event = Sender::result_frame(&request_id, result, out.protocol());
    // Written as one literal so the schema test's event scan sees this event name.
    let header = json!({"event":"live_barge_in_done","barge_in_id":id,"request_id":request_id});
    let frame = event.as_object_mut().expect("result frame");
    frame.remove("id");
    frame.extend(header.as_object().expect("event header").clone());
    out.emit(event);
}

/// Session switches must not turn a recording from the previous chat into a new prompt.
/// The actor owns admission here, so no internal live_listen can already be queued.
pub(in crate::rpc) fn end_session_audio(live: &Mutex<LiveState>, out: &Sender) {
    let mut state = live_state(live);
    stop_speech(&mut state);
    stop_turn_monitor(&mut state);
    if let Some(barge) = state.barge_in.take() {
        stop_capture(&mut state);
        state.capture = None;
        emit_listen_done(
            out,
            barge.id,
            Err(anyhow::anyhow!("voice capture cancelled")),
        );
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
    clip: usize,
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
    let mut event = json!({"event":"live_playback","reason":reason,"clip":clip,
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
fn not_played(reason: &str, clip: usize) -> Value {
    playback_event(reason, clip, &PlaybackEnvelope::default(), None, None)
}

fn play(
    live: &Mutex<LiveState>,
    control: &Control,
    session: &LiveSession,
    audio: Audio,
    clip: usize,
    cancel: &Arc<AtomicBool>,
    emit: &(impl Fn(Value) + Sync),
) -> (Result<()>, bool) {
    let listener = {
        let state = live_state(live);
        state
            .session
            .as_ref()
            .filter(|s| state.barge_in_events && s.barge_in_enabled())
            .cloned()
    };
    let envelope = PlaybackEnvelope::default();
    audio.seed_playback_envelope(&envelope);
    let started = Instant::now();
    let trigger = Mutex::new(None);
    let report = |result: &Result<()>| {
        let trigger = *live_state(&trigger);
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
            clip,
            &envelope,
            Some(started.elapsed()),
            trigger,
        ));
    };
    let Some(listener) = listener else {
        let result = session.play(audio, cancel, Some(&envelope));
        report(&result);
        return (result, false);
    };
    let ended = AtomicBool::new(false);
    thread::scope(|scope| {
        let monitor = scope.spawn(|| {
            use std::cell::Cell;
            let request = Cell::new(None);
            let result = listener.monitor_playback(&envelope, &ended, cancel, |cause| {
                let mut state = live_state(live);
                if ended.load(Ordering::SeqCst) || cancel.load(Ordering::SeqCst)
                    || state.capture.is_some() || listener.is_muted()
                    || !state.speech.as_deref().is_some_and(|owner| std::ptr::eq(owner, control))
                {
                    return None;
                }
                let capture = Arc::new(AtomicBool::new(false));
                state.barge_in_seq += 1;
                let id = state.barge_in_seq;
                state.barge_in = Some(BargeIn { id, result: None });
                state.capture = Some(capture.clone());
                *live_state(&trigger) = Some(cause);
                stop_speech(&mut state);
                request.set(Some(id));
                emit(json!({"event":"live_speech","speaking":false,"cancelled":true,"barge_in_id":id}));
                Some(capture)
            }, &mut |level| {
                let id = request.get().expect("confirmed before recording");
                let state = live_state(live);
                if state.barge_in.as_ref().is_none_or(|barge| barge.id != id) {
                    return;
                }
                let rms = (f64::from(level.rms) * 1000.0).round() / 1000.0;
                emit(json!({"event":"live_level","level":rms,"speech":level.speech,
                    "barge_in_id":id,"request_id":format!("barge-in:{id}")}));
            });
            if let Some(id) = request.get() {
                let mut state = live_state(live);
                if let Some(barge) = state.barge_in.as_mut().filter(|barge| barge.id == id) {
                    barge.result = result;
                }
                true
            } else {
                false
            }
        });
        let result = session.play(audio, cancel, Some(&envelope));
        ended.store(true, Ordering::SeqCst);
        // Report the stop now; a confirmed talk-over keeps the monitor recording.
        report(&result);
        (result, monitor.join().expect("voice monitor panicked"))
    })
}

/// Explicit read-outs (including worker announcements) share the playback monitor.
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
    let (result, barged) = with_prepared(session, clips(&text, false, cancel), |ready| {
        let mut result = Ok(());
        for (clip, prepared) in ready {
            if clip.cancel.load(Ordering::SeqCst) {
                emit(not_played("skipped", clip.index));
                break;
            }
            let (played, barged) = match prepared {
                Ok(audio) => play(live, control, session, audio, clip.index, cancel, &emit),
                Err(error) => {
                    emit(not_played("error", clip.index));
                    (Err(error), false)
                }
            };
            result = result.and(played);
            if barged {
                return (result, true);
            }
        }
        (result, false)
    });
    let cancelled = cancel.load(Ordering::SeqCst);
    if !barged {
        emit(json!({"event":"live_speech","speaking":false,"cancelled":cancelled}));
    }
    if !cancelled && let Err(error) = result {
        emit(json!({"event":"live_error","message":format!("{error:#}")}));
    }
}

struct Clip {
    text: String,
    // 0 for the first sentence, 1 for the remainder.
    index: usize,
    // None for a final reply or explicit read-out; otherwise whether this ends a progress update.
    progress_last: Option<bool>,
    cancel: Arc<AtomicBool>,
}

fn clips(text: &str, progress: bool, cancel: &Arc<AtomicBool>) -> impl Iterator<Item = Clip> {
    let (first, tail) = split_clips(text);
    [Some(first), tail]
        .into_iter()
        .flatten()
        .enumerate()
        .map(move |(i, text)| Clip {
            text: text.to_owned(),
            index: i,
            progress_last: progress.then_some(i == 1 || tail.is_none()),
            cancel: cancel.clone(),
        })
}

pub(in crate::rpc) struct Stream {
    live: Arc<Mutex<LiveState>>,
    control: Arc<Control>,
    out: Sender,
    session: LiveSession,
    audio: Arc<Mutex<()>>,
    first: FirstSentence,
    early: bool,
    queued_final: bool,
    queued_progress: bool,
    queue: Option<mpsc::Sender<Clip>>,
}

impl Stream {
    pub(in crate::rpc) fn start(
        live: &Arc<Mutex<LiveState>>,
        out: &Sender,
        early: bool,
    ) -> Option<Self> {
        let mut state = live_state(live);
        stop_speech(&mut state);
        let session = state.session.clone()?;
        let control = Arc::new(Control::default());
        if session.is_muted() || state.capture.is_some() {
            control.stop();
        } else {
            state.speech = Some(control.clone());
        }
        Some(Self {
            live: live.clone(),
            control,
            out: out.clone(),
            first: FirstSentence::new(session.speech_limit()),
            session,
            audio: state.audio.clone(),
            early,
            queued_final: false,
            queued_progress: false,
            queue: None,
        })
    }

    pub(in crate::rpc) fn audible(&self) -> bool {
        !self.control.stopped.load(Ordering::SeqCst) && !self.session.is_muted()
    }

    pub(in crate::rpc) fn discard_attempt(&mut self) {
        self.control.discard_attempt();
        self.first = FirstSentence::new(self.session.speech_limit());
        self.queued_final = false;
    }

    pub(in crate::rpc) fn before_tool_batch(&mut self) {
        self.discard_attempt();
        self.early = false;
    }

    pub(in crate::rpc) fn push(&mut self, text: &str) {
        if !self.early || !self.audible() {
            return;
        }
        if let Some(sentence) = self.first.push(text) {
            let sentence = speakable(&sentence, usize::MAX);
            if !sentence.is_empty() {
                self.queued_final |= self.enqueue(Clip {
                    text: sentence,
                    index: 0,
                    progress_last: None,
                    cancel: self.control.attempt(),
                });
            }
        }
    }

    pub(in crate::rpc) fn progress(&mut self, text: &str, interrupt: &AtomicBool) -> &'static str {
        if text.is_empty() || text.chars().count() > 200 {
            return "Speech dropped: supply between 1 and 200 characters.";
        }
        let text = speakable(text, self.session.speech_limit().min(200));
        if text.is_empty() {
            return "Speech dropped: no speakable text.";
        }
        let mut state = live_state(&self.live);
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
        state.last_progress = Some(now);
        drop(state);
        let cancel = self.control.progress.clone();
        if clips(&text, true, &cancel).all(|clip| self.enqueue(clip)) {
            self.queued_progress = true;
            "Queued for speech."
        } else {
            "Speech dropped: live playback is unavailable."
        }
    }

    fn enqueue(&mut self, clip: Clip) -> bool {
        let queue = self.queue.get_or_insert_with(|| {
            let (send, receive) = mpsc::channel();
            let (session, control, audio, out) = (
                self.session.clone(),
                self.control.clone(),
                self.audio.clone(),
                self.out.clone(),
            );
            let live = self.live.clone();
            thread::spawn(move || drain(&live, &session, &control, &audio, &out, receive));
            send
        });
        queue.send(clip).is_ok()
    }

    pub(in crate::rpc) fn finish(mut self, final_text: &str) -> bool {
        // Linearize the playback promise with live_mute/stop/abort.
        let live = self.live.clone();
        let _state = live_state(&live);
        if !self.audible() {
            return false;
        }
        if self.queued_progress {
            let cancel = self.control.progress.clone();
            thread::spawn(move || {
                thread::sleep(PROGRESS_GRACE);
                cancel.store(true, Ordering::SeqCst);
            });
        }
        if self.queued_final && self.first.tail(final_text).is_none() {
            self.discard_attempt();
        }
        if self.queued_final {
            let (tail, remaining) = self.first.tail(final_text).expect("accepted early prefix");
            if remaining > 0 {
                let tail = speakable(tail, remaining);
                if !tail.is_empty() {
                    self.enqueue(Clip {
                        text: tail,
                        index: 1,
                        progress_last: None,
                        cancel: self.control.attempt(),
                    });
                }
            }
        } else {
            let text = speakable(final_text, self.session.speech_limit());
            if !text.is_empty() {
                let cancel = self.control.attempt();
                self.queued_final = clips(&text, false, &cancel).all(|clip| self.enqueue(clip));
            }
        }
        self.control
            .final_committed
            .store(self.queued_final, Ordering::SeqCst);
        self.queue.take();
        self.queued_final
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        if self.queue.is_some() {
            self.control.stop();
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
            for clip in clips {
                let audio = session.synthesize(&clip.text, &clip.cancel);
                if send.send((clip, audio)).is_err() {
                    break;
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
        let progress_emit = |mut event: Value| {
            if event["event"] != "live_level" {
                event["phase"] = json!("progress");
            }
            out.emit(event);
        };
        let mut progress_open = false;
        let mut progress_error = None;
        for (clip, prepared) in ready {
            let progress = clip.progress_last.is_some();
            let emit = |event| {
                if progress {
                    progress_emit(event)
                } else {
                    out.emit(event);
                }
            };
            if clip.cancel.load(Ordering::SeqCst) {
                emit(not_played("skipped", clip.index));
            } else {
                let open = if progress {
                    &mut progress_open
                } else {
                    &mut final_open
                };
                if !*open {
                    emit(json!({"event":"live_speech","speaking":true}));
                    *open = true;
                }
                let (result, barged) = match prepared {
                    Ok(audio) => play(
                        live,
                        control,
                        session,
                        audio,
                        clip.index,
                        &clip.cancel,
                        &emit,
                    ),
                    Err(error) => {
                        emit(not_played("error", clip.index));
                        (Err(error), false)
                    }
                };
                if barged {
                    return;
                }
                if !clip.cancel.load(Ordering::SeqCst)
                    && let Err(error) = result
                {
                    let event = json!({"event":"live_error","message":format!("{error:#}")});
                    if progress {
                        progress_error = Some(event);
                    } else {
                        final_error = Some(event);
                    }
                }
            }
            if clip.progress_last == Some(true) && progress_open {
                let cancelled = clip.cancel.load(Ordering::SeqCst);
                progress_emit(
                    json!({"event":"live_speech","speaking":false,"cancelled":cancelled}),
                );
                if let Some(event) = progress_error.take()
                    && !cancelled
                {
                    progress_emit(event);
                }
                progress_open = false;
            }
        }
        if progress_open {
            // A stop can close the synthesis lane before it hands off the last progress clip.
            progress_emit(json!({"event":"live_speech","speaking":false,"cancelled":true}));
        }
        if !final_open && control.final_committed.load(Ordering::SeqCst) {
            // A stop can race a committed final before synthesis starts. Still complete
            // the playback pair so the client does not wait for an event that never comes.
            out.emit(json!({"event":"live_speech","speaking":true}));
            final_open = true;
        }
        if final_open {
            out.emit(json!({"event":"live_speech","speaking":false,"cancelled":control.stopped.load(Ordering::SeqCst)}));
        }
        if !control.stopped.load(Ordering::SeqCst)
            && let Some(event) = final_error
        {
            out.emit(event);
        }
    });
}
