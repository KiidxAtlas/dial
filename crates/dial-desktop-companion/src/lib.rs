//! Companion's persistent working state and cross-platform screenshot capture. Desktop owns the window.

pub mod mind;

mod capture;

pub use capture::{CaptureMode, CaptureRequest};

#[cfg(test)]
mod tests;
