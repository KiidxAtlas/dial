//! OS primitives shared by local authority hosts and engine-free clients.

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod unix_path;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{PendingPipeConnection, WindowsPipeStream};
#[cfg(windows)]
mod windows_path;
#[cfg(windows)]
pub use windows_path::{open_local_dir, open_no_reparse_file};
