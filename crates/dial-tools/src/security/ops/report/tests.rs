use super::*;
use crate::config::types::Config;
use crate::security::{contracts, ops, sarif};

fn stored(status: ScanStatus) -> (tempfile::TempDir, Config, Store, Scan) {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(repo.join("src/a.rs"), "fn main() {}\n").unwrap();
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(init.success());
    let config = Config {
        user_dir: dir.path().join("user"),
        project_root: repo,
        ..Config::default()
    };
    let env = ops::Env::from_config(&config);
    let store = ops::open_store(&env).unwrap();
    let result = |level: &str, title: &str| {
        json!({"ruleId": title, "level": level, "message": {"text": title},
            "locations": [{"physicalLocation": {
                "artifactLocation": {"uri": "src/a.rs"}, "region": {"startLine": 7}}}]})
    };
    let log = json!({"version": "2.1.0", "runs": [{
        "tool": {"driver": {"name": "t"}},
        "results": [result("note", "minor"), result("error", "major")]}]});
    let log = sarif::parse_log(&log.to_string()).unwrap();
    let mut scan = sarif::import(
        &log,
        &config.project_root,
        store.project_key(),
        &contracts::new_scan_id(),
        "2026-01-01T00:00:00Z",
    )
    .unwrap();
    scan.status = status;
    scan.not_reviewed = vec!["src/b.rs: review failed: offline".into()];
    store.save_scan(&scan).unwrap();
    (dir, config, store, scan)
}

#[test]
fn a_report_leads_with_severity_and_keeps_what_was_not_reviewed() {
    let (_dir, config, store, scan) = stored(ScanStatus::Partial);
    let env = ops::Env::from_config(&config);
    let value = ops::scan_report(&env, &scan.id).unwrap();
    assert_eq!(value["findings"][0]["title"], "major");
    let place = |value: &Value| value["findings"][0]["locations"][0].clone();
    assert_eq!(
        place(&value),
        json!({"path": "src/a.rs", "project_path": "src/a.rs", "line": 7})
    );
    for (folder, expected) in [("src", json!("a.rs")), ("other", Value::Null)] {
        let folder = config.project_root.join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let opened = report(&store, &scan, &folder);
        assert_eq!(place(&opened)["project_path"], expected);
    }
    assert_eq!(
        value["not_reviewed"],
        json!(["src/b.rs: review failed: offline"])
    );
    assert_eq!(value["scan"]["open"], 2);
    assert_eq!(value["scan"]["interrupted"], false);

    let id = value["findings"][0]["id"].as_str().unwrap().to_owned();
    let args = json!({"scan": scan.id, "finding": id, "status": "fixed"});
    ops::run(&env, "disposition", &args, None).unwrap();
    let listed = ops::scan_list(&env).unwrap();
    assert_eq!(listed[0]["findings"], 2);
    assert_eq!(listed[0]["open"], 1);

    let text = ops::run(&env, "show", &json!({"scan": scan.id}), None).unwrap();
    assert!(text.find("major") < text.find("minor"), "{text}");
    assert!(
        text.contains("src/a.rs:7") && text.contains("Not reviewed: 1"),
        "{text}"
    );
}

#[test]
fn a_running_scan_without_its_process_is_interrupted() {
    let (_dir, _config, store, scan) = stored(ScanStatus::Running);
    assert_eq!(summary(&store, &scan)["interrupted"], true);
    let claim = store.claim_scan(&scan.id).unwrap();
    assert_eq!(summary(&store, &scan)["interrupted"], false);
    drop(claim);
}
