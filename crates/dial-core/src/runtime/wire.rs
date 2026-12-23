//! Runtime wire, argument, schema, JSON transport, and presentation helpers grouped off the top
//! level of `dial_core::runtime`. Public module paths remain re-exported.

pub(super) use super::process;

pub mod arguments;
pub mod json_transport;
pub mod presentation;
pub mod schema;
