use super::super::Captured;
use super::*;
use std::sync::mpsc;

/// Feed 30 ms chunks of a voiced 150 Hz tone at `level` RMS after a second of near silence.
fn readings(config: &SttConfig, level: f32) -> Vec<Reading> {
    let (tx, rx) = mpsc::channel();
    let feeder = std::thread::spawn(move || {
        for chunk in 0..60 {
            let amplitude = if chunk < 30 { 0.0005 } else { level } * 2f32.sqrt();
            let samples = (0..480)
                .map(|i| {
                    let t = (chunk * 480 + i) as f32 / 16_000.0;
                    amplitude * (std::f32::consts::TAU * 150.0 * t).sin()
                })
                .collect();
            if tx.send(Ok(Captured::new(samples))).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    let mut seen = Vec::new();
    // The feed ends by disconnecting, which a real capture reports as a closed microphone.
    let ended = meter(config, &rx, || true, |reading| seen.push(reading));
    assert!(ended.unwrap_err().to_string().contains("closed"));
    feeder.join().unwrap();
    seen
}

fn config(sensitivity: u32) -> SttConfig {
    SttConfig {
        input_sensitivity: sensitivity,
        ..Default::default()
    }
}

#[test]
fn sensitivity_decides_whether_the_same_sound_counts_as_speech() {
    for (sensitivity, level, speech) in [
        (50, 0.015, true),
        (50, 0.004, false),
        (100, 0.004, true),
        (0, 0.015, false),
        (0, 0.06, true),
    ] {
        let seen = readings(&config(sensitivity), level);
        let label = format!("sensitivity {sensitivity}, level {level}: {seen:?}");
        assert_eq!(seen.iter().any(|r| r.speech), speech, "{label}");
        let loudest = seen.iter().map(|r| r.rms).fold(0.0, f32::max);
        assert!((loudest - level).abs() < level * 0.05, "{label}");
        // The marker the user sees agrees with what was detected.
        assert_eq!(loudest > seen[0].threshold, speech, "{label}");
    }
}

#[cfg(unix)]
#[test]
fn a_test_reports_levels_follows_saved_settings_and_releases_the_recorder() {
    let recorder = |script: &str| SttConfig {
        capture: crate::config::voice::CaptureChoice::Command,
        capture_command: vec!["sh".into(), "-c".into(), script.into()],
        ..Default::default()
    };
    let wait = |test: &mut MicTest, saved: &SttConfig, done: &dyn Fn(&Status) -> bool| {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let status = test.read(saved);
            if done(&status) {
                return status;
            }
            assert!(Instant::now() < until, "{status:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    // Every sample is 0x2020: a constant level of about 0.25.
    let mut saved = recorder("while :; do printf '%3200s' ''; sleep 0.05; done");
    let mut test = MicTest::start(saved.clone());
    let level = |status: &Status| status.reading.map_or(0.0, |reading| reading.rms);
    wait(&mut test, &saved, &|s| (level(s) - 0.25).abs() < 0.01);
    // Moving the volume slider shows up without starting the test again.
    saved.input_volume = 50;
    let status = wait(&mut test, &saved, &|s| (level(s) - 0.125).abs() < 0.01);
    assert!(status.running && status.source.is_some());
    // An unread test closes by itself.
    lock(&test.shared).read_at = Instant::now() - UNREAD;
    let until = Instant::now() + Duration::from_secs(10);
    while lock(&test.shared).status.running {
        assert!(
            Instant::now() < until,
            "the unread test kept the microphone"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(test.read(&saved).problem, None);

    let broken = recorder("echo no such device >&2; exit 3");
    let mut test = MicTest::start(broken.clone());
    let status = wait(&mut test, &broken, &|s| !s.running);
    assert!(status.problem.unwrap().contains("no such device"));
}
