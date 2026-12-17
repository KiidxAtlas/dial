use super::{PrivateDirectory, missing};
use crate::{config::paths::Layout, platform::fs as platform_fs};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::CString,
    fs::File,
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::fs::MetadataExt,
    },
    path::{Component, Path, PathBuf},
    sync::Arc,
};
pub(super) fn component(value: &str) -> Result<CString> {
    ensure!(
        !value.is_empty()
            && value != "."
            && value != ".."
            && !value.contains('/')
            && !value.contains('\0'),
        "invalid private memory file name"
    );
    Ok(CString::new(value)?)
}
fn open_dir(parent: &File, name: &Path, create: bool) -> Result<File> {
    if create
        && let Err(error) = platform_fs::create_dir_beneath(parent, name)
        && error.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(error.into());
    }
    Ok(platform_fs::open_dir_beneath_handle(parent, name)?)
}
/// Canonicalizes the deepest existing ancestor of `path` and re-appends the missing tail. This resolves
/// OS aliases such as macOS `/var` -> `/private/var`; the walk from there still rejects symlinks with `O_NOFOLLOW`.
fn resolved_prefix(path: &Path) -> Result<PathBuf> {
    let mut existing = path.to_path_buf();
    let mut tail = Vec::new();
    loop {
        match std::fs::symlink_metadata(&existing) {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let name = existing
                    .file_name()
                    .context("memory storage path has no existing ancestor")?
                    .to_owned();
                tail.push(name);
                existing.pop();
            }
            Err(error) => return Err(error.into()),
        }
    }
    let mut resolved = std::fs::canonicalize(&existing)?;
    for name in tail.iter().rev() {
        resolved.push(name);
    }
    Ok(resolved)
}
impl PrivateDirectory {
    pub(super) fn open_base(layout: &Layout, create: bool) -> Result<Self> {
        ensure!(
            layout.user_dir.is_absolute(),
            "memory storage must be absolute"
        );
        let resolved = resolved_prefix(&layout.user_dir)?;
        let mut file = File::open("/")?;
        for part in resolved.components() {
            match part {
                Component::RootDir => {}
                Component::Normal(name) => file = open_dir(&file, Path::new(name), create)?,
                _ => anyhow::bail!("memory storage path must be normalized"),
            }
        }
        ensure!(
            platform_fs::owned_by_current_user(&file)?,
            "memory storage has another owner"
        );
        if create && file.metadata()?.mode() & 0o777 != 0o700 {
            ensure!(
                platform_fs::set_owner_only_file(&file).is_ok(),
                "cannot secure memory directory"
            );
        }
        Ok(Self {
            path: layout.user_dir.clone(),
            handle: Arc::new(file),
        })
    }
    pub fn child(&self, name: &str) -> Result<Self> {
        component(name)?;
        let fd = open_dir(&self.handle, Path::new(name), true)?;
        let meta = fd.metadata()?;
        ensure!(
            platform_fs::owned_by_current_user(&fd)?,
            "private directory has another owner"
        );
        if meta.mode() & 0o777 != 0o700 {
            ensure!(
                platform_fs::set_owner_only_file(&fd).is_ok(),
                "cannot secure private directory"
            );
        }
        platform_fs::sync_file(&self.handle)?;
        Ok(Self {
            path: self.path.join(name),
            handle: Arc::new(fd),
        })
    }
    pub fn existing_child(&self, name: &str) -> Result<Self> {
        component(name)?;
        let fd = open_dir(&self.handle, Path::new(name), false)?;
        let meta = fd.metadata()?;
        ensure!(
            platform_fs::owned_by_current_user(&fd)? && meta.mode() & 0o077 == 0,
            "private read directory has unsafe owner or permissions"
        );
        Ok(Self {
            path: self.path.join(name),
            handle: Arc::new(fd),
        })
    }
    pub fn directory_fd(&self) -> RawFd {
        self.handle.as_raw_fd()
    }
    fn file(&self, name: &str, flags: i32) -> Result<File> {
        // SAFETY: self pins the directory; component validates a single NUL-terminated name.
        let fd = unsafe {
            libc::openat(
                self.directory_fd(),
                component(name)?.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
                0o600,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: openat returned a fresh descriptor, uniquely owned by this File.
        let file = unsafe { File::from_raw_fd(fd) };
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && platform_fs::owned_by_current_user(&file)? && meta.nlink() == 1,
            "unsafe memory file"
        );
        if flags & (libc::O_WRONLY | libc::O_RDWR | libc::O_CREAT) != 0 {
            if meta.mode() & 0o777 != 0o600 {
                ensure!(
                    platform_fs::set_owner_only_file(&file).is_ok(),
                    "cannot secure memory file"
                );
            }
        } else {
            ensure!(
                meta.mode() & 0o077 == 0,
                "private read file has unsafe permissions"
            );
        }
        Ok(file)
    }
    pub(super) fn checked_database_path(&self, name: &str, file: &File) -> Result<PathBuf> {
        let path = self.path.join(name);
        let actual = std::fs::symlink_metadata(&path)?;
        let meta = file.metadata()?;
        ensure!(
            !actual.file_type().is_symlink()
                && actual.dev() == meta.dev()
                && actual.ino() == meta.ino(),
            "memory database path changed"
        );
        Ok(path)
    }
    pub(super) fn database_file(&self, name: &str) -> Result<File> {
        self.file(name, libc::O_RDWR | libc::O_CREAT)
    }
    pub(super) fn read_file(&self, name: &str) -> Result<File> {
        self.file(name, libc::O_RDONLY)
    }
    pub(super) fn create_new_file(&self, name: &str) -> Result<File> {
        self.file(name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)
    }
    pub fn rename(&self, from: &str, to: &str) -> Result<()> {
        component(from)?;
        component(to)?;
        platform_fs::replace_beneath(&self.handle, Path::new(from), Path::new(to))
            .context("cannot publish private memory file")?;
        Ok(())
    }
    /// Cleanup traverses only pinned descriptors; symlinks are unlinked, never followed.
    pub fn remove_tree(&self, name: &str) -> Result<()> {
        let child = match self.existing_child(name) {
            Ok(child) => child,
            Err(error) if missing(&error) => return Ok(()),
            Err(error) => return Err(error),
        };
        // Snapshot before unlinking: mutating an active directory stream may skip entries.
        for value in crate::platform::fs::read_dir_beneath(&child.handle)? {
            let value = value.to_str().context("private cleanup entry not UTF-8")?;
            let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
            let name = component(value)?;
            // SAFETY: child pins the directory; name is NUL-terminated, and stat is writable.
            let result = unsafe {
                libc::fstatat(
                    child.directory_fd(),
                    name.as_ptr(),
                    stat.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            };
            ensure!(result == 0, "private cleanup entry changed");
            // SAFETY: fstatat succeeded and initialized stat above.
            let stat = unsafe { stat.assume_init() };
            if stat.st_mode & libc::S_IFMT == libc::S_IFDIR {
                child.remove_tree(value)?;
            } else {
                child.remove(value)?;
            }
        }
        component(name)?;
        platform_fs::remove_dir_beneath(&self.handle, Path::new(name))
            .context("cannot remove private directory")?;
        Ok(())
    }
    pub fn read(&self, name: &str, max: usize) -> Result<Option<String>> {
        let file = match self.read_file(name) {
            Ok(file) => file,
            Err(error) if missing(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        ensure!(
            file.metadata()?.len() <= max as u64,
            "memory file exceeds read bound"
        );
        let mut text = String::new();
        file.take(max as u64 + 1).read_to_string(&mut text)?;
        ensure!(text.len() <= max, "memory file grew beyond read bound");
        Ok(Some(text))
    }
}
