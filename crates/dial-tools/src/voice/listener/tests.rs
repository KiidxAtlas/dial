use super::*;

mod replay;

/// A voiced 150 Hz source with two harmonics and a syllable-rate level contour.
fn voiced(len: usize, amplitude: f32) -> Vec<f32> {
    use std::f32::consts::TAU;
    (0..len)
        .map(|i| {
            let t = i as f32 / 16_000.0;
            let contour = 0.8 + 0.2 * (TAU * 4.0 * t).sin();
            let wave = (TAU * 150.0 * t).sin()
                + 0.5 * (TAU * 300.0 * t).sin()
                + 0.25 * (TAU * 450.0 * t).sin();
            amplitude * contour * wave
        })
        .collect()
}

fn silence(ms: usize) -> Vec<f32> {
    vec![0.0; ms * 16]
}

fn pipeline() -> Pipeline {
    Pipeline::new(&SttConfig::default())
}

/// Push in 30 ms chunks (as a microphone delivers) and collect the steps.
fn run(pipeline: &mut Pipeline, samples: &[f32], gate: Gate) -> Vec<Step> {
    samples
        .chunks(FRAME)
        .flat_map(|chunk| pipeline.push(chunk, gate))
        .collect()
}

fn utterances(steps: &[Step]) -> usize {
    steps
        .iter()
        .filter(|step| matches!(step, Step::Utterance(_)))
        .count()
}

#[test]
fn standby_short_address_is_ready_after_a_brief_pause() {
    for amplitude in [0.06, 0.011] {
        let mut pipeline = pipeline();
        pipeline.enable_standby();
        let mut mic = silence(600);
        mic.extend(voiced(16 * 180, amplitude));
        mic.extend(silence(120));
        mic.extend(voiced(16 * 270, amplitude));
        mic.extend(silence(360));
        let steps = run(&mut pipeline, &mic, Gate::Open);
        assert_eq!(utterances(&steps), 1, "amplitude {amplitude}");
        assert!(pipeline.flush().is_empty());
    }
}

#[test]
fn standby_snapshots_only_active_speech_without_consuming_the_final_audio() {
    let mut pipeline = pipeline();
    pipeline.enable_standby();
    run(&mut pipeline, &silence(600), Gate::Open);
    run(&mut pipeline, &voiced(16 * 600, 0.06), Gate::Open);
    assert!(pipeline.preview_audio(0).is_none());
    pipeline.follow_up.store(true, Ordering::Relaxed);
    let first = pipeline.preview_audio(0).unwrap();
    let previous = pipeline.samples;
    assert!(pipeline.preview_audio(previous).is_none());
    run(&mut pipeline, &voiced(16 * 720, 0.06), Gate::Open);
    let second = pipeline.preview_audio(previous).unwrap();
    assert!(second.starts_with(&first) && second.len() > first.len());
    let steps = run(&mut pipeline, &silence(2100), Gate::Open);
    let [Step::Utterance(pieces)] = steps.as_slice() else {
        panic!("expected one final utterance")
    };
    assert!(pieces[0].starts_with(&second));
    assert!(pipeline.preview_audio(0).is_none());
}

#[test]
fn recovery_is_bounded_and_never_restarts_custom_or_background_input() {
    let mut config = SttConfig::default();
    for attempts in 0..=4 {
        assert_eq!(recover_input(&config, false, attempts), attempts < 3);
        assert!(!recover_input(&config, true, attempts));
    }
    config.capture_command.push("custom".into());
    assert!(!recover_input(&config, false, 0));
    config.capture_command.clear();
    config.capture = CaptureChoice::Command;
    assert!(!recover_input(&config, false, 0));
}

#[test]
fn ordinary_preview_is_bounded_and_preserves_final_audio() {
    let mut pipeline = pipeline();
    run(&mut pipeline, &silence(600), Gate::Open);
    assert!(pipeline.preview_audio(0).is_none());
    run(&mut pipeline, &voiced(16 * 700, 0.06), Gate::Open);
    let draft = pipeline.preview_audio(0).unwrap();
    assert!(pipeline.preview_audio(pipeline.samples).is_none());
    run(&mut pipeline, &voiced(16 * 12000, 0.06), Gate::Open);
    assert!(pipeline.preview_audio(0).is_none());
    let steps = run(&mut pipeline, &silence(2100), Gate::Open);
    assert!(matches!(steps.as_slice(), [Step::Utterance(pieces)] if pieces[0].starts_with(&draft)));
}

#[test]
fn standby_follow_up_keeps_a_pause_after_the_first_words() {
    let mut pipeline = pipeline();
    pipeline.enable_standby();
    pipeline.follow_up.store(true, Ordering::Relaxed);
    let mut mic = silence(600);
    mic.extend(voiced(16 * 480, 0.06));
    mic.extend(silence(540));
    mic.extend(voiced(16 * 1200, 0.06));
    mic.extend(silence(2100));
    assert_eq!(utterances(&run(&mut pipeline, &mic, Gate::Open)), 1);
}

#[test]
fn standby_keeps_long_requests_together_and_ignores_taps() {
    let mut pipeline = pipeline();
    pipeline.enable_standby();
    let mut mic = silence(600);
    mic.extend(voiced(16 * 90, 0.06));
    mic.extend(silence(2100));
    mic.extend(voiced(16 * 1500, 0.06));
    mic.extend(silence(900));
    mic.extend(voiced(16 * 300, 0.06));
    mic.extend(silence(2100));
    assert_eq!(utterances(&run(&mut pipeline, &mic, Gate::Open)), 1);
}

const PLAYING: Gate = Gate::Playback {
    threshold: 0.165, // a 0.30 peak clip
    voice: true,
};

#[test]
fn microphone_settings_shape_what_live_voice_hears() {
    let noisy = |speech: &[f32]| {
        let mut seed = 0x2545_f491_u32;
        speech
            .iter()
            .map(|sample| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                sample + (seed as f32 / u32::MAX as f32 - 0.5) * 0.02
            })
            .collect::<Vec<f32>>()
    };
    let hear = |stt: &SttConfig, amplitude: f32| {
        let mut pipeline = Pipeline::new(stt);
        let mut mic = silence(900);
        mic.extend(voiced(16_000, amplitude));
        mic.extend(silence(2_000));
        let mut steps = Vec::new();
        for (i, chunk) in noisy(&mic).chunks(FRAME).enumerate() {
            let at = Instant::now() + Duration::from_millis(30 * i as u64);
            steps.extend(pipeline.capture(&mut chunk.to_vec(), at, &Playback::default()));
        }
        steps.extend(pipeline.flush());
        steps
    };
    let stt = |input_sensitivity, noise_suppression| SttConfig {
        input_sensitivity,
        noise_suppression,
        ..Default::default()
    };
    for (settings, amplitude, heard) in [
        (stt(50, false), 0.05, 1),
        (stt(0, false), 0.02, 0),
        (stt(0, false), 0.2, 1),
        (stt(50, true), 0.1, 1),
    ] {
        let steps = hear(&settings, amplitude);
        assert_eq!(utterances(&steps), heard, "{settings:?} at {amplitude}");
    }
    // Wake-phrase standby keeps the unfiltered audio its model was tuned on.
    let mut standby = Pipeline::new(&stt(50, true));
    assert!(standby.denoiser.is_some());
    standby.enable_standby();
    assert!(standby.denoiser.is_none());
}

#[test]
fn quiet_speech_with_nothing_playing_is_one_utterance() {
    let mut pipeline = pipeline();
    let mut mic = silence(600);
    let speech = voiced(16_000, 0.05);
    assert!(wav::rms(&speech) < 0.065, "below any playback reference");
    mic.extend(&speech);
    mic.extend(silence(2_000));
    let steps = run(&mut pipeline, &mic, Gate::Open);
    assert_eq!(steps.first(), Some(&Step::Hearing(None)));
    let Some(Step::Utterance(pieces)) = steps.last() else {
        panic!("{steps:?}")
    };
    assert_eq!(steps.len(), 2);
    let total: usize = pieces.iter().map(Vec::len).sum();
    assert!(total >= speech.len(), "the whole utterance is kept");
    assert!(!pipeline.speaking());
}

#[test]
fn quiet_first_words_clear_the_absolute_floor_after_room_calibration() {
    let mut pipeline = pipeline();
    run(&mut pipeline, &silence(300), Gate::Open);
    let quiet = voiced(9_600, 0.022);
    assert!(
        quiet
            .chunks(FRAME)
            .all(|frame| (0.008..0.020).contains(&wav::rms(frame)))
    );
    assert!(matches!(
        run(&mut pipeline, &quiet, Gate::Open).as_slice(),
        [Step::Hearing(None)]
    ));
    let steps = run(&mut pipeline, &silence(2_000), Gate::Open);
    let [Step::Utterance(pieces)] = steps.as_slice() else {
        panic!("quiet speech was discarded")
    };
    assert!(pieces[0].windows(quiet.len()).any(|w| w == quiet));
}

#[test]
fn loops_preserve_normal_speech() {
    assert!(looping(&format!(
        "Some words. {}",
        "I'm going to get you on. ".repeat(10)
    )));
    assert!(!looping("No, no, no, stop."));
    assert!(!looping(&"try again ".repeat(5)));
}

#[cfg(feature = "voice")]
#[test]
fn neural_gate_rejects_silence_and_a_steady_tone() {
    assert!(!contains_voice(&silence(900)));
    let tone: Vec<_> = (0..16000).map(|i| 0.1 * (i as f32 * 0.25).sin()).collect();
    assert!(!contains_voice(&tone));
}

#[test]
fn quiet_speech_gain_is_bounded_and_never_attenuates() {
    for (peak, expected) in [(0.0, 0.0), (0.003, 0.012), (0.05, 0.1), (0.9, 0.9)] {
        let mut audio = [-peak, 0.0, peak / 2.0];
        boost_quiet_speech(&mut audio);
        assert_eq!(audio, [-expected, 0.0, expected / 2.0]);
    }
}

#[cfg(feature = "voice")]
#[test]
#[ignore = "requires a mono 16 kHz signed little-endian speech fixture"]
fn neural_gate_accepts_speech() {
    let pcm = std::fs::read(std::env::var_os("DIAL_SPEECH_PCM").unwrap()).unwrap();
    let audio: Vec<_> = pcm
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&bytes| f32::from(i16::from_le_bytes(bytes)) / 32768.0)
        .collect();
    assert!(contains_voice(&audio));
    // A low-gain microphone can deliver recognizable speech below the room floor.
    let peak = audio.chunks(FRAME).map(wav::rms).fold(0.0, f32::max);
    let quiet: Vec<_> = audio.iter().map(|s| s * (0.0039 / peak)).collect();
    assert!(contains_voice(&quiet));
    let mut p = pipeline();
    p.endpointer.enable_speech_gate();
    run(&mut p, &silence(600), Gate::Open);
    let steps = run(&mut p, &quiet, Gate::Open);
    assert!(steps.contains(&Step::Hearing(None)), "{steps:?}");
}

#[test]
fn semantic_check_starts_promptly_but_respects_configured_patience() {
    for (cfg, pause) in [
        (SttConfig::default(), 540),
        (
            SttConfig {
                end_silence_ms: 1500,
                ..Default::default()
            },
            1500,
        ),
    ] {
        let mut p = Pipeline::new(&cfg);
        p.defer_endpoint();
        run(&mut p, &silence(600), Gate::Open);
        run(&mut p, &voiced(9600, 0.1), Gate::Open);
        assert!(run(&mut p, &silence(pause - 30), Gate::Open).is_empty());
        assert!(!p.ready());
        assert!(run(&mut p, &silence(30), Gate::Open).is_empty());
        assert!(p.ready());
        let revision = p.endpointer.revision();
        run(&mut p, &voiced(FRAME, 0.02), Gate::Open);
        assert!(!p.ready());
        assert_ne!(revision, p.endpointer.revision());
    }
}

#[test]
fn long_speech_allows_a_sentence_break_before_checking() {
    let mut p = pipeline();
    p.defer_endpoint();
    run(&mut p, &silence(600), Gate::Open);
    run(&mut p, &voiced(16 * 4200, 0.1), Gate::Open);
    run(&mut p, &silence(870), Gate::Open);
    assert!(!p.ready());
    run(&mut p, &silence(30), Gate::Open);
    assert!(p.ready());
}

#[cfg(feature = "voice")]
#[test]
fn steady_hum_after_speech_allows_a_pause_but_not_a_soft_restart() {
    let mut p = pipeline();
    p.defer_endpoint();
    run(&mut p, &silence(600), Gate::Open);
    run(&mut p, &voiced(9600, 0.1), Gate::Open);
    assert!(p.speaking());
    p.endpointer.enable_speech_gate();
    let hum: Vec<_> = (0..16 * 1800)
        .map(|i| 0.012 * (i as f32 * std::f32::consts::TAU * 100.0 / 16000.0).sin())
        .collect();
    run(&mut p, &hum, Gate::Open);
    assert!(!p.speaking());
    assert!(p.ready());
    let revision = p.endpointer.revision();
    run(&mut p, &voiced(FRAME, 0.015), Gate::Open);
    assert_ne!(revision, p.endpointer.revision());
    assert!(!p.ready());
}

#[cfg(feature = "voice")]
#[test]
fn loud_background_sound_does_not_hold_a_turn_open() {
    let mut p = pipeline();
    p.defer_endpoint();
    run(&mut p, &silence(600), Gate::Open);
    run(&mut p, &voiced(9600, 0.1), Gate::Open);
    p.endpointer.enable_speech_gate();
    // A tone of uneven level, unlike a steady room hum.
    let noise: Vec<_> = (0..16 * 2400)
        .map(|i| {
            let level = if (i / 3200) % 2 == 0 { 0.1 } else { 0.05 };
            level * (i as f32 * 0.25).sin()
        })
        .collect();
    run(&mut p, &noise, Gate::Open);
    assert!(p.ready());
}

#[cfg(feature = "voice")]
#[test]
fn native_onset_rejects_a_tone_even_after_talk_over() {
    let mut p = pipeline();
    p.endpointer.enable_speech_gate();
    p.defer_endpoint();
    let tone: Vec<_> = (0..16000).map(|i| 0.1 * (i as f32 * 0.25).sin()).collect();
    run(&mut p, &silence(600), Gate::Open);
    assert!(run(&mut p, &tone, Gate::Open).is_empty());
    let steps = run(&mut p, &voiced(16 * 600, 0.5), PLAYING);
    assert!(matches!(steps.first(), Some(Step::Hearing(Some(_)))));
    p.settle();
    run(&mut p, &silence(600), Gate::Open);
    assert!(run(&mut p, &tone, Gate::Open).is_empty());
}

#[test]
fn deferred_pause_never_commits_and_quiet_continuation_changes_revision() {
    let mut p = pipeline();
    p.defer_endpoint();
    run(&mut p, &silence(600), Gate::Open);
    run(&mut p, &voiced(9_600, 0.1), Gate::Open);
    assert!(run(&mut p, &silence(6000), Gate::Open).is_empty());
    assert!(p.ready());
    let first = p.snapshot();
    let revision = p.endpointer.revision();
    assert!(run(&mut p, &voiced(9_600, 0.011), Gate::Open).is_empty());
    assert_ne!(revision, p.endpointer.revision());
    assert!(!p.ready());
    assert!(run(&mut p, &silence(2000), Gate::Open).is_empty());
    assert!(p.snapshot().concat().starts_with(&first.concat()));
    assert!(p.ready());
}

#[test]
fn quiet_continuation_keeps_the_turn_open_without_lowering_the_start_threshold() {
    let mut mic = pipeline();
    run(&mut mic, &silence(600), Gate::Open);
    let quiet = voiced(9_600, 0.009);
    assert!(run(&mut mic, &quiet, Gate::Open).is_empty());
    let mut mic = pipeline();
    run(&mut mic, &silence(600), Gate::Open);
    assert!(matches!(
        run(&mut mic, &voiced(9_600, 0.1), Gate::Open).as_slice(),
        [Step::Hearing(None)]
    ));
    assert!(run(&mut mic, &silence(1_500), Gate::Open).is_empty());
    assert!(run(&mut mic, &quiet, Gate::Open).is_empty());
    assert!(mic.speaking());
    assert_eq!(utterances(&run(&mut mic, &silence(2_000), Gate::Open)), 1);
}

#[test]
fn a_mid_sentence_pause_keeps_both_phrases_in_one_transcription() {
    let mut pipeline = pipeline();
    run(&mut pipeline, &silence(600), Gate::Open);
    let first = voiced(9_600, 0.1);
    assert!(matches!(
        run(&mut pipeline, &first, Gate::Open).as_slice(),
        [Step::Hearing(None)]
    ));
    assert!(pipeline.speaking());
    assert!(
        run(&mut pipeline, &silence(1_500), Gate::Open).is_empty(),
        "a thinking pause must not submit the first phrase"
    );
    assert!(
        !pipeline.speaking(),
        "the indicator goes quiet while capture stays open"
    );
    let second = voiced(9_600, 0.06);
    assert!(run(&mut pipeline, &second, Gate::Open).is_empty());
    assert!(pipeline.speaking());
    let steps = run(&mut pipeline, &silence(2_000), Gate::Open);
    let [Step::Utterance(pieces)] = steps.as_slice() else {
        panic!("expected one utterance")
    };
    assert!(
        pieces
            .iter()
            .any(|piece| piece.windows(first.len()).any(|w| w == first))
    );
    assert!(
        pieces
            .iter()
            .any(|piece| piece.windows(second.len()).any(|w| w == second))
    );
}

#[test]
fn a_short_first_word_survives_a_gap_before_speech_can_be_confirmed() {
    let mut pipeline = pipeline();
    run(&mut pipeline, &silence(600), Gate::Open);
    let first = voiced(1_440, 0.07);
    assert!(run(&mut pipeline, &first, Gate::Open).is_empty());
    assert!(run(&mut pipeline, &silence(120), Gate::Open).is_empty());
    assert!(matches!(
        run(&mut pipeline, &voiced(1_920, 0.1), Gate::Open).as_slice(),
        [Step::Hearing(None)]
    ));
    let steps = run(&mut pipeline, &silence(2_000), Gate::Open);
    let [Step::Utterance(pieces)] = steps.as_slice() else {
        panic!("expected one utterance")
    };
    assert!(pieces[0].windows(first.len()).any(|w| w == first));
}

#[test]
fn an_isolated_tap_in_a_pause_does_not_relight_hearing() {
    let mut pipeline = pipeline();
    run(&mut pipeline, &silence(600), Gate::Open);
    run(&mut pipeline, &voiced(9_600, 0.1), Gate::Open);
    run(&mut pipeline, &silence(600), Gate::Open);
    assert!(!pipeline.speaking());
    assert!(run(&mut pipeline, &voiced(FRAME, 0.4), Gate::Open).is_empty());
    assert!(!pipeline.speaking());
}

#[test]
fn playback_starting_during_the_first_word_keeps_the_onset_candidate() {
    let mut pipeline = pipeline();
    run(&mut pipeline, &silence(600), Gate::Open);
    let first = voiced(1_920, 0.2);
    assert!(run(&mut pipeline, &first, Gate::Open).is_empty());
    let steps = run(&mut pipeline, &voiced(3_840, 0.25), PLAYING);
    assert_eq!(steps, [Step::Hearing(None)]);
    assert_eq!(utterances(&run(&mut pipeline, &silence(2_000), PLAYING)), 1);
}

#[test]
fn the_recording_cap_applies_during_a_pause() {
    let mut pipeline = Pipeline::new(&SttConfig {
        max_recording_secs: 1,
        ..Default::default()
    });
    run(&mut pipeline, &silence(600), Gate::Open);
    assert_eq!(
        run(&mut pipeline, &voiced(9_600, 0.1), Gate::Open),
        [Step::Hearing(None)]
    );
    let steps = run(&mut pipeline, &silence(450), Gate::Open);
    let [Step::Utterance(pieces)] = steps.as_slice() else {
        panic!("must close at the cap without waiting for speech to resume")
    };
    assert!(pieces.iter().map(Vec::len).sum::<usize>() <= 16_000);
}

#[test]
fn a_tap_and_broadband_noise_do_not_show_hearing_or_reach_stt() {
    let mut pipeline = pipeline();
    run(&mut pipeline, &silence(600), Gate::Open);
    assert!(
        run(&mut pipeline, &voiced(FRAME, 0.4), Gate::Open).is_empty(),
        "one loud frame is not speech"
    );
    let clatter: Vec<_> = (0..FRAME * 15)
        .map(|i| if i % 2 == 0 { 0.2 } else { -0.2 })
        .collect();
    assert!(run(&mut pipeline, &clatter, Gate::Open).is_empty());
    assert!(run(&mut pipeline, &silence(2_000), Gate::Open).is_empty());
    assert!(!pipeline.speaking());
    assert!(pipeline.flush().is_empty());
}

#[test]
fn back_to_back_utterances_are_each_reported_in_order() {
    let mut pipeline = pipeline();
    let mut mic = silence(600);
    for _ in 0..3 {
        mic.extend(voiced(8_000, 0.2));
        mic.extend(silence(2_000)); // past the default live endpoint
    }
    let steps = run(&mut pipeline, &mic, Gate::Open);
    assert_eq!(utterances(&steps), 3, "{steps:?}");
    // Hearing, Utterance, Hearing, Utterance, ...
    for pair in steps.chunks(2) {
        assert!(matches!(pair, [Step::Hearing(None), Step::Utterance(_)]));
    }
}

#[test]
fn our_own_reply_heard_through_the_speakers_never_opens_an_utterance() {
    let mut pipeline = pipeline();
    let mut echo = silence(600);
    // The reply's echo: voiced, sustained, but under the output-relative threshold.
    echo.extend(voiced(48_000, 0.12));
    assert!(wav::rms(&echo[9_600..]) < 0.165);
    let steps = run(&mut pipeline, &echo, PLAYING);
    assert!(steps.is_empty(), "{steps:?}");
    // The echo-cancelled detector rejects even loud echo.
    let loud = voiced(48_000, 0.6);
    let native = Gate::Playback {
        threshold: RESIDUAL_GATE,
        voice: false,
    };
    assert!(run(&mut pipeline, &loud, native).is_empty());
    // Playback ends: the echo heard so far is discarded, not transcribed afterwards.
    assert!(run(&mut pipeline, &silence(3_000), Gate::Open).is_empty());
}

#[test]
fn sustained_speaker_leak_above_the_playback_peak_gate_is_not_a_turn() {
    let (mut pipeline, playback, start, mut mic) = fake_speaker();
    let steps = feed_speaker(&mut pipeline, &playback, start, &mut mic);
    assert!(
        steps.is_empty(),
        "speaker leak opened a turn or reached transcription"
    );
    assert!(pipeline.flush().is_empty());
}

#[test]
fn speech_mixed_with_louder_playback_still_barges_in_once() {
    let (mut pipeline, playback, start, mut mic) = fake_speaker();
    for (i, sample) in mic[6_400..19_200].iter_mut().enumerate() {
        *sample += 0.08 * (std::f32::consts::TAU * 231.0 * i as f32 / 16_000.0).sin();
    }
    let steps = feed_speaker(&mut pipeline, &playback, start, &mut mic);
    assert!(
        matches!(
            steps.as_slice(),
            [Step::Hearing(Some(_)), Step::Utterance(_)]
        ),
        "expected one barge-in and one transcription job, got {} steps",
        steps.len()
    );
    assert!(wav::rms(&mic[8_000..16_000]) > 0.04, "kept near-end speech");
    assert!(
        wav::rms(&mic[24_000..25_600]) < 0.012,
        "removed speaker tail after confirmation"
    );
}

#[test]
fn standby_discards_speech_during_playback_and_its_echo_tail() {
    let (mut pipeline, playback, start, mut mic) = fake_speaker();
    pipeline.enable_standby();
    for sample in &mut mic[6_400..19_200] {
        *sample += 0.2; // A signal even more prominent than the playback reference.
    }
    let mut end = 0;
    let steps: Vec<_> = mic
        .chunks_mut(960)
        .flat_map(|chunk| {
            end += chunk.len();
            let at = start + Duration::from_secs_f64(end as f64 / 16_000.0);
            pipeline.capture(chunk, at, &playback)
        })
        .collect();
    assert!(steps.is_empty());
    assert!(mic[8_000..27_900].iter().all(|&sample| sample == 0.0));

    let mut mic = silence(600);
    mic.extend(voiced(16_000, 0.12));
    mic.extend(silence(2_000));
    let steps = pipeline.capture(&mut mic, start + Duration::from_secs(6), &playback);
    assert!(matches!(
        steps.as_slice(),
        [Step::Hearing(None), Step::Utterance(_)]
    ));
}

fn fake_speaker() -> (Pipeline, Playback, Instant, Vec<f32>) {
    // 24 kHz playback into a 16 kHz microphone, with a non-frame-aligned 113 ms delay.
    let source: Vec<_> = (0..36_000)
        .map(|i| {
            let t = i as f32 / 24_000.0;
            let phase = std::f32::consts::TAU * (143.0 * t + 52.0 * t * t + 2.0 * (8.0 * t).sin());
            (0.22 + 0.05 * (30.0 * t).sin()) * (phase.sin() + 0.35 * (2.0 * phase).sin())
        })
        .collect();
    let mut mic = vec![0.0; 1808];
    wav::Resampler::new(24_000, 16_000).process(&source, &mut mic);
    mic[1808..].iter_mut().for_each(|sample| *sample *= 0.85);
    mic.extend(silence(2_000));
    let playback = Playback::default();
    let start = Instant::now();
    let envelope = playback.begin_at(start);
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), wav::encode_pcm16(&source, 24_000)).unwrap();
    super::super::barge_in::file_envelope(file.path(), &envelope);
    envelope.start_reference(start);
    playback.end_at(start + Duration::from_millis(1500));
    (pipeline(), playback, start, mic)
}

fn feed_speaker(
    pipeline: &mut Pipeline,
    playback: &Playback,
    start: Instant,
    mic: &mut [f32],
) -> Vec<Step> {
    let mut end = 0;
    mic.chunks_mut(960)
        .flat_map(|chunk| {
            end += chunk.len();
            let at = start + Duration::from_secs_f64(end as f64 / 16_000.0);
            pipeline.capture(chunk, at, playback)
        })
        .collect()
}

#[test]
fn missing_reference_blocks_playback_but_not_the_next_utterance() {
    let mut pipeline = pipeline();
    let playback = Playback::default();
    let start = Instant::now();
    playback.begin_at(start);
    assert!(
        pipeline
            .capture(
                &mut voiced(16_000, 0.5),
                start + Duration::from_secs(1),
                &playback
            )
            .is_empty()
    );
    playback.end_at(start + Duration::from_secs(1));
    let mut mic = silence(600);
    mic.extend(voiced(16_000, 0.12));
    mic.extend(silence(2000));
    let steps = feed_speaker(
        &mut pipeline,
        &playback,
        start + Duration::from_secs(2),
        &mut mic,
    );
    assert!(matches!(
        steps.as_slice(),
        [Step::Hearing(None), Step::Utterance(_)]
    ));
}

#[test]
fn speech_over_playback_stops_it_and_keeps_the_first_word() {
    let mut pipeline = pipeline();
    let mut mic = silence(300);
    let speech = voiced(16_000, 0.45);
    mic.extend(&speech);
    let steps = run(&mut pipeline, &mic, PLAYING);
    let Some(Step::Hearing(Some(trigger))) = steps.first() else {
        panic!("{steps:?}")
    };
    assert!(trigger.rms > trigger.threshold && trigger.voiced_ms == 300);
    assert!(pipeline.speaking());
    // Playback was stopped; the rest of the utterance and its pause arrive ungated.
    let steps = run(&mut pipeline, &silence(2_000), Gate::Open);
    let [Step::Utterance(pieces)] = steps.as_slice() else {
        panic!("{steps:?}")
    };
    let total: usize = pieces.iter().map(Vec::len).sum();
    assert!(total >= speech.len(), "pre-roll keeps the onset: {total}");
}

#[test]
fn an_utterance_under_way_when_playback_starts_keeps_recording() {
    let mut pipeline = pipeline();
    let mut mic = silence(600);
    mic.extend(voiced(8_000, 0.2));
    let steps = run(&mut pipeline, &mic, Gate::Open);
    assert_eq!(steps, vec![Step::Hearing(None)]);
    let mut rest = voiced(8_000, 0.2);
    rest.extend(silence(2_000));
    let steps = run(&mut pipeline, &rest, PLAYING);
    assert_eq!(utterances(&steps), 1, "{steps:?}");
}

#[test]
fn closing_the_microphone_commits_speech_in_progress() {
    let mut pipeline = pipeline();
    let mut mic = silence(600);
    mic.extend(voiced(8_000, 0.2));
    run(&mut pipeline, &mic, Gate::Open);
    assert_eq!(utterances(&pipeline.flush()), 1);
    assert!(pipeline.flush().is_empty());
}

#[test]
fn speech_longer_than_the_recording_cap_is_split_without_loss() {
    let mut pipeline = Pipeline::new(&SttConfig {
        max_recording_secs: 2,
        ..SttConfig::default()
    });
    let mut mic = silence(600);
    mic.extend(voiced(16_000 * 5, 0.2));
    mic.extend(silence(2_000));
    let steps = run(&mut pipeline, &mic, Gate::Open);
    assert!(utterances(&steps) >= 2, "{steps:?}");
    let total: usize = steps
        .iter()
        .filter_map(|step| match step {
            Step::Utterance(pieces) => Some(pieces.iter().map(Vec::len).sum::<usize>()),
            Step::Hearing(_) | Step::HeyDial | Step::WakeHeard => None,
        })
        .sum();
    assert!(total >= 16_000 * 5 - FRAME * 2, "{total}");
}

#[test]
fn playback_reports_echo_through_its_tail() {
    let playback = Playback::default();
    let start = Instant::now();
    assert!(playback.echo(start)[0].is_none());
    let envelope = playback.begin_at(start);
    let echo = playback.echo(start)[0].clone().expect("playing");
    assert!(Arc::ptr_eq(&envelope, &echo));
    playback.end_at(start);
    assert!(
        !playback.playing() && playback.echo(start)[0].is_some(),
        "decaying"
    );
    assert!(playback.echo(start + ECHO_TAIL)[0].is_none());
}

#[cfg(unix)]
#[test]
fn stalled_recorder_closes_with_input_error() {
    assert_stall("exec sleep 30", false);
}

#[cfg(unix)]
#[test]
fn silent_samples_reset_stall_timer() {
    let elapsed = assert_stall(
        "sleep 1; dd if=/dev/zero bs=3200 count=1 2>/dev/null; exec sleep 30",
        true,
    );
    assert!(
        elapsed >= Duration::from_secs(3),
        "closed after {elapsed:?}"
    );
}

#[cfg(unix)]
fn assert_stall(command: &str, delivers_audio: bool) -> Duration {
    let dir = tempfile::tempdir().unwrap();
    let mut env = VoiceEnv {
        user_dir: dir.path().to_owned(),
        ..VoiceEnv::default()
    };
    env.voice.stt.enabled = true;
    env.voice.stt.backend = crate::config::voice::SttBackendChoice::WhisperCpp;
    env.voice.stt.whisper_cpp_program = "/bin/sh".into();
    env.voice.stt.whisper_cpp_model = Some("/bin/sh".into());
    env.voice.stt.capture = CaptureChoice::Command;
    env.voice.stt.capture_command = vec!["/bin/sh".into(), "-c".into(), command.into()];
    let (send, events) = mpsc::channel();
    let start = Instant::now();
    let _listener = Listener::start(
        &env,
        Arc::default(),
        Arc::new(move |event| {
            if matches!(
                event,
                ListenEvent::Opened { .. } | ListenEvent::Closed { .. }
            ) {
                let _ = send.send(event);
            }
        }),
    )
    .unwrap();
    let next = || events.recv_timeout(Duration::from_secs(10)).unwrap();
    if delivers_audio {
        assert!(matches!(next(), ListenEvent::Opened { .. }));
        assert!(start.elapsed() >= Duration::from_secs(1));
    }
    assert!(
        matches!(next(), ListenEvent::Closed { error: Some(e) } if e.contains("no audio samples"))
    );
    start.elapsed()
}

/// End to end through a recorder program and a transcription program: one microphone, opened
/// once, reports every utterance in order and closes on stop.
#[cfg(unix)]
#[test]
fn one_capture_hears_consecutive_utterances_and_closes_on_stop() {
    use crate::config::voice::SttBackendChoice;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let mut pcm = Vec::new();
    let mut push = |samples: &[f32]| {
        for s in samples {
            pcm.extend_from_slice(&((s * 32767.0) as i16).to_le_bytes());
        }
    };
    push(&silence(600));
    for _ in 0..2 {
        push(&voiced(8_000, 0.2));
        push(&silence(2_000));
    }
    let speech = dir.path().join("mic.pcm");
    std::fs::write(&speech, pcm).unwrap();
    let opened = dir.path().join("opened");
    let whisper = dir.path().join("whisper");
    let count = dir.path().join("count");
    std::fs::write(
        &whisper,
        format!(
            "#!/bin/sh\nn=$(cat '{0}' 2>/dev/null || echo 0); n=$((n+1)); echo $n > '{0}'; printf 'utterance %s\\n' $n\n",
            count.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&whisper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut env = VoiceEnv::default();
    env.voice.stt.enabled = true;
    env.voice.stt.backend = SttBackendChoice::WhisperCpp;
    env.voice.stt.whisper_cpp_program = whisper;
    env.voice.stt.whisper_cpp_model = Some(speech.clone());
    env.voice.stt.capture = CaptureChoice::Command;
    // Bound the wait for the first transcript (the test's own 20 s deadline), so a failed run
    // cannot leave this recorder polling a deleted temp directory forever.
    env.voice.stt.capture_command = vec![
        "/bin/sh".into(),
        "-c".into(),
        "echo x >> \"$1\"; dd if=\"$2\" bs=99200 count=1 2>/dev/null; i=0; while [ ! -s \"$3\" ] && [ $i -lt 1000 ]; do i=$((i+1)); sleep .02; done; sleep .2; dd if=\"$2\" bs=99200 skip=1 2>/dev/null; exec sleep 30".into(),
        "mic".into(),
        opened.display().to_string(),
        speech.display().to_string(),
        count.display().to_string(),
    ];
    install_turn_worker(dir.path(), "0.99");
    let root = dir.path().join("voice/turn-v3.2");
    env.user_dir = dir.path().to_owned();
    let (send, events) = mpsc::channel();
    let send = Mutex::new(send);
    let listener = Listener::start(
        &env,
        Arc::default(),
        Arc::new(move |event| {
            let _ = send.lock().unwrap().send(event);
        }),
    )
    .unwrap();
    let mut transcripts = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while transcripts.len() < 2 {
        let left = deadline.saturating_duration_since(Instant::now());
        match events.recv_timeout(left).expect("transcripts arrive") {
            ListenEvent::Transcript { id, text } => transcripts.push((id, text.unwrap())),
            ListenEvent::Closed { error } => panic!("closed early: {error:?}"),
            _ => {}
        }
    }
    assert_eq!(
        transcripts,
        vec![(1, "utterance 1".to_owned()), (2, "utterance 2".to_owned())]
    );
    listener.stop();
    let closed = events
        .try_iter()
        .any(|event| event == ListenEvent::Closed { error: None });
    assert!(closed, "stop reports the microphone closed");
    assert_eq!(std::fs::read_to_string(&opened).unwrap().lines().count(), 1);
    assert_eq!(
        std::fs::read_to_string(root.join("starts")).unwrap(),
        "started\n"
    );
}

#[cfg(unix)]
fn install_turn_worker(dir: &std::path::Path, score: &str) {
    use std::os::unix::fs::PermissionsExt;
    let root = dir.join("voice/turn-v3.2");
    let python = root.join("runtime/bin/python");
    std::fs::create_dir_all(python.parent().unwrap()).unwrap();
    for name in ["vad.onnx", "turn.onnx", "text.onnx", "tokenizer.json"] {
        std::fs::write(root.join(name), []).unwrap();
    }
    std::fs::write(
        &python,
        r#"#!/bin/sh
echo started >> "$4/starts"
id=0
while IFS= read -r request; do
    id=$((id+1))
    printf '{"id":%s,"result":0.99}\n' "$id"
done
"#
        .replace("0.99", score),
    )
    .unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn grace_respects_continuation_and_revision_bound_send_now() {
    let mut p = pipeline();
    p.defer_endpoint();
    run(&mut p, &silence(600), Gate::Open);
    run(&mut p, &voiced(9600, 0.1), Gate::Open);
    run(&mut p, &silence(1500), Gate::Open);
    let revision = p.endpointer.revision();
    let sentence = Held::new(1, revision, "Open the window.".into());
    assert!(sentence.matches(Some(1), &p));
    assert!(!sentence.matches(Some(2), &p));
    assert!(!sentence.ready(&p, None));
    assert!(sentence.ready(&p, Some(&sentence.token)));
    run(&mut p, &silence(600), Gate::Open);
    assert!(sentence.ready(&p, None));
    let mut review = Held::new(1, revision, "Open the window.".into());
    review.review = true;
    assert!(!review.ready(&p, None));
    for text in [
        "I would like you to.",
        "Um…",
        "Open this and.",
        "Because?",
        "I mean—",
        "Open the",
        "Wait...",
    ] {
        let pause = Held::new(1, revision, text.into());
        assert!(!pause.ready(&p, None), "{text}");
        assert!(!pause.ready(&p, Some(&sentence.token)), "{text}");
    }
    run(&mut p, &silence(3000), Gate::Open);
    let unfinished = Held::new(1, revision, "I would like you to.".into());
    assert!(unfinished.ready(&p, None));
    run(&mut p, &voiced(9600, 0.011), Gate::Open);
    assert!(!sentence.ready(&p, Some(&sentence.token)));
    run(&mut p, &silence(4000), Gate::Open);
    assert!(!sentence.matches(Some(1), &p));
    assert!(!sentence.ready(&p, Some(&sentence.token)));
    assert!(!sentence.ready(&p, None));
}

#[cfg(unix)]
#[test]
fn held_sentence_recovers_without_a_new_revision() {
    exercise_hold("Open the window.", Release::Automatic);
}

#[cfg(unix)]
#[test]
fn held_continuation_accepts_explicit_release() {
    exercise_hold("I would like you to.", Release::Held);
}

#[cfg(unix)]
#[test]
fn held_continuation_is_sent_after_a_long_silence() {
    exercise_hold("I would like you to.", Release::Automatic);
}

// Without previews there is no draft to release: the hold itself must expire.
#[cfg(unix)]
#[test]
fn held_turn_without_a_draft_is_sent_after_a_long_silence() {
    exercise_hold("Open the window.", Release::NoDraft);
}

#[cfg(unix)]
#[test]
fn send_now_checks_active_preview_without_waiting_for_silence() {
    exercise_hold("Open the window.", Release::Active);
}

#[test]
fn manual_check_does_not_admit_changed_words_or_noise() {
    let draft = Held::new(1, 2, "Open it.".into());
    assert!(
        matches!(draft.checked_answer(Answer::Final(Ok("Open it now.".into()))),
        Answer::Draft(text) if text == "Open it now.")
    );
    assert!(
        matches!(draft.checked_answer(Answer::Final(Ok(String::new()))),
        Answer::Final(Ok(text)) if text.is_empty())
    );
}

#[cfg(unix)]
#[derive(Clone, Copy)]
enum Release {
    Automatic,
    Held,
    Active,
    NoDraft,
}

#[cfg(unix)]
fn exercise_hold(transcript: &str, release: Release) {
    let active = matches!(release, Release::Active);
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    // A clear acoustic hold, whatever the words say.
    install_turn_worker(dir.path(), "0.02");
    let speech = dir.path().join("mic.pcm");
    let pcm: Vec<_> = silence(600)
        .into_iter()
        .chain(voiced(9600, 0.2))
        .chain(silence(match release {
            Release::Active => 0,
            // Short of the unfinished-sentence timeout, so only the click sends it.
            Release::Held => 3000,
            Release::Automatic | Release::NoDraft => 6000,
        }))
        .flat_map(|s| ((s * 32767.0) as i16).to_le_bytes())
        .collect();
    std::fs::write(&speech, pcm).unwrap();
    let whisper = dir.path().join("whisper");
    std::fs::write(&whisper, format!("#!/bin/sh\necho '{transcript}'\n")).unwrap();
    std::fs::set_permissions(&whisper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut env = VoiceEnv {
        user_dir: dir.path().to_owned(),
        ..Default::default()
    };
    let stt = &mut env.voice.stt;
    stt.enabled = true;
    stt.backend = crate::config::voice::SttBackendChoice::WhisperCpp;
    stt.whisper_cpp_program = whisper;
    stt.whisper_cpp_model = Some(speech.clone());
    stt.capture = CaptureChoice::Command;
    stt.capture_command = vec![
        "/bin/sh".into(),
        "-c".into(),
        "cat \"$1\"; exec sleep 30".into(),
        "mic".into(),
        speech.display().to_string(),
    ];
    let (send, events) = mpsc::channel();
    let sink: EventSink = Arc::new(move |event| {
        if !matches!(event, ListenEvent::Level(_) | ListenEvent::Opened { .. })
            && (active || !matches!(event, ListenEvent::Preview { .. }))
        {
            let _ = send.send(event);
        }
    });
    let start = if matches!(release, Release::NoDraft) {
        Listener::start
    } else {
        Listener::start_preview
    };
    let listener = start(&env, Arc::default(), sink).unwrap();
    let next = || {
        events
            .recv_timeout(Duration::from_secs(4))
            .expect("speech settles before capture stalls")
    };
    assert!(matches!(next(), ListenEvent::Hearing { id: 1, .. }));
    if matches!(release, Release::NoDraft) {
        assert_eq!(next(), ListenEvent::Heard { id: 1 });
        assert_eq!(
            next(),
            ListenEvent::Transcript {
                id: 1,
                text: Ok(transcript.into())
            }
        );
        listener.stop();
        return;
    }
    let (token, text) = match (release, next()) {
        (
            Release::Active,
            ListenEvent::Preview {
                id: 1,
                token: Some(token),
                text,
            },
        ) => (token, text),
        (
            Release::Held | Release::Automatic,
            ListenEvent::Held {
                id: 1,
                draft: Some(pair),
            },
        ) => pair,
        _ => panic!("expected a token for the displayed draft"),
    };
    assert_eq!(text, transcript);
    if !matches!(release, Release::Automatic) {
        assert!(listener.send_held(token.clone()));
        let _ = listener.send_held(token);
    }
    assert_eq!(next(), ListenEvent::Heard { id: 1 });
    assert_eq!(
        next(),
        ListenEvent::Transcript {
            id: 1,
            text: Ok(transcript.into())
        }
    );
    listener.stop();
    assert_eq!(next(), ListenEvent::Closed { error: None });
}

/// DIAL_KWS_FIXTURE contains the pinned lib/ and model/ plus mono 16 kHz
/// signed little-endian PCM clips in the order below. No microphone needed.
#[test]
#[ignore = "requires local sherpa-onnx and synthesized speech fixtures"]
fn standby_keyword_audio() {
    let root = std::path::PathBuf::from(std::env::var_os("DIAL_KWS_FIXTURE").unwrap());
    let mut p = pipeline();
    p.enable_standby();
    p.detector = Some(super::super::keyword::Detector::open(&root).unwrap());
    // Hey Dial, Hey Dial show my calendar, Hey Daniel, Hey Dale, Hey Dial
    // (two more voices), Hey Dial stop, I said hey dial, Hey Companion.
    let mut fast = Vec::new();
    for (index, i) in [0, 1, 2, 3, 4, 5, 6, 7, 8, 0].into_iter().enumerate() {
        let gain = if index == 9 { 0.15 } else { 1.0 };
        let pcm = std::fs::read(root.join(format!("{i}.pcm"))).unwrap();
        let mut audio = silence(600);
        audio.extend(
            pcm.as_chunks::<2>()
                .0
                .iter()
                .map(|&b| gain * f32::from(i16::from_le_bytes(b)) / 32768.0),
        );
        audio.extend(silence(2100));
        let steps = run(&mut p, &audio, Gate::Open);
        let hits = steps.iter().filter(|s| matches!(s, Step::HeyDial)).count();
        assert_eq!(hits + utterances(&steps), 1, "clip {i}");
        if hits == 1 {
            fast.push(i);
        }
    }
    assert_eq!(fast, [0, 4, 5, 0]);
}

#[test]
#[ignore = "downloads pinned keyword model and runtime into a temporary home"]
fn standby_keyword_setup() {
    use crate::setup::deps::{Env, run};
    let home = tempfile::tempdir().unwrap();
    let env = Env::current(home.path());
    let cancel = AtomicBool::new(false);
    let root = run::install("hey-dial", &env, &cancel, &mut |_| {}).unwrap();
    assert_eq!(super::super::keyword::installed(home.path()), Some(root));
    assert!(super::super::kokoro::installed(home.path()).is_none());
}
