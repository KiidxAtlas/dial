//! Atomic publication with distinct workspace, checkpoint and owner-private policies.
use crate::platform::fs as platform_fs;
use anyhow::{Context, Result, ensure};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Workspace replacement follows existing symlinks and preserves permissions. New files use
/// ordinary creation permissions (including the umask), not private-state permissions.
pub fn write_replacing(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let temp = temp_path(&target);
    // Do not remove a pre-existing staging path if exclusive creation fails.
    #[cfg(windows)]
    let (mut file, mode) = workspace_stage(&target, &temp)?;
    #[cfg(unix)]
    let mode = fs::metadata(&target).ok().map(|meta| meta.permissions());
    #[cfg(unix)]
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = (|| {
        file.write_all(bytes)?;
        if let Some(mode) = mode {
            file.set_permissions(mode)?;
        }
        platform_fs::sync_file(&file)?;
        publish(&file, &temp, &target, DirectorySync::BestEffort).map_err(io::Error::other)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(windows)]
fn workspace_stage(target: &Path, temp: &Path) -> io::Result<(File, Option<fs::Permissions>)> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_READ_ATTRIBUTES, READ_CONTROL};
    // Only a missing target is a new file. Fail closed if its DACL cannot be inspected.
    let original = match OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
        .open(target)
    {
        Ok(file) => Some((
            file.metadata()?.permissions(),
            platform_fs::FileDacl::read(&file)?,
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let dir = temp
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = platform_fs::open_project_dir(dir, true)?;
    let (mode, dacl) = original.unzip();
    let file = platform_fs::create_project_file_beneath(
        &parent,
        Path::new(
            temp.file_name()
                .ok_or_else(|| io::Error::other("workspace stage has no name"))?,
        ),
        dacl.as_ref(),
    )?;
    Ok((file, mode))
}

/// Checkpoint restores use the recorded mode and create missing parents. The caller owns path
/// confinement; unlike private state this may replace workspace files with ordinary permissions.
pub fn write_checkpoint(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let dir = path.parent().context("path has no parent directory")?;
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    platform_fs::set_mode(temp.path(), mode)?;
    platform_fs::sync_file(temp.as_file())?;
    publish(temp.as_file(), temp.path(), path, DirectorySync::BestEffort)
}

/// [`write_checkpoint`] that publishes before flushing, so the caller can flush off its hot path.
/// A process crash still leaves either the previous or the complete new file; a power or kernel
/// failure before [`DeferredSync::finish`] may leave the new file truncated or missing, so
/// callers must detect incomplete records (checkpoints record each saved length or digest).
pub fn write_checkpoint_deferred(path: &Path, bytes: &[u8], mode: u32) -> Result<DeferredSync> {
    let dir = path.parent().context("path has no parent directory")?;
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    platform_fs::set_mode(temp.path(), mode)?;
    publish(temp.as_file(), temp.path(), path, DirectorySync::Deferred)?;
    let (file, _published) = temp.into_parts();
    Ok(DeferredSync {
        file,
        path: path.to_path_buf(),
    })
}

/// The pending flush of one [`write_checkpoint_deferred`] publication.
#[derive(Debug)]
pub struct DeferredSync {
    file: File,
    path: PathBuf,
}

impl DeferredSync {
    /// The published path, for diagnostics.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Flush the published file, then best-effort its directory entry (as `write_checkpoint`).
    pub fn finish(self) -> io::Result<()> {
        platform_fs::sync_file(&self.file)?;
        #[cfg(unix)]
        if let Some(dir) = self.path.parent().filter(|p| !p.as_os_str().is_empty()) {
            let _ = File::open(dir).and_then(|directory| platform_fs::sync_file(&directory));
        }
        Ok(())
    }
}

/// Validate ancestors without creating directories or changing permissions (also used for reads).
pub fn validate_private_path(dir: &Path) -> Result<()> {
    ensure!(
        !dir.components()
            .any(|part| part == std::path::Component::ParentDir),
        "private storage path must not contain parent traversal"
    );
    // System-owned aliases such as macOS /var are trusted; user-owned aliases are not.
    for ancestor in dir.ancestors() {
        if let Ok(meta) = fs::symlink_metadata(ancestor) {
            ensure!(
                !meta.file_type().is_symlink() || platform_fs::path_owned_by_system(ancestor)?,
                "private storage path contains a user-owned symlink"
            );
        }
    }
    Ok(())
}

/// Atomically replace a directory entry after flushing the file, without flushing its directory.
/// The caller prepares and validates the parent. The new file uses tempfile permissions (0600
/// on Unix, inherited ACL on Windows), not the destination's mode or a private-state policy.
pub fn write_synced_entry(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_entry_with(path, bytes, true)
}

/// Like [`write_synced_entry`], but for disposable records that need no crash durability.
pub fn write_volatile_entry(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_entry_with(path, bytes, false)
}

fn write_entry_with(path: &Path, bytes: &[u8], sync: bool) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "entry requires a parent"))?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    if sync {
        platform_fs::sync_file(temp.as_file())?;
    }
    // These callers use ordinary path replacement, not a no-follow parent handle on Windows.
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Replace an entry in a caller-managed store using a synced, owner-only temporary file.
/// Unlike [`write_private`], the caller owns path validation and size limits. The directory
/// must exist; publication replaces the directory entry and does not request a directory flush.
pub fn write_owner_only_entry(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("store entry requires a parent")?;
    let mut staged = tempfile::Builder::new().make_in(dir, |temp| {
        platform_fs::open_owner_only(OpenOptions::new().write(true).create_new(true), temp)
    })?;
    staged.write_all(bytes)?;
    platform_fs::sync_file(staged.as_file())?;
    publish(staged.as_file(), staged.path(), path, DirectorySync::Skip)
        .with_context(|| format!("publishing {}", path.display()))
}

/// Durably replace `path` using a unique sibling temp file, file `sync_all`, atomic rename,
/// and best-effort parent directory sync. Creates missing parent directories. Safe under
/// concurrent writers (each writer gets its own unique temporary file).
pub fn write_durable(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("path has no parent directory")?;
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)
        .with_context(|| format!("creating temporary file in {}", dir.display()))?;
    temp.write_all(bytes)
        .with_context(|| format!("writing {}", path.display()))?;
    platform_fs::sync_file(temp.as_file())
        .with_context(|| format!("syncing {}", path.display()))?;
    publish(temp.as_file(), temp.path(), path, DirectorySync::BestEffort)
        .with_context(|| format!("publishing {}", path.display()))
}

/// Like [`write_durable`], but stages the temporary file with owner-only permissions
/// (`0o600` on Unix, owner DACL on Windows). The parent is prepared with [`private_dir`]: a
/// missing directory is created owner-only, which Windows requires before a private file can
/// be created inside it.
pub fn write_durable_owner_only(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("path has no parent directory")?;
    private_dir(dir).with_context(|| format!("preparing {}", dir.display()))?;
    let mut staged = tempfile::Builder::new()
        .make_in(dir, |temp| {
            platform_fs::open_owner_only(OpenOptions::new().write(true).create_new(true), temp)
        })
        .with_context(|| format!("creating temporary file in {}", dir.display()))?;
    staged
        .write_all(bytes)
        .with_context(|| format!("writing {}", path.display()))?;
    platform_fs::sync_file(staged.as_file())
        .with_context(|| format!("syncing {}", path.display()))?;
    publish(
        staged.as_file(),
        staged.path(),
        path,
        DirectorySync::BestEffort,
    )
    .with_context(|| format!("publishing {}", path.display()))
}

/// Owner-private state larger than this is refused. Callers that can defer work (such as stream
/// reclamation) check it before publishing, so a refusal never corrupts or latches their state.
pub const PRIVATE_LIMIT: usize = 8 * 1024 * 1024;

/// Owner-private publication rejects links and foreign owners. It never creates parent directories
/// or acquires a lock: the transaction owner must prepare the private directory and hold its lock.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    write_private_with(path, bytes, true)
}

/// [`write_private`] for advisory live state that is worthless after a crash (its owner is then
/// gone): atomic for concurrent readers, with the same link and owner checks, but no flushes.
pub fn write_private_volatile(path: &Path, bytes: &[u8]) -> Result<()> {
    write_private_with(path, bytes, false)
}

/// Open a trusted owner-private directory used to hold local IPC credentials.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn open_protected_dir(dir: &Path) -> Result<File> {
    let file = dial_local_ipc::unix_path::open_trusted_dir(dir, false)?;
    check_protected_dir(&file, false)?;
    Ok(file)
}

/// Prepare an owner-private credential directory. Only tighten an already non-writable,
/// owner-controlled directory, using the same pinned handle used for publication.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn prepare_protected_dir(dir: &Path) -> Result<File> {
    let file = dial_local_ipc::unix_path::open_trusted_dir(dir, true)?;
    check_protected_dir(&file, true)?;
    Ok(file)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn check_protected_dir(file: &File, repair: bool) -> Result<()> {
    let meta = file.metadata()?;
    let mode = platform_fs::mode(&meta) & 0o777;
    ensure!(
        meta.is_dir() && platform_fs::owned_by_current_user(file)? && mode & 0o022 == 0,
        "private credential directory has unsafe ownership or mode"
    );
    #[cfg(target_os = "macos")]
    ensure!(
        platform_fs::has_no_extended_acl(file).context("reading private directory ACL")?,
        "private credential directory has an extended ACL"
    );
    if mode != 0o700 {
        ensure!(repair, "private credential directory is not owner-only");
        platform_fs::set_owner_only_file(file)?;
    }
    Ok(())
}

/// Check an opened local IPC credential without changing ownership, mode or ACL.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn check_protected_file(file: &File) -> Result<()> {
    ensure!(
        file.metadata()?.is_file()
            && platform_fs::link_count(file)? == 1
            && platform_fs::owned_by_current_user(file)?
            && platform_fs::is_owner_only(file)?,
        "private credential file is not an owner-only regular file"
    );
    #[cfg(target_os = "macos")]
    ensure!(
        platform_fs::has_no_extended_acl(file).context("reading private credential ACL")?,
        "private credential file has an extended ACL"
    );
    Ok(())
}

/// Publish a volatile credential in an already pinned trusted parent directory. Validate
/// the destination and staging inode; on Darwin never repair an inherited extended ACL.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn write_protected_private_volatile_at(parent: &File, name: &Path, bytes: &[u8]) -> Result<()> {
    ensure!(
        bytes.len() <= PRIVATE_LIMIT,
        "private storage file exceeds size limit"
    );
    check_protected_dir(parent, false)?;
    match platform_fs::open_beneath_handle(parent, name) {
        Ok(target) => check_protected_file(&target)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("opening existing private credential file"),
    }
    let temp = temp_path(name);
    let staging = Path::new(
        temp.file_name()
            .context("credential stage has no file name")?,
    );
    let mut file = platform_fs::create_new_beneath(parent, staging, true)?;
    let result = (|| {
        check_protected_file(&file)?;
        file.write_all(bytes)?;
        platform_fs::replace_beneath(parent, staging, name)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = platform_fs::remove_beneath(parent, staging);
    }
    result
}

fn write_private_with(path: &Path, bytes: &[u8], durable: bool) -> Result<()> {
    ensure!(
        bytes.len() <= PRIVATE_LIMIT,
        "private storage file exceeds size limit"
    );
    let dir = path.parent().context("storage path has no parent")?;
    validate_private_path(dir)?;
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.is_file() && !meta.file_type().is_symlink(),
                "unsafe private storage target"
            );
            let target =
                platform_fs::open_nofollow_nonblocking(OpenOptions::new().read(true), path)?;
            ensure!(
                platform_fs::link_count(&target)? == 1
                    && platform_fs::owned_by_current_user(&target)?,
                "unsafe private storage target"
            );
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    platform_fs::set_owner_only(temp.path())?;
    temp.write_all(bytes)?;
    if durable {
        platform_fs::sync_file(temp.as_file())?;
    }
    let sync = if durable {
        DirectorySync::Required
    } else {
        DirectorySync::Skip
    };
    publish(temp.as_file(), temp.path(), path, sync)
}

enum DirectorySync {
    BestEffort,
    Required,
    /// The caller flushes the file and directory later ([`DeferredSync::finish`]).
    Deferred,
    /// Do not sync the directory; the caller decides whether the file needs a flush.
    Skip,
}

/// Only publication mechanics are shared: callers retain their durability contracts too.
fn publish(staged: &File, temp: &Path, target: &Path, sync: DirectorySync) -> Result<()> {
    let dir = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    #[cfg(unix)]
    {
        let _ = staged;
        fs::rename(temp, target).with_context(|| format!("replacing {}", target.display()))?;
        let result = match sync {
            DirectorySync::Deferred | DirectorySync::Skip => Ok(()),
            _ => File::open(dir).and_then(|directory| platform_fs::sync_file(&directory)),
        };
        if matches!(sync, DirectorySync::Required) {
            result?;
        }
    }
    #[cfg(windows)]
    {
        let _ = sync;
        let parent = platform_fs::open_dir_nofollow_write(dir)?;
        platform_fs::replace_beneath_file(
            &parent,
            Path::new(temp.file_name().context("temporary file has no name")?),
            staged,
            Path::new(target.file_name().context("storage file has no name")?),
        )?;
        // Windows guarantees atomic reader publication of the flushed file, but has no documented
        // unprivileged directory flush/write-through rename: namespace crash durability is weaker.
    }
    Ok(())
}

fn temp_path(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    let dir = target
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    dir.join(format!(".{name}.{}.{nanos}.tmp", std::process::id()))
}

/// Read-side twin of [`PRIVATE_LIMIT`]: what may be published may be read back.
const MAX_FILE_BYTES: u64 = PRIVATE_LIMIT as u64;

pub fn private_dir(dir: &Path) -> Result<()> {
    validate_private_path(dir)?;
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            ensure!(
                meta.is_dir() && !meta.file_type().is_symlink(),
                "private storage directory is not a regular directory"
            );
            ensure!(
                platform_fs::path_owned_by_current_user(dir)?,
                "private storage directory has another owner: {}",
                dir.display()
            );
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let parent = dir.parent().context("private directory has no parent")?;
            if !parent.exists() {
                private_dir(parent)?;
            }
            match platform_fs::create_dir_owner_only(&fs::DirBuilder::new(), dir) {
                Ok(()) => {}
                // Another owner thread/process may create the shared store concurrently.
                // Re-enter validation; never treat an arbitrary pre-existing path as trusted.
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    return private_dir(dir);
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err(e) => return Err(e.into()),
    }
    platform_fs::set_owner_only(dir)?;
    Ok(())
}

pub fn check_file(file: &File) -> Result<()> {
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && platform_fs::link_count(file)? == 1
            && platform_fs::owned_by_current_user(file)?,
        "private storage target must be an owner-owned regular file without hard links"
    );
    if !platform_fs::is_owner_only(file)? {
        platform_fs::set_owner_only_file(file)?;
    }
    Ok(())
}

pub fn read_private(path: &Path) -> Result<Option<Vec<u8>>> {
    validate_private_path(path.parent().context("storage path has no parent")?)?;
    // `check_file` may restrict the file to its owner through this handle.
    let options = platform_fs::read_and_restrict_options();
    let file = match platform_fs::open_nofollow_nonblocking(&options, path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    check_file(&file)?;
    ensure!(
        file.metadata()?.len() <= MAX_FILE_BYTES,
        "private storage file exceeds size limit"
    );
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_FILE_BYTES,
        "private storage file exceeds size limit"
    );
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests;
