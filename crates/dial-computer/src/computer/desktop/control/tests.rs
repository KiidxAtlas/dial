use super::*;

use super::super::DesktopSession;

/// Real ownership without OS event monitoring: lifecycle regressions must
/// not depend on an interactive desktop or Accessibility permissions.
fn grant_for_test(source: &CancellationSource) {
    let owner = ControlLease {
        #[cfg(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
        _escape: None,
        _kernel: KernelOwner::acquire().expect("test kernel owner"),
        running: AtomicBool::new(false),
    };
    *source.0.state.lock() = Some(Arc::new(owner));
}

/// Removes this process's private kernel lock (see `KernelLease::path`).
fn remove_test_lock() {
    #[cfg(unix)]
    let _ = std::fs::remove_file(KernelLease::path());
}

#[test]
fn computer_task_lease_survives_retirement_but_abort_and_release_revoke_it() {
    let _serial = DesktopSession::test_input_lock();
    let source = CancellationSource::default();
    grant_for_test(&source);
    source
        .acquire_control(&source.token())
        .expect("idempotent acquisition");
    let old = source.token();
    {
        let _operation = InputLease::acquire(&old).expect("reuse task ownership");
        assert!(InputLease::acquire(&source.token()).is_err());
        assert!(InputLease::acquire(&CancellationSource::default().token()).is_err());
    }
    source.retire();
    assert!(source.control_active());
    assert!(old.check().is_err());
    let fresh = source.token();
    let running = InputLease::acquire(&fresh).expect("fresh run reuses ownership");
    source.cancel();
    assert!(!source.control_active());
    assert!(fresh.check().is_err());
    assert!(
        KernelOwner::acquire().is_err(),
        "cleanup still owns the kernel"
    );
    drop(running);
    drop(KernelOwner::acquire().expect("cleanup releases ownership"));
    grant_for_test(&source);
    let queued = source.token();
    source.release_control();
    assert!(!source.control_active());
    assert!(queued.check().is_err());
    assert!(
        source.acquire_control(&queued).is_err(),
        "stale acquisition cannot grant ownership"
    );
    assert!(!source.control_active());
    grant_for_test(&source);
    assert!(
        queued.check().is_err(),
        "reacquiring cannot revive queued input"
    );
    drop((old, fresh, queued));
    drop(source);
    drop(KernelOwner::acquire().expect("session destruction releases ownership"));
    remove_test_lock();
}

#[test]
fn computer_emergency_stop_revokes_idle_task_control_after_retirement() {
    let _serial = DesktopSession::test_input_lock();
    let source = CancellationSource::default();
    grant_for_test(&source);
    let emergency = EmergencyStop(Arc::downgrade(&source.0));
    source.retire();
    let fresh = source.token();
    emergency.cancel();
    assert!(!source.control_active());
    assert!(fresh.check().is_err());
    drop(KernelOwner::acquire().expect("idle Escape releases kernel ownership"));
    remove_test_lock();
}

#[test]
fn computer_bounded_button_hold_releases_on_success_cancel_and_partial_press() {
    let mut events = Vec::new();
    bounded_hold(Duration::ZERO, |down| {
        events.push(down);
        Ok(())
    })
    .unwrap();
    assert_eq!(events, [true, false]);

    events.clear();
    let source = CancellationSource::default();
    let token = source.token();
    let result = with_token_for_test(&token, || {
        bounded_hold(Duration::from_secs(100), |down| {
            events.push(down);
            if down {
                source.cancel();
            }
            Ok(())
        })
    });
    assert!(result.is_err());
    assert_eq!(events, [true, false]);
    assert!(token.check().is_err());

    events.clear();
    let result = bounded_hold(Duration::from_secs(100), |down| {
        events.push(down);
        Err(DesktopError::input_failed(if down {
            "partial press"
        } else {
            "release failed"
        }))
    });
    let message = result.unwrap_err().message;
    assert!(message.contains("partial press") && message.contains("release failed"));
    assert_eq!(events, [true, false]);
}

#[test]
fn computer_cancellation_wakes_a_bounded_hold_without_polling() {
    let source = CancellationSource::default();
    let token = source.token();
    let (ready, waiting) = crossbeam_channel::bounded(1);
    let worker = thread::spawn(move || {
        ready.send(()).unwrap();
        token.wait(Duration::from_secs(100))
    });
    waiting.recv().unwrap();
    source.cancel();
    assert!(worker.join().unwrap().is_err());
}

#[test]
fn computer_cancellation_never_revives_queued_generations() {
    let source = CancellationSource::default();
    let running = source.token();
    let queued = source.token();
    source.cancel();
    let later = source.token();
    assert!(running.check().is_err());
    assert!(queued.check().is_err());
    assert!(later.check().is_ok());
    source.cancel();
    assert!(later.check().is_err());
    assert!(source.token().check().is_ok());
    assert!(running.check().is_err());
}

#[test]
fn computer_newer_scope_cannot_revive_an_older_operation() {
    let source = CancellationSource::default();
    let old = source.token();
    let _scope = old.enter();
    source.cancel();
    {
        let _later = source.token().enter();
        assert!(check().is_ok());
    }
    assert!(check().is_err());
}

#[test]
fn computer_cleanup_does_not_clear_cancellation() {
    let source = CancellationSource::default();
    CURRENT.with_borrow_mut(|current| *current = Some(source.token()));
    source.cancel();
    cleanup(|| {
        assert!(check().is_ok());
        cleanup(|| assert!(check().is_ok()));
    });
    assert!(check().is_err());
    CURRENT.with_borrow_mut(|current| *current = None);
}

#[test]
fn computer_process_ownership_fails_closed_and_releases() {
    let _serial = DesktopSession::test_input_lock();
    let first = ProcessLease::acquire().expect("first lease");
    assert!(ProcessLease::acquire().is_err());
    drop(first);
    assert!(ProcessLease::acquire().is_ok());
}

#[cfg(unix)]
#[test]
fn computer_kernel_child_probe() {
    let Some(path) = std::env::var_os("DIAL_CONTROL_TEST_LOCK") else {
        return;
    };
    let acquired = KernelLease::at(std::path::Path::new(&path));
    assert_eq!(
        acquired.is_ok(),
        std::env::var_os("DIAL_CONTROL_TEST_FREE").is_some()
    );
    if acquired.is_ok() {
        // Deliberately skip Rust destructors, as on a crashed host.
        std::process::exit(0);
    }
}

#[cfg(unix)]
#[test]
fn computer_independent_processes_contend_and_release() {
    let path = std::env::temp_dir().join(format!(
        "dial-control-process-test-{}.lock",
        std::process::id()
    ));
    let first = KernelLease::at(&path).expect("parent lease");
    let child = |free: bool| {
        let mut command = std::process::Command::new(std::env::current_exe().expect("test binary"));
        command
            .args([
                "--exact",
                "computer::desktop::control::tests::computer_kernel_child_probe",
            ])
            .env("DIAL_CONTROL_TEST_LOCK", &path)
            .env_remove("DIAL_CONTROL_TEST_FREE");
        if free {
            command.env("DIAL_CONTROL_TEST_FREE", "1");
        }
        assert!(command.status().expect("child probe").success());
    };
    child(false);
    drop(first);
    child(true);
    let recovered =
        KernelLease::at(&path).expect("kernel releases ownership after abrupt child exit");
    drop(recovered);
    std::fs::remove_file(path).expect("remove process test lock");
}

#[cfg(unix)]
#[test]
fn computer_independent_kernel_handles_contend_and_release() {
    let path = std::env::temp_dir().join(format!("dial-control-test-{}.lock", std::process::id()));
    let first = KernelLease::at(&path).expect("first kernel lease");
    assert!(KernelLease::at(&path).is_err());
    drop(first);
    let second = KernelLease::at(&path).expect("lease after release");
    drop(second);
    std::fs::remove_file(path).expect("remove test lock");
}

#[test]
fn computer_cancellation_reports_reason_and_mutation_start() {
    let source = CancellationSource::default();
    let read = source.token();
    let write = source.token();
    write.mark_mutation_started();
    source.cancel_with(CancelReason::RunAborted);
    let read_error = read.check().unwrap_err().message;
    assert!(read_error.contains("was aborted"), "{read_error}");
    assert!(
        read_error.contains("native mutation not started"),
        "{read_error}"
    );
    assert!(!read_error.contains("may be partial"), "{read_error}");
    let write_error = write.check().unwrap_err().message;
    assert!(write_error.contains("was aborted"), "{write_error}");
    assert!(
        write_error.contains("input may be partial"),
        "{write_error}"
    );
}

#[test]
fn computer_retirement_is_attributed_and_never_blamed_on_approval() {
    let source = CancellationSource::default();
    let token = source.token();
    source.retire();
    let message = token.check().unwrap_err().message;
    assert!(message.contains("already finished"), "{message}");
    assert!(!message.to_lowercase().contains("approv"), "{message}");
}

#[test]
fn computer_evicted_cancellation_reason_is_unknown() {
    let source = CancellationSource::default();
    let old = source.token();
    for _ in 0..=REASON_HISTORY {
        source.retire();
    }
    let message = old.check().unwrap_err().message;
    assert!(message.contains("not recorded"), "{message}");
    // Tokens issued after the bumps still resolve their own reason.
    let fresh = source.token();
    source.cancel_with(CancelReason::EmergencyStop);
    assert!(
        fresh
            .check()
            .unwrap_err()
            .message
            .contains("emergency stop")
    );
}

#[test]
fn menu_delivery_defaults_follow_control_without_overriding_explicit_false() {
    use super::super::{backend::DeliveryMode, delivery_mode};
    let _serial = DesktopSession::test_input_lock();
    let source = CancellationSource::default();
    assert_eq!(
        delivery_mode(None, &source.token()),
        DeliveryMode::Background
    );
    assert_eq!(
        delivery_mode(Some(true), &source.token()),
        DeliveryMode::Foreground
    );
    grant_for_test(&source);
    assert_eq!(
        delivery_mode(None, &source.token()),
        DeliveryMode::Foreground
    );
    assert_eq!(
        delivery_mode(Some(false), &source.token()),
        DeliveryMode::Background
    );
    #[cfg(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
    {
        use super::super::{Request, Target};
        for (target, takeover, expected) in [
            (Target::Desktop, Some(false), true),
            (Target::Display("display:all".into()), None, true),
            (Target::Window("1".into()), None, true),
            (Target::Window("1".into()), Some(false), false),
            (Target::Window("1".into()), Some(true), true),
        ] {
            let request = Request::TypeText {
                target,
                takeover,
                text: String::new(),
                reply: crossbeam_channel::bounded(1).0,
            };
            assert_eq!(request.foreground_input(&source.token()), expected);
        }
    }
    source.release_control();
    assert_eq!(
        delivery_mode(None, &source.token()),
        DeliveryMode::Background
    );
    drop(source);
    remove_test_lock();
}

#[test]
fn physical_input_state_interrupts_armed_foreground_and_bumps_activity() {
    let source = CancellationSource::default();
    let state = PhysicalInputState::new(EmergencyStop(Arc::downgrade(&source.0)));
    let before = user_activity();

    // Outside foreground: non-Escape physical input bumps activity without cancelling.
    let token = source.token();
    state.record_physical(false);
    assert!(user_activity() > before);
    token
        .check()
        .expect("non-Escape outside foreground must not cancel");

    // Armed foreground: non-Escape physical input cancels with UserInput.
    state.arm_foreground(token.generation);
    state.record_physical(false);
    assert_eq!(source.reason_for(token.generation), CancelReason::UserInput);
    let err = token.check().unwrap_err();
    assert!(
        err.message
            .contains("physical input interrupted foreground control")
    );

    // Disarmed foreground: fresh token is unaffected by non-Escape, but Escape always stops.
    state.disarm_foreground();
    let fresh = source.token();
    state.record_physical(false);
    fresh.check().expect("disarmed foreground must not cancel");
    state.record_physical(true);
    assert_eq!(
        source.reason_for(fresh.generation),
        CancelReason::EmergencyStop
    );
}

#[test]
fn physical_input_state_applies_motion_deadzone_for_deltas_and_points() {
    let source = CancellationSource::default();
    let state = PhysicalInputState::new(EmergencyStop(Arc::downgrade(&source.0)));

    // Relative delta mode (Linux X11): small jitter stays inside deadzone.
    let delta_token = source.token();
    state.arm_foreground(delta_token.generation);
    for (dx, dy) in [(2, -1), (-2, 2), (4, 3), (-1, -1)] {
        state.record_motion_delta(dx, dy);
    }
    delta_token
        .check()
        .expect("sub-deadzone relative jitter must not cancel foreground control");
    state.record_motion_delta(MOTION_DEADZONE_PX, 0);
    assert_eq!(
        source.reason_for(delta_token.generation),
        CancelReason::UserInput
    );

    // Absolute point mode (Windows): small jitter around anchor stays inside deadzone.
    let point_token = source.token();
    state.arm_foreground(point_token.generation);
    for (x, y) in [(500, 300), (502, 301), (498, 299), (505, 304)] {
        state.record_motion_point(x, y);
    }
    point_token
        .check()
        .expect("sub-deadzone pointer jitter must not cancel foreground control");
    state.record_motion_point(500 + MOTION_DEADZONE_PX, 300);
    assert_eq!(
        source.reason_for(point_token.generation),
        CancelReason::UserInput
    );
}
