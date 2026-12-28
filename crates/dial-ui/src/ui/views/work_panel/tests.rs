use super::*;
use crate::ui::testkit::plain;
use serde_json::json;

fn plan() -> TodoList {
    let mut todo = TodoList::new();
    assert!(
        !todo
            .call(&json!({"op": "set", "tasks": [
                {"content": "Map the renderer"},
                {"content": "Draw the cards"},
                {"content": "Write the docs"},
            ]}))
            .is_error
    );
    todo.call(&json!({"op": "done", "finding": "Paint owns the live region", "evidence": ["src/paint.rs:195"]}));
    todo
}

fn facts() -> Facts<'static> {
    Facts {
        approval: "ask",
        approval_meaning: "asks first (fixture)",
        sandbox: "workspace",
        tab_key: "Ctrl+F",
        cycle_key: "Shift+Tab",
    }
}

fn render_todo(todo: &TodoList, tab: Tab, width: usize, max_rows: usize) -> Rows {
    rows(
        todo,
        &facts(),
        tab,
        width,
        max_rows,
        &Theme::builtin("dial-dark").unwrap(),
        None,
    )
}

fn render(tab: Tab, width: usize, max_rows: usize) -> Rows {
    render_todo(&plan(), tab, width, max_rows)
}

#[test]
fn narrow_short_or_finished_plans_yield_to_the_summary() {
    let theme = Theme::dark();
    assert!(render(Tab::Plan, COLLAPSED_MIN_WIDTH - 1, 20).is_empty());
    assert!(render(Tab::Plan, 120, MIN_ROWS - 1).is_empty());
    assert!(rows(&TodoList::new(), &facts(), Tab::Plan, 120, 20, &theme, None).is_empty());
}

#[test]
fn one_compact_card_lists_steps_under_its_progress_at_capped_width() {
    for width in [MIN_WIDTH, 120, 200] {
        let view = render(Tab::Plan, width, 12);
        assert!(view.len() >= MIN_ROWS && view.len() <= 12);
        assert_eq!(text::line_width(&view[0]), width.min(MAX_WIDTH));
        assert!(
            view.iter()
                .all(|r| text::line_width(r) <= width.min(MAX_WIDTH))
        );
        let text = plain(&view);
        assert!(text[0].starts_with("Plan  ▰▰▰▱▱▱▱▱ 1/3 done"), "{text:?}");
        assert!(text[0].ends_with("Ctrl+F mode"), "{text:?}");
        assert!(text[1..].iter().all(|r| r.starts_with('│')), "{text:?}");
        let joined = text.join("\n");
        for needle in ["✓ Map the renderer", "Draw the cards", "○ Write the docs"] {
            assert!(joined.contains(needle), "{needle:?} in {joined}");
        }
    }
}

#[test]
fn the_card_is_content_sized_and_never_taller_than_allowed() {
    for width in [MIN_WIDTH, 120, 200] {
        // The title and three steps, at any width.
        assert_eq!(render(Tab::Plan, width, 20).len(), 4, "{width}");
        for tab in Tab::ALL {
            assert!(render(tab, width, 20).len() <= 8, "{tab:?} at {width}");
        }
    }
    assert_eq!(render(Tab::Plan, 120, MIN_ROWS).len(), MIN_ROWS);
}

#[test]
fn a_single_pending_step_renders_under_the_title_without_filler() {
    let mut todo = TodoList::new();
    todo.call(&json!({"op": "set", "tasks": [{"content": "Write the docs"}]}));
    let view = render_todo(&todo, Tab::Plan, 120, 6);
    let text = plain(&view);
    assert_eq!(view.len(), 2, "{text:?}");
    let joined = text.join("\n");
    assert!(joined.contains("Write the docs"), "{joined}");
    assert!(!joined.contains("no reason"), "{joined}");
}

#[test]
fn a_finished_plan_header_reports_all_steps_done() {
    let mut todo = plan();
    todo.call(&json!({"op": "done"}));
    todo.call(&json!({"op": "done"}));
    assert_eq!(
        Line::from(plan_title(&todo, &Theme::builtin("dial-dark").unwrap())).to_string(),
        "Plan  ▰▰▰▰▰▰▰▰ 3/3 done"
    );
}

#[test]
fn tabs_show_the_focused_step_and_approval_mode() {
    let plan = plain(&render(Tab::Plan, 120, 12)).join("\n");
    assert!(plan.contains("Draw the cards"), "{plan}");

    let mode = plain(&render(Tab::Mode, 120, 12)).join("\n");
    assert!(
        mode.contains("● Ask first")
            && mode.contains("asks first (fixture)")
            && mode.contains("sandbox workspace")
            && mode.contains("Shift+Tab cycles ask, write and read-only"),
        "{mode}"
    );
    assert_eq!(Tab::Plan.next(), Tab::Mode);
    assert_eq!(Tab::Mode.next(), Tab::Plan);
}

#[test]
fn the_focused_step_stays_visible_at_every_card_height() {
    let mut todo = TodoList::new();
    let tasks: Vec<_> = (0..20)
        .map(|i| json!({"content": format!("step {i}")}))
        .collect();
    todo.call(&json!({"op": "set", "tasks": tasks}));
    for _ in 0..15 {
        todo.call(&json!({"op": "done"}));
    }
    for max_rows in [MIN_ROWS, 6, 8, 12] {
        let view = render_todo(&todo, Tab::Plan, 120, max_rows);
        let text = plain(&view);
        assert!(view.len() <= max_rows, "{max_rows}: {text:?}");
        assert!(text.join("\n").contains("step 15"), "{max_rows}: {text:?}");
    }
}

#[test]
fn medium_width_card_only_shows_current_and_next_steps() {
    for width in [60, 75, 89] {
        for tab in Tab::ALL {
            let view = render(tab, width, 12);
            let joined = plain(&view).join("\n");
            assert!(joined.contains("Draw the cards") && joined.contains("Write the docs"));
            assert!(!joined.contains("Map the renderer") && !joined.contains("evidence"));
            assert!(!joined.contains("Ctrl+F"));
            assert!(view.iter().all(|row| text::line_width(row) <= width));
        }
    }
}

#[test]
fn ascii_card_keeps_ascii_rail_bar_and_hint_at_every_width() {
    let theme = Theme::builtin("dial-dark")
        .unwrap()
        .with_glyphs(crate::ui::theme::Glyphs::Ascii);
    for width in [COLLAPSED_MIN_WIDTH, MIN_WIDTH, 120] {
        let view = rows(&plan(), &facts(), Tab::Plan, width, 12, &theme, None);
        let text = plain(&view);
        assert!(text.iter().all(|row| row.is_ascii()), "{width}: {text:?}");
        assert!(
            view.iter()
                .all(|row| text::line_width(row) <= width.min(MAX_WIDTH))
        );
        assert!(text[1..].iter().all(|r| r.starts_with('|')), "{text:?}");
        assert!(text[0].starts_with("Plan  ###----- 1/3 done"), "{text:?}");
    }
}
