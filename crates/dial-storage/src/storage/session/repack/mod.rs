//! Explicit, opt-in atomic session journal repack / GC.
//!
//! Normal writes to a session JSONL file remain strictly append-only. [`Session::repack`] rewrites
//! a live owned session file atomically (under the existing exclusive writer lock, temp file,
//! fsync, rename, dir sync) to keep only:
//! - the session header line,
//! - the active branch's compaction/reset boundary (if present) and visible entries after it,
//! - the latest title and any `meta` / `label` records referencing kept entries, and
//! - all active-branch entries when no compaction boundary is active.
//!
//! Abandoned branches and superseded pre-compaction records are dropped, shrinking resume time and
//! disk footprint for long-lived sessions without altering normal append-only operation.

use super::*;
use serde::{Deserialize, Serialize};

/// Summary returned by [`Session::repack`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepackReport {
    pub entries_before: usize,
    pub entries_after: usize,
    pub dropped_entries: usize,
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub repacked: bool,
}

impl Session {
    /// Atomically rewrites this session's JSONL journal to keep only the active branch, the active
    /// compaction/reset boundary (if any), and metadata referencing kept entries.
    ///
    /// Normal writes stay append-only; this runs only when explicitly requested. Read-only
    /// snapshots and ephemeral (in-memory) sessions are refused.
    pub fn repack(&mut self) -> Result<RepackReport> {
        let path = self
            .path
            .clone()
            .context("ephemeral session has no journal file to repack")?;
        ensure!(
            self.file.is_some(),
            "read-only session snapshot cannot be repacked"
        );
        let mut writer = journal::lock_writer(&self.journal_writer)?;
        let owning_file = self.file.as_deref().context("session writer is missing")?;
        writer.check(owning_file, &path)?;

        let bytes_before = fs::metadata(&path)
            .with_context(|| format!("inspecting {}", path.display()))?
            .len();
        let entries_before = self.entries.len();

        let compaction_idx = self.active.compaction;
        let (_, visible) = self.view();
        let mut keep: Vec<bool> = vec![false; entries_before];
        let mut kept_ids: HashSet<&str> = HashSet::new();

        if let Some(cidx) = compaction_idx
            && cidx < entries_before
        {
            keep[cidx] = true;
            kept_ids.insert(self.entries[cidx].id.as_str());
        }
        // Keep visible active-branch entries (after compaction if present, else the full branch).
        for &idx in visible {
            if idx < entries_before {
                keep[idx] = true;
                kept_ids.insert(self.entries[idx].id.as_str());
            }
        }
        // Also keep any `dial_state` control entries on the active branch preceding the compaction
        // boundary if we kept a compaction boundary, so provider state/generation is never lost.
        if compaction_idx.is_some()
            && let Some(&idx) = self
                .branch()
                .iter()
                .rev()
                .find(|&&i| matches!(&self.entries[i].kind, Kind::Message(m) if role_of(m) == "dial_state"))
            && idx < entries_before
        {
            keep[idx] = true;
            kept_ids.insert(self.entries[idx].id.as_str());
        }
        // Keep the latest title entry and any meta/label records that still apply.
        let latest_title = self
            .entries
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, e)| matches!(&e.kind, Kind::Title(_)).then_some(i));
        if let Some(i) = latest_title {
            keep[i] = true;
            kept_ids.insert(self.entries[i].id.as_str());
        }
        for (i, entry) in self.entries.iter().enumerate() {
            match &entry.kind {
                Kind::Meta { .. } => {
                    keep[i] = true;
                    kept_ids.insert(entry.id.as_str());
                }
                Kind::Label { target, .. } if kept_ids.contains(target.as_str()) => {
                    keep[i] = true;
                    kept_ids.insert(entry.id.as_str());
                }
                _ => {}
            }
        }

        let entries_after = keep.iter().filter(|&&k| k).count();
        let dropped_entries = entries_before.saturating_sub(entries_after);
        if dropped_entries == 0 {
            return Ok(RepackReport {
                entries_before,
                entries_after,
                dropped_entries: 0,
                bytes_before,
                bytes_after: bytes_before,
                repacked: false,
            });
        }

        // Read the original header line verbatim so all header fields are preserved.
        let mut src_reader = BufReader::new(
            File::open(&path).with_context(|| format!("reading {}", path.display()))?,
        );
        let mut header_line = Vec::new();
        src_reader
            .read_until(b'\n', &mut header_line)
            .with_context(|| format!("reading {}", path.display()))?;
        drop(src_reader);
        if header_line.last() != Some(&b'\n') {
            header_line.push(b'\n');
        }

        // Build the new entries list, remapping parent links so the kept chain stays connected
        // in chronological order even when superseded ancestors were dropped.
        let mut new_entries = Vec::with_capacity(entries_after);
        let mut prev_id: Option<String> = None;
        for (i, entry) in self.entries.iter().enumerate() {
            if !keep[i] {
                continue;
            }
            let mut cloned = entry.clone();
            if let Some(parent) = &cloned.parent
                && !kept_ids.contains(parent.as_str())
            {
                cloned.parent = prev_id.clone();
            }
            prev_id = Some(cloned.id.clone());
            new_entries.push(cloned);
        }

        let dir = path.parent().context("session path has no parent")?;
        let name = path
            .file_name()
            .context("session path has no file name")?
            .to_string_lossy();
        let tmp = dir.join(format!(".{}.{name}.repack.tmp", random_hex(8)));
        let mut out = platform_fs::open_owner_only(
            OpenOptions::new().read(true).append(true).create_new(true),
            &tmp,
        )
        .with_context(|| format!("creating {}", tmp.display()))?;
        let bytes_after = (|| -> io::Result<u64> {
            platform_fs::try_lock_journal(&out, true).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("claiming repacked session writer: {error}"),
                )
            })?;
            let mut written = header_line.len() as u64;
            out.write_all(&header_line)?;
            for entry in &new_entries {
                let line = journal::entry_json(entry, false).to_string();
                out.write_all(line.as_bytes())?;
                out.write_all(b"\n")?;
                written += line.len() as u64 + 1;
            }
            crate::platform::fs::sync_file(&out)?;
            Ok(written)
        })();
        let bytes_after = match bytes_after {
            Ok(bytes) => bytes,
            Err(err) => {
                let _ = fs::remove_file(&tmp);
                return Err(err).with_context(|| format!("writing {}", tmp.display()));
            }
        };
        if let Err(error) = writer.check(owning_file, &path) {
            let _ = fs::remove_file(&tmp);
            return Err(error);
        }
        if let Err(err) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            return Err(err).with_context(|| format!("replacing {}", path.display()));
        }

        writer.pending_newline = false;
        drop(writer);
        self.file = Some(Arc::new(JournalLock::held(out)));
        self.by_id = new_entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.id.clone(), i))
            .collect();
        self.entries = new_entries;
        self.leaf = self.entries.last().map(|e| e.id.clone());
        self.rebuild_active();
        let _ = sync_dir(dir);

        Ok(RepackReport {
            entries_before,
            entries_after,
            dropped_entries,
            bytes_before,
            bytes_after,
            repacked: true,
        })
    }
}

#[cfg(test)]
mod tests;
