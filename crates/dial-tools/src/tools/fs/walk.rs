//! The one workspace file walker behind `glob`, `grep` and `ast_search`/`ast_edit`.
//!
//! * `.gitignore` rules apply (also without a `.git` directory), so build output and virtualenvs
//!   are not searched and do not eat the visited-entry budget. Dotfiles are still visited.
//! * Directory enumeration is bounded before sorting, including ignored names; oversized
//!   directories are omitted and reported as incomplete by both walkers.
//! * `.git`, `node_modules`, `target`, `.venv`, `__pycache__` and the top-level scratch directory are
//!   skipped even when no ignore file lists them. An explicit start path inside one still works.
//! * Nested linked git worktrees (a `.git` file pointing into another repository's `worktrees/`)
//!   are separate checkouts, not project files, and are skipped the same way.
//! * Symlinks are never followed or reported; entries are visited in sorted order depth-first.
//! * Unscoped behavior searches set `source_first`: recognized build output (`dist`, `build`,
//!   `.next`, …) at any depth is walked after the rest of the tree, under the same budgets, so it
//!   cannot displace source. Output is still searched; explicit scopes keep plain sorted order.

use crate::tools::Workspace;
use crate::workspace_copy::SCRATCH_DIR;
use ignore::WalkBuilder;
use std::path::Path;

pub(in crate::tools) const MAX_WALK_ENTRIES: usize = 50_000;
pub(in crate::tools) const MAX_WALK_DEPTH: usize = 40;
pub(in crate::tools) const SKIPPED_DIRS: &[&str] =
    &[".git", "node_modules", "target", ".venv", "__pycache__"];

/// Generated or build output, recognized by name at any depth. Only the order of `source_first`
/// walks depends on it; these directories are never skipped.
const BUILD_OUTPUT_DIRS: &[&str] = &[
    "build",
    "dist",
    "out",
    "coverage",
    ".next",
    ".nuxt",
    ".output",
    ".svelte-kit",
    ".turbo",
    ".parcel-cache",
    "obj",
];

fn is_build_output(name: &std::ffi::OsStr) -> bool {
    BUILD_OUTPUT_DIRS.iter().any(|dir| name == *dir)
}

/// A nested linked worktree: its `.git` is a small file whose `gitdir:` points into some
/// repository's `worktrees/` directory. Submodules (`gitdir: …/modules/…`) are project content.
pub(crate) fn is_linked_worktree(directory: &Path) -> bool {
    let marker = directory.join(".git");
    let Ok(meta) = std::fs::symlink_metadata(&marker) else {
        return false;
    };
    if !meta.is_file() || meta.len() > 4096 {
        return false;
    }
    std::fs::read_to_string(&marker).is_ok_and(|text| {
        text.trim().strip_prefix("gitdir:").is_some_and(|gitdir| {
            Path::new(gitdir.trim())
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|name| name == "worktrees")
        })
    })
}

pub(crate) struct Walk<'a> {
    ws: &'a Workspace,
    entries: usize,
    entry_limit: usize,
    directory_entries: usize,
    directory_limit: usize,
    /// Build-output directories deferred by `source_first`, with their depth, in walk order.
    deferred: Vec<(std::path::PathBuf, usize)>,
    draining: bool,
    source_first: bool,
    /// Entry/depth/admission limits or I/O errors left results incomplete.
    pub truncated: bool,
}

impl<'a> Walk<'a> {
    pub fn new(ws: &'a Workspace) -> Self {
        Walk {
            ws,
            entries: 0,
            entry_limit: MAX_WALK_ENTRIES,
            directory_entries: 0,
            directory_limit: MAX_WALK_ENTRIES,
            deferred: Vec::new(),
            draining: false,
            source_first: false,
            truncated: false,
        }
    }

    /// Walk recognized build output after all other admitted entries. Deferred directories are
    /// still enumerated under the same entry and directory budgets, so generated output stays
    /// searchable; only the visit order changes. Callers use this for unscoped searches only.
    pub fn source_first(mut self) -> Self {
        self.source_first = true;
        self
    }

    /// Visit every regular file under `start`. `visit` returns false to stop.
    pub fn run(&mut self, start: &Path, visit: &mut dyn FnMut(&Path) -> bool) {
        let ws = self.ws;
        self.run_with_prefix(start, ws.root_containing(start).unwrap_or(&ws.root), visit);
    }

    /// Keep only directories on the way to, or below, `prefix`. Start at the original root so
    /// pruning cannot bypass ancestor ignore rules, skipped directories, or symlink checks.
    pub fn run_with_prefix(
        &mut self,
        start: &Path,
        prefix: &Path,
        visit: &mut dyn FnMut(&Path) -> bool,
    ) {
        // Keep the legacy ignore crate configuration (including parent rules and
        // .git/info/exclude), but own enumeration so admission precedes sorting.
        let mut matcher = WalkBuilder::new(start)
            .hidden(false)
            .follow_links(false)
            .require_git(false)
            .git_global(false)
            .ignore(false)
            .build_matchers()
            .remove(0);
        let completed = self.walk_path(start, start, prefix, 0, &mut matcher, visit);
        let deferred = std::mem::take(&mut self.deferred);
        if completed {
            self.draining = true;
            for (path, depth) in deferred {
                // The deferral already reserved this entry; walking it again counts it once more.
                self.entries -= 1;
                if !self.walk_path(start, &path, prefix, depth, &mut matcher, visit) {
                    break;
                }
            }
            self.draining = false;
        }
    }

    /// Reserve an entry for a build-output directory and walk it after the source pass.
    fn defer(&mut self, path: &Path, depth: usize) -> bool {
        self.entries += 1;
        if self.entries > self.entry_limit {
            self.truncated = true;
            return false;
        }
        self.deferred.push((path.to_path_buf(), depth));
        true
    }

    fn walk_path(
        &mut self,
        start: &Path,
        path: &Path,
        prefix: &Path,
        depth: usize,
        matcher: &mut ignore::IncrementalIgnore,
        visit: &mut dyn FnMut(&Path) -> bool,
    ) -> bool {
        let kind = match std::fs::symlink_metadata(path) {
            Ok(meta) => meta.file_type(),
            Err(_) => {
                self.truncated = true;
                return true;
            }
        };
        let protected = if kind.is_symlink() {
            self.ws.is_protected(path)
        } else {
            self.ws.is_protected_canonical(path)
        };
        if protected {
            return true;
        }
        if depth > 0 {
            let (matched, error) = matcher.matched_with_errors(
                path.strip_prefix(start).expect("walk descendant"),
                kind.is_dir(),
            );
            self.truncated |= error.is_some();
            if matched.is_ignore() {
                return true;
            }
            if kind.is_dir() {
                let name = path.file_name().unwrap_or_default();
                let scratch = name == SCRATCH_DIR && path.parent() == Some(self.ws.root.as_path());
                if scratch
                    || SKIPPED_DIRS.iter().any(|skip| name == *skip)
                    || !(path.starts_with(prefix) || prefix.starts_with(path))
                    || is_linked_worktree(path)
                {
                    return true;
                }
                if self.source_first && !self.draining && is_build_output(name) {
                    return self.defer(path, depth);
                }
            }
        }
        self.entries += 1;
        if self.entries > self.entry_limit {
            self.truncated = true;
            return false;
        }
        if kind.is_file() {
            return visit(path);
        }
        if !kind.is_dir() {
            return true; // Includes symlinks: never follow or report them.
        }
        if depth >= MAX_WALK_DEPTH {
            self.truncated = true;
            return true;
        }
        // At depth 0 or when draining deferred build-output directories, revalidate the full
        // path chain; immediate non-symlink children of an already-validated parent directory
        // were just checked via `symlink_metadata` and `is_protected_canonical` above.
        if (depth == 0 || self.draining)
            && !self
                .ws
                .resolve_read(&self.ws.rel(path))
                .is_ok_and(|resolved| resolved == path)
        {
            self.truncated = true;
            return true;
        }
        let children =
            match bounded_directory(path, self.directory_limit, &mut self.directory_entries) {
                Ok(children) => children,
                Err(error) => {
                    self.truncated = true;
                    return !matches!(error, DirectoryError::Budget);
                }
            };
        for (name, _) in children {
            if !self.walk_path(start, &path.join(name), prefix, depth + 1, matcher, visit) {
                return false;
            }
        }
        true
    }
}

/// Search-only paging walker. Directory admission is bounded before sorting;
/// ignored/policy directories are pruned before their contents are inspected.
/// The legacy walker retains its callers' defaults.
pub(in crate::tools) struct SearchWalk<'a> {
    ws: &'a Workspace,
    hidden: bool,
    gitignore: bool,
    resume: Option<std::path::PathBuf>,
    entries: usize,
    directory_entries: usize,
    ignore_bytes: usize,
    unreadable: usize,
    unreadable_directories: usize,
    oversized_directories: usize,
    excluded: usize,
    symlinks: usize,
    depth_capped: usize,
    stopped: bool,
    omissions: Vec<String>,
    pub next: Option<std::path::PathBuf>,
}

/// Coverage at an admitted file, before any speculative discovery past it.
pub(super) struct FileCoverage {
    entries: usize,
    directory_entries: usize,
    unreadable: usize,
    unreadable_directories: usize,
    oversized_directories: usize,
    excluded: usize,
    symlinks: usize,
    depth_capped: usize,
    omissions: usize,
}

impl<'a> SearchWalk<'a> {
    pub fn new(
        ws: &'a Workspace,
        hidden: bool,
        gitignore: bool,
        resume: Option<std::path::PathBuf>,
    ) -> Self {
        Self {
            ws,
            hidden,
            gitignore,
            resume,
            entries: 0,
            directory_entries: 0,
            ignore_bytes: 0,
            unreadable: 0,
            unreadable_directories: 0,
            oversized_directories: 0,
            excluded: 0,
            symlinks: 0,
            depth_capped: 0,
            omissions: Vec::new(),
            next: None,
            stopped: false,
        }
    }

    fn file_coverage(&self) -> FileCoverage {
        FileCoverage {
            entries: self.entries,
            directory_entries: self.directory_entries,
            unreadable: self.unreadable,
            unreadable_directories: self.unreadable_directories,
            oversized_directories: self.oversized_directories,
            excluded: self.excluded,
            symlinks: self.symlinks,
            depth_capped: self.depth_capped,
            omissions: self.omissions.len(),
        }
    }

    /// Report the same coverage as stopping at this file on a serial walk.
    /// Terminal only: the traversal budgets must not be reused after this.
    pub(super) fn stop_at_file(&mut self, coverage: FileCoverage) {
        self.entries = coverage.entries;
        self.directory_entries = coverage.directory_entries;
        self.unreadable = coverage.unreadable;
        self.unreadable_directories = coverage.unreadable_directories;
        self.oversized_directories = coverage.oversized_directories;
        self.excluded = coverage.excluded;
        self.symlinks = coverage.symlinks;
        self.depth_capped = coverage.depth_capped;
        self.omissions.truncate(coverage.omissions);
        self.next = None;
        self.stopped = true;
    }

    pub(super) fn run_with_file_coverage(
        &mut self,
        start: &Path,
        prefix: &Path,
        visit: &mut dyn FnMut(&Path, FileCoverage) -> bool,
    ) {
        self.run_observed(start, prefix, &mut |path, directory, walk| {
            directory || visit(path, walk.file_coverage())
        });
    }

    pub fn run_with_prefix(
        &mut self,
        start: &Path,
        prefix: &Path,
        visit: &mut dyn FnMut(&Path) -> bool,
    ) {
        self.run_entries(start, prefix, &mut |path, directory| {
            directory || visit(path)
        });
    }

    /// Visit admitted names, including directories, without opening file contents.
    pub fn run_entries(
        &mut self,
        start: &Path,
        prefix: &Path,
        visit: &mut dyn FnMut(&Path, bool) -> bool,
    ) {
        self.run_observed(start, prefix, &mut |path, directory, _| {
            visit(path, directory)
        });
    }

    fn run_observed(
        &mut self,
        start: &Path,
        prefix: &Path,
        visit: &mut dyn FnMut(&Path, bool, &Self) -> bool,
    ) {
        let kind = match std::fs::symlink_metadata(start) {
            Ok(meta) => meta.file_type(),
            Err(_) => {
                self.unreadable += 1;
                self.omit(start, "unreadable scope");
                return;
            }
        };
        let mut rules = self.ancestor_rules(start);
        if !self.walk_path(start, kind, prefix, 0, &mut rules, visit) {
            self.stopped = true;
        }
    }

    /// `.gitignore` rules from the workspace root down to the scope's parent. A search scoped to
    /// `packages/web` must still skip the `dist/` its parent ignores. They apply to what lies
    /// beneath the scope, never to the scope itself, so an explicitly requested ignored directory
    /// is still searched.
    fn ancestor_rules(&mut self, start: &Path) -> Vec<ignore::gitignore::Gitignore> {
        let mut rules = Vec::new();
        if !self.gitignore {
            return rules;
        }
        // Scopes inside an extra read root take that root's rules, as `Walk::run` does.
        let root = self
            .ws
            .root_containing(start)
            .unwrap_or(&self.ws.root)
            .to_path_buf();
        let Ok(relative) = start.strip_prefix(&root) else {
            return rules;
        };
        // `.git/info/exclude` applies repository-wide at the lowest precedence (rules match
        // last-pushed first), as it does for `Walk` and git itself. A worktree's `.git` file
        // has no `info/` beside it.
        let git = root.join(".git");
        if std::fs::symlink_metadata(&git).is_ok_and(|meta| meta.is_dir()) {
            match bounded_ignore(
                &root,
                &git.join("info").join("exclude"),
                &mut self.ignore_bytes,
            ) {
                Ok(Some(rule)) => rules.push(rule),
                Ok(None) => {}
                Err(()) => {
                    self.unreadable += 1;
                    self.omit(&git, "unavailable repository exclude rules");
                }
            }
        }
        let Some(parent) = relative.parent() else {
            return rules;
        };
        let mut directory = root;
        let mut components = parent.components();
        loop {
            match bounded_ignore(
                &directory,
                &directory.join(".gitignore"),
                &mut self.ignore_bytes,
            ) {
                Ok(Some(rule)) => rules.push(rule),
                Ok(None) => {}
                Err(()) => {
                    self.unreadable += 1;
                    self.omit(&directory, "unavailable ancestor ignore rules");
                }
            }
            match components.next() {
                Some(component) => directory.push(component),
                None => break,
            }
        }
        rules
    }

    fn omit(&mut self, path: &Path, reason: &str) {
        if self.omissions.len() < 8 {
            let relative = self.ws.rel(path);
            let shown: String = relative.chars().take(300).collect();
            self.omissions.push(format!(
                "{reason}: {shown}{}",
                if shown.len() < relative.len() {
                    " …[path truncated]"
                } else {
                    ""
                }
            ));
        }
    }

    fn walk_path(
        &mut self,
        path: &Path,
        kind: std::fs::FileType,
        prefix: &Path,
        depth: usize,
        rules: &mut Vec<ignore::gitignore::Gitignore>,
        visit: &mut dyn FnMut(&Path, bool, &Self) -> bool,
    ) -> bool {
        let protected = if kind.is_symlink() {
            self.ws.is_protected(path)
        } else {
            self.ws.is_protected_canonical(path)
        };
        if protected {
            self.excluded += 1;
            return true;
        }
        let directory = kind.is_dir();
        if depth > 0 && !path.starts_with(prefix) && !(directory && prefix.starts_with(path)) {
            return true;
        }
        if let Some(after) = &self.resume
            && path < after.as_path()
            && !(directory && after.starts_with(path))
        {
            return true;
        }
        if self
            .resume
            .as_ref()
            .is_none_or(|after| path >= after.as_path())
        {
            if self.entries >= MAX_WALK_ENTRIES {
                self.next = Some(path.to_path_buf());
                return false;
            }
            self.entries += 1;
        }
        if depth > 0 {
            let name = path.file_name().unwrap_or_default();
            let policy = directory
                && (name == ".git"
                    || (name == SCRATCH_DIR && path.parent() == Some(self.ws.root.as_path()))
                    || (self.gitignore && SKIPPED_DIRS.iter().any(|skip| name == *skip))
                    || is_linked_worktree(path));
            let hidden = !self.hidden && name.to_string_lossy().starts_with('.');
            let ignored = self.gitignore
                && rules
                    .iter()
                    .rev()
                    .find_map(|rule| {
                        let matched = rule.matched(path, directory);
                        if matched.is_none() {
                            None
                        } else {
                            Some(matched.is_ignore())
                        }
                    })
                    .unwrap_or(false);
            if policy || hidden || ignored {
                self.excluded += 1;
                return true;
            }
        }
        if kind.is_symlink() {
            self.symlinks += 1;
            return true;
        }
        if kind.is_file() {
            return visit(path, false, self);
        }
        if !directory {
            return true;
        }
        if depth >= MAX_WALK_DEPTH {
            self.depth_capped += 1;
            self.omit(path, "depth-capped directory");
            return true;
        }
        let confined_dir = if depth == 0 {
            self.ws
                .resolve_read(&self.ws.rel(path))
                .is_ok_and(|resolved| resolved == path)
        } else {
            // Immediate child of an already-validated canonical directory; `is_protected_canonical`
            // was checked above. Verify it is still a real non-symlink directory with one lstat.
            std::fs::symlink_metadata(path)
                .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
        };
        if !confined_dir {
            self.unreadable += 1;
            self.unreadable_directories += 1;
            self.omit(path, "unconfined or changed directory");
            return true;
        }
        // Resuming inside a directory passes through its ancestors, which earlier pages listed.
        let listed = self
            .resume
            .as_ref()
            .is_some_and(|after| path < after.as_path());
        if !listed && !visit(path, true, self) {
            return false;
        }
        let children = match bounded_directory(path, MAX_WALK_ENTRIES, &mut self.directory_entries)
        {
            Ok(children) => children,
            Err(DirectoryError::Budget) => {
                self.next = Some(path.to_path_buf());
                return false;
            }
            Err(DirectoryError::Oversized) => {
                self.oversized_directories += 1;
                self.omit(
                    path,
                    "oversized directory (>50000 immediate entries); narrow scope",
                );
                return true;
            }
            Err(DirectoryError::Unreadable(reason)) => {
                self.unreadable += 1;
                self.unreadable_directories += 1;
                self.omit(path, reason);
                return true;
            }
        };
        let inherited = rules.len();
        if self.gitignore
            && children
                .binary_search_by(|(name, _)| {
                    name.as_os_str().cmp(std::ffi::OsStr::new(".gitignore"))
                })
                .is_ok()
        {
            match bounded_ignore(path, &path.join(".gitignore"), &mut self.ignore_bytes) {
                Ok(Some(rule)) => rules.push(rule),
                Ok(None) => {}
                Err(()) => {
                    self.unreadable += 1;
                    self.omit(path, "unavailable local ignore rules");
                }
            }
        }
        for (name, kind) in children {
            if !self.walk_path(&path.join(name), kind, prefix, depth + 1, rules, visit) {
                rules.truncate(inherited);
                return false;
            }
        }
        rules.truncate(inherited);
        true
    }

    /// Nothing was stopped, capped, oversized or unreadable: the walk covered its whole scope
    /// except entries excluded by ignore rules or policy.
    pub fn is_complete(&self) -> bool {
        !self.stopped
            && self.oversized_directories == 0
            && self.unreadable == 0
            && self.depth_capped == 0
            && self.omissions.is_empty()
    }

    /// Keep search coverage visible; explain actual omissions, not the walker settings.
    pub fn coverage(&self) -> String {
        let complete = self.is_complete();
        let mut line = if complete {
            "walk complete".to_owned()
        } else {
            format!("truncated=true; walk_entries={}", self.entries)
        };
        for (key, count) in [
            ("excluded_by_ignore_or_policy", self.excluded),
            ("oversized_directories", self.oversized_directories),
            ("unreadable_directories", self.unreadable_directories),
            ("unreadable_entries_or_ignore_rules", self.unreadable),
            ("depth_capped_directories", self.depth_capped),
            ("symlinks", if complete { 0 } else { self.symlinks }),
        ] {
            if count > 0 {
                line.push_str(&format!("; {key}={count}"));
            }
        }
        if !self.hidden {
            line.push_str("; hidden=false");
        }
        if !self.gitignore {
            line.push_str("; gitignore=false");
        }
        if !self.omissions.is_empty() {
            let paths = serde_json::to_string(&self.omissions).unwrap_or_else(|_| "[]".into());
            line.push_str(&format!("; omitted_paths={paths}"));
        }
        line
    }
}

/// At most 1 MiB per ignore file and 4 MiB per walk; never open a symlink.
pub(in crate::tools) fn bounded_ignore(
    directory: &Path,
    path: &Path,
    consumed: &mut usize,
) -> Result<Option<ignore::gitignore::Gitignore>, ()> {
    use std::io::Read;
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if !meta.is_file()
        || meta.file_type().is_symlink()
        || meta.len() > 1024 * 1024
        || *consumed + 1024 * 1024 + 1 > 4 * 1024 * 1024
    {
        return Err(());
    }
    let mut source = String::new();
    let mut file = open_search_file(path).map_err(|_| ())?;
    let result = file
        .by_ref()
        .take(1024 * 1024 + 1)
        .read_to_string(&mut source);
    *consumed += source.len();
    result.map_err(|_| ())?;
    if source.len() > 1024 * 1024 {
        return Err(());
    }
    let mut builder = ignore::gitignore::GitignoreBuilder::new(directory);
    for line in source.lines() {
        builder
            .add_line(Some(path.to_path_buf()), line)
            .map_err(|_| ())?;
    }
    builder.build().map(Some).map_err(|_| ())
}

/// Final-component no-follow closes the common metadata/open symlink race.
/// Ancestor replacement races remain subject to Workspace's documented boundary.
pub(in crate::tools) fn open_search_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

/// Mechanism only: callers retain their distinct ignore and policy semantics.
/// Reject the entire directory at limit + 1 rather than returning a filesystem-
/// order-dependent subset. No sort or unbounded allocation occurs before admission.
#[derive(Debug)]
enum DirectoryError {
    Budget,
    Oversized,
    Unreadable(&'static str),
}

fn bounded_directory(
    path: &Path,
    limit: usize,
    consumed: &mut usize,
) -> Result<Vec<(std::ffi::OsString, std::fs::FileType)>, DirectoryError> {
    let mut iterator =
        std::fs::read_dir(path).map_err(|_| DirectoryError::Unreadable("unreadable directory"))?;
    let mut children = Vec::new();
    loop {
        if *consumed >= MAX_WALK_ENTRIES * (MAX_WALK_DEPTH + 1) {
            return Err(DirectoryError::Budget);
        }
        let Some(entry) = iterator.next() else { break };
        *consumed += 1;
        if children.len() >= limit {
            return Err(DirectoryError::Oversized);
        }
        let entry = entry.map_err(|_| {
            DirectoryError::Unreadable("unreadable directory entry; directory omitted")
        })?;
        let kind = entry.file_type().map_err(|_| {
            DirectoryError::Unreadable("unreadable directory entry type; directory omitted")
        })?;
        children.push((entry.file_name(), kind));
    }
    children.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(children)
}

#[cfg(test)]
mod tests;
