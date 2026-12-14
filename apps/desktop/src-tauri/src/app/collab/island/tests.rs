use super::*;
use crate::app::{Model, Preview, Source, project_tests::test_shared};
use dial_client::{Event, Message};
use serde_json::json;
use std::path::Path;

#[test]
fn only_accepted_wakes_surface_and_playback_outlives_thinking() {
    let shared = test_shared(Source::Preview(Preview::Empty));
    let mut inner = shared.lock();
    let mut chats = Chats::default();
    let Inner {
        sessions, island, ..
    } = &mut *inner;
    let tab = sessions.tabs_mut().active_mut();
    tab.model.conversation.load_history(Some("wake"), &[]);
    chats.tab = tab.id;
    let wake = Update::Message(Message::Event(Event {
        kind: "live_wake".into(),
        body: json!({"active":true, "session_id":"wake"}),
    }));
    island.observe(&chats, tab, &wake);
    assert!(island.target.is_none());
    tab.model.voice.phase = Phase::Listening;
    tab.model.voice.listening = true;
    tab.model.voice.wake_word = true;
    for (session, text) in [("wrong", "hello"), ("wake", "")] {
        island.observe(
            &chats,
            tab,
            &Update::Message(Message::Event(Event {
                kind: "live_transcript".into(),
                body: json!({"utterance_id":1, "session_id":session, "text":text}),
            })),
        );
        assert!(island.target.is_none());
    }
    island.observe(&chats, tab, &wake);
    tab.model.voice.wake_changed(true);
    let listening = refresh(&mut inner).unwrap().unwrap();
    assert_eq!(listening.stage, Stage::Listening);
    inner
        .sessions
        .tabs_mut()
        .active_mut()
        .model
        .voice
        .preview_wake(1, "go here");
    let preview = refresh(&mut inner).unwrap().unwrap();
    assert_eq!(preview.generation, listening.generation);
    assert_eq!(preview.preview.as_deref(), Some("go here"));
    let Inner {
        sessions, island, ..
    } = &mut *inner;
    let tab = sessions.tabs_mut().active_mut();
    tab.model.voice.wake_changed(false);
    island.observe(
        &chats,
        tab,
        &Update::Message(Message::Event(Event {
            kind: "live_transcript".into(),
            body: json!({"utterance_id":1, "session_id":"wake", "text":"private words"}),
        })),
    );
    tab.model.voice.transcript(1, "private words");
    let thinking = refresh(&mut inner).unwrap().unwrap();
    assert_eq!(thinking.title, chats.title());
    assert_eq!(thinking.stage, Stage::Thinking);
    assert_eq!(thinking.preview, None);
    assert!(!act(&mut inner, listening.generation, true));
    let voice = &mut inner.sessions.tabs_mut().active_mut().model.voice;
    voice.speech_queue_changed(1);
    voice.turn_done(1, Ok(&json!({})));
    assert_eq!(refresh(&mut inner).unwrap().unwrap().stage, Stage::Speaking);
    inner
        .sessions
        .tabs_mut()
        .active_mut()
        .model
        .voice
        .speech_queue_changed(-1);
    assert!(refresh(&mut inner).unwrap().is_none());
}

#[test]
fn click_follows_the_receiving_tab_not_the_current_selection_and_dismiss_never_aborts() {
    let shared = test_shared(Source::Preview(Preview::Empty));
    shared.open(Path::new("/projects/first")).unwrap();
    let mut inner = shared.lock();
    let mut tab = Tab::new(Model::default(), None);
    tab.model.conversation.load_history(Some("target"), &[]);
    tab.model.conversation.push_user("still working", 0);
    let id = tab.id;
    inner.island.accept(&tab, "Ada".into());
    inner.sessions.tabs_mut().add_background(tab);
    let generation = refresh(&mut inner).unwrap().unwrap().generation;
    assert!(act(&mut inner, generation, true));
    assert_eq!(inner.sessions.tabs().active().id, id);
    let Inner {
        sessions, island, ..
    } = &mut *inner;
    island.accept(sessions.tabs().active(), "Ada".into());
    let generation = refresh(&mut inner).unwrap().unwrap().generation;
    assert!(act(&mut inner, generation, false));
    assert!(refresh(&mut inner).unwrap().is_none());
    assert!(
        inner
            .sessions
            .tabs()
            .active()
            .model
            .conversation
            .turn_running()
    );
    let Inner {
        sessions, island, ..
    } = &mut *inner;
    island.accept(sessions.tabs().active(), "Ada".into());
    let generation = refresh(&mut inner).unwrap().unwrap().generation;
    drop(inner);
    shared.open(Path::new("/projects/second")).unwrap();
    let mut inner = shared.lock();
    assert!(!act(&mut inner, generation, true));
    assert!(refresh(&mut inner).unwrap().is_none());
}
