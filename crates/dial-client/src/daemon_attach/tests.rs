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
