//! Visual media reads that yield a model-visible PNG: SVG rasters, HEIC conversions, PDF page
//! renders and video metadata, preview grids and frames. Pixels travel on the structured
//! `data.artifact` channel (captured like screenshots); the text stays a short description.
//! External tools are detected at runtime and missing ones fail with an actionable error.
use crate::llm::{images, policy};
use crate::runtime::evidence::{
    Coverage, CoverageExtent, Evidence, EvidenceBundle, EvidenceContext, EvidenceKind, Location,
    Method, Representation,
};
use crate::runtime::tool_output::ToolOutput;
use crate::tools::Workspace;
use crate::tools::integrations::ext::ToolContext;
use crate::tools::knowledge::evidence::source;
use crate::voice::process::{CommandSpec, run, which};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use resvg::{tiny_skia, usvg};
use serde_json::{Value, json};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "m4v", "mov", "webm", "mkv", "avi"];
const FFMPEG_HINT: &str = "video reads need ffmpeg and ffprobe; set them up with /setup ffmpeg";
/// Smallest longest edge for a rasterized SVG, so icons stay legible.
const MIN_SVG_EDGE: f32 = 1024.0;
/// Frames on the whole-video preview sheet, and the most on any sheet a read asks for.
const PREVIEW_FRAMES: usize = 12;
const MAX_SHEET_FRAMES: usize = 24;
/// Frames on a range sheet when no rate is given.
const RANGE_FRAMES: usize = 12;
/// Width a contact sheet's cells share.
const SHEET_WIDTH: usize = 1440;
/// Rendered page viewport; content below it is not captured.
const PAGE_VIEWPORT: (u32, u32) = (1280, 1600);
const MAX_PAGE_SOURCE: usize = 4 * 1024 * 1024;
/// Prepended to every rendered page. Meta policies only add restrictions, so a page's own policy
/// cannot loosen it: no file, network or frame loads; inline styles, scripts and data: URLs only.
const PAGE_POLICY: &str = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data:; media-src data:; font-src data:; style-src 'unsafe-inline' data:; script-src 'unsafe-inline'\">\n";

/// Conservative approval classifier; execution expands handles before media detection.
pub(in crate::tools) fn needs_approval(path: &str) -> bool {
    if super::system::screen::needs_approval(path) {
        return true;
    }
    let (file, selector) = split(path);
    let ext = Path::new(file)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("");
    let ext = ext.to_ascii_lowercase();
    VIDEO_EXTENSIONS.contains(&ext.as_str())
        || matches!(ext.as_str(), "heic" | "heif")
        || (ext == "pdf" && pdf_page(selector).is_some())
        || (is_page(&ext) && selector == "img")
}

/// True for any target handled by `media::read` (including in-process `svg:img` rendering),
/// which returns an image payload and requires a single `path` argument rather than `paths`.
pub(in crate::tools) fn is_media_target(path: &str) -> bool {
    if needs_approval(path) || super::system::screen::is_target(path) {
        return true;
    }
    let (file, selector) = split(path);
    Path::new(file)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
        && selector == "img"
}

/// Intercepts media targets before the generic file reader. `None` means the target is not a
/// media request and ordinary text or image handling applies.
pub(crate) fn read(
    ws: &Workspace,
    args: &Value,
    cancel: &AtomicBool,
    context: Option<&ToolContext<'_>>,
) -> Option<Result<ToolOutput, String>> {
    let raw = args.get("path")?.as_str()?;
    let expanded = match ws.expand_file_handle(raw) {
        Ok(path) => path,
        Err(error) => return Some(Err(error)),
    };
    let path_text = expanded.as_str();
    if super::system::screen::is_target(path_text) {
        return Some(super::system::screen::read(path_text, cancel, context));
    }
    if path_text.starts_with("artifact://")
        && let Ok((uri, crate::tools::integrations::resources::ArtifactView::Image)) =
            crate::tools::integrations::resources::artifact_target(path_text)
    {
        return Some(artifact_image(ws, &uri));
    }
    if crate::tools::net::web::read::is_url(path_text) {
        return None;
    }
    // A literal file that exists wins over selector syntax.
    let (file, selector) = if ws.resolve_read(path_text).is_ok_and(|p| p.is_file()) {
        (path_text, "")
    } else {
        split(path_text)
    };
    let ext = Path::new(file).extension()?.to_str()?.to_ascii_lowercase();
    let external = match ext.as_str() {
        "pdf" => {
            pdf_page(selector)?;
            true
        }
        "heic" | "heif" => true,
        ext if VIDEO_EXTENSIONS.contains(&ext) => true,
        "svg" if selector == "img" => false,
        ext if is_page(ext) && selector == "img" => true,
        _ => return None,
    };
    let result = (|| {
        if !external {
            return svg(ws, file);
        }
        let context = context.context("external media reads require explicit confirmation and execution-controller authorization")?;
        super::audio::authorize(
            context,
            "read",
            "Run installed local media converters outside the shell sandbox on a copied, bounded authorized source? No installation or network requested.",
        )?;
        ensure!(
            !cancel.load(std::sync::atomic::Ordering::Acquire),
            "media read cancelled"
        );
        if is_page(&ext) {
            return render_page(ws, file, &ext, &context.config.browser, cancel);
        }
        if ext == "pdf" {
            return render_pdf_page(
                ws,
                file,
                pdf_page(selector).context("invalid PDF page")?,
                cancel,
            );
        }
        let bytes = source::read(ws, file)?;
        let snapshot = source::snapshot(&bytes)?;
        let dir = tempfile::tempdir().context("creating copied media source")?;
        let input = dir.path().join(format!("source.{ext}"));
        fs::write(&input, bytes)?;
        let output = match ext.as_str() {
            "heic" | "heif" if selector.is_empty() => heic(&input, file, cancel),
            "heic" | "heif" => Err(anyhow!("HEIC images take no selector")),
            _ => video(&input, file, selector, cancel),
        }?;
        with_snapshot(output, snapshot)
    })();
    Some(
        result
            .and_then(|output| retain(ws, output))
            .map_err(|error| format!("{error:#}")),
    )
}

fn with_snapshot(
    mut output: ToolOutput,
    snapshot: crate::runtime::evidence::SourceSnapshot,
) -> Result<ToolOutput> {
    let mut bundle = output.evidence()?.context("media evidence is missing")?;
    for item in &mut bundle.items {
        item.context.snapshot = Some(snapshot.clone());
    }
    bundle.validate()?;
    let data = output.data.as_mut().context("media data is missing")?;
    data["evidence"] = serde_json::to_value(bundle)?;
    Ok(output)
}

/// Retain the exact fitted representation; never reread or silently retain the original source.
fn retain(ws: &Workspace, mut output: ToolOutput) -> Result<ToolOutput> {
    let Some(store) = ws.artifacts() else {
        return Ok(output);
    };
    let bundle = output.evidence()?.context("media evidence is missing")?;
    let encoded = output
        .data
        .as_ref()
        .and_then(|data| data.pointer("/artifact/data"))
        .and_then(Value::as_str)
        .context("media PNG is missing")?;
    let png = STANDARD.decode(encoded)?;
    let citations = bundle
        .items
        .iter()
        .map(|item| store.retain_evidence(item, &png))
        .collect::<Result<Vec<_>>>()?;
    output.text.push_str(&format!(
        "\nEvidence citation: {} (retention-limited; not verification).",
        citations.join(", ")
    ));
    output.data.as_mut().unwrap()["evidence_references"] = json!(citations);
    Ok(output)
}

/// Splits `file.ext:selector` at the first colon that follows a file name with an extension, so
/// clock selectors such as `clip.mp4:01:23` keep their own colons and `clip.mp4:12.5s` its dot.
fn split(path: &str) -> (&str, &str) {
    for (colon, _) in path.match_indices(':') {
        let head = &path[..colon];
        let name = head.rsplit(['/', '\\']).next().unwrap_or(head);
        let named = name.rsplit_once('.').is_some_and(|(stem, ext)| {
            !stem.is_empty() && !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric())
        });
        if named {
            return (head, &path[colon + 1..]);
        }
    }
    (path, "")
}

/// Returns the page number for a `page=N:img` selector.
fn pdf_page(selector: &str) -> Option<u32> {
    selector
        .strip_prefix("page=")?
        .strip_suffix(":img")?
        .parse::<u32>()
        .ok()
        .filter(|page| (1..=10_000).contains(page))
}

fn resolve(ws: &Workspace, file: &str) -> Result<PathBuf> {
    let path = ws.resolve_read(file).map_err(anyhow::Error::msg)?;
    ensure!(path.is_file(), "{file} is not a regular file");
    Ok(path)
}

fn read_source(path: &Path) -> Result<Vec<u8>> {
    let meta = fs::metadata(path).context("reading media")?;
    ensure!(
        meta.is_file() && meta.len() <= images::MAX_IMAGE_SOURCE_BYTES,
        "media must be a regular file no larger than 64 MiB"
    );
    fs::read(path).context("reading media")
}

fn tool(name: &str, hint: &str) -> Result<PathBuf> {
    which(Path::new(name))
        .or_else(|| {
            let user_dir = crate::config::types::default_user_dir();
            crate::setup::deps::managed_media_program(name, &user_dir)
        })
        .with_context(|| format!("{name} is not installed; {hint}"))
}

fn bounded_output(path: &Path) -> Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file(),
        "converter output must be a regular file"
    );
    ensure!(
        metadata.len() <= images::MAX_IMAGE_SOURCE_BYTES,
        "converter output exceeds 64 MiB"
    );
    let mut bytes = Vec::new();
    file.take(images::MAX_IMAGE_SOURCE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= images::MAX_IMAGE_SOURCE_BYTES,
        "converter output exceeds 64 MiB"
    );
    Ok(bytes)
}

struct Origin<'a> {
    source: &'a str,
    location: Location,
    method: Method,
    producer: &'static str,
    limitations: &'static [&'static str],
}

/// Keep provenance beside the existing artifact, hashing the fitted PNG actually returned.
fn derived(mut text: String, png: &[u8], origin: Origin<'_>) -> Result<ToolOutput> {
    ensure!(
        png.starts_with(b"\x89PNG\r\n\x1a\n"),
        "media converter did not return a PNG"
    );
    images::dimensions(png).context("invalid or oversized derived PNG header")?;
    let png = images::fit_png(png)?;
    let mut limitations = vec![
        "Returned PNG digest identifies the derived representation; source snapshot, when present, identifies captured input bytes.".into(),
        "Extraction is not visual interpretation or verification of the depicted behavior.".into(),
    ];
    limitations.extend(origin.limitations.iter().map(|value| (*value).to_owned()));
    text.push_str("\n[Evidence limitations: ");
    text.push_str(&limitations.join(" "));
    text.push(']');
    let evidence = EvidenceBundle::new(vec![Evidence {
        source: origin.source.into(),
        location: origin.location.clone(),
        method: origin.method,
        producer: origin.producer.into(),
        kind: EvidenceKind::Observation,
        summary: text.clone(),
        representation: Representation::of_bytes("image/png", &png),
        limitations,
        context: EvidenceContext {
            coverage: Some(Coverage {
                extent: CoverageExtent::Partial,
                inspected: if origin.method == Method::Sample && origin.location == Location::Whole
                {
                    vec![]
                } else {
                    vec![origin.location]
                },
                omitted: vec![],
                truncated: false,
                failures: vec![],
            }),
            ..Default::default()
        },
    }])?;
    let mut output = ToolOutput::ok(text);
    output.data = Some(json!({
        "artifact": {
            "encoding": "base64",
            "media_type": "image/png",
            "data": STANDARD.encode(&png),
        }
    }));
    output.with_evidence(evidence)
}

fn artifact_image(ws: &Workspace, uri: &str) -> Result<ToolOutput, String> {
    let store = ws
        .artifacts()
        .ok_or_else(|| "artifact resources are unavailable in this workspace".to_string())?;
    let bytes = store
        .exact_bytes(uri, 16 * 1024 * 1024)
        .map_err(|error| format!("{error:#}"))?;
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return derived(
            format!(
                "Image: {uri} ({} bytes; attached to the next model request when vision is available)",
                bytes.len()
            ),
            &bytes,
            Origin {
                source: uri,
                location: Location::Whole,
                method: Method::Read,
                producer: "artifact",
                limitations: &[],
            },
        )
        .map_err(|error| format!("{error:#}"));
    }
    let media_type = if bytes.starts_with(b"\xFF\xD8\xFF") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    };
    if let Some(media_type) = media_type {
        let mut output = ToolOutput::ok(format!(
            "Image: {uri} ({} bytes, {media_type}; attached to the next model request when vision is available)",
            bytes.len()
        ));
        output.data = Some(json!({
            "artifact": {
                "encoding": "base64",
                "media_type": media_type,
                "data": STANDARD.encode(&bytes),
            }
        }));
        return Ok(output);
    }
    if let Ok(png) = rasterize_svg(&bytes) {
        return derived(
            format!(
                "Image: {uri} rasterized from SVG; attached to the next model request when vision is available"
            ),
            &png,
            Origin {
                source: uri,
                location: Location::Whole,
                method: Method::Render,
                producer: "resvg",
                limitations: &[],
            },
        )
        .map_err(|error| format!("{error:#}"));
    }
    Err(format!(
        "artifact {uri} is not a supported image (PNG, JPEG, GIF, WebP, or SVG)"
    ))
}

fn svg(ws: &Workspace, file: &str) -> Result<ToolOutput> {
    let path = resolve(ws, file)?;
    let png = rasterize_svg(&read_source(&path)?)?;
    derived(
        format!(
            "Image: {file} rasterized from SVG; attached to the next model request when vision is available"
        ),
        &png,
        Origin {
            source: file,
            location: Location::Whole,
            method: Method::Render,
            producer: "resvg",
            limitations: &[],
        },
    )
}

fn rasterize_svg(bytes: &[u8]) -> Result<Vec<u8>> {
    let tree = usvg::Tree::from_data(
        bytes,
        &usvg::Options::default(),
        &usvg::Resolvers::default(),
    )
    .context("SVG is not valid or cannot be parsed")?;
    let size = tree.size();
    let longest = size.width().max(size.height());
    ensure!(
        longest.is_finite() && longest > 0.0,
        "SVG has no drawable size"
    );
    let edge = policy::image_edge() as f32;
    let target = longest.max(MIN_SVG_EDGE).min(edge);
    let scale = target / longest;
    let width = (size.width() * scale).round().max(1.0) as u32;
    let height = (size.height() * scale).round().max(1.0) as u32;
    let mut pixmap =
        tiny_skia::Pixmap::new(width, height).context("SVG raster size is unsupported")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap
        .encode_png()
        .map_err(|error| anyhow!("encoding SVG raster: {error}"))
}

fn heic(path: &Path, file: &str, cancel: &AtomicBool) -> Result<ToolOutput> {
    let sips = tool(
        "sips",
        "HEIC reads use macOS sips; convert the file to PNG or JPEG first",
    )?;
    let dir = tempfile::tempdir().context("creating conversion directory")?;
    let out = dir.path().join("converted.png");
    let spec = CommandSpec::new(sips)
        .arg("-s")
        .arg("format")
        .arg("png")
        .arg("-Z")
        .arg("2048")
        .arg(path.as_os_str())
        .arg("--out")
        .arg(out.as_os_str());
    run(&spec, None, cancel, COMMAND_TIMEOUT).context("converting HEIC image")?;
    let png = bounded_output(&out).context("HEIC conversion produced no bounded image")?;
    derived(
        format!(
            "Image: {file} converted from HEIC; attached to the next model request when vision is available"
        ),
        &png,
        Origin {
            source: file,
            location: Location::Whole,
            method: Method::Render,
            producer: "sips",
            limitations: &[],
        },
    )
}

fn render_pdf_page(
    ws: &Workspace,
    file: &str,
    page: u32,
    cancel: &AtomicBool,
) -> Result<ToolOutput> {
    let bytes = source::read(ws, file)?;
    let (png, snapshot) = super::visual::render_pdf_page(file, &bytes, page, cancel)?;
    let output = derived(
        format!(
            "Image: {file} page {page} rendered from PDF; attached to the next model request when vision is available"
        ),
        &png,
        Origin {
            source: file,
            location: Location::Page { number: page },
            method: Method::Render,
            producer: "pdftoppm",
            limitations: &[
                "Only the selected page was rendered; no text or layout interpretation was performed.",
            ],
        },
    )?;
    with_snapshot(output, snapshot)
}

fn is_page(ext: &str) -> bool {
    matches!(ext, "html" | "htm" | "md" | "markdown")
}

/// Screenshot an HTML or Markdown file with installed headless Chromium, sealed offline: the copy
/// is rendered from a private directory under [`PAGE_POLICY`] with DNS resolution disabled.
fn render_page(
    ws: &Workspace,
    file: &str,
    ext: &str,
    browser: &crate::config::tools::browser::BrowserConfig,
    cancel: &AtomicBool,
) -> Result<ToolOutput> {
    let bytes = source::read(ws, file)?;
    ensure!(
        bytes.len() <= MAX_PAGE_SOURCE,
        "pages larger than {} MiB are not rendered",
        MAX_PAGE_SOURCE >> 20
    );
    let snapshot = source::snapshot(&bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let markdown = matches!(ext, "md" | "markdown");
    let page = if markdown {
        markdown::document(&text)
    } else {
        text.into_owned()
    };
    let chromium = crate::tools::net::browser::ensure_chromium(browser, ws.root(), cancel).context(
        "page rendering needs an installed Chrome or Chromium; install Chrome or set browser.chromium_executable",
    )?;
    let dir = tempfile::tempdir().context("creating page render directory")?;
    let input = dir.path().join("page.html");
    fs::write(&input, format!("{PAGE_POLICY}{page}"))?;
    let out = dir.path().join("page.png");
    let (width, height) = PAGE_VIEWPORT;
    let mut spec = CommandSpec::new(chromium);
    for arg in [
        "--headless",
        "--disable-gpu",
        "--hide-scrollbars",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-extensions",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-sync",
        "--mute-audio",
        "--host-resolver-rules=MAP * ~NOTFOUND",
        "--virtual-time-budget=3000",
    ] {
        spec = spec.arg(arg);
    }
    let page_url = url::Url::from_file_path(&input)
        .map_err(|()| anyhow!("page render path is not absolute"))?;
    let spec = spec
        .arg(format!(
            "--user-data-dir={}",
            dir.path().join("profile").display()
        ))
        .arg(format!("--window-size={width},{height}"))
        .arg(format!("--screenshot={}", out.display()))
        .arg(page_url.as_str());
    run(&spec, None, cancel, COMMAND_TIMEOUT).context("rendering page with Chromium")?;
    let png = bounded_output(&out).context("Chromium produced no bounded screenshot")?;
    let kind = if markdown { "Markdown" } else { "HTML" };
    let output = derived(
        format!(
            "Image: {file} rendered from {kind} in a {width}x{height} viewport; attached to the next model request when vision is available"
        ),
        &png,
        Origin {
            source: file,
            location: Location::Whole,
            method: Method::Render,
            producer: "chromium",
            limitations: &[
                "Only the first viewport was captured; content below it is not shown.",
                "Rendered offline: network, file and frame loads are blocked, so linked stylesheets, scripts, fonts and images other than inline or data: URLs are missing.",
                "Markdown uses Dial's minimal CommonMark/GFM writer, not a specific site's renderer.",
            ],
        },
    )?;
    with_snapshot(output, snapshot)
}

struct Probe {
    duration: Option<f64>,
    fps: Option<f64>,
    width: u64,
    height: u64,
    video_codec: String,
    audio_codec: Option<String>,
}

fn video(path: &Path, file: &str, selector: &str, cancel: &AtomicBool) -> Result<ToolOutput> {
    let probe = probe(path, cancel)?;
    if selector.is_empty() {
        let Some(duration) = probe.duration else {
            bail!("video has no duration; a preview sheet cannot be built");
        };
        let times: Vec<f64> = (0..PREVIEW_FRAMES)
            .map(|i| duration * (i as f64 + 0.5) / PREVIEW_FRAMES as f64)
            .collect();
        let (png, _) = contact_sheet(path, &probe, &times, cancel)?;
        return derived(
            describe_video(file, &probe),
            &png,
            Origin {
                source: file,
                location: Location::Whole,
                method: Method::Sample,
                producer: "ffmpeg",
                limitations: &[
                    "Preview sheet is sparse sampling, not continuous video coverage. Labels are requested seek times, not measured presentation timestamps. Audio was not interpreted.",
                ],
            },
        );
    }
    if let Some(times) = range_times(selector, &probe)? {
        let (start, end) = (times[0], times[times.len() - 1]);
        let (png, taken) = contact_sheet(path, &probe, &times, cancel)?;
        let spacing = if times.len() > 1 {
            format!(", {:.2} s apart", (end - start) / (times.len() - 1) as f64)
        } else {
            String::new()
        };
        return derived(
            format!(
                "Sheet of {file} from {} to {}: {taken} frames{spacing}, in time order, each labelled with its number and requested time. Read `{file}:<time>` for one frame at full size, or a narrower range for more detail.",
                sheet::label_clock(start),
                sheet::label_clock(end)
            ),
            &png,
            Origin {
                source: file,
                location: Location::Time {
                    start_ms: (start * 1000.0).round() as u64,
                    end_ms: (end * 1000.0).round() as u64,
                },
                method: Method::Sample,
                producer: "ffmpeg",
                limitations: &[
                    "Frames at requested seeks only; the moments between them are unseen. Labels are requested seek times, not measured presentation timestamps. Audio was not interpreted.",
                ],
            },
        );
    }
    let at = locate(selector, &probe)?;
    ensure!(
        at * 1000.0 < u64::MAX as f64,
        "video position exceeds evidence timestamp range"
    );
    let requested_ms = (at * 1000.0).round() as u64;
    let png = frame(path, at, cancel)?;
    derived(
        format!(
            "Frame requested at {at:.3} s of {file} ({}x{}); attached to the next model request when vision is available",
            probe.width, probe.height
        ),
        &png,
        Origin {
            source: file,
            location: Location::Time {
                start_ms: requested_ms,
                end_ms: requested_ms,
            },
            method: Method::Sample,
            producer: "ffmpeg",
            limitations: &[
                "Timestamp is the requested seek position, not a measured presentation timestamp. A single frame cannot establish a sequence of actions. Audio was not interpreted.",
            ],
        },
    )
}

/// Frame times for a `START-END` selector with an optional `@RATE` (`4fps` or `4`): every
/// 1/RATE s from START, or [`RANGE_FRAMES`] spread from START to END inclusive. `None` when the
/// selector is not a range. END past the video's end means its last moments.
fn range_times(selector: &str, probe: &Probe) -> Result<Option<Vec<f64>>> {
    let (span, rate) = match selector.split_once('@') {
        Some((span, rate)) => (span, Some(rate)),
        None => (selector, None),
    };
    let Some((from, to)) = span.split_once('-') else {
        ensure!(
            rate.is_none(),
            "a rate needs a range, such as `9s-12s@4fps`"
        );
        return Ok(None);
    };
    let start = locate(from.trim(), probe)?;
    let mut end = seconds(to.trim(), probe)?;
    if let Some(duration) = probe.duration {
        let last = probe.fps.map_or(0.05, |fps| 1.0 / fps);
        end = end.min((duration - last).max(0.0));
    }
    ensure!(end > start, "range `{span}` ends before it starts");
    let times: Vec<f64> = match rate {
        Some(rate) => {
            let per_second: f64 = rate
                .trim()
                .trim_end_matches("fps")
                .parse()
                .ok()
                .filter(|r: &f64| r.is_finite() && *r > 0.0)
                .with_context(|| {
                    format!(
                        "unrecognized rate `{rate}`; use a number of frames per second such as 4fps"
                    )
                })?;
            let count = ((end - start) * per_second + 1e-9).floor() as usize + 1;
            ensure!(
                count <= MAX_SHEET_FRAMES,
                "{count} frames at {per_second} fps is more than the {MAX_SHEET_FRAMES} one sheet holds; narrow the range or lower the rate"
            );
            (0..count).map(|i| start + i as f64 / per_second).collect()
        }
        None => {
            let available = probe.fps.map_or(RANGE_FRAMES, |fps| {
                ((end - start) * fps).floor() as usize + 1
            });
            let count = RANGE_FRAMES.min(available).max(2);
            (0..count)
                .map(|i| start + (end - start) * i as f64 / (count - 1) as f64)
                .collect()
        }
    };
    Ok(Some(times))
}

fn probe(path: &Path, cancel: &AtomicBool) -> Result<Probe> {
    let ffprobe = tool("ffprobe", FFMPEG_HINT)?;
    let spec = CommandSpec::new(ffprobe)
        .arg("-v")
        .arg("error")
        .arg("-print_format")
        .arg("json")
        .arg("-show_format")
        .arg("-show_streams")
        .arg(path.as_os_str());
    let out = run(&spec, None, cancel, COMMAND_TIMEOUT).context("reading video metadata")?;
    let value: Value =
        serde_json::from_slice(&out.stdout).context("ffprobe returned unreadable metadata")?;
    let empty = Vec::new();
    let streams = value["streams"].as_array().unwrap_or(&empty);
    let video = streams
        .iter()
        .find(|stream| stream["codec_type"] == "video")
        .context("file has no video stream")?;
    let audio_codec = streams
        .iter()
        .find(|stream| stream["codec_type"] == "audio")
        .and_then(|stream| stream["codec_name"].as_str())
        .map(str::to_string);
    let duration = value["format"]["duration"]
        .as_str()
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|seconds| seconds.is_finite() && *seconds > 0.0);
    let fps = video["avg_frame_rate"]
        .as_str()
        .and_then(parse_rate)
        .or_else(|| video["r_frame_rate"].as_str().and_then(parse_rate));
    Ok(Probe {
        duration,
        fps,
        width: video["width"].as_u64().unwrap_or(0),
        height: video["height"].as_u64().unwrap_or(0),
        video_codec: video["codec_name"]
            .as_str()
            .unwrap_or("unknown")
            .to_string(),
        audio_codec,
    })
}

/// Parses an ffprobe rational such as `30000/1001`.
fn parse_rate(text: &str) -> Option<f64> {
    let (numerator, denominator) = text.split_once('/')?;
    let numerator: f64 = numerator.parse().ok()?;
    let denominator: f64 = denominator.parse().ok()?;
    (numerator > 0.0 && denominator > 0.0).then(|| numerator / denominator)
}

fn describe_video(file: &str, probe: &Probe) -> String {
    let duration = probe
        .duration
        .map_or_else(|| "unknown duration".to_string(), |d| format!("{d:.2} s"));
    let fps = probe
        .fps
        .map_or_else(String::new, |fps| format!(", {fps:.2} fps"));
    let audio = probe
        .audio_codec
        .as_deref()
        .map_or_else(String::new, |codec| format!(", {codec} audio"));
    format!(
        "Video: {file} ({}x{} {}{audio}, {duration}{fps}). Preview sheet attached: {PREVIEW_FRAMES} evenly spaced frames, each labelled with its number and requested time. Read `{file}:9s-12s` for a sheet of one stretch (add `@4fps` for a set rate, at most {MAX_SHEET_FRAMES} frames), or `{file}:<time>` (e.g. 90s, 12.5s, 01:23) or `{file}:<frame>` for one frame.",
        probe.width, probe.height, probe.video_codec
    )
}

/// Cell size for `count` frames of this video: three across up to 12, four beyond.
fn sheet_cells(probe: &Probe, count: usize) -> (usize, usize, usize) {
    let columns = if count <= 12 { 3 } else { 4 };
    let width = (SHEET_WIDTH / columns) & !1;
    let height = if probe.width > 0 && probe.height > 0 {
        width * probe.height as usize / probe.width as usize
    } else {
        width * 9 / 16
    };
    (columns, width, height.clamp(120, width * 4 / 3) & !1)
}

/// A labelled contact sheet of the frames at `times`, as PNG, and how many frames it holds.
/// Frames that cannot be decoded leave a gap in the numbering rather than a wrong label.
fn contact_sheet(
    path: &Path,
    probe: &Probe,
    times: &[f64],
    cancel: &AtomicBool,
) -> Result<(Vec<u8>, usize)> {
    let ffmpeg = tool("ffmpeg", FFMPEG_HINT)?;
    let (columns, width, height) = sheet_cells(probe, times.len());
    let fit = format!(
        "scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2"
    );
    let mut cells = Vec::new();
    for (i, at) in times.iter().enumerate() {
        let spec = CommandSpec::new(&ffmpeg)
            .arg("-nostdin")
            .arg("-v")
            .arg("error")
            .arg("-ss")
            .arg(format!("{at:.3}"))
            .arg("-i")
            .arg(path.as_os_str())
            .arg("-frames:v")
            .arg("1")
            .arg("-an")
            .arg("-vf")
            .arg(&fit)
            .arg("-f")
            .arg("rawvideo")
            .arg("-pix_fmt")
            .arg("rgb24")
            .arg("-");
        let out = run(&spec, None, cancel, COMMAND_TIMEOUT).context("extracting a sheet frame")?;
        if out.stdout.len() == width * height * 3 {
            cells.push(sheet::Cell {
                rgb: out.stdout,
                label: format!("#{} {}", i + 1, sheet::label_clock(*at)),
                marked: false,
            });
        }
    }
    ensure!(!cells.is_empty(), "ffmpeg produced no frames for the sheet");
    let taken = cells.len();
    let (w, h, rgb) = sheet::compose(&cells, width, height, columns);
    let image = image::RgbImage::from_raw(w as u32, h as u32, rgb)
        .context("contact sheet has the wrong size")?;
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .context("encoding the contact sheet")?;
    Ok((png, taken))
}

fn frame(path: &Path, at: f64, cancel: &AtomicBool) -> Result<Vec<u8>> {
    let ffmpeg = tool("ffmpeg", FFMPEG_HINT)?;
    let spec = CommandSpec::new(ffmpeg)
        .arg("-nostdin")
        .arg("-v")
        .arg("error")
        .arg("-ss")
        .arg(format!("{at:.3}"))
        .arg("-i")
        .arg(path.as_os_str())
        .arg("-vf")
        .arg("scale=2048:2048:force_original_aspect_ratio=decrease")
        .arg("-frames:v")
        .arg("1")
        .arg("-f")
        .arg("image2pipe")
        .arg("-vcodec")
        .arg("png")
        .arg("-");
    let out = run(&spec, None, cancel, COMMAND_TIMEOUT).context("extracting video frame")?;
    ensure!(
        !out.stdout.is_empty(),
        "ffmpeg produced no frame at {at:.3} s"
    );
    Ok(out.stdout)
}

/// Resolves a video selector to seconds: a frame number (0-based), a clock (`01:23`,
/// `1:02:03`), or a unit duration (`90s`, `1h5m42s`, `12.5s`).
fn locate(selector: &str, probe: &Probe) -> Result<f64> {
    let seconds = seconds(selector, probe)?;
    if let Some(duration) = probe.duration {
        ensure!(
            seconds < duration,
            "position {selector} is beyond the video duration of {duration:.3} s"
        );
    }
    Ok(seconds)
}

/// [`locate`] without the duration check, for the end of a range.
fn seconds(selector: &str, probe: &Probe) -> Result<f64> {
    let seconds = if selector.bytes().all(|b| b.is_ascii_digit()) {
        let frame: u64 = selector
            .parse()
            .context("video frame number is out of range")?;
        let fps = probe
            .fps
            .context("this video reports no frame rate; use a time selector such as 90s")?;
        frame as f64 / fps
    } else if selector.contains(':') {
        parse_clock(selector)
            .with_context(|| format!("unrecognized clock selector `{selector}`"))?
    } else {
        parse_units(selector).with_context(|| {
            format!(
                "unrecognized video selector `{selector}`; use a frame number, 01:23, 1h5m42s, or a range such as 9s-12s"
            )
        })?
    };
    ensure!(
        seconds.is_finite() && seconds >= 0.0,
        "video position must be a non-negative time"
    );
    Ok(seconds)
}

fn parse_clock(text: &str) -> Option<f64> {
    let parts: Vec<f64> = text
        .split(':')
        .map(|part| part.parse::<f64>().ok())
        .collect::<Option<_>>()?;
    (parts.len() == 2 || parts.len() == 3).then(|| parts.iter().fold(0.0, |acc, p| acc * 60.0 + p))
}

fn parse_units(text: &str) -> Option<f64> {
    let mut total = 0.0;
    let mut number = String::new();
    let mut units = 0;
    for ch in text.chars() {
        match ch {
            '0'..='9' | '.' => number.push(ch),
            'h' | 'm' | 's' => {
                let value: f64 = number.parse().ok()?;
                number.clear();
                total += value
                    * match ch {
                        'h' => 3600.0,
                        'm' => 60.0,
                        _ => 1.0,
                    };
                units += 1;
            }
            _ => return None,
        }
    }
    (number.is_empty() && units > 0).then_some(total)
}

mod markdown;
pub(in crate::tools::fs) mod sheet;
#[cfg(test)]
mod tests;
