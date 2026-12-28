use super::*;
use crate::ui::status::Phase;
use crossterm::event::KeyModifiers;

struct Env {
    theme: Theme,
    keys: Keymap,
    ui: UiConfig,
    status: StatusData,
}
impl Env {
    fn new() -> Env {
        // Most tests read the framed shape, whose rows carry visible borders; the band has its own.
        let ui = UiConfig {
            session_accent: false,
            composer_shape: ComposerShape::Box,
            ..UiConfig::default()
        };
        let status = StatusData {
            provider: "mlx".into(),
            model: "qwen3-9b".into(),
            project_path: "/work/projects/dial".into(),
            ..StatusData::default()
        };
        Env {
            theme: Theme::dark(),
            keys: Keymap::defaults(),
            ui,
            status,
        }
    }
    fn ctx(&self) -> ComposerCtx<'_> {
        ComposerCtx {
            theme: &self.theme,
            keys: &self.keys,
            ui: &self.ui,
            status: &self.status,
        }
    }
}

#[test]
fn composer_and_history_search_honor_rebound_editor_keys() {
    let mut env = Env::new();
    env.keys
        .rebind(Action::EditorDeleteBackward, &["F6"])
        .unwrap();
    env.keys.rebind(Action::EditorWordLeft, &["F7"]).unwrap();
    let mut c = Composer::new(Vec::new(), 100);
    c.set_draft("one two");
    key(&mut c, &env, KeyCode::Left, KeyModifiers::CONTROL);
    assert_eq!(
        c.editor.cursor,
        "one two".len(),
        "old word binding is disabled"
    );
    press(&mut c, &env, KeyCode::F(7));
    assert_eq!(c.editor.cursor, 4);
    press(&mut c, &env, KeyCode::F(6));
    assert_eq!(c.draft(), "onetwo");
    c.search = Some(Search {
        query: Editor::default(),
        entries: vec![],
        selected: 0,
        scroll: 0,
    });
    c.handle_paste("cafe\u{301}");
    press(&mut c, &env, KeyCode::F(6));
    assert_eq!(c.search.as_ref().unwrap().query.text, "caf");
}

#[test]
fn bounded_queue_keeps_overflow_draft_and_manages_only_selected_item() {
    let mut composer = Composer::new(Vec::new(), 100);
    composer.set_busy(true);
    for index in 0..32 {
        composer.set_draft(&format!("message {index}"));
        composer.submit_queued(index % 2 == 0);
    }
    composer.set_draft("kept overflow draft");
    composer.submit_queued(false);
    assert_eq!(composer.queued_messages().len(), 32);
    assert_eq!(composer.draft(), "kept overflow draft");
    assert!(composer.queue_notice.is_some());
    assert!(!composer.edit_queued(1));
    assert!(composer.remove_queued(1));
    assert_eq!(composer.queued_messages()[1].0, "message 2");
    composer.set_draft("");
    assert!(composer.edit_queued(1));
    assert_eq!(composer.draft(), "message 2");
    assert!(
        composer
            .editing_queue
            .as_ref()
            .is_some_and(|edit| edit.follow_up)
    );
}

#[test]
fn queued_handles_survive_shifts_but_never_retarget_replacement_messages() {
    let mut composer = Composer::new(Vec::new(), 100);
    composer.set_busy(true);
    for follow_up in [false, true, true] {
        composer.set_draft("duplicate text");
        composer.submit_queued(follow_up);
    }
    let ids: Vec<_> = composer
        .queued_items()
        .into_iter()
        .map(|item| item.0)
        .collect();
    assert_ne!(
        ids[1], ids[2],
        "duplicate contents still have distinct identities"
    );
    assert_eq!(composer.take_steering(), vec!["duplicate text"]);
    assert_eq!(composer.queued_index(ids[0]), None);
    assert_eq!(composer.queued_index(ids[1]), Some(0));
    assert_eq!(composer.queued_index(ids[2]), Some(1));
    assert!(composer.remove_queued(0));
    composer.set_draft("duplicate text");
    composer.submit_queued(true);
    assert_eq!(
        composer.queued_index(ids[1]),
        None,
        "old handle must not select identical replacement"
    );
    assert_eq!(composer.queued_index(ids[2]), Some(0));
}

#[test]
fn moving_a_queued_message_keeps_its_handle_and_route_and_stops_at_the_ends() {
    let mut composer = Composer::new(Vec::new(), 100);
    composer.set_busy(true);
    for (text, follow_up) in [("one", true), ("two", false), ("three", true)] {
        composer.set_draft(text);
        composer.submit_queued(follow_up);
    }
    let two = composer.queued_items()[1].0;
    assert_eq!(composer.move_queued(1, true), Some(0));
    assert_eq!(composer.queued_index(two), Some(0));
    let order = [("two", false), ("one", true), ("three", true)]
        .map(|(text, follow_up)| (text.to_owned(), follow_up));
    assert_eq!(composer.queued_messages(), order);
    assert_eq!(composer.move_queued(0, true), None);
    assert_eq!(composer.move_queued(2, false), None);
    assert_eq!(composer.move_queued(9, true), None);
    assert_eq!(composer.queued_messages(), order);
    assert_eq!(composer.move_queued(0, false), Some(1));
    assert_eq!(composer.queued_index(two), Some(1));
}

#[test]
fn empty_draft_during_queue_edit_does_not_retarget_another_selection() {
    let mut c = composer();
    c.restore_pending_messages(vec!["first".into(), "second".into()]);
    assert!(c.edit_queued(0));
    c.replace_draft_content(""); // Clearing the text does not cancel the edit.
    assert!(!c.edit_queued(0), "finish or cancel the active edit first");
    assert_eq!(c.queued_messages(), [("second".into(), false)]);
    c.set_draft(""); // Cancel restores the first message at its original position.
    assert_eq!(c.take_follow_up().as_deref(), Some("first"));
}

#[test]
fn cancelling_a_queued_edit_restores_the_original_item_in_place() {
    let (env, mut c) = busy_session();
    queue_messages(
        &mut c,
        &[("first", false), ("second", true), ("third", false)],
    );
    let original = c.queued_messages();
    // Edit the middle item, change it, then cancel: content, order and routing are unchanged.
    assert!(c.edit_queued(1));
    c.set_draft("");
    assert!(c.edit_queued(1), "replacing the draft restored the item");
    typed(&mut c, &env, " changed");
    assert_eq!(c.queued_messages().len(), 2);
    assert_eq!(press(&mut c, &env, KeyCode::Esc), ComposerEvent::None);
    assert_eq!(c.queued_messages(), original);
    assert_eq!(c.draft(), "");
    // Up edits the last item; cancelling puts it back last.
    assert_eq!(press(&mut c, &env, KeyCode::Up), ComposerEvent::None);
    assert_eq!(c.draft(), "third");
    assert_eq!(press(&mut c, &env, KeyCode::Esc), ComposerEvent::None);
    assert_eq!(c.queued_messages(), original);
    // Saving an edit replaces the item at its original position and keeps its routing.
    assert!(c.edit_queued(1));
    c.editor.set("second edited");
    assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    assert_eq!(
        c.queued_messages(),
        vec![
            ("first".into(), false),
            ("second edited".into(), true),
            ("third".into(), false)
        ]
    );
}

#[test]
fn external_content_replacement_keeps_the_queued_edit_transaction() {
    let env = Env::new();
    for replacement in ["middle", "middle edited"] {
        let mut c = busy_composer();
        queue_messages(
            &mut c,
            &[("first", false), ("middle", true), ("last", false)],
        );
        assert!(c.edit_queued(1));
        c.replace_draft_content(replacement);
        assert_eq!(
            c.queued_messages().len(),
            2,
            "editor restored original prematurely"
        );
        press(&mut c, &env, KeyCode::Enter);
        assert_eq!(
            c.queued_messages(),
            vec![
                ("first".into(), false),
                (replacement.into(), true),
                ("last".into(), false)
            ]
        );
        assert!(c.edit_queued(1));
        c.replace_draft_content("cancelled edit");
        press(&mut c, &env, KeyCode::Esc);
        assert_eq!(c.queued_messages().len(), 3);
        assert_eq!(c.queued_messages()[1], (replacement.into(), true));
    }
}

#[test]
fn unchanged_queue_edits_move_across_wrapped_rows_before_stepping() {
    let env = Env::new();
    for text in [
        "abcdefghijklmnopqrstuvwxyz0123456789",
        "第一行第二行第三行第四行第五行",
        "first line\nabcdefghijklmnopqrstuvwxyz",
    ] {
        let mut c = busy_composer();
        queue_messages(&mut c, &[("older queue", true), (text, true)]);
        c.view(18, &env.ctx());
        press(&mut c, &env, KeyCode::Up);
        let end = c.editor.cursor;
        press(&mut c, &env, KeyCode::Up);
        assert_eq!(c.draft(), text, "Up skipped wrapped row for {text:?}");
        assert!(c.editor.cursor < end);
        press(&mut c, &env, KeyCode::Down);
        assert_eq!(c.draft(), text, "Down skipped wrapped row for {text:?}");
        assert_eq!(c.editor.cursor, end);
    }
}

#[test]
fn follow_up_key_and_hint_follow_remapping() {
    let mut env = Env::new();
    env.keys.rebind(Action::FollowUp, &["Ctrl+Alt+F"]).unwrap();
    let mut composer = Composer::new(Vec::new(), 100);
    composer.set_busy(true);
    composer.set_draft("next task");
    assert!(
        composer
            .hint(&env.ctx())
            .join(" ")
            .contains(&env.keys.label(Action::FollowUp))
    );
    key(
        &mut composer,
        &env,
        KeyCode::Char('f'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    );
    assert_eq!(composer.queued_messages(), vec![("next task".into(), true)]);
}

#[test]
fn file_refresh_keeps_selection_identity_and_draft() {
    let mut composer = Composer::new(Vec::new(), 100);
    composer.set_files(vec!["a.rs".into(), "b.rs".into()]);
    composer.set_draft("@");
    composer.step_menu(1, true, 5);
    assert_eq!(composer.menu_selection().unwrap().0, "b.rs");
    composer.set_files(vec!["a.rs".into(), "c.rs".into(), "b.rs".into()]);
    assert_eq!(composer.menu_selection().unwrap().0, "b.rs");
    assert_eq!(composer.draft(), "@");
}

fn event(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, mods)
}

#[test]
fn shared_workers_and_session_rail_render_with_an_editable_composer() {
    use ratatui::{Terminal, backend::TestBackend, widgets::Paragraph};
    let mut env = Env::new();
    env.status.phase = Phase::Working;
    let mut composer = Composer::new(Vec::new(), 100);
    composer.set_draft("Make the header spacing tighter");
    use crate::ui::subagent_model::{AgentEntry, AgentStatus, HubSnapshot};
    let board = super::super::worker_pins::WorkerBoard::from_snapshot(HubSnapshot {
        agents: vec![
            AgentEntry {
                id: "w1".into(),
                name: "Inspect visuals".into(),
                status: AgentStatus::Running,
                current: Some("generating".into()),
                steps: 2,
                ..Default::default()
            },
            AgentEntry {
                id: "w2".into(),
                name: "Review styles".into(),
                status: AgentStatus::Done,
                steps: 3,
                ..Default::default()
            },
        ],
        ..Default::default()
    });
    let files = vec![
        super::super::rail::FileDiff {
            path: "app/components/Header.vue".into(),
            added: Some(12),
            removed: Some(4),
            ..Default::default()
        },
        super::super::rail::FileDiff {
            path: "app/assets/app.css".into(),
            added: Some(6),
            removed: Some(2),
            ..Default::default()
        },
        super::super::rail::FileDiff {
            path: "screenshots/header.png".into(),
            untracked: true,
            ..Default::default()
        },
    ];
    let mut rows = super::super::rail::session(
        "abcdef123",
        "Polish the site header",
        &files,
        110,
        4,
        &env.theme,
    );
    rows.extend(super::super::worker_pins::rows(
        &board,
        110,
        4,
        crate::llm::model_config::PinnedWorkers::Collapsed,
        true,
        0,
        &env.theme,
    ));
    rows.extend(composer.view(110, &env.ctx()).rows);
    let height = rows.len() as u16;
    let mut terminal = Terminal::new(TestBackend::new(110, height)).unwrap();
    terminal
        .draw(|frame| frame.render_widget(Paragraph::new(rows.clone()), frame.area()))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text = buffer
        .content
        .iter()
        .map(|c| c.symbol())
        .collect::<String>();
    for expected in [
        "+12",
        "3 changed files",
        "step 2",
        "generating",
        "Make the header spacing tighter",
    ] {
        assert!(text.contains(expected), "missing {expected}");
    }
    if let Ok(path) = std::env::var("DIAL_TEST_EXECUTION_CAPTURE") {
        let cells = buffer.content.iter().map(|cell|serde_json::json!({"symbol":cell.symbol(),"fg":format!("{:?}",cell.fg),"bg":format!("{:?}",cell.bg)})).collect::<Vec<_>>();
        std::fs::write(
            path,
            serde_json::json!({"width":110,"height":height,"cells":cells}).to_string(),
        )
        .unwrap();
    }
}

#[test]
fn local_model_progress_preserves_the_draft_and_renders_all_stages() {
    use crate::llm::{InferencePhase, ModelProgress};
    use ratatui::{Terminal, backend::TestBackend, widgets::Paragraph};
    let mut env = Env::new();
    env.status.phase = Phase::Working;
    let mut composer = Composer::new(Vec::new(), 100);
    composer.set_busy(true);
    env.status.elapsed_secs = 24.0;
    env.status.tick = 6;
    composer.set_draft("Keep this draft while the model runs");
    let mut terminal = Terminal::new(TestBackend::new(110, 15)).unwrap();
    let mut stages = Vec::new();
    for phase in [
        InferencePhase::Loading,
        InferencePhase::Processing,
        InferencePhase::Generating,
    ] {
        let mut progress = ModelProgress::new(phase);
        if phase == InferencePhase::Processing {
            progress.processed_tokens = Some(2048);
            progress.prompt_tokens = Some(6000);
        }
        if phase == InferencePhase::Generating {
            progress.output_tokens = Some(128);
            progress.tokens_per_second = Some(31.2);
        }
        env.status.model_progress = Some(progress);
        let view = composer.view(110, &env.ctx());
        let text = view
            .rows
            .iter()
            .flat_map(|r| r.spans.iter())
            .map(|s| s.content.as_ref())
            .collect::<String>();
        assert!(text.contains("Keep this draft"));
        assert_eq!(view.cursor.0, 2);
        assert!(view.rows[0].spans.iter().any(|s| s.content.contains("24s")));
        assert!(
            !view.rows[1]
                .spans
                .iter()
                .any(|s| { s.content.contains("Processing") || s.content.contains("Generating") })
        );
        stages.push(view.rows);
    }
    terminal
        .draw(|frame| {
            for (index, rows) in stages.iter().enumerate() {
                frame.render_widget(
                    Paragraph::new(rows.clone()),
                    ratatui::layout::Rect::new(0, index as u16 * 5, 110, 5),
                );
            }
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    if let Ok(path) = std::env::var("DIAL_TEST_PROGRESS_CAPTURE") {
        let cells=buffer.content.iter().map(|cell|serde_json::json!({"symbol":cell.symbol(),"fg":format!("{:?}",cell.fg),"bg":format!("{:?}",cell.bg),"modifiers":format!("{:?}",cell.modifier)})).collect::<Vec<_>>();
        std::fs::write(
            path,
            serde_json::json!({"width":110,"height":15,"cells":cells}).to_string(),
        )
        .unwrap();
    }
}
#[test]
fn activity_row_preserves_cursor_and_draft_across_widths_and_idle_transition() {
    let mut env = Env::new();
    let mut composer = Composer::new(Vec::new(), 100);
    composer.set_draft("Keep my draft");
    for width in [8, 20, 40, 80, 110] {
        env.status.phase = Phase::Idle;
        let idle = composer.view(width, &env.ctx());
        env.status.phase = Phase::Working;
        composer.set_busy(true);
        let active = composer.view(width, &env.ctx());
        assert_eq!(active.cursor, (idle.cursor.0 + 1, idle.cursor.1));
        assert_eq!(active.rows.len(), idle.rows.len() + 1);
        assert!(active.rows.iter().all(|r| r.width() <= usize::from(width)));
        env.status.phase = Phase::Idle;
        composer.set_busy(false);
        let settled = composer.view(width, &env.ctx());
        assert_eq!(settled.cursor, idle.cursor);
        assert_eq!(settled.rows, idle.rows);
    }
}

fn key(c: &mut Composer, env: &Env, code: KeyCode, mods: KeyModifiers) -> ComposerEvent {
    c.handle_key(event(code, mods), &env.ctx())
}
fn press(c: &mut Composer, env: &Env, code: KeyCode) -> ComposerEvent {
    key(c, env, code, KeyModifiers::NONE)
}
fn ctrl(c: &mut Composer, env: &Env, ch: char) -> ComposerEvent {
    key(c, env, KeyCode::Char(ch), KeyModifiers::CONTROL)
}
fn typed(c: &mut Composer, env: &Env, text: &str) {
    for ch in text.chars() {
        press(c, env, KeyCode::Char(ch));
    }
}
fn lines(rows: &Rows) -> Vec<String> {
    rows.iter()
        .map(|r| r.spans.iter().map(|s| s.content.as_ref()).collect())
        .collect()
}
#[track_caller]
fn assert_rows_fit(rows: &Rows, width: u16) {
    for (index, row) in rows.iter().enumerate() {
        assert!(
            text::line_width(row) <= width as usize,
            "row {index}, width {width}: {:?}",
            lines(rows)
        );
    }
}

fn screen(c: &Composer, env: &Env, width: u16) -> Vec<String> {
    lines(&c.view(width, &env.ctx()).rows)
}
/// The box's bottom border, which carries the key hints; the status line is the row below it.
fn hint_border(c: &Composer, env: &Env, width: u16) -> String {
    let mut rows = screen(c, env, width);
    rows.pop();
    rows.pop().unwrap()
}

#[test]
fn double_tap_fires_only_inside_window_and_resets() {
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let mut tap = DoubleTap::default();
    assert!(!tap.press(start), "first press never completes a pair");
    assert!(
        tap.press(start + Duration::from_millis(300)),
        "second press inside window"
    );
    assert!(
        !tap.press(start + Duration::from_millis(350)),
        "a completed pair resets, so the third press starts over"
    );
    assert!(tap.press(start + Duration::from_millis(500)));
    let mut slow = DoubleTap::default();
    assert!(!slow.press(start));
    assert!(
        !slow.press(start + Duration::from_millis(900)),
        "outside window"
    );
}

#[test]
fn subagents_hub_on_left_needs_empty_draft() {
    let env = Env::new();
    let ctx = env.ctx();
    let left = KeyEvent::new(KeyCode::Left, KeyModifiers::NONE);
    let mut c = composer();
    c.editor.insert("abc");
    for _ in 0..2 {
        let event = c.edit_key(left, &ctx);
        assert!(!matches!(
            event,
            ComposerEvent::Action(Action::SubagentsHub)
        ));
    }
    c.editor.text.clear();
    c.editor.cursor = 0;
    assert!(matches!(c.edit_key(left, &ctx), ComposerEvent::None));
    assert!(matches!(
        c.edit_key(left, &ctx),
        ComposerEvent::Action(Action::SubagentsHub)
    ));
}

fn queue_messages(c: &mut Composer, messages: &[(&str, bool)]) {
    for &(text, follow_up) in messages {
        c.set_draft(text);
        c.submit_queued(follow_up);
    }
}

fn open_choice(env: &Env, draft: &str) -> Composer {
    let mut c = busy_composer();
    c.set_draft(draft);
    press(&mut c, env, KeyCode::Enter);
    c
}

fn busy_composer() -> Composer {
    let mut c = composer();
    c.set_busy(true);
    c
}

fn session() -> (Env, Composer) {
    (Env::new(), composer())
}

fn busy_session() -> (Env, Composer) {
    (Env::new(), busy_composer())
}

fn empty_session() -> (Env, Composer) {
    let mut c = Composer::new(vec![], 10);
    c.set_busy_send(BusySend::Choose);
    (Env::new(), c)
}

fn command_session() -> (Env, Composer) {
    (Env::new(), with_commands())
}

/// Asks on every busy Enter, so tests can reach each chooser route. The shipped default steers; see
/// `busy_enter_steers_at_once_by_default`.
fn composer() -> Composer {
    let mut c = Composer::new(vec!["older prompt".into(), "recent prompt".into()], 100);
    c.set_busy_send(BusySend::Choose);
    c
}

#[test]
fn action_palette_shortcuts_preserve_pasted_drafts_and_the_running_queue() {
    for busy in [false, true] {
        let env = Env::new();
        let mut composer = composer();
        composer.busy = busy;
        composer.set_draft("日本語 draft\n");
        composer.handle_paste(&"long pasted reference\n".repeat(20));
        composer.queued.push_back(("next request".into(), true));
        let draft = composer.draft();
        let pastes = composer.pastes.clone();
        let cursor = composer.editor.cursor;
        for (code, modifiers) in [
            (KeyCode::Char('k'), KeyModifiers::ALT),
            (KeyCode::F(1), KeyModifiers::NONE),
        ] {
            assert!(matches!(
                key(&mut composer, &env, code, modifiers),
                ComposerEvent::Action(Action::CommandPalette)
            ));
            assert_eq!(composer.draft(), draft);
            assert_eq!(composer.editor.cursor, cursor);
            assert_eq!(composer.pastes, pastes);
            assert_eq!(composer.queued.back(), Some(&("next request".into(), true)));
        }
    }
}

fn cmd(name: &str, desc: &str, kind: CommandKind) -> CommandEntry {
    CommandEntry {
        name: name.into(),
        description: desc.into(),
        kind,
        args_hint: None,
    }
}
fn commands() -> Vec<CommandEntry> {
    let b = |n: &str, d: &str| cmd(n, d, CommandKind::Builtin);
    vec![
        b("help", "Show help"),
        b("model", "Switch model"),
        b("modelpreset", "Model presets"),
        b("memory", "Memory tools"),
        b("settings", "Open settings"),
        b("sessions", "Browse sessions"),
        b("search", "Search files"),
        b("add-dir", "Add a directory to the workspace"),
        b("remove-dir", "Remove an added directory"),
        b("dirs", "List the workspace directories"),
        b("git", "Show git status and recent commits"),
        cmd("skill:review", "Review a diff", CommandKind::Skill),
        cmd("deploy", "Run the deploy script", CommandKind::Custom),
    ]
}
fn with_commands() -> Composer {
    let mut c = composer();
    c.set_commands(commands());
    c
}

#[test]
fn every_row_fits_the_width_and_the_box_has_its_structure_at_all_sizes() {
    let (env, mut c) = session();
    c.set_commands(commands());
    c.set_draft("界e\u{301}👩‍💻 some fairly long text that must wrap around the narrow box several times\nsecond line");
    for width in [1u16, 2, 7, 8, 9, 20, 60, 120] {
        let view = c.view(width, &env.ctx());
        let rows = lines(&view.rows);
        for (row, line) in view.rows.iter().zip(&rows) {
            assert!(
                text::line_width(row) <= width as usize,
                "width {width}: {line:?}"
            );
        }
        assert!(
            (view.cursor.0 as usize) < rows.len()
                && (view.cursor.1 as usize) < width.max(1) as usize,
            "width {width}: cursor {:?} in {rows:?}",
            view.cursor
        );
        if width >= 8 {
            // The status line is the last row, under the box.
            let boxed = &rows[..rows.len() - 1];
            let (top, bottom) = (&boxed[0], &boxed[boxed.len() - 1]);
            assert!(
                top.starts_with('╭')
                    && top.trim_end().ends_with('╮')
                    && text::width(top) == width as usize,
                "{top:?}"
            );
            assert!(
                bottom.starts_with('╰')
                    && bottom.ends_with('╯')
                    && text::width(bottom) == width as usize,
                "{bottom:?}"
            );
            for middle in &boxed[1..boxed.len() - 1] {
                assert!(
                    middle.starts_with('│') && middle.ends_with('│'),
                    "{middle:?}"
                );
            }
        } else {
            assert_eq!(
                rows.len(),
                1,
                "a bare input row below {MIN_BOX_WIDTH} cells"
            );
        }
    }
    assert_eq!(
        c.view(0, &env.ctx()).rows.len(),
        1,
        "width 0 must not panic"
    );
    let empty = Composer::new(vec![], 10);
    for width in [1u16, 8, 60] {
        assert!(!empty.view(width, &env.ctx()).rows.is_empty());
    }
}

#[test]
fn cursor_follows_text_cells_including_wide_and_wrapped_text() {
    let (env, mut c) = empty_session();
    assert_eq!(
        c.view(30, &env.ctx()).cursor,
        (1, 2),
        "empty draft: inside the left border and padding"
    );
    typed(&mut c, &env, "ab");
    assert_eq!(c.view(30, &env.ctx()).cursor, (1, 4));
    c.set_draft("日本語");
    assert_eq!(
        c.view(30, &env.ctx()).cursor,
        (1, 2 + 6),
        "wide characters count two cells each"
    );
    press(&mut c, &env, KeyCode::Left);
    assert_eq!(c.view(30, &env.ctx()).cursor, (1, 2 + 4));
    c.set_draft("e\u{301}👩‍💻x");
    assert_eq!(
        c.view(30, &env.ctx()).cursor,
        (1, 2 + 1 + 2 + 1),
        "combining marks and ZWJ emoji are single graphemes"
    );
    // Inner width at 12 cells is 8 (the frame takes four): nine narrow chars wrap.
    c.set_draft("123456789");
    let view = c.view(12, &env.ctx());
    assert_eq!(view.cursor, (2, 3), "{:?}", lines(&view.rows));
    assert_eq!(view.rows.len(), 5);
    c.set_draft("1234567日");
    let rows = screen(&c, &env, 12);
    assert_eq!(
        rows[1], "│ 1234567  │",
        "a wide character that does not fit moves to the next row: {rows:?}"
    );
    assert!(rows[2].starts_with("│ 日"));
    c.set_draft("a\nb");
    assert_eq!(c.view(30, &env.ctx()).cursor, (2, 3));
}

#[test]
fn long_drafts_scroll_to_keep_the_cursor_visible() {
    let (env, mut c) = empty_session();
    c.set_draft(
        &(0..30)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let view = c.view(40, &env.ctx());
    let rows = lines(&view.rows);
    assert_eq!(rows.len(), MAX_INPUT_ROWS + 3);
    assert!(
        rows[MAX_INPUT_ROWS].contains("line 29") && !rows.iter().any(|r| r.contains("line 5 ")),
        "{rows:?}"
    );
    assert_eq!(
        view.cursor.0 as usize, MAX_INPUT_ROWS,
        "cursor on the last visible row"
    );
    for _ in 0..29 {
        press(&mut c, &env, KeyCode::Up);
    }
    let view = c.view(40, &env.ctx());
    assert!(lines(&view.rows)[1].contains("line 0") && view.cursor.0 == 1);
}

#[test]
fn line_shape_keeps_the_prompt_still_until_a_contextual_action_is_available() {
    let mut env = Env::new();
    env.ui.composer_shape = ComposerShape::Line;
    env.status.planning = Some(false);
    let mut c = Composer::new(vec![], 10);
    let idle = c.view(80, &env.ctx());
    assert_eq!(idle.rows.len(), 2, "prompt and status only");
    assert_eq!(idle.cursor, (0, 3));
    c.set_draft("hello");
    let view = c.view(80, &env.ctx());
    let rows = lines(&view.rows);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], format!(" {} hello", env.theme.sym(Sym::Prompt)));
    assert_eq!(view.cursor, (0, 8));
    c.clear();
    c.set_busy(true);
    let busy = screen(&c, &env, 80);
    assert_eq!(busy[busy.len() - 2].trim(), "Ctrl+C stop");
    c.set_busy(false);
    ctrl(&mut c, &env, 'c');
    assert!(screen(&c, &env, 80)[1].contains("again to exit"));
    env.status.planning = Some(true);
    assert!(screen(&c, &env, 80).last().unwrap().contains("planning on"));
    env.ui.composer_shape = ComposerShape::Box;
    assert!(screen(&c, &env, 40)[0].starts_with('╭'));
}

#[test]
fn line_prompt_wraps_and_navigates_in_the_same_text_column() {
    let mut env = Env::new();
    env.ui.composer_shape = ComposerShape::Line;
    let mut c = Composer::new(vec![], 10);
    c.set_draft("1234567日");
    let view = c.view(12, &env.ctx());
    assert_eq!(view.cursor, (1, 5));
    assert_eq!(lines(&view.rows)[1], "   日");
    press(&mut c, &env, KeyCode::Up);
    assert_eq!(c.view(12, &env.ctx()).cursor, (0, 5));
    press(&mut c, &env, KeyCode::Down);
    assert_eq!(c.view(12, &env.ctx()).cursor, (1, 5));
    for width in 0..=80 {
        let view = c.view(width, &env.ctx());
        assert_rows_fit(&view.rows, width);
        assert!(view.cursor.1 < width.max(1));
        assert!((view.cursor.0 as usize) < view.rows.len());
    }
}

#[test]
fn the_status_line_sits_under_the_box_and_follows_the_ui_config() {
    let mut env = Env::new();
    env.status.prompt_tokens = Some(3900);
    env.status.context_window = 32_000;
    let c = Composer::new(vec![], 10);
    let status = screen(&c, &env, 100).pop().unwrap();
    assert!(
        status.contains("qwen3-9b") && status.contains("3.9k/32k") && text::width(&status) == 100,
        "{status:?}"
    );
    env.ui.status = crate::llm::model_config::StatusPreset::Minimal;
    let status = screen(&c, &env, 100).pop().unwrap();
    assert!(
        status.contains("qwen3-9b") && !status.contains("projects/dial"),
        "{status:?}"
    );
}

#[test]
fn the_composer_border_has_no_background() {
    let env = Env::new();
    let c = Composer::new(vec![], 10);
    assert!(
        c.view(100, &env.ctx())
            .rows
            .iter()
            .flat_map(|r| &r.spans)
            .filter(|s| s.content.contains(['─', '│']))
            .all(|s| s.style.bg.is_none()),
        "the box has no fill"
    );
}

#[test]
fn border_color_follows_state_and_the_session_accent_is_stable() {
    let (mut env, mut c) = empty_session();
    let border = |c: &Composer, env: &Env| c.view(60, &env.ctx()).rows[1].spans[0].style.fg;
    assert_eq!(border(&c, &env), env.theme.fg(Tok::Border).fg);
    c.set_busy(true);
    assert_eq!(
        border(&c, &env),
        env.theme.fg(Tok::Border).fg,
        "a running turn shows in the activity row, not the box"
    );
    c.set_busy(false);
    c.set_draft("!ls");
    assert_eq!(border(&c, &env), env.theme.fg(Tok::ShellMode).fg);
    c.clear();
    env.ui.session_accent = true;
    env.status.session = "sess-1".into();
    let first = border(&c, &env);
    assert_eq!(first, border(&c, &env), "same session, same accent");
    let accents: Vec<_> = (0..40)
        .map(|n| {
            env.status.session = format!("session-{n}");
            border(&c, &env)
        })
        .collect();
    assert!(
        accents
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            > 1,
        "different sessions get different accents"
    );
    env.status.session.clear();
    assert_eq!(
        border(&c, &env),
        env.theme.fg(Tok::Border).fg,
        "no session, no accent"
    );
}

#[test]
fn shell_mode_starts_with_bang_and_colors_the_marker() {
    let (env, mut c) = empty_session();
    assert_eq!(c.mode(), InputMode::Normal);
    typed(&mut c, &env, "!ls -la");
    assert_eq!(c.mode(), InputMode::Shell);
    let rows = c.view(60, &env.ctx()).rows;
    let marker = rows[1]
        .spans
        .iter()
        .find(|s| s.content.as_ref() == "!")
        .expect("marker span");
    assert_eq!(marker.style.fg, env.theme.fg(Tok::ShellMode).fg);
    assert!(lines(&rows)[2].contains("shell mode"));
    assert!(
        matches!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::Submit(t) if t == "!ls -la")
    );
    assert_eq!(c.mode(), InputMode::Normal);
    c.set_draft("not !shell");
    assert_eq!(c.mode(), InputMode::Normal);
}

// ---- hints and keymap -------------------------------------------------------------------

#[test]
fn primary_hints_follow_context_and_effective_bindings() {
    let (mut env, mut c) = command_session();
    assert_eq!(&c.hint(&env.ctx())[..2], ["Enter send", "/ commands"]);
    env.keys.rebind(Action::Submit, &["F2"]).unwrap();
    env.keys.rebind(Action::Newline, &["F3"]).unwrap();
    c.set_draft("a draft");
    assert_eq!(&c.hint(&env.ctx())[..2], ["F2 send", "F3 newline"]);
    c.set_busy(true);
    // A busy Ctrl+C clears a draft before it stops the turn; Esc has nothing to close.
    assert_eq!(
        &c.hint(&env.ctx())[..2],
        ["Ctrl+C clear draft", "F2 choose send action"]
    );
    env.keys.rebind(Action::Interrupt, &["F4"]).unwrap();
    assert_eq!(
        &c.hint(&env.ctx())[..2],
        ["F4 stop", "F2 choose send action"]
    );
    env.keys.rebind(Action::Interrupt, &[]).unwrap();
    assert!(!c.hint(&env.ctx()).iter().any(|h| h.ends_with(" stop")));
    c.set_busy(false);
    env.keys.rebind(Action::Submit, &[]).unwrap();
    env.keys.rebind(Action::Newline, &[]).unwrap();
    assert!(c.hint(&env.ctx()).is_empty());
    c.set_draft("/mo");
    env.keys.rebind(Action::SelectUp, &[]).unwrap();
    env.keys.rebind(Action::SelectDown, &["F5"]).unwrap();
    env.keys.rebind(Action::Complete, &[]).unwrap();
    env.keys.rebind(Action::Dismiss, &[]).unwrap();
    assert_eq!(c.hint(&env.ctx()), ["F5 select"]);
    env.keys.rebind(Action::SelectDown, &[]).unwrap();
    assert!(c.hint(&env.ctx()).is_empty());
    ctrl(&mut c, &env, 'r');
    assert!(
        c.hint(&env.ctx()).is_empty(),
        "no orphan select slash in search either"
    );
}

#[test]
fn busy_and_queue_edit_hints_respect_literal_control_precedence() {
    let (mut env, mut c) = command_session();
    c.set_busy(true);
    c.set_draft("/mo");
    assert_eq!(
        c.hint(&env.ctx())[0],
        "Ctrl+C clear draft",
        "Esc dismisses a menu first and is not advertised twice"
    );
    for follow_up in [false, true] {
        c.set_draft("queued draft");
        let mods = if follow_up {
            KeyModifiers::ALT
        } else {
            KeyModifiers::NONE
        };
        key(&mut c, &env, KeyCode::Enter, mods);
        if !follow_up {
            assert!(c.choice_open());
            press(&mut c, &env, KeyCode::Enter);
        }
        press(&mut c, &env, KeyCode::Up);
        let hints = c.hint(&env.ctx());
        assert_eq!(
            hints[0], "Ctrl+C clear draft",
            "Esc cancels an edited queue item first"
        );
        assert_eq!(
            hints[1],
            format!(
                "editing queued message ({})",
                if follow_up {
                    "send after turn"
                } else {
                    "send now"
                }
            )
        );
        assert!(hints.iter().any(|h| h == "Esc cancel edit"));
        press(&mut c, &env, KeyCode::Enter);
        assert_eq!(
            c.queued.pop_front(),
            Some(("queued draft".into(), follow_up)),
            "rendering must not change queue routing"
        );
    }
    env.keys
        .rebind(Action::Submit, &["Alt+Enter", "F2"])
        .unwrap();
    c.set_draft("draft");
    // A route picked earlier this session is named, since the chooser opens on it.
    assert!(
        c.hint(&env.ctx()).iter().any(|h| h
            == &format!(
                "{} choose route (last: auto)",
                env.keys.label(Action::Submit)
            )),
        "{:?}",
        c.hint(&env.ctx())
    );
    key(&mut c, &env, KeyCode::Enter, KeyModifiers::ALT);
    assert!(
        c.choice_open(),
        "remapped submit opens the send choice, not direct follow-up"
    );
    key(&mut c, &env, KeyCode::Enter, KeyModifiers::ALT);
    assert_eq!(
        c.queued.back(),
        Some(&("draft".into(), false)),
        "explicit submit remapping owns the chord"
    );
}

#[test]
fn footer_drops_whole_items_at_exact_width_boundaries() {
    for ascii in [false, true] {
        let mut env = Env::new();
        if ascii {
            env.theme = Theme::dark().with_glyphs(crate::ui::theme::Glyphs::Ascii);
        }
        env.keys
            .rebind(Action::Interrupt, &["Ctrl+Shift+F12"])
            .unwrap();
        let c = busy_composer();
        let sep = env.theme.dot_sep();
        for shape in [ComposerShape::Box, ComposerShape::Line] {
            env.ui.composer_shape = shape;
            let hints = c.hint(&env.ctx());
            let frame = if shape == ComposerShape::Box { 6 } else { 0 };
            for width in 0..=120u16 {
                let view = c.view(width, &env.ctx());
                assert_rows_fit(&view.rows, width);
                if width < MIN_BOX_WIDTH as u16 {
                    continue;
                }
                let footer = &view.rows[view.rows.len() - 2];
                let keep = (0..=hints.len())
                    .rev()
                    .find(|&n| text::width(&hints[..n].join(&sep)) <= width as usize - frame)
                    .unwrap();
                let shown = if shape == ComposerShape::Box {
                    assert_eq!(text::line_width(footer), width as usize);
                    footer
                        .spans
                        .iter()
                        .skip(1)
                        .take(footer.spans.len().saturating_sub(2))
                        .map(|s| s.content.as_ref())
                        .collect::<String>()
                } else {
                    assert_eq!(view.rows.len(), 2 + usize::from(keep > 0));
                    if keep > 0 {
                        footer.to_string().trim().to_owned()
                    } else {
                        String::new()
                    }
                };
                assert_eq!(shown, hints[..keep].join(&sep), "width {width}");
                if ascii {
                    assert!(lines(&view.rows).iter().all(|r| r.is_ascii()));
                }
            }
        }
    }
}

#[test]
fn unmatched_completion_rows_are_informational_and_width_safe() {
    for ascii in [false, true] {
        let mut env = Env::new();
        if ascii {
            env.theme = Theme::dark().with_glyphs(crate::ui::theme::Glyphs::Ascii);
        }
        for (draft, message) in [
            ("/zzzz", "No matching commands"),
            ("@zzzz", "No matching files"),
        ] {
            let mut c = with_commands();
            c.set_files(vec!["src/main.rs".into()]);
            c.set_draft(draft);
            assert!(!c.menu_open());
            assert!(screen(&c, &env, 80).first().unwrap().contains(message));
            let row = c.view(80, &env.ctx()).rows.remove(0);
            assert!(
                row.spans
                    .iter()
                    .any(|s| s.content.contains(message) && s.style == env.theme.fg(Tok::Dim))
            );
            for width in 0..=80u16 {
                let view = c.view(width, &env.ctx());
                assert_rows_fit(&view.rows, width);
                assert!((view.cursor.0 as usize) < view.rows.len());
                assert!(view.cursor.1 < width.max(1));
                if ascii {
                    assert!(lines(&view.rows).iter().all(|r| r.is_ascii()));
                }
            }
            assert_eq!(press(&mut c, &env, KeyCode::Tab), ComposerEvent::None);
            assert_eq!(c.draft(), draft, "no completion is selected");
            assert_eq!(
                press(&mut c, &env, KeyCode::Enter),
                ComposerEvent::Submit(draft.into())
            );
            c.set_draft(draft);
            press(&mut c, &env, KeyCode::Left);
            assert!(
                !screen(&c, &env, 80).iter().any(|r| r.contains(message)),
                "inactive query has no empty row"
            );
        }
    }
}

#[test]
fn hints_come_from_the_keymap_and_change_with_state() {
    let env = Env::new();
    let mut c = Composer::new(vec!["hello world".into()], 10);
    c.set_keyboard_enhanced(Some(false));
    let hint = |c: &Composer| {
        screen(c, &env, 110)
            .into_iter()
            .find(|r| r.starts_with('╰'))
            .unwrap()
    };
    let idle = hint(&c);
    // Without the kitty protocol Ctrl+, cannot arrive, so its Ctrl+4 fallback is advertised.
    assert!(
        idle.contains(&format!("{} model", env.keys.label(Action::ModelSelect)))
            && idle.contains(&format!(
                "{} settings",
                env.keys.reachable_label(Action::Settings, false)
            )),
        "{idle:?}"
    );
    c.set_busy(true);
    assert!(
        hint(&c).contains(&format!("{} stop", env.keys.label(Action::Interrupt))),
        "{:?}",
        hint(&c)
    );
    c.set_busy(false);
    typed(&mut c, &env, "hel");
    assert!(c.ghost().is_some(), "history suggests a continuation");
    let drafting = hint(&c);
    typed(&mut c, &env, "x");
    assert!(c.ghost().is_none());
    assert_eq!(
        hint(&c),
        drafting,
        "a suggestion appearing or vanishing leaves the bar unchanged"
    );
    c.clear();
    c.set_commands(commands());
    typed(&mut c, &env, "/m");
    assert!(
        hint(&c).contains(&format!("{} complete", env.keys.label(Action::Complete))),
        "{:?}",
        hint(&c)
    );
    c.clear();
    ctrl(&mut c, &env, 'c');
    assert!(
        hint(&c).contains(&format!(
            "{} again to exit",
            env.keys.label(Action::ClearDraft)
        )),
        "{:?}",
        hint(&c)
    );
    ctrl(&mut c, &env, 'r');
    assert!(hint(&c).contains("accept") && hint(&c).contains("cancel"));
    let mut quiet = Env::new();
    quiet.ui.hints = false;
    let bottom = hint_border(&Composer::new(vec![], 10), &quiet, 80);
    assert!(
        bottom.chars().all(|ch| ch == '─' || ch == '╰' || ch == '╯'),
        "{bottom:?}"
    );
}

#[test]
fn app_shortcuts_come_from_the_keymap_and_remapping_is_honored() {
    let (mut env, mut c) = empty_session();
    let cases = [
        (Action::ModelSelect, KeyCode::Char('m'), KeyModifiers::ALT),
        (Action::ModelRoles, KeyCode::Char('r'), KeyModifiers::ALT),
        (Action::ProviderSetup, KeyCode::Char('p'), KeyModifiers::ALT),
        (Action::Settings, KeyCode::Char(','), KeyModifiers::CONTROL),
        (
            Action::ToolsExpand,
            KeyCode::Char('o'),
            KeyModifiers::CONTROL,
        ),
        (Action::ToolsToggle, KeyCode::Char('o'), KeyModifiers::ALT),
        (
            Action::ThinkingToggle,
            KeyCode::Char('t'),
            KeyModifiers::CONTROL,
        ),
        (Action::ApprovalCycle, KeyCode::BackTab, KeyModifiers::SHIFT),
        (Action::DisplayReset, KeyCode::Char('l'), KeyModifiers::ALT),
        (
            Action::EditExternal,
            KeyCode::Char('g'),
            KeyModifiers::CONTROL,
        ),
        (Action::StatusExpand, KeyCode::Char('s'), KeyModifiers::ALT),
        (Action::WorkTab, KeyCode::Char('x'), KeyModifiers::CONTROL),
    ];
    for (action, code, mods) in cases {
        assert_eq!(
            key(&mut c, &env, code, mods),
            ComposerEvent::Action(action),
            "{action:?}"
        );
    }
    assert_eq!(c.draft(), "", "shortcuts never type text");

    // Ctrl+K is the editor's kill-line by default on every platform, never model selection.
    c.set_draft("keep this draft");
    press(&mut c, &env, KeyCode::Home);
    press(&mut c, &env, KeyCode::Right);
    assert_eq!(ctrl(&mut c, &env, 'k'), ComposerEvent::None);
    assert_eq!(c.draft(), "k", "Ctrl+K cuts to the end of the line");
    c.set_draft("");

    env.keys.rebind(Action::ModelSelect, &["Ctrl+K"]).unwrap();
    assert_eq!(
        ctrl(&mut c, &env, 'k'),
        ComposerEvent::Action(Action::ModelSelect),
        "the remapped chord fires, ahead of the editor's kill-line"
    );
    assert_eq!(
        key(&mut c, &env, KeyCode::Char('m'), KeyModifiers::ALT),
        ComposerEvent::None,
        "the old chord no longer does"
    );
    assert!(
        hint_border(&c, &env, 110).contains("Ctrl+K model"),
        "{:?}",
        hint_border(&c, &env, 110)
    );
}

#[test]
fn the_background_key_acts_only_while_busy_with_an_empty_draft() {
    let (env, mut c) = empty_session();
    assert_eq!(ctrl(&mut c, &env, 'b'), ComposerEvent::None, "idle");
    c.set_busy(true);
    assert_eq!(
        ctrl(&mut c, &env, 'b'),
        ComposerEvent::Action(Action::CommandBackground)
    );
    let hinted = |c: &Composer| {
        screen(c, &env, 100)
            .join("\n")
            .contains("in the background")
    };
    assert!(!hinted(&c), "short commands get no hint");
    c.set_background_hint(true);
    assert!(hinted(&c));
    c.set_busy(false);
    assert!(!hinted(&c), "nothing is running");
    c.set_busy(true);
    c.set_draft("ab");
    assert!(!hinted(&c));
    assert_eq!(ctrl(&mut c, &env, 'b'), ComposerEvent::None);
    press(&mut c, &env, KeyCode::Char('x'));
    assert_eq!(c.draft(), "axb", "in a draft the chord moves the cursor");
}

// ---- editing, keys, submit --------------------------------------------------------------

#[test]
fn grapheme_editing_and_line_keys_work_through_the_editor() {
    let mut env = Env::new();
    // Exercise the editor's Ctrl+K with the app-level shortcut disabled.
    env.keys.rebind(Action::ModelSelect, &[]).unwrap();
    let mut c = composer();
    c.set_draft("a e\u{301}👩‍💻界");
    press(&mut c, &env, KeyCode::Left);
    press(&mut c, &env, KeyCode::Backspace);
    assert_eq!(c.draft(), "a e\u{301}界");
    press(&mut c, &env, KeyCode::Backspace);
    assert_eq!(c.draft(), "a 界");
    press(&mut c, &env, KeyCode::Delete);
    assert_eq!(c.draft(), "a ");
    c.set_draft("界a\n1234");
    press(&mut c, &env, KeyCode::Left);
    press(&mut c, &env, KeyCode::Up);
    press(&mut c, &env, KeyCode::Char('!'));
    assert_eq!(
        c.draft(),
        "界a!\n1234",
        "Up moves between lines before it browses history"
    );
    ctrl(&mut c, &env, 'a');
    ctrl(&mut c, &env, 'k');
    assert_eq!(c.draft(), "\n1234");
    c.set_draft("one two  ");
    ctrl(&mut c, &env, 'w');
    assert_eq!(c.draft(), "one ");
    c.set_draft("abc");
    ctrl(&mut c, &env, 'a');
    ctrl(&mut c, &env, 'd');
    assert_eq!(
        c.draft(),
        "bc",
        "Ctrl-D in a non-empty draft deletes forward"
    );
}

#[test]
fn word_movement_jumps_over_words() {
    let (env, mut c) = empty_session();
    c.set_draft("alpha  beta gamma");
    key(&mut c, &env, KeyCode::Left, KeyModifiers::ALT);
    typed(&mut c, &env, "|");
    assert_eq!(c.draft(), "alpha  beta |gamma");
    key(&mut c, &env, KeyCode::Left, KeyModifiers::CONTROL);
    key(&mut c, &env, KeyCode::Left, KeyModifiers::CONTROL);
    typed(&mut c, &env, "<");
    assert_eq!(c.draft(), "alpha  <beta |gamma");
    key(&mut c, &env, KeyCode::Right, KeyModifiers::ALT);
    typed(&mut c, &env, ">");
    assert_eq!(c.draft(), "alpha  <beta> |gamma");
}

#[test]
fn key_release_events_are_ignored() {
    let (env, mut c) = empty_session();
    for (code, draft) in [(KeyCode::Char('x'), ""), (KeyCode::Enter, "text")] {
        c.set_draft(draft);
        let mut release = event(code, KeyModifiers::NONE);
        release.kind = KeyEventKind::Release;
        assert_eq!(
            c.handle_key(release, &env.ctx()),
            ComposerEvent::None,
            "{code:?}"
        );
        assert_eq!(c.draft(), draft, "release of {code:?}");
    }
}

#[test]
fn newline_keys_insert_and_enter_submits_without_trimming_or_sending_blanks() {
    let env = Env::new();
    for (enhanced, alt_enter, expected) in [
        (None, true, "one\ntwo\n\nthree"),
        (Some(false), false, "one\ntwo\nthree"),
    ] {
        let mut c = composer();
        c.set_keyboard_enhanced(enhanced);
        typed(&mut c, &env, "one");
        assert_eq!(
            key(&mut c, &env, KeyCode::Enter, KeyModifiers::SHIFT),
            ComposerEvent::None
        );
        typed(&mut c, &env, "two");
        if alt_enter {
            key(&mut c, &env, KeyCode::Enter, KeyModifiers::ALT);
        }
        // A terminal-side Shift+Enter -> 0x0A mapping is decoded as Ctrl+J.
        ctrl(&mut c, &env, 'j');
        typed(&mut c, &env, "three");
        assert_eq!(c.draft(), expected, "enhanced={enhanced:?}");
        assert_eq!(
            press(&mut c, &env, KeyCode::Enter),
            ComposerEvent::Submit(expected.into())
        );
        assert_eq!(c.draft(), "");
        for blank in ["", "   "] {
            typed(&mut c, &env, blank);
            assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
            assert_eq!(c.draft(), blank, "whitespace is not discarded");
        }
        assert_eq!(c.history().last().unwrap(), expected);
    }
}

#[test]
fn busy_queue_distinguishes_steering_followups_and_survives_interrupt() {
    let (env, mut c) = busy_session();
    typed(&mut c, &env, "steer");
    assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    assert!(c.choice_open(), "Enter asks before routing the draft");
    assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    typed(&mut c, &env, "later");
    key(&mut c, &env, KeyCode::Enter, KeyModifiers::ALT);
    assert_eq!(ctrl(&mut c, &env, 'c'), ComposerEvent::Interrupt);
    assert_eq!(c.take_steering(), vec!["steer"]);
    assert_eq!(c.take_follow_up().as_deref(), Some("later"));
    assert_eq!(c.take_follow_up(), None);
    typed(&mut c, &env, "keep this");
    press(&mut c, &env, KeyCode::Enter);
    press(&mut c, &env, KeyCode::Enter);
    press(&mut c, &env, KeyCode::Up);
    assert_eq!(c.draft(), "keep this");
    press(&mut c, &env, KeyCode::Esc);
    assert_eq!(c.draft(), "");
    assert_eq!(
        c.take_steering(),
        vec!["keep this"],
        "Esc cancels the edit, not the queued message"
    );
}

#[test]
fn pending_input_counts_routable_and_explicit_messages_but_not_deferred_follow_ups() {
    let (env, mut c) = busy_session();
    assert!(!c.has_pending_input());
    typed(&mut c, &env, "later");
    key(&mut c, &env, KeyCode::Enter, KeyModifiers::ALT);
    assert!(
        !c.has_pending_input(),
        "an after-turn follow-up must not end waits"
    );
    typed(&mut c, &env, "steer");
    press(&mut c, &env, KeyCode::Enter);
    press(&mut c, &env, KeyCode::Enter);
    assert!(c.has_pending_input());
    assert!(c.has_pending_input(), "checking never consumes the input");
    assert_eq!(c.take_steering(), vec!["steer"]);
    assert!(!c.has_pending_input());
    // Input the agent could not route is deferred and stops counting, so waits cannot loop.
    c.defer_messages(vec!["deferred".into()]);
    assert!(!c.has_pending_input());
    // Restored routable input counts again.
    c.restore_pending_messages(vec!["restored".into()]);
    assert!(c.has_pending_input());
}

#[test]
fn busy_hints_follow_the_draft_and_queue() {
    let (env, mut c) = busy_session();
    let submit = env.keys.label(Action::Submit);
    let follow_up = env.keys.label(Action::FollowUp);
    let hints = |c: &Composer| c.hint(&env.ctx());
    assert!(
        hints(&c)
            .iter()
            .all(|h| !h.contains("steer") && !h.contains("queued")),
        "an empty Enter with nothing queued advertises no send: {:?}",
        hints(&c)
    );
    typed(&mut c, &env, "later");
    assert!(hints(&c).contains(&format!("{submit} choose send action")));
    assert!(hints(&c).contains(&format!("{follow_up} send after turn")));
    c.set_draft("");
    c.queued.push_back(("oldest".into(), false));
    c.queued.push_back(("newer".into(), true));
    assert!(
        hints(&c).contains(&format!("{submit} stop or keep")),
        "an empty Enter with a queue stops the turn: {:?}",
        hints(&c)
    );
    assert!(
        hints(&c)
            .iter()
            .all(|h| !h.contains("steer") && !h.contains("after turn")),
        "an empty draft neither steers nor queues"
    );
}

#[test]
fn queue_preview_tracks_the_input_that_owns_enter_and_up() {
    let (env, mut c) = busy_session();
    c.queued.push_back(("later".into(), true));
    let show = |c: &Composer, width| screen(c, &env, width).join("\n");
    let narrow = show(&c, 40);
    assert_eq!(narrow.matches("Enter stop or keep").count(), 1);
    assert!(!narrow.contains("Up edit"));
    c.set_draft("new direction");
    let draft = show(&c, 96);
    assert!(draft.contains("choose send action") && draft.contains("later"));
    assert!(!draft.contains("stop or keep") && !draft.contains("edit last"));
    press(&mut c, &env, KeyCode::Enter);
    let choosing = show(&c, 96);
    assert!(choosing.contains("Enter confirm") && !choosing.contains("edit last"));
    press(&mut c, &env, KeyCode::Esc);
    c.set_draft("");
    ctrl(&mut c, &env, 'r');
    let searching = show(&c, 96);
    assert!(searching.contains("search") && !searching.contains("stop or keep"));
    press(&mut c, &env, KeyCode::Esc);
    assert!(show(&c, 96).contains("edit last"));
    press(&mut c, &env, KeyCode::Up);
    assert_eq!(c.draft(), "later");
    press(&mut c, &env, KeyCode::Esc);
    c.set_busy(false);
    assert!(show(&c, 96).contains("Enter send oldest"));
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("later".into())
    );
}

#[test]
fn busy_queue_panel_counts_messages_beyond_its_three_rows() {
    let (env, mut c) = busy_session();
    for index in 0..3 {
        c.queued.push_back((format!("message {index}"), false));
    }
    let rows = screen(&c, &env, 100).join("\n");
    assert!(!rows.contains("more queued"), "{rows}");
    c.queued.push_back(("message 3".into(), true));
    c.queued.push_back(("message 4".into(), false));
    let rows = screen(&c, &env, 100).join("\n");
    assert!(rows.contains("+2 more queued"), "{rows}");
    assert!(
        !rows.contains("message 4"),
        "only three messages are listed: {rows}"
    );
    assert!(
        rows.contains(&format!(
            "5 queued · {} stop or keep · {} edit last · /queue manage",
            env.keys.label(Action::Submit),
            env.keys.label(Action::SelectUp)
        )),
        "{rows}"
    );
}

#[test]
fn empty_enter_asks_before_stopping_and_only_the_explicit_stop_sends_the_oldest() {
    let mut env = Env::new();
    for follow_up in [false, true] {
        let mut c = busy_composer();
        c.set_draft("send now");
        if follow_up {
            key(&mut c, &env, KeyCode::Enter, KeyModifiers::ALT);
        } else {
            press(&mut c, &env, KeyCode::Enter);
            press(&mut c, &env, KeyCode::Enter);
        }
        c.set_draft("keep queued");
        key(&mut c, &env, KeyCode::Enter, KeyModifiers::ALT);
        let queued = c.queued_messages();
        let history = c.history();
        assert_eq!(queued.len(), 2);
        // The default choice keeps the turn running: nothing is sent or removed.
        assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
        assert!(c.choice_open());
        assert_eq!(c.queued_messages(), queued);
        assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
        assert!(!c.choice_open());
        assert_eq!(c.queued_messages(), queued);
        // Only the explicit stop sends the oldest message, once, and keeps the rest queued.
        press(&mut c, &env, KeyCode::Enter);
        press(&mut c, &env, KeyCode::Down);
        assert_eq!(
            press(&mut c, &env, KeyCode::Enter),
            ComposerEvent::Submit("send now".into())
        );
        assert_eq!(c.queued_messages(), vec![("keep queued".into(), true)]);
        assert_eq!(c.history(), history);
        assert_eq!(c.draft(), "");
        assert!(!c.choice_open());
        assert_eq!(c.take_follow_up().as_deref(), Some("keep queued"));
        assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    }
    env.keys.rebind(Action::Submit, &["F2"]).unwrap();
    let mut c = busy_composer();
    c.set_draft("queued");
    key(&mut c, &env, KeyCode::Enter, KeyModifiers::ALT);
    c.set_draft("   ");
    assert_eq!(press(&mut c, &env, KeyCode::F(2)), ComposerEvent::None);
    assert!(!c.choice_open(), "a blank draft never opens a choice");
    assert_eq!(
        c.queued_messages().len(),
        1,
        "a nonempty draft never flushes the queue"
    );
    c.set_draft("");
    assert_eq!(press(&mut c, &env, KeyCode::F(2)), ComposerEvent::None);
    assert!(c.choice_open());
    press(&mut c, &env, KeyCode::Down);
    assert_eq!(
        press(&mut c, &env, KeyCode::F(2)),
        ComposerEvent::Submit("queued".into())
    );
}

#[test]
fn busy_slash_commands_bypass_both_message_queues() {
    let env = Env::new();
    for modifiers in [KeyModifiers::NONE, KeyModifiers::ALT] {
        for command in ["/help", "/model example", "  /unknown"] {
            let mut c = busy_composer();
            c.set_draft("existing follow-up");
            key(&mut c, &env, KeyCode::Enter, KeyModifiers::ALT);
            c.set_draft(command);
            assert_eq!(
                key(&mut c, &env, KeyCode::Enter, modifiers),
                ComposerEvent::Submit(command.into())
            );
            assert_eq!(c.draft(), "");
            assert!(c.take_steering().is_empty());
            assert_eq!(c.take_follow_up().as_deref(), Some("existing follow-up"));
            assert_eq!(c.take_follow_up(), None);
        }
    }
}

#[test]
fn ctrl_c_preserves_busy_draft_and_arms_exit_only_when_idle() {
    let (env, mut c) = empty_session();
    typed(&mut c, &env, "draft");
    assert_eq!(ctrl(&mut c, &env, 'c'), ComposerEvent::None);
    assert_eq!(c.draft(), "", "Ctrl-C clears a non-empty draft");
    assert!(!hint_border(&c, &env, 100).contains("again to exit"));
    assert_eq!(
        ctrl(&mut c, &env, 'c'),
        ComposerEvent::None,
        "first Ctrl-C on an empty idle draft only arms exit"
    );
    assert!(hint_border(&c, &env, 100).contains("again to exit"));
    assert_eq!(ctrl(&mut c, &env, 'c'), ComposerEvent::Exit);

    typed(&mut c, &env, "x");
    ctrl(&mut c, &env, 'c');
    ctrl(&mut c, &env, 'c');
    typed(&mut c, &env, "y");
    assert_eq!(
        ctrl(&mut c, &env, 'c'),
        ComposerEvent::None,
        "typing disarms: this Ctrl-C clears the draft"
    );
    assert_eq!(
        ctrl(&mut c, &env, 'c'),
        ComposerEvent::None,
        "and the next one arms again rather than exiting"
    );

    // Busy: the first Ctrl+C clears the draft (undo brings it back), the next one stops.
    c.set_busy(true);
    typed(&mut c, &env, "busy draft");
    assert_eq!(ctrl(&mut c, &env, 'c'), ComposerEvent::None);
    assert_eq!(c.draft(), "");
    ctrl(&mut c, &env, '-');
    assert_eq!(c.draft(), "busy draft", "a cleared busy draft is undoable");
    let hints = c.hint(&env.ctx());
    assert!(
        hints.contains(&"Ctrl+C clear draft".to_owned())
            && !hints.iter().any(|hint| hint.contains("restore draft")),
        "once restored, the hints describe the draft again: {hints:?}"
    );
    ctrl(&mut c, &env, 'u');
    assert_eq!(ctrl(&mut c, &env, 'c'), ComposerEvent::Interrupt);
}

#[test]
fn ctrl_p_browses_history_up_like_ctrl_n_browses_down_when_no_menu_is_open() {
    let (env, mut c) = session();
    for (ch, draft) in [
        ('p', "recent prompt"),
        ('p', "older prompt"),
        ('n', "recent prompt"),
    ] {
        assert_eq!(ctrl(&mut c, &env, ch), ComposerEvent::None);
        assert_eq!(c.draft(), draft, "Ctrl+{ch}");
    }
}

#[test]
fn up_steps_through_queued_messages_then_into_history_and_down_comes_back() {
    let (env, mut c) = busy_session();
    queue_messages(
        &mut c,
        &[("first", true), ("second", true), ("third", true)],
    );
    let original = c.queued_messages();
    // Queuing records history too, so after the oldest queued message history starts at "third".
    for expected in ["third", "second", "first", "third"] {
        press(&mut c, &env, KeyCode::Up);
        assert_eq!(c.draft(), expected);
    }
    assert_eq!(
        c.queued_messages(),
        original,
        "stepping never drops or reorders"
    );
    press(&mut c, &env, KeyCode::Down);
    assert_eq!(
        c.draft(),
        "",
        "past the newest history entry the draft is empty again"
    );
    press(&mut c, &env, KeyCode::Up);
    press(&mut c, &env, KeyCode::Up);
    assert_eq!(c.draft(), "second");
    press(&mut c, &env, KeyCode::Down);
    assert_eq!(c.draft(), "third");
    press(&mut c, &env, KeyCode::Down);
    assert_eq!(c.draft(), "");
    assert_eq!(c.queued_messages(), original);
    // A changed queue edit keeps its text: arrows do not step away from it.
    press(&mut c, &env, KeyCode::Up);
    typed(&mut c, &env, "!");
    press(&mut c, &env, KeyCode::Up);
    assert_eq!(c.draft(), "third", "history browsing stashes the edit");
    press(&mut c, &env, KeyCode::Down);
    assert_eq!(c.draft(), "third!");
}

#[test]
fn the_newline_hint_names_a_chord_the_terminal_can_send() {
    let (env, mut c) = session();
    c.set_draft("draft");
    for (enhanced, chord) in [(true, "Shift+Enter"), (false, "Ctrl+J")] {
        c.set_keyboard_enhanced(Some(enhanced));
        assert!(c.hint(&env.ctx()).contains(&format!("{chord} newline")));
    }
}

#[test]
fn a_clipboard_image_becomes_a_draft_chip_even_while_history_search_is_open() {
    let (env, mut c) = session();
    typed(&mut c, &env, "look ");
    ctrl(&mut c, &env, 'r');
    assert!(c.search.is_some());
    c.attach_image_bytes(b"png").unwrap();
    assert!(c.search.is_none(), "the image closes the search");
    assert_eq!(c.draft(), "look [Image #1]");
    let path = c.pasted_images[0].to_string_lossy().into_owned();
    assert_eq!(c.expanded_draft(), format!("look \"{path}\""));
    press(&mut c, &env, KeyCode::Backspace);
    assert_eq!(c.draft(), "look ", "the chip is removed whole");
    ctrl(&mut c, &env, '-');
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit(format!("look \"{path}\""))
    );
}

#[test]
fn ctrl_d_exits_only_on_an_empty_idle_draft_and_esc_is_inert_when_idle() {
    let (env, mut c) = empty_session();
    assert_eq!(press(&mut c, &env, KeyCode::Esc), ComposerEvent::None);
    assert_eq!(
        ctrl(&mut c, &env, 'd'),
        ComposerEvent::None,
        "the first press only arms exit"
    );
    assert!(hint_border(&c, &env, 80).contains("again to exit"));
    assert_eq!(ctrl(&mut c, &env, 'd'), ComposerEvent::Exit);
    // Any other key disarms it.
    let mut c = Composer::new(vec![], 10);
    ctrl(&mut c, &env, 'd');
    press(&mut c, &env, KeyCode::Left);
    assert_eq!(ctrl(&mut c, &env, 'd'), ComposerEvent::None);
    c.set_busy(true);
    assert_eq!(
        ctrl(&mut c, &env, 'd'),
        ComposerEvent::None,
        "never exits in the middle of a turn"
    );
    assert_eq!(
        ctrl(&mut c, &env, 'd'),
        ComposerEvent::None,
        "not even on a second press"
    );
    assert_eq!(
        press(&mut c, &env, KeyCode::Esc),
        ComposerEvent::Interrupt,
        "with nothing to close, Esc stops a running turn"
    );
    assert_eq!(ctrl(&mut c, &env, 'c'), ComposerEvent::Interrupt);
    c.set_busy(false);
    c.set_draft("keep");
    assert_ne!(ctrl(&mut c, &env, 'd'), ComposerEvent::Exit);
    assert_ne!(ctrl(&mut c, &env, 'd'), ComposerEvent::Exit);
}

/// A layer name, how to open it on a busy composer, and how to tell it is still open.
type EscLayerCase = (&'static str, fn(&Env) -> Composer, fn(&Composer) -> bool);

#[test]
fn esc_during_a_turn_closes_the_open_layer_before_it_stops() {
    let env = Env::new();
    let cases: [EscLayerCase; 4] = [
        (
            "command menu",
            |env| {
                let mut c = with_commands();
                c.set_busy(true);
                typed(&mut c, env, "/mo");
                c
            },
            |c| c.menu_open(),
        ),
        (
            "history search",
            |env| {
                let mut c = busy_composer();
                ctrl(&mut c, env, 'r');
                c
            },
            |c| c.search.is_some(),
        ),
        (
            "busy chooser",
            |env| open_choice(env, "change the plan"),
            |c| c.choice_open(),
        ),
        (
            "queue edit",
            |_| {
                let mut c = busy_composer();
                queue_messages(&mut c, &[("first", false)]);
                assert!(c.edit_queued(0));
                c
            },
            |c| c.editing_queue.is_some(),
        ),
    ];
    for (label, open, is_open) in cases {
        let mut c = open(&env);
        assert!(is_open(&c), "{label}: opened");
        assert_eq!(
            press(&mut c, &env, KeyCode::Esc),
            ComposerEvent::None,
            "{label}: the first Esc only closes the layer"
        );
        assert!(!is_open(&c), "{label}: closed");
        assert_eq!(
            press(&mut c, &env, KeyCode::Esc),
            ComposerEvent::Interrupt,
            "{label}: with nothing left to close, Esc stops the turn"
        );
    }
}

// ---- history ----------------------------------------------------------------------------

#[test]
fn history_browsing_restores_the_unsent_draft_and_discards_browsed_edits() {
    let (env, mut c) = session();
    c.set_draft("unsent draft");
    press(&mut c, &env, KeyCode::Left);
    press(&mut c, &env, KeyCode::Up);
    assert_eq!(c.draft(), "recent prompt");
    press(&mut c, &env, KeyCode::Char('!'));
    press(&mut c, &env, KeyCode::Up);
    assert_eq!(c.draft(), "older prompt");
    press(&mut c, &env, KeyCode::Up);
    assert_eq!(c.draft(), "older prompt", "stops at the oldest entry");
    press(&mut c, &env, KeyCode::Down);
    assert_eq!(
        c.draft(),
        "recent prompt",
        "the edit made while browsing is not kept"
    );
    press(&mut c, &env, KeyCode::Down);
    press(&mut c, &env, KeyCode::Char('!'));
    assert_eq!(c.draft(), "unsent draf!t", "draft and cursor come back");
    assert_eq!(c.history(), ["older prompt", "recent prompt"]);
    c.clear();
    assert_eq!(press(&mut c, &env, KeyCode::Down), ComposerEvent::None);
    assert_eq!(c.draft(), "", "Down with nothing to browse does nothing");
}

#[test]
fn browsing_a_multiline_entry_moves_within_it_before_leaving_it() {
    let env = Env::new();
    let mut c = Composer::new(vec!["first".into(), "a\nb".into()], 10);
    press(&mut c, &env, KeyCode::Up);
    assert_eq!(c.draft(), "a\nb");
    press(&mut c, &env, KeyCode::Up);
    assert_eq!(c.draft(), "a\nb", "moved to line 1 of the entry");
    press(&mut c, &env, KeyCode::Up);
    assert_eq!(c.draft(), "first");
}

#[test]
fn browsing_past_a_command_keeps_walking_history_until_the_entry_is_edited() {
    let env = Env::new();
    let mut c = Composer::new(
        vec![
            "oldest prompt".into(),
            "/model".into(),
            "newest prompt".into(),
        ],
        10,
    );
    c.set_commands(vec![
        cmd("model", "Choose a model", CommandKind::Builtin),
        cmd("models", "List models", CommandKind::Builtin),
    ]);
    press(&mut c, &env, KeyCode::Up);
    press(&mut c, &env, KeyCode::Up);
    assert_eq!(c.draft(), "/model");
    assert!(!c.menu_open(), "a recalled command does not open the menu");
    press(&mut c, &env, KeyCode::Up);
    assert_eq!(c.draft(), "oldest prompt", "Up keeps browsing history");
    press(&mut c, &env, KeyCode::Down);
    assert_eq!(c.draft(), "/model");
    press(&mut c, &env, KeyCode::Char('s'));
    assert!(
        c.menu_open(),
        "editing the recalled command completes it again"
    );
}

#[test]
fn history_is_bounded_deduplicated_sanitized_and_only_holds_submissions() {
    let env = Env::new();
    let mut c = Composer::new((0..10).map(|n| format!("entry {n}")).collect(), 3);
    assert_eq!(c.history(), ["entry 7", "entry 8", "entry 9"]);
    c.push_history("entry 9".into());
    c.push_history("   ".into());
    c.push_history("bad\x1b[31m!".into());
    assert_eq!(c.history(), ["entry 8", "entry 9", "bad!"]);
    c.handle_paste("pasted");
    assert_eq!(c.history().len(), 3, "paste never records history");
    let mut unlimited = Composer::new(vec!["x".into()], 0);
    typed(&mut unlimited, &env, "y");
    press(&mut unlimited, &env, KeyCode::Enter);
    assert_eq!(
        unlimited.history(),
        ["x", "y"],
        "limit 0 keeps all submissions"
    );
}

#[test]
fn ctrl_r_searches_history_incrementally_above_the_box() {
    let env = Env::new();
    let mut c = Composer::new(
        vec![
            "git status".into(),
            "cargo test".into(),
            "ls".into(),
            "git commit".into(),
            "ls".into(),
        ],
        10,
    );
    c.set_draft("do not lose me");
    ctrl(&mut c, &env, 'r');
    let view = c.view(60, &env.ctx());
    let rows = lines(&view.rows);
    let search_row = rows
        .iter()
        .position(|r| r.starts_with("search"))
        .expect("prompt row above the box");
    assert!(
        search_row >= 2
            && rows[0].contains("ls")
            && rows[1].contains("git commit")
            && rows
                .iter()
                .filter(|r| r.trim_start_matches(['›', ' ']).starts_with("ls"))
                .count()
                == 1
            && rows[search_row + 1..]
                .iter()
                .any(|r| r.contains("do not lose me")),
        "newest first, each once, list and prompt above the input: {rows:?}"
    );
    assert_eq!(
        view.cursor,
        (search_row as u16, 9),
        "the cursor sits in the search prompt"
    );
    typed(&mut c, &env, "git");
    let rows = screen(&c, &env, 60);
    assert!(
        rows.iter().any(|r| r.contains("git commit"))
            && rows.iter().any(|r| r.contains("git status"))
            && !rows.iter().any(|r| r.contains("cargo test")),
        "{rows:?}"
    );
    press(&mut c, &env, KeyCode::Down);
    assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    assert_eq!(
        c.draft(),
        "git status",
        "Enter loads the selected entry without sending it"
    );
    assert_eq!(c.history().len(), 5);
    assert!(
        !screen(&c, &env, 60).iter().any(|r| r.starts_with("search")),
        "search closes"
    );
}

#[test]
fn search_cancel_keeps_the_draft_and_ctrl_r_again_selects_the_next_match() {
    let env = Env::new();
    let mut c = Composer::new(vec!["alpha one".into(), "alpha two".into()], 10);
    c.set_draft("my draft");
    ctrl(&mut c, &env, 'r');
    typed(&mut c, &env, "alpha");
    ctrl(&mut c, &env, 'r');
    press(&mut c, &env, KeyCode::Enter);
    assert_eq!(
        c.draft(),
        "alpha one",
        "Ctrl-R again moved to the older match"
    );
    c.set_draft("my draft");
    ctrl(&mut c, &env, 'r');
    c.handle_paste("alpha\nx");
    let rows = screen(&c, &env, 60);
    assert!(
        rows.iter()
            .any(|r| r.starts_with("search") && r.contains("alpha x")),
        "paste is a single line in the query: {rows:?}"
    );
    assert!(rows.iter().any(|r| r.contains("No matching history")));
    assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    assert_eq!(c.draft(), "my draft", "Enter with no match changes nothing");
    ctrl(&mut c, &env, 'r');
    typed(&mut c, &env, "zzz");
    press(&mut c, &env, KeyCode::Esc);
    assert_eq!(c.draft(), "my draft");
    assert!(!screen(&c, &env, 60).iter().any(|r| r.starts_with("search")));
    assert_eq!(
        press(&mut c, &env, KeyCode::Esc),
        ComposerEvent::None,
        "closing the search consumed Esc"
    );
}

// ---- ghost suggestions ------------------------------------------------------------------

#[test]
fn subcommand_menu_lists_filters_and_completes_without_submitting() {
    let (env, mut c) = empty_session();
    c.set_commands(vec![cmd(
        "improve",
        "Self-improvement",
        CommandKind::Builtin,
    )]);
    c.set_argument_completions(vec!["/improve jobs".into(), "/improve stop".into()]);
    typed(&mut c, &env, "/improve ");
    assert!(c.menu_open(), "a space should reveal subcommands");
    let rows = screen(&c, &env, 80);
    assert!(rows.iter().any(|row| row.contains("improve jobs")));
    assert!(rows.iter().any(|row| row.contains("improve stop")));
    press(&mut c, &env, KeyCode::Down);
    assert_eq!(press(&mut c, &env, KeyCode::Tab), ComposerEvent::None);
    assert_eq!(c.draft(), "/improve stop");
    assert!(!c.menu_open());
    c.set_draft("/improve jo");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("/improve jo".into())
    );
    assert_eq!(c.draft(), "");
}

#[test]
fn model_settings_completion_preserves_bare_model_selection() {
    let (env, mut c) = empty_session();
    c.set_commands(vec![cmd("model", "Switch model", CommandKind::Builtin)]);
    c.set_argument_completions(vec!["/model settings".into(), "/model defaults".into()]);
    typed(&mut c, &env, "/model");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("/model".into())
    );
    c.set_draft("/model ");
    assert!(c.menu_open(), "a space should reveal model settings");
    assert!(
        screen(&c, &env, 80)
            .iter()
            .any(|row| row.contains("model settings"))
    );
    c.set_draft("/model se");
    assert_eq!(press(&mut c, &env, KeyCode::Tab), ComposerEvent::None);
    assert_eq!(c.draft(), "/model settings");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("/model settings".into())
    );
    c.set_draft("/model de");
    assert_eq!(press(&mut c, &env, KeyCode::Tab), ComposerEvent::None);
    assert_eq!(c.draft(), "/model defaults");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("/model defaults".into())
    );
}

#[test]
fn nested_argument_menus_show_only_the_next_word_and_respect_input_controls() {
    let (env, mut c) = empty_session();
    c.set_commands(vec![cmd("skills", "Skills", CommandKind::Builtin)]);
    c.set_argument_completions(vec![
        "/skills list".into(),
        "/skills enable review".into(),
        "/skills enable review --user".into(),
        "/skills enable lint".into(),
    ]);
    c.set_draft("/skills ");
    assert_eq!(
        c.menu.as_ref().unwrap().matches.len(),
        2,
        "nested choices collapse to one enable row"
    );
    c.set_draft("/skills enable ");
    let rows = screen(&c, &env, 80);
    assert!(rows.iter().any(|row| row.contains("skills enable review")));
    assert!(rows.iter().any(|row| row.contains("skills enable lint")));
    assert!(!rows.iter().any(|row| row.contains("--user")));
    press(&mut c, &env, KeyCode::Tab);
    typed(&mut c, &env, " ");
    assert_eq!(c.ghost(), Some("--user"));
    assert!(c.menu_open());
    press(&mut c, &env, KeyCode::Esc);
    assert!(!c.menu_open());
    assert_eq!(c.draft(), "/skills enable review ");
    typed(&mut c, &env, "--u");
    assert!(c.menu_open());
    press(&mut c, &env, KeyCode::Left);
    assert!(!c.menu_open());
    press(&mut c, &env, KeyCode::End);
    assert!(c.menu_open());
    for width in 1..100 {
        assert!(
            screen(&c, &env, width)
                .iter()
                .all(|row| text::width(row) <= width as usize)
        );
    }
    c.set_busy(true);
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("/skills enable review --u".into())
    );
    assert_eq!(c.draft(), "");
    assert!(c.take_steering().is_empty());
    c.set_draft("");
    c.handle_paste("/skills enable ");
    assert!(c.menu_open());
    assert_eq!(c.draft(), "/skills enable ");
    c.set_draft("/skills nope");
    assert!(
        screen(&c, &env, 80)
            .iter()
            .any(|row| row.contains("No matching subcommands"))
    );
    c.set_draft("/skills enable\nreview");
    assert!(!c.menu_open());
    c.set_draft("/unknown ");
    assert!(!c.menu_open());
}

#[test]
fn enter_runs_selected_commands_and_subcommands() {
    let env = Env::new();
    let mut c = Composer::new(Vec::new(), 100);
    c.set_commands(vec![
        cmd("skills", "Skills", CommandKind::Builtin),
        cmd("status", "Status", CommandKind::Builtin),
    ]);
    c.set_argument_completions(vec!["/skills sources".into()]);
    for (draft, expected) in [
        ("/s", "/status"),
        ("/skills", "/skills"),
        ("/skills ", "/skills sources"),
        ("/skills so", "/skills sources"),
        ("/skills sources", "/skills sources"),
    ] {
        c.set_draft(draft);
        assert!(c.menu_open());
        press(&mut c, &env, KeyCode::Down);
        assert_eq!(
            press(&mut c, &env, KeyCode::Enter),
            ComposerEvent::Submit(expected.into())
        );
        assert_eq!(c.draft(), "");
        assert_eq!(c.history().last().map(String::as_str), Some(expected));
    }
}

#[test]
fn typing_after_menu_navigation_requires_a_fresh_explicit_selection() {
    let (env, mut c) = command_session();
    typed(&mut c, &env, "/se");
    press(&mut c, &env, KeyCode::Down);
    typed(&mut c, &env, "t");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("/set".into())
    );
}

#[test]
fn ctrl_c_closes_history_search_during_a_turn_and_the_next_press_stops() {
    let (env, mut c) = command_session();
    c.set_busy(true);
    c.set_draft("keep draft");
    ctrl(&mut c, &env, 'r');
    assert!(c.search.is_some());
    assert_eq!(ctrl(&mut c, &env, 'c'), ComposerEvent::None);
    assert!(c.search.is_none(), "the first press closes the search");
    assert_eq!(c.draft(), "keep draft");
    assert_eq!(ctrl(&mut c, &env, 'c'), ComposerEvent::Interrupt);
    assert_eq!(c.draft(), "keep draft", "stopping never clears the draft");
}

#[test]
fn command_arguments_are_dim_ghosts_without_history_and_complete_without_submitting() {
    let env = Env::new();
    let mut c = Composer::new(Vec::new(), 100);
    c.set_commands(vec![
        cmd("skills", "Manage skills", CommandKind::Builtin),
        cmd("understanding", "Knowledge", CommandKind::Builtin),
    ]);
    c.set_argument_completions(
        vec![
            "/skills sources",
            "/skills enable",
            "/skills enable review",
            "/skills enable review --user",
            "/understanding architecture",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
    );
    typed(&mut c, &env, "/understanding ");
    assert_eq!(c.ghost(), Some("architecture"));
    let view = c.view(60, &env.ctx());
    let ghost = view
        .rows
        .iter()
        .rev()
        .flat_map(|row| &row.spans)
        .find(|span| span.content == "architecture")
        .unwrap();
    assert!(ghost.style.add_modifier.contains(Modifier::DIM));
    assert_eq!(c.draft(), "/understanding ");
    assert_eq!(press(&mut c, &env, KeyCode::Tab), ComposerEvent::None);
    assert_eq!(c.draft(), "/understanding architecture");
    c.set_draft("/skills so");
    assert_eq!(c.ghost(), Some("urces"));
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("/skills so".into())
    );
    assert_eq!(c.draft(), "");
    c.set_draft("/skills enable ");
    assert_eq!(c.ghost(), Some("review"));
    press(&mut c, &env, KeyCode::Right);
    assert_eq!(c.draft(), "/skills enable review");
    typed(&mut c, &env, " --u");
    assert_eq!(c.ghost(), Some("ser"));
    press(&mut c, &env, KeyCode::Tab);
    assert_eq!(c.draft(), "/skills enable review --user");
    for width in 1..50 {
        c.set_draft("/understanding ");
        assert!(
            screen(&c, &env, width)
                .iter()
                .all(|line| text::width(line) <= width as usize)
        );
    }
}

#[test]
fn command_ghosts_prefer_metadata_and_respect_dismissal_cursor_and_busy_state() {
    let env = Env::new();
    let mut c = Composer::new(
        vec!["/skills stale-history".into(), "/custom remembered".into()],
        100,
    );
    c.set_argument_completions(vec![
        "/skills sources".into(),
        "/skills sources".into(),
        "/skills bad\ncommand".into(),
    ]);
    assert_eq!(c.argument_completions, vec!["/skills sources"]);
    c.set_draft("/skills ");
    assert_eq!(c.ghost(), Some("sources"));
    press(&mut c, &env, KeyCode::Esc);
    assert_eq!(c.ghost(), None);
    press(&mut c, &env, KeyCode::Tab);
    assert_eq!(c.draft(), "/skills ");
    typed(&mut c, &env, "s");
    assert_eq!(c.ghost(), Some("ources"));
    press(&mut c, &env, KeyCode::Left);
    assert_eq!(c.ghost(), None);
    press(&mut c, &env, KeyCode::End);
    c.set_busy(true);
    assert_eq!(c.ghost(), None);
    c.set_busy(false);
    assert_eq!(c.ghost(), Some("ources"));
    c.set_draft("/custom ");
    assert_eq!(
        c.ghost(),
        Some("remembered"),
        "unregistered argument choices still use history"
    );
    c.set_draft("/skills sources");
    assert_eq!(c.ghost(), None);
}

#[test]
fn ghost_suggestion_is_dim_and_only_changes_the_draft_when_accepted() {
    let (env, mut c) = session();
    typed(&mut c, &env, "rec");
    let view = c.view(60, &env.ctx());
    let row = &view.rows[1];
    assert!(
        lines(&view.rows)[1].contains("recent prompt"),
        "{:?}",
        lines(&view.rows)
    );
    let ghost = row
        .spans
        .iter()
        .find(|s| s.content.as_ref() == "ent prompt")
        .expect("ghost span");
    assert!(
        ghost.style.add_modifier.contains(Modifier::DIM)
            && ghost.style.fg == env.theme.fg(Tok::Dim).fg,
        "ghost is dim"
    );
    let typed_span = row
        .spans
        .iter()
        .find(|s| s.content.contains("rec") && !s.content.contains("│"))
        .unwrap();
    assert!(!typed_span.style.add_modifier.contains(Modifier::DIM));
    assert_eq!(
        view.cursor,
        (1, 5),
        "the cursor stays after the typed text, before the ghost"
    );
    assert_eq!(c.draft(), "rec");
    press(&mut c, &env, KeyCode::Tab);
    assert_eq!(c.draft(), "recent prompt");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("recent prompt".into())
    );
}

#[test]
fn word_ghost_fills_from_learned_words_and_tab_accepts_it() {
    let env = Env::new();
    let mut c = Composer::new(Vec::new(), 100);
    c.words.learn_prompt("authentication flow");
    typed(&mut c, &env, "aut");
    assert_eq!(c.ghost(), Some("hentication"));
    press(&mut c, &env, KeyCode::Tab);
    assert_eq!(c.editor.text, "authentication");
}

#[test]
fn history_ghost_takes_precedence_over_word_ghost() {
    let env = Env::new();
    let mut c = Composer::new(vec!["aut-run the tests".into()], 100);
    c.words.learn_prompt("authentication flow");
    typed(&mut c, &env, "aut");
    assert_eq!(c.ghost(), Some("-run the tests"));
}

#[test]
fn word_completion_off_shows_no_word_ghost_and_learns_nothing() {
    let env = Env::new();
    let mut c = Composer::new(Vec::new(), 100);
    c.set_word_completion(false);
    typed(&mut c, &env, "zebrafish report");
    press(&mut c, &env, KeyCode::Enter);
    assert!(c.words.is_empty(), "nothing learned while disabled");
    // Prompt-history completion remains independent of learned-word completion.
    c.history.clear();
    c.words.learn_prompt("zebrafish");
    typed(&mut c, &env, "zeb");
    assert_eq!(c.ghost(), None);
}

#[test]
fn submitting_learns_words_and_saves_them_for_the_next_session() {
    let env = Env::new();
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("learned-words.json");
    let mut c = Composer::new(Vec::new(), 100);
    c.load_learned_words(store.clone());
    typed(&mut c, &env, "zebrafish report");
    press(&mut c, &env, KeyCode::Enter);
    assert!(store.is_file(), "learned words saved after submit");
    let mut next = Composer::new(Vec::new(), 100);
    next.load_learned_words(store);
    typed(&mut next, &env, "zeb");
    assert_eq!(next.ghost(), Some("rafish"));
}

#[test]
fn right_accepts_the_ghost_enter_sends_only_typed_text_and_esc_hides_it_until_editing() {
    let (env, mut c) = session();
    typed(&mut c, &env, "old");
    press(&mut c, &env, KeyCode::Right);
    assert_eq!(c.draft(), "older prompt");
    c.clear();
    typed(&mut c, &env, "old");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("old".into()),
        "the suggestion is not sent"
    );
    typed(&mut c, &env, "rec");
    assert_eq!(press(&mut c, &env, KeyCode::Esc), ComposerEvent::None);
    assert!(
        !screen(&c, &env, 60)[1].contains("recent prompt"),
        "Esc hides the suggestion"
    );
    assert_eq!(press(&mut c, &env, KeyCode::Tab), ComposerEvent::None);
    assert_eq!(c.draft(), "rec", "and Tab no longer accepts it");
    for _ in 0..3 {
        press(&mut c, &env, KeyCode::Backspace);
    }
    typed(&mut c, &env, "rec");
    assert!(
        screen(&c, &env, 60)[1].contains("recent prompt"),
        "editing away and back brings it back"
    );
}

#[test]
fn ghost_appears_only_at_the_end_of_an_idle_draft_and_prefers_the_newest_entry() {
    let env = Env::new();
    let mut c = Composer::new(
        vec![
            "e\u{301}clair old".into(),
            "ex newer".into(),
            "e\u{301}clair new".into(),
        ],
        10,
    );
    typed(&mut c, &env, "e");
    assert_eq!(
        c.ghost(),
        Some("x newer"),
        "never offer half of a combining sequence"
    );
    c.set_draft("e\u{301}");
    assert_eq!(c.ghost(), Some("clair new"));
    press(&mut c, &env, KeyCode::Left);
    assert_eq!(c.ghost(), None, "no suggestion mid-line");
    press(&mut c, &env, KeyCode::End);
    assert!(c.ghost().is_some());
    c.set_busy(true);
    assert_eq!(c.ghost(), None, "no suggestion while a turn runs");
    assert!(!screen(&c, &env, 60)[1].contains("clair"));
    assert_eq!(press(&mut c, &env, KeyCode::Tab), ComposerEvent::None);
    assert_eq!(c.draft(), "e\u{301}");
    c.set_busy(false);
    c.clear();
    assert_eq!(c.ghost(), None, "an empty draft has no suggestion");
    c.set_draft("ex newer");
    assert_eq!(c.ghost(), None, "an exact match leaves nothing to suggest");
}

#[test]
fn multiline_ghost_wraps_inside_the_box_and_fits_the_width() {
    let env = Env::new();
    let mut c = Composer::new(
        vec!["start of a long multi\nline entry that goes on".into()],
        10,
    );
    typed(&mut c, &env, "start");
    for width in [8u16, 12, 30] {
        let view = c.view(width, &env.ctx());
        assert_rows_fit(&view.rows, width);
        assert!((view.cursor.0 as usize) < view.rows.len());
    }
}

// ---- paste ------------------------------------------------------------------------------

#[test]
fn long_pastes_collapse_and_expand_on_submit_short_pastes_stay_literal() {
    let (env, mut c) = empty_session();
    let long: String = (1..=25).map(|n| format!("line {n}\n")).collect();
    c.handle_paste("small\npaste");
    assert_eq!(
        c.draft(),
        "small\npaste",
        "short pastes are inserted as typed"
    );
    c.clear();
    typed(&mut c, &env, "before ");
    c.handle_paste(&long);
    assert_eq!(c.draft(), "before [Pasted text #1 +25 lines]");
    assert!(screen(&c, &env, 60)[1].contains("[Pasted text #1 +25 lines]"));
    typed(&mut c, &env, " after");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit(format!("before {long} after"))
    );
    assert!(
        c.history().last().unwrap().contains("line 25"),
        "history keeps what was actually sent"
    );
    c.handle_paste(&"x".repeat(2001));
    assert_eq!(
        c.draft(),
        "[Pasted text #2 +1 line]",
        "very long single lines collapse as well"
    );
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("x".repeat(2001))
    );
    c.handle_paste(&"y".repeat(2000));
    assert!(
        c.draft().starts_with("yyy"),
        "exactly at the limit stays literal"
    );
    c.handle_paste(&"z\n".repeat(20));
    assert!(
        !c.draft().contains("Pasted"),
        "20 lines is not over the limit"
    );
}

#[test]
fn backspace_removes_a_placeholder_whole_and_pasted_lookalikes_are_not_expanded() {
    let (env, mut c) = empty_session();
    let long = "a\n".repeat(30);
    typed(&mut c, &env, "see ");
    c.handle_paste(&long);
    typed(&mut c, &env, " now");
    // Inside or beside text, Backspace and Delete at a placeholder edge remove all of it at once.
    for _ in 0..4 {
        press(&mut c, &env, KeyCode::Left);
    }
    press(&mut c, &env, KeyCode::Backspace);
    assert_eq!(c.draft(), "see  now", "the placeholder goes as a unit");
    ctrl(&mut c, &env, '-');
    assert_eq!(
        c.draft(),
        "see [Pasted text #1 +30 lines] now",
        "undo restores it"
    );
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit(format!("see {long} now")),
        "a restored placeholder still expands"
    );
    c.handle_paste(&long);
    press(&mut c, &env, KeyCode::Home);
    press(&mut c, &env, KeyCode::Delete);
    assert_eq!(c.draft(), "", "Delete at the leading edge removes it too");

    c.handle_paste(&long);
    let first = c.draft();
    c.handle_paste(&format!("{}\n{first}", "b\n".repeat(25)));
    assert!(c.draft().contains("#4"), "{}", c.draft());
    let sent = match press(&mut c, &env, KeyCode::Enter) {
        ComposerEvent::Submit(t) => t,
        other => panic!("{other:?}"),
    };
    assert!(
        sent.starts_with(&long) && sent.contains(&"b\n".repeat(25)),
        "both placeholders expand"
    );
    assert!(
        sent.ends_with(&first),
        "text inside a paste that looks like a placeholder stays literal: {sent:?}"
    );
    // Placeholders do not leak into the next draft.
    typed(&mut c, &env, "[Pasted text #1 +30 lines]");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("[Pasted text #1 +30 lines]".into())
    );
}

#[test]
fn paste_never_submits_and_is_sanitized() {
    let (env, mut c) = empty_session();
    c.handle_paste("one\r\ntwo\rthree\x1b[31m\x07");
    assert_eq!(c.draft(), "one\ntwo\nthree");
    key(&mut c, &env, KeyCode::Enter, KeyModifiers::ALT);
    assert_eq!(c.history().len(), 0);
}

#[test]
fn guarded_raw_paste_never_submits_or_steers_an_active_turn() {
    let env = Env::new();
    for busy in [false, true] {
        let mut c = Composer::new(vec![], 10);
        c.set_busy(busy);
        let mut guard = crate::ui::input::PasteGuard::default();
        let now = std::time::Instant::now();
        for ch in "first line\nsecond line\n".chars() {
            let code = if ch == '\n' {
                KeyCode::Enter
            } else {
                KeyCode::Char(ch)
            };
            let key = KeyEvent::new(code, KeyModifiers::NONE);
            let event = if let Some(text) = guard.text_for_key(key, true, now) {
                c.handle_paste(text);
                ComposerEvent::None
            } else {
                c.handle_key(key, &env.ctx())
            };
            assert_eq!(event, ComposerEvent::None);
        }
        assert_eq!(c.draft(), "first line\nsecond line\n");
        assert!(c.history().is_empty());
        assert!(c.take_steering().is_empty());
        assert!(c.take_explicit_steering().is_empty());
        assert!(c.take_follow_up().is_none());
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(
            guard.text_for_key(enter, false, now + std::time::Duration::from_secs(1)),
            None
        );
        let event = c.handle_key(enter, &env.ctx());
        if busy {
            assert_eq!(event, ComposerEvent::None);
            assert!(!c.choice_open());
            assert_immediate_routes(&mut c, BusySend::Redirect, "first line\nsecond line\n");
        } else {
            assert_eq!(
                event,
                ComposerEvent::Submit("first line\nsecond line\n".into())
            );
        }
    }
}

// ---- slash menu -------------------------------------------------------------------------

#[test]
fn slash_opens_a_grouped_menu_above_the_box_that_filters_fuzzily_as_you_type() {
    let (env, mut c) = command_session();
    assert!(!c.menu_open());
    typed(&mut c, &env, "/");
    assert!(c.menu_open());
    // Everything above the box's top border is the menu.
    let menu = |c: &Composer| {
        let rows = screen(c, &env, 80);
        let top = rows.iter().position(|r| r.starts_with('╭')).unwrap();
        assert_eq!(rows.len(), top + 4, "the box stays at the bottom: {rows:?}");
        rows[..top].to_vec()
    };
    let rows = menu(&c);
    assert!(rows.len() > 2, "menu rows come before the box: {rows:?}");
    for name in ["help", "model", "settings"] {
        assert!(rows.iter().any(|r| r.contains(name)), "{name}: {rows:?}");
    }
    assert!(
        rows[0].contains("model") && rows[0].contains("Switch model"),
        "name and description on a row, models first: {:?}",
        rows[0]
    );
    assert!(rows[0].trim_end().ends_with("MODELS"), "{rows:?}");
    let settings = rows.iter().position(|r| r.contains("Show help")).unwrap();
    assert!(rows[settings].trim_end().ends_with("SETTINGS"), "{rows:?}");
    assert!(
        !rows[settings + 1].contains("SETTINGS"),
        "a group is named once: {rows:?}"
    );
    typed(&mut c, &env, "mo");
    let names: Vec<_> = menu(&c).iter().map(|r| r.trim().to_owned()).collect();
    assert!(
        names[0].contains("model") && !names[0].contains("modelpreset"),
        "the exact-prefix match leads: {names:?}"
    );
    assert!(
        !names.iter().any(|r| r.ends_with("MODELS")),
        "filtered lists are ranked, not grouped: {names:?}"
    );
    for expected in ["modelpreset", "memory", "remove-dir"] {
        assert!(
            names.iter().any(|r| r.contains(expected)),
            "/mo finds {expected}: {names:?}"
        );
    }
    assert!(
        !names
            .iter()
            .any(|r| r.contains("help") || r.contains("settings")),
        "{names:?}"
    );
    press(&mut c, &env, KeyCode::Backspace);
    press(&mut c, &env, KeyCode::Backspace);
    press(&mut c, &env, KeyCode::Backspace);
    assert!(!c.menu_open(), "deleting the slash closes the menu");
    typed(&mut c, &env, "/zzz");
    assert!(!c.menu_open(), "no match, no selectable menu");
    assert_eq!(screen(&c, &env, 80).len(), 5);
    let empty = &screen(&c, &env, 80)[0];
    assert!(empty.contains("No matching commands"), "{empty}");
    assert!(
        empty.contains("searches settings and help"),
        "the empty menu names the next step: {empty}"
    );
}

#[test]
fn palette_prioritizes_prefix_then_word_start_and_matches_descriptions() {
    let entries = vec![
        cmd("memory", "", CommandKind::Builtin),
        cmd("set-model", "", CommandKind::Builtin),
        cmd("model", "", CommandKind::Builtin),
        cmd("choose", "Switch provider", CommandKind::Builtin),
    ];
    let names: Vec<_> = rank(&entries, "mo")
        .iter()
        .map(|m| entries[m.index].name.as_str())
        .collect();
    assert_eq!(names, ["model", "set-model", "memory"]);
    assert_eq!(rank(&entries, "provider")[0].index, 3);
}

#[test]
fn expert_workflows_require_a_query_in_slash_completion() {
    let entries = ["loop", "cleanse", "advisor", "external-thinking", "goal"]
        .map(|name| cmd(name, "", CommandKind::Builtin));
    let names = |query: &str| {
        rank(&entries, query)
            .iter()
            .map(|m| entries[m.index].name.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(""), ["goal"]);
    for command in &entries {
        assert_eq!(names(&command.name).first(), Some(&command.name.as_str()));
    }
}

#[test]
fn menu_matches_track_the_current_query_synchronously() {
    let mut c = with_commands();
    c.set_draft("/old");
    c.set_draft("/new");
    let menu = c.menu.as_ref().unwrap();
    assert_eq!(menu.query, "new");
    let expected = rank(&c.commands, "new");
    assert_eq!(menu.matches.len(), expected.len());
    assert!(c.menu_open() == !expected.is_empty());
}

#[test]
fn autocomplete_ignores_results_for_a_stale_query() {
    let mut c = composer();
    c.set_files(
        (0..=SYNC_RANK_LIMIT)
            .map(|i| format!("dir/{i}.txt"))
            .collect(),
    );
    c.set_draft("@old");
    c.set_draft("@new");
    c.autocomplete_tx
        .send((
            c.candidates_generation,
            "old".into(),
            Some(0),
            vec![Match {
                index: 0,
                name_hits: Vec::new(),
                desc_hits: Vec::new(),
            }],
        ))
        .unwrap();
    c.refresh();
    let menu = c.menu.as_ref().unwrap();
    assert_eq!(menu.query, "new");
    assert!(menu.matches.is_empty());
}

#[test]
fn autocomplete_drops_results_from_a_previous_candidate_set() {
    let mut c = composer();
    c.set_files(
        (0..=SYNC_RANK_LIMIT)
            .map(|i| format!("dir/{i}.txt"))
            .collect(),
    );
    c.set_draft("@new");
    let stale = c.candidates_generation;
    c.set_files(
        (0..=SYNC_RANK_LIMIT)
            .map(|i| format!("lib/{i}.txt"))
            .collect(),
    );
    assert_ne!(c.candidates_generation, stale);
    // Same query, same file_start, but computed against the previous candidate set.
    c.autocomplete_tx
        .send((
            stale,
            "new".into(),
            Some(0),
            vec![Match {
                index: 0,
                name_hits: Vec::new(),
                desc_hits: Vec::new(),
            }],
        ))
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while c.autocomplete_pending() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(1));
        c.poll_autocomplete();
    }
    let menu = c.menu.as_ref().unwrap();
    assert_eq!(menu.query, "new");
    assert!(!menu.pending);
    assert!(menu.matches.is_empty());
}

#[test]
fn large_file_lists_rank_in_the_background_and_land_on_poll() {
    let mut c = composer();
    c.set_files(
        (0..=SYNC_RANK_LIMIT)
            .map(|i| format!("dir/{i}.txt"))
            .collect(),
    );
    c.set_draft("@1999");
    assert!(c.autocomplete_pending());
    assert!(!c.menu_open());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while c.autocomplete_pending() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(1));
        c.poll_autocomplete();
    }
    assert!(!c.autocomplete_pending());
    assert!(c.menu_open());
    assert_eq!(c.menu.as_ref().unwrap().matches[0].index, 1999);
}

#[test]
fn file_completion_fuzzy_matches_and_preserves_surrounding_draft() {
    let (env, mut c) = session();
    c.set_files(vec!["src/storage/session.rs".into(), "src/app.rs".into()]);
    typed(&mut c, &env, "inspect @ssess");
    assert!(c.menu_open());
    press(&mut c, &env, KeyCode::Tab);
    assert_eq!(c.draft(), "inspect @src/storage/session.rs ");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("inspect @src/storage/session.rs ".into())
    );
}

#[test]
fn file_completion_quotes_paths_with_spaces_so_the_reference_parses_whole() {
    let (env, mut c) = session();
    c.set_files(vec!["docs/My Notes.md".into(), "say \"hi\" now.txt".into()]);
    typed(&mut c, &env, "read @mynotes");
    press(&mut c, &env, KeyCode::Tab);
    assert_eq!(c.draft(), "read @\"docs/My Notes.md\" ");
    c.set_draft("");
    typed(&mut c, &env, "@sayhi");
    press(&mut c, &env, KeyCode::Tab);
    assert_eq!(c.draft(), "@'say \"hi\" now.txt' ");
    assert_eq!(quote_mention("plain/path.rs"), "plain/path.rs");
}

#[test]
fn file_completion_works_mid_draft_but_cursor_movement_never_opens_it() {
    let (env, mut c) = session();
    c.set_files(vec!["src/storage/session.rs".into(), "src/app.rs".into()]);
    c.set_draft("look at  and fix it");
    for _ in 0.." and fix it".len() {
        press(&mut c, &env, KeyCode::Left);
    }
    assert!(!c.menu_open());
    typed(&mut c, &env, "@ssess");
    assert!(
        c.menu_open(),
        "typing a mention mid-draft opens the file menu"
    );
    press(&mut c, &env, KeyCode::Tab);
    assert_eq!(c.draft(), "look at @src/storage/session.rs and fix it");
    assert!(!c.menu_open());
    assert_eq!(
        &c.draft()[c.editor.cursor..],
        "and fix it",
        "the cursor continues after the completed mention"
    );
    // Moving the cursor back to the end of an existing mention does not reopen the menu.
    for _ in 0.." and fix it".len() {
        press(&mut c, &env, KeyCode::Left);
    }
    press(&mut c, &env, KeyCode::Left);
    press(&mut c, &env, KeyCode::Right);
    assert!(!c.menu_open());
}

#[test]
fn file_menu_matches_paths_only_and_an_exact_path_sends_on_the_first_enter() {
    let (env, mut c) = session();
    c.set_files(vec!["src/app.rs".into(), "notes.md".into()]);
    // "project file" is every file's description; matching it would offer every file.
    typed(&mut c, &env, "thanks @prof");
    assert!(
        !c.menu_open(),
        "a word that only fits the description opens nothing"
    );
    c.set_draft("");
    typed(&mut c, &env, "read @src/app.rs");
    assert!(c.menu_open());
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("read @src/app.rs".into()),
        "the typed path already names the file, so Enter sends"
    );
    // A partial path still completes first.
    typed(&mut c, &env, "read @srcapp");
    assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    assert_eq!(c.draft(), "read @src/app.rs ");
}

#[test]
fn menu_rows_have_icons_by_kind_a_pointer_and_a_selected_background() {
    let mut env = Env::new();
    // Every fixture command must be visible so each kind's icon can be checked.
    env.ui.autocomplete_items = 32;
    let mut c = with_commands();
    typed(&mut c, &env, "/");
    let view = c.view(80, &env.ctx());
    let rows = lines(&view.rows);
    let menu_start = 0;
    let row_of = |name: &str| {
        rows[menu_start..]
            .iter()
            .position(|r| r.contains(name))
            .map(|i| i + menu_start)
            .unwrap()
    };
    let t = &env.theme;
    assert!(rows[row_of("help")].contains(&format!("{} help", t.sym(Sym::IconCommand))));
    assert!(
        rows[row_of("skill:review")].contains(&format!("{} skill:review", t.sym(Sym::IconSkill)))
    );
    assert!(rows[row_of("deploy")].contains(&format!("{} deploy", t.sym(Sym::IconSettings))));
    assert!(
        rows[menu_start].starts_with(t.sym(Sym::Pointer))
            && !rows[menu_start + 1].starts_with(t.sym(Sym::Pointer)),
        "{rows:?}"
    );
    let sel_bg = t.bg(Tok::SelectedBg).bg;
    assert!(sel_bg.is_some());
    assert!(
        view.rows[menu_start]
            .spans
            .iter()
            .all(|s| s.style.bg == sel_bg),
        "the whole selected row is highlighted"
    );
    assert!(
        view.rows[menu_start + 1]
            .spans
            .iter()
            .all(|s| s.style.bg.is_none())
    );
    assert_eq!(
        text::line_width(&view.rows[menu_start]),
        80,
        "the selected row spans the width"
    );
    let matched = {
        typed(&mut c, &env, "se");
        c.view(80, &env.ctx()).rows[menu_start].clone()
    };
    let hit = matched
        .spans
        .iter()
        .find(|s| s.style.add_modifier.contains(Modifier::BOLD) && s.content.contains('s'))
        .expect("matched characters are emphasized");
    // On the selection fill an accent would blur into the fill, so matches read in the body color.
    assert_eq!(hit.style.fg, env.theme.fg(Tok::Text).fg);
    let mut ascii = Env::new();
    ascii.theme = Theme::dark().with_glyphs(crate::ui::theme::Glyphs::Ascii);
    let mut c = with_commands();
    typed(&mut c, &ascii, "/");
    let rows = screen(&c, &ascii, 80);
    assert!(
        rows[0].starts_with("> model") && rows.iter().all(|r| r.is_ascii()),
        "ascii pointer and no icons: {rows:?}"
    );
}

#[test]
fn consistent_ux_slash_menu_starts_small_and_finds_legacy_commands() {
    let env = Env::new();
    let mut composer = Composer::new(vec![], 10);
    composer.set_commands(vec![
        cmd("activity", "Open activity", CommandKind::Builtin),
        cmd("workers", "Worker panel", CommandKind::Builtin),
        cmd("custom", "User command", CommandKind::Custom),
    ]);
    composer.set_draft("/");
    let initial = screen(&composer, &env, 80).join("\n");
    assert!(initial.contains("activity") && initial.contains("custom"));
    assert!(!initial.contains("Worker panel"));
    composer.set_draft("/workers");
    assert!(
        screen(&composer, &env, 80)
            .join("\n")
            .contains("Worker panel")
    );
}

#[test]
fn menu_rows_stay_short_and_the_selected_command_shows_usage_and_description() {
    let env = Env::new();
    let description =
        "Switch the active model to something else entirely, now and then for every project";
    let mut c = Composer::new(vec![], 10);
    c.set_commands(vec![
        CommandEntry {
            name: "model".into(),
            description: description.into(),
            kind: CommandKind::Builtin,
            args_hint: Some("[settings|defaults|local]".into()),
        },
        cmd("help", "Show help", CommandKind::Builtin),
    ]);
    typed(&mut c, &env, "/mod");
    let narrow = screen(&c, &env, 60);
    let wide = screen(&c, &env, 110);
    for (rows, width) in [(&narrow, 60), (&wide, 110)] {
        assert!(rows.iter().all(|r| text::width(r) <= width), "{rows:?}");
        let menu = rows.iter().find(|r| r.contains("model")).unwrap();
        assert!(
            !menu.contains("[settings"),
            "usage stays out of the row: {menu}"
        );
        assert!(
            rows.iter()
                .any(|r| r.contains("/model [settings|defaults|local]")),
            "{rows:?}"
        );
    }
    assert!(narrow.iter().any(|r| r.contains('…')), "{narrow:?}");
    assert!(
        wide.iter().any(|r| r.contains("something else entirely")),
        "{wide:?}"
    );
}

#[test]
fn unavailable_slash_commands_stay_discoverable_and_explain_the_requirement() {
    let (env, mut c) = session();
    c.set_commands(vec![cmd("commit", "Commit changes", CommandKind::Builtin)]);
    c.set_command_context(crate::ui::command_surface::AvailabilityContext {
        git: Some(false),
        busy: false,
        session: true,
    });
    typed(&mut c, &env, "/comm");
    let shown = screen(&c, &env, 100).join("\n");
    assert!(shown.contains("commit"), "{shown}");
    assert!(shown.contains("needs a git repository"), "{shown}");
    c.set_command_context(crate::ui::command_surface::AvailabilityContext {
        git: Some(true),
        busy: false,
        session: true,
    });
    let shown = screen(&c, &env, 100).join("\n");
    assert!(!shown.contains("needs a git repository"), "{shown}");
    assert!(shown.contains("Commit changes"), "{shown}");
}

#[test]
fn menu_detail_never_overflows_tiny_widths() {
    let (env, mut c) = empty_session();
    c.set_commands(vec![CommandEntry {
        name: "model".into(),
        description: "Switch the active model to something else entirely".into(),
        kind: CommandKind::Builtin,
        args_hint: Some("[settings|defaults|local]".into()),
    }]);
    typed(&mut c, &env, "/mod");
    for width in [8u16, 9, 14, 20] {
        let view = c.view(width, &env.ctx());
        assert_rows_fit(&view.rows, width);
    }
}

#[test]
fn enter_without_navigation_preserves_typed_commands_and_unknown_names() {
    let (env, mut c) = command_session();
    typed(&mut c, &env, "/sett");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("/sett".into())
    );
    assert_eq!(c.draft(), "");
    assert!(!c.menu_open());
    typed(&mut c, &env, "/help");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("/help".into()),
        "an exact name runs"
    );
    typed(&mut c, &env, "/model");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("/model".into()),
        "exact beats the longer modelpreset"
    );
    typed(&mut c, &env, "/nope");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("/nope".into()),
        "unknown commands go to the controller"
    );
}

#[test]
fn a_pasted_path_is_a_message_not_a_command() {
    assert!(super::is_slash_command("/help"));
    assert!(super::is_slash_command("  /add-dir ~/src/app"));
    assert!(super::is_slash_command("/"));
    assert!(!super::is_slash_command("/Users/me/notes.md"));
    assert!(!super::is_slash_command("/tmp/x explain this file"));
    assert!(!super::is_slash_command("plain text"));

    let (env, mut c) = command_session();
    typed(&mut c, &env, "/Users/me/settings.md");
    assert!(!c.menu_open(), "a path opens no command menu");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("/Users/me/settings.md".into()),
        "Enter sends the path as typed, never a fuzzy command match"
    );

    // While busy a path is routed like any message (the chooser), not run as a command.
    c.set_busy(true);
    typed(&mut c, &env, "/Users/me/notes.md");
    assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    assert!(c.choice_open());
}

#[test]
fn typed_settings_command_with_menu_open_submits_settings_not_a_neighbour() {
    // `/settings` + Enter with the menu open must run `settings`, never another command.
    let (env, mut c) = command_session();
    typed(&mut c, &env, "/settings");
    assert!(c.menu_open());
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("/settings".into())
    );
    assert_eq!(c.draft(), "");
}

#[test]
fn menu_navigation_wraps_and_tab_or_right_completes_the_selection() {
    let (env, mut c) = command_session();
    typed(&mut c, &env, "/se");
    press(&mut c, &env, KeyCode::Down);
    press(&mut c, &env, KeyCode::Tab);
    let second = c.draft();
    assert!(
        second.starts_with('/') && second.ends_with(' ') && second != "/se ",
        "{second:?}"
    );
    c.set_draft("/se");
    let first = {
        press(&mut c, &env, KeyCode::Tab);
        c.draft()
    };
    c.set_draft("/se");
    press(&mut c, &env, KeyCode::Up);
    press(&mut c, &env, KeyCode::Right);
    let last = c.draft();
    assert_ne!(first, last, "Up from the first row wraps to the last");
    assert_ne!(first, second);
    c.set_draft("/mod");
    ctrl(&mut c, &env, 'n');
    press(&mut c, &env, KeyCode::Tab);
    assert_eq!(
        c.draft(),
        "/modelpreset ",
        "Ctrl-N is the keymap's SelectDown"
    );
}

#[test]
fn long_menus_show_autocomplete_items_rows_with_a_scrollbar_and_follow_the_selection() {
    let mut env = Env::new();
    env.ui.autocomplete_items = 5;
    let mut c = Composer::new(vec![], 10);
    c.set_commands(
        (0..20)
            .map(|n| {
                cmd(
                    &format!("cmd{n:02}"),
                    &format!("number {n}"),
                    CommandKind::Custom,
                )
            })
            .collect(),
    );
    typed(&mut c, &env, "/");
    let t = &env.theme;
    let menu = |c: &Composer| {
        let rows = screen(c, &env, 60);
        rows[..rows.len() - 4].to_vec()
    };
    let rows = menu(&c);
    // Five list rows plus the selected command's usage and description.
    assert_eq!(rows.len(), 7);
    assert!(
        rows[0].contains("cmd00")
            && rows[4].contains("cmd04")
            && !rows.iter().any(|r| r.contains("cmd05"))
    );
    assert!(
        rows[4].contains("1/20"),
        "counter on the last row: {rows:?}"
    );
    assert!(
        rows.iter().take(5).all(|r| text::width(r) == 60),
        "{rows:?}"
    );
    assert!(
        rows[0].ends_with(t.sym(Sym::ScrollThumb))
            && rows[1..5]
                .iter()
                .all(|r| r.ends_with(t.sym(Sym::ScrollTrack))),
        "thumb at the top, track below: {rows:?}"
    );
    for _ in 0..5 {
        press(&mut c, &env, KeyCode::Down);
    }
    let rows = menu(&c);
    assert!(
        rows[0].contains("cmd01") && rows[4].contains("cmd05") && rows[4].contains("6/20"),
        "window follows the selection: {rows:?}"
    );
    assert!(
        rows[4].starts_with(t.sym(Sym::Pointer)),
        "the selection is on the last visible row: {rows:?}"
    );
    press(&mut c, &env, KeyCode::Up);
    assert!(
        menu(&c)[3].starts_with(t.sym(Sym::Pointer)) && menu(&c)[0].contains("cmd01"),
        "moving up inside the window does not scroll"
    );
    for _ in 0..4 {
        press(&mut c, &env, KeyCode::Up);
    }
    assert!(menu(&c)[0].starts_with(t.sym(Sym::Pointer)) && menu(&c)[0].contains("cmd00"));
    press(&mut c, &env, KeyCode::Up);
    let rows = menu(&c);
    assert!(
        rows[4].contains("cmd19")
            && rows[4].contains("20/20")
            && rows[4].starts_with(t.sym(Sym::Pointer)),
        "wrapping to the end scrolls it into view: {rows:?}"
    );
    assert!(
        rows[4].ends_with(t.sym(Sym::ScrollThumb)),
        "thumb at the bottom: {rows:?}"
    );
    key(&mut c, &env, KeyCode::PageUp, KeyModifiers::NONE);
    assert!(
        menu(&c)
            .iter()
            .any(|r| r.starts_with(t.sym(Sym::Pointer)) && r.contains("cmd14")),
        "PageUp moves by a page: {:?}",
        menu(&c)
    );
    typed(&mut c, &env, "1");
    let rows = menu(&c);
    assert_eq!(
        rows.len(),
        7,
        "cmd10..cmd19 and more: still limited to five rows"
    );
    assert!(
        rows[0].contains("cmd1") && rows[0].starts_with(t.sym(Sym::Pointer)),
        "typing resets the selection to the top: {rows:?}"
    );
}

#[test]
fn short_menus_have_no_scrollbar_or_counter() {
    let (env, mut c) = empty_session();
    c.set_commands(vec![
        cmd("a", "first", CommandKind::Custom),
        cmd("b", "second", CommandKind::Custom),
    ]);
    typed(&mut c, &env, "/");
    let rows = screen(&c, &env, 40);
    assert_eq!(rows.len(), 8);
    assert!(
        !rows[..4]
            .iter()
            .any(|r| r.contains("/2") || r.contains(env.theme.sym(Sym::ScrollTrack))),
        "{rows:?}"
    );
}

#[test]
fn esc_dismisses_the_menu_until_the_text_changes() {
    let (env, mut c) = command_session();
    typed(&mut c, &env, "/se");
    assert!(c.menu_open());
    assert_eq!(press(&mut c, &env, KeyCode::Esc), ComposerEvent::None);
    assert!(!c.menu_open() && c.draft() == "/se");
    assert_eq!(screen(&c, &env, 80).len(), 4, "no menu rows");
    typed(&mut c, &env, "t");
    assert!(c.menu_open(), "typing reopens the menu");
    press(&mut c, &env, KeyCode::Esc);
    press(&mut c, &env, KeyCode::Backspace);
    assert!(
        c.menu_open(),
        "any change reopens it, even back to the dismissed prefix"
    );
    press(&mut c, &env, KeyCode::Esc);
    typed(&mut c, &env, "t");
    assert!(c.menu_open());
    c.set_busy(true);
    assert_eq!(
        press(&mut c, &env, KeyCode::Esc),
        ComposerEvent::None,
        "Esc closes the menu without stopping the turn"
    );
    assert!(!c.menu_open());
    assert_eq!(
        press(&mut c, &env, KeyCode::Esc),
        ComposerEvent::Interrupt,
        "with the menu closed, Esc stops the turn"
    );
    assert_eq!(
        ctrl(&mut c, &env, 'c'),
        ComposerEvent::None,
        "Ctrl+C clears the draft first"
    );
    assert_eq!(ctrl(&mut c, &env, 'c'), ComposerEvent::Interrupt);
}

#[test]
fn the_menu_applies_only_to_a_single_slash_word_at_the_end_with_commands_registered() {
    let env = Env::new();
    let mut plain = composer();
    typed(&mut plain, &env, "/mo");
    assert!(!plain.menu_open(), "no commands registered, no menu");
    let mut c = with_commands();
    typed(&mut c, &env, "/model ");
    assert!(!c.menu_open(), "a space ends command completion");
    typed(&mut c, &env, "gpt");
    assert!(!c.menu_open());
    c.set_draft("not /a command");
    assert!(!c.menu_open());
    c.set_draft("/mo\nmore");
    assert!(!c.menu_open(), "a newline counts as whitespace");
    c.set_draft("/mo");
    assert!(c.menu_open());
    press(&mut c, &env, KeyCode::Left);
    assert!(!c.menu_open(), "the cursor must be at the end");
    press(&mut c, &env, KeyCode::End);
    assert!(c.menu_open());
    ctrl(&mut c, &env, 'r');
    assert!(!c.menu_open(), "history search replaces the menu");
    press(&mut c, &env, KeyCode::Esc);
    c.set_commands(vec![]);
    assert!(!c.menu_open(), "clearing the commands closes it");
}

#[test]
fn registered_commands_are_sanitized_and_untrusted_names_rejected() {
    let (env, mut c) = empty_session();
    c.set_commands(vec![
        cmd(
            "review",
            "check\x1b]0;owned\x07 this\ndiff",
            CommandKind::Custom,
        ),
        cmd("review", "duplicate", CommandKind::Custom),
        cmd(" padded ", "bad", CommandKind::Custom),
        cmd("/slash", "bad", CommandKind::Custom),
        cmd("", "bad", CommandKind::Custom),
        cmd("tab\tname", "bad", CommandKind::Custom),
    ]);
    typed(&mut c, &env, "/");
    let rows = screen(&c, &env, 80);
    assert_eq!(rows.len(), 7, "only one command survives: {rows:?}");
    assert!(
        rows[0].contains("review")
            && rows[0].contains("check this diff")
            && !rows[0].contains("owned")
            && !rows[0].contains('\x1b'),
        "{:?}",
        rows[0]
    );
}

#[test]
fn menu_and_search_rows_never_exceed_any_width() {
    let (env, mut c) = command_session();
    typed(&mut c, &env, "/");
    for width in 0..=60u16 {
        let view = c.view(width, &env.ctx());
        assert_rows_fit(&view.rows, width);
    }
    c.clear();
    c.push_history("a long history entry 日本語日本語 with wide characters in it".into());
    ctrl(&mut c, &env, 'r');
    typed(&mut c, &env, "wide");
    for width in 0..=60u16 {
        let view = c.view(width, &env.ctx());
        assert_rows_fit(&view.rows, width);
        assert!(view.rows.is_empty() || (view.cursor.0 as usize) < view.rows.len());
    }
}

#[test]
fn untrusted_draft_text_cannot_inject_terminal_sequences() {
    let (env, mut c) = empty_session();
    c.set_draft("safe\x1b]52;c;x\x07\x1b[31mred\u{202e}end");
    for row in screen(&c, &env, 60) {
        assert!(
            !row.contains('\x1b') && !row.contains('\u{202e}') && !row.contains('\x07'),
            "{row:?}"
        );
    }
    assert_eq!(c.draft(), "saferedend");
}

#[test]
fn spinner_in_the_status_border_animates_while_busy() {
    let (mut env, mut c) = empty_session();
    c.set_busy(true);
    env.status.phase = Phase::Working;
    env.status.elapsed_secs = 7.0;
    env.status.tick = 0;
    let a = screen(&c, &env, 100)[0].clone();
    env.status.tick = 1;
    let b = screen(&c, &env, 100)[0].clone();
    assert!(a.contains("7s") && a != b, "{a:?} {b:?}");
    assert!(a.contains(env.theme.spinner(0)) && b.contains(env.theme.spinner(1)));
}

#[test]
fn recording_hint_says_release_when_held_and_busy_paste_lands_in_draft() {
    let (env, mut c) = empty_session();
    let rendered = |c: &Composer, env: &Env| -> String {
        c.view(80, &env.ctx())
            .rows
            .iter()
            .flat_map(|row| row.spans.iter().map(|span| span.content.to_string()))
            .collect()
    };
    c.set_busy(true);
    c.set_recording(true, true);
    let shortcut = env.keys.label(Action::VoiceInput);
    assert!(rendered(&c, &env).contains(&shortcut));
    assert!(rendered(&c, &env).contains("release"));
    c.set_recording(false, false);
    c.set_recording(true, false);
    assert!(rendered(&c, &env).contains(&shortcut));
    assert!(!rendered(&c, &env).contains("release"));
    c.set_recording(false, false);
    assert!(!rendered(&c, &env).contains("recording,"));
    // A transcript delivered mid-turn lands in the draft without touching the busy state.
    c.handle_paste("spoken words");
    assert_eq!(c.draft(), "spoken words");
    assert!(c.busy);
}

#[test]
fn voice_submission_ignores_autocomplete_and_keeps_full_queue_drafts() {
    let mut c = Composer::new(vec![], 10);
    c.set_files(vec!["file.rs".into()]);
    c.handle_paste("explain @fi");
    assert_eq!(
        c.submit_voice(),
        ComposerEvent::Submit("explain @fi".into())
    );
    c.set_busy(true);
    for index in 0..32 {
        c.handle_paste(&format!("message {index}"));
        assert_eq!(c.submit_voice(), ComposerEvent::None);
    }
    c.handle_paste("keep this speech");
    assert_eq!(c.submit_voice(), ComposerEvent::None);
    assert_eq!(c.draft(), "keep this speech");
    assert_eq!(c.queued_messages().len(), 32);
}

#[test]
fn voice_leaves_history_search_and_requires_review_of_an_empty_queue_edit() {
    let env = Env::new();
    let mut c = Composer::new(vec!["old prompt".into()], 10);
    c.search = Some(Search {
        query: Editor::default(),
        entries: vec!["old prompt".into()],
        selected: 0,
        scroll: 0,
    });
    c.paste_voice("new speech");
    assert!(c.search.is_none());
    assert_eq!(c.submit_voice(), ComposerEvent::Submit("new speech".into()));
    c.set_busy(true);
    c.handle_paste("original queue item");
    c.submit_queued(false);
    assert!(c.edit_queued(0));
    // Unlike set_draft(), actual Backspace editing retains the queued edit's identity.
    for _ in 0.."original queue item".len() {
        press(&mut c, &env, KeyCode::Backspace);
    }
    assert!(c.draft().is_empty());
    c.paste_voice("replacement speech");
    assert_eq!(c.submit_voice(), ComposerEvent::None);
    assert_eq!(c.draft(), "replacement speech");
    assert!(c.queued_messages().is_empty());
    c.clear();
    assert_eq!(
        c.queued_messages(),
        vec![("original queue item".into(), false)]
    );
}

#[test]
fn option_v_character_dispatches_voice_but_paste_stays_literal() {
    let (mut env, mut c) = empty_session();
    for busy in [false, true] {
        c.set_busy(busy);
        c.set_draft("keep draft");
        let event = c.handle_key(
            KeyEvent::new(KeyCode::Char('√'), KeyModifiers::NONE),
            &env.ctx(),
        );
        if cfg!(target_os = "macos") {
            assert_eq!(event, ComposerEvent::Action(Action::VoiceInput));
            assert_eq!(c.draft(), "keep draft");
        } else {
            assert_eq!(event, ComposerEvent::None);
            assert_eq!(c.draft(), "keep draft√");
        }
    }
    c.clear();
    c.handle_paste("√");
    assert_eq!(c.draft(), "√");
    env.keys.rebind(Action::VoiceInput, &["F9"]).unwrap();
    c.clear();
    assert_eq!(press(&mut c, &env, KeyCode::Char('√')), ComposerEvent::None);
    assert_eq!(c.draft(), "√");
}

#[test]
fn busy_empty_input_explains_steering_without_changing_submission() {
    let (env, mut c) = busy_session();
    for width in 8..=120 {
        let view = c.view(width, &env.ctx());
        assert_rows_fit(&view.rows, width);
        assert!(view.cursor.1 < width);
    }
    let busy = screen(&c, &env, 80).join("\n");
    assert!(busy.contains("Add direction"));
    assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    assert!(c.draft().is_empty());
    typed(&mut c, &env, "Keep the API compatible");
    assert!(!screen(&c, &env, 80).join("\n").contains("Add direction"));
    press(&mut c, &env, KeyCode::Enter);
    assert!(c.choice_open(), "a draft asks whether to steer or queue");
    assert!(c.take_steering().is_empty());
    press(&mut c, &env, KeyCode::Enter);
    assert_eq!(c.take_steering(), ["Keep the API compatible"]);
}

#[test]
fn queued_messages_keep_the_management_entry_visible_in_ascii_and_remapped_submit() {
    let mut env = Env::new();
    env.theme = env.theme.with_glyphs(crate::ui::theme::Glyphs::Ascii);
    env.keys.rebind(Action::Submit, &["F2"]).unwrap();
    env.keys.rebind(Action::SelectUp, &["F3"]).unwrap();
    let mut c = busy_composer();
    c.set_draft("a queued request");
    c.submit_queued(true);
    let rows = screen(&c, &env, 60).join("\n");
    assert!(rows.contains("/queue manage"), "{rows}");
    assert!(rows.contains("F2 stop or keep"), "{rows}");
    assert!(rows.is_ascii(), "{rows}");
    assert!(screen(&c, &env, 120).join("\n").contains("F3 edit last"));
}

// ---- busy intent chooser ----------------------------------------------------------------

#[test]
fn busy_enter_offers_automatic_routing_or_queue_and_waits_for_a_choice() {
    let (env, mut c) = busy_session();
    typed(&mut c, &env, "change the plan");
    assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    assert!(c.choice_open());
    assert_eq!(c.draft(), "change the plan");
    assert!(c.queued_messages().is_empty());
    let rows = screen(&c, &env, 100).join("\n");
    // One option per row, each with its effect.
    assert!(
        rows.contains("Let Dial choose (auto)")
            && rows.contains("Send note now")
            && rows.contains("Queue for next turn")
            && rows.contains("Send to independent worker")
            && rows.contains("uses configured routing"),
        "{rows}"
    );
    assert_eq!(press(&mut c, &env, KeyCode::Up), ComposerEvent::None);
    assert_eq!(c.draft(), "change the plan", "navigation keeps the draft");
    assert!(c.choice_open());
    press(&mut c, &env, KeyCode::Down);
    press(&mut c, &env, KeyCode::Down);
    assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    assert!(!c.choice_open());
    assert_eq!(c.draft(), "");
    assert_eq!(c.queued_messages(), vec![("change the plan".into(), true)]);
}

#[test]
fn the_default_choice_routes_automatically_and_explicit_queue_stays_queued() {
    let (env, mut c) = busy_session();
    typed(&mut c, &env, "first");
    press(&mut c, &env, KeyCode::Enter);
    press(&mut c, &env, KeyCode::Enter);
    typed(&mut c, &env, "second");
    press(&mut c, &env, KeyCode::Enter);
    press(&mut c, &env, KeyCode::Down);
    press(&mut c, &env, KeyCode::Down);
    press(&mut c, &env, KeyCode::Enter);
    assert_eq!(
        c.queued_messages(),
        vec![("first".into(), false), ("second".into(), true)]
    );
}

#[test]
fn restored_automatic_messages_keep_order_and_do_not_consume_explicit_followups() {
    let mut c = busy_composer();
    queue_messages(
        &mut c,
        &[("first", false), ("after turn", true), ("second", false)],
    );
    let pending = c.take_steering();
    assert_eq!(pending, ["first", "second"]);
    assert_eq!(c.queued_messages(), [("after turn".into(), true)]);
    c.set_draft("newer");
    c.submit_queued(false);
    c.restore_pending_messages(pending);
    assert_eq!(c.take_steering(), ["first", "second", "newer"]);
    assert_eq!(c.take_follow_up().as_deref(), Some("after turn"));
    assert!(c.take_steering().is_empty());
}

#[test]
fn escape_closes_the_chooser_and_keeps_the_draft_pastes_and_history_exactly() {
    let (env, mut c) = busy_session();
    typed(&mut c, &env, "see ");
    c.handle_paste(&"trace line\n".repeat(30));
    let draft = c.draft();
    let pastes = c.pastes.clone();
    let cursor = c.editor.cursor;
    let history = c.history();
    press(&mut c, &env, KeyCode::Enter);
    assert!(c.choice_open());
    press(&mut c, &env, KeyCode::Down);
    press(&mut c, &env, KeyCode::Down);
    press(&mut c, &env, KeyCode::Down);
    assert_eq!(
        press(&mut c, &env, KeyCode::Esc),
        ComposerEvent::None,
        "Esc closes the chooser without stopping the turn"
    );
    assert!(!c.choice_open());
    assert_eq!(c.draft(), draft);
    assert_eq!(c.pastes, pastes);
    assert_eq!(c.editor.cursor, cursor);
    assert_eq!(c.history(), history);
    assert!(c.queued_messages().is_empty());
    assert_eq!(
        press(&mut c, &env, KeyCode::Esc),
        ComposerEvent::Interrupt,
        "with the chooser closed, Esc stops the turn and leaves the draft"
    );
    assert_eq!(c.draft(), draft);
    assert_eq!(
        ctrl(&mut c, &env, 'c'),
        ComposerEvent::None,
        "the first busy Ctrl+C clears the draft"
    );
    assert_eq!(c.draft(), "");
    let hints = c.hint(&env.ctx());
    assert!(
        hints.contains(&"Ctrl+C again stops".to_owned()),
        "{hints:?}"
    );
    assert!(
        hints.contains(&"Ctrl+- restore draft".to_owned()),
        "the cleared draft is one undo away: {hints:?}"
    );
    // The armed stop is drawn in the warning color, so the second press is not a surprise.
    let view = c.view(100, &env.ctx());
    let warning = env.ctx().theme.fg(crate::ui::theme::Tok::Warning).fg;
    assert!(
        view.rows
            .iter()
            .flat_map(|r| r.spans.iter())
            .any(|s| s.content.contains("again stops") && s.style.fg == warning),
        "armed stop hint is not in the warning color"
    );
    assert_eq!(ctrl(&mut c, &env, 'c'), ComposerEvent::Interrupt);
}

#[test]
fn busy_ctrl_c_hint_names_the_press_it_takes() {
    let env = Env::new();
    // (draft, history search open, hint before the press, what the press does, hint after it).
    // The hint and the key handler read the same decision, so each named action happens.
    let cases = [
        (
            "keep this",
            false,
            "Ctrl+C clear draft",
            ComposerEvent::None,
            "Ctrl+C again stops",
        ),
        (
            "",
            false,
            "Ctrl+C stop",
            ComposerEvent::Interrupt,
            "Ctrl+C stop",
        ),
        (
            "keep this",
            true,
            "Ctrl+C close search",
            ComposerEvent::None,
            "Ctrl+C again stops",
        ),
    ];
    for (draft, searching, before, event, after) in cases {
        let mut c = busy_composer();
        c.set_draft(draft);
        if searching {
            ctrl(&mut c, &env, 'r');
        }
        assert_eq!(c.search.is_some(), searching, "{before}: setup");
        assert_eq!(c.hint(&env.ctx())[0], before);
        assert_eq!(ctrl(&mut c, &env, 'c'), event, "{before}");
        assert_eq!(c.hint(&env.ctx())[0], after, "{before}");
        assert!(c.search.is_none(), "{before}: no search remains");
        assert_eq!(c.draft(), if searching { draft } else { "" }, "{before}");
    }
}

#[test]
fn an_empty_enter_while_busy_without_queued_work_is_a_no_op() {
    let (env, mut c) = busy_session();
    assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    assert!(!c.choice_open());
    assert!(c.queued_messages().is_empty());
}

#[test]
fn a_stop_choice_whose_queue_drained_while_open_sends_nothing() {
    let (env, mut c) = busy_session();
    c.set_draft("only");
    c.submit_queued(false);
    press(&mut c, &env, KeyCode::Enter);
    assert!(c.choice_open());
    assert!(c.remove_queued(0));
    press(&mut c, &env, KeyCode::Down);
    assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    assert!(!c.choice_open());
}

#[test]
fn ending_the_turn_closes_an_open_choice_and_keeps_the_draft() {
    let (env, mut c) = busy_session();
    typed(&mut c, &env, "keep this draft");
    press(&mut c, &env, KeyCode::Enter);
    assert!(c.choice_open());
    c.set_busy(false);
    assert!(!c.choice_open());
    assert_eq!(c.draft(), "keep this draft");
    assert!(
        !screen(&c, &env, 100)
            .join("\n")
            .contains("Add direction now")
    );
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("keep this draft".into())
    );
}

#[test]
fn slash_commands_and_the_follow_up_key_never_open_the_chooser() {
    let (env, mut c) = busy_session();
    typed(&mut c, &env, "/help");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("/help".into())
    );
    assert!(!c.choice_open());
    typed(&mut c, &env, "next");
    assert_eq!(
        key(&mut c, &env, KeyCode::Enter, KeyModifiers::ALT),
        ComposerEvent::None
    );
    assert!(!c.choice_open());
    assert_eq!(c.queued_messages(), vec![("next".into(), true)]);
    c.set_draft("");
    assert_eq!(
        key(&mut c, &env, KeyCode::Enter, KeyModifiers::ALT),
        ComposerEvent::None,
        "an empty follow-up is a no-op"
    );
    assert!(!c.choice_open());
    assert_eq!(c.queued_messages(), vec![("next".into(), true)]);
}

#[test]
fn a_held_enter_while_busy_neither_opens_nor_confirms_a_choice() {
    let (env, mut c) = busy_session();
    typed(&mut c, &env, "hold");
    press(&mut c, &env, KeyCode::Enter);
    assert!(c.choice_open());
    let repeat = KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, KeyEventKind::Repeat);
    assert_eq!(c.handle_key(repeat, &env.ctx()), ComposerEvent::None);
    assert!(c.choice_open());
    assert_eq!(c.draft(), "hold");
    assert!(c.queued_messages().is_empty());
    press(&mut c, &env, KeyCode::Enter);
    assert_eq!(c.queued_messages(), vec![("hold".into(), false)]);
    assert_eq!(c.handle_key(repeat, &env.ctx()), ComposerEvent::None);
    assert!(!c.choice_open(), "a repeat never opens a new choice");
    assert_eq!(c.queued_messages(), vec![("hold".into(), false)]);
}

#[test]
fn chooser_keys_and_hints_follow_remapping() {
    let mut env = Env::new();
    env.keys.rebind(Action::Submit, &["F2"]).unwrap();
    env.keys.rebind(Action::SelectDown, &["F5"]).unwrap();
    let mut c = busy_composer();
    typed(&mut c, &env, "remap");
    assert_eq!(press(&mut c, &env, KeyCode::F(2)), ComposerEvent::None);
    assert!(c.choice_open());
    let hints = c.hint(&env.ctx());
    assert!(hints.contains(&"F2 confirm".to_owned()), "{hints:?}");
    assert!(hints.contains(&"Esc cancel".to_owned()), "{hints:?}");
    assert!(hints.iter().any(|h| h.ends_with("F5 select")), "{hints:?}");
    press(&mut c, &env, KeyCode::F(5));
    press(&mut c, &env, KeyCode::F(5));
    assert_eq!(press(&mut c, &env, KeyCode::F(2)), ComposerEvent::None);
    assert_eq!(c.queued_messages(), vec![("remap".into(), true)]);
}

#[test]
fn chooser_rows_fit_every_width_in_both_glyph_sets_and_the_cursor_stays_on_the_draft() {
    for ascii in [false, true] {
        let mut env = Env::new();
        if ascii {
            env.theme = env.theme.with_glyphs(crate::ui::theme::Glyphs::Ascii);
        }
        for queue_choice in [false, true] {
            let mut c = busy_composer();
            if queue_choice {
                c.set_draft("queued");
                c.submit_queued(false);
                c.set_draft("");
            } else {
                typed(&mut c, &env, "short draft");
            }
            press(&mut c, &env, KeyCode::Enter);
            assert!(c.choice_open());
            for width in 0..=120u16 {
                let view = c.view(width, &env.ctx());
                assert_rows_fit(&view.rows, width);
                if width > 0 {
                    assert!(view.cursor.1 < width, "width {width}");
                }
                assert!((view.cursor.0 as usize) < view.rows.len(), "width {width}");
                if ascii {
                    assert!(lines(&view.rows).iter().all(|r| r.is_ascii()));
                }
            }
            if !queue_choice {
                let view = c.view(60, &env.ctx());
                let cursor_row = &lines(&view.rows)[view.cursor.0 as usize];
                assert!(cursor_row.contains("short draft"), "{cursor_row:?}");
            }
        }
    }
}

#[test]
fn saving_a_queued_edit_keeps_its_route_and_never_opens_the_chooser() {
    let env = Env::new();
    for original_follow_up in [false, true] {
        for save_with_follow_up_key in [false, true] {
            let mut c = busy_composer();
            c.set_draft("queued item");
            c.submit_queued(original_follow_up);
            assert!(c.edit_queued(0));
            typed(&mut c, &env, " edited");
            let modifiers = if save_with_follow_up_key {
                KeyModifiers::ALT
            } else {
                KeyModifiers::NONE
            };
            assert_eq!(
                key(&mut c, &env, KeyCode::Enter, modifiers),
                ComposerEvent::None
            );
            assert!(!c.choice_open());
            assert_eq!(
                c.queued_messages(),
                vec![("queued item edited".into(), original_follow_up)]
            );
            assert_eq!(c.draft(), "");
        }
    }
}

#[test]
fn a_queue_edit_cleared_to_empty_never_opens_the_stop_choice() {
    let (env, mut c) = busy_session();
    queue_messages(&mut c, &[("other", false), ("keep me", true)]);
    assert!(c.edit_queued(1));
    for _ in 0..7 {
        press(&mut c, &env, KeyCode::Backspace);
    }
    assert_eq!(c.draft(), "");
    assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    assert!(!c.choice_open());
    assert_eq!(c.queued_messages(), vec![("other".into(), false)]);
    assert_eq!(press(&mut c, &env, KeyCode::Esc), ComposerEvent::None);
    assert_eq!(
        c.queued_messages(),
        vec![("other".into(), false), ("keep me".into(), true)]
    );
}

#[test]
fn busy_enter_hint_names_only_what_enter_does_to_a_queued_edit() {
    let env = Env::new();
    let submit = env.keys.label(Action::Submit);
    let hints = |c: &Composer| c.hint(&env.ctx());
    let mut c = busy_composer();
    c.set_draft("queued item");
    c.submit_queued(false);
    assert!(c.edit_queued(0));
    assert!(hints(&c).contains(&format!("{submit} save queued item")));
    // An emptied edit saves nothing, so Enter must not advertise a save.
    c.editor.set("");
    assert!(!hints(&c).iter().any(|h| h.contains("save queued item")));
    assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    // A command runs instead of saving the edit, and the hint says so.
    c.editor.set("/help");
    assert!(hints(&c).contains(&format!("{submit} run command")));
    assert!(!hints(&c).iter().any(|h| h.contains("save queued item")));
}

#[test]
fn compact_audit_send_choice_keeps_confirm_and_cancel_visible_before_navigation_hints() {
    let (env, mut c) = busy_session();
    c.set_draft("a new direction");
    press(&mut c, &env, KeyCode::Enter);
    let shown = screen(&c, &env, 38).join("\n");
    assert!(
        !shown.contains("Esc close")
            && shown.contains("Enter confirm")
            && shown.contains("Esc cancel"),
        "{shown}"
    );
}

#[test]
fn the_band_send_choice_is_its_own_panel_with_whole_labels_at_every_width() {
    let mut env = Env::new();
    env.ui.composer_shape = ComposerShape::Band;
    for glyphs in [
        crate::ui::theme::Glyphs::Unicode,
        crate::ui::theme::Glyphs::Ascii,
    ] {
        env.theme = Theme::dark().with_glyphs(glyphs);
        let c = open_choice(&env, "a new direction");
        assert!(c.choice_open());
        for width in [38u16, 60, 100] {
            let view = c.view(width, &env.ctx());
            let rows = lines(&view.rows);
            assert_rows_fit(&view.rows, width);
            // Options are never cut: each whole label has its own row.
            for option in DRAFT_CHOICES {
                assert!(
                    rows.iter().any(|row| row.contains(option.label())),
                    "{width}: {rows:?}"
                );
            }
            // The panel title stands apart from the options and is never cut.
            assert!(rows[0].contains("Dial is still working"), "{rows:?}");
            // A blank surface row separates the panel from the activity/input rows below it.
            let last_option = rows
                .iter()
                .rposition(|row| row.contains("pick directly"))
                .unwrap();
            let gap = rows[last_option + 1..]
                .iter()
                .position(|row| row.trim().is_empty());
            assert!(gap.is_some_and(|gap| gap <= 1), "{width}: {rows:?}");
        }
    }
}

#[test]
fn placeholders_shorten_to_a_whole_phrase_instead_of_being_cut() {
    let mut env = Env::new();
    env.ui.composer_shape = ComposerShape::Band;
    let c = composer();
    for width in [12u16, 20, 30, 36, 60] {
        let home = lines(&c.home_view(width, &env.ctx()).rows).join("\n");
        assert!(
            LANDING_PLACEHOLDERS.iter().any(|p| home.contains(p)) || width < 16,
            "{width}: {home}"
        );
        let rows = lines(&c.view(width, &env.ctx()).rows).join("\n");
        assert!(
            PLACEHOLDERS.iter().any(|p| rows.contains(p)) || width < 16,
            "{width}: {rows}"
        );
        assert!(!rows.contains("describe what to\n"), "{width}: {rows}");
    }
}

#[test]
fn the_launch_input_is_a_rounded_pill_without_status_or_shortcuts() {
    let env = Env::new();
    let c = composer();
    let rows = lines(&c.home_view(60, &env.ctx()).rows);
    assert!(
        rows[0].starts_with('╭') && rows[0].ends_with('╮'),
        "{rows:?}"
    );
    assert!(rows.last().unwrap().starts_with('╰'), "{rows:?}");
    assert!(rows.iter().any(|r| r.contains("What are we building?")));
    assert!(
        rows[0].chars().all(|c| "╭╮─".contains(c)),
        "no status line in the launch pill: {rows:?}"
    );
}

#[test]
fn the_launch_menu_may_be_wider_than_the_launch_input() {
    let (env, mut c) = command_session();
    typed(&mut c, &env, "/");
    assert!(c.menu_open());
    let (narrow, none) = c.home_view_wide(40, 40, &env.ctx());
    assert_eq!(none, 0, "the same width draws nothing wide");
    let (wide, lead) = c.home_view_wide(40, 90, &env.ctx());
    assert!(lead > 0, "the menu rows lead the view");
    assert_eq!(wide.rows.len(), narrow.rows.len());
    assert_eq!(wide.cursor, narrow.cursor, "the input itself does not move");
    let widest = wide.rows[..lead]
        .iter()
        .map(crate::ui::text::line_width)
        .max()
        .unwrap();
    assert!(widest > 40 && widest <= 90, "{widest}");
    for row in &wide.rows[lead..] {
        assert!(crate::ui::text::line_width(row) <= 40);
    }
}

#[test]
fn the_queue_footer_keeps_its_keys_before_the_management_command_when_narrow() {
    let (env, mut c) = busy_session();
    c.set_draft("later");
    c.submit_queued(true);
    let submit = env.keys.label(Action::Submit);
    let rows = screen(&c, &env, 40).join("\n");
    assert!(rows.contains(&format!("{submit} stop or keep")), "{rows}");
    assert!(rows.contains("Queued  send after turn  “later”"), "{rows}");
}

#[test]
fn explicit_steer_is_separate_from_the_queue_and_reports_stages() {
    let (env, mut c) = busy_session();
    typed(&mut c, &env, "use the v2 API");
    press(&mut c, &env, KeyCode::Enter);
    let rows = screen(&c, &env, 100).join("\n");
    assert!(
        rows.contains("pick directly") && rows.contains("/worker <message>"),
        "{rows}"
    );
    key(&mut c, &env, KeyCode::Enter, KeyModifiers::CONTROL);
    assert!(
        c.queued_messages().is_empty(),
        "explicit steer never joins the queue"
    );
    assert!(
        c.take_steering().is_empty(),
        "automatic routing does not see it"
    );
    let pending = screen(&c, &env, 100).join("\n");
    assert!(
        pending.contains("Steer  pending · applies after the current step  “use the v2 API”"),
        "{pending}"
    );
    let compact = screen(&c, &env, 40).join("\n");
    assert!(
        compact.contains("pending") && compact.contains("use the v2 API"),
        "{compact}"
    );
    assert_eq!(c.take_explicit_steering(), ["use the v2 API"]);
    assert!(c.take_explicit_steering().is_empty());
    assert!(c.mark_explicit("use the v2 API", SteerStage::Received));
    assert!(
        screen(&c, &env, 100)
            .join("\n")
            .contains("received · applying it next")
    );
    assert!(c.mark_explicit("use the v2 API", SteerStage::Applied));
    let applied = screen(&c, &env, 100).join("\n");
    assert!(
        applied.contains("recorded · now the current instruction"),
        "{applied}"
    );
    assert!(!applied.contains("reply cancelled"), "{applied}");
    assert!(
        !c.mark_explicit("use the v2 API", SteerStage::Received),
        "stages never go back"
    );
    assert!(!c.mark_explicit("unrelated", SteerStage::Applied));
}

#[test]
fn steering_transferred_to_a_remote_controller_is_not_resent_after_settlement() {
    let (env, mut c) = busy_session();
    for text in ["admitted steering", "locally refused steering"] {
        typed(&mut c, &env, text);
        press(&mut c, &env, KeyCode::Enter);
        key(&mut c, &env, KeyCode::Enter, KeyModifiers::CONTROL);
    }
    assert_eq!(
        c.take_explicit_steering(),
        ["admitted steering", "locally refused steering"]
    );
    c.transfer_explicit_steering("admitted steering");
    c.set_busy(false);
    assert_eq!(
        c.take_follow_up().as_deref(),
        Some("locally refused steering")
    );
    assert!(c.take_follow_up().is_none());
}

#[test]
fn independent_messages_are_taken_separately_and_unread_ones_survive_the_turn() {
    let (env, mut c) = busy_session();
    typed(&mut c, &env, "write the changelog");
    press(&mut c, &env, KeyCode::Enter);
    press(&mut c, &env, KeyCode::Char('4'));
    assert!(c.take_explicit_steering().is_empty());
    typed(&mut c, &env, "never read");
    press(&mut c, &env, KeyCode::Enter);
    press(&mut c, &env, KeyCode::Char('2'));
    assert_eq!(c.take_explicit_independent(), ["write the changelog"]);
    c.mark_explicit("write the changelog", SteerStage::Applied);
    c.set_busy(false);
    assert_eq!(c.queued_messages(), [("never read".into(), true)]);
}

#[test]
fn ranking_stops_early_once_superseded() {
    let entries: Vec<CommandEntry> = (0..=SYNC_RANK_LIMIT)
        .map(|i| CommandEntry {
            name: format!("dir/{i}.txt"),
            description: String::new(),
            kind: CommandKind::File,
            args_hint: None,
        })
        .collect();
    let checks = std::cell::Cell::new(0usize);
    let stale_after_first = || {
        checks.set(checks.get() + 1);
        checks.get() > 1
    };
    assert!(rank_until(&entries, "txt", &stale_after_first).is_none());
    assert_eq!(
        checks.get(),
        2,
        "a superseded ranking must stop at the next check"
    );
    assert!(rank_until(&entries, "txt", &|| true).is_none());
    assert_eq!(
        rank_until(&entries, "txt", &|| false).map(|m| m.len()),
        Some(entries.len())
    );
}

#[test]
fn trimming_history_restores_the_draft_whether_the_browsed_entry_survives_or_not() {
    for (steps, selected) in [(1, "entry 9"), (10, "entry 0")] {
        let mut c = Composer::new((0..10).map(|i| format!("entry {i}")).collect(), 10);
        c.set_draft("unsent draft");
        for _ in 0..steps {
            c.browse_history(true);
        }
        assert_eq!(c.draft(), selected);
        c.set_history_limit(2);
        for (older, expected) in [
            (true, "entry 8"),
            (false, "entry 9"),
            (false, "unsent draft"),
        ] {
            c.browse_history(older);
            assert_eq!(c.draft(), expected, "trimmed while browsing {selected}");
        }
    }
}

#[test]
fn collapsed_paste_clear_undo_submits_the_exact_payload() {
    let mut env = Env::new();
    env.keys.rebind(Action::EditorUndo, &["F8"]).unwrap();
    let mut c = Composer::new(vec![], 10);
    let payload = "界🙂 café\n".repeat(30);
    c.handle_paste(&payload);
    ctrl(&mut c, &env, 'c');
    assert!(c.draft().is_empty());
    press(&mut c, &env, KeyCode::F(8));
    assert_eq!(c.expanded_draft(), payload);
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit(payload)
    );
    assert!(
        c.pastes.is_empty(),
        "sending releases this draft's metadata"
    );
    assert!(
        !c.editor.can_undo(),
        "sent drafts are recalled from history"
    );
}

#[test]
fn collapsed_paste_replacement_redo_and_branch_keep_only_recoverable_payloads() {
    let mut env = Env::new();
    env.keys.rebind(Action::EditorUndo, &["F8"]).unwrap();
    env.keys.rebind(Action::EditorRedo, &["F9"]).unwrap();
    let mut c = Composer::new(vec![], 10);
    let payload = "payload\n".repeat(30);
    c.handle_paste(&payload);
    c.set_draft("replacement");
    press(&mut c, &env, KeyCode::F(8));
    assert_eq!(c.expanded_draft(), payload);
    press(&mut c, &env, KeyCode::F(9));
    assert_eq!(c.expanded_draft(), "replacement");
    press(&mut c, &env, KeyCode::F(8));
    press(&mut c, &env, KeyCode::F(8));
    assert!(c.draft().is_empty());
    typed(&mut c, &env, "branch");
    assert!(
        c.pastes.is_empty(),
        "branching discarded the only marker in redo"
    );
    press(&mut c, &env, KeyCode::F(9));
    assert_eq!(c.draft(), "branch");

    c.handle_paste(&payload);
    for index in 0..110 {
        c.set_draft(&format!("replacement {index}"));
    }
    assert!(
        c.pastes.is_empty(),
        "evicted undo snapshots release payloads"
    );
}

fn wait_for_history_lookup(c: &mut Composer) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while c.autocomplete_pending() {
        c.poll_autocomplete();
        assert!(
            std::time::Instant::now() < deadline,
            "history lookup did not finish"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn start_history_lookup_now(c: &mut Composer) {
    if let Some((_, _, due)) = &mut c.history_lookup.pending {
        *due = std::time::Instant::now();
    }
    c.poll_autocomplete();
}

#[test]
fn history_provider_search_finds_matches_older_than_500_prompts() {
    let env = Env::new();
    let mut history = vec!["older unique needle".to_owned()];
    history.extend((0..600).map(|index| format!("recent prompt {index}")));
    let mut c = Composer::new(history.clone(), 10);
    let (tx, rx) = std::sync::mpsc::channel();
    c.set_history_provider(Some(std::sync::Arc::new(move |query, limit| {
        tx.send(query.to_owned()).unwrap();
        history
            .iter()
            .rev()
            .filter(|entry| entry.to_lowercase().contains(&query.to_lowercase()))
            .take(limit)
            .cloned()
            .collect()
    })));
    ctrl(&mut c, &env, 'r');
    c.handle_paste("NEEDLE");
    start_history_lookup_now(&mut c);
    wait_for_history_lookup(&mut c);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), ["NEEDLE"]);
    assert_eq!(c.search_matches().len(), 1);
    press(&mut c, &env, KeyCode::Enter);
    assert_eq!(c.draft(), "older unique needle");
}

#[test]
fn slow_history_provider_serializes_queries_and_rejects_stale_results() {
    let (env, mut c) = empty_session();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = std::sync::Mutex::new(release_rx);
    c.set_history_provider(Some(std::sync::Arc::new(move |query, _| {
        started_tx.send(query.to_owned()).unwrap();
        release_rx
            .lock()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        vec![format!("{query} result")]
    })));
    ctrl(&mut c, &env, 'r');
    c.handle_paste("slow");
    start_history_lookup_now(&mut c);
    assert_eq!(
        started_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap(),
        "slow"
    );
    // Input completes while the provider is blocked; only the newest request remains queued.
    c.handle_paste(" intermediate");
    c.handle_paste(" latest");
    start_history_lookup_now(&mut c);
    assert_eq!(
        c.search.as_ref().unwrap().query.text,
        "slow intermediate latest"
    );
    assert!(
        started_rx.try_recv().is_err(),
        "no second thread while the first is blocked"
    );
    release_tx.send(()).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        c.poll_autocomplete();
        assert!(
            c.search.as_ref().unwrap().entries.is_empty(),
            "stale response must never become visible"
        );
        if let Ok(query) = started_rx.try_recv() {
            assert_eq!(query, "slow intermediate latest");
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    release_tx.send(()).unwrap();
    wait_for_history_lookup(&mut c);
    assert_eq!(
        c.search.as_ref().unwrap().entries,
        ["slow intermediate latest result"]
    );
}

#[test]
fn dismissed_history_search_does_not_apply_a_late_provider_response() {
    let env = Env::new();
    let mut c = Composer::new(vec!["local".into()], 10);
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = std::sync::Mutex::new(release_rx);
    c.set_history_provider(Some(std::sync::Arc::new(move |_, _| {
        started_tx.send(()).unwrap();
        release_rx
            .lock()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        vec!["late result".into()]
    })));
    c.set_draft("keep draft");
    ctrl(&mut c, &env, 'r');
    start_history_lookup_now(&mut c);
    started_rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap();
    press(&mut c, &env, KeyCode::Esc);
    release_tx.send(()).unwrap();
    wait_for_history_lookup(&mut c);
    assert!(c.search.is_none());
    assert_eq!(c.draft(), "keep draft");
}

#[test]
fn extension_argument_completion_keeps_the_command_and_arguments_separate() {
    let (env, mut c) = session();
    c.set_commands(vec![cmd("zz", "Extension command", CommandKind::Custom)]);
    c.set_argument_completions(vec!["/zz words".into()]);
    typed(&mut c, &env, "/zz w");
    press(&mut c, &env, KeyCode::Tab);
    assert_eq!(c.editor.text, "/zz words");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("/zz words".into())
    );
}

// ---- pending jumps, history and menu precedence ----------------------------------------

#[test]
fn a_pending_jump_is_cancelled_by_composer_keys_and_paste() {
    let (env, mut c) = empty_session();
    c.set_draft("ab");
    c.set_busy(true);
    ctrl(&mut c, &env, ']');
    assert_eq!(
        ctrl(&mut c, &env, 'c'),
        ComposerEvent::None,
        "clears the draft"
    );
    typed(&mut c, &env, "x");
    assert_eq!(
        c.draft(),
        "x",
        "a key the composer consumed cancels the jump"
    );

    c.set_busy(false);
    c.set_draft("ab");
    ctrl(&mut c, &env, ']');
    c.handle_paste("y");
    typed(&mut c, &env, "b");
    assert_eq!(c.draft(), "abyb", "paste cancels the pending jump");
}

#[test]
fn ctrl_c_while_browsing_history_restores_the_unsent_draft() {
    let (env, mut c) = session();
    c.set_draft("unsent draft");
    press(&mut c, &env, KeyCode::Left);
    press(&mut c, &env, KeyCode::Up);
    assert_eq!(c.draft(), "recent prompt");
    assert_eq!(ctrl(&mut c, &env, 'c'), ComposerEvent::None);
    assert_eq!(
        c.draft(),
        "unsent draft",
        "leaves history and gives back the stashed draft"
    );
}

#[test]
fn ctrl_p_moves_an_open_menu_selection_instead_of_running_the_palette() {
    let env = Env::new();
    let mut up = with_commands();
    typed(&mut up, &env, "/mod");
    press(&mut up, &env, KeyCode::Up);
    press(&mut up, &env, KeyCode::Tab);
    let expected = up.draft();

    let mut c = with_commands();
    typed(&mut c, &env, "/mod");
    assert_eq!(
        ctrl(&mut c, &env, 'p'),
        ComposerEvent::None,
        "SelectUp alias moves the menu"
    );
    press(&mut c, &env, KeyCode::Tab);
    assert_eq!(c.draft(), expected);
}

#[test]
fn worker_command_admission_keeps_the_draft_and_bounds_pending_requests() {
    let mut c = busy_composer();
    c.set_draft("unrelated draft");
    assert!(!c.request_worker("   "));
    assert!(!c.request_worker(&"x".repeat(256 * 1024 + 1)));
    for _ in 0..16 {
        assert!(c.request_worker("separate task"));
    }
    assert!(!c.request_worker("overflow"));
    assert_eq!(c.draft(), "unrelated draft");
    assert!(c.take_steering().is_empty());
    assert_eq!(c.take_explicit_independent(), vec!["separate task"; 16]);
}

// Drain all immediate routes to detect duplicate delivery; callers check the deferred queue separately.
#[track_caller]
fn assert_immediate_routes(c: &mut Composer, route: BusySend, message: &str) {
    for (lane, messages) in [
        (BusySend::Auto, c.take_steering()),
        (BusySend::Redirect, c.take_explicit_steering()),
        (BusySend::Independent, c.take_explicit_independent()),
    ] {
        let expected = if route == lane { vec![message] } else { vec![] };
        assert_eq!(messages, expected, "picked {route:?}, checking {lane:?}");
    }
}

#[test]
fn chooser_direct_picks_use_digits_and_letters_reach_the_draft() {
    let env = Env::new();
    for (code, modifiers, route) in [
        (KeyCode::Enter, KeyModifiers::CONTROL, BusySend::Redirect),
        (KeyCode::Char('2'), KeyModifiers::NONE, BusySend::Redirect),
        (
            KeyCode::Char('4'),
            KeyModifiers::NONE,
            BusySend::Independent,
        ),
    ] {
        let mut c = open_choice(&env, "message");
        key(&mut c, &env, code, modifiers);
        assert!(!c.choice_open());
        assert!(c.queued_messages().is_empty());
        assert_eq!(c.draft(), "");
        assert_immediate_routes(&mut c, route, "message");
    }
    // Plain letters, Ctrl+W and out-of-range digits close the chooser and edit the draft; nothing is sent.
    for (code, modifiers, draft) in [
        (KeyCode::Char('r'), KeyModifiers::NONE, "message r"),
        (KeyCode::Char('w'), KeyModifiers::NONE, "message w"),
        (KeyCode::Char('w'), KeyModifiers::CONTROL, ""),
        (KeyCode::Char('9'), KeyModifiers::NONE, "message 9"),
    ] {
        let mut c = open_choice(&env, "message ");
        assert!(c.choice_open());
        key(&mut c, &env, code, modifiers);
        assert!(!c.choice_open());
        assert_eq!(c.draft(), draft);
        assert!(c.take_explicit_steering().is_empty());
        assert!(c.take_explicit_independent().is_empty());
        assert!(c.queued_messages().is_empty());
    }
}

#[test]
fn arrow_navigation_selects_each_intent_without_mixing_routes() {
    let env = Env::new();
    for (steps, route) in [
        (0, BusySend::Auto),
        (1, BusySend::Redirect),
        (2, BusySend::AfterTurn),
        (3, BusySend::Independent),
    ] {
        let mut c = composer();
        let mut history = c.history();
        history.extend(["already queued".to_owned(), "new intent".to_owned()]);
        c.set_busy(true);
        c.set_draft("already queued");
        key(&mut c, &env, KeyCode::Enter, KeyModifiers::ALT);
        c.set_draft("new intent");
        press(&mut c, &env, KeyCode::Enter);
        for _ in 0..steps {
            press(&mut c, &env, KeyCode::Down);
        }
        assert_eq!(c.draft(), "new intent", "selection {steps}");
        assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
        assert!(!c.choice_open());
        assert_eq!(c.draft(), "");
        assert_eq!(c.history(), history);
        assert_immediate_routes(&mut c, route, "new intent");
        let mut expected = vec![("already queued".into(), true)];
        if route == BusySend::AfterTurn {
            expected.push(("new intent".into(), true));
        }
        assert_eq!(c.queued_messages(), expected, "selection {steps}");
    }
}

#[test]
fn busy_enter_steers_at_once_by_default() {
    let env = Env::new();
    let mut c = Composer::new(Vec::new(), 100);
    c.set_busy(true);
    c.set_draft("keep the API");
    assert!(
        c.hint(&env.ctx())
            .iter()
            .any(|h| h.contains("send note now"))
    );
    assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    assert!(!c.choice_open());
    assert!(c.draft().is_empty());
    assert_immediate_routes(&mut c, BusySend::Redirect, "keep the API");
    // Stopping the turn still asks: an empty Enter with queued work opens that menu.
    c.set_draft("later");
    c.submit_queued(true);
    press(&mut c, &env, KeyCode::Enter);
    assert!(c.choice_open());
    assert_eq!(c.queued_messages(), vec![("later".into(), true)]);
}

#[test]
fn busy_send_preferences_use_existing_routes_without_learning_from_choices() {
    let env = Env::new();
    for (preference, hint, route) in [
        (BusySend::Choose, "choose send action", BusySend::Redirect),
        (BusySend::Redirect, "send note now", BusySend::Redirect),
        (BusySend::AfterTurn, "send after turn", BusySend::AfterTurn),
        (
            BusySend::Independent,
            "run independently",
            BusySend::Independent,
        ),
        (BusySend::Auto, "route automatically", BusySend::Auto),
    ] {
        let mut c = composer();
        c.set_busy_send(preference);
        c.set_busy(true);
        assert!(
            c.hint(&env.ctx()).iter().any(|h| h.contains(hint)),
            "{preference:?}"
        );
        assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
        assert!(
            !c.choice_open(),
            "empty Enter must not send: {preference:?}"
        );
        c.set_draft("message");
        assert!(c.hint(&env.ctx()).contains(&format!("Enter {hint}")));
        assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
        if preference == BusySend::Choose {
            assert!(c.choice_open());
            assert_eq!(c.draft(), "message");
            press(&mut c, &env, KeyCode::Char('2'));
        } else {
            assert!(!c.choice_open());
        }
        assert_eq!(c.draft(), "");
        assert_immediate_routes(&mut c, route, "message");
        assert_eq!(
            c.take_follow_up(),
            (preference == BusySend::AfterTurn).then(|| "message".to_owned())
        );
        // Confirming a different chooser action never becomes a remembered preference.
        c.set_draft("next");
        press(&mut c, &env, KeyCode::Enter);
        assert_eq!(c.choice_open(), preference == BusySend::Choose);
    }
}

#[test]
fn busy_send_preferences_leave_commands_queue_edits_and_stop_confirmation_unchanged() {
    let env = Env::new();
    for preference in [
        BusySend::Choose,
        BusySend::Redirect,
        BusySend::AfterTurn,
        BusySend::Independent,
        BusySend::Auto,
    ] {
        let mut c = composer();
        c.set_busy_send(preference);
        c.set_busy(true);
        c.set_draft("/help");
        assert_eq!(
            press(&mut c, &env, KeyCode::Enter),
            ComposerEvent::Submit("/help".into())
        );
        c.set_draft("queued");
        key(&mut c, &env, KeyCode::Enter, KeyModifiers::ALT);
        assert!(c.edit_queued(0));
        // Mutate the editor as typing does; set_draft intentionally cancels a queued edit.
        c.editor.set("edited");
        press(&mut c, &env, KeyCode::Enter);
        assert_eq!(
            c.queued_messages(),
            [("edited".into(), true)],
            "{preference:?}"
        );
        press(&mut c, &env, KeyCode::Enter);
        assert!(c.choice_open());
        press(&mut c, &env, KeyCode::Enter);
        assert_eq!(
            c.queued_messages(),
            [("edited".into(), true)],
            "default stop choice keeps working"
        );
        assert!(c.take_explicit_steering().is_empty());
        assert!(c.take_explicit_independent().is_empty());
    }
}

#[test]
fn queue_chooser_does_not_offer_or_accept_draft_route_shortcuts() {
    let env = Env::new();
    for shortcut in ['r', 'w'] {
        let mut c = busy_composer();
        c.set_draft("queued");
        key(&mut c, &env, KeyCode::Enter, KeyModifiers::ALT);
        press(&mut c, &env, KeyCode::Enter);
        let shown = screen(&c, &env, 100).join("\n");
        assert!(shown.contains("Keep working") && shown.contains("Stop and send oldest"));
        assert!(!shown.contains("Send note now") && !shown.contains("Send to independent worker"));
        press(&mut c, &env, KeyCode::Char(shortcut));
        assert_eq!(c.draft(), shortcut.to_string());
        assert_eq!(c.queued_messages(), [("queued".into(), true)]);
        assert!(c.take_explicit_steering().is_empty());
        assert!(c.take_explicit_independent().is_empty());
    }
}

#[test]
fn session_controls_focus_is_rebindable_and_never_consumes_the_draft() {
    let mut env = Env::new();
    env.keys.rebind(Action::StatusFocus, &["F1"]).unwrap();
    env.status.planning = Some(false);
    env.status.assistance = Some(true);
    env.status.approval = "ask".into();
    let mut composer = Composer::new(Vec::new(), 100);
    composer.set_draft("keep this draft");
    assert_eq!(
        composer.handle_key(KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE), &env.ctx()),
        ComposerEvent::Action(Action::StatusFocus)
    );
    assert_eq!(composer.draft(), "keep this draft");
    for width in [0, 1, 7, 8, 20, 80] {
        let row = statusline::controls_row(&env.status, &env.keys, &env.theme, width);
        assert!(text::line_width(&row) <= width as usize, "width {width}");
        let view = composer.view(width, &env.ctx());
        assert_rows_fit(&view.rows, width);
        assert_eq!(composer.draft(), "keep this draft");
    }
}

#[test]
fn deferred_independent_is_enqueued_once_when_the_turn_settles() {
    let mut c = busy_composer();
    assert!(c.request_worker("independent request"));
    assert!(c.request_worker("independent request"));
    assert_eq!(
        c.take_explicit_independent(),
        ["independent request", "independent request"]
    );
    c.mark_explicit("independent request", SteerStage::Received);
    c.mark_explicit("independent request", SteerStage::Received);
    c.defer_messages(vec![
        "independent request".into(),
        "independent request".into(),
    ]);
    c.set_busy(false);
    assert_eq!(
        c.queued_messages(),
        [
            ("independent request".into(), true),
            ("independent request".into(), true)
        ]
    );
}

#[test]
fn narrow_menu_wraps_the_selected_description_and_keeps_its_height() {
    let (env, mut c) = empty_session();
    c.set_commands(vec![
        cmd(
            "model",
            "choose the main and new-session model; assign roles and tune sampling",
            CommandKind::Builtin,
        ),
        cmd("mode", "show modes", CommandKind::Builtin),
    ]);
    typed(&mut c, &env, "/mo");
    let first = screen(&c, &env, 60);
    let shown = first.join("\n");
    assert!(shown.contains("assign roles"), "{shown}");
    assert!(shown.contains("tune sampling"), "{shown}");
    press(&mut c, &env, KeyCode::Down);
    let second = screen(&c, &env, 60);
    assert_eq!(first.len(), second.len(), "{first:?}\n{second:?}");
    assert!(first.iter().chain(&second).all(|r| text::width(r) <= 60));
}

#[test]
fn the_busy_chooser_reopens_on_the_route_picked_last_and_still_waits_for_enter() {
    let (env, mut c) = busy_session();
    typed(&mut c, &env, "first");
    press(&mut c, &env, KeyCode::Enter);
    press(&mut c, &env, KeyCode::Char('3'));
    typed(&mut c, &env, "second");
    assert_eq!(press(&mut c, &env, KeyCode::Enter), ComposerEvent::None);
    assert!(c.choice_open(), "remembering never skips the chooser");
    assert_eq!(c.draft(), "second");
    press(&mut c, &env, KeyCode::Enter);
    assert_eq!(
        c.queued_messages(),
        vec![("first".into(), true), ("second".into(), true)],
        "Enter confirms the remembered queue choice"
    );
}

#[test]
fn scattered_subsequences_do_not_match_commands() {
    let entries = vec![
        cmd(
            "settings",
            "appearance, tools and coding preferences",
            CommandKind::Builtin,
        ),
        cmd(
            "reload",
            "reload settings, commands and skills",
            CommandKind::Builtin,
        ),
        cmd(
            "fresh",
            "reset provider streams and retry state",
            CommandKind::Builtin,
        ),
        cmd(
            "weights",
            "inspect local MLX model weights",
            CommandKind::Builtin,
        ),
        cmd(
            "skill:file-structure-cleanup",
            "Plan or implement moves",
            CommandKind::Skill,
        ),
        cmd("sessions", "browse all sessions", CommandKind::Builtin),
    ];
    let names: Vec<&str> = rank(&entries, "settings")
        .iter()
        .map(|m| entries[m.index].name.as_str())
        .collect();
    assert_eq!(names, ["settings", "reload"]);
    let names: Vec<&str> = rank(&entries, "ses")
        .iter()
        .map(|m| entries[m.index].name.as_str())
        .collect();
    assert!(names.contains(&"sessions"), "{names:?}");
}

#[test]
fn busy_chooser_names_and_marks_the_route_remembered_this_session() {
    let env = Env::new();
    let mut c = Composer::new(vec![], 100);
    c.set_busy_send(BusySend::Choose);
    c.set_busy(true);
    c.set_draft("first");
    assert!(
        c.hint(&env.ctx())
            .iter()
            .any(|h| h.ends_with("choose send action"))
    );
    press(&mut c, &env, KeyCode::Enter);
    assert!(c.choice_open());
    // Pick "Queue for next turn" directly by its number.
    press(&mut c, &env, KeyCode::Char('3'));
    assert!(!c.choice_open());
    c.set_draft("second");
    let hints = c.hint(&env.ctx());
    assert!(
        hints
            .iter()
            .any(|h| h.ends_with("choose route (last: after turn)")),
        "{hints:?}"
    );
    press(&mut c, &env, KeyCode::Enter);
    let rows: Vec<String> = c
        .view(100, &env.ctx())
        .rows
        .iter()
        .map(|r| r.spans.iter().map(|s| s.content.as_ref()).collect())
        .collect();
    // The remembered route carries a ` ·` mark after its label; the others do not.
    let row = |label: &str| rows.iter().find(|r| r.contains(label)).expect("option row");
    assert!(
        row("3 Queue for next turn").contains("Queue for next turn ·"),
        "{rows:#?}"
    );
    assert!(!row("2 Send note").contains("now ·"), "{rows:#?}");
    assert!(
        rows.iter()
            .any(|r| r.contains("default: /settings › Enter while working")),
        "{rows:#?}"
    );
    assert!(
        rows.iter().any(|r| r.contains("queues this message")),
        "{rows:#?}"
    );
}

#[test]
fn one_steer_row_advances_its_trail_in_place_and_fades_once_recorded() {
    let (env, mut c) = busy_session();
    typed(&mut c, &env, "use the v2 API");
    press(&mut c, &env, KeyCode::Enter);
    press(&mut c, &env, KeyCode::Char('2'));
    let steer_rows = |c: &Composer| -> Vec<String> {
        screen(c, &env, 100)
            .into_iter()
            .filter(|r| r.contains("Steer"))
            .collect()
    };
    assert_eq!(steer_rows(&c).len(), 1);
    assert!(
        steer_rows(&c)[0].starts_with(" ●─○─○ Steer  pending"),
        "{:?}",
        steer_rows(&c)
    );
    c.take_explicit_steering();
    c.mark_explicit("use the v2 API", SteerStage::Received);
    assert_eq!(steer_rows(&c).len(), 1, "the same row, not a second one");
    assert!(steer_rows(&c)[0].starts_with(" ●─●─○ Steer  received"));
    c.mark_explicit("use the v2 API", SteerStage::Applied);
    let applied = steer_rows(&c);
    assert_eq!(applied.len(), 1);
    assert!(applied[0].contains("●─●─✓ Steer  recorded"), "{applied:?}");
    // A few seconds later the recorded row has said its piece and leaves.
    c.explicit[0].applied_at = Some(std::time::Instant::now() - STEER_FADE);
    assert!(steer_rows(&c).is_empty(), "{:?}", steer_rows(&c));
}

#[test]
fn choosing_a_worker_previews_the_message_it_will_get() {
    let (env, mut c) = busy_session();
    typed(&mut c, &env, "audit the parser");
    press(&mut c, &env, KeyCode::Enter);
    assert!(!screen(&c, &env, 100).join("\n").contains("worker gets"));
    for _ in 0..3 {
        press(&mut c, &env, KeyCode::Down);
    }
    let rows = screen(&c, &env, 100).join("\n");
    assert!(rows.contains("worker gets “audit the parser”"), "{rows}");
}

// ---- chips, wrapped rows, search selection, gestures and recall ------------------------

fn thirty_lines() -> String {
    (0..30).map(|i| format!("line {i}\n")).collect()
}

#[test]
fn the_cursor_skips_over_a_chip_and_a_partial_edit_removes_it_whole() {
    let (env, mut c) = session();
    typed(&mut c, &env, "a ");
    c.handle_paste(&thirty_lines());
    let chip = "[Pasted text #1 +30 lines]";
    assert_eq!(c.draft(), format!("a {chip}"));
    press(&mut c, &env, KeyCode::Left);
    assert_eq!(c.editor.cursor, 2, "Left jumps to the chip's start");
    press(&mut c, &env, KeyCode::Right);
    assert_eq!(c.editor.cursor, c.draft().len(), "Right jumps past it");
    // A word kill from the end would cut only `]`; it removes the whole chip instead.
    ctrl(&mut c, &env, 'w');
    assert_eq!(c.draft(), "a ");
    ctrl(&mut c, &env, '-');
    assert_eq!(
        c.draft(),
        format!("a {chip}"),
        "one undo brings it back intact"
    );
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit(format!("a {}", thirty_lines()))
    );
}

#[test]
fn typing_inside_a_chip_never_breaks_its_marker() {
    let (env, mut c) = session();
    c.handle_paste(&thirty_lines());
    let len = c.draft().len();
    // Force the cursor inside, as a stale position could, then type.
    c.editor.move_to(len - 3);
    typed(&mut c, &env, "x");
    assert_eq!(c.draft(), "x", "the chip is replaced, not corrupted");
    assert!(!c.expanded_draft().contains("[Pasted"));
}

#[test]
fn up_moves_through_wrapped_rows_before_reaching_history() {
    let env = Env::new();
    let mut c = Composer::new(vec!["older prompt".into()], 10);
    let long = "word ".repeat(20);
    c.set_draft(long.trim_end());
    c.view(30, &env.ctx());
    let end = c.editor.cursor;
    press(&mut c, &env, KeyCode::Up);
    assert_eq!(c.draft(), long.trim_end(), "Up stays in the wrapped draft");
    assert!(c.editor.cursor < end);
    for _ in 0..10 {
        press(&mut c, &env, KeyCode::Up);
    }
    assert_eq!(
        c.draft(),
        "older prompt",
        "from the top row Up browses history"
    );
    press(&mut c, &env, KeyCode::Down);
    assert_eq!(c.draft(), long.trim_end());
}

#[test]
fn wrapped_vertical_keeps_the_column_and_stops_at_the_edges() {
    // "abcdefgh" at width 4 wraps to "abcd" / "efgh".
    assert_eq!(render::wrapped_vertical("abcdefgh", 6, 4, true), Some(2));
    assert_eq!(render::wrapped_vertical("abcdefgh", 2, 4, false), Some(6));
    assert_eq!(render::wrapped_vertical("abcdefgh", 2, 4, true), None);
    assert_eq!(render::wrapped_vertical("abcdefgh", 6, 4, false), None);
    // A short next line clamps to its end.
    assert_eq!(render::wrapped_vertical("abcd\nx", 3, 10, false), Some(6));
}

#[test]
fn late_history_results_keep_the_highlighted_entry() {
    let env = Env::new();
    let mut c = Composer::new(vec!["one x".into(), "two x".into(), "three x".into()], 10);
    c.set_history_provider(Some(std::sync::Arc::new(|_, _| {
        vec![
            "newest x".into(),
            "three x".into(),
            "two x".into(),
            "one x".into(),
        ]
    })));
    ctrl(&mut c, &env, 'r');
    press(&mut c, &env, KeyCode::Down);
    start_history_lookup_now(&mut c);
    wait_for_history_lookup(&mut c);
    assert_eq!(c.search.as_ref().unwrap().entries.len(), 4);
    press(&mut c, &env, KeyCode::Enter);
    assert_eq!(c.draft(), "two x", "the selection followed its entry");
}

#[test]
fn a_failing_history_provider_does_not_stop_later_searches() {
    let env = Env::new();
    let mut c = Composer::new(vec!["local x".into()], 10);
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = calls.clone();
    c.set_history_provider(Some(std::sync::Arc::new(move |query, _| {
        if seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            panic!("provider failed");
        }
        vec![format!("found {query}")]
    })));
    ctrl(&mut c, &env, 'r');
    start_history_lookup_now(&mut c);
    wait_for_history_lookup(&mut c);
    assert_eq!(
        c.search.as_ref().unwrap().entries,
        ["local x"],
        "a failed lookup keeps the shown entries"
    );
    c.handle_paste("x");
    start_history_lookup_now(&mut c);
    wait_for_history_lookup(&mut c);
    assert_eq!(c.search.as_ref().unwrap().entries, ["found x"]);
}

#[test]
fn double_left_needs_two_lefts_in_a_row() {
    let (env, mut c) = empty_session();
    assert_eq!(press(&mut c, &env, KeyCode::Left), ComposerEvent::None);
    press(&mut c, &env, KeyCode::Right);
    assert_eq!(
        press(&mut c, &env, KeyCode::Left),
        ComposerEvent::None,
        "another key in between breaks the pair"
    );
    assert_eq!(
        press(&mut c, &env, KeyCode::Left),
        ComposerEvent::Action(Action::SubagentsHub)
    );
}

#[test]
fn long_dictation_collapses_to_a_dictation_chip() {
    let mut c = composer();
    c.paste_voice(&"spoken words ".repeat(200));
    assert!(
        c.draft().starts_with("[Dictation #1 +1 line]"),
        "{}",
        c.draft()
    );
}

#[test]
fn a_narrow_composer_still_shows_the_history_search_line() {
    let env = Env::new();
    let mut c = Composer::new(vec!["entry".into()], 10);
    c.set_draft("draft");
    ctrl(&mut c, &env, 'r');
    let view = c.view(7, &env.ctx());
    assert_eq!(view.rows.len(), 1);
    assert!(
        lines(&view.rows)[0].starts_with("search"),
        "{:?}",
        lines(&view.rows)
    );
}

#[test]
fn recalling_a_sent_draft_brings_its_chips_back() {
    let (env, mut c) = session();
    typed(&mut c, &env, "see ");
    c.handle_paste(&thirty_lines());
    let draft = c.draft();
    let sent = format!("see {}", thirty_lines());
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit(sent.clone())
    );
    assert_eq!(
        c.history().last(),
        Some(&sent),
        "history keeps the full text"
    );
    press(&mut c, &env, KeyCode::Up);
    assert_eq!(c.draft(), draft, "the recalled draft shows the chip");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit(sent)
    );
}

#[test]
fn a_suggested_prompt_shows_only_in_an_idle_empty_input_and_fills_the_draft() {
    let (mut env, mut c) = empty_session();
    let shown = |c: &Composer, env: &Env| screen(c, env, 80).join("\n").contains("Commit these");
    c.set_suggestion(Some("Commit these changes".into()));
    assert!(shown(&c, &env));
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::None,
        "Enter never sends an offer"
    );
    assert_eq!(c.draft(), "");

    c.set_busy(true);
    assert!(!shown(&c, &env));
    press(&mut c, &env, KeyCode::Tab);
    assert_eq!(
        c.draft(),
        "",
        "a running turn hides the offer from the key too"
    );
    c.set_busy(false);

    typed(&mut c, &env, "x");
    assert!(!shown(&c, &env));
    c.clear();

    assert_eq!(press(&mut c, &env, KeyCode::Tab), ComposerEvent::None);
    assert_eq!(c.draft(), "Commit these changes");
    c.clear();

    env.keys.rebind(Action::Complete, &[]).unwrap();
    assert!(
        !shown(&c, &env),
        "nothing is offered without a key to accept it"
    );
    c.set_suggestion(None);
    press(&mut c, &env, KeyCode::Tab);
    assert_eq!(c.draft(), "");
}

#[test]
fn stashing_sets_a_draft_aside_swaps_it_and_never_drops_text() {
    let (env, mut c) = empty_session();
    ctrl(&mut c, &env, 's');
    assert_eq!(c.draft(), "", "nothing to stash");
    let paste = "pasted line\n".repeat(40);
    typed(&mut c, &env, "first ");
    c.handle_paste(&paste);
    let expanded = c.expanded_draft();
    assert_ne!(c.draft(), expanded, "the paste became a chip");
    ctrl(&mut c, &env, 's');
    assert_eq!(c.draft(), "");
    assert!(screen(&c, &env, 80).join("\n").contains("Stashed"));

    // Sending something else clears that draft's payloads, not the stash's.
    typed(&mut c, &env, "quick question");
    assert_eq!(
        press(&mut c, &env, KeyCode::Enter),
        ComposerEvent::Submit("quick question".into())
    );
    let mut restored = Composer::new(vec![], 10);
    restored
        .restore_recovery(c.recovery_snapshot().unwrap(), false)
        .unwrap();
    for c in [&mut c, &mut restored] {
        typed(c, &env, "second");
        ctrl(c, &env, 's');
        assert_eq!(c.expanded_draft(), expanded, "swapped");
        ctrl(c, &env, 's');
        assert_eq!(c.draft(), "second");
        c.clear();
        ctrl(c, &env, 's');
        assert_eq!(c.expanded_draft(), expanded);
        assert!(!screen(c, &env, 80).join("\n").contains("Stashed"));
    }

    typed(&mut c, &env, "x");
    c.clear_recovery_input();
    ctrl(&mut c, &env, 's');
    assert_eq!(c.draft(), "", "a session switch leaves no stash behind");
}

#[test]
fn recently_run_commands_lead_only_the_bare_slash_menu() {
    let mut composer = Composer::new(Vec::new(), 10);
    composer.set_commands(vec![
        cmd("model", "Models", CommandKind::Builtin),
        cmd("settings", "Settings", CommandKind::Builtin),
        cmd("theme", "Theme", CommandKind::Builtin),
        cmd("undo", "Undo", CommandKind::Builtin),
        cmd("help", "Help", CommandKind::Builtin),
        cmd("workers", "Not in the bare menu", CommandKind::Builtin),
    ]);
    let names = |composer: &Composer| -> Vec<String> {
        let menu = composer.menu.as_ref().expect("open menu");
        menu.matches
            .iter()
            .map(|hit| composer.commands[hit.index].name.clone())
            .collect()
    };
    composer.set_draft("/");
    let usual = names(&composer);
    composer.set_draft("");
    for name in ["model", "help", "undo", "workers", "theme", "undo"] {
        composer.remember_command(name);
    }
    composer.set_draft("/");
    let recent = names(&composer);
    assert_eq!(recent[..3], ["undo", "theme", "help"]);
    let rest: Vec<_> = usual
        .iter()
        .filter(|name| !recent[..3].contains(name))
        .cloned()
        .collect();
    assert_eq!(recent[3..], rest);
    assert!(!recent.contains(&"workers".to_owned()));

    composer.set_draft("/mod");
    assert_eq!(names(&composer)[0], "model");
}
