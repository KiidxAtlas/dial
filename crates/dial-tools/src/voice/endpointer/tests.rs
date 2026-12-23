use super::*;

const RATE: usize = 16_000;

fn silence(ms: usize) -> Vec<f32> {
    vec![0.0; RATE * ms / 1000]
}

/// Low-level background hiss well under the speech threshold.
fn hiss(ms: usize) -> Vec<f32> {
    (0..RATE * ms / 1000)
        .map(|i| if i % 2 == 0 { 0.002 } else { -0.002 })
        .collect()
}

/// A voiced 220 Hz tone standing in for speech (RMS ≈ 0.21).
fn tone(ms: usize) -> Vec<f32> {
    (0..RATE * ms / 1000)
        .map(|i| 0.3 * (i as f32 * 2.0 * std::f32::consts::PI * 220.0 / RATE as f32).sin())
        .collect()
}

fn segments(events: &[EndpointerEvent]) -> Vec<usize> {
    events
        .iter()
        .map(|e| match e {
            EndpointerEvent::Segment(audio) => audio.len(),
        })
        .collect()
}

fn feed(endpointer: &mut Endpointer, signal: &[f32], chunk: usize) -> Vec<EndpointerEvent> {
    let mut events = Vec::new();
    for part in signal.chunks(chunk) {
        events.extend(endpointer.push(part));
    }
    events
}

#[test]
fn silence_and_hiss_produce_nothing() {
    let mut e = Endpointer::new(EndpointerConfig::default());
    let mut signal = silence(1000);
    signal.extend(hiss(2000));
    let mut events = feed(&mut e, &signal, 512);
    events.extend(e.flush());
    assert!(events.is_empty(), "{events:?}");
}

#[test]
fn one_utterance_between_pauses_is_one_segment_with_pre_roll_and_short_tail() {
    let mut e = Endpointer::new(EndpointerConfig::default());
    let mut signal = hiss(600);
    signal.extend(tone(900));
    signal.extend(hiss(1200));
    let events = feed(&mut e, &signal, 480);
    let lengths = segments(&events);
    assert_eq!(lengths.len(), 1, "{lengths:?}");
    let ms = lengths[0] * 1000 / RATE;
    // 900 ms speech + up to 240 ms pre-roll + ≤120 ms tail.
    assert!((900..=1290).contains(&ms), "segment of {ms} ms");
    assert!(!e.in_speech());
    assert!(e.flush().is_empty());
}

#[test]
fn segment_counts_follow_pause_length_speech_length_and_room_noise() {
    for (label, parts, chunk, expected) in [
        (
            "two utterances split at the pause",
            vec![
                silence(300),
                tone(500),
                silence(800),
                tone(700),
                silence(800),
            ],
            1000,
            2,
        ),
        (
            "a short pause does not split",
            vec![tone(400), silence(300), tone(400), silence(800)],
            320,
            1,
        ),
        (
            "a click shorter than the minimum speech is dropped",
            vec![silence(500), tone(60), silence(1000)],
            160,
            0,
        ),
        (
            "speech in a loud room is one segment",
            vec![room(0.03, 800), tone(900), room(0.03, 1200)],
            480,
            1,
        ),
    ] {
        let mut e = Endpointer::new(EndpointerConfig::default());
        let events = feed(&mut e, &parts.concat(), chunk);
        assert_eq!(segments(&events).len(), expected, "{label}");
    }
}

#[test]
fn long_speech_commits_at_the_segment_cap() {
    let mut e = Endpointer::new(EndpointerConfig::default());
    let events = feed(&mut e, &tone(13_000), 1600);
    let lengths = segments(&events);
    assert_eq!(lengths.len(), 1);
    assert!(lengths[0] * 1000 / RATE >= 11_900);
    let tail = segments(&e.flush());
    assert_eq!(tail.len(), 1, "remaining speech is committed by flush");
}

#[test]
fn flush_commits_pending_speech_and_resets() {
    let mut e = Endpointer::new(EndpointerConfig::default());
    let mut signal = silence(200);
    signal.extend(tone(500));
    assert!(segments(&feed(&mut e, &signal, 333)).is_empty());
    assert_eq!(segments(&e.flush()).len(), 1);
    assert!(!e.in_speech());
    assert!(e.flush().is_empty());
}

#[test]
fn chunking_does_not_change_results() {
    let mut signal = hiss(400);
    signal.extend(tone(700));
    signal.extend(hiss(900));
    signal.extend(tone(300));
    signal.extend(hiss(900));
    let mut a = Endpointer::new(EndpointerConfig::default());
    let mut b = Endpointer::new(EndpointerConfig::default());
    let whole = segments(&feed(&mut a, &signal, signal.len()));
    let odd = segments(&feed(&mut b, &signal, 77));
    assert_eq!(whole, odd);
    assert_eq!(whole.len(), 2);
}

#[test]
fn noise_floor_adapts_to_a_louder_room() {
    // Constant background at RMS 0.012 sits above the absolute floor; after adaptation it
    // must not read as speech, while a much louder tone still does.
    let room: Vec<f32> = (0..RATE * 3)
        .map(|i| if i % 2 == 0 { 0.012 } else { -0.012 })
        .collect();
    let mut e = Endpointer::new(EndpointerConfig::default());
    let early = segments(&feed(&mut e, &room, 480));
    // The very first frames may trip before the floor adapts; afterwards the room is silence.
    let mut later = room.clone();
    later.extend(tone(600));
    later.extend(room.iter().take(RATE));
    let after = segments(&feed(&mut e, &later, 480));
    assert!(early.len() <= 1, "{early:?}");
    assert_eq!(after.len(), 1, "{after:?}");
}

/// Steady background at `level` RMS.
fn room(level: f32, ms: usize) -> Vec<f32> {
    (0..RATE * ms / 1000)
        .map(|i| if i % 2 == 0 { level } else { -level })
        .collect()
}

#[test]
fn a_room_louder_than_the_starting_threshold_is_measured_not_heard_as_speech() {
    // 0.03 RMS is above `min_threshold * energy_ratio` (0.02): before calibration every frame
    // read as speech and the floor never adapted, so noise ran to the segment cap.
    let mut e = Endpointer::new(EndpointerConfig::default());
    let mut events = feed(&mut e, &room(0.03, 15_000), 480);
    events.extend(e.flush());
    assert!(events.is_empty(), "{:?}", segments(&events));
}

#[test]
fn noise_flickering_over_the_threshold_is_not_committed() {
    // 30 ms bursts every 150 ms (each touches two 30 ms frames, so ~180 ms voiced in all): the
    // segment spans well over `min_speech_ms`, but too little of it is voiced.
    let mut e = Endpointer::new(EndpointerConfig::default());
    let mut signal = silence(400);
    for _ in 0..3 {
        signal.extend(tone(30));
        signal.extend(silence(120));
    }
    signal.extend(silence(1000));
    let mut events = feed(&mut e, &signal, 480);
    events.extend(e.flush());
    assert!(events.is_empty(), "{:?}", segments(&events));
}

/// Seeded broadband noise with a fixed amplitude, independent of how capture is chunked.
fn broadband(ms: usize) -> Vec<f32> {
    let mut state = 0x2545_f491_u32;
    (0..RATE * ms / 1000)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (f32::from((state >> 16) as u16) / 32768.0 - 1.0) * 0.09
        })
        .collect()
}

#[test]
fn broadband_noise_rising_after_calibration_is_not_dictation() {
    let mut e = Endpointer::new(EndpointerConfig::default());
    assert!(e.push(&silence(300)).is_empty());
    assert!(feed(&mut e, &broadband(13_000), 733).is_empty());
    assert!(!e.in_speech());
    assert!(e.flush().is_empty());
}

#[test]
fn speech_over_broadband_noise_is_kept_and_ends_in_the_same_noise() {
    let background = broadband(1_800);
    let speech: Vec<_> = tone(600)
        .into_iter()
        .zip(&background[600 * 16..])
        .map(|(voice, noise)| voice * 0.32 + noise)
        .collect();
    for mut e in [
        Endpointer::new(EndpointerConfig::default()),
        Endpointer::live(EndpointerConfig::default()),
    ] {
        assert!(feed(&mut e, &background[..600 * 16], 733).is_empty());
        assert!(!e.in_speech());
        assert!(feed(&mut e, &speech, 733).is_empty());
        let events = feed(&mut e, &background[1_200 * 16..], 733);
        let [EndpointerEvent::Segment(audio)] = events.as_slice() else {
            panic!("expected one utterance to end while room noise continues");
        };
        assert!(audio.windows(speech.len()).any(|window| window == speech));
        assert!(!e.in_speech());
        assert!(e.flush().is_empty());
    }
}

#[test]
fn steady_low_frequency_room_noise_is_still_calibrated() {
    let background: Vec<_> = tone(1_800).into_iter().map(|sample| sample * 0.2).collect();
    let mut e = Endpointer::new(EndpointerConfig::default());
    assert!(feed(&mut e, &background, 733).is_empty());
    assert!(!e.in_speech());
    assert!(e.flush().is_empty());
}

#[test]
fn startup_dropout_cannot_turn_steady_room_noise_into_speech() {
    let mut e = Endpointer::live(EndpointerConfig::default());
    let mut room = silence(30);
    room.extend(tone(1200).into_iter().map(|s| s * 0.08));
    assert!(feed(&mut e, &room, 733).is_empty());
    assert!(!e.in_speech());
    e.push(&tone(300));
    assert!(e.confirmed_speech());
}

#[test]
fn short_neural_reply_counts_soft_lead_in_but_not_unrelated_pre_roll() {
    let lead: Vec<_> = tone(90).into_iter().map(|s| s * 0.01).collect();
    for (prefix, accepted) in [
        (lead.clone(), true),
        (silence(90), false),
        (hiss(90), false),
    ] {
        let mut e = Endpointer::live(EndpointerConfig::default());
        e.push(&silence(300));
        e.push(&prefix);
        assert!(!e.in_speech());
        // Supply the gate verdict directly; no model or speech fixture needed.
        e.begin_segment(&tone(30), true);
        e.push(&tone(90));
        assert_eq!(e.confirmed_speech(), accepted);
        let events = e.flush();
        assert_eq!(events.len(), usize::from(accepted));
        if let Some(EndpointerEvent::Segment(audio)) = events.first() {
            assert!(audio.windows(lead.len()).any(|w| w == lead));
        }
    }
}

#[test]
fn pause_check_learns_hesitations_within_a_turn_only() {
    let mut e = Endpointer::live(EndpointerConfig::default());
    e.style = PauseStyle::Natural;
    e.defer_endpoint();
    e.push(&tone(600));
    assert_eq!(e.check_after_ms(540, 600), 540);
    for (pause, expected) in [(180, 540), (510, 690), (3000, 1200)] {
        e.push(&silence(pause));
        e.push(&tone(300));
        assert_eq!(e.check_after_ms(540, 1800), expected);
        assert_eq!(e.check_after_ms(1500, 1800), 1500);
    }
    assert_eq!(e.finish_at_limit().len(), 1);
    e.push(&tone(600));
    assert_eq!(e.check_after_ms(540, 600), 540);
    assert_eq!(e.check_after_ms(540, 4200), 900);
}

#[test]
fn live_styles_adjust_sentence_breaks_and_hesitations_but_keep_the_user_minimum() {
    for (style, short, long, resumed) in [
        (" FAST ", 540, 600, 690),
        ("natural", 540, 900, 780),
        ("unknown", 540, 900, 780),
        ("patient", 900, 1350, 960),
    ] {
        let mut e = Endpointer::live(EndpointerConfig::default());
        e.style = PauseStyle::parse(style);
        e.defer_endpoint();
        e.push(&tone(600));
        assert_eq!(e.check_after_ms(540, 600), short, "{style}");
        assert_eq!(e.check_after_ms(540, 4000), long, "{style}");
        e.push(&silence(600));
        e.push(&tone(300));
        assert_eq!(e.check_after_ms(540, 1500), resumed, "{style}");
        assert_eq!(e.check_after_ms(2000, 4000), 2000, "{style}");
    }
}

#[test]
fn partial_frame_defers_a_result_for_soft_speech_not_hiss() {
    let soft: Vec<_> = tone(15).into_iter().map(|s| s * 0.01).collect();
    for (partial, pending) in [(soft, true), (room(0.02, 15), false), (silence(15), false)] {
        let mut e = Endpointer::live(EndpointerConfig::default());
        e.defer_endpoint();
        e.push(&tone(600));
        e.push(&silence(1800));
        e.push(&partial);
        assert_eq!(e.pending_voice(), pending);
    }
}

#[test]
fn threshold_scale_moves_every_speech_limit_and_one_changes_nothing() {
    let default = EndpointerConfig::default();
    let limits = |cfg: &EndpointerConfig| {
        [
            cfg.min_threshold,
            cfg.energy_ratio - 1.0,
            cfg.quiet_speech(),
            cfg.soft_continuation(),
        ]
    };
    let same = EndpointerConfig::default().scaled(1.0);
    assert_eq!(limits(&same), limits(&default));
    let strict = EndpointerConfig::default().scaled(4.0);
    for (scaled, usual) in limits(&strict).into_iter().zip(limits(&default)) {
        assert!((scaled - usual * 4.0).abs() < 1e-6, "{scaled} vs {usual}");
    }
}
