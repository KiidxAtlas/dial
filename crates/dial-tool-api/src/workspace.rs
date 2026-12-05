//! Workspace confinement (`ScopedPath`) and explicit project-root discovery for nested
//! monorepo ecosystems (`ProjectRootResolver`).

use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// Supported package/project ecosystems for lockfile-anchored root resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectEcosystem {
    Rust,
    Node,
    Python,
    Go,
}

impl ProjectEcosystem {
    const fn markers(self) -> &'static [&'static str] {
        match self {
            Self::Rust => &["Cargo.lock", "Cargo.toml"],
            Self::Node => &[
                "pnpm-lock.yaml",
                "package-lock.json",
                "yarn.lock",
                "package.json",
            ],
            Self::Python => &["uv.lock", "poetry.lock", "pyproject.toml"],
            Self::Go => &["go.mod"],
        }
    }
}

/// A path verified to remain inside its owning workspace root (blocking `..` escapes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedPath {
    root: PathBuf,
    relative: PathBuf,
    absolute: PathBuf,
}

fn canonical_prefix(path: &Path) -> Result<PathBuf, String> {
    let mut resolved = PathBuf::new();
    let mut missing = false;
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !resolved.pop() {
                    return Err(format!("path escapes root: {}", path.display()));
                }
            }
            other => {
                resolved.push(other.as_os_str());
                if missing {
                    continue;
                }
                match std::fs::symlink_metadata(&resolved) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        resolved = resolved.canonicalize().map_err(|error| {
                            format!("cannot resolve symlink {}: {error}", resolved.display())
                        })?;
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        missing = true;
                    }
                    Err(error) => {
                        return Err(format!(
                            "cannot inspect path {}: {error}",
                            resolved.display()
                        ));
                    }
                }
            }
        }
    }
    Ok(resolved)
}

impl ScopedPath {
    /// Resolves `input` relative to `root` and refuses lexical or symlink traversal outside `root`.
    pub fn resolve(root: &Path, input: &Path) -> Result<Self, String> {
        let canonical_root = canonical_prefix(root)?;
        let joined = if input.is_absolute() {
            input.to_path_buf()
        } else {
            canonical_root.join(input)
        };
        let mut normalized = PathBuf::new();
        for comp in joined.components() {
            match comp {
                Component::CurDir => {}
                Component::ParentDir => {
                    if !normalized.pop() {
                        return Err(format!("path escapes root: {}", input.display()));
                    }
                }
                other => normalized.push(other.as_os_str()),
            }
        }
        let resolved = canonical_prefix(&normalized)?;
        if !resolved.starts_with(&canonical_root) {
            return Err(format!(
                "path {} escapes workspace root {}",
                input.display(),
                canonical_root.display()
            ));
        }
        let relative = resolved
            .strip_prefix(&canonical_root)
            .unwrap_or(&resolved)
            .to_path_buf();
        Ok(Self {
            root: canonical_root,
            relative,
            absolute: resolved,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn relative(&self) -> &Path {
        &self.relative
    }

    pub fn absolute(&self) -> &Path {
        &self.absolute
    }
}

/// Resolves the nearest project root for an ecosystem, supporting both explicit subproject paths
/// and upward traversal within a confined workspace root (solving nested-monorepo `dep_source`).
pub struct ProjectRootResolver;

impl ProjectRootResolver {
    pub fn find_root(
        workspace_root: &Path,
        start: &Path,
        ecosystem: ProjectEcosystem,
    ) -> Option<PathBuf> {
        let scoped = ScopedPath::resolve(workspace_root, start).ok()?;
        let mut cursor = if scoped.absolute().is_file() {
            scoped.absolute().parent()?.to_path_buf()
        } else {
            scoped.absolute().to_path_buf()
        };
        loop {
            for marker in ecosystem.markers() {
                if cursor.join(marker).is_file() {
                    return Some(cursor);
                }
            }
            if cursor == scoped.root() {
                return None;
            }
            cursor = cursor.parent()?.to_path_buf();
        }
    }
}
