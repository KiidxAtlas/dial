//! Hashline: line-anchored reads and patch-style edits.
//!
//! `read` shows `[path#TAG]` followed by `LINE:TEXT` rows. TAG is four
//! uppercase hex characters derived from the SHA-256 of the LF-normalized whole
//! file. `edit` takes one or more `[path#TAG]` sections of operations whose line
//! numbers all refer to that tagged snapshot (never to earlier operations of
//! the same call). The session [`EditStore`] remembers snapshots (tag ->
//! content), which line ranges the model has actually been shown ("seen"), and
//! the named cut/paste registers.
//!
//! Safety properties:
//! * every anchor must lie inside lines that a read (or an earlier edit/write
//!   preview) displayed for that snapshot;
//! * a stale tag is recovered only when a line diff between the snapshot and
//!   the current file proves that every anchor sits on unchanged, contiguous
//!   lines; otherwise the edit is refused with the current context. Even then
//!   the remap is refused (see [`recovery`]) when a shifted anchor landed in a
//!   different enclosing construct, or when the replacement reads as written
//!   for the lines at the authored numbers rather than the remap target;
//! * a multi-section patch is parsed and validated completely before the first
//!   write, and the write observer sees every target before any file changes;
//! * all paths go through `Workspace::resolve` (no `..` / symlink escapes).
//!
//! Block anchors (`N*`) use the syntax tree when the language is supported; a
//! conservative bracket/indentation heuristic covers plain text and unsupported
//! grammars. Markdown headings span through deeper subsections up to the next
//! heading of equal or higher level. Stale-tag recovery first trims unchanged
//! prefixes and suffixes, then applies a bounded diff to the unmatched middle.

use crate::tools::Workspace;
use crate::tools::fs::select::{
    self, LineCoverage, MAX_READ_LINE, ReadRecovery, RecoveryPath, RecoveryStep, RecoveryUnknown,
    Selector, empty_read, plan_spans,
};
use dial_hashline::{
    Anchor, AnchorTarget, Edit, OpKind, Registers, Resolved, Section, Seen, Src, apply_edits,
    authored_gap, block_end, carried_witnesses, check_overlap, dropped_report, ext_of, hunks,
    is_body_terminator, join_lines, line_map, parse_header, parse_patch, preview_edit,
    preview_rows, resolve_anchor, translate,
};
pub use dial_hashline::{
    MAX_INPUT, normalize, normalize_body, proposed_sources, ranges_from_flags, split_lines, tag_of,
    targets, transition_flags, truncate_chars, unchanged_line_map,
};
#[cfg(test)]
use dial_hashline::{PREVIEW_LINE_CAP, parse_anchor};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod read_context;
mod recovery;

pub const MAX_FILE: u64 = 4 * 1024 * 1024;
const SNAPSHOTS_PER_FILE: usize = 6;
const MAX_FILES: usize = 256;
const MAX_STORE_BYTES: usize = 64 * 1024 * 1024;
const PREVIEW_CONTEXT: usize = 2;
const PREVIEW_MAX_ROWS: usize = 60;
const MISMATCH_CONTEXT: usize = 3;
const MISMATCH_MAX_ROWS: usize = 60;

// A bare line number reads through EOF, so singletons also need both endpoints.
fn read_selector(ranges: &[(usize, usize)]) -> String {
    Seen::from_ranges(ranges)
        .0
        .iter()
        .map(|&(a, b)| format!("{a}-{b}"))
        .collect::<Vec<_>>()
        .join(",")
}

// ------------------------------------------------------------------ session store

#[derive(Clone, Debug)]
struct Snapshot {
    tag: String,
    text: Arc<str>,
    seen: Seen,
    raw_revision: Option<[u8; 32]>,
    /// Cached once at publication, never rehash retained source while polling.
    digest: [u8; 32],
    observation_id: u64,
}

/// Session state shared by `read`, `write` and `edit` of one workspace.
#[derive(Clone, Default)]
pub struct EditStore {
    files: HashMap<PathBuf, Vec<Snapshot>>,
    /// Least recently used first.
    lru: Vec<PathBuf>,
    named: HashMap<String, Vec<String>>,
    observation_id: u64,
    observation_cursor: usize,
    observations: HashMap<PathBuf, DiskObservation>,
    eval_write_hints: HashMap<PathBuf, [u8; 32]>,
}

impl std::fmt::Debug for EditStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditStore")
            .field("files", &self.files.len())
            .field("registers", &self.named.len())
            .finish()
    }
}

impl EditStore {
    /// Remember `lf` (LF-normalized) for `path` and union `seen` into the
    /// ranges displayed for it. Returns the tag.
    pub fn record(&mut self, path: &Path, lf: &str, seen: &[(usize, usize)]) -> String {
        self.record_version(path, lf, None, seen)
    }
    pub(crate) fn record_version(
        &mut self,
        path: &Path,
        lf: &str,
        raw_revision: Option<[u8; 32]>,
        seen: &[(usize, usize)],
    ) -> String {
        self.record_placed(path, lf, raw_revision, seen, false)
    }
    /// `oldest` places a path the store did not hold at the old end of the eviction order before
    /// eviction runs, so it can never push out a file that was read or edited.
    fn record_placed(
        &mut self,
        path: &Path,
        lf: &str,
        raw_revision: Option<[u8; 32]>,
        seen: &[(usize, usize)],
        oldest: bool,
    ) -> String {
        let oldest = oldest && !self.files.contains_key(path);
        let digest: [u8; 32] = Sha256::digest(lf.as_bytes()).into();
        let tag = format!("{:02X}{:02X}", digest[0], digest[1]);
        self.observation_id = self.observation_id.wrapping_add(1);
        self.observations.remove(path);
        self.eval_write_hints.remove(path);
        let snaps = self.files.entry(path.to_path_buf()).or_default();
        // A retained version can reappear after another writer restores it. Carry the latest
        // unchanged observations even when the target snapshot already exists.
        let mut witnessed = Seen::from_ranges(seen);
        if raw_revision.is_none()
            && let Some(prior) = snaps.iter().rev().find(|s| s.raw_revision.is_none())
            && prior.text.as_ref() != lf
        {
            witnessed
                .0
                .extend(carried_witnesses(&prior.text, &prior.seen, lf));
            witnessed.normalize();
        }
        if let Some(pos) = snaps
            .iter()
            .position(|s| s.tag == tag && *s.text == *lf && s.raw_revision == raw_revision)
        {
            let mut snap = snaps.remove(pos);
            snap.observation_id = self.observation_id;
            snap.seen.0.extend(witnessed.0);
            snap.seen.normalize();
            snaps.push(snap);
        } else {
            snaps.push(Snapshot {
                tag: tag.clone(),
                text: Arc::from(lf),
                seen: witnessed,
                raw_revision,
                digest,
                observation_id: self.observation_id,
            });
            if snaps.len() > SNAPSHOTS_PER_FILE {
                snaps.remove(0);
            }
        }
        self.lru.retain(|p| p != path);
        if oldest {
            self.lru.insert(0, path.to_path_buf());
        } else {
            self.lru.push(path.to_path_buf());
        }
        self.evict();
        tag
    }
    /// Exact source and complete rows issued by an isolated native read/search owner.
    /// The caller must validate disk bytes again before publishing these witnesses.
    pub(crate) fn prepared_witness(&self, path: &Path) -> Option<(String, Vec<(usize, usize)>)> {
        let snapshot = self.files.get(path)?.last()?;
        Some((snapshot.text.to_string(), snapshot.seen.0.clone()))
    }

    /// Record `lf` with every line marked seen (the model authored or was shown it all).
    pub fn record_all(&mut self, path: &Path, lf: &str) -> String {
        let lines = split_lines(lf).len();
        let ranges = if lines == 0 {
            Vec::new()
        } else {
            vec![(1, lines)]
        };
        self.record(path, lf, &ranges)
    }

    fn bytes(&self) -> usize {
        self.files.values().flatten().map(|s| s.text.len()).sum()
    }

    fn evict(&mut self) {
        // Over the byte budget, superseded snapshots go first (oldest file first), so a large file
        // edited many times does not push whole other files out of the store.
        while self.bytes() > MAX_STORE_BYTES {
            let Some(path) = self
                .lru
                .iter()
                .find(|path| self.files.get(*path).is_some_and(|snaps| snaps.len() > 1))
                .cloned()
            else {
                break;
            };
            if let Some(snaps) = self.files.get_mut(&path) {
                snaps.remove(0);
            }
        }
        while self.lru.len() > MAX_FILES || (self.bytes() > MAX_STORE_BYTES && self.lru.len() > 1) {
            let oldest = self.lru.remove(0);
            self.files.remove(&oldest);
            self.observations.remove(&oldest);
            self.eval_write_hints.remove(&oldest);
        }
    }

    /// Records witnesses that came from a broad search page. A file the store already holds is
    /// refreshed as usual; a new one enters at the old end of the eviction order, so one wide grep
    /// page cannot evict the files the model read or edited.
    pub fn record_search(&mut self, path: &Path, lf: &str, seen: &[(usize, usize)]) -> String {
        self.record_placed(path, lf, None, seen, true)
    }

    /// Files with a retained snapshot carrying `tag`, in no particular order.
    pub(crate) fn paths_with_tag<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a Path> {
        self.files
            .iter()
            .filter(move |(_, snaps)| snaps.iter().any(|snap| snap.tag == tag))
            .map(|(path, _)| path.as_path())
    }

    fn snapshot(&self, path: &Path, tag: &str) -> Option<&Snapshot> {
        self.files.get(path)?.iter().rev().find(|s| s.tag == tag)
    }

    fn retry_requirement(
        path: &Path,
        lf: &str,
        raw_revision: Option<[u8; 32]>,
        ranges: &[(usize, usize)],
    ) -> crate::runtime::execution::NativeWitnessRequirement {
        crate::runtime::execution::NativeWitnessRequirement {
            path: path.to_path_buf(),
            source_sha256: Sha256::digest(lf.as_bytes()).into(),
            raw_revision,
            ranges: Seen::from_ranges(ranges).0,
        }
    }

    pub(crate) fn check_ranges(
        &self,
        path: &Path,
        lf: &str,
        ranges: &[(usize, usize)],
    ) -> Result<(), String> {
        self.check_version_ranges(path, lf, None, ranges)
    }
    pub(crate) fn check_version_ranges(
        &self,
        path: &Path,
        lf: &str,
        revision: Option<[u8; 32]>,
        ranges: &[(usize, usize)],
    ) -> Result<(), String> {
        let result = self.validate_version_ranges(path, lf, revision, ranges);
        if result.is_err() {
            crate::runtime::execution::native_edit_retry(Self::retry_requirement(
                path, lf, revision, ranges,
            ));
        }
        result
    }
    /// Like [`Self::check_version_ranges`], but when a snapshot already matches the current
    /// content and revision, displays up to `MISMATCH_MAX_ROWS` complete missing lines and records
    /// them as seen so a retry needs no extra `read` turn. Never auto-witnesses unread or stale
    /// files.
    pub(crate) fn check_or_show_ranges(
        &mut self,
        path: &Path,
        rel: &str,
        lf: &str,
        revision: Option<[u8; 32]>,
        ranges: &[(usize, usize)],
    ) -> Result<(), String> {
        let missing = {
            let Some(snapshot) = self.files.get(path).and_then(|snaps| {
                snaps
                    .iter()
                    .rev()
                    .find(|snap| snap.text.as_ref() == lf && snap.raw_revision == revision)
            }) else {
                return self.check_version_ranges(path, lf, revision, ranges);
            };
            let missing = Seen::from_ranges(
                &ranges
                    .iter()
                    .flat_map(|&(a, b)| snapshot.seen.unseen_ranges(a, b))
                    .collect::<Vec<_>>(),
            )
            .0;
            if missing.is_empty() {
                return Ok(());
            }
            missing
        };
        crate::runtime::execution::native_edit_retry(Self::retry_requirement(
            path, lf, revision, ranges,
        ));
        let lines: Vec<String> = split_lines(lf).into_iter().map(str::to_owned).collect();
        let (rows, shown) = preview_rows(&lines, &missing, 0, MISMATCH_MAX_ROWS);
        let tag = self.record_version(path, lf, revision, &shown);
        let spans = read_selector(&missing);
        let displayed = Seen::from_ranges(&shown);
        let remaining: Vec<_> = missing
            .iter()
            .flat_map(|&(a, b)| displayed.unseen_ranges(a, b))
            .collect();
        let next = if remaining.is_empty() {
            format!(
                "{UNSEEN_LINES_NOW_READ}; check them, then retry the edit against [{rel}#{tag}]."
            )
        } else {
            let selector = read_selector(&remaining);
            format!(
                "Only complete lines shown below now count as read. Before retrying, read the remaining affected ranges: `{rel}:{selector}` (ranges use snapshot numbering)."
            )
        };
        Err(format!(
            "{rel}#{tag}: lines {spans} have not been shown by a read, so nothing was written. {next}\n[{rel}#{tag}]\n{rows}"
        ))
    }
    fn validate_version_ranges(
        &self,
        path: &Path,
        lf: &str,
        revision: Option<[u8; 32]>,
        ranges: &[(usize, usize)],
    ) -> Result<(), String> {
        let snapshots = self.files.get(path);
        let snapshot = snapshots.and_then(|snaps| {
            snaps
                .iter()
                .rev()
                .find(|snap| snap.text.as_ref() == lf && snap.raw_revision == revision)
        });
        match snapshot {
            None => {
                let mut selector = read_selector(ranges);
                if selector.is_empty() {
                    selector = "START-END".to_owned();
                }
                Err(format!(
                    "{} has no current source/read witness for this revision; use a targeted read such as `{}:{selector}` for the affected lines; for a hashline edit, retry with the fresh [path#TAG] header that read returns; otherwise retry the edit after the refreshed read",
                    path.display(),
                    path.display()
                ))
            }
            Some(snapshot) => {
                let missing: Vec<_> = ranges
                    .iter()
                    .flat_map(|&(a, b)| snapshot.seen.unseen_ranges(a, b))
                    .collect();
                if !missing.is_empty() {
                    let selector = read_selector(&missing);
                    return Err(format!(
                        "{} lines {selector} were not displayed in full; read `{}:{selector}` first; for a hashline edit, retry with the fresh [path#TAG] header that read returns; otherwise retry the edit after the refreshed read",
                        path.display(),
                        path.display()
                    ));
                }
                Ok(())
            }
        }
    }
    pub(crate) fn witness_flags(&self, path: &Path, lf: &str) -> Vec<bool> {
        self.witness_flags_version(path, lf, None)
    }
    pub(crate) fn witness_flags_version(
        &self,
        path: &Path,
        lf: &str,
        revision: Option<[u8; 32]>,
    ) -> Vec<bool> {
        self.files
            .get(path)
            .and_then(|snaps| {
                snaps
                    .iter()
                    .rev()
                    .find(|s| s.text.as_ref() == lf && s.raw_revision == revision)
            })
            .map_or_else(
                || vec![false; split_lines(lf).len()],
                |s| s.seen.flags(split_lines(lf).len()),
            )
    }
    /// Retained LF text of `path` whose SHA-256 is `digest`, so an earlier read can be mapped onto
    /// the current version. Notebook projections are never returned.
    pub(crate) fn text_with_digest(&self, path: &Path, digest: &[u8; 32]) -> Option<Arc<str>> {
        self.files
            .get(path)?
            .iter()
            .rev()
            .find(|s| s.raw_revision.is_none() && &s.digest == digest)
            .map(|s| s.text.clone())
    }
    pub(crate) fn record_flags(&mut self, path: &Path, text: &str, flags: &[bool]) {
        self.record(path, &normalize(text), &ranges_from_flags(flags));
    }
    pub(crate) fn record_transition(&mut self, path: &Path, before: &str, after: &str) {
        let old = normalize(before);
        let prior = self.witness_flags(path, &old);
        self.record_flags(
            path,
            after,
            &transition_flags(&old, &normalize(after), &prior),
        );
    }

    /// Records `after`, which a formatter produced from the recorded `proposed` text. Only lines it
    /// left alone stay witnessed: nobody was shown the others.
    pub(crate) fn record_rewrite(&mut self, path: &Path, proposed: &str, after: &str) {
        let old = normalize(proposed);
        let new = normalize(after);
        let prior = Seen::from_ranges(&ranges_from_flags(&self.witness_flags(path, &old)));
        let kept = carried_witnesses(&old, &prior, &new);
        self.record(path, &new, &kept);
    }

    /// Prove a unique exact retry against retained source witnesses, not just the
    /// presence of replacement text somewhere in the current file.
    pub(crate) fn witnessed_exact_replacement(
        &self,
        path: &Path,
        current: &str,
        old: &str,
        new: &str,
    ) -> bool {
        self.files.get(path).is_some_and(|snapshots| {
            snapshots.iter().any(|snapshot| {
                if snapshot.raw_revision.is_some() {
                    return false;
                }
                let mut matches = snapshot.text.match_indices(old);
                let Some((at, _)) = matches.next() else {
                    return false;
                };
                if matches.next().is_some() || snapshot.text.replacen(old, new, 1) != current {
                    return false;
                }
                let first = snapshot.text[..at].bytes().filter(|&b| b == b'\n').count() + 1;
                let end = at + old.len();
                let last = snapshot.text[..end].bytes().filter(|&b| b == b'\n').count()
                    + usize::from(!snapshot.text[..end].ends_with('\n'));
                snapshot.seen.first_unseen(first, last.max(first)).is_none()
            })
        })
    }

    pub fn forget(&mut self, path: &Path) {
        self.files.remove(path);
        self.observations.remove(path);
        self.eval_write_hints.remove(path);
        self.lru.retain(|p| p != path);
    }
}

/// Readiness comes only from confined current source and complete native store witnesses.
/// This is admission to retry, not approval or a substitute for any edit validator.
pub fn native_edit_retry_ready(
    ws: &Workspace,
    retry: &crate::runtime::execution::NativeEditRetry,
) -> bool {
    !retry.requirements.is_empty()
        && retry.requirements.iter().all(|required| {
            let Ok(path) = ws.resolve(&ws.rel(&required.path)) else {
                return false;
            };
            if path != required.path {
                return false;
            }
            let Ok(Some(current)) = super::edit_transaction::read(ws, &path) else {
                return false;
            };
            let Ok(source) = super::edit_source::Source::load(&path, Some(&current.text)) else {
                return false;
            };
            let digest: [u8; 32] = Sha256::digest(source.text.as_bytes()).into();
            let count = split_lines(&source.text).len();
            digest == required.source_sha256
                && source.raw_revision == required.raw_revision
                && required
                    .ranges
                    .iter()
                    .all(|&(a, b)| a > 0 && a <= b && b <= count)
                && ws
                    .store()
                    .validate_version_ranges(
                        &path,
                        &source.text,
                        source.raw_revision,
                        &required.ranges,
                    )
                    .is_ok()
        })
}

/// A `+` row holding the `[PATH#TAG]` header of a snapshot this session read, followed by an
/// operation or ending its body, is a later section that was prefixed by mistake: its header
/// (and `+`-prefixed operations) would be written into this file as source text, or its
/// unprefixed operations would apply to this file at another file's line numbers. Text about
/// the patch format stays writable: an unread path or tag, or a header followed by ordinary
/// content, is not refused.
fn embedded_section_error(
    ws: &Workspace,
    store: &EditStore,
    sections: &[Section],
) -> Option<String> {
    for section in sections {
        for op in &section.ops {
            let OpKind::Put {
                src: Src::Body(body),
                ..
            } = &op.kind
            else {
                continue;
            };
            for (index, row) in body.iter().enumerate() {
                let t = row.trim();
                if !(t.starts_with('[') && is_body_terminator(t)) {
                    continue;
                }
                let next = body[index + 1..]
                    .iter()
                    .map(|row| row.trim())
                    .find(|row| !row.is_empty());
                if next.is_some_and(|next| !is_body_terminator(next)) {
                    continue;
                }
                let Ok(header) = parse_header(t, 0) else {
                    continue;
                };
                let known = !header.tag.is_empty()
                    && ws
                        .resolve(&header.path)
                        .is_ok_and(|abs| store.snapshot(&abs, &header.tag).is_some());
                if known {
                    return Some(format!(
                        "line {}: `+{t}` is a content row of the `PUT` on line {}, but it is the header of a file read in this session, so it and any `+`-prefixed operations after it would be written into {:?} as text. Nothing was changed. Write the section header and its `PUT`/`CUT`/`REM`/`MV` lines without the `+`; only final-content rows take it.",
                        op.line_no + index + 1,
                        op.line_no,
                        section.path
                    ));
                }
            }
        }
    }
    None
}

// ------------------------------------------------------------------ orchestration

struct Job {
    abs: PathBuf,
    rel: String,
    ext: String,
    tag: String,
    cur_lf: String,
    cur: Vec<String>,
    base: Vec<String>,
    seen: Seen,
    enforce_seen: bool,
    /// All unseen ranges blocked during anchor preflight, for [`show_unseen`].
    unseen: Vec<(usize, usize)>,
    /// Complete anchor dependencies, including already witnessed rows in a multi-file batch.
    required: Vec<(usize, usize)>,
    /// A current tag without retained witnesses keeps its original targeted-read diagnostic.
    unread_error: Option<String>,
    original: super::edit_transaction::Original,
    syntactic_blocks: Option<std::collections::BTreeMap<usize, Result<usize, String>>>,
    carrier: Option<super::edit_source::Carrier>,
    raw_revision: Option<[u8; 32]>,
    stale: bool,
    crlf: bool,
    mixed: bool,
    edits: Vec<Edit>,
    rem: bool,
    mv: Option<(PathBuf, String)>,
    warnings: Vec<String>,
}

impl AnchorTarget for Job {
    fn line_count(&self) -> usize {
        self.base.len()
    }
    fn label(&self) -> String {
        format!("{}#{}", self.rel, self.tag)
    }
    fn block_end(&self, line: usize) -> Result<usize, String> {
        Job::block_end(self, line)
    }
    fn check_seen(&mut self, a: usize, b: usize) -> Result<(), String> {
        Job::check_seen(self, a, b)
    }
    fn check_gap(&mut self, line: usize, neighbour: Option<usize>) -> Result<(), String> {
        Job::check_gap(self, line, neighbour)
    }
    fn warn(&mut self, warning: String) {
        self.warnings.push(warning);
    }
}

impl Job {
    fn block_end(&self, line: usize) -> Result<usize, String> {
        match &self.syntactic_blocks {
            Some(blocks) => blocks
                .get(&line)
                .cloned()
                .unwrap_or_else(|| Err("block anchor was not prepared".into())),
            None => block_end(&self.base, line, &self.ext),
        }
    }
    /// Pure insertions name a gap, not a line: the gap is witnessed when either side of it was
    /// shown. `line` is the anchor line (the strict rule's target); `neighbour` is the line on
    /// the other side of the gap, if any. Refusal for an unwitnessed gap names `line`, as before.
    fn check_gap(&mut self, line: usize, neighbour: Option<usize>) -> Result<(), String> {
        if !self.enforce_seen {
            return Ok(());
        }
        for candidate in std::iter::once(line).chain(neighbour) {
            if self.seen.first_unseen(candidate, candidate).is_none() {
                self.required.push((candidate, candidate));
                return Ok(());
            }
        }
        self.check_seen(line, line)
    }
    fn check_seen(&mut self, a: usize, b: usize) -> Result<(), String> {
        if !self.enforce_seen {
            return Ok(());
        }
        self.required.push((a, b));
        let ranges = self.seen.unseen_ranges(a, b);
        let first = ranges.first().copied();
        self.unseen.extend(ranges);
        match first {
            None => Ok(()),
            Some((x, y)) => Err(format!(
                "{}#{}: lines {} have not been shown by a read; read `{}:{x}-{y}` first (anchors may only touch lines you have seen)",
                self.rel,
                self.tag,
                if x == y {
                    x.to_string()
                } else {
                    format!("{x}-{y}")
                },
                self.rel
            )),
        }
    }
}

/// Text of an existing workspace file, read through the guarded transaction reader.
pub(crate) fn load_text(ws: &Workspace, abs: &Path, display: &str) -> Result<String, String> {
    let original = super::edit_transaction::read(ws, abs)
        .map_err(|e| format!("reading {display:?}: {e}"))?
        .ok_or_else(|| format!("{display:?}: no such file"))?;
    if original.text.len() as u64 > MAX_FILE {
        return Err(format!(
            "{display:?} is {} bytes; hashline supports files up to {MAX_FILE} bytes",
            original.text.len()
        ));
    }
    if original.text.contains('\0') {
        return Err(format!("{display:?} looks like a binary file"));
    }
    Ok(original.text)
}

fn line_endings(raw: &str) -> (bool, bool) {
    let (crlf, lf) = super::edit_native::text::count_line_endings(raw);
    (
        super::edit_native::text::dominant_line_ending(raw)
            == super::edit_native::text::LineEnding::CrLf,
        crlf > 0 && lf > 0,
    )
}

/// An explicit tag keeps normal stale-anchor semantics. Never infer a tag from a short hash
/// match: bind a line edit only to the latest observation of the same source and carrier.
fn section_tag<'a>(
    sec: &'a Section,
    store: &'a EditStore,
    abs: &Path,
    rel: &str,
    cur_lf: &str,
    raw_revision: Option<[u8; 32]>,
) -> Result<&'a str, String> {
    if !sec.tag.is_empty() {
        return Ok(&sec.tag);
    }
    let latest = store.files.get(abs).and_then(|snaps| snaps.last()).ok_or_else(|| format!(
        "{rel}: malformed tag and no read of this file is recorded; read the affected lines with `{rel}:START-END` and use the returned header"
    ))?;
    if latest.text.as_ref() != cur_lf || latest.raw_revision != raw_revision {
        return Err(format!(
            "{rel}: malformed tag and the file has changed since the latest read (#{}) or its projection differs; read the affected lines with `{rel}:START-END` and use the returned header",
            latest.tag
        ));
    }
    if sec.rem || sec.mv.is_some() {
        return Err(format!(
            "{rel}: REM and MV require an explicit snapshot tag; use [{rel}#{}]",
            latest.tag
        ));
    }
    Ok(&latest.tag)
}

fn load_job(
    ws: &Workspace,
    store: &EditStore,
    sec: &Section,
    abs: PathBuf,
    block_lines: &[usize],
) -> Result<Job, String> {
    let rel = super::edit_source::display_path(ws.rel(&abs));
    let original =
        super::edit_transaction::read(ws, &abs)?.ok_or_else(|| format!("{rel:?}: no such file"))?;
    let raw = &original.text;
    super::editing::generated_guard(ws, &abs, Some(raw))?;
    let source = super::edit_source::Source::load(&abs, Some(raw))?;
    super::editing::generated_guard(ws, &abs, Some(&source.text))?;
    let (cur_lf, raw_revision, carrier) = source.into_parts();
    let (crlf, mixed) = line_endings(raw);
    let cur_tag = tag_of(&cur_lf);
    let fallback = Snapshot {
        tag: cur_tag.clone(),
        text: Arc::from(cur_lf.as_str()),
        seen: Seen::default(),
        raw_revision,
        digest: Sha256::digest(cur_lf.as_bytes()).into(),
        observation_id: 0,
    };
    let tag = section_tag(sec, store, &abs, &rel, &cur_lf, raw_revision)?;
    let mut unread_error = None;
    let mut snap = match store.snapshot(&abs, tag) {
        Some(snapshot) => snapshot,
        None if !ws.edit_settings.enforce_seen_lines && cur_tag == tag => &fallback,
        None if cur_tag == tag => {
            unread_error = Some(format!(
                "{rel}#{tag}: no read of this file is recorded; use `{rel}:START-END` for affected lines, then retry the edit with the fresh [path#TAG] header that read returns"
            ));
            &fallback
        }
        None => {
            return Err(format!(
                "{rel}#{tag}: unknown snapshot tag (current {cur_tag}); the header is stale; read the affected lines with a targeted read such as `{rel}:START-END`, then retry the edit with the fresh [path#TAG] header that read returns"
            ));
        }
    };
    if raw_revision.is_some() && snap.raw_revision != raw_revision {
        let error = format!(
            "{rel}: notebook raw JSON changed or only a raw view was read; read the editable projection again"
        );
        if snap.text.as_ref() != cur_lf {
            return Err(error);
        }
        // Only a metadata-only change is witness repair: never reinterpret stale source anchors.
        unread_error = Some(error);
        snap = &fallback;
    }
    let stale = snap.text.as_ref() != cur_lf;
    let cur: Vec<String> = split_lines(&cur_lf)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let base: Vec<String> = if stale {
        split_lines(&snap.text)
            .into_iter()
            .map(str::to_owned)
            .collect()
    } else {
        cur.clone()
    };
    let ext = ext_of(&abs);
    let syntactic_blocks =
        if block_lines.is_empty() || matches!(ext.as_str(), "md" | "markdown" | "mdx") {
            None
        } else {
            super::syntax::block_ends(&abs, if stale { &snap.text } else { &cur_lf }, block_lines)
        };
    Ok(Job {
        ext,
        abs,
        rel,
        tag: tag.to_owned(),
        cur_lf,
        cur,
        base,
        seen: snap.seen.clone(),
        enforce_seen: ws.edit_settings.enforce_seen_lines,
        unseen: Vec::new(),
        required: Vec::new(),
        unread_error,
        original,
        syntactic_blocks,
        carrier: Some(carrier),
        raw_revision,
        stale,
        crlf,
        mixed,
        edits: Vec::new(),
        rem: false,
        mv: None,
        warnings: Vec::new(),
    })
}

struct Prepared {
    abs: PathBuf,
    original: super::edit_transaction::Original,
    rel: String,
    rem: bool,
    mv: Option<(PathBuf, String)>,
    changed: bool,
    new_lf: String,
    new_text: String,
    projected: bool,
    carrier_changed: bool,
    seen_after: Vec<(usize, usize)>,
    preview: String,
    diff: String,
    added: usize,
    removed: usize,
    /// Lines a replace removed that its new text does not contain; see [`dropped_report`].
    dropped: String,
    warnings: Vec<String>,
    /// Format-on-write changed the file after the edit; the texts above are the saved ones.
    formatted: bool,
}

fn mismatch_error(
    job: &Job,
    store: &mut EditStore,
    blocked: &[(usize, usize)],
    map: &[Option<usize>],
    authored: &[Edit],
) -> String {
    let all = hunks(map, job.cur.len());
    let touching: Vec<_> = all
        .iter()
        .filter(|&&(bs, be, _, _)| blocked.iter().any(|&(a, b)| bs <= b && a - 1 <= be))
        .copied()
        .collect();
    let chosen: Vec<_> = if touching.is_empty() {
        all.into_iter().take(3).collect()
    } else {
        touching.into_iter().take(3).collect()
    };
    let regions: Vec<(usize, usize)> = chosen.iter().map(|&(_, _, cs, ce)| (cs + 1, ce)).collect();
    let (rows, shown) = preview_rows(&job.cur, &regions, MISMATCH_CONTEXT, MISMATCH_MAX_ROWS);
    // Preserve only old witnesses whose exact rows survived, plus the complete rows displayed
    // below. A fresh tag must not force a reread of unrelated, already-observed targets.
    let prior = job.seen.flags(job.base.len());
    let mut flags = vec![false; job.cur.len()];
    for (base, current) in map.iter().enumerate() {
        if let Some(current) = current {
            flags[*current] = prior[base];
        }
    }
    let mut witnessed = Seen::from_ranges(&ranges_from_flags(&flags));
    for (first, last) in shown {
        witnessed.add(first, last);
    }
    let fresh = store.record(&job.abs, &job.cur_lf, &witnessed.0);
    let mut anchors = String::new();
    for edit in authored {
        let mut translated = [edit.clone()];
        if translate(&mut translated, map, job.cur.len()).is_ok() {
            let current = &translated[0];
            if edit.insert {
                anchors.push_str(&format!("gap {} -> {}\n", edit.lo, current.lo));
            } else {
                anchors.push_str(&format!(
                    "range {}-{} -> {}-{}\n",
                    edit.lo, edit.hi, current.lo, current.hi
                ));
            }
        }
    }
    if !anchors.is_empty() {
        anchors.insert_str(0, "Unchanged anchors (snapshot -> current):\n");
    }
    let spans: Vec<String> = blocked
        .iter()
        .map(|&(a, b)| {
            if a == b {
                a.to_string()
            } else {
                format!("{a}-{b}")
            }
        })
        .collect();
    format!(
        "{rel}#{tag}: the file changed since that snapshot and the edit touches changed lines (snapshot lines {spans}), so it cannot be re-anchored safely.\n\
         Current content near the change (fresh tag):\n[{rel}#{fresh}]\n{rows}{anchors}Re-issue the complete batch against [{rel}#{fresh}] using current line numbers. Nothing was written.",
        rel = job.rel,
        tag = job.tag,
        spans = spans.join(", "),
    )
}

/// Human-readable explanation of an unseen-lines refusal. This text carries no retry authority.
pub const UNSEEN_LINES_NOW_READ: &str =
    "All unread anchor lines are shown below and now count as read";

/// Show all unread anchor ranges together, without allowing the rejected patch to write.
/// Only complete, displayed rows become witnesses; oversized previews require an explicit read.
fn show_unseen(job: &mut Job, store: &mut EditStore, error: String) -> String {
    let ranges = Seen::from_ranges(&std::mem::take(&mut job.unseen)).0;
    if ranges.is_empty() {
        return error;
    }
    let Some(raw_revision) = store.snapshot(&job.abs, &job.tag).map(|s| s.raw_revision) else {
        return error;
    };
    if job.stale {
        return format!(
            "{}#{}: unread anchors refer to a stale snapshot. {}",
            job.rel,
            job.tag,
            reread_hint(job)
        );
    }
    let (rows, shown) = preview_rows(&job.cur, &ranges, 0, MISMATCH_MAX_ROWS);
    store.record_version(&job.abs, &job.cur_lf, raw_revision, &shown);
    let spans = ranges
        .iter()
        .map(|&(a, b)| {
            if a == b {
                a.to_string()
            } else {
                format!("{a}-{b}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    let displayed = Seen::from_ranges(&shown);
    let remaining: Vec<_> = ranges
        .iter()
        .flat_map(|&(a, b)| displayed.unseen_ranges(a, b))
        .collect();
    let next = if remaining.is_empty() {
        format!(
            "{UNSEEN_LINES_NOW_READ}; check them, then re-issue the edit against [{rel}#{tag}].",
            rel = job.rel,
            tag = job.tag
        )
    } else {
        let selector = read_selector(&remaining);
        format!(
            "Only complete lines shown below now count as read. Before retrying, read the remaining affected ranges: `{rel}:{selector}` (ranges use snapshot numbering).",
            rel = job.rel
        )
    };
    format!(
        "{rel}#{tag}: lines {spans} have not been shown by a read, so nothing was written. {next}\n[{rel}#{tag}]\n{rows}",
        rel = job.rel,
        tag = job.tag,
    )
}

/// Where to find the current content before retrying: its tag and the range to read. Uses the
/// same content tag that a read of the whole file returns, so the model needs no guessing.
fn reread_hint(job: &Job) -> String {
    let fresh = tag_of(&job.cur_lf);
    let lines = job.cur.len().max(1);
    let selector = if lines > 200 && !job.required.is_empty() {
        let windows: Vec<_> = job
            .required
            .iter()
            .map(|&(a, b)| {
                (
                    a.min(lines).saturating_sub(20).max(1),
                    b.saturating_add(20).min(lines),
                )
            })
            .collect();
        read_selector(&windows)
    } else {
        format!("1-{lines}")
    };
    format!(
        "Current content is [{rel}#{fresh}] ({lines} lines): read `{rel}:{selector}` and then retry against [{rel}#{fresh}].",
        rel = job.rel,
    )
}

fn finalize(job: &mut Job, store: &mut EditStore) -> Result<Prepared, String> {
    if job.rem {
        if !job.edits.is_empty() || job.mv.is_some() {
            return Err(format!(
                "{}: REM cannot be combined with other operations",
                job.rel
            ));
        }
        if job.stale {
            return Err(format!(
                "{}#{}: the file changed since that snapshot, so nothing was deleted. {}",
                job.rel,
                job.tag,
                reread_hint(job)
            ));
        }
        if !job.base.is_empty() {
            job.check_seen(1, job.base.len())?;
        }
        return Ok(Prepared {
            abs: job.abs.clone(),
            original: job.original.clone(),
            rel: job.rel.clone(),
            rem: true,
            mv: None,
            changed: true,
            new_lf: String::new(),
            new_text: String::new(),
            projected: job.raw_revision.is_some(),
            carrier_changed: false,
            seen_after: Vec::new(),
            preview: String::new(),
            diff: super::diff::preview(&job.cur_lf, ""),
            added: 0,
            removed: job.cur.len(),
            dropped: String::new(),
            warnings: std::mem::take(&mut job.warnings),
            formatted: false,
        });
    }
    let mut edits = std::mem::take(&mut job.edits);
    let cur_seen: Vec<bool>;
    if job.stale {
        let map = line_map(&job.base, &job.cur).ok_or_else(|| {
            format!(
                "{}#{}: the file changed since that snapshot and is too large or too different to re-anchor, so nothing was written. {}",
                job.rel, job.tag, reread_hint(job)
            )
        })?;
        let authored = edits.clone();
        if let Err(blocked) = translate(&mut edits, &map, job.cur.len()) {
            return Err(mismatch_error(job, store, &blocked, &map, &authored));
        }
        if let Err(reason) = recovery::check(&job.abs, &job.base, &job.cur, &authored, &edits) {
            return Err(format!(
                "{}#{}: the file changed since that snapshot and re-anchoring the edit would likely misplace it ({reason}), so nothing was written. {}",
                job.rel,
                job.tag,
                reread_hint(job)
            ));
        }
        let base_flags = job.seen.flags(job.base.len());
        let mut flags = vec![false; job.cur.len()];
        for (bi, slot) in map.iter().enumerate() {
            if let Some(ci) = *slot {
                flags[ci] = base_flags[bi];
            }
        }
        cur_seen = flags;
        job.warnings.push(format!(
            "stale snapshot #{} rebased; unrelated concurrent changes preserved",
            job.tag,
        ));
    } else {
        cur_seen = job.seen.flags(job.cur.len());
    }
    check_overlap(&edits).map_err(|e| format!("{}#{}: {e}", job.rel, job.tag))?;
    let applied = apply_edits(&job.cur, &cur_seen, &edits);
    let trailing = job.cur_lf.ends_with('\n') || job.cur_lf.is_empty();
    let new_lf = join_lines(&applied.lines, trailing);
    let changed = new_lf != job.cur_lf;
    if changed && job.mixed && job.raw_revision.is_none() {
        job.warnings.push(format!(
            "{} had mixed line endings; unchanged lines kept their own endings and new lines use {}",
            job.rel,
            if job.crlf { "CRLF" } else { "LF" }
        ));
    }
    let desired = new_lf;
    if job.raw_revision.is_some() && job.enforce_seen {
        super::edit_source::structural_witness(
            &job.cur_lf,
            &cur_seen,
            &desired,
            &applied.seen,
            &job.abs,
        )?;
    }
    let persisted = if !changed {
        super::edit_source::Persisted {
            raw: job.original.text.clone(),
            projection: None,
        }
    } else {
        job.carrier
            .take()
            .ok_or("source carrier was already consumed")?
            .persist(None, &job.original.text, desired.clone(), &job.abs)?
    };
    let new_lf = persisted
        .projection
        .map_or(desired, |projection| projection.after);
    let new_text = persisted.raw;
    let canonical_lines = split_lines(&new_lf);
    // A warning may mean the saved rows differ from the ones sent, so they are shown in full.
    let render = if job.warnings.is_empty() && canonical_lines == applied.lines {
        preview_edit
    } else {
        preview_rows
    };
    let (preview, shown) = render(
        &canonical_lines,
        &applied.regions,
        PREVIEW_CONTEXT,
        PREVIEW_MAX_ROWS,
    );
    let mut seen = Seen::from_ranges(&ranges_from_flags(&applied.seen));
    for (a, b) in shown {
        seen.add(a, b);
    }
    let carrier_changed = job.mv.as_ref().is_some_and(|(dest, _)| {
        super::edit_source::notebook_path(&job.abs) != super::edit_source::notebook_path(dest)
    });
    Ok(Prepared {
        abs: job.abs.clone(),
        original: job.original.clone(),
        rel: job.rel.clone(),
        rem: false,
        mv: job.mv.take(),
        changed,
        diff: super::diff::preview(&job.cur_lf, &new_lf),
        new_lf,
        new_text,
        projected: job.raw_revision.is_some(),
        carrier_changed,
        seen_after: seen.0,
        preview,
        added: applied.added,
        removed: applied.removed,
        dropped: dropped_report(&job.cur, &edits),
        warnings: std::mem::take(&mut job.warnings),
        formatted: false,
    })
}

/// model can act on. Nothing is written unless the whole patch validated.
#[cfg(test)]
pub(crate) fn edit(ws: &Workspace, input: &str) -> Result<String, String> {
    edit_with(ws, input, true, &super::editing::Execution::default())
}
pub(crate) fn edit_with(
    ws: &Workspace,
    input: &str,
    commit: bool,
    execution: &super::editing::Execution<'_>,
) -> Result<String, String> {
    edit_output_with(ws, input, commit, execution).map(|output| output.text)
}

/// Preserve the complete transcript result while projecting only anchored lines to the model.
pub(crate) fn edit_output_with(
    ws: &Workspace,
    input: &str,
    commit: bool,
    execution: &super::editing::Execution<'_>,
) -> Result<crate::tools::ToolOutput, String> {
    ws.edit_settings.validate()?;
    let sections = parse_patch(input)?;
    let multi = sections.len() > 1;
    let mut block_anchors: HashMap<PathBuf, Vec<usize>> = HashMap::new();
    let mut resolved = Vec::with_capacity(sections.len());
    for sec in &sections {
        let abs = ws
            .resolve(&sec.path)
            .map_err(|e| format!("line {}: {e}", sec.line_no))?;
        for op in &sec.ops {
            let anchor = match &op.kind {
                OpKind::Put { anchor, .. } | OpKind::Cut { anchor, .. } => anchor,
            };
            if let Anchor::Block(line) | Anchor::AfterBlock(line) = anchor {
                block_anchors.entry(abs.clone()).or_default().push(*line);
            }
        }
        resolved.push((abs, sec));
    }
    // Acquire before reading current text, not after staging it. Cooperating writers then use
    // the same explicit-anchor recovery (and compact conflict preview) even when they race.
    // Models hold no lease while reading or thinking; only this tool call is serialized.
    let _lease = if commit {
        let mut paths: Vec<_> = resolved.iter().map(|(path, _)| path.clone()).collect();
        for (_, section) in &resolved {
            if let Some(destination) = &section.mv {
                paths.push(ws.resolve(destination)?);
            }
        }
        Some(super::document_transaction::Lease::acquire(paths)?)
    } else {
        None
    };
    let mut store = ws.store();
    if let Some(error) = embedded_section_error(ws, &store, &sections) {
        return Err(error);
    }
    let mut regs = Registers {
        named: store.named.clone(),
        ..Registers::default()
    };
    // Only publish names cut by this patch: the store lock is released before approval.
    let mut pending = HashSet::new();
    let mut jobs: Vec<Job> = Vec::new();
    let mut section_jobs = Vec::with_capacity(resolved.len());
    let mut errors = Vec::new();
    let mut failed_paths = HashSet::new();
    for (abs, sec) in &resolved {
        let ji = match jobs.iter().position(|j| j.abs == *abs) {
            Some(i) => {
                let job = &jobs[i];
                let tag = section_tag(sec, &store, abs, &job.rel, &job.cur_lf, job.raw_revision)?;
                if job.tag != tag {
                    return Err(format!(
                        "{}: sections for the same file must use the same tag (#{} and #{})",
                        job.rel, job.tag, tag
                    ));
                }
                i
            }
            None => {
                if failed_paths.contains(abs) {
                    continue;
                }
                let anchors = block_anchors.get(abs).map_or(&[][..], Vec::as_slice);
                match load_job(ws, &store, sec, abs.clone(), anchors) {
                    Ok(job) => jobs.push(job),
                    Err(error) => {
                        // An unknown tag must not hide unread anchors in other files.
                        failed_paths.insert(abs);
                        errors.push(error);
                        continue;
                    }
                }
                jobs.len() - 1
            }
        };
        jobs[ji].enforce_seen |= sec.tag.is_empty();
        section_jobs.push((ji, *sec));
    }

    // Validate every anchor before resolving registers or staging edits. Otherwise each retry
    // reveals just the next unread range (and a CUT can hide later blockers behind a register).
    let mut failures: Vec<Vec<String>> = vec![Vec::new(); jobs.len()];
    let mut unseen_failures: Vec<Option<String>> = vec![None; jobs.len()];
    for &(ji, sec) in &section_jobs {
        let job = &mut jobs[ji];
        for op in &sec.ops {
            let anchor = match &op.kind {
                OpKind::Put { anchor, .. } | OpKind::Cut { anchor, .. } => anchor,
            };
            let unseen_before = job.unseen.len();
            if let Err(error) = resolve_anchor(job, anchor) {
                let error = format!("line {}: {error}", op.line_no);
                if job.unseen.len() > unseen_before {
                    unseen_failures[ji].get_or_insert(error);
                } else {
                    failures[ji].push(error);
                }
            }
        }
        if sec.rem
            && !job.base.is_empty()
            && let Err(error) = job.check_seen(1, job.base.len())
        {
            unseen_failures[ji].get_or_insert(error);
        }
        job.warnings.clear(); // Actual execution emits fallback warnings once.
    }
    if !errors.is_empty()
        || failures.iter().any(|errors| !errors.is_empty())
        || unseen_failures.iter().any(Option::is_some)
        || jobs.iter().any(|job| job.unread_error.is_some())
    {
        // Mixed invalid/stale anchors must not become retry-ready merely because a preview
        // happened to reveal another operation's unread rows.
        let witness_only = errors.is_empty()
            && failures.iter().all(Vec::is_empty)
            && jobs.iter().all(|job| !job.stale);
        if witness_only {
            for job in &jobs {
                // An anchor-free MV still requires a current native source snapshot. Empty
                // ranges do not waive identity: validate_version_ranges checks that snapshot.
                crate::runtime::execution::native_edit_retry(EditStore::retry_requirement(
                    &job.abs,
                    &job.cur_lf,
                    job.raw_revision,
                    &job.required,
                ));
            }
        }
        for ((job, failures), unseen_failure) in jobs.iter_mut().zip(failures).zip(unseen_failures)
        {
            errors.extend(failures);
            if let Some(mut error) = job.unread_error.take() {
                let selector = read_selector(&job.required);
                if !selector.is_empty() {
                    error.push_str(&format!(". Read `{}:{selector}`.", job.rel));
                }
                errors.push(error);
            } else if let Some(error) = unseen_failure {
                errors.push(show_unseen(job, &mut store, error));
            }
        }
        return Err(errors.join("\n\n"));
    }

    // Registers persist across calls, so a `PUT @n` authored before this call's `CUT @n` would
    // silently paste the previous call's text. Refuse it instead.
    let batch_cuts: HashSet<&String> = resolved
        .iter()
        .flat_map(|(_, sec)| &sec.ops)
        .filter_map(|op| match &op.kind {
            OpKind::Cut { name: Some(n), .. } => Some(n),
            _ => None,
        })
        .collect();
    for &(ji, sec) in &section_jobs {
        if sec.tag.is_empty() {
            let job = &mut jobs[ji];
            job.warnings.push(format!(
                "line {}: repaired malformed header using the unchanged snapshot [{}#{}]",
                sec.line_no, job.rel, job.tag
            ));
        }
        if sec.rem {
            jobs[ji].rem = true;
        }
        if let Some(dest) = &sec.mv {
            let dest_abs = ws.resolve(dest).map_err(|e| format!("MV {dest}: {e}"))?;
            if dest_abs == jobs[ji].abs {
                return Err(format!("MV {dest}: destination is the source file"));
            }
            if dest_abs == ws.root() || dest_abs.is_dir() {
                return Err(format!("MV {dest}: destination is a directory"));
            }
            if jobs[ji].mv.is_some() {
                return Err(format!("{}: only one MV per file", jobs[ji].rel));
            }
            let dest_rel = super::edit_source::display_path(ws.rel(&dest_abs));
            jobs[ji].mv = Some((dest_abs, dest_rel));
        }
        for op in &sec.ops {
            let job = &mut jobs[ji];
            let located = |e: String| format!("line {}: {e}", op.line_no);
            match &op.kind {
                OpKind::Put { anchor, src } => {
                    let lines = match src {
                        Src::Body(body) => body.clone(),
                        Src::Register(Some(n))
                            if batch_cuts.contains(n) && !pending.contains(n) =>
                        {
                            return Err(located(format!(
                                "`PUT @{n}` comes before the `CUT ... @{n}` that fills it in this call; put the CUT section first"
                            )));
                        }
                        Src::Register(name) => regs.get(name).map_err(located)?,
                    };
                    if op.missing_colon {
                        job.warnings.push(format!(
                            "line {}: inferred missing `:` after `PUT` target before body rows",
                            op.line_no
                        ));
                    }
                    if op.bare > 0 {
                        job.warnings.push(format!("line {}: {} body row(s) had no `+` prefix and were taken as content; check the diff, and start every body row with `+` (a lone `+` for a blank line)", op.line_no, op.bare));
                    }
                    match resolve_anchor(job, anchor)
                        .map_err(|e| show_unseen(job, &mut store, e))
                        .map_err(located)?
                    {
                        Resolved::Replace(a, b) => job.edits.push(Edit {
                            lo: a,
                            hi: b,
                            insert: false,
                            lines,
                        }),
                        Resolved::Insert(g) => job.edits.push(Edit {
                            lo: g,
                            hi: g,
                            insert: true,
                            lines,
                        }),
                    }
                }
                OpKind::Cut { anchor, name } => {
                    let Resolved::Replace(a, b) = resolve_anchor(job, anchor)
                        .map_err(|e| show_unseen(job, &mut store, e))
                        .map_err(located)?
                    else {
                        return Err(located("CUT takes N.=M or N*".to_owned()));
                    };
                    let captured: Vec<String> = job.base[a - 1..b].to_vec();
                    match name {
                        Some(n) => {
                            regs.named.insert(n.clone(), captured);
                            pending.insert(n);
                        }
                        None => regs.anon = Some(captured),
                    }
                    job.edits.push(Edit {
                        lo: a,
                        hi: b,
                        insert: false,
                        lines: Vec::new(),
                    });
                }
            }
        }
    }

    let mut prepared = Vec::with_capacity(jobs.len());
    let mut conflicts = Vec::new();
    for job in jobs.iter_mut() {
        match finalize(job, &mut store) {
            Ok(proposal) => prepared.push(proposal),
            Err(error) => conflicts.push(error),
        }
    }
    if !conflicts.is_empty() {
        return Err(format!(
            "Nothing was written; repair the rejected batch.\n{}",
            conflicts.join("\n\n")
        ));
    }

    // No-op handling: exact witnessed desired-state replacements are safe to skip in single- or
    // multi-file batches; stale, unseen or non-exact no-ops still reject the whole batch.
    let noop_indices: Vec<usize> = prepared
        .iter()
        .enumerate()
        .filter(|(_, p)| !p.changed && p.mv.is_none())
        .map(|(i, _)| i)
        .collect();
    let is_exact_witnessed_noop = |job_idx: usize| -> bool {
        let job = &jobs[job_idx];
        let mut has_ops = false;
        !job.stale
            && job.enforce_seen
            && section_jobs
                .iter()
                .filter(|&&(ji, _)| ji == job_idx)
                .all(|&(_, section)| {
                    if section.ops.is_empty() {
                        return false;
                    }
                    has_ops = true;
                    section.ops.iter().all(|op| match &op.kind {
                        OpKind::Put {
                            anchor: Anchor::Range(a, b),
                            src: Src::Body(body),
                        } => job.base.get(a - 1..*b) == Some(body.as_slice()),
                        _ => false,
                    })
                })
            && has_ops
    };
    if !noop_indices.is_empty() {
        let invalid: Vec<&str> = noop_indices
            .iter()
            .copied()
            .filter(|&i| !is_exact_witnessed_noop(i))
            .map(|i| prepared[i].rel.as_str())
            .collect();
        if !invalid.is_empty() {
            execution.mark_no_change();
            if multi {
                return Err(format!(
                    "{} would not change anything and is not an exact witnessed desired-state replacement; nothing was written",
                    invalid.join(", ")
                ));
            }
            return Err(
                "unchanged edit is not an exact witnessed desired-state replacement; nothing was written"
                    .into(),
            );
        }
        if noop_indices.len() == prepared.len() {
            execution.mark_no_change();
            if !multi {
                let satisfied = super::edit_transaction::Change::existing(
                    prepared[0].abs.clone(),
                    prepared[0].original.clone(),
                    None,
                );
                drop(store);
                return super::editing::finish_prepared(
                    ws,
                    super::editing::PreparedEdit::AlreadyApplied(Box::new(satisfied)),
                    commit,
                    execution,
                )
                .or_else(super::editing::prepare_error_output);
            }
            let targets: Vec<PathBuf> = prepared.iter().map(|p| p.abs.clone()).collect();
            let rels: Vec<String> = prepared.iter().map(|p| p.rel.clone()).collect();
            let originals: Vec<(PathBuf, String, String)> = prepared
                .iter()
                .map(|p| (p.abs.clone(), p.rel.clone(), p.original.text.clone()))
                .collect();
            drop(store);
            let _lease = super::document_transaction::Lease::acquire(targets)?;
            for (abs, rel, before) in &originals {
                execution.check_cancel()?;
                let current = super::edit_transaction::read(ws, abs)?;
                if current.as_ref().map(|source| source.text.as_str()) != Some(before.as_str()) {
                    return Err(format!(
                        "{rel} changed while validating the satisfied edit; nothing was written"
                    ));
                }
                super::editing::generated_guard(ws, abs, Some(before.as_str()))?;
            }
            execution.check_cancel()?;
            let message = format!(
                "{}Already applied: {} have the witnessed requested content. Nothing was written.",
                if commit { "" } else { "Preview only; " },
                rels.join(", "),
            );
            return Ok(super::editing::with_outcome(
                crate::tools::ToolOutput::ok(message),
                super::editing::EditOutcome::AlreadyApplied,
            ));
        }
    }

    // Destination / size checks before any mutation.
    for p in &prepared {
        if p.new_text.len() as u64 > MAX_FILE {
            return Err(format!(
                "{}: the edited file would exceed {MAX_FILE} bytes",
                p.rel
            ));
        }
    }
    let mut targets: Vec<&Path> = Vec::new();
    for p in &prepared {
        let target: &Path = p.mv.as_ref().map_or(p.abs.as_path(), |(d, _)| d.as_path());
        if targets.contains(&target)
            || (p.mv.is_some()
                && prepared
                    .iter()
                    .any(|o| o.abs == target && !std::ptr::eq(o, p)))
        {
            return Err(format!(
                "{}: two operations in this patch write the same file",
                ws.rel(target)
            ));
        }
        targets.push(target);
    }
    drop(store); // Never hold edit state while awaiting current-owner model repair/approval.
    let mut warnings = Vec::new();
    let mut records = Vec::new();
    let mut changes = Vec::new();
    let mut coach = super::syntax::Coach::new(execution.repair);
    for p in &mut prepared {
        if !p.changed && p.mv.is_none() {
            continue;
        }
        execution.check_cancel()?;
        let target =
            p.mv.as_ref()
                .map_or(p.abs.as_path(), |(path, _)| path.as_path());
        super::editing::generated_guard(
            ws,
            target,
            if p.mv.is_none() {
                Some(&p.original.text)
            } else {
                None
            },
        )?;
        if !p.rem && commit && !p.projected && !p.carrier_changed {
            let proposed_flags =
                Seen::from_ranges(&p.seen_after).flags(split_lines(&p.new_lf).len());
            let carrier = super::edit_source::Source::plain(&p.original.text);
            let source = super::syntax::prepare_edit(
                ws,
                target,
                &carrier.text,
                &p.new_lf,
                Some(&proposed_flags),
                &mut coach,
                execution.syntax,
            )?;
            if source.text != p.new_lf {
                let repaired = if source.text.contains("\r\n") {
                    source.text.replace("\r\n", "\n")
                } else {
                    source.text
                };
                let flags = transition_flags(&p.new_lf, &repaired, &proposed_flags);
                p.diff = super::diff::preview(&carrier.text, &repaired);
                p.new_text = carrier.persist(repaired.clone(), target)?.raw;
                p.new_lf = repaired;
                p.seen_after = ranges_from_flags(&flags);
                p.preview = String::new(); // Original-numbering preview no longer describes a repaired file.
            }
            warnings.extend(source.warnings);
            if let Some(record) = source.blackbox {
                records.push(record);
            }
        }
        if !p.rem && p.mv.is_none() && p.new_text == p.original.text {
            execution.mark_no_change();
            return Err(format!(
                "{} has no change after parse repair; nothing was written",
                p.rel
            ));
        }
        if p.rem {
            changes.push(super::edit_transaction::Change::existing(
                p.abs.clone(),
                p.original.clone(),
                None,
            ));
        } else if let Some((dest, _)) = &p.mv {
            let mut destination =
                super::edit_transaction::Change::load(ws, dest.clone(), Some(p.new_text.clone()))?;
            if destination.before.is_some() {
                return Err(format!(
                    "{} already exists; MV never clobbers a destination",
                    ws.rel(dest)
                ));
            }
            super::edit_transaction::inherit_permissions(&mut destination, &p.original);
            changes.push(destination);
            changes.push(super::edit_transaction::Change::existing(
                p.abs.clone(),
                p.original.clone(),
                None,
            ));
        } else {
            changes.push(super::edit_transaction::Change::existing(
                p.abs.clone(),
                p.original.clone(),
                Some(p.new_text.clone()),
            ));
        }
        if (p.projected || p.carrier_changed)
            && let Some(change) = changes
                .iter_mut()
                .rev()
                .find(|change| change.path == target)
        {
            change.exact = true;
        }
    }
    if commit {
        execution.authorize(
            &changes
                .iter()
                .map(|change| change.path.clone())
                .collect::<Vec<_>>(),
        )?;
        let committed = super::edit_transaction::commit_published(
            ws,
            &changes,
            crate::tools::code::lsp::WriteOrigin::Edit,
        )?;
        warnings.extend(committed.warnings);
        let mut formatted: HashMap<PathBuf, String> = committed.formatted.into_iter().collect();
        let mut store = ws.store();
        for p in &mut prepared {
            if !p.changed && p.mv.is_none() {
                continue;
            }
            if p.rem {
                store.forget(&p.abs);
            } else {
                let target = if let Some((dest, _)) = &p.mv {
                    store.forget(&p.abs);
                    dest
                } else {
                    &p.abs
                };
                if p.carrier_changed {
                    store.forget(target);
                } else {
                    store.record_version(
                        target,
                        &p.new_lf,
                        if p.projected {
                            Some(super::edit_source::revision(&p.new_text))
                        } else {
                            None
                        },
                        &p.seen_after,
                    );
                }
                // Describe the text format-on-write finally saved, not the one proposed.
                if let Some(text) = formatted.remove(target) {
                    store.record_rewrite(target, &p.new_text, &text);
                    p.diff = super::diff::preview(&p.original.text, &text);
                    (p.added, p.removed) = super::diff::line_counts(&p.original.text, &text);
                    p.new_lf = normalize(&text);
                    p.new_text = text;
                    p.preview = String::new();
                    p.formatted = true;
                }
            }
        }
        for name in pending {
            if let Some((key, lines)) = regs.named.remove_entry(name) {
                store.named.insert(key, lines);
            }
        }
        drop(store);
        for record in records {
            if let Err(error) = super::syntax::record_blackbox(ws, &record) {
                warnings.push(format!(
                    "Edit committed, but parse-regression recording failed: {error}"
                ));
            }
        }
    }
    let mut out = prepared
        .iter()
        .map(|p| describe(p, true))
        .collect::<Vec<_>>()
        .join("\n");
    let mut model = prepared
        .iter()
        .map(|p| describe(p, false))
        .collect::<Vec<_>>()
        .join("\n");
    for p in &prepared {
        warnings.extend(p.warnings.iter().map(|w| format!("{}: {w}", p.rel)));
    }
    let append_current_hint = commit
        && prepared
            .iter()
            .any(|p| (p.changed || p.mv.is_some()) && !p.rem && !p.carrier_changed && !p.formatted);
    for p in prepared.iter().filter(|p| p.formatted) {
        warnings.push(format!(
            "{}: format-on-write then changed this file; the header and diff describe the saved text. Read lines the formatter changed before editing them",
            p.rel
        ));
    }
    for text in [&mut out, &mut model] {
        if !commit {
            text.insert_str(0, "Preview only; no files modified.\n");
        }
        if append_current_hint {
            text.push_str("\nFile state is current in your context; no need to read it back.");
        }
        if !warnings.is_empty() {
            text.push_str("\nWarnings:\n");
            for warning in &warnings {
                text.push_str(&format!("- {warning}\n"));
            }
        }
    }
    let mut output = crate::tools::surface::outcome::edit_projection(out, model);
    // Each file's totals, for clients: the diff's header counts the whole change even when its
    // hunks were cut short.
    let line_counts: Vec<_> = prepared
        .iter()
        .filter(|p| p.changed && !p.carrier_changed)
        .filter_map(|p| {
            let counts = super::diff::preview_counts(&p.diff)?;
            Some(super::diff::line_count_entry(
                p.mv.as_ref().map_or(&p.abs, |(abs, _)| abs),
                counts,
            ))
        })
        .collect();
    if commit && !line_counts.is_empty() {
        output.data.get_or_insert_with(|| serde_json::json!({}))["line_counts"] =
            serde_json::json!(line_counts);
    }
    Ok(if commit {
        super::editing::with_outcome(output, super::editing::EditOutcome::Applied)
    } else {
        output
    })
}

fn describe(p: &Prepared, include_diff: bool) -> String {
    if p.rem {
        return format!("deleted {}{}", p.rel, p.diff);
    }
    if !p.changed && p.mv.is_none() {
        return format!(
            "[{}#{}]\nunchanged (already matched desired state; nothing written)\n",
            p.rel,
            tag_of(&p.new_lf)
        );
    }
    let target_rel = p.mv.as_ref().map_or(p.rel.as_str(), |(_, r)| r.as_str());
    let mut out = if p.carrier_changed {
        format!(
            "moved raw bytes to {target_rel}; carrier extension changed, read the destination before further edits.\n"
        )
    } else {
        format!(
            "[{target_rel}#{}]\n[Source raw SHA256:{}]\n{}",
            tag_of(&p.new_lf),
            super::edit_source::revision_hex(&p.new_text),
            if p.projected {
                "[Notebook cell-source projection]\n"
            } else {
                ""
            }
        )
    };
    match &p.mv {
        Some(_) => out.push_str(&format!(
            "moved from {} (+{} -{} lines)\n",
            p.rel, p.added, p.removed
        )),
        None => out.push_str(&format!("updated (+{} -{} lines)\n", p.added, p.removed)),
    }
    out.push_str(&p.dropped);
    out.push_str(&p.preview);
    // The model sees the numbered preview (fresh anchors) and the removed-lines report; the diff
    // repeats the same change, so it is kept for the UI unless it carries something the preview
    // cannot show: no preview at all, a line cut short, or a final-newline change. Rows the model
    // sent and got saved unchanged are named by range instead of repeated. A preview cut
    // after its row limit names the omitted count, and the region can be read.
    if include_diff
        || p.preview.is_empty()
        || p.preview.contains("[line truncated]")
        || p.diff.contains("[final newline ")
    {
        out.push_str(&p.diff);
    }
    out
}

// ------------------------------------------------------------------ read

/// Hashline-mode `read`; `path_text` and `sel` come from `select::split_target`.
/// Only the rows returned are recorded as seen, so edits anchored on any
/// other line are refused until that line has been read.
pub(crate) fn read(
    ws: &Workspace,
    path_text: &str,
    sel: &Selector,
    offset: usize,
    limit: usize,
    budget: usize,
) -> Result<String, String> {
    read_impl(
        ws,
        path_text,
        sel,
        offset,
        limit,
        budget,
        ReadPurpose::Exact,
    )
    .map(|(text, _)| text)
}

pub(in crate::tools) struct ReadInspection {
    pub requested_limit: Option<usize>,
    pub structural_context: bool,
    pub whole: bool,
}

pub(in crate::tools) fn read_selection(
    ws: &Workspace,
    path_text: &str,
    sel: &Selector,
    offset: usize,
    limit: usize,
    budget: usize,
    inspection: ReadInspection,
) -> Result<(String, Option<LineCoverage>), String> {
    read_impl(
        ws,
        path_text,
        sel,
        offset,
        limit,
        budget,
        ReadPurpose::Inspect(inspection),
    )
}

enum ReadPurpose<'a> {
    Exact,
    Navigation,
    FocusedNavigation {
        path: &'a Path,
        snapshot: &'a str,
        line: usize,
    },
    Inspect(ReadInspection),
}

/// Automatic navigation excerpts screen the exact same snapshot that is rendered and witnessed.
pub(crate) fn read_navigation(
    ws: &Workspace,
    path_text: &str,
    offset: usize,
    limit: usize,
    budget: usize,
) -> Result<String, String> {
    read_impl(
        ws,
        path_text,
        &Selector::default(),
        offset,
        limit,
        budget,
        ReadPurpose::Navigation,
    )
    .map(|(text, _)| text)
}

/// Use search coordinates only if this very read opens the same path and revision.
pub(crate) fn read_focused_navigation(
    ws: &Workspace,
    path_text: &str,
    expected: (&Path, &str, usize),
    offset: usize,
    limit: usize,
    budget: usize,
) -> Result<String, String> {
    let (path, snapshot, line) = expected;
    read_impl(
        ws,
        path_text,
        &Selector::default(),
        offset,
        limit,
        budget,
        ReadPurpose::FocusedNavigation {
            path,
            snapshot,
            line,
        },
    )
    .map(|(text, _)| text)
}

/// Smallest clipped first row worth showing when one line alone exceeds the read budget.
const MIN_CLIPPED_ROW: usize = 80;

fn read_impl(
    ws: &Workspace,
    path_text: &str,
    sel: &Selector,
    offset: usize,
    limit: usize,
    budget: usize,
    purpose: ReadPurpose<'_>,
) -> Result<(String, Option<LineCoverage>), String> {
    let screen = matches!(
        purpose,
        ReadPurpose::Navigation | ReadPurpose::FocusedNavigation { .. }
    );
    let abs = ws.resolve_read(path_text)?;
    if matches!(purpose, ReadPurpose::FocusedNavigation { path, .. } if path != abs) {
        return Err("selected source path changed since search".into());
    }
    let meta = fs::metadata(&abs).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("reading {path_text:?}: no such file or directory"),
        std::io::ErrorKind::PermissionDenied => format!("reading {path_text:?}: permission denied"),
        _ => format!("reading {path_text:?}: {e}"),
    })?;
    if screen && !meta.is_file() {
        return Err("automatic source excerpt requires a regular file".into());
    }
    if meta.is_dir() {
        return crate::tools::fs::files::list_dir(ws, &abs).map(|text| (text, None));
    }
    if sel.raw {
        return crate::tools::fs::files::read_plain(ws, path_text, sel, offset, limit, budget)
            .map(|text| (text, None));
    }
    let relative = ws.rel(&abs);
    let rel = super::edit_source::display_path(relative.clone());
    if meta.len() > MAX_FILE {
        return if sel.raw {
            crate::tools::fs::files::read_plain(ws, path_text, sel, offset, limit, budget)
                .map(|text| (text, None))
        } else {
            Err(format!(
                "{rel} is {} bytes, over the {MAX_FILE}-byte limit for anchored reads/edits; page it with `{rel}:raw:A-B` or use bash",
                meta.len()
            ))
        };
    }
    let raw_text = super::edit_transaction::read(ws, &abs)?
        .ok_or("read target disappeared")?
        .text;
    if matches!(purpose, ReadPurpose::FocusedNavigation { snapshot, .. } if snapshot != raw_text) {
        return Err("selected source revision changed since search".into());
    }
    if screen && crate::storage::memory::screen(&raw_text).is_err() {
        return Err("automatic source excerpt withheld by secret screening".into());
    }
    let source = if sel.raw {
        super::edit_source::Source::plain(&raw_text)
    } else {
        super::edit_source::Source::load(&abs, Some(&raw_text))?
    };
    let lf = &source.text;
    let lines = split_lines(lf);
    let len = lines.len();
    let row_limit = select::row_budget(budget);
    let (offset, limit) = if let ReadPurpose::FocusedNavigation { line, .. } = purpose {
        let end = offset.saturating_add(limit.saturating_sub(1));
        if line < offset || line > end.min(len) {
            return Err("selected match is outside the source excerpt".into());
        }
        // Context before the selected row is optional. Budget it backwards so that large
        // preceding rows cannot consume the entire excerpt before we reach the selected line.
        let mut remaining = row_limit;
        let mut start = line;
        for (index, body) in lines[offset - 1..line].iter().enumerate().rev() {
            let n = offset + index;
            let cost = body.len() + n.ilog10() as usize + 3; // digits, colon, newline
            let Some(left) = remaining.checked_sub(cost) else {
                break;
            };
            remaining = left;
            start = n;
        }
        (start, end - start + 1)
    } else {
        (offset, limit)
    };
    let spans = plan_spans(sel, offset, limit, len);

    let mut out = String::new();
    let mut shown: Vec<(usize, usize)> = Vec::new();
    let mut witnessed = Vec::new();
    let mut clipped_ranges = Vec::new();
    let mut stopped_at = None;
    let mut clipped = false;
    'spans: for span in &spans {
        let mut last = None;
        for n in span.start..=span.end {
            let (text, cut) = truncate_chars(lines[n - 1], MAX_READ_LINE);
            let suffix = if cut { " …[line truncated]" } else { "" };
            let prefix = if sel.raw {
                String::new()
            } else {
                format!("{n}:")
            };
            let row = format!("{prefix}{text}{suffix}\n");
            if out.len() + row.len() > row_limit {
                // A first row that alone exceeds the budget is clipped rather than dropped, so
                // the read never claims the range is empty. A clipped row is not an edit witness.
                const MARKER: &str = " …[line truncated]\n";
                let room = row_limit.saturating_sub(prefix.len() + MARKER.len());
                if out.is_empty() && room >= MIN_CLIPPED_ROW {
                    let end = text
                        .char_indices()
                        .map(|(index, c)| index + c.len_utf8())
                        .take_while(|end| *end <= room)
                        .last()
                        .unwrap_or(0);
                    out.push_str(&format!("{prefix}{}{MARKER}", &text[..end]));
                    shown.push((n, n));
                    select::push_line(&mut clipped_ranges, n);
                    clipped = true;
                    stopped_at = (n < len).then_some(n + 1);
                } else {
                    stopped_at = Some(n);
                    // Rows of this span already emitted still count as shown.
                    if let Some(end) = last {
                        shown.push((span.start, end));
                    }
                }
                break 'spans;
            }
            if last.is_none() && !shown.is_empty() && !sel.raw {
                out.push_str("…\n");
            }
            out.push_str(&row);
            if !cut {
                witnessed.push((n, n));
            } else {
                select::push_line(&mut clipped_ranges, n);
            }
            last = Some(n);
        }
        if let Some(end) = last {
            shown.push((span.start, end));
        }
    }
    if matches!(purpose, ReadPurpose::FocusedNavigation { line, .. }
        if !witnessed.contains(&(line, line)))
    {
        return Err("selected match does not fit as a complete source row".into());
    }
    let capped = stopped_at.is_some() || clipped;

    let next = stopped_at
        .and_then(|n| select::resume(&spans, n, len))
        .or_else(|| {
            spans
                .last()
                .filter(|s| s.bounded && s.end < len)
                .map(|s| format!("{}-", s.end + 1))
        });
    // The display footer predates typed coverage. Do not advertise its selector when it would
    // open a different literal file (or parse differently from this source's selector).
    let next = next.filter(|suffix| {
        relative == rel
            && ws.resolve_read(&relative).is_ok_and(|path| path == abs)
            && select::checked_continuation(ws, &relative, suffix).is_some()
    });
    let footer = select::footer(&rel, sel, &shown, len, next.as_deref(), capped);
    // Nothing fit at all: say why instead of claiming the range holds no lines.
    let empty = match stopped_at {
        Some(n) if shown.is_empty() => {
            format!("(line {n} does not fit the remaining output budget)")
        }
        _ => empty_read(len),
    };
    let source_sha256 = crate::hex(
        &source
            .raw_revision
            .unwrap_or_else(|| super::edit_source::revision(&raw_text)),
    );
    let tag = ws
        .store()
        .record_version(&abs, lf, source.raw_revision, &witnessed);
    let mut text = format!(
        "[{rel}#{tag}]\n[Source raw SHA256:{source_sha256}]\n{}",
        if source.raw_revision.is_some() {
            "[Notebook cell-source projection]\n"
        } else {
            ""
        }
    );
    if ws.edit_mode == crate::tools::EditMode::Hashline
        && matches!(&purpose, ReadPurpose::Inspect(inspect) if inspect.whole)
        && !out.is_empty()
        && let Some(shape) = crate::tools::fs::summary::data_shape(&abs, lf)
        && text.len() + shape.len() + out.len() + footer.len() <= budget
    {
        text.push_str(&shape);
    }
    if shown.is_empty() {
        text.push_str(&empty);
        text.push('\n');
    }
    text.push_str(&out);
    text.push_str(&footer);
    let coverage = if let ReadPurpose::Inspect(inspection) = purpose {
        let requested = select::requested_spans(sel, offset, inspection.requested_limit, len);
        let missing_ranges = select::missing_ranges(&requested, &shown);
        if !missing_ranges.is_empty() || !clipped_ranges.is_empty() {
            let count =
                |ranges: &[(usize, usize)]| ranges.iter().map(|&(a, b)| b - a + 1).sum::<usize>();
            // The footer's continuation already names the gap when it starts there.
            let first_unseen = missing_ranges
                .first()
                .filter(|(a, _)| {
                    !next
                        .as_deref()
                        .is_some_and(|next| next.starts_with(&format!("{a}-")))
                })
                .map_or_else(String::new, |&(a, b)| format!("; first unseen run {a}-{b}"));
            let note = format!(
                "{}{} requested rows not shown; {} clipped{first_unseen}]\n",
                select::PARTIAL_COVERAGE_PREFIX,
                count(&missing_ranges),
                count(&clipped_ranges),
            );
            if note.len() <= budget.saturating_sub(text.len()) {
                text.push_str(&note);
            }
        }
        let mut shown_ranges = Vec::new();
        for &(line, _) in &witnessed {
            select::push_line(&mut shown_ranges, line);
        }
        let context_shown = inspection.structural_context.then(|| {
            let context = read_context::render(
                &abs,
                lf,
                &shown_ranges,
                budget.saturating_sub(text.len()).min(768),
            );
            text.push_str(&context);
            !context.is_empty()
        });
        // A clean excerpt can still leave a one-row edit boundary unseen. Name the
        // exact read without widening the request or granting any extra witnesses.
        if ws.edit_mode == crate::tools::EditMode::Hashline
            && ws.edit_settings.enforce_seen_lines
            && missing_ranges.is_empty()
            && clipped_ranges.is_empty()
            && let &[(first, last)] = shown_ranges.as_slice()
            && (first > 1 || last < len)
        {
            let mut adjacent = Vec::new();
            if let Some(snapshot) = ws.store().snapshot(&abs, &tag) {
                for n in [first - 1, last + 1] {
                    if (1..=len).contains(&n) && snapshot.seen.first_unseen(n, n).is_some() {
                        adjacent.push((n, n));
                    }
                }
            }
            if !adjacent.is_empty()
                && let Some(target) =
                    select::checked_continuation(ws, path_text, &read_selector(&adjacent))
            {
                let hint = format!(
                    "[Insert: PUT <{first} or PUT >{last}. Before replacing/cutting unread neighbors, read `{target}`.]\n"
                );
                if hint.len() <= budget.saturating_sub(text.len()) {
                    text.push_str(&hint);
                }
            }
        }
        // At most one actionable step per kind. The receipt's range lists preserve the remaining
        // gaps; a caller can choose one follow-up without triggering another read implicitly.
        let mut steps = Vec::new();
        let next = missing_ranges.first().and_then(|&(a, b)| {
            let range = (a, b);
            let target = select::checked_continuation(ws, path_text, &format!("{a}-{b}"));
            steps.push(match &target {
                Some(path) => RecoveryStep::ContinueUnseen {
                    range,
                    args: RecoveryPath { path: path.clone() },
                },
                None => RecoveryStep::Unknown {
                    range,
                    reason: RecoveryUnknown::AmbiguousTarget,
                },
            });
            target
        });
        if let Some(&(line, _)) = clipped_ranges.first() {
            steps.push(if source.raw_revision.is_some() {
                // Projection row numbers do not identify raw file rows.
                RecoveryStep::Unknown {
                    range: (line, line),
                    reason: RecoveryUnknown::Projection,
                }
            } else {
                crate::tools::fs::files::exact_line_recovery(ws, path_text, &raw_text, line)
            });
        }
        let recovery = (!steps.is_empty()).then_some(ReadRecovery {
            retry_unchanged: false,
            steps,
        });
        let status = if recovery.is_none() {
            "complete"
        } else {
            "partial"
        };
        const MAX_RECEIPT_RANGES: usize = 32;
        let ranges_truncated = [
            requested.len(),
            shown_ranges.len(),
            clipped_ranges.len(),
            missing_ranges.len(),
        ]
        .into_iter()
        .any(|len| len > MAX_RECEIPT_RANGES);
        Some(LineCoverage {
            status,
            source_sha256,
            total_lines: len,
            requested_ranges: requested
                .iter()
                .take(MAX_RECEIPT_RANGES)
                .map(|s| (s.start, s.end))
                .collect(),
            shown_ranges: shown_ranges.into_iter().take(MAX_RECEIPT_RANGES).collect(),
            clipped_ranges: clipped_ranges
                .into_iter()
                .take(MAX_RECEIPT_RANGES)
                .collect(),
            missing_ranges: missing_ranges
                .into_iter()
                .take(MAX_RECEIPT_RANGES)
                .collect(),
            ranges_truncated,
            next,
            recovery,
            context_shown,
        })
    } else {
        None
    };
    Ok((text, coverage))
}

/// Restore authentic returned rows, not inferred content from a four-digit tag alone.
/// Every notebook witness additionally binds its own result's raw JSON SHA256.
type SeenFile = (bool, Vec<(usize, String)>, Option<[u8; 32]>, bool, bool);
/// Rows an edit result left out because the model had just sent them, by index into `found`.
/// They count only while the file still has the revision that result named.
type AuthoredRows = Vec<(usize, (usize, usize))>;
pub fn rehydrate<'a>(
    ws: &Workspace,
    results: impl IntoIterator<Item = (&'a str, &'a Value, &'a str)>,
) {
    fn header(ws: &Workspace, requested: &[PathBuf], line: &str) -> Option<(PathBuf, String)> {
        let (rel, tag) = line
            .strip_prefix('[')?
            .strip_suffix(']')?
            .rsplit_once('#')?;
        if rel.is_empty() || tag.len() != 4 || !tag.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let raw = ws.resolve(rel).ok().filter(|path| requested.contains(path));
        let decoded = serde_json::from_str::<String>(rel)
            .ok()
            .and_then(|path| ws.resolve(&path).ok())
            .filter(|path| requested.contains(path));
        let path = match (raw, decoded) {
            (Some(raw), Some(decoded)) if raw != decoded => return None,
            (Some(path), _) | (_, Some(path)) => path,
            _ => return None,
        };
        Some((path, tag.to_ascii_uppercase()))
    }
    let mut found: Vec<((PathBuf, String), SeenFile)> = Vec::new();
    let mut authored: AuthoredRows = Vec::new();
    let mut witness_bytes = 0;
    for (tool, args, text) in results {
        let requested = match tool {
            "read" => {
                // One target, or several (`paths`) whose sections each start with their own header.
                let inputs: Vec<&str> = match args["paths"].as_array() {
                    Some(paths) => paths.iter().filter_map(Value::as_str).collect(),
                    None => args["path"].as_str().into_iter().collect(),
                };
                let editable = |input: &str| -> Option<String> {
                    let (path, selector) = select::split_target(ws, input).ok()?;
                    if selector.raw {
                        return None;
                    }
                    let physical = ws.resolve(path).ok()?;
                    (physical.is_file()
                        && !crate::llm::images::is_image(&physical)
                        && (crate::tools::fs::documents::kind(path).is_none()
                            || super::edit_source::notebook_path(Path::new(path))))
                    .then(|| path.to_owned())
                };
                let editable: Vec<String> = inputs.into_iter().filter_map(editable).collect();
                if editable.is_empty() {
                    continue;
                }
                editable
            }
            "find" => crate::tools::code::navigation::source_targets(ws, args, text),
            "glob" => crate::tools::fs::search::glob_source_targets(ws, args, text),
            "grep" => crate::tools::fs::search::grep_source_targets(ws, args, text),
            "write" => {
                let Ok(paths) = crate::tools::fs::write::targets(args) else {
                    continue;
                };
                paths
            }
            "edit" => {
                let Ok(targets) = crate::tools::declared_edit_targets(args) else {
                    continue;
                };
                targets
            }
            _ => continue,
        };
        let requested = requested
            .iter()
            .map(|path| ws.resolve(path))
            .collect::<Result<Vec<_>, _>>();
        let Ok(mut requested) = requested else {
            continue;
        };
        requested.sort();
        requested.dedup();
        let mut current = None;
        let multiple = crate::tools::surface::families::is_file_search(tool)
            || (tool == "read" && args["paths"].is_array());
        if tool == "read"
            && !multiple
            && !text
                .lines()
                .find(|line| !line.trim().is_empty())
                .is_some_and(|line| header(ws, &requested, line).is_some())
        {
            continue;
        }
        for line in text.lines() {
            // `read_paths` separates targets with a blank line; a later section without an
            // editable header (a directory, an error) never extends the previous file's rows.
            if multiple && line.is_empty() {
                current = None;
                continue;
            }
            if let Some(key) = header(ws, &requested, line) {
                if found.len() < 512 {
                    found.push((
                        key,
                        (tool == "write", Vec::new(), None, false, tool == "edit"),
                    ));
                    current = Some(found.len() - 1);
                } else {
                    current = None;
                }
                continue;
            }
            let Some(entry) = current
                .and_then(|index| found.get_mut(index))
                .map(|(_, entry)| entry)
            else {
                continue;
            };
            if let Some(hex) = line
                .strip_prefix("[Source raw SHA256:")
                .and_then(|s| s.strip_suffix(']'))
            {
                entry.2 = super::edit_source::parse_revision(hex);
                continue;
            }
            if line == "[Notebook cell-source projection]" {
                entry.3 = true;
                continue;
            }
            if entry.4
                && let Some(index) = current
                && let Some(gap) = authored_gap(line)
                && entry.1.last().is_some_and(|(row, _)| row + 1 == gap.0)
            {
                authored.push((index, gap));
                continue;
            }
            if let Some((number, body)) = line.split_once(':')
                && number.bytes().all(|b| b.is_ascii_digit())
                && let Ok(number) = number.parse::<usize>()
                && entry.1.len() < 32_768
                && body.len() <= 32 * 1024 * 1024usize - witness_bytes
            {
                witness_bytes += body.len();
                entry.1.push((number, body.to_owned()));
            }
        }
    }
    let mut store = ws.store();
    for (index, ((abs, tag), (whole, rows, raw_revision, projected, edit_result))) in
        found.into_iter().enumerate()
    {
        // Legacy edit headers had no physical request/path-encoding version proof.
        if edit_result && raw_revision.is_none() {
            continue;
        }
        let Ok(Some(raw)) = super::edit_transaction::read(ws, &abs) else {
            continue;
        };
        if raw_revision.is_some_and(|digest| digest != super::edit_source::revision(&raw.text)) {
            continue;
        }
        if projected && raw_revision.is_none() {
            continue;
        }
        let source = if projected {
            let Ok(source) = super::edit_source::Source::load(&abs, Some(&raw.text)) else {
                continue;
            };
            source
        } else {
            super::edit_source::Source::plain(&raw.text)
        };
        if tag_of(&source.text) != tag {
            continue;
        }
        let lines = split_lines(&source.text);
        let witnessed: Vec<(usize, usize)> = if whole && !projected && raw_revision.is_some() {
            vec![(1, lines.len())]
        } else {
            // Edit results without a revision were skipped above, so these rows are unchanged.
            let gaps = authored
                .iter()
                .filter(|(owner, (_, last))| *owner == index && *last <= lines.len())
                .map(|&(_, gap)| gap);
            rows.into_iter()
                .filter_map(|(number, body)| {
                    number
                        .checked_sub(1)
                        .filter(|index| lines.get(*index).is_some_and(|line| *line == body))
                        .map(|_| (number, number))
                })
                .chain(gaps)
                .collect()
        };
        if !witnessed.is_empty() {
            store.record_version(&abs, &source.text, source.raw_revision, &witnessed);
        }
    }
}

/// Used by `tools::dispatch` to read the `input` argument.
pub(crate) fn input_arg(args: &Value) -> Result<&str, String> {
    match args.get("input") {
        Some(Value::String(text)) => Ok(text),
        None | Some(Value::Null) => {
            Err("missing required argument \"input\" (the hashline patch text)".to_owned())
        }
        Some(_) => Err("argument \"input\" must be a string".to_owned()),
    }
}

// Advisory polling shares snapshots, but never publishes source or seen-line witnesses.
const OBSERVATION_FILES: usize = 64;
const OBSERVATION_BYTES: usize = 4 * 1024 * 1024;
const OBSERVATION_FILE_BYTES: usize = 256 * 1024;
const OBSERVATION_NOTICES: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
enum DiskObservation {
    Content([u8; 32]),
    Unavailable(std::io::ErrorKind),
}

/// Only invalidate context whose witnessed ranges no longer survive as contiguous text.
/// Shifts outside those ranges are handled by edit's snapshot-coordinate translation.
fn invalidates_seen(before: &str, after: &str, seen: &Seen) -> bool {
    let base: Vec<String> = split_lines(before).into_iter().map(str::to_owned).collect();
    let current: Vec<String> = split_lines(after).into_iter().map(str::to_owned).collect();
    let Some(map) = line_map(&base, &current) else {
        return true;
    };
    let mut anchors: Vec<_> = seen
        .0
        .iter()
        .map(|&(lo, hi)| Edit {
            lo,
            hi,
            insert: false,
            lines: Vec::new(),
        })
        .collect();
    translate(&mut anchors, &map, current.len()).is_err()
}

fn is_ephemeral_observation_path(relative: &Path) -> bool {
    relative
        .components()
        .any(|component| matches!(component.as_os_str().to_str(), Some(".tmp" | ".dial-tmp")))
}

fn observe_disk_file(
    ws: &Workspace,
    relative: &Path,
    expected: [u8; 32],
    before: &str,
    seen: &Seen,
    remaining: &mut usize,
) -> Option<DiskObservation> {
    use std::io::Read;

    let observed = (|| -> std::io::Result<Option<DiskObservation>> {
        let file = crate::platform::fs::open_beneath(ws.root(), relative, false)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.len() > OBSERVATION_FILE_BYTES as u64 {
            return Ok(None);
        }
        // The extra byte detects growth after metadata without unbounded allocation/I/O.
        let limit = (OBSERVATION_FILE_BYTES + 1).min(*remaining);
        let mut bytes = Vec::new();
        let read = file.take(limit as u64).read_to_end(&mut bytes);
        *remaining -= bytes.len();
        read?;
        if bytes.len() > OBSERVATION_FILE_BYTES
            || bytes.len() < metadata.len() as usize
            || (bytes.len() == limit && limit <= OBSERVATION_FILE_BYTES)
        {
            return Ok(None);
        }
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidData))?;
        let normalized = normalize(text);
        let digest = Sha256::digest(normalized.as_bytes()).into();
        Ok(Some(DiskObservation::Content(
            if digest == expected || invalidates_seen(before, &normalized, seen) {
                digest
            } else {
                expected
            },
        )))
    })();
    match observed {
        Ok(Some(observed)) => Some(observed),
        Ok(None) => None,
        Err(error) => Some(DiskObservation::Unavailable(error.kind())),
    }
}

struct CommandObservationEntry {
    path: PathBuf,
    expected: [u8; 32],
    observation_id: u64,
    before: std::sync::Arc<str>,
    seen: Seen,
    pre: DiskObservation,
}

/// Pre-command observation state for previously read files that a local shell command references.
#[derive(Default)]
pub(crate) struct CommandObservationSnapshot {
    entries: Vec<CommandObservationEntry>,
}

fn command_references_path(ws_root: &Path, cwd: &Path, path: &Path, command: &str) -> bool {
    if let Ok(rel_cwd) = path.strip_prefix(cwd)
        && let Some(text) = rel_cwd.to_str()
        && !text.is_empty()
        && command.contains(text)
    {
        return true;
    }
    if let Ok(rel_root) = path.strip_prefix(ws_root)
        && let Some(text) = rel_root.to_str()
        && !text.is_empty()
        && command.contains(text)
    {
        return true;
    }
    if path.starts_with(cwd) {
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && !name.is_empty()
            && command.contains(name)
        {
            return true;
        }
        if let Some(parent) = path
            .parent()
            .filter(|parent| *parent != cwd && *parent != ws_root)
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str())
            && !parent.is_empty()
            && command.contains(parent)
        {
            return true;
        }
    }
    false
}

/// Captures pre-command disk state for previously observed files referenced by `command` so
/// self-caused shell writes do not later emit spurious peer-change notices.
pub(crate) fn snapshot_command_observations(
    ws: &Workspace,
    cwd: &Path,
    command: &str,
) -> CommandObservationSnapshot {
    snapshot_observations(ws, |path| {
        command_references_path(ws.root(), cwd, path, command)
    })
}

/// Python's audit hints are untrusted. Intersect with already witnessed paths, never
/// open a supplied name, and tie the hint to the host's end-of-cell content digest.
pub(crate) fn note_eval_write_intent(ws: &Workspace, paths: &[Value]) {
    let paths: HashSet<_> = paths
        .iter()
        .take(OBSERVATION_FILES)
        .filter_map(Value::as_str)
        .filter(|p| p.len() <= 4096)
        .map(Path::new)
        .collect();
    let snapshot = snapshot_observations(ws, |path| paths.contains(path));
    let mut store = ws.store();
    for entry in snapshot.entries {
        if let DiskObservation::Content(digest) = entry.pre
            && digest != entry.expected
            && store
                .files
                .get(&entry.path)
                .and_then(|s| s.last())
                .is_some_and(|s| s.observation_id == entry.observation_id)
        {
            store.eval_write_hints.insert(entry.path, digest);
        }
    }
}

fn snapshot_observations(
    ws: &Workspace,
    includes: impl Fn(&Path) -> bool,
) -> CommandObservationSnapshot {
    use std::time::{Duration, Instant};

    let started = Instant::now();
    let candidates = {
        let store = ws.store();
        let mut out = Vec::new();
        for path in store.lru.iter().rev().take(OBSERVATION_FILES) {
            let Ok(relative) = path.strip_prefix(ws.root()) else {
                continue;
            };
            if is_ephemeral_observation_path(relative) || !includes(path) {
                continue;
            }
            let Some(snapshot) = store.files.get(path).and_then(|s| s.last()) else {
                continue;
            };
            if snapshot.raw_revision.is_some()
                || ext_of(path) == "ipynb"
                || snapshot.text.len() > OBSERVATION_FILE_BYTES
                || snapshot.seen.0.is_empty()
            {
                continue;
            }
            out.push((
                path.clone(),
                snapshot.digest,
                snapshot.observation_id,
                snapshot.text.clone(),
                snapshot.seen.clone(),
            ));
        }
        out
    };
    let mut remaining = OBSERVATION_BYTES;
    let mut entries = Vec::new();
    for (path, expected, id, before, seen) in candidates {
        if remaining == 0 || started.elapsed() >= Duration::from_millis(25) {
            break;
        }
        let Ok(relative) = path.strip_prefix(ws.root()) else {
            continue;
        };
        if ws.is_protected(&path) || ws.resolve(&path.to_string_lossy()).is_err() {
            continue;
        }
        let Some(pre) = observe_disk_file(ws, relative, expected, &before, &seen, &mut remaining)
        else {
            continue;
        };
        entries.push(CommandObservationEntry {
            path,
            expected,
            observation_id: id,
            before,
            seen,
            pre,
        });
    }
    CommandObservationSnapshot { entries }
}

/// Records post-command disk observations for files whose state changed during this session's
/// own shell command. Never updates edit witnesses (`store.files`), so stale edits still fail.
pub(crate) fn acknowledge_command_observations(
    ws: &Workspace,
    snapshot: &CommandObservationSnapshot,
) {
    use std::time::{Duration, Instant};

    if snapshot.entries.is_empty() {
        return;
    }
    let started = Instant::now();
    let mut remaining = OBSERVATION_BYTES;
    for entry in &snapshot.entries {
        if remaining == 0 || started.elapsed() >= Duration::from_millis(25) {
            break;
        }
        let Ok(relative) = entry.path.strip_prefix(ws.root()) else {
            continue;
        };
        if ws.is_protected(&entry.path) || ws.resolve(&entry.path.to_string_lossy()).is_err() {
            continue;
        }
        let Some(after) = observe_disk_file(
            ws,
            relative,
            entry.expected,
            &entry.before,
            &entry.seen,
            &mut remaining,
        ) else {
            continue;
        };
        if after == entry.pre {
            continue;
        }
        let mut store = ws.store();
        if store
            .files
            .get(&entry.path)
            .and_then(|s| s.last())
            .map(|s| s.observation_id)
            != Some(entry.observation_id)
        {
            continue;
        }
        if after == DiskObservation::Content(entry.expected) {
            store.observations.remove(&entry.path);
        } else {
            store.observations.insert(entry.path.clone(), after);
        }
    }
}

/// Advisory only: a matching write attempt cannot rule out a concurrent writer.
#[derive(Debug)]
pub struct ChangedObservation {
    pub path: String,
    pub eval_write_attempt: bool,
}

pub(crate) fn changed_observations(ws: &Workspace) -> Vec<ChangedObservation> {
    use std::time::{Duration, Instant};

    let started = Instant::now();
    let candidates = {
        let mut store = ws.store();
        let len = store.lru.len();
        let start = store.observation_cursor;
        if len != 0 {
            store.observation_cursor = (start + 1) % len;
        }
        let mut candidates = Vec::new();
        for offset in 0..len.min(OBSERVATION_FILES) {
            let index = (start + offset) % len;
            let path = &store.lru[index];
            let Some(snapshot) = store.files.get(path).and_then(|s| s.last()) else {
                continue;
            };
            // Notebook snapshots are source projections, not native text on disk.
            if snapshot.raw_revision.is_some()
                || ext_of(path) == "ipynb"
                || snapshot.text.len() > OBSERVATION_FILE_BYTES
                || snapshot.seen.0.is_empty()
            {
                continue;
            }
            candidates.push((
                path.clone(),
                snapshot.digest,
                snapshot.observation_id,
                snapshot.text.clone(),
                snapshot.seen.clone(),
            ));
        }
        candidates
    };
    let mut remaining = OBSERVATION_BYTES;
    let mut notices = Vec::new();
    for (path, expected, id, before, seen) in candidates {
        if notices.len() >= OBSERVATION_NOTICES
            || remaining == 0
            || started.elapsed() >= Duration::from_millis(50)
        {
            break;
        }
        {
            let mut store = ws.store();
            if let Some(index) = store.lru.iter().position(|p| p == &path) {
                store.observation_cursor = (index + 1) % store.lru.len();
            }
        }
        let Ok(relative) = path.strip_prefix(ws.root()) else {
            continue;
        };
        if is_ephemeral_observation_path(relative) {
            continue;
        }
        // Revalidate policy before opening; no returned name or source for private paths.
        if ws.is_protected(&path) || ws.resolve(&path.to_string_lossy()).is_err() {
            continue;
        }
        let Some(observed) =
            observe_disk_file(ws, relative, expected, &before, &seen, &mut remaining)
        else {
            continue;
        };
        let mut store = ws.store();
        // A concurrent native read/edit supersedes this poll, even for identical text.
        if store
            .files
            .get(&path)
            .and_then(|s| s.last())
            .map(|s| s.observation_id)
            != Some(id)
        {
            continue;
        }
        let hint = store.eval_write_hints.remove(&path);
        if observed == DiskObservation::Content(expected) {
            store.observations.remove(&path);
        } else if store.observations.get(&path) != Some(&observed) {
            notices.push(ChangedObservation {
                path: relative.to_string_lossy().into_owned(),
                eval_write_attempt: hint
                    .is_some_and(|digest| observed == DiskObservation::Content(digest)),
            });
            store.observations.insert(path, observed);
        }
    }
    notices
}

#[cfg(test)]
mod observation_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod collaboration_tests;
