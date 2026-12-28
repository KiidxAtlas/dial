//! Video and audio attachments, prepared once when the user sends them: contact sheets of frames
//! the model sees with the prompt, each frame saved full size too, and a timestamped transcript it
//! can read. Sending a file with "Include frames and transcript" on is the approval; nothing here
//! asks the model or the network.
//!
//! A video gets about one frame every [`SECONDS_PER_FRAME`] until its sheets are full. Up to half
//! of those frames go where the picture changes most (FFmpeg's scene score), the rest are evenly
//! spaced, so a short screen recording is covered densely and a long one keeps its turning points.
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

mod sheet;
use sheet::{Cell, compose, label_clock};
mod fit;
pub(crate) use fit::fit;

/// Contact sheets (attached images) for one video, and for all videos in one prompt.
pub(crate) const SHEETS_PER_VIDEO: usize = 3;
pub(crate) const MAX_SHEETS: usize = 12;
/// Frames on one sheet, [`COLUMNS`] across, each [`CELL_WIDTH`] pixels wide.
const PER_SHEET: usize = 12;
const COLUMNS: usize = 3;
const CELL_WIDTH: usize = 512;
const SECONDS_PER_FRAME: f64 = 0.75;
/// Scene scores below this are not changes; the strongest are kept.
const SCENE_THRESHOLD: f64 = 0.05;
/// How long looking for changes may take before even spacing is used alone.
const SCAN_TIMEOUT: Duration = Duration::from_secs(45);
/// Frames pulled at once.
const WORKERS: usize = 4;
/// The longest stretch of sound transcribed, and the most transcript text kept.
const MAX_TRANSCRIBED_SECS: u32 = 15 * 60;
const MAX_TRANSCRIPT_BYTES: usize = 48 * 1024;
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
const FRAME_TIMEOUT: Duration = Duration::from_secs(30);
const TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const MAX_OUTPUT: u64 = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Video,
    Audio,
}

pub(crate) fn kind(name: &str) -> Option<Kind> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" => Some(Kind::Video),
        "mp3" | "m4a" | "wav" | "aac" | "flac" | "ogg" | "opus" => Some(Kind::Audio),
        _ => None,
    }
}

/// What preparing one file produced: frames to attach as images, and lines for the prompt.
#[derive(Debug, Default)]
pub(crate) struct Prepared {
    pub frames: Vec<PathBuf>,
    pub notes: Vec<String>,
}

fn find_program(program: &str, source: &Path) -> Option<PathBuf> {
    // stage_prepared stores each copy under <workspace>/.dial-attachments-*/<file>.
    let workspace = source.parent().and_then(Path::parent);
    crate::launcher::system_candidates(program, workspace)
        .into_iter()
        .next()
        .or_else(|| managed_program(program, &dial_home()?))
}

/// The copy Dial's setup downloaded (`setup::deps::managed_media_program`).
fn managed_program(program: &str, dial_home: &Path) -> Option<PathBuf> {
    let path = dial_home
        .join("tools")
        .join("ffmpeg")
        .join(format!("{program}{}", env::consts::EXE_SUFFIX));
    (matches!(program, "ffmpeg" | "ffprobe") && path.is_file()).then_some(path)
}

/// The whisper.cpp model `dial setup` downloads (`setup::deps::whisper_model_path`).
fn whisper_model(dial_home: Option<&Path>) -> Option<PathBuf> {
    let model = dial_home?
        .join("models")
        .join("whisper")
        .join("ggml-base.en.bin");
    model.is_file().then_some(model)
}

pub(crate) fn dial_home() -> Option<PathBuf> {
    env::var_os("DIAL_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
            env::var_os(key)
                .filter(|s| !s.is_empty())
                .map(|h| PathBuf::from(h).join(".dial"))
        })
        .filter(|p| p.is_absolute())
}

fn run(program: &Path, args: &[&std::ffi::OsStr], timeout: Duration) -> Result<Vec<u8>, String> {
    let mut command = Command::new(program);
    command.args(args);
    crate::launcher::without_console(&mut command);
    let name = program
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let output = crate::launcher::run_captured(&mut command, timeout, MAX_OUTPUT, |e| {
        format!("{name} could not start: {e}")
    })?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let line = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("no details");
        return Err(format!("{name} failed: {}", line.trim()));
    }
    Ok(output.stdout)
}

/// Length and picture size of a video, from ffprobe.
#[derive(Debug, PartialEq)]
pub(crate) struct Probe {
    pub duration: f64,
    pub width: usize,
    pub height: usize,
}

fn probe(ffprobe: &Path, source: &Path) -> Result<Probe, String> {
    let out = run(
        ffprobe,
        &[
            "-v".as_ref(),
            "error".as_ref(),
            "-select_streams".as_ref(),
            "v:0".as_ref(),
            "-show_entries".as_ref(),
            "stream=width,height:format=duration".as_ref(),
            "-of".as_ref(),
            "default=nw=1".as_ref(),
            source.as_os_str(),
        ],
        PROBE_TIMEOUT,
    )?;
    parse_probe(&String::from_utf8_lossy(&out))
}

/// Read ffprobe's `key=value` lines. A missing picture size is left 0 (cells fall back to 16:9).
pub(crate) fn parse_probe(text: &str) -> Result<Probe, String> {
    let mut probe = Probe {
        duration: 0.0,
        width: 0,
        height: 0,
    };
    for (key, value) in text.lines().filter_map(|l| l.trim().split_once('=')) {
        match key {
            "width" => probe.width = value.parse().unwrap_or(0),
            "height" => probe.height = value.parse().unwrap_or(0),
            "duration" => probe.duration = value.parse().unwrap_or(0.0),
            _ => {}
        }
    }
    if probe.duration.is_finite() && probe.duration > 0.0 {
        Ok(probe)
    } else {
        Err("its length could not be read".into())
    }
}

/// Cell size for this video's shape: [`CELL_WIDTH`] wide, height to match, kept even.
pub(crate) fn cell_size(probe: &Probe) -> (usize, usize) {
    let height = if probe.width > 0 && probe.height > 0 {
        CELL_WIDTH * probe.height / probe.width
    } else {
        CELL_WIDTH * 9 / 16
    };
    (CELL_WIDTH, height.clamp(200, 640) & !1)
}

/// Frames to take: about one per [`SECONDS_PER_FRAME`], at least 4, as many as `sheets` hold.
pub(crate) fn frame_budget(duration: f64, sheets: usize) -> usize {
    let wanted = (duration / SECONDS_PER_FRAME).ceil() as usize;
    wanted.max(4).min(sheets * PER_SHEET)
}

/// Times for `count` frames spread evenly, each in the middle of its stretch.
pub(crate) fn frame_times(duration: f64, count: usize) -> Vec<f64> {
    (0..count)
        .map(|i| duration * (i as f64 + 0.5) / count as f64)
        .collect()
}

/// Where to take `budget` frames: the strongest `changes` (time, score), at most half the budget,
/// then even spacing for the rest. Points closer than a quarter of the even spacing are dropped
/// in favour of the change. `true` marks a change.
pub(crate) fn plan_times(duration: f64, changes: &[(f64, f64)], budget: usize) -> Vec<(f64, bool)> {
    if budget == 0 {
        return Vec::new();
    }
    let gap = duration / budget as f64 / 4.0;
    let mut strongest: Vec<(f64, f64)> = changes
        .iter()
        .copied()
        .filter(|(t, _)| *t > gap && *t < duration)
        .collect();
    strongest.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut picked: Vec<f64> = Vec::new();
    for (t, _) in strongest {
        if picked.len() >= budget / 2 {
            break;
        }
        if picked.iter().all(|p| (p - t).abs() >= gap) {
            picked.push(t);
        }
    }
    let mut times: Vec<(f64, bool)> = picked.iter().map(|t| (*t, true)).collect();
    for t in frame_times(duration, budget - picked.len()) {
        if picked.iter().all(|p| (p - t).abs() >= gap) {
            times.push((t, false));
        }
    }
    times.sort_by(|a, b| a.0.total_cmp(&b.0));
    times
}

/// Scene changes as (time, score), from one low-resolution pass. Any failure (a timeout on a long
/// video, an odd codec) gives none, and the frames are evenly spaced.
fn scene_changes(ffmpeg: &Path, source: &Path) -> Vec<(f64, f64)> {
    let filter = format!(
        "scale=240:-2,select='gt(scene,{SCENE_THRESHOLD})',metadata=print:key=lavfi.scene_score"
    );
    let mut command = Command::new(ffmpeg);
    command
        .args(["-hide_banner", "-nostdin", "-v", "info", "-i"])
        .arg(source)
        .args(["-an", "-vf", &filter, "-f", "null", "-"]);
    crate::launcher::without_console(&mut command);
    match crate::launcher::run_captured(&mut command, SCAN_TIMEOUT, MAX_OUTPUT, |e| e.to_string()) {
        Ok(output) if output.status.success() => {
            parse_scenes(&String::from_utf8_lossy(&output.stderr))
        }
        _ => Vec::new(),
    }
}

/// Pair each `pts_time:` FFmpeg's metadata filter logs with the `lavfi.scene_score=` after it.
pub(crate) fn parse_scenes(log: &str) -> Vec<(f64, f64)> {
    let mut at = None;
    let mut found = Vec::new();
    for line in log.lines() {
        if let Some(i) = line.find("pts_time:") {
            at = line[i + 9..]
                .split_whitespace()
                .next()
                .and_then(|t| t.parse::<f64>().ok());
        } else if let Some(i) = line.find("lavfi.scene_score=")
            && let (Some(t), Ok(score)) = (at.take(), line[i + 18..].trim().parse::<f64>())
        {
            found.push((t, score));
        }
    }
    found
}

fn clock(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

fn sibling(source: &Path, suffix: &str) -> PathBuf {
    let mut name = source.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    source.with_file_name(name)
}

/// One frame at `at` seconds: saved full size (1280 wide at most) to `full`, and returned as a
/// `cw`×`ch` cell, letterboxed, in packed RGB.
fn grab(
    ffmpeg: &Path,
    source: &Path,
    at: f64,
    full: &Path,
    (cw, ch): (usize, usize),
) -> Result<Vec<u8>, String> {
    let at_text = format!("{at:.3}");
    let fit = format!(
        "scale={cw}:{ch}:force_original_aspect_ratio=decrease,pad={cw}:{ch}:(ow-iw)/2:(oh-ih)/2"
    );
    let rgb = run(
        ffmpeg,
        &[
            "-v".as_ref(),
            "error".as_ref(),
            "-nostdin".as_ref(),
            "-y".as_ref(),
            "-ss".as_ref(),
            at_text.as_ref(),
            "-i".as_ref(),
            source.as_os_str(),
            "-frames:v".as_ref(),
            "1".as_ref(),
            "-vf".as_ref(),
            "scale='min(1280,iw)':-2".as_ref(),
            "-q:v".as_ref(),
            "4".as_ref(),
            full.as_os_str(),
            "-frames:v".as_ref(),
            "1".as_ref(),
            "-vf".as_ref(),
            fit.as_ref(),
            "-f".as_ref(),
            "rawvideo".as_ref(),
            "-pix_fmt".as_ref(),
            "rgb24".as_ref(),
            "pipe:1".as_ref(),
        ],
        FRAME_TIMEOUT,
    )?;
    if rgb.len() == cw * ch * 3 {
        Ok(rgb)
    } else {
        Err(format!("no frame at {at_text} s"))
    }
}

/// Encode a composed sheet as JPEG through FFmpeg (the app has no JPEG encoder of its own).
fn write_sheet(
    ffmpeg: &Path,
    (width, height, rgb): (usize, usize, Vec<u8>),
    out: &Path,
) -> Result<(), String> {
    let raw = out.with_extension("rgb");
    fs::write(&raw, rgb).map_err(|e| format!("the contact sheet could not be saved: {e}"))?;
    let size = format!("{width}x{height}");
    let encoded = run(
        ffmpeg,
        &[
            "-v".as_ref(),
            "error".as_ref(),
            "-nostdin".as_ref(),
            "-y".as_ref(),
            "-f".as_ref(),
            "rawvideo".as_ref(),
            "-pix_fmt".as_ref(),
            "rgb24".as_ref(),
            "-s".as_ref(),
            size.as_ref(),
            "-i".as_ref(),
            raw.as_os_str(),
            "-frames:v".as_ref(),
            "1".as_ref(),
            "-q:v".as_ref(),
            "3".as_ref(),
            out.as_os_str(),
        ],
        FRAME_TIMEOUT,
    );
    let _ = fs::remove_file(&raw);
    encoded?;
    if out.is_file() {
        Ok(())
    } else {
        Err("the contact sheet could not be encoded".into())
    }
}

/// Contact sheets for a video: the notes for the prompt and the sheet images to attach.
fn video_sheets(
    ffmpeg: &Path,
    source: &Path,
    sheets: usize,
    shown: &dyn Fn(&Path) -> String,
) -> Result<(Vec<String>, Vec<PathBuf>), String> {
    let ffprobe =
        find_program("ffprobe", source).ok_or_else(|| "ffprobe is not installed".to_owned())?;
    let probe = probe(&ffprobe, source)?;
    let times = plan_times(
        probe.duration,
        &scene_changes(ffmpeg, source),
        frame_budget(probe.duration, sheets),
    );
    let cell = cell_size(&probe);
    let jobs: Vec<(f64, PathBuf)> = times
        .iter()
        .enumerate()
        .map(|(i, (at, _))| (*at, sibling(source, &format!(".frame-{:02}.jpg", i + 1))))
        .collect();
    let grabbed: Vec<Result<Vec<u8>, String>> = std::thread::scope(|scope| {
        let mut done = Vec::new();
        for batch in jobs.chunks(WORKERS) {
            let running: Vec<_> = batch
                .iter()
                .map(|(at, full)| scope.spawn(move || grab(ffmpeg, source, *at, full, cell)))
                .collect();
            done.extend(running.into_iter().map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err("frame extraction stopped".into()))
            }));
        }
        done
    });
    // Numbers stay those of the plan, so a frame that failed leaves a gap, not a mislabelled file.
    let mut cells = Vec::new();
    let mut kept = Vec::new();
    for (i, ((at, marked), result)) in times.iter().zip(grabbed).enumerate() {
        if let Ok(rgb) = result {
            cells.push(Cell {
                rgb,
                label: format!("#{} {}", i + 1, label_clock(*at)),
                marked: *marked,
            });
            kept.push((i + 1, *at));
        }
    }
    if cells.is_empty() {
        return Err("no frames could be decoded".into());
    }
    let changed = times.iter().filter(|(_, marked)| *marked).count();
    let count = cells.len().div_ceil(PER_SHEET);
    let mut notes = vec![format!(
        "{} frames from this ~{} video are attached on {count} contact sheet{}, three across in time order. Each frame is labelled with its number and approximate time; {}. Times are requested seeks, not verified frame timestamps, and the gaps between frames are unseen.",
        cells.len(),
        clock(probe.duration),
        if count == 1 { "" } else { "s" },
        if changed == 0 {
            "they are evenly spaced".to_owned()
        } else {
            format!(
                "{changed} with an orange label were picked where the picture changed most, the rest are evenly spaced"
            )
        },
    )];
    let mut images = Vec::new();
    for (n, (chunk, span)) in cells
        .chunks(PER_SHEET)
        .zip(kept.chunks(PER_SHEET))
        .enumerate()
    {
        let path = sibling(source, &format!(".sheet-{}.jpg", n + 1));
        write_sheet(ffmpeg, compose(chunk, cell.0, cell.1, COLUMNS), &path)?;
        let (first, last) = (span[0], span[span.len() - 1]);
        notes.push(format!(
            "Sheet {}, frames #{}–#{} ({}–{}): `{}`",
            n + 1,
            first.0,
            last.0,
            label_clock(first.1),
            label_clock(last.1),
            shown(&path)
        ));
        images.push(path);
    }
    notes.push(format!(
        "Each frame full size: `{}` (NN is the frame number).",
        shown(&sibling(source, ".frame-NN.jpg"))
    ));
    notes.push(format!(
        "To look closer, read `{0}:9s-12s` for a labelled sheet of that stretch (add `@4fps` for a set rate) or `{0}:9.5s` for one frame.",
        shown(source)
    ));
    Ok((notes, images))
}

/// Keep whisper.cpp's `[00:00:01.000 --> 00:00:04.000]  text` lines, without blank ones.
pub(crate) fn clean_transcript(raw: &str) -> String {
    let mut text = String::new();
    for line in raw.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if text.len() + line.len() + 1 > MAX_TRANSCRIPT_BYTES {
            text.push_str("[… transcript cut short …]\n");
            break;
        }
        text.push_str(line);
        text.push('\n');
    }
    text
}

fn transcribe(
    ffmpeg: &Path,
    whisper: &Path,
    model: &Path,
    source: &Path,
) -> Result<Option<PathBuf>, String> {
    let wav = sibling(source, ".speech.wav");
    let limit = MAX_TRANSCRIBED_SECS.to_string();
    let decoded = run(
        ffmpeg,
        &[
            "-v".as_ref(),
            "error".as_ref(),
            "-nostdin".as_ref(),
            "-i".as_ref(),
            source.as_os_str(),
            "-vn".as_ref(),
            "-t".as_ref(),
            limit.as_ref(),
            "-ar".as_ref(),
            "16000".as_ref(),
            "-ac".as_ref(),
            "1".as_ref(),
            "-f".as_ref(),
            "wav".as_ref(),
            wav.as_os_str(),
        ],
        FRAME_TIMEOUT * 4,
    );
    if let Err(problem) = decoded {
        let _ = fs::remove_file(&wav);
        // A video without a sound track is not a failure.
        return if problem.contains("does not contain any stream") {
            Ok(None)
        } else {
            Err(problem)
        };
    }
    let out = run(
        whisper,
        &[
            "-m".as_ref(),
            model.as_os_str(),
            "-f".as_ref(),
            wav.as_os_str(),
            "-np".as_ref(),
        ],
        TRANSCRIBE_TIMEOUT,
    );
    let _ = fs::remove_file(&wav);
    let text = clean_transcript(&String::from_utf8_lossy(&out?));
    if text.trim().is_empty() {
        return Ok(None);
    }
    let path = sibling(source, ".transcript.txt");
    fs::write(&path, text).map_err(|e| format!("the transcript could not be saved: {e}"))?;
    Ok(Some(path))
}

/// Prepare `source` (a private attachment copy). `sheets` is how many contact sheets a video may
/// use (0 when the model cannot view images). `shown` names files as the prompt does. Problems
/// become notes, so the prompt still goes out with the file itself.
pub(crate) fn prepare(
    source: &Path,
    kind: Kind,
    sheets: usize,
    shown: &dyn Fn(&Path) -> String,
    dial_home: Option<&Path>,
) -> Prepared {
    let mut prepared = Prepared::default();
    let Some(ffmpeg) = find_program("ffmpeg", source) else {
        prepared
            .notes
            .push("not prepared: FFmpeg is not installed".into());
        return prepared;
    };
    if kind == Kind::Video && sheets > 0 {
        match video_sheets(&ffmpeg, source, sheets, shown) {
            Ok((notes, images)) => {
                prepared.notes.extend(notes);
                prepared.frames.extend(images);
            }
            Err(problem) => prepared.notes.push(format!("no frames: {problem}")),
        }
    }
    let whisper = dial_home
        .map(|home| {
            home.join("tools/whisper-cpp")
                .join(format!("whisper-cli{}", env::consts::EXE_SUFFIX))
        })
        .filter(|path| crate::launcher::is_executable(path))
        .or_else(|| find_program("whisper-cli", source));
    match (whisper, whisper_model(dial_home)) {
        (Some(whisper), Some(model)) => match transcribe(&ffmpeg, &whisper, &model, source) {
            Ok(Some(path)) => prepared.notes.push(format!("speech transcript with timestamps: `{}`", shown(&path))),
            Ok(None) => prepared.notes.push("no speech found to transcribe".into()),
            Err(problem) => prepared.notes.push(format!("no transcript: {problem}")),
        },
        (None, _) => prepared.notes.push("no transcript: whisper.cpp is not installed".into()),
        (Some(_), None) => prepared.notes.push("no transcript: whisper.cpp's model is missing (set it up in Settings › Health & setup)".into()),
    }
    prepared
}

#[cfg(test)]
mod tests;
