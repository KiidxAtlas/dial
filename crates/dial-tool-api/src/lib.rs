//! Shared tool contract primitives for native engine tools, Desktop Host Tool Packs, and external
//! plugins (such as `dial-learn`).
//!
//! Standardizes pagination (`PageRequest`/`PagedResult`), workspace confinement (`ScopedPath`),
//! explicit nested project root discovery (`ProjectRootResolver`), resource conflict claims
//! (`ResourceClaim`), and structured mutation/UI receipts (`MutationReceipt`, `UiActionReceipt`).

pub mod pagination;
pub mod receipts;
pub mod resources;
pub mod workspace;

#[cfg(test)]
mod tests;

pub use pagination::{PageRequest, PagedResult};
pub use receipts::{MutationReceipt, UiActionReceipt, schema_contract_hash};
pub use resources::{ClaimAccess, ResourceClaim};
pub use workspace::{ProjectEcosystem, ProjectRootResolver, ScopedPath};
