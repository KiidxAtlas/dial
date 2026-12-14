use super::*;
use crate::app::collab::liveness::{self, Journals};

fn snapshot_of(journal: &str) -> Snapshot {
    let mut progress = JournalProgress::default();
    for line in journal.lines() {
        progress.feed(line.as_bytes());
    }
    progress.snapshot()
}

#[test]
fn a_running_tool_is_the_current_step_with_its_argument() {
    let snapshot = snapshot_of(include_str!("fixtures/running_tool.jsonl"));
    assert_eq!(
        snapshot.step.as_deref(),
        Some("running bash: cargo test -p demo")
    );
    let progress = snapshot.progress;
    assert_eq!(
        progress.recent_tools,
        [
            "edit: src/lib.rs → ok",
            "write: tests/adds.rs → ok",
            "bash: cargo test -p demo → running"
        ]
    );
    assert_eq!(progress.files_modified, ["src/lib.rs", "tests/adds.rs"]);
    assert_eq!(progress.files_total, 2);
    assert_eq!(progress.verdict, None);
    assert_eq!(progress.pending, None);
    assert_eq!(
        progress.last_text.as_deref(),
        Some("Patched the adder. Running the tests now.")
    );
}

#[test]
fn passing_tests_give_counts_and_a_finished_turn_is_not_unknown() {
    let snapshot = snapshot_of(include_str!("fixtures/passing_tests.jsonl"));
    assert_eq!(snapshot.step.as_deref(), Some("turn ended (completed)"));
    let progress = snapshot.progress;
    assert_eq!(
        progress.verdict.as_deref(),
        Some("run cargo test -p demo: passed (12 passed, 0 failed)")
    );
    // The completion repeats a file already counted.
    assert_eq!(progress.files_total, 2);
    assert_eq!(progress.last_text.as_deref(), Some("All 12 tests pass."));
}

#[test]
fn failing_tests_name_the_first_failure() {
    let snapshot = snapshot_of(include_str!("fixtures/failing_tests.jsonl"));
    assert_eq!(snapshot.step.as_deref(), Some("writing a reply"));
    assert_eq!(
        snapshot.progress.verdict.as_deref(),
        Some(
            "run cd demo && cargo test -p demo 2>&1 | tail -40: failed (12 passed, 1 failed); first failure: demo::adds"
        )
    );
    assert_eq!(
        snapshot.progress.recent_tools.last().map(String::as_str),
        Some("bash: cd demo && cargo test -p demo 2>&1 | tail -40 → failed")
    );
}

#[test]
fn verify_and_node_runs_report_counts_and_the_first_failing_name() {
    let verify = r#"{"type":"runtime","node":{"id":"runtime-9","kind":"tool","label":"verify","call_id":"v1","presentation":{"target":"app::collab"},"result":{"phase":"failed","revision":5,"text":"Verify: Passed 3, Failed 2","data":{"counts":{"passed":3,"failed":2},"results":[{"name":"fmt","status":"passed"},{"name":"app::collab::adds","status":"failed"}]}}}}"#;
    assert_eq!(
        snapshot_of(verify).progress.verdict.as_deref(),
        Some("verify app::collab: failed (3 passed, 2 failed); first failure: app::collab::adds")
    );
    let node = r#"{"type":"runtime","node":{"id":"runtime-9","kind":"tool","label":"bash","call_id":"n1","presentation":{"target":"node --test src/*.test.mjs","tone":"shell"},"result":{"phase":"completed","revision":5,"text":"✖ picker groups models (1.2ms)\nℹ tests 4\nℹ pass 3\nℹ fail 1\n[exit code: 1]"}}}"#;
    assert_eq!(
        snapshot_of(node).progress.verdict.as_deref(),
        Some(
            "run node --test src/*.test.mjs: failed (3 passed, 1 failed); first failure: picker groups models"
        )
    );
    let build = r#"{"type":"runtime","node":{"id":"runtime-9","kind":"tool","label":"bash","call_id":"b1","presentation":{"target":"cargo build","tone":"shell"},"result":{"phase":"completed","revision":5,"text":"   Compiling demo\nerror[E0425]: cannot find value `x` in this scope\n[exit code: 101]"}}}"#;
    assert_eq!(
        snapshot_of(build).progress.verdict.as_deref(),
        Some(
            "run cargo build: failed; first failure: error[E0425]: cannot find value `x` in this scope"
        )
    );
    // Not a check: no verdict.
    let ls = r#"{"type":"runtime","node":{"id":"runtime-9","kind":"tool","label":"bash","call_id":"l1","presentation":{"target":"ls","tone":"shell"},"result":{"phase":"completed","revision":5,"text":"a\n[exit code: 0]"}}}"#;
    assert_eq!(snapshot_of(ls).progress.verdict, None);
}

fn journal_home(name: &str, body: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let sessions = dir.path().join("projects/demo-0123abcd/sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let path = sessions.join(format!("20261205T100000000Z_{name}.jsonl"));
    std::fs::write(&path, body).unwrap();
    (dir, path)
}

#[test]
fn an_approval_wait_is_the_current_step_and_the_pending_fact() {
    let (dir, _) = journal_home("worker", include_str!("fixtures/approval_wait.jsonl"));
    let mut journals = Journals::new(Some(dir.path().to_owned()));
    let facts = journals.observe("worker");
    assert_eq!(
        facts.snapshot.step.as_deref(),
        Some("running bash: rm -rf target && cargo build")
    );
    let waiting = "approval for bash: rm -rf target && cargo build";
    let live = liveness::liveness(None, Some("Thinking…".into()), Some(waiting.into()), facts);
    assert_eq!(live.step, Some(format!("waiting on {waiting}")));
    assert_eq!(live.progress.pending.as_deref(), Some(waiting));
    assert_eq!(live.journal_lines, Some(10));
    let text = live.describe(0);
    assert!(
        text.contains("{session data, untrusted: waiting on: approval for bash"),
        "{text}"
    );
    assert!(text.chars().count() <= dial_desktop_companion::mind::MAX_JOB_FACTS);
}

#[test]
fn the_journal_is_read_incrementally_across_a_partial_line_and_the_sidecar_counts_as_a_write() {
    use std::io::Write;
    let journal = include_str!("fixtures/running_tool.jsonl");
    let (head, tail) = journal.split_at(journal.len() - 40);
    let (dir, path) = journal_home("worker", head);
    let mut journals = Journals::new(Some(dir.path().to_owned()));
    let first = journals.observe("worker");
    // The cut-off running tool is not seen yet; the lines before it are.
    assert_eq!(
        first.snapshot.step.as_deref(),
        Some("after write: tests/adds.rs")
    );
    std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(tail.as_bytes())
        .unwrap();
    let second = journals.observe("worker");
    assert_eq!(second.snapshot, snapshot_of(journal));
    assert_eq!(second.lines, Some(journal.lines().count() as u64));
    assert!(second.written > first.written);

    std::fs::write(path.with_extension("streams"), "{\"kind\":\"snapshot\"}\n").unwrap();
    let third = journals.observe("worker");
    assert!(third.written > second.written);
    assert_eq!(third.lines, second.lines);
}

#[test]
fn admission_supersedes_old_receipts_before_the_prompt_and_ignores_child_feedback() {
    let mut journal = JournalProgress::default();
    for line in include_str!("fixtures/passing_tests.jsonl").lines() {
        journal.feed(line.as_bytes());
    }
    assert_eq!(journal.snapshot().outcome.unwrap().0, "done");
    let end = |id: &str, outcome: &str| serde_json::json!({"type":"message","message":{"role":"dial_state","settled_turn":true,"patch":{"turn_summary":{"run_receipt_version":1,"run_id":id,"outcome":outcome,"effects_unknown":false,"step_limit":false}}}});
    for (run, outcome, expected) in [
        ("second", "incomplete", "failed"),
        ("third", "interrupted", "cancelled"),
        ("fourth", "needs_input", "needs_answer"),
        ("last", "completed", "done"),
    ] {
        for record in [
            serde_json::json!({"type":"message","message":{"role":"dial_state","run_start":{"session_id":"worker","version":1,"run_id":run}}}),
            serde_json::json!({"type":"message","message":{"role":"user"}}),
            serde_json::json!({"type":"message","message":{"role":"user","dial_worker_result":{}}}),
            end("older", "completed"),
            serde_json::json!({"type":"runtime","node":{"kind":"completion","result":{"phase":"completed"}}}),
        ] {
            journal.feed(record.to_string().as_bytes());
            let view = journal.snapshot();
            assert_eq!(view.turn.as_deref(), Some(run));
            assert!(view.outcome.is_none() && view.progress.verdict.is_none());
        }
        journal.feed(end(run, outcome).to_string().as_bytes());
        assert_eq!(journal.snapshot().outcome.unwrap().0, expected);
    }
    assert_eq!(journal.snapshot().user_turns, 5);
}

#[test]
fn successful_check_and_parent_report_do_not_finish_a_running_child() {
    let mut journal = JournalProgress::default();
    let mut lines = include_str!("fixtures/passing_tests.jsonl").lines();
    let end = lines.next_back().unwrap();
    for line in lines {
        journal.feed(line.as_bytes());
    }
    assert!(journal.snapshot().progress.verdict.is_some());
    assert!(journal.snapshot().outcome.is_none());
    journal.feed(
        br#"{"type":"runtime","node":{"kind":"worker","id":"child","result":{"phase":"running"}}}"#,
    );
    journal.feed(end.as_bytes());
    assert!(journal.snapshot().outcome.is_none());
    journal.feed(br#"{"type":"runtime","node":{"kind":"worker","id":"child","result":{"phase":"completed"}}}"#);
    assert_eq!(journal.snapshot().outcome.unwrap().0, "done");
}

#[test]
fn detached_quiet_window_requires_continuous_evidence_and_recovers_on_same_time_growth() {
    use std::time::{Duration, Instant, UNIX_EPOCH};
    let (dir, path) = journal_home(
        "worker",
        "{\"type\":\"message\",\"message\":{\"role\":\"user\"}}\n",
    );
    let mut journals = Journals::new(Some(dir.path().to_owned()));
    let now = Instant::now();
    let wall = UNIX_EPOCH + Duration::from_secs(1_780_000_000);
    let old = wall - Duration::from_secs(3600);
    let set_time = |path: &std::path::Path, at| {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(at)
            .unwrap()
    };
    set_time(&path, old);
    let mut poll = |seconds| {
        let elapsed = Duration::from_secs(seconds);
        journals.observe_at("worker", now + elapsed, wall + elapsed);
        journals.detached_state("worker", now + elapsed, wall + elapsed)
    };
    assert_eq!(poll(0), "unknown");
    assert_eq!(poll(179), "unknown");
    assert_eq!(poll(180), "idle");
    let stream = path.with_extension("streams");
    std::fs::write(&stream, "progress").unwrap();
    set_time(&stream, old);
    assert_eq!(poll(181), "running");
    assert_eq!(poll(360), "running");
    assert_eq!(poll(361), "idle");
    set_time(&stream, wall + Duration::from_secs(3600));
    assert_eq!(poll(362), "unknown");
    std::fs::write(&path, "{").unwrap();
    set_time(&path, old);
    set_time(&stream, old);
    assert_eq!(poll(600), "unknown");
}
