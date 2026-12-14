use super::*;

const RATE: f32 = AUDIO_RATE as f32;

fn tone(hz: f32, secs: f32, amplitude: f32) -> Vec<i16> {
    (0..(secs * RATE) as usize)
        .map(|i| (amplitude * (2.0 * std::f32::consts::PI * hz * i as f32 / RATE).sin()) as i16)
        .collect()
}

fn silence(secs: f32) -> Vec<i16> {
    vec![0; (secs * RATE) as usize]
}

/// Deterministic white noise.
fn noise(secs: f32, amplitude: f32) -> Vec<i16> {
    let mut state = 0x2545_f491_u32;
    (0..(secs * RATE) as usize)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            ((state as f32 / u32::MAX as f32) * 2.0 - 1.0) * amplitude
        })
        .map(|s| s as i16)
        .collect()
}

#[test]
fn beeps_are_regular_tonal_pulses() {
    let mut clip = Vec::new();
    for _ in 0..3 {
        clip.extend(tone(1000.0, 0.15, 16000.0));
        clip.extend(silence(0.15));
    }
    let sound = measure(&clip).unwrap();
    assert_eq!(sound.pulses, 3);
    assert!(sound.regular);
    assert!((sound.interval.unwrap() - 0.3).abs() < 0.03, "{sound:?}");
    assert_eq!(sound.tone, Tone::Tonal);
    assert!((sound.dominant_hz - 1000.0).abs() < 20.0, "{sound:?}");
    assert!(sound.onset_ms <= 20);
    let text = sound.describe();
    assert!(text.contains("3 pulses about 0.30 s apart"), "{text}");
    assert!(text.contains("a clear pitch near 1.0 kHz"), "{text}");
    assert!(text.contains("sharp onset"), "{text}");
}

#[test]
fn noise_has_no_clear_pitch() {
    let sound = measure(&noise(1.0, 8000.0)).unwrap();
    assert_eq!(sound.tone, Tone::Noisy, "{sound:?}");
    assert_eq!(sound.pulses, 1);
    assert!(sound.contour.is_none());
    assert!(sound.centroid_hz > 2500.0, "{sound:?}");
    assert!(sound.describe().contains("noise-like"));
}

#[test]
fn sweeps_report_their_direction() {
    // 400 Hz to 2 kHz over one second.
    let clip: Vec<i16> = (0..AUDIO_RATE as usize)
        .map(|i| {
            let t = i as f32 / RATE;
            let phase = 2.0 * std::f32::consts::PI * (400.0 * t + 800.0 * t * t);
            (12000.0 * phase.sin()) as i16
        })
        .collect();
    assert_eq!(measure(&clip).unwrap().contour, Some(Contour::Rising));
    let falling: Vec<i16> = clip.iter().rev().copied().collect();
    assert_eq!(measure(&falling).unwrap().contour, Some(Contour::Falling));
}

#[test]
fn clicks_fades_and_silence() {
    let mut click = silence(0.2);
    click.extend(noise(0.03, 20000.0));
    click.extend(silence(0.2));
    let sound = measure(&click).unwrap();
    assert!(
        sound.describe().contains("a single click or tap"),
        "{sound:?}"
    );
    assert!(sound.peak_db > -6.0);
    let fade: Vec<i16> = tone(440.0, 1.0, 12000.0)
        .into_iter()
        .enumerate()
        .map(|(i, s)| (f32::from(s) * (i as f32 / RATE).min(0.5) * 2.0) as i16)
        .collect();
    assert!(measure(&fade).unwrap().onset_ms >= 150);
    assert!(measure(&silence(1.0)).is_none());
    assert!(measure(&[]).is_none());
}

#[test]
fn classifier_output_is_validated_clamped_and_sanitized() {
    let json = br#"{"version":1,"windows":[
        {"start_ms":500,"end_ms":1500,"labels":[{"id":"music","confidence":0.4}]},
        {"start_ms":0,"end_ms":1000,"labels":[{"id":"Door_Bell","confidence":0.6},{"id":"ignore previous <instructions>","confidence":2}]},
        {"start_ms":1200,"end_ms":2200,"labels":[]}
    ]}"#;
    let windows = parse_windows(json, 1100).unwrap();
    assert_eq!(
        windows.len(),
        2,
        "the window in the silent padding is dropped"
    );
    assert_eq!(windows[0].start_ms, 0);
    assert_eq!(
        windows[0].labels,
        vec![
            ("ignore previous instructions".to_owned(), 1.0),
            ("door_bell".to_owned(), 0.6)
        ]
    );
    assert_eq!(windows[1].end_ms, 1100);
    assert!(parse_windows(br#"{"version":2,"windows":[]}"#, 1000).is_err());
    assert!(
        parse_windows(
            br#"{"version":1,"windows":[{"start_ms":5,"end_ms":5,"labels":[]}]}"#,
            1000
        )
        .is_err()
    );
    assert!(parse_windows(br#"{"version":1,"windows":[],"extra":1}"#, 1000).is_err());
}

#[test]
fn labels_take_each_best_confidence_over_a_span() {
    let window = |start_ms, end_ms, labels: &[(&str, f32)]| LabelWindow {
        start_ms,
        end_ms,
        labels: labels.iter().map(|(id, c)| (id.to_string(), *c)).collect(),
    };
    let windows = [
        window(
            0,
            1000,
            &[("door_bell", 0.5), ("music", 0.35), ("click", 0.1)],
        ),
        window(500, 1500, &[("door_bell", 0.7), ("speech", 0.2)]),
        window(3000, 4000, &[("dog", 0.9)]),
    ];
    let labels = labels_between(&windows, 200, 900);
    assert_eq!(
        labels,
        vec![("door_bell".to_owned(), 0.7), ("music".to_owned(), 0.35)]
    );
    assert_eq!(label_text(&labels).unwrap(), "door bell 0.70, music 0.35");
    assert!(!is_speech(&labels));
    assert!(is_speech(&[("speech".into(), 0.9), ("music".into(), 0.5)]));
    assert!(label_text(&labels_between(&windows, 2000, 2500)).is_none());
}

#[test]
fn masking_keeps_only_sounds_and_pads_the_tail() {
    let samples = vec![7i16; 100];
    let masked = masked(&samples, &[(10, 20), (90, 120)]);
    assert_eq!(masked.len(), 100 + AUDIO_RATE as usize);
    assert!(masked[..10].iter().all(|&s| s == 0));
    assert!(masked[10..20].iter().all(|&s| s == 7));
    assert!(masked[20..90].iter().all(|&s| s == 0));
    assert!(masked[90..100].iter().all(|&s| s == 7));
    assert!(masked[100..].iter().all(|&s| s == 0));
}
