use super::*;

fn terminal(run_id: &str) -> Value {
    json!({"run_id":run_id, "outcome":"incomplete", "effects_unknown":true,
        "step_limit":true, "error":"private diagnostic"})
}

#[test]
fn live_title_keeps_active_run_lineage_and_replays_in_journal_order() {
    let e = env();
    let mut session = new_session(&e);
    let path = session.path().unwrap().to_owned();
    let run = session.begin_run().unwrap().unwrap();
    let leaf = session.branch_leaf().unwrap().to_owned();
    let title = session.live_title().unwrap();
    assert_eq!(
        title.clone().rename("  Named\n chat  ").unwrap(),
        "Named chat"
    );
    assert_eq!(session.title(), "Named chat");
    assert_eq!(session.branch_leaf(), Some(leaf.as_str()));
    let snapshot = Session::read(&path).unwrap();
    assert!(snapshot.live_title().is_none());
    assert_eq!(snapshot.branch_leaf(), Some(leaf.as_str()));
    assert_eq!(snapshot.title(), "Named chat");
    assert_eq!(snapshot.latest_run().unwrap().run_id, run);

    session
        .append(user("do not replace the explicit title"))
        .unwrap();
    session.settle_run(terminal(&run)).unwrap();
    assert_eq!(Session::read(&path).unwrap().title(), "Named chat");
    let fork = session.fork(&e.layout).unwrap();
    assert_eq!(
        Session::read(fork.path().unwrap()).unwrap().title(),
        "Named chat"
    );

    session.rename("Legacy-format title").unwrap();
    assert_eq!(session.title(), "Legacy-format title");
    assert_eq!(Session::read(&path).unwrap().title(), "Legacy-format title");
    title.rename("Latest detached title").unwrap();
    drop(session);

    let reopened = Session::open(&path).unwrap();
    let before = fs::read(&path).unwrap();
    assert!(title.rename("Stale title").is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(reopened.title(), "Latest detached title");
    assert_eq!(reopened.latest_run().unwrap().run_id, run);
    assert!(reopened.latest_run().unwrap().terminal.is_some());
    assert!(Session::ephemeral().live_title().is_none());
}

#[test]
fn live_title_lease_expires_when_the_header_is_rewritten() {
    let e = env();
    let mut session = new_session(&e);
    let old = session.live_title().unwrap();
    old.rename("Preserved during header rewrite").unwrap();
    let path = session.path().unwrap().to_owned();
    session
        .set_additional_dirs(&[e._home.path().join("extra")])
        .unwrap();
    let before = fs::read(&path).unwrap();
    assert!(old.rename("Do not write to the replaced journal").is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(
        Session::read(&path).unwrap().title(),
        "Preserved during header rewrite"
    );
    session
        .live_title()
        .unwrap()
        .rename("New writer can rename")
        .unwrap();
    assert_eq!(
        Session::read(&path).unwrap().title(),
        "New writer can rename"
    );
}

/// A duplicated descriptor shares the lock exactly as a child does between fork and exec. Closing
/// the session must release the lock even while that copy is still open.
#[test]
fn closing_a_session_frees_its_journal_despite_an_inherited_descriptor() {
    let e = env();
    let session = new_session(&e);
    let path = session.path().unwrap().to_owned();
    let created = session.file.as_ref().unwrap().try_clone().unwrap();
    assert!(Session::open_elsewhere(&path), "a live writer is reported");
    drop(session);
    assert!(!Session::open_elsewhere(&path), "after creating");

    let session = Session::open(&path).unwrap();
    let reopened = session.file.as_ref().unwrap().try_clone().unwrap();
    drop(session);
    assert!(!Session::open_elsewhere(&path), "after reopening");
    drop((created, reopened));
}

/// A child forked while the writer was open shares its lock until it execs, so a journal that was
/// just closed can look busy for a moment. A rename must outlast that.
#[test]
fn exact_saved_title_claim_outlasts_a_briefly_shared_lock() {
    let e = env();
    let session = new_session(&e);
    let path = session.path().unwrap().to_owned();
    let id = session.id().to_owned();
    drop(session);
    let held = fs::File::open(&path).unwrap();
    platform_fs::try_lock_journal(&held, true).unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        drop(held);
    });
    let claimed = Session::open_exact_for_rename(&e.layout, &path, &id);
    release.join().unwrap();
    claimed.unwrap();
}

#[test]
fn exact_saved_title_claim_refuses_busy_or_changed_identity_before_repair() {
    let e = env();
    let session = new_session(&e);
    let path = session.path().unwrap().to_owned();
    let id = session.id().to_owned();
    let busy = Session::open_exact_for_rename(&e.layout, &path, &id)
        .err()
        .unwrap();
    assert_eq!(
        busy.downcast_ref::<io::Error>().unwrap().kind(),
        io::ErrorKind::WouldBlock
    );
    drop(session);

    let valid = fs::read(&path).unwrap();
    let mut torn = valid.clone();
    torn.extend_from_slice(br#"{"type":"message"#);
    fs::write(&path, &torn).unwrap();
    let wrong = Session::open_exact_for_rename(&e.layout, &path, "wrong-id")
        .err()
        .unwrap();
    assert!(format!("{wrong:#}").contains("identity changed"));
    assert_eq!(fs::read(&path).unwrap(), torn);

    let saved = Session::open_exact_for_rename(&e.layout, &path, &id).unwrap();
    assert_eq!(fs::read(&path).unwrap(), valid);
    saved
        .live_title()
        .unwrap()
        .rename("Renamed saved journal")
        .unwrap();
    assert_eq!(
        Session::read(&path).unwrap().title(),
        "Renamed saved journal"
    );
}

#[test]
fn live_title_sync_failure_does_not_acknowledge_or_allow_further_appends() {
    let e = env();
    let mut session = new_session(&e);
    let title = session.live_title().unwrap();
    let error = title
        .rename_using("Durability uncertain", |_| {
            Err(io::Error::other("injected sync failure"))
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("durable acknowledgement failed"));
    let path = session.path().unwrap();
    let before = fs::read(path).unwrap();
    assert!(title.rename("Do not retry").is_err());
    assert_eq!(fs::read(path).unwrap(), before);
    let path = path.to_owned();
    assert!(
        session
            .append(user("Do not append behind the fenced writer"))
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), before);
}
#[test]
fn durable_run_receipts_survive_restart_without_replaying_or_inheriting_outcomes() {
    let e = env();
    let mut session = new_session(&e);
    let first = session.begin_run().unwrap().unwrap();
    session.append(user("private prompt")).unwrap();
    let path = session.path().unwrap().to_owned();
    let pending = Session::read(&path).unwrap().latest_run().unwrap();
    assert_eq!(pending.run_id, first);
    assert!(pending.terminal.is_none());

    assert!(session.settle_run(terminal("different run")).is_err());
    session.settle_run(terminal(&first)).unwrap();
    assert_eq!(session.control_state()["turn_outcome"], "incomplete");
    let before = fs::read(&path).unwrap();
    assert!(session.settle_run(terminal(&first)).is_err());
    let receipt = Session::read(&path).unwrap().latest_run().unwrap();
    assert_eq!(
        json!(receipt),
        json!({"run_id":first,
        "terminal":{"outcome":"incomplete","effects_unknown":true,"step_limit":true}})
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    let fork = session.fork(&e.layout).unwrap();
    assert!(fork.latest_run().is_none());
    assert!(fork.lookup_run(&first).unwrap().is_none());

    let next = session.begin_run().unwrap().unwrap();
    assert_ne!(next, first);
    drop(session);
    let mut session = Session::open(&path).unwrap();
    let control = session.control_state();
    assert!(control["turn_summary"].is_null());
    assert!(control["turn_outcome"].is_null());
    let receipt = session.latest_run().unwrap();
    assert_eq!(receipt.run_id, next);
    assert!(receipt.terminal.is_none());
    assert_eq!(session.lookup_run(&next).unwrap(), Some(receipt));
    assert!(session.lookup_run("invalid identifier").is_err());
    assert!(
        session.settle_run(terminal(&next)).is_err(),
        "reading an unknown run does not reopen it"
    );
    assert_eq!(contents(&session.messages()), ["private prompt"]);
}

#[test]
fn a_legacy_writer_cannot_inherit_the_last_run_success() {
    for completed_legacy_turn in [false, true] {
        let e = env();
        let mut session = new_session(&e);
        let run = session.begin_run().unwrap().unwrap();
        session.settle_run(terminal(&run)).unwrap();
        session.append(user("authored by the old writer")).unwrap();
        if completed_legacy_turn {
            session.settle_turn(json!({"outcome":"completed"})).unwrap();
        }
        assert!(session.latest_run().is_none());
        assert!(
            Session::read(session.path().unwrap())
                .unwrap()
                .latest_run()
                .is_none()
        );
    }
}

#[test]
fn a_terminal_sync_failure_is_not_acknowledged_and_fences_new_runs() {
    let e = env();
    let mut session = new_session(&e);
    let run = session.begin_run().unwrap().unwrap();
    let error = session
        .settle_run_with(terminal(&run), |_| {
            Err(io::Error::other("injected sync failure"))
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("durable acknowledgement failed"));
    let receipt = session.latest_run().unwrap();
    assert_eq!(receipt.run_id, run);
    assert!(receipt.terminal.is_none());
    assert!(session.begin_run().is_err());
    assert!(session.settle_run(terminal(&run)).is_err());
    assert!(session.control_state()["turn_summary"].is_null());
    assert!(session.run_outbox(&run, 0).unwrap().is_empty());
    let path = session.path().unwrap().to_owned();
    drop(session);
    // This fixture injected a sync error while leaving the bytes intact. A new owner must
    // establish its own sync fence before acknowledging the previously uncertain receipt.
    let reopened = Session::open(&path).unwrap();
    assert!(reopened.latest_run().unwrap().terminal.is_some());
    assert_eq!(reopened.run_outbox(&run, 1).unwrap()[0]["ordinal"], 2);
}

#[test]
fn a_tool_sync_failure_fences_further_effect_admission() {
    let e = env();
    let mut session = new_session(&e);
    let run = session.begin_run().unwrap().unwrap();
    session
        .append(json!({"role":"assistant","tool_calls":[
            {"id":"call1","function":{"name":"write","arguments":"{}"}}
        ]}))
        .unwrap();
    let error = session
        .sync_tool_boundary_using(|_| Err(io::Error::other("injected tool sync failure")))
        .unwrap_err();
    assert!(format!("{error:#}").contains("injected tool sync failure"));
    assert!(session.sync_tool_boundary().is_err());
    assert!(session.begin_nested_tool("call1", "write").is_err());
    assert!(session.settle_run(terminal(&run)).is_err());
    assert!(session.custom_records("tool_intent_v1").is_empty());
}

#[test]
fn rewinding_to_an_earlier_run_carries_only_the_current_run_identity() {
    let e = env();
    let mut session = new_session(&e);
    let old = session.begin_run().unwrap().unwrap();
    let user_entry = session.append(user("investigate")).unwrap();
    let owner = session.id().to_owned();
    let anchor = session
        .commit_exploration_control(&owner, &user_entry, json!({}))
        .unwrap()
        .entry_id;
    session.settle_run(terminal(&old)).unwrap();

    let current = session.begin_run().unwrap().unwrap();
    session.append(user("continue investigation")).unwrap();
    session
        .append(json!({"role":"assistant", "tool_calls":[
        {"id":"call1","function":{"name":"write","arguments":"{}"}}]}))
        .unwrap();
    let leaf = session
        .append(json!({"role":"tool","tool_call_id":"call1","content":"retained result"}))
        .unwrap();
    let path = session.path().unwrap().to_owned();
    let original = fs::read(&path).unwrap();
    let digest = "a".repeat(64);
    session
        .rewind_exploration(ExplorationRewind {
            owner_id: &owner,
            expected_leaf: &leaf,
            anchor: &anchor,
            siblings: Vec::new(),
            report: json!({"role":"user","content":"investigation report","dial_rewind_report":true,
            "dial_exploration_proof":{"checkpointEntryId":anchor,"digest":digest}}),
            control: json!({}),
            digest,
        })
        .unwrap();
    assert_eq!(
        session.latest_run().unwrap(),
        RunReceipt {
            run_id: current.clone(),
            terminal: None
        }
    );
    session
        .settle_run(json!({"run_id":current,"outcome":"completed",
        "effects_unknown":false,"step_limit":false}))
        .unwrap();
    drop(session);

    let reopened = Session::open(&path).unwrap();
    let receipt = reopened.latest_run().unwrap();
    assert_eq!(receipt.run_id, current);
    assert_eq!(
        receipt.terminal.unwrap().outcome,
        crate::runtime::Phase::Completed
    );
    let archived = reopened.lookup_run(&old).unwrap().unwrap();
    assert_eq!(
        archived.terminal.unwrap().outcome,
        crate::runtime::Phase::Incomplete
    );
    let current_receipt = reopened.lookup_run(&current).unwrap().unwrap();
    assert_eq!(
        current_receipt.terminal.unwrap().outcome,
        crate::runtime::Phase::Completed
    );
    assert_eq!(
        contents(&reopened.messages()),
        ["investigate", "investigation report"]
    );
    assert!(fs::read(&path).unwrap().starts_with(&original));
}

#[test]
fn interrupted_submission_remains_claimed_without_a_terminal_event_after_reopen() {
    let e = env();
    let mut session = new_session(&e);
    let submission = RunSubmission::new("opaque-key", &json!({"text":"private text"})).unwrap();
    let other = RunSubmission::new("opaque-key", &json!({"text":"changed"})).unwrap();
    let run = session
        .begin_run_with_submission(Some(&submission))
        .unwrap()
        .unwrap();
    let path = session.path().unwrap().to_owned();
    drop(session);
    let mut session = Session::open(&path).unwrap();
    let receipt = session.lookup_submission(&submission).unwrap().unwrap();
    assert_eq!(receipt.run_id, run);
    assert!(receipt.terminal.is_none());
    let events = session.run_outbox(&run, 0).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["ordinal"], 1);
    assert!(session.run_outbox(&run, 1).unwrap().is_empty());
    assert!(session.lookup_submission(&other).is_err());
    assert!(
        session
            .begin_run_with_submission(Some(&submission))
            .is_err()
    );
    let journal = fs::read_to_string(&path).unwrap();
    assert!(!journal.contains("private text") && !journal.contains("opaque-key"));
    assert!(
        new_session(&e)
            .lookup_submission(&submission)
            .unwrap()
            .is_none()
    );
}

#[test]
fn failed_admission_sync_reopens_as_an_unknown_claim_not_as_dispatch_permission() {
    let e = env();
    let mut session = new_session(&e);
    let key = RunSubmission::new("claim", &json!({"text":"test"})).unwrap();
    let path = session.path().unwrap().to_owned();
    assert!(
        session
            .begin_run_with_submission_using(Some(&key), |_| Err(io::Error::other(
                "injected admission sync"
            )))
            .is_err()
    );
    let pending = session.submission_status("claim").unwrap().unwrap();
    assert!(pending.terminal.is_none());
    assert!(session.run_outbox(&pending.run_id, 0).unwrap().is_empty());
    drop(session);
    let mut reopened = Session::open(&path).unwrap();
    assert_eq!(
        reopened.submission_status("claim").unwrap(),
        Some(pending.clone())
    );
    assert_eq!(
        reopened.run_outbox(&pending.run_id, 0).unwrap()[0]["ordinal"],
        1
    );
    assert!(reopened.begin_run_with_submission(Some(&key)).is_err());
}

#[test]
fn partial_append_failure_cannot_answer_recovery_queries_until_reopen() {
    let e = env();
    let mut session = new_session(&e);
    let key = RunSubmission::new("partial-write", &json!({})).unwrap();
    let run = session
        .begin_run_with_submission(Some(&key))
        .unwrap()
        .unwrap();
    let path = session.path().unwrap().to_owned();
    let before = fs::read(&path).unwrap();
    let title = session.live_title().unwrap();
    let error = session
        .write_journal_records_using(|mut file| {
            file.write_all(br#"{"type":"message"#)?;
            Err(io::Error::other("injected write failure"))
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("injected write failure"));
    assert!(fs::read(&path).unwrap().len() > before.len());
    let partial = fs::read(&path).unwrap();
    assert!(
        title
            .rename("Do not append behind a partial record")
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), partial);
    assert!(session.lookup_submission(&key).is_err());
    assert!(session.run_outbox(&run, 0).is_err());
    assert!(session.begin_run_with_submission(Some(&key)).is_err());

    let mut reopened = Session::open(&path).unwrap();
    let receipt = reopened.lookup_submission(&key).unwrap().unwrap();
    assert_eq!(receipt.run_id, run);
    assert!(receipt.terminal.is_none());
    assert!(reopened.begin_run_with_submission(Some(&key)).is_err());
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn legacy_journal_and_rollback_append_keep_original_bytes_and_keyed_receipt() {
    let e = env();
    let session = new_session(&e);
    let path = session.path().unwrap().to_owned();
    drop(session);
    let mut header: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    header.as_object_mut().unwrap().remove("schema_version");
    let legacy = format!(
        "{header}\n{}\n",
        journal_message("legacy", None, "legacy prompt")
    );
    fs::write(&path, legacy.as_bytes()).unwrap();
    let key = RunSubmission::new("migration", &json!({"text":"test"})).unwrap();
    let mut session = Session::open(&path).unwrap();
    let run = session
        .begin_run_with_submission(Some(&key))
        .unwrap()
        .unwrap();
    session.settle_run(terminal(&run)).unwrap();
    let leaf = session.branch_leaf().unwrap().to_owned();
    drop(session);

    // The old v0/v1 writer understands the outer message, writes this same ordinary append,
    // and does not interpret, replace, or normalize earlier control-message fields.
    let mut rollback = OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(
        rollback,
        "{}",
        journal_message("rollback", Some(&leaf), "after rollback")
    )
    .unwrap();
    drop(rollback);
    let bytes = fs::read(&path).unwrap();
    assert!(bytes.starts_with(legacy.as_bytes()));
    for _ in 0..2 {
        let mut reopened = Session::open(&path).unwrap();
        assert_eq!(
            contents(&reopened.messages()),
            ["legacy prompt", "after rollback"]
        );
        assert_eq!(
            reopened
                .submission_status("migration")
                .unwrap()
                .unwrap()
                .run_id,
            run
        );
        assert_eq!(reopened.run_outbox(&run, 0).unwrap().len(), 2);
        assert!(reopened.begin_run_with_submission(Some(&key)).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn unknown_or_corrupt_history_disables_receipts_even_after_recovery_diagnostics_are_drained() {
    let e = env();
    for future in [false, true] {
        let mut session = new_session(&e);
        let path = session.path().unwrap().to_owned();
        let historical_run = session.begin_run().unwrap().unwrap();
        session.settle_run(terminal(&historical_run)).unwrap();
        if future {
            let id = session.id().to_owned();
            session
                .append(json!({"role":"dial_state","patch":{},"run_start":{
                "session_id":id,"run_id":"0".repeat(32),"version":999}}))
                .unwrap();
        } else {
            writeln!(
                OpenOptions::new().append(true).open(&path).unwrap(),
                "damaged old record"
            )
            .unwrap();
        }
        session.append(user("still readable")).unwrap();
        drop(session);
        let bytes = fs::read(&path).unwrap();
        let mut reopened = Session::open(&path).unwrap();
        let _ = reopened.take_recovery_diagnostics();
        let attempt = RunSubmission::new("absent-key", &json!({})).unwrap();
        assert!(reopened.submission_status("absent-key").is_err());
        assert!(reopened.begin_run_with_submission(Some(&attempt)).is_err());
        assert!(reopened.begin_run().unwrap().is_none());
        assert!(reopened.latest_run().is_none());
        assert!(reopened.lookup_run(&historical_run).is_err());
        assert!(reopened.run_outbox(&historical_run, 0).is_err());
        assert_eq!(contents(&reopened.messages()), ["still readable"]);
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn a_failed_directory_sync_does_not_publish_a_new_journal() {
    let e = env();
    let home_parent = e.layout.user_dir.parent().unwrap();
    let result = Session::create_file_at_using(
        &e.layout,
        "m",
        None,
        &ImportOrigin::default(),
        |directory| {
            if directory == home_parent {
                Err(io::Error::other("injected directory sync failure"))
            } else {
                Ok(())
            }
        },
    );
    let Err(error) = result else {
        panic!("acknowledged a session whose directory entry was not synced");
    };
    assert!(format!("{error:#}").contains("injected directory sync failure"));
    assert_eq!(fs::read_dir(e.layout.sessions_dir()).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn a_replaced_journal_fences_the_former_writer_before_admitting_work() {
    let e = env();
    let mut stale = new_session(&e);
    let path = stale.path().unwrap().to_owned();
    let replacement = path.with_extension("replacement");
    fs::copy(&path, &replacement).unwrap();
    fs::rename(replacement, &path).unwrap();
    let key = RunSubmission::new("fenced", &json!({})).unwrap();
    assert!(stale.begin_run_with_submission(Some(&key)).is_err());
    let mut current = Session::open(&path).unwrap();
    assert!(current.submission_status("fenced").unwrap().is_none());
    assert!(
        current
            .begin_run_with_submission(Some(&key))
            .unwrap()
            .is_some()
    );
}

#[cfg(unix)]
#[test]
fn replaced_writer_cannot_publish_a_terminal_receipt_after_admission() {
    let e = env();
    let mut stale = new_session(&e);
    let path = stale.path().unwrap().to_owned();
    let key = RunSubmission::new("replace-after-start", &json!({"text":"once"})).unwrap();
    let run = stale
        .begin_run_with_submission(Some(&key))
        .unwrap()
        .unwrap();
    let title = stale.live_title().unwrap();
    let displaced = path.with_extension("displaced");
    fs::rename(&path, &displaced).unwrap();
    fs::copy(&displaced, &path).unwrap();

    let mut current = Session::open(&path).unwrap();
    let before = fs::read(&path).unwrap();
    assert!(
        title
            .rename("Do not append to the displaced inode")
            .is_err()
    );
    assert!(stale.settle_run(terminal(&run)).is_err());
    assert!(stale.append(user("stale transcript")).is_err());
    assert!(stale.lookup_submission(&key).is_err());
    assert_eq!(fs::read(displaced).unwrap(), before);
    let receipt = current.lookup_submission(&key).unwrap().unwrap();
    assert_eq!(receipt.run_id, run);
    assert!(receipt.terminal.is_none());
    assert_eq!(current.run_outbox(&run, 0).unwrap().len(), 1);
    assert!(current.begin_run_with_submission(Some(&key)).is_err());
    assert_eq!(fs::read(path).unwrap(), before);
}
