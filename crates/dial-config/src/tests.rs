use super::*;
use std::fs;
use std::path::Path;

#[test]
fn daemon_config_defaults_and_paths() {
    let cfg = DaemonConfig::default();
    assert!(cfg.enabled);
    assert_eq!(cfg.idle_timeout_secs, 1800);
    assert_eq!(
        DaemonConfig::default_socket_path(Path::new("/tmp/dial-home")),
        Path::new("/tmp/dial-home/run/diald.sock")
    );
}

#[test]
fn plugin_paths_resolves_dial_learn_binary() {
    let dir = tempfile::tempdir().unwrap();
    let paths = PluginPaths::from_dirs(vec![dir.path().to_path_buf()]);
    assert!(paths.resolve("learn").is_none());

    let name = if cfg!(windows) {
        "dial-learn.exe"
    } else {
        "dial-learn"
    };
    let bin = dir.path().join(name);
    fs::write(&bin, b"#!/bin/sh\n").unwrap();
    assert_eq!(paths.resolve("learn").as_deref(), Some(bin.as_path()));
}
