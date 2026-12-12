use super::{frame_bytes, pixel_dimensions, unpremultiply};

#[test]
fn computer_rgba_preserves_opacity_and_unpremultiplies_transparent_edges() {
    let mut pixels = [12, 34, 56, 255, 64, 32, 0, 128, 9, 8, 7, 0, 255, 0, 0, 1];
    unpremultiply(&mut pixels);
    assert_eq!(
        pixels,
        [12, 34, 56, 255, 128, 64, 0, 128, 0, 0, 0, 0, 255, 0, 0, 1]
    );
}

#[test]
fn computer_hidpi_dimensions_round_outward_and_reject_invalid_or_oversized_frames() {
    assert_eq!(pixel_dimensions(500.25, 336.0, 2.0).unwrap(), (1001, 672));
    for (width, height, scale) in [
        (0.0, 1.0, 1.0),
        (1.0, 1.0, f64::NAN),
        (1.0, 1.0, 0.0),
        (1e9, 1e9, 2.0),
    ] {
        assert!(pixel_dimensions(width, height, scale).is_err());
    }
    assert!(frame_bytes(0, 10).is_err());
    assert!(frame_bytes(u32::MAX, u32::MAX).is_err());
}

#[test]
fn built_in_sound_classifier_labels_a_real_clip() {
    // Three 1 kHz beeps and half a second of quiet: not speech.
    let rate = 16_000usize;
    let mut clip = Vec::new();
    for _ in 0..3 {
        clip.extend((0..rate * 15 / 100).map(|i| {
            (16000.0 * (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / rate as f32).sin()) as i16
        }));
        clip.extend(std::iter::repeat_n(0i16, rate * 15 / 100));
    }
    clip.extend(std::iter::repeat_n(0i16, rate / 2));
    let duration_ms = (clip.len() * 1000 / rate) as u64;
    let windows = match super::classify_sound(&clip) {
        Ok(windows) => windows,
        Err(error) if error.contains("macOS 14") => return,
        Err(error) => panic!("{error}"),
    };
    assert!(!windows.is_empty());
    assert!(
        windows
            .iter()
            .all(|w| w.start_ms < w.end_ms && w.end_ms <= duration_ms)
    );
    assert!(windows.iter().any(|w| !w.labels.is_empty()));
    assert!(
        windows
            .iter()
            .all(|w| w.labels.first().is_none_or(|(id, _)| id != "speech")),
        "{windows:?}"
    );
}
