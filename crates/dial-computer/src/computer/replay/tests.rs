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
    let microphone = Recorder::start("test-mic", move |stop| {
        while !stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let _ = released.send(());
    })
    .unwrap();
    Recorder::stop_and_join([Some(screen), None, Some(microphone)]);
    assert!(result.try_recv().unwrap());
}
