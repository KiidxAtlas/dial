//! Voice mode is driven through the real [`Model`], the way engine updates reach it. The engine
//! owns the microphone; Desktop only starts, mutes and stops the session and follows events.
use super::*;
use crate::engine::Update;
use crate::model::Model;
use dial_client::{Event, Message, Ready, RequestId, RpcError};
use serde_json::json;

fn connected() -> Model {
    connected_with_features(json!({}))
}

fn connected_with_features(features: Value) -> Model {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(Ready {
        session_id: "s1".into(),
        engine_version: Some("0.3.11".into()),
        model: "m".into(),
        supported_protocol_versions: vec![1, 2],
        methods: vec![],
        capabilities: vec![],
        raw: json!({"event": "ready", "session_id": "s1", "seq": 1, "features": features}),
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

/// No command Desktop sends in voice mode asks the engine to listen.
fn assert_no_listen(commands: &[Command]) {
    assert!(
        !commands
            .iter()
            .any(|command| matches!(command, Command::LiveListen { .. })),
        "Desktop must not request listening: {commands:?}"
    );
}

/// Voice mode started; the engine opened its session microphone.
fn live(model: &mut Model) {
    let start = model.start_voice().unwrap().unwrap();
    let Command::LiveStart { .. } = &start else {
        panic!("{start:?}");
    };
    let (_, method, params) = start.request();
    assert_eq!(method, "live_start");
    assert_eq!(params["listen"], true, "the engine owns the microphone");
    assert!(params.get("wake_word").is_none());
    let id = requested(model, start, 2);
    let follow = respond(
        model,
        id,
        "live_start",
        Ok(json!({"live":true,"muted":false,"listening":true})),
    );
    assert_no_listen(&follow);
    assert!(follow.is_empty(), "{follow:?}");
    let follow = event(
        model,
        json!({"event":"live_listening","listening":true,"source":"mic","talk_over":true}),
    );
    assert!(follow.is_empty());
    assert_eq!(model.voice.phase, Phase::Listening);
    assert!(model.voice.listening);
    assert_eq!(model.voice.source.as_deref(), Some("mic"));
}

#[test]
fn active_microphone_tracks_reopen_without_exposing_recorder_paths() {
    let mut model = connected();
    live(&mut model);
    for (source, expected) in [("USB mic", Some("USB mic")), ("/opt/bin/record", None)] {
        event(
            &mut model,
            json!({"event":"live_listening","listening":true,"source":source}),
        );
        assert_eq!(model.voice.source.as_deref(), expected);
    }
    event(
        &mut model,
        json!({"event":"live_listening","listening":false}),
    );
    assert!(model.voice.source.is_none());
}

#[test]
fn voice_preview_never_submits_or_survives_the_utterance() {
    let mut model = connected();
    live(&mut model);
    let preview = |model: &mut Model, session: &str, id: u64, text: &str| {
        let commands = event(
            model,
            json!({"event":"live_voice_preview","session_id":session,"utterance_id":id,"text":text}),
        );
        assert!(commands.is_empty());
        assert!(model.voice.heard.is_none());
        assert!(model.voice.queued.is_empty());
    };
    event(
        &mut model,
        json!({"event":"live_hearing","utterance_id":1,"hearing":true}),
    );
    preview(&mut model, "s1", 1, "open");
    preview(&mut model, "other", 1, "wrong session");
    preview(&mut model, "s1", 2, "wrong utterance");
    assert_eq!(model.voice.speech_preview.as_deref(), Some("open"));
    event(
        &mut model,
        json!({"event":"live_hearing","utterance_id":1,"hearing":false}),
    );
    preview(&mut model, "s1", 1, "late");
    assert!(model.voice.speech_preview.is_none());
}

#[test]
fn send_now_targets_the_current_draft_even_during_activity() {
    let mut model = connected();
    live(&mut model);
    event(
        &mut model,
        json!({"event":"live_hearing","utterance_id":1,"hearing":true}),
    );
    event(
        &mut model,
        json!({"event":"live_voice_preview","session_id":"s1","utterance_id":1,"text":"Open it.","held_token":"first"}),
    );
    assert!(model.voice.hearing);
    assert_eq!(
        model.voice.send_held("first".into()),
        Some(Command::LiveSendHeld("first".into()))
    );
    model.voice.heard_level(0.0, false);
    assert_eq!(model.voice.send_held("stale".into()), None);
    assert_eq!(
        model.voice.send_held("first".into()),
        Some(Command::LiveSendHeld("first".into()))
    );
    model.voice.hearing_changed(1, false);
    assert_eq!(model.voice.send_held("first".into()), None);
    assert!(model.voice.held_token.is_none());
}

#[test]
fn companion_wake_never_reports_a_failed_mic_as_listening() {
    let mut voice = Voice::default();
    voice.start_with_wake_word(None, true).unwrap();
    voice.listening_changed(false, Some("error"), Some("microphone permission denied"));
    voice.started(Ok(&json!({"listening":true})));
    assert!(!voice.wake_standby());
    assert!(voice.problem.as_deref().unwrap().contains("permission"));
}

#[test]
fn microphone_readiness_follows_samples_not_start_or_reopen_receipts() {
    for before_ack in [false, true] {
        let mut model = connected();
        let start = model.start_voice().unwrap().unwrap();
        let id = requested(&mut model, start, 1);
        assert!(model.voice.capture_requested());
        model
            .voice
            .listening_changed(false, Some("restarted"), None);
        if before_ack {
            model.voice.listening_changed(true, None, None);
        }
        respond(&mut model, id, "live_start", Ok(json!({"listening":true})));
        assert_eq!(model.voice.listening, before_ack);
        if !before_ack {
            assert_eq!(model.voice_tap(), Some(Command::LiveMicrophone(false)));
            model.voice.listening_changed(true, None, None);
        }
        assert_eq!(model.voice.phase, Phase::Listening);
        model.voice.heard_level(0.25, false);
        event(
            &mut model,
            json!({"event":"live_listening","listening":false,"reason":"recovering","attempt":2}),
        );
        assert_eq!(model.voice.phase, Phase::Waiting);
        assert_eq!(model.voice.mic_pending, Some(MicPending::Recovering));
        assert_eq!(model.voice.mic_attempt, Some(2));
        assert!(!model.voice.listening);
        assert_eq!(model.voice.level, 0);
        assert_eq!(model.voice_tap(), Some(Command::LiveMicrophone(false)));
        model.voice.listening_changed(false, Some("muted"), None);
        let id = requested(&mut model, Command::LiveMicrophone(true), 2);
        respond(&mut model, id, "live_mute", Ok(json!({"listening":true})));
        assert_eq!(model.voice.mic_pending, Some(MicPending::Opening));
        assert_eq!(model.voice.mic_attempt, None);
        assert!(!model.voice.listening);
        assert_eq!(model.voice.stop_listening(), [Command::LiveStopListening]);
        model.voice.listening_changed(true, None, None);
        assert!(!model.voice.capture_requested());
    }
}

#[test]
fn hands_free_start_preserves_a_microphone_failure_before_ack() {
    let mut voice = Voice::default();
    voice.start(None).unwrap();
    voice.listening_changed(false, Some("error"), Some("permission denied"));
    voice.started(Ok(&json!({"listening":true})));
    assert_eq!(voice.phase, Phase::Paused);
    assert!(!voice.listening);
    assert!(voice.problem.as_deref().unwrap().contains("permission"));
    assert_eq!(voice.tap(), Some(Command::LiveMicrophone(true)));
}

#[test]
fn hands_free_mic_remains_controllable_while_working() {
    let mut voice = Voice::default();
    voice.start(None).unwrap();
    voice.started(Ok(&json!({"listening":true})));
    voice.listening_changed(true, None, None);
    voice.transcript(1, "check the build");
    assert_eq!(voice.tap(), Some(Command::LiveMicrophone(false)));
    voice.listening_changed(false, None, None);
    assert_eq!(voice.phase, Phase::Thinking);
    assert_eq!(voice.tap(), Some(Command::LiveMicrophone(true)));
    voice.push_to_talk = true;
    assert_eq!(voice.tap(), None);
}

#[test]
fn companion_wake_projects_standby_follow_up_and_microphone_mute() {
    let mut legacy = connected();
    assert!(legacy.start_companion_chat_voice(false, true).is_err());
    assert!(!legacy.voice.active(), "never fall back to ungated capture");

    let mut old = connected_with_features(json!({"live_wake_word":true,"live_wake_chats":true}));
    assert!(old.start_companion_chat_voice(false, true).is_err());
    assert!(
        !old.voice.active(),
        "never send Hey Dial to a legacy recorder"
    );

    let mut model = connected_with_features(json!({
        "live_wake_word":true,"live_wake_chats":true,"live_wake_routes":true
    }));
    let start = model
        .start_companion_chat_voice(false, true)
        .unwrap()
        .unwrap();
    let (_, method, params) = start.request();
    assert_eq!(method, "live_start");
    assert_eq!(
        params,
        json!({"listen":true,"muted":true,"wake_word":true,"resolve_voice_identity":true})
    );
    let id = requested(&mut model, start, 2);
    respond(
        &mut model,
        id,
        method,
        Ok(json!({"listening":true,"muted":true})),
    );
    assert!(!model.voice.wake_standby());
    event(
        &mut model,
        json!({"event":"live_listening","listening":true}),
    );
    assert!(model.voice.wake_standby());

    for active in [true, false, true] {
        event(&mut model, json!({"event":"live_wake","active":active}));
        assert_eq!(model.voice.wake_standby(), !active);
        assert_eq!(model.voice.wake_active, active);
        assert_eq!(model.voice.idle_for_notice(), !active);
    }
    let preview = |model: &mut Model, session: &str, id: u64, text: &str| {
        assert!(event(model, json!({"event":"live_wake_preview","session_id":session,"utterance_id":id,"text":text})).is_empty());
    };
    for (session, id, text, expected) in [
        ("s1", 1, "open", Some("open")),
        ("s1", 1, "open settings", Some("open settings")),
        ("other", 2, "wrong session", Some("open settings")),
        ("s1", 2, "", None),
        ("s1", 1, "late", None),
        ("s1", 2, "corrected", Some("corrected")),
    ] {
        preview(&mut model, session, id, text);
        assert_eq!(model.voice.wake_preview(), expected);
        assert!(model.voice.heard.is_none());
        assert!(model.conversation.entries().is_empty());
    }
    event(&mut model, json!({"event":"live_wake","active":false}));
    preview(&mut model, "s1", 2, "late");
    assert_eq!(model.voice.wake_preview(), None);
    event(&mut model, json!({"event":"live_wake","active":true}));
    preview(&mut model, "s1", 3, "before mute");
    assert!(matches!(
        model.voice_tap(),
        Some(Command::LiveMicrophone(false))
    ));
    event(
        &mut model,
        json!({"event":"live_listening","listening":false,"reason":"muted"}),
    );
    event(&mut model, json!({"event":"live_wake","active":true}));
    assert!(!model.voice.wake_standby());
    assert!(!model.voice.wake_active);
    assert_eq!(model.voice.wake_preview(), None);
    assert!(matches!(
        model.voice_tap(),
        Some(Command::LiveMicrophone(true))
    ));
    event(
        &mut model,
        json!({"event":"live_listening","listening":true}),
    );
    assert!(model.voice.wake_standby());
}

/// The session microphone hears utterance `n` and the engine starts (or queues) its turn.
fn hear(model: &mut Model, n: u64, text: &str, queued: bool) -> Vec<Command> {
    let mut follow = event(
        model,
        json!({"event":"live_hearing","utterance_id":n,"hearing":true}),
    );
    assert!(model.voice.hearing);
    follow.extend(event(
        model,
        json!({"event":"live_hearing","utterance_id":n,"hearing":false}),
    ));
    follow.extend(event(
        model,
        json!({"event":"live_utterance","utterance_id":n,"text":text,"queued":queued}),
    ));
    follow
}

fn start_turn(model: &mut Model, n: u64, text: &str) -> Vec<Command> {
    event(
        model,
        json!({"event":"live_transcript","utterance_id":n,"text":text}),
    )
}

fn finish_turn(model: &mut Model, n: u64, text: &str) -> Vec<Command> {
    event(
        model,
        json!({"event":"live_turn_done","utterance_id":n,"request_id":format!("utterance:{n}"),
            "result":{"text":text,"interrupted":false,"playback_started":true}}),
    )
}

fn queue(model: &mut Model, texts: &[&str]) {
    let queued: Vec<_> = texts
        .iter()
        .enumerate()
        .map(|(i, text)| json!({"utterance_id": i, "text": text}))
        .collect();
    event(model, json!({"event":"live_queue","queued":queued}));
}

#[test]
fn starting_voice_opens_the_engine_microphone_and_never_sends_a_listen() {
    let mut model = connected();
    live(&mut model);
    let mut follow = hear(&mut model, 1, "What changed?", false);
    follow.extend(start_turn(&mut model, 1, "What changed?"));
    assert_eq!(model.voice.phase, Phase::Thinking);
    follow.extend(event(
        &mut model,
        json!({"event":"live_speech","speaking":true}),
    ));
    assert_eq!(model.voice.phase, Phase::Speaking);
    follow.extend(finish_turn(&mut model, 1, "Two files."));
    follow.extend(event(
        &mut model,
        json!({"event":"live_speech","speaking":false}),
    ));
    assert_no_listen(&follow);
    assert!(
        !follow.iter().any(|c| matches!(c, Command::Abort)),
        "{follow:?}"
    );
    assert_eq!(
        model.voice.phase,
        Phase::Listening,
        "still listening, without asking"
    );
    assert!(model.voice.listening);
}

#[test]
fn speech_while_idle_is_shown_as_a_prompt_and_its_answer_settles_the_turn() {
    let mut model = connected();
    live(&mut model);
    hear(&mut model, 1, "What did we decide?", false);
    start_turn(&mut model, 1, "What did we decide?");
    assert_eq!(model.voice.heard.as_deref(), Some("What did we decide?"));
    assert!(model.conversation.turn_running());
    finish_turn(&mut model, 1, "Ship it.");
    assert!(!model.conversation.turn_running());
    assert_eq!(model.voice.phase, Phase::Listening);
}

#[test]
fn speech_while_busy_is_queued_in_order_and_sent_after_without_aborting() {
    let mut model = connected();
    live(&mut model);
    hear(&mut model, 1, "Check the build.", false);
    start_turn(&mut model, 1, "Check the build.");
    // Two utterances back to back while the first turn runs.
    let mut follow = hear(&mut model, 2, "And the tests.", true);
    queue(&mut model, &["And the tests."]);
    follow.extend(hear(&mut model, 3, "Then lint.", true));
    queue(&mut model, &["And the tests.", "Then lint."]);
    assert_eq!(model.voice.queued, ["And the tests.", "Then lint."]);
    assert_eq!(
        model.voice.phase,
        Phase::Thinking,
        "the first turn keeps running"
    );
    follow.extend(finish_turn(&mut model, 1, "Build passes."));
    queue(&mut model, &["Then lint."]);
    follow.extend(start_turn(&mut model, 2, "And the tests."));
    assert_eq!(model.voice.queued, ["Then lint."]);
    follow.extend(finish_turn(&mut model, 2, "Tests pass."));
    queue(&mut model, &[]);
    follow.extend(start_turn(&mut model, 3, "Then lint."));
    follow.extend(finish_turn(&mut model, 3, "Lint is clean."));
    assert_no_listen(&follow);
    assert!(!follow.contains(&Command::Abort), "{follow:?}");
    assert!(model.voice.queued.is_empty());
    assert_eq!(model.voice.phase, Phase::Listening);
}

#[test]
fn queued_speech_repeating_the_last_request_is_sent_not_aborted() {
    let mut model = connected();
    live(&mut model);
    hear(&mut model, 1, "Run it again.", false);
    start_turn(&mut model, 1, "Run it again.");
    hear(&mut model, 2, "Run it again.", true);
    finish_turn(&mut model, 1, "Done.");
    let follow = start_turn(&mut model, 2, "Run it again.");
    assert!(follow.is_empty(), "{follow:?}");
    assert_eq!(model.voice.problem, None);
}

#[test]
fn hearing_the_same_words_twice_in_a_row_stops_that_turn() {
    let mut model = connected();
    live(&mut model);
    hear(&mut model, 1, "Thanks for watching", false);
    start_turn(&mut model, 1, "Thanks for watching");
    finish_turn(&mut model, 1, "You're welcome.");
    hear(&mut model, 2, "thanks for watching!", false);
    let follow = start_turn(&mut model, 2, "thanks for watching!");
    assert_eq!(follow, [Command::Abort]);
    assert!(
        model
            .voice
            .problem
            .as_deref()
            .unwrap()
            .contains("same thing twice")
    );
    assert!(model.voice.listening, "the microphone stays open");
}

#[test]
fn talking_over_a_reply_stops_only_the_audio() {
    let mut model = connected();
    live(&mut model);
    hear(&mut model, 1, "Explain the change.", false);
    start_turn(&mut model, 1, "Explain the change.");
    event(&mut model, json!({"event":"live_speech","speaking":true}));
    assert_eq!(model.voice.phase, Phase::Speaking);
    let mut follow = event(
        &mut model,
        json!({"event":"live_hearing","utterance_id":2,"hearing":true,"over_playback":true}),
    );
    follow.extend(event(
        &mut model,
        json!({"event":"live_speech","speaking":false,"cancelled":true,"talk_over":true}),
    ));
    assert!(model.voice.hearing);
    assert!(!model.voice.reading);
    assert_eq!(model.voice.phase, Phase::Thinking, "the turn keeps running");
    assert!(follow.is_empty(), "{follow:?}");
    follow.extend(hear(&mut model, 2, "Shorter please.", true));
    assert_no_listen(&follow);
    assert!(model.conversation.turn_running());
}

#[test]
fn delegation_waits_until_the_model_speech_queue_drains_even_between_clips() {
    for microphone_on in [false, true] {
        let mut model = connected();
        if microphone_on {
            live(&mut model);
        }
        assert!(model.voice.idle_for_notice());
        event(&mut model, json!({"event":"live_speech_queue","delta":1}));
        assert!(!model.voice.idle_for_notice(), "first clip is synthesizing");
        event(&mut model, json!({"event":"live_speech","speaking":true}));
        event(&mut model, json!({"event":"live_speech","speaking":false}));
        assert!(!model.voice.reading);
        assert!(!model.voice.idle_for_notice(), "next clip is synthesizing");
        assert!(model.voice.announce("The build job finished.").is_none());

        // An older lane may still be unwinding after the next one was started.
        event(&mut model, json!({"event":"live_speech_queue","delta":1}));
        if microphone_on {
            // Closing the microphone may keep the playback lane (Companion's mic toggle).
            assert_eq!(model.voice.stop(), [Command::LiveStop]);
            model.voice.stopped();
        } else {
            live(&mut model);
        }
        event(&mut model, json!({"event":"live_speech_queue","delta":-1}));
        assert!(!model.voice.idle_for_notice());
        event(&mut model, json!({"event":"live_speech_queue","delta":-1}));
        assert!(model.voice.idle_for_notice());
    }
}

#[test]
fn a_delegation_report_plays_without_closing_the_microphone_and_speech_during_it_is_kept() {
    let mut model = connected();
    live(&mut model);
    assert!(model.voice.idle_for_notice());
    let speak = model.voice.announce("The build job finished.").unwrap();
    assert_eq!(
        speak,
        Command::LiveSpeak(Some("The build job finished.".into()))
    );
    let id = requested(&mut model, speak, 5);
    respond(&mut model, id, "live_speak", Ok(json!({"speaking":true})));
    event(
        &mut model,
        json!({"event":"live_speech","speaking":true,"speech_request_id":5}),
    );
    assert_eq!(model.voice.phase, Phase::Speaking);
    assert!(
        model.voice.listening,
        "the report never closes the microphone"
    );
    assert!(!model.voice.idle_for_notice());
    assert_eq!(
        model.voice.announce("Another update."),
        None,
        "one at a time"
    );
    // The user talks during the report; it is heard and becomes a turn after it.
    let mut follow = hear(&mut model, 1, "Open the log.", true);
    follow.extend(event(
        &mut model,
        json!({"event":"live_speech","speaking":false,"speech_request_id":5}),
    ));
    follow.extend(start_turn(&mut model, 1, "Open the log."));
    assert_no_listen(&follow);
    assert!(!follow.contains(&Command::Abort));
    assert_eq!(model.voice.phase, Phase::Thinking);
}

#[test]
fn a_report_waits_while_the_user_is_talking_and_is_never_read_when_replies_are_muted() {
    let mut model = connected();
    live(&mut model);
    event(
        &mut model,
        json!({"event":"live_hearing","utterance_id":1,"hearing":true}),
    );
    assert_eq!(model.voice.announce("Update."), None);
    assert!(!model.voice.idle_for_notice());
    event(
        &mut model,
        json!({"event":"live_hearing","utterance_id":1,"hearing":false}),
    );
    assert!(
        !model.voice.idle_for_notice(),
        "capture ended but transcription is pending"
    );
    event(
        &mut model,
        json!({"event":"live_utterance","utterance_id":1,"text":"","queued":false}),
    );
    assert!(model.voice.idle_for_notice());
    assert_eq!(model.voice.mute(true), Some(Command::LiveMute(true)));
    assert_eq!(model.voice.announce("Update."), None);
    assert!(model.voice.listening, "muting replies keeps listening");
}

#[test]
fn mute_during_startup_takes_effect_once_the_session_starts() {
    let mut model = connected();
    let start = model.start_voice().unwrap().unwrap();
    let id = requested(&mut model, start, 2);
    assert_eq!(model.voice.mute(true), None);
    let follow = respond(
        &mut model,
        id,
        "live_start",
        Ok(json!({"muted":false,"listening":true})),
    );
    assert_eq!(follow, [Command::LiveMute(true)]);
    assert!(model.voice.muted);
    assert_eq!(model.voice.mic_pending, Some(MicPending::Opening));
    event(
        &mut model,
        json!({"event":"live_listening","listening":true}),
    );
    assert_eq!(model.voice.phase, Phase::Listening);
}

#[test]
fn stopping_ends_voice_mode_and_late_events_do_not_restart_it() {
    let mut model = connected();
    live(&mut model);
    hear(&mut model, 1, "Queued words.", true);
    queue(&mut model, &["Queued words."]);
    let stop = model.voice.stop();
    assert_eq!(stop, [Command::LiveStop]);
    assert_eq!(model.voice.phase, Phase::Off);
    assert!(model.voice.queued.is_empty());
    assert!(model.voice.prevents_restart(), "until the engine confirms");
    let mut follow = event(
        &mut model,
        json!({"event":"live_listening","listening":false,"reason":"stopped"}),
    );
    follow.extend(event(&mut model, json!({"event":"live_queue","queued":[]})));
    follow.extend(event(
        &mut model,
        json!({"event":"live_level","level":0.2,"speech":true}),
    ));
    assert!(follow.is_empty());
    assert_eq!(model.voice.phase, Phase::Off);
    assert_eq!(model.voice.level, 0);
    let id = requested(&mut model, Command::LiveStop, 9);
    respond(&mut model, id, "live_stop", Ok(json!({"live":false})));
    assert!(!model.voice.prevents_restart());
}

#[test]
fn ptt_ends_the_session_unless_the_engine_confirms_mic_off() {
    for result in [
        failure(None, "refused"),
        Ok(json!({})),
        Ok(json!({"listening":true})),
    ] {
        let mut model = connected();
        live(&mut model);
        model.voice.push_to_talk = true;
        let id = requested(&mut model, Command::LiveMicrophone(false), 7);
        assert_eq!(
            respond(&mut model, id, "live_mute", result),
            [Command::LiveStopListening]
        );
        assert!(!model.voice.active());
    }
}

#[test]
fn a_failed_microphone_pauses_with_a_hint_and_a_tap_reopens_it() {
    let mut model = connected();
    live(&mut model);
    event(
        &mut model,
        json!({"event":"live_listening","listening":false,"reason":"error",
            "message":"whisper-cli not found on PATH"}),
    );
    assert_eq!(model.voice.phase, Phase::Paused);
    assert!(
        model
            .voice
            .problem
            .as_deref()
            .unwrap()
            .contains("Set up voice")
    );
    assert_eq!(model.voice_tap(), Some(Command::LiveMicrophone(true)));
    event(
        &mut model,
        json!({"event":"live_listening","listening":true}),
    );
    assert_eq!(model.voice.phase, Phase::Listening);
    assert_eq!(model.voice.problem, None);
}

#[test]
fn tapping_while_a_reply_plays_stops_the_audio_only() {
    let mut model = connected();
    live(&mut model);
    event(&mut model, json!({"event":"live_speech","speaking":true}));
    assert_eq!(model.voice_tap(), Some(Command::LiveSpeak(None)));
    assert_eq!(
        model.voice.microphone(false),
        Some(Command::LiveMicrophone(false))
    );
    assert_eq!(model.voice.microphone(true), None);
    assert!(model.voice.listening);
}

#[test]
fn tapping_while_listening_closes_the_microphone_and_tapping_again_reopens_it() {
    let mut model = connected();
    live(&mut model);
    assert_eq!(model.voice_tap(), Some(Command::LiveMicrophone(false)));
    let (_, method, params) = Command::LiveMicrophone(false).request();
    assert_eq!(
        (method, &params),
        ("live_mute", &json!({"microphone": false}))
    );
    event(
        &mut model,
        json!({"event":"live_listening","listening":false,"reason":"muted"}),
    );
    assert_eq!(model.voice.phase, Phase::Paused);
    assert!(!model.voice.muted, "replies are still read aloud");
    assert_eq!(model.voice_tap(), Some(Command::LiveMicrophone(true)));
    event(
        &mut model,
        json!({"event":"live_listening","listening":true}),
    );
    assert_eq!(model.voice.phase, Phase::Listening);
}

#[test]
fn voice_images_are_acknowledged_only_by_an_accepted_transcript() {
    let mut model = connected();
    live(&mut model);
    hear(&mut model, 1, "Look at this", false);
    assert!(
        model.accepted_voice_images.is_empty(),
        "heard, not yet sent"
    );
    event(
        &mut model,
        json!({"event":"live_transcript","utterance_id":1,"text":"Look at this","image_ids":["shot"]}),
    );
    assert_eq!(model.accepted_voice_images, ["shot"]);
}

#[test]
fn only_live_voice_prompts_are_marked_even_when_history_reuses_the_same_row() {
    use crate::view::{EntryViews, Workspace};

    let mut model = connected();
    live(&mut model);
    let mut views = EntryViews::default();
    let workspace = Workspace::new("", None);
    hear(&mut model, 1, "Hello", false);
    assert!(views.build(&model, &workspace).is_empty());
    start_turn(&mut model, 1, "Hello");
    finish_turn(&mut model, 1, "Hi");
    model.conversation.push_user("Hello", 0);
    let rows = views.build(&model, &workspace);
    assert_eq!(json!(rows[0])["voice"], true);
    assert!(json!(rows.last().unwrap()).get("voice").is_none());

    assert!(model.load_recovery_snapshot(&json!({
        "session_id":"s1", "seq":2, "busy":false, "pending_approvals":[], "question":null, "todo":[],
        "messages":[{"role":"user","content":"Hello"}]
    })));
    let recovered = views.build(&model, &workspace);
    assert!(json!(recovered[0]).get("voice").is_none());
}

#[test]
fn a_transcript_for_another_session_is_ignored() {
    let mut model = connected();
    live(&mut model);
    event(
        &mut model,
        json!({"event":"live_transcript","utterance_id":1,"text":"Old chat","session_id":"other"}),
    );
    assert!(!model.conversation.turn_running());
    assert_eq!(model.voice.phase, Phase::Listening);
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
fn dictation_turned_off_says_where_to_turn_it_on() {
    let mut model = connected();
    let start = model.start_voice().unwrap().unwrap();
    let id = requested(&mut model, start, 2);
    respond(
        &mut model,
        id,
        "live_start",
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
            .contains("Turn on Dictation")
    );
}

#[test]
fn starting_voice_during_a_turn_preserves_the_turn_and_custom_style() {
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
    requested(
        &mut model,
        Command::Send {
            type_context: None,
            client_context: None,
            identity_context: None,
            text: "work".into(),
            images: vec![],
            live: None,
            inline_images: vec![],
            media: Vec::new(),
        },
        2,
    );
    assert!(model.conversation.turn_running());

    let start = model.start_chat_voice(true).unwrap().unwrap();
    let (_, method, params) = start.request();
    assert_eq!(method, "live_start");
    assert_eq!(params, json!({"listen":true,"muted":false}));
    let id = requested(&mut model, start, 3);
    let follow = respond(
        &mut model,
        id,
        "live_start",
        Ok(json!({"live":true,"muted":false,"listening":true})),
    );
    assert!(follow.is_empty(), "{follow:?}");
    assert!(!model.voice.listening);
    event(
        &mut model,
        json!({"event":"live_listening","listening":true}),
    );
    assert!(model.voice.listening);
    assert!(model.conversation.turn_running());
}

#[test]
fn desktop_spoken_replies_are_opt_in_and_scoped_to_the_chat() {
    let mut model = connected();
    assert!(!model.spoken_replies());
    let start = model
        .start_chat_voice(model.spoken_replies())
        .unwrap()
        .unwrap();
    assert_eq!(start.request().2, json!({"listen":true,"muted":true}));
    let id = requested(&mut model, start, 2);
    let follow = respond(
        &mut model,
        id,
        "live_start",
        Ok(json!({"muted":true,"listening":true})),
    );
    assert!(follow.is_empty());
    event(
        &mut model,
        json!({"event":"live_listening","listening":true}),
    );
    assert!(model.voice.muted && model.voice.listening);
    assert_eq!(
        model.set_spoken_replies(true),
        Some(Command::LiveMute(false))
    );
    assert!(model.voice.listening);
    assert_eq!(model.voice.stop(), [Command::LiveStop]);
    model.voice.stopped();
    assert!(model.spoken_replies());

    event(
        &mut model,
        json!({"event":"active_session","session_id":"s2"}),
    );
    assert!(!model.spoken_replies());
    assert_eq!(model.set_spoken_replies(true), None);
    assert_eq!(
        model.set_spoken_replies(false),
        Some(Command::LiveSpeak(None))
    );
    event(
        &mut model,
        json!({"event":"active_session","session_id":"s1"}),
    );
    assert!(model.spoken_replies());
    assert_eq!(
        model
            .start_chat_voice(model.spoken_replies())
            .unwrap()
            .unwrap()
            .request()
            .2["muted"],
        false
    );
}

#[test]
fn companion_composer_uses_the_companion_speaker_not_the_regular_chat_preference() {
    for speak in [false, true] {
        let mut model = connected();
        model.set_spoken_replies(!speak);
        let command = model.start_chat_voice(speak).unwrap().unwrap();
        assert_eq!(command.request().2["muted"], !speak);
        assert_eq!(model.voice.muted, !speak);
        assert_eq!(model.spoken_replies(), !speak);
    }
}

#[test]
fn desktop_speaks_a_typed_reply_only_when_the_chat_opts_in() {
    fn finish(model: &mut Model, n: u64, interrupted: bool) -> Vec<Command> {
        let id = requested(
            model,
            Command::Send {
                text: "Question".into(),
                images: vec![],
                live: None,
                inline_images: vec![],
                media: vec![],
                type_context: None,
                client_context: None,
                identity_context: None,
            },
            n,
        );
        respond(
            model,
            id,
            "send",
            Ok(json!({"session_id":"s1","text":"Answer","interrupted":interrupted})),
        )
    }

    let mut model = connected();
    let speak = Command::LiveSpeak(Some("Answer".into()));
    assert!(!finish(&mut model, 3, false).contains(&speak));
    assert_eq!(model.set_spoken_replies(true), None);
    assert!(!finish(&mut model, 4, true).contains(&speak));
    assert!(finish(&mut model, 5, false).contains(&speak));
    live(&mut model);
    assert!(!finish(&mut model, 6, false).contains(&speak));
}

#[test]
fn an_engine_with_spoken_replies_gets_the_speaker_toggle_without_the_mic() {
    let mut model = connected();
    model.spoken_replies_supported = true;
    assert!(!model.voice.active());
    assert_eq!(
        model.set_spoken_replies(true),
        Some(Command::LiveMute(false))
    );
    assert_eq!(
        event(
            &mut model,
            json!({"event":"active_session","session_id":"s2"})
        ),
        [Command::LiveMute(true)]
    );
    assert_eq!(
        event(
            &mut model,
            json!({"event":"active_session","session_id":"s1"})
        ),
        [Command::LiveMute(false)]
    );
    assert_eq!(
        model.set_spoken_replies(false),
        Some(Command::LiveMute(true))
    );
}

#[test]
fn a_disconnect_turns_voice_off() {
    let mut model = connected();
    live(&mut model);
    model.apply(Update::Message(Message::Disconnected {
        outstanding: vec![],
    }));
    assert_eq!(model.voice.phase, Phase::Off);
    assert!(!model.voice.listening);
}

#[test]
fn level_reports_cannot_open_hearing_and_a_pause_clears_the_indicator() {
    let mut model = connected();
    live(&mut model);
    event(
        &mut model,
        json!({"event":"live_level","level":0.2,"speech":true}),
    );
    assert!(
        !model.voice.hearing,
        "only a confirmed utterance can show hearing"
    );
    event(
        &mut model,
        json!({"event":"live_hearing","utterance_id":1,"hearing":true}),
    );
    assert!(model.voice.hearing);
    event(
        &mut model,
        json!({"event":"live_level","level":0.0,"speech":false}),
    );
    assert!(!model.voice.hearing);
    assert!(
        !model.voice.idle_for_notice(),
        "the utterance is still open during a pause"
    );
    event(
        &mut model,
        json!({"event":"live_level","level":0.06,"speech":true}),
    );
    assert!(model.voice.hearing);
    event(
        &mut model,
        json!({"event":"live_hearing","utterance_id":1,"hearing":false}),
    );
    event(
        &mut model,
        json!({"event":"live_level","level":0.2,"speech":true}),
    );
    assert!(
        !model.voice.hearing,
        "a meter report cannot reopen a finished utterance"
    );
}

#[test]
fn a_late_hearing_end_does_not_clear_the_reopened_microphone() {
    let mut model = connected();
    live(&mut model);
    event(
        &mut model,
        json!({"event":"live_hearing","utterance_id":1,"hearing":true}),
    );
    event(
        &mut model,
        json!({"event":"live_listening","listening":false,"reason":"muted"}),
    );
    event(
        &mut model,
        json!({"event":"live_listening","listening":true}),
    );
    event(
        &mut model,
        json!({"event":"live_hearing","utterance_id":2,"hearing":true}),
    );
    event(
        &mut model,
        json!({"event":"live_hearing","utterance_id":1,"hearing":false}),
    );
    event(
        &mut model,
        json!({"event":"live_level","level":0.1,"speech":true}),
    );
    assert!(model.voice.hearing);
}

#[test]
fn the_level_meter_follows_the_microphone_only_while_it_is_open() {
    let mut model = connected();
    live(&mut model);
    event(
        &mut model,
        json!({"event": "live_level", "level": 0.25, "speech": true}),
    );
    assert_eq!((model.voice.level, model.voice.hearing), (100, false));
    event(
        &mut model,
        json!({"event": "live_level", "level": 0.09, "speech": true}),
    );
    assert_eq!(model.voice.level, 60);
    event(
        &mut model,
        json!({"event":"live_listening","listening":false,"reason":"muted"}),
    );
    assert_eq!((model.voice.level, model.voice.hearing), (0, false));
    assert_eq!(model.voice.phase, Phase::Paused);
    assert_eq!(model.voice.problem, None, "closed by the user");
    event(
        &mut model,
        json!({"event": "live_level", "level": 0.2, "speech": true}),
    );
    assert_eq!(model.voice.level, 0);
}

#[test]
fn a_misheard_request_can_be_cancelled_and_listening_continues() {
    let mut model = connected();
    live(&mut model);
    assert_eq!(model.voice_cancel(), None, "nothing heard yet");
    hear(&mut model, 1, "delete everything", false);
    start_turn(&mut model, 1, "delete everything");
    assert_eq!(model.voice_cancel(), Some(Command::Abort));
    assert_eq!(model.voice.phase, Phase::Listening);
    assert_eq!(model.voice.problem, None);
    let follow = event(
        &mut model,
        json!({"event":"live_turn_done","utterance_id":1,"request_id":"utterance:1",
            "error":{"code":"aborted","message":"aborted"}}),
    );
    assert_no_listen(&follow);
    assert_eq!(model.voice.problem, None);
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
fn speech_during_a_turn_shows_at_once_with_its_side_reply_and_the_turn_goes_on() {
    use dial_client::Entry;
    let mut model = connected();
    live(&mut model);
    start_turn(&mut model, 1, "Check the build");
    assert!(model.conversation.turn_running());
    let follow = event(
        &mut model,
        json!({"event":"live_utterance","utterance_id":2,"text":"and the tests",
            "queued":false,"steered":true}),
    );
    assert_no_listen(&follow);
    assert!(
        !follow.contains(&Command::Abort),
        "speech never aborts the turn"
    );
    assert!(
        matches!(model.conversation.entries().last(), Some(Entry::Notice(note))
            if note.kind.as_deref() == Some("steer") && note.message == "and the tests"),
        "shown as the user's note at once"
    );
    let follow = event(
        &mut model,
        json!({"event":"live_side_reply","utterance_id":2,
            "text":"Sure, I'll run the tests after the build.","spoken":true}),
    );
    assert!(follow.is_empty(), "{follow:?}");
    assert!(
        matches!(model.conversation.entries().last(), Some(Entry::Notice(note))
            if note.kind.as_deref() == Some("side_reply")
                && note.message == "Sure, I'll run the tests after the build.")
    );
    assert!(model.conversation.turn_running(), "the turn goes on");
    // Not queued: it is not a turn of its own.
    assert!(model.voice.queued.is_empty());
    // Speech for another session is not shown here.
    event(
        &mut model,
        json!({"event":"live_utterance","utterance_id":3,"text":"elsewhere",
            "queued":false,"steered":true,"session_id":"other"}),
    );
    assert!(
        !matches!(model.conversation.entries().last(), Some(Entry::Notice(note))
            if note.message == "elsewhere")
    );
}

#[test]
fn a_missing_speech_tool_points_at_inline_setup() {
    assert!(hint("whisper-cli not found on PATH").contains("Set up voice"));
    assert!(hint("Piper is not installed").contains("Set up voice"));
    assert_eq!(
        hint("the model file was not found"),
        "the model file was not found"
    );
    assert!(hint("no speech detected").contains("microphone input"));
    assert!(hint("whisper.cpp model /example does not exist").contains("Set up voice"));
    assert!(hint("whisper.cpp needs voice.stt.whisper_cpp_model").contains("Set up voice"));
    assert!(hint("no speech-to-text backend: set whisper.cpp").contains("Set up voice"));
}
