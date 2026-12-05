//! Run against two explicitly supplied executables, not a Cargo-built stand-in.
use super::*;
use dial::storage::session::Session as Journal;
use dial_client::{Client, Launch};
use std::path::Path;

fn launch(candidate: &Path, env: &Env, provider: &Server, session: Option<&str>) -> Client {
    let mut worker = Launch::new(candidate)
        .current_dir(env.project.path())
        .env("DIAL_HOME", env.home.path())
        .env("DIAL_NO_BROWSER", "1")
        .args([
            "--endpoint",
            &provider.url,
            "--model",
            "scripted",
            "--sandbox",
            "off",
        ]);
    if let Some(id) = session {
        worker = worker.args(["--session-id", id]);
    }
    Client::connect(&worker, Duration::from_secs(30)).unwrap()
}

// A copy or hard link under another filename is not a rollback. Identify bytes before either
// executable can touch the fixture home; signature verification belongs to the installer.
fn rollback_hashes(candidate: &Path, legacy: &Path) -> anyhow::Result<(String, String)> {
    use dial::runtime::fingerprint::sha256_file;
    let candidate = sha256_file(candidate)?;
    let legacy = sha256_file(legacy)?;
    anyhow::ensure!(
        candidate != legacy,
        "candidate and rollback executables have identical bytes"
    );
    Ok((candidate, legacy))
}

#[test]
fn rollback_requires_distinct_executable_contents() {
    let root = tempfile::tempdir().unwrap();
    let a = root.path().join("candidate");
    let b = root.path().join("previous");
    std::fs::write(&a, b"abc").unwrap();
    std::fs::copy(&a, &b).unwrap();
    assert!(
        rollback_hashes(&a, &b)
            .unwrap_err()
            .to_string()
            .contains("identical bytes")
    );
    std::fs::write(&b, b"").unwrap();
    let (current, previous) = rollback_hashes(&a, &b).unwrap();
    assert_eq!(
        current,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        previous,
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

/// A future-schema journal in a disposable project must survive rollback byte-for-byte,
/// including a torn tail that a compatible writer would otherwise be entitled to repair.
#[test]
#[ignore = "requires a signature-verified prior DIAL_ROLLBACK_BIN and DIAL_ROLLBACK_SHA256"]
fn prior_binary_refuses_future_journal_without_repair_or_fallback() {
    let prior = std::fs::canonicalize(std::env::var_os("DIAL_ROLLBACK_BIN").unwrap()).unwrap();
    let hash = || dial::runtime::fingerprint::sha256_file(&prior).unwrap();
    let expected = std::env::var("DIAL_ROLLBACK_SHA256").unwrap();
    assert_eq!(hash(), expected);
    let env = Env::new();
    let layout =
        dial::config::paths::Layout::with_user_dir(env.project.path(), env.home.path().into())
            .unwrap();
    let dir = layout.sessions_dir();
    let provider = Server::new(vec![text("prior-control-reply")]);
    let invoke = |args: &[&str]| {
        Command::new(&prior)
            .current_dir(env.project.path())
            .env("DIAL_HOME", env.home.path())
            .env_remove("DIAL_SUBSCRIPTION_AUTH_HOME")
            .env("DIAL_NO_BROWSER", "1")
            .args(["--endpoint", &provider.url, "--model", "scripted"])
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let control = invoke(&["-p", "Create a prior-format journal"]);
    assert!(
        control.status.success(),
        "{}",
        String::from_utf8_lossy(&control.stderr)
    );
    let journals = || {
        std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|ext| ext == "jsonl"))
            .collect::<Vec<_>>()
    };
    let [journal]: [_; 1] = journals().try_into().unwrap();
    let original = std::fs::read(&journal).unwrap();
    let split = original.iter().position(|b| *b == b'\n').unwrap();
    let mut header: Value = serde_json::from_slice(&original[..split]).unwrap();
    let id = header["id"].as_str().unwrap().to_owned();
    header["schema_version"] = json!(u32::MAX);
    let mut bytes = serde_json::to_vec(&header).unwrap();
    bytes.extend_from_slice(&original[split..]);
    bytes.extend_from_slice(b"\n{\"type\":");
    std::fs::write(&journal, &bytes).unwrap();
    let output = invoke(&["-r", &id, "-p", "must not send"]);
    let error = String::from_utf8_lossy(&output.stderr);
    // The prior CLI omits future schemas from its catalogue, so exact resume can refuse
    // during lookup rather than when the writer checks the header.
    assert!(
        !output.status.success()
            && ((error.contains("newer") && error.contains("update Dial"))
                || error.contains(&format!("no session in this project starts with {id:?}"))),
        "{error}"
    );
    assert_eq!(std::fs::read(&journal).unwrap(), bytes);
    assert_eq!(journals(), [journal]);
    assert_eq!(
        provider.requests.lock().len(),
        1,
        "refusal must not send a second prompt"
    );
    assert_eq!(hash(), expected);
}

/// Exercise an actual older executable, not a simulated journal append. The caller supplies
/// the rollback artifact; this test must never discover a user installation implicitly.
#[test]
#[ignore = "requires DIAL_CANDIDATE_BIN and DIAL_ROLLBACK_BIN pointing to exact executables"]
fn legacy_binary_continues_candidate_journal_and_candidate_recovers_original_receipt() {
    let artifact = |key| std::fs::canonicalize(std::env::var_os(key).expect(key)).expect(key);
    let candidate = artifact("DIAL_CANDIDATE_BIN");
    let legacy = artifact("DIAL_ROLLBACK_BIN");
    let (current, previous) = rollback_hashes(&candidate, &legacy).unwrap();
    assert_eq!(
        current,
        std::env::var("DIAL_CANDIDATE_SHA256").expect("verified candidate executable digest")
    );
    assert_eq!(
        previous,
        std::env::var("DIAL_ROLLBACK_SHA256").expect("verified prior executable digest")
    );
    eprintln!(
        "rollback fixture on {}-{}: candidate={current} prior={previous}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let env = Env::new();
    let provider = Server::new(vec![
        text("candidate-history-marker"),
        text("legacy-reply-marker"),
    ]);
    let wait = Duration::from_secs(30);
    let start = |session: Option<&str>| launch(&candidate, &env, &provider, session);
    let mut client = start(None);
    let session = client.ready().session_id.clone();
    client
        .call("send", json!({"text":"Candidate turn"}), wait)
        .unwrap();
    assert!(client.shutdown(wait).unwrap().success());
    let layout =
        dial::config::paths::Layout::with_user_dir(env.project.path(), env.home.path().into())
            .unwrap();
    let path = std::fs::read_dir(layout.sessions_dir())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_stem().unwrap().to_string_lossy().ends_with(&session))
        .unwrap();
    let original = std::fs::read(&path).unwrap();
    let receipt = Journal::read(&path).unwrap().latest_run().unwrap();
    assert!(receipt.terminal.is_some());
    let output = Command::new(&legacy)
        .current_dir(env.project.path())
        .env("DIAL_HOME", env.home.path())
        .env_remove("DIAL_SUBSCRIPTION_AUTH_HOME")
        .env("DIAL_NO_BROWSER", "1")
        .args([
            "-r",
            &session,
            "-p",
            "Continue after rollback",
            "--endpoint",
            &provider.url,
            "--model",
            "scripted",
        ])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "legacy writer failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("legacy-reply-marker"));
    let after = std::fs::read(&path).unwrap();
    assert!(after.starts_with(&original) && after.len() > original.len());
    assert!(
        provider.requests.lock()[1]["messages"]
            .to_string()
            .contains("candidate-history-marker")
    );
    for _ in 0..2 {
        let mut client = start(Some(&session));
        assert_eq!(client.ready().session_id, session);
        let history = client
            .call("messages", json!({}), wait)
            .unwrap()
            .to_string();
        assert!(
            history.contains("candidate-history-marker") && history.contains("legacy-reply-marker")
        );
        let original_receipt = Journal::read(&path)
            .unwrap()
            .lookup_run(&receipt.run_id)
            .unwrap()
            .unwrap();
        assert_eq!(original_receipt.terminal, receipt.terminal);
        assert!(client.shutdown(wait).unwrap().success());
        assert_eq!(std::fs::read(&path).unwrap(), after);
    }
    assert_eq!(
        provider.requests.lock().len(),
        2,
        "recovery must not repeat either turn"
    );
    assert_eq!(
        rollback_hashes(&candidate, &legacy).unwrap(),
        (current, previous),
        "release executables changed during rollback"
    );
}
