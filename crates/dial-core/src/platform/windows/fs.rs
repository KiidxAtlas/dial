//! Handle-based Windows filesystem confinement and private-file security.
use crate::platform::FileIdentity;
use std::{
    fs::{DirBuilder, File, Metadata, OpenOptions},
    io, mem,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path},
    ptr,
};
use windows_sys::{
    Wdk::{Foundation::OBJECT_ATTRIBUTES, Storage::FileSystem::NtCreateFile},
    Win32::{
        Foundation::{HANDLE, INVALID_HANDLE_VALUE, LocalFree, UNICODE_STRING},
        Security::{Authorization::*, *},
        Storage::FileSystem::*,
        System::{
            IO::IO_STATUS_BLOCK,
            SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE},
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    },
};
fn reject_reparse(file: &File) -> io::Result<()> {
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    // The query checks the opened object, not a path that another process can swap.
    // SAFETY: file owns the queried handle; info is writable storage with the exact
    // FILE_ATTRIBUTE_TAG_INFO size required by FileAttributeTagInfo.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle() as HANDLE,
            FileAttributeTagInfo,
            (&mut info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            mem::size_of_val(&info) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "reparse points are not permitted",
        ));
    }
    Ok(())
}
pub(in crate::platform) fn open_nofollow(
    options: &OpenOptions,
    path: &Path,
    _: bool,
) -> io::Result<File> {
    let file = options
        .clone()
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    reject_reparse(&file)?;
    Ok(file)
}
pub(in crate::platform) fn open_dir_nofollow(path: &Path) -> io::Result<File> {
    open_directory(path, FILE_GENERIC_READ)
}
/// No DELETE on the directory itself (shells hold cwd handles without delete sharing),
/// or WRITE_DAC / FILE_DELETE_CHILD. Children are removed through their own handles;
/// private callers that need to set a directory DACL reopen that same object separately.
const DIRECTORY_WRITE_ACCESS: u32 = FILE_GENERIC_READ | FILE_GENERIC_WRITE;
pub(in crate::platform) fn open_dir_nofollow_write(path: &Path) -> io::Result<File> {
    open_directory(path, DIRECTORY_WRITE_ACCESS)
}

const TRAVERSE_DIR: u32 = FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
fn project_dir_access(stage: bool) -> u32 {
    TRAVERSE_DIR | if stage { FILE_ADD_FILE } else { 0 }
}
pub fn open_project_dir(path: &Path, stage: bool) -> io::Result<File> {
    open_directory(path, project_dir_access(stage))
}
pub fn open_project_dir_beneath(root: &File, name: &Path, stage: bool) -> io::Result<File> {
    relative_name(root, name, project_dir_access(stage), 1, 1)
}
fn open_directory(path: &Path, access: u32) -> io::Result<File> {
    let file = open_nofollow(OpenOptions::new().access_mode(access), path, false)?;
    if !file.metadata()?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected directory",
        ));
    }
    Ok(file)
}
pub(in crate::platform) fn open_beneath(
    root: &Path,
    relative: &Path,
    directory: bool,
) -> io::Result<File> {
    if relative.components().next().is_none() && directory {
        return open_dir_nofollow(root);
    }
    relative_name(
        &open_project_dir(root, false)?,
        relative,
        FILE_GENERIC_READ,
        1,
        if directory { 1 } else { 0x40 },
    )
}
fn relative_name(
    root: &File,
    relative: &Path,
    access: u32,
    disposition: u32,
    options: u32,
) -> io::Result<File> {
    let mut current = root.try_clone()?;
    let parts: Vec<_> = relative.components().collect();
    if parts.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "empty relative path",
        ));
    }
    for (index, part) in parts.iter().enumerate() {
        let Component::Normal(name) = part else {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "path must contain only plain names",
            ));
        };
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = name.encode_wide().collect();
        if wide.is_empty()
            || wide.contains(&0)
            || wide.contains(&(b':' as u16))
            || wide.len() > u16::MAX as usize / 2
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid path component",
            ));
        }
        let mut wide = wide;
        let text = UNICODE_STRING {
            Length: (wide.len() * 2) as u16,
            MaximumLength: (wide.len() * 2) as u16,
            Buffer: wide.as_mut_ptr(),
        };
        let attrs = OBJECT_ATTRIBUTES {
            Length: mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: current.as_raw_handle() as HANDLE,
            ObjectName: &text,
            Attributes: 0x40,
            SecurityDescriptor: ptr::null_mut(),
            SecurityQualityOfService: ptr::null_mut(),
        };
        let mut handle = ptr::null_mut();
        let mut status = IO_STATUS_BLOCK::default();
        let last = index + 1 == parts.len();
        // SAFETY: current pins RootDirectory, attrs/text/wide retain the validated counted
        // name, and handle/status are writable outputs. Synchronous non-alert IO finishes
        // before these local buffers can be dropped; no allocation or EA buffer is supplied.
        let result = unsafe {
            NtCreateFile(
                &mut handle,
                if last { access } else { TRAVERSE_DIR },
                &attrs,
                &mut status,
                ptr::null(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                if last { disposition } else { 1 },
                0x20 | 0x200000 | if last { options } else { 1 },
                ptr::null(),
                0,
            )
        };
        if result < 0 {
            // SAFETY: RtlNtStatusToDosError takes only the scalar NTSTATUS result.
            return Err(io::Error::from_raw_os_error(unsafe {
                windows_sys::Win32::Foundation::RtlNtStatusToDosError(result)
            } as i32));
        }
        // SAFETY: successful NtCreateFile produced this new handle, adopted exactly once.
        let next = unsafe { File::from_raw_handle(handle.cast()) };
        reject_reparse(&next)?;
        current = next;
    }
    Ok(current)
}
pub(in crate::platform) fn create_new_beneath(
    root: &File,
    relative: &Path,
    owner_only: bool,
) -> io::Result<File> {
    let security = owner_only.then(private_security_descriptor).transpose()?;
    let file = create_file_beneath(root, relative, security.as_ref(), owner_only)?;
    if owner_only {
        install_private_acl(&file)?;
    }
    Ok(file)
}

fn create_file_beneath(
    root: &File,
    relative: &Path,
    security: Option<&Allocation>,
    write_dac: bool,
) -> io::Result<File> {
    use std::os::windows::ffi::OsStrExt;
    let parts: Vec<_> = relative.components().collect();
    if parts.len() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "creation name must be one component",
        ));
    }
    let Component::Normal(name) = parts[0] else {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "invalid creation name",
        ));
    };
    let mut wide: Vec<u16> = name.encode_wide().collect();
    if wide.is_empty()
        || wide.contains(&0)
        || wide.contains(&(b':' as u16))
        || wide.len() > u16::MAX as usize / 2
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid creation name",
        ));
    }
    let text = UNICODE_STRING {
        Length: (wide.len() * 2) as u16,
        MaximumLength: (wide.len() * 2) as u16,
        Buffer: wide.as_mut_ptr(),
    };
    let attrs = OBJECT_ATTRIBUTES {
        Length: mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: root.as_raw_handle() as HANDLE,
        ObjectName: &text,
        Attributes: 0x40,
        SecurityDescriptor: security.map_or(ptr::null(), |sd| {
            sd.0 as *const windows_sys::Win32::Security::SECURITY_DESCRIPTOR
        }),
        SecurityQualityOfService: ptr::null(),
    };
    let mut handle = ptr::null_mut();
    let mut status = IO_STATUS_BLOCK::default();
    let access = FILE_GENERIC_READ | FILE_GENERIC_WRITE | if write_dac { WRITE_DAC } else { 0 };
    // SAFETY: root, counted wide name and optional security descriptor all remain live;
    // handle/status are writable, the name's byte length fits u16, and synchronous creation
    // retains no Rust pointers. FILE_CREATE returns a new handle only on success.
    let result = unsafe {
        NtCreateFile(
            &mut handle,
            access,
            &attrs,
            &mut status,
            ptr::null(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            2,
            0x20 | 0x200000 | 0x40,
            ptr::null(),
            0,
        )
    };
    if result < 0 {
        // SAFETY: RtlNtStatusToDosError accepts the scalar NTSTATUS result.
        return Err(io::Error::from_raw_os_error(unsafe {
            windows_sys::Win32::Foundation::RtlNtStatusToDosError(result)
        } as i32));
    }
    // SAFETY: successful NtCreateFile returned a fresh handle, uniquely adopted here.
    let file = unsafe { File::from_raw_handle(handle.cast()) };
    reject_reparse(&file)?;
    Ok(file)
}

/// Create a new credential with a protected exact-user ACL from the moment it exists.
pub fn create_private_credential_beneath(root: &File, relative: &Path) -> io::Result<File> {
    let security = exact_user_security_descriptor()?;
    let file = create_file_beneath(root, relative, Some(&security), false)?;
    check_private_credential(&file)?;
    Ok(file)
}

/// Open a credential under a pinned directory, rejecting reparse points and insecure ACLs.
pub fn open_private_credential_beneath(
    root: &File,
    relative: &Path,
    writable: bool,
) -> io::Result<File> {
    let access = FILE_GENERIC_READ | if writable { FILE_GENERIC_WRITE } else { 0 };
    let file = relative_name(root, relative, access, 1, 0x40)?;
    check_private_credential(&file)?;
    Ok(file)
}
pub(in crate::platform) fn open_beneath_handle(root: &File, relative: &Path) -> io::Result<File> {
    relative_name(root, relative, FILE_GENERIC_READ, 1, 0x40)
}
// Rename and hard-link operations need mutation rights; ordinary workspace readers must not.
fn mutation_source(root: &File, relative: &Path) -> io::Result<File> {
    relative_name(
        root,
        relative,
        DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        1,
        0x40,
    )
}
pub(in crate::platform) fn open_dir_beneath_handle(
    root: &File,
    relative: &Path,
) -> io::Result<File> {
    let directory = relative_name(root, relative, FILE_GENERIC_READ, 1, 1)?;
    if !directory.metadata()?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a directory",
        ));
    }
    Ok(directory)
}
pub(in crate::platform) fn open_dir_beneath_handle_write(
    root: &File,
    relative: &Path,
) -> io::Result<File> {
    let access = DIRECTORY_WRITE_ACCESS;
    let directory = relative_name(root, relative, access, 1, 1)?;
    if !directory.metadata()?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a directory",
        ));
    }
    Ok(directory)
}
pub(in crate::platform) fn open_file_beneath(
    root: &File,
    relative: &Path,
    write: bool,
) -> io::Result<File> {
    let access = FILE_GENERIC_READ
        | if write {
            FILE_GENERIC_WRITE | WRITE_DAC
        } else {
            0
        };
    let file = relative_name(root, relative, access, 1, 0x40)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    Ok(file)
}
/// Project directories use the parent DACL, unlike private storage directories. Return the
/// created directory itself so rollback records the identity actually created.
pub(in crate::platform) fn create_project_dir_beneath(
    root: &File,
    relative: &Path,
    stage: bool,
) -> io::Result<File> {
    relative_name(root, relative, project_dir_access(stage), 2, 1)
}
pub(in crate::platform) fn create_dir_beneath(root: &File, relative: &Path) -> io::Result<()> {
    let dir = relative_name(root, relative, FILE_GENERIC_READ | WRITE_DAC, 2, 1)?;
    if let Err(error) = install_private_acl(&dir) {
        // Never leave a directory carrying the parent's inherited access behind.
        drop(dir);
        let _ = remove_dir_beneath(root, relative);
        return Err(error);
    }
    Ok(())
}
/// Windows error 32: another process has the file open in a mode that excludes this access.
const ERROR_SHARING_VIOLATION: i32 = 32;
/// Delays between retries of a namespace mutation refused by a sharing violation. Antivirus,
/// indexing and sync tools open fresh files briefly; about 0.3 s covers those scans without
/// hanging on a file another program keeps open.
const SHARING_RETRY_DELAYS_MS: [u64; 5] = [10, 20, 40, 80, 160];
/// Re-run `op` while it fails with a sharing violation. Each attempt opens its own handles and
/// a refused open or rename changes nothing, so a retry repeats the whole operation safely.
fn retry_sharing<T>(op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    retry_sharing_with(op, std::thread::sleep)
}
fn retry_sharing_with<T>(
    mut op: impl FnMut() -> io::Result<T>,
    mut sleep: impl FnMut(std::time::Duration),
) -> io::Result<T> {
    for delay in SHARING_RETRY_DELAYS_MS {
        match op() {
            Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => {
                sleep(std::time::Duration::from_millis(delay));
            }
            result => return result,
        }
    }
    op()
}
/// `FILE_INFORMATION_CLASS` values used by [`set_name`].
const FILE_DISPOSITION_INFORMATION_EX: i32 = 64;
const FILE_RENAME_INFORMATION_EX: i32 = 65;
const FILE_RENAME_REPLACE_IF_EXISTS: u32 = 0x1;
const FILE_RENAME_POSIX_SEMANTICS: u32 = 0x2;
const FILE_DISPOSITION_DELETE: u32 = 0x1;
const FILE_DISPOSITION_POSIX_SEMANTICS: u32 = 0x2;
/// The extended classes need Windows 10 1607+/1709+ and a filesystem that implements them
/// (NTFS, ReFS); others (FAT, many network shares) refuse the class, so the legacy call runs.
fn extended_class_unsupported(error: &io::Error) -> bool {
    use windows_sys::Win32::Foundation::{
        ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
    };
    matches!(
        error.raw_os_error().map(|code| code as u32),
        Some(ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED | ERROR_INVALID_FUNCTION)
    )
}
fn set_information(file: &File, class: i32, buffer: &mut [u8]) -> io::Result<()> {
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: file stays open; buffer encodes the class-specific disposition flags or counted
    // rename/link name and live root handle. Its supplied length covers all bytes, status is
    // writable, and this synchronous call retains no buffer references.
    let result = unsafe {
        windows_sys::Wdk::Storage::FileSystem::NtSetInformationFile(
            file.as_raw_handle() as HANDLE,
            &mut status,
            buffer.as_mut_ptr().cast(),
            buffer.len() as u32,
            class,
        )
    };
    if result < 0 {
        // SAFETY: RtlNtStatusToDosError takes the scalar NTSTATUS result only.
        return Err(io::Error::from_raw_os_error(unsafe {
            windows_sys::Win32::Foundation::RtlNtStatusToDosError(result)
        } as i32));
    }
    Ok(())
}
/// Rename (class 10), link (11) or delete (13) through `file`.
///
/// Renames and deletes use POSIX semantics where available: replacing or deleting a name that
/// another process holds open (with delete sharing) succeeds and frees the name at once, where
/// the legacy classes fail with "access denied" or leave a delete-pending name that blocks the
/// next create. Unsupported filesystems fall back to the legacy class with the same meaning.
fn set_name(
    file: &File,
    root: &File,
    relative: &Path,
    class: i32,
    delete: bool,
    replace: bool,
) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    if delete {
        let mut flags = (FILE_DISPOSITION_DELETE | FILE_DISPOSITION_POSIX_SEMANTICS).to_ne_bytes();
        match set_information(file, FILE_DISPOSITION_INFORMATION_EX, &mut flags) {
            Err(error) if extended_class_unsupported(&error) => {}
            result => return result,
        }
        return set_information(file, class, &mut [1u8]);
    }
    let parts: Vec<_> = relative.components().collect();
    if parts.len() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "mutation name must be one component",
        ));
    }
    let Component::Normal(part) = parts[0] else {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "invalid mutation name",
        ));
    };
    let name: Vec<u16> = part.encode_wide().collect();
    if name.is_empty() || name.contains(&0) || name.contains(&(b':' as u16)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid mutation name",
        ));
    }
    // FILE_RENAME_INFORMATION(_EX) / FILE_LINK_INFORMATION on 64-bit Windows: a 4-byte
    // ReplaceIfExists/Flags field, the root handle at 8, the name byte length at 16, the name at 20.
    // NtSetInformationFile also requires the full native structure (including tail padding).
    // A one-unit name such as checkpoint blob "0" otherwise supplies only 22 bytes, not 24,
    // and Windows reports ERROR_BAD_LENGTH even though no shell command is involved.
    use windows_sys::Wdk::Storage::FileSystem::{FILE_LINK_INFORMATION, FILE_RENAME_INFORMATION};
    let minimum =
        mem::size_of::<FILE_RENAME_INFORMATION>().max(mem::size_of::<FILE_LINK_INFORMATION>());
    let mut buffer = vec![0u8; (20 + name.len() * 2).max(minimum)];
    let root_handle = root.as_raw_handle() as usize;
    buffer[8..8 + mem::size_of::<usize>()].copy_from_slice(&root_handle.to_ne_bytes());
    buffer[16..20].copy_from_slice(&((name.len() * 2) as u32).to_ne_bytes());
    for (i, unit) in name.iter().enumerate() {
        buffer[20 + i * 2..22 + i * 2].copy_from_slice(&unit.to_ne_bytes());
    }
    if class == 10 {
        let flags = FILE_RENAME_POSIX_SEMANTICS
            | if replace {
                FILE_RENAME_REPLACE_IF_EXISTS
            } else {
                0
            };
        buffer[..4].copy_from_slice(&flags.to_ne_bytes());
        match set_information(file, FILE_RENAME_INFORMATION_EX, &mut buffer) {
            Err(error) if extended_class_unsupported(&error) => {}
            result => return result,
        }
    }
    buffer[..4].copy_from_slice(&[u8::from(replace), 0, 0, 0]);
    set_information(file, class, &mut buffer)
}
pub(in crate::platform) fn link_beneath(
    root: &File,
    existing: &Path,
    new: &Path,
) -> io::Result<()> {
    retry_sharing(|| {
        let file = mutation_source(root, existing)?;
        set_name(&file, root, new, 11, false, false)
    })
}
pub(in crate::platform) fn rename_beneath(root: &File, from: &Path, to: &Path) -> io::Result<()> {
    retry_sharing(|| {
        let file = mutation_source(root, from)?;
        set_name(&file, root, to, 10, false, false)
    })
}
pub(in crate::platform) fn replace_beneath(root: &File, from: &Path, to: &Path) -> io::Result<()> {
    retry_sharing(|| {
        let file = mutation_source(root, from)?;
        set_name(&file, root, to, 10, false, true)
    })
}
pub(in crate::platform) fn replace_beneath_file(
    root: &File,
    from: &Path,
    expected: &File,
    to: &Path,
) -> io::Result<()> {
    retry_sharing(|| {
        let source = mutation_source(root, from)?;
        if identity(&source)? != identity(expected)? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "staged file changed before publication",
            ));
        }
        set_name(&source, root, to, 10, false, true)
    })
}
pub(in crate::platform) fn remove_beneath(root: &File, relative: &Path) -> io::Result<()> {
    retry_sharing(|| remove_beneath_once(root, relative))
}
fn remove_beneath_once(root: &File, relative: &Path) -> io::Result<()> {
    let parts: Vec<_> = relative.components().collect();
    if parts.len() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "mutation name must be one component",
        ));
    }
    let Component::Normal(name) = parts[0] else {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "invalid mutation name",
        ));
    };
    use std::os::windows::ffi::OsStrExt;
    let mut wide: Vec<u16> = name.encode_wide().collect();
    if wide.is_empty()
        || wide.contains(&0)
        || wide.contains(&(b':' as u16))
        || wide.len() > u16::MAX as usize / 2
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid mutation name",
        ));
    }
    let text = UNICODE_STRING {
        Length: (wide.len() * 2) as u16,
        MaximumLength: (wide.len() * 2) as u16,
        Buffer: wide.as_mut_ptr(),
    };
    let attrs = OBJECT_ATTRIBUTES {
        Length: mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: root.as_raw_handle() as HANDLE,
        ObjectName: &text,
        Attributes: 0x40,
        SecurityDescriptor: ptr::null_mut(),
        SecurityQualityOfService: ptr::null_mut(),
    };
    let mut handle = ptr::null_mut();
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: root, attrs/text and the validated counted UTF-16 name remain live; handle
    // and status are writable outputs. Synchronous open retains none of these local pointers.
    let result = unsafe {
        NtCreateFile(
            &mut handle,
            DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            &attrs,
            &mut status,
            ptr::null(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            1,
            0x20 | 0x200000,
            ptr::null(),
            0,
        )
    };
    if result < 0 {
        // SAFETY: RtlNtStatusToDosError accepts the scalar NTSTATUS result only.
        return Err(io::Error::from_raw_os_error(unsafe {
            windows_sys::Win32::Foundation::RtlNtStatusToDosError(result)
        } as i32));
    }
    // SAFETY: NtCreateFile succeeded, yielding one fresh owned handle adopted here.
    let file = unsafe { File::from_raw_handle(handle.cast()) };
    set_name(&file, root, relative, 13, true, false)
}
pub(in crate::platform) fn remove_dir_beneath(root: &File, relative: &Path) -> io::Result<()> {
    retry_sharing(|| {
        let file = relative_name(
            root,
            relative,
            DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            1,
            1,
        )?;
        set_name(&file, root, relative, 13, true, false)
    })
}
pub(in crate::platform) fn read_dir_beneath(root: &File) -> io::Result<Vec<std::ffi::OsString>> {
    use std::os::windows::ffi::OsStringExt;
    let mut entries = Vec::new();
    let mut storage = vec![0usize; 32 * 1024 / mem::size_of::<usize>()];
    let mut restart = true;
    loop {
        let mut status = IO_STATUS_BLOCK::default();
        // SAFETY: root stays open and storage is a writable, usize-aligned allocation of
        // the supplied byte capacity. status is writable and synchronous enumeration with
        // no APC returns before either buffer is read or dropped.
        let result = unsafe {
            windows_sys::Wdk::Storage::FileSystem::NtQueryDirectoryFile(
                root.as_raw_handle() as HANDLE,
                ptr::null_mut(),
                None,
                ptr::null_mut(),
                &mut status,
                storage.as_mut_ptr().cast(),
                (storage.len() * mem::size_of::<usize>()) as u32,
                1,
                u8::from(true),
                ptr::null_mut(),
                u8::from(restart),
            )
        };
        restart = false;
        if result == 0x8000_0006u32 as i32 {
            break;
        }
        if result < 0 {
            // SAFETY: RtlNtStatusToDosError accepts the scalar NTSTATUS result only.
            return Err(io::Error::from_raw_os_error(unsafe {
                windows_sys::Win32::Foundation::RtlNtStatusToDosError(result)
            } as i32));
        }
        let bytes = storage.as_ptr().cast::<u8>();
        // SAFETY: storage is initialized and has at least 64 bytes; its usize alignment
        // also aligns the u32 FileNameLength field at byte 60 of FILE_DIRECTORY_INFORMATION.
        let length = unsafe { *(bytes.add(60).cast::<u32>()) } as usize;
        if !length.is_multiple_of(2) || length > storage.len() * mem::size_of::<usize>() - 64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid directory entry returned by Windows",
            ));
        }
        // SAFETY: the even filename byte length was bounded against storage above; byte
        // 64 is u16-aligned within the live initialized allocation, copied before reuse.
        let name = unsafe { std::slice::from_raw_parts(bytes.add(64).cast::<u16>(), length / 2) };
        if name != [b'.' as u16] && name != [b'.' as u16, b'.' as u16] {
            entries.push(std::ffi::OsString::from_wide(name));
        }
    }
    Ok(entries)
}

pub(super) struct Allocation(pub(super) *mut std::ffi::c_void);
impl Drop for Allocation {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Allocation uniquely owns a Windows LocalAlloc-family result from
            // GetSecurityInfo or a SID/SD conversion, all documented to use LocalFree.
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}
fn token_information(class: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<usize>> {
    let mut token = ptr::null_mut();
    // SAFETY: GetCurrentProcess yields a valid pseudo handle; token is writable output
    // storage for a new query handle, checked for API success before being adopted.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful OpenProcessToken transferred one fresh owned token handle.
    let token = unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(token.cast()) };
    token_information_for(&token, class)
}

fn token_information_for(
    token: &std::os::windows::io::OwnedHandle,
    class: TOKEN_INFORMATION_CLASS,
) -> io::Result<Vec<usize>> {
    let mut length = 0;
    // SAFETY: the owned token remains live; a null zero-length buffer requests only the
    // required size, written to length, without accessing any token-information buffer.
    unsafe {
        GetTokenInformation(
            token.as_raw_handle() as HANDLE,
            class,
            ptr::null_mut(),
            0,
            &mut length,
        );
    }
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut bytes = vec![0usize; (length as usize).div_ceil(mem::size_of::<usize>())];
    // SAFETY: bytes is usize-aligned storage rounded up to at least length bytes; token
    // and both outputs remain live. The API fails rather than overrunning a short buffer.
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle() as HANDLE,
            class,
            bytes.as_mut_ptr().cast(),
            length,
            &mut length,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes)
}
fn current_user() -> io::Result<Vec<usize>> {
    token_information(TokenUser)
}
pub(super) fn token_is_current_user(token: &std::os::windows::io::OwnedHandle) -> io::Result<bool> {
    let owner = current_user()?;
    let peer = token_information_for(token, TokenUser)?;
    // SAFETY: both buffers hold aligned TokenUser records and stay alive through EqualSid.
    Ok(unsafe { EqualSid(user_sid(&owner), user_sid(&peer)) } != 0)
}
fn user_sid(bytes: &[usize]) -> PSID {
    // SAFETY: callers pass a successful TokenUser result; its heap
    // allocation is aligned for TOKEN_USER and retains both the structure and pointed-to SID.
    unsafe { (*(bytes.as_ptr().cast::<TOKEN_USER>())).User.Sid }
}
fn default_owner_sid(bytes: &[usize]) -> PSID {
    // SAFETY: the sole caller passes the successful TokenOwner buffer, aligned for
    // TOKEN_OWNER and retaining its inline SID allocation for the pointer's lifetime.
    unsafe { (*(bytes.as_ptr().cast::<TOKEN_OWNER>())).Owner }
}
/// Windows gives each new object the token's default owner: the user SID, or BUILTIN\Administrators
/// for elevated administrator tokens. Only the user and that default owner count as ours; any other
/// owner is foreign.
fn owned_by_token(owner: PSID) -> io::Result<bool> {
    let user = current_user()?;
    // SAFETY: owner comes from a live security descriptor; user retains the TokenUser SID
    // allocation, and EqualSid only reads these two valid SIDs during the call.
    if unsafe { EqualSid(owner, user_sid(&user)) } != 0 {
        return Ok(true);
    }
    let default = token_information(TokenOwner)?;
    // SAFETY: owner remains in the caller's live security descriptor and default retains
    // the TokenOwner buffer containing the other SID for the entire comparison.
    Ok(unsafe { EqualSid(owner, default_owner_sid(&default)) } != 0)
}
fn security(file: &File) -> io::Result<(Allocation, PSID, *mut ACL)> {
    let mut owner = ptr::null_mut();
    let mut acl = ptr::null_mut();
    let mut descriptor = ptr::null_mut();
    // SAFETY: file owns the live handle and all requested outputs are writable pointer
    // slots. On success the returned owner/ACL are backed by descriptor, owned by Allocation.
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle() as HANDLE,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut acl,
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    Ok((Allocation(descriptor), owner, acl))
}

/// Keep the native ACEs (including deny, inherited and object-specific entries) and
/// protection flag. ACL buffers passed to Win32 must be DWORD-aligned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDacl {
    acl: Option<std::sync::Arc<[u32]>>,
    protected: bool,
}

impl FileDacl {
    pub fn read(file: &File) -> io::Result<Self> {
        let (descriptor, _, acl) = security(file)?;
        let mut control = 0;
        let mut revision = 0;
        // SAFETY: descriptor owns the descriptor returned by GetSecurityInfo; both outputs are live.
        if unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let acl = if acl.is_null() {
            None
        } else {
            // SAFETY: GetSecurityInfo returned this DWORD-aligned ACL in the live descriptor;
            // its header's AclSize includes the ACEs and is a multiple of four.
            let len = unsafe { (*acl).AclSize } as usize;
            if len < mem::size_of::<ACL>() || !len.is_multiple_of(4) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid DACL size",
                ));
            }
            // SAFETY: the validated AclSize covers `len / 4` DWORD-aligned words inside the
            // descriptor, which stays live until the slice is copied into the Arc below.
            let words = unsafe { std::slice::from_raw_parts(acl.cast::<u32>(), len / 4) };
            Some(std::sync::Arc::from(words))
        };
        Ok(Self {
            acl,
            protected: control & SE_DACL_PROTECTED != 0,
        })
    }

    fn install(&self, file: &File) -> io::Result<()> {
        let acl = self
            .acl
            .as_ref()
            .map_or(ptr::null_mut(), |words| words.as_ptr().cast_mut().cast());
        // SAFETY: the copied native ACL remains live for SetSecurityInfo, or null represents
        // the original null DACL. The input ACL is not modified by the API.
        unsafe { install_acl(file, acl, self.protected) }?;
        // An unprotected ACL can acquire ACEs from a different destination directory. Never
        // write content if this filesystem cannot reproduce the original access exactly.
        if &Self::read(file)? != self {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "destination cannot preserve the original DACL",
            ));
        }
        Ok(())
    }
}

pub(in crate::platform) fn create_project_file_beneath(
    root: &File,
    name: &Path,
    acl: Option<&FileDacl>,
) -> io::Result<File> {
    // Replacements start private; never write the original's text under a wider inherited DACL.
    let file = create_new_beneath(root, name, acl.is_some())?;
    if let Some(acl) = acl
        && let Err(error) = acl.install(&file)
    {
        let _ = remove_beneath(root, name);
        return Err(error);
    }
    Ok(file)
}
pub(in crate::platform) fn owned_by_current_user(file: &File) -> io::Result<bool> {
    let (_sd, owner, _) = security(file)?;
    Ok(!owner.is_null() && owned_by_token(owner)?)
}
pub(in crate::platform) fn path_owned_by_current_user(path: &Path) -> io::Result<bool> {
    owned_by_current_user(&open_nofollow(OpenOptions::new().read(true), path, false)?)
}
/// Owned by LocalSystem or BUILTIN\Administrators (system aliases such as junctions in the profile root).
pub(in crate::platform) fn path_owned_by_system(path: &Path) -> io::Result<bool> {
    let file = open_nofollow(OpenOptions::new().read(true), path, false)?;
    let (_sd, owner, _) = security(&file)?;
    Ok(!owner.is_null()
        && [WinLocalSystemSid, WinBuiltinAdministratorsSid]
            .into_iter()
            .any(|kind| {
                // SAFETY: _sd retains the security descriptor backing the non-null owner
                // SID; kind is one of the supported WELL_KNOWN_SID_TYPE values above.
                (unsafe { IsWellKnownSid(owner, kind) }) != 0
            }))
}
pub(in crate::platform) fn is_owner_only(file: &File) -> io::Result<bool> {
    let (_sd, owner, acl) = security(file)?;
    // An elevated administrator token creates objects owned by its default owner
    // (BUILTIN\Administrators). The DACL must still grant access to the current user alone.
    if owner.is_null() || acl.is_null() || !owned_by_token(owner)? {
        return Ok(false);
    }
    let token = current_user()?;
    // SAFETY: _sd retains the ACL returned by GetSecurityInfo and token retains its user SID.
    unsafe { user_only_dacl(acl, user_sid(&token), false) }
}

/// Inspect the ACEs without passing a pointer to the first SID DWORD as an entire SID.
///
/// # Safety
/// The caller must keep the non-null Windows-supplied ACL and the valid token SID live.
unsafe fn user_only_dacl(acl: *mut ACL, sid: PSID, exact: bool) -> io::Result<bool> {
    const ACL_HEADER_LEN: usize = mem::size_of::<ACL>();
    let mut info = ACL_SIZE_INFORMATION::default();
    // SAFETY: the caller retains the non-null ACL and info is writable, correctly sized storage.
    if unsafe {
        GetAclInformation(
            acl,
            (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
            mem::size_of_val(&info) as u32,
            AclSizeInformation,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let used = info.AclBytesInUse as usize;
    // SAFETY: the Windows-supplied ACL begins with its fixed ACL header.
    let total = unsafe { (*acl).AclSize } as usize;
    if !(ACL_HEADER_LEN..=total).contains(&used) {
        return Ok(false);
    }
    // SAFETY: the caller retains the valid token SID; GetLengthSid returns its full byte size.
    let sid_len = unsafe { GetLengthSid(sid) } as usize;
    if sid_len == 0 {
        return Ok(false);
    }
    // SAFETY: the valid token SID remains live, initialized and read-only throughout this check.
    let user_sid = unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), sid_len) };
    // SAFETY: the live Windows ACL contains `used` initialized bytes, including the header.
    // Do not include any unused space following the last ACE.
    let bytes = unsafe { std::slice::from_raw_parts(acl.cast::<u8>(), used) };
    Ok(user_only_aces(
        &bytes[ACL_HEADER_LEN..],
        info.AceCount,
        user_sid,
        exact,
    ))
}

fn user_only_aces(mut bytes: &[u8], count: u32, user_sid: &[u8], exact: bool) -> bool {
    const SID_OFFSET: usize = mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart);
    if exact && count != 1 {
        return false;
    }
    for _ in 0..count {
        // ACE_HEADER is a type byte, flags byte and little-endian size including the header.
        let &[kind, flags, lo, hi, ..] = bytes else {
            return false;
        };
        let len = u16::from_le_bytes([lo, hi]) as usize;
        if len < mem::size_of::<ACE_HEADER>() || !len.is_multiple_of(mem::size_of::<u32>()) {
            return false;
        }
        let Some((ace, rest)) = bytes.split_at_checked(len) else {
            return false;
        };
        match kind as u32 {
            ACCESS_ALLOWED_ACE_TYPE if !exact || flags == 0 => {
                // The valid token SID includes its subauthority count. Ignore trailing data,
                // but never borrow bytes from the next ACE to complete a truncated SID.
                if !ace
                    .get(SID_OFFSET..)
                    .is_some_and(|sid| sid.starts_with(user_sid))
                {
                    return false;
                }
            }
            ACCESS_DENIED_ACE_TYPE if !exact => {} // Deny ACEs never widen access.
            _ => return false,                     // Unknown, callback and object ACEs fail closed.
        }
        bytes = rest;
    }
    bytes.is_empty()
}
fn check_private_credential(file: &File) -> io::Result<()> {
    let (descriptor, owner, acl) = security(file)?;
    let user = current_user()?;
    let sid = user_sid(&user);
    let mut control = 0;
    let mut revision = 0;
    // SAFETY: the descriptor and token retain their returned pointers. Outputs are writable.
    let valid = unsafe {
        !owner.is_null()
            && !acl.is_null()
            && EqualSid(owner, sid) != 0
            && GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) != 0
            && control & SE_DACL_PROTECTED != 0
            && matches!(user_only_dacl(acl, sid, true), Ok(true))
    };
    if valid && file.metadata()?.is_file() && link_count(file)? == 1 {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "private credential must be a single-link file owned and accessible only by this user",
    ))
}

fn private_security_descriptor() -> io::Result<Allocation> {
    let sid = current_user_sid_string()?;
    parse_security_descriptor(&format!("D:P(A;OICI;FA;;;{sid})"))
}

pub(super) fn exact_user_security_descriptor() -> io::Result<Allocation> {
    let sid = current_user_sid_string()?;
    // Require exact user ownership even when the token defaults to Administrators.
    parse_security_descriptor(&format!("O:{sid}D:P(A;;FA;;;{sid})"))
}

fn current_user_sid_string() -> io::Result<String> {
    let token = current_user()?;
    // token retains the valid TokenUser SID for the conversion.
    sid_string(user_sid(&token))
}

/// SID string of the token's default owner, which Windows assigns to every object this process
/// creates: the user, or BUILTIN\Administrators for an elevated administrator token.
pub(in crate::platform) fn default_owner_key() -> io::Result<String> {
    let owner = token_information(TokenOwner)?;
    // owner retains the TokenOwner buffer and its inline SID for the conversion.
    sid_string(default_owner_sid(&owner))
}

fn sid_string(sid: PSID) -> io::Result<String> {
    let mut text = ptr::null_mut();
    // SAFETY: callers keep the valid SID allocation live; text is writable output for a new
    // LocalAlloc-owned NUL-terminated UTF-16 SID string on success.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let _text_owner = Allocation(text.cast());
    let mut length = 0;
    // SAFETY: successful conversion returned a NUL-terminated UTF-16 string retained by
    // _text_owner; the loop stops at its terminator without stepping beyond the allocation.
    while unsafe { *text.add(length) } != 0 {
        length += 1;
    }
    // SAFETY: the preceding scan bounded length to the returned live UTF-16 string;
    // _text_owner still owns its aligned allocation and conversion copies these units.
    Ok(String::from_utf16_lossy(unsafe {
        std::slice::from_raw_parts(text, length)
    }))
}
fn parse_security_descriptor(sddl: &str) -> io::Result<Allocation> {
    let sddl: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
    let mut descriptor = ptr::null_mut();
    // SAFETY: sddl is a live NUL-terminated UTF-16 buffer, revision 1 is supported, and
    // descriptor is writable output for a LocalAlloc-owned security descriptor on success.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(Allocation(descriptor))
}
fn install_private_acl(file: &File) -> io::Result<()> {
    install_protected_descriptor(file, &private_security_descriptor()?)
}
fn install_protected_descriptor(file: &File, descriptor: &Allocation) -> io::Result<()> {
    let mut present = 0;
    let mut defaulted = 0;
    let mut acl = ptr::null_mut();
    // SAFETY: descriptor retains the valid converted security descriptor and all three
    // outputs are live. The returned ACL remains backed by descriptor.
    if unsafe { GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut acl, &mut defaulted) }
        == 0
        || present == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: descriptor retains the native ACL until installation finishes.
    unsafe { install_acl(file, acl, true) }
}

/// `acl` is null or points to a valid native ACL for the lifetime of the call.
unsafe fn install_acl(file: &File, acl: *mut ACL, protected: bool) -> io::Result<()> {
    let protection = if protected {
        PROTECTED_DACL_SECURITY_INFORMATION
    } else {
        UNPROTECTED_DACL_SECURITY_INFORMATION
    };
    // SAFETY: caller retains the valid ACL, file owns the handle, and unused SID/SACLs are null.
    let result = unsafe {
        SetSecurityInfo(
            file.as_raw_handle() as HANDLE,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | protection,
            ptr::null_mut(),
            ptr::null_mut(),
            acl,
            ptr::null(),
        )
    };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    Ok(())
}
/// The caller's handle may lack WRITE_DAC (append or create_new opens), so the DACL is installed
/// through a second handle that must name the same object as `file`.
fn install_private_acl_bound(file: &File, path: &Path) -> io::Result<()> {
    let control = OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    reject_reparse(&control)?;
    if identity(&control)? != identity(file)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private file changed during setup",
        ));
    }
    install_private_acl(&control)
}
pub(in crate::platform) fn set_owner_only_file(file: &File) -> io::Result<()> {
    if !file.metadata()?.is_file() && !file.metadata()?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "owner-only handle must be a file or directory",
        ));
    }
    match install_private_acl(file) {
        // Callers often check a file through a read-only handle, which cannot change its DACL.
        // Reopen the same object (not its path, which could have been swapped) with WRITE_DAC.
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            // SAFETY: file keeps its handle live for the call; the share mode admits the handle
            // the caller already holds, and the result is checked before it is owned.
            let handle = unsafe {
                ReOpenFile(
                    file.as_raw_handle() as HANDLE,
                    READ_CONTROL | WRITE_DAC,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    FILE_FLAG_BACKUP_SEMANTICS,
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(error);
            }
            // SAFETY: ReOpenFile returned a new handle that nothing else owns.
            let control = unsafe { File::from_raw_handle(handle as _) };
            install_private_acl(&control)
        }
        result => result,
    }
}
pub(in crate::platform) fn set_owner_only(path: &Path) -> io::Result<()> {
    let file = OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    reject_reparse(&file)?;
    install_private_acl(&file)
}
fn file_info(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file keeps the handle live and info is correctly sized writable output storage.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}
/// Beyond any journal's data, and non-negative as NtLockFile's signed offset requires.
const JOURNAL_LOCK_OFFSET: u64 = i64::MAX as u64 - 1;
fn journal_lock_position() -> windows_sys::Win32::System::IO::OVERLAPPED {
    // SAFETY: OVERLAPPED contains scalar/pointer fields whose zero values are valid;
    // offsets are set below and the event stays null for a synchronous file handle.
    let mut overlapped: windows_sys::Win32::System::IO::OVERLAPPED = unsafe { mem::zeroed() };
    overlapped.Anonymous.Anonymous.Offset = JOURNAL_LOCK_OFFSET as u32;
    overlapped.Anonymous.Anonymous.OffsetHigh = (JOURNAL_LOCK_OFFSET >> 32) as u32;
    overlapped
}
pub(in crate::platform) fn unlock_journal(file: &File) -> io::Result<()> {
    let mut overlapped = journal_lock_position();
    // SAFETY: file owns the handle; overlapped stays writable for the synchronous call and names
    // the same single byte that try_lock_journal locks.
    if unsafe {
        windows_sys::Win32::Storage::FileSystem::UnlockFileEx(
            file.as_raw_handle() as HANDLE,
            0,
            1,
            0,
            &mut overlapped,
        )
    } != 0
    {
        return Ok(());
    }
    Err(io::Error::last_os_error())
}
pub(in crate::platform) fn try_lock_journal(file: &File, exclusive: bool) -> io::Result<()> {
    let mut overlapped = journal_lock_position();
    let flags = LOCKFILE_FAIL_IMMEDIATELY
        | if exclusive {
            LOCKFILE_EXCLUSIVE_LOCK
        } else {
            0
        };
    // SAFETY: file owns the handle; overlapped stays writable for the synchronous lock
    // call and supplies a valid nonnegative byte offset. One byte is locked, not read/written.
    if unsafe {
        LockFileEx(
            file.as_raw_handle() as HANDLE,
            flags,
            0,
            1,
            0,
            &mut overlapped,
        )
    } != 0
    {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION as i32) {
        return Err(io::Error::new(io::ErrorKind::WouldBlock, error));
    }
    Err(error)
}
pub(in crate::platform) fn link_count(file: &File) -> io::Result<u64> {
    Ok(file_info(file)?.nNumberOfLinks as u64)
}
pub(in crate::platform) fn identity(file: &File) -> io::Result<FileIdentity> {
    let info = file_info(file)?;
    Ok(FileIdentity {
        device: info.dwVolumeSerialNumber as u64,
        inode: (info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64,
    })
}
pub(in crate::platform) fn path_identity(path: &Path) -> io::Result<FileIdentity> {
    identity(&open_nofollow(OpenOptions::new().read(true), path, false)?)
}
pub(in crate::platform) fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    if mode & 0o077 == 0 {
        set_owner_only(path)?;
    }
    let mut permissions = std::fs::metadata(path)?.permissions();
    permissions.set_readonly(mode & 0o200 == 0);
    std::fs::set_permissions(path, permissions)
}
pub(in crate::platform) fn mode(meta: &Metadata) -> u32 {
    (if meta.permissions().readonly() {
        0o444
    } else {
        0o666
    }) | if meta.is_dir() { 0o111 } else { 0 }
}
pub(in crate::platform) fn is_executable(path: &Path) -> bool {
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.COM;.BAT;.CMD".into());
    path.is_file()
        && path.extension().is_some_and(|ext| {
            extensions.split(';').any(|candidate| {
                ext.to_string_lossy()
                    .eq_ignore_ascii_case(candidate.trim_start_matches('.'))
            })
        })
}
pub(in crate::platform) fn open_owner_only(options: &OpenOptions, path: &Path) -> io::Result<File> {
    // New children inherit protection from an already-private parent.
    if !path.exists() {
        let parent = path.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "private file requires a parent",
            )
        })?;
        if !is_owner_only(&open_dir_nofollow(parent)?)? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "private creation requires a protected parent directory",
            ));
        }
    }
    let file = open_nofollow(options, path, false)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "private file must be a regular file",
        ));
    }
    // Ownership is decided before any DACL change, so a foreign object is never modified.
    let owned = owned_by_current_user(&file)?;
    if owned {
        install_private_acl_bound(&file, path)?;
    }
    if !owned || !is_owner_only(&file)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private file access cannot be enforced",
        ));
    }
    Ok(file)
}
pub(in crate::platform) fn create_dir_owner_only(
    builder: &DirBuilder,
    path: &Path,
) -> io::Result<()> {
    builder.create(path)?;
    if let Err(error) = set_owner_only(path) {
        // Never leave a directory carrying the parent's inherited access behind.
        let _ = std::fs::remove_dir(path);
        return Err(error);
    }
    Ok(())
}
#[cfg(test)]
mod transaction_tests;
