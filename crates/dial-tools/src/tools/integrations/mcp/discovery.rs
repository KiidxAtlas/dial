//! MCP server discovery, catalog, foreign-config, GitHub, npm, OSV, and registry modules grouped
//! off the top level of `mcp`. Public module paths remain re-exported.

pub(super) use super::{connect_extra, fetch, smithery};

pub mod catalog;
pub mod foreign;
pub(in crate::tools::integrations::mcp) mod github;
pub(in crate::tools::integrations::mcp) mod npm;
pub(in crate::tools::integrations::mcp) mod osv;
pub mod registry;
