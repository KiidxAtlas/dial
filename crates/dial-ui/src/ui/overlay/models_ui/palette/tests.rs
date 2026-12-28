use super::*;
use crate::ui::overlay::settings::testkit::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[test]
fn unavailable_palette_commands_stay_searchable_with_a_requirement() {
    let mut palette = PaletteOverlay::new(
        vec![PaletteEntry {
            command: CommandEntry {
                name: "commit".into(),
                description: "Commit changes".into(),
                kind: CommandKind::Builtin,
                args_hint: None,
            },
            during_turn: "Runs later.",
        }],
        false,
    )
    .with_command_context(crate::ui::command_surface::AvailabilityContext {
        git: Some(false),
        busy: false,
        session: true,
    });
    palette.handle(&Event::Paste("commit".into()), &Keymap::defaults());
    assert_eq!(names(&palette), ["commit"]);
    assert!(
        text_lines(&mut palette)
            .join("\n")
            .contains("needs a git repository")
    );
}

#[test]
fn the_goal_header_and_count_use_ascii_separators_when_requested() {
    let mut rig = Rig::new();
    rig.theme = rig.theme.with_glyphs(crate::ui::theme::Glyphs::Ascii);
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &|_, _| Line::default(),
    };
    let mut palette = PaletteOverlay::new(entries(), false);
    let shown = palette.compose(38, 16, &ctx);
    assert!(
        shown
            .iter()
            .flat_map(|row| &row.spans)
            .all(|span| span.content.is_ascii())
    );
}

#[test]
fn expert_workflow_stays_searchable_without_replacing_goal_on_the_first_screen() {
    let mut entries = entries();
    entries.push(PaletteEntry {
        command: CommandEntry {
            name: "advisor".into(),
            description: "Coach reviews each tool round".into(),
            kind: CommandKind::Builtin,
            args_hint: None,
        },
        during_turn: "Runs after this turn.",
    });
    entries.push(PaletteEntry {
        command: CommandEntry {
            name: "goal".into(),
            description: "Set an ongoing objective".into(),
            kind: CommandKind::Builtin,
            args_hint: Some("[set <objective>]".into()),
        },
        during_turn: "Runs after this turn.",
    });
    let keys = Keymap::defaults();
    let mut palette = PaletteOverlay::new(entries, false).with_recent(&["/advisor status".into()]);
    assert!(names(&palette).contains(&"goal"));
    assert!(!names(&palette).contains(&"advisor"));
    palette.handle(&Event::Paste("advisor".into()), &keys);
    assert_eq!(names(&palette).first(), Some(&"advisor"));
}

fn entries() -> Vec<PaletteEntry> {
    [
        ("compute", "Stop unused processes and inspect memory", None),
        ("model", "Select a model", None),
        ("sessions", "Browse conversations", Some("[id]")),
        ("rename", "Name this conversation", Some("<title>")),
        ("undo", "Restore changes from the latest turn", None),
        ("settings", "Change preferences", None),
    ]
    .into_iter()
    .map(|(name, description, args)| PaletteEntry {
        command: CommandEntry {
            name: name.into(),
            description: description.into(),
            kind: CommandKind::Builtin,
            args_hint: args.map(str::to_owned),
        },
        during_turn: "Stops the current turn before running.",
    })
    .collect()
}
fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, modifiers))
}
fn plain(code: KeyCode) -> Event {
    key(code, KeyModifiers::NONE)
}

/// Command names in the visible command rows, in display order.
fn names(palette: &PaletteOverlay) -> Vec<&str> {
    palette
        .entry_rows()
        .into_iter()
        .map(|index| palette.entries[index].command.name.as_str())
        .collect()
}

/// Where `row` sits in the visible rows.
fn at(palette: &PaletteOverlay, row: Row) -> usize {
    palette
        .rows()
        .iter()
        .position(|r| *r == row)
        .expect("row shown")
}

fn text_lines(palette: &mut PaletteOverlay) -> Vec<String> {
    let rig = Rig::new();
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    palette
        .compose(100, 24, &ctx)
        .iter()
        .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
        .collect()
}

#[test]
fn empty_picker_keeps_instructions_visible_on_narrow_screens() {
    let summary =
        "No queued messages. During a turn, choose Queue for next turn to add a follow-up.";
    let mut palette = PaletteOverlay::choice(ChoiceSpec {
        title: "Queued messages".into(),
        command: "queue".into(),
        summary: summary.into(),
        ..Default::default()
    });
    for width in [34, 52, 100] {
        let buffer = draw_in(&mut palette, Rect::new(0, 0, width, 20));
        let shown = rows(&buffer).join(" ");
        let words = shown.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(words.contains(summary), "{width}: {shown}");
        assert!(shown.contains("Esc"), "{width}: {shown}");
    }
}

#[test]
fn goals_are_the_first_screen_and_open_their_commands() {
    let keys = Keymap::defaults();
    let mut palette = PaletteOverlay::new(entries(), false);
    // Each goal leads its first few actions, so the first screen is usable directly.
    let goals: Vec<Row> = palette
        .rows()
        .into_iter()
        .filter(|row| !matches!(row, Row::Entry(_)))
        .collect();
    assert_eq!(
        goals,
        [
            Row::Goal(0),
            Row::Goal(1),
            Row::Goal(2),
            Row::Goal(3),
            Row::AllActions
        ]
    );
    assert_eq!(names(&palette)[..3], ["sessions", "model", "rename"]);
    assert!(matches!(
        palette.handle(&plain(KeyCode::Enter), &keys),
        OverlayEvent::None
    ));
    assert_eq!(palette.view, View::Goal(0));
    assert_eq!(names(&palette), ["sessions", "model", "rename"]);
    assert!(
        matches!(palette.handle(&plain(KeyCode::Enter), &keys), OverlayEvent::Action(action) if action == "command:/sessions")
    );
}

#[test]
fn the_selected_rows_detail_follows_the_list_instead_of_the_panel_bottom() {
    let mut palette = PaletteOverlay::new(entries(), false);
    let lines = text_lines(&mut palette);
    let last_goal = lines
        .iter()
        .position(|line| line.contains("All actions"))
        .expect("goal list");
    let detail = lines
        .iter()
        .position(|line| line.contains("Enter opens this goal"))
        .expect("detail note");
    // One spacer row, the detail header and its description sit between the list and the note.
    assert!(
        detail <= last_goal + 4,
        "detail at {detail}, list ends at {last_goal}: {lines:#?}"
    );
    // The footer keeps the bottom row of the tall panel.
    assert!(lines.last().unwrap().contains("Esc"), "{lines:#?}");
    assert_eq!(lines.len(), 24);
}

#[test]
fn back_from_a_goal_returns_to_goals_without_running_anything() {
    let keys = Keymap::defaults();
    let mut palette = PaletteOverlay::new(entries(), false);
    palette.cursor = at(&palette, Row::Goal(1));
    palette.handle(&plain(KeyCode::Enter), &keys);
    assert_eq!(palette.view, View::Goal(1));
    assert_eq!(names(&palette), ["undo"]);
    palette.handle(&Event::Paste("mod".into()), &keys);
    // Esc clears the search first and stays on the goal.
    assert!(matches!(
        palette.handle(&plain(KeyCode::Esc), &keys),
        OverlayEvent::None
    ));
    assert!(palette.search.text.is_empty());
    assert_eq!(palette.view, View::Goal(1));
    // The next Esc returns to the goals with the cursor on the goal it came from.
    assert!(matches!(
        palette.handle(&plain(KeyCode::Esc), &keys),
        OverlayEvent::None
    ));
    assert_eq!(palette.view, View::Goals);
    assert_eq!(palette.rows()[palette.cursor], Row::Goal(1));
    // Only Esc on the goal list closes the panel.
    assert!(matches!(
        palette.handle(&plain(KeyCode::Esc), &keys),
        OverlayEvent::Close
    ));
}

#[test]
fn goal_search_covers_every_registered_command() {
    let keys = Keymap::defaults();
    let mut source = entries();
    source.push(PaletteEntry {
        command: CommandEntry {
            name: "advisor".into(),
            description: "Coach reviews each tool round".into(),
            kind: CommandKind::Builtin,
            args_hint: None,
        },
        during_turn: "Runs after this turn.",
    });
    let mut palette = PaletteOverlay::new(source, false);
    palette.handle(&plain(KeyCode::Enter), &keys);
    assert_eq!(palette.view, View::Goal(0));
    // "undo" belongs to another goal, and "advisor" to none; both are found from here.
    palette.handle(&Event::Paste("undo".into()), &keys);
    assert_eq!(names(&palette).first(), Some(&"undo"));
    palette.handle(&plain(KeyCode::Esc), &keys);
    palette.handle(&Event::Paste("advisor".into()), &keys);
    assert_eq!(names(&palette).first(), Some(&"advisor"));
    assert!(
        matches!(palette.handle(&plain(KeyCode::Enter), &keys), OverlayEvent::Action(action) if action == "command:/advisor")
    );
}

#[test]
fn goal_with_no_matching_search_says_so_and_escape_leaves_in_steps() {
    let keys = Keymap::defaults();
    let mut palette = PaletteOverlay::new(entries(), false);
    palette.handle(&plain(KeyCode::Enter), &keys);
    palette.handle(&Event::Paste("zzzz".into()), &keys);
    assert!(palette.entry_rows().is_empty());
    assert!(
        text_lines(&mut palette)
            .iter()
            .any(|l| l.contains("No actions match")),
    );
    assert!(matches!(
        palette.handle(&plain(KeyCode::Enter), &keys),
        OverlayEvent::None
    ));
    palette.handle(&plain(KeyCode::Esc), &keys);
    assert_eq!(palette.view, View::Goal(0));
    palette.handle(&plain(KeyCode::Esc), &keys);
    assert_eq!(palette.view, View::Goals);
}

#[test]
fn busy_turn_still_lets_goals_open_and_leaves_command_policy_to_the_app() {
    let keys = Keymap::defaults();
    let mut palette = PaletteOverlay::new(entries(), true);
    assert!(matches!(
        palette.handle(&plain(KeyCode::Enter), &keys),
        OverlayEvent::None
    ));
    assert_eq!(palette.view, View::Goal(0));
    let lines = text_lines(&mut palette);
    assert!(lines.iter().any(|l| l.contains("Stops the current turn")));
    assert!(matches!(
        palette.handle(&plain(KeyCode::Enter), &keys),
        OverlayEvent::Action(action) if action == "command:/sessions"
    ));
}

#[test]
fn all_actions_opens_the_category_tabs_and_tab_cycles_them() {
    let keys = Keymap::defaults();
    let mut palette = PaletteOverlay::new(entries(), false);
    palette.cursor = at(&palette, Row::AllActions);
    palette.handle(&plain(KeyCode::Enter), &keys);
    assert_eq!(palette.view, View::Tabs);
    assert_eq!(palette.group, 0);
    let all = names(&palette);
    assert_eq!(
        all.len(),
        entries().len(),
        "All actions must include advanced commands too: {all:?}"
    );
    assert!(all.contains(&"model") && all.contains(&"undo") && all.contains(&"compute"));
    palette.handle(&plain(KeyCode::Tab), &keys);
    assert_eq!(names(&palette), ["sessions", "rename"]);
    palette.handle(&Event::Paste("compute".into()), &keys);
    assert_eq!(
        names(&palette),
        ["compute"],
        "typed search escapes the category scope"
    );
    palette.handle(&plain(KeyCode::Esc), &keys);
    palette.handle(&plain(KeyCode::Esc), &keys);
    assert_eq!(palette.view, View::Goals);
    assert_eq!(palette.rows()[palette.cursor], Row::AllActions);
}

#[test]
fn search_categories_and_default_actions_use_the_selected_command() {
    let keys = Keymap::defaults();
    let mut palette = PaletteOverlay::new(entries(), true);
    palette.handle(&Event::Paste("MODEL".into()), &keys);
    assert_eq!(names(&palette).first(), Some(&"model"));
    assert!(
        matches!(palette.handle(&plain(KeyCode::Enter), &keys), OverlayEvent::Action(action) if action == "command:/model")
    );
    palette.handle(&plain(KeyCode::Esc), &keys);
    // Tab from the goal list opens "All"; a second Tab moves to "Sessions".
    palette.handle(&plain(KeyCode::Tab), &keys);
    palette.handle(&plain(KeyCode::Tab), &keys);
    assert_eq!(names(&palette), ["sessions", "rename"]);
    assert!(
        matches!(palette.handle(&plain(KeyCode::Enter), &keys), OverlayEvent::Action(action) if action == "command:/sessions")
    );
}

#[test]
fn arguments_require_explicit_confirmation_and_escape_keeps_search() {
    let keys = Keymap::defaults();
    let mut palette = PaletteOverlay::new(entries(), false);
    palette.handle(&Event::Paste("rename".into()), &keys);
    assert!(matches!(
        palette.handle(&plain(KeyCode::Enter), &keys),
        OverlayEvent::None
    ));
    assert!(palette.arguments.is_some());
    assert!(matches!(
        palette.handle(&plain(KeyCode::Enter), &keys),
        OverlayEvent::None
    ));
    assert!(matches!(
        palette.handle(&Event::Paste("日本語\nproject".into()), &keys),
        OverlayEvent::None
    ));
    assert!(
        matches!(palette.handle(&plain(KeyCode::Enter), &keys), OverlayEvent::Action(action) if action == "command:/rename 日本語 project")
    );
    palette.handle(&plain(KeyCode::Esc), &keys);
    assert_eq!(palette.search.text, "rename");
    assert!(palette.arguments.is_none());
    palette.handle(&plain(KeyCode::Esc), &keys);
    assert!(matches!(
        palette.handle(&plain(KeyCode::Esc), &keys),
        OverlayEvent::Close
    ));
}

#[test]
fn optional_arguments_are_available_without_replacing_the_default_action() {
    let keys = Keymap::defaults();
    let mut palette = PaletteOverlay::new(entries(), false);
    palette.handle(&Event::Paste("sessions".into()), &keys);
    palette.handle(&key(KeyCode::Enter, KeyModifiers::SHIFT), &keys);
    assert!(palette.arguments.is_some());
    palette.handle(&Event::Paste("abc123".into()), &keys);
    assert!(
        matches!(palette.handle(&plain(KeyCode::Enter), &keys), OverlayEvent::Action(action) if action == "command:/sessions abc123")
    );
}

#[test]
fn unmatched_and_untrusted_entries_cannot_dispatch() {
    let keys = Keymap::defaults();
    let mut source = entries();
    source.push(PaletteEntry {
        command: CommandEntry {
            name: "bad\x1bname".into(),
            description: "bad".into(),
            kind: CommandKind::Custom,
            args_hint: None,
        },
        during_turn: "later",
    });
    let mut palette = PaletteOverlay::new(source, false);
    assert_eq!(palette.entries.len(), entries().len());
    palette.handle(&Event::Paste("unmatchable-command".into()), &keys);
    assert!(palette.entry_rows().is_empty());
    assert!(matches!(
        palette.handle(&plain(KeyCode::Enter), &keys),
        OverlayEvent::None
    ));
}

#[test]
fn layout_preserves_details_controls_and_fits_small_terminals() {
    let rig = Rig::new();
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    let keys = Keymap::defaults();
    let mut palette = PaletteOverlay::new(entries(), true);
    for (w, h) in [(0, 0), (1, 1), (2, 2), (8, 4), (30, 10), (100, 24)] {
        for mode in [false, true] {
            palette.arguments = mode.then(|| (3, Editor::default()));
            let rows = palette.compose(w, h, &ctx);
            assert!(rows.len() <= usize::from(h));
            assert!(
                rows.iter()
                    .all(|row| text::line_width(row) <= usize::from(w))
            );
            render(w, h, |frame| palette.draw(frame, &ctx));
        }
    }
    palette.arguments = None;
    let lines = text_lines(&mut palette);
    assert!(lines.iter().any(|l| l.contains("Start or continue work")));
    assert!(lines.iter().any(|l| l.contains("All actions")));
    assert!(lines.last().unwrap().contains("close"));
    palette.handle(&plain(KeyCode::Enter), &keys);
    let lines = text_lines(&mut palette);
    assert!(lines.iter().any(|l| l.contains("Stops the current turn")));
    assert!(lines.last().unwrap().contains("back"));
}

#[test]
fn task_labels_are_searchable_without_changing_command_dispatch() {
    let keys = Keymap::defaults();
    let mut palette = PaletteOverlay::new(entries(), false);
    palette.handle(&Event::Paste("Choose a model".into()), &keys);
    assert_eq!(palette.entry_rows().len(), 1);
    assert!(matches!(palette.handle(&plain(KeyCode::Enter), &keys),
        OverlayEvent::Action(action) if action == "command:/model"));
    let custom = CommandEntry {
        name: "model".into(),
        description: "My workflow".into(),
        kind: CommandKind::Custom,
        args_hint: None,
    };
    assert_eq!(action_label(&custom), "model");
}

#[test]
fn a_plain_phrase_finds_commands_by_their_words() {
    let keys = Keymap::defaults();
    let mut palette = PaletteOverlay::new(entries(), false);
    // No entry contains this phrase as a subsequence; its words name `/undo`.
    palette.handle(&Event::Paste("undo the last changes".into()), &keys);
    // Both words name `/undo`; `/settings` shares only "change" and ranks after it.
    assert_eq!(names(&palette), ["undo", "settings"]);
    assert!(matches!(palette.handle(&plain(KeyCode::Enter), &keys),
        OverlayEvent::Action(action) if action == "command:/undo"));

    assert_eq!(
        phrase_score("browse my conversations", "sessions Browse conversations"),
        Some(20)
    );
    // Filler alone, a single word, or under half the words matching is no match.
    assert_eq!(phrase_score("what was that", "undo Restore changes"), None);
    assert_eq!(phrase_score("undo", "undo Restore changes"), None);
    assert_eq!(
        phrase_score("deploy kubernetes cluster changes", "undo Restore changes"),
        None
    );
}

#[test]
fn manage_goal_lists_todo_and_watch_alongside_work_commands() {
    let keys = Keymap::defaults();
    let mut source = entries();
    for (name, description) in [
        ("todo", "Browse the task plan"),
        ("watch", "Open live edits in a separate pane"),
    ] {
        source.push(PaletteEntry {
            command: CommandEntry {
                name: name.into(),
                description: description.into(),
                kind: CommandKind::Builtin,
                args_hint: None,
            },
            during_turn: "Runs after this turn.",
        });
    }
    let mut palette = PaletteOverlay::new(source, false);
    palette.cursor = at(&palette, Row::Goal(2));
    palette.handle(&plain(KeyCode::Enter), &keys);
    assert_eq!(palette.view, View::Goal(2));
    assert_eq!(names(&palette), ["watch", "todo", "compute"]);
}

#[test]
fn short_panels_keep_cancel_visible_and_clicks_match_drawn_rows() {
    let rig = Rig::new();
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    for picker in [false, true] {
        let mut palette = if picker {
            PaletteOverlay::choice(ChoiceSpec {
                title: "Choice".into(),
                command: "theme".into(),
                verb: "",
                remove: None,
                items: ["dark", "light"]
                    .into_iter()
                    .map(|value| ChoiceItem {
                        value: value.into(),
                        label: value.into(),
                        detail: String::new(),
                        current: false,
                    })
                    .collect(),
                ..Default::default()
            })
        } else {
            PaletteOverlay::new(entries(), false)
        };
        for height in [4, 6, 8, 12] {
            let rows = palette.compose(40, height, &ctx);
            let footer: String = rows
                .last()
                .unwrap()
                .spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect();
            assert!(footer.contains("Esc"), "{footer}");
            assert_eq!(rows.len(), usize::from(height));
        }
        let buffer = render(80, 24, |frame| palette.draw(frame, &ctx));
        let list_top = palette.list_top();
        let first_row = rows(&buffer)[list_top].clone();
        if picker {
            assert!(first_row.contains("dark"));
            // The first click on the cursor row runs it, like Enter.
            assert!(matches!(
                palette.click(1, list_top as u16),
                OverlayEvent::Action(action) if action == "command:/theme dark"
            ));
        } else {
            assert!(first_row.contains("Start or continue work"), "{first_row}");
            // Clicking an unselected goal only selects it; the next click opens it.
            let goal = at(&palette, Row::Goal(1)) as u16;
            assert!(matches!(
                palette.click(1, list_top as u16 + goal),
                OverlayEvent::None
            ));
            assert_eq!(palette.view, View::Goals);
            assert_eq!(palette.cursor, usize::from(goal));
            assert!(matches!(
                palette.click(1, list_top as u16 + goal),
                OverlayEvent::None
            ));
            assert_eq!(palette.view, View::Goal(1));
            assert_eq!(names(&palette), ["undo"]);
        }
    }
}

#[test]
fn picker_opens_on_the_current_value_and_click_targets_it() {
    let keys = Keymap::defaults();
    let spec = ChoiceSpec {
        title: "Approval".into(),
        command: "approval".into(),
        verb: "",
        remove: None,
        items: ["ask", "write", "auto"]
            .into_iter()
            .map(|value| ChoiceItem {
                value: value.into(),
                label: value.into(),
                detail: String::new(),
                current: value == "write",
            })
            .collect(),
        ..Default::default()
    };
    let mut palette = PaletteOverlay::choice(spec);
    assert_eq!(palette.cursor, 1);
    assert!(matches!(
        palette.handle(&plain(KeyCode::Enter), &keys),
        OverlayEvent::Action(action) if action == "command:/approval write"
    ));
    let rig = Rig::new();
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    render(80, 24, |frame| palette.draw(frame, &ctx));
    let list_top = palette.list_top() as u16;
    assert!(matches!(
        palette.click(1, list_top + 1),
        OverlayEvent::Action(action) if action == "command:/approval write"
    ));
}

fn draw_in(palette: &mut PaletteOverlay, area: Rect) -> ratatui::buffer::Buffer {
    use ratatui::{Terminal, TerminalOptions, Viewport, backend::TestBackend};
    let rig = Rig::new();
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    let backend = TestBackend::new(area.right() + 2, area.bottom() + 2);
    let mut terminal = Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Fixed(area),
        },
    )
    .unwrap();
    terminal.draw(|frame| palette.draw(frame, &ctx)).unwrap();
    terminal.backend().buffer().clone()
}

#[test]
fn palette_clicks_require_a_drawn_list_and_exclude_borders_and_blank_rows() {
    let keys = Keymap::defaults();
    for area in [Rect::new(0, 0, 80, 24), Rect::new(7, 5, 12, 12)] {
        let mut palette = PaletteOverlay::new(entries(), false);
        palette.handle(&Event::Paste("model".into()), &keys);
        assert!(matches!(palette.click(1, 3), OverlayEvent::None));
        let buffer = draw_in(&mut palette, area);
        let y = area.y + 3;
        let x = area.x + 1;
        assert!(!buffer[(x, y)].symbol().is_empty());
        assert_eq!(
            palette.list_bounds,
            Some(Rect::new(x, y, area.width - 2, 1))
        );
        for (column, row) in [
            (area.x, y),
            (area.right() - 1, y),
            (area.right(), y),
            (x, area.y),
            (x, y - 1),
            (x, y + 1),
            (x, area.bottom() - 1),
            (x, area.bottom()),
        ] {
            assert!(matches!(palette.click(column, row), OverlayEvent::None));
            assert_eq!(palette.cursor, 0);
        }
        assert!(
            matches!(palette.click(x, y), OverlayEvent::Action(action) if action == "command:/model")
        );
    }
}

#[test]
fn tiny_and_empty_panels_clear_previous_click_targets() {
    let keys = Keymap::defaults();
    let mut palette = PaletteOverlay::new(entries(), false);
    palette.handle(&Event::Paste("model".into()), &keys);
    for area in [
        Rect::new(0, 0, 4, 20),
        Rect::new(0, 0, 80, 4),
        Rect::new(0, 0, 5, 5),
        Rect::new(7, 5, 2, 2),
    ] {
        draw_in(&mut palette, Rect::new(0, 0, 80, 24));
        assert!(palette.list_bounds.is_some());
        draw_in(&mut palette, area);
        assert!(palette.list_bounds.is_none());
        for y in 0..24 {
            for x in 0..80 {
                assert!(matches!(palette.click(x, y), OverlayEvent::None));
            }
        }
    }
    palette.handle(&plain(KeyCode::Esc), &keys);
    palette.handle(&Event::Paste("no-matching-command".into()), &keys);
    draw_in(&mut palette, Rect::new(0, 0, 80, 24));
    assert!(palette.list_bounds.is_none());
    assert!(matches!(palette.click(1, 3), OverlayEvent::None));
}

#[test]
fn offset_category_clicks_select_then_activate_the_rendered_row() {
    let keys = Keymap::defaults();
    let mut palette = PaletteOverlay::new(entries(), false);
    palette.handle(&plain(KeyCode::Tab), &keys);
    let area = Rect::new(9, 6, 50, 20);
    draw_in(&mut palette, area);
    let bounds = palette.list_bounds.unwrap();
    assert_eq!(bounds.y, area.y + 4);
    assert!(matches!(
        palette.click(bounds.x, bounds.y + 1),
        OverlayEvent::None
    ));
    assert_eq!(palette.cursor, 1);
    let Row::Entry(index) = palette.rows()[1] else {
        panic!("category row must be a command");
    };
    let expected = format!("command:/{}", palette.entries[index].command.name);
    assert!(
        matches!(palette.click(bounds.x, bounds.y + 1), OverlayEvent::Action(action) if action == expected)
    );
}

#[test]
fn changed_input_cannot_activate_unpainted_rows_before_redraw() {
    let keys = Keymap::defaults();
    let area = Rect::new(7, 5, 50, 20);
    for event in [
        Event::Paste("model".into()),
        plain(KeyCode::Char('m')),
        plain(KeyCode::Tab),
        plain(KeyCode::Enter),
    ] {
        let mut palette = PaletteOverlay::new(entries(), false);
        draw_in(&mut palette, area);
        let bounds = palette.list_bounds.unwrap();
        palette.handle(&event, &keys);
        assert!(palette.list_bounds.is_none(), "{event:?}");
        let cursor = palette.cursor;
        assert!(matches!(
            palette.click(bounds.x, bounds.y),
            OverlayEvent::None
        ));
        assert_eq!(palette.cursor, cursor);
        draw_in(&mut palette, area);
        assert!(palette.list_bounds.is_some());
    }

    // Filtering, switching categories and backing out can replace rows without moving the panel.
    for event in [
        plain(KeyCode::Esc),
        plain(KeyCode::Backspace),
        plain(KeyCode::Tab),
    ] {
        let mut palette = PaletteOverlay::new(entries(), false);
        palette.handle(&plain(KeyCode::Tab), &keys);
        palette.handle(&Event::Paste("model".into()), &keys);
        draw_in(&mut palette, area);
        let bounds = palette.list_bounds.unwrap();
        palette.handle(&event, &keys);
        assert!(palette.list_bounds.is_none(), "{event:?}");
        assert!(matches!(
            palette.click(bounds.x, bounds.y),
            OverlayEvent::None
        ));
        if matches!(event, Event::Key(key) if key.code == KeyCode::Esc) {
            draw_in(&mut palette, area);
            palette.handle(&plain(KeyCode::Esc), &keys);
            assert_eq!(palette.view, View::Goals);
            assert!(palette.list_bounds.is_none());
            assert!(matches!(
                palette.click(bounds.x, bounds.y),
                OverlayEvent::None
            ));
        }
    }
}

#[test]
fn clicking_a_goal_invalidates_its_old_hitbox_but_selection_alone_does_not() {
    let mut palette = PaletteOverlay::new(entries(), false);
    let area = Rect::new(7, 5, 50, 20);
    draw_in(&mut palette, area);
    let bounds = palette.list_bounds.unwrap();
    let goal = at(&palette, Row::Goal(1));
    assert!(matches!(
        palette.click(bounds.x, bounds.y + goal as u16),
        OverlayEvent::None
    ));
    assert_eq!(palette.cursor, goal);
    assert_eq!(palette.list_bounds, Some(bounds));
    assert!(matches!(
        palette.click(bounds.x, bounds.y + goal as u16),
        OverlayEvent::None
    ));
    assert_eq!(palette.view, View::Goal(1));
    assert!(palette.list_bounds.is_none());
    // The newly selected command must be drawn before another click can execute it.
    assert!(matches!(
        palette.click(bounds.x, bounds.y),
        OverlayEvent::None
    ));
    draw_in(&mut palette, area);
    let bounds = palette.list_bounds.unwrap();
    assert!(
        matches!(palette.click(bounds.x, bounds.y), OverlayEvent::Action(action) if action == "command:/undo")
    );
}

#[test]
fn todo_tabs_preserve_plan_selection_and_never_execute_progress() {
    let mut keys = Keymap::defaults();
    keys.rebind(Action::SelectCancel, &["F5"]).unwrap();
    let mut palette = PaletteOverlay::choice(ChoiceSpec {
        command: "todo".into(),
        verb: "show",
        items: vec![
            ChoiceItem {
                value: "2".into(),
                label: "Second step".into(),
                detail: String::new(),
                current: true,
            },
            ChoiceItem {
                value: "__progress".into(),
                label: "Progress".into(),
                detail: "Recorded deliverable evidence".into(),
                current: false,
            },
        ],
        ..Default::default()
    });
    for code in [KeyCode::Tab, KeyCode::Left, KeyCode::Right, KeyCode::Tab] {
        assert!(matches!(
            palette.handle(&plain(code), &keys),
            OverlayEvent::None
        ));
        if palette.progress_tab {
            draw_in(&mut palette, Rect::new(0, 0, 80, 24));
            assert!(palette.list_bounds.is_none());
            assert!(
                text_lines(&mut palette)
                    .iter()
                    .any(|line| line.contains("Recorded deliverable evidence"))
            );
            assert!(matches!(
                palette.handle(&plain(KeyCode::Enter), &keys),
                OverlayEvent::None
            ));
        }
    }
    assert!(
        matches!(palette.handle(&plain(KeyCode::Enter), &keys), OverlayEvent::Action(action) if action == "command:/todo show 2")
    );
    palette.handle(&plain(KeyCode::Tab), &keys);
    palette.handle(&Event::Paste("not a filter".into()), &keys);
    assert!(palette.search.text.is_empty());
    assert!(matches!(
        palette.handle(&plain(KeyCode::Esc), &keys),
        OverlayEvent::Close
    ));
}

#[test]
fn palette_search_and_arguments_follow_remapped_editing_keys() {
    let mut keys = Keymap::defaults();
    keys.rebind(Action::EditorDeleteToLineStart, &["F7"])
        .unwrap();
    let mut palette = PaletteOverlay::new(entries(), false);
    palette.handle(&Event::Paste("foo bar".into()), &keys);
    palette.handle(
        &Event::Key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)),
        &keys,
    );
    assert_eq!(palette.search.text, "foo bar", "old chord is unbound");
    palette.handle(&plain(KeyCode::F(7)), &keys);
    assert_eq!(palette.search.text, "");

    palette.arguments = Some((0, Editor::default()));
    palette.handle(&Event::Paste("some args".into()), &keys);
    palette.handle(&plain(KeyCode::F(7)), &keys);
    assert_eq!(palette.arguments.as_ref().unwrap().1.text, "");
}

#[test]
fn action_panel_keeps_controls_near_the_goals_on_tall_screens() {
    for area in [Rect::new(0, 0, 100, 50), Rect::new(7, 5, 80, 40)] {
        let mut palette = PaletteOverlay::new(entries(), false);
        let buffer = draw_in(&mut palette, area);
        let footer = (area.y..area.bottom())
            .find(|&y| {
                (area.x..area.right())
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .contains("Esc")
            })
            .expect("visible controls");
        assert!(footer < area.y + 24, "controls at {footer} in {area:?}");
        let bounds = palette.list_bounds.unwrap();
        assert_eq!(bounds.y, area.y + 3);
        assert_eq!(usize::from(bounds.height), palette.rows().len());
        assert!(matches!(
            palette.click(bounds.x, bounds.y),
            OverlayEvent::None
        ));
        assert_eq!(palette.view, View::Goal(0));
    }
}

#[test]
fn help_sheet_clears_the_underlying_action_hit_targets() {
    let mut palette = PaletteOverlay::new(entries(), false);
    let area = Rect::new(0, 0, 100, 40);
    draw_in(&mut palette, area);
    let bounds = palette.list_bounds.unwrap();
    palette.handle(&plain(KeyCode::F(1)), &Keymap::defaults());
    draw_in(&mut palette, area);
    assert!(palette.list_bounds.is_none());
    assert!(matches!(
        palette.click(bounds.x, bounds.y),
        OverlayEvent::None
    ));
    assert_eq!(palette.view, View::Goals);
}
