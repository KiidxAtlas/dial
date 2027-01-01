use super::*;
use crate::computer::desktop::control;
use std::time::Duration;

#[test]
fn computer_only_physical_escape_cancels_outside_foreground() {
    let source = CancellationSource::default();
    let tap = TapContext::new(EmergencyStop(Arc::downgrade(&source.0)));
    let token = source.token();
    tap.input(KEY_DOWN, 0, SYNTHETIC_EVENT_TAG, || 53, || (0, 0));
    tap.input(KEY_DOWN, 42, 0, || 53, || (0, 0));
    tap.input(KEY_DOWN, 0, 0, || 0, || (0, 0));
    tap.input(11, 0, 0, || 53, || (0, 0));
    token.check().unwrap();
    tap.input(KEY_DOWN, 0, 0, || 53, || (0, 0));
    assert_eq!(
        source.reason_for(token.generation),
        CancelReason::EmergencyStop
    );
}

#[test]
fn physical_takeover_interrupts_hold_but_not_cleanup_or_later_work() {
    let source = CancellationSource::default();
    let tap = TapContext::new(EmergencyStop(Arc::downgrade(&source.0)));
    let token = source.token();
    *tap.foreground.lock() = Some(ForegroundGuard::new(token.generation));
    let mut events = Vec::new();
    let _scope = token.enter();
    let result = control::bounded_hold(Duration::ZERO, |down| {
        events.push(down);
        if down {
            tap.input(
                MOUSE_MOVED,
                0,
                SYNTHETIC_EVENT_TAG,
                || unreachable!(),
                || (100, 0),
            );
            tap.input(MOUSE_MOVED, 42, 0, || unreachable!(), || (100, 0));
            token.check().unwrap();
            tap.input(MOUSE_MOVED, 0, 0, || unreachable!(), || (30, 0));
        } else {
            control::check()?;
        }
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(source.reason_for(token.generation), CancelReason::UserInput);
    assert_eq!(events, [true, false]);
    let fresh = source.token();
    tap.input(MOUSE_MOVED, 0, 0, || unreachable!(), || (30, 0));
    fresh.check().unwrap();
}

#[test]
fn computer_small_pointer_jitter_does_not_interrupt_foreground_control() {
    let source = CancellationSource::default();
    let tap = TapContext::new(EmergencyStop(Arc::downgrade(&source.0)));
    let token = source.token();
    *tap.foreground.lock() = Some(ForegroundGuard::new(token.generation));
    // Trackpad brush / desk vibration stays inside the deadzone.
    for (dx, dy) in [(2, 1), (-2, -1), (3, 0), (-1, 2), (5, 5)] {
        tap.input(MOUSE_MOVED, 0, 0, || unreachable!(), || (dx, dy));
    }
    token.check().unwrap();
    // Deliberate movement past MOTION_DEADZONE_PX cancels foreground control.
    tap.input(
        MOUSE_MOVED,
        0,
        0,
        || unreachable!(),
        || (MOTION_DEADZONE_PX, 0),
    );
    assert_eq!(source.reason_for(token.generation), CancelReason::UserInput);
}
