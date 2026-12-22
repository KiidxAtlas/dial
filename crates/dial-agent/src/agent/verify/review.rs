//! Verification review, receipt, coverage, counterfactual, and cycle-guard helpers grouped off
//! the top level of `agent::verify`.
//!
//! All eight modules are consumed strictly within `agent::verify`; they are re-exported into
//! `super` so existing `verify::*` paths stay unchanged.

pub(super) use super::{checks, verification, verify_tool};

pub(super) mod acceptance;
pub(in crate::agent) mod counterfactual;
pub(in crate::agent) mod coverage;
pub(in crate::agent) mod mutation_cycles;
pub(super) mod quality_review;
pub(in crate::agent) mod result_review;
pub(super) mod reviewworkflow;
pub(super) mod verification_receipts;
