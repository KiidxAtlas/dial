use super::*;
use std::time::{Duration, Instant};

#[test]
fn supervisor_spawns_tracks_delivers_and_evicts() {
    let mut sup: Supervisor<u32> = Supervisor::new("job", 2, 2);
    let id1 = sup.spawn(|_| 41).expect("spawn 1");
    let id2 = sup.spawn(|_| 42).expect("spawn 2");
    assert_eq!(id1, "job-1");
    assert_eq!(id2, "job-2");

    let deadline = Instant::now() + Duration::from_secs(2);
    while sup.running_count() > 0 && Instant::now() < deadline {
        sup.pump();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(sup.running_count(), 0);
    assert!(sup.has_undelivered());

    // Retention limit is 2 and neither is delivered yet.
    assert!(matches!(
        sup.spawn(|_| 43),
        Err(SpawnError::RetentionLimitReached { max_retained: 2 })
    ));

    assert!(sup.mark_delivered(&id1));
    let id3 = sup.spawn(|_| 43).expect("spawn 3 after delivery");
    assert_eq!(id3, "job-3");
    assert!(!sup.contains(&id1));
}

#[test]
fn parent_scope_cancellation_propagates_to_supervised_jobs() {
    let parent = Scope::root();
    let mut sup: Supervisor<bool> =
        Supervisor::new("cancel", 2, 4).with_parent_scope(parent.clone());
    let (tx, rx) = mpsc::channel();
    let _id = sup
        .spawn(move |scope| {
            let _ = tx.send(());
            let deadline = Instant::now() + Duration::from_secs(2);
            while !scope.is_cancelled() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            scope.is_cancelled()
        })
        .expect("spawn");
    rx.recv_timeout(Duration::from_secs(1)).expect("started");
    parent.cancel();

    let deadline = Instant::now() + Duration::from_secs(2);
    while sup.running_count() > 0 && Instant::now() < deadline {
        sup.pump();
        std::thread::sleep(Duration::from_millis(5));
    }
    let job = sup.iter().next().expect("job");
    assert_eq!(job.outcome(), Some(&Outcome::Completed(true)));
}
