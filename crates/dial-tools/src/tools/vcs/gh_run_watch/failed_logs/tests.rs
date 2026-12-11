use super::*;
use serde_json::json;

#[test]
fn webhook_and_poll_report_the_same_job_once_but_report_a_rerun() {
    const REPO: &str = "github.com/o/r";
    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
    let webhook = GithubJobFailure::from_workflow_job(
        "GitHub.com/O/R",
        &json!({
            "id": 7, "run_id": 42, "head_sha": SHA.to_ascii_uppercase(),
            "name": "Build", "status": "completed", "conclusion": "failure"
        }),
    )
    .unwrap();
    let polled = |id, attempt| {
        let job = job_from_json(&json!({
            "id": id, "name": "Build", "status": "completed", "conclusion": "failure"
        }))
        .unwrap();
        let run = run_from_json(
            &json!({"id": 42, "head_sha": SHA, "run_attempt": attempt}),
            vec![job],
        )
        .unwrap();
        GithubJobFailure::from_poll(REPO, &run, &run.jobs[0]).unwrap()
    };
    let poll = polled(7, 1);
    assert_eq!(webhook.key.run_attempt, None);
    assert_eq!(poll.key.run_attempt, Some(1));

    for (first, duplicate) in [(webhook.clone(), poll.clone()), (poll, webhook)] {
        let mut progress = FailureProgress::new(None);
        let mut observed = Vec::new();
        for event in [first, duplicate, polled(8, 2)] {
            progress.notify(event, &mut |update| match update {
                WatchUpdate::Failure(event) => observed.push(event.key.job_id),
                _ => panic!("expected a failure notice"),
            });
        }
        assert_eq!(observed, [7, 8]);
    }
}
