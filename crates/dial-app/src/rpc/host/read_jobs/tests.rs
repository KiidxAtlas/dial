use super::*;
use crate::config::paths::Layout;
use crate::config::types::Config;
use crate::llm::model_config::ModelSelection;
use serde_json::json;
use std::{
    sync::{RwLock, mpsc},
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(5);

/// Work that stays parked until `gate` opens. It ignores the cancel token, like a read whose
/// owner has no cancellation point.
fn parked(
    gate: &Arc<AtomicBool>,
    value: Value,
) -> impl FnOnce(Arc<AtomicBool>) -> Result<Value> + Send + 'static {
    let gate = gate.clone();
    move |_| {
        while !gate.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(2));
        }
        Ok(value)
    }
}

/// A delivery that forwards into `tx`. The job drops it when the job ends, delivered or not.
fn answer_to(tx: &mpsc::Sender<Result<Value>>) -> impl FnOnce(Result<Value>) + Send + 'static {
    let tx = tx.clone();
    move |result| {
        let _ = tx.send(result);
    }
}

fn wait_for_slots_to_free(jobs: &ReadJobs) {
    let deadline = Instant::now() + WAIT;
    while jobs.in_flight() != 0 {
        assert!(Instant::now() < deadline, "read slots were never released");
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn saturation_refuses_past_the_bound_and_frees_a_slot_when_a_read_finishes() {
    for (lane, limit) in [
        (ReadLane::General, MAX_CONCURRENT_READS),
        (ReadLane::Sessions, MAX_CONCURRENT_SESSION_READS),
        (ReadLane::Settings, MAX_CONCURRENT_SETTINGS_READS),
        (ReadLane::ScreenChange, 1),
        (ReadLane::ModelVerification, 2),
        (ReadLane::RuntimeCheck, MAX_CONCURRENT_RUNTIME_CHECKS),
    ] {
        let jobs = ReadJobs::default();
        let gate = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        for n in 0..limit {
            jobs.spawn(lane, parked(&gate, json!(n)), answer_to(&tx))
                .expect("reads below the bound start");
        }
        let in_flight = jobs.in_flight();
        let refused = jobs.spawn(lane, |_| Ok(json!("extra")), answer_to(&tx));
        drop(tx);
        gate.store(true, Ordering::SeqCst);
        wait_for_slots_to_free(&jobs);

        assert_eq!(in_flight, limit);
        assert_eq!(refusal_code(&refused.unwrap_err()), Some(ErrorCode::Busy));
        let mut delivered: Vec<u64> = rx
            .iter()
            .map(|result| result.unwrap().as_u64().unwrap())
            .collect();
        delivered.sort_unstable();
        assert_eq!(delivered, (0..limit as u64).collect::<Vec<_>>());

        let (tx, rx) = mpsc::channel();
        jobs.spawn(lane, |_| Ok(json!("after")), answer_to(&tx))
            .expect("a freed slot admits the next read");
        assert_eq!(rx.recv_timeout(WAIT).unwrap().unwrap(), json!("after"));
    }
}

#[test]
fn runtime_checks_and_reads_are_bounded_apart_so_neither_starves_the_other() {
    let jobs = ReadJobs::default();
    let gate = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    // A full check lane refuses a further check but leaves every read slot free.
    for n in 0..MAX_CONCURRENT_RUNTIME_CHECKS {
        jobs.spawn(
            ReadLane::RuntimeCheck,
            parked(&gate, json!(n)),
            answer_to(&tx),
        )
        .expect("checks below the bound start");
    }
    let refused = jobs
        .spawn(
            ReadLane::RuntimeCheck,
            parked(&gate, json!("extra")),
            answer_to(&tx),
        )
        .expect_err("a check past the bound is refused");
    assert_eq!(refusal_code(&refused), Some(ErrorCode::Busy));
    assert!(refused.to_string().contains("runtime update checks"));
    for n in 0..MAX_CONCURRENT_READS {
        jobs.spawn(ReadLane::General, parked(&gate, json!(n)), answer_to(&tx))
            .expect("parked checks hold no read slot");
    }
    // And a full read pool does not admit one more read through the check lane's count.
    let refused = jobs
        .spawn(
            ReadLane::General,
            parked(&gate, json!("extra")),
            answer_to(&tx),
        )
        .expect_err("a read past the bound is refused");
    assert_eq!(refusal_code(&refused), Some(ErrorCode::Busy));
    drop(tx);

    gate.store(true, Ordering::SeqCst);
    let answers = rx.iter().take_while(Result::is_ok).count();
    assert_eq!(
        answers,
        MAX_CONCURRENT_RUNTIME_CHECKS + MAX_CONCURRENT_READS
    );
    wait_for_slots_to_free(&jobs);

    // Closing the connection refuses checks like reads.
    jobs.close();
    let (tx, _rx) = mpsc::channel();
    let refused = jobs
        .spawn(ReadLane::RuntimeCheck, |_| Ok(json!(1)), answer_to(&tx))
        .expect_err("no check starts on a closed connection");
    assert_eq!(refusal_code(&refused), Some(ErrorCode::Busy));
}

#[test]
fn closing_the_connection_suppresses_late_answers_and_refuses_new_reads() {
    let jobs = ReadJobs::default();
    let gate = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    jobs.spawn(
        ReadLane::General,
        parked(&gate, json!("late")),
        answer_to(&tx),
    )
    .unwrap();
    // Shutdown while the handler is parked: the controller stops accepting reads at once.
    jobs.close();
    let refused = jobs
        .spawn(ReadLane::General, |_| Ok(json!(1)), answer_to(&tx))
        .expect_err("no read starts on a closed connection");
    assert_eq!(refusal_code(&refused), Some(ErrorCode::Busy));
    drop(tx);

    // The non-cancellable handler finishes on its own, but nothing is delivered: the only sender
    // was dropped with the job, so the receiver disconnects without a message.
    gate.store(true, Ordering::SeqCst);
    assert!(matches!(
        rx.recv_timeout(WAIT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
    wait_for_slots_to_free(&jobs);
}

#[test]
fn cancellable_work_sees_the_connection_token_and_its_answer_is_dropped() {
    let jobs = ReadJobs::default();
    let stopped = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let observed = stopped.clone();
    jobs.spawn(
        ReadLane::General,
        move |cancel| {
            while !cancel.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(2));
            }
            observed.store(true, Ordering::SeqCst);
            Ok(json!("cancelled"))
        },
        answer_to(&tx),
    )
    .unwrap();
    drop(tx);
    jobs.close();
    assert!(matches!(
        rx.recv_timeout(WAIT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
    assert!(stopped.load(Ordering::SeqCst), "work saw the cancel token");
}

#[test]
fn an_admin_read_routed_through_a_job_delivers_the_owner_answer() {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_path_buf()).unwrap();
    let config = Config {
        project_root: project.path().to_path_buf(),
        ..Config::default()
    };
    let admin = Arc::new(super::super::Admin {
        layout: Arc::new(RwLock::new(layout)),
        config: Arc::new(RwLock::new(config)),
        scan: Default::default(),
        overlay: toml::Table::new(),
    });
    let jobs = ReadJobs::default();
    let (tx, rx) = mpsc::channel();
    let reader = admin.clone();
    jobs.spawn(
        ReadLane::General,
        move |_| {
            reader.handle(
                "list_checks",
                &Value::Null,
                (None, ModelSelection::default()),
            )
        },
        answer_to(&tx),
    )
    .unwrap();
    let answer = rx.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(answer["configured"], json!([]));
}

#[test]
fn saturated_background_reads_leave_session_and_settings_reads_available() {
    use super::super::Admin;

    let jobs = ReadJobs::default();
    let gate = Arc::new(AtomicBool::new(false));
    let (background_tx, _background_rx) = mpsc::channel();
    let probes = Admin::read_lane("list_models", &json!({"refresh": true})).unwrap();
    for n in 0..MAX_CONCURRENT_READS {
        jobs.spawn(probes, parked(&gate, json!(n)), answer_to(&background_tx))
            .unwrap();
    }

    // Collect the results before releasing the parked jobs, but assert only afterward so a
    // regression does not leave their threads parked. No provider or computer backend is used.
    let reads = [
        ("list_sessions", json!({})),
        ("resolve_session", json!({})),
        ("search_sessions", json!({})),
        ("session_messages", json!({})),
        ("computer_status", json!({})),
        ("get_settings", json!({"key": "integrations"})),
        ("list_models", json!({"purpose": "embedding"})),
    ];
    let results: Vec<_> = reads
        .into_iter()
        .map(|(method, params)| {
            let lane = Admin::read_lane(method, &params).unwrap();
            let (tx, rx) = mpsc::channel();
            jobs.spawn(lane, move |_| Ok(json!(method)), answer_to(&tx))
                .map(|()| (method, rx.recv_timeout(WAIT)))
        })
        .collect();
    let refused = jobs.spawn(probes, |_| Ok(Value::Null), answer_to(&background_tx));
    gate.store(true, Ordering::SeqCst);
    wait_for_slots_to_free(&jobs);

    assert_eq!(refusal_code(&refused.unwrap_err()), Some(ErrorCode::Busy));
    for result in results {
        let (method, answer) = result.expect("a local read must not share the full probe lane");
        assert_eq!(answer.unwrap().unwrap(), json!(method));
    }
}
