use std::io;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus};

/// Verify the peer runs this executable under this user and return its parent PID.
#[cfg(target_os = "macos")]
pub fn verify_local_peer(stream: &std::os::unix::net::UnixStream) -> io::Result<u32> {
    use std::os::fd::AsRawFd;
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
            || n <= 0
            || exe.get(..n as usize)
                != Some(std::env::current_exe()?.as_os_str().as_encoded_bytes())
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(info.pbi_ppid)
    }
}

fn pid(value: u32) -> io::Result<libc::pid_t> {
    libc::pid_t::try_from(value)
        .ok()
        .filter(|pid| *pid > 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid process id"))
}

fn check(result: libc::c_int) -> io::Result<()> {
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Serialize pipe creation and fork together on platforms without atomic close-on-exec pipes.
/// All core spawn paths share this guard, including detached and ordinary children: an unrelated
/// child inheriting a writer can otherwise prevent EOF after the owning process group is killed.
static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(in crate::platform) fn spawn(command: &mut Command) -> io::Result<Child> {
    let _spawning = SPAWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    #[cfg(target_os = "linux")]
    {
        launcher::spawn(command)
    }
    #[cfg(not(target_os = "linux"))]
    {
        command.spawn()
    }
}

/// Linux delivers a parent-death signal (`PR_SET_PDEATHSIG`, used by bubblewrap's
/// `--die-with-parent`) when the *thread* that forked the child exits, not the process. Tool
/// calls run on short-lived threads, so a sandboxed background job forked there was killed as
/// soon as its call returned. Every child is therefore forked by one thread that lives as long as
/// Dial, and a parent-death signal still means that Dial itself exited.
#[cfg(target_os = "linux")]
mod launcher {
    use std::io;
    use std::process::{Child, Command};
    use std::sync::{Arc, Mutex, OnceLock, mpsc};

    type Job = (Arc<Mutex<Command>>, mpsc::SyncSender<io::Result<Child>>);

    static LAUNCHER: OnceLock<Option<mpsc::Sender<Job>>> = OnceLock::new();

    fn start() -> Option<mpsc::Sender<Job>> {
        let (jobs, received) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("dial-spawn".to_owned())
            .spawn(move || {
                for (command, reply) in received {
                    let mut command = command
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    // Keep the launcher alive: Linux children tie PDEATHSIG to this thread.
                    let child =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| command.spawn()))
                            .unwrap_or_else(|_| {
                                Err(io::Error::other("process launcher panicked while spawning"))
                            });
                    let _ = reply.send(child);
                }
            })
            .ok()?;
        Some(jobs)
    }

    pub(super) fn spawn(command: &mut Command) -> io::Result<Child> {
        let jobs = LAUNCHER.get_or_init(start).as_ref().ok_or_else(|| {
            io::Error::other("cannot start the process launcher thread; nothing was spawned")
        })?;
        // The command travels to the launcher and back, so callers keep inspecting it afterwards.
        let job = Arc::new(Mutex::new(std::mem::replace(command, Command::new(""))));
        let (reply, result) = mpsc::sync_channel(1);
        let lost = || io::Error::other("the process launcher thread stopped");
        let child = match jobs.send((Arc::clone(&job), reply)) {
            Ok(()) => result.recv().unwrap_or_else(|_| Err(lost())),
            Err(_) => Err(lost()),
        };
        // Restore even on channel errors: shell callers inspect Command to remove temp scripts.
        *command = std::mem::replace(
            &mut *job
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            Command::new(""),
        );
        child
    }
}

pub(in crate::platform) fn spawn_group(command: &mut Command) -> io::Result<Child> {
    spawn(command.process_group(0))
}

// glibc exposes the resource as an unsigned enum; macOS and musl take an int.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
type RlimitResource = libc::c_uint;
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
type RlimitResource = libc::c_int;

/// Apply one POSIX `setrlimit(2)` bound, clamping against the current hard limit so lowering a
/// resource never fails with `EPERM` when the parent environment already enforces a tighter cap.
fn apply_rlimit(resource: RlimitResource, limit: u64) -> io::Result<()> {
    // SAFETY: `rlimit` is a plain C struct; `getrlimit`/`setrlimit` are async-signal-safe syscalls.
    unsafe {
        let mut current = std::mem::zeroed::<libc::rlimit>();
        if libc::getrlimit(resource, &mut current) != 0 {
            return Err(io::Error::last_os_error());
        }
        let requested = libc::rlim_t::try_from(limit).unwrap_or(libc::rlim_t::MAX);
        let clamped_max = if current.rlim_max == libc::RLIM_INFINITY {
            requested
        } else {
            requested.min(current.rlim_max)
        };
        let clamped_cur = if current.rlim_cur == libc::RLIM_INFINITY {
            clamped_max
        } else {
            clamped_max.min(current.rlim_cur)
        };
        let next = libc::rlimit {
            rlim_cur: clamped_cur,
            rlim_max: clamped_max,
        };
        if libc::setrlimit(resource, &next) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Apply all configured POSIX `setrlimit(2)` bounds in the current process.
/// Async-signal-safe: invokes only `getrlimit`/`setrlimit` on stack values, so it may be
/// called directly from a `CommandExt::pre_exec` closure (including PTY child setup).
pub(in crate::platform) fn apply_resource_limits(
    limits: crate::platform::process::ResourceLimits,
) -> io::Result<()> {
    if let Some(secs) = limits.max_cpu_secs {
        apply_rlimit(libc::RLIMIT_CPU, secs)?;
    }
    if let Some(bytes) = limits.max_memory_bytes {
        apply_rlimit(libc::RLIMIT_AS, bytes)?;
    }
    if let Some(bytes) = limits.max_file_size_bytes {
        apply_rlimit(libc::RLIMIT_FSIZE, bytes)?;
    }
    if let Some(files) = limits.max_open_files {
        apply_rlimit(libc::RLIMIT_NOFILE, files)?;
    }
    if let Some(procs) = limits.max_processes {
        apply_rlimit(libc::RLIMIT_NPROC, u64::from(procs))?;
    }
    Ok(())
}

pub(in crate::platform) fn spawn_group_limited(
    command: &mut Command,
    limits: crate::platform::process::ResourceLimits,
) -> io::Result<Child> {
    // SAFETY: The closure runs between fork and exec and invokes only async-signal-safe
    // `getrlimit`/`setrlimit` syscalls on plain stack values copied by value.
    unsafe {
        command.pre_exec(move || apply_resource_limits(limits));
    }
    spawn(command.process_group(0))
}

pub(in crate::platform) fn spawn_detached(command: &mut Command) -> io::Result<Child> {
    // SAFETY: `setsid` is async-signal-safe and touches no parent memory.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    spawn(command)
}

pub(in crate::platform) fn kill_group(leader: u32) -> io::Result<()> {
    // SAFETY: killpg only signals; the caller owns the group it names.
    check(unsafe { libc::killpg(pid(leader)?, libc::SIGKILL) })
}

pub(in crate::platform) fn terminate_group(leader: u32) -> io::Result<()> {
    // SAFETY: killpg only signals; the caller owns the group it names.
    check(unsafe { libc::killpg(pid(leader)?, libc::SIGTERM) })
}

/// `kill(2)` / `killpg(2)` failures: a missing process or group is `NotFound`, everything else is
/// passed through.
fn map_missing(error: io::Error) -> io::Error {
    if error.raw_os_error() == Some(libc::ESRCH) {
        io::Error::new(io::ErrorKind::NotFound, "no such process")
    } else {
        error
    }
}

pub(in crate::platform) fn signal_pid(target: u32, signal: i32) -> io::Result<()> {
    // SAFETY: kill only signals; the caller names the process and signal.
    check(unsafe { libc::kill(pid(target)?, signal) }).map_err(map_missing)
}

pub(in crate::platform) fn signal_group(leader: u32, signal: i32) -> io::Result<()> {
    // SAFETY: killpg only signals; the caller names the group and signal.
    check(unsafe { libc::killpg(pid(leader)?, signal) }).map_err(map_missing)
}

#[cfg(any(test, feature = "test-support"))]
pub(in crate::platform) fn alive(target: u32) -> bool {
    // SAFETY: signal 0 only checks existence and permission.
    pid(target).is_ok_and(|pid| unsafe { libc::kill(pid, 0) } == 0)
}

pub(in crate::platform) fn is_group_leader(target: u32) -> bool {
    // SAFETY: getpgid only reads process state.
    pid(target).is_ok_and(|pid| unsafe { libc::getpgid(pid) } == pid)
}

pub(in crate::platform) fn exited(child: &Child) -> io::Result<bool> {
    // SAFETY: zeroed siginfo_t is a valid out-parameter; WNOWAIT leaves the child unreaped.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: child is owned and unreaped; info is valid writable siginfo_t storage.
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            child.id() as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if result == -1 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted {
            return Ok(false);
        }
        return Err(error);
    }
    // SAFETY: waitid filled `info` (si_pid stays 0 when no child changed state).
    Ok(unsafe { info.si_pid() } != 0)
}

/// Blocks until `child` exits or `timeout` elapses, without reaping it. The kernel reports the
/// exit on a descriptor that is waited on directly, so no thread or polling loop is involved.
pub(in crate::platform) fn wait_exited(
    child: &Child,
    timeout: std::time::Duration,
) -> io::Result<bool> {
    wait_exit_event(child.id() as libc::pid_t, timeout)
}

/// Linux: a pidfd becomes readable when its process exits.
#[cfg(target_os = "linux")]
fn wait_exit_event(pid: libc::pid_t, timeout: std::time::Duration) -> io::Result<bool> {
    use std::os::fd::{FromRawFd, OwnedFd};
    // SAFETY: pidfd_open takes a pid and flags only; the returned descriptor is owned below.
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if raw < 0 {
        let error = io::Error::last_os_error();
        // ESRCH: the process was already exited and reaped, so there is nothing to wait for.
        return if error.raw_os_error() == Some(libc::ESRCH) {
            Ok(true)
        } else {
            Err(error)
        };
    }
    // SAFETY: `raw` is a fresh descriptor from pidfd_open and is owned only here.
    let pidfd = unsafe { OwnedFd::from_raw_fd(raw as libc::c_int) };
    let millis = timeout.as_millis().min(i32::MAX as u128) as libc::c_int;
    let mut fds = [libc::pollfd {
        fd: std::os::fd::AsRawFd::as_raw_fd(&pidfd),
        events: libc::POLLIN,
        revents: 0,
    }];
    // SAFETY: `fds` is a valid one-element array for the duration of the call.
    let ready = unsafe { libc::poll(fds.as_mut_ptr(), 1, millis) };
    if ready < 0 {
        let error = io::Error::last_os_error();
        // An interrupted wait reports "not yet"; callers re-check their state and wait again.
        return if error.kind() == io::ErrorKind::Interrupted {
            Ok(false)
        } else {
            Err(error)
        };
    }
    Ok(ready > 0)
}

/// macOS and BSD: `EVFILT_PROC` with `NOTE_EXIT` delivers the exit event for one pid.
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
))]
fn wait_exit_event(pid: libc::pid_t, timeout: std::time::Duration) -> io::Result<bool> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    // SAFETY: kqueue takes no pointer arguments; the returned descriptor is owned below.
    let raw = unsafe { libc::kqueue() };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` is a fresh descriptor from kqueue and is owned only here.
    let queue = unsafe { OwnedFd::from_raw_fd(raw) };
    let change = libc::kevent {
        ident: pid as libc::uintptr_t,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    // SAFETY: zeroed kevent is a valid out-parameter for kevent(2).
    let mut event: libc::kevent = unsafe { std::mem::zeroed() };
    let limit = libc::timespec {
        tv_sec: timeout.as_secs() as libc::time_t,
        tv_nsec: timeout.subsec_nanos() as libc::c_long,
    };
    // SAFETY: one change and one event slot, both valid for the call; `limit` outlives it.
    let count = unsafe { libc::kevent(queue.as_raw_fd(), &change, 1, &mut event, 1, &limit) };
    if count < 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted {
            return Ok(false);
        }
        return Err(error);
    }
    if count == 0 {
        return Ok(false);
    }
    if event.flags & libc::EV_ERROR != 0 {
        // Registration failed: ESRCH means the pid is already gone (exited and reaped).
        return if event.data as libc::c_int == libc::ESRCH {
            Ok(true)
        } else {
            Err(io::Error::from_raw_os_error(event.data as i32))
        };
    }
    Ok(true)
}

pub(in crate::platform) fn exit_signal(status: &ExitStatus) -> Option<i32> {
    status.signal()
}

pub(in crate::platform) fn forget_group(_leader: u32) {}

#[cfg(test)]
mod tests;
