use super::*;
use crate::engine::{Command, Update};
use dial_client::{Event, Message, Ready, RequestId};
use serde_json::json;

fn request_id(n: u64) -> RequestId {
    Event {
        kind: "x".into(),
        body: json!({"request_id": n}),
    }
    .request_id()
    .unwrap()
}

fn ready(session: &str) -> Update {
    Update::Connected(Box::new(Ready {
        session_id: session.into(),
        engine_version: None,
        model: "m".into(),
        supported_protocol_versions: vec![1],
        methods: vec![],
        capabilities: vec![],
        raw: json!({"event": "ready", "session_id": session, "seq": 1}),
    }))
}

/// A connected model on `session`; `busy` leaves a turn running (request id 1).
fn model(session: &str, busy: bool) -> Model {
    let mut model = Model::starting();
    model.apply(ready(session));
    if busy {
        model.apply(Update::Requested {
            command: Command::Send {
                type_context: None,
                client_context: None,
                identity_context: None,
                text: format!("work in {session}"),
                images: vec![],
                live: None,
                inline_images: vec![],
                media: Vec::new(),
            },
            id: request_id(1),
        });
    }
    model
}

pub(super) fn finish(model: &mut Model) {
    model.apply(Update::Message(Message::Response {
        id: request_id(1),
        method: "send".into(),
        result: Ok(json!({"outcome": "completed"})),
    }));
}

pub(super) fn tab(session: &str, busy: bool) -> Tab {
    Tab::new(model(session, busy), None)
}

fn speech_event(tab: &mut Tab, kind: &str, body: serde_json::Value) {
    assert!(
        tab.apply(Update::Message(Message::Event(Event {
            kind: kind.into(),
            body,
        })))
        .is_empty()
    );
}

#[test]
fn switching_chats_keeps_the_companion_playback_lane_until_it_drains() {
    let mut tabs = Tabs::new(tab("companion", true));
    let companion = tabs.active().id;
    tabs.add_background(tab("other", false));

    speech_event(tabs.active_mut(), "live_speech_queue", json!({"delta": 1}));
    finish(&mut tabs.active_mut().model);
    assert!(
        !tabs.active().protects_work(),
        "the model turn is already done"
    );
    assert_eq!(
        tabs.route_resume("saved"),
        Route::Spawn,
        "resuming in place would cancel speech before playback starts"
    );
    speech_event(tabs.active_mut(), "live_speech", json!({"speaking": true}));

    assert_eq!(tabs.route_resume("other"), Route::Switch(1));
    tabs.switch(1);
    assert!(
        tabs.close_idle().is_empty(),
        "switching must not retire the player mid-utterance"
    );
    assert!(tabs.get_mut(0).unwrap().model.voice.reading);
    assert_eq!(tabs.route_resume("companion"), Route::Switch(0));
    tabs.switch(0);
    assert_eq!(tabs.active().id, companion, "return to the original player");
    assert!(tabs.active().model.voice.reading);
    tabs.switch(1);

    speech_event(
        tabs.get_mut(0).unwrap(),
        "live_speech",
        json!({"speaking": false}),
    );
    assert!(
        tabs.close_idle().is_empty(),
        "the playback lane still owns queued audio"
    );
    speech_event(
        tabs.get_mut(0).unwrap(),
        "live_speech_queue",
        json!({"delta": -1}),
    );
    assert_eq!(tabs.close_idle().pop().unwrap().id, companion);
    assert_eq!(tabs.route_resume("saved"), Route::Here);
}

#[test]
fn switching_chats_keeps_an_explicit_readout_until_it_ends() {
    let mut tabs = Tabs::new(tab("companion", false));
    let companion = tabs.active().id;
    speech_event(
        tabs.active_mut(),
        "live_speech",
        json!({"speaking": true, "speech_request_id": 2}),
    );
    tabs.add_background(tab("saved", false));
    assert_eq!(tabs.route_resume("saved"), Route::Switch(1));
    tabs.switch(1);
    assert!(tabs.close_idle().is_empty());
    speech_event(
        tabs.get_mut(0).unwrap(),
        "live_speech",
        json!({"speaking": false, "speech_request_id": 2, "cancelled": true}),
    );
    assert_eq!(tabs.close_idle().pop().unwrap().id, companion);
}

#[test]
fn busy_tab_keeps_latest_model_and_effort_until_both_settle() {
    let mut tabs = Tabs::new(tab("one", true));
    let model = Command::SetModel {
        session_id: "one".into(),
        provider: "mlx".into(),
        model_id: "new".into(),
        inventory: false,
    };
    let thinking = |level: &str| Command::SetThinking {
        session_id: "one".into(),
        level: level.into(),
    };
    let high = thinking("high");
    let (next, mut model_receipt) = tabs.active_mut().queue_edit(model.clone()).unwrap();
    assert_eq!(next, None);
    let (_, mut discarded) = tabs.active_mut().queue_edit(thinking("low")).unwrap();
    let (_, mut effort_receipt) = tabs.active_mut().queue_edit(high.clone()).unwrap();
    assert_eq!(discarded.try_recv().unwrap(), Ok(false));
    assert!(model_receipt.try_recv().is_err());
    assert!(effort_receipt.try_recv().is_err());
    tabs.open(tab("two", false));
    let reply = |method: &str, n| {
        Update::Message(Message::Response {
            id: request_id(n),
            method: method.into(),
            result: Ok(json!({})),
        })
    };
    assert!(
        tabs.get_mut(0)
            .unwrap()
            .apply(reply("send", 1))
            .contains(&model)
    );
    assert!(tabs.close_idle().is_empty());
    tabs.get_mut(0).unwrap().apply(Update::Requested {
        command: model.clone(),
        id: request_id(2),
    });
    assert!(
        tabs.get_mut(0)
            .unwrap()
            .apply(reply("set_model", 42))
            .is_empty()
    );
    assert!(
        model_receipt.try_recv().is_err(),
        "same method is not the same request"
    );
    assert!(
        tabs.get_mut(0)
            .unwrap()
            .apply(reply("set_model", 2))
            .contains(&high)
    );
    assert_eq!(model_receipt.try_recv().unwrap(), Ok(true));
    assert!(
        tabs.get_mut(0)
            .unwrap()
            .model
            .toast
            .as_deref()
            .unwrap()
            .contains("first prompt")
    );
    assert!(tabs.active().edits.is_empty() && tabs.active().editing.is_none());
    tabs.get_mut(0).unwrap().apply(Update::Requested {
        command: high,
        id: request_id(3),
    });
    tabs.get_mut(0).unwrap().apply(reply("set_thinking", 3));
    assert_eq!(effort_receipt.try_recv().unwrap(), Ok(true));
    assert_eq!(tabs.close_idle().len(), 1);
}

#[test]
fn failed_local_selection_can_retry_in_its_original_tab() {
    let mut tab = tab("one", false);
    let pick = Command::SetModel {
        session_id: "one".into(),
        provider: "mlx".into(),
        model_id: "m.gguf".into(),
        inventory: false,
    };
    tab.model.prepare_local_model_supported = true;
    let (next, mut receipt) = tab.queue_edit(pick.clone()).unwrap();
    assert_eq!(next, Some(pick.clone()));
    tab.apply(Update::RequestFailed {
        command: pick.clone(),
        error: "missing llama-server".into(),
    });
    assert_eq!(
        receipt.try_recv().unwrap(),
        Err("missing llama-server".into())
    );
    tab.model.toast.take();
    let problem = tab.local_load_failure().unwrap();
    assert_eq!(
        (&*problem.model_id, &*problem.session_id, &*problem.error),
        ("m.gguf", "one", "missing llama-server")
    );
    assert!(!tab.transitioning());
    assert_eq!(tab.queue_edit(pick.clone()).unwrap().0, Some(pick));
    assert!(tab.local_load_failure().is_none());
    assert_eq!(tab.loading_local_model().as_deref(), Some("m.gguf"));
}

#[test]
fn model_edits_do_not_outlive_the_worker_or_pass_effort_to_the_old_model() {
    let pick = Command::SetModel {
        session_id: "one".into(),
        provider: "remote".into(),
        model_id: "new".into(),
        inventory: false,
    };
    let effort = Command::SetThinking {
        session_id: "one".into(),
        level: "high".into(),
    };
    let mut first = tab("one", false);
    let (_, mut chosen) = first.queue_edit(pick.clone()).unwrap();
    let (next, mut waiting) = first.queue_edit(effort.clone()).unwrap();
    assert_eq!(next, None);
    first.apply(Update::Requested {
        command: pick.clone(),
        id: request_id(2),
    });
    assert!(
        !first
            .apply(Update::Message(Message::Response {
                id: request_id(2),
                method: "set_model".into(),
                result: Err(dial_client::RpcError {
                    code: Some("failed".into()),
                    message: "Model refused".into()
                }),
            }))
            .contains(&effort)
    );
    assert_eq!(chosen.try_recv().unwrap(), Err("Model refused".into()));
    assert_eq!(waiting.try_recv().unwrap(), Ok(false));

    let mut disconnected = tab("one", true);
    let (_, mut receipt) = disconnected.queue_edit(pick.clone()).unwrap();
    disconnected.apply(Update::Message(Message::Disconnected {
        outstanding: vec![],
    }));
    assert!(receipt.is_closed());
    assert!(receipt.try_recv().is_err());
    assert!(!disconnected.transitioning());

    let mut vanished = tab("one", true);
    let (_, mut receipt) = vanished.queue_edit(pick.clone()).unwrap();
    let follow = vanished.apply(Update::Message(Message::Response {
        id: request_id(1),
        method: "send".into(),
        result: Ok(json!({"outcome": "completed"})),
    }));
    assert!(follow.contains(&pick));
    assert!(vanished.dispatch_edit(pick).is_ok()); // The awaiting caller owns the error.
    assert_eq!(
        receipt.try_recv().unwrap(),
        Err("Dial is not connected".into())
    );
    assert!(!vanished.transitioning());
}

#[test]
fn session_creation_blocks_another_transition_until_settled() {
    let mut tab = tab("old", false);
    let id = request_id(2);
    tab.apply(Update::Requested {
        command: Command::NewSession(Default::default()),
        id,
    });
    assert!(tab.opening_session());
    assert!(tab.transitioning());
    tab.apply(Update::Message(Message::Response {
        id,
        method: "new_session".into(),
        result: Ok(json!({})),
    }));
    assert!(!tab.transitioning());
    for end in [
        Update::RequestFailed {
            command: Command::NewSession(Default::default()),
            error: "not sent".into(),
        },
        Update::Message(Message::Disconnected {
            outstanding: vec![],
        }),
    ] {
        let (reply, receipt) = mpsc::channel();
        tab.new_session_reply = Some(reply);
        tab.apply(Update::Requested {
            command: Command::NewSession(Default::default()),
            id,
        });
        tab.apply(end);
        assert!(!tab.transitioning());
        assert!(receipt.try_recv().unwrap().is_err());
    }
}

#[test]
fn session_creation_shows_selected_row_before_history_list_arrives() {
    let tabs = Tabs::new(tab("fresh", false));
    let mut snap = crate::view::Snapshot::new(&tabs.active().model, None, 0);
    snap.show_activity(&tabs.activity());
    assert_eq!(snap.sessions.len(), 1);
    assert_eq!(snap.sessions[0].id, "fresh");
    assert!(snap.sessions[0].selected && snap.sessions[0].empty);
    assert!(!snap.sessions[0].running);
    // Re-publishing or receiving the actual history row must not create a second row.
    snap.show_activity(&tabs.activity());
    assert_eq!(snap.sessions.len(), 1);
    snap.sessions.clear();
    snap.history_loading = true;
    snap.show_activity(&tabs.activity());
    assert!(
        snap.sessions.is_empty(),
        "do not surface a boot session during resume"
    );
}

#[test]
fn an_idle_tab_opens_sessions_in_place() {
    let tabs = Tabs::new(tab("s1", false));
    assert_eq!(tabs.route_resume("s2"), Route::Here);
    assert_eq!(tabs.route_new(), Route::Here);
}

#[test]
fn engine_stall_followed_by_failure_allows_opening_another_session() {
    let mut tabs = Tabs::new(tab("s1", false));
    for update in [
        Update::ConnectFailed("no ready".into()),
        Update::Message(Message::Disconnected {
            outstanding: vec![],
        }),
    ] {
        tabs.active_mut().apply(update);
        assert_eq!(tabs.route_resume("s2"), Route::Spawn);
        assert_eq!(tabs.route_new(), Route::Spawn);
    }
}

#[test]
fn a_busy_tab_keeps_working_while_another_session_opens() {
    let mut tabs = Tabs::new(tab("s1", true));
    assert_eq!(tabs.route_resume("s2"), Route::Spawn);
    assert_eq!(tabs.route_new(), Route::Spawn);

    tabs.open(tab("s2", false));
    assert_eq!((tabs.len(), tabs.active_index()), (2, 1));
    // The running session is reached through its own engine, never resumed a second time.
    assert_eq!(tabs.route_resume("s1"), Route::Switch(0));
    assert!(tabs.delete_refusal(&["s9".into(), "s1".into()]).is_some());
    assert_eq!(tabs.delete_refusal(&["s2".into()]), None);

    let activity = tabs.activity();
    assert!(activity["s1"].running());
    assert_eq!(activity["s1"].title, "work in s1");
    assert!(!activity["s2"].running());
    // A busy background tab stays open.
    assert!(tabs.close_idle().is_empty());
}

#[test]
fn a_disconnected_background_turn_is_not_reported_as_finished() {
    let mut tabs = Tabs::new(tab("s1", true));
    tabs.open(tab("s2", false));
    let before = tabs.busy_states();
    tabs.get_mut(0)
        .unwrap()
        .apply(Update::Message(Message::Disconnected {
            outstanding: vec![],
        }));
    let news = tabs.background_news(&before, &[]);
    assert!(
        news.iter()
            .any(|message| message.contains("lost its engine connection")),
        "{news:?}"
    );
    assert!(
        !news.iter().any(|message| message.contains("finished")),
        "{news:?}"
    );
    assert_eq!(tabs.activity()["s1"].state, ActivityState::Unknown);
}

#[test]
fn saved_settings_wait_for_their_own_turn_not_another_session() {
    let mut tabs = Tabs::new(tab("first", true));
    assert!(
        tabs.active_mut()
            .apply(Update::SettingsWritten { changed: false })
            .is_empty()
    );
    assert_eq!(
        tabs.active_mut()
            .apply(Update::SettingsWritten { changed: true }),
        vec![Command::GetSettings]
    );
    tabs.open(tab("second", false));
    assert_eq!(
        tabs.active_mut()
            .apply(Update::SettingsWritten { changed: true }),
        vec![Command::GetSettings, Command::ApplySettings]
    );
    let first = tabs.get_mut(0).unwrap();
    let follow = first.apply(Update::Message(Message::Response {
        id: request_id(1),
        method: "send".into(),
        result: Ok(json!({"outcome":"completed"})),
    }));
    assert_eq!(follow, vec![Command::ListSessions, Command::ApplySettings]);
}

#[test]
fn a_background_engine_stays_alive_for_its_settings_write_and_apply() {
    let mut tabs = Tabs::new(tab("first", false));
    tabs.active_mut().settings_writes = 1;
    assert_eq!(tabs.route_new(), Route::Spawn);
    assert_eq!(tabs.route_resume("third"), Route::Spawn);
    tabs.open(tab("second", false));
    assert!(tabs.close_idle().is_empty());
    let first = tabs.get_mut(0).unwrap();
    assert_eq!(
        first.apply(Update::SettingsWritten { changed: true }),
        vec![Command::GetSettings, Command::ApplySettings]
    );
    assert!(first.protects_work());
    first.apply(Update::RequestFailed {
        command: Command::ApplySettings,
        error: "not applied".into(),
    });
    assert_eq!(tabs.close_idle().len(), 1);
    assert_eq!(tabs.route_new(), Route::Here);
}

#[test]
fn disconnect_releases_writes_and_deferred_settings_apply() {
    let mut tab = tab("first", true);
    tab.settings_writes = 2;
    assert_eq!(
        tab.apply(Update::SettingsWritten { changed: true }),
        vec![Command::GetSettings]
    );
    assert!(tab.model.applying_saved_settings());
    tab.apply(Update::Message(Message::Disconnected {
        outstanding: Vec::new(),
    }));
    assert_eq!(tab.settings_writes, 0);
    assert!(!tab.model.applying_saved_settings());
}

#[test]
fn a_background_tab_reports_when_done_and_then_closes() {
    let mut tabs = Tabs::new(tab("s1", true));
    tabs.open(tab("s2", false));
    let before = tabs.busy_states();
    for tab in tabs.iter_mut() {
        if tab.model.conversation.session_id() == Some("s1") {
            finish(&mut tab.model);
        }
    }
    assert_eq!(
        tabs.background_news(&before, &[]),
        ["“work in s1” finished"]
    );
    let closed = tabs.close_idle();
    assert_eq!(closed.len(), 1);
    assert_eq!((tabs.len(), tabs.active_index()), (1, 0));
    assert_eq!(tabs.active().model.conversation.session_id(), Some("s2"));
}

#[test]
fn session_notices_target_the_waiting_session_and_do_not_repeat() {
    let mut tabs = Tabs::new(tab("s1", true));
    tabs.open(tab("s2", false));
    for tab in tabs.iter_mut().filter(|t| t.session() == Some("s1")) {
        tab.apply(Update::Message(Message::Event(Event {
            kind: "question".into(),
            body: json!({"event": "question", "seq": 2, "request": {
                "question_id": "q1", "generation": 1, "session_id": "s1",
                "questions": [{"id": "a", "question": "Remote?", "options": [{"label": "origin"}]}]
            }}),
        })));
    }
    assert_eq!(
        tabs.session_notices(),
        [SessionNotice {
            session_id: "s1".into(),
            kind: NoticeKind::Question,
        }]
    );
    assert!(tabs.session_notices().is_empty());
    assert_eq!(tabs.activity()["s1"].state, ActivityState::NeedsAnswer);
}

#[test]
fn only_a_confirmed_success_can_announce_completion() {
    use ActivityState::*;
    for (result, expected) in [
        (json!({"outcome": "failed"}), Failed),
        (json!({"outcome": "blocked"}), Failed),
        (json!({"outcome": "needs_input"}), NeedsAnswer),
        (json!({"outcome": "canceled"}), Cancelled),
        (json!({"outcome": "interrupted"}), Cancelled),
        (json!({}), Unknown),
    ] {
        let mut tabs = Tabs::new(tab("s1", true));
        tabs.open(tab("s2", false));
        let before = tabs.busy_states();
        tabs.get_mut(0)
            .unwrap()
            .apply(Update::Message(Message::Response {
                id: request_id(1),
                method: "send".into(),
                result: Ok(result),
            }));
        assert_eq!(tabs.activity()["s1"].state, expected);
        assert!(tabs.session_notices().is_empty());
        assert!(
            !tabs
                .background_news(&before, &[])
                .iter()
                .any(|text| text.contains("finished"))
        );
        assert!(tabs.background_news(&tabs.busy_states(), &[]).is_empty());
    }
}

#[test]
fn a_follow_up_masks_the_previous_success_before_and_after_dispatch() {
    let mut tabs = Tabs::new(tab("s1", true));
    tabs.active_mut().apply(Update::Message(Message::Response {
        id: request_id(1),
        method: "send".into(),
        result: Ok(json!({"outcome": "completed"})),
    }));
    assert_eq!(tabs.active().activity_state(), ActivityState::Done);
    tabs.active_mut().turn_queued = true;
    assert_eq!(tabs.active().activity_state(), ActivityState::Queued);
    assert!(tabs.session_notices().is_empty());
    tabs.active_mut().apply(Update::RequestFailed {
        command: Command::CompanionNotice("next".into()),
        error: "could not send".into(),
    });
    assert_eq!(tabs.active().activity_state(), ActivityState::Failed);
    assert!(tabs.session_notices().is_empty());
}

#[test]
fn a_completed_turn_notifies_once_but_an_engine_exit_does_not() {
    let mut tabs = Tabs::new(tab("s1", false));
    tabs.active_mut().apply(Update::Requested {
        command: Command::Send {
            type_context: None,
            client_context: None,
            identity_context: None,
            text: "quick turn".into(),
            images: vec![],
            live: None,
            inline_images: vec![],
            media: Vec::new(),
        },
        id: request_id(1),
    });
    // Both updates may have arrived in the same frame.
    tabs.active_mut().apply(Update::Message(Message::Response {
        id: request_id(1),
        method: "send".into(),
        result: Ok(json!({"outcome": "completed"})),
    }));
    assert_eq!(
        tabs.session_notices(),
        [SessionNotice {
            session_id: "s1".into(),
            kind: NoticeKind::Finished,
        }]
    );
    assert!(tabs.session_notices().is_empty());
    let mut disconnected = Tabs::new(tab("s2", true));
    disconnected
        .active_mut()
        .apply(Update::ConnectFailed("test exit".into()));
    assert!(disconnected.session_notices().is_empty());
}

#[test]
fn switching_back_leaves_the_idle_tab_to_close() {
    let mut tabs = Tabs::new(tab("s1", true));
    tabs.open(tab("s2", false));
    tabs.switch(0);
    assert_eq!(tabs.close_idle().len(), 1);
    assert_eq!(tabs.active().model.conversation.session_id(), Some("s1"));
    assert_eq!(tabs.active_index(), 0);
}

#[test]
fn a_new_tab_starts_with_the_sidebar_on_screen() {
    let mut first = tab("s1", true);
    first.model.sessions = vec![crate::model::SessionSummary {
        id: "s1".into(),
        title: "One".into(),
        updated: String::new(),
        messages: 1,
        last_message: String::new(),
        pinned: false,
        current: true,
        open_elsewhere: false,
    }];
    let mut tabs = Tabs::new(first);
    tabs.open(Tab::new(Model::starting(), None));
    assert_eq!(tabs.active().model.sessions.len(), 1);
}

#[test]
fn switching_sessions_does_not_restore_a_stale_recents_list() {
    let row = |id, messages| {
        crate::model::SessionSummary::from_wire(&json!({
            "session_id": id, "messages": messages,
        }))
        .unwrap()
    };
    let mut tabs = Tabs::new(tab("one", true));
    tabs.active_mut().model.sessions = vec![row("one", 2)];
    tabs.open(tab("two", true));
    let latest = vec![row("two", 4), row("one", 3)];
    tabs.active_mut().model.sessions = latest.clone();
    for index in [0, 1] {
        tabs.switch(index);
        assert_eq!(tabs.active().model.sessions, latest);
    }
}

#[test]
fn a_session_cannot_be_resumed_while_its_previous_engine_shuts_down() {
    let mut tabs = Tabs::new(tab("s1", true));
    tabs.open(tab("s2", false));
    finish(&mut tabs.get_mut(0).unwrap().model);
    let closed = tabs.close_idle();
    assert_eq!(closed.len(), 1);
    assert_eq!(tabs.route_resume("s1"), Route::Closing);
    drop(closed);
    assert_eq!(tabs.route_resume("s1"), Route::Here);
}

#[test]
fn switching_keeps_a_retiring_local_session_out_of_external_attach() {
    let mut first = tab("one", true);
    first.model.sessions = ["one", "two", "external"]
        .into_iter()
        .map(|id| {
            crate::model::SessionSummary::from_wire(&json!({
                "session_id": id, "messages": 2, "open_elsewhere": id != "one",
            }))
            .unwrap()
        })
        .collect();
    let mut tabs = Tabs::new(first);
    tabs.open(tab("two", false));
    tabs.switch(0);
    let retiring = tabs.get_mut(1).unwrap().id;
    let stale = request_id(2);
    tabs.active_mut().apply(Update::Requested {
        command: Command::ListSessions,
        id: stale,
    });
    let closed = tabs.close_idle();

    let check_sidebar = |tabs: &Tabs| {
        let mut snap = crate::view::Snapshot::new(&tabs.active().model, None, 0);
        snap.show_activity(&tabs.activity());
        let row = |id| snap.sessions.iter().find(|s| s.id == id).unwrap();
        assert!(
            !row("two").empty && !row("two").open_elsewhere,
            "our own retiring worker must not hide the chat from Recents"
        );
        assert!(row("external").open_elsewhere);
    };
    assert_eq!(tabs.route_resume("two"), Route::Closing);
    check_sidebar(&tabs);

    let [next] = tabs
        .active_mut()
        .apply(Update::Message(Message::Response {
            id: stale,
            method: "list_sessions".into(),
            result: Ok(json!({"sessions": [
            {"session_id": "two", "messages": 2, "open_elsewhere": true},
        ], "next_offset": 1})),
        }))
        .try_into()
        .expect("expected the second list page");
    let page = request_id(3);
    tabs.active_mut().apply(Update::Requested {
        command: next,
        id: page,
    });

    let response = |id, sessions| {
        Update::Message(Message::Response {
            id,
            method: "list_sessions".into(),
            result: Ok(json!({"sessions": sessions})),
        })
    };
    drop(closed);
    tabs.close_idle();
    tabs.active_mut().apply(response(
        page,
        json!([
            {"session_id": "one", "messages": 2},
            {"session_id": "external", "messages": 2, "open_elsewhere": true},
        ]),
    ));
    check_sidebar(&tabs);
    assert_eq!(tabs.route_resume("two"), Route::Spawn);
    assert_eq!(tabs.route_resume("external"), Route::Elsewhere);

    // An external process can take the lock after our worker releases it. A fresh
    // post-release list must report that, rather than exempting this chat permanently.
    let fresh = request_id(4);
    tabs.active_mut().apply(Update::Requested {
        command: Command::ListSessionsAfterRetirement(vec![("two".into(), retiring)]),
        id: fresh,
    });
    tabs.active_mut().apply(response(
        fresh,
        json!([
            {"session_id": "two", "messages": 2, "open_elsewhere": true},
        ]),
    ));
    assert_eq!(tabs.route_resume("two"), Route::Elsewhere);
    let snap = crate::view::Snapshot::new(&tabs.active().model, None, 0);
    assert!(
        snap.sessions
            .iter()
            .any(|s| s.id == "two" && s.open_elsewhere)
    );
}

#[test]
fn a_session_held_by_another_dial_process_is_not_resumed_into_a_copy() {
    let mut here = tab("s1", false);
    here.model.sessions = ["s2", "s3"]
        .into_iter()
        .map(|id| crate::model::SessionSummary {
            id: id.into(),
            title: "Same title".into(),
            updated: String::new(),
            messages: 4,
            last_message: String::new(),
            pinned: false,
            current: false,
            open_elsewhere: id == "s2",
        })
        .collect();
    let mut tabs = Tabs::new(here);
    // Resuming would make the engine fork a sibling with the same title on every click.
    assert_eq!(tabs.route_resume("s2"), Route::Elsewhere);
    assert_eq!(tabs.route_resume("s3"), Route::Here);
    // The refusal offers a deliberate copy, so asking for one must not be refused the same way.
    let started = std::cell::Cell::new(false);
    let copied = tabs.duplicate_session(
        "s2".into(),
        || {
            started.set(true);
            None
        },
        "unavailable",
    );
    assert!(
        started.get()
            || !copied
                .as_ref()
                .is_err_and(|e| e.contains("another Dial process")),
        "{copied:?}"
    );
    // A session another tab of this window runs is still reached through that tab.
    tabs.open(tab("s2", false));
    assert_eq!(tabs.route_resume("s2"), Route::Switch(1));
}

#[test]
fn repeated_opens_use_the_same_engine_before_resume_completes() {
    let mut tabs = Tabs::new(tab("s1", true));
    let mut opening = Tab::new(Model::starting(), None);
    opening.opening = Some(("s2".into(), None));
    tabs.open(opening);
    assert_eq!(tabs.route_resume("s2"), Route::Switch(1));
    assert_eq!(tabs.route_resume("s1"), Route::Switch(0));
    assert_eq!(tabs.route_resume("s3"), Route::Spawn);
    tabs.switch(0);
    assert!(tabs.close_idle().is_empty());

    let id = request_id(2);
    tabs.get_mut(1).unwrap().apply(Update::Requested {
        command: Command::Resume("s2".into()),
        id,
    });
    assert_eq!(tabs.route_resume("s2"), Route::Switch(1));
    tabs.get_mut(1)
        .unwrap()
        .apply(Update::Message(Message::Response {
            id,
            method: "resume".into(),
            result: Ok(json!({})),
        }));
    assert_eq!(tabs.route_resume("s2"), Route::Spawn);
}

#[test]
fn switching_away_from_a_queued_send_preserves_its_engine() {
    let mut tabs = Tabs::new(tab("s1", false));
    tabs.active_mut().turn_queued = true;
    assert_eq!(tabs.route_resume("s2"), Route::Spawn);
    tabs.open(tab("s2", false));
    assert!(tabs.close_idle().is_empty());
    assert_eq!(tabs.route_resume("s1"), Route::Switch(0));
}

#[test]
fn startup_draft_belongs_to_one_launch_and_its_initial_journal() {
    let mut tab = Tab::new(Model::starting(), None);
    let key = tab.startup_draft_key().unwrap().to_owned();
    let mut other = Tab::new(Model::starting(), None);
    assert_ne!(other.startup_draft_key(), Some(key.as_str()));
    tab.apply(Update::ConnectFailed("test".into()));
    other.inherit_unbound_draft(&tab);
    assert_eq!(other.startup_draft_key(), Some(key.as_str()));
    let (reply, receipt) = mpsc::channel();
    other.new_session_reply = Some(reply);
    other.apply(ready("first"));
    assert_eq!(receipt.try_recv().unwrap(), Ok("first".to_owned()));
    assert_eq!(other.startup_draft_key(), Some(key.as_str()));
    other.model = model("different", false);
    assert_eq!(other.startup_draft_key(), None);
}

#[test]
fn switching_away_does_not_retire_a_worker_before_new_chat_confirmation() {
    for (update, expected) in [
        (ready("first"), Ok("first".to_owned())),
        (
            Update::ConnectFailed("engine unavailable".into()),
            Err("Dial disconnected before confirming the new chat".to_owned()),
        ),
    ] {
        let mut tabs = Tabs::new(tab("working", true));
        let mut new_chat = Tab::new(Model::starting(), None);
        let (reply, receipt) = mpsc::channel();
        new_chat.new_session_reply = Some(reply);
        new_chat.new_session_attempt = Some(NewSessionAttempt::StartingWorker);
        let worker = new_chat.id;
        tabs.open(new_chat);
        tabs.switch(0);

        assert!(tabs.close_idle().is_empty());
        assert_eq!(receipt.try_recv(), Err(mpsc::TryRecvError::Empty));
        tabs.get_mut(1).unwrap().apply(update);
        assert_eq!(receipt.try_recv(), Ok(expected));
        let closed = tabs.close_idle();
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].id, worker);
    }
}

#[test]
fn reconnect_keeps_its_target_after_a_failed_engine_start() {
    let mut restoring = Tab::new(Model::starting(), None);
    restoring.opening = Some(("original".into(), None));
    restoring.restore_target = Some("original".into());
    assert!(restoring.protects_work());
    restoring.apply(Update::ConnectFailed("engine unavailable".into()));
    assert!(!restoring.protects_work());
    assert_eq!(restoring.reconnect_target(), Some("original"));
}

#[test]
fn reconnect_retries_the_interrupted_resume_not_the_previous_session() {
    for end in [
        Update::ConnectFailed("engine unavailable".into()),
        Update::Message(Message::Disconnected {
            outstanding: vec![],
        }),
    ] {
        let mut tab = tab("previous", false);
        tab.opening = Some(("wanted".into(), Some(request_id(2))));

        tab.apply(end);

        assert!(
            !tab.protects_work(),
            "a dead engine cannot finish the resume"
        );
        assert_eq!(tab.reconnect_target(), Some("wanted"));
    }
}

#[test]
fn a_scoped_reconnect_only_confirms_the_exact_replacement_session() {
    for (reply_session, active, code) in [
        (Some("wanted"), "wanted", None),
        (Some("copy"), "copy", None),
        (Some("wanted"), "blank", None),
        (None, "blank", Some("busy")),
    ] {
        let wanted = "wanted";
        let mut tabs = Tabs::new(tab("other", false));
        let mut replacement = tab("blank", false);
        let reply = replacement.confirm_reconnect();
        replacement.opening = Some((wanted.into(), Some(request_id(2))));
        tabs.add_background(replacement);
        assert_eq!(tabs.route_resume(wanted), Route::Switch(1));
        assert!(tabs.close_idle().is_empty());

        let replacement = tabs.get_mut(1).unwrap();
        replacement.apply(Update::Message(Message::Event(Event {
            kind: "active_session".into(),
            body: json!({"session_id":active}),
        })));
        replacement.apply(Update::Message(Message::Response {
            id: request_id(3),
            method: "resume".into(),
            result: Ok(json!({"session_id":wanted})),
        }));
        assert_eq!(reply.try_recv(), Err(mpsc::TryRecvError::Empty));
        replacement.apply(Update::Message(Message::Response {
            id: request_id(2),
            method: "resume".into(),
            result: if let Some(code) = code {
                Err(dial_client::RpcError {
                    code: Some(code.into()),
                    message: "Unavailable".into(),
                })
            } else {
                Ok(json!({"session_id":reply_session}))
            },
        }));
        assert_eq!(
            reply.try_recv().unwrap().is_ok(),
            reply_session == Some(wanted) && active == wanted
        );
        assert!(
            replacement.take_busy_refusal().is_none(),
            "do not retry a confirmed restart on a different worker"
        );
        assert_eq!(tabs.active().session(), Some("other"));
    }
}

#[test]
fn replacement_disconnect_reports_failure_without_losing_its_target() {
    let mut replacement = tab("blank", false);
    let reply = replacement.confirm_reconnect();
    replacement.opening = Some(("wanted".into(), None));
    replacement.apply(Update::Message(Message::Disconnected {
        outstanding: vec![],
    }));
    assert!(
        reply
            .try_recv()
            .unwrap()
            .unwrap_err()
            .contains("disconnected")
    );
    assert!(!replacement.protects_work());
    assert_eq!(replacement.reconnect_target(), Some("wanted"));
}

#[test]
fn model_removal_is_refused_while_background_work_is_running() {
    let mut tabs = Tabs::new(tab("working", true));
    tabs.open(tab("foreground", false));
    assert!(tabs.check_model_removal("unused").is_err());
    finish(&mut tabs.get_mut(0).unwrap().model);
    assert!(tabs.check_model_removal("unused").is_ok());
    tabs.active_mut().model.current_model = Some(crate::model::CurrentModel {
        model_id: "selected".into(),
        ..Default::default()
    });
    assert!(tabs.check_model_removal("selected").is_err());
}

#[test]
fn busy_refusal_to_open_a_session_is_handed_to_a_second_engine() {
    // The engine can be busy with work Desktop does not show as a turn (for example a
    // failed turn still settling); its refusal must not reach the user as an error.
    let mut tab = tab("one", false);
    tab.opening = Some(("two".into(), None));
    tab.apply(Update::Requested {
        command: Command::Resume("two".into()),
        id: request_id(7),
    });
    tab.apply(Update::Message(Message::Response {
        id: request_id(7),
        method: "resume".into(),
        result: Err(dial_client::RpcError {
            code: Some("busy".into()),
            message: "agent busy".into(),
        }),
    }));
    assert!(tab.model.toast.is_none());
    assert!(!tab.opening_session());
    assert_eq!(tab.take_busy_refusal().as_deref(), Some("two"));
    assert_eq!(tab.take_busy_refusal(), None);
}

#[test]
fn queued_resume_lists_history_once_when_the_attempt_settles() {
    for success in [true, false] {
        let mut tab = Tab::new(Model::starting(), None);
        tab.opening = Some(("saved".into(), None));
        let lists = |commands: Vec<Command>| {
            commands
                .iter()
                .filter(|c| matches!(c, Command::ListSessions))
                .count()
        };
        assert_eq!(lists(tab.apply(ready("temporary"))), 0);
        tab.apply(Update::Requested {
            command: Command::Resume("saved".into()),
            id: request_id(7),
        });
        let result = if success {
            Ok(json!({"session_id":"saved"}))
        } else {
            Err(dial_client::RpcError {
                code: Some("not_found".into()),
                message: "missing".into(),
            })
        };
        assert_eq!(
            lists(tab.apply(Update::Message(Message::Response {
                id: request_id(7),
                method: "resume".into(),
                result,
            }))),
            1
        );
    }
}

#[test]
fn a_busy_fallback_explains_the_refusal_without_requesting_another_worker() {
    let mut tab = tab("one", false);
    tab.resume_fallback = true;
    tab.opening = Some(("two".into(), None));
    tab.apply(Update::Requested {
        command: Command::Resume("two".into()),
        id: request_id(7),
    });
    tab.apply(Update::Message(Message::Response {
        id: request_id(7),
        method: "resume".into(),
        result: Err(dial_client::RpcError {
            code: Some("busy".into()),
            message: "journal locked".into(),
        }),
    }));
    assert!(!tab.opening_session());
    assert_eq!(tab.take_busy_refusal(), None);
    assert!(
        tab.model
            .toast
            .as_deref()
            .is_some_and(|text| text.contains("journal locked"))
    );
}

#[test]
fn other_refusals_to_open_a_session_still_explain_themselves() {
    let mut tab = tab("one", false);
    tab.opening = Some(("two".into(), None));
    tab.apply(Update::Requested {
        command: Command::Resume("two".into()),
        id: request_id(7),
    });
    tab.apply(Update::Message(Message::Response {
        id: request_id(7),
        method: "resume".into(),
        result: Err(dial_client::RpcError {
            code: Some("not_found".into()),
            message: "no such session".into(),
        }),
    }));
    assert!(tab.model.toast.is_some());
    assert_eq!(tab.take_busy_refusal(), None);
}

#[test]
fn pending_duplicate_keeps_its_worker_when_switching_back_to_the_running_chat() {
    let mut tabs = Tabs::new(tab("working", true));
    let working_worker = tabs.active().id;
    // Hold the new worker before launch so the fork stays queued with no real engine or provider.
    let (release, blocked) = mpsc::channel::<()>();
    tabs.duplicate_session(
        "saved".into(),
        || {
            Some(Engine::spawn_checked(
                move || {
                    let _ = blocked.recv();
                    Err("test worker does not launch a child".into())
                },
                Arc::new(|| {}),
                None,
                false,
            ))
        },
        "unavailable",
    )
    .unwrap();
    let copy_worker = tabs.active().id;
    assert_ne!(copy_worker, working_worker);
    let Route::Switch(index) = tabs.route_resume("working") else {
        panic!("original session no longer has a worker");
    };
    tabs.switch(index);
    assert_eq!(tabs.active().id, working_worker);
    assert!(tabs.active().model.conversation.turn_running());
    assert!(tabs.close_idle().is_empty());

    let copy = tabs.iter_mut().find(|tab| tab.id == copy_worker).unwrap();
    copy.apply(Update::RequestFailed {
        command: Command::ForkSession("saved".into()),
        error: "source disappeared".into(),
    });
    drop(release);
    assert_eq!(tabs.close_idle().pop().unwrap().id, copy_worker);
}

#[test]
fn normal_new_chat_retries_actor_busy_once_without_losing_its_receipt() {
    for (only_if_idle, confirm, code, should_retry) in [
        (false, false, "busy", true),
        (false, true, "busy", true),
        (true, true, "busy", false),
        (false, true, "refused", false),
    ] {
        let mut tabs = Tabs::new(tab("source", false));
        // Keep the source worker's command queue open without launching a process. Updates
        // below model a worker that is busy on a request Desktop does not show as a turn.
        let (stop_guard, stopped) = mpsc::channel::<()>();
        tabs.active_mut().engine = Some(Engine::spawn_checked(
            move || {
                let _ = stopped.recv();
                Err("test worker stopped".into())
            },
            Arc::new(|| {}),
            None,
            false,
        ));
        let id = request_id(2);
        let (reply, receipt) = mpsc::channel();
        let starts = std::cell::Cell::new(0);
        // The new worker stays connecting, so its queue accepts the new session's setup.
        let (_worker_guard, worker_stopped) = mpsc::channel::<()>();
        let worker_stopped = std::sync::Arc::new(std::sync::Mutex::new(worker_stopped));
        let spawn = || {
            starts.set(starts.get() + 1);
            let stopped = worker_stopped.clone();
            Some(Engine::spawn_checked(
                move || {
                    let _ = stopped.lock().unwrap().recv();
                    Err("test worker does not launch a child".into())
                },
                Arc::new(|| {}),
                None,
                false,
            ))
        };
        tabs.start_new_session(
            only_if_idle,
            crate::engine::NewSessionSetup {
                keep_from: Some("source".into()),
                approval: Some("auto".into()),
                ..Default::default()
            },
            &spawn,
            "unavailable",
            confirm.then_some(reply),
        )
        .unwrap();
        drop(stop_guard);
        assert_eq!(starts.get(), 0);
        tabs.active_mut().apply(Update::Requested {
            command: Command::NewSession(Default::default()),
            id,
        });
        tabs.active_mut().apply(Update::Message(Message::Response {
            id,
            method: "new_session".into(),
            result: Err(dial_client::RpcError {
                code: Some(code.into()),
                message: "actor unavailable".into(),
            }),
        }));
        assert_eq!(tabs.active().model.toast.is_none(), should_retry);
        assert_eq!(tabs.retry_busy_refusal(&spawn, true, "unavailable"), None);
        assert_eq!(starts.get(), usize::from(should_retry));
        if should_retry {
            assert_eq!(tabs.get_mut(0).unwrap().session(), Some("source"));
            assert!(tabs.active().session().is_none());
            if confirm {
                assert_eq!(receipt.try_recv(), Err(mpsc::TryRecvError::Empty));
            }
            tabs.active_mut().apply(ready("deferred"));
            tabs.active_mut().apply(Update::Requested {
                command: Command::NewSession(Default::default()),
                id,
            });
            if confirm {
                // Connecting is not the receipt: the session with the kept setup follows it.
                assert_eq!(receipt.try_recv(), Err(mpsc::TryRecvError::Empty));
            }
            tabs.active_mut()
                .apply(Update::Message(Message::Event(Event {
                    kind: "active_session".into(),
                    body: json!({"session_id": "fresh"}),
                })));
            tabs.active_mut().apply(Update::Message(Message::Response {
                id,
                method: "new_session".into(),
                result: Ok(json!({"session_id": "fresh"})),
            }));
            assert_eq!(tabs.active().session(), Some("fresh"));
            if confirm {
                assert_eq!(receipt.try_recv(), Ok(Ok("fresh".into())));
            }
            assert_eq!(tabs.retry_busy_refusal(&spawn, true, "unavailable"), None);
            assert_eq!(starts.get(), 1);
        } else {
            assert_eq!(tabs.active().session(), Some("source"));
            assert_eq!(receipt.try_recv(), Ok(Err("actor unavailable".into())));
        }
    }
}

#[test]
fn a_new_chat_keeps_only_the_setup_its_kind_of_start_asks_for() {
    let mut source = tab("source", false);
    source.model.approval = Some("auto".into());
    let unrelated = source.new_session_setup(false, true);
    assert_eq!(unrelated.keep_from.as_deref(), Some("source"));
    assert!(!unrelated.keep_folders && !unrelated.plan_mode);
    assert_eq!(unrelated.approval, None);
    let cleared = source.new_session_setup(true, true);
    assert_eq!(cleared.keep_from.as_deref(), Some("source"));
    assert!(cleared.keep_folders && cleared.plan_mode);
    assert_eq!(cleared.approval.as_deref(), Some("auto"));

    // An unused chat has no journal for another worker to read; the rest still applies.
    let elsewhere = source.setup_for_worker(cleared.clone());
    assert_eq!(elsewhere.keep_from, None);
    assert!(!elsewhere.keep_folders && elsewhere.plan_mode);
    let used = tab("source", true);
    let kept = used.setup_for_worker(cleared);
    assert_eq!(kept.keep_from.as_deref(), Some("source"));
    assert!(kept.keep_folders);
}

#[test]
fn a_scoped_call_reaches_only_the_session_shown_with_no_switch_queued() {
    for (expected, switch_queued, allowed) in [
        (Some("s1"), false, true),
        (Some("s2"), false, false),
        (None, false, false),
        (Some("s1"), true, false),
    ] {
        let mut shown = tab("s1", false);
        shown.opening = switch_queued.then(|| ("s2".to_owned(), None));
        assert_eq!(
            shown.check_scope(expected).is_ok(),
            allowed,
            "expected {expected:?}, switch queued {switch_queued}"
        );
    }
}

fn show_question(tab: &mut Tab, seq: u64, generation: u64) -> QuestionRef {
    tab.apply(Update::Message(Message::Event(Event {
        kind: "question".into(),
        body: json!({"seq": seq, "request": {
            "question_id": "q1", "generation": generation, "session_id":"s1",
            "questions":[{"id":"a", "question":"Remote?"}]
        }}),
    })));
    tab.open_question().unwrap()
}

fn reply_to_presentation(tab: &mut Tab, id: u64, value: serde_json::Value) {
    tab.apply(Update::Message(Message::Response {
        id: request_id(id),
        method: "question_presented".into(),
        result: Ok(value),
    }));
}

#[test]
fn questions_are_acknowledged_once_then_answered() {
    let mut tab = tab("s1", false);
    let question = show_question(&mut tab, 2, 1);
    let answer = || Command::AnswerQuestion {
        question: question.clone(),
        kind: "cancel".into(),
        results: vec![],
    };
    let locked = "Dial has not acknowledged this question's presentation";
    assert_eq!(tab.submit_answer(answer()).unwrap_err(), locked);
    assert_eq!(
        tab.present_question(&question).unwrap_err(),
        "Dial is not connected"
    );

    let (sender, mut first) = tauri::async_runtime::channel(1);
    tab.presentation = Some(Presentation::Pending {
        question: question.clone(),
        request: None,
        waiters: vec![sender],
    });
    let mut second = tab.present_question(&question).unwrap().unwrap();
    assert_eq!(
        tab.submit_answer(answer()).unwrap_err(),
        locked,
        "enqueue alone must not unlock answers"
    );
    tab.apply(Update::Requested {
        command: Command::QuestionPresented(question.clone()),
        id: request_id(10),
    });
    reply_to_presentation(&mut tab, 9, json!({"presented":true}));
    assert_eq!(tab.submit_answer(answer()).unwrap_err(), locked);
    assert!(first.try_recv().is_err());
    reply_to_presentation(&mut tab, 10, json!({"presented":true}));
    assert_eq!(first.try_recv().unwrap(), Ok(()));
    assert_eq!(second.try_recv().unwrap(), Ok(()));
    assert!(tab.present_question(&question).unwrap().is_none());
    assert_eq!(
        tab.submit_answer(answer()).unwrap_err(),
        "Dial is not connected",
        "a confirmed answer reaches submission"
    );
    let replacement = show_question(&mut tab, 3, 2);
    assert!(tab.submit_answer(answer()).is_err());
    assert_eq!(
        tab.submit_answer(Command::AnswerQuestion {
            question: replacement,
            kind: "cancel".into(),
            results: vec![]
        })
        .unwrap_err(),
        locked
    );
}

#[test]
fn a_late_presentation_cannot_unlock_a_replacement_question() {
    let mut tab = tab("s1", false);
    let old = show_question(&mut tab, 2, 1);
    let (sender, mut old_receipt) = tauri::async_runtime::channel(1);
    tab.presentation = Some(Presentation::Pending {
        question: old,
        request: Some(request_id(3)),
        waiters: vec![sender],
    });
    let current = show_question(&mut tab, 3, 2);
    assert_eq!(
        old_receipt.try_recv().unwrap(),
        Err("That question is no longer open".into())
    );
    let (sender, mut receipt) = tauri::async_runtime::channel(1);
    tab.presentation = Some(Presentation::Pending {
        question: current,
        request: Some(request_id(4)),
        waiters: vec![sender],
    });
    reply_to_presentation(&mut tab, 3, json!({"presented":true}));
    assert!(receipt.try_recv().is_err());
    reply_to_presentation(&mut tab, 4, json!({"presented":"true"}));
    assert_eq!(
        receipt.try_recv().unwrap(),
        Err("Dial did not confirm question presentation".into())
    );
    assert!(tab.presentation.is_none());
}

#[test]
fn closing_or_disconnecting_settles_pending_question_presentation() {
    for update in [
        Update::Message(Message::Event(Event {
            kind: "question_closed".into(),
            body: json!({"seq":3, "question_id":"q1", "outcome":"cancelled"}),
        })),
        Update::Message(Message::Disconnected {
            outstanding: vec![],
        }),
    ] {
        let mut tab = tab("s1", false);
        let question = show_question(&mut tab, 2, 1);
        let (sender, mut receipt) = tauri::async_runtime::channel(1);
        tab.presentation = Some(Presentation::Pending {
            question,
            request: Some(request_id(4)),
            waiters: vec![sender],
        });
        tab.apply(update);
        assert!(receipt.try_recv().unwrap().is_err());
        assert!(tab.presentation.is_none());
        reply_to_presentation(&mut tab, 4, json!({"presented":true}));
        assert!(tab.presentation.is_none());
    }
}

#[test]
fn a_busy_refused_tool_registration_is_sent_again_before_the_prompt() {
    use crate::engine::RpcFailure;
    let busy = || {
        Err(RpcFailure::Coded {
            code: "busy".into(),
            message: "agent busy; use steer, abort or approve".into(),
        })
    };
    let answered = |answer: Result<serde_json::Value, RpcFailure>| {
        let (tx, rx) = mpsc::channel();
        tx.send(answer).unwrap();
        rx
    };
    // (first answer, retry answer, retries, registered afterwards)
    let cases: [(&str, _, Option<Result<_, RpcFailure>>, usize, bool); 6] = [
        (
            "applied",
            Ok(json!({"tools": ["identity_manage"]})),
            None,
            0,
            true,
        ),
        ("busy, then applied", busy(), Some(Ok(json!({}))), 1, true),
        ("busy twice", busy(), Some(busy()), 1, false),
        (
            "plain busy message",
            Err(RpcFailure::Message("agent busy".into())),
            Some(Ok(json!({}))),
            1,
            true,
        ),
        (
            "already registered is final",
            Err(RpcFailure::Message(
                "host tools are already registered for this process".into(),
            )),
            None,
            0,
            true,
        ),
        (
            "an unsupported engine is final",
            Err(RpcFailure::Coded {
                code: "unsupported".into(),
                message: "set_host_tools".into(),
            }),
            None,
            0,
            true,
        ),
    ];
    for (label, first, retry, retries, registered) in cases {
        let mut tab = Tab::new(Model::starting(), None);
        tab.registering_host_tools(answered(first));
        let mut calls = 0;
        let mut retry = retry;
        let ok = tab.settle_host_tools_with(|_| {
            calls += 1;
            retry.take().map(answered)
        });
        assert_eq!((calls, ok), (retries, registered), "{label}");
        // The pending registration is consumed; a later prompt does not wait or retry again.
        assert!(tab.settle_host_tools_with(|_| panic!("{label}: retried twice")));
    }
}

fn change(method: &'static str, params: serde_json::Value) -> Command {
    Command::ChangeSession {
        session_id: "one".into(),
        method,
        params,
    }
}

fn effort(level: &str) -> Command {
    Command::SetThinking {
        session_id: "one".into(),
        level: level.into(),
    }
}

fn respond(tab: &mut Tab, id: u64, method: &str, error: Option<&str>) -> Vec<Command> {
    let result = match error {
        None => Ok(json!({})),
        Some(code) => Err(dial_client::RpcError {
            code: Some(code.into()),
            message: "refused".into(),
        }),
    };
    tab.apply(Update::Message(Message::Response {
        id: request_id(id),
        method: method.into(),
        result,
    }))
}

#[test]
fn an_effort_picked_during_a_turn_shows_at_once_and_applies_when_it_ends() {
    let mut tab = tab("one", true);
    assert_eq!(tab.pending_changes(), None);
    let (now, mut receipt) = tab.queue_edit(effort("high")).unwrap();
    assert_eq!(now, None);
    assert_eq!(
        tab.pending_changes().unwrap().thinking.as_deref(),
        Some("high")
    );

    let follow = respond(&mut tab, 1, "send", None);
    assert!(follow.contains(&effort("high")));
    assert_eq!(
        tab.pending_changes().unwrap().thinking.as_deref(),
        Some("high")
    );
    assert!(receipt.try_recv().is_err());
}

#[test]
fn session_changes_wait_in_order_and_only_a_matching_one_is_replaced() {
    let mut tab = tab("one", true);
    let vibe = |on: bool| change("set_mode", json!({"mode": "vibe", "enabled": on}));
    let (_, mut first) = tab.queue_edit(vibe(true)).unwrap();
    let (_, mut plan) = tab
        .queue_edit(change("plan", json!({"enabled": true})))
        .unwrap();
    let (_, _last) = tab.queue_edit(vibe(false)).unwrap();
    assert_eq!(first.try_recv().unwrap(), Ok(false));
    let shown = tab.pending_changes().unwrap().changes;
    assert_eq!(
        shown.iter().map(|c| c.method).collect::<Vec<_>>(),
        ["plan", "set_mode"]
    );
    assert_eq!(shown[1].params["enabled"], false);

    assert!(tab.cancel_edit(&change("plan", json!({"enabled": true}))));
    assert!(!tab.cancel_edit(&change("plan", json!({"enabled": true}))));
    assert_eq!(plan.try_recv().unwrap(), Ok(false));
    assert!(respond(&mut tab, 1, "send", None).contains(&vibe(false)));
}

#[test]
fn a_queued_change_never_reaches_another_session() {
    let mut tab = tab("one", true);
    let foreign = Command::ChangeSession {
        session_id: "two".into(),
        method: "plan",
        params: json!({"enabled": true}),
    };
    assert!(tab.queue_edit(foreign).is_err());
    assert_eq!(tab.pending_changes(), None);
}

#[test]
fn a_disconnect_drops_what_was_waiting() {
    let mut tab = tab("one", true);
    let (_, mut receipt) = tab.queue_edit(effort("high")).unwrap();
    tab.apply(Update::Message(Message::Disconnected {
        outstanding: vec![],
    }));
    assert!(receipt.try_recv().is_err());
    assert_eq!(tab.pending_changes(), None);
}
