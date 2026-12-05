use super::*;

#[test]
fn review_receives_the_staged_diff_and_leaves_it_unchanged() {
    let env = Env::new();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(env.project.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    };
    git(&["init", "--quiet"]);
    // Dial reserves a session Cargo lease here even when the review never builds anything.
    std::fs::write(
        env.project.path().join(".git/info/exclude"),
        "/.tmp/cargo-target/\n",
    )
    .unwrap();
    let change = "review-boundary-37926";
    let file = env.project.path().join("change.txt");
    std::fs::write(&file, change).unwrap();
    git(&["add", "change.txt"]);
    let staged = git(&["diff", "--cached"]);
    let status = git(&["status", "--porcelain"]);
    let server = Server::new(vec![text(
        r#"{"verdict":"no_findings","summary":"No defect in this fixture.","findings":[]}"#,
    )]);
    let out = env.run_args(
        &server,
        &["review", "--output-format", "json", "check the fixture"],
        "",
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["ok"], true);
    let report = result["text"].as_str().unwrap();
    assert!(report.starts_with("Target uncommitted:"), "{report}");
    assert!(server.requests.lock().iter().any(|r| {
        let messages = r["messages"].to_string();
        messages.contains(change)
            && messages.contains("IMMUTABLE DIFF:")
            && messages.contains("check the fixture")
    }));
    assert_eq!(git(&["diff", "--cached"]), staged);
    assert_eq!(git(&["status", "--porcelain"]), status);
    assert_eq!(std::fs::read_to_string(file).unwrap(), change);
}
