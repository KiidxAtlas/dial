//! Best-effort startup metadata for tool-only stdio servers. Never authorizes a call.
use super::{McpServerConfig, RemoteTool};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAX_BYTES: u64 = 1024 * 1024;
const TTL: Duration = Duration::from_secs(24 * 60 * 60);

pub(super) fn path(
    name: &str,
    server: &McpServerConfig,
    root: &Path,
    user: &Path,
) -> Option<PathBuf> {
    // Trusted hints must be negotiated live before they can grant approval exemptions.
    if user.as_os_str().is_empty()
        || server.url.is_some()
        || server.trust_read_only_hint
        || !server.lifecycle_hooks.is_empty()
    {
        return None;
    }
    let cwd = std::env::current_dir().ok()?;
    let key = serde_json::to_vec(&(name, server, root, cwd, std::env::var_os("PATH"))).ok()?;
    Some(
        user.join("cache/mcp-startup-v1")
            .join(format!("{:x}.json", Sha256::digest(key))),
    )
}

pub(super) fn read(path: &Path) -> Option<Vec<RemoteTool>> {
    let file = std::fs::File::open(path).ok()?;
    let time = file.metadata().ok()?.modified().ok()?;
    if time.elapsed().ok()? > TTL {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let tools: Vec<RemoteTool> = serde_json::from_slice(&bytes).ok()?;
    (!tools.is_empty()
        && tools.len() <= super::MAX_TOOLS_PER_SERVER
        && tools.iter().all(|tool| !tool.read_only_hint))
    .then_some(tools)
}

pub(super) fn update(path: &Path, tools: &[RemoteTool], cacheable: bool) {
    if cacheable
        && !tools.is_empty()
        && let Ok(bytes) = serde_json::to_vec(tools)
        && bytes.len() as u64 <= MAX_BYTES
    {
        let _ = crate::security::store::write_private_atomic(path, &bytes);
    } else {
        let _ = std::fs::remove_file(path);
    }
}
