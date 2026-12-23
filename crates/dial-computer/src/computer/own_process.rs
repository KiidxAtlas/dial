//! The Dial processes hosting this session, so keyboard input can stay out of Dial's own window.

/// This process and its ancestors whose executable name starts with `dial`, such as the Desktop
/// app above `dial rpc`. A terminal hosting the TUI is deliberately not matched, and neither is a
/// Dial build under test, which is not an ancestor.
pub(super) fn dial_ancestors() -> &'static [u32] {
    static FOUND: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();
    FOUND.get_or_init(|| {
        let mut found = Vec::new();
        let mut pid = std::process::id();
        // Bounded in case a reused parent id forms a cycle.
        for _ in 0..16 {
            let Some((parent, name)) = process(pid) else {
                break;
            };
            if name.to_ascii_lowercase().starts_with("dial") {
                found.push(pid);
            }
            if parent <= 1 || parent == pid {
                break;
            }
            pid = parent;
        }
        found
    })
}

/// Parent id and executable file name.
#[cfg(target_os = "macos")]
fn process(pid: u32) -> Option<(u32, String)> {
    let id = libc::pid_t::try_from(pid).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = i32::try_from(size_of::<libc::proc_bsdinfo>()).ok()?;
    let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: both buffers are live and passed with their exact sizes; the record is read only
    // after the kernel reports that it filled all of it.
    let (parent, length) = unsafe {
        if libc::proc_pidinfo(
            id,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        ) != size
        {
            return None;
        }
        let length = libc::proc_pidpath(id, path.as_mut_ptr().cast(), path.len() as u32);
        (info.assume_init().pbi_ppid, length)
    };
    let path = String::from_utf8_lossy(path.get(..usize::try_from(length).ok()?)?);
    let name = path.rsplit('/').next()?.to_owned();
    Some((parent, name))
}

#[cfg(target_os = "linux")]
fn process(pid: u32) -> Option<(u32, String)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name may contain spaces and parentheses; fields resume after the last ')'.
    let (head, rest) = stat.rsplit_once(')')?;
    let name = head.split_once('(')?.1.to_owned();
    let parent = rest.split_whitespace().nth(1)?.parse().ok()?;
    Some((parent, name))
}

#[cfg(windows)]
fn process(pid: u32) -> Option<(u32, String)> {
    let entry = dial_core::platform::proc::processes::snapshot()
        .ok()?
        .into_iter()
        .find(|entry| entry.pid == pid)?;
    Some((entry.parent, entry.image))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn process(_pid: u32) -> Option<(u32, String)> {
    None
}
