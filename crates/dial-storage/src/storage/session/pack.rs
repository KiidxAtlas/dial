//! Portable session archives (`dial session pack` / `unpack`, `/pack`).
//!
//! An archive is a zip holding a `manifest.json` plus the session journal verbatim, its side-thread
//! and stream-journal companions, child transcripts, and every artifact blob the journal references,
//! each named by its SHA-256. The member grammar is fixed: nothing outside it is admitted. Unpacking
//! stages and verifies every member against the manifest before anything is installed, refuses to
//! overwrite any existing file, and rolls back what it created on installation failures. A transfer
//! ledger failure after possible publication retains the installed destination for recovery.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::migrate::{CURRENT_SCHEMA_VERSION, header_version};
use super::{Session, artifact_root, read_bounded_line, transfers, valid_id};
use crate::config::paths::Layout;
use crate::platform::fs as platform_fs;
use crate::storage::artifact::ArtifactStore;
use crate::storage::artifact::transfer::collect_references;
use crate::storage::{side_thread, subagent};

/// Archive format name recorded in the manifest.
pub const FORMAT: &str = "dial-session-pack";
/// Archive format version this Dial writes and reads.
pub const PACK_VERSION: u32 = 1;

const MANIFEST: &str = "manifest.json";
const SESSION_MEMBER: &str = "session.jsonl";
const SIDE_MEMBER: &str = "side.json";
const STREAM_MEMBER: &str = "stream.journal";
const SUBAGENT_PREFIX: &str = "subagents/";
const ARTIFACT_PREFIX: &str = "artifacts/";

/// Size ceilings. Pack and unpack both enforce them; the defaults bound a hostile archive's disk use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Largest single member, in bytes.
    pub member_bytes: u64,
    /// Largest sum of member bytes.
    pub total_bytes: u64,
    /// Largest member count, including the manifest.
    pub members: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            member_bytes: 512 << 20,
            total_bytes: 2 << 30,
            members: 4096,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MemberEntry {
    name: String,
    sha256: String,
    bytes: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: String,
    version: u32,
    schema_version: u32,
    session_id: String,
    session_file: String,
    /// Path the session lived at when packed. Used only to fork a stale copy left there.
    source_path: PathBuf,
    members: Vec<MemberEntry>,
    /// `artifact://<sha256>` references whose blobs are members under `artifacts/`.
    artifacts: Vec<String>,
}

/// What `pack_session` wrote.
#[derive(Debug)]
pub struct PackReport {
    pub session_id: String,
    pub members: usize,
    pub artifacts: usize,
    pub subagents: usize,
    pub bytes: u64,
}

/// What `unpack_session` installed.
#[derive(Debug)]
pub struct UnpackReport {
    pub session_id: String,
    pub session_path: PathBuf,
    pub artifacts: usize,
    pub subagents: usize,
}

struct Source {
    name: String,
    path: PathBuf,
}

struct Staged {
    path: PathBuf,
    sha256: String,
    bytes: u64,
}

/// Fixed portable archive name presented by the shared client before confirmation.
pub fn project_pack_name(session_id: &str) -> Result<String> {
    ensure!(valid_id(session_id), "session id is not a valid archive id");
    Ok(format!("session-{session_id}.dialpack"))
}

/// Pack only the attached project's active journal and publish a fresh, private file at its root.
pub fn pack_project_session(layout: &Layout, session: &Session) -> Result<PackReport> {
    let path = session.path().context("session has no journal")?;
    ensure!(
        path.starts_with(layout.sessions_dir()),
        "session is outside attached project storage"
    );
    let name = project_pack_name(session.id())?;
    let root = open_absolute(&layout.project_root, true)?;
    pack_with_access(
        layout,
        path,
        Output::Project(&root, Path::new(&name)),
        Limits {
            member_bytes: 64 << 20,
            total_bytes: 256 << 20,
            members: 512,
        },
        Some(session),
    )
}

fn open_absolute(path: &Path, directory: bool) -> io::Result<File> {
    let root = path
        .ancestors()
        .last()
        .filter(|p| p.has_root())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected an absolute project path",
            )
        })?;
    platform_fs::open_beneath(
        root,
        path.strip_prefix(root).map_err(io::Error::other)?,
        directory,
    )
}

enum Output<'a> {
    Legacy(&'a Path),
    Project(&'a File, &'a Path),
}

/// Shared reads walk from the volume root through each component, not just the final name.
fn open_member(path: &Path, strict: bool) -> Result<Option<File>> {
    let opened = if strict {
        open_absolute(path, false)
    } else {
        platform_fs::open_nofollow_nonblocking(OpenOptions::new().read(true), path)
    };
    let file = match opened {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("opening {}", path.display())),
    };
    ensure!(
        file.metadata()?.is_file(),
        "{} is not a regular file",
        path.display()
    );
    ensure!(
        !strict || platform_fs::link_count(&file)? == 1,
        "{} is hard linked",
        path.display()
    );
    Ok(Some(file))
}

fn pack_transcripts(layout: &Layout, id: &str, strict: bool) -> Result<Vec<PathBuf>> {
    if !strict {
        return subagent::transcript_files(layout, id);
    }
    let path = subagent::transcript_dir(layout, id);
    let dir = match open_absolute(&path, true) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).context("opening project worker transcripts"),
    };
    let mut names = platform_fs::read_dir_beneath(&dir)?;
    names.retain(|name| {
        Path::new(name)
            .extension()
            .is_some_and(|ext| ext == "jsonl")
    });
    names.sort_unstable();
    Ok(names.into_iter().map(|name| path.join(name)).collect())
}

struct Budget {
    limits: Limits,
    bytes: u64,
    members: usize,
}

impl Budget {
    fn charge(&mut self, file: &File) -> Result<()> {
        let len = file.metadata()?.len();
        ensure!(
            len <= self.limits.member_bytes,
            "member exceeds the {} byte member limit",
            self.limits.member_bytes
        );
        self.bytes = self.bytes.saturating_add(len);
        self.members += 1;
        ensure!(
            self.bytes <= self.limits.total_bytes,
            "session archive exceeds the {} byte limit",
            self.limits.total_bytes
        );
        ensure!(
            self.members < self.limits.members,
            "session archive exceeds the {} member limit",
            self.limits.members
        );
        Ok(())
    }
}
/// Packs the session at `session_path` with its companions into a new archive at `out`.
pub fn pack_session(layout: &Layout, session_path: &Path, out: &Path) -> Result<PackReport> {
    pack_session_with(layout, session_path, out, Limits::default())
}

/// Unpacks `archive` into this project's session directory. Nothing is overwritten.
pub fn unpack_session(layout: &Layout, archive: &Path) -> Result<UnpackReport> {
    unpack_session_with(layout, archive, Limits::default())
}

fn pack_session_with(
    layout: &Layout,
    session_path: &Path,
    out: &Path,
    limits: Limits,
) -> Result<PackReport> {
    pack_with_access(layout, session_path, Output::Legacy(out), limits, None)
}

fn pack_with_access(
    layout: &Layout,
    session_path: &Path,
    out: Output<'_>,
    limits: Limits,
    active: Option<&Session>,
) -> Result<PackReport> {
    let strict = active.is_some();
    let mut budget = Budget {
        limits,
        bytes: 0,
        members: 0,
    };
    let journal = open_member(session_path, strict)?.context("session journal is missing")?;
    budget.charge(&journal)?;
    let session_id = if let Some(session) = active {
        let owned = session
            .file
            .as_ref()
            .context("active session has no journal writer")?;
        ensure!(
            platform_fs::identity(&journal)? == platform_fs::identity(owned)?,
            "active journal changed before packing"
        );
        session.id().to_owned()
    } else {
        Session::read(session_path)?.id
    };
    ensure!(
        valid_id(&session_id),
        "session id is not a valid archive id"
    );
    let source_root = artifact_root(session_path)?;

    let mut sources = vec![Source {
        name: SESSION_MEMBER.to_owned(),
        path: session_path.to_path_buf(),
    }];
    let side = side_thread::path_for(session_path);
    if let Some(file) = open_member(&side, strict)? {
        budget.charge(&file)?;
        sources.push(Source {
            name: SIDE_MEMBER.to_owned(),
            path: side,
        });
    }

    // Artifacts referenced by the journal, or by live stream nodes, travel with the session.
    let mut refs = HashSet::new();
    collect_journal_references(journal.try_clone()?, &source_root, &mut refs, limits)?;
    let stream = crate::runtime::stream_journal::path(session_path);
    if let Some(file) = open_member(&stream, strict)? {
        budget.charge(&file)?;
        for node in crate::runtime::stream_journal::recover_file(file)? {
            collect_references(&serde_json::to_value(node)?, &source_root, &mut refs);
            ensure!(refs.len() < limits.members, "too many referenced artifacts");
        }
        sources.push(Source {
            name: STREAM_MEMBER.to_owned(),
            path: stream,
        });
    }

    let transcripts = pack_transcripts(layout, &session_id, strict)?;
    for path in &transcripts {
        let file = open_member(path, strict)?.context("worker transcript disappeared")?;
        budget.charge(&file)?;
        collect_journal_references(file, &source_root, &mut refs, limits)?;
        let file = path
            .file_name()
            .and_then(|n| n.to_str())
            .context("child transcript has no UTF-8 file name")?;
        ensure!(
            safe_jsonl_name(file),
            "child transcript {file:?} has an unsupported name"
        );
        sources.push(Source {
            name: format!("{SUBAGENT_PREFIX}{file}"),
            path: path.clone(),
        });
    }

    let blob_path = |uri: &str| -> Result<PathBuf> {
        let id = crate::storage::artifact::artifact_id(uri).map_err(anyhow::Error::msg)?;
        Ok(source_root.join(id))
    };
    if !refs.is_empty() {
        if strict {
            ArtifactStore::expand_evidence_references_with(&mut refs, |uri| {
                open_member(&blob_path(uri)?, true)
            })?;
        } else {
            ArtifactStore::new(&source_root)?.expand_evidence_references(&mut refs)?;
        }
    }

    let mut uris: Vec<String> = refs.into_iter().collect();
    uris.sort();
    for uri in &uris {
        let id = crate::storage::artifact::artifact_id(uri).map_err(anyhow::Error::msg)?;
        let blob = blob_path(uri)?;
        let file = open_member(&blob, strict)?.with_context(|| {
            format!(
                "referenced artifact {uri} is missing from {}",
                source_root.display()
            )
        })?;
        budget.charge(&file)?;
        sources.push(Source {
            name: format!("{ARTIFACT_PREFIX}{id}"),
            path: blob,
        });
    }

    let manifest = Manifest {
        format: FORMAT.to_owned(),
        version: PACK_VERSION,
        schema_version: CURRENT_SCHEMA_VERSION,
        session_id: session_id.clone(),
        session_file: session_path
            .file_name()
            .and_then(|n| n.to_str())
            .context("session path has no UTF-8 file name")?
            .to_owned(),
        source_path: session_path.to_path_buf(),
        members: Vec::new(),
        artifacts: uris.clone(),
    };
    let written = write_archive(out, journal, &sources, manifest, limits, strict)?;
    let bytes = written.members.iter().map(|m| m.bytes).sum();
    Ok(PackReport {
        session_id,
        members: written.members.len() + 1,
        artifacts: uris.len(),
        subagents: transcripts.len(),
        bytes,
    })
}

/// Writes the archive, streaming each member once through SHA-256. The manifest is written last
/// because it records what was hashed. Returns the completed manifest.
fn write_archive(
    out: Output<'_>,
    journal: File,
    sources: &[Source],
    mut manifest: Manifest,
    limits: Limits,
    strict: bool,
) -> Result<Manifest> {
    let (file, staged) = match out {
        Output::Legacy(path) => (
            platform_fs::create_new_owner_only(path).with_context(|| {
                format!(
                    "creating {} (an existing archive is never overwritten)",
                    path.display()
                )
            })?,
            None,
        ),
        Output::Project(dir, name) => {
            // Publish only complete ZIPs. Never unlink the confirmed destination, including on failure.
            let stage = PathBuf::from(format!(
                ".{}.{:032x}.partial",
                name.display(),
                rand::random::<u128>()
            ));
            let file = platform_fs::create_new_beneath(dir, &stage, true)?;
            (file, Some(stage))
        }
    };
    let result = write_members(file, journal, sources, &mut manifest, limits, strict);
    match (out, staged) {
        (Output::Project(dir, name), Some(stage)) => {
            let published = result
                .and_then(|()| platform_fs::link_beneath(dir, &stage, name).map_err(Into::into));
            let _ = platform_fs::remove_beneath(dir, &stage);
            published?;
        }
        (Output::Legacy(path), _) => {
            if let Err(error) = result {
                let _ = fs::remove_file(path);
                return Err(error);
            }
        }
        _ => unreachable!("project pack must be staged"),
    }
    Ok(manifest)
}

fn write_members(
    file: std::fs::File,
    mut journal: File,
    sources: &[Source],
    manifest: &mut Manifest,
    limits: Limits,
    strict: bool,
) -> Result<()> {
    use std::io::Seek;
    journal.rewind()?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    let mut remaining = limits.total_bytes;
    for source in sources {
        zip.start_file(source.name.as_str(), options)?;
        let mut input = if source.name == SESSION_MEMBER {
            journal.try_clone()?
        } else {
            open_member(&source.path, strict)?.context("archive member disappeared")?
        };
        let (sha256, bytes) = copy_hashed(&mut input, &mut zip, limits.member_bytes.min(remaining))
            .with_context(|| format!("archiving {}", source.name))?;
        remaining -= bytes;
        if let Some(id) = source.name.strip_prefix(ARTIFACT_PREFIX) {
            ensure!(sha256 == id, "referenced artifact {id} has corrupt content");
        }
        manifest.members.push(MemberEntry {
            name: source.name.clone(),
            sha256,
            bytes,
        });
    }
    zip.start_file(MANIFEST, options)?;
    let bytes = serde_json::to_vec_pretty(manifest)?;
    ensure!(
        bytes.len() as u64 <= limits.member_bytes.min(remaining),
        "archive manifest exceeds remaining byte limit"
    );
    zip.write_all(&bytes)?;
    let file = zip.finish()?;
    crate::platform::fs::sync_file(&file)?;
    Ok(())
}

fn collect_journal_references(
    file: File,
    root: &Path,
    refs: &mut HashSet<String>,
    limits: Limits,
) -> Result<()> {
    use std::io::Seek;
    let mut file = file;
    file.rewind()?;
    let mut reader = BufReader::new(file.take(limits.member_bytes + 1));
    let mut line = Vec::new();
    while let Some(raw) = read_bounded_line(&mut reader, &mut line)? {
        if raw.terminated
            && !raw.oversized
            && let Ok(value) = serde_json::from_slice::<Value>(&line)
        {
            collect_references(&value, root, refs);
            ensure!(refs.len() < limits.members, "too many referenced artifacts");
        }
    }
    ensure!(
        reader.get_ref().limit() != 0,
        "journal grew beyond archive member limit"
    );
    Ok(())
}

fn unpack_session_with(layout: &Layout, archive: &Path, limits: Limits) -> Result<UnpackReport> {
    unpack_with_record(layout, archive, limits, transfers::record)
}

fn unpack_with_record(
    layout: &Layout,
    archive: &Path,
    limits: Limits,
    record: impl FnOnce(&Layout, &str, &Path, &Path) -> Result<()>,
) -> Result<UnpackReport> {
    ensure!(
        is_regular(archive)?,
        "session archive {} is not a regular file",
        archive.display()
    );
    crate::platform::atomic::private_dir(&layout.state_dir)?;
    let staging = tempfile::Builder::new()
        .prefix("unpack-")
        .tempdir_in(&layout.state_dir)?;
    let mut staged = stage(archive, staging.path(), limits)?;

    let manifest_file = staged
        .remove(MANIFEST)
        .context("session archive has no manifest.json")?;
    let manifest: Manifest =
        serde_json::from_slice(&fs::read(&manifest_file.path).context("reading archive manifest")?)
            .context("parsing archive manifest")?;
    verify_manifest(&manifest, &staged)?;

    verify_journal(&manifest, &staged[SESSION_MEMBER].path)?;
    verify_artifact_dependencies(&mut staged, staging.path())?;
    let session_staged = &staged[SESSION_MEMBER];

    let sessions_dir = layout.sessions_dir();
    crate::platform::atomic::private_dir(&sessions_dir)?;
    let dst = sessions_dir.join(&manifest.session_file);

    // Every destination is checked before the first write, so a conflict installs nothing.
    super::relocate::ensure_side_thread_free(&dst)?;
    let stream = crate::runtime::stream_journal::path(&dst);
    ensure!(
        !exists(&stream)?,
        "stream journal destination exists: {}",
        stream.display()
    );
    let mut plan: Vec<(PathBuf, PathBuf)> = vec![(session_staged.path.clone(), dst.clone())];
    if let Some(side) = staged.get(SIDE_MEMBER) {
        plan.push((side.path.clone(), side_thread::path_for(&dst)));
    }
    if let Some(stream) = staged.get(STREAM_MEMBER) {
        plan.push((
            stream.path.clone(),
            crate::runtime::stream_journal::path(&dst),
        ));
    }
    let transcript_dir = subagent::transcript_dir(layout, &manifest.session_id);
    ensure!(
        !exists(&transcript_dir)?,
        "child transcript destination exists: {}",
        transcript_dir.display()
    );
    let mut subagents = 0usize;
    for (name, file) in &staged {
        if let Some(leaf) = name.strip_prefix(SUBAGENT_PREFIX) {
            plan.push((file.path.clone(), transcript_dir.join(leaf)));
            subagents += 1;
        }
    }
    for (_, target) in &plan {
        ensure!(
            !exists(target)?,
            "{} already exists; refusing to overwrite it",
            target.display()
        );
    }

    let artifact_ids: Vec<String> = manifest
        .artifacts
        .iter()
        .map(|uri| crate::storage::artifact::artifact_id(uri).map_err(anyhow::Error::msg))
        .collect::<Result<_>>()?;

    let mut created = Vec::new();
    let mut created_transcripts = false;
    let installed = (|| -> Result<()> {
        if subagents > 0 {
            crate::platform::atomic::private_dir(
                transcript_dir
                    .parent()
                    .context("transcript directory has no parent")?,
            )?;
            platform_fs::create_dir_owner_only(&fs::DirBuilder::new(), &transcript_dir)?;
            created_transcripts = true;
        }
        for (src, target) in &plan {
            install_file(src, target, &mut created)?;
        }
        if !artifact_ids.is_empty() {
            let store = ArtifactStore::new(&artifact_root(&dst)?)?;
            for id in &artifact_ids {
                let member = staged
                    .get(&format!("{ARTIFACT_PREFIX}{id}"))
                    .context("artifact member missing after verification")?;
                store.import_blob(&format!("artifact://{id}"), &member.path)?;
            }
        }
        Ok(())
    })();
    if let Err(error) = installed {
        for path in created.iter().rev() {
            let _ = fs::remove_file(path);
        }
        if created_transcripts {
            let _ = fs::remove_dir(&transcript_dir);
        }
        return Err(error);
    }

    if let Err(error) = record(layout, &manifest.session_id, &manifest.source_path, &dst) {
        if transfers::definitely_unpublished(&error) {
            for path in created.iter().rev() {
                let _ = fs::remove_file(path);
            }
            if created_transcripts {
                let _ = fs::remove_dir(&transcript_dir);
            }
            return Err(
                error.context("recording unpacked session failed before ledger publication")
            );
        }
        return Err(error.context(format!(
            "transfer ledger publication uncertain; unpacked destination {} retained; no rollback claimed",
            dst.display()
        )));
    }

    Ok(UnpackReport {
        session_id: manifest.session_id,
        session_path: dst,
        artifacts: artifact_ids.len(),
        subagents,
    })
}

/// Reads every member into `dir`, refusing anything outside the grammar and anything over limits.
fn stage(archive: &Path, dir: &Path, limits: Limits) -> Result<HashMap<String, Staged>> {
    let mut zip = zip::ZipArchive::new(File::open(archive)?)
        .context("reading session archive; it is not a valid zip file")?;
    ensure!(
        zip.len() <= limits.members,
        "session archive holds {} members, over the limit of {}",
        zip.len(),
        limits.members
    );
    let mut staged = HashMap::new();
    let mut total = 0u64;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let name = entry.name()?.into_owned();
        ensure!(
            !entry.is_dir(),
            "archive member {name:?} is a directory; refusing it"
        );
        ensure!(
            entry
                .unix_mode()
                .is_none_or(|mode| mode & 0o170000 != 0o120000),
            "archive member {name:?} is a symlink; refusing it"
        );
        validate_member_name(&name)?;
        ensure!(
            !staged.contains_key(&name),
            "archive member {name:?} appears more than once"
        );
        let budget = limits.member_bytes.min(limits.total_bytes - total);
        ensure!(
            entry.size() <= budget,
            "archive member {name:?} exceeds the archive size limits"
        );
        let path = dir.join(index.to_string());
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        let (sha256, bytes) = copy_hashed(&mut entry, &mut out, budget)
            .with_context(|| format!("extracting archive member {name:?}"))?;
        total += bytes;
        staged.insert(
            name,
            Staged {
                path,
                sha256,
                bytes,
            },
        );
    }
    Ok(staged)
}

/// Checks the manifest against the format, version, schema, and the staged bytes it describes.
fn verify_manifest(manifest: &Manifest, staged: &HashMap<String, Staged>) -> Result<()> {
    ensure!(
        manifest.format == FORMAT,
        "not a Dial session archive (format {:?})",
        manifest.format
    );
    ensure!(
        manifest.version <= PACK_VERSION,
        "archive format version {} is newer than the version {PACK_VERSION} this Dial understands; update Dial to open it",
        manifest.version
    );
    ensure!(
        manifest.version == PACK_VERSION,
        "unsupported archive format version {}",
        manifest.version
    );
    ensure!(
        manifest.schema_version <= CURRENT_SCHEMA_VERSION,
        "session journal uses schema version {}, newer than the version {CURRENT_SCHEMA_VERSION} this Dial understands; update Dial to open it",
        manifest.schema_version
    );
    ensure!(
        valid_id(&manifest.session_id),
        "archive session id is not a valid identifier"
    );
    ensure!(
        safe_jsonl_name(&manifest.session_file),
        "archive session file name {:?} is not allowed",
        manifest.session_file
    );

    let mut declared = BTreeSet::new();
    for member in &manifest.members {
        validate_member_name(&member.name)?;
        ensure!(
            declared.insert(member.name.clone()),
            "archive manifest lists member {:?} twice",
            member.name
        );
        let file = staged
            .get(&member.name)
            .with_context(|| format!("archive is missing member {:?}", member.name))?;
        ensure!(
            file.sha256 == member.sha256 && file.bytes == member.bytes,
            "archive member {:?} does not match its manifest entry; the archive is corrupt",
            member.name
        );
    }
    ensure!(
        declared.contains(SESSION_MEMBER),
        "session archive has no session journal"
    );
    ensure!(
        staged.len() == declared.len(),
        "session archive contains members its manifest does not list"
    );

    let mut listed = BTreeSet::new();
    for uri in &manifest.artifacts {
        let id = crate::storage::artifact::artifact_id(uri).map_err(anyhow::Error::msg)?;
        ensure!(listed.insert(id), "archive lists artifact {uri} twice");
    }
    let members: BTreeSet<String> = declared
        .iter()
        .filter_map(|name| name.strip_prefix(ARTIFACT_PREFIX).map(str::to_owned))
        .collect();
    ensure!(
        listed == members,
        "archive artifact list does not match its artifact members"
    );
    Ok(())
}

/// Validate portability against the archive alone, never against the destination's artifact cache.
/// Arrange verified staged files for the existing authenticated resolver and stream replay, without
/// copying blobs or interpreting ordinary artifacts. All paths remain inside temporary staging.
fn verify_artifact_dependencies(
    staged: &mut HashMap<String, Staged>,
    staging: &Path,
) -> Result<()> {
    let root = staging.join("artifact-dependencies");
    let store = ArtifactStore::new(&root)?;
    for (name, file) in staged.iter_mut() {
        if let Some(id) = name.strip_prefix(ARTIFACT_PREFIX) {
            ensure!(
                file.sha256 == id,
                "archive artifact {id} has corrupt content"
            );
            let path = root.join(id);
            fs::rename(&file.path, &path)?;
            file.path = path;
        }
    }

    let journal = staged[SESSION_MEMBER].path.clone();
    let mut references = HashSet::new();
    collect_journal_references(
        File::open(&journal)?,
        &root,
        &mut references,
        Limits::default(),
    )?;
    for (name, file) in staged.iter() {
        if name.starts_with(SUBAGENT_PREFIX) {
            collect_journal_references(
                File::open(&file.path)?,
                &root,
                &mut references,
                Limits::default(),
            )?;
        }
    }
    if let Some(stream) = staged.get_mut(STREAM_MEMBER) {
        // Replay joins split append deltas before the existing collector classifies references.
        let path = crate::runtime::stream_journal::path(&journal);
        fs::rename(&stream.path, &path)?;
        stream.path = path;
        for node in crate::runtime::stream_journal::recover(&journal)? {
            collect_references(&serde_json::to_value(node)?, &root, &mut references);
        }
    }
    store
        .expand_evidence_references(&mut references)
        .context("validating archive artifact dependencies")?;
    let mut references: Vec<_> = references.into_iter().collect();
    references.sort();
    for uri in references {
        let id = crate::storage::artifact::artifact_id(&uri).map_err(anyhow::Error::msg)?;
        ensure!(
            staged.contains_key(&format!("{ARTIFACT_PREFIX}{id}")),
            "session archive is missing required artifact {uri}; repack the complete source session"
        );
    }
    Ok(())
}

/// The staged journal must be a valid session whose header names the manifest's session.
fn verify_journal(manifest: &Manifest, journal: &Path) -> Result<()> {
    let mut first = String::new();
    BufReader::new(File::open(journal)?).read_line(&mut first)?;
    let header: Value = serde_json::from_str(first.trim_end()).context("parsing session header")?;
    ensure!(
        header.get("id").and_then(Value::as_str) == Some(manifest.session_id.as_str()),
        "session journal header names a different session than the archive manifest"
    );
    header_version(&header)?;
    let snapshot = Session::read(journal)?;
    ensure!(
        snapshot.id == manifest.session_id,
        "session journal does not match the archive manifest"
    );
    Ok(())
}

/// Admits only the fixed member grammar. Traversal, absolute paths, and backslashes never match.
fn validate_member_name(name: &str) -> Result<()> {
    ensure!(
        !name.contains('\\')
            && !name.starts_with('/')
            && !name
                .split('/')
                .any(|c| c.is_empty() || c == "." || c == ".."),
        "unsafe archive member path {name:?}"
    );
    match name {
        SESSION_MEMBER | SIDE_MEMBER | STREAM_MEMBER | MANIFEST => Ok(()),
        _ => {
            if let Some(leaf) = name.strip_prefix(SUBAGENT_PREFIX) {
                ensure!(
                    safe_jsonl_name(leaf),
                    "unsupported child transcript name {leaf:?}"
                );
            } else if let Some(id) = name.strip_prefix(ARTIFACT_PREFIX) {
                ensure!(
                    id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
                    "unsupported artifact member name {id:?}"
                );
            } else {
                bail!("unexpected archive member {name:?}");
            }
            Ok(())
        }
    }
}

/// A plain single-component `*.jsonl` name from `[A-Za-z0-9_.-]`, never hidden.
fn safe_jsonl_name(name: &str) -> bool {
    !name.starts_with('.')
        && name.len() > ".jsonl".len()
        && name.ends_with(".jsonl")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Copies `input` to `out` while hashing it. Fails once more than `limit` bytes flow through.
fn copy_hashed(input: &mut impl Read, out: &mut impl Write, limit: u64) -> Result<(String, u64)> {
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        ensure!(total <= limit, "content exceeds the {limit} byte limit");
        hash.update(&buffer[..n]);
        out.write_all(&buffer[..n])?;
    }
    Ok((format!("{:x}", hash.finalize()), total))
}

/// Copies a staged file into `dst` without ever replacing an existing file, then records it so a
/// later failure can remove it.
fn install_file(src: &Path, dst: &Path, created: &mut Vec<PathBuf>) -> Result<()> {
    let dir = dst
        .parent()
        .context("install destination has no directory")?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    platform_fs::set_owner_only(tmp.path())?;
    io::copy(&mut File::open(src)?, tmp.as_file_mut())?;
    crate::platform::fs::sync_file(tmp.as_file())?;
    match tmp.persist_noclobber(dst) {
        Ok(_) => created.push(dst.to_path_buf()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            bail!("{} already exists; refusing to overwrite it", dst.display())
        }
        Err(error) => return Err(error.error.into()),
    }
    #[cfg(unix)]
    crate::platform::fs::sync_file(&File::open(dir)?)?;
    Ok(())
}

/// Whether `path` names a regular file. A missing path is `false`; a non-regular one is an error.
fn is_regular(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(true),
        Ok(_) => bail!("{} is not a regular file", path.display()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("checking {}", path.display())),
    }
}

/// Whether anything (including a dangling symlink) occupies `path`.
fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("checking {}", path.display())),
    }
}

#[cfg(test)]
mod tests;
