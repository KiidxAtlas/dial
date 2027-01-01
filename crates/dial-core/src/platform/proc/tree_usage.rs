//! CPU time used by a command: its process group plus every descendant, including those that
//! started their own group. Two readings tell a working command from one that is only waiting.

use std::collections::BTreeSet;
use std::time::Duration;

/// One reading of a command's live processes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeUsage {
    /// Total CPU time of the processes in `processes`. Exited processes are not included, so
    /// readings are comparable only while the process list is unchanged.
    pub cpu: Duration,
    /// Live processes with their command names, by PID.
    pub processes: Vec<(u32, String)>,
}

/// Reads the processes of the command led by `root`. `None` when any of them cannot be read (it
/// just exited, or belongs to another user) or the platform has no support: usage is then
/// unknown, never zero.
pub fn tree_usage(root: u32) -> Option<TreeUsage> {
    if root <= 1 {
        return None;
    }
    let entries = imp::entries()?;
    let members = members(root, &entries);
    let mut usage = TreeUsage::default();
    for entry in entries.into_iter().filter(|e| members.contains(&e.pid)) {
        usage.cpu += imp::cpu(&entry)?;
        usage.processes.push((entry.pid, entry.name));
    }
    usage.processes.sort_unstable();
    (!usage.processes.is_empty()).then_some(usage)
}

/// Descendants of the live process `root` that left its process group but not its session, as
/// `timeout` and job-control shells arrange for their children. A process that started its own
/// session detached on purpose and is not included. Read this before signalling `root`: once it
/// exits, its children are reparented and can no longer be found.
#[cfg(unix)]
pub fn regrouped_descendants(root: u32) -> Vec<super::procinfo::ProcId> {
    // SAFETY: getsid only reads process state.
    let session = |pid: u32| i32::try_from(pid).map_or(-1, |pid| unsafe { libc::getsid(pid) });
    let owner = session(root);
    if root <= 1 || owner < 0 {
        return Vec::new();
    }
    let entries = imp::entries().unwrap_or_default();
    let members = members(root, &entries);
    entries
        .iter()
        .filter(|e| members.contains(&e.pid) && e.group != root && session(e.pid) == owner)
        .filter_map(|e| super::procinfo::ProcId::of(i32::try_from(e.pid).ok()?))
        .collect()
}

#[derive(Clone, Debug, Default)]
struct Entry {
    pid: u32,
    parent: u32,
    /// Zero where the platform has no process groups.
    group: u32,
    name: String,
}

fn members(root: u32, entries: &[Entry]) -> BTreeSet<u32> {
    let mut members: BTreeSet<u32> = entries
        .iter()
        .filter(|e| e.pid == root || e.group == root)
        .map(|e| e.pid)
        .collect();
    // Entries are in no particular order, so repeat until no new child is found.
    loop {
        let before = members.len();
        for entry in entries {
            if members.contains(&entry.parent) {
                members.insert(entry.pid);
            }
        }
        if members.len() == before {
            return members;
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::Entry;
    use std::sync::OnceLock;
    use std::time::Duration;

    const PROC_PIDT_SHORTBSDINFO: libc::c_int = 13;
    const SZOMB: u32 = 5;

    /// `struct proc_bsdshortinfo` from <sys/proc_info.h>. Unlike `proc_bsdinfo`, it is readable
    /// for other users' processes, so a `sudo` child is seen instead of silently missed.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct ShortInfo {
        pid: u32,
        parent: u32,
        group: u32,
        status: u32,
        name: [u8; 16],
        flags: u32,
        ids: [u32; 6],
        reserved: u32,
    }

    #[repr(C)]
    struct Timebase {
        numer: u32,
        denom: u32,
    }

    unsafe extern "C" {
        fn mach_timebase_info(info: *mut Timebase) -> libc::c_int;
    }

    /// Reads one fixed-size `proc_pidinfo` record.
    ///
    /// # Safety
    /// `T` must be the plain C structure `flavor` fills, valid for any bit pattern.
    unsafe fn info<T>(pid: u32, flavor: libc::c_int) -> Option<T> {
        let mut out = std::mem::MaybeUninit::<T>::zeroed();
        let size = std::mem::size_of::<T>() as libc::c_int;
        // SAFETY: out is writable for `size` bytes, the exact size passed to the kernel.
        let read = unsafe {
            libc::proc_pidinfo(pid as libc::c_int, flavor, 0, out.as_mut_ptr().cast(), size)
        };
        // SAFETY: the kernel filled the whole record, and the caller vouches for its type.
        (read == size).then(|| unsafe { out.assume_init() })
    }

    pub(super) fn entries() -> Option<Vec<Entry>> {
        // SAFETY: a null buffer asks only for the process count.
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        // Leave room for processes started between the two calls.
        let mut pids = vec![0 as libc::pid_t; usize::try_from(count).ok()? + 64];
        let bytes = libc::c_int::try_from(std::mem::size_of_val(pids.as_slice())).ok()?;
        // SAFETY: pids is writable for `bytes` bytes.
        let filled = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        pids.truncate(usize::try_from(filled).ok()?);
        Some(
            pids.into_iter()
                .filter_map(|pid| {
                    // SAFETY: ShortInfo is the integer-only record this flavor fills.
                    let info: ShortInfo =
                        unsafe { info(u32::try_from(pid).ok()?, PROC_PIDT_SHORTBSDINFO) }?;
                    let end = info.name.iter().position(|b| *b == 0).unwrap_or(16);
                    (info.status != SZOMB).then(|| Entry {
                        pid: info.pid,
                        parent: info.parent,
                        group: info.group,
                        name: String::from_utf8_lossy(&info.name[..end]).into_owned(),
                    })
                })
                .collect(),
        )
    }

    pub(super) fn cpu(entry: &Entry) -> Option<Duration> {
        // SAFETY: proc_taskinfo is the integer-only record PROC_PIDTASKINFO fills.
        let task: libc::proc_taskinfo = unsafe { info(entry.pid, libc::PROC_PIDTASKINFO) }?;
        // Task times are in Mach time units, which are not nanoseconds on Apple silicon.
        static SCALE: OnceLock<(u32, u32)> = OnceLock::new();
        let (numer, denom) = *SCALE.get_or_init(|| {
            let mut base = Timebase { numer: 1, denom: 1 };
            // SAFETY: base is writable storage for the structure this call fills.
            let status = unsafe { mach_timebase_info(&mut base) };
            if status == 0 && base.denom != 0 {
                (base.numer, base.denom)
            } else {
                (1, 1)
            }
        });
        let units = u128::from(task.pti_total_user) + u128::from(task.pti_total_system);
        let nanos = units * u128::from(numer) / u128::from(denom);
        u64::try_from(nanos).ok().map(Duration::from_nanos)
    }
}

#[cfg(any(target_os = "linux", test))]
fn parse_stat(line: &str) -> Option<(Entry, u64)> {
    // The command name may contain spaces and parentheses; fields resume after the last ')'.
    let (open, close) = (line.find('(')?, line.rfind(')')?);
    let fields: Vec<&str> = line[close + 1..].split_whitespace().collect();
    if matches!(*fields.first()?, "Z" | "X") {
        return None;
    }
    let number = |index: usize| fields.get(index)?.parse::<u64>().ok();
    // After the name: state (field 3), parent (4), group (5), ... utime (14), stime (15).
    let ticks = number(11)? + number(12)?;
    let entry = Entry {
        pid: line[..open].trim().parse().ok()?,
        parent: u32::try_from(number(1)?).ok()?,
        group: u32::try_from(number(2)?).ok()?,
        name: line.get(open + 1..close)?.to_owned(),
    };
    Some((entry, ticks))
}

#[cfg(target_os = "linux")]
mod imp {
    use super::Entry;
    use std::time::Duration;

    pub(super) fn entries() -> Option<Vec<Entry>> {
        Some(
            std::fs::read_dir("/proc")
                .ok()?
                .flatten()
                .filter_map(|dir| {
                    let pid: u32 = dir.file_name().to_str()?.parse().ok()?;
                    let line = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
                    super::parse_stat(&line).map(|(entry, _)| entry)
                })
                .collect(),
        )
    }

    pub(super) fn cpu(entry: &Entry) -> Option<Duration> {
        let line = std::fs::read_to_string(format!("/proc/{}/stat", entry.pid)).ok()?;
        let (_, ticks) = super::parse_stat(&line)?;
        // SAFETY: sysconf takes a scalar and only reads system configuration.
        let hz = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).ok()?;
        ticks
            .saturating_mul(1000)
            .checked_div(hz)
            .map(Duration::from_millis)
    }
}

#[cfg(windows)]
mod imp {
    use super::Entry;
    use crate::platform::proc::{processes, procinfo::win};
    use std::time::Duration;

    pub(super) fn entries() -> Option<Vec<Entry>> {
        Some(
            processes::snapshot()
                .ok()?
                .into_iter()
                .map(|entry| Entry {
                    pid: entry.pid,
                    parent: entry.parent,
                    group: 0,
                    name: entry.image,
                })
                .collect(),
        )
    }

    pub(super) fn cpu(entry: &Entry) -> Option<Duration> {
        win::cpu(&win::open(
            i32::try_from(entry.pid).ok()?,
            win::QUERY_ACCESS,
        )?)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod imp {
    use super::Entry;
    use std::time::Duration;

    pub(super) fn entries() -> Option<Vec<Entry>> {
        None
    }

    pub(super) fn cpu(_: &Entry) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod tests;
