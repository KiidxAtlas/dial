use super::*;

#[test]
fn only_valid_positive_scores_can_complete() {
    assert_eq!(classify(json!(0.5), false).unwrap(), Decision::Unsure);
    assert_eq!(classify(json!(0.05), false).unwrap(), Decision::Hold);
    assert_eq!(classify(json!(0.5), true).unwrap(), Decision::Complete);
    assert_eq!(classify(json!(0.4), true).unwrap(), Decision::Hold);
    assert_eq!(classify(json!("noise"), false).unwrap(), Decision::Noise);
    for invalid in [json!(null), json!("noise"), json!(1.1), json!(-0.1)] {
        assert!(classify(invalid, true).is_err());
    }
}

#[test]
fn continuation_cues_mark_words_as_unfinished() {
    for text in [
        "Um…",
        "Open this AND.",
        "Not that file, I mean—",
        "I would like you to",
        "Can you check the...",
        "I want to change the.",
        "And then.",
        "Because?",
        "Open the file—",
    ] {
        assert!(unfinished(text), "{text}");
        assert!(!finished_sentence(text), "{text}");
    }
    for text in [
        "I would like you to open it.",
        "Um, open this and close that.",
        "Explain ‘because’.",
        "What do I mean?",
        "What is it made of?",
        "I don't think so.",
        "Wait, actually.",
        "Do it!",
    ] {
        assert!(finished_sentence(text), "{text}");
    }
    assert!(!unfinished("Go ahead and do it"));
}

#[test]
fn words_and_audio_decide_together() {
    use Decision::{Complete, Hold, Noise, Unsure};
    // No worker is installed: these verdicts must not need the text model.
    let env = VoiceEnv::default();
    let detector = Detector::new(&env);
    let abort = AtomicBool::new(false);
    for (text, acoustic, expected) in [
        ("How's it going?", Unsure, Complete),
        ("How's it going?", Hold, Hold),
        ("How's it going?", Noise, Noise),
        ("Can you check the...", Complete, Hold),
        ("open the", Unsure, Hold),
    ] {
        let verdict = detector.confirm(text, acoustic, &abort).unwrap();
        assert_eq!(verdict, expected, "{text} {acoustic:?}");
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
        Decision::Unsure
    );
    assert_eq!(
        detector
            .confirm("line\nbreak", Decision::Complete, &abort)
            .unwrap(),
        Decision::Complete
    );
    assert!(
        detector
            .confirm("another", Decision::Complete, &abort)
            .is_err()
    );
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
        assert!(
            detector
                .confirm("cancel", Decision::Complete, &abort)
                .is_err()
        );
    });
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(detector.worker.lock().unwrap().is_none());
}
