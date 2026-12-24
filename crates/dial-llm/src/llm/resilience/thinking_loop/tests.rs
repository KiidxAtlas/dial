use super::*;

fn feed(text: &str) -> Option<String> {
    let mut guard = ThinkingLoopGuard::new(true);
    let chars: Vec<char> = text.chars().collect();
    chars
        .chunks(17)
        .find_map(|chunk| guard.push(&chunk.iter().collect::<String>()))
        .or_else(|| guard.flush())
}

/// Deterministic pseudo-random lowercase words, so no cycle or shared vocabulary exists.
fn random_words(seed: u32, count: usize) -> Vec<String> {
    let mut state = seed;
    (0..count)
        .map(|_| {
            (0..7)
                .map(|_| {
                    state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    char::from(b'a' + ((state >> 16) % 26) as u8)
                })
                .collect()
        })
        .collect()
}

#[test]
fn verbatim_back_to_back_repetition_trips() {
    assert!(feed(&"🌊 ".repeat(120)).is_some());
    assert!(feed(&"I will now check the file again. ".repeat(8)).is_some());
}

#[test]
fn formatting_runs_and_brief_repeats_are_not_loops() {
    for text in [
        "-".repeat(500),
        " ".repeat(500),
        "| --- ".repeat(100),
        "00 ".repeat(200),
        "🌊 ".repeat(26),
        format!("intro\n{}\n", "=".repeat(400)),
    ] {
        assert_eq!(feed(&text), None, "{text:?}");
    }
}

#[test]
fn long_cycles_need_three_repeats_and_1024_characters() {
    // A pseudo-random unit, so no shorter cycle exists inside it.
    let mut state: u32 = 12345;
    let unit: String = (0..300)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            char::from(b'a' + ((state >> 16) % 26) as u8)
        })
        .collect::<String>()
        + ".";
    assert_eq!(
        feed(&unit.repeat(3)),
        None,
        "903 repeated characters is below the long-cycle floor"
    );
    assert!(feed(&unit.repeat(4)).is_some());
}

#[test]
fn bounded_tail_handles_large_stream() {
    let mut guard = ThinkingLoopGuard::new(true);
    assert!(guard.push(&"x".repeat(20_000)).is_some());
    assert!(guard.tail.len() <= 2 * EXACT_TAIL_WINDOW);
}

#[test]
fn distinct_paragraphs_do_not_trip() {
    let mut guard = ThinkingLoopGuard::new(true);
    for (index, words) in random_words(7, 40).chunks(6).enumerate() {
        let paragraph = format!(
            "Step {index}: {}. Next I weigh the {} option carefully.\n\n",
            words.join(" "),
            words[0]
        );
        assert_eq!(guard.push(&paragraph), None, "paragraph {index}");
    }
    assert_eq!(guard.flush(), None);
}

#[test]
fn near_duplicate_paragraphs_trip_on_cluster() {
    let mut guard = ThinkingLoopGuard::new(true);
    let mut hit = None;
    for index in 0..10 {
        let paragraph = format!(
            "We should inspect the parser module next and then compare the output with fixture number {index} before deciding anything else.\n\n"
        );
        hit = hit.or_else(|| guard.push(&paragraph));
    }
    let reason = hit.expect("near-duplicate paragraphs must trip");
    assert!(reason.contains("near-identical segments"), "{reason}");
}

#[test]
fn recycled_vocabulary_without_new_anchors_trips_progress_stall() {
    let vocabulary = random_words(99, 12);
    let mut guard = ThinkingLoopGuard::new(true);
    let mut hit = None;
    for round in 0..12 {
        let mut words = vocabulary.clone();
        words.rotate_left((round * 5) % 12);
        words.reverse();
        hit = hit.or_else(|| guard.push(&format!("{}.\n\n", words.join(" "))));
    }
    assert!(
        hit.is_some(),
        "recycled wording with no new anchors must trip"
    );
}

#[test]
fn flush_catches_a_trailing_duplicate_paragraph() {
    let mut guard = ThinkingLoopGuard::new(true);
    let paragraph = |index: usize| {
        format!(
            "We should inspect the parser module next and then compare the output with fixture number {index} before deciding anything else."
        )
    };
    for index in 0..7 {
        assert_eq!(guard.push(&format!("{}\n\n", paragraph(index))), None);
    }
    assert!(guard.push(&paragraph(7)).is_none());
    assert!(guard.flush().is_some());
}

#[test]
fn code_titles_and_headings_do_not_count_as_prose() {
    let mut guard = ThinkingLoopGuard::new(true);
    for index in 0..12 {
        assert_eq!(
            guard.push(&format!(
                "## Plan {index}\n\n**Maintaining Momentum {index}**\n\n    let x{index} = y;\n\n"
            )),
            None
        );
    }
}

#[test]
fn gemini_header_run_trips_at_thirty_six() {
    let mut thirty_five = GeminiHeaderRunDetector::default();
    let text: String = (0..35).map(|i| format!("## Plan step {i}\n")).collect();
    assert_eq!(thirty_five.push(&text), None);

    let mut thirty_six = GeminiHeaderRunDetector::default();
    let text: String = (0..36).map(|i| format!("## Plan step {i}\n")).collect();
    assert_eq!(
        thirty_six.push(&text),
        Some(GEMINI_HEADER_RUNAWAY_THRESHOLD)
    );
    assert_eq!(thirty_six.push("## again\n"), None, "latches after firing");
}

#[test]
fn policy_scopes_semantic_and_header_detectors_by_model_family() {
    let gemini = policy_with("google/gemini-2.5-pro", false).unwrap();
    assert!(gemini.semantic && gemini.header);
    let deepseek = policy_with("deepseek-reasoner", false).unwrap();
    assert!(deepseek.semantic && !deepseek.header);
    let other = policy_with("anthropic/claude-sonnet", false).unwrap();
    assert!(!other.semantic && !other.header);
    assert_eq!(
        policy_with("gemini-2.5-pro", true),
        None,
        "kill switch disables every detector"
    );
}

fn feed_any_model(text: &str) -> Option<String> {
    let mut guard = ThinkingLoopGuard::new(false);
    let chars: Vec<char> = text.chars().collect();
    chars
        .chunks(17)
        .find_map(|chunk| guard.push(&chunk.iter().collect::<String>()))
        .or_else(|| guard.flush())
}

/// Recorded from Gemma 4 looking for a bug that was not there. It re-quoted one function and one class
/// for minutes until the request timed out, never repeating a block back to back.
#[test]
fn recorded_circling_trips_for_every_model() {
    let capture = include_str!("circling_capture.txt");
    let reason = feed_any_model(capture).expect("the recorded loop must trip");
    assert!(reason.contains("went in circles"), "{reason}");
    let start: String = capture.chars().take(3_000).collect();
    assert_eq!(feed_any_model(&start), None, "early analysis is not a loop");
}

#[test]
fn restated_plans_trip_without_any_code() {
    let text: String = (0..6)
        .map(|round| {
            format!(
                "Thought {round} about something new here.\n\
                 1. Read the current turn loop\n2. Design the queue changes\n\
                 Let me look at the turn loop first.\n"
            )
        })
        .collect();
    assert!(feed_any_model(&text).is_some());
}

#[test]
fn structured_answers_with_repeated_boilerplate_do_not_circle() {
    let repeat = |unit: fn(usize) -> String| (0..12).map(unit).collect::<String>();
    let cases = [
        (
            "manifests in separate code blocks",
            repeat(|i| {
                format!(
                    "File number {i} follows.\n```yaml\napiVersion: apps/v1\nkind: Deployment\n\
                     name: service-{i}\nimagePullPolicy: Always\nrestartPolicy: Always\n```\n"
                )
            }),
        ),
        (
            "boilerplate inside one code block",
            format!(
                "```python\n{}```\n",
                repeat(|i| format!(
                    "def test_case_{i}():\n    client = make_test_client()\n    \
                     reply = client.get(url_{i})\n    assert reply.status_code == 200\n"
                ))
            ),
        ),
        (
            "review findings with labels",
            repeat(|i| {
                format!(
                    "### Finding {i}\n**Priority: High for this release**\nSeverity: critical\n\
                     Status: unresolved\n- Owner is the platform team\n\
                     | Current value | Proposed value |\nProblem {i} breaks case {i}.\n"
                )
            }),
        ),
        (
            "one refrain",
            repeat(|i| format!("Step {i} changes module {i}.\nThen run the test suite again.\n")),
        ),
    ];
    for (name, text) in cases {
        assert_eq!(feed_any_model(&text), None, "{name}");
    }
}

#[test]
fn circling_memory_stays_bounded() {
    let mut detector = CirclingDetector::default();
    for index in 0..5_000 {
        let line = format!("unique statement number {index} about the parser\n");
        assert_eq!(detector.push(&line), None);
    }
    assert_eq!(detector.push(&"x".repeat(100_000)), None);
    assert_eq!(detector.statements.order.len(), CIRCLE_WINDOW);
    assert_eq!(detector.statements.counts.len(), CIRCLE_WINDOW);
    assert_eq!(detector.pending.len(), CIRCLE_LINE_CAP);
    detector.push("\n```\n");
    for index in 0..5_000 {
        assert_eq!(
            detector.push(&format!("let value_{index} = {index};\n")),
            None
        );
    }
    assert!(
        detector
            .block
            .is_some_and(|b| b.len() <= CIRCLE_BLOCK_CAP + CIRCLE_LINE_CAP + 1)
    );
}

#[test]
fn a_code_block_trips_on_its_third_quote_only() {
    let quote = |round: usize, body: &str| format!("Look {round} again.\n```rust\n{body}\n```\n");
    let code = "12:fn advance(body: &Body) {\n13:    body.step_forward_once();\n14:}";
    let quoted = |times| (0..times).map(|i| quote(i, code)).collect::<String>();
    assert_eq!(feed_any_model(&quoted(2)), None);
    assert!(feed_any_model(&quoted(3)).is_some());
    let command: String = (0..12)
        .map(|i| quote(i, "cargo test --workspace --locked --all-targets"))
        .collect();
    assert_eq!(
        feed_any_model(&command),
        None,
        "a repeated command is not a loop"
    );
}

#[test]
fn hesitation_pivots_trip_reasoning_guard_when_spaced_and_ignore_clusters() {
    let filler = |seed: u32| format!("{} ", random_words(seed, 25).join(" "));
    let pivots = [
        "Wait, ",
        "Actually, wait ",
        "Hold on, ",
        "On second thought, ",
        "Let me double-check ",
        "Let me re-read ",
        "Let me think again ",
        "Let me check again ",
        "Let me reconsider ",
        "Wait a second, ",
    ];

    // Spaced pivots within the rolling window trip with LoopKind::Hesitation.
    let spaced: String = pivots
        .iter()
        .enumerate()
        .map(|(i, p)| format!("{p}step {i} {}\n", filler(100 + i as u32)))
        .collect();
    let mut guard = ThinkingLoopGuard::new(false).with_hesitation();
    let chars: Vec<char> = spaced.chars().collect();
    let hit = chars
        .chunks(13)
        .find_map(|chunk| guard.push(&chunk.iter().collect::<String>()))
        .or_else(|| guard.flush())
        .expect("ten spaced hesitation pivots within the window must trip");
    assert!(hit.contains("hesitated in circles"), "{hit}");
    let evidence = guard.take_evidence().expect("evidence must be recorded");
    assert_eq!(evidence.kind, LoopKind::Hesitation);
    assert!(
        evidence.repeated.contains("wait"),
        "{:?}",
        evidence.repeated
    );

    // Without `.with_hesitation()` (visible text stream), hesitation pivots do not trip.
    assert_eq!(feed_any_model(&spaced), None);

    // Custom limit trips at the configured count, and 0 disables the detector.
    let mut custom = ThinkingLoopGuard::new(false).with_hesitation_limit(3);
    let mut hit = None;
    for i in 0..3u32 {
        let chunk = format!("Wait, step {i} {}\n", filler(600 + i));
        hit = hit.or_else(|| custom.push(&chunk));
    }
    assert!(hit.or_else(|| custom.flush()).is_some());

    let mut disabled = ThinkingLoopGuard::new(false).with_hesitation_limit(0);
    assert_eq!(disabled.push(&spaced), None);
    assert_eq!(disabled.flush(), None);

    // Clustered pivots closer than HESITATION_PIVOT_SPACING_CHARS count as one.
    let clustered = "Wait, actually, wait, hold on, on second thought, let me double-check, let me re-read, let me think again, let me check again, let me reconsider! ";
    let mut guard = ThinkingLoopGuard::new(false).with_hesitation();
    assert_eq!(guard.push(clustered), None);
    assert_eq!(guard.flush(), None);
}

#[test]
fn hesitation_detector_ignores_normal_prose_and_sparse_long_reasoning() {
    // Normal design prose with "actually", "hmm", "wait for", and "let me draft" must never trip.
    let mut guard = ThinkingLoopGuard::new(false).with_hesitation();
    for i in 0..16u32 {
        let paragraph = format!(
            "Actually, let me design step {i} so it's actually fun. Hmm, we wait for the clock pulse and let me write the handler. {}\n\n",
            random_words(400 + i, 30).join(" ")
        );
        assert_eq!(guard.push(&paragraph), None);
    }
    assert_eq!(guard.flush(), None);

    // Sparse genuine pivots spread across a long reasoning span expire out of the rolling window.
    let mut guard = ThinkingLoopGuard::new(false).with_hesitation();
    for i in 0..14u32 {
        let paragraph = format!(
            "Wait, step {i} needs a port graph. {}\n\n",
            random_words(500 + i, 120).join(" ")
        );
        assert_eq!(guard.push(&paragraph), None);
    }
    assert_eq!(guard.flush(), None);
}

#[test]
fn hesitation_detector_respects_word_boundaries_across_chunks() {
    let mut guard = ThinkingLoopGuard::new(false).with_hesitation();
    for i in 0..12u32 {
        let filler = format!("{} ", random_words(200 + i, 25).join(" "));
        // Split "waiting" across chunks as "wa" + "it" + "ing": must never match "wait".
        assert_eq!(guard.push("wa"), None);
        assert_eq!(guard.push("it"), None);
        assert_eq!(guard.push("ing "), None);
        assert_eq!(guard.push(&filler), None);
    }
    assert_eq!(guard.flush(), None);

    // Split "wait," across chunks as "wa" + "it" + ", ": must match all 10 times.
    let mut guard = ThinkingLoopGuard::new(false).with_hesitation();
    let mut hit = None;
    for i in 0..10u32 {
        let filler = format!("{} ", random_words(300 + i, 25).join(" "));
        hit = hit.or_else(|| guard.push("wa"));
        hit = hit.or_else(|| guard.push("it"));
        hit = hit.or_else(|| guard.push(", "));
        hit = hit.or_else(|| guard.push(&filler));
    }
    assert!(hit.or_else(|| guard.flush()).is_some());
}
