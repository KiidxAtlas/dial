use super::*;

fn scratch() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

#[test]
fn invocation_writes_script_and_names_host_argument() {
    let dir = scratch();
    let (program, args) = invocation(dir.path(), "echo hi\n").unwrap();
    assert_eq!(program, host_exe().unwrap());
    assert_eq!(args[0], HOST_ARG);
    let path = PathBuf::from(&args[1]);
    assert_eq!(path.parent(), Some(dir.path()));
    assert!(
        path.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with(SCRIPT_PREFIX)
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "echo hi\n");
}

#[test]
fn invocation_never_reuses_a_script_path() {
    let dir = scratch();
    let (_, a) = invocation(dir.path(), "a").unwrap();
    let (_, b) = invocation(dir.path(), "b").unwrap();
    assert_ne!(a[1], b[1]);
}

#[test]
fn host_exe_honours_override() {
    if !crate::tools::testkit::in_env_subprocess(
        "embedded_shell::tests::host_exe_honours_override",
        &[(HOST_EXE_ENV, "/opt/dial-host")],
    ) {
        return;
    }
    assert_eq!(host_exe().unwrap(), PathBuf::from("/opt/dial-host"));
}

#[cfg(feature = "embedded-shell")]
#[test]
fn run_host_reports_missing_script_as_usage_error() {
    let dir = scratch();
    assert_eq!(run_host(&dir.path().join("missing.sh")), 2);
}

#[cfg(feature = "embedded-shell")]
#[test]
fn host_runs_pipeline_and_returns_its_status() {
    let dir = scratch();
    let script = dir.path().join("pipeline.sh");
    fs::write(&script, "printf 'hello\\n' | grep -q hello && exit 23").unwrap();
    assert_eq!(run_host(&script), 23);
}

#[cfg(all(unix, feature = "embedded-shell"))]
#[test]
fn managed_host_stops_when_its_direct_parent_exits() {
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    use std::time::{Duration, Instant};

    const ROLE: &str = "DIAL_TEST_SHELL_OWNER_ROLE";
    let script = Path::new("dial-shell-test.sh");
    let mut helper = Command::new(std::env::current_exe().unwrap());
    helper.args([
        "--exact",
        "embedded_shell::tests::managed_host_stops_when_its_direct_parent_exits",
    ]);
    match std::env::var(ROLE).as_deref() {
        Ok("host") => std::process::exit(run_host(script)),
        Ok("owner") => {
            let mut host = helper.env(ROLE, "host").process_group(0).spawn().unwrap();
            fs::write("pid", host.id().to_string()).unwrap();
            host.wait().unwrap();
            return;
        }
        _ => {}
    }
    let dir = scratch();
    fs::write(dir.path().join(script), "echo ready > ready; /bin/sleep 8").unwrap();
    let mut owner = helper
        .env(ROLE, "owner")
        .current_dir(dir.path())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !dir.path().join("ready").exists() || !dir.path().join("pid").exists() {
        assert!(start.elapsed() < Duration::from_secs(4));
        std::thread::sleep(Duration::from_millis(25));
    }
    let pid = fs::read_to_string(dir.path().join("pid")).unwrap();
    let pid = pid.trim().parse().unwrap();
    assert!(crate::platform::process::is_group_leader(pid));
    let mut pipe = owner.stdout.take().unwrap();
    let (closed, eof) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = closed.send(std::io::copy(&mut pipe, &mut std::io::sink()));
    });
    // Both host and external child inherit stdout. Check EOF rather than PID
    // disappearance: a container init might not reap an orphan immediately.
    assert!(eof.recv_timeout(Duration::from_millis(1200)).is_err());
    owner.kill().unwrap();
    owner.wait().unwrap();
    eof.recv_timeout(Duration::from_secs(4)).unwrap().unwrap();
}

#[test]
fn discard_script_removes_only_dial_script_files() {
    let dir = scratch();
    let (_, args) = invocation(dir.path(), "echo hi").unwrap();
    let path = PathBuf::from(&args[1]);
    assert!(path.exists());
    // A sandbox launcher may put other arguments before the host command line.
    discard_script(["bwrap", "--x"].map(String::from).into_iter().chain(args));
    assert!(!path.exists());

    let other = dir.path().join("keep.sh");
    fs::write(&other, "x").unwrap();
    discard_script([HOST_ARG.to_owned(), other.display().to_string()]);
    assert!(other.exists());
}

#[test]
fn saved_exports_keep_only_allowed_changes_against_the_inherited_baseline() {
    // A CI runner exports far more than the 128-entry state budget; only the shell's own
    // allowed changes are kept.
    let inherited: std::collections::BTreeMap<String, String> = (0..300)
        .map(|i| (format!("CI_VAR_{i}"), format!("value-{i}")))
        .collect();
    let exported = inherited.clone().into_iter().chain([
        ("CI_VAR_0".to_owned(), "changed".to_owned()),
        ("NAMED_VAR".to_owned(), "kept".to_owned()),
        ("GITHUB_TOKEN".to_owned(), "secret".to_owned()),
        ("HOME".to_owned(), "/elsewhere".to_owned()),
    ]);

    let delta = state::changed_exports(exported, &inherited);
    assert_eq!(
        delta.keys().map(String::as_str).collect::<Vec<_>>(),
        ["CI_VAR_0", "NAMED_VAR"]
    );
    assert_eq!(delta["CI_VAR_0"], "changed");
    let saved = state::State {
        schema_version: 1,
        completed: true,
        cwd: PathBuf::from("/"),
        exported: delta,
    };
    assert!(saved.validate().is_ok());
}

#[test]
fn only_cargo_test_harnesses_are_refused_as_hosts() {
    for (path, is_test) in [
        ("/t/debug/deps/dial_tools-0123456789abcdef", true),
        (
            "/t/debug/build/dial-tools/0123456789abcdef/out/dial_tools-0123456789abcdef",
            true,
        ),
        ("/t/debug/build/dial/0123456789abcdef/out/dial", false),
        ("/opt/out/dial-0123456789abcdef", false),
        ("/t/debug/dial", false),
        ("/t/debug/deps/dial", false),
        ("/opt/dial-host", false),
    ] {
        assert_eq!(is_test_binary(Path::new(path)), is_test, "{path}");
    }
}
