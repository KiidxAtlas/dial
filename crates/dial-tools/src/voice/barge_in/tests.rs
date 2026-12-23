use super::*;
use crate::voice::wav;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};

type Chunk = Result<Vec<f32>, String>;

/// Feed queued microphone chunks to an onset detector until playback ends or is cancelled,
/// as the listener does while our audio plays.
fn detect(
    rx: &mpsc::Receiver<Chunk>,
    playback_ended: &AtomicBool,
    cancel: &AtomicBool,
    mut gate: impl FnMut() -> (f32, bool),
) -> Option<(Vec<f32>, BargeTrigger)> {
    let mut onset = Onset::new();
    while !cancel.load(Ordering::SeqCst) && !playback_ended.load(Ordering::SeqCst) {
        let Ok(Ok(samples)) = rx.try_recv() else {
            break;
        };
        let (threshold, voice) = gate();
        if let Some(found) = onset.push(&samples, threshold, voice) {
            return Some(found);
        }
    }
    None
}

#[test]
fn playback_echo_and_short_bursts_do_not_confirm() {
    let mut onset = Onset::new();
    for _ in 0..60 {
        assert!(onset.push(&[0.13; FRAME], 0.165, true).is_none());
    }
    for _ in 0..8 {
        assert!(onset.push(&[0.40; FRAME], 0.165, true).is_none());
    }
    for _ in 0..4 {
        assert!(onset.push(&[0.0; FRAME], 0.165, true).is_none());
    }
    for _ in 0..8 {
        assert!(onset.push(&[0.40; FRAME], 0.165, true).is_none());
    }
}

#[test]
fn native_echo_gate_and_pre_roll_keep_the_first_word_and_the_chunk_tail() {
    let (send, rx) = mpsc::channel();
    let mut samples = vec![0.07; FRAME * 14];
    samples[FRAME * 5] = 0.019; // an identifiable sample preceding confirmation
    send.send(Ok(samples.clone())).unwrap();
    let speech = vec![0.25; FRAME * 10 + 11];
    send.send(Ok(speech.clone())).unwrap();
    let mut frames = 0;
    let retained = detect(
        &rx,
        &AtomicBool::new(false),
        &AtomicBool::new(false),
        || {
            frames += 1;
            (0.012, frames > 1)
        },
    )
    .unwrap();
    samples.extend(speech);
    assert_eq!(retained.0, samples);
    assert_eq!(frames, 2);
    assert_eq!(retained.1.voiced_ms, 300);
    assert!((retained.1.rms - 0.25).abs() < 0.001 && retained.1.threshold == 0.012);
}

/// Deterministic white noise (a clatter, rustle or video hiss reaching the microphone).
fn noise(len: usize, amplitude: f32) -> Vec<f32> {
    let mut state = 0x2545_f491_u32;
    (0..len)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (f32::from((state >> 16) as u16) / 32768.0 - 1.0) * amplitude
        })
        .collect()
}

/// A voiced 150 Hz source with two harmonics and a syllable-rate (4 Hz) level contour.
fn voiced(len: usize) -> Vec<f32> {
    use std::f32::consts::TAU;
    (0..len)
        .map(|i| {
            let t = i as f32 / 16_000.0;
            let contour = 0.8 + 0.2 * (TAU * 4.0 * t).sin();
            let wave = (TAU * 150.0 * t).sin()
                + 0.5 * (TAU * 300.0 * t).sin()
                + 0.25 * (TAU * 450.0 * t).sin();
            0.45 * contour * wave
        })
        .collect()
}

#[test]
fn off_grid_echo_rejects_hum_but_keeps_quieter_double_talk() {
    let start = Instant::now();
    let played = noise(FRAME * 30, 0.65);
    let speech = voiced(FRAME * 12);
    let mut reference = Reference::default();
    reference.start(start);
    reference.append(&played, wav::SAMPLE_RATE);
    // Start partway through playback and move the path mid-clip (player stall).
    // Neither offset aligns to the old four-sample delay grid.
    for frame in 0..24 {
        let offset = frame * FRAME + if frame < 12 { 110 } else { 16 };
        let mut mic: Vec<_> = played[offset..offset + FRAME]
            .iter()
            .map(|x| 0.7 * x)
            .collect();
        for (i, sample) in mic.iter_mut().enumerate() {
            let n = frame * FRAME + i;
            *sample += match frame {
                0..=1 => 0.0,
                2..=11 => {
                    let hz = if frame < 7 { 50.0 } else { 60.0 };
                    0.06 * (std::f32::consts::TAU * hz * n as f32 / 16_000.0).sin()
                }
                _ => 0.25 * speech[n - FRAME * 12],
            };
        }
        let at = start + Duration::from_millis(150 + frame as u64 * 30);
        let threshold = reference.subtract(&mut mic, at).unwrap();
        if frame < 12 {
            assert!(
                wav::rms(&mic) < threshold,
                "echo or hum passed on frame {frame}"
            );
        } else {
            assert!(
                wav::rms(&mic) > threshold,
                "speech blocked on frame {frame}"
            );
            let near = &speech[(frame - 12) * FRAME..];
            for (sample, user) in mic.iter_mut().zip(near) {
                *sample -= 0.25 * user;
            }
            assert!(wav::rms(&mic) < 0.012, "speech distorted on frame {frame}");
        }
    }
}

fn monitor_chunks(chunks: Vec<Vec<f32>>) -> Option<(Vec<f32>, BargeTrigger)> {
    let (send, rx) = mpsc::channel();
    for chunk in chunks {
        send.send(Ok(chunk)).unwrap();
    }
    // Dropping the sender ends monitoring like the end of playback would.
    drop(send);
    detect(
        &rx,
        &AtomicBool::new(false),
        &AtomicBool::new(false),
        || (0.165, true),
    )
}

#[test]
fn a_loud_noise_burst_or_intermittent_taps_never_stop_playback() {
    // A second of loud broadband noise: well above the energy threshold for far longer than the
    // 300 ms confirmation window, but not speech. The monitor must let the reply play on.
    let burst = noise(FRAME * 34, 0.6);
    assert!(wav::rms(&burst) > 0.3);
    assert!(monitor_chunks(vec![vec![0.0; FRAME * 4], burst]).is_none());
    // Taps or clicks every other frame used to add up to a confirmation.
    let mut taps = Vec::new();
    for _ in 0..30 {
        taps.extend([0.4; FRAME]);
        taps.extend([0.0; FRAME]);
    }
    assert!(monitor_chunks(vec![taps]).is_none());
}

#[test]
fn sustained_speech_over_playback_confirms_with_its_level_and_pre_roll() {
    let mut mic = vec![0.0; FRAME * 6];
    mic.extend(voiced(FRAME * 20));
    let (pre_roll, trigger) = monitor_chunks(vec![mic.clone()]).expect("speech confirms");
    assert_eq!(trigger.voiced_ms, 300);
    assert!(trigger.rms > trigger.threshold, "{trigger:?}");
    assert!((trigger.threshold - 0.165).abs() < 0.0001);
    // The pre-roll keeps the quiet lead-in and the start of speech, and the unread chunk tail.
    assert_eq!(pre_roll, mic);
    // Speech interleaved with a fricative-like noise frame still confirms.
    let mut fricative = vec![0.0; FRAME * 2];
    fricative.extend(voiced(FRAME * 5));
    fricative.extend(noise(FRAME, 0.6));
    fricative.extend(voiced(FRAME * 6));
    assert!(monitor_chunks(vec![fricative]).is_some());
}

#[test]
fn remainder_stream_keeps_every_sample_and_reports_its_length() {
    use std::io::Cursor;
    // An odd-length remainder: whole frames plus a partial one at the end.
    let pcm = wav::encode_pcm16(&voiced(24_000 + 333), 24_000)[44..].to_vec();
    let meter = PlaybackEnvelope::default();
    let mut forwarded = Vec::new();
    let copied = copy_pcm(&mut Cursor::new(pcm.clone()), &mut forwarded, &meter).unwrap();
    assert_eq!(copied as usize, pcm.len());
    assert_eq!(forwarded, pcm);
    assert_eq!(meter.clip_samples(), Some((24_333, 24_000)));
    assert_eq!(meter.underruns(), 0);
    // A file clip reports its full length before it plays.
    let temp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(temp.path(), wav::encode_pcm16(&[0.1; 22_050 + 7], 22_050)).unwrap();
    let file = PlaybackEnvelope::default();
    file_envelope(temp.path(), &file);
    assert_eq!(file.clip_samples(), Some((22_057, 22_050)));
    // AIFF stores its rate as an 80-bit float.
    assert_eq!(
        aiff_rate([0x40, 0x0e, 0xac, 0x44, 0, 0, 0, 0, 0, 0]),
        44_100
    );
}

#[test]
fn pcm_reference_matches_file_and_stream_without_rewriting_bytes() {
    use std::io::{Cursor, Read};
    struct Fragmented(Cursor<Vec<u8>>);
    impl Read for Fragmented {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let cap = out.len().min(7);
            self.0.read(&mut out[..cap])
        }
    }
    let wav = wav::encode_pcm16(&[0.25; 1440], 24_000);
    let temp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(temp.path(), &wav).unwrap();
    let file = PlaybackEnvelope::default();
    file_envelope(temp.path(), &file);
    let stream = PlaybackEnvelope::default();
    let mut reader = Fragmented(Cursor::new(wav[44..].to_vec()));
    let mut forwarded = Vec::new();
    let copied = copy_pcm(&mut reader, &mut forwarded, &stream).unwrap();
    assert_eq!(copied as usize, wav.len() - 44);
    assert_eq!(forwarded, wav[44..]);
    assert_eq!(stream.clip_samples(), file.clip_samples());
    let start = Instant::now();
    file.start_reference(start);
    for reference in [&file, &stream] {
        let mut mic = [0.21; FRAME];
        assert!(
            reference
                .subtract_echo(&mut mic, start + Duration::from_millis(30))
                .is_some()
        );
        assert!(wav::rms(&mic) < 0.001);
    }
}

#[test]
fn say_aifc_pcm_is_a_playback_reference() {
    // `say` writes FORM/AIFC with twos (signed 16-bit big endian), not FORM/AIFF.
    let count = FRAME * 2;
    let mut file = b"FORM\0\0\0\0AIFCCOMM\0\0\0\x16\0\x01".to_vec();
    file.extend_from_slice(&(count as u32).to_be_bytes());
    file.extend_from_slice(&[0, 16, 0x40, 0x0c, 0xfa, 0, 0, 0, 0, 0, 0, 0]); // 16 kHz
    file.extend_from_slice(b"twosSSND");
    file.extend_from_slice(&(8 + 2 * count as u32).to_be_bytes());
    file.extend_from_slice(&[0; 8]); // no offset or blocking
    for _ in 0..count {
        file.extend_from_slice(&0x2000_i16.to_be_bytes());
    }
    let form_len = (file.len() - 8) as u32;
    file[4..8].copy_from_slice(&form_len.to_be_bytes());
    let temp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(temp.path(), file).unwrap();
    let envelope = PlaybackEnvelope::default();
    let start = Instant::now();
    envelope.start_reference(start);
    file_envelope(temp.path(), &envelope);
    assert_eq!(envelope.clip_samples(), Some((count as u64, 16_000)));
    let mut mic = [0.20; FRAME];
    assert!(
        envelope
            .subtract_echo(&mut mic, start + Duration::from_millis(30))
            .is_some()
    );
    assert!(wav::rms(&mic) < 0.001);
}

#[test]
fn ending_or_cancelling_playback_ignores_queued_microphone_audio() {
    for (ended, cancelled) in [(true, false), (false, true)] {
        let (send, rx) = mpsc::channel();
        send.send(Ok(vec![0.4; FRAME * 12])).unwrap();
        assert!(
            detect(
                &rx,
                &AtomicBool::new(ended),
                &AtomicBool::new(cancelled),
                || panic!("read after stop")
            )
            .is_none()
        );
    }
}

/// Live device check: the replacement for a Bluetooth headset mic is a real, named input.
#[cfg(all(feature = "voice", target_os = "macos"))]
#[test]
fn bluetooth_headset_mic_is_replaced_by_a_named_input() {
    match macos::monitor_input() {
        macos::MonitorInput::Other(name) => {
            eprintln!("monitor input: {name}");
            assert!(!name.trim().is_empty());
        }
        macos::MonitorInput::Default => eprintln!("monitor input: default"),
        macos::MonitorInput::Unavailable => eprintln!("monitor input: unavailable"),
    }
    use cpal::traits::{DeviceTrait, HostTrait};
    let cpal_name = cpal::default_host()
        .default_input_device()
        .and_then(|device| Some(device.description().ok()?.name().to_owned()));
    if let Some(cpal_name) = cpal_name {
        assert_eq!(macos::default_input_name(), Some(cpal_name));
    }
}
