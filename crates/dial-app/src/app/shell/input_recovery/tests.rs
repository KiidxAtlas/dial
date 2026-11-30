use super::*;
use crate::ui::composer::{Composer, ComposerEvent};
use sha2::Digest;

fn draft(text: &str) -> RecoverySnapshot {
    let mut composer = Composer::new(Vec::new(), 10);
    composer.set_draft(text);
    composer.recovery_snapshot().unwrap()
}

#[test]
fn restart_is_session_scoped_and_a_second_writer_cannot_modify_or_discard() {
    let (_home, _project, app, _shell) = super::super::testkit::shell();
    let mut first = Store::open(&app.layout, "session-a").unwrap();
    first.checkpoint(&draft("private draft")).unwrap();
    assert!(Store::open(&app.layout, "session-a").is_err());
    let other = Store::open(&app.layout, "session-b").unwrap();
    assert!(other.record.pending.is_empty());
    drop(first);
    let reopened = Store::open(&app.layout, "session-a").unwrap();
    assert_eq!(reopened.record.pending, vec![draft("private draft")]);
    assert!(reopened.record.current.is_empty());
}

#[cfg(unix)]
#[test]
fn closing_recovery_releases_writer_even_with_a_duplicated_descriptor() {
    let (_home, _project, app, _shell) = super::super::testkit::shell();
    let writer = Store::open(&app.layout, "session-a").unwrap();
    let _inherited = writer._lease.try_clone().unwrap();
    assert!(Store::open(&app.layout, "session-a").is_err());
    drop(writer);
    Store::open(&app.layout, "session-a").expect("released writer must not block resume");
}

#[test]
fn corrupt_or_wrong_identity_records_are_not_overwritten() {
    let (_home, _project, app, _shell) = super::super::testkit::shell();
    let store = Store::open(&app.layout, "session-a").unwrap();
    let path = store.path.clone();
    drop(store);
    for bytes in [
        b"not JSON".to_vec(),
        serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "project": app.layout.project_root.join("wrong"),
            "session": "session-a",
            "pending": [],
            "current": draft("keep"),
        }))
        .unwrap(),
    ] {
        atomic::write_private(&path, &bytes).unwrap();
        assert!(Store::open(&app.layout, "session-a").is_err());
        assert_eq!(atomic::read_private(&path).unwrap().unwrap(), bytes);
    }
}

#[test]
fn send_and_discard_survive_restart_without_resurrecting_input() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    shell.composer.set_draft("send once");
    shell.checkpoint_input(true);
    assert!(
        matches!(shell.composer.submit_voice(), ComposerEvent::Submit(text) if text == "send once")
    );
    shell.recovery_session_changed("session-b");
    let reopened = Store::open(&app.layout, "session-a").unwrap();
    assert!(reopened.record.pending.is_empty());
    drop(reopened);
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    shell.composer.set_draft("saved");
    shell.checkpoint_input(true);
    shell.recovery_session_changed("session-b");
    shell.poll_input_recovery(&app);
    assert!(shell.input_recovery_command("/draft discard"));
    shell.recovery_session_changed("session-b");
    let reopened = Store::open(&app.layout, "session-a").unwrap();
    assert!(reopened.record.pending.is_empty());
}

#[test]
fn restore_refuses_newer_draft_and_session_switch_does_not_transfer_input() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    shell.composer.set_draft("origin");
    shell.set_session_id("session-b");
    shell.poll_input_recovery(&app);
    assert!(shell.composer.draft().is_empty());
    shell.composer.set_draft("destination");
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    assert!(shell.composer.draft().is_empty());
    shell.composer.set_draft("newer origin draft");
    assert!(shell.input_recovery_action("restore").is_err());
    assert_eq!(shell.composer.draft(), "newer origin draft");
    assert!(shell.input_recovery_action("replace").is_err());
    let preview = shell.preview_input_recovery().unwrap();
    shell
        .apply_input_review(preview, InputReviewChoice::ReplaceReviewed)
        .unwrap();
    assert_eq!(shell.composer.draft(), "origin");
    assert!(shell.composer.take_follow_up().is_none());
}

#[test]
fn delayed_timer_snapshot_cannot_resurrect_input_after_an_ownership_barrier() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    shell.composer.set_draft("stale unsent input");
    let store = shell.input_recovery.store.as_ref().unwrap().clone();
    let mut writer = store.lock().unwrap();
    shell.input_recovery.checked = Some(Instant::now() - Duration::from_secs(1));
    shell.checkpoint_input(false);
    // Hold the writer until the newer execution/discard barrier has durably removed the input.
    shell.input_recovery.epoch.fetch_add(1, Ordering::AcqRel);
    writer.checkpoint(&RecoverySnapshot::default()).unwrap();
    drop(writer);
    shell
        .input_recovery
        .save_job
        .take()
        .unwrap()
        .result
        .recv()
        .unwrap()
        .unwrap();
    assert!(store.lock().unwrap().record.current.is_empty());
}

fn checkpoint_on_next_tick(shell: &mut Shell) {
    shell.input_recovery.checked = None;
    shell.checkpoint_input(false);
}

fn finish_timer_checkpoint(shell: &mut Shell) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while shell.input_recovery.save_job.is_some() {
        assert!(Instant::now() < deadline, "timer checkpoint did not finish");
        // Collect the result without starting another checkpoint.
        shell.input_recovery.checked = Some(Instant::now());
        shell.checkpoint_input(false);
        std::thread::yield_now();
    }
}

#[test]
fn timer_saves_retyped_input_even_if_it_matches_a_checkpoint_before_send() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    shell.composer.set_draft("send and retype");
    checkpoint_on_next_tick(&mut shell);
    finish_timer_checkpoint(&mut shell);
    assert!(matches!(
        shell.composer.submit_voice(),
        ComposerEvent::Submit(_)
    ));

    shell.composer.set_draft("send and retype");
    checkpoint_on_next_tick(&mut shell);
    finish_timer_checkpoint(&mut shell);
    let record = read_record(&recovery_file(&app.layout, "session-a.json"));
    assert_eq!(record.current, draft("send and retype"));
}

#[test]
fn explicit_corrupt_discard_respects_the_lease_and_keeps_current_input() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    let store = Store::open(&app.layout, "session-a").unwrap();
    let path = store.path.clone();
    atomic::write_private(&path, b"corrupt").unwrap();
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    shell.composer.set_draft("current input");
    assert!(shell.input_recovery_action("discard").is_err());
    assert_eq!(atomic::read_private(&path).unwrap().unwrap(), b"corrupt");
    drop(store);
    shell.input_recovery_action("discard").unwrap();
    assert_eq!(shell.composer.draft(), "current input");
    let record = read_record(&path);
    assert!(record.pending.is_empty());
    assert_eq!(record.current, draft("current input"));
}

#[test]
fn failed_session_change_checkpoint_keeps_editor_queue_and_identity() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    shell.composer.set_draft("must not disappear");
    let store = shell.input_recovery.store.as_ref().unwrap().clone();
    store.lock().unwrap().path = app.layout.state_dir.clone();
    assert!(shell.prepare_input_session_change().is_err());
    assert!(!shell.recovery_session_changed("session-b"));
    assert_eq!(shell.session_id, "session-a");
    assert_eq!(shell.composer.draft(), "must not disappear");
}

#[test]
fn deleted_recovery_directory_is_recreated_with_the_lease_and_images() {
    use base64::Engine;
    let (_home, _project, app, _shell) = super::super::testkit::shell();
    let mut store = Store::open(&app.layout, "session-a").unwrap();
    store.checkpoint(&draft("before cleanup")).unwrap();
    let dir = app.layout.state_dir.join("input-recovery");
    std::fs::remove_dir_all(&dir).unwrap();
    // A pasted image is the reported trigger: it also needs its sidecar directory again.
    let pasted: RecoverySnapshot = serde_json::from_value(serde_json::json!({
        "draft": "clipboard-path",
        "images": [["clipboard-path", base64::engine::general_purpose::STANDARD.encode([7u8; 64])]]
    }))
    .unwrap();
    store.checkpoint(&pasted).unwrap();
    assert!(store.path.is_file());
    assert!(
        Store::open(&app.layout, "session-a").is_err(),
        "the recreated lock must be held by the original writer"
    );
    drop(store);
    let reopened = Store::open(&app.layout, "session-a").unwrap();
    assert_eq!(reopened.record.pending, vec![pasted]);
}

#[test]
fn deleted_recovery_directory_claimed_by_another_writer_fails_closed() {
    let (_home, _project, app, _shell) = super::super::testkit::shell();
    let mut store = Store::open(&app.layout, "session-a").unwrap();
    store.checkpoint(&draft("first writer")).unwrap();
    std::fs::remove_dir_all(app.layout.state_dir.join("input-recovery")).unwrap();
    let mut other = Store::open(&app.layout, "session-a").unwrap();
    other.checkpoint(&draft("second writer")).unwrap();
    assert!(store.checkpoint(&draft("stale writer")).is_err());
    let saved = read_record(&other.path);
    assert_eq!(saved.current, draft("second writer"));
}

#[test]
fn repeated_failures_differing_only_by_temporary_name_are_reported_once() {
    let (_home, _project, _app, mut shell) = super::super::testkit::shell();
    let missing = |name: &str| {
        Some(format!(
            "No such file or directory (os error 2) at path \"/state/input-recovery/.tmp{name}\""
        ))
    };
    assert!(shell.input_recovery_result(missing("y07mCf")));
    assert!(!shell.input_recovery_result(missing("kAtTyd")));
    assert!(shell.input_recovery_result(Some("disk full".into())));
    assert!(shell.input_recovery_result(None));
    assert!(!shell.input_recovery_result(None));
}

#[test]
fn canonical_size_clipboard_and_escaped_saved_drafts_use_sidecars() {
    use base64::Engine;
    let (_home, _project, app, _shell) = super::super::testkit::shell();
    let mut store = Store::open(&app.layout, "session-a").unwrap();
    let image = vec![42; crate::llm::images::MAX_IMAGE_BYTES as usize];
    let snapshot: RecoverySnapshot = serde_json::from_value(serde_json::json!({
        "draft": "clipboard-path",
        "images": [["clipboard-path", base64::engine::general_purpose::STANDARD.encode(&image)]]
    }))
    .unwrap();
    store.checkpoint(&snapshot).unwrap();
    let path = store.path.clone();
    let original = atomic::read_private(&path).unwrap().unwrap();
    assert!(
        original.len() < 8192,
        "image bytes belong in the bounded private sidecar"
    );
    drop(store);
    let mut store = Store::open(&app.layout, "session-a").unwrap();
    assert_eq!(store.record.pending, vec![snapshot]);
    let mut next = store.record.clone();
    // The editor strips U+0001, so use accepted text whose quotes/backslashes survive editing
    // but double in JSON. Each snapshot remains below its 2 MiB text cap; the aggregate only
    // crosses the 8 MiB publication cap after JSON escaping.
    let escaped_text = "\"\\".repeat(450_000);
    let large = draft(&escaped_text);
    large.validate().unwrap();
    assert!(escaped_text.len() * 5 < 8 * 1024 * 1024);
    next.pending = vec![large.clone(); 4];
    next.current = large.clone();
    store
        .publish(next)
        .expect("individually valid saved drafts must not exhaust a combined record budget");
    let one_draft = serde_json::to_vec(&large).unwrap().len();
    assert!(
        atomic::read_private(&path).unwrap().unwrap().len() < one_draft + 8192,
        "the committed record holds only the current draft; saved drafts are referenced sidecars"
    );
    drop(store);
    let reopened = Store::open(&app.layout, "session-a").unwrap();
    assert_eq!(reopened.record.pending, vec![large.clone(); 4]);
    assert_eq!(reopened.record.current, large);
}

fn saved_shell() -> (tempfile::TempDir, tempfile::TempDir, App, Shell) {
    let (home, project, app, mut shell) = super::super::testkit::shell();
    let mut store = Store::open(&app.layout, "session-a").unwrap();
    let snapshot = serde_json::from_value(serde_json::json!({
        "draft": "saved draft",
        "queued": [["automatic", false], ["follow-up", true]],
        "explicit": [["independent", true], ["steer now", false]]
    }))
    .unwrap();
    store.checkpoint(&snapshot).unwrap();
    drop(store);
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    (home, project, app, shell)
}

#[test]
fn preview_and_keep_are_read_only_and_restore_holds_every_queue_intent() {
    let (_home, _project, _app, mut shell) = saved_shell();
    let store = shell.input_recovery.store.as_ref().unwrap().clone();
    let path = store.lock().unwrap().path.clone();
    let bytes = atomic::read_private(&path).unwrap();
    let preview = shell.preview_input_recovery().unwrap();
    let text = preview.text();
    for expected in [
        "saved draft",
        "automatic",
        "follow-up",
        "independent",
        "steer now",
    ] {
        assert!(text.contains(expected), "missing {expected} in preview");
    }
    shell
        .apply_input_review(preview, InputReviewChoice::Keep)
        .unwrap();
    assert!(shell.composer.draft().is_empty());
    assert_eq!(atomic::read_private(&path).unwrap(), bytes);
    let preview = shell.preview_input_recovery().unwrap();
    shell
        .apply_input_review(preview, InputReviewChoice::RestoreHeld)
        .unwrap();
    assert_eq!(shell.composer.draft(), "saved draft");
    assert!(shell.composer.take_follow_up().is_none());
    assert!(shell.composer.take_steering().is_empty());
    assert!(shell.composer.take_explicit_independent().is_empty());
    assert!(shell.composer.take_explicit_steering().is_empty());
    assert!(store.lock().unwrap().record.pending.is_empty());
}

#[test]
fn review_refuses_conflicts_and_stale_current_saved_or_session_ownership() {
    let (_home, _project, app, mut shell) = saved_shell();
    shell.composer.set_draft("newer draft");
    let preview = shell.preview_input_recovery().unwrap();
    assert!(
        shell
            .apply_input_review(preview, InputReviewChoice::RestoreHeld)
            .is_err()
    );
    assert_eq!(shell.composer.draft(), "newer draft");
    for choice in [
        InputReviewChoice::ReplaceReviewed,
        InputReviewChoice::Discard,
    ] {
        let preview = shell.preview_input_recovery().unwrap();
        shell.composer.set_draft("changed during review");
        assert!(shell.apply_input_review(preview, choice).is_err());
        assert_eq!(shell.composer.draft(), "changed during review");
        shell.composer.set_draft("newer draft");
    }
    let preview = shell.preview_input_recovery().unwrap();
    let store = shell.input_recovery.store.as_ref().unwrap().clone();
    store
        .lock()
        .unwrap()
        .record
        .pending
        .push(draft("another saved record"));
    assert!(
        shell
            .apply_input_review(preview, InputReviewChoice::ReplaceReviewed)
            .is_err()
    );
    assert_eq!(shell.composer.draft(), "newer draft");
    let preview = shell.preview_input_recovery().unwrap();
    shell.set_session_id("session-b");
    shell.poll_input_recovery(&app);
    shell.composer.set_draft("destination input");
    assert!(
        shell
            .apply_input_review(preview, InputReviewChoice::ReplaceReviewed)
            .is_err()
    );
    assert_eq!(shell.composer.draft(), "destination input");
}

#[test]
fn reviewed_discard_keeps_current_and_consumed_preview_cannot_replace_again() {
    let (_home, _project, _app, mut shell) = saved_shell();
    shell.composer.set_draft("keep current");
    let stale = shell.preview_input_recovery().unwrap();
    let preview = shell.preview_input_recovery().unwrap();
    shell
        .apply_input_review(preview, InputReviewChoice::Discard)
        .unwrap();
    assert_eq!(shell.composer.draft(), "keep current");
    assert!(
        shell
            .apply_input_review(stale, InputReviewChoice::ReplaceReviewed)
            .is_err()
    );
    assert_eq!(shell.composer.draft(), "keep current");
    let record = &shell
        .input_recovery
        .store
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .record;
    assert!(record.pending.is_empty());
    assert_eq!(record.current, draft("keep current"));
}

/// Reads the committed record, resolving saved-draft sidecars but not image payloads.
fn read_record(path: &std::path::Path) -> Record {
    images::load(path, &atomic::read_private(path).unwrap().unwrap()).unwrap()
}

fn image_snapshot(draft: &str, bytes: &[u8]) -> RecoverySnapshot {
    use base64::Engine;
    serde_json::from_value(serde_json::json!({
        "draft": draft,
        "images": [[draft, base64::engine::general_purpose::STANDARD.encode(bytes)]]
    }))
    .unwrap()
}

fn sidecar_dir(app: &App, session: &str) -> std::path::PathBuf {
    app.layout
        .state_dir
        .join("input-recovery")
        .join(format!("{session}-images"))
}

fn sidecar(app: &App, session: &str, bytes: &[u8]) -> std::path::PathBuf {
    sidecar_dir(app, session).join(format!("{:x}", sha2::Sha256::digest(bytes)))
}

#[test]
fn forced_unchanged_checkpoint_restores_missing_record_and_sidecars() {
    let (_home, _project, app, _shell) = super::super::testkit::shell();
    let mut store = Store::open(&app.layout, "session-a").unwrap();
    let snapshot = image_snapshot("pasted", &[9u8; 64]);
    store.checkpoint(&snapshot).unwrap();
    std::fs::remove_file(&store.path).unwrap();
    std::fs::remove_dir_all(sidecar_dir(&app, "session-a")).unwrap();
    store.persist_current(&snapshot).unwrap();
    assert!(sidecar(&app, "session-a", &[9u8; 64]).is_file());
    drop(store);
    let reopened = Store::open(&app.layout, "session-a").unwrap();
    assert_eq!(reopened.record.pending, vec![snapshot]);
}

#[test]
fn forced_unchanged_shell_checkpoint_rewrites_deleted_record() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    shell.composer.set_draft("live draft");
    shell.checkpoint_input(true);
    let path = shell
        .input_recovery
        .store
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .path
        .clone();
    std::fs::remove_file(&path).unwrap();
    shell.checkpoint_input(true);
    let saved = read_record(&path);
    assert_eq!(saved.current, draft("live draft"));
}

#[test]
fn timer_skips_clipboard_reads_only_after_a_successful_checkpoint() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    let bytes = [9u8; 64];
    shell
        .composer
        .restore_recovery(image_snapshot("pasted", &bytes), true)
        .unwrap();
    let clipboard = PathBuf::from(shell.composer.draft());
    let store = shell.input_recovery.store.as_ref().unwrap().clone();
    let record = std::mem::replace(
        &mut store.lock().unwrap().path,
        app.layout.state_dir.clone(),
    );
    checkpoint_on_next_tick(&mut shell);
    finish_timer_checkpoint(&mut shell);
    assert!(shell.input_recovery.error.is_some());

    // Once the destination is repaired, unchanged input whose save failed must retry.
    store.lock().unwrap().path = record.clone();
    checkpoint_on_next_tick(&mut shell);
    finish_timer_checkpoint(&mut shell);
    let mut saved = read_record(&record);
    images::hydrate(&mut saved, &record).unwrap();
    assert_eq!(saved.current, shell.composer.recovery_snapshot().unwrap());
    assert!(shell.input_recovery.error.is_none());

    // Removing the live clipboard file makes any attempted capture fail. A quiet timer tick
    // must not read it again, but a forced checkpoint still does full validation.
    std::fs::remove_file(&clipboard).unwrap();
    checkpoint_on_next_tick(&mut shell);
    assert!(shell.input_recovery.error.is_none());
    shell.checkpoint_input(true);
    assert!(shell.input_recovery.error.is_some());

    atomic::write_private(&clipboard, &bytes).unwrap();
    checkpoint_on_next_tick(&mut shell);
    finish_timer_checkpoint(&mut shell);
    assert!(shell.input_recovery.error.is_none());
}

#[test]
fn discard_prunes_only_unreferenced_sidecars_of_this_session() {
    let (_home, _project, app, _shell) = super::super::testkit::shell();
    let (old, kept) = ([1u8; 64], [2u8; 64]);
    let mut other = Store::open(&app.layout, "session-b").unwrap();
    other.checkpoint(&image_snapshot("other", &old)).unwrap();
    drop(other);
    let mut store = Store::open(&app.layout, "session-a").unwrap();
    store.checkpoint(&image_snapshot("saved", &old)).unwrap();
    drop(store);
    let mut store = Store::open(&app.layout, "session-a").unwrap();
    store.checkpoint(&image_snapshot("current", &kept)).unwrap();
    let stray = sidecar_dir(&app, "session-a").join("notes.txt");
    std::fs::write(&stray, b"not a sidecar").unwrap();
    let mut next = store.record.clone();
    next.pending.clear();
    store.publish(next).unwrap();
    assert!(!sidecar(&app, "session-a", &old).exists());
    assert!(sidecar(&app, "session-a", &kept).is_file());
    assert!(sidecar(&app, "session-b", &old).is_file());
    assert!(stray.is_file());
}

#[test]
fn replace_prunes_the_replaced_current_sidecar_after_publication() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    let (saved, live) = ([3u8; 64], [4u8; 64]);
    let mut store = Store::open(&app.layout, "session-a").unwrap();
    store.checkpoint(&image_snapshot("saved", &saved)).unwrap();
    drop(store);
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    shell
        .composer
        .restore_recovery(image_snapshot("live", &live), true)
        .unwrap();
    shell.checkpoint_input(true);
    assert!(sidecar(&app, "session-a", &live).is_file());
    let preview = shell.preview_input_recovery().unwrap();
    shell
        .apply_input_review(preview, InputReviewChoice::ReplaceReviewed)
        .unwrap();
    assert!(!sidecar(&app, "session-a", &live).exists());
    assert!(sidecar(&app, "session-a", &saved).is_file());
}

#[test]
fn failed_publication_keeps_sidecars_it_may_still_need() {
    let (_home, _project, app, _shell) = super::super::testkit::shell();
    let old = [5u8; 64];
    let mut store = Store::open(&app.layout, "session-a").unwrap();
    store.checkpoint(&image_snapshot("saved", &old)).unwrap();
    drop(store);
    let mut store = Store::open(&app.layout, "session-a").unwrap();
    std::fs::remove_file(&store.path).unwrap();
    std::fs::create_dir(&store.path).unwrap();
    let mut next = store.record.clone();
    next.pending.clear();
    assert!(store.publish(next).is_err());
    assert!(sidecar(&app, "session-a", &old).is_file());
}

fn holder_blocks_session(app: &App) -> Store {
    Store::open(&app.layout, "session-a").unwrap()
}

#[test]
fn transient_open_failure_is_retried_and_send_stays_blocked_until_it_succeeds() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    let holder = holder_blocks_session(&app);
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    assert!(shell.input_recovery.store.is_none());
    shell.composer.set_draft("typed during outage");
    assert!(!matches!(
        shell.composer.submit_voice(),
        ComposerEvent::Submit(_)
    ));
    assert_eq!(shell.composer.draft(), "typed during outage");
    drop(holder);
    // The outage is over: a later tick must reopen the same session without a rebind.
    shell.input_recovery.retry_at = Some(Instant::now());
    shell.poll_input_recovery(&app);
    assert!(shell.input_recovery.store.is_some());
    assert!(matches!(
        shell.composer.submit_voice(),
        ComposerEvent::Submit(text) if text == "typed during outage"
    ));
}

#[test]
fn session_change_retries_a_failed_open_before_refusing() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    let holder = holder_blocks_session(&app);
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    shell.composer.set_draft("must survive the switch");
    assert!(shell.prepare_input_session_change().is_err());
    drop(holder);
    shell
        .prepare_input_session_change()
        .expect("a transient open failure must not block leaving the session");
    assert!(shell.input_recovery.store.is_some());
    assert_eq!(shell.composer.draft(), "must survive the switch");
}

#[test]
fn full_saved_slots_keep_the_recovered_current_draft_in_the_editor() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    // Each reopen promotes the previous draft, so five cycles leave four saved records plus current.
    for i in 0..5 {
        let mut store = Store::open(&app.layout, "session-a").unwrap();
        store.checkpoint(&draft(&format!("draft {i}"))).unwrap();
    }
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    let store = shell
        .input_recovery
        .store
        .as_ref()
        .expect("a full slot table must not prevent opening the session");
    assert_eq!(store.lock().unwrap().record.pending.len(), 4);
    assert_eq!(shell.composer.draft(), "draft 4");
    assert!(shell.input_recovery.error.is_none());
}

#[test]
fn individually_valid_saved_drafts_do_not_exhaust_a_combined_budget() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    let big = |c: char| draft(&c.to_string().repeat(1_900_000));
    for i in 0..4 {
        let mut store = Store::open(&app.layout, "session-a").unwrap();
        store.checkpoint(&big(char::from(b'a' + i))).unwrap();
    }
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    assert_eq!(
        shell
            .input_recovery
            .store
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .record
            .pending
            .len(),
        4
    );
    // Four saved 1.9 MB drafts plus a new 1.9 MB editor draft exceed 8 MiB together, but each is valid alone.
    shell.composer.set_draft(&"e".repeat(1_900_000));
    shell.checkpoint_input(true);
    assert!(
        shell.input_recovery.error.is_none(),
        "{:?}",
        shell.input_recovery.error
    );
    drop(shell);
    let reopened = Store::open(&app.layout, "session-a").unwrap();
    assert_eq!(reopened.record.pending.len(), 4);
    assert_eq!(reopened.record.current, draft(&"e".repeat(1_900_000)));
}

#[test]
fn legacy_inline_saved_records_load_and_move_to_sidecars_on_next_save() {
    let (_home, _project, app, _shell) = super::super::testkit::shell();
    let store = Store::open(&app.layout, "session-a").unwrap();
    let path = store.path.clone();
    drop(store);
    let legacy = serde_json::json!({
        "version": 1,
        "project": app.layout.project_root,
        "session": "session-a",
        "pending": [draft("legacy saved")],
        "current": draft("legacy live"),
    });
    atomic::write_private(&path, &serde_json::to_vec(&legacy).unwrap()).unwrap();
    let mut store = Store::open(&app.layout, "session-a").unwrap();
    assert_eq!(
        store.record.pending,
        vec![draft("legacy saved"), draft("legacy live")]
    );
    store.checkpoint(&draft("next")).unwrap();
    let saved: serde_json::Value =
        serde_json::from_slice(&atomic::read_private(&path).unwrap().unwrap()).unwrap();
    assert!(
        saved["pending"]
            .as_array()
            .unwrap()
            .iter()
            .all(serde_json::Value::is_string),
        "saved drafts must be digest references after the next publication"
    );
    drop(store);
    let reopened = Store::open(&app.layout, "session-a").unwrap();
    // Reopening promotes the last live draft, exactly as for any other saved session.
    assert_eq!(
        reopened.record.pending,
        vec![draft("legacy saved"), draft("legacy live"), draft("next")]
    );
    assert!(reopened.record.current.is_empty());
}

#[test]
fn failed_open_lets_an_empty_editor_leave_but_keeps_unsaved_input_blocked() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    let holder = holder_blocks_session(&app);
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    assert!(shell.input_recovery.store.is_none());
    // Nothing unsaved: leaving needs no writer and must not be trapped by a permanent failure.
    shell
        .prepare_input_session_change()
        .expect("an empty editor may leave while the writer is unavailable");
    shell.composer.set_draft("unsaved on a failed writer");
    assert!(shell.prepare_input_session_change().is_err());
    assert_eq!(shell.session_id, "session-a");
    assert_eq!(shell.composer.draft(), "unsaved on a failed writer");
    drop(holder);
}

fn recovery_file(layout: &Layout, name: &str) -> std::path::PathBuf {
    layout.state_dir.join("input-recovery").join(name)
}

#[test]
fn deleting_a_session_removes_its_record_images_and_lease_but_no_other_session() {
    let (_home, _project, app, _shell) = super::super::testkit::shell();
    let state = &app.layout.state_dir;
    for session in ["session-a", "session-b"] {
        let mut store = Store::open(&app.layout, session).unwrap();
        store
            .checkpoint(&image_snapshot("pasted", &[8u8; 64]))
            .unwrap();
    }
    // A live writer still owns the input: nothing is removed under it.
    let writer = Store::open(&app.layout, "session-a").unwrap();
    assert!(remove_saved_input(state, "session-a").is_err());
    assert!(recovery_file(&app.layout, "session-a.json").is_file());
    drop(writer);

    assert!(remove_saved_input(state, "session-a").unwrap());
    for name in ["session-a.json", "session-a-images", "session-a.lock"] {
        assert!(
            !recovery_file(&app.layout, name).exists(),
            "{name} was kept"
        );
    }
    assert!(recovery_file(&app.layout, "session-b.json").is_file());
    assert!(sidecar(&app, "session-b", &[8u8; 64]).is_file());
    // Nothing is left, and an id that is not a session id is never joined into a path.
    assert!(!remove_saved_input(state, "session-a").unwrap());
    std::fs::write(state.join("outside.json"), b"{}").unwrap();
    assert!(!remove_saved_input(state, "../outside").unwrap());
    assert!(state.join("outside.json").is_file());
}

fn moved(app: &mut App) -> (tempfile::TempDir, Layout) {
    let old = app.layout.clone();
    let destination = tempfile::tempdir().unwrap();
    app.layout = Layout::with_user_dir(destination.path(), old.user_dir.clone()).unwrap();
    (destination, old)
}

#[test]
fn relocated_session_carries_saved_records_and_live_input_to_the_new_project() {
    let (_home, _project, mut app, mut shell) = saved_shell();
    let saved = shell
        .input_recovery
        .store
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .record
        .pending
        .clone();
    shell
        .composer
        .restore_recovery(image_snapshot("live", &[6u8; 64]), true)
        .unwrap();
    let live = shell.composer.recovery_snapshot().unwrap();
    shell.checkpoint_input(true);
    let (_destination, old) = moved(&mut app);

    shell.poll_input_recovery(&app);

    // The editor keeps its input, and both it and the saved record now live in the new project.
    assert_eq!(shell.composer.recovery_snapshot().unwrap(), live);
    let path = recovery_file(&app.layout, "session-a.json");
    let record = read_record(&path);
    assert_eq!(record.project, app.layout.project_root);
    assert_eq!(record.pending, saved);
    assert!(sidecar(&app, "session-a", &[6u8; 64]).is_file());
    for name in ["session-a.json", "session-a-images", "session-a.lock"] {
        assert!(!recovery_file(&old, name).exists(), "{name} was stranded");
    }
    // The new writer is live: later input is saved there.
    shell.composer.set_draft("typed after the move");
    shell.checkpoint_input(true);
    assert_eq!(read_record(&path).current, draft("typed after the move"));
    assert!(shell.input_recovery.error.is_none());
    drop(shell);
    let reopened = Store::open(&app.layout, "session-a").unwrap();
    assert_eq!(reopened.record.pending.len(), 2);
}

#[test]
fn saved_input_is_carried_without_a_shell_and_records_of_an_earlier_stay_make_room() {
    let (_home, _project, mut app, _shell) = super::super::testkit::shell();
    let (_destination, source) = moved(&mut app);
    let target = app.layout.clone();
    // Nothing saved: nothing is created in either project.
    carry_saved_input(&source, &target, "session-a").unwrap();
    assert!(!recovery_file(&target, "session-a.json").exists());
    for (layout, prefix, count) in [(&target, "stranded", 3), (&source, "moved", 3)] {
        for i in 0..count {
            let mut store = Store::open(layout, "session-a").unwrap();
            store.checkpoint(&draft(&format!("{prefix} {i}"))).unwrap();
        }
    }

    carry_saved_input(&source, &target, "session-a").unwrap();

    let carried = Store::open(&target, "session-a").unwrap();
    // The oldest leftovers of the earlier stay gave way; everything from the source arrived.
    assert_eq!(
        carried.record.pending,
        ["stranded 2", "moved 0", "moved 1", "moved 2"].map(draft)
    );
    for name in ["session-a.json", "session-a-images", "session-a.lock"] {
        assert!(
            !recovery_file(&source, name).exists(),
            "{name} was stranded"
        );
    }
}

/// Four saved records plus a current draft that could not enter the occupied editor.
fn held_conflict() -> (tempfile::TempDir, tempfile::TempDir, App, Shell) {
    let (home, project, app, mut shell) = super::super::testkit::shell();
    for i in 0..5 {
        let mut store = Store::open(&app.layout, "session-a").unwrap();
        store.checkpoint(&draft(&format!("draft {i}"))).unwrap();
    }
    shell.composer.set_draft("typed before recovery opened");
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    assert!(shell.input_recovery.store.is_none());
    (home, project, app, shell)
}

#[test]
fn discard_without_a_writer_keeps_the_draft_that_waited_for_a_free_slot() {
    let (_home, _project, app, mut shell) = held_conflict();
    shell.input_recovery_action("discard").unwrap();
    assert_eq!(shell.composer.draft(), "typed before recovery opened");
    let record = read_record(&recovery_file(&app.layout, "session-a.json"));
    assert_eq!(record.pending, vec![draft("draft 4")]);
    assert_eq!(record.current, draft("typed before recovery opened"));
    assert!(shell.input_recovery.store.is_some());
}

#[test]
fn explicit_draft_command_recovers_the_held_draft_without_waiting_for_the_retry() {
    let (_home, _project, _app, mut shell) = held_conflict();
    assert!(shell.input_recovery.retry_at.unwrap() > Instant::now());
    shell.composer.set_draft("");
    shell.input_recovery_action("status").unwrap();
    assert_eq!(shell.composer.draft(), "draft 4");
    assert!(shell.input_recovery.store.is_some());
}

#[test]
fn failed_opens_back_off_instead_of_retrying_every_second() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    let holder = holder_blocks_session(&app);
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    let wait = |shell: &Shell| {
        shell
            .input_recovery
            .retry_at
            .unwrap()
            .saturating_duration_since(Instant::now())
    };
    assert!(wait(&shell) <= OPEN_RETRY);
    // Not yet due: polling does not touch the store again.
    shell.poll_input_recovery(&app);
    assert_eq!(shell.input_recovery.open_failures, 1);
    for _ in 0..8 {
        shell.input_recovery.retry_at = Some(Instant::now());
        shell.poll_input_recovery(&app);
    }
    assert!(wait(&shell) > OPEN_RETRY * 16);
    assert!(wait(&shell) <= OPEN_RETRY_MAX);
    // Recovery resets the wait, so a later outage starts from the short delay again.
    drop(holder);
    shell.input_recovery.retry_at = Some(Instant::now());
    shell.poll_input_recovery(&app);
    assert!(shell.input_recovery.store.is_some());
    assert_eq!(shell.input_recovery.open_failures, 0);
}

#[test]
fn skipped_timer_save_does_not_clear_a_recorded_save_error() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    shell.composer.set_draft("not saved yet");
    shell.input_recovery.error = Some("this draft is too large to save".into());
    let store = shell.input_recovery.store.as_ref().unwrap().clone();
    let writer = store.lock().unwrap();
    shell.input_recovery.checked = Some(Instant::now() - Duration::from_secs(1));
    shell.checkpoint_input(false);
    // A newer ownership barrier makes the queued job skip its save.
    shell.input_recovery.epoch.fetch_add(1, Ordering::AcqRel);
    drop(writer);
    finish_timer_checkpoint(&mut shell);
    assert!(store.lock().unwrap().record.current.is_empty());
    assert_eq!(
        shell.input_recovery.error.as_deref(),
        Some("this draft is too large to save")
    );
}

#[test]
fn forced_checkpoint_publishes_only_when_input_or_its_saved_files_changed() {
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    let path = recovery_file(&app.layout, "session-a.json");
    // Nothing was typed: leaving or exiting writes no record at all.
    shell.checkpoint_input(true);
    assert!(!path.exists());
    shell
        .composer
        .restore_recovery(image_snapshot("pasted", &[9u8; 64]), true)
        .unwrap();
    shell.checkpoint_input(true);
    let image = std::fs::read_dir(sidecar_dir(&app, "session-a"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let published = fs::path_identity(&path).unwrap();
    // Unchanged input with every file in place is not rewritten.
    shell.checkpoint_input(true);
    assert!(fs::path_identity(&path).unwrap() == published);
    // A truncated sidecar is noticed by the cheap check and rebuilt by the next forced save.
    std::fs::write(&image, b"cut").unwrap();
    shell.checkpoint_input(true);
    assert_eq!(std::fs::read(&image).unwrap(), [9u8; 64]);
    assert!(shell.input_recovery.error.is_none());
}

#[test]
fn damaged_sidecar_is_rebuilt_from_memory_instead_of_blocking_every_save() {
    let (_home, _project, app, _shell) = super::super::testkit::shell();
    let mut store = Store::open(&app.layout, "session-a").unwrap();
    let snapshot = image_snapshot("pasted", &[7u8; 64]);
    store.checkpoint(&snapshot).unwrap();
    let image = sidecar(&app, "session-a", &[7u8; 64]);
    // Same length, other bytes: only reading the file back can tell.
    std::fs::write(&image, [0u8; 64]).unwrap();
    let mut next = store.record.clone();
    next.current = RecoverySnapshot::default();
    next.pending = vec![snapshot.clone()];
    store
        .publish(next)
        .expect("the intact payload in memory must replace the damaged sidecar");
    assert_eq!(std::fs::read(&image).unwrap(), [7u8; 64]);
    drop(store);
    let reopened = Store::open(&app.layout, "session-a").unwrap();
    assert_eq!(reopened.record.pending, vec![snapshot]);
}

#[test]
fn history_return_restores_the_draft_just_left_not_an_older_saved_record() {
    let (_home, _project, app, mut shell) = saved_shell();
    let older = shell
        .input_recovery
        .store
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .record
        .pending
        .clone();
    shell.composer.set_draft("typed just before leaving");
    shell.set_session_id("session-b");
    shell.poll_input_recovery(&app);
    shell.set_session_id("session-a");
    shell.poll_input_recovery(&app);
    assert!(shell.restore_input_recovery_if_empty());
    assert_eq!(shell.composer.draft(), "typed just before leaving");
    let store = shell.input_recovery.store.as_ref().unwrap().lock().unwrap();
    assert_eq!(store.record.pending, older);
}

fn journals(app: &App) -> usize {
    std::fs::read_dir(app.layout.sessions_dir())
        .unwrap()
        .filter(|entry| {
            let name = entry.as_ref().unwrap().file_name();
            name.to_string_lossy().ends_with(".jsonl")
        })
        .count()
}

#[test]
fn deleting_the_current_session_removes_its_saved_input_and_a_refusal_leaves_no_orphan() {
    use crate::app::commands::session::delete_confirmed;
    use crate::storage::session::{Session, SessionMeta};
    let (_home, _project, app, mut shell) = super::super::testkit::shell();
    let session = Session::create(
        &app.layout,
        SessionMeta {
            model: "fixture".into(),
        },
    )
    .unwrap();
    let (id, path) = (session.id().to_owned(), session.path().unwrap().to_owned());
    let mut agent = super::super::testkit::agent(&app, session);
    shell.set_session_id(&id);
    shell.poll_input_recovery(&app);
    shell
        .composer
        .restore_recovery(image_snapshot("pasted", &[5u8; 64]), true)
        .unwrap();
    shell.checkpoint_input(true);
    let saved = [
        format!("{id}.json"),
        format!("{id}-images"),
        format!("{id}.lock"),
    ];
    assert!(
        saved
            .iter()
            .all(|name| recovery_file(&app.layout, name).exists())
    );

    // Unsent input that cannot be saved refuses the delete before a fresh journal is created.
    let store = shell.input_recovery.store.as_ref().unwrap().clone();
    let record = std::mem::replace(
        &mut store.lock().unwrap().path,
        app.layout.state_dir.clone(),
    );
    shell.composer.set_draft("cannot be saved");
    assert!(delete_confirmed(&mut shell, &app, &mut agent, &path, &id).is_err());
    assert_eq!(agent.session().id(), id);
    assert_eq!(journals(&app), 1);
    store.lock().unwrap().path = record;
    drop(store);

    delete_confirmed(&mut shell, &app, &mut agent, &path, &id).unwrap();
    assert_ne!(agent.session().id(), id);
    assert!(!path.exists());
    for name in &saved {
        assert!(
            !recovery_file(&app.layout, name).exists(),
            "{name} was kept"
        );
    }
    assert_eq!(journals(&app), 1);
}
