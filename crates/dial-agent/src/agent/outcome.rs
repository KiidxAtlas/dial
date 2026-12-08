//! What the agent can deliver: reconcile a candidate with obligations and current evidence.
//!
//! Verification supplies facts; outcome policy decides whether to accept a candidate,
//! return it for bounded recovery, or report it as unfinished.

pub(in crate::agent) mod completion;
