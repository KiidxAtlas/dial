//! Grouped setting-schema declaration slices off the top level of `config::schema`.

pub(super) use super::*;

pub(in crate::config::schema) mod experimental;
pub(in crate::config::schema) mod ida;
pub(in crate::config::schema) mod message_routing;
