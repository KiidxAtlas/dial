//! Private recovery sidecars. The record file keeps only the live draft and digest references;
//! each saved draft and each clipboard image is a digest-named file with its own 8 MiB atomic
//! limit, so many individually valid drafts never need to fit in one combined record.
use super::{Record, RecoverySnapshot};
use crate::platform::atomic;
use anyhow::{Context, Result, ensure};
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const RECORD_LIMIT: usize = 8 * 1024 * 1024;
const PREFIX: &str = "sha256:";

/// On-disk shape. Saved snapshots are referenced by digest; legacy inline snapshots still load.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    version: u32,
    project: PathBuf,
    session: String,
    pending: Vec<Saved>,
    current: RecoverySnapshot,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Saved {
    /// Digest of a sidecar file holding one saved snapshot's JSON.
    Blob(String),
    /// Records written before saved snapshots moved to sidecars.
    Inline(RecoverySnapshot),
}

pub(super) fn directory(path: &Path) -> Result<PathBuf> {
    Ok(path
        .parent()
        .context("recovery record has no parent")?
        .join(format!(
            "{}-images",
            path.file_stem()
                .context("recovery record has no name")?
                .to_string_lossy()
        )))
}

fn valid_digest(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
}

fn digest_of(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn snapshots(record: &mut Record) -> impl Iterator<Item = &mut RecoverySnapshot> {
    record
        .pending
        .iter_mut()
        .chain(std::iter::once(&mut record.current))
}

/// Parses the record and loads referenced saved snapshots. Image payloads stay as digest
/// references until [`hydrate`] runs after validation.
pub(super) fn load(path: &Path, bytes: &[u8]) -> Result<Record> {
    let stored: Stored = serde_json::from_slice(bytes)
        .context("input recovery record is corrupt; kept unchanged")?;
    let dir = directory(path)?;
    let mut pending = Vec::with_capacity(stored.pending.len());
    for saved in stored.pending {
        pending.push(match saved {
            Saved::Inline(snapshot) => snapshot,
            Saved::Blob(digest) => {
                ensure!(valid_digest(&digest), "invalid saved input digest");
                let bytes = atomic::read_private(&dir.join(&digest))?
                    .context("saved input sidecar is missing; saved record kept unchanged")?;
                ensure!(
                    digest_of(&bytes) == digest,
                    "saved input sidecar failed its integrity check; saved record kept unchanged"
                );
                serde_json::from_slice(&bytes)
                    .context("saved input sidecar is corrupt; saved record kept unchanged")?
            }
        });
    }
    Ok(Record {
        version: stored.version,
        project: stored.project,
        session: stored.session,
        pending,
        current: stored.current,
    })
}

pub(super) fn hydrate(record: &mut Record, path: &Path) -> Result<()> {
    let dir = directory(path)?;
    for snapshot in snapshots(record) {
        snapshot.map_image_payloads(|payload| {
            let Some(digest) = payload.strip_prefix(PREFIX) else {
                return Ok(payload.to_owned());
            };
            ensure!(valid_digest(digest), "invalid clipboard recovery digest");
            let bytes = atomic::read_private(&dir.join(digest))?
                .context("recovered clipboard image is missing; saved record kept unchanged")?;
            ensure!(
                bytes.len() as u64 <= crate::llm::images::MAX_IMAGE_BYTES,
                "recovered clipboard image exceeds the canonical image limit"
            );
            ensure!(
                digest_of(&bytes) == digest,
                "recovered clipboard image failed its integrity check"
            );
            Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
        })?;
    }
    Ok(())
}

/// Moves image bytes into `blobs` and returns the snapshot with digest references instead.
fn externalize(
    snapshot: &RecoverySnapshot,
    blobs: &mut BTreeMap<String, Vec<u8>>,
) -> Result<RecoverySnapshot> {
    let mut persisted = snapshot.clone();
    persisted.map_image_payloads(|payload| {
        let bytes = base64::engine::general_purpose::STANDARD.decode(payload)?;
        ensure!(
            bytes.len() as u64 <= crate::llm::images::MAX_IMAGE_BYTES,
            "clipboard recovery image exceeds the canonical image limit"
        );
        let digest = digest_of(&bytes);
        blobs.entry(digest.clone()).or_insert(bytes);
        Ok(format!("{PREFIX}{digest}"))
    })?;
    Ok(persisted)
}

/// Each JSON document must fit its own atomic file limit. The combined size of other saved
/// drafts is irrelevant because every saved draft lives in its own sidecar.
fn encode_document<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(
        bytes.len() <= RECORD_LIMIT,
        "this draft is too large to save (8 MiB after encoding). Shorten it; nothing was overwritten."
    );
    Ok(bytes)
}

/// Every sidecar a committed record references, by digest, with its byte length.
pub(super) type Referenced = BTreeMap<String, u64>;

/// Returns the record bytes and every sidecar it references. Sidecars are written before the
/// record is replaced, so the committed record never points at a missing file.
pub(super) fn prepare(record: &Record, path: &Path) -> Result<(Vec<u8>, Referenced)> {
    let mut blobs: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut pending = Vec::with_capacity(record.pending.len());
    for snapshot in &record.pending {
        let persisted = externalize(snapshot, &mut blobs)?;
        let bytes = encode_document(&persisted)?;
        let digest = digest_of(&bytes);
        blobs.insert(digest.clone(), bytes);
        pending.push(Saved::Blob(digest));
    }
    let current = externalize(&record.current, &mut blobs)?;
    let stored = Stored {
        version: record.version,
        project: record.project.clone(),
        session: record.session.clone(),
        pending,
        current,
    };
    let bytes = encode_document(&stored)?;
    let referenced: Referenced = blobs
        .iter()
        .map(|(digest, payload)| (digest.clone(), payload.len() as u64))
        .collect();
    if !blobs.is_empty() {
        let dir = directory(path)?;
        atomic::private_dir(&dir)?;
        for (digest, payload) in blobs {
            let target = dir.join(digest);
            // Names are content digests, so an existing file with other bytes is damaged, not a
            // different payload. The good bytes are in memory: replace it instead of failing
            // every later save. Link and ownership refusals from the read still fail closed.
            if atomic::read_private(&target)?.as_deref() != Some(payload.as_slice()) {
                atomic::write_private(&target, &payload)?;
            }
        }
    }
    Ok((bytes, referenced))
}

/// Whether every sidecar in `referenced` still exists with its length. Metadata only: it catches a
/// deleted or truncated file, content is verified when a record is loaded, and a publication
/// rewrites whatever differs.
pub(super) fn present(path: &Path, referenced: &Referenced) -> bool {
    directory(path).is_ok_and(|dir| {
        referenced.iter().all(|(digest, size)| {
            std::fs::symlink_metadata(dir.join(digest))
                .is_ok_and(|meta| meta.is_file() && meta.len() == *size)
        })
    })
}

/// Removes this session's whole sidecar directory, for a session whose saved input is deleted.
pub(super) fn remove_all(path: &Path) -> Result<()> {
    let dir = directory(path)?;
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) => ensure!(
            meta.is_dir() && !meta.file_type().is_symlink(),
            "private storage directory is not a regular directory"
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    std::fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display()))
}

/// Removes this session's digest-named sidecars that the committed record no longer references.
/// Other sessions have their own directories, and non-sidecar entries are never touched.
pub(super) fn prune(path: &Path, referenced: &Referenced) -> Result<()> {
    let dir = directory(path)?;
    let meta = match std::fs::symlink_metadata(&dir) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    ensure!(
        meta.is_dir() && !meta.file_type().is_symlink(),
        "private storage directory is not a regular directory"
    );
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if valid_digest(&name) && !referenced.contains_key(&name) && entry.file_type()?.is_file() {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}
