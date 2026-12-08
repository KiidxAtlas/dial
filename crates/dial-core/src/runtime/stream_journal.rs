//! Append-only streaming supplement to the session journal. Final snapshots stay in the main
//! branch journal; incremental frames preserve observations between those boundaries.
use super::Node;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak},
};

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Frame {
    Snapshot {
        #[serde(default)]
        schema_version: u32,
        node: Box<Node>,
    },
    Append {
        #[serde(default)]
        schema_version: u32,
        id: String,
        revision: u64,
        text: String,
        /// Absent in legacy/unbounded appends. Keep this many trailing bytes of the old
        /// worker text before appending; the incoming text is already capped at a UTF-8 boundary.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retain_bytes: Option<usize>,
    },
}
#[derive(Debug)]
struct Writer {
    file: File,
    path: PathBuf,
    error: Option<String>,
    /// Start of the failed append; only I/O write failures may be retried explicitly.
    retry_from: Option<u64>,
    /// Stream size below which reclamation is not retried after a deferred attempt.
    reclaim_after: u64,
}
static WRITERS: LazyLock<Mutex<BTreeMap<PathBuf, Weak<Mutex<Writer>>>>> =
    LazyLock::new(Default::default);
const RECLAIM_AT: u64 = 4 * 1024 * 1024;
/// Largest row replay reads. Publication refuses larger frames so every stored frame stays replayable.
const MAX_FRAME: usize = 32 * 1024 * 1024;
#[derive(Clone, Debug)]
pub struct Journal(Arc<Mutex<Writer>>);
pub fn path(session: &Path) -> std::path::PathBuf {
    session.with_extension("streams")
}
pub fn remove(session: &Path) -> std::io::Result<()> {
    let target = path(session);
    let canonical = target
        .parent()
        .and_then(|parent| parent.canonicalize().ok())
        .and_then(|parent| target.file_name().map(|name| parent.join(name)));
    if let Some(canonical) = canonical {
        let mut writers = WRITERS.lock().unwrap_or_else(|poison| poison.into_inner());
        if let Some(writer) = writers
            .remove(&canonical)
            .and_then(|writer| writer.upgrade())
        {
            let mut writer = writer.lock().unwrap_or_else(|poison| poison.into_inner());
            writer.retry_from = None;
            writer.error =
                Some("stream journal removed by its owner; stale publication refused".into());
        }
    }
    match std::fs::remove_file(path(session)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
/// Copies recovered frames into an exclusively created, durable journal. Even an empty source
/// reserves the destination, so reopening the session cannot adopt an unrelated stream journal.
/// Failure removes only a destination this call created.
pub fn copy(source: &Path, destination: &Path) -> anyhow::Result<()> {
    copy_with_snapshot(source, destination, Journal::snapshot)
}

// Keep snapshot refusal injectable without constructing a replay-limit-sized test fixture.
fn copy_with_snapshot(
    source: &Path,
    destination: &Path,
    mut snapshot: impl FnMut(&Journal, &Node) -> bool,
) -> anyhow::Result<()> {
    let (nodes, complete) = scan(source)?;
    anyhow::ensure!(
        complete,
        "stream journal {} has a damaged row (oversized or malformed); source preserved, not copied",
        path(source).display()
    );
    let journal = Journal::create_new(destination).map_err(|error| {
        anyhow::anyhow!(
            "creating stream journal {}: {error}",
            path(destination).display()
        )
    })?;
    let copied = (|| -> anyhow::Result<()> {
        for node in &nodes {
            anyhow::ensure!(
                snapshot(&journal, node),
                "stream journal {} node {} exceeds the replay row limit; source preserved, not copied",
                path(source).display(),
                node.id
            );
        }
        journal.check().map_err(anyhow::Error::msg)?;
        journal.sync()?;
        Ok(())
    })();
    drop(journal);
    if let Err(error) = copied {
        // Settle the writer before cleanup, including a refused snapshot's early error.
        // This call created the file, so it is the only owner entitled to remove it.
        return match remove(destination) {
            Ok(()) => Err(error),
            Err(cleanup) => Err(error.context(format!(
                "removing failed stream journal copy {} failed: {cleanup}; destination may remain",
                path(destination).display()
            ))),
        };
    }
    Ok(())
}
pub fn relocate(source: &Path, destination: &Path) -> std::io::Result<()> {
    let source = path(source);
    let destination = path(destination);
    if destination.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "stream archive destination exists",
        ));
    }
    let source = source
        .parent()
        .ok_or_else(|| std::io::Error::other("stream source has no parent"))?
        .canonicalize()?
        .join(source.file_name().unwrap());
    let destination = destination
        .parent()
        .ok_or_else(|| std::io::Error::other("stream destination has no parent"))?
        .canonicalize()?
        .join(destination.file_name().unwrap());
    let mut writers = WRITERS.lock().unwrap_or_else(|poison| poison.into_inner());
    let live = writers.get(&source).and_then(Weak::upgrade);
    let mut writer = live
        .as_ref()
        .map(|writer| writer.lock().unwrap_or_else(|poison| poison.into_inner()));
    match publish_no_replace(&source, &destination) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
        Ok(()) => {}
    }
    if let Some(writer) = writer.as_mut() {
        writer.path = destination.clone();
    }
    writers.remove(&source);
    if let Some(live) = live.as_ref() {
        writers.insert(destination, Arc::downgrade(live));
    }
    Ok(())
}
/// Moves `source` to `destination` without ever replacing an existing destination: `rename`
/// silently overwrites on Unix, so a file created after the caller's check would be lost. A hard
/// link fails atomically when the name exists and keeps the inode an open writer appends to.
/// Filesystems without hard links fall back to a checked rename.
pub fn publish_no_replace(source: &Path, destination: &Path) -> std::io::Result<()> {
    let exists = || std::io::Error::new(std::io::ErrorKind::AlreadyExists, "destination exists");
    match std::fs::hard_link(source, destination) {
        Ok(()) => std::fs::remove_file(source).inspect_err(|_| {
            // Leave the journal under its original name only.
            let _ = std::fs::remove_file(destination);
        }),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(exists()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(error),
        Err(_) if destination.exists() => Err(exists()),
        Err(_) => std::fs::rename(source, destination),
    }
}
/// Replay accepts only newline-terminated frames. Never promote an interrupted final frame by
/// adding its missing newline: even syntactically valid JSON was not part of the recovered log.
fn discard_torn_tail(file: &mut File) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let length = file.metadata()?.len();
    let mut end = length;
    let mut chunk = [0u8; 8192];
    let cut = loop {
        if end == 0 {
            break 0;
        }
        let n = end.min(chunk.len() as u64) as usize;
        end -= n as u64;
        file.seek(SeekFrom::Start(end))?;
        file.read_exact(&mut chunk[..n])?;
        if let Some(newline) = chunk[..n].iter().rposition(|&byte| byte == b'\n') {
            break end + newline as u64 + 1;
        }
    };
    if cut != length {
        file.set_len(cut)?;
        crate::platform::fs::sync_file(file)?;
    }
    Ok(())
}

impl Journal {
    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_writes_for_test(&self, read_only: File) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).file = read_only;
    }
    pub fn open(session: &Path) -> std::io::Result<Self> {
        Self::open_with(session, false)
    }
    /// Creates the journal of a new session. An existing file is refused rather than adopted.
    pub fn create_new(session: &Path) -> std::io::Result<Self> {
        Self::open_with(session, true)
    }
    fn open_with(session: &Path, exclusive: bool) -> std::io::Result<Self> {
        let path = path(session);
        let path = path
            .parent()
            .ok_or_else(|| std::io::Error::other("stream path has no parent"))?
            .canonicalize()?
            .join(
                path.file_name()
                    .ok_or_else(|| std::io::Error::other("stream path has no filename"))?,
            );
        let mut writers = WRITERS.lock().unwrap_or_else(|poison| poison.into_inner());
        writers.retain(|_, writer| writer.strong_count() > 0);
        if !exclusive && let Some(existing) = writers.get(&path).and_then(Weak::upgrade) {
            let writer = existing.lock().unwrap_or_else(|poison| poison.into_inner());
            if crate::platform::fs::identity(&writer.file)?
                != crate::platform::fs::path_identity(&path)?
            {
                return Err(std::io::Error::other(
                    "stream journal was replaced outside its writer",
                ));
            }
            drop(writer);
            return Ok(Self(existing));
        }
        let mut options = std::fs::OpenOptions::new();
        options.append(true).read(true);
        if exclusive {
            options.create_new(true);
        } else {
            options.create(true);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = crate::platform::fs::open_owner_only(&options, &path)?;
        if !file.metadata()?.is_file()
            || !crate::platform::fs::owned_by_current_user(&file)?
            || crate::platform::fs::link_count(&file)? != 1
        {
            return Err(std::io::Error::other(
                "stream journal requires an owner-owned regular file without hard links",
            ));
        }
        // Validate versions before repairing a killed write, preserving incompatible journals.
        if file.metadata()?.len() > 0 {
            recover(session).map_err(|error| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string())
            })?;
            discard_torn_tail(&mut file)?;
        }
        let writer = Arc::new(Mutex::new(Writer {
            file,
            path: path.clone(),
            error: None,
            retry_from: None,
            reclaim_after: 0,
        }));
        writers.insert(path, Arc::downgrade(&writer));
        Ok(Self(writer))
    }
    /// `false` when this one frame was refused without writing anything: it would exceed the
    /// replay row limit. An oversized frame is a property of that update, not of the journal, so
    /// it never latches the writer; the caller keeps its previous published state. I/O and
    /// serialization failures still latch (see [`Self::check`]).
    fn append(&self, frame: Frame) -> bool {
        let mut writer = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if writer.error.is_some() {
            return true;
        }
        let mut bytes = match serde_json::to_vec(&frame) {
            Ok(bytes) => bytes,
            Err(error) => {
                writer.error = Some(format!("stream journal failed: {error}"));
                return true;
            }
        };
        bytes.push(b'\n');
        // Replay reads at most MAX_FRAME bytes per row, so a larger frame could never be recovered.
        if bytes.len() > MAX_FRAME {
            return false;
        }
        let result = writer.file.metadata().and_then(|metadata| {
            let offset = metadata.len();
            writer.file.write_all(&bytes).inspect_err(|_| {
                writer.retry_from = Some(offset);
            })
        });
        if let Err(error) = result {
            writer.error = Some(format!("stream journal failed: {error}"));
        }
        true
    }
    /// `false` when the snapshot was refused as oversized; see [`Self::append`].
    pub fn snapshot(&self, node: &Node) -> bool {
        self.append(Frame::Snapshot {
            schema_version: 1,
            node: Box::new(node.clone()),
        })
    }
    pub fn text(&self, id: &str, revision: u64, text: &str) -> bool {
        self.text_tail(id, revision, text, None)
    }
    pub(super) fn text_tail(
        &self,
        id: &str,
        revision: u64,
        text: &str,
        retain_bytes: Option<usize>,
    ) -> bool {
        self.append(Frame::Append {
            // Tail retention changes replay semantics: v1 readers must refuse it rather
            // than silently treating the bounded delta as an ordinary append.
            schema_version: if retain_bytes.is_some() { 2 } else { 1 },
            id: id.into(),
            revision,
            text: text.into(),
            retain_bytes,
        })
    }
    pub fn check(&self) -> Result<(), String> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .error
            .clone()
            .map_or(Ok(()), Err)
    }
    /// Retry a failed append at a new turn boundary, never during the failing operation.
    /// Discard its possibly torn row before enabling publication again. Other failures remain
    /// terminal, and a removed or replaced journal is never recreated or adopted.
    pub fn retry_failed_write(&self) -> anyhow::Result<()> {
        use anyhow::Context;
        let mut writer = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        let Some(error) = writer.error.clone() else {
            return Ok(());
        };
        let offset = writer.retry_from.context(error.clone())?;
        let result = (|| -> anyhow::Result<File> {
            let mut file = crate::platform::fs::open_owner_only(
                std::fs::OpenOptions::new().append(true).read(true),
                &writer.path,
            )?;
            anyhow::ensure!(
                file.metadata()?.is_file()
                    && crate::platform::fs::owned_by_current_user(&file)?
                    && crate::platform::fs::link_count(&file)? == 1
                    && crate::platform::fs::identity(&file)?
                        == crate::platform::fs::identity(&writer.file)?,
                "stream journal was replaced or is no longer safe to write"
            );
            anyhow::ensure!(
                file.metadata()?.len() >= offset,
                "stream journal was truncated outside its writer"
            );
            file.set_len(offset)?;
            // Probe actual publication, not merely opening a descriptor after ENOSPC.
            file.write_all(b"\n")?;
            crate::platform::fs::sync_file(&file)?;
            Ok(file)
        })();
        writer.file = result.with_context(|| format!("{error}; retrying stream journal write"))?;
        writer.retry_from = None;
        writer.error = None;
        Ok(())
    }
    /// Makes the frames written so far durable. Relocation syncs before it retires the source.
    pub fn sync(&self) -> std::io::Result<()> {
        let writer = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        crate::platform::fs::sync_file(&writer.file)
    }
    pub fn needs_reclamation(&self) -> bool {
        let writer = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        writer
            .file
            .metadata()
            .is_ok_and(|metadata| metadata.len() >= RECLAIM_AT.max(writer.reclaim_after))
    }
    /// Caller must sync the main session before supplying its acknowledged runtime revisions.
    /// Unacknowledged observations from every branch survive, including an active partial reply.
    /// Reclamation is deferred without latching the writer when retained baselines exceed the
    /// private-state limit or the scan skipped a damaged row: every frame stays in the stream.
    pub fn checkpoint(&self, acknowledged: &BTreeMap<String, u64>) -> anyhow::Result<()> {
        let mut writer = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        anyhow::ensure!(
            writer.error.is_none(),
            "stream journal has a latched write failure"
        );
        let result = (|| -> anyhow::Result<bool> {
            let session = writer.path.with_extension("jsonl");
            let (nodes, complete) = scan(&session)?;
            if !complete {
                return Ok(false);
            }
            let mut bytes = Vec::new();
            for node in nodes {
                // Live bodies still append delta frames. Keep their complete baseline even
                // when the main log has acknowledged this revision.
                if node.result.phase != super::Phase::Running
                    && acknowledged
                        .get(&node.id)
                        .is_some_and(|revision| *revision >= node.result.revision)
                {
                    continue;
                }
                serde_json::to_writer(
                    &mut bytes,
                    &Frame::Snapshot {
                        schema_version: 1,
                        node: Box::new(node),
                    },
                )?;
                bytes.push(b'\n');
            }
            if bytes.len() > crate::platform::atomic::PRIVATE_LIMIT {
                return Ok(false);
            }
            crate::platform::atomic::write_private(&writer.path, &bytes)?;
            let file = crate::platform::fs::open_owner_only(
                std::fs::OpenOptions::new().append(true),
                &writer.path,
            )?;
            writer.file = file;
            Ok(true)
        })();
        match &result {
            // Retained live baselines can keep the stream above RECLAIM_AT; wait for that much
            // new growth before scanning and rewriting it again, as after a deferred attempt.
            Ok(_) => {
                let len = writer.file.metadata().map_or(0, |metadata| metadata.len());
                writer.reclaim_after = len.saturating_add(RECLAIM_AT);
            }
            Err(error) => {
                writer.error = Some(format!("stream journal checkpoint failed: {error:#}"));
            }
        }
        result.map(|_| ())
    }
}

/// Replays the stream. The flag is `false` when a damaged row was skipped, so the replay cannot
/// prove that it saw every frame. Only a real end of file counts as a torn tail.
fn scan(session: &Path) -> anyhow::Result<(Vec<Node>, bool)> {
    let path = path(session);
    let file = match crate::platform::fs::open_nofollow_nonblocking(
        std::fs::OpenOptions::new().read(true),
        &path,
    ) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), true));
        }
        Err(error) => return Err(error.into()),
    };
    scan_file(file)
}

fn scan_file(file: File) -> anyhow::Result<(Vec<Node>, bool)> {
    scan_file_prefix(&file, u64::MAX, false)
}

fn scan_file_prefix(
    file: &File,
    len: u64,
    allow_unlinked: bool,
) -> anyhow::Result<(Vec<Node>, bool)> {
    let links = crate::platform::fs::link_count(file)?;
    anyhow::ensure!(
        file.metadata()?.is_file()
            && crate::platform::fs::owned_by_current_user(file)?
            && (links == 1 || (allow_unlinked && links == 0)),
        "invalid stream journal"
    );
    let mut nodes = BTreeMap::<String, Node>::new();
    let mut reader = BufReader::new(file.take(len));
    let mut bytes = Vec::new();
    let mut complete = true;
    loop {
        bytes.clear();
        // Bound each row. Reaching the cap without a newline means an oversized row, not a torn tail.
        let n = std::io::Read::take(&mut reader, MAX_FRAME as u64).read_until(b'\n', &mut bytes)?;
        if n == 0 {
            break;
        }
        if bytes.last() != Some(&b'\n') {
            if n < MAX_FRAME {
                // End of file inside the final row: a torn append, safely ignored.
                break;
            }
            // The row cannot be buffered. Skip it through its newline and mark the replay partial.
            complete = false;
            if !skip_row(&mut reader)? {
                break;
            }
            continue;
        }
        #[derive(Deserialize)]
        struct Version {
            #[serde(default)]
            schema_version: u32,
        }
        if let Ok(version) = serde_json::from_slice::<Version>(&bytes) {
            anyhow::ensure!(
                version.schema_version <= 2,
                "unsupported stream journal version {}; source was preserved",
                version.schema_version
            );
        }
        let Ok(frame) = serde_json::from_slice::<Frame>(&bytes) else {
            if !bytes.iter().all(u8::is_ascii_whitespace) {
                complete = false;
            }
            continue;
        };
        match frame {
            Frame::Snapshot { node, .. } => {
                nodes.insert(node.id.clone(), *node);
            }
            Frame::Append {
                id,
                revision,
                text,
                retain_bytes,
                ..
            } => {
                if let Some(node) = nodes.get_mut(&id)
                    && node.result.phase == super::Phase::Running
                    && revision == node.result.revision.saturating_add(1)
                {
                    if let Some(retain_bytes) = retain_bytes {
                        if node.kind != "worker"
                            || retain_bytes > super::WORKER_TAIL_LIMIT
                            || text.len() > super::WORKER_TAIL_LIMIT - retain_bytes
                        {
                            continue;
                        }
                        super::append_tail(&mut node.result.text, &text, retain_bytes);
                    } else {
                        node.result.text.push_str(&text);
                    }
                    node.result.revision = revision;
                }
            }
        }
    }
    Ok((nodes.into_values().collect(), complete))
}

/// Discards bytes through the next newline without buffering them. `false` means end of file.
fn skip_row(reader: &mut impl BufRead) -> std::io::Result<bool> {
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(false);
        }
        if let Some(position) = available.iter().position(|&b| b == b'\n') {
            reader.consume(position + 1);
            return Ok(true);
        }
        let len = available.len();
        reader.consume(len);
    }
}

pub fn recover(session: &Path) -> anyhow::Result<Vec<Node>> {
    scan(session).map(|(nodes, _)| nodes)
}

/// Recover an already-open stream journal without reopening its path.
pub fn recover_file(file: File) -> anyhow::Result<Vec<Node>> {
    scan_file(file).map(|(nodes, _)| nodes)
}

/// Recover at most `len` bytes starting at the current position of an already-open file.
/// A previously captured file may no longer have a name after a stream checkpoint.
pub fn recover_file_prefix(file: &File, len: u64) -> anyhow::Result<Vec<Node>> {
    scan_file_prefix(file, len, true).map(|(nodes, _)| nodes)
}

/// Like `recover`, but refuses damaged rows instead of dropping them silently.
/// Forks copy a supplement, so a partial read must not pass as the branch's complete history.
pub fn recover_complete(session: &Path) -> anyhow::Result<Vec<Node>> {
    let (nodes, complete) = scan(session)?;
    anyhow::ensure!(
        complete,
        "stream journal {} has a damaged row (oversized or malformed); refusing to copy a partial supplement",
        path(session).display()
    );
    Ok(nodes)
}

#[cfg(test)]
mod reclamation_tests;

#[cfg(test)]
mod worker_tail_tests;

#[cfg(test)]
mod tool_stream_tests;
