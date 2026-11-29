//! A turn's net local file changes, independent of Git and of undo's pre-image storage.
use crate::tools::Workspace;
use dial_core::workspace_copy::{
    DEPENDENCY_DIRS, ROOT_GENERATED_DIRS, SECRET_DIRS, is_secret_file,
};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const MAX_ENTRIES: usize = 100_000;
const MAX_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_REPORTED_PATHS: usize = 2_000;

#[derive(Serialize)]
pub(super) struct FileChanges {
    paths: Vec<String>,
    /// None means the tracked scope was covered at both boundaries and the list was not capped.
    incomplete: Option<&'static str>,
}

type Fingerprint = ([u8; 32], u32);
type Files = BTreeMap<PathBuf, Fingerprint>;

pub(super) struct Snapshot {
    roots: BTreeSet<PathBuf>,
    files: Files,
    complete: bool,
}

/// A repository's own ignore rules, used only to skip whole directories such as experiment output
/// or generated trees (the scan already skips `target/` and `node_modules/` the same way).
/// Ignored files inside scanned directories still count, so the list stays independent of Git.
#[derive(Clone, Default)]
struct IgnoredDirs(Arc<Mutex<Vec<(PathBuf, Gitignore)>>>);

impl IgnoredDirs {
    /// Load `dir`'s root ignore rules when it is a repository root. Nested `.gitignore` files are
    /// not read; directories they alone exclude are scanned within the usual limits.
    fn register(&self, dir: &Path) {
        if !dir.join(".git").exists() {
            return;
        }
        let mut repos = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if repos.iter().any(|(root, _)| root == dir) {
            return;
        }
        let mut builder = GitignoreBuilder::new(dir);
        // A malformed pattern line is skipped; the remaining rules still apply.
        let _ = builder.add(dir.join(".gitignore"));
        let _ = builder.add(dir.join(".git/info/exclude"));
        if let Ok(rules) = builder.build() {
            repos.push((dir.to_owned(), rules));
        }
    }

    fn register_ancestors(&self, root: &Path) {
        for dir in root.ancestors() {
            self.register(dir);
        }
    }

    fn is_ignored(&self, dir: &Path) -> bool {
        let repos = self.0.lock().unwrap_or_else(|p| p.into_inner());
        repos.iter().any(|(root, rules)| {
            dir != root && dir.starts_with(root) && rules.matched(dir, true).is_ignore()
        })
    }
}

impl Snapshot {
    pub(super) fn capture(workspace: &Workspace) -> Self {
        let roots: BTreeSet<_> = workspace.roots().map(Path::to_owned).collect();
        let exclusions: Vec<_> = workspace
            .file_tracking_exclusions()
            .map(Path::to_owned)
            .collect();
        let mut snapshot = Self {
            roots,
            files: Files::new(),
            complete: true,
        };
        let mut entries = 0;
        let mut bytes = MAX_BYTES;
        for root in &snapshot.roots {
            // Do not scan an overlapping attached root twice or bypass the parent's exclusions.
            if snapshot
                .roots
                .iter()
                .any(|other| other != root && root.starts_with(other))
            {
                continue;
            }
            if exclusions.iter().any(|path| root.starts_with(path))
                || !fs::symlink_metadata(root).is_ok_and(|m| m.is_dir())
            {
                snapshot.complete = false;
                continue;
            }
            let mut builder = ignore::WalkBuilder::new(root);
            builder
                .standard_filters(false)
                .follow_links(false)
                .sort_by_file_path(Path::cmp);
            let ignored = IgnoredDirs::default();
            ignored.register_ancestors(root);
            let exclusions = exclusions.clone();
            builder.filter_entry(move |entry| {
                if entry.depth() == 0 {
                    return true;
                }
                let name = entry.file_name().to_string_lossy();
                let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
                if exclusions.iter().any(|path| entry.path().starts_with(path))
                    || SECRET_DIRS.contains(&name.as_ref())
                    || is_secret_file(&name)
                    || (is_dir
                        && (DEPENDENCY_DIRS.contains(&name.as_ref())
                            || ROOT_GENERATED_DIRS.contains(&name.as_ref())))
                {
                    return false;
                }
                if is_dir {
                    if ignored.is_ignored(entry.path()) {
                        return false;
                    }
                    ignored.register(entry.path());
                }
                true
            });
            for entry in builder.build() {
                entries += 1;
                if entries > MAX_ENTRIES {
                    snapshot.complete = false;
                    return snapshot;
                }
                let Ok(entry) = entry else {
                    snapshot.complete = false;
                    continue;
                };
                if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                    continue;
                }
                match fingerprint(entry.path(), &mut bytes) {
                    Ok(value) => {
                        snapshot.files.insert(entry.into_path(), value);
                    }
                    Err(_) => snapshot.complete = false,
                }
            }
        }
        snapshot
    }

    pub(super) fn changes(
        self,
        next: Self,
        root: &Path,
        checkpoint_paths: &[String],
    ) -> FileChanges {
        let complete = self.complete && next.complete && self.roots == next.roots;
        let mut paths = BTreeSet::new();
        let mut incomplete = (!complete).then_some("Workspace roots changed, or a filesystem scan could not cover every tracked file within its limits.");
        for (path, before) in &self.files {
            let changed = match next.files.get(path) {
                Some(after) => before != after,
                None => complete,
            };
            if changed {
                add_path(&mut paths, path, root, &mut incomplete);
            }
        }
        if complete {
            for path in next.files.keys().filter(|p| !self.files.contains_key(*p)) {
                add_path(&mut paths, path, root, &mut incomplete);
            }
        } else {
            // Absence in an incomplete scan is not evidence of creation/deletion.
            paths.extend(checkpoint_paths.iter().cloned());
        }
        if paths.len() > MAX_REPORTED_PATHS {
            incomplete = Some("The recorded file list reached its reporting limit.");
        }
        FileChanges {
            paths: paths.into_iter().take(MAX_REPORTED_PATHS).collect(),
            incomplete,
        }
    }
}

fn add_path(
    paths: &mut BTreeSet<String>,
    path: &Path,
    root: &Path,
    incomplete: &mut Option<&'static str>,
) {
    if let Some(path) = path.strip_prefix(root).unwrap_or(path).to_str() {
        paths.insert(path.to_owned());
    } else {
        *incomplete = Some("A changed filename could not be represented as text.");
    }
}

fn fingerprint(path: &Path, remaining: &mut u64) -> io::Result<Fingerprint> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let before = file.metadata()?;
    if !before.is_file() || before.len() > *remaining {
        return Err(io::Error::other(
            "not a regular file or scan byte budget exceeded",
        ));
    }
    let mut hash = Sha256::new();
    let read = io::copy(&mut (&file).take(before.len().saturating_add(1)), &mut hash);
    // Charge failed/unstable reads too, not only successful fingerprints.
    *remaining = remaining.saturating_sub(read.as_ref().copied().unwrap_or(before.len()));
    let after = file.metadata()?;
    if read? != before.len()
        || before.modified()? != after.modified()?
        || before.len() != after.len()
    {
        return Err(io::Error::other("file changed during scan"));
    }
    let mode = crate::platform::fs::mode(&after) & 0o7777;
    Ok((hash.finalize().into(), mode))
}

#[cfg(test)]
mod tests;
