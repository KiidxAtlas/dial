//! Sibling-only replay transport over a local, owner-only named pipe.
use super::TICK;
use dial_core::platform::{
    PrivatePipeListener, WindowsPipeStream, atomic, processes, same_user_pipe_client_pid,
};
use std::{
    fs::OpenOptions,
    io::{self, Read, Write},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    process,
};
use windows_sys::{
    Win32::{
        Storage::FileSystem::{
            FILE_FLAG_OVERLAPPED, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
        },
        System::{
            Com::CoCreateGuid,
            Pipes::GetNamedPipeServerProcessId,
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
    },
    core::GUID,
};

pub(super) type Stream = WindowsPipeStream;
pub(super) type Listener = PrivatePipeListener;
const PREAMBLE: [u8; 1] = *b"R";

fn parent_of(entries: &[processes::Entry], pid: u32) -> io::Result<u32> {
    entries
        .iter()
        .find(|entry| entry.pid == pid && entry.parent != 0)
        .map(|entry| entry.parent)
        .ok_or_else(|| io::ErrorKind::PermissionDenied.into())
}

pub(super) fn parent() -> io::Result<u32> {
    parent_of(&processes::snapshot()?, process::id())
}

// Compare the full, lossless image paths without requesting access to process memory.
fn image(pid: u32) -> io::Result<Vec<u16>> {
    // SAFETY: scalar arguments only; check the returned handle before taking ownership.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: OpenProcess returned a fresh handle owned by this call.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut path = vec![0; 32768];
    let mut len = path.len() as u32;
    // SAFETY: handle is live and len specifies the writable capacity in UTF-16 units.
    if unsafe {
        QueryFullProcessImageNameW(
            handle.as_raw_handle(),
            PROCESS_NAME_WIN32,
            path.as_mut_ptr(),
            &mut len,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    path.truncate(len as usize);
    Ok(path)
}

fn verify(pid: u32) -> io::Result<()> {
    let entries = processes::snapshot()?;
    let own = process::id();
    if parent_of(&entries, pid)? != parent_of(&entries, own)? || image(pid)? != image(own)? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub(super) fn bind(path: &Path) -> io::Result<Listener> {
    let mut id = GUID::default();
    // SAFETY: id is valid writable GUID storage.
    if unsafe { CoCreateGuid(&mut id) } != 0 {
        return Err(io::Error::other("could not generate replay pipe name"));
    }
    let mut nonce = [0; 16];
    nonce[..4].copy_from_slice(&id.data1.to_le_bytes());
    nonce[4..6].copy_from_slice(&id.data2.to_le_bytes());
    nonce[6..8].copy_from_slice(&id.data3.to_le_bytes());
    nonce[8..].copy_from_slice(&id.data4);
    let listener = Listener::bind(nonce)?;
    atomic::write_private_volatile(path, listener.address().as_bytes())
        .map_err(io::Error::other)?;
    Ok(listener)
}

fn timed(stream: Stream) -> io::Result<Stream> {
    stream.set_read_timeout(Some(TICK))?;
    stream.set_write_timeout(Some(TICK))?;
    Ok(stream)
}

pub(super) fn connect(path: &Path) -> io::Result<Stream> {
    let bytes = atomic::read_private(path)
        .map_err(io::Error::other)?
        .ok_or(io::ErrorKind::NotFound)?;
    let address = std::str::from_utf8(&bytes).map_err(|_| io::ErrorKind::InvalidData)?;
    if !address
        .strip_prefix(r"\\.\pipe\dial-rpc-")
        .is_some_and(|nonce| nonce.len() == 32 && nonce.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_OVERLAPPED)
        .security_qos_flags(SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION)
        .open(address)?;
    let mut pid = 0;
    // SAFETY: file owns a live pipe handle and pid is writable output storage.
    if unsafe { GetNamedPipeServerProcessId(file.as_raw_handle(), &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    verify(pid)?;
    let mut stream = timed(Stream::new(file.into()))?;
    stream.write_all(&PREAMBLE)?;
    Ok(stream)
}

pub(super) fn accept(listener: &mut Listener) -> io::Result<Stream> {
    let mut stream = timed(listener.accept()?)?;
    // Impersonation for SID verification requires one prior read on this instance.
    let mut byte = [0];
    stream.read_exact(&mut byte)?;
    if byte != PREAMBLE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    verify(same_user_pipe_client_pid(stream.as_handle())?)?;
    Ok(stream)
}
