use super::*;
use crate::config::settings_store::Scope;
use crate::ui::overlay::settings::testkit::*;
use crate::ui::overlay::{DrawCtx, OverlayEvent};
use crate::ui::theme::{Glyphs, Theme};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use toml::Table;

fn overlay(path: &str, scope: Scope) -> SettingsOverlay {
    let mut overlay = SettingsOverlay::new(
        Table::new(),
        Table::new(),
        Table::new(),
        scope,
        vec!["dark".into(), "light".into(), "mono".into()],
    );
    assert!(overlay.focus_path(path));
    overlay
}

#[test]
fn appearance_choices_preview_without_mutation_and_save_only_on_enter() {
    let rig = Rig::new();
    for scope in [Scope::Global, Scope::Project] {
        for path in [
            "ui.motion",
            "ui.show_tools",
            "ui.status",
            "ui.status_separator",
            "ui.theme",
            "ui.pinned_workers",
            "ui.worker_live_preview",
            "ui.session_rail",
            "ui.show_thinking",
        ] {
            let mut o = overlay(path, scope);
            let before = o.current_path(path);
            let original = (o.effective.clone(), o.global.clone(), o.project.clone());
            assert!(matches!(
                o.handle(&key(KeyCode::Enter), &rig.keys),
                OverlayEvent::None
            ));
            let event = o.handle(&key(KeyCode::Down), &rig.keys);
            assert!(matches!(
                event,
                OverlayEvent::None | OverlayEvent::PreviewTheme(Some(_))
            ));
            let (def, draft) = o.appearance_draft().unwrap();
            assert_eq!(def.path, path);
            assert_ne!(draft, before, "{path}");
            let preview: Value = Value::try_from(o.preview_config()).unwrap();
            assert_eq!(
                crate::config::schema::get(
                    preview.as_table().unwrap(),
                    path.strip_prefix("ui.").unwrap()
                ),
                Some(&draft)
            );
            assert_eq!(
                (&o.effective, &o.global, &o.project),
                (&original.0, &original.1, &original.2)
            );
            assert!(o.pending.is_empty());
            let event = o.handle(&key(KeyCode::Esc), &rig.keys);
            assert!(matches!(
                event,
                OverlayEvent::None | OverlayEvent::PreviewTheme(None)
            ));
            assert!(o.appearance_draft().is_none());
            assert_eq!(o.current_path(path), before);
            assert_eq!(
                (&o.effective, &o.global, &o.project),
                (&original.0, &original.1, &original.2)
            );
            o.handle(&key(KeyCode::Enter), &rig.keys);
            o.handle(&key(KeyCode::Down), &rig.keys);
            let OverlayEvent::Set {
                path: saved,
                value,
                scope: destination,
            } = o.handle(&key(KeyCode::Enter), &rig.keys)
            else {
                panic!("explicit confirmation must save {path}")
            };
            assert_eq!((saved.as_str(), value, destination), (path, draft, scope));
            assert_eq!(
                (&o.effective, &o.global, &o.project),
                (&original.0, &original.1, &original.2)
            );
        }
    }
}

#[test]
fn preview_footer_names_only_available_actions() {
    let rig = Rig::new();
    let mut o = overlay("ui.motion", Scope::Global);
    o.handle(&key(KeyCode::Enter), &rig.keys);
    o.handle(
        &Event::Key(KeyEvent::new(KeyCode::F(4), KeyModifiers::SHIFT)),
        &rig.keys,
    );
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &|_, _| Line::default(),
    };
    for (height, overflow) in [(30, false), (8, true)] {
        let rows = o.compose(100, height, &ctx);
        let footer = rows.last().unwrap().to_string();
        assert!(
            footer.contains("Enter save") && footer.contains("Esc discard"),
            "{footer}"
        );
        assert!(
            !footer.contains("Up/Down preview") && !footer.contains("Type filter"),
            "{footer}"
        );
        assert_eq!(footer.contains("scroll"), overflow, "{footer}");
    }
}

#[test]
fn appearance_outcomes_render_together_at_wide_narrow_and_ascii_sizes() {
    for theme in [Theme::dark(), Theme::mono().with_glyphs(Glyphs::Ascii)] {
        let rig = Rig::with_theme(theme);
        for width in [60, 120] {
            let mut o = overlay("ui.show_tools", Scope::Global);
            o.handle(&key(KeyCode::Enter), &rig.keys);
            o.handle(&key(KeyCode::Down), &rig.keys);
            o.handle(
                &Event::Key(KeyEvent::new(KeyCode::F(4), KeyModifiers::SHIFT)),
                &rig.keys,
            );
            let preview = |_: &crate::llm::model_config::UiConfig, _: u16| {
                ratatui::text::Line::from("STATUS SAMPLE")
            };
            let ctx = DrawCtx {
                theme: &rig.theme,
                keys: &rig.keys,
                status: &rig.status,
                preview_status: &preview,
            };
            let first = render(width, 32, |f| o.draw(f, &ctx));
            let second = render(width, 32, |f| o.draw(f, &ctx));
            assert_eq!(first, second);
            let shown = screen(&first);
            for label in [
                "Preview status line: STATUS SAMPLE",
                "Preview theme:",
                "(unsaved)",
                "Preview tools: hidden",
                "Preview motion:",
                "Preview transcript:",
                "Preview worker cards:",
                "Preview session rail:",
                "Enter save",
                "Esc discard",
            ] {
                assert!(
                    shown.contains(label),
                    "missing {label} at {width}:\n{shown}"
                );
            }
        }
    }
}

#[test]
fn small_terminal_toggle_preserves_draft_and_exposes_all_preview_rows() {
    for theme in [Theme::dark(), Theme::mono().with_glyphs(Glyphs::Ascii)] {
        let rig = Rig::with_theme(theme);
        for path in ["ui.show_tools", "ui.pinned_workers", "ui.tool_output_lines"] {
            let mut o = overlay(path, Scope::Project);
            o.handle(&key(KeyCode::Enter), &rig.keys);
            o.handle(&key(KeyCode::Down), &rig.keys);
            let draft = o.appearance_draft().unwrap().1;
            let original = (o.effective.clone(), o.global.clone(), o.project.clone());
            let preview = |_: &crate::llm::model_config::UiConfig, _: u16| {
                ratatui::text::Line::from("STATUS")
            };
            let ctx = DrawCtx {
                theme: &rig.theme,
                keys: &rig.keys,
                status: &rig.status,
                preview_status: &preview,
            };
            let controls = screen(&render(40, 12, |f| o.draw(f, &ctx)));
            // The footer keeps saving over previewing when both do not fit; the key still works.
            let wider = screen(&render(48, 12, |f| o.draw(f, &ctx)));
            assert!(wider.contains("Shift+F4 preview"), "{wider}");
            assert!(
                !controls.contains("Preview tools:"),
                "small controls retain room for editing"
            );
            o.handle(
                &Event::Key(KeyEvent::new(KeyCode::F(4), KeyModifiers::SHIFT)),
                &rig.keys,
            );
            let first = screen(&render(40, 12, |f| o.draw(f, &ctx)));
            assert!(
                first.contains("Shift+F4 controls") && first.contains("Preview status line:"),
                "{first}"
            );
            o.handle(&key(KeyCode::End), &rig.keys);
            let last = screen(&render(40, 12, |f| o.draw(f, &ctx)));
            assert!(
                last.contains("Preview session rail:") && last.contains("Side pane:"),
                "{last}"
            );
            o.handle(
                &Event::Key(KeyEvent::new(KeyCode::F(4), KeyModifiers::SHIFT)),
                &rig.keys,
            );
            assert_eq!(o.appearance_draft().unwrap().1, draft);
            assert!(o.pending.is_empty());
            assert_eq!(
                (&o.effective, &o.global, &o.project),
                (&original.0, &original.1, &original.2)
            );
            o.handle(
                &Event::Key(KeyEvent::new(KeyCode::F(4), KeyModifiers::SHIFT)),
                &rig.keys,
            );
            o.handle(&key(KeyCode::Esc), &rig.keys);
            assert!(o.appearance_draft().is_none());
            assert!(o.pending.is_empty());
            assert_eq!(
                (&o.effective, &o.global, &o.project),
                (&original.0, &original.1, &original.2)
            );
        }
    }
}

/// Plain function keys are global shortcuts and Shift with one belongs to the open panel, whatever
/// the user has rebound.
#[test]
fn preview_key_never_gives_the_global_providers_key_a_second_meaning() {
    let plain = Event::Key(KeyEvent::new(KeyCode::F(4), KeyModifiers::NONE));
    let shifted = Event::Key(KeyEvent::new(KeyCode::F(4), KeyModifiers::SHIFT));
    let mut rig = Rig::new();
    let mut o = overlay("ui.show_tools", Scope::Project);
    for rebound in [false, true] {
        if rebound {
            rig.keys
                .rebind(crate::ui::keys::Action::ProviderSetup, &["Alt+P"])
                .unwrap();
        }
        o.handle(&plain, &rig.keys);
        assert!(!o.appearance_preview, "plain F4 never previews");
        o.handle(&shifted, &rig.keys);
        assert!(o.appearance_preview, "Shift+F4 previews");
        o.handle(&shifted, &rig.keys);
    }
}

fn preview_screen(o: &mut SettingsOverlay, rig: &Rig) -> String {
    let preview =
        |_: &crate::llm::model_config::UiConfig, _: u16| ratatui::text::Line::from("STATUS");
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &preview,
    };
    // The page-key hint is relevant only when there is another page to read.
    screen(&render(120, 8, |f| o.draw(f, &ctx)))
}

/// The preview scrolls by the keymap's rows and pages, so remapped keys work and the old keys do
/// not; its footer names the page keys it answers to. Esc stays a fixed way out, and a remapped
/// cancel closes it too.
#[test]
fn appearance_preview_scrolls_by_keymap_rows_and_pages_and_names_its_keys() {
    let mut rig = Rig::new();
    rig.keys
        .rebind(crate::ui::keys::Action::SelectPageDown, &["Ctrl+G"])
        .unwrap();
    let mut o = overlay("ui.show_tools", Scope::Project);
    o.handle(&key(KeyCode::Enter), &rig.keys);
    o.handle(&key(KeyCode::Down), &rig.keys);
    o.handle(
        &Event::Key(KeyEvent::new(KeyCode::F(4), KeyModifiers::SHIFT)),
        &rig.keys,
    );
    assert!(o.appearance_preview);
    let shown = preview_screen(&mut o, &rig);
    assert!(shown.contains("Ctrl+G"), "{shown}");
    assert!(!shown.contains("PgUp/PgDn"), "{shown}");
    o.handle(&ctrl('n'), &rig.keys);
    assert_eq!(o.appearance_scroll, 1, "Ctrl+N is the default Down");
    o.handle(&key(KeyCode::PageDown), &rig.keys);
    assert_eq!(o.appearance_scroll, 1, "the old page key is unbound");
    o.handle(&ctrl('g'), &rig.keys);
    assert_eq!(
        o.appearance_scroll,
        1 + o.page,
        "the bound page key moves a page"
    );
    o.handle(&key(KeyCode::Home), &rig.keys);
    assert_eq!(o.appearance_scroll, 0);
    o.handle(&key(KeyCode::Esc), &rig.keys);
    assert!(!o.appearance_preview, "Esc still leaves the preview");

    let mut cancel = Rig::new();
    cancel
        .keys
        .rebind(crate::ui::keys::Action::SelectCancel, &["Ctrl+K"])
        .unwrap();
    let mut o = overlay("ui.show_tools", Scope::Project);
    o.handle(&key(KeyCode::Enter), &cancel.keys);
    o.handle(&key(KeyCode::Down), &cancel.keys);
    o.handle(
        &Event::Key(KeyEvent::new(KeyCode::F(4), KeyModifiers::SHIFT)),
        &cancel.keys,
    );
    o.handle(&ctrl('k'), &cancel.keys);
    assert!(!o.appearance_preview, "the bound cancel leaves the preview");
}
