//! Moving a session between project layouts, together with its side-thread companions and removal.

use super::*;

/// Companion files a session move created at its destination. Discarding a moved copy removes only
/// these: a companion that already existed there belongs to someone else and is never touched.
#[derive(Clone, Copy, Default)]
pub(in crate::storage::session) struct CreatedCompanions {
    pub(in crate::storage::session) streams: bool,
    pub(in crate::storage::session) side: bool,
}

/// Removes the companions a move created at `dst`. Best effort.
fn discard_companions(dst: &Path, created: CreatedCompanions) {
    if created.streams {
        let _ = crate::runtime::stream_journal::remove(dst);
    }
    if created.side {
        let _ = fs::remove_file(side_thread::path_for(dst));
    }
}

/// Removes a partially moved session. The move created the main file, so it always goes; companions
/// go only when the move created them. Source files are never touched. Best effort; the caller
/// already has the error to report.
pub(in crate::storage::session) fn discard_moved_copy(dst: &Path, created: CreatedCompanions) {
    discard_companions(dst, created);
    let _ = fs::remove_file(dst);
}

/// Refuses a destination whose side-thread path is taken, even by a dangling symlink. A file there
/// is never adopted or overwritten.
pub fn ensure_side_thread_free(dst: &Path) -> Result<()> {
    let side = side_thread::path_for(dst);
    match fs::symlink_metadata(&side) {
        Ok(_) => bail!("side thread destination exists: {}", side.display()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("checking {}", side.display())),
    }
}

/// Copies the source's side-thread file verbatim, pending work included, to the destination's side
/// path. Returns whether this call created the file; a failed copy removes only its own output.
fn copy_side_thread(src: &Path, dst: &Path) -> Result<bool> {
    let from = side_thread::path_for(src);
    let to = side_thread::path_for(dst);
    let mut input =
        match platform_fs::open_nofollow_nonblocking(OpenOptions::new().read(true), &from) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error).with_context(|| format!("reading {}", from.display())),
        };
    ensure!(
        input.metadata()?.is_file(),
        "side thread {} is not a regular file",
        from.display()
    );
    let mut out =
        platform_fs::open_owner_only(OpenOptions::new().write(true).create_new(true), &to)
            .with_context(|| format!("creating {}", to.display()))?;
    let written = (|| -> io::Result<()> {
        io::copy(&mut input, &mut out)?;
        crate::platform::fs::sync_file(&out)?;
        #[cfg(unix)]
        if let Some(dir) = to.parent() {
            crate::platform::fs::sync_file(&fs::File::open(dir)?)?;
        }
        Ok(())
    })();
    drop(out);
    if let Err(error) = written {
        let _ = fs::remove_file(&to);
        return Err(error).with_context(|| format!("copying side thread to {}", to.display()));
    }
    Ok(true)
}

/// Removes a session's side-thread file, if one exists.
fn remove_side_thread(session: &Path) -> io::Result<()> {
    match fs::remove_file(side_thread::path_for(session)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
/// Makes a directory entry change durable. Unix only: Windows has no unprivileged directory flush.
pub(in crate::storage::session) fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        crate::platform::fs::sync_file(&fs::File::open(dir)?)
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// Moves a session's side-thread file to its archived or restored path, never replacing an existing
/// destination. A missing source is not an error; a non-regular source is refused untouched.
pub fn relocate_side_thread(source: &Path, destination: &Path) -> io::Result<()> {
    let from = side_thread::path_for(source);
    match fs::symlink_metadata(&from) {
        Ok(meta) if !meta.is_file() => {
            return Err(io::Error::other(format!(
                "side thread {} is not a regular file",
                from.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let to = side_thread::path_for(destination);
    match crate::runtime::stream_journal::publish_no_replace(&from, &to) {
        // A source that vanished between the check and the publish has nothing left to move.
        Err(error) if error.kind() == io::ErrorKind::NotFound && !from.exists() => Ok(()),
        result => result,
    }
}

impl Session {
    /// Deletes this session's journal, stream supplement and side-thread file, and releases its
    /// writer lock. Ephemeral and read-only snapshots are refused. Callers that also drop the pin
    /// use `delete_with_pin`, which keeps the pin in step with the file.
    pub fn remove_file(self) -> Result<()> {
        self.remove_outcome().map_err(anyhow::Error::new)
    }

    /// Deletes the journal and companions, then drops `session_id`'s pin. The pin is kept whenever
    /// the main journal survives. Once the main journal is gone the pin is removed even if a
    /// companion cleanup fails, and every failure reports `journal_removed` so callers never claim
    /// the session was kept.
    pub fn delete_with_pin(self, user_dir: &Path, session_id: &str) -> Result<(), RemovalError> {
        let removal = self.remove_outcome();
        if removal.as_ref().is_err_and(|error| !error.journal_removed) {
            return removal;
        }
        let unpinned = session_pins::unpin(user_dir, session_id);
        match (removal, unpinned) {
            (Ok(()), Ok(())) => Ok(()),
            (Ok(()), Err(pin)) => Err(RemovalError::after_journal(pin.context(format!(
                "session {session_id} was deleted but its pin could not be removed"
            )))),
            (Err(removal), Ok(())) => Err(removal),
            (Err(removal), Err(pin)) => {
                Err(RemovalError::after_journal(removal.source.context(
                    format!("its pin could not be removed either: {pin:#}"),
                )))
            }
        }
    }

    /// The removal itself. Its checks run before anything is deleted, so their failures keep the
    /// journal (`journal_removed` false). The main file goes first; if it cannot be removed, the
    /// session and its companions all survive. Both companions are attempted even when the first
    /// fails, and the first error is reported. Companions left behind that way have no journal to
    /// find them by; `remove_leftover_companions` finishes the cleanup on a retry.
    fn remove_outcome(mut self) -> Result<(), RemovalError> {
        let writer =
            journal::lock_writer(&self.journal_writer).map_err(RemovalError::before_journal)?;
        let path = self
            .checked_removal_path()
            .map_err(RemovalError::before_journal)?;
        fs::remove_file(&path)
            .with_context(|| format!("deleting {}", path.display()))
            .map_err(RemovalError::before_journal)?;
        // Release the owning handle before allowing a waiting title request to check its lease.
        drop(self.file.take());
        drop(writer);
        drop(self);
        let stream = crate::runtime::stream_journal::remove(&path).with_context(|| {
            format!(
                "session {} was deleted but its stream journal could not be removed",
                path.display()
            )
        });
        let side = remove_side_thread(&path).with_context(|| {
            format!(
                "session {} was deleted but its side thread file could not be removed",
                path.display()
            )
        });
        match (stream, side) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(error), _) | (Ok(()), Err(error)) => Err(RemovalError::after_journal(error)),
        }
    }

    /// The journal path, once this session is confirmed to hold the live writer of that file.
    pub(in crate::storage::session) fn checked_removal_path(&self) -> Result<PathBuf> {
        let path = self
            .path
            .clone()
            .context("ephemeral session has no file to delete")?;
        ensure!(
            self.file.is_some(),
            "session {} is a read-only snapshot",
            path.display()
        );
        ensure!(
            platform_fs::identity(self.file.as_ref().context("session writer unavailable")?)?
                == platform_fs::path_identity(&path)?,
            "session path changed before deletion"
        );
        Ok(path)
    }

    /// Finishes a deletion that removed the journal of session `id` but could not remove its stream
    /// journal or side-thread file. Companions named for exactly `id` with no journal beside them
    /// are removed; the result says whether any existed. Companions of an existing journal are
    /// never touched. A companion that still cannot be removed is an error, so a retried delete
    /// reports that failure again instead of an absent session.
    pub fn remove_leftover_companions(layout: &Layout, id: &str) -> Result<bool> {
        let dir = layout.sessions_dir();
        let read = match fs::read_dir(&dir) {
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error).with_context(|| format!("reading {}", dir.display())),
        };
        let mut names = Vec::new();
        for entry in read {
            let entry = entry.with_context(|| format!("reading {}", dir.display()))?;
            names.extend(entry.file_name().into_string().ok());
        }
        let mut orphaned: Vec<String> = Vec::new();
        for name in &names {
            let Some(stem) = name
                .strip_suffix(".streams")
                .or_else(|| name.strip_suffix(".side.json"))
            else {
                continue;
            };
            let journal = format!("{stem}.jsonl");
            if file_id(&journal) == Some(id)
                && !names.contains(&journal)
                && !orphaned.contains(&journal)
            {
                orphaned.push(journal);
            }
        }
        for journal in &orphaned {
            // A move into this project creates the companions under their final names while its
            // journal is still hidden and locked; those files belong to the running move.
            let hidden = format!(".{journal}.tmp");
            ensure!(
                !names.iter().any(|name| name.starts_with('.')
                    && name.ends_with(&hidden)
                    && Self::open_elsewhere(&dir.join(name))),
                "session {id} is being moved into this project; its files were kept"
            );
            let journal = dir.join(journal);
            let stream = crate::runtime::stream_journal::remove(&journal).with_context(|| {
                format!("removing the leftover stream journal of deleted session {id}")
            });
            let side = remove_side_thread(&journal).with_context(|| {
                format!("removing the leftover side thread file of deleted session {id}")
            });
            stream.and(side)?;
        }
        Ok(!orphaned.is_empty())
    }

    /// Copies this journal, stream supplement, side-thread file and referenced project-local artifacts
    /// into `target`, with the header cwd rewritten, then opens the copy as its writer. The caller
    /// swaps the copy in and calls `remove_file` on the old session. A side-thread file already at the
    /// destination is refused before anything is written. The journal copy is written under a hidden
    /// temporary name with its writer lock held, takes its session name only once it is complete,
    /// and keeps that lock into the returned session, so no other process can list or claim it half
    /// written. Pre-publication failures remove the copies this call created and leave the source
    /// untouched. Uncertain ledger publication retains both journals and reports their state.
    /// Reusable immutable artifact imports may remain in the target.
    pub fn relocate_to(&self, target: &Layout) -> Result<Session> {
        self.relocate_with(target, Session::adopt_claimed)
    }

    /// `relocate_to` with the reopen step injected so tests can fail it after the copy succeeds.
    /// The step receives the published path and the handle holding its writer lock.
    pub(in crate::storage::session) fn relocate_with(
        &self,
        target: &Layout,
        reopen: impl FnOnce(&Path, File) -> Result<Session>,
    ) -> Result<Session> {
        self.relocate_with_record(target, reopen, transfers::record)
    }

    /// Injection at the final publication boundary distinguishes refusal from uncertain durability.
    pub(in crate::storage::session) fn relocate_with_record(
        &self,
        target: &Layout,
        reopen: impl FnOnce(&Path, File) -> Result<Session>,
        record: impl FnOnce(&Layout, &str, &Path, &Path) -> Result<()>,
    ) -> Result<Session> {
        // A live title must be ordered before the byte-for-byte copy or refused after transfer.
        let mut journal_writer = journal::lock_writer(&self.journal_writer)?;
        let src = self
            .path
            .as_ref()
            .context("ephemeral session cannot be moved")?;
        let writer = self
            .file
            .as_ref()
            .context("read-only session snapshot cannot be moved")?;
        let input = platform_fs::open_nofollow_nonblocking(OpenOptions::new().read(true), src)
            .with_context(|| format!("reading {}", src.display()))?;
        ensure!(
            input.metadata()?.is_file()
                && platform_fs::identity(writer)? == platform_fs::identity(&input)?,
            "source session path changed before relocation"
        );
        let mut src_reader = BufReader::new(input);
        let mut first = Vec::new();
        src_reader
            .read_until(b'\n', &mut first)
            .with_context(|| format!("reading {}", src.display()))?;
        ensure!(first.last() == Some(&b'\n'), "session has no header line");
        first.pop();
        let mut header: Value = serde_json::from_slice(&first).context("parsing session header")?;
        header
            .as_object_mut()
            .context("session header is not an object")?
            .insert("cwd".to_owned(), json!(target.project_root));
        let dir = target.sessions_dir();
        crate::platform::atomic::private_dir(&dir)?;
        let name = src.file_name().context("session path has no file name")?;
        let dst = dir.join(name);
        ensure_side_thread_free(&dst)?;
        match fs::symlink_metadata(&dst) {
            Ok(_) => bail!("session destination exists: {}", dst.display()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).with_context(|| format!("checking {}", dst.display())),
        }
        // No listing or id lookup matches the hidden name, and the writer lock is held from the
        // file's creation until the reopened session owns it.
        let tmp = dir.join(format!(".{}.{}.tmp", random_hex(8), name.to_string_lossy()));
        // Read access as in `create_file_at`: Windows cannot lock an append-only handle.
        let mut out = platform_fs::open_owner_only(
            OpenOptions::new().read(true).append(true).create_new(true),
            &tmp,
        )
        .with_context(|| format!("creating {}", tmp.display()))?;
        // Until publication the move owns only the hidden journal and the companions it created.
        let abandon = |out: File, created: CreatedCompanions| {
            drop(out);
            discard_companions(&dst, created);
            let _ = fs::remove_file(&tmp);
        };
        // Only the header is parsed; the remaining bytes are copied verbatim so a torn or
        // non-UTF-8 tail never blocks the move.
        let written = (|| -> io::Result<()> {
            platform_fs::try_lock_journal(&out, true).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("claiming moved session writer: {error}"),
                )
            })?;
            out.write_all(header.to_string().as_bytes())?;
            out.write_all(b"\n")?;
            io::copy(&mut src_reader, &mut out)?;
            crate::platform::fs::sync_file(&out)
        })();
        if let Err(err) = written {
            abandon(out, CreatedCompanions::default());
            return Err(err).context("writing moved session");
        }
        let mut created = CreatedCompanions::default();
        if let Err(error) = crate::runtime::stream_journal::copy(src, &dst) {
            abandon(out, created);
            return Err(error);
        }
        created.streams = true;
        match copy_side_thread(src, &dst) {
            Ok(side) => created.side = side,
            Err(error) => {
                abandon(out, created);
                return Err(error);
            }
        }
        let transfer = (|| -> Result<()> {
            let source_root = artifact_root(src)?;
            let mut references = HashSet::new();
            let mut reader = BufReader::new(File::open(&tmp)?);
            let mut line = Vec::new();
            // Use the normal journal reader's admission bounds. Malformed/torn/oversized rows
            // are not live dependencies; all admitted rows count, not just the active branch.
            while let Some(raw) = read_bounded_line(&mut reader, &mut line)? {
                if raw.terminated
                    && !raw.oversized
                    && let Ok(value) = serde_json::from_slice::<Value>(&line)
                {
                    crate::storage::artifact::transfer::collect_references(
                        &value,
                        &source_root,
                        &mut references,
                    );
                }
            }
            // Replay joins split append deltas and keeps nodes from inactive branches too.
            for node in crate::runtime::stream_journal::recover(&dst)? {
                crate::storage::artifact::transfer::collect_references(
                    &serde_json::to_value(node)?,
                    &source_root,
                    &mut references,
                );
            }
            if !references.is_empty() {
                let source = crate::storage::artifact::ArtifactStore::new(&source_root)?;
                source.expand_evidence_references(&mut references)?;
                let destination =
                    crate::storage::artifact::ArtifactStore::new(&artifact_root(&dst)?)?;
                for uri in references {
                    source
                        .transfer_to(&destination, &uri)
                        .with_context(|| format!("transferring moved session artifact {uri}"))?;
                }
            }
            Ok(())
        })();
        if let Err(error) = transfer {
            abandon(out, created);
            return Err(error);
        }
        // A hard link keeps the inode, so the lock `out` holds follows the journal to its name.
        if let Err(error) = crate::runtime::stream_journal::publish_no_replace(&tmp, &dst) {
            abandon(out, created);
            return Err(error).with_context(|| format!("creating {}", dst.display()));
        }
        // The caller deletes the old session next, so the new directory entry must be durable.
        // The clone keeps the writer lock until a copy whose reopen failed has been removed.
        let lock = match sync_dir(&dir).and_then(|()| out.try_clone()) {
            Ok(lock) => lock,
            Err(err) => {
                discard_moved_copy(&dst, created);
                return Err(err).context("writing moved session");
            }
        };
        let moved =
            reopen(dst.as_path(), out).inspect_err(|_| discard_moved_copy(&dst, created))?;
        drop(lock);
        if let Err(error) = record(target, self.id(), src, &dst) {
            // Private-state publication may fail after rename. Only a failure known to precede
            // publication permits destination cleanup; unreadable or corrupt state proves nothing.
            if transfers::definitely_unpublished(&error) {
                return Err(match moved.remove_file() {
                    Ok(()) => error.context("recording moved session failed; source retained and destination removed"),
                    Err(cleanup) => error.context(format!("recording moved session failed; source retained, but destination cleanup failed: {cleanup:#}")),
                });
            }
            journal_writer.title_source_moved = true;
            return Err(error.context(format!(
                "transfer ledger publication uncertain; source and destination {} retained; no rollback claimed",
                dst.display()
            )));
        }
        journal_writer.title_source_moved = true;
        Ok(moved)
    }

    /// Reverts a relocation before workspace publication, retaining the source writer.
    ///
    /// The ledger is settled before deleting the copied journals. If ledger rollback cannot be
    /// acknowledged, the destination is retained and the error must not be presented as rollback.
    pub fn rollback_relocation(self, target: &Layout, source: &Session) -> Result<()> {
        ensure!(
            self.id() == source.id(),
            "relocation source has a different session id"
        );
        let from = source.path().context("relocation source has no journal")?;
        let to = self
            .path()
            .context("relocation destination has no journal")?;
        ensure!(
            from != to,
            "relocation source and destination are the same journal"
        );
        ensure!(
            source.file.is_some(),
            "relocation rollback requires the source writer"
        );
        ensure!(
            to.parent() == Some(target.sessions_dir().as_path()),
            "relocation target does not own the copied journal"
        );
        let mut source_writer = journal::lock_writer(&source.journal_writer)?;
        transfers::rollback(target, self.id(), from, to)
            .context("transfer ledger rollback uncertain; copied journals retained")?;
        source_writer.title_source_moved = false;
        self.remove_file()
            .context("transfer ledger rolled back, but copied journal cleanup failed")
    }
}

/// A failed session removal. `journal_removed` is true once the main journal is gone: the session
/// can no longer be resumed, so its pin must not survive and the failure must not be reported as
/// the file being kept.
#[derive(Debug)]
pub struct RemovalError {
    pub journal_removed: bool,
    source: anyhow::Error,
}

impl RemovalError {
    fn before_journal(source: anyhow::Error) -> Self {
        Self {
            journal_removed: false,
            source,
        }
    }

    fn after_journal(source: anyhow::Error) -> Self {
        Self {
            journal_removed: true,
            source,
        }
    }
}

impl std::fmt::Display for RemovalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.source)
    }
}

impl std::error::Error for RemovalError {}
