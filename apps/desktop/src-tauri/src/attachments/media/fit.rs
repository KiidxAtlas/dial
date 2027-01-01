//! A copy of a video or audio file small enough to send to a model as the file itself. Providers
//! take inline media only up to a request size, so a long recording is re-encoded with FFmpeg:
//! a smaller picture, fewer frames per second and mono speech-quality sound, chosen from the
//! bitrate its length leaves. Models such as Gemini sample video at about one frame a second, so
//! a few frames a second keeps what they see. The copy is checked against the limit before use.
use super::{Kind, PROBE_TIMEOUT, find_program, run, sibling};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Longest recording sent this way: a model counts every second (Gemini ~300 tokens a second of
/// video, 32 of audio), so longer ones get frames and a transcript instead.
const MAX_VIDEO_SECS: f64 = 15.0 * 60.0;
const MAX_AUDIO_SECS: f64 = 60.0 * 60.0;
/// Share of the limit the streams may use; the container and rate control need the rest.
const HEADROOM: f64 = 0.88;
const ENCODE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// What the source holds, from ffprobe.
#[derive(Debug, PartialEq)]
pub(crate) struct Source {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub audio: bool,
}

/// How to encode a video: longest edge, frame rate, and stream bitrates in kbit/s.
#[derive(Debug, PartialEq)]
pub(crate) struct VideoPlan {
    pub edge: u32,
    pub fps: f64,
    pub video_kbps: u32,
    pub audio_kbps: u32,
}

/// The smaller copy and a line for the prompt saying what it is.
pub(crate) struct Fitted {
    pub path: PathBuf,
    pub summary: String,
}

/// Read ffprobe's `key=value` lines: the first video stream's size and rate, whether any audio
/// stream exists, and the container's length.
pub(crate) fn parse_source(text: &str) -> Result<Source, String> {
    let mut source = Source {
        duration: 0.0,
        width: 0,
        height: 0,
        fps: 0.0,
        audio: false,
    };
    let (mut current, mut seen_video) = ("", false);
    for (key, value) in text.lines().filter_map(|l| l.trim().split_once('=')) {
        match key {
            "codec_type" => {
                current = if value == "video" && !seen_video {
                    "video"
                } else {
                    ""
                };
                seen_video |= value == "video";
                source.audio |= value == "audio";
            }
            "width" if current == "video" => source.width = value.parse().unwrap_or(0),
            "height" if current == "video" => source.height = value.parse().unwrap_or(0),
            "avg_frame_rate" if current == "video" => {
                source.fps = value
                    .split_once('/')
                    .and_then(|(n, d)| {
                        Some(n.parse::<f64>().ok()? / d.parse::<f64>().ok().filter(|d| *d > 0.0)?)
                    })
                    .unwrap_or(0.0);
            }
            "duration" => source.duration = value.parse().unwrap_or(0.0),
            _ => {}
        }
    }
    if source.duration.is_finite() && source.duration > 0.0 {
        Ok(source)
    } else {
        Err("its length could not be read".into())
    }
}

/// Stream bitrate (kbit/s) that keeps `secs` of media within `limit` bytes.
fn budget_kbps(limit: u64, secs: f64) -> f64 {
    limit as f64 * 8.0 * HEADROOM / secs / 1000.0
}

/// Picture and rate for a video of this length, best first: the sharpest step its bitrate allows.
/// `Err` says why it cannot be sent this way.
pub(crate) fn plan_video(source: &Source, limit: u64) -> Result<VideoPlan, String> {
    if source.duration > MAX_VIDEO_SECS {
        return Err(format!(
            "it is longer than {} minutes",
            MAX_VIDEO_SECS / 60.0
        ));
    }
    let budget = budget_kbps(limit, source.duration);
    let audio_kbps = match (source.audio, budget) {
        (false, _) => 0,
        (true, b) if b >= 600.0 => 64,
        (true, _) => 32,
    };
    let video = (budget - f64::from(audio_kbps)).min(4000.0);
    // (least video kbit/s, longest edge, most frames a second)
    const STEPS: [(f64, u32, f64); 6] = [
        (1500.0, 1280, 30.0),
        (700.0, 1280, 15.0),
        (350.0, 960, 10.0),
        (180.0, 768, 5.0),
        (90.0, 512, 2.0),
        (45.0, 384, 1.0),
    ];
    let (_, edge, fps) = STEPS
        .into_iter()
        .find(|(least, _, _)| video >= *least)
        .ok_or_else(|| "it is too long to shrink to the size limit".to_owned())?;
    let longest = source.width.max(source.height);
    Ok(VideoPlan {
        edge: if longest > 0 { edge.min(longest) } else { edge },
        fps: if source.fps > 0.0 {
            fps.min(source.fps.ceil())
        } else {
            fps
        },
        video_kbps: video as u32,
        audio_kbps,
    })
}

/// Mono AAC bitrate for audio of this length.
pub(crate) fn plan_audio(duration: f64, limit: u64) -> Result<u32, String> {
    if duration > MAX_AUDIO_SECS {
        return Err(format!(
            "it is longer than {} minutes",
            MAX_AUDIO_SECS / 60.0
        ));
    }
    let kbps = budget_kbps(limit, duration).min(96.0);
    if kbps < 24.0 {
        return Err("it is too long to shrink to the size limit".into());
    }
    Ok(kbps as u32)
}

fn probe(source: &Path) -> Result<Source, String> {
    let ffprobe =
        find_program("ffprobe", source).ok_or_else(|| "ffprobe is not installed".to_owned())?;
    let out = run(
        &ffprobe,
        &[
            "-v".as_ref(),
            "error".as_ref(),
            "-show_entries".as_ref(),
            "stream=codec_type,width,height,avg_frame_rate:format=duration".as_ref(),
            "-of".as_ref(),
            "default=nw=1".as_ref(),
            source.as_os_str(),
        ],
        PROBE_TIMEOUT,
    )?;
    parse_source(&String::from_utf8_lossy(&out))
}

/// Prefer H.264; fall back to the native MPEG-4 encoder on systems without H.264 support.
fn encode_video(
    ffmpeg: &Path,
    source: &Path,
    plan: &VideoPlan,
    kbps: u32,
    out: &Path,
) -> Result<(), String> {
    let filter = format!(
        "fps={},scale=w='min({e},iw)':h='min({e},ih)':force_original_aspect_ratio=decrease:force_divisible_by=2,format=yuv420p",
        plan.fps,
        e = plan.edge
    );
    let (rate, max, buffer) = (
        format!("{kbps}k"),
        format!("{}k", kbps * 6 / 5),
        format!("{}k", kbps * 2),
    );
    let audio = format!("{}k", plan.audio_kbps);
    let mut last = String::new();
    // The bundled LGPL build has platform encoders or native MPEG-4 Part 2.
    for encoder in ["libx264", "h264_videotoolbox", "h264_mf", "mpeg4"] {
        let mut args: Vec<&std::ffi::OsStr> = vec![
            "-v".as_ref(),
            "error".as_ref(),
            "-nostdin".as_ref(),
            "-y".as_ref(),
            "-i".as_ref(),
            source.as_os_str(),
            "-map".as_ref(),
            "0:v:0".as_ref(),
            "-vf".as_ref(),
            filter.as_ref(),
            "-c:v".as_ref(),
            encoder.as_ref(),
        ];
        if encoder == "libx264" {
            args.extend(["-preset", "veryfast"].map(OsStr::new));
        }
        args.extend(["-b:v", &rate, "-maxrate", &max, "-bufsize", &buffer].map(OsStr::new));
        if plan.audio_kbps > 0 {
            args.extend(
                ["-map", "0:a:0", "-c:a", "aac", "-ac", "1", "-b:a", &audio].map(OsStr::new),
            );
        } else {
            args.push(OsStr::new("-an"));
        }
        args.extend(["-movflags", "+faststart", "-f", "mp4"].map(OsStr::new));
        args.push(out.as_os_str());
        match run(ffmpeg, &args, ENCODE_TIMEOUT) {
            Ok(_) => return Ok(()),
            Err(error) => last = error,
        }
    }
    Err(last)
}

fn encode_audio(ffmpeg: &Path, source: &Path, kbps: u32, out: &Path) -> Result<(), String> {
    let rate = format!("{kbps}k");
    let sample = if kbps < 48 { "22050" } else { "44100" };
    run(
        ffmpeg,
        &[
            "-v".as_ref(),
            "error".as_ref(),
            "-nostdin".as_ref(),
            "-y".as_ref(),
            "-i".as_ref(),
            source.as_os_str(),
            "-map".as_ref(),
            "0:a:0".as_ref(),
            "-vn".as_ref(),
            "-c:a".as_ref(),
            "aac".as_ref(),
            "-ac".as_ref(),
            "1".as_ref(),
            "-ar".as_ref(),
            sample.as_ref(),
            "-b:a".as_ref(),
            rate.as_ref(),
            "-f".as_ref(),
            "mp4".as_ref(),
            out.as_os_str(),
        ],
        ENCODE_TIMEOUT,
    )
    .map(drop)
}

fn size(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(u64::MAX)
}

/// A copy of `source` no larger than `limit` bytes, next to it (`NAME.model.mp4` or `.m4a`).
/// Rate control can overshoot, so an oversized result is encoded again at a lower bitrate.
pub(crate) fn fit(source: &Path, kind: Kind, limit: u64) -> Result<Fitted, String> {
    let ffmpeg =
        find_program("ffmpeg", source).ok_or_else(|| "FFmpeg is not installed".to_owned())?;
    let info = probe(source)?;
    let mib = limit / (1024 * 1024);
    let result = match kind {
        Kind::Video => {
            let plan = plan_video(&info, limit)?;
            let out = sibling(source, ".model.mp4");
            let mut kbps = plan.video_kbps;
            for _ in 0..3 {
                encode_video(&ffmpeg, source, &plan, kbps, &out)?;
                if size(&out) <= limit {
                    break;
                }
                kbps = kbps * 2 / 3;
            }
            let shape = super::probe(&find_program("ffprobe", source).unwrap_or_default(), &out)
                .map(|p| format!("{}×{}, ", p.width, p.height))
                .unwrap_or_default();
            let sound = if plan.audio_kbps > 0 {
                format!(", mono sound at {} kbit/s", plan.audio_kbps)
            } else {
                String::new()
            };
            Fitted {
                summary: format!(
                    "a {shape}{} fps copy re-encoded to fit the {mib} MiB limit for video input{sound}; small text and fast motion may be softer than in the original",
                    plan.fps
                ),
                path: out,
            }
        }
        Kind::Audio => {
            let mut kbps = plan_audio(info.duration, limit)?;
            let out = sibling(source, ".model.m4a");
            for _ in 0..3 {
                encode_audio(&ffmpeg, source, kbps, &out)?;
                if size(&out) <= limit {
                    break;
                }
                kbps = (kbps * 2 / 3).max(16);
            }
            Fitted {
                summary: format!(
                    "a mono {kbps} kbit/s copy re-encoded to fit the {mib} MiB limit for audio input"
                ),
                path: out,
            }
        }
    };
    let bytes = size(&result.path);
    if bytes == 0 || bytes > limit {
        let _ = fs::remove_file(&result.path);
        return Err("FFmpeg could not make a copy small enough".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
