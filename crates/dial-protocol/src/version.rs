//! Protocol version constants and request framing size limits.

/// Protocol version of connections that never send `hello`.
pub const DEFAULT_PROTOCOL_VERSION: u32 = 1;
/// Latest protocol version this vocabulary describes.
pub const PROTOCOL_VERSION: u32 = 2;
/// Every protocol version served, oldest first.
pub const SUPPORTED_PROTOCOL_VERSIONS: &[u32] = &[DEFAULT_PROTOCOL_VERSION, PROTOCOL_VERSION];

/// Standard native RPC request payload limit, excluding the newline.
pub const RPC_REQUEST_BYTES: usize = 1024 * 1024;
/// Maximum private print request payload: one 64 MiB image in base64 plus envelope overhead.
pub const PRINT_REQUEST_BYTES: usize = 96 * 1024 * 1024;

/// Version of the opt-in role-readiness model inventory reply.
pub const MODEL_INVENTORY_VERSION: u32 = 1;
