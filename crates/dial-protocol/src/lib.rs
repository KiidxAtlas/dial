//! Wire vocabulary of the plain `dial rpc` control protocol.
//!
//! The engine (`dial-app`) serves exactly these methods and codes, and clients (`dial-client`, or a
//! GUI that links this crate directly) branch on them. Keeping one table means a method added to
//! the engine automatically appears in `ready.methods`, in the client's retry rules and in the
//! conformance tests against `docs/rpc-schema.json`.

pub mod capabilities;
pub mod commands;
pub mod companion_envelope;
pub mod daemon;
pub mod errors;
pub mod events;
pub mod host_tools;
pub mod methods;
pub mod operation;
pub mod transcript;
pub mod version;

#[cfg(test)]
mod tests;

pub use capabilities::{
    CapabilityState, CapabilityStatus, EnvironmentScope, ModelCapabilities, PlatformCapabilities,
    ResolvedCapabilities,
};
pub use commands::{
    CommandAliasDescriptor, CommandAvailability, CommandCategoryInfo, CommandDescriptor,
    CommandDuringTurn,
};
pub use daemon::{
    AttachRole, DaemonInfo, DaemonPoolKind, DaemonRequest, DaemonResponse, DaemonStatus,
    LeaseTransferMode, SessionLeaseState,
};
pub use errors::ErrorCode;
pub use events::{ENVELOPE_FIELDS, EVENTS};
pub use host_tools::{HostToolCall, HostToolPackDescriptor, HostToolReply, HostToolSpec};
pub use methods::{Effect, METHODS, Method, is_read_only, method};
pub use operation::{OperationAction, OperationState, OperationView, WaitingReason};
pub use version::{
    DEFAULT_PROTOCOL_VERSION, MODEL_INVENTORY_VERSION, PRINT_REQUEST_BYTES, PROTOCOL_VERSION,
    RPC_REQUEST_BYTES, SUPPORTED_PROTOCOL_VERSIONS,
};
