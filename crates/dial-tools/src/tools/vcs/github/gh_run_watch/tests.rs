use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use serde_json::json;

use super::*;
use crate::storage::artifact::ArtifactStore;
use crate::tools::vcs::gh_common::test_support::GhOverride;

/// A `gh` for one test, routed through `GhOverride`. It answers an invocation whose argv ends
/// with a route suffix with that route's body, and records each argv on its own line.
struct FakeGh {
    dir: tempfile::TempDir,
    _override: GhOverride,
}

impl FakeGh {
    fn install(routes: &[(&str, &str)]) -> Self {
        Self::install_with_gate(routes, None)
    }

    fn install_with_gate(routes: &[(&str, &str)], gated_suffix: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \"$*\" in\n",
            root.join("argv").display()
        );
        for (index, (suffix, body)) in routes.iter().enumerate() {
            let file = root.join(format!("response{index}"));
            fs::write(&file, body).unwrap();
            let wait = if Some(*suffix) == gated_suffix {
                format!(
                    "while [ ! -f '{}' ]; do kill -0 \"$PPID\" 2>/dev/null || exit 0; sleep 0.02; done; ",
                    root.join("release").display()
                )
            } else {
                String::new()
            };
            script.push_str(&format!(
                "  *'{suffix}') {wait}cat '{}'; exit 0 ;;\n",
                file.display()
            ));
        }
        script.push_str("esac\necho \"unexpected gh call: $*\" >&2\nexit 1\n");
        let bin = root.join("gh");
        fs::write(&bin, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        }
        // Windows has no file mode bits, so the chmod step is skipped there; the fake is a
        // POSIX shell script and only runs on Unix.
        Self {
            dir,
            _override: GhOverride::install(&bin),
        }
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.dir.path().join("argv"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

fn workspace(root: &Path) -> Workspace {
    Workspace::new(root).unwrap()
}

const RUN_FAILED: &str = r#"{"id":42,"name":"CI","display_title":"Fix build","status":"completed","conclusion":"failure","head_branch":"main","head_sha":"0123456789abcdef0123","created_at":"2024-01-01T00:00:00Z","updated_at":"2024-01-01T00:05:00Z","html_url":"https://github.com/o/r/actions/runs/42"}"#;
const JOBS_FAILED: &str = r#"{"total_count":2,"jobs":[{"id":7,"name":"build","status":"completed","conclusion":"failure","started_at":"2024-01-01T00:00:10Z","completed_at":"2024-01-01T00:04:00Z","html_url":"https://github.com/o/r/actions/runs/42/job/7"},{"id":8,"name":"lint","status":"completed","conclusion":"success","started_at":"2024-01-01T00:00:10Z","completed_at":"2024-01-01T00:01:00Z","html_url":"https://github.com/o/r/actions/runs/42/job/8"}]}"#;
const RUN_PASSED: &str = r#"{"id":42,"name":"CI","display_title":"Fix build","status":"completed","conclusion":"success","head_branch":"main","head_sha":"0123456789abcdef0123","created_at":"2024-01-01T00:00:00Z","updated_at":"2024-01-01T00:05:00Z","html_url":"https://github.com/o/r/actions/runs/42"}"#;
const JOBS_PASSED: &str = r#"{"total_count":1,"jobs":[{"id":8,"name":"lint","status":"completed","conclusion":"success","started_at":"2024-01-01T00:00:10Z","completed_at":"2024-01-01T00:01:00Z","html_url":"https://github.com/o/r/actions/runs/42/job/8"}]}"#;
const LOG_BUILD: &str = "compiling\nerror: boom\nlast line\n";

const JOBS_PATH: &str = "/actions/runs/42/jobs -F per_page=100 -F page=1";

fn expected_failed_text() -> String {
    [
        "# GitHub Actions Run #42",
        "",
        "Repository: o/r",
        "Workflow: CI",
        "Title: Fix build",
        "Branch: main",
        "Status: completed",
        "Conclusion: failure",
        "Created: 2024-01-01T00:00:00Z",
        "Updated: 2024-01-01T00:05:00Z",
        "URL: https://github.com/o/r/actions/runs/42",
        "",
        "## Jobs (2)",
        "",
        "- [failure] build",
        "  Started: 2024-01-01T00:00:10Z",
        "  Completed: 2024-01-01T00:04:00Z",
        "  URL: https://github.com/o/r/actions/runs/42/job/7",
        "- [success] lint",
        "  Started: 2024-01-01T00:00:10Z",
        "  Completed: 2024-01-01T00:01:00Z",
        "  URL: https://github.com/o/r/actions/runs/42/job/8",
        "",
        "## Failed Jobs",
        "",
        "### build [failure]",
        "Run: #42",
        "Workflow: CI",
        "Started: 2024-01-01T00:00:10Z",
        "Completed: 2024-01-01T00:04:00Z",
        "URL: https://github.com/o/r/actions/runs/42/job/7",
        "",
        "Last 2 log lines:",
        "```text",
        "error: boom",
        "last line",
        "```",
        "",
        "Run failed.",
    ]
    .join("\n")
}

#[test]
fn parses_run_ids_and_urls() {
    assert_eq!(
        parse_run_reference(Some(" 42 ")).unwrap(),
        RunRef {
            repo: None,
            run_id: Some(42)
        }
    );
    assert_eq!(
        parse_run_reference(Some("https://github.com/o/r/actions/runs/99/job/5")).unwrap(),
        RunRef {
            repo: Some("github.com/o/r".to_owned()),
            run_id: Some(99)
        }
    );
    assert_eq!(parse_run_reference(None).unwrap(), RunRef::default());
    assert_eq!(
        parse_run_reference(Some("nope")).unwrap_err(),
        RUN_REF_ERROR
    );
}

#[test]
fn resolves_tail_limit() {
    assert_eq!(resolve_tail_limit(&json!({})).unwrap(), 15);
    assert_eq!(resolve_tail_limit(&json!({"tail": 2.9})).unwrap(), 2);
    assert_eq!(resolve_tail_limit(&json!({"tail": 500})).unwrap(), 200);
    assert_eq!(
        resolve_tail_limit(&json!({"tail": 0})).unwrap_err(),
        "tail must be a positive number"
    );
}

#[test]
fn parses_github_timestamps() {
    assert_eq!(
        parse_timestamp_ms("2024-01-01T00:00:10Z"),
        Some(1_704_067_210_000)
    );
    assert_eq!(parse_timestamp_ms("not a time"), None);
}

#[test]
fn completed_failed_run_reports_tail_and_calls_gh_in_order() {
    let fake = FakeGh::install(&[
        ("/actions/jobs/7/logs", LOG_BUILD),
        (JOBS_PATH, JOBS_FAILED),
        ("/actions/runs/42", RUN_FAILED),
    ]);
    let work = tempfile::tempdir().unwrap();
    let ws = workspace(work.path());
    let cancel = AtomicBool::new(false);
    let out = run_with_progress(
        "run_watch",
        &ws,
        &json!({"run": "42", "repo": "o/r", "tail": 2}),
        &cancel,
        &mut |_| {},
    )
    .unwrap();

    assert!(!out.is_error);
    assert_eq!(out.text, expected_failed_text());
    assert_eq!(
        fake.calls(),
        vec![
            "api --method GET /repos/o/r/actions/runs/42",
            "api --method GET /repos/o/r/actions/runs/42/jobs -F per_page=100 -F page=1",
            "api /repos/o/r/actions/jobs/7/logs",
        ]
    );
    let data = out.data.unwrap();
    assert_eq!(data["runId"], json!(42));
    assert_eq!(
        data["watch"]["failedLogs"][0]["tail"],
        json!("error: boom\nlast line")
    );
    assert_eq!(
        data["sourceUrl"],
        json!("https://github.com/o/r/actions/runs/42")
    );
    assert!(data.get("artifactId").is_none());
}

#[cfg(unix)]
#[test]
fn streams_later_failures_before_the_run_finishes_without_repeating_jobs() {
    let running = RUN_FAILED.replace("\"status\":\"completed\"", "\"status\":\"in_progress\"");
    let first = JOBS_FAILED.replace(
        "\"id\":8,\"name\":\"lint\",\"status\":\"completed\",\"conclusion\":\"success\"",
        "\"id\":8,\"name\":\"lint\",\"status\":\"in_progress\",\"conclusion\":null",
    );
    let both = JOBS_FAILED.replace("\"conclusion\":\"success\"", "\"conclusion\":\"failure\"");
    let fake = FakeGh::install_with_gate(
        &[
            (JOBS_PATH, &first),
            ("/actions/runs/42", &running),
            ("/actions/jobs/7/logs", LOG_BUILD),
            ("/actions/jobs/8/logs", "error: lint failed\n"),
        ],
        Some("/actions/jobs/7/logs"),
    );
    let work = tempfile::tempdir().unwrap();
    let ws = workspace(work.path());
    let mut alerts = Vec::new();
    let mut tails = Vec::new();
    let out = run_with_progress(
        "run_watch",
        &ws,
        &json!({"run":"42", "repo":"github.com/o/r"}),
        &AtomicBool::new(false),
        &mut |event| match event {
            WatchUpdate::Failure(failure) => {
                alerts.push(failure.key.job_id);
                match alerts.len() {
                    1 => fs::write(fake.dir.path().join("response0"), &both).unwrap(),
                    2 => {
                        // The first download cannot finish until the later poll has found job 8.
                        fs::write(fake.dir.path().join("release"), "").unwrap();
                        fs::write(fake.dir.path().join("response1"), RUN_FAILED).unwrap();
                    }
                    _ => panic!("duplicate failure notification: {failure:?}"),
                }
            }
            WatchUpdate::FailureLog(failure, text) => {
                tails.push((failure.key.job_id, text.to_owned()))
            }
            WatchUpdate::Snapshot(text) => assert!(!text.contains("Poll: 4"), "{text}"),
        },
    )
    .unwrap();

    assert_eq!(alerts, [7, 8]);
    assert_eq!(tails.len(), 2);
    assert!(tails[0].0 == 7 && tails[0].1.contains("error: boom"));
    assert!(tails[1].0 == 8 && tails[1].1.contains("error: lint failed"));
    assert_eq!(
        fake.calls()
            .iter()
            .filter(|call| call.ends_with("/logs"))
            .count(),
        2
    );
    let data = out.data.unwrap();
    assert_eq!(data["status"], "completed");
    assert_eq!(data["failedJobs"], json!(["build", "lint"]));
    assert_eq!(data["watch"]["failedLogs"].as_array().unwrap().len(), 2);
}

#[cfg(unix)]
#[test]
fn commit_watch_stays_pinned_and_reports_failure_before_other_runs_settle() {
    let sha = "0123456789abcdef0123456789abcdef0123456789";
    let branch = json!({"commit": {"sha": sha}}).to_string();
    let runs = |status| {
        json!({"workflow_runs": [
            {"id": 99, "head_sha": "another revision"},
            {"id": 42, "head_sha": sha, "status": "completed", "conclusion": "failure"},
            {"id": 43, "head_sha": sha, "status": status, "conclusion": "success"}
        ]})
        .to_string()
    };
    let fake = FakeGh::install(&[
        (
            &format!("/actions/runs -F head_sha={sha} -F per_page=100"),
            &runs("in_progress"),
        ),
        ("/branches/main", &branch),
        (JOBS_PATH, JOBS_FAILED),
        (
            "/actions/runs/43/jobs -F per_page=100 -F page=1",
            JOBS_PASSED,
        ),
        ("/actions/jobs/7/logs", LOG_BUILD),
    ]);
    let work = tempfile::tempdir().unwrap();
    let ws = workspace(work.path());
    let mut alerts = 0;
    let out = run_with_progress(
        "run_watch",
        &ws,
        &json!({"repo":"github.com/o/r", "branch":"main"}),
        &AtomicBool::new(false),
        &mut |event| match event {
            WatchUpdate::Failure(failure) => {
                alerts += 1;
                assert_eq!(failure.key.head_sha, sha);
                fs::write(fake.dir.path().join("response0"), runs("completed")).unwrap();
                fs::write(
                    fake.dir.path().join("response1"),
                    r#"{"commit":{"sha":"moved"}}"#,
                )
                .unwrap();
            }
            WatchUpdate::FailureLog(_, text) => assert!(text.contains("error: boom")),
            WatchUpdate::Snapshot(text) => assert!(!text.contains("Poll: 4"), "{text}"),
        },
    )
    .unwrap();
    assert_eq!(alerts, 1);
    assert!(fake.calls().iter().all(|call| !call.contains("/runs/99")));
    let data = out.data.unwrap();
    assert_eq!(data["headSha"], sha);
    assert_eq!(data["status"], "completed");
    assert_eq!(data["conclusion"], "failure");
}

#[test]
fn completed_passing_run_reports_all_jobs_passed_without_logs() {
    let fake = FakeGh::install(&[(JOBS_PATH, JOBS_PASSED), ("/actions/runs/42", RUN_PASSED)]);
    let work = tempfile::tempdir().unwrap();
    let ws = workspace(work.path());
    let cancel = AtomicBool::new(false);
    let out = run_with_progress(
        "run_watch",
        &ws,
        &json!({"run": "42", "repo": "o/r"}),
        &cancel,
        &mut |_| {},
    )
    .unwrap();

    assert!(out.text.ends_with("All jobs passed."));
    assert_eq!(fake.calls().len(), 2);
    assert_eq!(out.data.unwrap()["watch"]["failedLogs"], json!([]));
}

#[test]
fn cancel_before_first_poll_makes_no_gh_call() {
    let fake = FakeGh::install(&[]);
    let work = tempfile::tempdir().unwrap();
    let ws = workspace(work.path());
    let cancel = AtomicBool::new(true);
    let err = run_with_progress(
        "run_watch",
        &ws,
        &json!({"run": "42", "repo": "o/r"}),
        &cancel,
        &mut |_| {},
    )
    .unwrap_err();

    assert_eq!(err, CANCELLED);
    assert!(fake.calls().is_empty());
}

#[test]
fn failed_logs_are_retained_as_artifact_when_store_exists() {
    let _fake = FakeGh::install(&[
        ("/actions/jobs/7/logs", LOG_BUILD),
        (JOBS_PATH, JOBS_FAILED),
        ("/actions/runs/42", RUN_FAILED),
    ]);
    let work = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let ws = workspace(work.path()).with_artifacts(ArtifactStore::new(state.path()).unwrap());
    let cancel = AtomicBool::new(false);
    let out = run_with_progress(
        "run_watch",
        &ws,
        &json!({"run": "42", "repo": "o/r"}),
        &cancel,
        &mut |_| {},
    )
    .unwrap();

    let data = out.data.unwrap();
    let id = data["artifactId"].as_str().unwrap();
    assert!(!id.is_empty());
    assert!(
        out.text
            .ends_with(&format!("\n\nFull failed-job logs: artifact://{id}"))
    );
}

#[test]
fn exact_revision_monitor_reports_new_failed_jobs_while_workflow_is_running() {
    use super::job_watch::PollState;

    const SHA: &str = "a5e553b2be5a537a7adaa24e1d572a97667d8feb";
    let work = tempfile::tempdir().unwrap();
    let ws = workspace(work.path());
    let cancel = AtomicBool::new(false);
    let mut state = PollState::default();
    let poll = |state: &mut PollState, attempt: u32, status: &str, jobs: Value| {
        let runs = json!({"workflow_runs": [
            {"id": 99, "head_sha": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"},
            {"id": 42, "name": "CI", "status": status, "head_sha": SHA, "run_attempt": attempt}
        ]})
        .to_string();
        let jobs = json!({"jobs": jobs}).to_string();
        let fake = FakeGh::install(&[
            (JOBS_PATH, &jobs),
            (
                &format!("/actions/runs -F head_sha={SHA} -F per_page=100"),
                &runs,
            ),
        ]);
        let mut result = Vec::new();
        state
            .collect(&ws, "github.com/o/r", SHA, &cancel, &mut |failure| {
                result.push(failure)
            })
            .unwrap();
        assert!(fake.calls().iter().all(|call| !call.contains("/runs/99")));
        (result, fake.calls())
    };
    let running = json!([
        {"id": 7, "name": "Linux", "status": "completed", "conclusion": "failure",
         "steps": [{"name":"Build", "number":2, "status":"completed", "conclusion":"failure"}]},
        {"id": 9, "name": "Windows", "status": "in_progress"},
        {"id": 10, "status": "completed", "conclusion": "success"},
        {"id": 11, "status": "completed", "conclusion": "cancelled"},
        {"id": 12, "status": "in_progress", "conclusion": "failure"}
    ]);
    let (first, calls) = poll(&mut state, 1, "in_progress", running.clone());
    assert_eq!(first.len(), 1);
    assert!(first[0].render().contains("Failed step: #2 Build"));
    assert!(first[0].job_url().ends_with("/actions/runs/42/job/7"));
    assert_eq!(first[0].key.repo, "github.com/o/r");
    assert_eq!(first[0].key.run_attempt, Some(1));
    assert_eq!(calls.len(), 2, "metadata does not wait for logs");
    let webhook = GithubJobFailure::from_workflow_job(
        "GitHub.com/O/R",
        &json!({
            "id":7, "run_id":42, "head_sha":SHA.to_ascii_uppercase(),
            "name":"Linux", "status":"completed", "conclusion":"failure"
        }),
    )
    .unwrap();
    assert_eq!(webhook.key.dedupe_key(), first[0].key.dedupe_key());
    let (duplicate, calls) = poll(&mut state, 1, "in_progress", running.clone());
    assert!(duplicate.is_empty());
    assert_eq!(calls.len(), 2);

    let mut completed = running;
    completed[1]["status"] = json!("completed");
    completed[1]["conclusion"] = json!("timed_out");
    let (later, _) = poll(&mut state, 1, "completed", completed.clone());
    assert_eq!(later.len(), 1);
    assert!(later[0].render().contains("Windows [timed_out]"));
    let (unchanged, calls) = poll(&mut state, 1, "completed", completed);
    assert!(unchanged.is_empty());
    assert_eq!(calls.len(), 1, "completed attempt reuses its jobs");

    let (rerun, _) = poll(
        &mut state,
        2,
        "completed",
        json!([
            {"id": 13, "name": "Windows", "status": "completed", "conclusion": "failure"}
        ]),
    );
    assert_eq!(rerun.len(), 1);
    assert_eq!(rerun[0].key.run_attempt, Some(2));
    assert_eq!(rerun[0].key.job_id, 13);
}
