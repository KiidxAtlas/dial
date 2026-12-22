//! Enrichment, guidance, intent, outcome-gradient, and search-frontier modules grouped off the
//! top level of `agent::run`.

pub(in crate::agent) mod enrichment;
pub(in crate::agent) mod guidance;
pub(in crate::agent) mod intent;
pub mod outcome_gradient;
pub(in crate::agent) mod search_frontier;
