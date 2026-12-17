//! A single user-selected screenshot, never a stream. The picker runs off the UI thread.

use std::io::{ErrorKind, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

const MAX_BYTES: u64 = 64 * 1024 * 1024;
const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// How a screenshot is captured when the user clicks the capture control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureMode {
    /// Interactive drag-region selection.
    Region,
    /// Interactive window picker.
    Window,
    /// Immediate capture of the main display.
    Screen,
}

/// The UI keeps one clone to cancel or reject stale results; the worker owns the other.
#[derive(Clone, Debug)]
pub struct CaptureRequest {
    cancelled: Arc<AtomicBool>,
    mode: CaptureMode,
}

impl CaptureRequest {
    pub fn with_mode(mode: CaptureMode) -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            mode,
        }
    }

    pub fn mode(&self) -> CaptureMode {
        self.mode
    }

    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.cancelled, &other.cancelled)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Blocking. Requires a user screenshot action or explicit opt-in to Live display sharing.
    pub fn run(&self) -> Result<Option<Vec<u8>>, String> {
        if self.cancelled() {
            return Ok(None);
        }
        self.run_platform()
    }

    fn wait_for_picker(
        &self,
        mut picker: Child,
    ) -> Result<Option<std::process::ExitStatus>, String> {
        loop {
            match picker.try_wait() {
                Ok(Some(status)) => return Ok(Some(status)),
                Ok(None) if !self.cancelled() => std::thread::sleep(Duration::from_millis(50)),
                outcome => {
                    let _ = picker.kill();
                    let _ = picker.wait();
                    return match outcome {
                        Err(error) => {
                            Err(format!("Could not finish screenshot selection: {error}"))
                        }
                        _ => Ok(None),
                    };
                }
            }
        }
    }
}

pub(crate) fn read_png_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let png = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Could not read screenshot: {error}")),
    };
    let mut bytes = Vec::new();
    png.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Could not read screenshot: {error}"))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Screenshot is larger than 64 MiB. Try selecting a smaller area.".into());
    }
    if !bytes.starts_with(PNG_MAGIC) {
        return Err("The selected screenshot is not a PNG".into());
    }
    Ok(Some(bytes))
}

#[cfg(target_os = "macos")]
impl CaptureRequest {
    fn screencapture_args(&self) -> &'static [&'static str] {
        match self.mode {
            CaptureMode::Region => &["-i", "-s", "-x", "-t", "png"],
            CaptureMode::Window => &["-i", "-w", "-x", "-t", "png"],
            CaptureMode::Screen => &["-x", "-m", "-t", "png"],
        }
    }

    fn run_platform(&self) -> Result<Option<Vec<u8>>, String> {
        // SAFETY: These CoreGraphics permission functions have no arguments or pointers.
        // Permission is requested only after the user chooses a capture mode.
        if !unsafe { CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess() } {
            return Err("Allow Dial in System Settings → Privacy & Security → Screen & System Audio Recording, then reopen Dial.".into());
        }
        if self.cancelled() {
            return Ok(None);
        }
        let dir = tempfile::tempdir()
            .map_err(|error| format!("Could not prepare screenshot: {error}"))?;
        let file = dir.path().join("selection.png");
        let picker = Command::new("/usr/sbin/screencapture")
            .args(self.screencapture_args())
            .arg(&file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("Could not open screenshot picker: {error}"))?;
        let Some(status) = self.wait_for_picker(picker)? else {
            return Ok(None);
        };
        if self.cancelled() {
            return Ok(None);
        }
        // macOS returns a nonzero status without writing a file when the user presses Escape.
        if !file.exists() {
            return Ok(None);
        }
        if !status.success() {
            return Err("The screenshot picker could not finish".into());
        }
        read_png_file(&file)
    }
}

#[cfg(target_os = "macos")]
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

#[cfg(target_os = "linux")]
impl CaptureRequest {
    fn run_platform(&self) -> Result<Option<Vec<u8>>, String> {
        let dir = tempfile::tempdir()
            .map_err(|error| format!("Could not prepare screenshot: {error}"))?;
        let file = dir.path().join("selection.png");
        let picker = spawn_linux_picker(self.mode, &file)?;
        let Some(status) = self.wait_for_picker(picker)? else {
            return Ok(None);
        };
        if self.cancelled() || !file.exists() {
            return Ok(None);
        }
        if !status.success() {
            return Err("The screenshot picker could not finish".into());
        }
        read_png_file(&file)
    }
}

#[cfg(target_os = "linux")]
fn spawn_linux_picker(mode: CaptureMode, file: &Path) -> Result<Child, String> {
    let candidates: &[(&str, &[&str])] = match mode {
        CaptureMode::Region => &[
            ("gnome-screenshot", &["-a", "-f"]),
            ("spectacle", &["-r", "-b", "-n", "-o"]),
            ("scrot", &["-s"]),
        ],
        CaptureMode::Window => &[
            ("gnome-screenshot", &["-w", "-f"]),
            ("spectacle", &["-a", "-b", "-n", "-o"]),
            ("scrot", &["-u"]),
        ],
        CaptureMode::Screen => &[
            ("grim", &[]),
            ("gnome-screenshot", &["-f"]),
            ("spectacle", &["-f", "-b", "-n", "-o"]),
            ("scrot", &[]),
        ],
    };
    for (bin, args) in candidates {
        match Command::new(bin)
            .args(*args)
            .arg(file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => return Ok(child),
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("Could not open {bin}: {error}")),
        }
    }
    Err(
        "No supported Linux screenshot tool found on PATH (install grim, gnome-screenshot, spectacle, or scrot)."
            .into(),
    )
}

#[cfg(windows)]
impl CaptureRequest {
    fn run_platform(&self) -> Result<Option<Vec<u8>>, String> {
        if self.mode != CaptureMode::Screen {
            return Err(
                "Interactive region/window capture is not yet implemented on Windows; use full-screen capture."
                    .into(),
            );
        }
        let dir = tempfile::tempdir()
            .map_err(|error| format!("Could not prepare screenshot: {error}"))?;
        let file = dir.path().join("selection.png");
        let script = r#"
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$bmp = New-Object System.Drawing.Bitmap($bounds.Width, $bounds.Height)
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
$bmp.Save($env:DIAL_CAPTURE_OUT, [System.Drawing.Imaging.ImageFormat]::Png)
$g.Dispose()
$bmp.Dispose()
"#;
        let picker = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("DIAL_CAPTURE_OUT", &file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("Could not capture Windows screen: {error}"))?;
        let Some(status) = self.wait_for_picker(picker)? else {
            return Ok(None);
        };
        if self.cancelled() || !file.exists() {
            return Ok(None);
        }
        if !status.success() {
            return Err("Windows screen capture could not finish".into());
        }
        read_png_file(&file)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
impl CaptureRequest {
    fn run_platform(&self) -> Result<Option<Vec<u8>>, String> {
        Err("Screen capture is not supported on this platform.".into())
    }
}
