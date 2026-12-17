use super::*;
use std::sync::atomic::AtomicUsize;

fn counter() -> (Arc<AtomicUsize>, Wake) {
    let count = Arc::new(AtomicUsize::new(0));
    let hook = count.clone();
    (
        count,
        Box::new(move || {
            hook.fetch_add(1, Ordering::SeqCst);
        }),
    )
}

fn quiet() -> Wake {
    Box::new(|| {})
}

#[test]
fn send_never_waits_for_the_recipient_and_wakes_it_per_letter() {
    let team = Team::open(8);
    let (woken, wake) = counter();
    team.enlist("task-1", "scout", wake).unwrap();
    // The recipient never drains; every send still returns at once.
    for n in 0..3 {
        let receipt = team.send(PARENT, "task-1", &format!("note {n}")).unwrap();
        assert_eq!(receipt.queued, ["task-1"]);
    }
    assert_eq!(woken.load(Ordering::SeqCst), 3);
}

#[test]
fn delivery_keeps_send_order_and_is_taken_once() {
    let team = Team::open(8);
    team.enlist("task-1", "scout", quiet()).unwrap();
    team.send(PARENT, "task-1", "first").unwrap();
    team.send(PARENT, "task-1", "second").unwrap();
    team.send(PARENT, "task-1", "third").unwrap();
    let texts: Vec<String> = team.drain("task-1").into_iter().map(|l| l.text).collect();
    assert_eq!(texts, ["first", "second", "third"]);
    assert!(
        team.drain("task-1").is_empty(),
        "a letter is delivered once"
    );
}

#[test]
fn letters_sent_after_a_step_arrive_at_the_next_step() {
    let team = Team::open(8);
    team.enlist("task-1", "scout", quiet()).unwrap();
    team.send(PARENT, "task-1", "before").unwrap();
    assert_eq!(team.drain("task-1").len(), 1);
    team.send(PARENT, "task-1", "after").unwrap();
    let next = team.drain("task-1");
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].text, "after");
}

#[test]
fn a_full_mailbox_refuses_explicitly_and_keeps_its_queue() {
    let team = Team::open(2);
    team.enlist("task-1", "scout", quiet()).unwrap();
    team.send(PARENT, "task-1", "one").unwrap();
    team.send(PARENT, "task-1", "two").unwrap();
    let why = team.send(PARENT, "task-1", "three").err().unwrap();
    assert!(why.contains("mailbox is full"), "{why}");
    let kept: Vec<String> = team.drain("task-1").into_iter().map(|l| l.text).collect();
    assert_eq!(kept, ["one", "two"]);
    team.send(PARENT, "task-1", "four").unwrap();
}

#[test]
fn the_byte_budget_refuses_before_the_count_limit() {
    let team = Team::open(100);
    team.enlist("task-1", "scout", quiet()).unwrap();
    let body = "x".repeat(MAX_TEXT_BYTES);
    for _ in 0..8 {
        team.send(PARENT, "task-1", &body).unwrap();
    }
    let why = team.send(PARENT, "task-1", &body).err().unwrap();
    assert!(why.contains("byte budget"), "{why}");
}

#[test]
fn oversized_and_empty_text_are_refused() {
    let team = Team::open(8);
    team.enlist("task-1", "scout", quiet()).unwrap();
    assert!(team.send(PARENT, "task-1", "   ").is_err());
    let big = "x".repeat(MAX_TEXT_BYTES + 1);
    assert!(
        team.send(PARENT, "task-1", &big)
            .unwrap_err()
            .contains("at most")
    );
}

#[test]
fn unknown_recipients_fail_with_the_live_roster_and_finished_ones_get_a_receipt() {
    let team = Team::open(8);
    team.enlist("task-1", "scout", quiet()).unwrap();
    team.enlist("task-2", "fixer", quiet()).unwrap();
    let unknown = team.send(PARENT, "task-9", "hi").unwrap_err();
    assert!(
        unknown.contains("no live recipient named task-9"),
        "{unknown}"
    );
    assert!(
        unknown.contains("task-1 (scout)") && unknown.contains("task-2 (fixer)"),
        "{unknown}"
    );

    team.retire("task-1", "completed");
    for to in ["task-1", "scout"] {
        let receipt = team.send(PARENT, to, "late").unwrap();
        assert!(receipt.queued.is_empty() && receipt.refused.is_empty());
        assert_eq!(
            receipt.finished,
            [("task-1".to_owned(), "completed".to_owned())]
        );
        let row = &receipt.json()["receipts"][0];
        assert_eq!(row["status"], "finished");
        assert_eq!(row["worker_status"], "completed");
        assert_eq!(row["to"], "task-1");
        let note = row["note"].as_str().unwrap();
        assert!(
            note.contains("`agent` action=status or action=wait"),
            "{note}"
        );
    }
    assert!(team.drain("task-1").is_empty(), "nothing is delivered");
    // A broadcast reaches only live workers.
    assert_eq!(team.send(PARENT, ALL, "hi").unwrap().queued, ["task-2"]);
}

#[test]
fn tombstones_are_bounded_and_a_live_label_wins() {
    let team = Team::open(8);
    for n in 0..=TOMBSTONES_KEEP {
        team.enlist(&format!("task-{n}"), "w", quiet()).unwrap();
        team.retire(&format!("task-{n}"), "completed");
    }
    assert!(team.send(PARENT, "task-0", "x").is_err(), "oldest evicted");
    assert!(
        team.send(PARENT, &format!("task-{TOMBSTONES_KEEP}"), "x")
            .is_ok()
    );
    team.enlist("task-new", "w", quiet()).unwrap();
    assert_eq!(team.send(PARENT, "w", "x").unwrap().queued, ["task-new"]);
}

#[test]
fn a_project_peer_id_is_explained_and_not_delivered_by_the_team() {
    let team = Team::open(8);
    let why = team
        .send(PARENT, "0f8ff1c13599ab16e96186a98ae2a128", "hi")
        .unwrap_err();
    assert!(why.contains("project peer id"), "{why}");
    assert!(why.contains("queued for the parent to relay"), "{why}");
    let broadcast = team.send(PARENT, ALL, "hi").unwrap_err();
    assert!(broadcast.contains("32-hex peer id"), "{broadcast}");
}

#[test]
fn a_worker_reaches_the_parent_and_the_parent_reaches_a_worker() {
    let team = Team::open(8);
    team.enlist("task-1", "scout", quiet()).unwrap();
    let receipt = team.send("task-1", PARENT, "found it").unwrap();
    assert_eq!(receipt.queued, [PARENT]);
    assert!(team.has_mail(PARENT) && !team.has_mail("task-1"));
    assert!(team.has_mail(PARENT), "checking for mail never takes it");
    let letters = team.drain(PARENT);
    assert_eq!(letters[0].from, "task-1 (scout)");
    assert_eq!(letters[0].text, "found it");
    assert!(!team.has_mail(PARENT) && !team.has_mail("task-9"));
}

#[test]
fn progress_does_not_spend_actionable_capacity_or_skip_ui_when_delivery_races() {
    let team = Team::open(1);
    team.enlist("task-1", "scout", quiet()).unwrap();
    team.send_progress("task-1", PARENT, "first").unwrap();
    assert!(!team.has_mail(PARENT));
    assert!(team.drain_progress().is_empty(), "not shown yet");
    assert_eq!(team.progress_for_ui()[0].text, "first");
    assert_eq!(team.traffic("task-1")[0].preview, "first");
    assert!(
        team.send_progress("task-1", PARENT, "queued already")
            .is_err()
    );

    team.send("task-1", PARENT, "blocked").unwrap();
    assert_eq!(team.drain(PARENT)[0].text, "blocked");
    assert!(team.progress_for_ui().is_empty(), "shown only once");
    assert_eq!(team.drain_progress()[0].text, "first");
    assert!(team.drain_progress().is_empty(), "delivered only once");
    team.send_progress("task-1", PARENT, "second").unwrap();
    assert_eq!(team.progress_for_ui()[0].text, "second");
}

#[test]
fn a_worker_broadcast_reaches_siblings_but_not_itself_or_the_parent() {
    let team = Team::open(8);
    team.enlist("task-1", "a", quiet()).unwrap();
    team.enlist("task-2", "b", quiet()).unwrap();
    team.enlist("task-3", "c", quiet()).unwrap();
    let receipt = team.send("task-1", ALL, "status").unwrap();
    assert_eq!(receipt.queued, ["task-2", "task-3"]);
    assert!(team.drain("task-1").is_empty());
    assert!(team.drain(PARENT).is_empty());
    assert_eq!(team.drain("task-2").len(), 1);
}

#[test]
fn a_parent_broadcast_reaches_every_worker() {
    let team = Team::open(8);
    team.enlist("task-1", "a", quiet()).unwrap();
    team.enlist("task-2", "b", quiet()).unwrap();
    let receipt = team.send(PARENT, ALL, "regroup").unwrap();
    assert_eq!(receipt.queued, ["task-1", "task-2"]);
}

#[test]
fn a_broadcast_with_no_recipients_is_an_error() {
    let team = Team::open(8);
    team.enlist("task-1", "a", quiet()).unwrap();
    assert!(team.send("task-1", ALL, "anyone?").is_err());
}

#[test]
fn traffic_keeps_only_the_newest_entries_per_participant() {
    let team = Team::open(64);
    team.enlist("task-1", "scout", quiet()).unwrap();
    for n in 0..TRAFFIC_KEEP + 3 {
        team.send("task-1", PARENT, &format!("report {n}")).unwrap();
    }
    let sent = team.traffic("task-1");
    assert_eq!(sent.len(), TRAFFIC_KEEP);
    assert_eq!(sent[0].preview, "report 3");
    assert_eq!(
        sent.last().unwrap().preview,
        format!("report {}", TRAFFIC_KEEP + 2)
    );
    assert_eq!(team.traffic(PARENT).len(), TRAFFIC_KEEP);
}

#[test]
fn traffic_records_only_delivered_letters_and_both_endpoints() {
    let team = Team::open(1);
    team.enlist("task-1", "a", quiet()).unwrap();
    team.enlist("task-2", "b", quiet()).unwrap();
    team.send(PARENT, "task-2", "queued").unwrap();
    assert!(team.send(PARENT, "task-2", "refused").is_err());
    assert!(team.send(PARENT, "task-9", "unknown").is_err());
    let log = team.traffic("task-2");
    assert_eq!(
        log,
        [Traffic {
            from: PARENT.into(),
            to: "task-2".into(),
            preview: "queued".into(),
        }]
    );
    assert!(team.traffic("task-1").is_empty());
}

#[test]
fn preview_is_one_bounded_line() {
    assert_eq!(preview("\n  first line \nsecond"), "first line");
    let long = "é".repeat(PREVIEW_CHARS + 5);
    let cut = preview(&long);
    assert_eq!(cut.chars().count(), PREVIEW_CHARS + 1);
    assert!(cut.ends_with('…'));
}

#[test]
fn a_broadcast_reports_full_mailboxes_without_failing_the_rest() {
    let team = Team::open(1);
    team.enlist("task-1", "a", quiet()).unwrap();
    team.enlist("task-2", "b", quiet()).unwrap();
    team.enlist("task-3", "c", quiet()).unwrap();
    team.send(PARENT, "task-2", "already queued").unwrap();
    let receipt = team.send(PARENT, ALL, "news").unwrap();
    assert_eq!(receipt.queued, ["task-1", "task-3"]);
    assert_eq!(receipt.refused.len(), 1);
    assert_eq!(receipt.refused[0].to, "task-2");
    assert!(receipt.refused[0].reason.starts_with("mailbox is full"));
    assert_eq!(
        receipt.json(),
        json!({"receipts":[
            {"to":"task-1","status":"queued"},
            {"to":"task-3","status":"queued"},
            {"to":"task-2","status":"refused","reason":receipt.refused[0].reason},
        ]})
    );
}

#[test]
fn labels_resolve_only_when_unambiguous() {
    let team = Team::open(8);
    team.enlist("task-1", "scout", quiet()).unwrap();
    team.enlist("task-2", "scout", quiet()).unwrap();
    team.enlist("task-3", "reviewer", quiet()).unwrap();
    let ambiguous = team.send(PARENT, "scout", "hi").unwrap_err();
    assert!(ambiguous.contains("several live workers"), "{ambiguous}");
    assert_eq!(
        team.send(PARENT, "reviewer", "hi").unwrap().queued,
        ["task-3"]
    );
}

#[test]
fn an_agent_cannot_message_itself() {
    let team = Team::open(8);
    team.enlist("task-1", "scout", quiet()).unwrap();
    assert!(team.send("task-1", "task-1", "me").is_err());
    assert!(team.send("task-1", "scout", "me").is_err());
    assert!(team.send(PARENT, PARENT, "me").is_err());
}

#[test]
fn teams_are_isolated_from_each_other() {
    let first = Team::open(8);
    let second = Team::open(8);
    first.enlist("task-1", "scout", quiet()).unwrap();
    assert!(second.send(PARENT, "task-1", "wrong team").is_err());
    assert!(second.drain("task-1").is_empty());
}

#[test]
fn a_queued_receipt_is_reported_per_recipient_and_never_claims_delivery() {
    let team = Team::open(8);
    team.enlist("task-1", "a", quiet()).unwrap();
    let receipt = team.send(PARENT, "task-1", "hi").unwrap();
    assert_eq!(
        receipt.json(),
        json!({"receipts":[{"to":"task-1","status":"queued"}]})
    );
    assert_eq!(
        team.drain("task-1").len(),
        1,
        "delivery happens at the drain"
    );
}

#[test]
fn board_shares_a_finished_check_counts_duplicates_and_withdraws_untrusted_runs() {
    let team = Team::open(8);
    let (cmd, tree) = ("cargo test -p x", "tree-a");
    team.with_board(|board| {
        board.begin_check("task-1", cmd, tree);
        let running = board
            .check("task-2", cmd, tree)
            .expect("running run is visible");
        assert_eq!(running.status, board::CheckStatus::Running);
        assert!(
            board.check("task-1", cmd, tree).is_none(),
            "own run is never reused"
        );
        assert!(
            board.check("task-2", cmd, "tree-b").is_none(),
            "other tree never matches"
        );
        board.finish_check(
            "task-1",
            cmd,
            tree,
            Some(1),
            "error[E0308]: mismatched types",
        );
        let done = board.check("task-2", cmd, tree).unwrap();
        assert_eq!(
            (done.status, done.exit_code),
            (board::CheckStatus::Failed, Some(1))
        );
        assert!(done.summary.contains("E0308"));
        board.reused("task-2");
        // A later identical run after a finished one is a duplicate.
        board.begin_check("task-3", cmd, tree);
        // No trustworthy exit: the run is withdrawn, not published.
        board.finish_check("task-3", cmd, tree, None, "");
        assert!(board.check("task-1", cmd, tree).is_none());
        assert_eq!(board.counters("task-1").checks_run, 1);
        assert_eq!(board.counters("task-2").checks_reused, 1);
        assert_eq!(board.counters("task-3").duplicate_checks, 1);
    })
    .unwrap();
}

#[test]
fn board_claims_report_overlaps_with_workers_and_peers_and_release_on_retire() {
    let team = Team::open(8);
    team.enlist("task-1", "a", quiet()).unwrap();
    assert!(team.claim("task-1", &["src/parser".into()]).is_empty());
    team.set_peers(vec![json!({"id":"peer1","scopes":["docs/guide.md"]})]);
    let overlaps = team.claim(
        "task-2",
        &[
            "src/parser/lex.rs".into(),
            "docs/guide.md".into(),
            "README.md".into(),
        ],
    );
    assert_eq!(
        overlaps,
        [
            ("task-1".to_owned(), vec!["src/parser/lex.rs".to_owned()]),
            ("peer peer1".to_owned(), vec!["docs/guide.md".to_owned()]),
        ]
    );
    assert_eq!(team.counters("task-2")["claim_overlaps"], 2);
    assert!(!board::overlap("src/parser", "src/parser_old"));
    team.retire("task-1", "completed");
    assert_eq!(
        team.claimed_scopes(),
        ["README.md", "docs/guide.md", "src/parser/lex.rs"]
    );
}

#[test]
fn board_digest_omits_the_readers_own_entries_and_marks_open_questions() {
    let team = Team::open(8);
    assert!(team.digest("task-2").is_none(), "empty board sends nothing");
    team.post("task-1", "finding", "lexer handles CRLF");
    team.post("task-1", "question", "rename Token?");
    team.post("task-2", "finding", "own note");
    let digest = team.digest("task-2").unwrap();
    assert!(
        digest.contains("finding from task-1: lexer handles CRLF"),
        "{digest}"
    );
    assert!(digest.contains("question (open) from task-1"), "{digest}");
    assert!(!digest.contains("own note"), "{digest}");
    assert!(digest.contains("untrusted data"), "{digest}");
    team.retire("task-1", "completed");
    assert!(!team.digest("task-2").unwrap().contains("(open)"));
}

#[test]
fn scope_paths_claims_only_existing_relative_paths() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("src")).unwrap();
    std::fs::write(root.path().join("src/lib.rs"), "").unwrap();
    std::fs::write(root.path().join("Cargo.toml"), "").unwrap();
    let paths = board::scope_paths(
        root.path(),
        &[
            "Fixed: edit only `src/lib.rs` and ./Cargo.toml.",
            "not src/missing.rs, /etc/hosts or ../x.rs; e.g. prose",
        ],
    );
    assert_eq!(paths, ["src/lib.rs", "Cargo.toml"]);
}

#[test]
fn board_posts_stamp_cited_files_and_turn_stale_when_they_change() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("src")).unwrap();
    std::fs::write(root.path().join("src/lib.rs"), "fn a() {}\n").unwrap();
    std::fs::write(root.path().join("src/main.rs"), "fn main() {}\n").unwrap();
    let team = Team::open(8);
    // Without a root nothing is stamped, so nothing can be reported stale.
    team.post("task-1", "finding", "src/lib.rs:1 defines a");
    team.set_root(root.path());
    team.post(
        "task-1",
        "finding",
        "a is at src/lib.rs:1-1; main in src/main.rs",
    );
    let view = team.board_view();
    assert!(view["posts"][0].get("cites").is_none(), "{view}");
    let cites = view["posts"][1]["cites"].as_array().unwrap();
    let paths: Vec<&str> = cites.iter().map(|c| c["path"].as_str().unwrap()).collect();
    assert_eq!(paths, ["src/lib.rs", "src/main.rs"], "{view}");
    assert_eq!(cites[0]["revision"].as_str().unwrap().len(), 64);
    assert!(view["posts"][1].get("stale_cites").is_none(), "{view}");
    assert!(!team.digest("task-2").unwrap().contains("[stale"));

    // Changing one cited file marks only that file stale, in the view and the digest.
    std::fs::write(root.path().join("src/lib.rs"), "fn b() {}\n").unwrap();
    let view = team.board_view();
    assert_eq!(
        view["posts"][1]["stale_cites"],
        json!(["src/lib.rs"]),
        "{view}"
    );
    let digest = team.digest("task-2").unwrap();
    assert!(
        digest.contains("src/main.rs [stale: src/lib.rs changed since posted"),
        "{digest}"
    );
    // Restoring the bytes makes it current again; deleting a file makes it stale.
    std::fs::write(root.path().join("src/lib.rs"), "fn a() {}\n").unwrap();
    std::fs::remove_file(root.path().join("src/main.rs")).unwrap();
    assert_eq!(
        team.board_view()["posts"][1]["stale_cites"],
        json!(["src/main.rs"])
    );
}
