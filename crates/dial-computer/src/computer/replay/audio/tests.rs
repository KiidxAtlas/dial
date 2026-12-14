use super::{Failure, process};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;

#[test]
fn only_permission_exit_stops_retries() {
    for code in [77, 70] {
        let child = Command::new("/bin/sh")
            .args(["-c", &format!("exit {code}")])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let error =
            process::pump(child, &AtomicBool::new(false), "test", |_| panic!()).unwrap_err();
        assert_eq!(matches!(error, Failure::Denied), code == 77);
    }
}
