use super::*;
use std::time::{Duration, SystemTime};

const NOW: i64 = 1_800_000_000_000;

fn layout(root: &Path) -> Layout {
    let cwd = root.join("project");
    let user = root.join("user");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&user).unwrap();
    Layout::with_user_dir(&cwd, user).unwrap()
}

fn args() -> GcArgs {
    GcArgs::default()
}

fn set_age(path: &Path, age: Duration) {
    let when = SystemTime::now() - age;
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

#[test]
fn manifest_only_reference_keeps_parent_representations_and_reports_missing() {
    use crate::storage::artifact::ArtifactStore;
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let root = l.state_dir.join(ARTIFACTS_DIR);
    let store = ArtifactStore::new(&root).unwrap();
    let mut parents = Vec::new();
    let mut representations = Vec::new();
    for bytes in [b"parent".as_slice(), b"child".as_slice()] {
        let evidence = serde_json::from_value(serde_json::json!({
            "source":"file:///not-fetched", "location":{"kind":"whole"},
            "method":"read", "producer":"gc-test", "kind":"observation",
            "summary":"retained", "representation":{"media_type":"text/plain",
            "sha256":dial_core::sha256_hex(bytes)}, "limitations":[],
            "context":{"parents":parents}
        }))
        .unwrap();
        let citation = store.retain_evidence(&evidence, bytes).unwrap();
        representations.push(store.evidence_record(&citation).unwrap().representation_uri);
        parents = vec![citation];
    }
    fs::create_dir_all(l.sessions_dir()).unwrap();
    fs::write(l.sessions_dir().join("evidence.jsonl"), &parents[0]).unwrap();
    let scan = collect_references(&l).unwrap();
    assert_eq!(scan.refs.len(), 4);
    assert!(scan.missing.is_empty());
    let missing = representations[0].strip_prefix("artifact://").unwrap();
    fs::remove_file(root.join(missing)).unwrap();
    let scan = collect_references(&l).unwrap();
    assert_eq!(scan.missing, vec![missing.to_owned()]);
    assert_eq!(scan.refs.len(), 4);
}

fn write_session(layout: &Layout, file: &str, cwd: &str, age: Duration) -> PathBuf {
    let dir = layout.sessions_dir();
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(file);
    let header = serde_json::json!({"type": "session", "id": "x", "cwd": cwd});
    fs::write(&path, format!("{header}\n{{\"type\":\"message\"}}\n")).unwrap();
    set_age(&path, age);
    path
}

#[test]
fn default_selection_is_blobs_archive_wal_without_stale() {
    let s = select(&args());
    assert_eq!(
        s,
        Selection {
            stale: false,
            blobs: true,
            archive: true,
            wal: true,
            subagents: false,
            orphaned_projects: false,
        }
    );
}

#[test]
fn any_sweep_flag_selects_only_flagged_sweeps() {
    let mut a = args();
    a.stale = true;
    assert_eq!(
        select(&a),
        Selection {
            stale: true,
            blobs: false,
            archive: false,
            wal: false,
            subagents: false,
            orphaned_projects: false,
        }
    );
    let mut b = args();
    b.wal = true;
    assert_eq!(
        select(&b),
        Selection {
            stale: false,
            blobs: false,
            archive: false,
            wal: true,
            subagents: false,
            orphaned_projects: false,
        }
    );
}

#[test]
fn default_archive_retention_and_pruning_settings() {
    let s = applied_settings(&args());
    assert_eq!(s.cold_archive_after_days, 30);
    assert_eq!(s.retain_newest_global, 20);
    assert_eq!(s.retain_newest_per_cwd, 10);
    assert_eq!(s.stale_retain_newest, 20);
    assert_eq!(s.stale_retain_days, 30);
    assert_eq!(s.prune_after_days, 30);
}

#[test]
fn subagents_sweep_deletes_only_idle_transcript_directories_on_apply() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let root = l.state_dir.join(SUBAGENTS_DIR);
    let old = root.join("old-parent");
    let fresh = root.join("fresh-parent");
    for (d, age) in [(&old, 40), (&fresh, 2)] {
        fs::create_dir_all(d).unwrap();
        let file = d.join("task-1.jsonl");
        fs::write(&file, "{}\n").unwrap();
        set_age(&file, Duration::from_secs(age * 86_400));
    }
    // A fresh file in an otherwise old directory keeps the whole directory.
    let mixed = root.join("mixed-parent");
    fs::create_dir_all(&mixed).unwrap();
    fs::write(mixed.join("task-1.jsonl"), "{}\n").unwrap();
    set_age(
        &mixed.join("task-1.jsonl"),
        Duration::from_secs(40 * 86_400),
    );
    fs::write(mixed.join("task-2.jsonl"), "{}\n").unwrap();

    let mut a = args();
    a.subagents = true;
    let report = execute(&l, &a, retention::now_ms()).unwrap();
    assert!(report.blobs.is_none() && report.archive.is_none());
    let dry = report.subagents.unwrap();
    assert_eq!(
        (dry.scanned, dry.kept, dry.would_delete, dry.deleted),
        (3, 2, 1, 0)
    );
    assert_eq!(dry.bytes, 3);
    assert!(old.exists(), "dry-run must not delete");

    a.apply = true;
    let applied = execute(&l, &a, retention::now_ms())
        .unwrap()
        .subagents
        .unwrap();
    assert_eq!(applied.deleted, 1, "errors: {:?}", applied.errors);
    assert!(!old.exists());
    assert!(fresh.exists() && mixed.exists());

    a.prune_after_days = Some(1);
    let shorter = execute(&l, &a, retention::now_ms())
        .unwrap()
        .subagents
        .unwrap();
    assert_eq!(shorter.deleted, 1);
    assert!(!fresh.exists() && mixed.exists());
}

#[test]
fn orphaned_projects_sweep_keeps_live_unknown_current_and_recent_projects() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let projects = crate::config::paths::projects_dir(&l.user_dir);
    let gone = dir.path().join("deleted-project");
    let project = |name: &str, cwd: Option<&Path>, age_days: u64| {
        let sessions = projects.join(name).join("sessions");
        fs::create_dir_all(&sessions).unwrap();
        let file = sessions.join("20260101T000000000Z_abc.jsonl");
        match cwd {
            Some(cwd) => {
                let header = serde_json::json!({"type":"session","cwd":cwd});
                fs::write(&file, format!("{header}\n")).unwrap();
            }
            None => fs::write(&file, "not json\n").unwrap(),
        }
        set_age(&file, Duration::from_secs(age_days * 86_400));
        projects.join(name)
    };
    let orphan = project("orphan-1", Some(&gone), 40);
    let recent_orphan = project("orphan-2", Some(&gone), 3);
    let live = project("live-1", Some(&l.project_root), 40);
    let unknown = project("unknown-1", None, 40);
    // The current project's own state is never a candidate, even if its cwd were missing.
    fs::create_dir_all(l.sessions_dir()).unwrap();
    let own = l.sessions_dir().join("20260101T000000000Z_me.jsonl");
    fs::write(&own, format!("{}\n", serde_json::json!({"cwd":gone}))).unwrap();
    set_age(&own, Duration::from_secs(40 * 86_400));

    let mut a = args();
    a.orphaned_projects = true;
    a.apply = true;
    let result = execute(&l, &a, retention::now_ms())
        .unwrap()
        .orphaned_projects
        .unwrap();
    assert_eq!(result.errors, Vec::<String>::new());
    assert_eq!((result.scanned, result.kept, result.deleted), (5, 4, 1));
    assert!(!orphan.exists());
    for kept in [&recent_orphan, &live, &unknown, &l.state_dir] {
        assert!(kept.exists(), "{} should be kept", kept.display());
    }
}

#[test]
fn expired_beyond_keep_protects_newest_and_respects_cutoff() {
    let items = vec![("old", 10), ("new", 100), ("mid", 50)];
    let (kept, expired) = expired_beyond_keep(items, 1, 60);
    assert_eq!(kept, 1);
    assert_eq!(expired, vec!["mid", "old"]);
}

#[test]
fn artifact_hash_requires_lowercase_64_hex() {
    let good = "a".repeat(64);
    assert!(is_artifact_hash(&good));
    assert!(!is_artifact_hash(&"A".repeat(64)));
    assert!(!is_artifact_hash("abc"));
}

#[test]
fn dry_run_archive_leaves_sessions_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let path = write_session(
        &l,
        "20200101T000000000Z_old1.jsonl",
        "/p",
        Duration::from_secs(90 * 86_400),
    );
    let mut a = args();
    a.archive = true;
    a.cold_archive_after_days = Some(30);
    a.retain_newest_global = Some(0);
    a.retain_newest_per_cwd = Some(0);
    let report = execute(&l, &a, NOW).unwrap();
    let archive = report.archive.unwrap();
    assert_eq!(archive.scanned, 1);
    assert_eq!(archive.would_archive, 1);
    assert_eq!(archive.archived, 0);
    assert!(path.exists());
    assert!(!l.user_dir.join(retention::DB_FILE).exists());
}

#[test]
fn apply_archive_moves_session_and_records_it() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let path = write_session(
        &l,
        "20200101T000000000Z_old2.jsonl",
        "/proj",
        Duration::from_secs(90 * 86_400),
    );
    let mut a = args();
    a.apply = true;
    a.archive = true;
    a.retain_newest_global = Some(0);
    a.retain_newest_per_cwd = Some(0);
    let report = execute(&l, &a, retention::now_ms()).unwrap();
    let archive = report.archive.unwrap();
    assert_eq!(archive.archived, 1, "errors: {:?}", archive.errors);
    assert!(!path.exists());
    let dest = l
        .sessions_dir()
        .join(ARCHIVE_DIR)
        .join(path.file_name().unwrap());
    assert!(dest.exists());
    let store = Store::open(&l.user_dir).unwrap();
    let record = store.archived("old2").unwrap().expect("record stored");
    assert_eq!(record.cwd, "/proj");
    assert_eq!(record.archived_path, dest.display().to_string());
    assert!(store.last_run_settings().unwrap().is_some());
}

#[test]
fn apply_archive_moves_the_side_thread_with_its_session() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let path = write_session(
        &l,
        "20200101T000000000Z_side.jsonl",
        "/proj",
        Duration::from_secs(90 * 86_400),
    );
    let side = crate::storage::side_thread::path_for(&path);
    fs::write(&side, "{\"pending\":true}\n").unwrap();
    let mut a = args();
    a.apply = true;
    a.archive = true;
    a.retain_newest_global = Some(0);
    a.retain_newest_per_cwd = Some(0);
    let archive = execute(&l, &a, retention::now_ms())
        .unwrap()
        .archive
        .unwrap();
    assert_eq!(archive.archived, 1, "errors: {:?}", archive.errors);
    assert!(
        !side.exists(),
        "the side thread must leave with its session"
    );
    let dest = l
        .sessions_dir()
        .join(ARCHIVE_DIR)
        .join(path.file_name().unwrap());
    let archived_side = crate::storage::side_thread::path_for(&dest);
    assert_eq!(fs::read(&archived_side).unwrap(), b"{\"pending\":true}\n");
}

#[test]
fn archive_refuses_a_side_thread_already_at_the_destination() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let path = write_session(
        &l,
        "20200101T000000000Z_taken.jsonl",
        "/proj",
        Duration::from_secs(90 * 86_400),
    );
    let side = crate::storage::side_thread::path_for(&path);
    fs::write(&side, "mine\n").unwrap();
    let archive_dir = l.sessions_dir().join(ARCHIVE_DIR);
    fs::create_dir_all(&archive_dir).unwrap();
    let dest = archive_dir.join(path.file_name().unwrap());
    let dest_side = crate::storage::side_thread::path_for(&dest);
    fs::write(&dest_side, "theirs\n").unwrap();
    let mut a = args();
    a.apply = true;
    a.archive = true;
    a.retain_newest_global = Some(0);
    a.retain_newest_per_cwd = Some(0);
    let archive = execute(&l, &a, retention::now_ms())
        .unwrap()
        .archive
        .unwrap();
    assert_eq!(archive.archived, 0);
    assert!(
        archive
            .errors
            .iter()
            .any(|e| e.contains("side thread destination exists")),
        "errors: {:?}",
        archive.errors
    );
    assert!(path.exists() && !dest.exists());
    assert_eq!(fs::read(&side).unwrap(), b"mine\n");
    assert_eq!(fs::read(&dest_side).unwrap(), b"theirs\n");
}

#[test]
fn a_failed_side_thread_move_puts_the_session_back_at_its_original_path() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let path = write_session(
        &l,
        "20200101T000000000Z_stuck.jsonl",
        "/proj",
        Duration::from_secs(90 * 86_400),
    );
    // A directory where the side thread should be is not a regular file and cannot be moved.
    let side = crate::storage::side_thread::path_for(&path);
    fs::create_dir(&side).unwrap();
    let mut a = args();
    a.apply = true;
    a.archive = true;
    a.retain_newest_global = Some(0);
    a.retain_newest_per_cwd = Some(0);
    let archive = execute(&l, &a, retention::now_ms())
        .unwrap()
        .archive
        .unwrap();
    assert_eq!(archive.archived, 0);
    assert!(
        archive
            .errors
            .iter()
            .any(|e| e.contains("moving side thread") && e.contains("rolled back")),
        "errors: {:?}",
        archive.errors
    );
    let dest = l
        .sessions_dir()
        .join(ARCHIVE_DIR)
        .join(path.file_name().unwrap());
    assert!(
        path.exists(),
        "the session must return to its original path"
    );
    assert!(!dest.exists());
    assert!(side.is_dir());
}

#[test]
fn restore_archived_returns_the_pair_or_keeps_it_together_in_the_archive() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let sessions = l.sessions_dir();
    let archive = sessions.join(ARCHIVE_DIR);
    fs::create_dir_all(&archive).unwrap();
    let archived_pair = |name: &str| {
        let original = sessions.join(name);
        let dest = archive.join(name);
        fs::write(&dest, "{}\n").unwrap();
        let streams = crate::runtime::stream_journal::path(&dest);
        fs::write(&streams, "stream\n").unwrap();
        (original, dest, streams)
    };
    let (original, dest, streams) = archived_pair("20200101T000000000Z_back.jsonl");
    restore_archived(&dest, &original).unwrap();
    assert!(original.exists() && !dest.exists());
    assert!(crate::runtime::stream_journal::path(&original).exists());
    assert!(!streams.exists());

    // A directory at the original path makes the main rename fail; the stream journal must
    // then stay beside the archived main file rather than return alone.
    let (blocked, dest, streams) = archived_pair("20200101T000000000Z_blocked.jsonl");
    fs::create_dir(&blocked).unwrap();
    let error = restore_archived(&dest, &blocked).unwrap_err();
    assert!(error.starts_with("restoring"), "{error}");
    assert!(dest.exists());
    assert!(
        streams.exists(),
        "the stream journal must stay with its archived session"
    );
    assert!(!crate::runtime::stream_journal::path(&blocked).exists());
}

#[test]
fn restore_archived_brings_the_side_thread_back() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let archive = l.sessions_dir().join(ARCHIVE_DIR);
    fs::create_dir_all(&archive).unwrap();
    let original = l.sessions_dir().join("20200101T000000000Z_sideback.jsonl");
    let dest = archive.join("20200101T000000000Z_sideback.jsonl");
    fs::write(&dest, "{}\n").unwrap();
    let dest_side = crate::storage::side_thread::path_for(&dest);
    fs::write(&dest_side, "pending\n").unwrap();
    restore_archived(&dest, &original).unwrap();
    assert_eq!(
        fs::read(crate::storage::side_thread::path_for(&original)).unwrap(),
        b"pending\n"
    );
    assert!(!dest_side.exists());
}

#[test]
fn recent_and_protected_sessions_are_not_archived() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    write_session(
        &l,
        "20260101T000000000Z_fresh.jsonl",
        "/p",
        Duration::from_secs(10),
    );
    write_session(
        &l,
        "20200101T000000000Z_keep.jsonl",
        "/p",
        Duration::from_secs(90 * 86_400),
    );
    let mut a = args();
    a.archive = true;
    a.retain_newest_global = Some(1);
    a.retain_newest_per_cwd = Some(0);
    let archive = execute(&l, &a, retention::now_ms())
        .unwrap()
        .archive
        .unwrap();
    assert_eq!(archive.skipped_recent, 1);
    assert_eq!(archive.kept_newest_global, 1);
    assert_eq!(archive.would_archive, 0);
}

#[test]
fn blobs_keep_referenced_and_remove_old_unreferenced() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let artifacts = l.state_dir.join(ARTIFACTS_DIR);
    fs::create_dir_all(artifacts.join(LIFECYCLE_DIR)).unwrap();
    let kept = "b".repeat(64);
    let orphan = "c".repeat(64);
    let transitive = "d".repeat(64);
    fs::write(artifacts.join(&kept), "body").unwrap();
    fs::write(artifacts.join(&orphan), "body").unwrap();
    fs::write(artifacts.join(&transitive), "body").unwrap();
    fs::write(
        artifacts.join(LIFECYCLE_DIR).join(format!("{orphan}.json")),
        "{}",
    )
    .unwrap();
    for name in [&kept, &orphan, &transitive] {
        set_age(&artifacts.join(name), Duration::from_secs(3600));
    }
    // Referenced from a session; the referenced blob itself mentions `transitive`.
    let session_dir = l.sessions_dir();
    fs::create_dir_all(&session_dir).unwrap();
    fs::write(
        session_dir.join("20260101T000000000Z_s.jsonl"),
        format!("artifact://{kept}\n"),
    )
    .unwrap();
    fs::write(
        artifacts.join(&kept),
        format!("see artifact://{transitive}"),
    )
    .unwrap();

    let mut a = args();
    a.apply = true;
    a.blobs = true;
    let blobs = execute(&l, &a, retention::now_ms()).unwrap().blobs.unwrap();
    assert_eq!(blobs.candidates, 1, "errors: {:?}", blobs.errors);
    assert_eq!(blobs.deleted, 1);
    assert!(artifacts.join(&kept).exists());
    assert!(artifacts.join(&transitive).exists());
    assert!(!artifacts.join(&orphan).exists());
    assert!(
        !artifacts
            .join(LIFECYCLE_DIR)
            .join(format!("{orphan}.json"))
            .exists()
    );
}

#[test]
fn live_spool_is_kept_until_its_owner_finishes() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let artifacts = l.state_dir.join(ARTIFACTS_DIR);
    fs::create_dir_all(&artifacts).unwrap();
    let store = crate::storage::artifact::ArtifactStore::new(&artifacts)
        .unwrap()
        .with_limits(&crate::storage::artifact::ArtifactConfig {
            max_bytes: 64,
            head_bytes: 16,
        });
    let mut spool = store.spool().unwrap();
    // Past the head budget: the head stops changing while the tail keeps being written.
    spool.write_all(&[b'x'; 1000]).unwrap();
    let spool_files: Vec<PathBuf> = fs::read_dir(&artifacts)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(SPOOL_PREFIX))
        })
        .collect();
    assert_eq!(spool_files.len(), 2, "head and tail: {spool_files:?}");
    for path in &spool_files {
        set_age(path, Duration::from_secs(3600));
    }
    let mut a = args();
    a.apply = true;
    a.blobs = true;
    let blobs = execute(&l, &a, retention::now_ms()).unwrap().blobs.unwrap();
    assert_eq!(blobs.deleted, 0, "errors: {:?}", blobs.errors);
    for path in &spool_files {
        assert!(path.exists(), "live spool file removed: {}", path.display());
    }
    spool.write_all(b"tail").unwrap();
    let uri = spool.finish().unwrap();
    let id = uri.trim_start_matches("artifact://");
    assert!(artifacts.join(id).exists());
}

#[test]
fn abandoned_unclaimed_spool_is_reclaimed() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let artifacts = l.state_dir.join(ARTIFACTS_DIR);
    fs::create_dir_all(&artifacts).unwrap();
    let head = artifacts.join(format!("{SPOOL_PREFIX}999-0"));
    let tail = head.with_extension("tail");
    fs::write(&head, "head").unwrap();
    fs::write(&tail, "tail").unwrap();
    set_age(&head, Duration::from_secs(3600));
    set_age(&tail, Duration::from_secs(3600));
    let mut a = args();
    a.apply = true;
    a.blobs = true;
    let blobs = execute(&l, &a, retention::now_ms()).unwrap().blobs.unwrap();
    assert_eq!(blobs.deleted, 2, "errors: {:?}", blobs.errors);
    assert!(!head.exists() && !tail.exists());
}

#[test]
fn failed_transitive_read_deletes_nothing_and_reports_incomplete_scan() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let artifacts = l.state_dir.join(ARTIFACTS_DIR);
    fs::create_dir_all(&artifacts).unwrap();
    let unreadable = "a".repeat(64);
    let orphan = "c".repeat(64);
    // A directory where the referenced body should be: reading it fails with a real error,
    // not NotFound, so the scan must fail closed.
    fs::create_dir(artifacts.join(&unreadable)).unwrap();
    fs::write(artifacts.join(&orphan), "body").unwrap();
    set_age(&artifacts.join(&orphan), Duration::from_secs(3600));
    let session_dir = l.sessions_dir();
    fs::create_dir_all(&session_dir).unwrap();
    fs::write(
        session_dir.join("20260101T000000000Z_s.jsonl"),
        format!("artifact://{unreadable}\n"),
    )
    .unwrap();
    let mut a = args();
    a.apply = true;
    a.blobs = true;
    let blobs = execute(&l, &a, retention::now_ms()).unwrap().blobs.unwrap();
    assert_eq!(blobs.deleted, 0);
    assert!(
        blobs
            .errors
            .iter()
            .any(|e| e.contains("reference scan incomplete") && e.contains(&unreadable)),
        "errors: {:?}",
        blobs.errors
    );
    assert!(artifacts.join(&orphan).exists());
}

#[test]
fn referenced_body_that_is_absent_is_missing_not_a_failure() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let artifacts = l.state_dir.join(ARTIFACTS_DIR);
    fs::create_dir_all(&artifacts).unwrap();
    let absent = "9".repeat(64);
    let session_dir = l.sessions_dir();
    fs::create_dir_all(&session_dir).unwrap();
    fs::write(
        session_dir.join("20260101T000000000Z_m.jsonl"),
        format!("artifact://{absent}\n"),
    )
    .unwrap();
    let scan = collect_references(&l).unwrap();
    assert!(scan.refs.contains(&absent));
    assert_eq!(scan.missing, vec![absent]);
}

#[test]
fn blobs_skip_fresh_unreferenced_files_inside_grace() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let artifacts = l.state_dir.join(ARTIFACTS_DIR);
    fs::create_dir_all(&artifacts).unwrap();
    fs::write(artifacts.join("e".repeat(64)), "new").unwrap();
    let mut a = args();
    a.blobs = true;
    let blobs = execute(&l, &a, retention::now_ms()).unwrap().blobs.unwrap();
    assert_eq!(blobs.candidates, 1);
    assert_eq!(blobs.would_delete, 0);
}

#[test]
fn stale_prunes_dangling_records_beyond_keep_window() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let lifecycle = l.state_dir.join(ARTIFACTS_DIR).join(LIFECYCLE_DIR);
    fs::create_dir_all(&lifecycle).unwrap();
    let old = "f".repeat(64);
    let fresh_keep = "1".repeat(64);
    fs::write(lifecycle.join(format!("{old}.json")), "{}").unwrap();
    fs::write(lifecycle.join(format!("{fresh_keep}.json")), "{}").unwrap();
    set_age(
        &lifecycle.join(format!("{old}.json")),
        Duration::from_secs(90 * 86_400),
    );
    let mut a = args();
    a.apply = true;
    a.stale = true;
    a.stale_retain_newest = Some(1);
    let stale = execute(&l, &a, retention::now_ms()).unwrap().stale.unwrap();
    assert_eq!(stale.dangling_records, 2);
    assert_eq!(stale.kept_newest, 1);
    assert_eq!(stale.deleted, 1, "errors: {:?}", stale.errors);
    assert!(!lifecycle.join(format!("{old}.json")).exists());
}

#[test]
fn wal_reports_size_in_dry_run_and_checkpoints_on_apply() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let db = l.user_dir.join("stats.sqlite3");
    let conn = Connection::open(&db).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1);")
        .unwrap();
    drop(conn);
    // Dry-run never checkpoints.
    let mut a = args();
    a.wal = true;
    let dry = execute(&l, &a, retention::now_ms()).unwrap().wal.unwrap();
    assert_eq!(dry.databases.len(), 1);
    assert!(!dry.checkpointed);
    a.apply = true;
    let applied = execute(&l, &a, retention::now_ms()).unwrap().wal.unwrap();
    assert!(applied.errors.is_empty(), "errors: {:?}", applied.errors);
    assert!(applied.databases[0].checkpointed);
    assert_eq!(wal_size(&db), 0);
}

#[test]
fn json_report_uses_camel_case_keys() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let report = execute(&l, &args(), NOW).unwrap();
    let json: Value = serde_json::to_value(&report).unwrap();
    assert!(json.get("stateDir").is_some());
    assert!(json.get("lockPath").is_some());
    assert_eq!(json["apply"], Value::Bool(false));
    assert!(json.get("archive").is_some());
    assert!(json.get("stale").is_none());
    assert!(json["settings"].get("coldArchiveAfterDays").is_some());
}

#[test]
fn exit_code_reflects_errors() {
    let report = GcReport {
        state_dir: String::new(),
        lock_path: String::new(),
        apply: false,
        settings: applied_settings(&args()),
        stale: None,
        blobs: Some(BlobResult {
            errors: vec!["boom".into()],
            ..Default::default()
        }),
        archive: None,
        wal: None,
        subagents: None,
        orphaned_projects: Some(PruneResult {
            errors: vec!["bang".into()],
            ..Default::default()
        }),
    };
    assert_eq!(report.errors(), vec!["boom", "bang"]);
}

#[test]
fn only_a_vanished_shell_snapshot_file_leaves_the_scan_complete() {
    let gone = || Err::<(), _>(std::io::Error::from(std::io::ErrorKind::NotFound));
    let denied = Err::<(), _>(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    let snapshot = Path::new("/state/checkpoints/s1")
        .join(SHELL_SNAPSHOT_DIR)
        .join("7");
    assert!(unless_replaced(&snapshot, gone()).unwrap().is_none());
    assert!(!lost_file(&unless_replaced(&snapshot, denied).unwrap_err()));
    let journal = Path::new("/state/sessions/s1.jsonl");
    assert!(lost_file(&unless_replaced(journal, gone()).unwrap_err()));
}

#[test]
fn report_names_each_sweep_in_plain_words() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let plain = Style {
        color: false,
        width: Some(60),
        ascii: false,
    };
    let text = render_text(&plain, &execute(&l, &args(), retention::now_ms()).unwrap());
    for expected in [
        "Unused saved output",
        "would delete 0",
        "Old sessions",
        "would archive 0 of 0",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    assert!(
        text.lines().all(|line| line.chars().count() <= 60),
        "{text}"
    );
}
