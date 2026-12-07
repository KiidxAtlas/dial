use super::*;
use std::time::Duration;

#[test]
fn repeated_reads_review_once_with_all_metrics() {
    let mut review = Review::default();
    for n in 0..4 {
        review.call([1; 32], "read", None, true, n == 0);
    }
    let note = review.note(true).unwrap();
    assert_eq!(note["dial_transient"], true);
    let text = note["content"].as_str().unwrap();
    for label in [
        "Reasoning time: unavailable",
        "Actions / reads",
        "Repeats",
        "Wandering",
        "read ×3",
        "Use ask only if",
    ] {
        assert!(text.contains(label), "missing {label}");
    }
    review.delivered();
    for _ in 0..20 {
        review.call([1; 32], "read", None, true, false);
    }
    assert!(review.note(false).is_none());
}

#[test]
fn novel_reads_and_a_reread_after_a_change_are_productive() {
    let mut review = Review::default();
    for n in 0..10 {
        review.call([n; 32], "read", None, true, true);
    }
    assert!(review.note(false).is_none());
    review.call([50; 32], "edit", None, false, true);
    review.call([1; 32], "read", None, true, false);
    assert_eq!(review.repeats, 0);
    assert!(review.note(false).is_none());
}

#[test]
fn visible_spans_exclude_gaps_between_phases_and_round_trip() {
    let start = Instant::now();
    let mut stream = Stream::default();
    stream.reasoning(start, "Checking ");
    stream.reasoning(start + Duration::from_secs(3), "observations.");
    stream.end_span();
    stream.reasoning(start + Duration::from_secs(20), "Later.");
    let mut review = Review::default();
    review.inference(&stream, 21_000);
    let mut state = json!({});
    review.save(&mut state);
    let restored = Review::restore(&state);
    assert_eq!(restored.report()["metrics"][0]["score"], 10);
    assert_eq!(restored.report(), review.report());
}

#[test]
fn configured_thresholds_trigger_only_the_enabled_signal_at_its_limit() {
    for (thresholds, identities, guidance) in [
        ((2, 0, 0), [1, 2, 3], "Record the settled findings"),
        ((0, 2, 0), [1, 1, 1], "Reuse the existing results"),
        ((0, 0, 2), [1, 2, 1], "Stop switching between lookups"),
    ] {
        let (reads, repeats, wandering) = thresholds;
        let mut review = Review {
            thresholds: Thresholds {
                reasoning: 0,
                reads,
                repeats,
                wandering,
            },
            ..Review::default()
        };
        for (i, identity) in identities.into_iter().enumerate() {
            review.call([identity; 32], "read", None, true, false);
            let at_limit = if reads != 0 { 1 } else { 2 };
            assert_eq!(review.note(false).is_some(), i >= at_limit);
        }
        let note = review.note(false).unwrap();
        assert!(note["content"].as_str().unwrap().contains(guidance));
        assert!(!review.reasoning_reached(120_000));
    }
}

#[test]
fn custom_reasoning_threshold_round_trips_and_old_sessions_get_defaults() {
    let mut review = Review::default();
    review.thresholds.reasoning = 45;
    let mut control = json!({});
    review.save(&mut control);
    let restored = Review::restore(&control);
    assert_eq!(restored.report()["thresholds"]["reasoning"], 45);
    assert!(!restored.reasoning_reached(44_999));
    assert!(restored.reasoning_reached(45_000));
    control[KEY].as_object_mut().unwrap().remove("thresholds");
    assert!(Review::restore(&control).reasoning_reached(30_000));
}

#[test]
fn long_reasoning_only_interrupts_after_stalled_work_on_eligible_requests() {
    let base = Review::default();
    let now = Instant::now();
    for (eligible, stalled, reasoning_only, expected) in [
        (true, false, true, false),
        (true, true, false, false),
        (false, true, true, false),
        (true, true, true, true),
    ] {
        let mut ui = crate::agent::NullUi;
        let mut live = Live::new("test", &base, eligible, stalled);
        live.stream.reasoning(now, "Considering the evidence.");
        assert!(!live.tick(now + Duration::from_secs(29), reasoning_only, &mut ui));
        assert_eq!(
            live.tick(now + Duration::from_secs(30), reasoning_only, &mut ui),
            expected
        );
    }
}
