use super::{parse_schedule_add, schedule_log};

#[test]
fn slash_schedule_normalizes_permissions_and_preserves_quoted_prompt() {
    let entry = parse_schedule_add(
        r#"--every 1h --allow read,edit --allow bash --id review "review the project""#,
    )
    .unwrap();
    entry.validate().unwrap();
    assert_eq!(entry.id, "review");
    assert_eq!(entry.prompt, "review the project");
    assert_eq!(entry.allow, ["read", "edit", "bash"]);
    assert_eq!(entry.approval, "readonly");
    assert_eq!(entry.access_description(), "read-only + read,edit,bash");
    let auto = parse_schedule_add("--every 1h --yes review").unwrap();
    assert_eq!(auto.approval, "auto");
    assert_eq!(
        parse_schedule_add("--every 1h -- --yes is prompt text")
            .unwrap()
            .prompt,
        "--yes is prompt text"
    );
    let mut morning = parse_schedule_add("--at 8am --at 18:30 --days weekdays brief me").unwrap();
    morning.id = "brief".into();
    morning.validate().unwrap();
    assert_eq!(morning.at, ["08:00", "18:30"]);
    assert_eq!(morning.days, ["mon", "tue", "wed", "thu", "fri"]);
    assert_eq!(morning.prompt, "brief me");
    // Days alone are not a trigger; the store refuses them when saving.
    let mut days_only = parse_schedule_add("--days weekdays brief me").unwrap();
    days_only.id = "brief".into();
    assert!(days_only.validate().is_err());
}

#[test]
fn slash_schedule_rejects_incomplete_or_invalid_arguments() {
    for bad in [
        "--allow",
        "--every nope review",
        "--allow edit, review",
        "\"unterminated",
        "--at 8:61 review",
    ] {
        assert!(parse_schedule_add(bad).is_err(), "{bad}");
    }
}

#[test]
fn slash_schedule_log_reads_only_a_valid_schedule_id() {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout =
        crate::config::paths::Layout::with_user_dir(project.path(), home.path().to_path_buf())
            .unwrap();
    let store = crate::schedule::Store::new(&layout).unwrap();
    let logs = layout.state_dir.join("schedule-logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("nightly.log"), "ran once\n").unwrap();
    // A `.log` file outside the log directory, reachable only through path syntax in the id.
    std::fs::write(layout.state_dir.join("private.log"), "not a schedule log").unwrap();

    assert_eq!(schedule_log(&store, "nightly").unwrap(), "ran once\n");
    assert_eq!(
        schedule_log(&store, "never-ran").unwrap(),
        "No runs logged for never-ran."
    );
    for id in ["../private", "nightly/../../private", "a b", ""] {
        let error = schedule_log(&store, id).unwrap_err();
        assert!(format!("{error:#}").contains("invalid schedule id"), "{id}");
    }
    // A log that exists but cannot be read as text is reported, not shown as "no runs".
    std::fs::create_dir(logs.join("broken.log")).unwrap();
    assert!(schedule_log(&store, "broken").is_err());
}
