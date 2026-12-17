use super::*;
use std::time::Duration;

#[test]
fn streamed_excerpt_tracks_the_longest_span_across_small_deltas() {
    let now = Instant::now();
    let mut stream = Stream::default();
    for i in 0..10_000 {
        stream.reasoning(now + Duration::from_millis(i), "abc ");
    }
    stream.end_span();
    stream.reasoning(now, "short");
    assert_eq!(stream.longest_excerpt(), "abc ".repeat(30));
    stream.reasoning(now + Duration::from_secs(11), " becomes longest");
    assert_eq!(stream.longest_excerpt(), "short becomes longest");
    stream.reasoning(now + Duration::from_secs(11), " again");
    assert_eq!(stream.longest_excerpt(), "short becomes longest again");
}

#[test]
fn repeated_reads_review_once_with_all_metrics() {
    let mut review = Review::default();
    for n in 0..4 {
        review.call([1; 32], "read", None, true, n == 0);
    }
    let note = review.note(true).unwrap();
    assert_eq!(note["dial_transient"], true);
    let text = note["content"].as_str().unwrap();
    assert_eq!(text.matches("Repeats:").count(), 1);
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
        let mut live = Live::new("test", &base, eligible, stalled, true);
        live.reasoning(now, "Considering the evidence.");
        assert!(
            live.tick(now + Duration::from_secs(29), reasoning_only, &mut ui)
                .is_none()
        );
        assert_eq!(
            matches!(
                live.tick(now + Duration::from_secs(30), reasoning_only, &mut ui),
                Some(ReasoningNudge::Threshold)
            ),
            expected
        );
    }
}

#[test]
fn review_retry_deadline_respects_progress_and_the_chat_threshold() {
    for (threshold, may_interrupt, expected) in [
        (30, true, Some(15)),
        (5, true, Some(5)),
        (0, true, None),
        (30, false, None),
    ] {
        let mut base = Review::default();
        base.thresholds.reasoning = threshold;
        let mut live = Live::new("test", &base, false, false, true);
        live.watch_review_retry();
        let start = Instant::now();
        let mut ui = crate::agent::NullUi;
        assert!(
            live.tick(start + Duration::from_secs(60), may_interrupt, &mut ui)
                .is_none()
        );
        live.reasoning(start, "Considering a candidate.");
        if let Some(secs) = expected {
            assert!(
                live.tick(
                    start + Duration::from_millis(secs * 1000 - 1),
                    may_interrupt,
                    &mut ui
                )
                .is_none()
            );
            assert!(matches!(
                live.tick(start + Duration::from_secs(secs), may_interrupt, &mut ui),
                Some(ReasoningNudge::ReviewRetry)
            ));
        } else {
            assert!(
                live.tick(start + Duration::from_secs(60), may_interrupt, &mut ui)
                    .is_none()
            );
        }
    }
}

const PHRASE: &str = "The date must not immediately touch any letters or digits";

#[test]
fn session_review_nudges_sustained_repetition_without_a_stalled_tool_round() {
    let base = Review::default();
    let now = Instant::now();
    let mut ui = crate::agent::NullUi;
    let mut live = Live::new("test", &base, true, false, true);
    for prefix in ["First", "Then", "Thus"] {
        live.reasoning(now, &format!("{prefix}: {PHRASE}. "));
    }
    assert!(
        live.tick(now + Duration::from_secs(30), true, &mut ui)
            .is_none()
    );
    live.reasoning(now, "Compare: the DATE must not imme");
    live.reasoning(now, "diately touch any letters or digits! ");
    assert!(
        live.tick(now + Duration::from_secs(29), true, &mut ui)
            .is_none()
    );
    assert!(
        live.tick(now + Duration::from_secs(30), false, &mut ui)
            .is_none()
    );
    assert!(matches!(
        live.tick(now + Duration::from_secs(30), true, &mut ui),
        Some(ReasoningNudge::Repetition)
    ));
    live.restart(&mut ui);
    live.reasoning(now, "Try the candidate.");
    assert!(
        live.tick(now + Duration::from_secs(30), true, &mut ui)
            .is_none()
    );
}

#[test]
fn repetition_respects_eligibility_settings_and_span_boundaries() {
    let now = Instant::now();
    let mut ui = crate::agent::NullUi;
    let text = format!("{PHRASE}. ").repeat(4);
    for (eligible, tools, seconds, repeats) in [
        (false, true, 30, 3),
        (true, false, 30, 3),
        (true, true, 0, 3),
        (true, true, 30, 0),
        (true, true, 30, 5),
    ] {
        let mut base = Review::default();
        base.thresholds.reasoning = seconds;
        base.thresholds.repeats = repeats;
        let mut live = Live::new("test", &base, eligible, false, tools);
        live.reasoning(now, &text);
        assert!(
            live.tick(now + Duration::from_secs(60), true, &mut ui)
                .is_none()
        );
    }
    let base = Review::default();
    let mut live = Live::new("test", &base, true, false, true);
    live.reasoning(now, &text);
    live.end_span(&mut ui);
    live.reasoning(now, PHRASE);
    assert!(
        live.tick(now + Duration::from_secs(30), true, &mut ui)
            .is_none()
    );
}

#[test]
fn dense_short_loops_get_an_earlier_review_only_while_streaming() {
    let now = Instant::now();
    let later = now + Duration::from_secs(30);
    let mut ui = crate::agent::NullUi;
    let base = Review::default();
    for (gap, streaming, expected) in [(0, true, true), (10, true, false), (0, false, false)] {
        let mut live = Live::new("test", &base, true, false, true);
        for i in 0..8 {
            let time = if streaming && i == 7 { later } else { now };
            let mut text =
                format!("{i} compare the same candidate against the known evidence {i} ");
            for j in 0..if i == 7 { 0 } else { gap } {
                text.push_str(&format!("{i}x{j} "));
            }
            live.reasoning(time, &text);
        }
        assert!(live.tick(later, false, &mut ui).is_none());
        assert_eq!(
            matches!(
                live.tick(later, true, &mut ui),
                Some(ReasoningNudge::Repetition)
            ),
            expected,
            "gap={gap}, streaming={streaming}"
        );
    }
}

#[test]
fn shorter_recurring_phrases_need_a_longer_reasoning_only_span() {
    let base = Review::default();
    let now = Instant::now();
    let mut ui = crate::agent::NullUi;
    let mut live = Live::new("test", &base, true, false, true);
    live.reasoning(now, "Compare the available candidates.");
    for (before, after) in [("first", "alpha"), ("then", "beta"), ("again", "gamma")] {
        live.reasoning(
            now,
            &format!(" {before} compare the same candidate against the known evidence {after}."),
        );
    }
    assert!(
        live.tick(now + Duration::from_secs(60), true, &mut ui)
            .is_none()
    );
    live.reasoning(now, " finally compare the same candidate against the KN");
    live.reasoning(now, "OWN evidence delta. ");
    assert!(
        live.tick(now + Duration::from_secs(59), true, &mut ui)
            .is_none()
    );
    assert!(
        live.tick(now + Duration::from_secs(60), false, &mut ui)
            .is_none()
    );
    assert!(matches!(
        live.tick(now + Duration::from_secs(60), true, &mut ui),
        Some(ReasoningNudge::Repetition)
    ));
    live.end_span(&mut ui);
    live.reasoning(
        now,
        "The next possible explanation adds different evidence.",
    );
    assert!(
        live.tick(now + Duration::from_secs(120), true, &mut ui)
            .is_none()
    );
}

#[test]
fn sustained_reasoning_requires_both_stream_progress_and_volume() {
    let base = Review::default();
    let now = Instant::now();
    let mut ui = crate::agent::NullUi;
    let mut live = Live::new("test", &base, true, false, true);
    let later = now + Duration::from_secs(60);
    live.reasoning(now, &"界".repeat(49_999));
    assert!(live.tick(later, true, &mut ui).is_none());
    live.reasoning(later, "x");
    assert!(live.tick(later, false, &mut ui).is_none());
    assert!(matches!(
        live.tick(later, true, &mut ui),
        Some(ReasoningNudge::Sustained)
    ));
    live.end_span(&mut ui);
    live.reasoning(later, "new evidence");
    assert!(
        live.tick(later + Duration::from_secs(60), true, &mut ui)
            .is_none()
    );
}

#[test]
fn sustained_reasoning_respects_request_and_time_gates() {
    let now = Instant::now();
    for (eligible, tools, threshold, elapsed) in [
        (false, true, 30, 60),
        (true, false, 30, 60),
        (true, true, 0, 60),
        (true, true, 30, 59),
        (true, true, 45, 89),
    ] {
        let mut base = Review::default();
        base.thresholds.reasoning = threshold;
        let mut live = Live::new("test", &base, eligible, false, tools);
        live.reasoning(now, "first");
        live.reasoning(now + Duration::from_secs(elapsed), &"界".repeat(50_000));
        assert!(
            live.tick(
                now + Duration::from_secs(300),
                true,
                &mut crate::agent::NullUi
            )
            .is_none()
        );
    }
}

#[test]
fn elapsed_time_alone_does_not_trigger_for_novel_reasoning() {
    let base = Review::default();
    let now = Instant::now();
    let mut ui = crate::agent::NullUi;
    let mut live = Live::new("test", &base, true, false, true);
    for i in 0..4096 {
        live.reasoning(now, &format!("observation{i} "));
    }
    assert!(
        live.tick(now + Duration::from_secs(300), true, &mut ui)
            .is_none()
    );
}

#[test]
fn repetition_ignores_short_overlapping_echoes_and_expires_old_hits() {
    let mut phrases = Phrases::default();
    phrases.push(&"word ".repeat(39), 3);
    assert!(!phrases.repeated());
    phrases.push("word ", 3);
    assert!(phrases.repeated());
    for i in 0..4096 {
        phrases.push(&format!("different{i} "), 3);
    }
    assert!(!phrases.repeated());
}

#[test]
fn advisor_trace_is_opt_in_and_never_returns_a_truncated_attempt() {
    let base = Review::default();
    let now = Instant::now();
    let mut ui = crate::agent::NullUi;
    let mut live = Live::new("test", &base, true, false, true);
    live.reasoning(now, "not captured");
    assert_eq!(live.advisor_trace(), None);

    live.capture_advisor_trace();
    let full = "é".repeat(ADVISOR_TRACE_MAX_BYTES / 2);
    live.reasoning(now, &full);
    assert_eq!(live.advisor_trace(), Some(full.as_str()));
    live.reasoning(now, "!");
    live.reasoning(now, "not a replacement tail");
    assert_eq!(live.advisor_trace(), None);

    live.restart(&mut ui);
    live.reasoning(now, "new attempt");
    live.end_span(&mut ui);
    assert_eq!(live.advisor_trace(), Some("new attempt"));
}
