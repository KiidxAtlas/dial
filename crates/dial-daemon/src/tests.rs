use super::*;
use dial_protocol::{AttachRole, DaemonInfo, LeaseTransferMode, PROTOCOL_VERSION};
use std::path::PathBuf;

#[test]
fn session_hub_enforces_single_writer_and_clean_handoff() {
    let mut hub = SessionHub::new();

    // Desktop attaches as writer, CLI attaches as observer.
    let s1 = hub.attach("sess-1", "desktop", AttachRole::Writer).unwrap();
    assert_eq!(s1.writer_client_id.as_deref(), Some("desktop"));
    assert_eq!(s1.observer_count, 0);

    // Second writer is refused until transferred or released.
    assert_eq!(
        hub.attach("sess-1", "cli", AttachRole::Writer),
        Err(LeaseError::LeaseHeld {
            holder: "desktop".into()
        })
    );

    let s2 = hub.attach("sess-1", "cli", AttachRole::Observer).unwrap();
    assert_eq!(s2.observer_count, 1);

    // While a turn is running, IfIdle refuses; Force transfers cleanly.
    hub.set_turn_running("sess-1", true);
    assert_eq!(
        hub.claim_writer("sess-1", "cli", LeaseTransferMode::IfIdle),
        Err(LeaseError::TurnActive {
            holder: "desktop".into()
        })
    );

    hub.set_turn_running("sess-1", false);
    let s3 = hub
        .claim_writer("sess-1", "cli", LeaseTransferMode::IfIdle)
        .unwrap();
    assert_eq!(s3.writer_client_id.as_deref(), Some("cli"));
    assert_eq!(s3.observer_count, 1);

    // Detaching releases leases and cleans up empty sessions.
    hub.detach_client_all("cli");
    assert_eq!(hub.snapshot("sess-1").unwrap().writer_client_id, None);
    hub.detach_client_all("desktop");
    assert_eq!(hub.active_session_count(), 0);
}

#[test]
fn warm_pool_registry_ref_counts_and_drains_on_last_disconnect() {
    let mut pools = WarmPoolRegistry::new();
    let lsp = WarmPoolKey::new("/repo", WarmPoolKind::Lsp);
    assert!(pools.acquire(lsp.clone(), "desktop"));
    assert!(!pools.acquire(lsp.clone(), "cli"));
    assert_eq!(pools.ref_count(&lsp), 2);

    assert!(pools.release_client("desktop").is_empty());
    assert_eq!(pools.ref_count(&lsp), 1);

    let drained = pools.release_client("cli");
    assert_eq!(drained, vec![lsp]);
    assert_eq!(pools.active_pools(), 0);
}

#[test]
fn lockfile_round_trips_and_detects_upgrade_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    let lock = DaemonLockfile::for_dial_home(dir.path());
    assert!(lock.read().unwrap().is_none());

    let info = DaemonInfo {
        pid: 4242,
        build_rev: "abc1234".into(),
        protocol_version: PROTOCOL_VERSION,
        endpoint: PathBuf::from("/tmp/diald.sock"),
        started_at_epoch: 1_700_000_000,
        idle_timeout_secs: 1800,
    };
    lock.write_atomic(&info).unwrap();
    let read_back = lock.read().unwrap().unwrap();
    assert_eq!(read_back, info);

    assert_eq!(
        DaemonLockfile::check_compatibility(&read_back, "abc1234", PROTOCOL_VERSION),
        LockCompatibility::Compatible
    );
    assert_eq!(
        DaemonLockfile::check_compatibility(&read_back, "def5678", PROTOCOL_VERSION),
        LockCompatibility::BuildRevisionMismatch {
            running: "abc1234".into(),
            expected: "def5678".into(),
        }
    );
    assert!(!lock.remove_if_owned(9999).unwrap());
    assert!(lock.remove_if_owned(4242).unwrap());
    assert!(lock.read().unwrap().is_none());
}
