use super::*;
use std::sync::Arc;

fn code(error: anyhow::Error) -> ErrorCode {
    error
        .downcast_ref::<super::super::RequestError>()
        .map_or(ErrorCode::Failed, |error| error.code)
}

/// A journal with one finished turn that edited `a.txt` (main) and `b.txt` (main and a worker).
fn journal_with_turn() -> (tempfile::TempDir, tempfile::TempDir, Arc<Checkpoints>, u64) {
    let root = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    for name in ["a.txt", "b.txt"] {
        std::fs::write(root.path().join(name), "original").unwrap();
    }
    let cp = Checkpoints::new(state.path().to_owned(), root.path().to_owned()).unwrap();
    let turn = cp.begin_turn("edit").unwrap();
    for (name, owner) in [("a.txt", "main"), ("b.txt", "main"), ("b.txt", "worker-1")] {
        cp.before_write_as(&root.path().join(name), owner).unwrap();
        std::fs::write(root.path().join(name), format!("edited by {owner}")).unwrap();
    }
    cp.begin_turn("next").unwrap();
    (root, state, Arc::new(cp), turn)
}

#[test]
fn review_lists_turns_files_and_diffs_with_tokens() {
    let (_root, _state, cp, turn) = journal_with_turn();
    let listed = list(Some(&cp));
    assert_eq!(listed["checkpoints"][0]["turn"], turn);
    assert_eq!(listed["checkpoints"][0]["files"], 2);
    assert_eq!(list(None), json!({"checkpoints": []}));

    let files = files(Some(&cp), &json!({"turn": turn})).unwrap();
    assert_eq!(files["files"][0]["path"], "a.txt");
    assert_eq!(files["files"][0]["overlap"], Value::Null);
    assert!(
        files["files"][1]["overlap"]
            .as_str()
            .unwrap()
            .contains("worker-1")
    );

    let diff = diff(Some(&cp), &json!({"turn": turn, "path": "a.txt"})).unwrap();
    assert!(diff["diff"].as_str().unwrap().contains("original"));
    assert!(!diff["token"].as_str().unwrap().is_empty());
}

#[test]
fn restore_needs_fresh_tokens_and_confirmed_overlap() {
    let (root, _state, cp, turn) = journal_with_turn();
    let token = |path: &str| {
        diff(Some(&cp), &json!({"turn": turn, "path": path})).unwrap()["token"].clone()
    };
    let a = token("a.txt");
    std::fs::write(root.path().join("a.txt"), "user edit").unwrap();
    let stale = json!({"turn": turn, "files": [{"path": "a.txt", "token": a}]});
    assert_eq!(
        code(restore(Some(&cp), &stale).unwrap_err()),
        ErrorCode::Conflict
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("a.txt")).unwrap(),
        "user edit"
    );

    let shared = json!({"turn": turn, "files": [{"path": "b.txt", "token": token("b.txt")}]});
    assert_eq!(
        code(restore(Some(&cp), &shared).unwrap_err()),
        ErrorCode::Conflict
    );
    let mut confirmed = shared.clone();
    confirmed["overlap_confirmed"] = json!(true);
    let restored = restore(Some(&cp), &confirmed).unwrap();
    assert_eq!(restored["restored"], json!(["b.txt"]));
    assert_eq!(
        std::fs::read_to_string(root.path().join("b.txt")).unwrap(),
        "original"
    );

    let fresh = json!({"turn": turn, "files": [{"path": "a.txt", "token": token("a.txt")}]});
    restore(Some(&cp), &fresh).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.path().join("a.txt")).unwrap(),
        "original"
    );
}

#[test]
fn conversation_review_restores_only_unchanged_file_after_reopen() {
    let root = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let open = || Arc::new(Checkpoints::new(state.path().into(), root.path().into()).unwrap());
    let cp = open();
    let turn = cp.begin_conversation_turn("pair", "s").unwrap();
    for name in ["a", "b"] {
        let path = root.path().join(name);
        std::fs::write(&path, "my uncommitted work").unwrap();
        cp.before_write(&path).unwrap();
        std::fs::write(&path, "turn edit").unwrap();
        cp.settle_changes();
    }
    cp.seal_review(turn).unwrap();
    drop(cp);
    let cp = open();
    let review = |path| {
        diff(
            Some(&cp),
            &json!({"turn":turn,"session_id":"s","path":path}),
        )
        .unwrap()
    };
    let restore_one = |path, token: &Value| {
        restore(
            Some(&cp),
            &json!({"session_id":"s","turn":turn,"files":[{"path":path,"token":token}]}),
        )
    };
    let b = review("b");
    assert_eq!(b["safe_restore"], true);
    std::fs::write(root.path().join("b"), "later user edit").unwrap();
    assert_eq!(review("b")["safe_restore"], false);
    assert_eq!(
        code(restore_one("b", &b["token"]).unwrap_err()),
        ErrorCode::Conflict
    );
    let a = review("a");
    assert_eq!(a["safe_restore"], true);
    restore_one("a", &a["token"]).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.path().join("a")).unwrap(),
        "my uncommitted work"
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("b")).unwrap(),
        "later user edit"
    );
}

#[test]
fn refusals_carry_codes() {
    let (_root, _state, cp, turn) = journal_with_turn();
    assert_eq!(
        code(files(None, &json!({"turn": 1})).unwrap_err()),
        ErrorCode::NotFound
    );
    assert_eq!(
        code(files(Some(&cp), &json!({})).unwrap_err()),
        ErrorCode::InvalidParams
    );
    assert_eq!(
        code(files(Some(&cp), &json!({"turn": 999})).unwrap_err()),
        ErrorCode::NotFound
    );
    assert_eq!(
        code(diff(Some(&cp), &json!({"turn": turn, "path": "zzz.txt"})).unwrap_err()),
        ErrorCode::NotFound
    );
    assert_eq!(
        code(restore(Some(&cp), &json!({"turn": turn, "files": []})).unwrap_err()),
        ErrorCode::InvalidParams
    );
    assert_eq!(undo_turns(&json!({})).unwrap(), 1);
    assert_eq!(
        code(undo_turns(&json!({"turns": 0})).unwrap_err()),
        ErrorCode::InvalidParams
    );
    let refused = undo_result(
        1,
        Err(crate::rewind::UndoRefusal::Gate(anyhow::anyhow!(
            "hook says no"
        ))),
    );
    assert_eq!(code(refused.unwrap_err()), ErrorCode::Refused);
    let kept = undo_result(
        1,
        Ok(crate::rewind::UndoOutcome {
            rollback_error: Some("disk".into()),
            ..Default::default()
        }),
    )
    .unwrap();
    assert_eq!(kept["conversation_kept"], true);
}

/// The wire `outcome` names how far an undo got; each case is one row of what happened on disk
/// and in the conversation.
#[test]
fn undo_outcome_is_complete_partial_or_no_change() {
    use crate::storage::checkpoint::RollbackReport;
    let report = |restored: &[&str], warnings: &[&str], unrestorable: &[&str]| {
        let strings = |items: &[&str]| items.iter().map(|item| (*item).to_owned()).collect();
        RollbackReport {
            restored: strings(restored),
            warnings: strings(warnings),
            unrestorable: strings(unrestorable),
            ..Default::default()
        }
    };
    let boom = || Some("boom".to_owned());
    let cases: [(&str, crate::rewind::UndoOutcome, &str); 9] = [
        (
            "nothing to undo",
            crate::rewind::UndoOutcome {
                dropped: Some(0),
                ..Default::default()
            },
            "no_change",
        ),
        (
            "conversation rewound",
            crate::rewind::UndoOutcome {
                dropped: Some(2),
                ..Default::default()
            },
            "complete",
        ),
        (
            "files restored and rewound",
            crate::rewind::UndoOutcome {
                files: Some(report(&["a"], &[], &[])),
                dropped: Some(1),
                ..Default::default()
            },
            "complete",
        ),
        (
            "rollback failed before any file",
            crate::rewind::UndoOutcome {
                rollback_error: boom(),
                ..Default::default()
            },
            "no_change",
        ),
        (
            "only a warning, nothing restored",
            crate::rewind::UndoOutcome {
                files: Some(report(&[], &["b failed"], &[])),
                ..Default::default()
            },
            "no_change",
        ),
        (
            "a file failed; conversation kept",
            crate::rewind::UndoOutcome {
                files: Some(report(&["a"], &["b failed"], &[])),
                ..Default::default()
            },
            "partial",
        ),
        (
            "files restored, rewind failed",
            crate::rewind::UndoOutcome {
                files: Some(report(&["a"], &[], &[])),
                rewind_error: boom(),
                ..Default::default()
            },
            "partial",
        ),
        (
            "rewound, checkpoint cleanup failed",
            crate::rewind::UndoOutcome {
                dropped: Some(1),
                cleanup_error: boom(),
                ..Default::default()
            },
            "partial",
        ),
        (
            "oversized file kept",
            crate::rewind::UndoOutcome {
                files: Some(report(&["a"], &[], &["big.bin"])),
                dropped: Some(1),
                ..Default::default()
            },
            "partial",
        ),
    ];
    for (case, outcome, expected) in cases {
        let wire = undo_result(1, Ok(outcome)).unwrap();
        assert_eq!(wire["outcome"], expected, "{case}");
    }
}
