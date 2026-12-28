use super::*;
fn session(id: &str, title: &str, requests: usize) -> SessionInfo {
    SessionInfo {
        id: id.into(),
        path: format!("/{id}.jsonl").into(),
        started: "2026-01-01T00:00:00Z".into(),
        updated: "2026-01-02T00:00:00Z".into(),
        journal_updated_at: "2026-01-02T00:00:00Z".into(),
        title: title.into(),
        messages: requests * 2,
        user_messages: requests,
        model: "provider/model".into(),
        parent_id: None,
        first_message: title.into(),
        last_message: "Fix callback retry 日本語".into(),
        last_answer: "Preserve the useful error.".into(),
        project: "project".into(),
    }
}
fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, modifiers))
}
fn text_of(rows: &Rows) -> String {
    rows.iter()
        .map(|row| {
            row.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn current_session_shortcut_is_separate_from_empty_session_filter() {
    let mut picker = Picker::new(vec![session("one", "Work", 1)], vec![], "one", "", false);
    assert!(matches!(
        picker.handle(&key(KeyCode::Char('t'), KeyModifiers::CONTROL), 24),
        Action::ThisSession
    ));
    assert!(!picker.show_empty());
    assert!(matches!(
        picker.handle(&key(KeyCode::Tab, KeyModifiers::NONE), 24),
        Action::None
    ));
    assert!(picker.show_empty());
}
#[test]
fn notices_and_selected_sessions_fit_even_the_smallest_browse_layout() {
    let mut picker = Picker::new(
        (0..20)
            .map(|n| session(&format!("id-{n}"), &format!("choice-{n}"), 1))
            .collect(),
        vec![],
        "",
        "",
        false,
    );
    picker.selected = 19;
    picker.notice = Some("This journal is open elsewhere; close it there first.".into());
    for cols in [0, 1, 11, 12, 38, 80, 120] {
        for height in 0..=30 {
            let rows = picker.rows(cols, height, &Theme::dark());
            assert!(rows.len() <= height, "{cols}x{height}: {} rows", rows.len());
            assert!(rows.iter().all(|row| text::line_width(row) <= cols));
            if cols == 0 || height == 0 {
                assert!(rows.is_empty());
            }
            if cols >= 38 && height >= 5 {
                assert!(
                    text_of(&rows).contains("choice-19"),
                    "selection hidden at {cols}x{height}"
                );
                assert!(
                    text_of(&rows).contains("open elsewhere"),
                    "refusal hidden at {cols}x{height}"
                );
            }
        }
    }
}
#[test]
fn conversations_hide_empty_but_pins_and_all_view_keep_them_accessible() {
    let mut p = Picker::new(
        vec![
            session("empty", "", 0),
            session("pin", "Saved empty", 0),
            session("chat", "Fix", 1),
        ],
        vec!["pin".into()],
        "chat",
        "",
        false,
    );
    // The pin leads (index 0); the hidden empty session follows it in catalogue order.
    assert_eq!(p.sessions[0].id, "pin");
    assert_eq!(p.found, [0, 2]);
    p.handle(&key(KeyCode::Tab, KeyModifiers::NONE), 24);
    assert_eq!(p.found, [0, 1, 2]);
    p.handle(&key(KeyCode::Down, KeyModifiers::NONE), 24);
    assert!(matches!(
        p.handle(&key(KeyCode::Enter, KeyModifiers::NONE), 24),
        Action::Resume(1)
    ));
}
#[test]
fn pinning_keeps_selection_and_unpinning_restores_activity_order() {
    let mut older = session("older", "Old", 1);
    older.updated = "2025-01-01T00:00:00Z".into();
    let mut p = Picker::new(
        vec![session("newer", "New", 1), older],
        vec![],
        "",
        "",
        false,
    );
    p.handle(&key(KeyCode::Down, KeyModifiers::NONE), 24);
    assert!(matches!(
        p.handle(&key(KeyCode::Char('b'), KeyModifiers::CONTROL), 24),
        Action::Pin(1)
    ));
    p.set_pinned(1, true);
    assert_eq!(p.sessions[p.found[p.selected]].id, "older");
    assert_eq!(p.found[0], 0);
    p.set_pinned(0, false);
    assert_eq!(p.sessions[0].id, "newer");
    assert_eq!(p.sessions[p.found[p.selected]].id, "older");
}

#[test]
fn pinned_sessions_open_first_under_one_header() {
    let now = crate::platform::time::parse_utc("2026-03-10T12:00:00").unwrap();
    let mut today = session("today", "Today", 1);
    today.updated = "2026-03-10T11:00:00".into();
    let mut saved = session("saved", "Saved", 1);
    saved.updated = "2025-01-01T00:00:00".into();
    // The catalogue arrives in activity order; the pin must still lead the list.
    let p = Picker::new(vec![today, saved], vec!["saved".into()], "", "", false);
    assert_eq!(p.sessions[p.found[0]].id, "saved");
    assert_eq!(
        p.units(now),
        [
            Unit::Header("Pinned"),
            Unit::Item(0),
            Unit::Header("Today"),
            Unit::Item(1),
        ]
    );
}

#[test]
fn wide_rows_mark_pinned_and_current_sessions_with_colored_chips() {
    let theme = Theme::dark();
    let mut now = session("now", "Now", 1);
    now.updated = "2025-01-01T00:00:00Z".into();
    let mut other = session("other", "Other", 1);
    other.updated = "2026-02-01T00:00:00Z".into();
    let mut p = Picker::new(
        vec![session("saved", "Saved", 1), other, now],
        vec!["saved".into()],
        "now",
        "",
        false,
    );
    // Selected rows read in one body color, so move the selection off both marked sessions.
    p.handle(&key(KeyCode::Down, KeyModifiers::NONE), 24);
    let rows = p.rows(80, 24, &theme);
    assert!(text_of(&rows).contains("› Other"), "{}", text_of(&rows));
    let chip = |word: &str| {
        rows.iter()
            .flat_map(|row| row.spans.iter())
            .find(|span| span.content.contains(&format!("⟦{word}⟧")))
            .unwrap_or_else(|| panic!("no {word} chip in {}", text_of(&rows)))
            .style
            .fg
    };
    assert_eq!(chip("pinned"), theme.fg(Tok::Accent).fg);
    assert_eq!(chip("current"), theme.fg(Tok::Success).fg);
    assert!(!text_of(&rows).contains("[pin]"));
}

#[test]
fn tree_includes_empty_sessions_and_never_reorders_ancestry_for_search() {
    let p = Picker::new(
        vec![
            session("parent", "Callback changes", 0),
            session("child", "Callback", 1),
        ],
        vec![],
        "",
        "callback",
        true,
    );
    assert_eq!(p.found, [0, 1]);
}

#[test]
fn tab_is_a_no_op_in_tree_mode_because_the_tree_always_shows_empty_sessions() {
    let mut p = Picker::new(
        vec![session("parent", "Parent", 0), session("child", "Child", 1)],
        vec![],
        "",
        "",
        true,
    );
    let before = p.found.clone();
    p.handle(&key(KeyCode::Tab, KeyModifiers::NONE), 24);
    assert!(p.show_empty(), "tree mode keeps empty sessions visible");
    assert_eq!(p.found, before);
}

#[test]
fn tree_orders_children_under_parents_by_recent_activity() {
    let mut root = session("root", "Root", 1);
    root.updated = "2026-01-01T00:00:00Z".into();
    let mut old_child = session("old", "Old child", 1);
    old_child.parent_id = Some("root".into());
    old_child.updated = "2026-01-02T00:00:00Z".into();
    let mut new_child = session("new", "New child", 1);
    new_child.parent_id = Some("root".into());
    new_child.updated = "2026-01-05T00:00:00Z".into();
    let mut other = session("other", "Other", 1);
    other.updated = "2026-02-01T00:00:00Z".into();
    let p = Picker::new(
        vec![root, old_child, new_child, other],
        vec![],
        "",
        "",
        true,
    );
    let ids: Vec<_> = p.found.iter().map(|&i| p.sessions[i].id.as_str()).collect();
    assert_eq!(ids, ["other", "root", "new", "old"]);
    let depths: Vec<_> = p.found.iter().map(|&i| p.depth[i]).collect();
    assert_eq!(depths, [0, 0, 1, 1]);
}

#[test]
fn search_ranks_titles_and_matches_words_in_any_order_without_path_noise() {
    let mut a = session("one", "Callback retry", 1);
    a.last_message = "Other topic".into();
    let p = Picker::new(
        vec![session("two", "Other topic", 1), a],
        vec![],
        "",
        "callback retry",
        false,
    );
    assert_eq!(p.found, [1, 0]);
    let p = Picker::new(p.sessions, vec![], "", "日本語 callback", false);
    assert_eq!(p.found, [0]);
}
#[test]
fn no_matches_is_safe_and_paste_cannot_inject_terminal_controls() {
    let mut p = Picker::new(
        vec![session("one", "Title", 1)],
        vec![],
        "",
        "no-match-123",
        false,
    );
    assert!(matches!(
        p.handle(&key(KeyCode::Enter, KeyModifiers::NONE), 24),
        Action::None
    ));
    p.handle(&key(KeyCode::Char('u'), KeyModifiers::CONTROL), 24);
    assert_eq!(p.found, [0]);
    p.handle(&Event::Paste("\x1b[31m日本語\ncallback".into()), 24);
    assert!(!p.query.contains('\x1b'));
    assert!(!p.query.contains('\n'));
}

#[test]
fn escape_clears_the_query_first_and_closes_on_the_second_press() {
    let mut p = Picker::new(vec![session("one", "Title", 1)], vec![], "", "title", false);
    assert!(matches!(
        p.handle(&key(KeyCode::Esc, KeyModifiers::NONE), 24),
        Action::None
    ));
    assert!(p.query.is_empty());
    assert_eq!(p.found, [0]);
    assert!(matches!(
        p.handle(&key(KeyCode::Esc, KeyModifiers::NONE), 24),
        Action::Cancel
    ));
}

#[test]
fn date_group_headers_are_rows_that_navigation_skips() {
    let now = crate::platform::time::parse_utc("2026-03-10T12:00:00").unwrap();
    let mut today = session("today", "Today", 1);
    today.updated = "2026-03-10T11:00:00".into();
    let mut old = session("old", "Old", 1);
    old.updated = "2025-01-01T00:00:00".into();
    let mut p = Picker::new(vec![today, old], vec![], "", "", false);
    assert_eq!(
        p.units(now),
        [
            Unit::Header("Today"),
            Unit::Item(0),
            Unit::Header("Older"),
            Unit::Item(1)
        ]
    );
    p.handle(&key(KeyCode::Down, KeyModifiers::NONE), 24);
    assert_eq!(p.selected_id(), Some("old"));
    let rendered = text_of(&p.rows(80, 24, &Theme::dark()));
    assert!(rendered.contains("Today"));
    assert!(rendered.contains("Older"));
    assert_eq!(day_group("2026-03-09T23:00:00", now), "Yesterday");
    assert_eq!(day_group("2026-03-05T23:00:00", now), "This week");
}

#[test]
fn header_reports_loaded_of_total_and_ctrl_a_loads_only_when_more_exist() {
    let theme = Theme::dark();
    let mut p = Picker::new(
        vec![session("a", "A", 1), session("b", "B", 1)],
        vec![],
        "",
        "",
        false,
    )
    .scope(false, 5);
    assert!(text_of(&p.rows(100, 24, &theme)).contains("showing 2 of 5"));
    assert!(matches!(
        p.handle(&key(KeyCode::Char('a'), KeyModifiers::CONTROL), 24),
        Action::LoadAll
    ));
    let mut full = Picker::new(vec![session("a", "A", 1)], vec![], "", "", false).scope(false, 1);
    assert!(matches!(
        full.handle(&key(KeyCode::Char('a'), KeyModifiers::CONTROL), 24),
        Action::None
    ));
}

#[test]
fn rename_edits_a_draft_in_the_search_line_and_enter_returns_it() {
    let mut p = Picker::new(
        vec![session("one", "Old", 1), session("two", "Other", 1)],
        vec![],
        "",
        "",
        false,
    );
    p.handle(&key(KeyCode::Char('r'), KeyModifiers::CONTROL), 24);
    p.handle(&key(KeyCode::Char('u'), KeyModifiers::CONTROL), 24);
    for c in "New name".chars() {
        p.handle(&key(KeyCode::Char(c), KeyModifiers::NONE), 24);
    }
    match p.handle(&key(KeyCode::Enter, KeyModifiers::NONE), 24) {
        Action::Rename(index, title) => {
            assert_eq!(p.sessions[index].id, "one");
            assert_eq!(title, "New name");
        }
        _ => panic!("expected a rename"),
    }
}

#[test]
fn wide_layout_previews_the_selected_session_once_loaded() {
    let theme = Theme::dark();
    let mut p = Picker::new(vec![session("one", "Preview me", 1)], vec![], "", "", false);
    assert_eq!(
        p.wanted_preview(110, 38).map(|(id, _)| id).as_deref(),
        Some("one")
    );
    assert!(p.wanted_preview(80, 38).is_none());
    p.set_preview("one".into(), vec![("user".into(), "first question".into())]);
    assert!(p.wanted_preview(110, 38).is_none());
    let rendered = text_of(&p.rows(110, 38, &theme));
    assert!(rendered.contains("You  first question"));
}

#[test]
fn layout_fits_small_and_wide_terminals_without_losing_selection() {
    let theme = Theme::dark();
    let mut p = Picker::new(
        (0..30)
            .map(|i| {
                session(
                    &i.to_string(),
                    "A long Unicode title 日本語 about retrying callbacks",
                    1,
                )
            })
            .collect(),
        vec!["1".into()],
        "2",
        "",
        false,
    );
    for (width, height) in [(110, 38), (80, 24), (44, 18), (30, 12), (12, 5), (8, 3)] {
        p.handle(&key(KeyCode::End, KeyModifiers::NONE), height);
        let rows = p.rows(width, height, &theme);
        assert!(
            rows.len() <= height,
            "{width}x{height}: {} rows",
            rows.len()
        );
        for row in rows {
            let value: String = row.spans.iter().map(|s| s.content.as_ref()).collect();
            assert!(text::width(&value) <= width, "{width}x{height}: {value:?}");
        }
        assert!(matches!(
            p.handle(&key(KeyCode::Enter, KeyModifiers::NONE), height),
            Action::Resume(29)
        ));
    }
}

#[test]
fn sessions_another_process_holds_or_the_current_one_refuse_unsafe_actions_with_a_reason() {
    let mut p = Picker::new(
        vec![session("one", "Busy", 1), session("cur", "Here", 1)],
        vec![],
        "cur",
        "",
        false,
    )
    .with_open_elsewhere(HashSet::from(["one".to_string()]));
    assert!(matches!(
        p.handle(&key(KeyCode::Enter, KeyModifiers::NONE), 24),
        Action::None
    ));
    assert!(
        p.notice
            .as_deref()
            .unwrap_or("")
            .contains("another Dial process. Close it there, Ctrl+F")
    );
    assert!(matches!(
        p.handle(&key(KeyCode::Char('f'), KeyModifiers::CONTROL), 24),
        Action::Fork(0)
    ));
    assert!(matches!(
        p.handle(&key(KeyCode::Char('d'), KeyModifiers::CONTROL), 24),
        Action::None
    ));
    assert!(matches!(
        p.handle(&key(KeyCode::Char('r'), KeyModifiers::CONTROL), 24),
        Action::None
    ));
    assert!(p.rename.is_none());
    p.handle(&key(KeyCode::Down, KeyModifiers::NONE), 24);
    assert_eq!(p.selected_id(), Some("cur"));
    assert!(matches!(
        p.handle(&key(KeyCode::Char('d'), KeyModifiers::CONTROL), 24),
        Action::None
    ));
    assert!(p.notice.as_deref().unwrap_or("").contains("/delete"));
    assert!(matches!(
        p.handle(&key(KeyCode::Char('f'), KeyModifiers::CONTROL), 24),
        Action::Fork(1)
    ));
}

#[test]
fn delete_is_offered_only_for_a_session_that_can_be_removed() {
    let mut p = Picker::new(vec![session("one", "Old", 1)], vec![], "other", "", false);
    assert!(matches!(
        p.handle(&key(KeyCode::Char('d'), KeyModifiers::CONTROL), 24),
        Action::Delete(0)
    ));
}

#[test]
fn actions_with_nothing_selected_say_so_instead_of_doing_nothing() {
    let mut p = Picker::new(
        vec![session("one", "Title", 1)],
        vec![],
        "",
        "zzz-none",
        false,
    );
    assert!(matches!(
        p.handle(&key(KeyCode::Enter, KeyModifiers::NONE), 24),
        Action::None
    ));
    assert!(
        p.notice
            .as_deref()
            .unwrap_or("")
            .contains("Nothing selected")
    );
}

#[test]
fn query_edits_keep_the_highlighted_session_while_it_still_matches() {
    let mut p = Picker::new(
        vec![session("a", "Alpha", 1), session("b", "Beta", 1)],
        vec![],
        "",
        "",
        false,
    );
    p.handle(&key(KeyCode::Down, KeyModifiers::NONE), 24);
    assert_eq!(p.selected_id(), Some("b"));
    for c in "be".chars() {
        p.handle(&key(KeyCode::Char(c), KeyModifiers::NONE), 24);
    }
    assert_eq!(p.found, [1]);
    assert_eq!(p.selected_id(), Some("b"));
    p.handle(&key(KeyCode::Esc, KeyModifiers::NONE), 24);
    assert_eq!(p.found.len(), 2);
    assert_eq!(p.selected_id(), Some("b"));
}

#[test]
fn empty_project_points_to_all_projects_and_search_shows_a_hint() {
    let theme = Theme::dark();
    let empty = Picker::new(vec![], vec![], "", "", false).scope(false, 0);
    let rendered = text_of(&empty.rows(80, 24, &theme));
    assert!(
        rendered.contains("Ctrl+G lists sessions from every project"),
        "{rendered}"
    );
    // With the count of sessions elsewhere, the way forward carries it; with none anywhere,
    // it says how to start one instead of pointing at an empty list.
    let elsewhere = Picker::new(vec![], vec![], "", "", false)
        .scope(false, 0)
        .with_elsewhere(3);
    let rendered = text_of(&elsewhere.rows(80, 24, &theme));
    assert!(
        rendered.contains("Ctrl+G sessions from all projects (3)"),
        "{rendered}"
    );
    let nowhere = Picker::new(vec![], vec![], "", "", false)
        .scope(false, 0)
        .with_elsewhere(0);
    let rendered = text_of(&nowhere.rows(80, 24, &theme));
    assert!(rendered.contains("type below to start one"), "{rendered}");
    assert!(!rendered.contains("Ctrl+G sessions"), "{rendered}");
    let narrow = text_of(&empty.rows(38, 16, &theme));
    assert!(narrow.contains("Ctrl+G all projects"), "{narrow}");
    assert!(!narrow.contains("Enter resume"), "{narrow}");
    let p = Picker::new(vec![session("one", "Busy", 1)], vec![], "", "", false)
        .with_open_elsewhere(HashSet::from(["one".to_string()]));
    let rendered = text_of(&p.rows(80, 24, &theme));
    assert!(rendered.contains("type to filter"), "{rendered}");
    assert!(
        rendered.contains("Open in another Dial process: close it there, or Ctrl+F"),
        "{rendered}"
    );
}

#[test]
fn empty_catalogue_offers_the_way_forward_instead_of_a_search_prompt() {
    let theme = Theme::dark();
    let ascii = Theme::dark().with_glyphs(crate::ui::theme::Glyphs::Ascii);
    let empty = Picker::new(vec![], vec![], "", "", false).scope(false, 0);
    for (cols, height, theme) in [(120, 40, &theme), (60, 20, &theme), (38, 16, &ascii)] {
        let rows = empty.rows(cols, height, theme);
        let shown = text_of(&rows);
        assert!(!shown.contains("Search"), "{cols}x{height}: {shown}");
        assert!(!shown.contains("0 found"), "{cols}x{height}: {shown}");
        // The whole message survives narrow widths by wrapping, never an ellipsis.
        let flat = shown.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("every project."), "{cols}x{height}: {shown}");
        assert!(
            !shown.contains('…') && !shown.contains("..."),
            "{cols}x{height}: {shown}"
        );
        assert!(rows.iter().all(|row| text::line_width(row) <= cols));
    }
    // A typed query with no hits still keeps the search line so it can be edited.
    let mut p = Picker::new(vec![session("one", "Title", 1)], vec![], "", "zzz", false);
    assert!(text_of(&p.rows(80, 24, &theme)).contains("Search"));
    p.handle(&key(KeyCode::Char('u'), KeyModifiers::CONTROL), 24);
    assert!(text_of(&p.rows(80, 24, &theme)).contains("1 session"));
}

#[test]
fn footer_hints_fit_whole_and_only_offer_actions_the_selection_allows() {
    let theme = Theme::dark();
    let mut p = Picker::new(
        vec![session("cur", "Here", 1), session("busy", "Busy", 1)],
        vec![],
        "cur",
        "",
        false,
    )
    .with_open_elsewhere(HashSet::from(["busy".to_string()]));
    let actions = |p: &Picker| {
        text_of(&p.rows(80, 24, &theme))
            .lines()
            .find(|row| row.contains("Ctrl+B"))
            .unwrap_or_default()
            .to_owned()
    };
    // The current session cannot be deleted here, so Ctrl+D is not advertised.
    let shown = actions(&p);
    assert!(shown.contains("Ctrl+R rename"), "{shown}");
    assert!(!shown.contains("Ctrl+D"), "{shown}");
    p.handle(&key(KeyCode::Down, KeyModifiers::NONE), 24);
    let shown = actions(&p);
    assert!(
        !shown.contains("Ctrl+R") && !shown.contains("Ctrl+D"),
        "{shown}"
    );
    // Hints never end in a cut-off word: each one is dropped whole when it does not fit.
    for cols in [38, 44, 60, 80, 100, 120] {
        for row in p.rows(cols, 24, &theme) {
            let value: String = row.spans.iter().map(|s| s.content.as_ref()).collect();
            if value.contains("Esc") || value.contains("Ctrl+B") {
                assert!(!value.contains('…'), "{cols}: {value:?}");
            }
        }
    }
}

#[test]
fn list_keys_follow_the_keymap_so_ctrl_p_and_ctrl_n_move_instead_of_pinning() {
    let mut p = Picker::new(
        vec![session("a", "A", 1), session("b", "B", 1)],
        vec![],
        "",
        "",
        false,
    );
    assert!(matches!(
        p.handle(&key(KeyCode::Char('n'), KeyModifiers::CONTROL), 24),
        Action::None
    ));
    assert_eq!(p.selected_id(), Some("b"));
    assert!(matches!(
        p.handle(&key(KeyCode::Char('p'), KeyModifiers::CONTROL), 24),
        Action::None
    ));
    assert_eq!(p.selected_id(), Some("a"));
    // A rebound SelectDown moves the list too.
    let mut keys = crate::ui::keys::Keymap::defaults();
    keys.rebind(crate::ui::keys::Action::SelectDown, &["Alt+J"])
        .unwrap();
    let mut p = p.with_keys(&keys);
    p.handle(&key(KeyCode::Char('j'), KeyModifiers::ALT), 24);
    assert_eq!(p.selected_id(), Some("b"));
}

#[test]
fn tree_mode_is_titled_session_forks_and_long_lists_show_a_scroll_thumb() {
    let theme = Theme::dark();
    let sessions: Vec<_> = (0..30)
        .map(|i| session(&format!("s{i:02}"), &format!("Session {i}"), 1))
        .collect();
    let p = Picker::new(sessions.clone(), vec![], "", "", true);
    let shown = text_of(&p.rows(80, 24, &theme));
    assert!(shown.contains("Session forks"), "{shown}");
    assert!(!shown.contains("Session tree"), "{shown}");
    let p = Picker::new(sessions, vec![], "", "", false);
    let shown = text_of(&p.rows(80, 24, &theme));
    assert!(
        shown.contains(theme.sym(crate::ui::theme::Sym::ScrollThumb)),
        "{shown}"
    );
}

#[test]
fn help_fits_compact_terminals_and_every_shortcut_is_reachable() {
    for (cols, height) in [(40, 10), (80, 12)] {
        let mut picker = Picker::new(vec![session("one", "Old", 1)], vec![], "", "Old", false);
        let theme = Theme::dark();
        picker.handle(&key(KeyCode::F(1), KeyModifiers::NONE), height);
        let first = picker.rows(cols, height, &theme);
        assert!(
            first.len() <= height,
            "{cols}x{height}: {} rows",
            first.len()
        );
        let mut seen = text_of(&first);
        for _ in 0..100 {
            picker.handle(&key(KeyCode::Down, KeyModifiers::NONE), height);
            let rows = picker.rows(cols, height, &theme);
            assert!(rows.len() <= height);
            seen.push_str(&text_of(&rows));
        }
        for shortcut in [
            "Enter", "Ctrl+B", "Ctrl+R", "Ctrl+F", "Ctrl+D", "Ctrl+G", "Ctrl+A", "Ctrl+T", "Ctrl+U",
        ] {
            assert!(
                seen.contains(shortcut),
                "{cols}x{height}: missing {shortcut}"
            );
        }
        picker.handle(&key(KeyCode::Home, KeyModifiers::NONE), height);
        assert_eq!(text_of(&picker.rows(cols, height, &theme)), text_of(&first));
        picker.handle(&key(KeyCode::Esc, KeyModifiers::NONE), height);
        assert_eq!(picker.query(), "Old");
        assert_eq!(picker.selected_id(), Some("one"));
    }
}

#[test]
fn wide_details_leave_turns_to_the_pane_and_enter_on_the_current_session_returns() {
    let picker = Picker::new(
        vec![session("one", "Work", 1), session("two", "Other", 1)],
        vec![],
        "one",
        "",
        false,
    );
    let wide = text_of(&picker.rows(160, 40, &Theme::dark()));
    assert!(!wide.contains("You  Fix callback"), "{wide}");
    assert!(wide.contains("Enter return to it"), "{wide}");
    let narrow = text_of(&picker.rows(70, 40, &Theme::dark()));
    assert!(narrow.contains("You  Fix callback"), "{narrow}");

    let elsewhere =
        Picker::new(vec![session("two", "Other", 1)], vec![], "one", "", false).scope(true, 1);
    let shown = text_of(&elsewhere.rows(70, 40, &Theme::dark()));
    assert!(shown.contains("Resume · all projects"), "{shown}");
    assert!(shown.contains("Enter resume"), "{shown}");
}
