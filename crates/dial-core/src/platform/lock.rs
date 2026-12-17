//! Shared owner-only file locking and locked read-modify-write document updates.
//!
//! Consolidates the lock-file openers and locked JSON/document update patterns across
//! settings, Ollama server leases, process capture, training compute locks, and Desktop
//! preference stores.

use crate::platform::{atomic, fs as platform_fs};
use anyhow::{Context, Result, bail};
use serde::{Serialize, de::DeserializeOwned};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Companion lock path for a document or record (`foo.json` → `foo.json.lock`).
pub fn companion_lock_path(path: &Path) -> PathBuf {
    path.with_extension(format!(
        "{}.lock",
        path.extension().and_then(|s| s.to_str()).unwrap_or("")
    ))
}

/// Open (creating parent directories if needed) an owner-only regular lock file and verify
/// its ownership/link invariants.
pub fn open_lock(path: &Path) -> Result<File> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    let file = platform_fs::open_owner_only(
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false),
        path,
    )
    .with_context(|| format!("opening lock file {}", path.display()))?;
    atomic::check_file(&file)?;
    Ok(file)
}

/// Open `path` with [`open_lock`] and acquire an exclusive OS advisory lock, blocking until
/// available.
pub fn locked(path: &Path) -> Result<File> {
    let file = open_lock(path)?;
    file.lock()
        .with_context(|| format!("locking {}", path.display()))?;
    Ok(file)
}

/// Open `path` with [`open_lock`] and try once to acquire an exclusive OS advisory lock.
pub fn try_locked(path: &Path) -> Result<File> {
    let file = open_lock(path)?;
    file.try_lock()
        .map_err(io::Error::from)
        .with_context(|| format!("{} is owned by another active operation", path.display()))?;
    Ok(file)
}

/// Open `path` with [`open_lock`] and acquire an exclusive lock before `timeout`, stopping
/// early if `cancel` becomes `true`.
pub fn locked_for(path: &Path, cancel: Option<&AtomicBool>, timeout: Duration) -> Result<File> {
    let file = open_lock(path)?;
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            bail!("cancelled while waiting for lock {}", path.display());
        }
        match file.try_lock().map_err(io::Error::from) {
            Ok(()) => return Ok(file),
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    bail!("timed out waiting for lock {}", path.display());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => {
                return Err(err).with_context(|| format!("locking {}", path.display()));
            }
        }
    }
}

/// Read-modify-write a serialized document under an exclusive companion lock, publishing the
/// result durably with [`atomic::write_durable`].
pub fn update_document<T, F>(
    path: &Path,
    load: impl FnOnce(&[u8]) -> Result<T>,
    encode: impl FnOnce(&T) -> Result<Vec<u8>>,
    default: impl FnOnce() -> T,
    update: F,
) -> Result<T>
where
    F: FnOnce(&mut T) -> Result<()>,
{
    let _guard = locked(&companion_lock_path(path))?;
    let mut doc = match fs::read(path) {
        Ok(bytes) => load(&bytes)?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => default(),
        Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
    };
    update(&mut doc)?;
    let bytes = encode(&doc)?;
    atomic::write_durable(path, &bytes)?;
    Ok(doc)
}

/// Read-modify-write a JSON document under an exclusive companion lock and publish durably.
pub fn update_json_document<T, F>(path: &Path, update: F) -> Result<T>
where
    T: Default + Serialize + DeserializeOwned,
    F: FnOnce(&mut T) -> Result<()>,
{
    update_document(
        path,
        |bytes| {
            serde_json::from_slice(bytes).with_context(|| format!("parsing {}", path.display()))
        },
        |doc| {
            serde_json::to_vec_pretty(doc).with_context(|| format!("encoding {}", path.display()))
        },
        T::default,
        update,
    )
}

#[cfg(test)]
mod tests;
