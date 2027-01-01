//! Native on-device screen OCR for reading text and clickable bounding boxes
//! inside PDFs, images, canvas apps, VMs, and unlabeled widgets.
//!
//! - **macOS:** Apple Vision (`VNRecognizeTextRequest`) via `dial-capture-helper ocr`.
//! - **Windows:** `Windows.Media.Ocr.OcrEngine` via PowerShell.
//! - **Linux:** `tesseract` CLI (`tesseract <png> stdout tsv`).

use image::RgbaImage;
#[cfg(any(dial_desktop_macos, dial_desktop_windows, test))]
use serde::Deserialize;

#[cfg(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux, test))]
use super::types::OcrLine;
use super::{
    error::{CoreResult, DesktopError},
    types::OcrResult,
};

/// Recognizes text and clickable bounding boxes in `image` (in `image` pixel coordinates).
pub(crate) fn recognize(image: &RgbaImage) -> CoreResult<OcrResult> {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return Ok(OcrResult {
            text: String::new(),
            lines: Vec::new(),
            width,
            height,
            engine: "empty".to_string(),
        });
    }
    #[cfg(dial_desktop_macos)]
    {
        let png = super::frame::encode_png(image.clone())?;
        super::macos::ocr_png(&png, width, height)
    }
    #[cfg(dial_desktop_windows)]
    {
        recognize_windows(image, width, height)
    }
    #[cfg(dial_desktop_linux)]
    {
        recognize_linux(image, width, height)
    }
    #[cfg(not(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux)))]
    {
        let _ = (width, height);
        Err(DesktopError::unsupported(
            "native screen OCR is not supported on this platform",
        ))
    }
}

#[cfg(any(dial_desktop_macos, test))]
#[derive(Deserialize)]
struct NormalizedOcrOutput {
    engine: String,
    lines: Vec<NormalizedOcrLine>,
}

#[cfg(any(dial_desktop_macos, test))]
#[derive(Deserialize)]
struct NormalizedOcrLine {
    text: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    #[serde(default)]
    confidence: Option<f32>,
}

/// Parses JSON with normalized `[0, 1]` top-left bounding boxes (from macOS Vision).
#[cfg(any(dial_desktop_macos, test))]
pub(crate) fn parse_normalized_vision_json(
    raw: &str,
    width: u32,
    height: u32,
) -> CoreResult<OcrResult> {
    let parsed: NormalizedOcrOutput = serde_json::from_str(raw.trim())
        .map_err(|e| DesktopError::internal(format!("failed to parse Vision OCR JSON: {e}")))?;
    let mut lines: Vec<OcrLine> = parsed
        .lines
        .into_iter()
        .filter_map(|line| {
            let text = line.text.trim().to_string();
            if text.is_empty() {
                return None;
            }
            let x = (line.x.clamp(0.0, 1.0) * f64::from(width)).round() as u32;
            let y = (line.y.clamp(0.0, 1.0) * f64::from(height)).round() as u32;
            let w = ((line.width.clamp(0.0, 1.0) * f64::from(width)).round() as u32).max(1);
            let h = ((line.height.clamp(0.0, 1.0) * f64::from(height)).round() as u32).max(1);
            let x = x.min(width.saturating_sub(1));
            let y = y.min(height.saturating_sub(1));
            let w = w.min(width.saturating_sub(x)).max(1);
            let h = h.min(height.saturating_sub(y)).max(1);
            Some(OcrLine {
                text,
                x,
                y,
                width: w,
                height: h,
                cx: x + w / 2,
                cy: y + h / 2,
                confidence: line.confidence,
            })
        })
        .collect();
    // Sort top-to-bottom, left-to-right for natural reading order.
    lines.sort_by_key(|l| (l.y / 8, l.x));
    let text = lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    Ok(OcrResult {
        text,
        lines,
        width,
        height,
        engine: parsed.engine,
    })
}

/// Parses `tesseract <file> stdout tsv` output into line-grouped `OcrLine` entries.
#[cfg(any(dial_desktop_linux, test))]
pub(crate) fn parse_tesseract_tsv(tsv: &str, width: u32, height: u32) -> OcrResult {
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct LineAcc {
        words: Vec<String>,
        min_x: u32,
        min_y: u32,
        max_x: u32,
        max_y: u32,
        conf_sum: f32,
        conf_count: u32,
    }

    let mut groups: BTreeMap<(u32, u32, u32, u32), LineAcc> = BTreeMap::new();
    for (idx, row) in tsv.lines().enumerate() {
        if idx == 0 {
            continue; // header
        }
        let cols: Vec<&str> = row.split('\t').collect();
        if cols.len() < 12 {
            continue;
        }
        let text = cols[11].trim();
        if text.is_empty() {
            continue;
        }
        let page: u32 = cols[1].parse().unwrap_or(0);
        let block: u32 = cols[2].parse().unwrap_or(0);
        let par: u32 = cols[3].parse().unwrap_or(0);
        let line: u32 = cols[4].parse().unwrap_or(0);
        let left: u32 = cols[6].parse().unwrap_or(0);
        let top: u32 = cols[7].parse().unwrap_or(0);
        let w: u32 = cols[8].parse().unwrap_or(0);
        let h: u32 = cols[9].parse().unwrap_or(0);
        let conf: f32 = cols[10].parse().unwrap_or(-1.0);
        let entry = groups
            .entry((page, block, par, line))
            .or_insert_with(|| LineAcc {
                min_x: u32::MAX,
                min_y: u32::MAX,
                ..Default::default()
            });
        entry.words.push(text.to_string());
        entry.min_x = entry.min_x.min(left);
        entry.min_y = entry.min_y.min(top);
        entry.max_x = entry.max_x.max(left.saturating_add(w));
        entry.max_y = entry.max_y.max(top.saturating_add(h));
        if conf >= 0.0 {
            entry.conf_sum += (conf / 100.0).clamp(0.0, 1.0);
            entry.conf_count += 1;
        }
    }

    let mut lines: Vec<OcrLine> = groups
        .into_values()
        .filter(|acc| !acc.words.is_empty() && acc.min_x < u32::MAX)
        .map(|acc| {
            let x = acc.min_x.min(width.saturating_sub(1));
            let y = acc.min_y.min(height.saturating_sub(1));
            let w = acc
                .max_x
                .saturating_sub(acc.min_x)
                .max(1)
                .min(width.saturating_sub(x))
                .max(1);
            let h = acc
                .max_y
                .saturating_sub(acc.min_y)
                .max(1)
                .min(height.saturating_sub(y))
                .max(1);
            OcrLine {
                text: acc.words.join(" "),
                x,
                y,
                width: w,
                height: h,
                cx: x + w / 2,
                cy: y + h / 2,
                confidence: (acc.conf_count > 0).then(|| acc.conf_sum / acc.conf_count as f32),
            }
        })
        .collect();
    lines.sort_by_key(|l| (l.y / 8, l.x));
    let text = lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    OcrResult {
        text,
        lines,
        width,
        height,
        engine: "tesseract".to_string(),
    }
}

#[cfg(dial_desktop_linux)]
fn recognize_linux(image: &RgbaImage, width: u32, height: u32) -> CoreResult<OcrResult> {
    use std::process::{Command, Stdio};
    let png = super::frame::encode_png(image.clone())?;
    let mut temp = tempfile::Builder::new()
        .prefix("dial-ocr-")
        .suffix(".png")
        .tempfile()
        .map_err(|e| DesktopError::internal(format!("failed to create OCR temp file: {e}")))?;
    std::io::Write::write_all(&mut temp, &png)
        .map_err(|e| DesktopError::internal(format!("failed to write OCR temp image: {e}")))?;
    let output = crate::platform::process::spawn(
        Command::new("tesseract")
            .arg(temp.path())
            .arg("stdout")
            .arg("tsv")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            DesktopError::unsupported(
                "screen OCR on Linux requires 'tesseract' (install tesseract-ocr)",
            )
        } else {
            DesktopError::internal(format!("failed to launch tesseract: {e}"))
        }
    })?
    .wait_with_output()
    .map_err(|e| DesktopError::internal(format!("tesseract OCR failed: {e}")))?;
    if !output.status.success() {
        return Err(DesktopError::internal(format!(
            "tesseract exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(parse_tesseract_tsv(
        &String::from_utf8_lossy(&output.stdout),
        width,
        height,
    ))
}

#[cfg(dial_desktop_windows)]
fn recognize_windows(image: &RgbaImage, width: u32, height: u32) -> CoreResult<OcrResult> {
    use std::process::{Command, Stdio};
    let png = super::frame::encode_png(image.clone())?;
    let mut temp = tempfile::Builder::new()
        .prefix("dial-ocr-")
        .suffix(".png")
        .tempfile()
        .map_err(|e| DesktopError::internal(format!("failed to create OCR temp file: {e}")))?;
    std::io::Write::write_all(&mut temp, &png)
        .map_err(|e| DesktopError::internal(format!("failed to write OCR temp image: {e}")))?;
    let script = r#"
param([string]$Path)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($WinRtTask, $ResultType) {
    $asTask = $asTaskGeneric.MakeGenericMethod($ResultType)
    $netTask = $asTask.Invoke($null, @($WinRtTask))
    $netTask.Wait(-1) | Out-Null
    $netTask.Result
}
[Windows.Storage.StorageFile, Windows.Storage, ContentType=WindowsRuntime] | Out-Null
[Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics.Imaging, ContentType=WindowsRuntime] | Out-Null
[Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType=WindowsRuntime] | Out-Null
$file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($Path)) ([Windows.Storage.StorageFile])
$stream = Await ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
$decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
$bitmap = Await ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
$engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
if (-not $engine) { throw 'Windows.Media.Ocr.OcrEngine is unavailable for current user languages' }
$res = Await ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
$lines = @()
foreach ($line in $res.Lines) {
    $minX = [double]::MaxValue; $minY = [double]::MaxValue; $maxX = 0.0; $maxY = 0.0
    foreach ($w in $line.Words) {
        $r = $w.BoundingRect
        if ($r.X -lt $minX) { $minX = $r.X }
        if ($r.Y -lt $minY) { $minY = $r.Y }
        if (($r.X + $r.Width) -gt $maxX) { $maxX = $r.X + $r.Width }
        if (($r.Y + $r.Height) -gt $maxY) { $maxY = $r.Y + $r.Height }
    }
    if ($minX -lt [double]::MaxValue) {
        $lines += @{ text = $line.Text; x = [int][Math]::Round($minX); y = [int][Math]::Round($minY); width = [int][Math]::Max(1, [Math]::Round($maxX - $minX)); height = [int][Math]::Max(1, [Math]::Round($maxY - $minY)) }
    }
}
@{ lines = $lines } | ConvertTo-Json -Compress -Depth 4
"#;
    let output = crate::platform::process::spawn(
        Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", script, "-Path"])
            .arg(temp.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .map_err(|e| DesktopError::internal(format!("failed to launch Windows OCR: {e}")))?
    .wait_with_output()
    .map_err(|e| DesktopError::internal(format!("Windows OCR failed: {e}")))?;
    if !output.status.success() {
        return Err(DesktopError::internal(format!(
            "Windows OCR failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    #[derive(Deserialize)]
    struct WinOcrOut {
        #[serde(default)]
        lines: Vec<WinOcrLine>,
    }
    #[derive(Deserialize)]
    struct WinOcrLine {
        text: String,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    }
    let parsed: WinOcrOut = serde_json::from_slice(&output.stdout)
        .map_err(|e| DesktopError::internal(format!("failed to parse Windows OCR JSON: {e}")))?;
    let mut lines: Vec<OcrLine> = parsed
        .lines
        .into_iter()
        .filter(|l| !l.text.trim().is_empty())
        .map(|l| {
            let x = l.x.min(width.saturating_sub(1));
            let y = l.y.min(height.saturating_sub(1));
            let w = l.width.max(1).min(width.saturating_sub(x)).max(1);
            let h = l.height.max(1).min(height.saturating_sub(y)).max(1);
            OcrLine {
                text: l.text.trim().to_string(),
                x,
                y,
                width: w,
                height: h,
                cx: x + w / 2,
                cy: y + h / 2,
                confidence: None,
            }
        })
        .collect();
    lines.sort_by_key(|l| (l.y / 8, l.x));
    let text = lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    Ok(OcrResult {
        text,
        lines,
        width,
        height,
        engine: "windows-ocr".to_string(),
    })
}

#[cfg(test)]
mod tests;
