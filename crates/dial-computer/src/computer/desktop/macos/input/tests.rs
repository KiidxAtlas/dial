use super::*;

fn shift_transition(event: &CGEvent) -> (i64, CGEventType, bool) {
    (
        CGEvent::integer_value_field(Some(event), CGEventField::KeyboardEventKeycode),
        CGEvent::r#type(Some(event)),
        CGEvent::flags(Some(event)).contains(CGEventFlags::MaskShift),
    )
}

const SHIFT_SPACE_TRANSITIONS: [(i64, CGEventType, bool); 4] = [
    (56, CGEventType::FlagsChanged, true),
    (49, CGEventType::KeyDown, true),
    (49, CGEventType::KeyUp, true),
    (56, CGEventType::FlagsChanged, false),
];

#[test]
fn computer_cancelled_bounded_hold_releases_space_and_modifiers() {
    let source = source().expect("event source");
    let cancellation = control::CancellationSource::default();
    let token = cancellation.token();
    let mut events = Vec::new();
    let result = control::with_token_for_test(&token, || {
        with_held_keys(
            &source,
            &[KeyName::Shift, KeyName::Space],
            |event| {
                events.push(shift_transition(event));
                Ok(())
            },
            || {
                cancellation.cancel();
                control::wait(Duration::from_secs(100))
            },
        )
    });
    assert!(result.is_err());
    assert_eq!(events, SHIFT_SPACE_TRANSITIONS);
    assert!(token.check().is_err());
}

#[test]
fn computer_partial_held_key_delivery_still_releases_every_attempted_key() {
    let source = source().expect("event source");
    let mut events = Vec::new();
    let result = with_held_keys(
        &source,
        &[KeyName::Shift, KeyName::Space],
        |event| {
            let code =
                CGEvent::integer_value_field(Some(event), CGEventField::KeyboardEventKeycode);
            events.push(shift_transition(event));
            if code == 49 && matches!(CGEvent::r#type(Some(event)), CGEventType::KeyDown) {
                Err(DesktopError::input_failed("delivery may be partial"))
            } else {
                Ok(())
            }
        },
        || panic!("failed press must not run the hold"),
    );
    assert!(result.is_err());
    assert_eq!(events, SHIFT_SPACE_TRANSITIONS);
}

#[test]
fn computer_background_unavailable_keyboard_refusal_does_not_emit_spurious_release() {
    let source = source().expect("event source");
    let mut calls = 0;
    let error = with_held_keys(
        &source,
        &[KeyName::Meta, KeyName::Char('l')],
        |_event| {
            calls += 1;
            Err(DesktopError::background_unavailable(
                "background keyboard input is unavailable",
            ))
        },
        || panic!("refused press must not run the hold"),
    )
    .unwrap_err();
    assert_eq!(calls, 1, "refused key must not be released in cleanup");
    assert_eq!(error.code, ErrorCode::BackgroundUnavailable);
    assert!(!error.message.contains("restoration also failed"));
}

#[test]
fn computer_cancelling_text_releases_current_grapheme_and_stops() {
    let source = source().expect("event source");
    for (text, cancel_on) in [
        ("e\u{301}later", CGEventType::KeyDown),
        ("e\u{301}later", CGEventType::KeyUp),
        ("e\u{301}", CGEventType::KeyUp),
    ] {
        let cancellation = control::CancellationSource::default();
        let token = cancellation.token();
        let mut events = Vec::new();
        let result = control::with_token_for_test(&token, || {
            type_text(&source, text, |event| {
                let kind = CGEvent::r#type(Some(event));
                events.push(kind);
                if kind == cancel_on {
                    cancellation.cancel();
                }
                Ok(())
            })
        });
        assert!(result.is_err(), "{text:?} cancel on {cancel_on:?}");
        assert_eq!(events, [CGEventType::KeyDown, CGEventType::KeyUp]);
        assert!(cancellation.token().check().is_ok());
        assert!(token.check().is_err());
    }
}

#[test]
fn computer_cancelling_chord_releases_modifier_without_pressing_next_key() {
    let source = source().expect("event source");
    let cancellation = control::CancellationSource::default();
    let token = cancellation.token();
    let mut events = Vec::new();
    let result = control::with_token_for_test(&token, || {
        key_chord(&source, &[KeyName::Ctrl, KeyName::Char('a')], |event| {
            events.push((
                CGEvent::integer_value_field(Some(event), CGEventField::KeyboardEventKeycode),
                CGEvent::flags(Some(event)).contains(CGEventFlags::MaskControl),
            ));
            if events.len() == 1 {
                cancellation.cancel();
            }
            Ok(())
        })
    });
    assert!(result.is_err());
    assert_eq!(events, [(59, true), (59, false)]);
}

#[test]
fn computer_event_source_never_suppresses_local_input() {
    let source = source().expect("Quartz event source");
    assert_eq!(
        CGEventSource::local_events_suppression_interval(Some(&source)),
        0.0
    );
    for state in [SUPPRESSION_INTERVAL, REMOTE_MOUSE_DRAG] {
        assert_eq!(
            CGEventSource::local_events_filter_during_suppression_state(Some(&source), state),
            LOCAL_EVENT_FILTER
        );
    }
}

fn record(id: u32, minimized: Option<bool>) -> ax::AxWindowRecord {
    ax::AxWindowRecord { id, minimized }
}

#[test]
fn computer_keyboard_destination_counts_only_windows_that_can_be_key() {
    assert_eq!(keyboard_conflict(10, &[record(10, Some(false))]), None);
    assert_eq!(
        keyboard_conflict(10, &[record(10, Some(false)), record(11, Some(true))]),
        None
    );
    assert_eq!(
        keyboard_conflict(
            10,
            &[
                record(10, Some(false)),
                record(11, None),
                record(12, Some(false))
            ]
        ),
        Some(KeyboardConflict::Siblings(2)),
    );
    assert_eq!(
        keyboard_conflict(10, &[record(11, Some(false))]),
        Some(KeyboardConflict::Unmapped),
    );
}

#[test]
fn computer_interrupted_chord_releases_every_attempted_key() {
    let source = source().expect("Quartz event source");
    let mut events = Vec::new();
    let result = key_chord(&source, &[KeyName::Ctrl, KeyName::Enter], |event| {
        let kind = CGEvent::r#type(Some(event));
        let code = CGEvent::integer_value_field(Some(event), CGEventField::KeyboardEventKeycode);
        events.push((
            kind,
            code,
            CGEvent::flags(Some(event)).contains(CGEventFlags::MaskControl),
        ));
        if matches!(kind, CGEventType::KeyDown) && code == 36 {
            Err(DesktopError::input_failed("focus changed"))
        } else {
            Ok(())
        }
    });
    assert!(result.is_err());
    // Quartz expresses modifier transitions as FlagsChanged; the final
    // cleared flag proves Ctrl is released even when Enter's press fails.
    assert_eq!(
        events,
        vec![
            (CGEventType::FlagsChanged, 59, true),
            (CGEventType::KeyDown, 36, true),
            (CGEventType::KeyUp, 36, true),
            (CGEventType::FlagsChanged, 59, false),
        ]
    );
}

#[test]
fn computer_failed_modifier_press_leaves_no_flag_on_cleanup_releases() {
    let source = source().expect("Quartz event source");
    let mut events = Vec::new();
    let result = key_chord(
        &source,
        &[KeyName::Ctrl, KeyName::Shift, KeyName::Enter],
        |event| {
            let kind = CGEvent::r#type(Some(event));
            let code =
                CGEvent::integer_value_field(Some(event), CGEventField::KeyboardEventKeycode);
            let flags = CGEvent::flags(Some(event));
            let shift = flags.contains(CGEventFlags::MaskShift);
            events.push((kind, code, flags.contains(CGEventFlags::MaskControl), shift));
            if code == 56 && shift {
                Err(DesktopError::input_failed("focus changed"))
            } else {
                Ok(())
            }
        },
    );
    assert!(result.is_err());
    // Shift's failed press is released first, so no later release still
    // carries its flag.
    assert_eq!(
        events,
        vec![
            (CGEventType::FlagsChanged, 59, true, false),
            (CGEventType::FlagsChanged, 56, true, true),
            (CGEventType::FlagsChanged, 56, true, false),
            (CGEventType::FlagsChanged, 59, false, false),
        ]
    );
}

#[test]
fn computer_takeover_requires_exact_hit_test_ownership() {
    let owner = |pid, window| ax::PointOwner { pid, window };
    assert!(!covers(&owner(7, Some(42)), 7, 42));
    assert!(covers(&owner(7, Some(43)), 7, 42));
    assert!(covers(&owner(7, None), 7, 42));
    assert!(covers(&owner(8, Some(42)), 7, 42));
    assert!(covers(&owner(8, None), 7, 42));
}

#[test]
fn computer_scroll_primer_starts_inside_the_target_window() {
    let window = DesktopWindow {
        id: "42".to_string(),
        title: String::new(),
        app: String::new(),
        pid: Some(7),
        x: 100,
        y: 50,
        width: 300,
        height: 200,
        focused: false,
    };
    let scroll = |x| PointerEvent::Scroll {
        x,
        y: 80.0,
        dx: 0.0,
        dy: -30.0,
    };
    for x in [100.0, 101.0, 249.0, 250.0, 398.0, 399.0] {
        let [Some((start, _)), Some((end, _))] = event_points(&window, &scroll(x)) else {
            panic!("a scroll at {x} must hit-test its primer start and its point");
        };
        assert_eq!(end, x);
        assert!(
            (100.0..400.0).contains(&start),
            "primer for {x} starts outside at {start}"
        );
        assert_eq!((start - x).abs(), PRIMER_OFFSETS[0]);
    }
}

#[test]
fn computer_wheel_steps_split_into_bounded_events_that_sum_to_the_request() {
    assert_eq!(wheel_steps(0, -300), vec![(0, -30); 10]);
    assert_eq!(wheel_steps(0, 30), vec![(0, 30)]);
    assert_eq!(wheel_steps(0, 0), Vec::<(i32, i32)>::new());
    // (dx, dy, event count, largest per-axis step allowed)
    for (dx, dy, count, largest) in [
        (0, -31, 2, 30),
        (7, 95, 4, 30),
        (-301, 44, 11, 30),
        (1, -1, 1, 30),
        (0, 1200, 40, 30),
        (0, -1201, 40, 31),
        (-100_003, 2, 40, 2501),
        (i32::MIN, i32::MAX, 40, 53_687_092),
    ] {
        let steps = wheel_steps(dx, dy);
        assert_eq!(steps.len(), count, "({dx}, {dy})");
        assert!(
            steps
                .iter()
                .all(|&(x, y)| x.unsigned_abs() <= largest && y.unsigned_abs() <= largest),
            "({dx}, {dy}) exceeded {largest} px per event: {steps:?}"
        );
        assert_eq!(steps.iter().map(|step| step.0).sum::<i32>(), dx);
        assert_eq!(steps.iter().map(|step| step.1).sum::<i32>(), dy);
    }
}

#[test]
fn computer_graphemes_join_marks_zwj_and_regional_pairs() {
    assert_eq!(
        graphemes_str("e\u{301}later"),
        vec!["e\u{301}", "l", "a", "t", "e", "r"]
    );
    assert_eq!(
        graphemes_str("\u{1F1FA}\u{1F1F8}\u{1F1EB}\u{1F1F7}").len(),
        2
    );
    assert_eq!(graphemes_str("a\u{1F468}\u{200D}\u{1F469}b").len(), 3);
    assert!(graphemes_str("").is_empty());
}
