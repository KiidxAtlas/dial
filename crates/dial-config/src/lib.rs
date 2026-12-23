//! Core Dial configuration types with zero HTTP, AWS, or LLM runtime dependencies.
//!
//! Houses daemon configuration (`diald`), plugin discovery paths (`$DIAL_HOME/plugins`), and
//! workspace-level configuration primitives shared by lower-layer crates.

pub mod daemon;
pub mod plugins;
pub mod schema;

#[cfg(test)]
mod tests;

pub use daemon::DaemonConfig;
pub use plugins::PluginPaths;
pub use schema::{EnumValues, Kind, KindName};
