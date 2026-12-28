use super::{GitFacts, Situation};
use serde_json::{Value, json};

const CLEAN: GitFacts = GitFacts {
    tracked_changes: false,
    untracked: false,
    has_commit: true,
};
const DIRTY: GitFacts = GitFacts {
    tracked_changes: true,
    ..CLEAN
};

fn after(summary: Value, todo: Value, git: Option<GitFacts>) -> Option<String> {
    Situation::of(&summary, &todo, false).prompt(git)
}

#[test]
fn the_last_turn_decides_the_next_prompt() {
    let step = json!([{"content":"Add the parser","status":"pending"}]);
    let edited = |status: &str, current: bool| {
        json!({"outcome":"completed","changed_files":["a.rs"],"checks_current":current,
            "recorded_checks":[{"name":"cargo test","status":status}]})
    };
    for (case, summary, todo, expected) in [
        (
            "interrupted",
            json!({"outcome":"interrupted"}),
            json!([]),
            Some("Continue where you left off"),
        ),
        (
            "question",
            json!({"outcome":"needs_input"}),
            step.clone(),
            None,
        ),
        ("blocked", json!({"outcome":"blocked"}), step.clone(), None),
        ("failed", json!({"outcome":"failed"}), step.clone(), None),
        (
            "failing check before plan",
            edited("failed", true),
            step.clone(),
            Some("Fix the failing check: cargo test"),
        ),
        (
            "stale failure",
            edited("failed", false),
            json!([]),
            Some("Run the tests that cover these changes"),
        ),
        (
            "open step",
            json!({"outcome":"completed"}),
            step,
            Some("Continue with: Add the parser"),
        ),
        (
            "verified",
            edited("passed", true),
            json!([]),
            Some("Commit these changes"),
        ),
        (
            "unverified",
            edited("unverified", true),
            json!([]),
            Some("Run the tests that cover these changes"),
        ),
        (
            "plain answer",
            json!({"outcome":"answered","changed_files":[]}),
            json!([]),
            None,
        ),
        ("no summary", Value::Null, json!([]), None),
    ] {
        assert_eq!(
            after(summary, todo, Some(DIRTY)).as_deref(),
            expected,
            "{case}"
        );
    }
    assert_eq!(
        after(edited("passed", true), json!([]), Some(CLEAN)),
        None,
        "already committed"
    );
    assert_eq!(
        after(edited("passed", true), json!([]), None),
        None,
        "no Git"
    );
}

#[test]
fn the_plan_offers_the_active_step_and_skips_settled_and_optional_ones() {
    let todo = json!([
        {"content":"done","status":"completed"},
        {"content":"stuck","status":"blocked"},
        {"content":"extra","status":"in_progress","kind":"follow_up"},
        {"content":"later","status":"pending"},
        {"content":"now","status":"in_progress"},
    ]);
    let summary = json!({"outcome":"completed"});
    assert_eq!(
        after(summary.clone(), todo, None).as_deref(),
        Some("Continue with: now")
    );
    for content in ["two\nlines".to_owned(), "x".repeat(81), " ".to_owned()] {
        let todo = json!([{"content":content,"status":"pending"}]);
        assert_eq!(
            after(summary.clone(), todo, None).as_deref(),
            Some("Continue with the next step of the plan"),
            "{content:?}"
        );
    }
}

#[test]
fn a_fresh_session_uses_git_state_and_needs_it_known() {
    let fresh = Situation::of(&Value::Null, &json!([]), true);
    assert!(fresh.needs_git());
    assert_eq!(
        fresh.prompt(Some(DIRTY)).as_deref(),
        Some("Review my uncommitted changes")
    );
    assert_eq!(
        fresh.prompt(Some(CLEAN)).as_deref(),
        Some("Explain what the latest commit changed")
    );
    assert_eq!(fresh.prompt(Some(GitFacts::default())), None, "no commits");
    assert_eq!(fresh.prompt(None), None);
}

#[test]
fn the_probe_reads_a_real_repository() {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(status.status.success(), "{args:?}: {status:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    assert_eq!(
        GitFacts::probe(dir.path()),
        Some(GitFacts {
            untracked: true,
            ..GitFacts::default()
        })
    );
    git(&["add", "a.txt"]);
    git(&["commit", "-qm", "first"]);
    assert_eq!(GitFacts::probe(dir.path()), Some(CLEAN));
    std::fs::write(dir.path().join("a.txt"), "two\n").unwrap();
    assert_eq!(GitFacts::probe(dir.path()), Some(DIRTY));
}
