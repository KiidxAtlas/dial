//! Model access: backend construction, provider routing and slots, and local-model profiles.

pub(in crate::agent) mod assistance;
pub(in crate::agent) mod backend;
pub(in crate::agent) mod cache_warm;
pub(in crate::agent) mod constrained_repair;
pub mod diagnostic_budget;
pub(in crate::agent) mod local_profile;
pub(in crate::agent) mod preparation;
pub(in crate::agent) mod provider_slots;
pub(in crate::agent) mod roles;
pub(in crate::agent) mod route;
