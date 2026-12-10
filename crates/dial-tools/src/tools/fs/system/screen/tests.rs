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
    let text = format_timeline(&tracks, now, |samples| {
        assert!(samples.iter().all(|&sample| sample == samples[0]));
        match samples[0] * 32768.0 {
            8000.0 => "a mic phrase".into(),
            4000.0 => "computer playback".into(),
            _ => panic!("tracks were mixed"),
        }
    });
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
