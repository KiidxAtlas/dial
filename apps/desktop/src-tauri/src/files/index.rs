//! Workspace-local discovery snapshots. Never cache Git status, permissions or resolved paths.

use super::{git_files, nested_worktrees, resolve, score_path, walk_files};
use std::collections::BinaryHeap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct WorkspaceIndex {
    trees: Cache<PathBuf>,
    files: Cache<(String, String)>,
}

#[derive(Default)]
struct Cache<T> {
    generation: AtomicU64,
    snapshot: Mutex<Option<Snapshot<T>>>,
}

struct Snapshot<T> {
    root: PathBuf,
    generation: u64,
    built: Instant,
    entries: Arc<[T]>,
}

impl<T> Cache<T> {
    fn get(&self, root: &Path, ttl: Duration, build: impl FnOnce() -> Vec<T>) -> Arc<[T]> {
        // Coalesce concurrent cold requests. The watcher never waits for a scan, and an
        // invalidation during discovery makes even that in-flight result miss next time.
        let mut slot = self.snapshot.lock().unwrap_or_else(PoisonError::into_inner);
        let generation = self.generation.load(Ordering::Acquire);
        if let Some(hit) = slot.as_ref()
            && hit.root == root
            && hit.generation == generation
            && hit.built.elapsed() < ttl
        {
            return hit.entries.clone();
        }
        let entries: Arc<[T]> = Arc::from(build());
        *slot = Some(Snapshot {
            root: root.to_owned(),
            generation,
            built: Instant::now(),
            entries: entries.clone(),
        });
        entries
    }
}

impl WorkspaceIndex {
    pub(crate) fn invalidate(&self, topology: bool) {
        self.files.generation.fetch_add(1, Ordering::Release);
        if topology {
            self.trees.generation.fetch_add(1, Ordering::Release);
        }
    }

    // TTLs cover lost events, unavailable watchers and excludes outside the workspace.
    pub(super) fn worktrees(&self, root: &Path) -> Arc<[PathBuf]> {
        self.trees
            .get(root, Duration::from_secs(30), || nested_worktrees(root))
    }

    pub(crate) fn search(
        &self,
        root: &Path,
        query: &str,
        limit: usize,
    ) -> Result<Vec<String>, String> {
        let root = root
            .canonicalize()
            .map_err(|e| format!("The project folder is unavailable: {e}"))?;
        let candidates = self.files.get(&root, Duration::from_secs(10), || {
            git_files(&root)
                .unwrap_or_else(|| walk_files(&root))
                .into_iter()
                .map(|path| {
                    let lower = path.to_lowercase();
                    (path, lower)
                })
                .collect()
        });
        let cap = limit.clamp(1, 100);
        let query = query.trim().to_lowercase();
        let mut best = BinaryHeap::with_capacity(cap);
        for (path, lower) in candidates.iter() {
            let Some(score) = score_path(path, lower, &query) else {
                continue;
            };
            let candidate = (score, path);
            if best.len() == cap && best.peek().is_some_and(|worst| candidate >= *worst) {
                continue;
            }
            // Validate before admission, so missing files or escaping links never displace
            // a real result, even when a cached path has changed since the last query.
            if resolve(&root, path).is_ok_and(|real| real.is_file()) {
                if best.len() == cap {
                    best.pop();
                }
                best.push(candidate);
            }
        }
        Ok(best
            .into_sorted_vec()
            .into_iter()
            .map(|(_, path)| path.clone())
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn discovery_reuses_only_fresh_snapshots_and_handles_mid_scan_events() {
        let index = WorkspaceIndex::default();
        let root = Path::new("project");
        let ttl = Duration::from_secs(30);
        index.trees.get(root, ttl, || {
            index.invalidate(true);
            vec![]
        });
        let next = index.trees.get(root, ttl, || vec![root.join("child")]);
        assert_eq!(next.len(), 1);
        index.invalidate(false);
        assert!(Arc::ptr_eq(
            &next,
            &index.trees.get(root, ttl, || unreachable!())
        ));
        assert!(index.trees.get(root, Duration::ZERO, Vec::new).is_empty());
        let other = Path::new("other");
        assert_eq!(
            index
                .trees
                .get(other, ttl, || vec![other.join("child")])
                .len(),
            1
        );
    }

    #[test]
    fn cached_ranking_refills_from_valid_paths_and_observes_invalidation() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join(".git"), "gitdir: missing\n").unwrap();
        for path in ["c.rs", "a.rs", "b.rs", "longer.rs"] {
            fs::write(root.join(path), "").unwrap();
        }
        let index = WorkspaceIndex::default();
        assert_eq!(index.search(root, "RS", 2).unwrap(), ["a.rs", "b.rs"]);
        fs::remove_file(root.join("a.rs")).unwrap();
        assert_eq!(index.search(root, "rs", 2).unwrap(), ["b.rs", "c.rs"]);
        fs::rename(root.join("b.rs"), root.join("d.rs")).unwrap();
        index.invalidate(false);
        assert_eq!(index.search(root, "rs", 2).unwrap(), ["c.rs", "d.rs"]);
    }
}
