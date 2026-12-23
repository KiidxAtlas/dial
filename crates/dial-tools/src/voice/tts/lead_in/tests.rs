use super::*;

#[test]
fn only_a_clip_after_idle_playback_gets_a_bounded_lead_in() {
    let mut clock = IdleClock::default();
    let start = Instant::now();
    let lead_in = Duration::from_millis(250);
    assert_eq!(clock.begin(start, 250), lead_in, "first clip");
    assert_eq!(clock.begin(start, 250), Duration::ZERO, "output is busy");
    clock.end(start);
    let end = start + Duration::from_secs(5);
    assert_eq!(
        clock.begin(end, 250),
        Duration::ZERO,
        "one clip still plays"
    );
    clock.end(end);
    clock.end(end);
    let soon = end + IDLE_AFTER / 2;
    assert_eq!(clock.begin(soon, 250), Duration::ZERO, "back-to-back");
    clock.end(soon);
    let idle = soon + IDLE_AFTER;
    assert_eq!(clock.begin(idle, 250), lead_in, "idle again");
    clock.end(idle);
    let idle = idle + IDLE_AFTER;
    assert_eq!(clock.begin(idle, 0), Duration::ZERO, "disabled");
    clock.end(idle);
    let idle = idle + IDLE_AFTER;
    assert_eq!(clock.begin(idle, 60_000), Duration::from_secs(1), "capped");
}

#[test]
fn silence_matches_the_requested_length_in_each_output_format() {
    let lead_in = Duration::from_millis(250);
    let mut pcm = Vec::new();
    write_silence(&mut pcm, 24_000, lead_in).unwrap();
    assert_eq!(pcm, vec![0; 6_000 * 2]);

    let dir = tempfile::tempdir().unwrap();
    assert_eq!(silent_wav(dir.path(), Duration::ZERO).unwrap(), None);
    let path = silent_wav(dir.path(), lead_in).unwrap().unwrap();
    let wav = std::fs::read(path).unwrap();
    assert_eq!(wav.len(), 44 + 11_025 * 2);
    assert!(wav[44..].iter().all(|byte| *byte == 0));
}
