//! Operational CLI subcommands (batches, processes, review, rules, search, import, watch)
//! grouped off the top level of `dial_app::cli`. Public module paths remain re-exported.

pub(super) use super::table;

pub mod provider_batches;
pub mod ps;
pub mod review;
pub mod rules;
pub mod search;
pub mod session_import;
pub mod watch;
