use super::TICK;
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
use std::{io, os::unix::net::UnixStream, path::Path};
pub(super) type Listener = std::os::unix::net::UnixListener;
pub(super) type Stream = UnixStream;

pub(super) fn parent() -> io::Result<u32> {
    // SAFETY: getppid has no arguments.
    let pid = unsafe { libc::getppid() };
    if pid <= 1 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(pid as u32)
}

pub(super) fn bind(path: &Path) -> io::Result<Listener> {
    let listener = Listener::bind(path)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}
pub(super) fn connect(path: &Path) -> io::Result<Stream> {
    let stream = Stream::connect(path)?;
    verify_peer(&stream)?;
    stream.set_read_timeout(Some(TICK))?;
    Ok(stream)
}
pub(super) fn accept(listener: &mut Listener) -> io::Result<Stream> {
    let (stream, _) = listener.accept()?;
    verify_peer(&stream)?;
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(TICK))?;
    stream.set_write_timeout(Some(TICK))?;
    Ok(stream)
}

#[cfg(target_os = "linux")]
fn verify_peer(stream: &Stream) -> io::Result<()> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = size_of_val(&cred) as libc::socklen_t;
    // SAFETY: cred and len are writable for the supplied size; geteuid takes no arguments.
    unsafe {
        if libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &raw mut len,
        ) != 0
            || cred.uid != libc::geteuid()
            || cred.pid <= 0
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    let proc = std::path::PathBuf::from(format!("/proc/{}", cred.pid));
    let status = std::fs::read_to_string(proc.join("status"))?;
    let ppid = status
        .lines()
        .find_map(|s| s.strip_prefix("PPid:")?.trim().parse::<u32>().ok());
    if ppid != Some(parent()?) || std::fs::read_link(proc.join("exe"))? != std::env::current_exe()?
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn verify_peer(_: &Stream) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(target_os = "macos")]
// The socket path is not a credential. Check both ends against the kernel before
// exchanging data: a project subprocess is not a sibling Desktop engine.
fn verify_peer(stream: &UnixStream) -> io::Result<()> {
    if dial_core::platform::process::verify_local_peer(stream)? != parent()? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}
