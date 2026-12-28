//! Opt-in pre-images of the project root, so files a shell command changes can be undone.
//!
//! Tools call `before_write` before they change a file; a shell command cannot. With
//! `shell.undo_snapshot` the agent copies the project's source files once per turn, before the
//! first shell command that may change files, and compares after each command. A file the command
//! changed, created or deleted becomes an ordinary entry of the turn's manifest, attributed to
//! [`SHELL_WRITER`], so `/undo`, `/undo files` and `/review files` handle it like a tool edit.
//!
//! Other sessions, editors and people change the same project. Only a difference that appears while
//! this session's own command or background work runs counts as its change, unless another session
//! claims it (see [`claims`]). Any other difference moves into the pre-image instead: it is not
//! listed, `/undo` leaves it alone, and a later command is compared with the file as it then was.
//!
//! Only the project root is covered. Ignored files, dependency and build directories,
//! credential-like files and symlinks are left out, as are effects outside the project.
use super::claims::OtherWrites;
use super::revisions::state_of;
use super::*;
use dial_core::workspace_copy::{
    DEPENDENCY_DIRS, ROOT_GENERATED_DIRS, SECRET_DIRS, is_secret_file,
};
use std::collections::{BTreeMap, BTreeSet};
use std::time::SystemTime;

/// Writer recorded for entries a shell command produced.
pub const SHELL_WRITER: &str = "shell";
/// A project with more source files than this is not snapshotted.
pub const SHELL_SNAPSHOT_MAX_FILES: usize = 20_000;
/// A project whose copied source files exceed this is not snapshotted.
pub const SHELL_SNAPSHOT_MAX_BYTES: u64 = 512 * 1024 * 1024;
/// Directory, inside a session's checkpoints, holding the copies. Each turn replaces it.
pub const SHELL_SNAPSHOT_DIR: &str = "shell-snapshot";

/// Whether this turn's shell commands are compared against a pre-image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellCoverage {
    /// A pre-image of this many files exists for the turn.
    Covered { files: usize },
    /// No pre-image: shell effects stay outside checkpoints this turn. The text says why.
    Unavailable(String),
}

/// Cheap identity of a file's content and mode; a difference is confirmed by comparing bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
    mode: u32,
    /// Unix inode and status-change time, which also move when a file is replaced in place.
    #[cfg(unix)]
    identity: (u64, i64, i64),
}

impl Stamp {
    fn of(meta: &fs::Metadata) -> Self {
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            (meta.ino(), meta.ctime(), meta.ctime_nsec())
        };
        Self {
            len: meta.len(),
            modified: meta.modified().ok(),
            mode: platform_fs::mode(meta) & 0o7777,
            #[cfg(unix)]
            identity,
        }
    }
}

struct Saved {
    stamp: Stamp,
    /// File name of the copy in the snapshot store; `None` for a file over `MAX_FILE_BYTES`,
    /// which is tracked by its stamp only.
    blob: Option<usize>,
}

pub(super) struct ShellSnapshot {
    turn: u64,
    /// Pre-image by project-relative path, or why none could be taken this turn.
    files: Result<BTreeMap<String, Saved>, String>,
    /// Every covered file just before the running command, to tell its changes from earlier ones.
    before: Option<BTreeMap<String, Stamp>>,
    /// When the project was last compared: differences found next appeared after this.
    compared: SystemTime,
    /// Store name for the next copy added to the pre-image.
    next_blob: usize,
}

impl ShellSnapshot {
    fn coverage(&self) -> ShellCoverage {
        match &self.files {
            Ok(files) => ShellCoverage::Covered { files: files.len() },
            Err(reason) => ShellCoverage::Unavailable(reason.clone()),
        }
    }
}

impl Checkpoints {
    /// Take this turn's pre-image of the project root unless it already exists. Call before a
    /// shell command that may change files. Never fails the command: a project that is too large
    /// or unreadable reports [`ShellCoverage::Unavailable`] for the rest of the turn.
    pub fn snapshot_for_shell(&self) -> ShellCoverage {
        let mut inner = self.lock();
        let Some(turn) = inner.current.as_ref().map(|manifest| manifest.turn) else {
            return ShellCoverage::Unavailable("no checkpoint turn is active".into());
        };
        if let Some(snapshot) = inner.shell.as_ref().filter(|shell| shell.turn == turn) {
            return snapshot.coverage();
        }
        let compared = SystemTime::now();
        let files = self.copy_sources().map_err(|error| format!("{error:#}"));
        if files.is_err() {
            self.remove_shell_store();
        }
        let snapshot = ShellSnapshot {
            turn,
            next_blob: files.as_ref().map_or(0, BTreeMap::len),
            files,
            before: None,
            compared,
        };
        let coverage = snapshot.coverage();
        inner.shell = Some(snapshot);
        coverage
    }

    /// Record what this session's background work changed since the last comparison as checkpoint
    /// entries holding the earlier content, leaving out what other sessions claim. Returns the
    /// recorded paths. Call only when such work ran: without any, a difference is someone else's.
    /// Without a pre-image for the active turn this records nothing.
    pub fn record_shell_changes(&self) -> Result<Vec<String>> {
        let mut inner = self.lock();
        let Some((recorded, _, sources)) = self.record_differences(&mut inner)? else {
            return Ok(Vec::new());
        };
        self.adopt_differences(&mut inner, &sources);
        Ok(recorded)
    }

    /// Note the project's state right before one command runs. What changed since the last
    /// comparison is this session's only if its `background_work` ran meanwhile. Returns whether a
    /// pre-image for the active turn exists to compare the command's changes with.
    pub fn begin_shell_command(&self, background_work: bool) -> Result<bool> {
        let mut inner = self.lock();
        if let Some(shell) = &mut inner.shell {
            shell.before = None;
        }
        let sources = if background_work {
            let Some((_, _, sources)) = self.record_differences(&mut inner)? else {
                return Ok(false);
            };
            sources
        } else {
            let turn = inner.current.as_ref().map(|manifest| manifest.turn);
            let Some(shell) = inner
                .shell
                .as_mut()
                .filter(|shell| Some(shell.turn) == turn && shell.files.is_ok())
            else {
                return Ok(false);
            };
            shell.compared = SystemTime::now();
            self.source_files()?
        };
        self.adopt_differences(&mut inner, &sources);
        if let Some(shell) = &mut inner.shell {
            shell.before = Some(stamps(sources));
        }
        Ok(true)
    }

    /// Record what changed since [`Self::begin_shell_command`], leaving out what other sessions
    /// claim. Returns the changed files, including ones an earlier call of the turn already
    /// changed.
    pub fn finish_shell_command(&self) -> Result<Vec<String>> {
        let mut inner = self.lock();
        let before = inner.shell.as_mut().and_then(|shell| shell.before.take());
        let Some(before) = before else {
            return Ok(Vec::new());
        };
        let Some((_, others, sources)) = self.record_differences(&mut inner)? else {
            return Ok(Vec::new());
        };
        self.adopt_differences(&mut inner, &sources);
        let Some(manifest) = &inner.current else {
            return Ok(Vec::new());
        };
        let after = stamps(sources);
        let moved: BTreeSet<&String> = before
            .iter()
            .filter(|(rel, stamp)| match after.get(*rel) {
                Some(now) => now != *stamp,
                // A file the walk no longer lists may only have become ignored.
                None => fs::symlink_metadata(self.root.join(rel))
                    .map_or(true, |meta| Stamp::of(&meta) != **stamp),
            })
            .map(|(rel, _)| rel)
            .chain(after.keys().filter(|rel| !before.contains_key(*rel)))
            .collect();
        // A file outside the turn's manifest was only touched, or is another session's.
        let known = known_paths(manifest);
        let changed: Vec<String> = moved
            .into_iter()
            .filter(|rel| known.contains(*rel) && !others.explain(&self.root.join(rel)))
            .cloned()
            .collect();
        for rel in &changed {
            let path = self.root.join(rel);
            inner.claims.wrote(&path, state_of(&path).0);
        }
        if !changed.is_empty() {
            inner.claims.publish(&self.dir);
        }
        Ok(changed)
    }

    /// Of `paths`, changed in the project since `since`, those that are not `turn`'s doing:
    /// another session claims them, or, when `all_compared` says every command of the turn was
    /// compared with a pre-image, that pre-image covers them and no command was credited with
    /// them. Paths are project-relative, or absolute elsewhere.
    pub fn changed_by_others(
        &self,
        turn: u64,
        since: SystemTime,
        all_compared: bool,
        paths: &[String],
    ) -> BTreeSet<String> {
        let own: BTreeSet<PathBuf> = self
            .changed_files(turn)
            .into_iter()
            .map(PathBuf::from)
            .collect();
        let others = OtherWrites::since(&self.dir, since);
        let inner = self.lock();
        let covered = inner
            .shell
            .as_ref()
            .filter(|shell| all_compared && shell.turn == turn)
            .and_then(|shell| shell.files.as_ref().ok());
        // Files created since the last comparison are not in the pre-image yet.
        let listed: BTreeSet<String> = covered
            .and_then(|_| self.source_files().ok())
            .into_iter()
            .flatten()
            .map(|(rel, _)| rel)
            .collect();
        paths
            .iter()
            .filter(|path| !own.contains(Path::new(path)))
            .filter(|path| {
                let path = path.as_str();
                let absolute = self.root.join(path);
                // A file that is gone and not in the pre-image was gone before it was taken, or
                // left it when another's deletion was found.
                covered.is_some_and(|files| {
                    files.contains_key(path)
                        || listed.contains(path)
                        || (Path::new(path).is_relative()
                            && fs::symlink_metadata(&absolute).is_err())
                }) || others.explain(&absolute)
            })
            .cloned()
            .collect()
    }

    /// Add the differences from the pre-image that no other session claims to the turn's manifest.
    /// Returns the newly recorded paths, the other sessions' claims and the project's files as
    /// walked, or `None` without a pre-image.
    fn record_differences(
        &self,
        inner: &mut Inner,
    ) -> Result<Option<(Vec<String>, OtherWrites, SourceFiles)>> {
        let Some(mut manifest) = inner.current.clone() else {
            return Ok(None);
        };
        let Some(shell) = inner
            .shell
            .as_mut()
            .filter(|shell| shell.turn == manifest.turn)
        else {
            return Ok(None);
        };
        let Ok(files) = &shell.files else {
            return Ok(None);
        };
        let since = std::mem::replace(&mut shell.compared, SystemTime::now());
        let known = known_paths(&manifest);
        let store = self.dir.join(SHELL_SNAPSHOT_DIR);
        // Each difference with its earlier content, `None` when that was too large to copy.
        let mut changed = Vec::new();
        for (rel, saved) in files {
            if known.contains(rel) {
                continue;
            }
            let path = self.root.join(rel);
            let current = fs::symlink_metadata(&path)
                .ok()
                .filter(fs::Metadata::is_file);
            // Off Unix we have no inode/change-time stamp. A same-size rewrite can
            // preserve mtime, so compare the saved bytes whenever we have them.
            if current.as_ref().is_some_and(|meta| {
                (cfg!(unix) || saved.blob.is_none()) && Stamp::of(meta) == saved.stamp
            }) {
                continue;
            }
            let Some(blob) = saved.blob else {
                changed.push((rel, None));
                continue;
            };
            let before = fs::read(store.join(blob.to_string()))
                .with_context(|| format!("reading the shell pre-image of {rel}"))?;
            // A moved stamp with the same bytes and mode (a `touch`, a rewrite in place) is not
            // a change.
            if current.as_ref().is_some_and(|meta| {
                meta.len() == saved.stamp.len
                    && platform_fs::mode(meta) & 0o7777 == saved.stamp.mode
                    && fs::read(&path).is_ok_and(|now| now == before)
            }) {
                continue;
            }
            changed.push((rel, Some((before, saved.stamp.mode))));
        }
        let sources = self.source_files()?;
        let created: Vec<&String> = sources
            .iter()
            .map(|(rel, _)| rel)
            .filter(|rel| !files.contains_key(*rel) && !known.contains(*rel))
            .collect();
        // Read after the comparison, so a write it saw has had the time to be claimed.
        let others = OtherWrites::since(&self.dir, since);
        let own = |rel: &String| !others.explain(&self.root.join(rel));
        let mut recorded = Vec::new();
        for (rel, before) in changed.into_iter().filter(|(rel, _)| own(rel)) {
            recorded.push(rel.clone());
            let Some((before, mode)) = before else {
                manifest.skipped.push(rel.clone());
                continue;
            };
            let target = turn_dir(&self.dir, manifest.turn)
                .join("files")
                .join(manifest.entries.len().to_string());
            self.write_deferred(&target, &before)?;
            manifest.entries.push(Entry {
                rel: rel.clone(),
                root: None,
                existed: true,
                mode,
                writers: vec![SHELL_WRITER.to_owned()],
                len: Some(before.len() as u64),
                new_dirs: None,
            });
        }
        for rel in created.into_iter().filter(|rel| own(rel)) {
            manifest.entries.push(Entry {
                rel: rel.clone(),
                root: None,
                existed: false,
                mode: 0,
                writers: vec![SHELL_WRITER.to_owned()],
                len: None,
                new_dirs: None,
            });
            recorded.push(rel.clone());
        }
        if !recorded.is_empty() {
            self.write_manifest_deferred(&manifest)?;
            inner.current = Some(manifest);
            for rel in &recorded {
                let path = self.root.join(rel);
                inner.claims.wrote(&path, state_of(&path).0);
            }
            inner.claims.publish(&self.dir);
        }
        Ok(Some((recorded, others, sources)))
    }

    /// Bring the pre-image up to the project as walked in `sources`, for every file the turn's
    /// manifest does not hold. Those differences are not this session's.
    fn adopt_differences(&self, inner: &mut Inner, sources: &SourceFiles) {
        let Inner { shell, current, .. } = inner;
        let (Some(shell), Some(manifest)) = (shell, current) else {
            return;
        };
        let Ok(files) = &mut shell.files else { return };
        let known = known_paths(manifest);
        let store = self.dir.join(SHELL_SNAPSHOT_DIR);
        let listed: BTreeSet<&String> = sources.iter().map(|(rel, _)| rel).collect();
        // A file the walk no longer lists may only have become ignored.
        files.retain(|rel, _| {
            known.contains(rel)
                || listed.contains(rel)
                || fs::symlink_metadata(self.root.join(rel)).is_ok()
        });
        for (rel, meta) in sources {
            if known.contains(rel)
                || files
                    .get(rel)
                    .is_some_and(|saved| saved.stamp == Stamp::of(meta))
            {
                continue;
            }
            let path = self.root.join(rel);
            // A fresh name keeps the previous copy intact should this one fail.
            let blob = shell.next_blob;
            shell.next_blob += 1;
            let copied = meta.len() <= MAX_FILE_BYTES
                && platform_fs::copy_on_write(&path, &store.join(blob.to_string())).is_ok();
            // Stamp after the copy, so cloning cannot make the source look changed.
            let Ok(meta) = fs::symlink_metadata(&path) else {
                files.remove(rel);
                continue;
            };
            let previous = files.insert(
                rel.clone(),
                Saved {
                    stamp: Stamp::of(&meta),
                    // Without a copy the file is still known to exist, so undo never deletes it.
                    blob: copied.then_some(blob),
                },
            );
            if let Some(old) = previous.and_then(|saved| saved.blob) {
                let _ = fs::remove_file(store.join(old.to_string()));
            }
        }
    }

    /// Forget the pre-image; the next shell command of a turn takes a fresh one.
    pub(super) fn drop_shell_snapshot(&self, inner: &mut Inner) {
        if inner.shell.take().is_some() {
            self.remove_shell_store();
        }
    }

    /// Best effort: a leftover store is replaced by the next snapshot and never read otherwise.
    pub(super) fn remove_shell_store(&self) {
        let _ = fs::remove_dir_all(self.dir.join(SHELL_SNAPSHOT_DIR));
    }

    fn copy_sources(&self) -> Result<BTreeMap<String, Saved>> {
        let store = self.dir.join(SHELL_SNAPSHOT_DIR);
        match fs::remove_dir_all(&store) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("clearing the previous shell pre-image"),
        }
        platform_fs::create_dir_owner_only(&fs::DirBuilder::new(), &store)
            .context("creating the shell pre-image store")?;
        let sources = self.source_files()?;
        ensure!(
            sources.len() <= SHELL_SNAPSHOT_MAX_FILES,
            "the project has more than {SHELL_SNAPSHOT_MAX_FILES} source files"
        );
        let mut files = BTreeMap::new();
        let mut bytes = 0u64;
        for (index, (rel, meta)) in sources.into_iter().enumerate() {
            let path = self.root.join(&rel);
            let blob = if meta.len() > MAX_FILE_BYTES {
                None
            } else {
                bytes += meta.len();
                ensure!(
                    bytes <= SHELL_SNAPSHOT_MAX_BYTES,
                    "the project's source files exceed {} MiB",
                    SHELL_SNAPSHOT_MAX_BYTES / (1024 * 1024)
                );
                platform_fs::copy_on_write(&path, &store.join(index.to_string()))
                    .with_context(|| format!("copying {rel} for the shell pre-image"))?;
                Some(index)
            };
            // Stamp after the copy, so cloning cannot make the source look changed.
            let meta = fs::symlink_metadata(&path).with_context(|| format!("inspecting {rel}"))?;
            files.insert(
                rel,
                Saved {
                    stamp: Stamp::of(&meta),
                    blob,
                },
            );
        }
        Ok(files)
    }

    /// Regular files of the project root that a pre-image covers, sorted by relative path. Stops
    /// one past `SHELL_SNAPSHOT_MAX_FILES`, so a caller can tell an oversized project.
    fn source_files(&self) -> Result<SourceFiles> {
        let mut builder = ignore::WalkBuilder::new(&self.root);
        builder
            .hidden(false)
            .follow_links(false)
            .require_git(false)
            .git_global(false);
        let private = self.dir.clone();
        builder.filter_entry(move |entry| {
            let name = entry.file_name().to_string_lossy();
            let name = name.as_ref();
            entry.depth() == 0
                || !(SECRET_DIRS.contains(&name)
                    || DEPENDENCY_DIRS.contains(&name)
                    || is_secret_file(name)
                    || (entry.depth() == 1 && ROOT_GENERATED_DIRS.contains(&name))
                    || entry.path().starts_with(&private))
        });
        let mut files = Vec::new();
        for entry in builder.build() {
            // An unreadable directory is left out; a shell command running as the same user
            // cannot change what this walk cannot read.
            let Ok(entry) = entry else { continue };
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                continue;
            }
            let Some(rel) = entry
                .path()
                .strip_prefix(&self.root)
                .ok()
                .and_then(Path::to_str)
            else {
                continue;
            };
            let Ok(meta) = entry.metadata() else { continue };
            files.push((rel.to_owned(), meta));
            if files.len() > SHELL_SNAPSHOT_MAX_FILES {
                break;
            }
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(files)
    }
}

/// Regular files by project-relative path.
type SourceFiles = Vec<(String, fs::Metadata)>;

/// Project-relative paths the turn already recorded.
fn known_paths(manifest: &Manifest) -> BTreeSet<String> {
    manifest
        .entries
        .iter()
        .filter(|entry| entry.root.is_none())
        .map(|entry| entry.rel.clone())
        .chain(manifest.skipped.iter().cloned())
        .collect()
}

fn stamps(files: SourceFiles) -> BTreeMap<String, Stamp> {
    files
        .into_iter()
        .map(|(rel, meta)| (rel, Stamp::of(&meta)))
        .collect()
}

#[cfg(test)]
mod tests;
