use super::*;

fn solid(value: u8) -> RgbaImage {
    RgbaImage::from_pixel(64, 36, image::Rgba([value, value, value, 255]))
}

fn frame(at_secs: u64, value: u8) -> Frame {
    Frame::encode(
        SystemTime::UNIX_EPOCH + Duration::from_secs(at_secs),
        &solid(value),
    )
    .unwrap()
}

fn local(seconds: u64) -> Buffer {
    let buffer = Buffer {
        state: Mutex::new(State::default()),
    };
    buffer.set_recording(true, seconds);
    buffer
}

#[test]
fn history_drops_frames_older_than_the_configured_length() {
    let buffer = local(10);
    for at in 0..30 {
        buffer.push(frame(at, (at * 8) as u8));
    }
    let status = buffer.status();
    assert_eq!(status.frames, 11);
    assert_eq!(status.span_secs, 10);
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(29);
    assert_eq!(buffer.last(3, now).len(), 4);
}

#[test]
fn stopping_clears_frames_and_ignores_later_pushes() {
    let buffer = local(60);
    buffer.push(frame(1, 10));
    buffer.set_error("denied");
    buffer.set_recording(false, 60);
    buffer.push(frame(2, 10));
    assert_eq!(
        buffer.status(),
        Status {
            seconds: 60,
            ..Status::default()
        }
    );
}

#[test]
fn large_captures_are_scaled_to_the_stored_edge() {
    let big = RgbaImage::from_pixel(3200, 1800, image::Rgba([1, 2, 3, 255]));
    let frame = Frame::encode(SystemTime::now(), &big).unwrap();
    assert_eq!((frame.width, frame.height), (MAX_EDGE, 900));
    assert!(frame.jpeg.starts_with(&[0xFF, 0xD8]));
}

#[test]
fn pick_skips_repeats_and_keeps_the_newest_frame() {
    let frames: Vec<Frame> = [10, 10, 10, 200, 200, 90, 90]
        .iter()
        .enumerate()
        .map(|(i, v)| frame(i as u64, *v))
        .collect();
    let chosen: Vec<u64> = pick(&frames, 9)
        .iter()
        .map(|f| {
            f.at.duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_secs()
        })
        .collect();
    assert_eq!(chosen, vec![0, 3, 5, 6]);
    let many: Vec<Frame> = (0..40).map(|i| frame(i, (i * 6) as u8)).collect();
    let chosen = pick(&many, 9);
    assert_eq!(chosen.len(), 9);
    assert_eq!(chosen.last().unwrap().at, many.last().unwrap().at);
}

#[test]
fn views_parse_and_reject_unknown_targets() {
    assert!(is_target("sys://screen"));
    assert!(is_target("sys://screen/ago/5"));
    assert!(!is_target("sys://screens"));
    assert!(matches!(view("sys://screen/last/30"), Ok(View::Last(30))));
    assert!(matches!(view("sys://screen/ago/5"), Ok(View::Ago(5))));
    assert!(
        view("sys://screen/ago/x")
            .unwrap_err()
            .contains("whole number")
    );
    assert!(view("sys://screen/nope").unwrap_err().contains("Views:"));
}

#[test]
fn audio_is_kept_only_while_on_and_capped_to_the_history() {
    let buffer = local(10);
    buffer.push_audio(&[1; 1600]);
    assert!(buffer.audio_clip(10, SystemTime::now()).is_none());
    buffer.set_audio(true);
    let rate = AUDIO_RATE as usize;
    for _ in 0..15 {
        buffer.push_audio(&vec![7; rate]);
    }
    let status = buffer.status();
    assert!(status.audio);
    assert_eq!(status.audio_secs, 10);
    let now = buffer.lock().audio.end.unwrap();
    let (clip, _) = buffer.audio_clip(3, now).unwrap();
    assert_eq!(clip.len(), 3 * rate);
    buffer.set_audio_error("no tool");
    assert_eq!(buffer.status().audio_error.as_deref(), Some("no tool"));
    buffer.push_audio(&[1; 16]);
    assert_eq!(
        buffer.status().audio_error,
        None,
        "audio arriving clears the error"
    );
    buffer.set_audio(false);
    assert!(buffer.audio_clip(10, SystemTime::now()).is_none());
    buffer.set_audio(true);
    buffer.push_audio(&[1; 16]);
    buffer.set_recording(false, 10);
    assert!(
        !buffer.status().audio,
        "stopping the replay stops its audio"
    );
    buffer.set_audio(true);
    assert!(
        !buffer.status().audio,
        "audio cannot run without the replay"
    );
}

#[test]
fn microphone_is_opt_in_and_cleared_independently() {
    let buffer = local(10);
    let now = SystemTime::now();
    buffer.push_microphone(&[400; 1600]);
    assert!(!buffer.status().microphone);
    assert!(buffer.audio_clip(10, now).is_none());

    buffer.set_microphone(true);
    buffer.set_microphone_error("permission denied");
    assert_eq!(
        buffer.status().microphone_error.as_deref(),
        Some("permission denied")
    );
    let rate = AUDIO_RATE as usize;
    buffer.push_microphone(&vec![400; 11 * rate]);
    let status = buffer.status();
    assert!(status.microphone);
    assert!(!status.audio);
    assert_eq!(status.microphone_secs, 10);
    assert_eq!(status.microphone_error, None);
    let now = buffer.lock().microphone.end.unwrap();
    let (clip, _) = buffer.audio_clip(1, now).unwrap();
    assert_eq!(clip, vec![400; rate]);
    assert!(buffer.audio_clip(1, now + Duration::from_secs(2)).is_none());

    buffer.set_audio(true);
    buffer.push_audio(&[7; 16]);
    buffer.set_microphone(false);
    buffer.push_microphone(&[800; 16]);
    buffer.set_microphone(true);
    let (clip, _) = buffer.audio_clip(10, SystemTime::now()).unwrap();
    assert_eq!(clip, vec![7; 16]);
    buffer.push_microphone(&[800; 16]);
    buffer.set_recording(false, 10);
    buffer.set_microphone(true);
    assert!(!buffer.status().microphone);
    assert!(buffer.audio_clip(10, SystemTime::now()).is_none());
}

#[test]
fn mix_aligns_tracks_and_saturates_overlap() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10);
    let before = now - Duration::from_micros(125); // two samples at 16 kHz
    let (samples, end) = mix_audio((vec![5, 30000, 9], before), (vec![5000, 10, 11, 12], now));
    assert_eq!(samples, vec![5, i16::MAX, 19, 11, 12]);
    assert_eq!(end, now);
}

#[test]
fn mixed_replay_audio_is_encoded_as_mono_pcm() {
    let buffer = local(10);
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10);
    let rate = AUDIO_RATE as usize;
    buffer.set_audio(true);
    buffer.set_microphone(true);
    {
        let mut state = buffer.lock();
        state.audio.push(&vec![-1000; rate], now, rate);
        state.microphone.push(&vec![-2000; rate], now, rate);
    }
    let (clip, _) = buffer.audio_clip(1, now).unwrap();
    let (wav, seconds) = encode_replay_audio(&clip);
    assert_eq!(seconds, 1);
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(&wav[22..24], &1u16.to_le_bytes());
    assert_eq!(&wav[24..28], &AUDIO_RATE.to_le_bytes());
    assert_eq!(wav[44..], (-3000i16).to_le_bytes().repeat(rate));
}

#[test]
fn audible_chunks_skip_silence_and_label_time_before_now() {
    let rate = AUDIO_RATE as usize;
    // 70 s: 10 s loud, 30 s silent, 30 s loud; ends 5 s before "now".
    let mut clip = vec![8000i16; 10 * rate];
    clip.extend(vec![0; 30 * rate]);
    clip.extend(vec![8000; 30 * rate]);
    let end = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
    let now = end + Duration::from_secs(5);
    let ranges: Vec<(u64, u64)> = audible_chunks(&clip, end, now)
        .into_iter()
        .map(|chunk| {
            assert!(!chunk.samples.is_empty());
            (chunk.from.as_secs(), chunk.to.as_secs())
        })
        .collect();
    assert_eq!(ranges, vec![(75, 65), (35, 5)]);
    assert_eq!(speech_clock(Duration::from_millis(75_200)), "-1:15.2");
}

#[test]
fn replay_timeline_preserves_overlapping_sources_and_screen_time() {
    let buffer = local(10);
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(50);
    let rate = AUDIO_RATE as usize;
    buffer.set_audio(true);
    buffer.set_microphone(true);
    {
        let mut state = buffer.lock();
        state.audio.push(&vec![4000; 3 * rate], now, 10 * rate);
        let mut mic = vec![8000; rate];
        mic.extend(vec![0; rate]);
        mic.extend(vec![8000; rate]);
        state
            .microphone
            .push(&mic, now - Duration::from_millis(500), 10 * rate);
    }
    buffer.push(frame(47, 20));
    let frames = buffer.last(3, now);
    assert_eq!(ago_label(frames[0].at, now), (3, "-0:03".into()));
    let tracks = tracks_between(&buffer, now - Duration::from_secs(3), now);
    let text = format_timeline(
        &tracks,
        now,
        |_| None,
        |samples| {
            // Phrases carry a little quiet padding; the sound itself must come from one track only.
            let sound: Vec<f32> = samples.iter().copied().filter(|&s| s != 0.0).collect();
            assert!(sound.iter().all(|&sample| sample == sound[0]));
            match sound[0] * 32768.0 {
                8000.0 => "a mic phrase".into(),
                4000.0 => "computer playback".into(),
                _ => panic!("tracks were mixed"),
            }
        },
    );
    assert_eq!(
        text.lines().skip(1).collect::<Vec<_>>(),
        [
            "[-0:03.0 .. -0:02.5] Your mic (anchor 47250): a mic phrase",
            "[-0:03.0 .. -0:00.0] System audio (anchor 48500): computer playback",
            "[-0:01.5 .. -0:00.5] Your mic (anchor 49000): a mic phrase",
        ]
    );
    buffer.set_microphone(false);
    let tracks = tracks_between(&buffer, now - Duration::from_secs(3), now);
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].label, "System audio");
}

#[test]
fn anchored_audio_does_not_include_later_playback() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10);
    let mut track = AudioTrack {
        on: true,
        ..Default::default()
    };
    let rate = AUDIO_RATE as usize;
    let mut samples = vec![9; 2 * rate];
    samples.extend(vec![11; rate]);
    track.push(&samples, now, 10 * rate);
    let until = now - Duration::from_secs(1);
    let (clip, end) = track.clip(until - Duration::from_secs(1), until).unwrap();
    assert_eq!(end, until);
    assert_eq!(clip, vec![9; rate]);
    assert!(track.clip(now, now).is_none());
}

#[test]
fn replay_anchors_parse_without_using_relative_time() {
    assert!(matches!(view("sys://screen/at/47250"), Ok(View::At(47250))));
    assert!(matches!(
        view("sys://screen/around/48500"),
        Ok(View::Around(48500))
    ));
    assert!(matches!(
        view("sys://screen/ocr/47250"),
        Ok(View::Ocr(47250))
    ));
    assert!(matches!(
        view("sys://screen/speakers/10"),
        Ok(View::Speakers(10))
    ));
    assert!(crate::tools::media_read_needs_approval(
        "sys://screen/ocr/47250"
    ));
    assert!(crate::tools::media_read_needs_approval(
        "sys://screen/speakers/10"
    ));
    assert!(!crate::tools::media_read_needs_approval(
        "sys://screen/around/48500"
    ));
}

#[test]
fn focus_changes_survive_visual_deduplication() {
    let frames = [frame(47, 20), frame(48, 20), frame(49, 20), frame(50, 20)];
    let mut frames = frames;
    frames[0].focus = FocusContext::new(Some("Browser"), Some("Docs"), None);
    frames[1].focus = frames[0].focus.clone();
    frames[2].focus = FocusContext::new(Some("Browser"), Some("Settings"), None);
    let now = frames[3].at;
    let focus = focus_changes(&frames, now);
    assert_eq!(
        focus.lines().collect::<Vec<_>>(),
        [
            "[-0:03] app: \"Browser\"; window: \"Docs\" (anchor 47000)",
            "[-0:01] app: \"Browser\"; window: \"Settings\" (anchor 49000)",
            "[-0:00] focus unavailable (anchor 50000)",
        ]
    );
    assert_eq!(
        pick(&frames, 9)
            .iter()
            .map(|f| timestamp(f.at))
            .collect::<Vec<_>>(),
        [47000, 49000, 50000]
    );
}

#[test]
fn anonymous_speaker_ranges_keep_overlap_and_share_replay_anchors() {
    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(47);
    let now = start + Duration::from_secs(3);
    let turns = [
        diarization::SpeakerTurn {
            start_ms: 0,
            end_ms: 2000,
            speaker: 1,
        },
        diarization::SpeakerTurn {
            start_ms: 1000,
            end_ms: 3000,
            speaker: 2,
        },
    ];
    assert_eq!(
        format_speaker_turns(&turns, start, now)
            .lines()
            .skip(1)
            .collect::<Vec<_>>(),
        [
            "[-0:03.0 .. -0:01.0] System audio / Speaker 1 (anchor 48000)",
            "[-0:02.0 .. -0:00.0] System audio / Speaker 2 (anchor 49000)",
        ]
    );
}

#[test]
fn identical_frames_share_bytes_and_old_history_is_thinned() {
    let buffer = local(120);
    buffer.set_rate(4);
    assert_eq!(buffer.frame_interval(), Duration::from_millis(250));
    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
    // 100 s at 4 fps of a still screen, then a changed frame.
    for i in 0..400u64 {
        let mut f = frame(0, 50);
        f.at = start + Duration::from_millis(i * 250);
        buffer.push(f);
    }
    let state = buffer.lock();
    let frames = &state.frames;
    assert!(
        frames.iter().all(|f| Arc::ptr_eq(&f.jpeg, &frames[0].jpeg)),
        "a still screen is stored once"
    );
    assert!(
        frames
            .iter()
            .all(|f| Arc::ptr_eq(&f.thumb, &frames[0].thumb))
    );
    assert_eq!(state.frame_bytes, frames[0].jpeg.len());
    let newest = frames.back().unwrap().at;
    let dense = frames
        .iter()
        .filter(|f| newest.duration_since(f.at).unwrap() <= DENSE)
        .count();
    assert_eq!(dense, 241, "the last minute keeps every frame");
    let old: Vec<_> = frames
        .iter()
        .filter(|f| newest.duration_since(f.at).unwrap() > DENSE)
        .collect();
    assert!(
        (39..=41).contains(&old.len()),
        "older history is about one frame a second, got {}",
        old.len()
    );
    assert!(
        old.windows(2)
            .all(|w| w[1].at.duration_since(w[0].at).unwrap() >= THIN_GAP)
    );
}

#[test]
fn jpeg_budget_tracks_shared_runs_across_thinning_expiry_and_restart() {
    let buffer = local(61);
    let a = frame(0, 10);
    let mut b = frame(0, 90);
    let mut repeated = a.clone();
    b.at += Duration::from_millis(250);
    repeated.at += Duration::from_secs(1);
    buffer.push(a.clone());
    buffer.push(b.clone());
    buffer.push(repeated);
    assert_eq!(buffer.lock().frame_bytes, 2 * a.jpeg.len() + b.jpeg.len());

    // Thinning drops B between two samples backed by the same allocation.
    buffer.push(frame(61, 10));
    assert_eq!(buffer.lock().frame_bytes, a.jpeg.len());
    buffer.push(frame(62, 90));
    assert_eq!(buffer.lock().frame_bytes, a.jpeg.len() + b.jpeg.len());
    buffer.set_recording(true, 0);
    assert_eq!(buffer.lock().frame_bytes, b.jpeg.len());
    buffer.set_recording(false, 0);
    buffer.set_recording(true, 61);
    buffer.push(a.clone());
    assert_eq!(buffer.lock().frame_bytes, a.jpeg.len());
}

#[test]
fn thinning_keeps_focus_changes() {
    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
    let mut frames: VecDeque<Frame> = (0..8u64)
        .map(|i| {
            let mut f = frame(0, 50);
            f.at = start + Duration::from_millis(i * 250);
            f
        })
        .collect();
    frames[2].focus = FocusContext::new(Some("Mail"), None, None);
    frames[3].focus = frames[2].focus.clone();
    let buffer = local(120);
    for frame in frames {
        buffer.push(frame);
    }
    let mut state = buffer.lock();
    thin(&mut state, Some(start + Duration::from_secs(10)));
    let kept: Vec<u128> = state
        .frames
        .iter()
        .map(|f| timestamp(f.at) - timestamp(start))
        .collect();
    // 0 kept; 500 (focus change) kept; 1000 focus back to none: kept; 1750 is 750 ms later: dropped.
    assert_eq!(kept, vec![0, 500, 1000]);
}

#[test]
fn pick_keeps_a_brief_change_between_even_samples() {
    // 60 frames creeping by 4 levels each, plus one frame that is completely different.
    let mut frames: Vec<Frame> = (0..60u64).map(|i| frame(i, (i * 4) as u8)).collect();
    frames[37] = frame(37, 255);
    frames[37].thumb = vec![0u8; (THUMB * THUMB) as usize].into();
    let chosen = pick(&frames, 9);
    assert_eq!(chosen.len(), 9);
    assert!(
        chosen.iter().any(|f| f.at == frames[37].at),
        "the flash is kept"
    );
    assert_eq!(chosen[0].at, frames[0].at);
    assert_eq!(chosen.last().unwrap().at, frames[59].at);
    assert!(chosen.windows(2).all(|w| w[0].at < w[1].at));
}

#[test]
fn changed_regions_outline_separate_areas() {
    let before = RgbImage::from_pixel(320, 180, image::Rgb([20, 20, 20]));
    let mut after = before.clone();
    for y in 10..40 {
        for x in 250..310 {
            after.put_pixel(x, y, image::Rgb([240, 240, 240]));
        }
    }
    for y in 150..160 {
        for x in 20..60 {
            after.put_pixel(x, y, image::Rgb([200, 30, 30]));
        }
    }
    let change = changed_regions(&before, &after);
    assert!(!change.whole);
    assert_eq!(change.regions.len(), 2);
    let (left, top, right, bottom) = change.regions[0];
    assert!(left <= 250 && top <= 10 && right >= 310 && bottom >= 40);
    let text = change.describe(320, 180);
    assert!(
        text.contains("top right") && text.contains("bottom left"),
        "{text}"
    );
    assert_eq!(
        changed_regions(&before, &before).describe(320, 180),
        "no clear visible change (small or sub-pixel)"
    );
    let flipped = RgbImage::from_pixel(320, 180, image::Rgb([230, 230, 230]));
    assert!(changed_regions(&before, &flipped).whole);
}

#[test]
fn burst_view_parses() {
    assert!(matches!(
        view("sys://screen/burst/47250"),
        Ok(View::Burst(47250))
    ));
    assert!(!crate::tools::media_read_needs_approval(
        "sys://screen/burst/47250"
    ));
}

#[test]
fn phrases_keep_short_pauses_and_skip_blips() {
    let rate = AUDIO_RATE as usize;
    let block = rate / 10;
    // A word, a 500 ms pause, another word; then 2 s quiet, a 100 ms click, 2 s quiet.
    let mut clip = vec![6000i16; 8 * block];
    clip.extend(vec![0; 5 * block]);
    clip.extend(vec![6000; 6 * block]);
    clip.extend(vec![0; 20 * block]);
    clip.extend(vec![9000; block]);
    clip.extend(vec![0; 20 * block]);
    let end = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
    let chunks = audible_chunks(&clip, end, end);
    assert_eq!(chunks.len(), 2, "one phrase and the click");
    assert_eq!(chunks[1].voiced, 1, "the click is too brief to be speech");
    assert!(chunks[0].voiced >= MIN_VOICED_BLOCKS);
    let chunk = &chunks[0];
    assert_eq!(chunk.from - chunk.to, Duration::from_millis(1900));
    // Quiet padding reaches the recognizer after the phrase (it starts at the clip's first sample).
    assert_eq!(chunk.samples.len(), 21 * block);
}

#[test]
fn steady_hum_is_not_speech_but_constant_talk_is() {
    let rate = AUDIO_RATE as usize;
    let block = rate / 10;
    let end = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
    // Hum at about -40 dBFS with one loud phrase.
    let mut clip = vec![300i16; 30 * block];
    clip.extend(vec![8000; 10 * block]);
    clip.extend(vec![300; 30 * block]);
    let chunks = audible_chunks(&clip, end, end);
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].from - chunks[0].to, Duration::from_secs(1));
    // Sound from start to end still counts.
    let loud = vec![5000i16; 50 * block];
    assert_eq!(audible_chunks(&loud, end, end).len(), 1);
}

#[test]
fn transcripts_flag_stock_phrases_loops_and_echo() {
    assert_eq!(
        tidy_transcript("Thank you.", 0.8),
        "(short sound; recognizer guessed \"Thank you.\", likely not speech)"
    );
    assert_eq!(tidy_transcript("Thank you.", 6.0), "Thank you.");
    assert_eq!(
        tidy_transcript(
            "Deploy it now. Deploy it now. Deploy it now. Deploy it now.",
            9.0
        ),
        "Deploy it now. (recognizer repeated this 3 more times; likely a loop)"
    );
    assert_eq!(
        tidy_transcript("Yes. Yes. Okay then.", 3.0),
        "Yes. Yes. Okay then."
    );
    assert!(echoes(
        "the build failed on step three",
        "So the build failed on step three, again."
    ));
    assert!(!echoes("can you hear me", "the build failed on step three"));
    assert!(!echoes("yes", "yes"));
}

#[test]
fn mic_echo_of_system_audio_is_labelled() {
    let buffer = local(10);
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(50);
    let rate = AUDIO_RATE as usize;
    buffer.set_audio(true);
    buffer.set_microphone(true);
    {
        let mut state = buffer.lock();
        state.audio.push(&vec![4000; 2 * rate], now, 10 * rate);
        state.microphone.push(&vec![8000; 2 * rate], now, 10 * rate);
    }
    let tracks = tracks_between(&buffer, now - Duration::from_secs(3), now);
    let text = format_timeline(
        &tracks,
        now,
        |_| None,
        |samples| {
            if samples.iter().any(|&s| s * 32768.0 == 8000.0) {
                "the meeting starts at noon".into()
            } else {
                "The meeting starts at noon.".into()
            }
        },
    );
    let mic = text.lines().find(|l| l.contains("Your mic")).unwrap();
    assert!(
        mic.contains("likely the speakers' sound picked up by the mic"),
        "{mic}"
    );
    let system = text.lines().find(|l| l.contains("System audio (")).unwrap();
    assert!(!system.contains("picked up"), "{system}");
}

#[test]
fn classified_sounds_are_named_not_transcribed() {
    let buffer = local(30);
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
    let rate = AUDIO_RATE as usize;
    buffer.set_audio(true);
    {
        // 1 s chime (4000), 3 s quiet, 2 s speech (8000), 3 s quiet, a 100 ms click (9000).
        let mut clip = vec![4000i16; rate];
        clip.extend(vec![0; 3 * rate]);
        clip.extend(vec![8000; 2 * rate]);
        clip.extend(vec![0; 3 * rate]);
        clip.extend(vec![9000; rate / 10]);
        clip.extend(vec![0; rate]);
        buffer.lock().audio.push(&clip, now, 30 * rate);
    }
    let tracks = tracks_between(&buffer, now - Duration::from_secs(20), now);
    let mut classified = 0;
    let mut recognized = Vec::new();
    let text = format_timeline(
        &tracks,
        now,
        |samples| {
            classified += 1;
            // Only the sounds reach the classifier; everything else is silenced, and a
            // second of silence is appended.
            assert_eq!(samples.len(), 101 * rate / 10 + rate);
            let ms = |index: usize| index as u64 * 1000 / rate as u64;
            let window = |start: usize, end: usize, labels: &[(&str, f32)]| sound::LabelWindow {
                start_ms: ms(start),
                end_ms: ms(end),
                labels: labels.iter().map(|(id, c)| (id.to_string(), *c)).collect(),
            };
            Some(Ok(vec![
                window(0, rate, &[("door_bell", 0.81), ("music", 0.45)]),
                window(4 * rate, 6 * rate, &[("speech", 0.95), ("music", 0.5)]),
            ]))
        },
        |samples| {
            recognized.push(samples.len());
            "the build is green".into()
        },
    );
    assert_eq!(classified, 1, "one classifier run per track");
    assert_eq!(
        recognized.len(),
        1,
        "only speech reaches the recognizer: {text}"
    );
    let lines: Vec<_> = text.lines().filter(|l| l.starts_with('[')).collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert!(
        lines[0].contains("(sound: door bell 0.81, music 0.45; 1.0 s; one continuous sound"),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].ends_with("the build is green (also heard: music 0.50)"),
        "{}",
        lines[1]
    );
    assert!(
        lines[2].contains("(sound: no confident label; 0.1 s; a single click or tap"),
        "{}",
        lines[2]
    );
    assert!(text.contains("Sound names come from"), "{text}");

    // Without a classifier the click is still listed, measured, and never transcribed.
    let mut recognized = 0;
    let text = format_timeline(
        &tracks,
        now,
        |_| None,
        |_| {
            recognized += 1;
            "(sound, no speech)".into()
        },
    );
    assert_eq!(recognized, 2, "{text}");
    assert!(
        text.contains("(sound: unclassified; 0.1 s; a single click or tap"),
        "{text}"
    );
    assert!(
        text.contains("(sound, no speech; 1.0 s; one continuous sound"),
        "{text}"
    );
    assert!(text.contains("No sound classifier ran here"), "{text}");
}

#[test]
fn sound_view_is_parsed_and_needs_approval() {
    assert!(matches!(
        view("sys://screen/sound/1234"),
        Ok(View::Sound(1234))
    ));
    assert!(needs_approval("sys://screen/sound/1234"));
    assert!(!needs_approval("sys://screen/burst/1234"));
}
