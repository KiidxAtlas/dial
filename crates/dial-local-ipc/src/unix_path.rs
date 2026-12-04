//! Validate credential paths before opening or creating anything beneath them.
use std::collections::VecDeque;
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
use std::path::{Component, Path};

/// Open a directory by walking from `/`, pinning each validated directory. Reject foreign
/// owners and writable non-sticky directories. In a sticky directory such as `/tmp`, only
/// trusted owners can supply the next component. Follow intermediate system aliases only
/// from non-writable parents, and validate their targets as part of the same walk.
///
/// With `create` set, create missing directories with mode 0700, then verify what was opened.
/// The final directory is never a symlink; callers still check their final privacy policy.
pub fn open_trusted_dir(path: &Path, create: bool) -> io::Result<File> {
    open_dir(path, create, false)
}

/// Validate an existing directory used as a base for new private children. Unlike a
/// credential directory, the base itself may be a system alias (e.g. Darwin `/tmp`).
pub fn open_trusted_base(path: &Path) -> io::Result<File> {
    open_dir(path, false, true)
}

fn open_dir(path: &Path, create: bool, allow_final_alias: bool) -> io::Result<File> {
    if path.as_os_str().is_empty() || path.components().any(|part| part == Component::ParentDir) {
        return Err(insecure(
            "credential directory path contains invalid components",
        ));
    }
    let absolute = std::path::absolute(path)?;
    let mut pending = parts(&absolute);
    // SAFETY: the name is NUL-terminated and no creation flags are supplied.
    let fd = unsafe { libc::open(c"/".as_ptr(), DIR_FLAGS) };
    let root = file_from_open(fd)?;
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let mut opened = vec![check_dir(root, uid)?];
    let mut aliases = 0;
    while let Some(part) = pending.pop_front() {
        let ComponentName::Name(name) = part else {
            // Only system-owned links can introduce `..`; resolve it using pinned ancestors.
            if opened.len() > 1 {
                opened.pop();
            }
            continue;
        };
        let name = CString::new(name.as_bytes())
            .map_err(|_| insecure("credential directory path contains NUL"))?;
        let (parent, parent_writable) = opened.last().expect("root stays pinned");
        let mut child = open_dir_at(parent, &name);
        if create
            && child
                .as_ref()
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        {
            // SAFETY: parent is a live directory, name a plain NUL-terminated component.
            if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(error);
                }
            }
            child = open_dir_at(parent, &name);
        }
        match child {
            Ok(file) => opened.push(check_dir(file, uid)?),
            Err(error)
                if matches!(error.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR))
                    && (allow_final_alias || !pending.is_empty())
                    && !*parent_writable =>
            {
                let target = system_alias(parent, &name)?;
                aliases += 1;
                if aliases > 40 {
                    return Err(insecure("too many system aliases in credential path"));
                }
                if target.is_absolute() {
                    opened.truncate(1);
                }
                for part in parts(&target).into_iter().rev() {
                    pending.push_front(part);
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(opened.pop().expect("root stays pinned").0)
}

const DIR_FLAGS: libc::c_int =
    libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW;

fn open_dir_at(parent: &File, name: &CStr) -> io::Result<File> {
    // SAFETY: parent is live, name is NUL-terminated, and no creation flags are supplied.
    file_from_open(unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), DIR_FLAGS) })
}

fn file_from_open(fd: libc::c_int) -> io::Result<File> {
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a successful open returned a new descriptor, owned exactly once here.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn check_dir(file: File, uid: libc::uid_t) -> io::Result<(File, bool)> {
    let meta = file.metadata()?;
    let writable = meta.mode() & 0o022 != 0;
    if (meta.uid() != 0 && meta.uid() != uid) || (writable && meta.mode() & 0o1000 == 0) {
        return Err(insecure(
            "credential directory path can be redirected by another user",
        ));
    }
    #[cfg(target_os = "macos")]
    if !darwin_acl::disallows_redirect(&file)? {
        return Err(insecure(
            "credential directory path grants redirect access by ACL",
        ));
    }
    Ok((file, writable))
}

fn system_alias(parent: &File, name: &CStr) -> io::Result<std::path::PathBuf> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: parent and name are live, and stat is writable.
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstatat succeeded and initialized the output.
    let stat = unsafe { stat.assume_init() };
    if stat.st_uid != 0 || stat.st_mode & libc::S_IFMT != libc::S_IFLNK {
        return Err(insecure(
            "credential directory path contains an untrusted link or non-directory",
        ));
    }
    let mut target = [0_u8; 4096];
    // SAFETY: parent and name are live, and target is writable for its supplied length.
    let len = unsafe {
        libc::readlinkat(
            parent.as_raw_fd(),
            name.as_ptr(),
            target.as_mut_ptr().cast(),
            target.len(),
        )
    };
    if len < 0 {
        return Err(io::Error::last_os_error());
    }
    if len == 0 || len as usize == target.len() {
        return Err(insecure("invalid system alias target in credential path"));
    }
    Ok(Path::new(OsStr::from_bytes(&target[..len as usize])).to_owned())
}

fn insecure(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

enum ComponentName {
    Name(OsString),
    Parent,
}

fn parts(path: &Path) -> VecDeque<ComponentName> {
    path.components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(ComponentName::Name(name.to_owned())),
            Component::ParentDir => Some(ComponentName::Parent),
            _ => None,
        })
        .collect()
}

#[cfg(target_os = "macos")]
pub use darwin_acl::has_no_extended_acl;

#[cfg(target_os = "macos")]
mod darwin_acl {
    use super::*;
    use libc::{c_int, c_uint, c_void};
    use std::ptr::{NonNull, null_mut};

    unsafe extern "C" {
        fn acl_get_fd_np(fd: c_int, kind: c_uint) -> *mut c_void;
        fn acl_free(acl: *mut c_void) -> c_int;
        fn acl_get_entry(acl: *mut c_void, index: c_int, entry: *mut *mut c_void) -> c_int;
        fn acl_get_tag_type(entry: *mut c_void, tag: *mut c_uint) -> c_int;
        fn acl_get_permset_mask_np(entry: *mut c_void, mask: *mut u64) -> c_int;
    }

    const ACL_TYPE_EXTENDED: c_uint = 0x100;
    const ACL_EXTENDED_ALLOW: c_uint = 1;
    const ACL_EXTENDED_DENY: c_uint = 2;
    // Darwin sys/acl.h. A grant of security/ownership changes could grant any of the others.
    const REDIRECT_RIGHTS: u64 = (1 << 2)  // add_file
        | (1 << 4)  // delete
        | (1 << 5)  // add_subdirectory
        | (1 << 6)  // delete_child
        | (1 << 8)  // write_attributes
        | (1 << 10) // write_extattributes
        | (1 << 12) // write_security
        | (1 << 13); // change_owner

    struct Acl(NonNull<c_void>);
    impl Drop for Acl {
        fn drop(&mut self) {
            // SAFETY: Acl owns the copy returned by acl_get_fd_np.
            unsafe { acl_free(self.0.as_ptr()) };
        }
    }

    fn read(file: &File) -> io::Result<Option<Acl>> {
        // SAFETY: file owns a live descriptor; the ACL kind is valid on Darwin.
        let ptr = unsafe { acl_get_fd_np(file.as_raw_fd(), ACL_TYPE_EXTENDED) };
        if let Some(acl) = NonNull::new(ptr) {
            return Ok(Some(Acl(acl)));
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::ENOENT) => Ok(None),
            _ => Err(error),
        }
    }

    /// Check whether an opened filesystem object has no extended ACL at all.
    pub fn has_no_extended_acl(file: &File) -> io::Result<bool> {
        Ok(read(file)?.is_none())
    }

    // Home ancestors often have a Darwin `everyone deny delete` ACL. Neither deny entries
    // nor read/search grants can make a path redirectable. Refuse dangerous allow grants
    // conservatively without relying on account/group membership or effective ACL ordering.
    pub(super) fn disallows_redirect(file: &File) -> io::Result<bool> {
        let Some(acl) = read(file)? else {
            return Ok(true);
        };
        for index in 0.. {
            let mut entry = null_mut();
            // SAFETY: acl holds a valid native ACL; entry is a writable output pointer.
            if unsafe { acl_get_entry(acl.0.as_ptr(), index, &mut entry) } < 0 {
                let error = io::Error::last_os_error();
                return match error.raw_os_error() {
                    Some(libc::EINVAL) => Ok(true), // no entry at this index
                    _ => Err(error),
                };
            }
            let mut tag = 0;
            let mut mask = 0;
            // SAFETY: acl_get_entry returned a live entry; tag and mask are writable.
            if unsafe {
                acl_get_tag_type(entry, &mut tag) < 0
                    || acl_get_permset_mask_np(entry, &mut mask) < 0
            } {
                return Err(io::Error::last_os_error());
            }
            match tag {
                ACL_EXTENDED_DENY => {}
                ACL_EXTENDED_ALLOW if mask & REDIRECT_RIGHTS == 0 => {}
                _ => return Ok(false),
            }
        }
        unreachable!("native ACL entries are bounded")
    }
}
