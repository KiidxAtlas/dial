use super::super::{Composer, ComposerCtx, Keymap, Theme};
use super::text;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[test]
fn search_reveals_buried_matches_and_tracks_the_query_cursor() {
    let ctx = ComposerCtx {
        theme: &Theme::dark(),
        keys: &Keymap::defaults(),
        ui: &Default::default(),
        status: &Default::default(),
    };
    let entry = format!("{}\nFix Me {}", "日本語".repeat(20), "later ".repeat(20));
    let mut c = Composer::new(vec![entry.clone(), "fix me too".into()], 10);
    let search = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL);
    c.handle_key(search, &ctx);
    c.handle_paste("fix me");
    c.handle_key(search, &ctx);
    let view = c.view(30, &ctx);
    let rows = view
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    assert!(rows[1].contains("Fix Me"), "{rows:?}");
    assert!(rows[view.cursor.0 as usize].ends_with("2/2"), "{rows:?}");
    c.handle_key(KeyEvent::from(KeyCode::Enter), &ctx);
    assert_eq!(c.draft(), entry);

    c.handle_key(search, &ctx);
    c.handle_paste("a very long query ending in 日本");
    for (suffix, offset) in [("日本", 0), ("日", 2)] {
        let view = c.view(20, &ctx);
        let prompt = view.rows[view.cursor.0 as usize].to_string();
        assert!(prompt.ends_with("日本"), "{prompt:?}");
        assert_eq!(view.cursor.1 as usize + offset, text::width(&prompt));
        assert!(text::clip(&prompt, view.cursor.1 as usize).ends_with(suffix));
        c.handle_key(KeyEvent::from(KeyCode::Left), &ctx);
    }
    c.handle_key(KeyEvent::from(KeyCode::Esc), &ctx);
    assert_eq!(c.draft(), entry);
}
