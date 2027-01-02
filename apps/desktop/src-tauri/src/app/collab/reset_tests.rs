use super::*;
use crate::app::{SelectedEngine, Source, project_tests::test_shared};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

#[test]
#[ignore = "requires DIAL_TEST_ENGINE pointing to a built Engine"]
fn reset_replaces_the_selected_chat_and_deletes_only_the_requested_journals() {
    let program = PathBuf::from(std::env::var_os("DIAL_TEST_ENGINE").unwrap());
    let fixture = tempfile::tempdir().unwrap();
    let project = fixture.path().join("project");
    let home = fixture.path().join("dial-home");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&home).unwrap();
    fs::write(home.join("config.toml"), "model = ''\nintegrations = []\n").unwrap();
    let mut shared = test_shared(Source::Engine {
        program: program.clone(),
        origin: launcher::EngineOrigin::Flag,
        args: vec![],
    });
    shared.home = Some(fixture.path().to_str().unwrap().to_owned());
    shared.dial_home = Some(home.clone());
    *shared.selected.lock().unwrap() = Some(SelectedEngine {
        program,
        browser_warning: None,
    });
    let (wake, events) = mpsc::channel();
    *shared.wake.lock().unwrap() = wake;
    shared.open(&project).unwrap();
    let root = shared.root().unwrap();
    let root = root.to_str().unwrap();
    let binding = shared.lock().collab_chats[root].binding.clone().unwrap();
    let until = |get: &dyn Fn(&Inner) -> Option<String>| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let (result, closed) = {
                let mut inner = shared.lock();
                let (_, closed, _, _) =
                    shared.drain_sessions(&mut inner, None, None, None, &|_| {});
                (get(&inner), closed)
            };
            drop(closed);
            if let Some(result) = result {
                return result;
            }
            events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
    };
    let ordinary = until(&|inner| inner.sessions.tabs().active().session().map(str::to_owned));
    let wait_for_companion = || {
        until(&|inner| {
            let chat = &inner.collab_chats[root];
            chat.matches(inner.sessions.tabs().active())
                .then(|| chat.session.clone())
                .flatten()
        })
    };
    let rpc = |engine: &super::super::Engine, method, params| {
        engine
            .rpc(method, params)
            .unwrap()
            .recv_timeout(Duration::from_secs(20))
            .unwrap()
            .unwrap()
    };
    let delegated_engine = shared
        .spawn_companion(Path::new(root), "conversation")
        .unwrap();
    let delegated = rpc(&delegated_engine, "state", serde_json::json!({}))["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    drop(delegated_engine);
    route(&shared, root, Request::Open).unwrap();
    let original = wait_for_companion();
    assert_eq!(read_binding(&binding).unwrap(), Some(original.clone()));
    {
        let mut inner = shared.lock();
        let chat = inner.collab_chats.get_mut(root).unwrap();
        chat.own(&delegated);
        let mut mind = Mind::open(&binding.with_extension("mind.sqlite")).unwrap();
        mind.add_note("project", "remember this", 1).unwrap();
        chat.mind = Some(mind);
    }
    let list = || {
        let inner = shared.lock();
        let engine = inner.sessions.tabs().active().engine.as_ref().unwrap();
        rpc(
            engine,
            "list_sessions",
            serde_json::json!({"include_empty":true}),
        )["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["session_id"].as_str().unwrap().to_owned())
            .collect::<BTreeSet<_>>()
    };
    let initial_journals = list();
    for id in [&ordinary, &original, &delegated] {
        assert!(initial_journals.contains(id), "{id}");
    }

    let clear = |scope, expected: Option<&str>| {
        let reset = reset(&shared, root, scope, expected).unwrap();
        assert!(!reset.retired.is_empty());
        let replacement = wait_for_companion();
        assert!(
            lock_binding(&binding).is_err(),
            "reset still holds the binding reservation"
        );
        assert_eq!(read_binding(&binding).unwrap(), Some(replacement.clone()));
        let (deleted, failure) =
            delete_reset_journals(reset.retired, reset.ids, reset.cleanup.unwrap());
        finish_reset(&shared, root, &reset.slot, &deleted, failure).unwrap();
        let inner = shared.lock();
        assert!(
            inner
                .sessions
                .tabs()
                .active()
                .model
                .conversation
                .entries()
                .is_empty()
        );
        replacement
    };
    let replacement = clear(ResetScope::Transcript, Some(&original));
    assert_ne!(original, replacement);
    assert_eq!(
        shared
            .lock()
            .collab_chats
            .get_mut(root)
            .unwrap()
            .mind_view()
            .notes
            .len(),
        1
    );
    let mut expected = initial_journals;
    expected.remove(&original);
    expected.insert(replacement.clone());
    assert_eq!(list(), expected);

    let fresh = clear(ResetScope::All, None);
    assert_ne!(fresh, replacement);
    let reopened = Mind::open(&binding.with_extension("mind.sqlite")).unwrap();
    assert!(reopened.board().unwrap().notes.is_empty());
    assert!(read_owned(&owned_path(&binding)).is_empty());
    expected.remove(&replacement);
    expected.remove(&delegated);
    expected.insert(fresh);
    assert_eq!(list(), expected);
}

#[test]
#[ignore = "requires DIAL_TEST_ENGINE pointing to a built Engine"]
fn deleting_a_companion_retires_its_tab_and_cleans_only_its_storage() {
    let program = PathBuf::from(std::env::var_os("DIAL_TEST_ENGINE").unwrap());
    let fixture = tempfile::tempdir().unwrap();
    let project = fixture.path().join("project");
    let home = fixture.path().join("dial-home");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&home).unwrap();
    fs::write(home.join("config.toml"), "model = ''\nintegrations = []\n").unwrap();
    let mut shared = test_shared(Source::Engine {
        program: program.clone(),
        origin: launcher::EngineOrigin::Flag,
        args: vec![],
    });
    shared.home = Some(fixture.path().to_str().unwrap().to_owned());
    shared.dial_home = Some(home);
    *shared.selected.lock().unwrap() = Some(SelectedEngine {
        program,
        browser_warning: None,
    });
    let (wake, events) = mpsc::channel();
    *shared.wake.lock().unwrap() = wake;
    shared.open(&project).unwrap();
    let root = shared.root().unwrap();
    let root = root.to_str().unwrap();
    let wait_for_session = || {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let (session, closed) = {
                let mut inner = shared.lock();
                let (_, closed, _, _) =
                    shared.drain_sessions(&mut inner, None, None, None, &|_| {});
                let active = inner.sessions.tabs().active();
                let session = (!active.protects_work())
                    .then(|| active.session().map(str::to_owned))
                    .flatten();
                (session, closed)
            };
            drop(closed);
            if let Some(session) = session {
                return session;
            }
            events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
    };
    let ordinary = wait_for_session();
    route(&shared, root, Request::Open).unwrap();
    let original = wait_for_session();
    assert_ne!(ordinary, original);
    let (binding, deletion) = {
        let mut inner = shared.lock();
        let Inner {
            sessions,
            collab_chats,
            ..
        } = &mut *inner;
        let tabs = sessions.tabs_mut();
        let chats = collab_chats.get_mut(root).unwrap();
        let binding = chats.binding.clone().unwrap();
        assert_eq!(
            read_binding(&binding).unwrap().as_deref(),
            Some(original.as_str())
        );
        chats.own(&original);
        assert!(owned_path(&binding).is_file());
        let mut mind = Mind::open(&binding.with_extension("mind.sqlite")).unwrap();
        mind.add_note("project", "delete this", 1).unwrap();
        chats.mind = Some(mind);
        chats.wake_handoff = Some(1);
        assert!(prepare_chat_delete(&shared, root, tabs, chats).is_err());
        chats.wake_handoff = None;
        let plan = prepare_chat_delete(&shared, root, tabs, chats).unwrap();
        assert!(
            chats
                .change(
                    home_of(&shared),
                    root,
                    "1",
                    chats::Action::Delete,
                    Some("1"),
                    Some("Companion chat")
                )
                .unwrap()
        );
        assert_ne!(chats.selected_id(), "1");
        drop(chats.take_removed("1").unwrap());
        // Exercise the retirement fallback used when the replacement cannot open.
        let deletion = plan.retire(tabs);
        assert_eq!(deletion.1.len(), 1);
        assert!(!tabs.iter().any(|tab| tab.owns(&original)));
        (binding, deletion)
    };
    let (deleted, failure) = cleanup_deleted_chat(deletion);
    assert_eq!(failure, None);
    assert_eq!(deleted, std::slice::from_ref(&original));
    finish_reset(&shared, root, "1", &deleted, None).unwrap();
    for path in [
        binding.clone(),
        owned_path(&binding),
        binding.with_extension("mind.sqlite"),
    ] {
        assert!(!path.exists());
    }
    route(&shared, root, Request::Open).unwrap();
    let replacement = wait_for_session();
    assert_ne!(replacement, original);
    let inner = shared.lock();
    let engine = inner.sessions.tabs().active().engine.as_ref().unwrap();
    let listed = engine
        .rpc("list_sessions", serde_json::json!({"include_empty": true}))
        .unwrap()
        .recv_timeout(Duration::from_secs(20))
        .unwrap()
        .unwrap();
    let list = listed["sessions"].as_array().unwrap();
    let contains = |id: &str| list.iter().any(|item| item["session_id"] == id);
    assert!(contains(&ordinary));
    assert!(contains(&replacement));
    assert!(!contains(&original));
}

#[test]
#[ignore = "requires DIAL_TEST_ENGINE pointing to a built Engine"]
fn real_jobs_that_finish_fail_or_need_approval_each_wake_companion_once() {
    use serde_json::{Value, json};
    use std::io::{BufRead, BufReader, Read, Write};
    const WAKE: &str = "This is an automatic update, not a message from the user.";
    const ASK: &str = "Start the three fixture jobs";

    let program = PathBuf::from(std::env::var_os("DIAL_TEST_ENGINE").unwrap());
    let fixture = tempfile::tempdir().unwrap();
    let project = fixture.path().join("project");
    let home = fixture.path().join("dial-home");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&home).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    fs::write(home.join("config.toml"), format!(
        "model = 'scripted'\napproval = 'ask'\nintegrations = []\n[assistance]\ncompact_tools = false\n[improve]\nenabled = false\n[verification]\nenabled = false\n[endpoint]\nbase_url = 'http://{}/v1'\n",
        listener.local_addr().unwrap(),
    )).unwrap();
    // Jobs run side by side, so answer by conversation rather than in a fixed order.
    let (observed, wakes) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut first, mut length) = (String::new(), 0);
            reader.read_line(&mut first).unwrap();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let mut respond = |status: &str, kind: &str, body: &str| {
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            };
            if !first.starts_with("POST /v1/chat/completions ") {
                respond("404 Not Found", "text/plain", "");
                continue;
            }
            let request: Value = serde_json::from_slice(&body).unwrap();
            let all = request["messages"].to_string();
            let delta = if all.contains(ASK) {
                let wake = request["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .rev()
                    .map(|message| message["content"].to_string())
                    .find(|text| text.contains(WAKE));
                match wake {
                    Some(wake) => {
                        observed.send(wake).unwrap();
                        json!({"content":"Here is the news."})
                    }
                    None => {
                        let plan = json!({"action":"delegate","delegate":[
                            {"goal":"Finish job","prompt":"FIXTURE-FINISH"},
                            {"goal":"Fail job","prompt":"FIXTURE-FAIL"},
                            {"goal":"Approval job","prompt":"FIXTURE-APPROVAL"},
                        ]});
                        json!({"content":format!("On it.\n```collab\n{plan}\n```")})
                    }
                }
            } else if all.contains("FIXTURE-FAIL") {
                let error =
                    json!({"error":{"message":"fixture refusal","type":"invalid_request_error"}});
                respond("400 Bad Request", "application/json", &error.to_string());
                continue;
            } else if all.contains("FIXTURE-APPROVAL") {
                json!({"tool_calls":[{"index":0,"id":"write-fixture","type":"function","function":{
                    "name":"write","arguments":json!({"path":"never.txt","content":"no"}).to_string()
                }}]})
            } else {
                json!({"content":"Fixture work is finished."})
            };
            let finish = if delta["tool_calls"].is_array() {
                "tool_calls"
            } else {
                "stop"
            };
            if request["stream"] == true {
                let chunk = json!({"choices":[{"index":0,"delta":delta,"finish_reason":finish}]});
                respond(
                    "200 OK",
                    "text/event-stream",
                    &format!("data: {chunk}\n\ndata: [DONE]\n\n"),
                );
            } else {
                let reply = json!({"choices":[{"message":delta,"finish_reason":finish}]});
                respond("200 OK", "application/json", &reply.to_string());
            }
        }
    });

    let mut shared = test_shared(Source::Engine {
        program: program.clone(),
        origin: launcher::EngineOrigin::Flag,
        args: vec![],
    });
    shared.home = Some(fixture.path().to_str().unwrap().to_owned());
    shared.dial_home = Some(home);
    *shared.selected.lock().unwrap() = Some(SelectedEngine {
        program,
        browser_warning: None,
    });
    let (wake, events) = mpsc::channel();
    *shared.wake.lock().unwrap() = wake;
    shared.open(&project).unwrap();
    let root = shared.root().unwrap();
    let root = root.to_str().unwrap();
    let pump = |limit: Duration, done: &mut dyn FnMut(&mut Inner) -> bool| {
        let deadline = Instant::now() + limit;
        loop {
            let (finished, closed) = {
                let mut inner = shared.lock();
                let (_, closed, _, _) =
                    shared.drain_sessions(&mut inner, None, None, None, &|_| {});
                (done(&mut inner), closed)
            };
            drop(closed);
            if finished || Instant::now() >= deadline {
                return finished;
            }
            let _ = events.recv_timeout(Duration::from_millis(100));
        }
    };
    let ready = Duration::from_secs(40);
    assert!(pump(ready, &mut |inner| {
        let tab = inner.sessions.tabs().active();
        tab.session().is_some() && !tab.protects_work()
    }));
    route(&shared, root, Request::Open).unwrap();
    assert!(pump(ready, &mut |inner| {
        let tab = inner.sessions.tabs().active();
        inner.collab_chats[root].matches(tab) && tab.model.can_send()
    }));
    route(
        &shared,
        root,
        Request::Send(Box::new(Command::Send {
            text: ASK.into(),
            images: vec![],
            live: None,
            inline_images: vec![],
            media: vec![],
            type_context: None,
            client_context: None,
            identity_context: None,
        })),
    )
    .unwrap();

    let mut told = Vec::new();
    let goals = ["Finish job", "Fail job", "Approval job"];
    let complete = pump(Duration::from_secs(90), &mut |_| {
        told.extend(wakes.try_iter());
        goals
            .iter()
            .all(|goal| told.iter().any(|wake: &String| wake.contains(goal)))
    });
    let states = |inner: &mut Inner| {
        let chat = inner.collab_chats.get_mut(root).unwrap();
        let mut rows: Vec<_> = chat
            .mind_view()
            .delegations
            .iter()
            .map(|item| (item.goal.clone(), item.state.clone()))
            .collect();
        rows.sort();
        rows
    };
    let rows = states(&mut shared.lock());
    assert!(complete, "{rows:?}\n{told:#?}");
    let expected = [
        ("Approval job", "needs_approval"),
        ("Fail job", "failed"),
        ("Finish job", "done"),
    ]
    .map(|(goal, state)| (goal.to_owned(), state.to_owned()));
    assert_eq!(rows, expected);
    assert!(told.len() <= goals.len(), "{told:#?}");

    // Companion's own replies are not news, and nothing is told twice.
    let before = told.len();
    pump(Duration::from_secs(8), &mut |_| false);
    told.extend(wakes.try_iter());
    assert_eq!(told.len(), before, "{told:#?}");
    assert_eq!(states(&mut shared.lock()), expected);
    assert!(
        !project.join("never.txt").exists(),
        "a wake approved a write"
    );
}
