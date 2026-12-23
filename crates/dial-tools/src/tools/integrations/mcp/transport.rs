//! MCP HTTP/fetch transport, inventory, signals, and Smithery adapter grouped off the top level of
//! `mcp`. Public module paths remain re-exported.

pub(super) use super::{Connecting, McpLoad, Session, Signal, catalog, client, oauth};

pub(in crate::tools::integrations::mcp) mod fetch;
pub(in crate::tools::integrations::mcp) mod http;
pub(in crate::tools::integrations::mcp) mod inventory;
pub(in crate::tools::integrations::mcp) mod signals;
pub mod smithery;
