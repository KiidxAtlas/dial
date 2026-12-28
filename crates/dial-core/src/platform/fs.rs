pub use super::FileIdentity;
use std::fs::{DirBuilder, File, Metadata, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

mod reflink;
mod rename;
pub use reflink::{CopyCounts, copy_counts, copy_on_write};
pub use rename::rename_noreplace;

/// Flush `file`'s data and metadata with the platform's ordinary `fsync`. Apple's
/// `File::sync_all` issues `F_FULLFSYNC`, which also drains the drive's volatile write cache and
/// costs milliseconds per call; plain `fsync` keeps process- and kernel-crash durability but on
/// Apple not power-loss durability of that cache. Elsewhere this is `File::sync_all`.
pub fn sync_file(file: &File) -> io::Result<()> {
    #[cfg(target_vendor = "apple")]
    {
        use std::os::fd::AsRawFd;
        loop {
            // SAFETY: the descriptor belongs to `file`, which is borrowed for the whole call;
            // `fsync` neither closes it nor retains it.
            if unsafe { libc::fsync(file.as_raw_fd()) } == 0 {
                return Ok(());
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        file.sync_all()
    }
}

/// [`sync_file`] for data (and the metadata needed to read it back). Apple's
/// `File::sync_data` is also `F_FULLFSYNC`, so it uses `fsync`; elsewhere this is
/// `File::sync_data` (`fdatasync`).
pub fn sync_file_data(file: &File) -> io::Result<()> {
    #[cfg(target_vendor = "apple")]
    {
        sync_file(file)
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        file.sync_data()
    }
}

/// Open `path` with `options`, refusing a symbolic link (or, on Windows, a junction or other
/// name-surrogate reparse point) as the final component. Unix: `O_NOFOLLOW | O_CLOEXEC`.
pub fn open_nofollow(options: &OpenOptions, path: &Path) -> io::Result<File> {
    super::imp::fs::open_nofollow(options, path, false)
}

/// [`open_nofollow`] that also never blocks on a FIFO or device (Unix adds `O_NONBLOCK`; Windows
/// has no filesystem FIFOs). Callers must still check that the result is a regular file.
pub fn open_nofollow_nonblocking(options: &OpenOptions, path: &Path) -> io::Result<File> {
    super::imp::fs::open_nofollow(options, path, true)
}

/// Options for reading a file whose permissions the reader may then restrict to its owner
/// (`atomic::check_file`). Windows changes a DACL through the handle, which needs `WRITE_DAC`
/// besides read access; Unix `fchmod` needs no extra access.
pub fn read_and_restrict_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_GENERIC_READ, WRITE_DAC};
        options.access_mode(FILE_GENERIC_READ | WRITE_DAC);
    }
    options
}

/// Open the directory `path` read-only without following a final symlink
/// (Unix: `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`).
pub fn open_dir_nofollow(path: &Path) -> io::Result<File> {
    super::imp::fs::open_dir_nofollow(path)
}

#[cfg(windows)]
pub fn open_dir_nofollow_write(path: &Path) -> io::Result<File> {
    super::imp::fs::open_dir_nofollow_write(path)
}

#[cfg(windows)]
pub use super::imp::fs::{open_project_dir, open_project_dir_beneath};

/// Open `relative` beneath the directory `root` one component at a time, never following a
/// symlink anywhere along the way (Unix: an `openat` walk with `O_NOFOLLOW`; Windows:
/// handle-relative `NtCreateFile` with `FILE_OPEN_REPARSE_POINT`). `relative` must consist of
/// plain names only. Intermediate components must be directories; the last one must be a
/// directory when `directory` is set. Files are opened read-only and non-blocking.
pub fn open_beneath(root: &Path, relative: &Path, directory: bool) -> io::Result<File> {
    super::imp::fs::open_beneath(root, relative, directory)
}
/// Create a new file relative to an already-open directory handle; fails if the name exists.
/// Unix requires a single plain name, uses write-only access, and applies mode `0o600` when
/// `owner_only` is set or `0o666` otherwise (both subject to the process umask).
pub fn create_new_beneath(root: &File, relative: &Path, owner_only: bool) -> io::Result<File> {
    super::imp::fs::create_new_beneath(root, relative, owner_only)
}

#[cfg(windows)]
pub use super::imp::fs::{
    FileDacl, create_private_credential_beneath, open_private_credential_beneath,
};

/// Create a workspace stage with the existing file's DACL, or inherit the containing
/// directory's DACL for a new file. Private state must use `create_new_beneath` instead.
#[cfg(windows)]
pub fn create_project_file_beneath(
    root: &File,
    name: &Path,
    acl: Option<&FileDacl>,
) -> io::Result<File> {
    super::imp::fs::create_project_file_beneath(root, name, acl)
}

/// Create a new ordinary workspace directory (normal Windows DACL inheritance).
#[cfg(windows)]
pub fn create_project_dir_beneath(root: &File, name: &Path, stage: bool) -> io::Result<File> {
    super::imp::fs::create_project_dir_beneath(root, name, stage)
}

/// Create a hard link under a pinned directory, failing if the new name already exists.
/// Unix requires two plain names and links the source itself rather than following a symlink.
pub fn link_beneath(root: &File, existing: &Path, new: &Path) -> io::Result<()> {
    super::imp::fs::link_beneath(root, existing, new)
}

#[cfg(windows)]
pub fn rename_beneath(root: &File, from: &Path, to: &Path) -> io::Result<()> {
    super::imp::fs::rename_beneath(root, from, to)
}

/// Rename one entry under a pinned directory, replacing the destination if it exists.
/// Unix requires two plain names; neither the source nor destination symlink is followed.
pub fn replace_beneath(root: &File, from: &Path, to: &Path) -> io::Result<()> {
    super::imp::fs::replace_beneath(root, from, to)
}

/// Atomically swap two existing entries under a pinned directory; neither name is ever absent.
/// Unix requires two plain names and follows neither symlink. Kernels or filesystems without an
/// exchange primitive fail without changing either name (callers keep a non-swap fallback).
#[cfg(unix)]
pub fn exchange_beneath(root: &File, a: &Path, b: &Path) -> io::Result<()> {
    super::imp::fs::exchange_beneath(root, a, b)
}

#[cfg(windows)]
pub fn replace_beneath_file(
    root: &File,
    from: &Path,
    expected: &File,
    to: &Path,
) -> io::Result<()> {
    super::imp::fs::replace_beneath_file(root, from, expected, to)
}

/// Remove a non-directory entry under a pinned directory without following its symlink.
/// Unix requires a single plain name.
pub fn remove_beneath(root: &File, relative: &Path) -> io::Result<()> {
    super::imp::fs::remove_beneath(root, relative)
}

/// Create an owner-only directory under an open directory handle, refusing existing names.
/// Unix requires a single plain name; no symlink is followed.
pub fn create_dir_beneath(root: &File, relative: &Path) -> io::Result<()> {
    super::imp::fs::create_dir_beneath(root, relative)
}

/// Remove an empty directory entry under a pinned parent without following symlinks.
/// Unix requires a single plain name.
pub fn remove_dir_beneath(root: &File, relative: &Path) -> io::Result<()> {
    super::imp::fs::remove_dir_beneath(root, relative)
}

/// Open a plain name relative to an already-open directory handle without following a final
/// symlink or reparse point. Read-only and non-blocking.
pub fn open_beneath_handle(root: &File, relative: &Path) -> io::Result<File> {
    super::imp::fs::open_beneath_handle(root, relative)
}

/// Open a directory relative to an open directory handle without following symlinks.
/// Unix requires a single plain name.
pub fn open_dir_beneath_handle(root: &File, relative: &Path) -> io::Result<File> {
    super::imp::fs::open_dir_beneath_handle(root, relative)
}

#[cfg(windows)]
pub fn open_dir_beneath_handle_write(root: &File, relative: &Path) -> io::Result<File> {
    super::imp::fs::open_dir_beneath_handle_write(root, relative)
}

#[cfg(windows)]
pub fn open_file_beneath(root: &File, relative: &Path, write: bool) -> io::Result<File> {
    super::imp::fs::open_file_beneath(root, relative, write)
}

/// Snapshot names beneath a pinned directory; callers may mutate only after enumeration ends.
pub fn read_dir_beneath(root: &File) -> io::Result<Vec<std::ffi::OsString>> {
    super::imp::fs::read_dir_beneath(root)
}

/// Stable text naming the owner this process gives new files (Unix: the effective uid; Windows:
/// the token's default owner SID, which differs between elevated and normal tokens). Shared
/// private directories keyed by it are never created by a process that cannot also own them.
pub fn default_owner_key() -> io::Result<String> {
    super::imp::fs::default_owner_key()
}

/// Whether the open file belongs to the current user (Unix: `st_uid == geteuid()`; Windows:
/// the owner SID is the token user or the token's default owner).
pub fn owned_by_current_user(file: &File) -> io::Result<bool> {
    super::imp::fs::owned_by_current_user(file)
}

/// [`owned_by_current_user`] for a path, without following a final symlink.
pub fn path_owned_by_current_user(path: &Path) -> io::Result<bool> {
    super::imp::fs::path_owned_by_current_user(path)
}

/// Owned by the operating system (Unix root; Windows LocalSystem/Administrators), without
/// following a final symlink. Such aliases (macOS `/var`) are trusted path ancestors.
pub fn path_owned_by_system(path: &Path) -> io::Result<bool> {
    super::imp::fs::path_owned_by_system(path)
}

/// Non-blocking advisory lock for an append-only journal that other handles must still read.
/// Unix takes `flock` (compatible with `fs2`); Windows byte-range locks are mandatory, so it
/// locks one byte at an offset no journal reaches, leaving the data readable. The lock ends when
/// every copy of the handle closes; hold it through [`JournalLock`] to end it at a definite point.
/// Contention is reported as `ErrorKind::WouldBlock`.
pub fn try_lock_journal(file: &File, exclusive: bool) -> io::Result<()> {
    super::imp::fs::try_lock_journal(file, exclusive)
}

/// A handle holding the lock of [`try_lock_journal`], released on drop. Closing the handle alone is
/// not enough: a child being spawned by any thread shares the lock until it execs, so a closed
/// journal would still look busy.
#[derive(Debug)]
pub struct JournalLock(File);

impl JournalLock {
    /// Takes over `file`, whose lock the caller already acquired.
    pub fn held(file: File) -> Self {
        Self(file)
    }

    /// Locks `file` without blocking.
    pub fn try_acquire(file: File, exclusive: bool) -> io::Result<Self> {
        try_lock_journal(&file, exclusive)?;
        Ok(Self(file))
    }
}

impl std::ops::Deref for JournalLock {
    type Target = File;
    fn deref(&self) -> &File {
        &self.0
    }
}

impl Drop for JournalLock {
    fn drop(&mut self) {
        // Closing the handle still releases the lock if this fails.
        let _ = super::imp::fs::unlock_journal(&self.0);
    }
}

/// Hard-link count of the open file.
pub fn link_count(file: &File) -> io::Result<u64> {
    super::imp::fs::link_count(file)
}

/// Identity of the open file.
pub fn identity(file: &File) -> io::Result<FileIdentity> {
    super::imp::fs::identity(file)
}

/// Filesystem creation time of the open object. Unsupported filesystems are not
/// approximated by mutable modification or change timestamps.
pub fn creation_time(file: &File) -> io::Result<std::time::SystemTime> {
    #[cfg(not(all(target_os = "linux", target_env = "musl")))]
    return file.metadata()?.created();

    // Rust's metadata omits statx birth time on musl, even when the kernel provides it.
    #[cfg(all(target_os = "linux", target_env = "musl"))]
    {
        use std::{
            mem::MaybeUninit,
            os::fd::AsRawFd,
            time::{Duration, UNIX_EPOCH},
        };
        let mut stat = MaybeUninit::<libc::statx>::zeroed();
        // SAFETY: the borrowed file owns the fd, the empty path denotes the fd itself,
        // and stat points to writable statx storage for the duration of the syscall.
        if unsafe {
            libc::syscall(
                libc::SYS_statx,
                file.as_raw_fd(),
                c"".as_ptr(),
                libc::AT_EMPTY_PATH,
                libc::STATX_BTIME,
                stat.as_mut_ptr(),
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the successful syscall initialized the requested statx fields.
        let stat = unsafe { stat.assume_init() };
        if stat.stx_mask & libc::STATX_BTIME == 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "filesystem has no creation time",
            ));
        }
        let secs = u64::try_from(stat.stx_btime.tv_sec).map_err(io::Error::other)?;
        UNIX_EPOCH
            .checked_add(Duration::new(secs, stat.stx_btime.tv_nsec))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "filesystem creation time out of range",
                )
            })
    }
}

/// Identity of `path` itself (a final symlink is not followed, like `lstat`).
pub fn path_identity(path: &Path) -> io::Result<FileIdentity> {
    super::imp::fs::path_identity(path)
}

/// Whether nobody but the owner can access the open file (Unix: `mode & 0o077 == 0`; Windows:
/// every allow ACE names the current user, SYSTEM or Administrators).
pub fn is_owner_only(file: &File) -> io::Result<bool> {
    super::imp::fs::is_owner_only(file)
}

/// Darwin extended ACLs can grant access notwithstanding owner-only mode bits. Verify their
/// absence on the opened object; refuse even a deny-only ACL and propagate inspection errors.
/// This explicit check does not change the legacy private-storage mode/repair policy.
#[cfg(target_os = "macos")]
pub fn has_no_extended_acl(file: &File) -> io::Result<bool> {
    dial_local_ipc::unix_path::has_no_extended_acl(file)
}

/// Restrict `path` to its owner: Unix `0o600` for files and `0o700` for directories (symlinks
/// are followed, as `chmod` does); Windows a protected DACL granting only the current user
/// (inherited by children of a directory).
pub fn set_owner_only(path: &Path) -> io::Result<()> {
    super::imp::fs::set_owner_only(path)
}

/// Restrict permissions on an already-open file or directory handle without reopening its path.
pub fn set_owner_only_file(file: &File) -> io::Result<()> {
    super::imp::fs::set_owner_only_file(file)
}

/// Apply a POSIX mode. Windows has no group/other bits: a mode without them installs the
/// owner-only DACL; a mode without the owner write bit sets the read-only attribute; execute
/// bits have no Windows equivalent (executability comes from the file extension).
pub fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    super::imp::fs::set_mode(path, mode)
}

/// POSIX permission bits of `meta`. Windows synthesizes them: `0o444`/`0o666` from the
/// read-only attribute, plus `0o111` for directories.
pub fn mode(meta: &Metadata) -> u32 {
    super::imp::fs::mode(meta)
}

/// Whether `path` is an executable regular file (Unix: any execute bit; Windows: an extension
/// listed in `PATHEXT`).
pub fn is_executable(path: &Path) -> bool {
    super::imp::fs::is_executable(path)
}

/// The executable `path` names, as the Windows shell would launch it: `path` itself when it is
/// executable, otherwise (Windows only) `path` with each `PATHEXT` suffix appended, so `npx`
/// resolves to `npx.cmd` and `rust-analyzer` to `rust-analyzer.exe`. `std::process::Command`
/// only appends `.exe` to a bare name and never checks `PATHEXT`, so launchers must pass the
/// resolved path. Suffixes are appended, never substituted: `python3.12` becomes `python3.12.exe`.
pub fn executable_candidate(path: &Path) -> Option<std::path::PathBuf> {
    executable_candidate_with(path, cfg!(windows).then(pathext).as_deref(), is_executable)
}

fn pathext() -> String {
    std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
}

fn executable_candidate_with(
    path: &Path,
    pathext: Option<&str>,
    executable: impl Fn(&Path) -> bool,
) -> Option<std::path::PathBuf> {
    if executable(path) {
        return Some(path.to_path_buf());
    }
    pathext?
        .split(';')
        .filter(|suffix| suffix.starts_with('.') && suffix.len() > 1)
        .map(|suffix| {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            std::path::PathBuf::from(name)
        })
        .find(|candidate| executable(candidate))
}

/// [`executable_candidate`] for a program name: a bare name is searched on `search` (a `PATH`
/// value) in order; a name with a separator is resolved as given.
pub fn find_program(
    program: &Path,
    search: Option<&std::ffi::OsStr>,
) -> Option<std::path::PathBuf> {
    if program.as_os_str().is_empty() {
        return None;
    }
    if program.components().count() > 1 {
        return executable_candidate(program);
    }
    std::env::split_paths(search?).find_map(|dir| executable_candidate(&dir.join(program)))
}

/// Absolute host search path, including package managers often absent in GUI launches.
/// Does not source a shell profile or change the environment of the process.
pub fn system_program_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<_> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|dir| dir.is_absolute())
        .collect();
    let extra: &[&str] = match std::env::consts::OS {
        "macos" => &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"],
        "linux" => &["/usr/local/bin", "/usr/bin"],
        _ => &[],
    };
    for dir in extra.iter().map(PathBuf::from) {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// Find host executables, ignoring relative entries and links into the current project.
/// Keep the original launcher path: resolving a venv's Python symlink changes its imports.
/// Callers editing a different workspace must also exclude that workspace before probing.
pub fn system_candidates<'a>(
    program: &'a str,
    dirs: &'a [PathBuf],
) -> impl Iterator<Item = PathBuf> + 'a {
    let cwd = std::env::current_dir().and_then(std::fs::canonicalize).ok();
    let bare = Path::new(program).file_name() == Some(program.as_ref());
    dirs.iter()
        .filter(move |dir| bare && dir.is_absolute())
        .filter_map(move |dir| {
            let cwd = cwd.as_deref()?;
            let candidate = executable_candidate(&dir.join(program))?;
            if cwd.parent().is_some()
                && (dir.canonicalize().ok()?.starts_with(cwd)
                    || candidate.canonicalize().ok()?.starts_with(cwd))
            {
                return None;
            }
            Some(candidate)
        })
}

/// Resolve a bare system utility without implicitly trusting the working directory.
pub fn system_program(program: &str) -> Option<PathBuf> {
    system_candidates(program, &system_program_dirs()).next()
}

/// The program to hand `std::process::Command::new`. On Windows, `Command` only appends `.exe`,
/// so `program` is resolved like the shell would: a bare name on `search` with `PATHEXT` (`npm`
/// starts `npm.cmd`), a path by appending `PATHEXT` suffixes. Elsewhere, or when nothing
/// matches, `program` is returned unchanged so the spawn error still names it.
pub fn launch_path(program: &Path, search: Option<&std::ffi::OsStr>) -> std::path::PathBuf {
    if cfg!(windows)
        && let Some(found) = find_program(program, search)
    {
        return found;
    }
    program.to_path_buf()
}

/// Create an owner-only output file in a caller-selected directory, never opening or replacing
/// an existing entry. Protection is applied at creation even if the parent is shared.
pub fn create_new_owner_only(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        open_owner_only(OpenOptions::new().write(true).create_new(true), path)
    }
    #[cfg(windows)]
    {
        let name = path.file_name().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "output path requires a file name",
            )
        })?;
        let parent = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        create_new_beneath(&open_dir_nofollow(parent)?, Path::new(name), true)
    }
}

/// Open `path`, creating it owner-only if it does not exist (Unix: `mode(0o600)`; Windows: the
/// owner-only DACL is installed on a file this call created).
pub fn open_owner_only(options: &OpenOptions, path: &Path) -> io::Result<File> {
    super::imp::fs::open_owner_only(options, path)
}

/// Create directories like `builder.create(path)`, the new ones owner-only (Unix: `mode(0o700)`;
/// Windows: the owner-only DACL on `path` when this call created it).
pub fn create_dir_owner_only(builder: &DirBuilder, path: &Path) -> io::Result<()> {
    super::imp::fs::create_dir_owner_only(builder, path)
}

#[cfg(test)]
mod tests;
