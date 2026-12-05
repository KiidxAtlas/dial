//! A single user-selected screenshot, never a stream. The picker runs off the UI thread.

use std::io::{ErrorKind, Read};
use std::process::{Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// How a screenshot is captured when the user clicks the capture control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureMode {
    /// Interactive drag-region selection (`screencapture -i -s`).
    Region,
    /// Interactive window picker (`screencapture -i -w`).
    Window,
    /// Immediate capture of the main display.
    Screen,
}

/// The UI keeps one clone to cancel or reject stale results; the worker owns the other.
#[derive(Clone)]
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

    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.cancelled, &other.cancelled)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn screencapture_args(&self) -> &'static [&'static str] {
        match self.mode {
            CaptureMode::Region => &["-i", "-s", "-x", "-t", "png"],
            CaptureMode::Window => &["-i", "-w", "-x", "-t", "png"],
            CaptureMode::Screen => &["-x", "-m", "-t", "png"],
        }
    }

    /// Blocking. Must be called only for an explicit user screenshot action.
    pub fn run(&self) -> Result<Option<Vec<u8>>, String> {
        if self.cancelled() {
            return Ok(None);
        }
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
        let mut picker = Command::new("/usr/sbin/screencapture")
            .args(self.screencapture_args())
            .arg(&file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("Could not open screenshot picker: {error}"))?;
        let status = loop {
            match picker.try_wait() {
                Ok(Some(status)) => break status,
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
        };
        if self.cancelled() {
            return Ok(None);
        }
        let png = match std::fs::File::open(file) {
            Ok(file) => file,
            // macOS also returns a nonzero status when the user presses Escape.
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("Could not read screenshot: {error}")),
        };
        if !status.success() {
            return Err("The screenshot picker could not finish".into());
        }
        let mut bytes = Vec::new();
        png.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("Could not read screenshot: {error}"))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("Screenshot is larger than 64 MiB. Try selecting a smaller area.".into());
        }
        if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err("The selected screenshot is not a PNG".into());
        }
        Ok(Some(bytes))
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}
