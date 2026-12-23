use super::*;
use crate::agent::run::coordination::tests::with_agent;

fn record(agent: &mut Agent<'_>, record: Value) {
    let mut state = agent.session.control_state();
    state[KEY] = record;
    agent.session.set_control_state(state).unwrap();
}

#[test]
fn a_resumed_session_reports_its_lost_jobs_once_and_a_fork_reports_none() {
    with_agent("", |agent| {
        let jobs = json!([{"name":"bg1", "command":"cargo test"}]);
        record(
            agent,
            json!({"session":"another session", "jobs":jobs, "durable":["build"]}),
        );
        agent.settle_job_ledger().unwrap();
        assert!(agent.background.notices.is_empty());
        assert!(!agent.has_durable_jobs());
        assert!(agent.session.control_state()[KEY].is_null());

        // The next process of this session starts with an empty ledger and an empty job table.
        let id = agent.session.id().to_owned();
        agent.background.ledger = State::default();
        record(agent, json!({"session":id, "jobs":jobs, "durable":[]}));
        agent.settle_job_ledger().unwrap();
        let notices = &agent.background.notices;
        assert!(
            matches!(notices.as_slice(), [one] if one.contains("bg1") && one.contains("cargo test")),
            "{notices:?}"
        );
        agent.background.ledger = State::default();
        agent.settle_job_ledger().unwrap();
        assert_eq!(agent.background.notices.len(), 1);
    });
}

#[test]
fn a_forgotten_durable_job_stops_being_tracked_without_a_report() {
    with_agent("", |agent| {
        let id = agent.session.id().to_owned();
        let name = "ledger-test-never-admitted";
        record(agent, json!({"session":id, "jobs":[], "durable":[name]}));
        agent.load_job_ledger();
        assert!(agent.has_durable_jobs());
        agent.collect_durable_results(Instant::now());
        assert!(!agent.has_durable_jobs());
        assert!(agent.background.notices.is_empty());
    });
}
