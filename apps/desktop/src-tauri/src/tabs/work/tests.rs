use super::*;
use serde_json::json;

#[test]
fn samples_are_counts_only_and_expire_or_drop_on_switch() {
    let mut tab = super::super::tests::tab("s1", true);
    let now = Instant::now();
    tab.work.session = "s1".into();
    tab.work.observed = Some(now);
    tab.work.requested = Some(now + Duration::from_secs(5));
    tab.work.workers.counts = workers(&json!([
        {"status":"running", "task":"SECRET"}, {"status":"queued"}, {"status":"failed", "result":"SECRET"}
    ]));
    tab.work.jobs.counts = jobs(&json!({"jobs":[
        {"running":true,"command":"SECRET"}, {"running":false,"output":"SECRET"}, {"running":true,"stop_requested":true}
    ]}));
    let summary = tab.work_summary(now + Duration::from_secs(6)).unwrap();
    assert!(summary.contains("6s ago"));
    assert!(summary.contains("1 running, 1 queued, 1 failed"));
    assert!(summary.contains("1 running, 1 stopping, 1 exited"));
    assert!(!summary.contains("SECRET"));
    super::super::tests::finish(&mut tab.model);
    assert!(!tab.model.conversation.turn_running());
    assert!(
        tab.work_summary(now)
            .unwrap()
            .contains("1 running, 1 stopping")
    );
    assert!(tab.work_summary(now + Duration::from_secs(11)).is_none());
    tab.model.conversation.load_history(Some("s2"), &[]);
    assert!(tab.work_summary(now).is_none());
}
