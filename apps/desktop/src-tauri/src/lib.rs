//! Native desktop interface for Dial.
//!
//! The app talks to the engine only through `dial rpc` via [`dial_client`]: [`engine`] owns the
//! connection on a worker thread, [`model`] folds what it reports into state, [`tabs`] keeps one
//! engine per running session, [`view`] turns that state into the JSON snapshot the web UI
//! renders, and [`app`] wires them into Tauri.

#[cfg(all(test, any(unix, windows)))]
#[path = "../tests/fixtures/scripted_provider.rs"]
mod provider;

pub mod agent_browser;
pub mod answer_style;
pub mod app;
mod app_disk;
pub mod app_runner;
pub mod attachments;
mod boards;
pub mod browser;
mod browser_extension;
pub mod browser_mcp;
pub mod cli;
#[cfg(target_os = "macos")]
mod display_rate;
pub mod engine;
pub mod engine_cli;
pub mod feedback;
pub mod files;
pub mod identities;
pub mod launcher;
pub mod legacy_text;
pub mod links;
pub mod model;
mod model_library;
mod notifications;
pub mod overlay;
mod power;
pub mod preview;
mod sample_project;
pub mod scheduler;
pub mod session_preview;
pub mod settings;
pub(crate) mod setups;
pub mod tabs;
pub mod terminal;
pub mod time;
pub mod types;
pub mod updates;
pub mod view;
pub mod voice;
pub mod watcher;
