//! Browser session attachment, isolation, discovery, and external-driver modules grouped off the
//! top level of `browser`.

pub(super) use super::BrowserConfig;

pub(in crate::tools::net::browser) mod attach;
#[cfg(target_os = "linux")]
pub(in crate::tools::net::browser) mod bwrap;
pub(in crate::tools::net::browser) mod cmux;
pub(in crate::tools::net::browser) mod discover;
pub(in crate::tools::net::browser) mod external;
