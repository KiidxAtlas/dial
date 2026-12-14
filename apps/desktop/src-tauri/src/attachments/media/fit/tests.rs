use super::super::Kind;
use super::*;

const LIMIT: u64 = 14 * 1024 * 1024;

fn video(duration: f64, audio: bool) -> Source {
    Source {
        duration,
        width: 1908,
        height: 1402,
        fps: 30.0,
        audio,
    }
}

#[test]
fn ffprobe_streams_parse() {
    let text = "codec_type=video\nwidth=1908\nheight=1402\navg_frame_rate=30000/1001\ncodec_type=audio\navg_frame_rate=0/0\nduration=22.833\n";
    let source = parse_source(text).unwrap();
    assert_eq!(
        (source.width, source.height, source.audio, source.duration),
        (1908, 1402, true, 22.833)
    );
    assert!((source.fps - 29.97).abs() < 0.01);
    // A second video stream (a cover picture) does not replace the first.
    let covered = parse_source("codec_type=video\nwidth=640\nheight=360\navg_frame_rate=25/1\ncodec_type=video\nwidth=300\nheight=300\navg_frame_rate=0/0\nduration=5\n").unwrap();
    assert_eq!(
        (covered.width, covered.fps, covered.audio),
        (640, 25.0, false)
    );
    assert!(parse_source("codec_type=audio\nduration=N/A\n").is_err());
}

#[test]
fn longer_videos_trade_sharpness_and_frame_rate_for_length() {
    // 14 MiB × 0.88 over a minute is ~1.7 Mbit/s: full 1280 edge at 30 fps.
    let minute = plan_video(&video(60.0, true), LIMIT).unwrap();
    assert_eq!(
        (minute.edge, minute.fps, minute.audio_kbps),
        (1280, 30.0, 64)
    );
    assert_eq!(minute.video_kbps, 1658);
    // Five minutes: ~312 kbit/s left for video, so 768 at 5 fps; ten minutes: 512 at 2 fps.
    let five = plan_video(&video(300.0, true), LIMIT).unwrap();
    assert_eq!((five.edge, five.fps, five.audio_kbps), (768, 5.0, 32));
    let ten = plan_video(&video(600.0, true), LIMIT).unwrap();
    assert_eq!((ten.edge, ten.fps), (512, 2.0));
    // Never larger or faster than the source, and short clips are capped at 4 Mbit/s.
    let small = plan_video(
        &Source {
            width: 640,
            height: 360,
            fps: 12.0,
            ..video(10.0, false)
        },
        LIMIT,
    )
    .unwrap();
    assert_eq!(
        (small.edge, small.fps, small.video_kbps, small.audio_kbps),
        (640, 12.0, 4000, 0)
    );
    // Too long to be worth sending, or to fit at all.
    assert!(
        plan_video(&video(16.0 * 60.0, true), LIMIT)
            .unwrap_err()
            .contains("longer than 15 minutes")
    );
    assert!(
        plan_video(&video(14.0 * 60.0, true), 2 * 1024 * 1024)
            .unwrap_err()
            .contains("too long")
    );
}

#[test]
fn audio_gets_the_bitrate_its_length_allows() {
    assert_eq!(plan_audio(60.0, LIMIT), Ok(96));
    assert_eq!(plan_audio(45.0 * 60.0, LIMIT), Ok(38));
    assert!(plan_audio(61.0 * 60.0, LIMIT).is_err());
    assert!(
        plan_audio(59.0 * 60.0, 4 * 1024 * 1024)
            .unwrap_err()
            .contains("too long")
    );
}

/// Real FFmpeg: a noisy clip far over a small limit comes back under it, readable and smaller in
/// every way the plan says. Skipped where FFmpeg isn't installed.
#[test]
fn a_large_clip_is_shrunk_under_the_limit() {
    let (Some(ffmpeg), Some(_)) = (
        find_program("ffmpeg", Path::new("")),
        find_program("ffprobe", Path::new("")),
    ) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let clip = dir.path().join("1-big.mkv");
    // 20 s of noise at 1280x720 with a tone: incompressible, several MiB at high quality.
    let made = std::process::Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "nullsrc=s=1280x720:r=30:d=20,geq=random(1)*255:128:128",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=20",
        ])
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "10",
            "-c:a",
            "aac",
            "-shortest",
        ])
        .arg(&clip)
        .status()
        .unwrap();
    assert!(made.success());
    let limit = 1024 * 1024;
    assert!(
        fs::metadata(&clip).unwrap().len() > 3 * limit,
        "the source is well over the limit"
    );
    let fitted = fit(&clip, Kind::Video, limit).unwrap();
    assert_eq!(fitted.path, dir.path().join("1-big.mkv.model.mp4"));
    let bytes = fs::metadata(&fitted.path).unwrap().len();
    assert!(bytes > 0 && bytes <= limit, "{bytes}");
    let out = probe(&fitted.path).unwrap();
    assert!(out.audio && (out.duration - 20.0).abs() < 0.5, "{out:?}");
    // ~337 kbit/s left for video over 20 s: 768 edge at 5 fps.
    assert_eq!((out.width, out.height), (768, 432));
    assert!((out.fps - 5.0).abs() < 0.01, "{out:?}");
    assert!(
        fitted
            .summary
            .starts_with("a 768×432, 5 fps copy re-encoded to fit the 1 MiB limit"),
        "{}",
        fitted.summary
    );
    // Audio alone.
    let wav = dir.path().join("2-talk.wav");
    assert!(
        std::process::Command::new(&ffmpeg)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=300:duration=90"
            ])
            .arg(&wav)
            .status()
            .unwrap()
            .success()
    );
    let sound = fit(&wav, Kind::Audio, 512 * 1024).unwrap();
    assert!(fs::metadata(&sound.path).unwrap().len() <= 512 * 1024);
    assert!(sound.path.ends_with("2-talk.wav.model.m4a"));
}
