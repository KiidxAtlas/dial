//! Atomic daemon metadata lockfile (`$DIAL_HOME/run/diald.json`) and build/protocol version checks.

use anyhow::{Context, Result};
use dial_config::DaemonConfig;
use dial_protocol::DaemonInfo;
use std::fs;
use std::path::{Path, PathBuf};

/// Compatibility outcome when a client inspects a running daemon's lockfile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockCompatibility {
    Compatible,
    ProtocolMismatch { running: u32, expected: u32 },
    BuildRevisionMismatch { running: String, expected: String },
}

/// Manages reading, atomic writing, and version verification of `$DIAL_HOME/run/diald.json`.
#[derive(Debug, Clone)]
pub struct DaemonLockfile {
    path: PathBuf,
}

impl DaemonLockfile {
    pub fn for_dial_home(dial_home: &Path) -> Self {
        Self {
            path: DaemonConfig::default_metadata_path(dial_home),
        }
    }

    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn read(&self) -> Result<Option<DaemonInfo>> {
        if !self.path.is_file() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&self.path)
            .with_context(|| format!("failed to read daemon lockfile {}", self.path.display()))?;
        let info: DaemonInfo = serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse daemon lockfile {}", self.path.display()))?;
        Ok(Some(info))
    }

    pub fn write_atomic(&self, info: &DaemonInfo) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create run directory {}", parent.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
            }
        }
        let tmp = self
            .path
            .with_extension(format!("tmp.{}", std::process::id()));
        let bytes = serde_json::to_vec_pretty(info)?;
        fs::write(&tmp, bytes)?;
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    pub fn remove_if_owned(&self, pid: u32) -> Result<bool> {
        let Some(current) = self.read()? else {
            return Ok(false);
        };
        if current.pid != pid {
            return Ok(false);
        }
        let _ = fs::remove_file(&self.path);
        Ok(true)
    }

    pub fn check_compatibility(
        info: &DaemonInfo,
        expected_build_rev: &str,
        expected_protocol_version: u32,
    ) -> LockCompatibility {
        if info.protocol_version != expected_protocol_version {
            return LockCompatibility::ProtocolMismatch {
                running: info.protocol_version,
                expected: expected_protocol_version,
            };
        }
        if info.build_rev != expected_build_rev {
            return LockCompatibility::BuildRevisionMismatch {
                running: info.build_rev.clone(),
                expected: expected_build_rev.to_owned(),
            };
        }
        LockCompatibility::Compatible
    }
}
