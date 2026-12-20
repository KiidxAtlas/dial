use super::*;
use crate::app::shell::testkit::shell;
use std::sync::atomic::{AtomicBool, Ordering};

#[test]
fn accept_all_drafts_skips_pending_and_future_reviews_only_for_this_shell() {
    let (_home, _project, app, mut shell) = shell();
    let cancel = AtomicBool::new(false);
    let approval = shell.pty_approval;
    let config = toml::to_string(&app.config).unwrap();
    assert!(shell.review_turn_draft(&cancel, |_| Some(1)));
    for _ in 0..4 {
        assert!(shell.review_turn_draft(&cancel, |_| panic!("draft review must be skipped")));
    }
    assert_eq!(shell.pty_approval, approval);
    assert_eq!(toml::to_string(&app.config).unwrap(), config);

    let mut fresh = Shell::with_terminal(
        &app,
        String::new(),
        crate::ui::term::with_writer(Box::new(std::io::sink()), (100, 30)),
    )
    .unwrap();
    let mut asked = false;
    assert!(!fresh.review_turn_draft(&cancel, |_| {
        asked = true;
        None
    }));
    assert!(asked, "a new shell must ask again");
}

#[test]
fn single_accept_and_cancellation_do_not_enable_accept_all() {
    let (_home, _project, _app, mut shell) = shell();
    let cancel = AtomicBool::new(false);
    assert!(shell.review_turn_draft(&cancel, |_| Some(0)));
    for choice in [Some(2), None, Some(99)] {
        let mut asked = false;
        assert!(!shell.review_turn_draft(&cancel, |_| {
            asked = true;
            choice
        }));
        assert!(asked);
        assert!(!shell.accept_all_turn_drafts);
    }
}

#[test]
fn cancellation_overrides_accept_all_and_does_not_record_racing_consent() {
    let (_home, _project, _app, mut shell) = shell();
    let cancel = AtomicBool::new(true);
    assert!(!shell.review_turn_draft(&cancel, |_| panic!("cancelled before review")));
    cancel.store(false, Ordering::Release);
    assert!(!shell.review_turn_draft(&cancel, |_| {
        cancel.store(true, Ordering::Release);
        Some(1)
    }));
    assert!(!shell.accept_all_turn_drafts);
    cancel.store(false, Ordering::Release);
    assert!(shell.review_turn_draft(&cancel, |_| Some(1)));
    cancel.store(true, Ordering::Release);
    assert!(!shell.review_turn_draft(&cancel, |_| panic!(
        "consent must not override cancellation"
    )));
}

#[test]
fn draft_focus_cannot_submit_or_approve_and_handoff_preserves_the_text() {
    let (_home, _project, _app, mut shell) = shell();
    shell.composer.set_draft("keep");
    assert!(shell.initial_focus() == Focus::Draft);
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    assert!(shell.draft_step(key(KeyCode::Char('y'))) == DraftStep::Stay);
    assert!(shell.draft_step(key(KeyCode::Enter)) == DraftStep::Stay);
    assert_eq!(shell.composer.draft(), "keepy\n");
    assert!(shell.draft_step(key(KeyCode::Tab)) == DraftStep::Choices);
    assert!(shell.draft_step(key(KeyCode::Esc)) == DraftStep::Choices);
    assert_eq!(shell.composer.draft(), "keepy\n");
}

#[test]
fn attention_inspector_consumes_answers_paste_and_navigation_until_explicit_return() {
    let keys = crate::ui::keys::Keymap::defaults();
    let mut view = AttentionView::default();
    for event in [
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        Event::Key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)),
        Event::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
        Event::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE)),
        Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
        Event::Paste("yes /approval auto".into()),
        Event::Resize(1, 1),
    ] {
        assert_eq!(view.event(&event, &keys, 100, 10), None);
    }
    assert_eq!(
        view.event(
            &Event::Key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE)),
            &keys,
            100,
            10
        ),
        None
    );
    assert!(view.offset > 0);
    for code in [KeyCode::F(6), KeyCode::Esc] {
        assert_eq!(
            view.event(
                &Event::Key(KeyEvent::new(code, KeyModifiers::NONE)),
                &keys,
                100,
                10
            ),
            Some(AttentionExit::Returned)
        );
    }
    assert_eq!(
        view.event(
            &Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            &keys,
            100,
            10
        ),
        Some(AttentionExit::Cancelled)
    );
    let mut release = KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE);
    release.kind = KeyEventKind::Release;
    assert_eq!(view.event(&Event::Key(release), &keys, 100, 10), None);
}

#[test]
fn modal_attention_projects_pending_prompt_without_dispatch_or_draft_changes() {
    let (_home, _project, _app, mut shell) = shell();
    shell.composer.set_draft("keep my draft");
    shell.awaiting_user = Some(Prompt::Approval);
    let before = shell.composer.draft();
    let text = shell.modal_attention_text("Allow bash?", "Pending approval for a command");
    assert!(text.contains("Main prompt · waiting for you"));
    assert!(text.contains("Allow bash?"));
    assert!(text.contains("Pending approval for a command"));
    assert!(text.contains("Return to original prompt"));
    assert!(!text.contains("command:/"));
    assert_eq!(shell.composer.draft(), before);
    assert_eq!(shell.awaiting_user, Some(Prompt::Approval));
    assert!(!shell.accept_all_turn_drafts);
    assert!(attention_key(&KeyEvent::new(
        KeyCode::F(6),
        KeyModifiers::NONE
    )));
    assert!(!attention_key(&KeyEvent::new(
        KeyCode::Char('y'),
        KeyModifiers::NONE
    )));
}

#[test]
fn cancelled_restored_selection_preserves_draft_and_waiting_state() {
    let (_home, _project, _app, mut shell) = shell();
    shell.composer.set_draft("unfinished review follow-up");
    let cancel = AtomicBool::new(true);
    assert_eq!(
        shell.ask_with_selection(
            Prompt::Question,
            "Changed files",
            "preview",
            &[("a.rs", ' '), ("b.rs", ' ')],
            Some(&cancel),
            1
        ),
        None
    );
    assert_eq!(shell.composer.draft(), "unfinished review follow-up");
    assert_eq!(shell.awaiting_user, None);
    assert_eq!(
        shell.ask_selected("Changed files", "empty", &[], usize::MAX),
        None
    );
    assert_eq!(shell.composer.draft(), "unfinished review follow-up");
}

#[test]
fn type_ahead_guard_blocks_only_early_answers() {
    let key = |code, modifiers| KeyEvent::new(code, modifiers);
    let mut guard = TypeAhead::default();
    let start = Instant::now();
    // Before the first paint every answer key is blocked.
    assert!(guard.blocks(&key(KeyCode::Enter, KeyModifiers::NONE), start));
    guard.painted(start);
    guard.painted(start + TYPE_AHEAD_GUARD); // later paints keep the first time
    let early = start + TYPE_AHEAD_GUARD / 2;
    let late = start + TYPE_AHEAD_GUARD;
    // (key, blocked early)
    let cases = [
        (key(KeyCode::Enter, KeyModifiers::NONE), true),
        (key(KeyCode::Char('p'), KeyModifiers::NONE), true),
        (key(KeyCode::Char('Y'), KeyModifiers::SHIFT), true),
        (key(KeyCode::Char('c'), KeyModifiers::CONTROL), false),
        (key(KeyCode::Esc, KeyModifiers::NONE), false),
        (key(KeyCode::Down, KeyModifiers::NONE), false),
        (key(KeyCode::Tab, KeyModifiers::NONE), false),
    ];
    for (event, blocked) in cases {
        assert_eq!(guard.blocks(&event, early), blocked, "{event:?}");
        assert!(!guard.blocks(&event, late), "{event:?}");
    }
}

#[test]
fn stop_key_is_ctrl_c_or_the_interrupt_binding_but_never_esc() {
    let mut keys = crate::ui::keys::Keymap::defaults();
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    assert!(stop_key(&keys, &ctrl_c));
    assert!(!stop_key(&keys, &esc));
    keys.rebind(Action::Interrupt, &["Esc"]).unwrap();
    assert!(!stop_key(&keys, &esc), "Esc stays cancel-this-prompt");
    let mut release = ctrl_c;
    release.kind = KeyEventKind::Release;
    assert!(!stop_key(&keys, &release));
}

/// While a slow stop holds input for a submitted command, a repeated Esc must still stop the
/// turn once nothing is left to close, as it does in the composer; a prompt's own Esc never does.
#[test]
fn turn_stop_key_counts_esc_only_with_nothing_left_to_close() {
    let defaults = crate::ui::keys::Keymap::defaults();
    let mut ctrl_c_only = crate::ui::keys::Keymap::defaults();
    ctrl_c_only.rebind(Action::Interrupt, &["Ctrl+C"]).unwrap();
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let mut esc_release = esc;
    esc_release.kind = KeyEventKind::Release;
    let letter = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE);
    // (label, keymap, key, nothing_to_close, stops)
    let cases = [
        ("esc, nothing open", &defaults, esc, true, true),
        ("esc, something to close", &defaults, esc, false, false),
        ("esc release", &defaults, esc_release, true, false),
        ("esc not bound to interrupt", &ctrl_c_only, esc, true, false),
        ("ctrl+c, nothing open", &defaults, ctrl_c, true, true),
        ("ctrl+c, something open", &defaults, ctrl_c, false, true),
        ("letter", &defaults, letter, true, false),
    ];
    for (label, keys, key, nothing_to_close, stops) in cases {
        assert_eq!(
            turn_stop_key(keys, &key, nothing_to_close),
            stops,
            "{label}"
        );
    }
    assert!(!stop_key(&defaults, &esc), "prompts keep Esc for cancel");
}
