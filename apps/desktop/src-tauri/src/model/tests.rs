use super::*;
use dial_client::{Decision, Event, Outstanding};
use serde_json::json;

fn ready(session: &str) -> Ready {
    Ready {
        session_id: session.into(),
        engine_version: Some("0.3.10".into()),
        model: "claude-sonnet".into(),
        supported_protocol_versions: vec![1, 2],
        methods: vec![],
        capabilities: vec![],
        raw: json!({"event": "ready", "session_id": session, "seq": 1}),
    }
}

fn event(body: Value) -> Update {
    Update::Message(Message::Event(Event {
        kind: body["event"].as_str().unwrap().to_owned(),
        body,
    }))
}

#[test]
fn live_utterance_images_require_both_features_and_the_method_on_every_connection() {
    let mut model = Model::starting();
    for (method, images, scoped, expected) in [
        (true, true, true, true),
        (true, true, false, false),
        (true, false, true, false),
        (false, true, true, false),
    ] {
        let mut hello = ready("s1");
        if method {
            hello.raw["methods"] = json!(["live_images"]);
        }
        hello.raw["features"] = json!({
            "live_listen_images": images,
            "live_utterance_images": scoped,
        });
        model.apply(Update::Connected(Box::new(hello)));
        assert_eq!(model.live_images_supported, images);
        assert_eq!(model.live_utterance_images_supported, expected);
    }
}

#[test]
fn voice_dispatch_refusals_dont_leave_a_dead_microphone_active() {
    use crate::voice::Phase;
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let start = model.start_voice().unwrap().unwrap();
    model.apply(Update::RequestFailed {
        command: start,
        error: "unsupported".into(),
    });
    assert_eq!(model.voice.phase, Phase::Off);
    assert_eq!(model.voice.problem.as_deref(), Some("unsupported"));

    model.start_voice().unwrap().unwrap();
    assert!(
        model
            .voice
            .started(Ok(&json!({"listening":true})))
            .is_empty()
    );
    assert!(!model.voice.listening);
    model.voice.listening_changed(true, None, None);
    assert_eq!(model.voice.phase, Phase::Listening);
    // The session microphone fails: voice pauses with a hint and a tap reopens it.
    model.apply(Update::Message(dial_client::Message::Event(dial_client::Event {
        kind: "live_listening".into(),
        body: json!({"event":"live_listening","listening":false,"reason":"error","message":"no microphone audio"}),
    })));
    assert_eq!(model.voice.phase, Phase::Paused);
    assert!(
        model
            .voice
            .problem
            .as_deref()
            .unwrap()
            .contains("microphone permission")
    );
    assert!(matches!(
        model.voice_tap(),
        Some(Command::LiveMicrophone(true))
    ));
}

#[test]
fn live_and_replayed_file_receipts_attach_to_the_prompt_not_a_worker_message() {
    let messages = [
        json!({"role":"user","content":"make a change","dial_structured_text":true}),
        json!({"role":"user","content":"worker result","dial_worker_result":"helper"}),
        json!({"role":"assistant","content":"done"}),
    ];
    let receipt = json!({"paths":["nested/new"],"incomplete":null});
    let mut model = crate::session_preview::preview_model(&messages);
    model.apply(event(json!({"event":"turn_files","file_changes":receipt})));
    assert_eq!(model.turn_files[&0].paths, ["nested/new"]);
    let counts = json!([
        {"path":"nested/new","added":3,"removed":0},
        {"path":"icon.png","binary":true},
        {"path":"shared","overlap":"concurrent edit"}
    ]);
    let receipt = json!({
        "paths":["nested/new","icon.png","shared"],"incomplete":null,"line_counts":counts
    });
    model.apply(event(json!({"event":"turn_files","file_changes":receipt})));
    assert_eq!(json!(model.turn_files)["0"]["lineCounts"], counts);
    let mut saved = messages.to_vec();
    saved.push(json!({"role":"dial_turn_files","file_changes":receipt}));
    assert_eq!(replay_metadata(&saved).1, model.turn_files);
    assert_eq!(
        crate::session_preview::preview_model(&saved).turn_files,
        model.turn_files
    );
}

/// Feed the worker's `Requested` for `command` and return its id.
fn requested(model: &mut Model, command: Command, id: u64) -> (RequestId, Vec<Command>) {
    let id = request_id(id);
    let follow = model.apply(Update::Requested { command, id });
    (id, follow)
}

/// `RequestId` has no public constructor; `Event::request_id` is the public way to read one
/// from wire data.
fn request_id(n: u64) -> RequestId {
    Event {
        kind: "x".into(),
        body: json!({"request_id": n}),
    }
    .request_id()
    .unwrap()
}

fn respond(model: &mut Model, id: RequestId, method: &str, result: Value) -> Vec<Command> {
    model.apply(Update::Message(Message::Response {
        id,
        method: method.into(),
        result: Ok(result),
    }))
}

#[test]
fn session_review_restores_and_ignores_reports_from_other_sessions() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let old = json!({"metrics":[],"critical":false});
    let live = json!({"metrics":[],"critical":true});
    let (id, _) = requested(&mut model, Command::State, 1);
    respond(
        &mut model,
        id,
        "state",
        json!({"session_id":"s1","session_review":old}),
    );
    assert_eq!(model.session_review.as_ref(), Some(&old));
    let (id, _) = requested(&mut model, Command::State, 2);
    model.apply(event(
        json!({"event":"session_review","seq":2,"session_id":"s1","report":live}),
    ));
    respond(
        &mut model,
        id,
        "state",
        json!({"session_id":"s1","session_review":old}),
    );
    assert_eq!(model.session_review.as_ref(), Some(&live));
    model.apply(event(
        json!({"event":"active_session","seq":3,"session_id":"s2"}),
    ));
    model.apply(event(
        json!({"event":"session_review","seq":4,"session_id":"s1","report":live}),
    ));
    assert!(model.session_review.is_none());
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let (id, _) = requested(&mut model, Command::State, 3);
    respond(
        &mut model,
        id,
        "state",
        json!({"session_id":"s1","session_review":live}),
    );
    assert_eq!(model.session_review.as_ref(), Some(&live));
}

fn prompt(text: &str, images: usize) -> Command {
    Command::Send {
        type_context: None,
        client_context: None,
        identity_context: None,
        text: text.into(),
        images: vec!["/tmp/shot.png".into(); images],
        live: None,
        inline_images: vec![],
        media: Vec::new(),
    }
}

#[test]
fn runtime_progress_keeps_the_apply_id_and_rejects_raw_output() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let line = |message: &str| {
        event(json!({"event":"runtime_update_progress", "progress_id":4, "message":message}))
    };
    let counter = "Downloading: 50% (8.5 MiB of 17.0 MiB)";
    model.apply(line(counter));
    model.apply(line("$ installer private"));
    let progress = model.runtime_progress.unwrap();
    assert_eq!(progress.id, 4);
    assert_eq!(progress.phase, counter);
}

#[test]
fn extension_progress_only_publishes_known_phases_and_counts() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let line = |message: &str| event(json!({"event":"extension_progress", "message":message}));
    model.apply(line("running: program --token private"));
    assert!(model.extension_progress.is_none());
    for counter in [
        "downloaded 12 MB",
        "Downloading: 8.5 MiB",
        "Downloading: 50% (8.5 MiB of 17.0 MiB)",
    ] {
        model.apply(line(counter));
        assert_eq!(model.extension_progress.as_ref().unwrap().phase, counter);
    }
    let progress = model.extension_progress.clone().unwrap();
    model.apply(line("Downloading: 25% (private of 16.0 MiB)"));
    assert_eq!(model.extension_progress.as_ref(), Some(&progress));
    model.apply(line(
        "starting the server to check it (first run downloads packages)",
    ));
    let checking = model.extension_progress.unwrap();
    assert!(checking.revision > progress.revision);
    assert!(!checking.phase.contains('%'));
}

#[test]
fn progress_belongs_only_to_the_active_prompt() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let (id, _) = requested(&mut model, prompt("hello", 0), 7);
    let progress = |session: &str, request: u64, phase: &str| {
        event(json!({
            "event":"model_progress", "session_id":session, "request_id":request,
            "progress":{"phase":phase,"prompt_tokens":20,"processed_tokens":5,"cached_tokens":12,"tokens_per_second":42.5,"eta_secs":1.2}
        }))
    };
    model.apply(progress("s1", 7, "processing"));
    model.apply(progress("s2", 7, "generating"));
    model.apply(progress("s1", 8, "generating"));
    let view = serde_json::to_value(model.model_progress).unwrap();
    assert_eq!(view["phase"], "processing");
    assert_eq!(view["processedTokens"], 5);
    assert_eq!(view["cachedTokens"], 12);
    assert_eq!(view["tokensPerSecond"], 42.5);
    assert_eq!(view["etaSecs"], 1.2);
    respond(&mut model, id, "send", json!({}));
    model.apply(progress("s1", 7, "generating"));
    assert!(model.model_progress.is_none());
    let last = serde_json::to_value(model.last_inference).unwrap();
    assert_eq!(last["cachedTokens"], 12);
    assert_eq!(last["tokensPerSecond"], 42.5);
}

#[test]
fn background_compaction_keeps_live_generation_progress() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    requested(&mut model, prompt("hello", 0), 7);
    model.apply(event(json!({"event":"model_progress", "request_id":7,
        "progress":{"phase":"generating","output_tokens":12}})));
    assert_eq!(model.model_progress.unwrap().output_tokens, Some(12));
    for (id, active, expected) in [(8, true, false), (7, true, true), (7, false, false)] {
        model.apply(event(json!({"event":"model_progress", "request_id":id,
            "background_compacting":active})));
        assert_eq!(model.background_compacting, expected);
        assert_eq!(model.model_progress.unwrap().output_tokens, Some(12));
    }
}

#[test]
fn foreground_compaction_spans_internal_inference_only_for_its_request() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    requested(&mut model, prompt("hello", 0), 7);
    let boundary = |id: u64, active: bool| {
        event(
            json!({"event":"model_progress", "session_id":"s1", "request_id":id,
                     "progress":null, "compacting":active}),
        )
    };
    model.apply(boundary(8, true));
    assert!(!model.compacting);
    model.apply(boundary(7, true));
    model.apply(event(json!({"event":"inference_done","id":"summary"})));
    assert!(model.compacting);
    model.apply(boundary(7, false));
    assert!(!model.compacting);
}

#[test]
fn request_progress_clears_on_inference_boundaries() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    requested(&mut model, prompt("hello", 0), 7);
    let progress = |body| {
        event(json!({
            "event":"model_progress", "session_id":"s1", "request_id":7, "progress":body
        }))
    };
    let prefill = json!({"phase":"processing"});
    model.apply(progress(json!({"phase":"generating"})));
    model.apply(progress(prefill.clone()));
    assert_eq!(
        model.model_progress.unwrap().phase,
        InferencePhase::Generating
    );
    for boundary in [
        progress(Value::Null),
        event(json!({"event":"inference_done","id":"inference-1"})),
        event(json!({"event":"notice","kind":"retry","message":"retrying"})),
    ] {
        model.apply(progress(prefill.clone()));
        assert!(model.model_progress.is_some());
        model.apply(boundary);
        assert!(model.model_progress.is_none());
    }
}

#[test]
fn usage_keeps_phase_rates_separate_across_completion_and_attempt_boundaries() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    requested(&mut model, prompt("hello", 0), 9);
    let progress = |p: Value| event(json!({"event":"model_progress","request_id":9,"progress":p}));
    model.apply(progress(
        json!({"phase":"processing","tokens_per_second":400,"cached_tokens":30}),
    ));
    model.apply(progress(json!({"phase":"generating","output_tokens":1})));
    assert_eq!(model.last_inference.unwrap().tokens_per_second, None);
    model.apply(event(json!({"event":"inference_done","request_id":9})));
    model.apply(event(json!({
        "event":"usage", "request_id":9, "output_tokens":20, "seconds":2.0,
        "first_output_ms":500, "load_secs":0.1, "prefill_tokens_per_second":350,
        "decode_tokens_per_second":25, "request_tokens_per_second":10
    })));
    let last = serde_json::to_value(model.last_inference).unwrap();
    assert_eq!(last["rateSource"], "native");
    assert_eq!(last["tokensPerSecond"], 25.0);
    assert_eq!(last["requestTokensPerSecond"], 10.0);
    assert_eq!(last["prefillTokensPerSecond"], 350.0);
    assert_eq!(last["cachedTokens"], 30);
    assert_eq!(last["firstOutputMs"], 500);
    assert_eq!(last["requestSecs"], 2.0);
    assert_eq!(last["loadSecs"], 0.1);
    model.apply(progress(Value::Null));
    assert!(model.last_inference.is_none());
}

#[test]
fn cloud_usage_and_cached_usage_populate_last_inference_for_cache_badge() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let (id, _) = requested(&mut model, prompt("hello", 0), 9);
    model.apply(event(json!({
        "event":"usage", "session_id":"s1", "request_id":9,
        "prompt_tokens":10000, "output_tokens":200, "seconds":4.0
    })));
    model.apply(event(json!({
        "event":"cached_usage", "session_id":"s1", "request_id":9,
        "read_tokens":8500, "write_tokens":0
    })));
    respond(&mut model, id, "send", json!({}));
    assert_eq!(model.turn_output_tokens, Some(200), "kept after the reply");
    let last = serde_json::to_value(model.last_inference).unwrap();
    assert_eq!(last["promptTokens"], 10000);
    assert_eq!(last["cachedTokens"], 8500);
    assert_eq!(last["outputTokens"], 200);
    assert_eq!(last["tokensPerSecond"], 50.0);
    assert_eq!(last["rateSource"], "request");
    requested(&mut model, prompt("next", 0), 10);
    assert_eq!(model.turn_output_tokens, None, "a new prompt starts over");
}

#[test]
fn a_turn_the_engine_started_reports_progress_and_settles_like_a_requested_one() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let usage = |request: Value| {
        event(
            json!({"event":"usage", "session_id":"s1", "request_id":request,
            "prompt_tokens":10, "output_tokens":20, "seconds":2.0}),
        )
    };
    // Idle maintenance has no request either, and must not look like a turn.
    model.apply(usage(Value::Null));
    assert!(model.last_inference.is_none());

    model.apply(event(
        json!({"event":"run_started","session_id":"s1","request_id":null,"run_id":"wake"}),
    ));
    assert!(model.conversation.turn_running());
    model.apply(usage(json!(41)));
    assert!(model.last_inference.is_none(), "another request's usage");
    assert_eq!(model.turn_output_tokens, None);
    model.apply(usage(Value::Null));
    assert_eq!(model.last_inference.unwrap().output_tokens, Some(20));
    // The total covers every model call of the request, and outlives a later attempt boundary.
    model.apply(usage(Value::Null));
    model.apply(event(
        json!({"event":"model_progress","session_id":"s1","request_id":null,"progress":null}),
    ));
    assert!(model.last_inference.is_none());
    assert_eq!(model.turn_output_tokens, Some(40));

    // Settings saved during the turn are applied once it ends.
    model.apply_pending = true;
    let follow = model.apply(event(json!({
        "event":"collaboration_turn","session_id":"s1","request_id":null,"outcome":"completed",
        "result":{"session_id":"s1","run_id":"wake","outcome":"completed","text":"done"}
    })));
    assert!(!model.conversation.turn_running());
    assert!(follow.iter().any(|c| matches!(c, Command::ApplySettings)));
    assert!(
        follow
            .iter()
            .any(|c| matches!(c, Command::ListSessions | Command::ListSessionsAfterTurn(_)))
    );
}

#[test]
fn a_remote_completion_does_not_settle_the_local_turn() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    requested(&mut model, prompt("hello", 0), 9);
    model.apply_pending = true;
    let follow = model.apply(event(json!({
        "event":"collaboration_turn","session_id":"s1","request_id":null,"outcome":"failed",
        "error":{"code":"refused","message":"no"}
    })));
    assert!(model.conversation.turn_running());
    assert!(follow.is_empty());
    assert!(model.apply_pending);
}

#[test]
fn saved_session_reads_queue_only_the_recent_preview_budget() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let (id, _) = requested(&mut model, Command::SessionMessages("old".into()), 3);
    let messages: Vec<_> = (0..100)
        .map(|i| json!({"role": "user", "content": format!("message {i}")}))
        .collect();
    respond(
        &mut model,
        id,
        "session_messages",
        json!({"session_id": "old", "messages": messages}),
    );
    assert_eq!(
        model.read_sessions,
        vec![("old".to_owned(), messages[20..].to_vec())]
    );
}

#[test]
fn saved_session_reads_are_kept_for_previews_and_refreshed_after_turns() {
    let mut model = Model::starting();
    let mut supported = ready("s1");
    supported.raw["methods"] = json!(["session_messages"]);
    model.apply(Update::Connected(Box::new(supported)));
    assert!(model.session_messages_supported);

    let (id, _) = requested(&mut model, Command::SessionMessages("old".into()), 3);
    let messages = json!([{"role": "user", "content": "hi"}]);
    respond(
        &mut model,
        id,
        "session_messages",
        json!({"session_id": "old", "messages": messages}),
    );
    assert_eq!(
        model.read_sessions,
        vec![("old".to_owned(), messages.as_array().unwrap().clone())]
    );

    // A failed read is silent: opening the session reports its own problems.
    let (id, _) = requested(&mut model, Command::SessionMessages("gone".into()), 4);
    model.apply(Update::Message(Message::Response {
        id,
        method: "session_messages".into(),
        result: Err(dial_client::RpcError {
            code: Some("not_found".into()),
            message: "no".into(),
        }),
    }));
    assert!(model.toast.is_none());

    let (id, _) = requested(&mut model, prompt("hello", 0), 5);
    let follow = respond(&mut model, id, "send", json!({}));
    assert!(
        follow.contains(&Command::SessionMessages("s1".into())),
        "{follow:?}"
    );

    // Older engines do not get the request.
    let mut old = Model::starting();
    old.apply(Update::Connected(Box::new(ready("s1"))));
    let (id, _) = requested(&mut old, prompt("hello", 0), 5);
    assert!(
        !respond(&mut old, id, "send", json!({}))
            .iter()
            .any(|c| matches!(c, Command::SessionMessages(_)))
    );
}

#[test]
fn a_prompt_with_images_shows_their_count() {
    let mut model = Model::starting();
    let mut ready = ready("s1");
    ready.raw["image_input"] = json!(true);
    model.apply(Update::Connected(Box::new(ready)));
    assert_eq!(model.ready_image_input, Some(true));
    requested(&mut model, prompt("what is this?", 2), 1);
    match model.conversation.entries() {
        [Entry::User(user)] => assert_eq!((user.text.as_str(), user.images), ("what is this?", 2)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_type_turn_shows_the_users_own_words_and_a_literal_marker_stays() {
    let briefing = "<type-context>\nBoard.\n</type-context>";
    for text in ["make it warmer", "[[type:notes]] is literal text"] {
        let mut model = Model::starting();
        model.apply(Update::Connected(Box::new(ready("s1"))));
        let command = Command::Send {
            text: text.into(),
            images: vec![],
            live: None,
            inline_images: vec![],
            media: Vec::new(),
            type_context: Some(crate::engine::TypeScope::Framed(
                crate::engine::TypeContext {
                    id: "inspiration".into(),
                    briefing: briefing.into(),
                },
            )),
            client_context: None,
            identity_context: None,
        };
        requested(&mut model, command, 1);
        match model.conversation.entries() {
            [Entry::User(user)] => assert_eq!(user.text, text),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn connecting_goes_live_and_asks_for_sessions() {
    let mut model = Model::starting();
    assert_eq!(model.connection(), &Connection::Starting);
    assert!(!model.can_send());
    let follow = model.apply(Update::Connected(Box::new(ready("s1"))));
    assert_eq!(
        follow,
        vec![
            Command::ListSessions,
            Command::State,
            Command::GetSettings,
            Command::CachedModels
        ]
    );
    assert!(
        matches!(model.connection(), Connection::Live { model, .. } if model == "claude-sonnet")
    );
    assert_eq!(model.conversation.session_id(), Some("s1"));
    assert!(model.can_send());
}

#[test]
fn session_listing_follows_the_engine_offset() {
    let mut model = Model::starting();
    let (id, _) = requested(&mut model, Command::ListSessions, 1);
    let follow = respond(
        &mut model,
        id,
        "list_sessions",
        json!({
            "sessions": [{"session_id": "s1"}], "next_offset": 1,
        }),
    );
    let page = follow
        .into_iter()
        .next()
        .expect("the next page must be requested");
    let (_, method, params) = page.request();
    assert_eq!(method, "list_sessions");
    assert_eq!(params["offset"], 1);
    let (page_id, _) = requested(&mut model, page, 2);
    assert!(
        respond(
            &mut model,
            page_id,
            "list_sessions",
            json!({
                "sessions": [{"session_id": "s1"}, {"session_id": "s2"}], "next_offset": null,
            })
        )
        .is_empty()
    );
    assert_eq!(
        model
            .sessions
            .iter()
            .map(|s| s.id.as_str())
            .collect::<Vec<_>>(),
        ["s1", "s2"]
    );
}

#[test]
fn modern_session_edits_and_turn_reuse_the_unchanged_tail() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("c"))));
    let row = |id: &str, activity: &str| json!({"session_id":id,"current":id=="c","last_conversation_activity":activity});
    let ids = |model: &Model| {
        model
            .sessions
            .iter()
            .map(|s| s.id.clone())
            .collect::<Vec<_>>()
    };
    let (id, _) = requested(&mut model, Command::ListSessions, 1);
    let mut pages = respond(
        &mut model,
        id,
        "list_sessions",
        json!({
            "sessions":[row("a","40"),row("b","30")],"offset":0,"next_offset":2,"total":4
        }),
    );
    let (id, _) = requested(&mut model, pages.remove(0), 2);
    respond(
        &mut model,
        id,
        "list_sessions",
        json!({
            "sessions":[row("c","20"),row("d","10")],"offset":2,"total":4
        }),
    );
    let (id, _) = requested(&mut model, Command::Rename("new".into()), 3);
    assert!(respond(&mut model, id, "rename", json!({"title":"New"})).is_empty());
    assert_eq!(model.sessions[2].title, "New");
    for (n, pinned, order) in [
        (4, true, ["c", "a", "b", "d"]),
        (5, false, ["a", "b", "c", "d"]),
    ] {
        let (id, _) = requested(
            &mut model,
            Command::PinSession {
                session_id: "c".into(),
                pinned,
            },
            n,
        );
        assert!(
            respond(
                &mut model,
                id,
                "pin_session",
                json!({"session_id":"c","pinned":pinned})
            )
            .is_empty()
        );
        assert_eq!(ids(&model), order);
    }
    let (id, _) = requested(&mut model, prompt("go", 0), 6);
    let mut follow = respond(&mut model, id, "send", json!({"session_id":"c"}));
    let (id, _) = requested(&mut model, follow.remove(0), 7);
    let first =
        json!({"sessions":[row("c","50"),row("a","40")],"offset":0,"next_offset":2,"total":4});
    assert!(respond(&mut model, id, "list_sessions", first.clone()).is_empty());
    assert_eq!(ids(&model), ["c", "a", "b", "d"]);
    assert_eq!(model.sessions[0].updated, "50");

    // A deletion outside the first page invalidates suffix reuse, even for an identical prefix.
    let (id, _) = requested(&mut model, prompt("again", 0), 8);
    let mut follow = respond(&mut model, id, "send", json!({"session_id":"c"}));
    let (id, _) = requested(&mut model, follow.remove(0), 9);
    let mut smaller = first;
    smaller["total"] = json!(3);
    let mut pages = respond(&mut model, id, "list_sessions", smaller);
    let (id, _) = requested(&mut model, pages.remove(0), 10);
    respond(
        &mut model,
        id,
        "list_sessions",
        json!({"sessions":[row("b","30")],"offset":2,"total":3}),
    );
    assert_eq!(ids(&model), ["c", "a", "b"]);
}

#[test]
fn legacy_sessions_still_refresh_on_pin() {
    let mut model = Model::starting();
    let (id, _) = requested(&mut model, Command::ListSessions, 1);
    respond(
        &mut model,
        id,
        "list_sessions",
        json!({"sessions":[{"session_id":"a","updated":"20"}],"offset":0,"total":1}),
    );
    let (id, _) = requested(
        &mut model,
        Command::PinSession {
            session_id: "a".into(),
            pinned: true,
        },
        2,
    );
    assert_eq!(
        respond(
            &mut model,
            id,
            "pin_session",
            json!({"session_id":"a","pinned":true})
        ),
        vec![Command::ListSessions]
    );
}

#[test]
fn sessions_held_elsewhere_are_marked_and_a_forced_copy_is_explained() {
    let mut model = Model::starting();
    let (id, _) = requested(&mut model, Command::ListSessions, 1);
    respond(
        &mut model,
        id,
        "list_sessions",
        json!({"sessions": [{"session_id": "s1", "open_elsewhere": true}, {"session_id": "s2"}]}),
    );
    assert_eq!(
        model
            .sessions
            .iter()
            .map(|s| s.open_elsewhere)
            .collect::<Vec<_>>(),
        [true, false]
    );
    let (id, _) = requested(&mut model, Command::Resume("s1".into()), 2);
    respond(
        &mut model,
        id,
        "resume",
        json!({"session_id": "s9", "forked_from": "s1"}),
    );
    assert!(
        model
            .toast
            .as_deref()
            .is_some_and(|t| t.contains("opened a copy"))
    );
}

#[test]
fn stale_session_pages_cannot_replace_a_newer_refresh() {
    let mut model = Model::starting();
    let (first, _) = requested(&mut model, Command::ListSessions, 1);
    let mut follow = respond(
        &mut model,
        first,
        "list_sessions",
        json!({
            "sessions": [{"session_id": "old-first"}], "next_offset": 1,
        }),
    );
    let (refresh, _) = requested(&mut model, Command::ListSessions, 2);
    let (stale, _) = requested(&mut model, follow.remove(0), 3);
    respond(
        &mut model,
        refresh,
        "list_sessions",
        json!({"sessions": [{"session_id": "fresh"}]}),
    );
    respond(
        &mut model,
        stale,
        "list_sessions",
        json!({"sessions": [{"session_id": "old-second"}]}),
    );
    assert_eq!(model.sessions.len(), 1);
    assert_eq!(model.sessions[0].id, "fresh");
}

#[test]
fn opening_a_session_does_not_reorder_the_list() {
    let mut model = Model::starting();
    let list = |model: &mut Model, n: u64, rows: Value| {
        let (id, _) = requested(model, Command::ListSessions, n);
        respond(model, id, "list_sessions", json!({"sessions": rows}));
        model
            .sessions
            .iter()
            .map(|s| s.id.clone())
            .collect::<Vec<_>>()
    };
    let row = |id: &str, messages: u64| json!({"session_id": id, "messages": messages});
    assert_eq!(
        list(
            &mut model,
            1,
            json!([row("a", 4), row("b", 2), row("c", 9)])
        ),
        ["a", "b", "c"]
    );
    // The engine moved `c` up only because it was opened: the order stays.
    assert_eq!(
        list(
            &mut model,
            2,
            json!([row("c", 9), row("a", 4), row("b", 2)])
        ),
        ["a", "b", "c"]
    );
    // A new session and one that gained messages take the engine's places.
    assert_eq!(
        list(
            &mut model,
            3,
            json!([row("new", 1), row("b", 3), row("c", 9), row("a", 4)])
        ),
        ["new", "b", "a", "c"]
    );
}

#[test]
fn sidebar_age_group_changes_on_new_messages_not_on_resume() {
    let row = |updated, messages, title| {
        SessionSummary::from_wire(&json!({
            "session_id":"past", "updated":updated, "messages":messages, "title":title,
        }))
        .unwrap()
    };
    let yesterday = [row("100", 2, "Before")];
    let opened = keep_session_order(&yesterday, vec![row("90000", 2, "Renamed")]);
    assert_eq!(
        opened[0].updated, "100",
        "resuming must not move a row into Today"
    );
    assert_eq!(opened[0].title, "Renamed");
    let worked = keep_session_order(&opened, vec![row("90001", 3, "Renamed")]);
    assert_eq!(worked[0].updated, "90001");
}

#[test]
fn engine_conversation_activity_is_authoritative_even_when_counts_match() {
    let mut model = Model::starting();
    let row = |id, activity| json!({"session_id":id,"messages":2,"updated":"999","last_conversation_activity":activity});
    for (n, rows) in [
        (1, json!([row("a", "200"), row("b", "100")])),
        (2, json!([row("b", "300"), row("a", "200")])),
    ] {
        let (id, _) = requested(&mut model, Command::ListSessions, n);
        respond(&mut model, id, "list_sessions", json!({"sessions":rows}));
    }
    assert_eq!(model.sessions[0].id, "b");
    assert_eq!(model.sessions[0].updated, "300");
}

#[test]
fn replay_keeps_a_persons_quoted_recovery_error_in_their_user_row() {
    let mut model = Model::starting();
    let quoted = "Your tool call was unreadable: my example";
    model.apply(event(json!({"event":"replay_message","message":{"role":"user","content":quoted,"dial_structured_text":true}})));
    assert!(matches!(model.conversation.entries(), [Entry::User(user)] if user.text == quoted));
}

#[test]
fn switching_sessions_waits_for_the_running_turn() {
    // The app opens a busy engine's other sessions in a second engine; should one still refuse,
    // the reason reads plainly.
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    requested(&mut model, prompt("review", 0), 1);
    let (id, _) = requested(&mut model, Command::Resume("s2".into()), 2);
    model.apply(Update::Message(Message::Response {
        id,
        method: "resume".into(),
        result: Err(dial_client::RpcError {
            code: Some("busy".into()),
            message: "agent busy; use steer, abort or approve".into(),
        }),
    }));
    assert_eq!(
        model.toast.as_deref(),
        Some("Could not open the session: Dial is still working; stop the turn first")
    );
    let (id, _) = requested(&mut model, Command::Resume("s2".into()), 3);
    model.apply(Update::Message(Message::Response {
        id,
        method: "resume".into(),
        result: Err(dial_client::RpcError {
            code: Some("busy".into()),
            message: "session is open for writing; use dial attach ID".into(),
        }),
    }));
    assert!(
        model
            .toast
            .as_deref()
            .unwrap()
            .contains("use dial attach ID")
    );
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|id| (*id).to_owned()).collect()
}

#[test]
fn deleting_other_sessions_asks_directly_and_refreshes_once() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    assert_eq!(
        model.delete_sessions(&ids(&["s2", "s3"])),
        Ok(vec![
            Command::DeleteSession("s2".into()),
            Command::DeleteSession("s3".into())
        ])
    );
    let (a, _) = requested(&mut model, Command::DeleteSession("s2".into()), 1);
    let (b, _) = requested(&mut model, Command::DeleteSession("s3".into()), 2);
    let first = respond(&mut model, a, "delete_session", json!({"session_id": "s2"}));
    assert_eq!(
        first,
        vec![],
        "the list refreshes after the last delete only"
    );
    let last = respond(&mut model, b, "delete_session", json!({"session_id": "s3"}));
    assert_eq!(last, vec![Command::ListSessions]);
}

#[test]
fn stale_history_cannot_restore_a_deleted_session() {
    let mut model = Model::starting();
    let (list, _) = requested(&mut model, Command::ListSessions, 1);
    let (del, _) = requested(&mut model, Command::DeleteSession("gone".into()), 2);
    respond(
        &mut model,
        del,
        "delete_session",
        json!({"session_id":"gone"}),
    );
    respond(
        &mut model,
        list,
        "list_sessions",
        json!({"sessions":[{"session_id":"gone"}]}),
    );
    assert!(model.sessions.is_empty());
}

#[test]
fn deleting_the_open_session_moves_off_it_first() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));

    let (turn, _) = requested(&mut model, prompt("review", 0), 1);
    assert!(model.delete_sessions(&ids(&["s1", "s2"])).is_err());
    // Other sessions can go while a turn runs.
    assert!(model.delete_sessions(&ids(&["s2"])).is_ok());
    respond(&mut model, turn, "send", json!({"outcome": "completed"}));

    assert_eq!(
        model.delete_sessions(&ids(&["s1", "s2"])),
        Ok(vec![
            Command::DeleteSession("s2".into()),
            Command::NewSession(crate::engine::NewSessionSetup {
                keep_from: Some("s1".into()),
                ..Default::default()
            })
        ])
    );
    let (id, _) = requested(&mut model, Command::NewSession(Default::default()), 2);
    let follow = respond(&mut model, id, "new_session", json!({"session_id": "s3"}));
    assert_eq!(
        follow,
        vec![
            Command::DeleteSession("s1".into()),
            Command::ListSessions,
            Command::State
        ]
    );

    // A failed delete says so.
    let (id, _) = requested(&mut model, Command::DeleteSession("s1".into()), 3);
    model.apply(Update::Message(Message::Response {
        id,
        method: "delete_session".into(),
        result: Err(dial_client::RpcError {
            code: Some("busy".into()),
            message: "session is open elsewhere".into(),
        }),
    }));
    assert_eq!(
        model.toast.as_deref(),
        Some("Could not delete the session: session is open elsewhere")
    );
}

#[test]
fn legacy_rename_only_targets_the_open_idle_chat() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));

    // The open session is renamed directly, with its whitespace tidied.
    assert_eq!(
        model.rename_session("s1", "  Rate   limits \n"),
        Ok(vec![Command::Rename("Rate limits".into())])
    );
    assert!(model.rename_session("s1", "   ").is_err());

    assert!(model.rename_session("s2", "Billing").is_err());
    let (id, _) = requested(&mut model, Command::Rename("Billing".into()), 3);
    assert_eq!(
        respond(&mut model, id, "rename", json!({"title": "Billing"})),
        vec![Command::ListSessions]
    );

    // Not while a turn runs here.
    requested(&mut model, prompt("go", 0), 4);
    assert!(model.rename_session("s1", "Other").is_err());
}

#[test]
fn renaming_to_the_existing_title_does_not_open_or_rename_a_session() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let (id, _) = requested(&mut model, Command::ListSessions, 1);
    respond(
        &mut model,
        id,
        "list_sessions",
        json!({"sessions": [{"session_id": "s1", "title": "Billing"}, {"session_id": "s2", "title": "Rate limits"}]}),
    );
    assert_eq!(model.rename_session("s1", " Billing "), Ok(vec![]));
    assert_eq!(model.rename_session("s2", "Rate   limits"), Ok(vec![]));
    assert!(model.toast.is_none());
}

#[test]
fn undo_needs_an_idle_turn_and_reloads_the_conversation() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    assert!(model.undo().is_err(), "nothing to undo yet");

    let (turn, _) = requested(&mut model, prompt("edit it", 0), 1);
    assert!(model.undo().is_err(), "not mid-turn");
    respond(&mut model, turn, "send", json!({"outcome": "completed"}));
    assert_eq!(model.undo(), Ok(Command::Undo));

    let (id, _) = requested(&mut model, Command::Undo, 2);
    let follow = respond(
        &mut model,
        id,
        "undo",
        json!({"turns": 1, "files": {"restored": ["a.rs", "b.rs"], "removed": [], "unrestorable": []}}),
    );
    assert_eq!(follow, vec![Command::Recover, Command::ListSessions]);
    assert_eq!(
        model.toast.as_deref(),
        Some("Undid the last turn and restored 2 files")
    );
}

#[test]
fn model_creation_dates_survive_the_desktop_bridge() {
    let mut wire = json!({"provider": "acme", "model_id": "m", "created_at": 1_767_225_600});
    let row = ModelOption::from_wire(&wire).unwrap();
    assert_eq!(
        serde_json::to_value(row).unwrap()["createdAt"],
        json!(1_767_225_600)
    );
    wire.as_object_mut().unwrap().remove("created_at");
    let row = ModelOption::from_wire(&wire).unwrap();
    assert!(
        serde_json::to_value(row)
            .unwrap()
            .get("createdAt")
            .is_none()
    );
}

#[test]
fn context_meter_prefers_the_effective_window_with_a_catalog_fallback() {
    let mut model = Model::starting();
    let mut wire = json!({"provider":"mlx", "model_id":"m", "context_window":65536});
    model.models = vec![ModelOption::from_wire(&wire).unwrap()].into();
    for (reported, expected) in [(json!(8192), 8192), (Value::Null, 65536)] {
        wire["context_window"] = reported;
        model.current_model = CurrentModel::from_wire(&wire);
        assert_eq!(model.context_window(), Some(expected));
    }
}

#[test]
fn context_usage_is_kept_until_the_session_changes() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    model.apply(event(
        json!({"event": "context_usage", "tokens": 1234, "estimated": true, "seq": 2}),
    ));
    assert_eq!(
        model.context,
        Some(ContextUsage {
            tokens: 1234,
            estimated: true
        })
    );
    model.apply(event(
        json!({"event": "active_session", "session_id": "s2", "seq": 3}),
    ));
    assert_eq!(model.context, None);
}

#[test]
fn export_says_where_the_file_went() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let (id, _) = requested(
        &mut model,
        Command::Export {
            session_id: "s1".into(),
            path: "notes/s1.md".into(),
        },
        1,
    );
    respond(
        &mut model,
        id,
        "export",
        json!({"path": "notes/s1.md", "format": "markdown"}),
    );
    assert_eq!(model.toast.as_deref(), Some("Exported to notes/s1.md"));
}

#[test]
fn settings_load_and_saved_changes_apply_when_idle() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));

    let (id, _) = requested(&mut model, Command::SettingsSchema, 1);
    respond(
        &mut model,
        id,
        "settings_schema",
        json!({"settings": [{"path": "ui.theme"}]}),
    );
    assert_eq!(model.settings_schema.as_ref().map(Vec::len), Some(1));
    assert!(
        model.settings_view.is_none(),
        "a reference alone does not constitute a page"
    );

    let (id, _) = requested(&mut model, Command::GetSettings, 2);
    respond(
        &mut model,
        id,
        "get_settings",
        json!({"settings": [
            {"key": "ui.theme", "value": "dark", "redacted": false, "scope": "project"},
            {"key": "ui.motion", "value": false, "redacted": false, "scope": "global"},
            {"key": "ui.zoom", "value": 1, "redacted": false, "scope": "elsewhere"},
            {"key": "keys.openai", "value": "***", "redacted": true}
        ]}),
    );
    let saved = model.settings.as_ref().unwrap();
    assert_eq!(saved["ui.theme"].value, json!("dark"));
    assert!(saved["keys.openai"].redacted);
    // The layer that sets each value; older engines (and unknown names) report none.
    assert_eq!(saved["ui.theme"].scope.as_deref(), Some("project"));
    assert_eq!(saved["ui.motion"].scope.as_deref(), Some("global"));
    assert_eq!(saved["ui.zoom"].scope, None);
    assert_eq!(saved["keys.openai"].scope, None);
    assert!(model.settings_view.is_some());
}

#[test]
fn saved_settings_projection_ignores_older_and_malformed_reads() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let (schema, _) = requested(&mut model, Command::SettingsSchema, 1);
    respond(
        &mut model,
        schema,
        "settings_schema",
        json!({"settings":[{"path":"ui.theme"}]}),
    );
    let (older, _) = requested(&mut model, Command::GetSettings, 2);
    let (newer, _) = requested(&mut model, Command::GetSettings, 3);
    let (malformed, _) = requested(&mut model, Command::GetSettings, 4);
    respond(
        &mut model,
        newer,
        "get_settings",
        json!({"settings":[{"key":"ui.theme","value":"dark"}]}),
    );
    respond(
        &mut model,
        older,
        "get_settings",
        json!({"settings":[{"key":"ui.theme","value":"light"}]}),
    );
    respond(
        &mut model,
        malformed,
        "get_settings",
        json!({"settings":[{"key":"ui.theme"}]}),
    );
    assert_eq!(model.settings_view.as_ref().unwrap().saved_revision, 3);
    assert_eq!(model.settings.as_ref().unwrap()["ui.theme"].value, "dark");
}

#[test]
fn a_sent_prompt_runs_until_its_own_response_and_then_refreshes_sessions() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let (turn, _) = requested(&mut model, prompt("fix the bug", 0), 1);
    assert!(model.conversation.turn_running());
    assert!(!model.can_send());
    assert_eq!(model.title(), "fix the bug");

    model.apply(event(json!({"event": "text", "seq": 2, "delta": "Done."})));
    let follow = respond(&mut model, turn, "send", json!({"outcome": "completed"}));
    assert!(!model.conversation.turn_running());
    assert_eq!(follow, vec![Command::ListSessions]);
}

#[test]
fn approval_reply_updates_the_mode_without_ending_the_turn() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    requested(&mut model, prompt("keep working", 0), 1);
    let (request, _) = requested(&mut model, Command::SetApproval("readonly".into()), 2);
    let follow = respond(
        &mut model,
        request,
        "set_approval",
        json!({"approval": "readonly"}),
    );
    assert_eq!(model.approval.as_deref(), Some("readonly"));
    assert!(model.conversation.turn_running());
    assert!(follow.is_empty());
}

#[test]
fn state_and_models_load_the_model_controls() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let (state, _) = requested(&mut model, Command::State, 1);
    respond(
        &mut model,
        state,
        "state",
        json!({
            "approval": "ask",
            "current_model": {
                "provider": "anthropic",
                "model_id": "claude-opus",
                "thinking": {"level": null, "default_level": "high", "levels": ["low", "high"], "settable": true}
            }
        }),
    );
    let current = model.current_model.clone().unwrap();
    assert_eq!(current.model_id, "claude-opus");
    assert_eq!(current.thinking, None);
    assert_eq!(current.default_thinking.as_deref(), Some("high"));
    assert_eq!(current.levels, ["low", "high"]);
    assert!(current.thinking_settable);
    assert_eq!(model.approval.as_deref(), Some("ask"));

    let (models, _) = requested(&mut model, Command::DiscoverModels, 2);
    respond(
        &mut model,
        models,
        "list_models",
        json!({"models": [
            {"provider": "anthropic", "model_id": "claude-opus", "label": "Claude Opus", "sources": ["main"], "reasoning": true, "context_window": 1000000,
                "role_readiness": {"chat": {"state": "ready", "evidence": "probe", "capabilities": {"tools": true}}, "decision": {"state": "unverified"}}},
            {"provider": "mlx", "model_id": "/models/test", "sources": ["local", "favorite"]},
            {"provider": "openai", "model_id": "gpt", "sources": ["catalog"]},
            {"provider": "", "model_id": "broken"}
        ]}),
    );
    assert_eq!(model.models.len(), 3);
    assert_eq!(model.models[0].label, "Claude Opus");
    let wire = serde_json::to_value(&model.models[0]).unwrap();
    assert_eq!(
        wire["roleReadiness"]["chat"]["capabilities"],
        json!({"tools": true})
    );
    assert_eq!(wire["roleReadiness"]["decision"]["state"], "unverified");
    assert!(
        serde_json::to_value(&model.models[1])
            .unwrap()
            .get("roleReadiness")
            .is_none()
    );
    assert!(model.models[0].configured);
    assert!(!model.models[0].local);
    assert!(model.models[1].local && model.models[1].configured);
    assert_eq!(model.models[2].label, "gpt");
    assert!(!model.models[2].configured && !model.models[2].local);
}

#[test]
fn startup_displays_saved_models_before_refreshing_in_the_background() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    assert_eq!(Command::CachedModels.request().2, json!({}));
    let (id, _) = requested(&mut model, Command::CachedModels, 1);
    let follow = respond(
        &mut model,
        id,
        "list_models",
        json!({"models": [{"provider":"ollama", "model_id":"saved"}]}),
    );
    assert_eq!(model.models[0].model_id, "saved");
    assert_eq!(follow, vec![Command::DiscoverModels]);
    assert!(model.refresh_models(Instant::now()).is_none());
    let (id, _) = requested(&mut model, Command::DiscoverModels, 2);
    respond(
        &mut model,
        id,
        "list_models",
        json!({"models": [{"provider":"ollama", "model_id":"fresh"}]}),
    );
    assert_eq!(model.models[0].model_id, "fresh");
    assert!(!model.discovering);
}

#[test]
fn discovering_models_asks_for_a_refresh_and_replaces_the_list() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    assert_eq!(
        Command::DiscoverModels.request().1,
        "list_models",
        "discovery uses the same RPC as the offline listing"
    );
    assert_eq!(
        Command::DiscoverModels.request().2,
        json!({"refresh": true})
    );
    let (id, _) = requested(&mut model, Command::DiscoverModels, 1);
    respond(
        &mut model,
        id,
        "list_models",
        json!({"models": [
            {"provider": "chatgpt", "model_id": "gpt-a", "sources": ["listing"]},
            {"provider": "chatgpt", "model_id": "gpt-b", "sources": ["listing"]}
        ], "checked": {"providers": 1}}),
    );
    assert_eq!(model.models.len(), 2);
    assert!(model.models.iter().all(|m| m.listed && !m.catalog_only));
}

#[test]
fn automatic_scans_are_live_only_and_coalesced_until_the_next_interval() {
    let mut model = Model::starting();
    let interval = Duration::from_secs(60);
    assert!(model.discover_if_due(Instant::now(), interval).is_none());
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let first = model.last_discovery.unwrap();
    assert!(
        model
            .discover_if_due(first + interval, Duration::ZERO)
            .is_none()
    );
    let (id, _) = requested(&mut model, Command::DiscoverModels, 1);
    respond(&mut model, id, "list_models", json!({"models": []}));
    assert!(model.discover_if_due(first, interval).is_none());
    assert_eq!(
        model.discover_if_due(first + interval, interval),
        Some(Command::DiscoverModels)
    );
}

#[test]
fn automatic_model_refresh_defers_on_read_saturation_without_a_toast() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let (id, _) = requested(&mut model, Command::DiscoverModels, 1);
    respond(
        &mut model,
        id,
        "list_models",
        json!({"models": [
            {"provider": "openai", "model_id": "existing"}
        ]}),
    );
    let (id, _) = requested(&mut model, Command::DiscoverModels, 2);
    model.apply(Update::Message(Message::Response {
        id,
        method: "list_models".into(),
        result: Err(dial_client::RpcError {
            code: Some("busy".into()),
            message: "4 reads are already running; retry when one finishes".into(),
        }),
    }));
    assert_eq!(model.toast, None);
    assert!(!model.discovering);
    assert_eq!(model.models[0].model_id, "existing");
    let retry_at = model.discovery_retry_at.unwrap();
    let interval = Duration::from_secs(300);
    assert_eq!(
        model.discover_if_due(retry_at - Duration::from_millis(1), interval),
        None
    );
    assert_eq!(
        model.discover_if_due(retry_at, interval),
        Some(Command::DiscoverModels)
    );
}

#[test]
fn explicit_refresh_and_unrelated_discovery_errors_still_report_failures() {
    for (manual, code, message) in [
        (
            true,
            "busy",
            "4 reads are already running; retry when one finishes",
        ),
        (false, "busy", "the control connection is closing"),
    ] {
        let mut model = Model::starting();
        model.apply(Update::Connected(Box::new(ready("s1"))));
        let (id, _) = requested(&mut model, Command::DiscoverModels, 1);
        respond(&mut model, id, "list_models", json!({"models": []}));
        let now = model.last_discovery.unwrap();
        let scan = if manual {
            model.refresh_models(now)
        } else {
            model.discover_if_due(now, Duration::ZERO)
        };
        let (id, _) = requested(&mut model, scan.unwrap(), 2);
        model.apply(Update::Message(Message::Response {
            id,
            method: "list_models".into(),
            result: Err(dial_client::RpcError {
                code: Some(code.into()),
                message: message.into(),
            }),
        }));
        assert_eq!(
            model.toast,
            Some(format!("Could not load models: {message}"))
        );
        assert!(!model.discovering);
        assert_eq!(model.discovery_retry_at, None);
    }
}

#[test]
fn switching_model_rereads_state_and_failures_toast() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let switch = Command::SetModel {
        session_id: "s1".into(),
        provider: "openai".into(),
        model_id: "gpt".into(),
        inventory: true,
    };
    assert_eq!(
        switch.request().2,
        json!({"session_id": "s1", "provider": "openai", "model_id": "gpt", "inventory": true})
    );
    let (id, _) = requested(&mut model, switch, 1);
    let follow = respond(&mut model, id, "set_model", json!({"model": "gpt"}));
    assert_eq!(follow, vec![Command::State]);

    let (id, _) = requested(
        &mut model,
        Command::SetThinking {
            session_id: "s1".into(),
            level: "max".into(),
        },
        2,
    );
    model.apply(Update::Message(Message::Response {
        id,
        method: "set_thinking".into(),
        result: Err(dial_client::RpcError {
            code: None,
            message: "unknown reasoning level".into(),
        }),
    }));
    assert_eq!(
        model.toast.as_deref(),
        Some("Could not set the reasoning level: unknown reasoning level")
    );

    let (id, _) = requested(&mut model, Command::Resume("s2".into()), 3);
    let follow = respond(&mut model, id, "resume", json!({}));
    assert_eq!(
        follow,
        vec![Command::Recover, Command::ListSessions, Command::State]
    );
}

#[test]
fn resumed_history_is_loading_until_recovery_finishes() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let loading = |m: &Model| {
        let view = crate::view::Snapshot::new(m, None, 0);
        serde_json::to_value(view).unwrap()["historyLoading"] == true
    };
    assert!(!loading(&model));
    let (id, _) = requested(&mut model, Command::Resume("s2".into()), 1);
    respond(&mut model, id, "resume", json!({"session_id":"s2"}));
    assert!(
        loading(&model),
        "an opened session is not empty before recovery arrives"
    );
    let (id, _) = requested(&mut model, Command::Recover, 2);
    assert!(loading(&model));
    respond(
        &mut model,
        id,
        "recovery_snapshot",
        json!({"session_id":"s2", "seq":2, "messages":[], "busy":false, "pending_approvals":[], "question":null, "todo":[]}),
    );
    assert!(!loading(&model));
}

#[test]
fn opened_and_forked_sessions_load_their_history() {
    // `dial rpc` replays nothing on a switch; the transcript comes from `recovery_snapshot`.
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let (id, _) = requested(&mut model, Command::ForkSession("s1".into()), 1);
    let follow = respond(&mut model, id, "fork_session", json!({"session_id": "s3"}));
    assert_eq!(
        follow,
        vec![Command::Recover, Command::ListSessions, Command::State]
    );

    // A fresh session has no history to load.
    let (id, _) = requested(&mut model, Command::NewSession(Default::default()), 2);
    let follow = respond(&mut model, id, "new_session", json!({}));
    assert_eq!(follow, vec![Command::ListSessions, Command::State]);
}

#[test]
fn steering_retrying_and_compacting_follow_the_turn() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    assert!(model.retry().is_err(), "no prompt yet");
    assert!(model.compact(None, None).is_err(), "nothing to compact");
    assert!(model.steer("more", None).is_err(), "no turn to steer");

    // Guidance goes to the running turn only.
    let (turn, _) = requested(&mut model, prompt("refactor", 0), 1);
    assert_eq!(
        model.steer("  keep the API  ", None),
        Ok(Command::Steer {
            text: "keep the API".into(),
            scope: None
        })
    );
    assert!(model.steer("   ", None).is_err());
    assert!(
        model.retry().is_err() && model.compact(None, None).is_err(),
        "not mid-turn"
    );
    let rows = model.conversation.entries().len();
    let note = model.steer("also check tests", None).unwrap();
    let (accepted, _) = requested(&mut model, note, 4);
    respond(&mut model, accepted, "steer", json!({"queued": true}));
    assert!(
        matches!(model.conversation.entries().last(), Some(Entry::Notice(note))
        if note.kind.as_deref() == Some("steer") && note.message == "also check tests")
    );
    assert!(model.conversation.turn_running());
    let note = model.steer("keep the API", None).unwrap();
    let (id, _) = requested(&mut model, note, 2);
    model.apply(Update::Message(Message::Response {
        id,
        method: "steer".into(),
        result: Err(dial_client::RpcError {
            code: Some("not_pending".into()),
            message: "no active turn".into(),
        }),
    }));
    assert_eq!(
        model.toast.take().as_deref(),
        Some("Dial finished before your note arrived; send it as a new prompt")
    );
    assert_eq!(
        model.conversation.entries().len(),
        rows + 1,
        "only accepted guidance is shown"
    );
    respond(&mut model, turn, "send", json!({"outcome": "aborted"}));

    // A retry runs as a turn until its own reply arrives.
    assert_eq!(
        model.retry(),
        Ok(Command::Retry {
            client_context: None,
            identity_context: None
        })
    );
    let (retry, _) = requested(
        &mut model,
        Command::Retry {
            client_context: None,
            identity_context: None,
        },
        3,
    );
    assert!(model.conversation.turn_running());
    respond(&mut model, retry, "retry", json!({"outcome": "completed"}));
    assert!(!model.conversation.turn_running());

    // Compaction reloads the rewritten history.
    let compact = Command::Compact {
        method: None,
        instructions: None,
    };
    assert_eq!(model.compact(None, None), Ok(compact.clone()));
    let (id, _) = requested(&mut model, compact, 4);
    assert_eq!(
        respond(&mut model, id, "compact", json!({})),
        vec![Command::Recover, Command::ListSessions]
    );
}

#[test]
fn session_pages_parse_with_fallback_titles() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let (id, _) = requested(&mut model, Command::ListSessions, 1);
    respond(
        &mut model,
        id,
        "list_sessions",
        json!({"sessions": [
            {"session_id": "s1", "title": "Refactor parser", "updated": "2026-11-18T10:00:00Z", "messages": 12, "current": true},
            {"session_id": "s2", "title": null, "first_message": "add tests\nfor x", "updated": 1700000000, "pinned": true},
            {"title": "no id is dropped"}
        ], "offset": 0, "total": 3}),
    );
    assert_eq!(model.sessions.len(), 2);
    assert_eq!(model.sessions[0].title, "Refactor parser");
    assert!(model.sessions[0].current);
    assert_eq!(model.sessions[1].title, "add tests");
    assert_eq!(model.sessions[1].updated, "1700000000");
    assert!(model.sessions[1].pinned);
    assert_eq!(model.title(), "Refactor parser");
}

#[test]
fn approval_scope_follows_the_pending_request_across_live_events_and_recovery() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let mut frame = json!({"event":"approval", "approval_id":"a1", "tool":"bash", "summary":"git push", "seq":2,
        "approval_preview":{"session":null,"project":null,"unavailableReason":"One-time only"},
        "operation":{"state":"waiting","reason":"approval_required","available_actions":["approve_once","deny","cancel"]}});
    model.apply(event(frame.clone()));
    assert_eq!(
        model.approval_previews["a1"].unavailable_reason.as_deref(),
        Some("One-time only")
    );
    assert_eq!(model.approval_previews["a1"].undo, None, "older engine");
    assert_eq!(
        model.approval_operations["a1"].state,
        dial_core::runtime::operation::OperationState::Waiting
    );
    assert_eq!(
        model.approval_operations["a1"].reason,
        Some(dial_core::runtime::operation::WaitingReason::ApprovalRequired)
    );
    model.apply(event(
        json!({"event":"approval_resolved", "approval_id":"a1", "seq":3}),
    ));
    assert!(model.approval_previews.is_empty());
    assert!(model.approval_operations.is_empty());

    frame["approval_id"] = json!("a2");
    frame["summary"] = json!("cargo test");
    frame["approval_preview"] = json!({"session":"Session scope", "project":"Project scope", "unavailableReason":null, "undo":"Checkpointed"});
    let (id, _) = requested(&mut model, Command::Recover, 7);
    respond(
        &mut model,
        id,
        "recovery_snapshot",
        json!({
            "session_id":"s1", "seq":4, "messages":[], "busy":true,
            "pending_approvals":[frame], "question":null, "todo":[]
        }),
    );
    assert_eq!(
        model.approval_previews["a2"].project.as_deref(),
        Some("Project scope")
    );
    assert_eq!(
        model.approval_previews["a2"].undo.as_deref(),
        Some("Checkpointed")
    );
    assert_eq!(
        model.approval_operations["a2"].available_actions,
        vec![
            dial_core::runtime::operation::OperationAction::ApproveOnce,
            dial_core::runtime::operation::OperationAction::Deny,
            dial_core::runtime::operation::OperationAction::Cancel,
        ]
    );
    model.apply(event(json!({
        "event": "question",
        "seq": 5,
        "request": {"question_id": "q1", "questions": [{"id": "a", "question": "Proceed?"}]},
        "operation": {"state": "waiting", "reason": "user_input_required", "available_actions": ["reply", "cancel"]}
    })));
    assert_eq!(
        model.question_operation.as_ref().and_then(|op| op.reason),
        Some(dial_core::runtime::operation::WaitingReason::UserInputRequired)
    );
    model.apply(event(
        json!({"event": "question_closed", "question_id": "q1", "seq": 6}),
    ));
    assert_eq!(model.question_operation, None);
    assert_eq!(
        model.conversation.pending_approvals()[0]
            .request
            .approval_id,
        "a2"
    );
}

#[test]
fn refused_requests_become_toasts_not_rows() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let (id, _) = requested(
        &mut model,
        Command::Approve {
            approval_id: "a1".into(),
            decision: Decision::Allow,
        },
        4,
    );
    model.apply(Update::Message(Message::Response {
        id,
        method: "approve".into(),
        result: Err(dial_client::RpcError {
            code: Some("not_pending".into()),
            message: "already answered".into(),
        }),
    }));
    assert_eq!(
        model.toast.as_deref(),
        Some("Approval not applied: not_pending: already answered")
    );
    assert!(model.conversation.entries().is_empty());

    model.apply(Update::RequestFailed {
        command: Command::NewSession(Default::default()),
        error: "queue full".into(),
    });
    assert_eq!(
        model.toast.as_deref(),
        Some("Could not start a session: queue full")
    );
}

#[test]
fn question_answers_use_the_current_question_and_preserve_input() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let answers = [Answer {
        id: "a".into(),
        selected: vec!["origin".into()],
        custom: Some("  ".into()),
        ..Default::default()
    }];
    assert!(
        model
            .answer_question("q1", Reply::Answers, &answers)
            .is_err()
    );
    model.apply(event(json!({"event": "question", "seq": 2, "request": {
        "question_id": "q1", "generation": 1, "session_id": "s1",
        "questions": [{"id": "a", "question": "Remote?", "options": [{"label": "origin"}]}]
    }})));

    assert!(
        model
            .answer_question("stale", Reply::Answers, &answers)
            .is_err()
    );
    assert_eq!(
        model
            .answer_question("q1", Reply::Answers, &[])
            .unwrap_err(),
        "Answer every question (missing `a`)"
    );
    let Command::AnswerQuestion { kind, results, .. } = model
        .answer_question("q1", Reply::Answers, &answers)
        .unwrap()
    else {
        panic!("an answer");
    };
    assert_eq!(kind, "answers");
    // Blank free text is not sent.
    assert_eq!(results, [json!({"id": "a", "selectedOptions": ["origin"]})]);
    // Attached images go by path with the answer's free text.
    let pictured = [Answer {
        images: vec!["/tmp/a.png".into()],
        ..answers[0].clone()
    }];
    let Command::AnswerQuestion { results, .. } = model
        .answer_question("q1", Reply::Answers, &pictured)
        .unwrap()
    else {
        panic!("an answer");
    };
    assert_eq!(
        results,
        [json!({"id": "a", "selectedOptions": ["origin"], "customInputImages": ["/tmp/a.png"]})]
    );
    let Command::AnswerQuestion { kind, results, .. } =
        model.answer_question("q1", Reply::Cancel, &[]).unwrap()
    else {
        panic!("a cancel");
    };
    assert_eq!(
        (kind.as_str(), results.len()),
        ("cancel", 0),
        "an engine without skip"
    );
    model.question_skip_supported = true;
    let Command::AnswerQuestion { kind, results, .. } =
        model.answer_question("q1", Reply::Cancel, &[]).unwrap()
    else {
        panic!("a skip");
    };
    assert_eq!((kind.as_str(), results.len()), ("skip", 0));
    let mut current = ready("s1");
    current.raw["question_input"] = json!({"skip": true});
    let mut connected = Model::starting();
    connected.apply(Update::Connected(Box::new(current)));
    assert!(connected.question_skip_supported);

    model.apply(event(
        json!({"event": "question_closed", "seq": 3, "question_id": "q1", "outcome": "answered"}),
    ));
    assert!(model.conversation.question().is_none());
    assert!(model.answer_question("q1", Reply::Cancel, &[]).is_err());
}

#[test]
fn received_mail_preserves_provenance_through_replay_recovery_and_session_switch() {
    use crate::view::{EntryViews, Snapshot, Workspace};
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let w = Workspace::new("/project", None);
    let mut views = EntryViews::default();
    let mut rows = |model: &Model| {
        serde_json::to_value(Snapshot::reusing(model, Some(&w), 0, &mut views).entries).unwrap()
    };
    let text = "[Message from reviewer]\n<script>untrusted</script>\nlast line";
    let child = json!({"role":"user", "content":text, "dial_child_coordination":true});
    let prompt = json!({"role":"user", "content":text});
    let result = json!({"role":"user", "content":text, "dial_worker_result":"task-1"});
    for message in [&child, &prompt, &result] {
        model.apply(event(json!({"event":"replay_message", "message":message})));
    }
    let journal =
        |sender: &str| json!({"kind":"received", "source":"journal", "sender":sender, "text":text});
    let user = json!({"kind":"user", "text":text, "images":0});
    assert_eq!(
        rows(&model),
        json!([journal("reviewer"), user, journal("task-1")])
    );

    // Identical client entries at the same indices, but opposite provenance: cached rows
    // may not retain either a worker label or prompt actions after a recovery.
    let (id, _) = requested(&mut model, Command::Recover, 8);
    respond(
        &mut model,
        id,
        "recovery_snapshot",
        json!({"session_id":"s1", "seq":10,
        "messages":[prompt,result,child], "busy":false, "pending_approvals":[], "question":null,"todo":[]}),
    );
    assert_eq!(
        rows(&model),
        json!([user, journal("task-1"), journal("reviewer")])
    );
    model.apply(event(json!({"event":"active_session", "session_id":"s2"})));
    model.apply(event(json!({"event":"replay_message", "message":prompt})));
    assert_eq!(rows(&model), json!([user]));
    model.apply(event(
        json!({"event":"notice", "message":"Project peer older-label sent a coordination message.",
        "received_message":{"from":"session-42", "text":text}}),
    ));
    assert_eq!(
        rows(&model)[1],
        json!({"kind":"received", "source":"live", "sender":"session-42", "text":text})
    );
}

#[test]
fn lost_events_trigger_one_recovery_once_idle() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    // ready seq is 1; seq 5 is a gap.
    let follow = model.apply(event(json!({"event": "notice", "seq": 5, "message": "hi"})));
    assert_eq!(follow, vec![Command::Recover]);
    let (id, follow) = requested(&mut model, Command::Recover, 9);
    assert!(follow.is_empty(), "no second recovery while one is pending");
    respond(
        &mut model,
        id,
        "recovery_snapshot",
        json!({"session_id": "s1", "seq": 5, "messages": [{"role": "user", "content": "hello"}],
               "busy": false, "pending_approvals": [], "question": null, "todo": []}),
    );
    assert!(!model.conversation.needs_reload());
    assert_eq!(model.conversation.entries().len(), 1);
    assert!(model.toast.is_none());
}

#[test]
fn host_tool_events_count_toward_the_conversation_sequence_without_adding_rows() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    assert!(
        model
            .apply(event(json!({"event": "host_tool_call", "seq": 2,
        "session_id": "s1", "call_id": "c1", "tool": "identity_manage"})))
            .is_empty()
    );
    assert!(model.conversation.entries().is_empty());
    assert!(
        model
            .apply(event(json!({"event": "todo", "seq": 3, "tasks": []})))
            .is_empty()
    );
    assert!(!model.conversation.needs_reload());
    assert_eq!(
        model.apply(event(json!({"event": "todo", "seq": 5, "tasks": []}))),
        vec![Command::Recover]
    );
}

#[test]
fn terminal_recovery_error_does_not_requeue_the_same_gap() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    assert_eq!(
        model.apply(event(json!({"event":"todo", "seq":3, "tasks":[]}))),
        vec![Command::Recover]
    );
    let (id, _) = requested(&mut model, Command::Recover, 10);
    let follow = model.apply(Update::Message(Message::Response {
        id,
        method: "recovery_snapshot".into(),
        result: Err(dial_client::RpcError {
            code: Some("busy".into()),
            message: "Another writer owns the journal".into(),
        }),
    }));
    assert!(follow.is_empty());
    assert!(model.conversation.needs_reload());
    assert!(!model.recovering);
    assert_eq!(
        model.toast.as_deref(),
        Some("Could not reload the session: Another writer owns the journal")
    );
    assert!(
        model
            .apply(event(json!({"event":"todo", "seq":4, "tasks":[]})))
            .is_empty()
    );
    assert_eq!(model.reload().unwrap(), Command::Recover);
}

#[test]
fn explicit_reload_can_wait_for_a_running_turn() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let (turn, _) = requested(&mut model, prompt("go", 0), 10);
    assert!(model.conversation.turn_running());
    assert_eq!(model.reload().unwrap(), Command::Recover);
    requested(&mut model, Command::Recover, 11);
    assert!(model.conversation.turn_running());
    assert!(
        !model.history_loading(),
        "keep the live turn controls available"
    );
    respond(&mut model, turn, "send", json!({}));
    assert!(
        model.history_loading(),
        "the turn settled but recovery is still pending"
    );
    assert!(model.reload().is_err());
}

#[test]
fn disconnect_ends_the_connection_and_marks_unknown_outcomes() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let (id, _) = requested(&mut model, prompt("go", 0), 1);
    model.apply(Update::Message(Message::Disconnected {
        outstanding: vec![Outstanding {
            id,
            method: "send".into(),
            effect: dial_client::Effect::MayHaveApplied,
        }],
    }));
    assert_eq!(model.connection(), &Connection::Ended);
    assert!(!model.can_send());
    assert!(matches!(
        model.conversation.entries().last(),
        Some(Entry::Error(_))
    ));
}

#[test]
fn changed_paths_and_tool_stats_summarize_tool_rows() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    for (seq, body) in [
        json!({"event": "tool_call", "call_id": "c1", "name": "edit", "summary": "src/a.rs"}),
        json!({"event": "tool_result", "call_id": "c1", "text": "ok", "is_error": false, "changed_paths": ["/w/src/a.rs"]}),
        json!({"event": "tool_call", "call_id": "c2", "name": "edit", "summary": "src/a.rs"}),
        json!({"event": "tool_result", "call_id": "c2", "text": "bad", "is_error": true, "changed_paths": ["/w/src/a.rs", "/w/src/b.rs"]}),
        json!({"event": "tool_call", "call_id": "c3", "name": "bash", "summary": "cargo test"}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut body = body;
        body["seq"] = json!(seq as u64 + 2);
        model.apply(event(body));
    }
    assert_eq!(
        model.changed_paths(),
        [("/w/src/a.rs".into(), 2), ("/w/src/b.rs".into(), 1)]
    );
    assert_eq!(
        model.tool_stats(),
        ToolStats {
            running: 1,
            succeeded: 1,
            failed: 1
        }
    );
}

#[test]
fn first_line_clips_by_characters() {
    assert_eq!(first_line("  héllo\nworld", 10), "héllo");
    assert_eq!(first_line("abcdef", 4), "abc…");
    assert_eq!(first_line("", 4), "");
}

#[test]
fn the_structured_type_context_is_negotiated_from_ready_features_on_every_connection() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    assert!(
        !model.type_context_supported,
        "an engine without the feature gets the legacy framing"
    );
    assert!(
        !model.client_context_supported,
        "an engine without the feature omits client_context"
    );
    // A reconnect to an upgraded engine re-negotiates; the flag follows the latest ready frame.
    let mut upgraded = ready("s2");
    upgraded.raw["features"] = json!({"type_context": true, "client_context": true});
    model.apply(Update::Connected(Box::new(upgraded)));
    assert!(model.type_context_supported);
    assert!(model.client_context_supported);
    model.apply(Update::Connected(Box::new(ready("s3"))));
    assert!(!model.type_context_supported);
    assert!(!model.client_context_supported);
}

#[test]
fn model_switch_only_requests_preparation_when_the_engine_offers_it() {
    let mut model = Model::starting();
    let choice = |provider: &str| Command::SetModel {
        session_id: "s1".into(),
        provider: provider.into(),
        model_id: "model".into(),
        inventory: false,
    };
    for supported in [true, false] {
        let mut frame = ready("s1");
        if supported {
            frame.raw["features"] = json!({"prepare_local_model": true});
        }
        model.apply(Update::Connected(Box::new(frame)));
        for (provider, should_prepare) in [("mlx", supported), ("openai", false)] {
            let (_, _, params) =
                choice(provider).negotiated_request(crate::engine::OptionalFields {
                    prepare_local_model: model.prepare_local_model_supported,
                    ..Default::default()
                });
            assert_eq!(
                params.get("prepare_local_model"),
                should_prepare.then_some(&Value::Bool(true))
            );
        }
        if supported {
            let (id, _) = requested(&mut model, choice("mlx"), 1);
            let follow = model.apply(Update::Message(Message::Response {
                id,
                method: "set_model".into(),
                result: Err(dial_client::RpcError {
                    code: None,
                    message: "llama-server exited".into(),
                }),
            }));
            assert_eq!(follow, [Command::State]);
            assert!(
                model
                    .toast
                    .as_deref()
                    .unwrap()
                    .contains("llama-server exited")
            );
        }
    }
}

#[test]
fn cannot_send_while_recover_or_apply_settings_is_in_flight() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    assert!(model.can_send());

    // Post-turn deferred `apply_settings` keeps `can_send` false until it settles.
    let (turn, _) = requested(&mut model, prompt("go", 0), 1);
    assert_eq!(model.saved_settings(false), vec![Command::GetSettings]);
    let follow = respond(&mut model, turn, "send", json!({"outcome": "completed"}));
    assert_eq!(follow, vec![Command::ListSessions, Command::ApplySettings]);
    assert!(!model.conversation.turn_running());
    assert!(
        !model.can_send(),
        "do not race a new prompt against post-turn apply_settings"
    );
    let (apply_id, _) = requested(&mut model, Command::ApplySettings, 3);
    assert!(!model.can_send());
    respond(
        &mut model,
        apply_id,
        "apply_settings",
        json!({"applied": "live"}),
    );
    assert!(model.can_send());

    // In-flight `recovery_snapshot` also holds `can_send` false until settled or failed.
    let (recover_id, _) = requested(&mut model, Command::Recover, 4);
    assert!(!model.can_send());
    respond(
        &mut model,
        recover_id,
        "recovery_snapshot",
        json!({"session_id": "s1", "seq": 4, "messages": [], "busy": false,
               "pending_approvals": [], "question": null, "todo": []}),
    );
    assert!(model.can_send());

    // Idle `saved_settings` holds `can_send` false until `apply_settings` settles or fails.
    assert_eq!(
        model.saved_settings(false),
        vec![Command::GetSettings, Command::ApplySettings]
    );
    assert!(!model.can_send());
    model.apply(Update::RequestFailed {
        command: Command::ApplySettings,
        error: "disconnected".into(),
    });
    assert!(model.can_send());
}

#[test]
fn recover_compacted_snapshot_pages_full_archived_history() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));

    let (recover_id, _) = requested(&mut model, Command::Recover, 10);
    let compacted_snapshot = json!({
        "session_id": "s1",
        "seq": 5,
        "messages": [
            {"role": "user", "dial_compaction_summary": true, "content": "summary"},
            {"role": "user", "content": "after compaction"},
            {"role": "assistant", "content": "latest answer"}
        ],
        "busy": false,
        "pending_approvals": [],
        "question": null,
        "todo": []
    });
    let follow = respond(
        &mut model,
        recover_id,
        "recovery_snapshot",
        compacted_snapshot,
    );
    assert_eq!(
        follow,
        vec![Command::MessagesPage {
            offset: 0,
            after: None
        }]
    );
    assert!(
        model.read_sessions.is_empty(),
        "truncated snapshot must not overwrite preview cache"
    );

    let (page1_id, _) = requested(
        &mut model,
        Command::MessagesPage {
            offset: 0,
            after: None,
        },
        11,
    );
    let follow = respond(
        &mut model,
        page1_id,
        "messages_page",
        json!({
            "messages": [
                {"role": "user", "content": "very first prompt"},
                {"role": "assistant", "content": "very first answer"}
            ],
            "next_offset": 2
        }),
    );
    assert_eq!(
        follow,
        vec![Command::MessagesPage {
            offset: 2,
            after: Some(page1_id)
        }]
    );

    let (page2_id, _) = requested(
        &mut model,
        Command::MessagesPage {
            offset: 2,
            after: Some(page1_id),
        },
        12,
    );
    let follow = respond(
        &mut model,
        page2_id,
        "messages_page",
        json!({
            "messages": [
                {"role": "user", "content": "after compaction"},
                {"role": "assistant", "content": "latest answer"}
            ],
            "next_offset": null
        }),
    );
    assert!(follow.is_empty());
    let texts: Vec<&str> = model
        .conversation
        .entries()
        .iter()
        .filter_map(|e| match e {
            Entry::User(u) => Some(u.text.as_str()),
            Entry::Assistant(a) => Some(a.text.as_str()),
            Entry::Notice(n) => Some(n.message.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        texts,
        vec![
            "very first prompt",
            "very first answer",
            "after compaction",
            "latest answer"
        ]
    );
    assert_eq!(model.read_sessions.len(), 1);
    assert_eq!(model.read_sessions[0].1.len(), 4);
}

#[test]
fn recover_refused_over_budget_falls_back_to_messages_page() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));

    let (recover_id, _) = requested(&mut model, Command::Recover, 20);
    assert!(model.recovering);
    let follow = model.apply(Update::Message(Message::Response {
        id: recover_id,
        method: "recovery_snapshot".into(),
        result: Err(dial_client::RpcError {
            code: Some("refused".into()),
            message: "recovery snapshot exceeds the 65011712-byte response budget; use messages_page for history and state.live for interactions".into(),
        }),
    }));
    assert_eq!(
        follow,
        vec![
            Command::MessagesPage {
                offset: 0,
                after: None
            },
            Command::State
        ]
    );
    assert!(
        model.recovering,
        "stay recovering until fallback paging completes"
    );
    assert!(
        model.toast.is_none(),
        "budget fallback should not toast an error"
    );

    let (page_id, _) = requested(
        &mut model,
        Command::MessagesPage {
            offset: 0,
            after: None,
        },
        21,
    );
    let (state_id, _) = requested(&mut model, Command::State, 22);
    respond(
        &mut model,
        state_id,
        "state",
        json!({
            "session_id": "s1",
            "live": {
                "session_id": "s1",
                "seq": 9,
                "busy": false,
                "pending_approvals": [],
                "question": null,
                "todo": []
            }
        }),
    );
    respond(
        &mut model,
        page_id,
        "messages_page",
        json!({
            "messages": [
                {"role": "user", "content": "full history prompt"},
                {"role": "assistant", "content": "full history reply"}
            ],
            "next_offset": null
        }),
    );
    assert!(!model.recovering);
    assert!(model.can_send());
    assert_eq!(model.conversation.entries().len(), 2);
}

#[test]
fn recover_refused_page_does_not_install_or_cache_a_partial_history() {
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(ready("s1"))));
    let (first, _) = requested(
        &mut model,
        Command::MessagesPage {
            offset: 0,
            after: None,
        },
        20,
    );
    let follow = respond(
        &mut model,
        first,
        "messages_page",
        json!({
            "messages": [{"role":"user", "content":"partial history"}], "next_offset":1
        }),
    );
    assert_eq!(follow.len(), 1);
    let (next, _) = requested(&mut model, follow.into_iter().next().unwrap(), 21);
    model.apply(Update::Message(Message::Response {
        id: next,
        method: "messages_page".into(),
        result: Err(dial_client::RpcError {
            code: Some("refused".into()),
            message: "message 1 cannot be paged".into(),
        }),
    }));
    assert!(model.history_pages.is_empty());
    assert!(model.conversation.entries().is_empty());
    assert!(model.read_sessions.is_empty());
    assert!(
        model
            .toast
            .as_deref()
            .unwrap()
            .contains("message 1 cannot be paged")
    );
}

#[test]
fn undo_summary_names_what_was_rewound_or_kept_and_never_hides_warnings() {
    let cases = [
        (
            "no-op",
            json!({"dropped": 0, "files": null}),
            "no_change",
            "Nothing to undo",
        ),
        (
            "rewound",
            json!({"dropped": 2, "files": null}),
            "complete",
            "Undid the last turn",
        ),
        (
            "restored files",
            json!({"dropped": 1, "files": {"restored": ["a", "b"], "removed": [], "warnings": [], "unrestorable": []}}),
            "complete",
            "Undid the last turn and restored 2 files",
        ),
        (
            "warning, nothing restored",
            json!({"dropped": null, "files": {"restored": [], "removed": [], "warnings": ["b failed"], "unrestorable": []}}),
            "no_change",
            "Undo changed nothing; the conversation was kept (b failed)",
        ),
        (
            "error, nothing restored",
            json!({"dropped": null, "rollback_error": "disk", "files": null}),
            "no_change",
            "Undo changed nothing; the conversation was kept (disk)",
        ),
        (
            "warning, conversation kept",
            json!({"dropped": null, "files": {"restored": ["a"], "removed": [], "warnings": ["b failed"], "unrestorable": []}}),
            "partial",
            "Undo did not finish; the conversation was kept; restored 1 file (b failed)",
        ),
        (
            "rewind failed after files",
            json!({"dropped": null, "rewind_error": "disk full", "files": {"restored": ["a"], "removed": [], "warnings": [], "unrestorable": []}}),
            "partial",
            "Undo did not finish; the conversation was kept; restored 1 file (disk full)",
        ),
        (
            "rewound, cleanup failed",
            json!({"dropped": 2, "cleanup_error": "gone", "files": null}),
            "partial",
            "Undo did not finish; the conversation was rewound (gone)",
        ),
        (
            "older engine: numeric counts",
            json!({"dropped": 2, "files": {"restored": 1, "removed": 0}}),
            "complete",
            "Undid the last turn and restored 1 file",
        ),
        (
            "older engine: numeric counts, kept",
            json!({"dropped": null, "files": {"restored": 2, "removed": 0, "warnings": 1, "unrestorable": 0}}),
            "partial",
            "Undo did not finish; the conversation was kept; restored 2 files",
        ),
    ];
    for (case, reply, outcome, summary) in cases {
        assert_eq!(undo_outcome(&reply), outcome, "{case}");
        assert_eq!(undo_summary(&reply), summary, "{case}");
    }
    // An explicit outcome wins over the reply's fields.
    let explicit = json!({"outcome": "no_change", "dropped": 1, "files": null});
    assert_eq!(undo_outcome(&explicit), "no_change");
}

#[test]
fn local_model_paths_display_as_their_model_name() {
    let hub =
        "/Users/me/.cache/huggingface/hub/models--mlx-community--Qwen3-8B-4bit/snapshots/0f1e2d";
    assert_eq!(display_model_name(hub), "mlx-community/Qwen3-8B-4bit");
    assert_eq!(
        display_model_name("/h/models--unsloth--Qwen3-GGUF/snapshots/a/Qwen3-Q4_K_M.gguf"),
        "unsloth/Qwen3-GGUF · Qwen3-Q4_K_M"
    );
    assert_eq!(
        display_model_name("/Users/me/models/Mistral-7B-mlx/"),
        "Mistral-7B-mlx"
    );
    assert_eq!(display_model_name("C:\\Models\\phi-4-q4.gguf"), "phi-4-q4");
    for id in ["claude-sonnet-4-5", "openai/gpt-5", "qwen3:8b", ""] {
        assert_eq!(display_model_name(id), id);
    }
    // A listed row whose label is the raw path shows the name; selection keeps the path.
    let row = ModelOption::from_wire(&json!({"provider":"mlx", "model_id": hub})).unwrap();
    assert_eq!(
        (row.label.as_str(), row.model_id.as_str()),
        ("mlx-community/Qwen3-8B-4bit", hub)
    );
}

#[test]
fn model_option_from_wire_marks_favorite_source() {
    let fav = ModelOption::from_wire(&json!({
        "provider": "anthropic",
        "model_id": "claude-sonnet-4-6",
        "sources": ["favorite", "listing"],
    }))
    .unwrap();
    assert!(fav.favorite);
    assert!(fav.configured);

    let plain = ModelOption::from_wire(&json!({
        "provider": "anthropic",
        "model_id": "claude-haiku-4-5",
        "sources": ["listing"],
    }))
    .unwrap();
    assert!(!plain.favorite);
}
