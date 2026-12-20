use super::*;

#[test]
fn pause_signals_all_sources_before_waiting_for_the_first_to_close() {
    let (released, wait) = std::sync::mpsc::channel();
    let (observed, result) = std::sync::mpsc::channel();
    let screen = Recorder::start("test-screen", move |_| {
        let closed = wait.recv_timeout(Duration::from_secs(3)).is_ok();
        observed.send(closed).unwrap();
    })
    .unwrap();
    let (ready, parked) = std::sync::mpsc::channel();
    let microphone = Recorder::start("test-mic", move |stop| {
        ready.send(()).unwrap();
        wait_until(stop, Instant::now() + Duration::from_secs(5));
        assert!(stop.load(Ordering::Acquire));
        let _ = released.send(());
    })
    .unwrap();
    parked.recv().unwrap();
    Recorder::stop_and_join([Some(screen), None, Some(microphone)]);
    assert!(result.try_recv().unwrap());
}

#[test]
fn idle_replay_reuses_only_exact_pixels_and_keeps_each_actual_observation() {
    let start = Instant::now();
    let active = Duration::from_millis(250);
    let idle = Duration::from_secs(1);
    let mut pixels = image::RgbaImage::new(16, 16);
    let mut previous = None;
    for (seconds, app, changed_pixel, expected) in [
        (0, None, false, active),
        (2, None, false, active),
        (3, None, false, idle),
        (4, Some("App"), false, active),
        (7, Some("App"), false, idle),
        (8, Some("App"), true, active),
    ] {
        if changed_pixel {
            pixels[(0, 0)][0] = 255;
        }
        let elapsed = Duration::from_secs(seconds);
        let at = SystemTime::UNIX_EPOCH + elapsed;
        let focus = FocusContext::new(app, None, None);
        let sample = capture(
            previous.as_ref(),
            pixels.clone(),
            focus.clone(),
            at,
            start + elapsed,
        )
        .unwrap();
        assert_eq!(
            sample.interval(start + elapsed, active),
            expected,
            "at {seconds}s"
        );
        assert_eq!(sample.frame.at, at);
        assert_eq!(sample.frame.focus, focus);
        if let Some(old) = previous {
            assert_eq!(
                Arc::ptr_eq(&old.frame.jpeg, &sample.frame.jpeg),
                !changed_pixel
            );
        }
        previous = Some(sample);
    }
}
