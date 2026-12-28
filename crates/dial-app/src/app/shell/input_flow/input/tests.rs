use super::*;
use crate::app::shell::testkit::shell;
use std::cell::Cell;
use std::collections::VecDeque;

fn key(code: KeyCode) -> Event {
    Event::Key(crossterm::event::KeyEvent::new(code, KeyModifiers::NONE))
}

#[test]
fn tool_startup_keeps_polling_after_enter_and_preserves_input_order() {
    let (_home, _project, _app, mut shell) = shell();
    let enter = key(KeyCode::Enter);
    let later = Event::Paste("next command".into());
    let resize = Event::Resize(110, 40);
    let mut events = VecDeque::from([
        key(KeyCode::Char('a')),
        enter.clone(),
        later.clone(),
        resize.clone(),
    ]);
    let pending = Cell::new(true);
    let polls = Cell::new(0);
    shell.edit_while_events(
        || pending.get(),
        |_| {
            polls.set(polls.get() + 1);
            let event = events.pop_front();
            if event.is_none() {
                pending.set(false);
            }
            Ok(event)
        },
    );
    assert_eq!(
        polls.get(),
        5,
        "do not enter synchronous construction before tools are ready"
    );
    assert_eq!(shell.composer.draft(), "a");
    assert_eq!(shell.held, [enter, later, resize]);
}

#[test]
fn rebuild_with_held_input_still_waits_cooperatively_for_tools() {
    let (_home, _project, _app, mut shell) = shell();
    let enter = key(KeyCode::Enter);
    shell.held.push_back(enter.clone());
    let pending = Cell::new(true);
    let typed = key(KeyCode::Char('b'));
    shell.edit_while_events(
        || pending.get(),
        |_| {
            pending.set(false);
            Ok(Some(typed.clone()))
        },
    );
    assert!(!pending.get());
    assert_eq!(shell.held, [enter, typed]);
    assert!(shell.composer.draft().is_empty());
}

#[test]
fn tool_startup_edits_draft_until_an_action_is_held() {
    let (_home, _project, _app, mut shell) = shell();
    let pending = Cell::new(true);
    let mut events = VecDeque::from([
        Event::Paste("hello".into()),
        key(KeyCode::Backspace),
        key(KeyCode::Char('p')),
    ]);
    shell.edit_while_events(
        || pending.get(),
        |_| {
            let event = events.pop_front();
            if event.is_none() {
                pending.set(false);
            }
            Ok(event)
        },
    );
    assert_eq!(shell.composer.draft(), "hellp");
    assert!(shell.held.is_empty());
}

#[test]
fn recap_fallback_runs_only_with_an_idle_empty_draft() {
    use crate::ui::transcript::{TurnOutcome, TurnStats};
    use crossterm::event::KeyEvent;
    let (_home, _project, _app, mut shell) = shell();
    shell
        .transcript
        .tool_start("1", "read", "a", r#"{"path":"a"}"#);
    shell.transcript.tool_end("1", "ok", false, 0.1);
    shell.transcript.turn_stats(TurnStats {
        clock: String::new(),
        elapsed_secs: 1.0,
        prompt_tokens: None,
        output_tokens: None,
        tokens_per_second: None,
        inference_timing: Default::default(),
        outcome: Some(TurnOutcome {
            status: "failed".into(),
            ..Default::default()
        }),
    });
    let fallback = KeyEvent::new(KeyCode::F(1), KeyModifiers::SHIFT);
    assert_eq!(
        shell.composer_key(fallback),
        ComposerEvent::Submit("/retry".into())
    );
    shell.composer_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE));
    assert_eq!(shell.composer.draft(), "1");
    assert_eq!(shell.composer_key(fallback), ComposerEvent::None);
    shell.composer.set_draft("");
    shell.composer_paste("¡");
    assert_eq!(shell.composer.draft(), "¡");
    shell.composer.set_draft("");
    shell.composer.set_busy(true);
    assert_eq!(shell.composer_key(fallback), ComposerEvent::None);
}

#[test]
fn a_held_paste_line_break_stays_in_the_draft_while_more_held_input_follows() {
    // Keys queued while tools connected are replayed one by one; the pump queue is empty then, so
    // the rest of the paste is only visible in `held`. Its Enter must not submit the first line.
    let (_home, _project, _app, mut shell) = shell();
    shell.composer.set_draft("first line");
    shell
        .held
        .extend([key(KeyCode::Char('s')), key(KeyCode::Char('e'))]);
    let event = shell.composer_key(crossterm::event::KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    ));
    assert!(
        matches!(event, ComposerEvent::None),
        "a pasted line break submitted the draft"
    );
    assert_eq!(shell.composer.draft(), "first line\n");
}

#[test]
fn enter_submits_when_only_its_release_is_held() {
    use crossterm::event::{KeyEvent, KeyEventKind};

    let (_home, _project, _app, mut shell) = shell();
    shell.composer.set_draft("send this");
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let release = Event::Key(KeyEvent::new_with_kind(
        KeyCode::Enter,
        KeyModifiers::NONE,
        KeyEventKind::Release,
    ));
    shell.held.push_back(release.clone());
    assert_eq!(
        shell.composer_key(enter),
        ComposerEvent::Submit("send this".into())
    );
    assert_eq!(shell.held.pop_front(), Some(release));
}

#[test]
fn home_yields_to_history_search_before_navigation_or_tour_dismissal() {
    let (_home, _project, _app, mut shell) = shell();
    shell.home = Some(welcome::Home::new(
        welcome::WelcomeInfo {
            tour: true,
            ..Default::default()
        },
        vec![],
        false,
    ));
    shell.composer = crate::ui::composer::Composer::new(vec!["older".into(), "newer".into()], 100);
    shell.composer_key(crossterm::event::KeyEvent::new(
        KeyCode::Char('r'),
        KeyModifiers::CONTROL,
    ));
    for code in [KeyCode::Down, KeyCode::Enter] {
        let key = crossterm::event::KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(shell.home_key(&key), None, "home stole {code:?}");
        shell.composer_key(key);
    }
    assert_eq!(shell.composer.draft(), "older");
    assert_eq!(shell.home.as_ref().unwrap().selected(), None);
    shell.composer.clear();
    shell.composer_key(crossterm::event::KeyEvent::new(
        KeyCode::Char('r'),
        KeyModifiers::CONTROL,
    ));
    let escape = crossterm::event::KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(shell.home_key(&escape), None);
    shell.composer_key(escape);
    assert!(shell.home.as_ref().unwrap().info.tour);
    assert_eq!(shell.home_key(&escape), Some(None));
    assert!(!shell.home.as_ref().unwrap().info.tour);
}

#[test]
fn home_tour_dismissal_follows_its_binding_and_yields_to_the_draft() {
    let (_home, _project, _app, mut shell) = shell();
    for bound in [true, false] {
        shell.home = Some(welcome::Home::new(
            welcome::WelcomeInfo {
                tour: true,
                ..Default::default()
            },
            vec![],
            false,
        ));
        shell
            .keys
            .rebind(Action::Dismiss, if bound { &["F10"] } else { &[] })
            .unwrap();
        let escape = crossterm::event::KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(shell.home_key(&escape), None);
        assert!(shell.home.as_ref().unwrap().info.tour);
        let dismiss = crossterm::event::KeyEvent::new(KeyCode::F(10), KeyModifiers::NONE);
        shell.composer.set_draft("draft");
        assert_eq!(shell.home_key(&dismiss), None);
        shell.composer.clear();
        assert_eq!(shell.home_key(&dismiss), bound.then_some(None));
        assert_eq!(shell.home.as_ref().unwrap().info.tour, !bound);
    }
}

#[test]
fn a_question_mark_opens_shortcuts_only_in_an_empty_idle_composer() {
    let (_home, _project, _app, mut shell) = shell();
    let question = |modifiers| crossterm::event::KeyEvent::new(KeyCode::Char('?'), modifiers);
    for modifiers in [KeyModifiers::NONE, KeyModifiers::SHIFT] {
        assert!(shell.opens_shortcuts(&question(modifiers)));
    }
    assert!(!shell.opens_shortcuts(&question(KeyModifiers::ALT)));

    shell.composer.set_draft("why");
    assert!(!shell.opens_shortcuts(&question(KeyModifiers::NONE)));
    shell.composer.clear();

    shell.composer.set_busy(true);
    assert!(!shell.opens_shortcuts(&question(KeyModifiers::NONE)));
    shell.composer.set_busy(false);

    shell.held.push_back(key(KeyCode::Char('a')));
    assert!(!shell.opens_shortcuts(&question(KeyModifiers::NONE)));
}
