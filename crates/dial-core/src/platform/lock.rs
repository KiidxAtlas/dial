//! Shared owner-only file locking.
//!
//! Consolidates the lock-file openers across settings, Ollama server leases, process capture, training compute locks, and Desktop
//! preference stores.

use crate::platform::{atomic, fs as platform_fs};
use anyhow::{Context, Result, bail};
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

/// An exclusive lock on a whole file, released on drop. Closing the file alone is not enough: a
/// child being spawned by any thread shares the lock until it execs, so finished work would still
/// look active.
#[derive(Debug)]
pub struct HeldLock(File);

impl HeldLock {
    /// Locks `file` without blocking; `None` when another owner holds it.
    pub fn try_acquire(file: File) -> io::Result<Option<Self>> {
        match file.try_lock().map_err(io::Error::from) {
            Ok(()) => Ok(Some(Self(file))),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl Drop for HeldLock {
    fn drop(&mut self) {
        // Closing the file still releases the lock if this fails.
        let _ = self.0.unlock();
    }
}

#[cfg(test)]
mod tests;
