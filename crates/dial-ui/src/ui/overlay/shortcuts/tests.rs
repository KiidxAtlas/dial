use super::super::settings::testkit::*;
use super::*;
use crate::ui::theme::{Glyphs, Theme};
use crossterm::event::{KeyEvent, KeyEventKind, KeyModifiers};

fn select(overlay: &mut ShortcutOverlay, action: Action) {
    overlay.search.set(action.id());
    overlay.cursor = 0;
}

fn draw(overlay: &mut ShortcutOverlay, rig: &Rig, w: u16, h: u16) -> ratatui::buffer::Buffer {
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &status_preview,
    };
    render(w, h, |frame| overlay.draw(frame, &ctx))
}

#[test]
fn searches_description_id_group_and_effective_key_including_s() {
    let keys = Keymap::defaults();
    let mut overlay = ShortcutOverlay::new();
    assert_eq!(overlay.rows(&keys), Action::ALL);
    overlay.handle(&ch('s'), &keys);
    assert_eq!(overlay.search.text, "s");
    assert!(overlay.rows(&keys).contains(&Action::Settings));
    for (query, action) in [
        ("prompt history", Action::HistorySearch),
        ("APP.SETTINGS", Action::Settings),
        ("Navigation", Action::SelectDown),
        ("Ctrl+,", Action::Settings),
    ] {
        overlay.search.set(query);
        assert!(overlay.rows(&keys).contains(&action), "{query}");
    }
    overlay.search.set("no-such-action");
    assert!(overlay.rows(&keys).is_empty());
    assert!(matches!(
        overlay.handle(&key(KeyCode::Enter), &keys),
        OverlayEvent::None
    ));
    assert!(matches!(
        overlay.handle(&key(KeyCode::Delete), &keys),
        OverlayEvent::None
    ));
    assert!(overlay.edit.is_none());
}

#[test]
fn edit_paste_save_and_settle_preserve_comma_chords() {
    let keys = Keymap::defaults();
    let mut overlay = ShortcutOverlay::new();
    select(&mut overlay, Action::Settings);
    overlay.handle(&key(KeyCode::Enter), &keys);
    assert_eq!(
        overlay.edit.as_ref().unwrap().1.text,
        Action::Settings.defaults().join(" ")
    );
    overlay.handle(&ctrl('u'), &keys);
    overlay.handle(&Event::Paste("Ctrl+,\nAlt+界\x1b[31m".into()), &keys);
    assert_eq!(overlay.edit.as_ref().unwrap().1.text, "Ctrl+, Alt+界");
    let OverlayEvent::Rebind { action, chords } = overlay.handle(&key(KeyCode::Enter), &keys)
    else {
        panic!("expected rebind")
    };
    assert_eq!(action, Action::Settings);
    assert_eq!(chords, ["Ctrl+,", "Alt+界"]);
    assert!(overlay.edit.is_some());
    overlay.settled(Err("Cannot save: read-only".into()));
    assert_eq!(overlay.edit.as_ref().unwrap().1.text, "Ctrl+, Alt+界");
    assert!(!overlay.message.as_ref().unwrap().1);
    let rig = Rig::new();
    assert!(screen(&draw(&mut overlay, &rig, 90, 16)).contains("Cannot save: read-only"));
    overlay.settled(Ok("Saved global shortcuts".into()));
    assert!(overlay.edit.is_none());
    assert_eq!(
        overlay.message,
        Some(("Saved global shortcuts".into(), true))
    );
    assert_eq!(keys.chords(Action::Settings).len(), 2);
}

#[test]
fn layered_cancel_disable_and_restore_defaults() {
    let mut keys = Keymap::defaults();
    keys.rebind(Action::Settings, &["F8"]).unwrap();
    let mut overlay = ShortcutOverlay::new();
    select(&mut overlay, Action::Settings);
    overlay.handle(&key(KeyCode::Enter), &keys);
    assert_eq!(overlay.edit.as_ref().unwrap().1.text, "F8");
    overlay.handle(&ctrl('u'), &keys);
    assert!(
        matches!(overlay.handle(&key(KeyCode::Enter), &keys), OverlayEvent::Rebind { chords, .. } if chords.is_empty())
    );
    assert!(matches!(
        overlay.handle(&key(KeyCode::Esc), &keys),
        OverlayEvent::None
    ));
    assert!(overlay.edit.is_none());
    let OverlayEvent::Rebind { action, chords } = overlay.handle(&key(KeyCode::Delete), &keys)
    else {
        panic!("expected defaults")
    };
    assert_eq!(action, Action::Settings);
    assert_eq!(chords, Action::Settings.defaults());
    assert!(matches!(
        overlay.handle(&key(KeyCode::Esc), &keys),
        OverlayEvent::None
    ));
    assert!(overlay.search.text.is_empty());
    assert!(matches!(
        overlay.handle(&key(KeyCode::Esc), &keys),
        OverlayEvent::Close
    ));
}

#[test]
fn remapped_navigation_confirmation_cancel_and_release() {
    let mut keys = Keymap::defaults();
    for (action, chord) in [
        (Action::SelectDown, "F2"),
        (Action::SelectUp, "F3"),
        (Action::SelectConfirm, "F4"),
        (Action::SelectCancel, "F5"),
        (Action::SelectPageDown, "F6"),
        (Action::SelectPageUp, "F7"),
    ] {
        keys.rebind(action, &[chord]).unwrap();
    }
    let mut overlay = ShortcutOverlay::new();
    overlay.handle(&key(KeyCode::Down), &keys);
    assert_eq!(overlay.cursor, 0);
    overlay.handle(&key(KeyCode::F(2)), &keys);
    assert_eq!(overlay.cursor, 1);
    overlay.handle(&key(KeyCode::F(3)), &keys);
    assert_eq!(overlay.cursor, 0);
    overlay.handle(&key(KeyCode::F(6)), &keys);
    assert_eq!(overlay.cursor, overlay.page);
    overlay.handle(&key(KeyCode::F(7)), &keys);
    assert_eq!(overlay.cursor, 0);
    let release = Event::Key(KeyEvent::new_with_kind(
        KeyCode::F(2),
        KeyModifiers::NONE,
        KeyEventKind::Release,
    ));
    overlay.handle(&release, &keys);
    assert_eq!(overlay.cursor, 0);
    overlay.handle(&key(KeyCode::Enter), &keys);
    assert!(overlay.edit.is_none());
    overlay.handle(&key(KeyCode::F(4)), &keys);
    assert!(overlay.edit.is_some());
    assert!(matches!(
        overlay.handle(&key(KeyCode::F(4)), &keys),
        OverlayEvent::Rebind { .. }
    ));
    overlay.handle(&key(KeyCode::F(5)), &keys);
    assert!(overlay.edit.is_none());
    assert!(matches!(
        overlay.handle(&key(KeyCode::F(5)), &keys),
        OverlayEvent::Close
    ));
}

#[test]
fn short_edit_screens_keep_the_field_and_footer_even_after_failure() {
    let rig = Rig::new();
    let mut overlay = ShortcutOverlay::new();
    select(&mut overlay, Action::Settings);
    overlay.handle(&key(KeyCode::Enter), &rig.keys);
    for failed in [false, true] {
        if failed {
            overlay.settled(Err("Cannot save".into()));
        }
        for height in [5, 6, 8] {
            let shown = screen(&draw(&mut overlay, &rig, 80, height));
            assert!(
                shown.contains(&format!(
                    "Chords: {}",
                    Action::Settings.defaults().join(" ")
                )),
                "height {height}: {shown}"
            );
            assert!(
                shown.contains("Enter save globally"),
                "height {height}: {shown}"
            );
            assert!(shown.contains("Esc cancel"), "height {height}: {shown}");
            if failed && height > 5 {
                assert!(shown.contains("Cannot save"));
            }
        }
    }
}

#[test]
fn disabled_movement_has_no_empty_key_hint() {
    let mut rig = Rig::new();
    rig.keys.rebind(Action::SelectUp, &[]).unwrap();
    rig.keys.rebind(Action::SelectDown, &[]).unwrap();
    let shown = screen(&draw(&mut ShortcutOverlay::new(), &rig, 180, 16));
    assert!(!shown.contains(" move"));
    assert!(shown.contains("Enter edit"));
}

#[test]
fn theme_ascii_selection_scroll_disabled_and_unicode_bounds() {
    let theme = Theme::dark().with_glyphs(Glyphs::Ascii);
    let mut rig = Rig::with_theme(theme);
    rig.keys.rebind(Action::Submit, &[]).unwrap();
    let mut overlay = ShortcutOverlay::new();
    // The selected row is customized (disabled), so restoring its defaults is offered.
    let buffer = draw(&mut overlay, &rig, 100, 16);
    let shown = screen(&buffer);
    assert!(shown.is_ascii());
    for label in [
        "global only",
        "Disabled",
        "customized",
        "Defaults: Enter",
        "Delete restore defaults",
    ] {
        assert!(shown.contains(label), "{label}: {shown}");
    }
    assert_eq!(
        style_of(&buffer, "Send the message").unwrap().bg,
        rig.theme.bg(Tok::SelectedBg).bg
    );
    for _ in 0..Action::ALL.len() {
        overlay.handle(&key(KeyCode::Down), &rig.keys);
    }
    draw(&mut overlay, &rig, 70, 14);
    assert!(overlay.scroll > 0);
    assert!(overlay.cursor >= overlay.scroll && overlay.cursor < overlay.scroll + overlay.page);
    overlay.search.set("界e\u{301}👩‍💻");
    assert!(screen(&draw(&mut overlay, &rig, 100, 16)).contains("No matching shortcuts"));
    select(&mut overlay, Action::Settings);
    overlay.handle(&key(KeyCode::Enter), &rig.keys);
    overlay.handle(&Event::Paste("界e\u{301}👩‍💻".repeat(60)), &rig.keys);
    for editing in [true, false] {
        if !editing {
            overlay.edit = None;
        }
        for (w, h) in [(0, 0), (1, 1), (2, 2), (3, 3), (8, 5), (30, 10), (240, 40)] {
            let lines = overlay.compose(
                w,
                h,
                &DrawCtx {
                    theme: &rig.theme,
                    keys: &rig.keys,
                    status: &rig.status,
                    preview_status: &status_preview,
                },
            );
            assert!(lines.len() <= usize::from(h));
            assert!(
                lines
                    .iter()
                    .all(|line| text::line_width(line) <= usize::from(w))
            );
            draw(&mut overlay, &rig, w, h);
        }
    }
}

#[test]
fn delete_on_default_keys_explains_instead_of_saving_and_home_end_jump() {
    let rig = Rig::new();
    let mut overlay = ShortcutOverlay::new();
    select(&mut overlay, Action::Settings);
    assert!(matches!(
        overlay.handle(&key(KeyCode::Delete), &rig.keys),
        OverlayEvent::None
    ));
    let shown = screen(&draw(&mut overlay, &rig, 100, 16));
    assert!(shown.contains("Already using the default keys"), "{shown}");
    assert!(!shown.contains("Delete restore defaults"), "{shown}");
    let mut overlay = ShortcutOverlay::new();
    overlay.handle(&key(KeyCode::End), &rig.keys);
    assert_eq!(overlay.cursor, Action::ALL.len() - 1);
    overlay.handle(&key(KeyCode::Home), &rig.keys);
    assert_eq!(overlay.cursor, 0);
}

#[test]
fn clipped_descriptions_end_in_an_ellipsis() {
    let rig = Rig::new();
    let shown = screen(&draw(&mut ShortcutOverlay::new(), &rig, 60, 20));
    assert!(shown.contains('…'), "{shown}");
}

#[test]
fn delete_edits_the_search_mid_query_and_restores_only_at_its_end() {
    let mut keys = Keymap::defaults();
    keys.rebind(Action::Settings, &["F8"]).unwrap();
    let mut overlay = ShortcutOverlay::new();
    select(&mut overlay, Action::Settings);
    overlay.search.cursor = 0;
    assert!(matches!(
        overlay.handle(&key(KeyCode::Delete), &keys),
        OverlayEvent::None
    ));
    assert_eq!(overlay.search.text, &Action::Settings.id()[1..]);
    select(&mut overlay, Action::Settings);
    assert!(matches!(
        overlay.handle(&key(KeyCode::Delete), &keys),
        OverlayEvent::Rebind {
            action: Action::Settings,
            ..
        }
    ));
}

#[test]
fn tab_records_the_next_key_into_the_chord_field_and_esc_leaves_recording() {
    let keys = Keymap::defaults();
    let mut overlay = ShortcutOverlay::new();
    select(&mut overlay, Action::Settings);
    overlay.handle(&key(KeyCode::Enter), &keys);
    overlay.handle(&key(KeyCode::Tab), &keys);
    assert!(overlay.recording);
    let before = overlay.edit.as_ref().unwrap().1.text.clone();
    overlay.handle(
        &Event::Key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::SUPER)),
        &keys,
    );
    assert!(overlay.recording);
    assert_eq!(overlay.edit.as_ref().unwrap().1.text, before);
    overlay.handle(
        &Event::Key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL)),
        &keys,
    );
    assert!(!overlay.recording);
    assert_eq!(
        overlay.edit.as_ref().unwrap().1.text,
        format!("{before} Ctrl+K")
    );
    overlay.handle(&key(KeyCode::Tab), &keys);
    overlay.handle(&key(KeyCode::Esc), &keys);
    assert!(
        !overlay.recording && overlay.edit.is_some(),
        "Esc only stops recording"
    );
    let rig = Rig::new();
    let shown = screen(&draw(&mut overlay, &rig, 100, 16));
    assert!(shown.contains("config.toml [keys]"), "{shown}");
    assert!(!shown.contains("keybindings.toml"), "{shown}");
}

#[test]
fn typed_chords_show_conflicts_and_terminal_limits_before_saving() {
    let rig = Rig::new();
    let mut overlay = ShortcutOverlay::new();
    select(&mut overlay, Action::Settings);
    overlay.handle(&key(KeyCode::Enter), &rig.keys);
    let taken = rig.keys.chords(Action::HistorySearch)[0];
    for (typed, enhanced, conflict, limited) in [
        ("F23".to_owned(), false, false, false),
        (taken.display(), false, true, false),
        ("Ctrl+,".to_owned(), false, false, true),
        ("Ctrl+,".to_owned(), true, false, false),
        // An unfinished chord is not judged until it parses.
        ("Ctrl+".to_owned(), false, false, false),
    ] {
        overlay.keyboard_enhanced = Some(enhanced);
        overlay.edit.as_mut().unwrap().1.set(&typed);
        for width in [34, 110] {
            let shown = screen(&draw(&mut overlay, &rig, width, 20));
            let words = shown.split_whitespace().collect::<Vec<_>>().join(" ");
            let used = format!("is used by \"{}\"", Action::HistorySearch.describe());
            assert_eq!(words.contains(&used), conflict, "{typed}: {shown}");
            assert_eq!(
                words.contains("Edit that action first."),
                conflict,
                "{typed}: {shown}"
            );
            assert_eq!(
                words.contains("may not reach Dial in this terminal"),
                limited,
                "{typed}, enhanced {enhanced}: {shown}"
            );
        }
    }
    // The warning agrees with what saving does.
    let home = tempfile::tempdir().unwrap();
    let mut keys = Keymap::defaults();
    let error = keys
        .edit_and_save(home.path(), Action::Settings, &[&taken.display()])
        .unwrap_err();
    assert!(error.to_string().contains("Edit that action first"));
}

#[test]
fn narrow_shortcuts_keep_guidance_and_the_way_back() {
    let mut rig = Rig::new();
    rig.keys.rebind(Action::SelectCancel, &["F5"]).unwrap();
    let mut overlay = ShortcutOverlay::new();
    overlay.keyboard_enhanced = Some(false);
    select(&mut overlay, Action::Settings);
    overlay.handle(&key(KeyCode::Enter), &rig.keys);
    let shown = screen(&draw(&mut overlay, &rig, 34, 20));
    let words = shown.split_whitespace().collect::<Vec<_>>().join(" ");
    for label in [
        "empty disables",
        "config.toml [keys]",
        "cannot be disabled",
        "Enter save",
        "F1",
        "F5 cancel",
    ] {
        assert!(words.contains(label), "{label}: {shown}");
    }
    overlay.handle(&key(KeyCode::Tab), &rig.keys);
    overlay.handle(&key(KeyCode::F(1)), &rig.keys);
    let help = screen(&draw(&mut overlay, &rig, 34, 10));
    assert!(
        help.contains("Esc back") && help.contains("scroll"),
        "{help}"
    );
    overlay.handle(&key(KeyCode::Esc), &rig.keys);
    assert!(overlay.recording);
    overlay.handle(&key(KeyCode::Esc), &rig.keys);
    assert!(!overlay.recording);
    assert!(overlay.edit.is_some());
    overlay.handle(&key(KeyCode::Esc), &rig.keys);
    let shown = screen(&draw(&mut overlay, &rig, 34, 20));
    let words = shown.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        words.contains("may not reach Dial in this terminal"),
        "{shown}"
    );
    overlay.search.set("not-a-shortcut");
    let empty = screen(&draw(&mut overlay, &rig, 34, 10));
    assert!(empty.contains("all actions."), "{empty}");
}
