//! Companion's persistent working state and the macOS screenshot picker. Desktop owns the window.

pub mod mind;

#[cfg(target_os = "macos")]
mod capture;

#[cfg(target_os = "macos")]
pub use capture::{CaptureMode, CaptureRequest};

#[cfg(all(test, target_os = "macos"))]
mod tests;
