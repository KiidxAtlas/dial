//! Session construction and opening: create, open, ephemeral sessions, fork snapshots and recovery reads.

use super::*;

/// What an interactive resume got: the journal itself, or a sibling fork of it.
pub enum Resumed {
    /// The journal's writer lock was claimed; the caller resumes this session in place.
    Owned(Session),
    /// Another live writer holds the journal. `session` is a new file holding the active branch
    /// and its runtime streams, with `forked_from` set to `source_id`.
    Forked { source_id: String, session: Session },
}

impl Session {
    /// A new session file with its header written.
    pub fn create(layout: &Layout, meta: SessionMeta) -> Result<Session> {
        Self::create_imported(layout, meta, &ImportOrigin::default())
    }

    /// A new session whose header carries the source's `started` and `cwd` (foreign-session import).
    pub fn create_imported(
        layout: &Layout,
        meta: SessionMeta,
        origin: &ImportOrigin,
    ) -> Result<Session> {
        Self::create_file_at(layout, &meta.model, None, origin)
    }

    pub(super) fn create_file(
        layout: &Layout,
        model: &str,
        forked_from: Option<&str>,
    ) -> Result<Session> {
        Self::create_file_at(layout, model, forked_from, &ImportOrigin::default())
    }

    pub(super) fn create_file_at(
        layout: &Layout,
        model: &str,
        forked_from: Option<&str>,
        origin: &ImportOrigin,
    ) -> Result<Session> {
        Self::create_file_at_using(layout, model, forked_from, origin, relocate::sync_dir)
    }

    pub(super) fn create_file_at_using(
        layout: &Layout,
        model: &str,
        forked_from: Option<&str>,
        origin: &ImportOrigin,
        sync_dir: impl Fn(&Path) -> io::Result<()>,
    ) -> Result<Session> {
        Self::initialize(layout, model, forked_from, origin, sync_dir, None)
    }

    /// Reserve a stable identity without leaving a journal when a resume replaces it.
    pub fn deferred(model: String) -> Self {
        Self {
            model,
            deferred: true,
            ..Self::ephemeral()
        }
    }

    /// Admit work on a fallback chat only after its startup state is durable.
    pub fn persist_deferred(&mut self, layout: &Layout) -> Result<()> {
        if self.deferred {
            let mut durable = Self::initialize(
                layout,
                &self.model,
                None,
                &ImportOrigin::default(),
                relocate::sync_dir,
                Some(self),
            )?;
            self.path = durable.path.take();
            self.file = durable.file.take();
            self.deferred = false;
        }
        Ok(())
    }

    fn initialize(
        layout: &Layout,
        model: &str,
        forked_from: Option<&str>,
        origin: &ImportOrigin,
        sync_dir: impl Fn(&Path) -> io::Result<()>,
        pending: Option<&Session>,
    ) -> Result<Session> {
        let dir = layout.sessions_dir();
        // A previously created project/home may not yet have been flushed. Include the
        // parent that links DIAL_HOME, and walk through any additional missing ancestors.
        let durability_root = layout
            .user_dir
            .parent()
            .and_then(|dir| dir.ancestors().find(|ancestor| ancestor.is_dir()));
        crate::platform::atomic::private_dir(&dir)?;
        let ms = now_ms();
        let started = pending
            .map(|s| s.started.clone())
            .or_else(|| origin.started.clone())
            .unwrap_or_else(|| iso(ms));
        let id = pending.map_or_else(|| random_hex(8), |s| s.id.clone());
        let stamp = iso(ms).replace(['-', ':', '.'], "");
        let path = dir.join(format!("{stamp}_{id}.jsonl"));
        let mut header = json!({
            "type": "session", "id": id, "started": started,
            "cwd": origin.cwd.clone().unwrap_or_else(|| layout.project_root.clone()),
            "model": model, "version": env!("CARGO_PKG_VERSION"),
            "schema_version": migrate::CURRENT_SCHEMA_VERSION,
        });
        if let Some(parent) = forked_from {
            header["forked_from"] = json!(parent);
        }
        // Read access is required for the writer lock on Windows: an append-only handle lacks
        // FILE_WRITE_DATA, and LockFileEx refuses it with ERROR_ACCESS_DENIED (os error 5).
        let mut file = platform_fs::open_owner_only(
            OpenOptions::new().read(true).append(true).create_new(true),
            &path,
        )
        .with_context(|| format!("creating session {}", path.display()))?;
        let created = (|| -> Result<crate::runtime::stream_journal::Journal> {
            platform_fs::try_lock_journal(&file, true).context("claiming new session writer")?;
            file.write_all(format!("{header}\n").as_bytes())
                .context("writing session header")?;
            if let Some(session) = pending {
                for entry in &session.entries {
                    writeln!(file, "{}", entry_json(entry, false))?;
                }
            }
            platform_fs::sync_file_data(&file).context("syncing session header")?;
            let journal = crate::runtime::stream_journal::Journal::create_new(&path)?;
            let sync_directories = (|| -> io::Result<()> {
                for directory in dir.ancestors() {
                    sync_dir(directory)?;
                    if Some(directory) == durability_root {
                        break;
                    }
                }
                Ok(())
            })();
            if let Err(error) = sync_directories {
                drop(journal);
                let _ = crate::runtime::stream_journal::remove(&path);
                return Err(error).context("syncing the new session journal directory entries");
            }
            Ok(journal)
        })();
        let journal = match created {
            Ok(journal) => journal,
            Err(error) => {
                // No caller can acquire an owner or admit work on a failed creation.
                drop(file);
                let _ = fs::remove_file(&path);
                return Err(error);
            }
        };
        let runtime = pending.map(|s| s.runtime.clone()).unwrap_or_default();
        runtime.journal(journal);
        Ok(Session {
            runtime,
            id,
            model: model.to_string(),
            started,
            parent_id: forked_from.map(str::to_owned),
            path: Some(path),
            file: Some(Arc::new(file)),
            journal_writer: Arc::default(),
            entries: Vec::new(),
            by_id: HashMap::new(),
            leaf: None,
            active: ActiveView::default(),
            history_generation_floor: 0,
            additional_dirs: Vec::new(),
            recovery: Vec::new(),
            live_run: None,
            deferred: false,
            uncertain_run_sync: false,
            run_history_untrusted: false,
            io: SessionIoMetrics::default(),
        })
    }

    /// In-memory only: nothing is written or indexed.
    pub fn ephemeral() -> Session {
        Session {
            runtime: crate::runtime::Tree::default(),
            id: random_hex(8),
            model: String::new(),
            started: iso_now(),
            parent_id: None,
            path: None,
            file: None,
            journal_writer: Arc::default(),
            entries: Vec::new(),
            by_id: HashMap::new(),
            leaf: None,
            active: ActiveView::default(),
            history_generation_floor: 0,
            additional_dirs: Vec::new(),
            recovery: Vec::new(),
            live_run: None,
            deferred: false,
            uncertain_run_sync: false,
            run_history_untrusted: false,
            io: SessionIoMetrics::default(),
        }
    }

    /// Opens an existing session for exclusive appending. A competing writer is
    /// refused before loading or repairing history; read-only inspection is separate.
    pub fn open(path: &Path) -> Result<Session> {
        match Self::claim_open(path)? {
            Claimed::Owned(session) => Ok(*session),
            Claimed::Contended(error) => Err(busy_session_error(path, error)),
        }
    }

    /// Resume only the requested journal identity. Contention or a recorded move is refused
    /// without creating a sibling or mutating the stale source.
    pub fn open_exact(layout: &Layout, path: &Path) -> Result<Session> {
        Self::ensure_not_moved(layout, path)?;
        Self::open(path)
    }

    /// Claim a runnable session for the shared authority. Refuse untrusted run history or a
    /// changed identity on the locked journal before any writer-side repair or app initialization.
    pub fn open_exact_for_run(layout: &Layout, path: &Path, expected_id: &str) -> Result<Session> {
        Self::claim_exact(layout, path, expected_id, None)
    }

    /// Claim the exact saved journal for a title append, without waiting on another writer or
    /// initializing runtime state. The locked snapshot's identity and transfer ledger are checked
    /// before any append-side repair is permitted.
    pub fn open_exact_for_rename(
        layout: &Layout,
        path: &Path,
        expected_id: &str,
    ) -> Result<Session> {
        ensure!(
            path.parent() == Some(layout.sessions_dir().as_path()),
            "session journal is not in the project store"
        );
        Self::claim_exact_with(layout, path, expected_id, journal::ClaimMode::Rename, None)
    }

    /// Claim the reviewed inode for relocation only: refuse contention or replacement and do
    /// not run append-side repairs on the original. The destination adopts its own runtime.
    pub fn open_exact_for_relocation(
        layout: &Layout,
        path: &Path,
        expected_id: &str,
        identity: crate::platform::FileIdentity,
    ) -> Result<Session> {
        ensure!(
            path.parent() == Some(layout.sessions_dir().as_path()),
            "source journal is not in the project store"
        );
        Self::claim_exact(layout, path, expected_id, Some(identity))
    }

    fn claim_exact(
        layout: &Layout,
        path: &Path,
        expected_id: &str,
        identity: Option<crate::platform::FileIdentity>,
    ) -> Result<Session> {
        Self::ensure_not_moved(layout, path)?;
        let mode = if identity.is_some() {
            journal::ClaimMode::Relocate
        } else {
            journal::ClaimMode::Run
        };
        Self::claim_exact_with(layout, path, expected_id, mode, identity)
    }

    fn claim_exact_with(
        layout: &Layout,
        path: &Path,
        expected_id: &str,
        mode: journal::ClaimMode,
        identity: Option<crate::platform::FileIdentity>,
    ) -> Result<Session> {
        match Self::claim_open_with(path, mode, |snapshot, file| {
            ensure!(
                snapshot.id() == expected_id,
                "exact session identity changed during open"
            );
            if let Some(expected) = identity {
                ensure!(
                    platform_fs::identity(file)? == expected,
                    "source journal changed after move review"
                );
            }
            // Another writer may have moved this exact journal and left its source copy behind.
            // Check the ledger under the claim against the loaded identity, not a second open.
            ensure!(
                !transfers::moved_away_from(layout, path)?
                    .iter()
                    .any(|entry| entry.session_id == snapshot.id()),
                "session moved away from this project; resume it at its destination"
            );
            if !matches!(mode, journal::ClaimMode::Rename) {
                snapshot.check_run_history()?;
            }
            Ok(())
        })? {
            Claimed::Owned(session) => Ok(*session),
            Claimed::Contended(error) => Err(busy_session_error(path, error)),
        }
    }

    fn ensure_not_moved(layout: &Layout, path: &Path) -> Result<()> {
        ensure!(
            Self::moved_snapshot(layout, path)?.is_none(),
            "session moved away from this project; resume it at its destination"
        );
        Ok(())
    }

    fn moved_snapshot(layout: &Layout, path: &Path) -> Result<Option<Session>> {
        let moved = transfers::moved_away_from(layout, path)?;
        if !moved.is_empty() {
            let snapshot = Self::read(path)?;
            if moved
                .iter()
                .any(|transfer| transfer.session_id == snapshot.id)
            {
                return Ok(Some(snapshot));
            }
        }
        Ok(None)
    }

    /// Legacy open-with-copy policy. A free journal opens for appending exactly as `open` does. When
    /// another live writer holds the journal lock the caller gets a sibling fork of the active
    /// branch: a new file whose header names this session as `forked_from`, carrying the branch's
    /// runtime streams. The owner's files are never repaired, rewritten, or truncated, and any
    /// integrity finding (malformed or oversized line, missing parent) is an error, never a fork.
    pub fn open_or_fork(layout: &Layout, path: &Path) -> Result<Resumed> {
        // A journal whose recorded move left this path is stale: its history lives at the
        // destination, so resuming it in place would fork the destination's writer. Fork instead.
        if let Some(snapshot) = Self::moved_snapshot(layout, path)? {
            return Self::fork_snapshot(layout, path, snapshot, "moved away", "");
        }
        match Self::claim_open(path)? {
            Claimed::Owned(session) => Ok(Resumed::Owned(*session)),
            Claimed::Contended(error) => {
                let snapshot = Self::read(path)?;
                Self::fork_snapshot(
                    layout,
                    path,
                    snapshot,
                    "open in another Dial process",
                    &format!(": {error}"),
                )
            }
        }
    }

    /// Forks an unowned snapshot after refusing any integrity finding other than a torn tail.
    fn fork_snapshot(
        layout: &Layout,
        path: &Path,
        snapshot: Session,
        state: &str,
        detail: &str,
    ) -> Result<Resumed> {
        if let Some(issue) = snapshot
            .recovery
            .iter()
            .find(|d| d.kind != JournalIssueKind::TornTail)
        {
            bail!(
                "session {} is {state} and has an integrity issue at line {} ({}); refusing to fork it{detail}",
                path.display(),
                issue.line,
                issue.detail
            );
        }
        let source_id = snapshot.id.clone();
        let session = snapshot
            .fork(layout)
            .with_context(|| format!("forking session {}", path.display()))?;
        Ok(Resumed::Forked { source_id, session })
    }

    /// Inspect a persisted journal without claiming writer ownership or repairing it.
    /// Mutating methods refuse this snapshot; `fork` may create a separately owned journal.
    pub fn read(path: &Path) -> Result<Session> {
        Self::load(path)
    }

    /// Load-time findings about this journal, drained once. Reading never repairs or rewrites the file.
    pub fn take_recovery_diagnostics(&mut self) -> Vec<JournalDiagnostic> {
        std::mem::take(&mut self.recovery)
    }
}
