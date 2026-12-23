//! Immutable, content-addressed output outside the editable workspace.
//!
//! Spools are capped (default 16 MiB): the first `head_bytes` are kept verbatim, later bytes
//! feed a rolling tail window in a private ring file, and `finish` writes head, one
//! `[ARTIFACT TRUNCATED: …]` marker and the tail. The content hash covers the stored bytes.
mod evidence;
pub use evidence::StoredEvidence;

use crate::runtime::tool_output::ToolOutput;
use crate::units::human_bytes;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
/// Default on-disk cap per spooled artifact.
pub const DEFAULT_MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Default verbatim head kept when the cap is hit; the remainder is the rolling tail.
pub const DEFAULT_HEAD_BYTES: u64 = 3 * 1024 * 1024;

/// `[artifacts]`: bounds on spooled tool output (bash, bg and other streaming tools).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ArtifactConfig {
    /// Most bytes one spooled artifact keeps on disk; 0 means unbounded.
    pub max_bytes: u64,
    /// Verbatim head kept when the cap is hit (clamped to `max_bytes`); the rest is the tail.
    pub head_bytes: u64,
}
impl Default for ArtifactConfig {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_MAX_BYTES,
            head_bytes: DEFAULT_HEAD_BYTES,
        }
    }
}
#[derive(Clone, Debug)]
pub struct ArtifactStore {
    root: PathBuf,
    limits: ArtifactConfig,
}
/// A spool holds an exclusive lock on its file and tail ring for its whole lifetime. GC claims
/// spools without blocking, so a locked spool is live and is never deleted under its writer.
pub struct ArtifactSpool {
    root: PathBuf,
    limits: ArtifactConfig,
    path: PathBuf,
    file: File,
    hash: Sha256,
    /// Bytes written to `file` (the verbatim head while capped).
    head_written: u64,
    tail: Option<TailRing>,
}
/// The rolling tail window of a capped spool, kept in a private ring file instead of memory.
struct TailRing {
    path: PathBuf,
    file: File,
    cap: u64,
    /// Bytes ever offered to the tail; the ring holds the newest `min(len, cap)`.
    len: u64,
}
#[derive(serde::Serialize, serde::Deserialize)]
struct Retention {
    first_retained_at: u64,
    last_retained_at: u64,
    bytes: u64,
}

impl ArtifactStore {
    pub fn new(root: &Path) -> Result<Self> {
        ensure!(
            !fs::symlink_metadata(root).is_ok_and(|m| m.file_type().is_symlink()),
            "artifact root cannot be a symlink"
        );
        crate::platform::atomic::private_dir(root)?;
        Ok(Self {
            root: root.canonicalize()?,
            limits: ArtifactConfig::default(),
        })
    }
    /// Private storage root, for transferring an already-authorized output sink to a child owner.
    pub fn root(&self) -> &Path {
        &self.root
    }
    /// Apply the given bounds to spools created from now on (tests override the default cap).
    pub fn with_limits(mut self, limits: &ArtifactConfig) -> Self {
        self.limits = limits.clone();
        self
    }
    pub fn spool(&self) -> Result<ArtifactSpool> {
        let path = self.root.join(format!(
            ".spool-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        let file = crate::platform::fs::open_owner_only(&options, &path)?;
        std::fs::File::lock(&file)?;
        Ok(ArtifactSpool {
            root: self.root.clone(),
            limits: self.limits.clone(),
            path,
            file,
            hash: Sha256::new(),
            head_written: 0,
            tail: None,
        })
    }
    pub fn retain(&self, text: &str) -> Result<String> {
        let mut spool = self.spool()?;
        spool.write_all(text.as_bytes())?;
        spool.finish()
    }
    pub fn retain_with_integrity(
        &self,
        text: &str,
    ) -> Result<(String, crate::runtime::execution::OutputIntegrity)> {
        let mut spool = self.spool()?;
        spool.write_all(text.as_bytes())?;
        spool.finish_with_integrity()
    }
    pub fn image_reference(&self, uri: &str) -> Result<Value> {
        let path = self.path(uri)?;
        let id = path
            .file_name()
            .context("missing artifact id")?
            .to_string_lossy();
        Ok(json!({"root":self.root,"path":id,"sha256":id,"uri":uri}))
    }
    fn path(&self, uri: &str) -> Result<PathBuf> {
        let id = artifact_id(uri).map_err(anyhow::Error::msg)?;
        Ok(self.root.join(id))
    }
    fn lifecycle_path(&self, uri: &str) -> Result<PathBuf> {
        let id = self.path(uri)?.file_name().unwrap().to_owned();
        Ok(self.root.join(".lifecycle").join(id).with_extension("json"))
    }

    fn retention(&self, uri: &str) -> Result<Option<Retention>> {
        crate::platform::atomic::read_private(&self.lifecycle_path(uri)?)?
            .map(|bytes| {
                serde_json::from_slice(&bytes).context("invalid artifact lifecycle record")
            })
            .transpose()
    }

    fn record_retention(&self, uri: &str, bytes: u64) -> Result<()> {
        crate::platform::atomic::private_dir(&self.root.join(".lifecycle"))?;
        let path = self.lifecycle_path(uri)?;
        let _lock = crate::config::settings_store::locked(&path.with_extension("lock"))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        let first = self
            .retention(uri)?
            .map_or(now, |record| record.first_retained_at);
        let record = Retention {
            first_retained_at: first,
            last_retained_at: now,
            bytes,
        };
        crate::config::settings_store::write_private(&path, &serde_json::to_vec(&record)?)
    }

    pub fn info(&self, uri: &str) -> Result<Value> {
        let present =
            fs::symlink_metadata(self.path(uri)?).is_ok_and(|meta| meta.file_type().is_file());
        let record = self.retention(uri)?;
        let state = match (present, record.is_some()) {
            (true, true) => "retained",
            (true, false) => "present_legacy",
            (false, true) => "missing_after_retention",
            (false, false) => "no_record_in_this_store",
        };
        Ok(
            json!({"uri":uri,"state":state,"retention":record,"note":"Lifecycle records describe storage, not task correctness. Missing legacy/foreign references cannot be distinguished without a record; a missing recorded blob does not establish why it was removed."}),
        )
    }
    pub fn open(&self, uri: &str) -> Result<File> {
        let path = self.path(uri)?;
        let mut options = OpenOptions::new();
        options.read(true);
        crate::platform::fs::open_nofollow(&options, &path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                let history = match self.retention(uri) {
                    Ok(Some(record)) => format!("Retention was recorded here at Unix time {} ({} bytes), but the blob is now missing; removal/expiry cause is unknown.", record.last_retained_at, record.bytes),
                    Ok(None) => "No lifecycle record exists here; this may be a legacy reference, another project's artifact, or output never retained here.".into(),
                    Err(_) => "The lifecycle record is unreadable or corrupt; retention history cannot be verified.".into(),
                };
                anyhow::anyhow!("Artifact {uri} is unavailable in this project's retained store. {history} Use the originating session/project or transcript; do not retry unchanged or treat a missing artifact as verification evidence.")
            } else {
                anyhow::Error::new(error).context("opening retained artifact")
            }
        })
    }
    /// Build validated canonical [`ArtifactMeta`](crate::runtime::artifact::ArtifactMeta) for a
    /// retained artifact without callers parsing `artifact://` URIs or filenames directly.
    ///
    /// # Errors
    /// Returns an error if `uri` is invalid, the artifact is unavailable or not a regular file,
    /// or the resulting metadata fails structural validation.
    pub fn meta(
        &self,
        uri: &str,
        content_type: impl Into<String>,
        origin: crate::runtime::artifact::ArtifactOrigin,
        privacy: crate::runtime::artifact::PrivacyClass,
    ) -> Result<crate::runtime::artifact::ArtifactMeta> {
        use crate::runtime::artifact::{
            ArtifactId, ArtifactLocation, ArtifactMeta, ArtifactVersion,
        };
        let digest = artifact_id(uri).map_err(anyhow::Error::msg)?;
        let file = self.open(uri)?;
        let file_meta = file.metadata()?;
        ensure!(file_meta.is_file(), "artifact must be a regular file");
        let meta = ArtifactMeta {
            id: ArtifactId::new(&digest)?,
            content_type: content_type.into(),
            size: file_meta.len(),
            origin,
            privacy,
            location: ArtifactLocation::Spool {
                uri: format!("artifact://{digest}"),
            },
            version: ArtifactVersion::Sha256 { digest },
        };
        meta.validate()?;
        Ok(meta)
    }
    /// The whole artifact as text when it is at most `max_bytes`; `None` when it is larger.
    pub fn read_text(&self, uri: &str, max_bytes: u64) -> Result<Option<String>> {
        let file = self.open(uri)?;
        let meta = file.metadata()?;
        ensure!(meta.is_file(), "artifact must be a regular file");
        if meta.len() > max_bytes {
            return Ok(None);
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        file.take(max_bytes + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > max_bytes {
            return Ok(None);
        }
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }
    /// Open an immutable retained byte artifact with an explicit allocation cap.
    pub fn exact_bytes(&self, uri: &str, max_bytes: usize) -> Result<Vec<u8>> {
        ensure!(
            max_bytes <= 64 * 1024 * 1024,
            "artifact byte cap exceeds 64 MiB"
        );
        let mut file = self.open(uri)?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.len() <= max_bytes as u64,
            "artifact exceeds the exact-byte cap"
        );
        let mut bytes = Vec::new();
        (&mut file)
            .take(max_bytes as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= max_bytes,
            "artifact grew beyond the exact-byte cap"
        );
        Ok(bytes)
    }

    /// Exact bytes from `offset` as base64 JSON, at most `count` and never past the end. The
    /// store imposes no page cap; callers bound `count` by their own output budget and continue
    /// from `next_offset`.
    pub fn retrieve_bytes(&self, uri: &str, offset: u64, count: usize) -> Result<String> {
        use std::io::{Seek, SeekFrom};
        ensure!(count >= 1, "bytes must be at least 1");
        let mut file = self.open(uri)?;
        ensure!(
            file.metadata()?.is_file(),
            "artifact must be a regular file"
        );
        let total = file.metadata()?.len();
        ensure!(offset <= total, "offset exceeds artifact size");
        file.seek(SeekFrom::Start(offset))?;
        let wanted = (count as u64).min(total - offset);
        let mut bytes = Vec::with_capacity(usize::try_from(wanted)?);
        file.take(wanted).read_to_end(&mut bytes)?;
        use base64::Engine;
        Ok(json!({"uri":uri,"offset":offset,"next_offset":offset+bytes.len() as u64,"total_bytes":total,"encoding":"base64","data":base64::engine::general_purpose::STANDARD.encode(bytes)}).to_string())
    }
    /// Return the last retained lines using the usual numbered page and its byte limit.
    pub fn retrieve_tail(&self, uri: &str, count: usize) -> Result<String> {
        ensure!((1..=500).contains(&count), "count must be 1..500");
        let file = self.open(uri)?;
        ensure!(
            file.metadata()?.is_file(),
            "artifact must be a regular file"
        );
        let mut reader = BufReader::new(file);
        let mut lines = 0usize;
        let mut last = None;
        loop {
            let bytes = reader.fill_buf()?;
            if bytes.is_empty() {
                break;
            }
            lines += bytes.iter().filter(|&&byte| byte == b'\n').count();
            last = bytes.last().copied();
            let len = bytes.len();
            reader.consume(len);
        }
        if last.is_some_and(|byte| byte != b'\n') {
            lines += 1;
        }
        self.retrieve(
            uri,
            lines.saturating_sub(count).saturating_add(1),
            count.min(lines.max(1)),
        )
    }

    pub fn retrieve(&self, uri: &str, start: usize, count: usize) -> Result<String> {
        ensure!(
            start >= 1 && (1..=500).contains(&count),
            "start must be >=1; count must be 1..500"
        );
        let file = self.open(uri)?;
        ensure!(
            file.metadata()?.is_file(),
            "artifact must be a regular file"
        );
        let mut reader = BufReader::new(file);
        let mut result = format!(
            "[{uri}, lines {start}..{}]\n",
            start.saturating_add(count - 1)
        );
        let mut line = Vec::new();
        let mut number = 0usize;
        let mut position = 0u64;
        loop {
            // Bound one malicious/huge line without loading it in its entirety.
            line.clear();
            let line_start = position;
            let read = reader
                .by_ref()
                .take(24 * 1024 + 1)
                .read_until(b'\n', &mut line)?;
            if read == 0 {
                break;
            }
            position += read as u64;
            number += 1;
            if line.last() != Some(&b'\n') {
                let mut discarded = Vec::new();
                loop {
                    discarded.clear();
                    let n = reader
                        .by_ref()
                        .take(8192)
                        .read_until(b'\n', &mut discarded)?;
                    position += n as u64;
                    if n == 0 || discarded.last() == Some(&b'\n') {
                        break;
                    }
                }
            }
            if number < start {
                continue;
            }
            let text = String::from_utf8_lossy(&line);
            if result.len() + text.len() > 24 * 1024 {
                if number == start {
                    // The first requested line alone overflows the page: return its head and the
                    // byte offset where the remainder starts so byte mode (`offset`) can continue.
                    let mut cut = line
                        .len()
                        .min((24usize * 1024).saturating_sub(result.len()));
                    while cut > 0 && cut < line.len() && (line[cut] & 0xC0) == 0x80 {
                        cut -= 1;
                    }
                    result.push_str(&format!(
                        "{number}:{}",
                        String::from_utf8_lossy(&line[..cut])
                    ));
                    if cut < line.len() {
                        let next = line_start + cut as u64;
                        result.push_str(&format!(
                            "\n[line {number} truncated at page limit; continue with the `:bytes={next}` selector]\n"
                        ));
                    }
                } else {
                    result.push_str("[page byte limit reached; request fewer lines]\n");
                }
                break;
            }
            result.push_str(&format!("{number}:{}", text));
            if !text.ends_with('\n') {
                result.push_str(" [line exceeds page limit]\n");
            }
            if number >= start.saturating_add(count - 1) {
                break;
            }
        }
        Ok(result)
    }
    pub fn call(&self, args: &Value) -> ToolOutput {
        if args["annotations"].as_bool() == Some(true) {
            let result = (|| -> Result<Value> {
                let id =
                    artifact_id(args["uri"].as_str().unwrap_or("")).map_err(anyhow::Error::msg)?;
                let parent = self
                    .root
                    .parent()
                    .context("artifact root has no project state directory")?;
                let page = crate::storage::annotations::read(
                    &parent.join("annotations"),
                    &id,
                    optional_u64(args, "start")?.unwrap_or(1).try_into()?,
                    optional_u64(args, "count")?.unwrap_or(100).try_into()?,
                )?;
                let mut value = serde_json::to_value(page)?;
                value["provenance"] = json!("human_feedback");
                Ok(value)
            })();
            return match result {
                Ok(value) => ToolOutput::structured(value),
                Err(error) => ToolOutput::err(format!("{error:#}")),
            };
        }
        if args["info"].as_bool() == Some(true) {
            return match self.info(args["uri"].as_str().unwrap_or("")) {
                Ok(value) => ToolOutput::structured(value),
                Err(error) => ToolOutput {
                    execution: Default::default(),
                    data: None,
                    text: format!("{error:#}"),
                    is_error: true,
                },
            };
        }
        let result = (|| -> Result<String> {
            let uri = args["uri"].as_str().unwrap_or("");
            if let Some(offset) = optional_u64(args, "offset")? {
                let bytes = optional_u64(args, "bytes")?.unwrap_or(8192);
                self.retrieve_bytes(uri, offset, bytes as usize)
            } else {
                let start = optional_u64(args, "start")?.unwrap_or(1);
                let count = optional_u64(args, "count")?.unwrap_or(100);
                self.retrieve(uri, start as usize, count as usize)
            }
        })();
        match result {
            Ok(text) => ToolOutput {
                execution: Default::default(),
                data: None,
                text,
                is_error: false,
            },
            Err(e) => ToolOutput {
                execution: Default::default(),
                data: None,
                text: format!("{e:#}"),
                is_error: true,
            },
        }
    }
}
impl Write for ArtifactSpool {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let max = self.limits.max_bytes;
        if max == 0 {
            let n = self.file.write(bytes)?;
            self.hash.update(&bytes[..n]);
            self.head_written += n as u64;
            return Ok(n);
        }
        let head_budget = self.limits.head_bytes.min(max);
        let mut rest = bytes;
        if self.tail.is_none() && self.head_written < head_budget {
            let take = (head_budget - self.head_written).min(rest.len() as u64) as usize;
            self.append(&rest[..take])?;
            self.head_written += take as u64;
            rest = &rest[take..];
        }
        if !rest.is_empty() {
            if self.tail.is_none() {
                self.tail = Some(TailRing::create(&self.path, max - head_budget)?);
            }
            if let Some(tail) = &mut self.tail {
                tail.push(rest)?;
            }
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}
impl TailRing {
    fn create(spool: &Path, cap: u64) -> std::io::Result<Self> {
        let path = spool.with_extension("tail");
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        let file = crate::platform::fs::open_owner_only(&options, &path)?;
        std::fs::File::lock(&file)?;
        Ok(Self {
            path,
            file,
            cap,
            len: 0,
        })
    }
    /// Keep the newest `cap` bytes; position `p` of the stream lives at `p % cap`.
    fn push(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let n = bytes.len() as u64;
        if self.cap > 0 {
            let keep = n.min(self.cap);
            let mut data = &bytes[(n - keep) as usize..];
            let mut position = (self.len + n - keep) % self.cap;
            while !data.is_empty() {
                let chunk = ((self.cap - position) as usize).min(data.len());
                self.file.seek(SeekFrom::Start(position))?;
                self.file.write_all(&data[..chunk])?;
                data = &data[chunk..];
                position = (position + chunk as u64) % self.cap;
            }
        }
        self.len += n;
        Ok(())
    }
    fn kept(&self) -> u64 {
        self.len.min(self.cap)
    }
    /// Ring ranges in stream order.
    fn segments(&self) -> [(u64, u64); 2] {
        if self.cap == 0 {
            // Head-only limit: nothing of the tail is kept.
            [(0, 0), (0, 0)]
        } else if self.len > self.cap {
            let start = self.len % self.cap;
            [(start, self.cap), (0, start)]
        } else {
            [(0, self.len), (0, 0)]
        }
    }
}
impl Drop for TailRing {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
impl ArtifactSpool {
    fn append(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.file.write_all(bytes)?;
        self.hash.update(bytes);
        Ok(())
    }
    /// Live spool path on disk while the spool is open.
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Bytes the cap has dropped from the middle so far (0 while the output is verbatim).
    pub fn elided_bytes(&self) -> u64 {
        self.tail.as_ref().map_or(0, |tail| tail.len - tail.kept())
    }
    /// Finalize retention facts from the spool's counters, never its generated marker text.
    /// Capture and presentation belong to the producer and remain unknown here.
    pub fn finish_with_integrity(
        self,
    ) -> Result<(String, crate::runtime::execution::OutputIntegrity)> {
        use crate::runtime::execution::{Completeness, OutputIntegrity};
        let original = self.head_written + self.tail.as_ref().map_or(0, |tail| tail.len);
        let omitted = self.elided_bytes();
        let uri = self.finish()?;
        let integrity = OutputIntegrity {
            retention: if omitted == 0 {
                Completeness::Complete
            } else {
                Completeness::Partial
            },
            original_bytes: Some(original),
            retained_bytes: Some(original.saturating_sub(omitted)),
            omitted_bytes: Some(omitted),
            artifact: Some(uri.clone()),
            ..Default::default()
        };
        Ok((uri, integrity))
    }
    /// Write the head, the truncation marker (only when bytes were dropped) and the tail.
    fn close_tail(&mut self) -> Result<()> {
        let Some(mut tail) = self.tail.take() else {
            return Ok(());
        };
        let kept = tail.kept();
        let dropped = tail.len - kept;
        let segments = tail.segments();
        if dropped > 0 {
            let mut first = [0u8; 1];
            if kept > 0 {
                tail.file.seek(SeekFrom::Start(segments[0].0))?;
                tail.file.read_exact(&mut first)?;
            }
            let head_sep = if self.head_written > 0 { "\n" } else { "" };
            let tail_sep = if kept > 0 && first[0] != b'\n' {
                "\n"
            } else {
                ""
            };
            let notice = format!(
                "{head_sep}[ARTIFACT TRUNCATED: kept first {} + last {} of {}; {} elided from the middle]{tail_sep}",
                human_bytes(self.head_written),
                human_bytes(kept),
                human_bytes(self.head_written + tail.len),
                human_bytes(dropped)
            );
            self.append(notice.as_bytes())?;
        }
        let mut buffer = vec![0u8; 64 * 1024];
        for (from, to) in segments {
            let mut offset = from;
            while offset < to {
                let count = ((to - offset) as usize).min(buffer.len());
                tail.file.seek(SeekFrom::Start(offset))?;
                tail.file.read_exact(&mut buffer[..count])?;
                self.append(&buffer[..count])?;
                offset += count as u64;
            }
        }
        Ok(())
    }
    pub fn finish(mut self) -> Result<String> {
        self.close_tail()?;
        self.file.flush()?;
        crate::platform::fs::sync_file(&self.file)?;
        let id = dial_core::hex(&self.hash.clone().finalize());
        let destination = self.root.join(&id);
        // hard_link is create-only: existing content-addressed blobs are never rewritten.
        match fs::hard_link(&self.path, &destination) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                ensure!(
                    fs::symlink_metadata(&destination)?.file_type().is_file(),
                    "existing artifact is not a regular file"
                );
            }
            Err(e) => return Err(e.into()),
        }
        fs::remove_file(&self.path)?;
        let uri = format!("artifact://{id}");
        ArtifactStore {
            root: self.root.clone(),
            limits: self.limits.clone(),
        }
        .record_retention(&uri, self.file.metadata()?.len())?;
        Ok(uri)
    }
}
impl Drop for ArtifactSpool {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
/// Retain a tool's encoded image as immutable attachment data before context clipping.
/// Oversized images use the same bounded preview encoder as other model inputs.
pub fn capture_image(
    store: Option<&ArtifactStore>,
    output: &mut ToolOutput,
) -> Result<Option<Value>> {
    // Only the structured `data` channel: text is model-visible content (a file body, for
    // example) and must never be parsed as an image envelope.
    use crate::llm::images;
    let Some(mut value) = output.data.clone() else {
        return Ok(None);
    };
    let Some(data) = value["artifact"]["data"].as_str() else {
        return Ok(None);
    };
    ensure!(
        value["artifact"]["encoding"] == "base64",
        "unsupported image encoding"
    );
    ensure!(
        data.len() as u64 <= images::MAX_IMAGE_SOURCE_BYTES.div_ceil(3) * 4,
        "encoded image exceeds the 64 MiB source limit"
    );
    let declared = value["artifact"]["media_type"].as_str().unwrap_or_default();
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .context("decoding image")?;
    let media_type = images::sniff_mime(&bytes);
    ensure!(
        media_type == Some(declared),
        "image must be PNG, JPEG, GIF or WebP data matching its declared media type ({declared})"
    );
    let store = store.context("image artifact storage is unavailable")?;
    let scaled = bytes.len() as u64 > images::MAX_IMAGE_BYTES;
    let (bytes, media_type) = if scaled {
        images::resize_for_model(&bytes, declared).context("preparing bounded image preview")?
    } else {
        (bytes, declared.to_owned())
    };
    let uri = store.retain_exact_bytes(&bytes)?;
    value["artifact"] = json!({"uri":uri,"media_type":media_type,"bytes":bytes.len()});
    if scaled {
        value["artifact"]["preview"] = json!(true);
    }
    output.text = value.to_string();
    output.data = Some(value);
    Ok(Some(store.image_reference(&uri)?))
}

/// Largest single tool audio clip retained for a model (the native media request limit).
const MAX_TOOL_AUDIO_BYTES: u64 = crate::llm::media::MAX_MEDIA_BYTES;

/// Retain each WAV clip a tool attached in `data.audio` (`[{label, media_type: "audio/wav",
/// encoding: "base64", data, seconds}]`) and return `dial_media` references to them. The inline
/// data is replaced by `{label, uri, media_type, bytes, seconds}`. A clip that is malformed,
/// mislabelled or too large is dropped with a note in the text, never sent.
pub fn capture_audio(store: Option<&ArtifactStore>, output: &mut ToolOutput) -> Vec<Value> {
    use base64::Engine;
    let Some(clips) = output
        .data
        .as_mut()
        .and_then(|data| data.get_mut("audio"))
        .and_then(Value::as_array_mut)
    else {
        return Vec::new();
    };
    let mut references = Vec::new();
    let mut failures = Vec::new();
    for clip in clips.iter_mut() {
        let Some(data) = clip["data"].as_str() else {
            continue;
        };
        let label: String = clip["label"]
            .as_str()
            .unwrap_or("tool audio")
            .chars()
            .filter(|c| !c.is_control())
            .take(80)
            .collect();
        let retained = (|| -> Result<Value> {
            ensure!(clip["encoding"] == "base64", "unsupported audio encoding");
            ensure!(
                clip["media_type"] == "audio/wav",
                "only WAV audio is supported"
            );
            ensure!(
                data.len() as u64 <= MAX_TOOL_AUDIO_BYTES.div_ceil(3) * 4,
                "audio exceeds the media size limit"
            );
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data)
                .context("decoding audio")?;
            ensure!(
                bytes.len() as u64 <= MAX_TOOL_AUDIO_BYTES,
                "audio exceeds the media size limit"
            );
            ensure!(
                bytes.len() > 44 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE",
                "audio data is not a WAV file"
            );
            let store = store.context("audio artifact storage is unavailable")?;
            let uri = store.retain_exact_bytes(&bytes)?;
            let mut reference = store.image_reference(&uri)?;
            reference["kind"] = json!("audio");
            reference["mime"] = json!("audio/wav");
            reference["bytes"] = json!(bytes.len());
            reference["label"] = json!(label);
            if let Some(seconds) = clip["seconds"]
                .as_f64()
                .filter(|s| s.is_finite() && *s >= 0.0)
            {
                reference["seconds"] = json!(seconds);
            }
            Ok(reference)
        })();
        match retained {
            Ok(reference) => {
                *clip = json!({
                    "label": label,
                    "uri": reference["uri"],
                    "media_type": "audio/wav",
                    "bytes": reference["bytes"],
                    "seconds": clip["seconds"],
                });
                references.push(reference);
            }
            Err(error) => {
                failures.push(format!("{label}: {error:#}"));
                *clip = json!({"label": label, "unavailable": format!("{error:#}")});
            }
        }
    }
    for failure in failures {
        output
            .text
            .push_str(&format!("\n[Attached audio not kept: {failure}]"));
    }
    references
}

pub fn uris(text: &str) -> Vec<&str> {
    text.match_indices("artifact://")
        .filter_map(|(at, _)| {
            let uri = text.get(at..at + 75)?;
            uri[11..]
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
                .then_some(uri)
        })
        .collect()
}

#[cfg(test)]
mod tests;
pub(crate) mod transfer;

#[cfg(all(test, unix))]
mod security_tests;

/// Optional non-negative integer argument: absent or null is `None`; any other non-integer is an error.
fn optional_u64(args: &Value, key: &str) -> Result<Option<u64>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .with_context(|| format!("{key} must be a non-negative integer")),
    }
}

pub fn artifact_id(input: &str) -> Result<String, String> {
    let id = input
        .strip_prefix("artifact://")
        .ok_or("expected artifact:// identifier")?;
    if id.len() != 64 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("invalid artifact identifier".into());
    }
    Ok(id.to_ascii_lowercase())
}
