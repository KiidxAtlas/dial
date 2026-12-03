use serde_json::json;
use std::io::Write;

/// `OverlayEvent` has no `PartialEq`; tests compare a stable tag instead.
fn tag(event: OverlayEvent) -> String {
    match event {
        OverlayEvent::None => "none".into(),
        OverlayEvent::Close => "close".into(),
        OverlayEvent::Action(action) => format!("action:{action}"),
        _ => "other".into(),
    }
}

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend, text::Line};

use super::*;
use crate::ui::{status::StatusData, theme::Theme};

fn record(value: &Value) -> String {
    format!("{}\n", json!({"type": "message", "message": value}))
}

fn append(path: &Path, text: &str) {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

fn agent(status: AgentStatus) -> AgentEntry {
    AgentEntry {
        id: "w1".into(),
        name: "scout".into(),
        agent: "scout".into(),
        task: "find the bug".into(),
        status,
        ..AgentEntry::default()
    }
}

fn viewer(entry: Option<usize>, from_hub: bool) -> SubagentViewer {
    SubagentViewer::new(
        "w1".into(),
        "s1".into(),
        entry,
        from_hub,
        UiConfig::default(),
        Instant::now(),
    )
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn type_text(viewer: &mut SubagentViewer, keys: &Keymap, text: &str) {
    for c in text.chars() {
        viewer.key(&key(KeyCode::Char(c)), keys, Instant::now());
    }
}

#[test]
fn tail_applies_appended_records_and_waits_for_the_newline() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("child.jsonl");
    append(&path, &record(&json!({"role": "user", "content": "first"})));
    let mut conversation = Conversation::default();
    assert!(conversation.follow(&path));
    assert_eq!(conversation.entries.len(), 1);
    assert!(!conversation.follow(&path), "nothing new");

    // A record still being written has no newline yet and must not be applied.
    append(
        &path,
        "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"sec",
    );
    assert!(!conversation.follow(&path));
    assert_eq!(conversation.entries.len(), 1);

    append(&path, "ond\"}}\n");
    assert!(conversation.follow(&path));
    assert_eq!(conversation.entries.len(), 2);
    assert_eq!(
        conversation.entries[1], 1,
        "second user turn starts after the first block"
    );
}

#[test]
fn a_long_transcript_is_replayed_over_bounded_polls() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("child.jsonl");
    // Each record is ~1 MiB, so six of them exceed one poll's chunk.
    let line = record(&json!({"role": "user", "content": "x".repeat(1 << 20)}));
    for _ in 0..6 {
        append(&path, &line);
    }
    let mut conversation = Conversation::default();
    assert!(conversation.follow(&path));
    assert!(conversation.entries.len() < 6, "first poll is bounded");
    assert!(conversation.is_behind());
    while conversation.is_behind() {
        assert!(conversation.follow(&path));
    }
    assert_eq!(conversation.entries.len(), 6);
    assert!(!conversation.follow(&path), "nothing new");

    // One record longer than the chunk is still read whole rather than stalling.
    append(
        &path,
        &record(&json!({"role": "user", "content": "y".repeat(5 << 20)})),
    );
    assert!(conversation.follow(&path));
    assert_eq!(conversation.entries.len(), 7);
    assert!(!conversation.is_behind());
}

#[test]
fn tail_is_incremental_and_reloads_on_truncation_replacement_and_rewrite() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("child.jsonl");
    let message = |text: &str| record(&json!({"role": "user", "content": text}));
    append(&path, &message("alpha"));
    let mut conversation = Conversation::default();
    assert!(conversation.follow(&path));
    let offset = conversation.offset;
    assert_eq!(offset, fs::metadata(&path).unwrap().len());

    // Append: only the new record is applied and the offset advances past it.
    append(&path, &message("beta"));
    assert!(conversation.follow(&path));
    assert_eq!(conversation.entries.len(), 2);
    assert_eq!(conversation.offset, fs::metadata(&path).unwrap().len());
    assert!(!conversation.follow(&path), "nothing new");

    // Truncation to a shorter file replays from the start.
    let before = conversation.revision();
    fs::write(&path, message("x")).unwrap();
    assert!(conversation.follow(&path));
    assert_eq!(conversation.entries.len(), 1);
    assert!(conversation.revision() > before);

    // Replacement by a new inode that is longer than the old offset.
    let replacement = dir.path().join("replacement.jsonl");
    fs::write(
        &replacement,
        format!("{}{}", message("one"), message("two")),
    )
    .unwrap();
    fs::rename(&replacement, &path).unwrap();
    assert!(conversation.follow(&path));
    assert_eq!(conversation.entries.len(), 2);

    // In-place rewrite that keeps the size: the leading bytes change, so it reloads.
    fs::write(&path, format!("{}{}", message("uno"), message("dos"))).unwrap();
    assert!(conversation.follow(&path));
    assert_eq!(conversation.entries.len(), 2);
    assert!(!conversation.follow(&path), "stable after the reload");
}

#[test]
fn tail_holds_a_partial_line_until_its_newline_arrives() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("child.jsonl");
    append(&path, &record(&json!({"role": "user", "content": "one"})));
    let mut conversation = Conversation::default();
    assert!(conversation.follow(&path));
    let complete = conversation.offset;
    append(
        &path,
        "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"tw",
    );
    assert!(!conversation.follow(&path), "partial line is held");
    assert_eq!(
        conversation.offset, complete,
        "offset stays at the last complete line"
    );
    append(&path, "o\"}}\n");
    assert!(conversation.follow(&path));
    assert_eq!(conversation.entries.len(), 2);
    assert!(conversation.offset > complete);
}

#[test]
fn tail_replays_from_the_start_when_the_file_shrinks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("child.jsonl");
    append(&path, &record(&json!({"role": "user", "content": "a"})));
    append(&path, &record(&json!({"role": "user", "content": "b"})));
    let mut conversation = Conversation::default();
    conversation.follow(&path);
    assert_eq!(conversation.entries.len(), 2);
    let before = conversation.revision();

    fs::write(&path, record(&json!({"role": "user", "content": "c"}))).unwrap();
    assert!(conversation.follow(&path));
    assert_eq!(conversation.entries.len(), 1);
    assert!(conversation.revision() > before);
}

#[test]
fn scroll_follows_the_bottom_until_the_operator_moves_up() {
    let mut scroll = Scroll::default();
    scroll.clamp(100, 10);
    assert_eq!(scroll.top, 90);

    scroll.by(-1, 100, 10);
    assert_eq!((scroll.top, scroll.follow), (89, false));
    scroll.clamp(105, 10);
    assert_eq!(scroll.top, 89, "new rows do not move a paused view");

    scroll.by(20, 105, 10);
    assert_eq!(
        (scroll.top, scroll.follow),
        (95, true),
        "reaching the bottom resumes following"
    );
    scroll.clamp(110, 10);
    assert_eq!(scroll.top, 100);

    scroll.to_top();
    assert_eq!((scroll.top, scroll.follow), (0, false));
    scroll.by(-5, 110, 10);
    assert_eq!(scroll.top, 0, "never above the top");
}

#[test]
fn entry_links_resolve_to_their_first_row_once_replayed() {
    // Entries start at blocks 0, 2 and 5; blocks start at rows 0, 1, 3, 7, 9, 12.
    let entries = [0, 2, 5];
    let anchors = [0, 1, 3, 7, 9, 12];
    assert_eq!(entry_row(&entries, &anchors, 0), Some(0));
    assert_eq!(entry_row(&entries, &anchors, 1), Some(3));
    assert_eq!(entry_row(&entries, &anchors, 2), Some(12));
    assert_eq!(entry_row(&entries, &anchors, 3), None, "not replayed yet");
}

#[test]
fn routing_steers_running_workers_and_resumes_finished_ones() {
    let steerable = AgentEntry {
        steerable: true,
        ..agent(AgentStatus::Running)
    };
    assert_eq!(route(Some(&steerable)), Route::Steer);
    let resumable = AgentEntry {
        resumable: true,
        ..agent(AgentStatus::Done)
    };
    assert_eq!(route(Some(&resumable)), Route::Resume);
    assert!(matches!(
        route(Some(&agent(AgentStatus::Cancelled))),
        Route::Unavailable(_)
    ));
    assert!(matches!(
        route(Some(&agent(AgentStatus::Running))),
        Route::Unavailable(_)
    ));
    assert!(matches!(route(None), Route::Unavailable(_)));
    // A worker that ended needing input or blocked continues through resume when it can.
    for status in [AgentStatus::NeedsInput, AgentStatus::Blocked] {
        let continuable = AgentEntry {
            resumable: true,
            ..agent(status)
        };
        assert_eq!(route(Some(&continuable)), Route::Resume, "{status:?}");
        assert!(matches!(
            route(Some(&agent(status))),
            Route::Unavailable(reason) if reason.contains("No saved transcript")
        ));
    }
}

#[test]
fn waiting_or_blocked_workers_name_their_need_and_how_to_continue() {
    let resumable = |status| AgentEntry {
        resumable: true,
        ..agent(status)
    };
    assert_eq!(
        handoff_facts(&resumable(AgentStatus::Blocked)),
        ["blocked", "reply below to continue it"]
    );
    assert_eq!(
        handoff_facts(&resumable(AgentStatus::NeedsInput)),
        ["needs your input", "reply below to continue it"]
    );
    assert_eq!(
        handoff_facts(&agent(AgentStatus::Blocked)),
        ["blocked", "see its last message"],
        "never offer a reply that cannot be delivered"
    );
    assert!(handoff_facts(&resumable(AgentStatus::Done)).is_empty());
    assert!(handoff_facts(&agent(AgentStatus::Running)).is_empty());
    assert_eq!(
        handoff_facts(&AgentEntry {
            steerable: true,
            ..agent(AgentStatus::Waiting)
        }),
        ["needs your input"],
        "a live prompt is answered at the prompt, not by a reply"
    );
}

#[test]
fn send_emits_steer_or_resume_and_keeps_the_draft_when_unavailable() {
    let keys = Keymap::defaults();
    let mut view = viewer(None, false);
    view.agent = Some(AgentEntry {
        steerable: true,
        ..agent(AgentStatus::Running)
    });
    type_text(&mut view, &keys, "use the cache");
    let event = view.key(&key(KeyCode::Enter), &keys, Instant::now());
    assert_eq!(tag(event), "action:subagent-message:w1\nuse the cache");
    assert_eq!(
        view.draft.text, "use the cache",
        "submission awaits delivery acknowledgement"
    );
    view.action_failed("worker mailbox unavailable");
    assert_eq!(
        view.draft.text, "use the cache",
        "a failed delivery must be retryable"
    );
    view.key(&key(KeyCode::Enter), &keys, Instant::now());
    view.action_succeeded("delivered");
    assert!(view.draft.text.is_empty());

    view.agent = Some(AgentEntry {
        resumable: true,
        ..agent(AgentStatus::Done)
    });
    type_text(&mut view, &keys, "more");
    let event = view.key(&key(KeyCode::Enter), &keys, Instant::now());
    assert_eq!(tag(event), "action:subagent-resume:w1\nmore");
    view.action_succeeded("resumed");

    view.agent = Some(agent(AgentStatus::Cancelled));
    type_text(&mut view, &keys, "hello");
    let event = view.key(&key(KeyCode::Enter), &keys, Instant::now());
    assert_eq!(tag(event), "none");
    assert_eq!(view.draft.text, "hello");
    assert!(view.notice.is_some());
}

#[test]
fn shared_archived_worker_viewer_does_not_dispatch_controls() {
    let keys = Keymap::defaults();
    let now = Instant::now();
    let mut view = viewer(None, true);
    view.set_shared_status(AgentEntry::from_task_status(&serde_json::json!({
        "id":"w1", "archived":true, "status":"running"
    })));
    for text in ["continue", "/model another", "/thinking low"] {
        view.draft.set(text);
        assert_eq!(tag(view.key(&key(KeyCode::Enter), &keys, now)), "none");
        assert!(!view.pending_submit);
    }
    let cancel = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    for _ in 0..2 {
        assert_eq!(tag(view.key(&cancel, &keys, now)), "none");
    }
    assert_eq!(
        tag(view.key(&key(KeyCode::Esc), &keys, now)),
        "action:subagent-hub"
    );
}

#[test]
fn leaving_a_worker_keeps_its_editor_and_cursor_separate_from_other_workers() {
    let keys = Keymap::defaults();
    let now = Instant::now();
    let editors = WorkerEditors::default();
    let mut first = viewer(None, true).with_editors(editors.clone());
    type_text(&mut first, &keys, "hello");
    first.key(&key(KeyCode::Left), &keys, now);
    assert_eq!(
        tag(first.key(&key(KeyCode::Esc), &keys, now)),
        "action:subagent-hub"
    );
    drop(first);

    let mut other = SubagentViewer::new(
        "w2".into(),
        "s1".into(),
        None,
        false,
        UiConfig::default(),
        now,
    )
    .with_editors(editors.clone());
    type_text(&mut other, &keys, "other task");
    drop(other);
    let mut restored = viewer(None, false).with_editors(editors);
    type_text(&mut restored, &keys, "!");
    assert_eq!(restored.draft.text, "hell!o");
    assert_eq!(tag(restored.key(&key(KeyCode::Esc), &keys, now)), "close");
    assert_eq!(
        restored.draft.text, "hell!o",
        "returning to main never clears the worker draft"
    );
}

#[test]
fn double_left_on_an_empty_draft_returns_to_the_hub() {
    let keys = Keymap::defaults();
    let start = Instant::now();
    let mut view = viewer(None, false);
    assert_eq!(tag(view.key(&key(KeyCode::Left), &keys, start)), "none");
    assert_eq!(
        tag(view.key(
            &key(KeyCode::Left),
            &keys,
            start + Duration::from_millis(100)
        )),
        "action:subagent-hub"
    );
    view.key(&key(KeyCode::Left), &keys, start + Duration::from_secs(5));
    assert_eq!(
        tag(view.key(&key(KeyCode::Left), &keys, start + Duration::from_secs(9))),
        "none",
        "slow presses do not count as a double"
    );
}

#[test]
fn typing_cannot_cancel_or_navigate_away_and_ctrl_c_targets_only_the_worker() {
    let keys = Keymap::defaults();
    let now = Instant::now();
    let mut view = viewer(None, false);
    view.agent = Some(AgentEntry {
        cancellable: true,
        ..agent(AgentStatus::Running)
    });
    for character in "xjkgG".chars() {
        assert_eq!(
            tag(view.key(&key(KeyCode::Char(character)), &keys, now)),
            "none"
        );
    }
    assert_eq!(
        view.draft.text, "xjkgG",
        "the first typed character must never be a viewer shortcut"
    );
    assert_eq!(
        tag(view.key(&ctrl('c'), &keys, now)),
        "none",
        "the first Ctrl+C only arms the cancel"
    );
    assert_eq!(
        tag(view.key(&ctrl('c'), &keys, now)),
        "action:subagent-cancel:w1"
    );
    assert_eq!(
        view.draft.text, "xjkgG",
        "aborting the worker preserves its unfinished direction"
    );
    view.agent = Some(agent(AgentStatus::Done));
    assert_eq!(tag(view.key(&ctrl('c'), &keys, now)), "none");
}

#[test]
fn ctrl_c_needs_a_second_press_within_the_window() {
    let keys = Keymap::defaults();
    let now = Instant::now();
    let mut view = viewer(None, false);
    view.agent = Some(AgentEntry {
        cancellable: true,
        ..agent(AgentStatus::Running)
    });
    assert_eq!(tag(view.key(&ctrl('c'), &keys, now)), "none");
    assert!(
        view.notice
            .as_deref()
            .is_some_and(|text| text.contains("again")),
        "the armed press says what the next press does"
    );
    // A press after the window only re-arms; it must not cancel.
    let late = now + Duration::from_secs(3);
    assert_eq!(tag(view.key(&ctrl('c'), &keys, late)), "none");
    assert_eq!(
        tag(view.key(&ctrl('c'), &keys, late)),
        "action:subagent-cancel:w1"
    );
}

#[test]
fn paste_goes_into_the_draft_without_sending() {
    let keys = Keymap::defaults();
    let now = Instant::now();
    let mut view = viewer(None, false);
    assert_eq!(
        tag(view.handle(&Event::Paste("steer: use the cache".into()), &keys, now)),
        "none"
    );
    assert_eq!(view.draft.text, "steer: use the cache");
}

#[test]
fn ctrl_o_toggles_tool_expansion_and_arrow_keys_scroll() {
    let keys = Keymap::defaults();
    let now = Instant::now();
    let mut view = viewer(None, false);
    view.geometry = (100, 10);
    view.key(&ctrl('o'), &keys, now);
    assert!(view.expanded);
    view.key(&key(KeyCode::Up), &keys, now);
    assert_eq!((view.scroll.top, view.scroll.follow), (89, false));
    view.key(&key(KeyCode::Up), &keys, now);
    view.key(&key(KeyCode::Down), &keys, now);
    assert_eq!(view.scroll.top, 89);
    assert!(view.draft.text.is_empty());
}

#[test]
fn draw_shows_tool_output_only_when_tool_cards_are_expanded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("child.jsonl");
    append(
        &path,
        &record(&json!({"role": "user", "content": "list the files"})),
    );
    append(
        &path,
        &record(&json!({
            "role": "assistant",
            "content": "",
            "tool_calls": [{"id": "c1", "type": "function",
                "function": {"name": "bash", "arguments": "{\"command\":\"ls\"}"}}]
        })),
    );
    let output = (0..30).map(|i| format!("line_{i}\n")).collect::<String>() + "OUTPUT_MARKER_XYZ";
    append(
        &path,
        &record(&json!({"role": "tool", "tool_call_id": "c1", "content": output})),
    );
    append(
        &path,
        &record(&json!({"role": "assistant", "content": "All listed."})),
    );

    let theme = Theme::dark();
    let keys = Keymap::defaults();
    let status = StatusData::default();
    let preview = |_: &UiConfig, _: u16| Line::default();
    let ctx = DrawCtx {
        theme: &theme,
        keys: &keys,
        status: &status,
        preview_status: &preview,
    };
    let render = |view: &mut SubagentViewer, width: u16, height: u16| -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| view.draw(frame, &ctx)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        buffer.content().iter().map(|cell| cell.symbol()).collect()
    };

    let mut view = viewer(None, false);
    view.agent = Some(AgentEntry {
        transcript: Some(path.clone()),
        ..agent(AgentStatus::Done)
    });
    view.ui.tool_output_lines = 3;
    view.conversation.follow(&path);
    view.conversation.finish();
    let collapsed = render(&mut view, 80, 24);
    assert!(collapsed.contains("All listed."), "assistant prose renders");
    assert!(collapsed.contains("scout"), "header names the worker");
    assert!(
        !collapsed.contains("OUTPUT_MARKER_XYZ"),
        "tool output is folded"
    );

    view.expanded = true;
    let expanded = render(&mut view, 80, 24);
    assert!(
        expanded.contains("OUTPUT_MARKER_XYZ"),
        "expanded cards show output"
    );
    assert_ne!(collapsed, expanded);

    // Narrow and tiny terminals must render without panicking.
    render(&mut view, 30, 8);
    render(&mut view, 4, 2);
    render(
        &mut SubagentViewer::new(
            "w2".into(),
            "s1".into(),
            Some(7),
            true,
            UiConfig::default(),
            Instant::now(),
        ),
        40,
        10,
    );
}

#[test]
fn home_and_end_jump_without_a_draft_and_edit_with_one() {
    let keys = Keymap::defaults();
    let now = Instant::now();
    let mut view = viewer(None, false);
    view.geometry = (100, 10);
    view.key(&key(KeyCode::Home), &keys, now);
    assert_eq!((view.scroll.top, view.scroll.follow), (0, false));
    view.key(&key(KeyCode::End), &keys, now);
    assert!(view.scroll.follow);
    type_text(&mut view, &keys, "hi");
    view.key(&key(KeyCode::Home), &keys, now);
    assert!(
        view.scroll.follow,
        "Home moves the draft cursor, not the view"
    );
    assert_eq!(view.draft.text, "hi");
}

#[test]
fn a_waiting_worker_shows_the_warning_glyph_not_a_spinner() {
    let theme = Theme::dark();
    let keys = Keymap::defaults();
    let status = StatusData::default();
    let preview = |_: &UiConfig, _: u16| Line::default();
    let ctx = DrawCtx {
        theme: &theme,
        keys: &keys,
        status: &status,
        preview_status: &preview,
    };
    let mut view = viewer(None, false);
    view.agent = Some(agent(AgentStatus::Waiting));
    let header = view.header(80, &ctx).to_string();
    assert!(header.contains(theme.sym(Sym::Warn)), "{header}");
    assert!(header.contains("needs your input"), "{header}");
}

/// A real ChildTranscript producer feeds the actual incremental viewer and terminal
/// renderer. Set DIAL_SUBAGENT_FRAME to save the completed terminal buffer for inspection.
#[test]
fn producer_stream_is_visible_live_settled_and_reopened_without_duplicates() {
    use crate::agent::workers::child_transcript::{ChildTranscript, scan};
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout {
        project_root: dir.path().join("project"),
        project_dir: dir.path().join("project/.dial"),
        user_dir: dir.path().join("user"),
        state_dir: dir.path().join("state"),
    };
    let sink = ChildTranscript::create(&layout, "s1", "w1", json!({"job":"w1"})).unwrap();
    let path = scan(&layout, "s1")[0].path.clone();
    sink.record(&json!({"role":"user", "content":"Inspect the event pipeline."}))
        .unwrap();
    sink.assistant_stream(None).unwrap();
    sink.assistant_stream(Some("The event ")).unwrap();
    sink.assistant_stream(Some("pipeline is connected."))
        .unwrap();

    let theme = Theme::dark();
    let keys = Keymap::defaults();
    let status = StatusData::default();
    let preview = |_: &UiConfig, _: u16| Line::default();
    let ctx = DrawCtx {
        theme: &theme,
        keys: &keys,
        status: &status,
        preview_status: &preview,
    };
    let render = |view: &mut SubagentViewer| -> String {
        let mut terminal = Terminal::new(TestBackend::new(100, 28)).unwrap();
        terminal.draw(|frame| view.draw(frame, &ctx)).unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .chunks(100)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>() + "\n")
            .collect()
    };
    let mut view = viewer(None, false);
    view.agent = Some(AgentEntry {
        transcript: Some(path.clone()),
        ..agent(AgentStatus::Running)
    });
    assert!(view.conversation.follow(&path));
    let live = render(&mut view);
    assert_eq!(
        live.matches("The event pipeline is connected.").count(),
        1,
        "{live}"
    );
    assert_eq!(
        view.conversation.entries.len(),
        1,
        "deltas are not message entries"
    );
    assert!(
        !view.conversation.follow(&path),
        "unchanged polls do not replay prose"
    );

    // A credential and multiline PEM arrive in pieces, but only a whole-value
    // redacted snapshot crosses into the actual terminal renderer. Disk stays unchanged.
    let durable_before = fs::read(&path).unwrap();
    sink.assistant_stream(None).unwrap();
    let secret = format!("sk-ant-{}", "z9".repeat(24));
    let private = format!(
        "Public progress. {secret}\n-----BEGIN PRIVATE KEY-----\nPRIVATEPAYLOAD\n-----END PRIVATE KEY-----"
    );
    for chunk in private.as_bytes().chunks(5) {
        sink.assistant_stream(Some(std::str::from_utf8(chunk).unwrap()))
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), durable_before);
    }
    assert!(view.conversation.follow(&path));
    let safe = render(&mut view);
    assert!(safe.contains("Public progress."), "{safe}");
    assert!(!safe.contains(&secret), "{safe}");
    assert!(!safe.contains("PRIVATEPAYLOAD"), "{safe}");
    sink.assistant_stream(None).unwrap();
    sink.assistant_stream(Some("The event pipeline is connected."))
        .unwrap();

    sink.record(&json!({"role":"assistant", "content":"The event pipeline is connected."}))
        .unwrap();
    sink.finish(json!({"status":"done", "result":"The event pipeline is connected."}))
        .unwrap();
    assert!(view.conversation.follow(&path));
    view.agent.as_mut().unwrap().status = AgentStatus::Done;
    view.conversation.finish();
    let settled = render(&mut view);
    assert_eq!(
        settled.matches("The event pipeline is connected.").count(),
        1,
        "{settled}"
    );
    view.conversation = Conversation::default();
    view.conversation.follow(&path);
    view.conversation.finish();
    view.cache = None;
    let reopened = render(&mut view);
    assert_eq!(
        settled, reopened,
        "reopen reproduces the settled terminal buffer"
    );
    if let Some(path) = std::env::var_os("DIAL_SUBAGENT_FRAME") {
        fs::write(path, &reopened).unwrap();
    }

    // Steering/guidance discard is an explicit reset, not an extra assistant turn.
    sink.assistant_stream(None).unwrap();
    sink.assistant_stream(Some("Obsolete attempt")).unwrap();
    view.conversation.follow(&path);
    assert!(render(&mut view).contains("Obsolete attempt"));
    sink.assistant_stream(None).unwrap();
    sink.assistant_stream(Some("Partial answer survives disconnect"))
        .unwrap();
    sink.finish(json!({"status":"failed"})).unwrap();
    view.conversation.follow(&path);
    let failed = render(&mut view);
    assert!(!failed.contains("Obsolete attempt"));
    assert!(failed.contains("Partial answer survives disconnect"));
    view.conversation = Conversation::default();
    view.conversation.follow(&path);
    view.cache = None;
    assert!(render(&mut view).contains("Partial answer survives disconnect"));
}

#[test]
fn inspector_switch_keeps_draft_cursor_transcript_scroll_and_entry() {
    let keys = Keymap::defaults();
    let now = Instant::now();
    let mut view = viewer(Some(3), true);
    view.agent = Some(agent(AgentStatus::Running));
    view.scroll = Scroll {
        top: 17,
        follow: false,
    };
    view.transcript_geometry = (100, 10);
    view.geometry = view.transcript_geometry;
    type_text(&mut view, &keys, "keep my draft");
    view.key(&key(KeyCode::Left), &keys, now);
    let cursor = view.draft.cursor;
    assert_eq!(tag(view.key(&key(KeyCode::Tab), &keys, now)), "none");
    assert!(view.inspector);
    view.geometry = (100, 10);
    view.scroll_by(3);
    assert_eq!(view.inspector_scroll.top, 3);
    assert_eq!(view.scroll.top, 17);
    view.key(
        &KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
        &keys,
        now,
    );
    assert!(!view.inspector);
    assert_eq!(view.geometry, (100, 10));
    assert_eq!(view.id(), "w1");
    assert_eq!(view.pending_entry, Some(3));
    assert_eq!(view.draft.text, "keep my draft");
    assert_eq!(view.draft.cursor, cursor);
}

#[test]
fn inspector_distinguishes_observations_requests_permissions_and_unknowns() {
    use crate::ui::subagent_model::WorkerConfig;
    let mut view = viewer(None, false);
    view.agent = Some(AgentEntry {
        model: "actual-model".into(),
        model_source: "runtime-route".into(),
        role: "configured-role".into(),
        context: Some((123, 4096)),
        artifacts: vec![("report".into(), "artifact://worker/report".into())],
        config: Some(WorkerConfig {
            revision: 2,
            applied_revision: 1,
            state: "not_applied".into(),
            requested_model: Some("requested-model".into()),
            requested_thinking: None,
            failure: Some("unsupported".into()),
        }),
        ..agent(AgentStatus::Running)
    });
    view.conversation.record(
        record(&json!({"role":"user", "content":"original prompt\nsecond line"})).as_bytes(),
    );
    let call = record(&json!({"role":"assistant", "tool_calls":[{"function":{"name":"bash"}}]}));
    view.conversation.record(call.as_bytes());
    view.conversation
        .record(br#"{"type":"worker_settings","thinking":"high"}"#);
    view.conversation
        .record(br#"{"type":"execution_contract","tools":["bash","read"]}"#);
    let theme = Theme::dark();
    let rendered = view
        .inspector_rows(120, &theme)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    for expected in [
        "Recorded model: actual-model",
        "Routing source: runtime-route",
        "Why this model (recorded launch/provider route): unavailable (not recorded)",
        "Context promotion: separate request event, not inferred from launch routing",
        "Role label (not routing): configured-role",
        "Context used/window: 123/4096",
        "Budget limits: unknown",
        "Config state: not_applied",
        "Config revision requested/applied: 2/1",
        "Requested model (not active): requested-model",
        "Requested thinking: unknown",
        "Config refusal/failure: unsupported",
        "Artifact report: artifact://worker/report",
        "Observed tool: bash (1 calls)",
        "Allowed tools: unknown; observed use is not permission",
        "Recorded applied thinking: high",
        "Recorded tool contract (not current permission): bash, read",
        "original prompt",
        "second line",
    ] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    view.agent.as_mut().unwrap().model_explanation =
        Some("reviewer: tester unassigned -> coach assigned, selected".into());
    let recorded = view
        .inspector_rows(120, &theme)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(recorded.contains("reviewer: tester unassigned -> coach assigned, selected"));
    assert!(!recorded.contains("unavailable (not recorded)"));
    for state in ["pending", "applied", "not_applied"] {
        view.agent.as_mut().unwrap().config.as_mut().unwrap().state = state.into();
        assert!(
            view.inspector_rows(120, &theme)
                .iter()
                .any(|row| row.to_string().contains(&format!("Config state: {state}")))
        );
    }
    view.agent.as_mut().unwrap().config = None;
    let rows = view.inspector_rows(120, &theme);
    assert!(
        rows.iter()
            .any(|row| row.to_string().contains("Config lifecycle: unknown"))
    );
}

#[test]
fn inspector_renders_narrow_ascii_and_clips_terminal_cells() {
    use crate::ui::theme::Glyphs;
    let theme = Theme::dark().with_glyphs(Glyphs::Ascii);
    let keys = Keymap::defaults();
    let status = StatusData::default();
    let preview = |_: &UiConfig, _: u16| Line::default();
    let ctx = DrawCtx {
        theme: &theme,
        keys: &keys,
        status: &status,
        preview_status: &preview,
    };
    let mut view = viewer(None, false);
    view.agent = Some(agent(AgentStatus::Done));
    view.inspector = true;
    for (width, height) in [(30, 12), (18, 8), (4, 2)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| view.draw(frame, &ctx)).unwrap();
        assert_eq!(terminal.backend().buffer().area.width, width);
        for row in view.inspector_rows(usize::from(width), &theme) {
            assert!(row.width() <= usize::from(width), "{row}");
            assert!(row.to_string().is_ascii(), "{row}");
        }
    }
    let rows = view.compose(60, 40, &ctx);
    let rendered = rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("[Inspector]"));
    assert!(rendered.contains("Recorded model: unknown"));
    assert!(rendered.contains("Config lifecycle: unknown"));
}
