use super::*;
use dial_protocol::CapabilityState;
use std::fs;

#[test]
fn probe_populates_os_arch_and_pty() {
    let caps = probe();
    assert_eq!(caps.os, env::consts::OS);
    assert_eq!(caps.arch, env::consts::ARCH);
    assert_eq!(caps.pty.state, CapabilityState::Available);
    assert!(caps.pty.backend.is_some());
}

#[test]
fn learn_plugin_probe_detects_plugin_in_directory() {
    let dir = tempfile::tempdir().unwrap();
    let missing = probe_learn_plugin(&[dir.path().to_path_buf()]);
    // If dial-learn is not globally on PATH, it reports RequiresSetup with a hint.
    if binary_on_path("dial-learn").is_none() {
        assert_eq!(missing.state, CapabilityState::RequiresSetup);
        assert!(missing.remediation.is_some());
    }

    let bin_name = if cfg!(windows) {
        "dial-learn.exe"
    } else {
        "dial-learn"
    };
    let bin = dir.path().join(bin_name);
    fs::write(&bin, b"stub").unwrap();
    let found = probe_learn_plugin(&[dir.path().to_path_buf()]);
    assert_eq!(found.state, CapabilityState::Available);
    assert_eq!(
        found.backend.as_deref(),
        Some(bin.to_string_lossy().as_ref())
    );
}
