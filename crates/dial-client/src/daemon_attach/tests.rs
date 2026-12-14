use super::*;
use std::path::PathBuf;

#[test]
fn probe_daemon_handles_disabled_missing_ready_and_version_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        probe_daemon(dir.path(), false, "rev1"),
        DaemonAttachStatus::Disabled
    );
    assert_eq!(
        probe_daemon(dir.path(), true, "rev1"),
        DaemonAttachStatus::NotRunning
    );

    let run_dir = dir.path().join("run");
    fs::create_dir_all(&run_dir).unwrap();
    let info = DaemonInfo {
        pid: 1234,
        build_rev: "rev1".into(),
        protocol_version: PROTOCOL_VERSION,
        endpoint: PathBuf::from("/tmp/diald.sock"),
        started_at_epoch: 100,
        idle_timeout_secs: 1800,
    };
    fs::write(
        run_dir.join("diald.json"),
        serde_json::to_vec(&info).unwrap(),
    )
    .unwrap();

    assert_eq!(
        probe_daemon(dir.path(), true, "rev1"),
        DaemonAttachStatus::Ready(info.clone())
    );
    assert_eq!(
        probe_daemon(dir.path(), true, "rev2"),
        DaemonAttachStatus::VersionMismatch {
            running: info,
            expected_rev: "rev2".into(),
        }
    );
}

#[cfg(unix)]
#[test]
fn daemon_connection_round_trips_control_requests_over_unix_socket() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::thread;

    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("diald.sock");
    let listener = UnixListener::bind(&sock).unwrap();

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap() > 0 {
            let req: DaemonRequest = serde_json::from_str(line.trim()).unwrap();
            let resp = match req {
                DaemonRequest::Ping => DaemonResponse::Pong {
                    pid: 99,
                    protocol_version: PROTOCOL_VERSION,
                },
                DaemonRequest::Attach {
                    session_id,
                    client_id,
                    ..
                } => DaemonResponse::Lease(SessionLeaseState {
                    session_id,
                    writer_client_id: Some(client_id),
                    observer_count: 0,
                    turn_running: false,
                }),
                DaemonRequest::Stop => DaemonResponse::Stopping,
                _ => DaemonResponse::Error {
                    code: "unsupported".into(),
                    message: "unexpected op".into(),
                },
            };
            let encoded = serde_json::to_string(&resp).unwrap();
            writeln!(stream, "{encoded}").unwrap();
            stream.flush().unwrap();
            if matches!(resp, DaemonResponse::Stopping) {
                break;
            }
            line.clear();
        }
    });

    let mut conn = DaemonConnection::connect(&sock, Duration::from_secs(2)).unwrap();
    assert_eq!(conn.ping().unwrap(), (99, PROTOCOL_VERSION));
    let lease = conn.attach("s-1", "desktop", AttachRole::Writer).unwrap();
    assert_eq!(lease.writer_client_id.as_deref(), Some("desktop"));
    conn.stop().unwrap();
    server.join().unwrap();
}
