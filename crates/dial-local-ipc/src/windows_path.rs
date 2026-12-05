//! Handle-relative discovery paths. Do not resolve shortcuts, junctions, or remote names.
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io,
    mem::{size_of, size_of_val},
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, Prefix},
    ptr::{null, null_mut},
};
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT,
            FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
        },
    },
    Win32::{
        Foundation::{
            ERROR_INVALID_NAME, ERROR_REPARSE_POINT_ENCOUNTERED, OBJ_CASE_INSENSITIVE,
            OBJ_DONT_REPARSE, RtlNtStatusToDosError, UNICODE_STRING,
        },
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, FILE_TRAVERSE, FileAttributeTagInfo, GetDriveTypeW,
            GetFileInformationByHandleEx, SYNCHRONIZE,
        },
        System::{IO::IO_STATUS_BLOCK, WindowsProgramming::DRIVE_FIXED},
    },
};

/// Open a directory by path on a fixed local drive, without traversing any reparse points.
/// The returned handle pins the directory for [`open_no_reparse_file`]. The caller still owns
/// any identity or ACL policy for that handle.
pub fn open_local_dir(path: &Path, access: u32) -> io::Result<File> {
    if path.components().any(|part| part == Component::ParentDir) {
        return Err(invalid_name());
    }
    let path = std::path::absolute(path)?;
    let mut parts = path.components();
    let (Some(Component::Prefix(prefix)), Some(Component::RootDir)) = (parts.next(), parts.next())
    else {
        return Err(invalid_name());
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
        return Err(invalid_name());
    };
    let root = [u16::from(drive), b':' as u16, b'\\' as u16, 0];
    // SAFETY: root is a NUL-terminated drive root. Its drive class must be local and fixed.
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return Err(invalid_name());
    }
    let root = OpenOptions::new()
        .access_mode(FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(format!("{}:\\", char::from(drive)))?;
    reject_reparse(&root)?;
    let mut name = Vec::new();
    for part in parts {
        let Component::Normal(part) = part else {
            return Err(invalid_name());
        };
        if !name.is_empty() {
            name.push(b'\\' as u16);
        }
        append_name(&mut name, part)?;
    }
    open_relative(&root, name, access, FILE_DIRECTORY_FILE)
}

/// Open exactly one file name in the pinned directory. This does not follow a reparse point
/// (including a junction or symlink) and refuses directories and alternate data streams.
pub fn open_no_reparse_file(root: &File, name: &OsStr, access: u32) -> io::Result<File> {
    let mut wide = Vec::new();
    append_name(&mut wide, name)?;
    open_relative(root, wide, access, FILE_NON_DIRECTORY_FILE)
}

fn invalid_name() -> io::Error {
    io::Error::from_raw_os_error(ERROR_INVALID_NAME as i32)
}

fn append_name(wide: &mut Vec<u16>, name: &OsStr) -> io::Result<()> {
    if name.is_empty() || name == "." || name == ".." {
        return Err(invalid_name());
    }
    for unit in name.encode_wide() {
        if [0, b':' as u16, b'/' as u16, b'\\' as u16].contains(&unit) {
            return Err(invalid_name());
        }
        wide.push(unit);
    }
    Ok(())
}

fn open_relative(root: &File, mut name: Vec<u16>, access: u32, options: u32) -> io::Result<File> {
    if name.is_empty() {
        return Err(invalid_name());
    }
    let len = u16::try_from(name.len().saturating_mul(2)).map_err(|_| invalid_name())?;
    let name = UNICODE_STRING {
        Length: len,
        MaximumLength: len,
        Buffer: name.as_mut_ptr(),
    };
    let attrs = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: root.as_raw_handle(),
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        SecurityDescriptor: null_mut(),
        SecurityQualityOfService: null_mut(),
    };
    let mut handle = null_mut();
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: the root is pinned, attrs and counted name are readable, outputs are valid,
    // and synchronous open retains no caller buffers. OBJ_DONT_REPARSE refuses ancestor
    // reparse as well as final redirection; the final object is additionally inspected.
    let result = unsafe {
        NtCreateFile(
            &mut handle,
            access | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            &attrs,
            &mut status,
            null(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_OPEN,
            options | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
            null(),
            0,
        )
    };
    if result < 0 {
        // SAFETY: converts a scalar NTSTATUS with no pointers.
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(result) } as i32,
        ));
    }
    // SAFETY: successful NtCreateFile returns a fresh owned file handle.
    let file = unsafe { File::from_raw_handle(handle) };
    reject_reparse(&file)?;
    Ok(file)
}

fn reject_reparse(file: &File) -> io::Result<()> {
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: live file handle and a correctly sized writable output.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileAttributeTagInfo,
            (&raw mut info).cast(),
            size_of_val(&info) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::from_raw_os_error(
            ERROR_REPARSE_POINT_ENCOUNTERED as i32,
        ));
    }
    Ok(())
}
