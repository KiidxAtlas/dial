use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::computer::desktop::DesktopSession;
use crate::computer::desktop::applications::{ApplicationOpenOptions, ApplicationQuery};
use crate::computer::desktop::error::{DesktopError, ErrorCode};
use crate::computer::desktop::types::{
    AxQuery, AxSnapshotOptions, BatchOptions, BatchStep, CaptureCaps, CaptureRegion,
    ClipboardImage, DesktopPoint, HoldOptions, PointerOptions, WindowAction, WindowBounds,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputerError {
    pub name: String,
    pub message: String,
    pub stack: Option<String>,
    pub is_tool_error: bool,
    pub is_abort: bool,
}

pub type ComputerResult<T> = Result<T, ComputerError>;

impl ComputerError {
    pub fn tool(message: impl Into<String>) -> Self {
        Self {
            name: "ToolError".into(),
            message: message.into(),
            stack: None,
            is_tool_error: true,
            is_abort: false,
        }
    }

    pub fn abort(message: impl Into<String>) -> Self {
        Self {
            name: "ToolAbortError".into(),
            message: message.into(),
            stack: None,
            is_tool_error: false,
            is_abort: true,
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            name: "Error".into(),
            message: message.into(),
            stack: None,
            is_tool_error: false,
            is_abort: false,
        }
    }

    pub fn to_payload(&self) -> Value {
        let mut payload = json!({
            "name": self.name,
            "message": self.message,
            "isToolError": self.is_tool_error,
            "isAbort": self.is_abort,
        });
        if let Some(stack) = &self.stack {
            payload["stack"] = json!(stack);
        }
        payload
    }

    pub fn from_payload(value: &Value) -> Self {
        Self {
            name: value
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Error")
                .to_owned(),
            message: value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Computer worker error")
                .to_owned(),
            stack: value
                .get("stack")
                .and_then(Value::as_str)
                .map(str::to_owned),
            is_tool_error: value
                .get("isToolError")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            is_abort: value
                .get("isAbort")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }
}

impl fmt::Display for ComputerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ComputerError {}

pub fn desktop_error(error: DesktopError) -> ComputerError {
    let is_abort = matches!(error.code, ErrorCode::Cancelled | ErrorCode::Closed);
    let message = if error.code == ErrorCode::WindowNotFound {
        format!(
            "{}. Verify app, title and bounds in a fresh windows() listing before resolving an ID again. Recapture before pointer input; never substitute a sibling or focused window.",
            error.message
        )
    } else {
        error.message
    };
    ComputerError {
        name: "Error".into(),
        message,
        stack: None,
        is_tool_error: false,
        is_abort,
    }
}

fn parse<T: DeserializeOwned>(method: &str, args: Value) -> ComputerResult<T> {
    let args = if args.is_null() {
        Value::Object(Default::default())
    } else {
        args
    };
    serde_json::from_value(args)
        .map_err(|e| ComputerError::tool(format!("Invalid arguments for {method}: {e}")))
}

fn out<T: Serialize>(value: T) -> ComputerResult<Value> {
    serde_json::to_value(value).map_err(|e| ComputerError::internal(e.to_string()))
}

fn ok<T: Serialize>(result: Result<T, DesktopError>) -> ComputerResult<Value> {
    out(result.map_err(desktop_error)?)
}

fn unit(result: Result<(), DesktopError>) -> ComputerResult<Value> {
    result.map(|()| Value::Null).map_err(desktop_error)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListApplicationsArgs {
    options: Option<ApplicationQuery>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenApplicationArgs {
    id: String,
    options: Option<ApplicationOpenOptions>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ObserveArgs {
    target: String,
    caps: Option<CaptureCaps>,
    ax_options: Option<AxSnapshotOptions>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MenuItemsArgs {
    target: String,
    path: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MenuSelectArgs {
    target: String,
    path: Vec<String>,
    options: Option<crate::computer::desktop::MenuSelectOptions>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WindowIdArgs {
    window_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HoldKeysArgs {
    target: String,
    keys: Vec<String>,
    options: HoldOptions,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HoldMouseArgs {
    target: String,
    x: f64,
    y: f64,
    options: HoldOptions,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CaptureArgs {
    target: String,
    caps: Option<CaptureCaps>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BatchArgs {
    target: String,
    steps: Vec<BatchStep>,
    options: Option<BatchOptions>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CaptureRegionArgs {
    target: String,
    region: CaptureRegion,
    caps: Option<CaptureCaps>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PointArgs {
    target: String,
    x: f64,
    y: f64,
    opts: Option<PointerOptions>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DragArgs {
    target: String,
    path: Vec<DesktopPoint>,
    opts: Option<PointerOptions>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScrollArgs {
    target: String,
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
    opts: Option<PointerOptions>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TypeTextArgs {
    target: String,
    text: String,
    opts: Option<PointerOptions>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeyChordArgs {
    target: String,
    keys: Vec<String>,
    opts: Option<PointerOptions>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AxSnapshotArgs {
    target: String,
    opts: Option<AxSnapshotOptions>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AxQueryArgs {
    target: String,
    query: AxQuery,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AxElementAtArgs {
    target: String,
    x: f64,
    y: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReferenceArgs {
    reference: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AxPerformArgs {
    reference: String,
    action: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AxSetValueArgs {
    reference: String,
    value: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AxClickArgs {
    reference: String,
    opts: Option<PointerOptions>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClipboardWriteArgs {
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClipboardWriteImageArgs {
    #[serde(default)]
    data: Option<String>,
    #[serde(default)]
    path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetWindowBoundsArgs {
    window_id: String,
    bounds: WindowBounds,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WindowActionArgs {
    window_id: String,
    action: WindowAction,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeyStateArgs {
    target: String,
    key: String,
    opts: Option<PointerOptions>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuitApplicationArgs {
    id: String,
    #[serde(default)]
    force: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenUrlArgs {
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenPathArgs {
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskStartArgs {
    task_id: String,
    goal: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskIdArgs {
    task_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskRecordStepArgs {
    task_id: String,
    step: crate::computer::task_record::RecordedStep,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskResumeArgs {
    task_id: String,
    answer: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskCompleteArgs {
    task_id: String,
    #[serde(default)]
    evidence: Value,
}

#[cfg(target_os = "macos")]
fn clipboard_candidates(write: bool) -> Vec<(&'static str, Vec<&'static str>)> {
    vec![if write {
        ("pbcopy", vec![])
    } else {
        ("pbpaste", vec![])
    }]
}

#[cfg(target_os = "linux")]
fn clipboard_candidates(write: bool) -> Vec<(&'static str, Vec<&'static str>)> {
    use super::linux_display::DisplayServer;
    let mut list = Vec::new();
    if DisplayServer::current() == DisplayServer::Wayland {
        list.push(if write {
            ("wl-copy", vec![])
        } else {
            ("wl-paste", vec!["--no-newline"])
        });
    }
    list.push(if write {
        ("xclip", vec!["-selection", "clipboard", "-i"])
    } else {
        ("xclip", vec!["-selection", "clipboard", "-o"])
    });
    list.push(if write {
        ("xsel", vec!["--clipboard", "--input"])
    } else {
        ("xsel", vec!["--clipboard", "--output"])
    });
    list
}

// Do not use the PowerShell object formatter or the console code page for text transport:
// both pipe ends carry raw UTF-8 without a BOM, and neither end rewrites line separators.
#[cfg(windows)]
const WINDOWS_CLIPBOARD_WRITE: &str = "\
    $buf = New-Object IO.MemoryStream; [Console]::OpenStandardInput().CopyTo($buf); \
    $text = [Text.Encoding]::UTF8.GetString($buf.ToArray()); \
    if ($text.Contains([char]0)) { throw 'Windows clipboard text cannot contain NUL' }; \
    if ($text.Length -eq 0) { $clip::Clear() } else { $clip::SetText($text) }";
#[cfg(windows)]
const WINDOWS_CLIPBOARD_READ: &str = "\
    $bytes = [Text.Encoding]::UTF8.GetBytes($clip::GetText()); \
    [Console]::OpenStandardOutput().Write($bytes, 0, $bytes.Length)";

#[cfg(windows)]
fn clipboard_candidates(write: bool) -> Vec<(&'static str, Vec<&'static str>)> {
    vec![(
        "powershell.exe",
        vec![
            "-NoProfile",
            "-NonInteractive",
            "-Sta",
            "-Command",
            "$ErrorActionPreference = 'Stop'; Add-Type -AssemblyName System.Windows.Forms; \
             $clip = [System.Windows.Forms.Clipboard];",
            if write {
                WINDOWS_CLIPBOARD_WRITE
            } else {
                WINDOWS_CLIPBOARD_READ
            },
        ],
    )]
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn clipboard_candidates(_write: bool) -> Vec<(&'static str, Vec<&'static str>)> {
    Vec::new()
}

/// Clipboard helpers normally answer at once; a stalled selection owner must not hang the call.
const CLIPBOARD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Largest clipboard text read back.
const CLIPBOARD_MAX_BYTES: u64 = 16 << 20;

/// Why one clipboard helper did not produce a result.
enum ClipboardFailure {
    /// The helper is not installed; another candidate may still work.
    Missing(String),
    /// The helper ran and failed; its message beats any later "not installed" error.
    Failed(String),
}

/// Runs one helper with a deadline. Only the leader is killed on timeout: writers such as
/// `xclip -i` and `wl-copy` fork a server that must outlive them to keep owning the selection.
fn run_clipboard(
    program: &str,
    args: &[&str],
    stdin: Option<&str>,
    timeout: std::time::Duration,
) -> Result<String, ClipboardFailure> {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    let failed = |error: std::io::Error| ClipboardFailure::Failed(format!("{program}: {error}"));
    let reading = stdin.is_none();
    let piped_if = |yes: bool| if yes { Stdio::piped() } else { Stdio::null() };
    let mut child = crate::platform::process::spawn(
        Command::new(program)
            .args(args)
            .stdin(piped_if(!reading))
            .stdout(piped_if(reading))
            // Unix selection owners can fork and keep stderr open. Windows PowerShell
            // exits after the write, so capture its failure (e.g. text containing NUL).
            .stderr(piped_if(reading || cfg!(windows))),
    )
    .map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => ClipboardFailure::Missing(format!("{program}: {error}")),
        _ => failed(error),
    })?;
    let writer = match (stdin, child.stdin.take()) {
        (Some(text), Some(mut pipe)) => {
            let text = text.to_owned();
            Some(std::thread::spawn(move || pipe.write_all(text.as_bytes())))
        }
        _ => None,
    };
    // Reads past `limit` are drained so an oversized helper still exits instead of blocking.
    let capture = |pipe: Option<Box<dyn Read + Send>>, limit: u64| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                (&mut pipe).take(limit).read_to_end(&mut bytes)?;
                std::io::copy(&mut pipe, &mut std::io::sink())?;
            }
            Ok::<_, std::io::Error>(bytes)
        })
    };
    let stdout = capture(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        CLIPBOARD_MAX_BYTES + 1,
    );
    let stderr = capture(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        64 * 1024,
    );
    let started = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(failed)? {
            break status;
        }
        if started.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ClipboardFailure::Failed(format!(
                "{program} did not finish within {} seconds",
                timeout.as_secs()
            )));
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let join = |handle: std::thread::JoinHandle<std::io::Result<Vec<u8>>>| {
        handle
            .join()
            .unwrap_or_else(|_| Err(std::io::Error::other("reader panicked")))
    };
    let output = join(stdout).map_err(failed)?;
    let errors = join(stderr).unwrap_or_default();
    if let Some(writer) = writer {
        writer
            .join()
            .unwrap_or_else(|_| Err(std::io::Error::other("writer panicked")))
            .map_err(failed)?;
    }
    if !status.success() {
        return Err(ClipboardFailure::Failed(format!(
            "{program} exited with {status}: {}",
            String::from_utf8_lossy(&errors).trim()
        )));
    }
    if output.len() as u64 > CLIPBOARD_MAX_BYTES {
        return Err(ClipboardFailure::Failed(format!(
            "clipboard text exceeds {} MiB",
            CLIPBOARD_MAX_BYTES >> 20
        )));
    }
    Ok(String::from_utf8_lossy(&output).into_owned())
}

fn clipboard_run(write: bool, stdin: Option<&str>) -> ComputerResult<String> {
    let (mut failed, mut missing) = (None, None);
    for (program, args) in clipboard_candidates(write) {
        match run_clipboard(program, &args, stdin, CLIPBOARD_TIMEOUT) {
            Ok(text) => return Ok(text),
            Err(ClipboardFailure::Failed(error)) => {
                failed.get_or_insert(error);
            }
            Err(ClipboardFailure::Missing(error)) => {
                missing.get_or_insert(error);
            }
        }
    }
    Err(ComputerError::tool(failed.or(missing).unwrap_or_else(
        || "Clipboard is not supported on this platform".to_owned(),
    )))
}

/// Bounded direct clipboard access for a caller that already owns user consent.
pub fn read_clipboard_text() -> ComputerResult<String> {
    clipboard_run(false, None)
}

/// Write through the local clipboard provider; never emit a terminal escape sequence.
pub fn write_clipboard_text(text: &str) -> ComputerResult<()> {
    clipboard_run(true, Some(text)).map(|_| ())
}

fn clipboard_read() -> ComputerResult<Value> {
    out(read_clipboard_text()?)
}

fn clipboard_write(text: &str) -> ComputerResult<Value> {
    write_clipboard_text(text)?;
    Ok(Value::Null)
}

fn read_clipboard_image() -> ComputerResult<Option<ClipboardImage>> {
    #[cfg(target_os = "macos")]
    {
        use std::process::{Command, Stdio};
        let temp = tempfile::Builder::new()
            .prefix("dial-clip-img-")
            .suffix(".png")
            .tempfile()
            .map_err(|e| ComputerError::internal(format!("failed to create temp file: {e}")))?;
        let script = r#"
ObjC.import('AppKit');
function run(argv) {
    var pb = $.NSPasteboard.generalPasteboard;
    var img = $.NSImage.alloc.initWithPasteboard(pb);
    if (!img || img.isNil()) return "empty";
    var tiff = img.TIFFRepresentation;
    if (!tiff || tiff.isNil()) return "empty";
    var rep = $.NSBitmapImageRep.imageRepWithData(tiff);
    if (!rep || rep.isNil()) return "empty";
    var png = rep.representationUsingTypeProperties($.NSBitmapImageFileTypePNG, $({}));
    if (!png || png.isNil()) return "empty";
    png.writeToFileAtomically(argv[0], true);
    return "ok";
}
"#;
        let output = crate::platform::process::spawn(
            Command::new("osascript")
                .args(["-l", "JavaScript", "-e", script])
                .arg(temp.path())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )
        .map_err(|e| ComputerError::tool(format!("osascript clipboard image read failed: {e}")))?
        .wait_with_output()
        .map_err(|e| ComputerError::tool(format!("osascript clipboard image read failed: {e}")))?;
        if !output.status.success() {
            return Err(ComputerError::tool(format!(
                "clipboard image read failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        if String::from_utf8_lossy(&output.stdout).trim() != "ok" {
            return Ok(None);
        }
        let bytes = std::fs::read(temp.path())
            .map_err(|e| ComputerError::internal(format!("failed to read clipboard PNG: {e}")))?;
        let decoded = image::load_from_memory(&bytes)
            .map_err(|e| ComputerError::internal(format!("invalid clipboard PNG: {e}")))?;
        Ok(Some(ClipboardImage {
            data: bytes,
            width: decoded.width(),
            height: decoded.height(),
        }))
    }
    #[cfg(windows)]
    {
        use std::process::{Command, Stdio};
        let temp = tempfile::Builder::new()
            .prefix("dial-clip-img-")
            .suffix(".png")
            .tempfile()
            .map_err(|e| ComputerError::internal(format!("failed to create temp file: {e}")))?;
        let script = r#"
param([string]$Path)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$img = [System.Windows.Forms.Clipboard]::GetImage()
if (-not $img) { Write-Output 'empty'; exit 0 }
$img.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
Write-Output 'ok'
"#;
        let output = crate::platform::process::spawn(
            Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Sta",
                    "-Command",
                    script,
                    "-Path",
                ])
                .arg(temp.path())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )
        .map_err(|e| ComputerError::tool(format!("clipboard image read failed: {e}")))?
        .wait_with_output()
        .map_err(|e| ComputerError::tool(format!("clipboard image read failed: {e}")))?;
        if !output.status.success() {
            return Err(ComputerError::tool(format!(
                "clipboard image read failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        if String::from_utf8_lossy(&output.stdout).trim() != "ok" {
            return Ok(None);
        }
        let bytes = std::fs::read(temp.path())
            .map_err(|e| ComputerError::internal(format!("failed to read clipboard PNG: {e}")))?;
        let decoded = image::load_from_memory(&bytes)
            .map_err(|e| ComputerError::internal(format!("invalid clipboard PNG: {e}")))?;
        Ok(Some(ClipboardImage {
            data: bytes,
            width: decoded.width(),
            height: decoded.height(),
        }))
    }
    #[cfg(target_os = "linux")]
    {
        use super::linux_display::DisplayServer;
        use std::process::{Command, Stdio};
        let candidates: Vec<(&str, Vec<&str>)> =
            if DisplayServer::current() == DisplayServer::Wayland {
                vec![
                    ("wl-paste", vec!["--type", "image/png"]),
                    (
                        "xclip",
                        vec!["-selection", "clipboard", "-t", "image/png", "-o"],
                    ),
                ]
            } else {
                vec![(
                    "xclip",
                    vec!["-selection", "clipboard", "-t", "image/png", "-o"],
                )]
            };
        for (prog, args) in candidates {
            let Ok(child) = crate::platform::process::spawn(
                Command::new(prog)
                    .args(&args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped()),
            ) else {
                continue;
            };
            let Ok(out) = child.wait_with_output() else {
                continue;
            };
            if out.status.success() && !out.stdout.is_empty() {
                let decoded = image::load_from_memory(&out.stdout)
                    .map_err(|e| ComputerError::internal(format!("invalid clipboard PNG: {e}")))?;
                return Ok(Some(ClipboardImage {
                    data: out.stdout,
                    width: decoded.width(),
                    height: decoded.height(),
                }));
            }
            return Ok(None);
        }
        Err(ComputerError::tool(
            "clipboard image read requires wl-paste (Wayland) or xclip (X11)",
        ))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        Err(ComputerError::tool(
            "clipboard image read is not supported on this platform",
        ))
    }
}

fn write_clipboard_image(args: ClipboardWriteImageArgs) -> ComputerResult<Value> {
    use base64::Engine;
    let raw_bytes = match (args.data, args.path) {
        (Some(b64), None) => base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|e| ComputerError::tool(format!("invalid base64 image data: {e}")))?,
        (None, Some(path)) => std::fs::read(&path)
            .map_err(|e| ComputerError::tool(format!("failed to read image {path:?}: {e}")))?,
        _ => {
            return Err(ComputerError::tool(
                "clipboard.writeImage requires either `data` (base64) or `path`",
            ));
        }
    };
    // Validate and normalize to PNG.
    let img = image::load_from_memory(&raw_bytes)
        .map_err(|e| ComputerError::tool(format!("invalid image payload: {e}")))?;
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| ComputerError::internal(format!("failed to encode clipboard PNG: {e}")))?;

    #[cfg(target_os = "macos")]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut temp = tempfile::Builder::new()
            .prefix("dial-clip-write-")
            .suffix(".png")
            .tempfile()
            .map_err(|e| ComputerError::internal(format!("failed to create temp file: {e}")))?;
        temp.write_all(&png)
            .map_err(|e| ComputerError::internal(format!("failed to write temp PNG: {e}")))?;
        let script = r#"
ObjC.import('AppKit');
function run(argv) {
    var data = $.NSData.dataWithContentsOfFile(argv[0]);
    if (!data || data.isNil()) throw new Error('failed to read image');
    var pb = $.NSPasteboard.generalPasteboard;
    pb.clearContents;
    pb.setDataForType(data, 'public.png');
}
"#;
        let output = crate::platform::process::spawn(
            Command::new("osascript")
                .args(["-l", "JavaScript", "-e", script])
                .arg(temp.path())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped()),
        )
        .map_err(|e| ComputerError::tool(format!("osascript clipboard image write failed: {e}")))?
        .wait_with_output()
        .map_err(|e| ComputerError::tool(format!("osascript clipboard image write failed: {e}")))?;
        if !output.status.success() {
            return Err(ComputerError::tool(format!(
                "clipboard image write failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(Value::Null)
    }
    #[cfg(windows)]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut temp = tempfile::Builder::new()
            .prefix("dial-clip-write-")
            .suffix(".png")
            .tempfile()
            .map_err(|e| ComputerError::internal(format!("failed to create temp file: {e}")))?;
        temp.write_all(&png)
            .map_err(|e| ComputerError::internal(format!("failed to write temp PNG: {e}")))?;
        let script = r#"
param([string]$Path)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$img = [System.Drawing.Image]::FromFile($Path)
try { [System.Windows.Forms.Clipboard]::SetImage($img) } finally { $img.Dispose() }
"#;
        let output = crate::platform::process::spawn(
            Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Sta",
                    "-Command",
                    script,
                    "-Path",
                ])
                .arg(temp.path())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped()),
        )
        .map_err(|e| ComputerError::tool(format!("clipboard image write failed: {e}")))?
        .wait_with_output()
        .map_err(|e| ComputerError::tool(format!("clipboard image write failed: {e}")))?;
        if !output.status.success() {
            return Err(ComputerError::tool(format!(
                "clipboard image write failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(Value::Null)
    }
    #[cfg(target_os = "linux")]
    {
        use super::linux_display::DisplayServer;
        use std::io::Write;
        use std::process::{Command, Stdio};
        let candidates: Vec<(&str, Vec<&str>)> =
            if DisplayServer::current() == DisplayServer::Wayland {
                vec![
                    ("wl-copy", vec!["--type", "image/png"]),
                    (
                        "xclip",
                        vec!["-selection", "clipboard", "-t", "image/png", "-i"],
                    ),
                ]
            } else {
                vec![(
                    "xclip",
                    vec!["-selection", "clipboard", "-t", "image/png", "-i"],
                )]
            };
        for (prog, args) in candidates {
            let Ok(mut child) = crate::platform::process::spawn(
                Command::new(prog)
                    .args(&args)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null()),
            ) else {
                continue;
            };
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(&png);
            }
            if let Ok(status) = child.wait()
                && status.success()
            {
                return Ok(Value::Null);
            }
        }
        Err(ComputerError::tool(
            "clipboard image write requires wl-copy (Wayland) or xclip (X11)",
        ))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = png;
        Err(ComputerError::tool(
            "clipboard image write is not supported on this platform",
        ))
    }
}

/// `listWindows` keeps its array response unless `diagnostics: true` requests
/// a snapshot object (`windows`, `truncated`, `limit`). `getWindow` resolves an
/// explicit ID without imposing the discovery listing cap.
pub fn dispatch(session: &DesktopSession, method: &str, args: Value) -> ComputerResult<Value> {
    session.check_admission().map_err(desktop_error)?;
    match method {
        "capabilities" => ok(session.capabilities()),
        "listDisplays" => ok(session.list_displays()),
        "listWindows" if args.get("diagnostics").and_then(Value::as_bool) == Some(true) => {
            ok(session.window_snapshot())
        }
        "listWindows" => ok(session.list_windows()),
        "getWindow" => {
            #[derive(Deserialize)]
            struct Args {
                id: String,
            }
            let a: Args = parse(method, args)?;
            ok(session.window(&a.id))
        }
        "listApplications" => {
            let a: ListApplicationsArgs = parse(method, args)?;
            ok(session.list_applications(a.options))
        }
        "openApplication" => {
            let a: OpenApplicationArgs = parse(method, args)?;
            ok(session.open_application(a.id, a.options))
        }
        "observe" => {
            let a: ObserveArgs = parse(method, args)?;
            ok(session.observe(a.target, a.caps, a.ax_options))
        }
        "menuItems" => {
            let a: MenuItemsArgs = parse(method, args)?;
            ok(session.menu_items(a.target, a.path))
        }
        "menuSelect" => {
            let a: MenuSelectArgs = parse(method, args)?;
            unit(session.menu_select(a.target, a.path, a.options))
        }
        "bringToCurrentSpace" => {
            let a: WindowIdArgs = parse(method, args)?;
            unit(session.bring_to_current_space(a.window_id))
        }
        "holdKeys" => {
            let a: HoldKeysArgs = parse(method, args)?;
            unit(session.hold_keys(a.target, a.keys, a.options))
        }
        "holdMouse" => {
            let a: HoldMouseArgs = parse(method, args)?;
            unit(session.hold_mouse(a.target, a.x, a.y, a.options))
        }
        "acquireControl" => ok(session.acquire_control()),
        "releaseControl" => {
            session.release_control();
            Ok(Value::Null)
        }
        "controlState" => out(session.control_state()),
        "retire" => {
            session.retire();
            Ok(Value::Null)
        }
        "cancel" => {
            use crate::computer::desktop::CancelReason;
            let reason = match args.get("reason").and_then(Value::as_str) {
                Some("run_timeout") => CancelReason::RunTimeout,
                Some("run_aborted") => CancelReason::RunAborted,
                Some("run_failed") => CancelReason::RunFailed,
                Some("control_released") => CancelReason::ControlReleased,
                None => CancelReason::Cancelled,
                Some(reason) => {
                    return Err(ComputerError::tool(format!(
                        "unknown cancellation reason: {reason}"
                    )));
                }
            };
            session.cancel_for(reason);
            Ok(Value::Null)
        }
        "capture" => {
            let a: CaptureArgs = parse(method, args)?;
            ok(session.capture(a.target, a.caps))
        }
        "captureDiff" => {
            let a: CaptureArgs = parse(method, args)?;
            ok(session.capture_diff(a.target, a.caps))
        }
        "batch" => {
            let a: BatchArgs = parse(method, args)?;
            ok(session.batch(a.target, a.steps, a.options))
        }
        "captureRegion" => {
            let a: CaptureRegionArgs = parse(method, args)?;
            ok(session.capture_region(a.target, a.region, a.caps))
        }
        "click" => {
            let a: PointArgs = parse(method, args)?;
            unit(session.click(a.target, a.x, a.y, a.opts))
        }
        "moveMouse" => {
            let a: PointArgs = parse(method, args)?;
            unit(session.move_mouse(a.target, a.x, a.y, a.opts))
        }
        "drag" => {
            let a: DragArgs = parse(method, args)?;
            unit(session.drag(a.target, a.path, a.opts))
        }
        "scroll" => {
            let a: ScrollArgs = parse(method, args)?;
            unit(session.scroll(a.target, a.x, a.y, a.dx, a.dy, a.opts))
        }
        "typeText" => {
            let a: TypeTextArgs = parse(method, args)?;
            unit(session.type_text(a.target, a.text, a.opts))
        }
        "keyChord" => {
            let a: KeyChordArgs = parse(method, args)?;
            unit(session.key_chord(a.target, a.keys, a.opts))
        }
        "raiseWindow" => {
            let a: WindowIdArgs = parse(method, args)?;
            unit(session.raise_window(a.window_id))
        }
        "setWindowBounds" => {
            let a: SetWindowBoundsArgs = parse(method, args)?;
            ok(session.set_window_bounds(a.window_id, a.bounds))
        }
        "windowAction" => {
            let a: WindowActionArgs = parse(method, args)?;
            unit(session.window_action(a.window_id, a.action))
        }
        "cursorPosition" => ok(session.cursor_position()),
        "mouseDown" => {
            let a: PointArgs = parse(method, args)?;
            unit(session.mouse_down(a.target, a.x, a.y, a.opts))
        }
        "mouseUp" => {
            let a: PointArgs = parse(method, args)?;
            unit(session.mouse_up(a.target, a.x, a.y, a.opts))
        }
        "keyDown" => {
            let a: KeyStateArgs = parse(method, args)?;
            unit(session.key_state(a.target, a.key, true, a.opts))
        }
        "keyUp" => {
            let a: KeyStateArgs = parse(method, args)?;
            unit(session.key_state(a.target, a.key, false, a.opts))
        }
        "ocr" => {
            let a: CaptureArgs = parse(method, args)?;
            ok(session.ocr(a.target, a.caps))
        }
        "quitApplication" => {
            let a: QuitApplicationArgs = parse(method, args)?;
            ok(session.quit_application(a.id, a.force.unwrap_or(false)))
        }
        "openUrl" => {
            let a: OpenUrlArgs = parse(method, args)?;
            unit(session.open_url(a.url))
        }
        "openPath" => {
            let a: OpenPathArgs = parse(method, args)?;
            unit(session.open_path(a.path))
        }
        "axSnapshot" => {
            let a: AxSnapshotArgs = parse(method, args)?;
            ok(session.ax_snapshot(a.target, a.opts))
        }
        "axQuery" => {
            let a: AxQueryArgs = parse(method, args)?;
            ok(session.ax_query(a.target, a.query))
        }
        "axElementAt" => {
            let a: AxElementAtArgs = parse(method, args)?;
            ok(session.ax_element_at(a.target, a.x, a.y))
        }
        "axFocused" => ok(session.ax_focused()),
        "axNode" => {
            let a: ReferenceArgs = parse(method, args)?;
            ok(session.ax_node(a.reference))
        }
        "axAttributes" => {
            let a: ReferenceArgs = parse(method, args)?;
            ok(session.ax_attributes(a.reference))
        }
        "axChildren" => {
            let a: ReferenceArgs = parse(method, args)?;
            ok(session.ax_children(a.reference))
        }
        "axParent" => {
            let a: ReferenceArgs = parse(method, args)?;
            ok(session.ax_parent(a.reference))
        }
        "axPerform" => {
            let a: AxPerformArgs = parse(method, args)?;
            unit(session.ax_perform(a.reference, a.action))
        }
        "axSetValue" => {
            let a: AxSetValueArgs = parse(method, args)?;
            unit(session.ax_set_value(a.reference, a.value))
        }
        "axFocus" => {
            let a: ReferenceArgs = parse(method, args)?;
            unit(session.ax_focus(a.reference))
        }
        "axClick" => {
            let a: AxClickArgs = parse(method, args)?;
            unit(session.ax_click(a.reference, a.opts))
        }
        "clipboardRead" => clipboard_read(),
        "clipboardWrite" => {
            let a: ClipboardWriteArgs = parse(method, args)?;
            clipboard_write(&a.text)
        }
        "clipboardReadImage" => out(read_clipboard_image()?),
        "clipboardWriteImage" => {
            let a: ClipboardWriteImageArgs = parse(method, args)?;
            write_clipboard_image(a)
        }
        "verifiedActivationClick" => {
            let req = parse(method, args)?;
            out(crate::computer::verified::verified_activation_click(
                session, &req,
            ))
        }
        "verifiedPress" => {
            let req: crate::computer::verified::VerifiedPressRequest = parse(method, args)?;
            out(session.verified_press(&req))
        }
        "verifiedFill" => {
            let req: crate::computer::verified::VerifiedFillRequest = parse(method, args)?;
            out(session.verified_fill(&req))
        }
        "verifiedSaveExport" => {
            let req: crate::computer::verified::VerifiedSaveExportRequest = parse(method, args)?;
            out(session.verified_save_export(&req))
        }
        "taskStart" => {
            let a: TaskStartArgs = parse(method, args)?;
            out(session
                .task_start(a.task_id, a.goal)
                .map_err(ComputerError::tool)?)
        }
        "taskGet" => {
            let a: TaskIdArgs = parse(method, args)?;
            out(session.task_get(&a.task_id))
        }
        "taskList" => out(session.task_list()),
        "taskRecordStep" => {
            let a: TaskRecordStepArgs = parse(method, args)?;
            out(session
                .task_record_step(&a.task_id, a.step)
                .map_err(ComputerError::tool)?)
        }
        "taskBlock" => {
            let req: crate::computer::task_record::TaskBlockRequest = parse(method, args)?;
            out(session.task_block(req).map_err(ComputerError::tool)?)
        }
        "taskResume" => {
            let a: TaskResumeArgs = parse(method, args)?;
            out(session
                .task_resume(&a.task_id, a.answer)
                .map_err(ComputerError::tool)?)
        }
        "taskComplete" => {
            let a: TaskCompleteArgs = parse(method, args)?;
            out(session
                .task_complete(&a.task_id, a.evidence)
                .map_err(ComputerError::tool)?)
        }
        other => Err(ComputerError::tool(format!(
            "Unknown computer native method: {other}"
        ))),
    }
}

#[cfg(test)]
mod computer_rpc_tests;
