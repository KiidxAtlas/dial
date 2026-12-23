//! Browser page capture, emulation, init-scripts, network, observation, and orphan cleanup grouped
//! off the top level of `browser`.

pub(super) use super::*;

pub(in crate::tools::net::browser) mod capture;
pub(in crate::tools::net::browser) mod emulation;
pub(in crate::tools::net::browser) mod init_scripts;
pub(in crate::tools::net::browser) mod network;
pub(in crate::tools::net::browser) mod observe;
pub(in crate::tools::net::browser) mod orphans;
