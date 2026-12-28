use super::*;
use std::thread;

#[test]
fn steering_channel_delivers_fifo_directives_and_tracks_sequence() {
    let channel = SteeringChannel::new();
    assert!(!channel.has_pending());
    assert_eq!(channel.sequence(), 0);

    let seq1 = channel.push(SteeringDirective::Redirect {
        instruction: "Actually click Cancel instead".into(),
        source: SteeringSource::Voice,
    });
    let seq2 = channel.push(SteeringDirective::Pause {
        reason: Some("checking form".into()),
    });
    assert_eq!(seq1, 1);
    assert_eq!(seq2, 2);
    assert!(channel.has_pending());
    assert_eq!(channel.pending_count(), 2);

    let drained = channel.drain();
    assert_eq!(drained.len(), 2);
    assert!(matches!(
        &drained[0],
        SteeringDirective::Redirect {
            instruction,
            source: SteeringSource::Voice
        } if instruction == "Actually click Cancel instead"
    ));
    assert!(matches!(&drained[1], SteeringDirective::Pause { .. }));
    assert!(!channel.has_pending());
}

#[test]
fn steering_channel_wakes_waiter_immediately() {
    let channel = SteeringChannel::new();
    let sender = channel.clone();
    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(15));
        sender.push(SteeringDirective::ApproveRisk { step_id: 7 });
    });

    let items = channel.wait_for_directives(Duration::from_secs(2));
    handle.join().expect("sender thread");
    assert_eq!(items, vec![SteeringDirective::ApproveRisk { step_id: 7 }]);
}

#[test]
fn active_steering_guard_registers_and_clears_on_drop() {
    let channel = SteeringChannel::new();
    {
        let _guard = ActiveSteeringGuard::register(channel.clone());
        assert!(try_steer_active(SteeringDirective::Resume));
        assert_eq!(channel.drain(), vec![SteeringDirective::Resume]);
    }
    assert!(active_channel().is_none());
    assert!(!try_steer_active(SteeringDirective::Resume));
}
