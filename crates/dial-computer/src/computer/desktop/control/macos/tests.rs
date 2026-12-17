use super::*;
use crate::computer::desktop::control;
use std::time::Duration;

#[test]
fn computer_only_physical_escape_cancels_outside_foreground() {
    let source = CancellationSource::default();
    let tap = TapContext::new(EmergencyStop(Arc::downgrade(&source.0)));
    let token = source.token();
    tap.input(KEY_DOWN, 0, SYNTHETIC_EVENT_TAG, || 53);
    tap.input(KEY_DOWN, 42, 0, || 53);
    tap.input(KEY_DOWN, 0, 0, || 0);
    tap.input(11, 0, 0, || 53);
    token.check().unwrap();
    tap.input(KEY_DOWN, 0, 0, || 53);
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
    *tap.foreground.lock() = Some(token.generation);
    let mut events = Vec::new();
    let _scope = token.enter();
    let result = control::bounded_hold(Duration::ZERO, |down| {
        events.push(down);
        if down {
            tap.input(5, 0, SYNTHETIC_EVENT_TAG, || unreachable!());
            tap.input(5, 42, 0, || unreachable!());
            token.check().unwrap();
            tap.input(5, 0, 0, || unreachable!());
        } else {
            control::check()?;
        }
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(source.reason_for(token.generation), CancelReason::UserInput);
    assert_eq!(events, [true, false]);
    let fresh = source.token();
    tap.input(5, 0, 0, || unreachable!());
    fresh.check().unwrap();
}
