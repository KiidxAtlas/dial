use super::TICK;
use std::{
    io,
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::Path,
};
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
    let mut pid: libc::pid_t = 0;
    let mut len = size_of_val(&pid) as libc::socklen_t;
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = size_of::<libc::proc_bsdinfo>() as i32;
    let mut exe = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: all output buffers have the supplied size and remain live through the calls.
    // Read the process record only after a complete result.
    unsafe {
        if libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &raw mut len,
        ) != 0
            || pid <= 0
            || libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            ) != size
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let info = info.assume_init();
        let n = libc::proc_pidpath(pid, exe.as_mut_ptr().cast(), exe.len() as u32);
        if info.pbi_uid != libc::geteuid()
            || info.pbi_ppid != libc::getppid() as u32
            || info.pbi_ppid <= 1
            || n <= 0
            || exe.get(..n as usize)
                != Some(std::env::current_exe()?.as_os_str().as_encoded_bytes())
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(())
}
