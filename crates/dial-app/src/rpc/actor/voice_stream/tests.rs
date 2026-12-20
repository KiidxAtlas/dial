use super::*;

fn sender() -> Sender {
    sender_with(crate::output::StdoutWriter::new().unwrap())
}

fn sender_with(writer: crate::output::StdoutWriter) -> Sender {
    Sender {
        output: Arc::new(Mutex::new(Output {
            acp: None,
            protocol: DEFAULT_PROTOCOL_VERSION,
            interactive: false,
            draft_review: false,
            tree_events: true,
            envelope: Envelope::default(),
        })),
        writer,
        failed: Arc::new(AtomicBool::new(false)),
        failure: Arc::new(OnceLock::new()),
    }
}

/// A recorder that never ends and a transcriber that is never reached: enough to open the
/// session microphone without audio hardware.
fn env(dir: &std::path::Path, talk_over: bool) -> crate::voice::VoiceEnv {
    use crate::config::voice::{CaptureChoice, SttBackendChoice};
    use std::os::unix::fs::PermissionsExt;
    let whisper = dir.join("whisper");
    std::fs::write(&whisper, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&whisper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let opened = dir.join("opened");
    let mut env = crate::voice::VoiceEnv {
        voice: Default::default(),
        user_dir: dir.to_path_buf(),
    };
    env.voice.live.barge_in = talk_over;
    env.voice.stt.enabled = true;
    env.voice.stt.backend = SttBackendChoice::WhisperCpp;
    env.voice.stt.whisper_cpp_program = whisper.clone();
    env.voice.stt.whisper_cpp_model = Some(whisper);
    env.voice.stt.capture = CaptureChoice::Command;
    env.voice.stt.capture_command = vec![
        "/bin/sh".into(),
        "-c".into(),
        "echo $$ >> \"$1\"; exec sleep 60".into(),
        "mic".into(),
        opened.display().to_string(),
    ];
    env
}

fn live_session(dir: &std::path::Path, talk_over: bool) -> Arc<Mutex<LiveState>> {
    Arc::new(Mutex::new(LiveState {
        session: Some(crate::voice::live::start(&env(dir, talk_over), None, None).unwrap()),
        listening: true,
        ..LiveState::default()
    }))
}

/// Feed one listener event as the session microphone would.
fn event(live: &Arc<Mutex<LiveState>>, busy: bool, event: ListenEvent) {
    event_with(live, busy, &sender(), event);
}

fn event_with(live: &Arc<Mutex<LiveState>>, busy: bool, out: &Sender, event: ListenEvent) {
    let generation = live_state(live).session_seq;
    let ids = IDS.with(|ids| ids.clone());
    heard(
        live,
        out,
        &AtomicBool::new(busy),
        0,
        generation,
        &ids,
        event,
    );
}

thread_local! {
    static IDS: Arc<Mutex<HashMap<u64, HeardUtterance>>> = Arc::default();
}

fn say(live: &Arc<Mutex<LiveState>>, busy: bool, id: u64, text: &str) {
    say_with(live, busy, &sender(), id, text);
}

fn say_with(live: &Arc<Mutex<LiveState>>, busy: bool, out: &Sender, id: u64, text: &str) {
    event_with(
        live,
        busy,
        out,
        ListenEvent::Hearing {
            id,
            over_playback: None,
        },
    );
    event_with(live, busy, out, ListenEvent::Heard { id });
    event_with(
        live,
        busy,
        out,
        ListenEvent::Transcript {
            id,
            text: Ok(text.into()),
        },
    );
}

fn queued(live: &Arc<Mutex<LiveState>>) -> Vec<String> {
    live_state(live)
        .utterances
        .iter()
        .map(|u| u.text.clone())
        .collect()
}

fn playing(live: &Arc<Mutex<LiveState>>) -> Arc<Control> {
    let control = Arc::new(Control::default());
    live_state(live).speech = Some(control.clone());
    control
}

#[test]
fn speech_while_idle_or_busy_is_queued_in_order_and_sent_one_turn_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    let out = sender();
    say(&live, false, 1, "first");
    // Back to back while the first turn runs: queued, never refused or dropped.
    say(&live, true, 2, "second");
    say(&live, true, 3, "third");
    assert_eq!(queued(&live), ["first", "second", "third"]);
    for (expected, id) in [("first", 1), ("second", 2), ("third", 3)] {
        let turn = next_utterance(&live, &out).expect("queued speech becomes a turn");
        assert_eq!(turn["method"], "live_listen");
        assert_eq!(turn["_heard"], expected);
        assert_eq!(turn["_utterance"], id);
        assert_eq!(turn["id"], format!("utterance:{id}"));
    }
    assert!(next_utterance(&live, &out).is_none());
}

#[test]
fn resumed_speech_defers_dispatch_through_recognition_and_actor_admission() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    let out = sender();
    say(&live, false, 1, "first");
    let pending = next_utterance(&live, &out).unwrap();
    event(
        &live,
        true,
        ListenEvent::Hearing {
            id: 2,
            over_playback: None,
        },
    );
    let error = admit_dispatch(&mut live_state(&live), &out, &pending).unwrap_err();
    assert!(error.is::<Deferred>());
    assert!(next_utterance(&live, &out).is_none());
    event(&live, false, ListenEvent::Heard { id: 2 });
    assert!(next_utterance(&live, &out).is_none());
    event(
        &live,
        false,
        ListenEvent::Transcript {
            id: 2,
            text: Ok("second".into()),
        },
    );
    assert_eq!(queued(&live), ["first", "second"]);
    let retry = next_utterance(&live, &out).unwrap();
    assert_eq!(pending["_utterance"], retry["_utterance"]);
    admit_dispatch(&mut live_state(&live), &out, &retry).unwrap();
    let stale = next_utterance(&live, &out).unwrap();
    end_listening(&mut live_state(&live), &out, "restarted");
    assert!(admit_dispatch(&mut live_state(&live), &out, &stale).is_err());
    assert!(queued(&live).is_empty());
}

#[test]
fn wake_request_waits_for_admission_again_if_speech_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    live_state(&live).wake_word = Some(WakeWord::default());
    let out = sender();
    say(&live, false, 1, "Hey Dial, show the log");
    let pending = next_utterance(&live, &out).unwrap();
    event(
        &live,
        true,
        ListenEvent::Hearing {
            id: 2,
            over_playback: None,
        },
    );
    assert!(
        admit_dispatch(&mut live_state(&live), &out, &pending)
            .unwrap_err()
            .is::<Deferred>()
    );
    assert!(next_utterance(&live, &out).is_none());
    event(
        &live,
        false,
        ListenEvent::Transcript {
            id: 2,
            text: Ok(String::new()),
        },
    );
    let retry = next_utterance(&live, &out).unwrap();
    assert_eq!(retry["_heard"], "show the log");
    admit_dispatch(&mut live_state(&live), &out, &retry).unwrap();
}

#[test]
fn words_said_while_a_reply_or_report_plays_wait_for_it_and_talk_over_stops_only_audio() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    let out = sender();
    // A delegation report (or reply) is being read aloud.
    let report = playing(&live);
    let trigger = BargeTrigger {
        rms: 0.3,
        threshold: 0.165,
        voiced_ms: 300,
    };
    event(
        &live,
        false,
        ListenEvent::Hearing {
            id: 1,
            over_playback: Some(trigger),
        },
    );
    // Talking stopped the audio and nothing else: the microphone and queue are untouched.
    assert!(report.stopped.load(Ordering::SeqCst));
    assert_eq!(*live_state(&report.talk_over), Some(trigger));
    assert!(live_state(&live).speech.is_none());
    event(&live, false, ListenEvent::Heard { id: 1 });
    event(
        &live,
        false,
        ListenEvent::Transcript {
            id: 1,
            text: Ok("hold on".into()),
        },
    );
    assert_eq!(queued(&live), ["hold on"]);

    // With talk-over off the report plays on; the speech still queues behind it.
    let quiet = live_session(dir.path(), false);
    let report = playing(&quiet);
    event(
        &quiet,
        false,
        ListenEvent::Hearing {
            id: 1,
            over_playback: Some(trigger),
        },
    );
    event(&quiet, false, ListenEvent::Heard { id: 1 });
    event(
        &quiet,
        false,
        ListenEvent::Transcript {
            id: 1,
            text: Ok("later".into()),
        },
    );
    assert!(report.playing());
    assert!(
        next_utterance(&quiet, &out).is_none(),
        "waits for the report"
    );
    report.finished.store(true, Ordering::SeqCst);
    assert_eq!(next_utterance(&quiet, &out).unwrap()["_heard"], "later");
}

#[test]
fn noise_without_words_and_failed_transcriptions_never_start_a_turn() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    say(&live, false, 1, "  ");
    event(
        &live,
        false,
        ListenEvent::Hearing {
            id: 2,
            over_playback: None,
        },
    );
    event(
        &live,
        false,
        ListenEvent::Transcript {
            id: 2,
            text: Err("backend down".into()),
        },
    );
    assert!(queued(&live).is_empty());
}

#[test]
fn stopping_the_session_discards_queued_and_late_speech() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    say(&live, true, 1, "queued");
    event(
        &live,
        true,
        ListenEvent::Hearing {
            id: 2,
            over_playback: None,
        },
    );
    let generation = live_state(&live).session_seq;
    end_live(&mut live_state(&live), &sender(), "stopped");
    assert!(queued(&live).is_empty());
    // A transcript of the stopped session arrives late.
    heard(
        &live,
        &sender(),
        &AtomicBool::new(false),
        0,
        generation,
        &IDS.with(|ids| ids.clone()),
        ListenEvent::Transcript {
            id: 2,
            text: Ok("too late".into()),
        },
    );
    assert!(queued(&live).is_empty());
}

/// Recorder processes started so far, and how many of them still run.
fn captures(dir: &std::path::Path) -> (usize, usize) {
    let pids: Vec<String> = std::fs::read_to_string(dir.join("opened"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    let alive = pids
        .iter()
        .filter(|pid| {
            std::process::Command::new("kill")
                .args(["-0", pid])
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        })
        .count();
    (pids.len(), alive)
}

fn wait_for(dir: &std::path::Path, expected: (usize, usize)) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while captures(dir) != expected {
        assert!(
            Instant::now() < deadline,
            "{:?} != {expected:?}",
            captures(dir)
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn recovery_keeps_the_same_mic_stoppable_and_only_reopens_while_current() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    let busy = Arc::new(AtomicBool::new(false));
    assert!(open_mic(&live, &mut live_state(&live), &sender(), &busy).unwrap());
    wait_for(dir.path(), (1, 1));
    let mic = live_state(&live).mic.as_ref().unwrap().id;
    let generation = live_state(&live).session_seq;
    let ids = Mutex::default();
    let (writer, reader) = crate::output::StdoutWriter::memory_only(8192);
    let out = sender_with(writer);
    let send = |event| heard(&live, &out, &busy, mic, generation, &ids, event);
    let next = || -> Value {
        let bytes = reader.recv_timeout(Duration::from_secs(1)).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    };
    let opened = ListenEvent::Opened {
        source: "test".into(),
        talk_over: true,
    };
    send(ListenEvent::Recovering { attempt: 1 });
    let event = next();
    assert_eq!(event["event"], "live_listening");
    assert_eq!(event["listening"], false);
    assert_eq!(event["reason"], "recovering");
    assert_eq!(event["attempt"], 1);
    send(opened.clone());
    assert_eq!(next()["listening"], true);
    send(ListenEvent::Recovering { attempt: 2 });
    assert_eq!(next()["attempt"], 2);
    close_mic(&mut live_state(&live), &out, "muted");
    assert_eq!(next()["reason"], "muted");
    send(opened);
    out.emit(json!({"event":"barrier"}));
    assert_eq!(next()["event"], "barrier");
    wait_for(dir.path(), (1, 0));
}

/// One capture per live session: opening again is a no-op, muting replies keeps it, closing
/// the microphone closes it, reopening starts it again, and stop ends it.
#[test]
fn the_session_owns_one_microphone_closed_only_by_mute_or_stop() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    let (out, busy) = (sender(), Arc::new(AtomicBool::new(true)));
    assert!(open_mic(&live, &mut live_state(&live), &out, &busy).unwrap());
    // A turn running, playback, or a second request never opens another capture.
    assert!(open_mic(&live, &mut live_state(&live), &out, &busy).unwrap());
    wait_for(dir.path(), (1, 1));
    let mic = live_state(&live).mic.as_ref().map(|mic| mic.id);
    assert_eq!(mic, Some(1));

    // Muting replies keeps listening: there is no playback for the microphone to hear.
    let session = live_state(&live).session.clone().unwrap();
    session.mute(true);
    assert!(open_mic(&live, &mut live_state(&live), &out, &busy).unwrap());
    wait_for(dir.path(), (1, 1));

    live_state(&live).mic_closed = true;
    close_mic(&mut live_state(&live), &out, "muted");
    wait_for(dir.path(), (1, 0));
    assert!(!open_mic(&live, &mut live_state(&live), &out, &busy).unwrap());
    assert!(live_state(&live).mic.is_none());

    live_state(&live).mic_closed = false;
    assert!(open_mic(&live, &mut live_state(&live), &out, &busy).unwrap());
    wait_for(dir.path(), (2, 1));
    end_live(&mut live_state(&live), &out, "stopped");
    wait_for(dir.path(), (2, 0));
    assert!(live_state(&live).mic.is_none());
}

/// A running turn that accepts steering, as the actor starts it. No conversation model, so no
/// side reply is requested from a provider.
fn running_turn(live: &Arc<Mutex<LiveState>>, stream: Option<&Stream>) -> Arc<Mutex<Steering>> {
    let steering = Arc::new(Mutex::new(Steering::default()));
    live_state(&steering).begin("session", json!(3));
    let mut state = live_state(live);
    state.turn_seq += 1;
    state.turn = Some(TurnBrief {
        id: state.turn_seq,
        goal: "Check the build".into(),
        step: None,
        steering: steering.clone(),
        model: None,
        lane: stream.map(|stream| stream.lane.clone()),
        steered: Vec::new(),
        side_cancel: None,
        said: Vec::new(),
    });
    steering
}

#[test]
fn speech_during_a_turn_steers_it_instead_of_waiting_and_nothing_is_aborted() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    let stream = Stream::start(&live, &sender(), None).expect("live session");
    let steering = running_turn(&live, Some(&stream));
    say(&live, true, 1, "use the staging database instead");
    // The turn sees it at its next model request; it is not a turn of its own.
    assert_eq!(
        live_state(&steering).spoken,
        ["use the staging database instead"]
    );
    // Not typed steering: running tools and waits are not asked to step aside.
    assert!(live_state(&steering).pending.is_empty());
    assert!(queued(&live).is_empty());
    // The turn and its playback lane go on.
    assert!(stream.audible());
    assert!(live_state(&live).speech.is_some());
    // A second remark in the same turn steers it too, after the first.
    say(&live, true, 2, "and skip the slow tests");
    assert_eq!(
        live_state(&steering).spoken,
        [
            "use the staging database instead",
            "and skip the slow tests"
        ]
    );
}

#[test]
fn interruptions_discard_late_side_replies_without_losing_task_steering() {
    let dir = tempfile::tempdir().unwrap();
    for interruption in [
        "Please stop.",
        "Stop talking, please!",
        "Stop speaking",
        "Stop reading",
        "Never mind",
        "Use staging instead",
    ] {
        let live = live_session(dir.path(), true);
        let stream = Stream::start(&live, &sender(), None).unwrap();
        let steering = running_turn(&live, Some(&stream));
        let (send, clips) = mpsc::channel();
        live_state(&stream.lane.queue).sender = Some(send);
        let request = "Check production";
        say(&live, true, 1, request);
        // Hold the model response until after the next utterance, without a provider.
        let side = {
            let mut state = live_state(&live);
            let generation = state.session_seq;
            let turn = state.turn.as_mut().unwrap();
            turn.model = Some(Arc::new(Config::default()));
            let side = SideReply::new(turn, &live, &sender(), generation, 1, request).unwrap();
            turn.model = None;
            side
        };
        say(&live, true, 2, interruption);
        assert!(side.cancel.load(Ordering::SeqCst), "{interruption}");
        side.complete(Ok("Checking production now.".into()));
        assert!(clips.try_recv().is_err(), "{interruption}");
        let mut expected = vec![request];
        if interruption == "Use staging instead" {
            expected.push(interruption);
        }
        assert_eq!(live_state(&steering).spoken, expected, "{interruption}");
        assert_eq!(stream.audible(), interruption != "Never mind");
        end_turn(&live, &sender());
        assert_eq!(queued(&live), expected, "{interruption}");
    }
}

#[test]
fn spoken_controls_only_affect_playback_and_corrections_keep_their_words() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), false);
    let stream = Stream::start(&live, &sender(), None).unwrap();
    let steering = running_turn(&live, Some(&stream));
    let (send, clips) = mpsc::channel();
    live_state(&stream.lane.queue).sender = Some(send);
    live_state(&live).bookmark = Some(Bookmark {
        text: "Build done. Résumé checked. Tests failed.".into(),
        phrase: 0.."Build done. Résumé checked. Tests failed.".len(),
        started: Instant::now(),
        duration: Some(Duration::from_secs(10)),
        elapsed: Some(Duration::from_secs(5)),
    });
    let current = stream.lane.control.attempt();
    say(&live, true, 1, "STOP!");
    assert!(current.load(Ordering::SeqCst));
    assert!(stream.audible());
    say(&live, true, 2, "Continue.");
    assert_eq!(
        clips.try_recv().unwrap().text,
        "Résumé checked. Tests failed."
    );
    say(&live, true, 3, "Short version");
    assert_eq!(clips.try_recv().unwrap().text, "Build done. Tests failed.");
    say(&live, true, 4, "Wait, actually...");
    say(&live, true, 5, "Wait, actually, change the file.");
    say(&live, true, 6, "Never mind.");
    assert!(live_state(&live).bookmark.is_none());
    assert!(!stream.audible());
    assert_eq!(
        live_state(&steering).spoken,
        ["Wait, actually, change the file."]
    );
    assert!(queued(&live).is_empty());
}

#[test]
fn ordinary_requests_are_not_controls_and_standby_still_requires_a_wake_phrase() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), false);
    let requests = [
        "Continue",
        "stop the build",
        "please stop the build",
        "stop reading the logs",
        "stop speaking and show me the plan",
        "Never mind the warning",
        "short version of what?",
    ];
    for (id, text) in requests.iter().enumerate() {
        say(&live, false, id as u64, text);
    }
    let playback = playing(&live);
    live_state(&live).wake_word = Some(WakeWord::default());
    say(&live, false, 7, "Never mind");
    assert!(playback.playing());
    say(&live, false, 8, "Hey Dial, never mind.");
    assert!(!playback.playing());
    assert_eq!(queued(&live), requests);
}

#[test]
fn live_images_follow_session_utterances_not_recorder_ids_or_queue_positions() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    live_state(&live).listen_params = listen_params(&json!({}));
    say(&live, false, 71, "first question");
    say(&live, false, 72, "second question");
    let second = live_state(&live).utterance_seq;
    crate::rpc::stage_live_images(
        &mut live_state(&live),
        &json!({"images":[{"id":"screen","path":"screen.jpg","utterance_id":second}]}),
    )
    .unwrap();
    for (text, expected) in [("first question", 0), ("second question", 1)] {
        let request = next_utterance(&live, &sender()).unwrap();
        assert_eq!(request["_heard"], text);
        assert!(request["params"].get("images").is_none());
        let frames = live_state(&live).images_for_utterance(request["_utterance"].as_u64());
        assert_eq!(frames.len(), expected);
    }
    end_listening(&mut live_state(&live), &sender(), "stopped");
    assert!(live_state(&live).pending_images.is_empty());
}

#[test]
fn addressed_speech_waits_for_its_own_turn() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    live_state(&live).listen_params = listen_params(&json!({"resolve_voice_identity":true}));
    let steering = running_turn(&live, None);

    say(&live, true, 1, "Use the shorter test");
    say(&live, true, 2, "HEY, Atlas, review the logs.");
    say(&live, true, 3, "Then summarize them.");
    assert_eq!(live_state(&steering).spoken, ["Use the shorter test"]);
    assert_eq!(
        queued(&live),
        ["HEY, Atlas, review the logs.", "Then summarize them."]
    );
    let first = next_utterance(&live, &sender()).unwrap();
    assert_eq!(first["_heard"], "HEY, Atlas, review the logs.");
    assert_eq!(first["params"]["resolve_voice_identity"], true);
}

#[test]
fn standby_only_queues_authorized_speech_and_never_steers_from_background() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    let out = sender();
    let steering = running_turn(&live, None);
    {
        let mut state = live_state(&live);
        state.wake_word = Some(WakeWord::default());
        state.listen_params =
            listen_params(&json!({"identity_context":{"id":"atlas","name":"Atlas"}}));
    }

    say(&live, true, 1, "I said hey dial at breakfast");
    say(&live, true, 2, "Hey Mira, get the logs");
    assert!(queued(&live).is_empty());
    assert!(live_state(&steering).spoken.is_empty());
    say(&live, true, 3, "HEY, Atlas—review the logs.");
    say(&live, true, 4, "Hey Dial!");
    assert!(live_state(&live).wake_word.as_ref().unwrap().active());
    say(&live, true, 5, "Then summarize them.");
    assert!(!live_state(&live).wake_word.as_ref().unwrap().active());
    say(&live, true, 6, "But this is background speech again");
    assert_eq!(queued(&live), ["review the logs.", "Then summarize them."]);
    assert_eq!(
        next_utterance(&live, &out).unwrap()["params"]["identity_context"]["name"],
        "Atlas"
    );
}

#[test]
fn standby_hold_only_arms_bare_wakes_and_discards_unrelated_background() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    let wake = WakeWord::default();
    let discard = wake.bare_wake.clone();
    live_state(&live).wake_word = Some(wake);
    let candidate = |id, text: &str| {
        event(
            &live,
            false,
            ListenEvent::Hearing {
                id,
                over_playback: None,
            },
        );
        event(
            &live,
            false,
            ListenEvent::WakeCandidate {
                id,
                text: text.into(),
            },
        );
        let done = discard.swap(false, Ordering::SeqCst);
        assert!(queued(&live).is_empty());
        done
    };
    let finish = |id, text: &str| {
        event(&live, false, ListenEvent::Heard { id });
        event(
            &live,
            false,
            ListenEvent::Transcript {
                id,
                text: Ok(text.into()),
            },
        );
    };
    assert!(candidate(1, "background conversation"));
    finish(1, "");
    assert!(!live_state(&live).wake_word.as_ref().unwrap().active());
    assert!(!candidate(2, "Hey Dial, can you"));
    finish(2, "");
    assert!(candidate(3, "Hey Dial!"));
    finish(3, "");
    assert!(live_state(&live).wake_word.as_ref().unwrap().active());
    assert!(!candidate(4, "can you"));
    finish(4, "can you read it?");
    assert_eq!(queued(&live), ["can you read it?"]);
}

#[test]
fn standby_matches_the_identity_address_name_instead_of_its_title() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    {
        let mut state = live_state(&live);
        state.wake_word = Some(WakeWord::default());
        state.listen_params = listen_params(&json!({
            "identity_context":{"id":"reviewer","name":"Design Reviewer","address_name":"Mira Chen"}
        }));
    }

    say(&live, false, 1, "Hey Design Reviewer, review the logs");
    assert!(queued(&live).is_empty());
    say(&live, false, 2, "Hey Mira Chen, review the logs");
    assert_eq!(queued(&live), ["review the logs"]);
    assert_eq!(
        next_utterance(&live, &sender()).unwrap()["params"]["identity_context"]["name"],
        "Design Reviewer"
    );
}

#[test]
fn standby_keeps_listening_until_an_in_time_request_is_routed() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    {
        let mut state = live_state(&live);
        state.wake_word = Some(WakeWord::default());
        state.wake_chats = WakeChat::parse(&json!([
            {"id":"dial","title":"Dial","route":"dial"}
        ]))
        .unwrap();
    }
    let (writer, reader) = crate::output::StdoutWriter::memory_only(8192);
    let out = sender_with(writer);
    let next = || -> Value {
        serde_json::from_slice(&reader.recv_timeout(Duration::from_millis(100)).unwrap()).unwrap()
    };
    say_with(&live, false, &out, 1, "Hey Dial");
    assert_eq!(next()["active"], true);
    event_with(
        &live,
        false,
        &out,
        ListenEvent::Hearing {
            id: 2,
            over_playback: None,
        },
    );
    let preview = |id, text: &str| {
        event_with(
            &live,
            false,
            &out,
            ListenEvent::Preview {
                id,
                token: None,
                text: text.into(),
            },
        );
    };
    for text in ["What", "What time is it"] {
        preview(2, text);
        let draft = next();
        assert_eq!(draft["event"], "live_wake_preview");
        assert_eq!(draft["utterance_id"], 2);
        assert_eq!(draft["text"], text);
        assert!(queued(&live).is_empty());
    }
    {
        let mut state = live_state(&live);
        let wake = state.wake_word.as_mut().unwrap();
        let after_timeout = Instant::now() + WAKE_FOLLOW_UP;
        IDS.with(|ids| wake.observe(&out, after_timeout, ids));
        assert!(wake.active());
    }
    event_with(&live, false, &out, ListenEvent::Heard { id: 2 });
    assert!(live_state(&live).wake_word.as_ref().unwrap().active());
    // A second utterance may start before recognition of the first finishes.
    event_with(
        &live,
        false,
        &out,
        ListenEvent::Hearing {
            id: 3,
            over_playback: None,
        },
    );
    preview(3, "not part of the request");
    event_with(
        &live,
        false,
        &out,
        ListenEvent::Transcript {
            id: 2,
            text: Ok("What time is it in New York City right now?".into()),
        },
    );
    let cleared = next();
    assert_eq!(cleared["event"], "live_wake_preview");
    assert_eq!(cleared["text"], "");
    let route = next();
    assert_eq!(route["active"], false);
    assert_eq!(route["chat_id"], "dial");
    assert_eq!(route["text"], "What time is it in New York City right now?");
    preview(2, "late");
    preview(3, "background");
    assert!(reader.recv_timeout(Duration::ZERO).is_err());
    assert!(queued(&live).is_empty());
}

#[test]
fn standby_drops_followups_across_playback_mute_identity_change_and_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    let out = sender();
    live_state(&live).wake_word = Some(WakeWord::default());
    say(&live, false, 1, "Hey Dial");
    let (playback, _) = begin_playback(&live, |event| {
        out.emit(event);
    });
    assert!(!live_state(&live).wake_word.as_ref().unwrap().active());
    say(&live, false, 2, "Hey Dial echo during playback");
    playback.end();
    say(&live, false, 3, "Hey Dial echo in the tail");
    // Real playback is protected before and during recognition; a new fixture clears the tail
    // without sleeping for a real audio route or modifying the clock.
    assert!(!live_state(&live).wake_word.as_ref().unwrap().active());
    assert!(queued(&live).is_empty());

    let live = live_session(dir.path(), true);
    live_state(&live).wake_word = Some(WakeWord::default());
    say(&live, false, 1, "Hey Dial");
    {
        let mut state = live_state(&live);
        let wake = state.wake_word.as_mut().unwrap();
        let past = Instant::now() - Duration::from_secs(1);
        wake.pending.as_mut().unwrap().0 = past;
        wake.observe(&out, Instant::now(), &Mutex::default());
        assert!(!wake.active());
    }
    say(&live, false, 2, "too late");
    say(&live, false, 3, "Hey Dial");
    {
        let mut state = live_state(&live);
        state.wake_word.as_mut().unwrap().reset(&out);
        state.listen_params =
            listen_params(&json!({"identity_context":{"id":"mira","name":"Mira"}}));
    }
    say(&live, false, 4, "before the Identity switch");
    say(&live, false, 5, "Hey Mira");
    assert!(live_state(&live).wake_word.as_ref().unwrap().active());
    {
        let mut state = live_state(&live);
        state.mic_closed = true;
        close_mic(&mut state, &out, "muted");
        assert!(!state.wake_word.as_ref().unwrap().active());
    }
    say(&live, false, 6, "hey Dial, mic is off");
    live_state(&live).mic_closed = false;
    say(&live, false, 7, "this does not resume the old request");
    assert!(queued(&live).is_empty());
}

#[test]
fn standby_named_chat_does_not_enqueue_text_in_the_source_chat() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    {
        let mut state = live_state(&live);
        state.wake_word = Some(WakeWord::default());
        state.wake_chats = WakeChat::parse(&json!([
            {"id":"1","title":"Current Notes","current":true},
            {"id":"2","title":"Project Notes"}
        ]))
        .unwrap();
    }
    let (writer, reader) = crate::output::StdoutWriter::memory_only(8192);
    let out = sender_with(writer);
    say_with(&live, false, &out, 1, "Hey Project Notes, show the log");
    let bytes = reader.recv_timeout(Duration::from_millis(100)).unwrap();
    let events: Vec<Value> = String::from_utf8(bytes)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["event"], "live_wake");
    assert_eq!(events[0]["chat_id"], "2");
    assert_eq!(events[0]["text"], "show the log");
    assert!(queued(&live).is_empty());
    assert!(next_utterance(&live, &out).is_none());
    say(&live, false, 3, "Hey Current Notes!");
    say(&live, false, 4, "show the current log");
    assert_eq!(queued(&live), ["show the current log"]);
}

#[test]
fn standby_routes_selected_chat_requests_without_leaking_to_companion() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    {
        let mut state = live_state(&live);
        state.wake_word = Some(WakeWord::default());
        state.listen_params = listen_params(&json!({"identity_context":{"id":"old","name":"Old"}}));
        state.wake_chats = WakeChat::parse(&json!([
            {"id":"dial","title":"Dial","route":"dial"},
            {"id":"1","title":"Mira","current":true},
            {"id":"identity:abcd","title":"Mira","route":"identity"},
            {"id":"identity:2","title":"Companion","route":"identity"},
            {"id":"identity:3","title":"Dial","route":"identity"},
            {"id":"identity:4","title":"Sam","route":"identity"},
            {"id":"identity:5","title":"SAM","route":"identity"}
        ]))
        .unwrap();
    }
    let (writer, reader) = crate::output::StdoutWriter::memory_only(8192);
    let out = sender_with(writer);
    out.emit(json!({"event":"active_session","session_id":"source"}));
    let next = || -> Value {
        let bytes = reader.recv_timeout(Duration::from_millis(100)).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    };
    assert_eq!(next()["event"], "active_session");
    say_with(&live, false, &out, 1, "Hey Dial");
    assert_eq!(next()["active"], true);
    say_with(&live, false, &out, 2, "Never mind!");
    let dismissed = next();
    assert_eq!(dismissed["active"], false);
    assert!(dismissed.get("chat_id").is_none());
    for (bare, speech, id, title) in [
        (None, "Hey Dyle, go", "dial", "Dial"),
        (None, "Hey Mira, go", "identity:abcd", "Mira"),
        (Some("Hey Dial"), "go", "dial", "Dial"),
        (Some("Hey Mira"), "go", "identity:abcd", "Mira"),
        (Some("Hey Mira"), "Hey Dial, go", "dial", "Dial"),
    ] {
        if let Some(bare) = bare {
            say_with(&live, false, &out, 1, bare);
            let opened = next();
            assert_eq!(opened["active"], true);
            assert!(opened.get("chat_id").is_none());
        }
        say_with(&live, false, &out, 2, speech);
        let event = next();
        assert_eq!(event["event"], "live_wake");
        assert_eq!(event["session_id"], "source");
        assert_eq!(event["active"], false);
        assert_eq!(event["chat_id"], id);
        assert_eq!(event["chat_title"], title);
        assert_eq!(event["text"], "go");
    }
    say_with(&live, false, &out, 3, "Hey Old, ignore");
    say_with(&live, false, &out, 4, "Hey Dial");
    assert_eq!(next()["active"], true);
    say_with(&live, false, &out, 5, "Hey Sam, ambiguous");
    assert!(next().get("chat_id").is_none());
    say(&live, false, 6, "Hey Mira");
    live_state(&live)
        .wake_word
        .as_mut()
        .unwrap()
        .reset(&sender());
    say_with(&live, false, &out, 7, "stale");
    say_with(&live, false, &out, 8, "Hey Companion, local");
    assert_eq!(next()["event"], "live_utterance");
    assert_eq!(queued(&live), ["local"]);
}

#[test]
fn detector_shows_listening_while_the_wake_request_is_still_spoken() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    live_state(&live).wake_word = Some(WakeWord::default());
    let (writer, reader) = crate::output::StdoutWriter::memory_only(8192);
    let out = sender_with(writer);
    let next = || -> Value {
        let bytes = reader.recv_timeout(Duration::from_millis(100)).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    };
    let hearing = |id| ListenEvent::Hearing {
        id,
        over_playback: None,
    };
    let transcript = |id, text: Result<&str, &str>| ListenEvent::Transcript {
        id,
        text: text.map(str::to_owned).map_err(str::to_owned),
    };

    // The cue arrives mid-sentence; the request still routes from its transcript.
    event_with(&live, false, &out, hearing(1));
    event_with(&live, false, &out, ListenEvent::WakeHeard { id: 1 });
    let cue = next();
    assert_eq!(
        (cue["event"].as_str(), cue["active"].as_bool()),
        (Some("live_wake"), Some(true))
    );
    event_with(
        &live,
        false,
        &out,
        ListenEvent::Preview {
            id: 1,
            token: None,
            text: "Hey Dial, what time".into(),
        },
    );
    let preview = next();
    assert_eq!(preview["event"], "live_wake_preview");
    assert_eq!(preview["text"], "what time");
    event_with(&live, false, &out, ListenEvent::Heard { id: 1 });
    event_with(
        &live,
        false,
        &out,
        transcript(1, Ok("Hey Dial, what time is it?")),
    );
    assert_eq!(next()["text"], "");
    assert_eq!(next()["active"], false);
    let sent = next();
    assert_eq!(sent["event"], "live_utterance");
    assert_eq!(sent["text"], "what time is it?");
    assert_eq!(next()["event"], "live_queue");

    // A detector false positive or failed transcription clears the cue and sends nothing.
    for (id, text) in [(2, Ok("Hello there")), (3, Err("no model"))] {
        event_with(&live, false, &out, hearing(id));
        event_with(&live, false, &out, ListenEvent::WakeHeard { id });
        assert_eq!(next()["active"], true);
        event_with(&live, false, &out, ListenEvent::Heard { id });
        event_with(&live, false, &out, transcript(id, text));
        let cleared = next();
        assert_eq!(
            (cleared["event"].as_str(), cleared["active"].as_bool()),
            (Some("live_wake"), Some(false))
        );
    }
    assert!(reader.recv_timeout(Duration::from_millis(50)).is_err());
    assert!(queued(&live).len() == 1);
}

#[test]
fn talking_over_a_turns_playback_interrupts_it_but_keeps_the_final_reply() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    let stream = Stream::start(&live, &sender(), None).expect("live session");
    let control = stream.lane.control.clone();
    let (progress, attempt) = (control.progress(), control.attempt());
    let acknowledgment = live_state(&control.acknowledgment).clone();
    running_turn(&live, Some(&stream));
    let trigger = BargeTrigger {
        rms: 0.3,
        threshold: 0.165,
        voiced_ms: 300,
    };
    event(
        &live,
        true,
        ListenEvent::Hearing {
            id: 1,
            over_playback: Some(trigger),
        },
    );
    // What was playing stops at once...
    assert!(progress.load(Ordering::SeqCst) && attempt.load(Ordering::SeqCst));
    assert!(acknowledgment.load(Ordering::SeqCst));
    assert_eq!(*live_state(&control.talk_over), Some(trigger));
    // ...but the lane is not stopped, so the final reply still plays after.
    assert!(!control.stopped.load(Ordering::SeqCst));
    assert!(!control.progress().load(Ordering::SeqCst));
    assert!(!control.attempt().load(Ordering::SeqCst));
    assert!(stream.audible());
    let next_ack = live_state(&control.acknowledgment).clone();
    assert!(!next_ack.load(Ordering::SeqCst));

    // A worker update that is not the turn's playback is stopped as before.
    let report = playing(&live);
    event(
        &live,
        true,
        ListenEvent::Hearing {
            id: 2,
            over_playback: Some(trigger),
        },
    );
    assert!(report.stopped.load(Ordering::SeqCst));
    control.stop();
    assert!(next_ack.load(Ordering::SeqCst));
    assert!(!stream.audible());
}

#[test]
fn steering_the_turn_never_took_is_sent_next_and_earlier_speech_keeps_its_place() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    let steering = running_turn(&live, None);
    say(&live, true, 1, "taken");
    assert_eq!(std::mem::take(&mut live_state(&steering).spoken), ["taken"]);
    say(&live, true, 2, "too late");
    // The turn returns without reading the second remark: it becomes the next turn.
    end_turn(&live, &sender());
    assert!(live_state(&steering).spoken.is_empty());
    assert_eq!(queued(&live), ["too late"]);
    // With speech already waiting, new speech waits behind it rather than jumping ahead.
    let steering = running_turn(&live, None);
    say(&live, true, 3, "after that");
    assert!(live_state(&steering).spoken.is_empty());
    assert_eq!(queued(&live), ["too late", "after that"]);
    // Without a running turn, speech is queued as before.
    end_turn(&live, &sender());
    say(&live, true, 4, "later still");
    assert_eq!(queued(&live), ["too late", "after that", "later still"]);
}

#[test]
fn side_replies_are_short_and_built_from_a_compact_turn_summary() {
    assert_eq!(
        brief_reply("Sure, I'll switch to staging. I'll finish this check first. Then more."),
        "Sure, I'll switch to staging. I'll finish this check first."
    );
    assert_eq!(brief_reply("  Got it, v1.2 it is  "), "Got it, v1.2 it is");
    let prompt = side_prompt(
        "Check the build",
        Some("shell: cargo test"),
        &["I'll look at it.".into()],
        "use staging",
    );
    assert!(prompt.contains("Their request: Check the build"));
    assert!(prompt.contains("What you are doing right now: shell: cargo test"));
    assert!(prompt.contains("You already said earlier in this task: I'll look at it."));
    assert!(prompt.ends_with("What they just said: use staging"));
    assert!(prompt.contains("one or two short sentences"));
}

#[test]
fn typed_companion_reply_plays_when_speaker_is_enabled_with_mic_off() {
    let config = Config::default();
    let live = Arc::new(Mutex::new(LiveState::default()));
    let stream = Stream::start(&live, &sender(), Some((true, &config))).unwrap();
    assert!(!stream.audible());
    assert!(live_state(&live).mic.is_none());
    let (send, receive) = mpsc::channel();
    live_state(&stream.lane.queue).sender = Some(send);
    set_spoken_replies(&mut live_state(&live), true);
    assert!(stream.finish("Typed reply", &AtomicBool::new(false)));
    assert_eq!(receive.try_recv().unwrap().text, "Typed reply");
    assert!(live_state(&live).mic.is_none());
}

#[test]
fn desktop_refreshes_voice_with_an_open_session_and_revalidates_standby() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    let mut config = Config::default();
    config.voice.tts.voice = "updated".into();
    let stream = Stream::start(&live, &sender(), Some((true, &config))).unwrap();
    assert_eq!(stream.lane.session.voice(), "updated");
    let mut state = live_state(&live);
    let session = state.session.as_mut().unwrap();
    session.require_local_standby().unwrap();
    config.voice.stt.enabled = true;
    config.voice.stt.backend = crate::config::voice::SttBackendChoice::Openai;
    assert!(
        session
            .update_recognizer(&crate::voice::VoiceEnv::from_config(&config))
            .is_err()
    );
}

#[test]
fn typed_companion_reply_queues_audio_without_a_microphone() {
    let config = Config::default();
    let live = Arc::new(Mutex::new(LiveState::default()));
    set_spoken_replies(&mut live_state(&live), true);
    let stream = Stream::start(&live, &sender(), Some((true, &config))).unwrap();
    let (send, receive) = mpsc::channel();
    live_state(&stream.lane.queue).sender = Some(send);
    assert!(stream.finish("Typed reply", &AtomicBool::new(false)));
    assert_eq!(receive.try_recv().unwrap().text, "Typed reply");
    assert!(live_state(&live).mic.is_none());
}

#[test]
fn companion_with_speaker_off_and_mic_open_queues_no_reply_audio() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    let out = sender();
    open_mic(&live, &mut live_state(&live), &out, &Arc::default()).unwrap();
    let config = Config::default();
    set_spoken_replies(&mut live_state(&live), true);
    let stream = Stream::start(&live, &out, Some((true, &config))).unwrap();
    let (send, receive) = mpsc::channel();
    live_state(&stream.lane.queue).sender = Some(send);
    set_spoken_replies(&mut live_state(&live), false);
    assert!(!stream.finish("Text only", &AtomicBool::new(false)));
    assert!(receive.try_recv().is_err());
    assert!(live_state(&live).mic.is_some());
    close_mic(&mut live_state(&live), &out, "test done");
}

#[test]
fn closing_companion_mic_preserves_the_turns_reply_audio() {
    let dir = tempfile::tempdir().unwrap();
    let live = live_session(dir.path(), true);
    let out = sender();
    open_mic(&live, &mut live_state(&live), &out, &Arc::default()).unwrap();
    let config = Config::default();
    set_spoken_replies(&mut live_state(&live), true);
    let stream = Stream::start(&live, &out, Some((true, &config))).unwrap();
    let (send, receive) = mpsc::channel();
    live_state(&stream.lane.queue).sender = Some(send);
    end_listening(&mut live_state(&live), &out, "stopped");
    assert!(live_state(&live).mic.is_none());
    assert!(stream.finish("Finish the reply", &AtomicBool::new(false)));
    assert_eq!(receive.try_recv().unwrap().text, "Finish the reply");
}

#[test]
fn companion_reply_speech_never_reads_the_handoff_envelope_aloud() {
    let config = Config::default();
    for reply in [
        "Typed reply\n```collab\n{\"action\":\"answer\"}\n```",
        "Typed reply collab{\u{201c}action\u{201d} : \u{201c}\u{201d}}",
        "Typed reply\ncollab{\"action\": \"\"}",
        "Typed reply `collab{\"action\":\"answer\"}`",
    ] {
        let live = Arc::new(Mutex::new(LiveState::default()));
        set_spoken_replies(&mut live_state(&live), true);
        let stream = Stream::start(&live, &sender(), Some((true, &config))).unwrap();
        let (send, receive) = mpsc::channel();
        live_state(&stream.lane.queue).sender = Some(send);
        assert!(stream.finish(reply, &AtomicBool::new(false)), "{reply}");
        assert_eq!(receive.try_recv().unwrap().text, "Typed reply", "{reply}");
    }
}

const FAILED_CHECK_REPORT: &str = "Incomplete: focused checks failed and have not passed since. Blocking checks: cargo check. First error: error[E0433]: cannot find type `DataType`.\n\n## Read tool\n\n- Updated **the description**.";

#[test]
fn desktop_read_aloud_sends_only_the_reply_to_synthesis() {
    use crate::config::voice::TtsBackendChoice;
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let synth = dir.path().join("say");
    // Capture the speech input without playing audio during a test.
    std::fs::write(&synth, "#!/bin/sh\ncat > \"$0.input\"\nexit 1\n").unwrap();
    std::fs::set_permissions(&synth, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut env = env(dir.path(), false);
    env.voice.tts.backend = TtsBackendChoice::Say;
    env.voice.tts.say_program = synth;
    let session = crate::voice::live::start(&env, None, None).unwrap();
    let control = Control::default();
    read_aloud(
        &Mutex::new(LiveState::default()),
        &control,
        &session,
        FAILED_CHECK_REPORT,
        &control.attempt(),
        |_| {},
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("say.input"))
            .unwrap()
            .trim_end(),
        "Read tool Updated the description."
    );
}

#[test]
fn desktop_queues_only_the_reply_from_a_verification_rejection() {
    let config = Config::default();
    let live = Arc::new(Mutex::new(LiveState::default()));
    set_spoken_replies(&mut live_state(&live), true);
    let stream = Stream::start(&live, &sender(), Some((false, &config))).unwrap();
    let (send, receive) = mpsc::channel();
    live_state(&stream.lane.queue).sender = Some(send);
    assert!(stream.finish(FAILED_CHECK_REPORT, &AtomicBool::new(false)));
    assert_eq!(
        receive.try_recv().unwrap().text,
        "Read tool Updated the description."
    );
    assert!(receive.try_recv().is_err(), "only one final clip is queued");
}

#[test]
fn companion_does_not_repeat_the_prompt_when_no_opening_was_written() {
    let config = Config::default();
    let live = Arc::new(Mutex::new(LiveState::default()));
    set_spoken_replies(&mut live_state(&live), true);
    let mut stream = Stream::start(&live, &sender(), Some((true, &config))).unwrap();
    let (send, sink) = mpsc::channel();
    live_state(&stream.lane.queue).sender = Some(send);
    let interrupt = AtomicBool::new(false);

    stream.before_tool_batch("", None, &interrupt);
    assert!(
        sink.try_recv().is_err(),
        "no scripted opening should be queued"
    );
    assert!(stream.finish("Here’s the link.", &interrupt));
    assert_eq!(sink.try_recv().unwrap().text, "Here’s the link.");
}

#[test]
fn model_speech_finishes_in_order_before_the_final_reply() {
    let config = Config::default();
    let live = Arc::new(Mutex::new(LiveState::default()));
    set_spoken_replies(&mut live_state(&live), true);
    let mut stream = Stream::start(&live, &sender(), Some((true, &config))).unwrap();
    let (send, sink) = mpsc::channel();
    live_state(&stream.lane.queue).sender = Some(send);
    let interrupt = AtomicBool::new(false);

    stream.before_tool_batch("", Some("Starting the build."), &interrupt);
    assert_eq!(
        stream.progress("Starting the build.", &interrupt),
        "Queued for speech."
    );
    // The fake sink has started playing the first line, but hasn't finished it yet.
    let first = sink.try_recv().unwrap();
    assert!(!first.cancel.load(Ordering::SeqCst));
    stream.before_tool_batch("", Some("The build is still running."), &interrupt);
    assert!(
        stream
            .progress("The build is still running.", &interrupt)
            .contains("5 seconds")
    );
    assert!(!first.cancel.load(Ordering::SeqCst));

    // Advance the rate limiter without sleeping. The previous line can still be playing.
    live_state(&live).last_progress = Some(Instant::now() - PROGRESS_INTERVAL);
    assert_eq!(
        stream.progress("The build is still running.", &interrupt),
        "Queued for speech."
    );
    assert!(!first.cancel.load(Ordering::SeqCst));
    assert!(stream.finish("The build passed.", &interrupt));

    // Simulate playback lasting longer than the old three-second final reply grace period.
    let mut played = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(3500);
    while Instant::now() < deadline && !first.cancel.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(10));
    }
    for clip in std::iter::once(first).chain(sink) {
        if !clip.cancel.load(Ordering::SeqCst) {
            played.push(clip.text);
        }
    }
    assert_eq!(
        played,
        [
            "Starting the build.",
            "The build is still running.",
            "The build passed."
        ]
    );
}

#[test]
fn only_consecutive_duplicate_lines_are_dropped_and_do_not_use_the_rate_limit() {
    let config = Config::default();
    let live = Arc::new(Mutex::new(LiveState::default()));
    set_spoken_replies(&mut live_state(&live), true);
    let mut stream = Stream::start(&live, &sender(), Some((false, &config))).unwrap();
    let (send, sink) = mpsc::channel();
    live_state(&stream.lane.queue).sender = Some(send);
    let interrupt = AtomicBool::new(false);
    let elapse = || live_state(&live).last_progress = Some(Instant::now() - PROGRESS_INTERVAL);

    assert_eq!(
        stream.progress("First line.", &interrupt),
        "Queued for speech."
    );
    elapse();
    assert_eq!(
        stream.progress("First line.", &interrupt),
        "Speech dropped: identical to the previous line."
    );
    assert_eq!(
        stream.progress("Second line.", &interrupt),
        "Queued for speech."
    );
    elapse();
    assert_eq!(
        stream.progress("First line.", &interrupt),
        "Queued for speech."
    );
    assert!(!stream.finish("First line.", &interrupt));
    assert_eq!(
        sink.into_iter().map(|clip| clip.text).collect::<Vec<_>>(),
        ["First line.", "Second line.", "First line."]
    );
}

#[test]
fn continue_preserves_unsynthesized_tail_but_never_skips_a_phrase() {
    let opening = "Finished the migration. ";
    let middle = "Résumé ready. Tests failed. ";
    let tail = "Try again. See the details.";
    let mut mark = Bookmark {
        text: format!("{opening}{middle}{tail}"),
        phrase: opening.len()..opening.len() + middle.len(),
        started: Instant::now(),
        duration: None,
        elapsed: Some(Duration::from_secs(7)),
    };
    assert_eq!(mark.resume(), format!("{middle}{tail}"));
    mark.duration = Some(Duration::from_secs(10));
    assert_eq!(mark.resume(), format!("Tests failed. {tail}"));
    mark.elapsed = Some(Duration::from_secs(90));
    assert_eq!(mark.resume(), tail);
}
