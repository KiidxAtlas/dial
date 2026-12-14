use super::*;
use serde_json::json;

#[test]
fn samples_are_counts_only_and_expire_or_drop_on_switch() {
    let mut tab = super::super::tests::tab("s1", true);
    let now = Instant::now();
    tab.work.session = "s1".into();
    for sample in [&mut tab.work.workers, &mut tab.work.jobs] {
        sample.observed = Some(now);
        sample.requested = Some(now + Duration::from_secs(5));
    }
    tab.work.workers.counts = workers(&json!([
        {"status":"running", "task":"SECRET"}, {"status":"queued"}, {"status":"failed", "result":"SECRET"}
    ]));
    tab.work.jobs.counts = jobs(&json!({"jobs":[
        {"running":true,"command":"SECRET"}, {"running":false,"output":"SECRET"}, {"running":true,"stop_requested":true}
    ]}));
    let summary = tab.work_summary(now + Duration::from_secs(6)).unwrap();
    assert!(tab.has_active_work(now + Duration::from_secs(6)));
    assert!(!tab.has_active_work(now + Duration::from_secs(11)));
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
    assert!(!tab.has_active_work(now));
}

impl Tab {
    pub(crate) fn fixture_work(&mut self, at: Instant, agents: Value, commands: Value) {
        self.work.session = self.session().unwrap().into();
        self.work.turn = self.model.conversation.turn_run_id().map(str::to_owned);
        self.work.workers.observed = Some(at);
        self.work.workers.counts = workers(&agents);
        self.work.jobs.observed = Some(at);
        self.work.jobs.counts = jobs(&commands);
    }
}

#[test]
fn a_late_response_cannot_renew_an_expired_sample() {
    let mut tab = super::super::tests::tab("s1", true);
    let now = Instant::now();
    let (tx, rx) = std::sync::mpsc::channel();
    tab.work.session = "s1".into();
    tab.work.jobs.requested = Some(now);
    tab.work.jobs.pending = Some(rx);
    tx.send(Ok(json!({"jobs":[{"running":true}]}))).unwrap();
    tab.work.jobs.receive(jobs);
    assert!(tab.has_active_work(now + INTERVAL));
    assert!(!tab.has_active_work(now + INTERVAL * 3));
    tab.model.conversation.apply_event(&dial_client::Event {
        kind: "run_started".into(),
        body: json!({"request_id":1,"run_id":"new"}),
    });
    assert_eq!(tab.model.conversation.turn_run_id(), Some("new"));
    assert!(!tab.has_active_work(now + INTERVAL));
}
