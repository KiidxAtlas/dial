//! Voice mode is driven through the real [`Model`], the way engine updates reach it.
use super::*;
use crate::engine::Update;
use crate::model::Model;
use dial_client::{Entry, Event, Message, Ready, RpcError};
use serde_json::json;

fn connected() -> Model {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(Ready {
        session_id: "s1".into(),
        engine_version: Some("0.3.11".into()),
        model: "m".into(),
        supported_protocol_versions: vec![1, 2],
        methods: vec![],
        capabilities: vec![],
        raw: json!({"event": "ready", "session_id": "s1", "seq": 1}),
    })));
    model
}

fn id(n: u64) -> RequestId {
    Event {
        kind: "x".into(),
        body: json!({"request_id": n}),
    }
    .request_id()
    .unwrap()
}

fn requested(model: &mut Model, command: Command, n: u64) -> RequestId {
    let id = id(n);
    model.apply(Update::Requested { command, id });
    id
}

fn event(model: &mut Model, body: Value) -> Vec<Command> {
    model.apply(Update::Message(Message::Event(Event {
        kind: body["event"].as_str().unwrap().to_owned(),
        body,
    })))
}

fn respond(
    model: &mut Model,
    id: RequestId,
    method: &str,
    result: Result<Value, RpcError>,
) -> Vec<Command> {
    model.apply(Update::Message(Message::Response {
        id,
        method: method.into(),
        result,
    }))
}

fn failure(code: Option<&str>, message: &str) -> Result<Value, RpcError> {
    Err(RpcError {
        code: code.map(str::to_owned),
        message: message.into(),
    })
}

#[test]
fn voice_images_are_acknowledged_only_by_an_accepted_transcript() {
    let mut model = connected();
    let first = listening(&mut model, 1);
    respond(
        &mut model,
        first,
        "live_listen",
        failure(Some("aborted"), "voice capture cancelled"),
    );
    assert!(model.accepted_voice_images.is_empty());

    let retry = model.voice_tap().unwrap();
    let second = requested(&mut model, retry, 3);
    respond(
        &mut model,
        second,
        "live_listen",
        failure(None, "transcription backend returned no text"),
    );
    assert!(model.accepted_voice_images.is_empty());

    let retry = model.voice_tap().unwrap();
    requested(&mut model, retry, 4);
    event(
        &mut model,
        json!({"event":"live_transcript","request_id":4,"text":"Look at this","image_ids":["shot"]}),
    );
    assert_eq!(model.accepted_voice_images, ["shot"]);
    event(
        &mut model,
        json!({"event":"live_transcript","request_id":4,"text":"Look at this","image_ids":["shot"]}),
    );
    assert_eq!(model.accepted_voice_images, ["shot"]);
}

/// Voice mode started and listening on request `n`.
fn listening(model: &mut Model, n: u64) -> RequestId {
    let start = model.start_voice().unwrap().unwrap();
    assert_eq!(
        start,
        Command::LiveStart {
            instructions: Some(SPOKEN_STYLE.into())
        }
    );
    let started = requested(model, start, n);
    assert_eq!(model.voice.phase, Phase::Starting);
    let follow = respond(
        model,
        started,
        "live_start",
        Ok(json!({"live": true, "muted": false})),
    );
    assert_eq!(
        follow,
        vec![Command::LiveListen {
            client_context: None,
            identity_context: None
        }]
    );
    let listen = requested(
        model,
        Command::LiveListen {
            client_context: None,
            identity_context: None,
        },
        n + 1,
    );
    assert_eq!(model.voice.phase, Phase::Listening);
    listen
}

#[test]
fn a_spoken_turn_is_shown_answered_read_aloud_then_listened_for_again() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    event(
        &mut model,
        json!({"event": "live_transcript", "text": "what time is it", "request_id": 3}),
    );
    assert_eq!(model.voice.phase, Phase::Thinking);
    assert_eq!(model.voice.heard.as_deref(), Some("what time is it"));
    assert!(model.conversation.turn_running());
    assert!(
        matches!(model.conversation.entries(), [Entry::User(u)] if u.text == "what time is it")
    );
    // The engine starts reading before it answers the request.
    event(
        &mut model,
        json!({"event": "live_speech", "speaking": true}),
    );
    assert_eq!(model.voice.phase, Phase::Speaking);
    let follow = respond(
        &mut model,
        listen,
        "live_listen",
        Ok(json!({"text": "Noon.", "outcome": "completed"})),
    );
    assert!(!model.conversation.turn_running());
    assert!(
        !follow.contains(&Command::LiveListen {
            client_context: None,
            identity_context: None
        }),
        "still reading: {follow:?}"
    );
    assert_eq!(model.voice.phase, Phase::Speaking);
    // Listening again only once the read-out ends, so the reply is not recorded as speech.
    assert_eq!(
        event(
            &mut model,
            json!({"event": "live_speech", "speaking": false})
        ),
        vec![Command::LiveListen {
            client_context: None,
            identity_context: None
        }]
    );
}

#[test]
fn companion_acknowledgment_does_not_reopen_the_mic_before_final_playback_ends() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    event(
        &mut model,
        json!({"event": "live_transcript", "text": "check the files"}),
    );
    for phase in ["acknowledgment", "progress"] {
        for speaking in [true, false] {
            assert!(
                event(
                    &mut model,
                    json!({"event": "live_speech", "phase": phase, "speaking": speaking})
                )
                .is_empty()
            );
            assert_eq!(model.voice.phase, Phase::Thinking);
            assert_eq!(model.voice.reading, speaking);
        }
    }
    let follow = respond(
        &mut model,
        listen,
        "live_listen",
        Ok(json!({"text": "Done.", "playback_started": true})),
    );
    assert!(
        !follow
            .iter()
            .any(|command| matches!(command, Command::LiveListen { .. })),
        "{follow:?}"
    );
    assert_eq!(model.voice.phase, Phase::Speaking);
    assert_eq!(
        event(
            &mut model,
            json!({"event": "live_speech", "speaking": false})
        ),
        vec![Command::LiveListen {
            client_context: None,
            identity_context: None
        }],
    );
}

#[test]
fn a_reply_that_finished_reading_before_the_answer_listens_when_the_answer_arrives() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    event(
        &mut model,
        json!({"event": "live_transcript", "text": "hi"}),
    );
    event(
        &mut model,
        json!({"event": "live_speech", "speaking": true}),
    );
    assert!(
        event(
            &mut model,
            json!({"event": "live_speech", "speaking": false})
        )
        .is_empty()
    );
    let follow = respond(
        &mut model,
        listen,
        "live_listen",
        Ok(json!({"text": "Hello"})),
    );
    assert!(follow.contains(&Command::LiveListen {
        client_context: None,
        identity_context: None
    }));
}

#[test]
fn hearing_the_same_words_twice_in_a_row_stops_that_turn_and_pauses() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    let monitor = event(
        &mut model,
        json!({"event": "live_transcript", "text": "Hello, hello."}),
    );
    // The microphone kept open during the turn goes out before any later listen.
    for command in monitor {
        let id = requested(&mut model, command, 50);
        respond(
            &mut model,
            id,
            "live_listen",
            Ok(json!({"monitoring": true})),
        );
    }
    event(
        &mut model,
        json!({"event": "live_speech", "speaking": true}),
    );
    respond(
        &mut model,
        listen,
        "live_listen",
        Ok(json!({"text": "Hi!"})),
    );
    let again = event(
        &mut model,
        json!({"event": "live_speech", "speaking": false}),
    );
    assert_eq!(
        again,
        vec![Command::LiveListen {
            client_context: None,
            identity_context: None
        }]
    );
    let listen = requested(
        &mut model,
        Command::LiveListen {
            client_context: None,
            identity_context: None,
        },
        4,
    );
    // Noise recognized as the same phrase again: that turn is stopped, not answered.
    let follow = event(
        &mut model,
        json!({"event": "live_transcript", "text": "hello hello"}),
    );
    assert_eq!(follow, vec![Command::Abort]);
    assert_eq!(model.voice.phase, Phase::Paused);
    let follow = respond(
        &mut model,
        listen,
        "live_listen",
        failure(Some("aborted"), "turn aborted"),
    );
    assert!(
        !follow.contains(&Command::LiveListen {
            client_context: None,
            identity_context: None
        }),
        "no new listen: {follow:?}"
    );
    assert_eq!(model.voice.phase, Phase::Paused);
    assert!(
        model
            .voice
            .problem
            .as_deref()
            .unwrap()
            .starts_with("Heard the same thing twice")
    );
    // Different words go on as usual.
    assert_eq!(
        model.voice.tap(false),
        Some(Command::LiveListen {
            client_context: None,
            identity_context: None
        })
    );
}

#[test]
fn mute_during_startup_takes_effect_before_the_first_listen() {
    let mut model = connected();
    let start = model.start_voice().unwrap().unwrap();
    let id = requested(&mut model, start, 1);
    assert_eq!(model.voice.mute(true), None);
    let follow = respond(&mut model, id, "live_start", Ok(json!({"muted": false})));
    assert!(matches!(
        &follow[..],
        [Command::LiveMute(true), Command::LiveListen { .. }]
    ));
    assert!(model.voice.muted);
}

#[test]
fn missing_recognizer_is_not_a_silent_pause_to_retry() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    respond(
        &mut model,
        listen,
        "live_listen",
        failure(None, "no speech-to-text backend: configure a recognizer"),
    );
    assert_eq!(model.voice.listen_again(), None);
    assert!(model.voice.problem.unwrap().contains("recognizer"));
}

#[test]
fn missing_audio_credentials_identify_recognition_not_read_aloud() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    respond(
        &mut model,
        listen,
        "live_listen",
        failure(
            None,
            "no API key for https://api.openai.com/v1; set OPENAI_API_KEY or save a key through /providers",
        ),
    );
    let problem = model.voice.problem.as_deref().unwrap();
    assert!(problem.contains("Recognition program"), "{problem}");
    assert!(
        problem.contains("macOS say only reads replies"),
        "{problem}"
    );
    assert!(problem.contains("OpenAI"), "{problem}");
    assert!(model.voice.heard.is_none());
    assert_eq!(model.voice.listen_again(), None);
}

#[test]
fn enabling_speech_after_a_silent_reply_does_not_wait_for_nonexistent_playback() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    model.voice.mute(true);
    event(
        &mut model,
        json!({"event": "live_transcript", "text": "hi"}),
    );
    model.voice.mute(false);
    let follow = respond(
        &mut model,
        listen,
        "live_listen",
        Ok(json!({"text":"Hello", "playback_started":false})),
    );
    assert!(
        follow
            .iter()
            .any(|c| matches!(c, Command::LiveListen { .. }))
    );
}

#[test]
fn muted_replies_listen_again_as_soon_as_the_turn_ends() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    assert_eq!(model.voice.mute(true), Some(Command::LiveMute(true)));
    event(
        &mut model,
        json!({"event": "live_transcript", "text": "hi"}),
    );
    let follow = respond(
        &mut model,
        listen,
        "live_listen",
        Ok(json!({"text": "Hello"})),
    );
    assert!(follow.contains(&Command::LiveListen {
        client_context: None,
        identity_context: None
    }));
}

#[test]
fn a_recording_without_speech_pauses_with_a_hint_and_adds_no_error_row() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    let follow = respond(
        &mut model,
        listen,
        "live_listen",
        failure(
            None,
            "no speech detected in audio from cpal; check the input device",
        ),
    );
    assert!(follow.is_empty());
    assert_eq!(model.voice.phase, Phase::Paused);
    assert_eq!(
        model.voice.problem.as_deref(),
        Some("No speech detected. Check the microphone input, then tap to try again")
    );
    assert!(model.conversation.entries().is_empty());
    // Tapping talks again.
    assert_eq!(
        model.voice_tap(),
        Some(Command::LiveListen {
            client_context: None,
            identity_context: None
        })
    );
}

#[test]
fn hands_free_listens_again_after_silence_once_until_requested() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    respond(
        &mut model,
        listen,
        "live_listen",
        failure(None, "no speech detected in audio from cpal"),
    );
    let again = Command::LiveListen {
        client_context: None,
        identity_context: None,
    };
    assert_eq!(model.voice.listen_again(), Some(again.clone()));
    assert!(model.voice.problem.is_none());
    // Queued but not yet requested: no second listen.
    assert_eq!(model.voice.listen_again(), None);
    let listen = requested(&mut model, again, 3);
    assert_eq!(model.voice.phase, Phase::Listening);
    respond(
        &mut model,
        listen,
        "live_listen",
        failure(None, "no speech detected in audio from cpal"),
    );
    assert!(model.voice.listen_again().is_some());
}

#[test]
fn hands_free_rearms_after_an_empty_transcription() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    respond(
        &mut model,
        listen,
        "live_listen",
        failure(
            None,
            "speech was detected, but the transcription backend returned no text",
        ),
    );
    assert_eq!(model.voice.phase, Phase::Paused);
    assert!(
        model
            .voice
            .problem
            .as_deref()
            .unwrap()
            .contains("recognize")
    );
    assert!(model.conversation.entries().is_empty());
    let again = model.voice.listen_again().expect("re-arm after empty text");
    assert_eq!(
        again,
        Command::LiveListen {
            client_context: None,
            identity_context: None,
        }
    );
    assert_eq!(model.voice.listen_again(), None, "only one retry is queued");
    requested(&mut model, again, 4);
    assert_eq!(model.voice.phase, Phase::Listening);
}

#[test]
fn hands_free_rearms_after_a_transient_transcription_failure() {
    for (error, retry) in [
        ("transcription request failed: timed out", true),
        ("transcription failed (HTTP 503): unavailable", true),
        ("transcription failed (HTTP 401): unauthorized", false),
    ] {
        let mut model = connected();
        let listen = listening(&mut model, 2);
        respond(
            &mut model,
            listen,
            "live_listen",
            failure(Some("internal"), error),
        );
        assert_eq!(
            matches!(model.voice.listen_again(), Some(Command::LiveListen { .. })),
            retry,
            "{error}"
        );
    }
}

#[test]
fn empty_transcription_does_not_rearm_while_muted_or_stopped() {
    for stopped in [false, true] {
        let mut model = connected();
        let listen = listening(&mut model, 2);
        if stopped {
            assert_eq!(model.voice.stop(), vec![Command::LiveStop]);
        } else {
            assert_eq!(model.voice.mute(true), Some(Command::LiveMute(true)));
        }
        let follow = respond(
            &mut model,
            listen,
            "live_listen",
            failure(None, "transcription backend returned no text"),
        );
        assert!(follow.is_empty());
        assert_eq!(model.voice.listen_again(), None);
        assert_eq!(
            model.voice.phase,
            if stopped { Phase::Off } else { Phase::Paused }
        );
    }
}

#[test]
fn hands_free_waits_for_the_user_after_a_setup_problem() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    respond(
        &mut model,
        listen,
        "live_listen",
        failure(
            None,
            "speech recognition is disabled (set voice.stt.enabled = true)",
        ),
    );
    assert_eq!(model.voice.phase, Phase::Paused);
    assert_eq!(model.voice.listen_again(), None);
}

#[test]
fn dictation_turned_off_says_where_to_turn_it_on() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    respond(
        &mut model,
        listen,
        "live_listen",
        failure(
            None,
            "speech recognition is disabled (set voice.stt.enabled = true)",
        ),
    );
    assert!(
        model
            .voice
            .problem
            .as_deref()
            .unwrap()
            .contains("Settings → Voice")
    );
}

#[test]
fn ending_while_recording_cancels_it_quietly() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    assert_eq!(model.voice.stop(), vec![Command::LiveStop]);
    assert_eq!(model.voice.phase, Phase::Off);
    let follow = respond(
        &mut model,
        listen,
        "live_listen",
        failure(None, "speech input was cancelled"),
    );
    assert!(follow.is_empty());
    assert!(
        model.conversation.entries().is_empty(),
        "no error row for a stop"
    );
    assert_eq!(model.voice.phase, Phase::Off);
    assert!(model.toast.is_none());
}

#[test]
fn tapping_while_listening_stops_and_pauses_without_a_problem() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    assert_eq!(model.voice_tap(), Some(Command::Abort));
    respond(
        &mut model,
        listen,
        "live_listen",
        failure(Some("aborted"), "aborted"),
    );
    assert_eq!(model.voice.phase, Phase::Paused);
    assert_eq!(model.voice.problem, None);
}

#[test]
fn a_monitor_request_reported_after_its_turn_settled_never_becomes_the_recording() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    let monitor = event(
        &mut model,
        json!({"event": "live_transcript", "text": "What next?"}),
    );
    assert_eq!(
        monitor,
        vec![Command::LiveListen {
            client_context: None,
            identity_context: None
        }]
    );
    // The turn's answer is read before the engine thread reports the monitor's request id.
    respond(
        &mut model,
        listen,
        "live_listen",
        Ok(json!({"text": "Next steps."})),
    );
    let id = requested(&mut model, monitor[0].clone(), 50);
    assert!(model.voice.owns_monitor(id));
    assert!(!model.voice.listening_for_speech());
}

#[test]
fn the_previous_reply_being_cut_off_does_not_trigger_another_listen() {
    let mut model = connected();
    let first = listening(&mut model, 2);
    let monitor = event(
        &mut model,
        json!({"event": "live_transcript", "text": "one"}),
    );
    for command in monitor {
        let id = requested(&mut model, command, 50);
        respond(
            &mut model,
            id,
            "live_listen",
            Ok(json!({"monitoring": true})),
        );
    }
    respond(
        &mut model,
        first,
        "live_listen",
        Ok(json!({"text": "A long answer"})),
    );
    event(
        &mut model,
        json!({"event": "live_speech", "speaking": true}),
    );
    // The user talks over the reply: the engine stops reading it.
    assert_eq!(
        model.voice_tap(),
        Some(Command::LiveListen {
            client_context: None,
            identity_context: None
        })
    );
    let second = requested(
        &mut model,
        Command::LiveListen {
            client_context: None,
            identity_context: None,
        },
        9,
    );
    assert!(
        event(
            &mut model,
            json!({"event": "live_speech", "speaking": false, "cancelled": true})
        )
        .is_empty()
    );
    event(
        &mut model,
        json!({"event": "live_transcript", "text": "two"}),
    );
    // The second reply is unmuted and not yet read, so its answer must not listen right away.
    let follow = respond(&mut model, second, "live_listen", Ok(json!({"text": "B"})));
    assert!(
        !follow.contains(&Command::LiveListen {
            client_context: None,
            identity_context: None
        }),
        "{follow:?}"
    );
    assert_eq!(model.voice.phase, Phase::Speaking);
}

#[test]
fn a_failed_start_turns_voice_off_and_says_why() {
    let mut model = connected();
    let start = model.start_voice().unwrap().unwrap();
    let id = requested(&mut model, start, 2);
    let follow = respond(
        &mut model,
        id,
        "live_start",
        failure(None, "invalid live voice name"),
    );
    assert!(follow.is_empty());
    assert_eq!(model.voice.phase, Phase::Off);
    assert!(
        model
            .toast
            .as_deref()
            .unwrap()
            .contains("invalid live voice name")
    );
}

#[test]
fn a_user_set_style_is_not_overridden_and_a_running_turn_must_finish_first() {
    let mut model = connected();
    model.settings = Some(
        [(
            "voice.live.instructions".to_owned(),
            crate::model::SavedSetting {
                value: json!("Talk like a pirate"),
                redacted: false,
                scope: None,
            },
        )]
        .into(),
    );
    assert_eq!(
        model.start_voice().unwrap(),
        Some(Command::LiveStart { instructions: None })
    );
    let mut busy = connected();
    requested(
        &mut busy,
        Command::Send {
            type_context: None,
            client_context: None,
            identity_context: None,
            text: "work".into(),
            images: vec![],
            inline_images: vec![],
            media: Vec::new(),
        },
        2,
    );
    assert!(busy.start_voice().is_err());
}

#[test]
fn a_disconnect_turns_voice_off() {
    let mut model = connected();
    listening(&mut model, 2);
    model.apply(Update::Message(Message::Disconnected {
        outstanding: vec![],
    }));
    assert_eq!(model.voice.phase, Phase::Off);
}

#[test]
fn the_level_meter_follows_the_microphone_only_while_listening() {
    let mut model = connected();
    listening(&mut model, 2);
    event(
        &mut model,
        json!({"event": "live_level", "level": 0.25, "speech": true}),
    );
    assert_eq!((model.voice.level, model.voice.hearing), (100, true));
    event(
        &mut model,
        json!({"event": "live_level", "level": 0.0, "speech": false}),
    );
    assert_eq!((model.voice.level, model.voice.hearing), (0, false));
    event(
        &mut model,
        json!({"event": "live_level", "level": 0.09, "speech": true}),
    );
    assert_eq!(model.voice.level, 60);
    // Once heard, the meter rests until the next recording.
    event(
        &mut model,
        json!({"event": "live_transcript", "text": "hi"}),
    );
    assert_eq!((model.voice.level, model.voice.hearing), (0, false));
    event(
        &mut model,
        json!({"event": "live_level", "level": 0.2, "speech": true}),
    );
    assert_eq!(model.voice.level, 0);
}

#[test]
fn a_misheard_request_can_be_cancelled_while_dial_works_on_it() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    assert_eq!(model.voice_cancel(), None, "nothing heard yet");
    event(
        &mut model,
        json!({"event": "live_transcript", "text": "delete everything"}),
    );
    assert_eq!(model.voice_cancel(), Some(Command::Abort));
    assert_eq!(model.voice.phase, Phase::Paused);
    let follow = respond(
        &mut model,
        listen,
        "live_listen",
        Ok(json!({"interrupted": true})),
    );
    assert!(
        !follow.contains(&Command::LiveListen {
            client_context: None,
            identity_context: None
        }),
        "{follow:?}"
    );
    assert_eq!(model.voice.phase, Phase::Paused);
    assert_eq!(model.voice.problem, None);
    assert_eq!(
        model.voice.tap(false),
        Some(Command::LiveListen {
            client_context: None,
            identity_context: None
        })
    );
}

#[test]
fn read_aloud_outside_voice_mode_is_tracked_and_can_be_stopped() {
    let mut model = connected();
    assert_eq!(
        model.read_aloud(Some("Hello there".into())),
        Ok(Command::LiveSpeak(Some("Hello there".into())))
    );
    assert_eq!(
        model.read_aloud(Some("  ".into())),
        Ok(Command::LiveSpeak(None))
    );
    assert!(
        event(
            &mut model,
            json!({"event": "live_speech", "speaking": true})
        )
        .is_empty()
    );
    assert!(model.voice.reading);
    assert_eq!(
        model.voice.phase,
        Phase::Off,
        "reading does not start voice mode"
    );
    assert!(
        event(
            &mut model,
            json!({"event": "live_speech", "speaking": false})
        )
        .is_empty()
    );
    assert!(!model.voice.reading);
}

#[test]
fn a_worker_update_waits_for_an_idle_mic_is_read_then_listening_resumes() {
    let mut model = connected();
    let again = Command::LiveListen {
        client_context: None,
        identity_context: None,
    };
    let listen = listening(&mut model, 2);
    // The user is talking: never cut them off.
    event(
        &mut model,
        json!({"event": "live_level", "level": 0.2, "speech": true}),
    );
    assert_eq!(model.voice.announce("Heads up"), Err(None));
    // Silence: end the idle recording first, once.
    event(
        &mut model,
        json!({"event": "live_level", "level": 0.0, "speech": false}),
    );
    assert_eq!(model.voice.announce("Heads up"), Err(Some(Command::Abort)));
    assert_eq!(model.voice.announce("Heads up"), Err(None));
    respond(
        &mut model,
        listen,
        "live_listen",
        failure(Some("aborted"), "aborted"),
    );
    assert_eq!(model.voice.phase, Phase::Paused);
    // Hands-free must not reopen the mic before the update has been read.
    assert_eq!(model.voice.listen_again(), None);
    assert_eq!(
        model.voice.announce("Heads up"),
        Ok(Command::LiveSpeak(Some("Heads up".into())))
    );
    assert_eq!(model.voice.listen_again(), None);
    let speak = requested(&mut model, Command::LiveSpeak(Some("Heads up".into())), 9);
    let tagged = |speaking: bool| json!({"event": "live_speech", "speaking": speaking, "speech_request_id": speak.get()});
    assert!(event(&mut model, tagged(true)).is_empty());
    assert!(model.voice.reading);
    assert_eq!(model.voice.phase, Phase::Paused);
    assert_eq!(event(&mut model, tagged(false)), vec![again.clone()]);
    assert!(!model.voice.reading);
    requested(&mut model, again, 10);
    assert_eq!(model.voice.phase, Phase::Listening);
}

#[test]
fn a_worker_update_while_paused_is_read_without_opening_the_mic() {
    let mut model = connected();
    let listen = listening(&mut model, 2);
    assert_eq!(model.voice_tap(), Some(Command::Abort));
    respond(
        &mut model,
        listen,
        "live_listen",
        failure(Some("aborted"), "aborted"),
    );
    assert!(model.voice.announce("Heads up").is_ok());
    let speak = requested(&mut model, Command::LiveSpeak(Some("Heads up".into())), 9);
    let follow = event(
        &mut model,
        json!({"event": "live_error", "message": "no player", "speech_request_id": speak.get()}),
    );
    assert!(follow.is_empty());
    assert_eq!(model.voice.phase, Phase::Paused);
    assert!(!model.voice.reading);
    // A later update can be read again.
    assert!(model.voice.announce("Again").is_ok());
}

#[test]
fn an_idle_recording_makes_room_for_a_notice_once_and_resumes_if_it_is_not_read() {
    let again = Command::LiveListen {
        client_context: None,
        identity_context: None,
    };
    let mut model = connected();
    let listen = listening(&mut model, 2);
    // The user is talking: keep recording.
    model.voice.heard_level(0.2, true);
    assert_eq!(model.voice.make_room_for_notice(), None);
    model.voice.heard_level(0.0, false);
    assert_eq!(model.voice.make_room_for_notice(), Some(Command::Abort));
    assert_eq!(model.voice.make_room_for_notice(), None, "abort once");
    // Not settled yet: keep the plan to listen again.
    assert_eq!(model.voice.resume_after_notice(), None);
    respond(
        &mut model,
        listen,
        "live_listen",
        failure(Some("aborted"), "aborted"),
    );
    assert_eq!(model.voice.listen_again(), None);
    assert_eq!(model.voice.resume_after_notice(), Some(again));
    assert_eq!(model.voice.resume_after_notice(), None, "listen once");

    // Muted voice keeps recording; the update is text only.
    let mut model = connected();
    listening(&mut model, 2);
    model.voice.mute(true);
    assert!(model.voice.listening_for_speech());
    assert_eq!(model.voice.make_room_for_notice(), None);

    // An explicit stop cancels the plan to listen again.
    let mut model = connected();
    listening(&mut model, 2);
    assert_eq!(model.voice.make_room_for_notice(), Some(Command::Abort));
    model.voice.stop();
    assert_eq!(model.voice.resume_after_notice(), None);
    assert_eq!(model.voice.announce_if_mic_free("Heads up"), None);
}

#[test]
fn barge_in_reuses_engine_recording_and_old_playback_cannot_relisten() {
    for phase in [Value::Null, json!("progress"), json!("acknowledgment")] {
        let mut model = connected();
        let old = listening(&mut model, 2);
        event(
            &mut model,
            json!({"event":"live_transcript","text":"Keep talking"}),
        );
        event(
            &mut model,
            json!({"event":"live_speech","speaking":true,"phase":phase}),
        );
        assert!(model.voice.reading);
        assert!(event(&mut model, json!({"event":"live_speech","speaking":false,"phase":phase,"cancelled":true,"barge_in_id":1})).is_empty());
        assert_eq!(model.voice.phase, Phase::Listening);
        assert!(!model.voice.reading);
        assert_eq!(
            respond(
                &mut model,
                old,
                "live_listen",
                Ok(json!({"text":"Old answer","playback_started":false}))
            ),
            vec![Command::ListSessions]
        );
        assert!(event(&mut model, json!({"event":"live_speech","speaking":false})).is_empty());
        assert_eq!(model.voice.phase, Phase::Listening);
        event(
            &mut model,
            json!({"event":"live_transcript","text":"Stale transcript","barge_in_id":2}),
        );
        assert_eq!(model.voice.phase, Phase::Listening);
        event(
            &mut model,
            json!({"event":"live_transcript","text":"Please pause there","barge_in_id":1}),
        );
        assert_eq!(model.voice.phase, Phase::Thinking);
        assert_eq!(
            event(
                &mut model,
                json!({"event":"live_barge_in_done","barge_in_id":1,"result":{"text":"Okay","playback_started":false}})
            ),
            vec![
                Command::LiveListen {
                    client_context: None,
                    identity_context: None
                },
                Command::ListSessions
            ]
        );
        assert!(event(&mut model, json!({"event":"live_barge_in_done","barge_in_id":1,"result":{"text":"Okay","playback_started":false}})).is_empty());
    }
}

#[test]
fn stopping_during_barge_in_does_not_restart_from_late_events() {
    let mut model = connected();
    listening(&mut model, 2);
    event(
        &mut model,
        json!({"event":"live_speech","speaking":false,"barge_in_id":1}),
    );
    let _ = model.voice.stop();
    assert_eq!(model.voice.phase, Phase::Off);
    assert!(event(&mut model, json!({"event":"live_barge_in_done","barge_in_id":1,"error":{"message":"voice capture cancelled"}})).is_empty());
    assert_eq!(model.voice.phase, Phase::Off);
}

const LISTEN: Command = Command::LiveListen {
    client_context: None,
    identity_context: None,
};

/// Voice turn `n` running from "first question", with the microphone kept open as request `n + 2`.
fn busy_turn_listening(model: &mut Model, n: u64) -> (RequestId, RequestId) {
    let turn = listening(model, n);
    let follow = event(
        model,
        json!({"event":"live_transcript","text":"first question"}),
    );
    assert_eq!(
        follow,
        vec![LISTEN],
        "the mic stays open while the turn runs"
    );
    let monitor = requested(model, LISTEN, n + 2);
    assert_eq!(
        model.voice.phase,
        Phase::Thinking,
        "still working on the turn"
    );
    let follow = respond(
        model,
        monitor,
        "live_listen",
        Ok(json!({"monitoring":true})),
    );
    assert!(follow.is_empty(), "{follow:?}");
    assert!(model.voice.monitoring);
    (turn, monitor)
}

#[test]
fn speech_during_a_busy_turn_is_queued_and_sent_after_it_without_aborting() {
    let mut model = connected();
    let (turn, _) = busy_turn_listening(&mut model, 2);
    // The engine heard speech: playback stops, the turn keeps running.
    let follow = event(
        &mut model,
        json!({"event":"live_speech","speaking":false,"cancelled":true,"barge_in_id":1}),
    );
    assert!(follow.is_empty(), "{follow:?}");
    assert_eq!(model.voice.phase, Phase::Listening);
    assert!(!model.voice.monitoring);
    assert!(
        !model.voice.listening_for_speech(),
        "a notice must not end it"
    );
    assert_eq!(model.voice.make_room_for_notice(), None);
    let follow = event(
        &mut model,
        json!({"event":"live_queued","barge_in_id":1,"text":"and one more thing"}),
    );
    assert!(follow.is_empty(), "{follow:?}");
    assert_eq!(model.voice.queued.as_deref(), Some("and one more thing"));
    assert_eq!(model.voice.phase, Phase::Thinking);
    assert_eq!(
        crate::view::Snapshot::new(&model, None, 0)
            .voice
            .queued
            .as_deref(),
        Some("and one more thing"),
        "shown as queued"
    );
    // The first turn finishes; the queued speech is not sent before that.
    let follow = respond(
        &mut model,
        turn,
        "live_listen",
        Ok(json!({"text":"First answer","playback_started":false})),
    );
    assert_eq!(follow, vec![Command::ListSessions]);
    // The engine then sends it as the next turn, in order.
    let follow = event(
        &mut model,
        json!({"event":"live_transcript","text":"and one more thing","barge_in_id":1}),
    );
    assert_eq!(follow, vec![LISTEN], "the mic stays open for this turn too");
    assert_eq!(model.voice.queued, None);
    assert_eq!(model.voice.phase, Phase::Thinking);
    assert_eq!(model.voice.heard.as_deref(), Some("and one more thing"));
    requested(&mut model, LISTEN, 5);
    let follow = event(
        &mut model,
        json!({"event":"live_barge_in_done","barge_in_id":1,"result":{"text":"Second answer","playback_started":false}}),
    );
    assert_eq!(follow, vec![LISTEN, Command::ListSessions]);
}

#[test]
fn queued_speech_repeating_the_last_request_is_sent_not_aborted() {
    let mut model = connected();
    let (turn, _) = busy_turn_listening(&mut model, 2);
    event(
        &mut model,
        json!({"event":"live_speech","speaking":false,"cancelled":true,"barge_in_id":1}),
    );
    event(
        &mut model,
        json!({"event":"live_queued","barge_in_id":1,"text":"first question"}),
    );
    respond(
        &mut model,
        turn,
        "live_listen",
        Ok(json!({"text":"First answer","playback_started":false})),
    );
    let follow = event(
        &mut model,
        json!({"event":"live_transcript","text":"first question","barge_in_id":1}),
    );
    assert!(!follow.contains(&Command::Abort), "{follow:?}");
    assert_eq!(follow, vec![LISTEN]);
    assert_eq!(model.voice.phase, Phase::Thinking);
}

#[test]
fn stop_while_busy_cancels_the_turn_and_its_queued_speech() {
    let mut model = connected();
    busy_turn_listening(&mut model, 2);
    event(
        &mut model,
        json!({"event":"live_speech","speaking":false,"cancelled":true,"barge_in_id":1}),
    );
    event(
        &mut model,
        json!({"event":"live_queued","barge_in_id":1,"text":"never mind"}),
    );
    assert_eq!(model.voice_cancel(), Some(Command::Abort));
    assert_eq!(model.voice.phase, Phase::Paused);
    assert_eq!(model.voice.queued, None);
    let follow = event(
        &mut model,
        json!({"event":"live_barge_in_done","barge_in_id":1,"error":{"code":"aborted","message":"voice capture cancelled"}}),
    );
    assert!(!follow.contains(&LISTEN), "{follow:?}");
    assert_eq!(model.voice.phase, Phase::Paused);
    assert_eq!(model.voice.problem, None);
}

#[test]
fn muted_voice_keeps_the_mic_closed_during_a_turn() {
    let mut model = connected();
    busy_turn_listening(&mut model, 2);
    assert_eq!(model.voice.mute(true), Some(Command::LiveMute(true)));
    assert!(!model.voice.monitoring);
    assert_eq!(model.voice.keep_listening(), None);
    event(
        &mut model,
        json!({"event":"live_monitor","listening":false,"reason":"stopped"}),
    );
    // Speech reported after muting is not taken as a talk-over.
    event(
        &mut model,
        json!({"event":"live_speech","speaking":false,"cancelled":true,"barge_in_id":1}),
    );
    assert_eq!(model.voice.phase, Phase::Thinking);

    let mut model = connected();
    listening(&mut model, 2);
    model.voice.mute(true);
    let follow = event(
        &mut model,
        json!({"event":"live_transcript","text":"first question"}),
    );
    assert!(
        follow.is_empty(),
        "muted: no listen while the turn runs: {follow:?}"
    );
}

#[test]
fn a_refused_turn_listen_leaves_the_turn_alone() {
    let mut model = connected();
    let turn = listening(&mut model, 2);
    event(
        &mut model,
        json!({"event":"live_transcript","text":"first question"}),
    );
    let monitor = requested(&mut model, LISTEN, 4);
    let follow = respond(
        &mut model,
        monitor,
        "live_listen",
        failure(Some("busy"), "agent busy; use steer, abort or approve"),
    );
    assert!(follow.is_empty(), "{follow:?}");
    assert!(!model.voice.monitoring);
    assert_eq!(model.voice.phase, Phase::Thinking);
    assert_eq!(model.voice.problem, None);
    let follow = respond(
        &mut model,
        turn,
        "live_listen",
        Ok(json!({"text":"Answer","playback_started":false})),
    );
    assert_eq!(follow, vec![LISTEN, Command::ListSessions]);
}
