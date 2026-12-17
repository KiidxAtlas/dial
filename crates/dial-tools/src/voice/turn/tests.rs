use super::*;

#[test]
fn only_valid_positive_scores_can_complete() {
    assert_eq!(classify(json!(0.5), false).unwrap(), Decision::Hold);
    assert_eq!(classify(json!(0.5), true).unwrap(), Decision::Complete);
    assert_eq!(classify(json!(0.4), true).unwrap(), Decision::Hold);
    assert_eq!(classify(json!("noise"), false).unwrap(), Decision::Noise);
    for invalid in [json!(null), json!("noise"), json!(1.1), json!(-0.1)] {
        assert!(classify(invalid, true).is_err());
    }
}

#[test]
fn conversational_cues_only_veto_unfinished_endings() {
    use Decision::{Complete, Hold, Noise};
    for (text, expected) in [
        ("Um…", Hold),
        ("Open this AND.", Hold),
        ("Not that file, I mean—", Hold),
        ("I would like you to", Hold),
        ("I would like you to open it.", Complete),
        ("Um, open this and close that.", Complete),
        ("Explain ‘because’.", Complete),
        ("What do I mean?", Complete),
        ("Wait, actually.", Complete),
        ("Continue.", Complete),
    ] {
        assert_eq!(conversational_veto(text, Complete), expected, "{text}");
        for verdict in [Hold, Noise] {
            assert_eq!(conversational_veto(text, verdict), verdict, "{text}");
        }
    }
}

#[cfg(unix)]
fn worker(script: &str) -> JsonProcess {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]);
    JsonProcess::start(command, Default::default()).unwrap()
}

#[cfg(unix)]
#[test]
fn reuses_worker_and_discards_out_of_order_replies() {
    let env = VoiceEnv::default();
    let detector = Detector::new(&env);
    let abort = AtomicBool::new(false);
    *detector.worker.lock().unwrap() = Some(worker(
        r#"
        for id in 1 2 2; do
            read -r request || exit 1
            printf '{"id":%s,"result":0.45}\n' "$id"
        done
    "#,
    ));
    assert_eq!(
        detector.evaluate(&[vec![0.1]], &abort).unwrap(),
        Decision::Hold
    );
    assert_eq!(
        detector.confirm("line\nbreak", &abort).unwrap(),
        Decision::Complete
    );
    assert!(detector.confirm("another", &abort).is_err());
    assert!(detector.worker.lock().unwrap().is_none());
}

#[cfg(unix)]
#[test]
fn cancellation_discards_a_stalled_worker() {
    let env = VoiceEnv::default();
    let detector = Detector::new(&env);
    *detector.worker.lock().unwrap() = Some(worker("read -r request; exec sleep 30"));
    let abort = AtomicBool::new(false);
    let started = std::time::Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            abort.store(true, Ordering::Release);
        });
        assert!(detector.confirm("cancel", &abort).is_err());
    });
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(detector.worker.lock().unwrap().is_none());
}
