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

#[test]
fn daemon_state_dispatches_leases_pools_and_stop() {
    use dial_protocol::{DaemonPoolKind, DaemonRequest, DaemonResponse};

    let info = DaemonInfo {
        pid: 77,
        build_rev: "rev1".into(),
        protocol_version: PROTOCOL_VERSION,
        endpoint: PathBuf::from("/tmp/test-diald.sock"),
        started_at_epoch: 1_700_000_000,
        idle_timeout_secs: 60,
    };
    let mut state = DaemonState::new(info);
    assert!(state.is_idle());

    let (resp, stop) = state.handle_request(DaemonRequest::Ping);
    assert!(!stop);
    assert_eq!(
        resp,
        DaemonResponse::Pong {
            pid: 77,
            protocol_version: PROTOCOL_VERSION,
        }
    );

    let (resp, _) = state.handle_request(DaemonRequest::Attach {
        session_id: "s1".into(),
        client_id: "c1".into(),
        role: AttachRole::Writer,
    });
    assert!(
        matches!(resp, DaemonResponse::Lease(ref l) if l.writer_client_id.as_deref() == Some("c1"))
    );
    assert!(!state.is_idle());

    let (resp, _) = state.handle_request(DaemonRequest::PoolAcquire {
        workspace_root: PathBuf::from("/repo"),
        kind: DaemonPoolKind::Scheduler,
        client_id: "c1".into(),
    });
    assert_eq!(
        resp,
        DaemonResponse::PoolAcquired {
            newly_opened: true,
            ref_count: 1,
        }
    );

    state.disconnect_client("c1");
    assert!(state.is_idle());

    let (resp, stop) = state.handle_request(DaemonRequest::Stop);
    assert!(stop);
    assert_eq!(resp, DaemonResponse::Stopping);
}

#[cfg(unix)]
#[test]
fn daemon_server_serves_unix_ipc_and_stops_cleanly() {
    use dial_protocol::{DaemonPoolKind, DaemonRequest, DaemonResponse};
    use std::sync::mpsc;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let endpoint = dir.path().join("run").join("diald.sock");
    let lock = DaemonLockfile::for_dial_home(dir.path());
    let info = DaemonInfo {
        pid: std::process::id(),
        build_rev: "test-rev".into(),
        protocol_version: PROTOCOL_VERSION,
        endpoint: endpoint.clone(),
        started_at_epoch: 1_700_000_000,
        idle_timeout_secs: 0,
    };
    let server = DaemonServer::bind(info.clone(), lock.clone()).unwrap();
    let (ready_tx, ready_rx) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        server
            .run(|bound| {
                let _ = ready_tx.send(bound.clone());
            })
            .unwrap();
    });

    let bound = ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(bound, info);

    let pong = send_request(&endpoint, &DaemonRequest::Ping).unwrap();
    assert_eq!(
        pong,
        DaemonResponse::Pong {
            pid: std::process::id(),
            protocol_version: PROTOCOL_VERSION,
        }
    );

    // Attach + pool acquire on one short-lived connection; disconnecting releases both.
    let lease = send_request(
        &endpoint,
        &DaemonRequest::Attach {
            session_id: "sess-ipc".into(),
            client_id: "cli-1".into(),
            role: AttachRole::Writer,
        },
    )
    .unwrap();
    assert!(
        matches!(lease, DaemonResponse::Lease(ref l) if l.writer_client_id.as_deref() == Some("cli-1"))
    );

    let pool = send_request(
        &endpoint,
        &DaemonRequest::PoolAcquire {
            workspace_root: dir.path().to_path_buf(),
            kind: DaemonPoolKind::Scheduler,
            client_id: "cli-1".into(),
        },
    )
    .unwrap();
    assert_eq!(
        pool,
        DaemonResponse::PoolAcquired {
            newly_opened: true,
            ref_count: 1,
        }
    );

    let stopping = send_request(&endpoint, &DaemonRequest::Stop).unwrap();
    assert_eq!(stopping, DaemonResponse::Stopping);

    thread.join().unwrap();
    assert!(!endpoint.exists(), "socket should be removed on shutdown");
    assert!(
        lock.read().unwrap().is_none(),
        "lockfile should be removed on shutdown"
    );
}
