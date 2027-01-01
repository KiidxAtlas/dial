//! Finds web servers already running on this computer, so the empty browser page can list them.
//!
//! Only loopback addresses and a short list of ports development servers use by default are tried,
//! plus those this chat announced, with one `HEAD /` each. A port that does not answer HTTP is left
//! out. Servers Dial started can also be stopped from there.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use dial_core::platform::procinfo::ProcId;

pub const DEV_PORTS: [u16; 24] = [
    1313, 1420, 3000, 3001, 3002, 3003, 4000, 4173, 4200, 4321, 5000, 5173, 5174, 5175, 5500, 6006,
    8000, 8001, 8080, 8081, 8501, 8888, 9000, 9090,
];
const TIMEOUT: Duration = Duration::from_millis(250);

/// Those of `ports` that answer as a web server, in the same order.
pub fn answering(ports: &[u16]) -> Vec<u16> {
    thread::scope(|scope| {
        let checks: Vec<_> = ports
            .iter()
            .map(|&port| scope.spawn(move || answers(port).then_some(port)))
            .collect();
        checks
            .into_iter()
            .filter_map(|check| check.join().ok().flatten())
            .collect()
    })
}

/// Development servers listen on either loopback family, and `localhost` reaches both.
fn answers(port: u16) -> bool {
    [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ]
    .into_iter()
    .any(|host| speaks_http(SocketAddr::new(host, port), port).unwrap_or(false))
}

fn speaks_http(addr: SocketAddr, port: u16) -> std::io::Result<bool> {
    let mut stream = TcpStream::connect_timeout(&addr, TIMEOUT)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    write!(
        stream,
        "HEAD / HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n"
    )?;
    let mut head = [0; 1024];
    let read = stream.read(&mut head)?;
    let head = String::from_utf8_lossy(&head[..read]);
    // macOS answers on 5000 for AirPlay, which is not a page to preview.
    Ok(head.starts_with("HTTP/") && !head.contains("AirTunes"))
}

/// A running web server. `stop` is set only when Dial started it and can stop it safely.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Server {
    pub url: String,
    pub port: u16,
    /// What is listening, such as `node vite.js`. `None` when the system cannot tell.
    pub program: Option<String>,
    pub command: Option<String>,
    pub stop: Option<StopId>,
}

/// The exact process a Stop was offered for, so a reused port or PID is never stopped instead.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopId {
    pid: i32,
    /// Decimal text: start times do not fit a JavaScript number.
    start: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Process {
    pub pid: u32,
    pub parent: u32,
    /// Zero where the platform has no process groups.
    pub group: u32,
    pub command: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub pid: u32,
    /// Stop the whole process group: the command that started the server, with its helpers.
    pub group: bool,
}

/// The servers answering on `ports`, with their programs where the system reports them.
pub fn list(ports: &[u16]) -> Vec<Server> {
    let mut ports = ports.to_vec();
    ports.sort_unstable();
    ports.dedup();
    let ports = answering(&ports);
    if ports.is_empty() {
        return Vec::new();
    }
    let (listeners, processes) = (system::listeners(&ports), system::processes());
    ports
        .into_iter()
        .map(|port| {
            let owners = owners(&listeners, port);
            let command = owners.first().and_then(|pid| {
                let process = processes.iter().find(|process| process.pid == *pid)?;
                Some(process.command.clone())
            });
            Server {
                url: url(port),
                port,
                program: command.as_deref().and_then(program),
                command,
                stop: target(&processes, &owners, std::process::id())
                    .and_then(identity)
                    .map(|id| StopId {
                        pid: id.pid,
                        start: id.start.to_string(),
                    }),
            }
        })
        .collect()
}

/// Stops the server on `port` if it is still the one `expected` was offered for.
pub fn stop(port: u16, expected: &StopId) -> Result<(), String> {
    let owners = owners(&system::listeners(&[port]), port);
    if owners.is_empty() {
        return Ok(());
    }
    let changed = || "This server changed since it was listed, so nothing was stopped.".to_owned();
    let target = target(&system::processes(), &owners, std::process::id()).ok_or_else(changed)?;
    let id = identity(target).ok_or_else(changed)?;
    if id.pid != expected.pid || id.start.to_string() != expected.start {
        return Err(changed());
    }
    let listening: Vec<ProcId> = owners
        .iter()
        .filter_map(|&pid| ProcId::of(i32::try_from(pid).ok()?))
        .collect();
    end(id, target.group, &listening);
    if listening.iter().any(ProcId::alive) {
        return Err(format!("The server on port {port} is still running."));
    }
    Ok(())
}

fn url(port: u16) -> String {
    format!("http://localhost:{port}/")
}

fn identity(target: Target) -> Option<ProcId> {
    ProcId::of(i32::try_from(target.pid).ok()?)
}

fn owners(listeners: &[(u32, u16)], port: u16) -> Vec<u32> {
    let mut owners: Vec<u32> = listeners
        .iter()
        .filter(|(_, at)| *at == port)
        .map(|(pid, _)| *pid)
        .collect();
    owners.sort_unstable();
    owners.dedup();
    owners
}

/// What to stop for a port held by `owners`, or `None` unless every owner leads to one target
/// that `desktop` started through an engine or terminal.
pub(super) fn target(processes: &[Process], owners: &[u32], desktop: u32) -> Option<Target> {
    let mut targets = owners.iter().map(|&pid| owned(processes, pid, desktop));
    let first = targets.next()??;
    targets.all(|target| target == Some(first)).then_some(first)
}

fn owned(processes: &[Process], pid: u32, desktop: u32) -> Option<Target> {
    let find = |pid: u32| processes.iter().find(|process| process.pid == pid);
    let mut chain = vec![find(pid)?];
    while chain.last()?.pid != desktop {
        let parent = find(chain.last()?.parent)?;
        if chain.iter().any(|process| process.pid == parent.pid) {
            return None;
        }
        chain.push(parent);
    }
    // The last two are Desktop and its own child: an engine or a terminal's shell, never a server.
    let below = chain.len().checked_sub(2).filter(|&count| count > 0)?;
    let group = chain[0].group;
    let leader = chain[..below].iter().any(|process| process.pid == group);
    // A local model shares its engine's group, and so can one started by `dial` in a terminal.
    let with_dial = chain
        .iter()
        .any(|process| process.group == group && is_engine(&process.command));
    Some(if group != 0 && leader && !with_dial {
        Target {
            pid: group,
            group: true,
        }
    } else {
        Target { pid, group: false }
    })
}

/// Dial itself, as opposed to the shell it runs each command in.
fn is_engine(command: &str) -> bool {
    let mut words = command.split_whitespace();
    words
        .next()
        .is_some_and(|path| matches!(file_name(path), "dial" | "dial.exe"))
        && words.next() != Some("__embedded-shell")
}

fn file_name(path: &str) -> &str {
    path.trim_matches('"')
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
}

/// `node /x/vite.js --port 1` reads as `node vite.js`; other programs by their own name.
pub(super) fn program(command: &str) -> Option<String> {
    let mut words = command.split_whitespace();
    let name = file_name(words.next()?);
    let runs_scripts = ["node", "python", "ruby", "bun", "deno", "php"]
        .iter()
        .any(|runtime| name.to_ascii_lowercase().starts_with(runtime));
    Some(match words.next() {
        Some(script) if runs_scripts && !script.starts_with('-') => {
            format!("{name} {}", file_name(script))
        }
        _ => name.to_owned(),
    })
}

/// Waits for every process in `ids` to exit; false when `limit` passes first.
fn exited(ids: &[ProcId], limit: Duration) -> bool {
    let end = Instant::now() + limit;
    while ids.iter().any(ProcId::alive) {
        if Instant::now() >= end {
            return false;
        }
        thread::sleep(Duration::from_millis(50));
    }
    true
}

/// Asks first, so a server can clean up, then forces whatever still listens.
#[cfg(unix)]
fn end(id: ProcId, group: bool, listening: &[ProcId]) {
    let signal = |signal| {
        if group {
            id.signal_group(signal)
        } else {
            id.signal(signal)
        }
    };
    signal(libc::SIGTERM);
    if !exited(listening, Duration::from_secs(5)) {
        signal(libc::SIGKILL);
        // The group's leader may already be gone, which leaves the group unverifiable.
        for id in listening {
            id.signal(libc::SIGKILL);
        }
        exited(listening, Duration::from_secs(2));
    }
}

#[cfg(windows)]
fn end(id: ProcId, _group: bool, listening: &[ProcId]) {
    if id.alive() {
        // A failure shows as a listener that is still alive.
        let _ = dial_core::platform::process::terminate_tree(id.pid as u32, 1);
    }
    exited(listening, Duration::from_secs(5));
}

/// Listening sockets and processes from the system's own tools. Empty when a tool is missing or
/// fails, which only means no Stop is offered.
#[cfg(unix)]
mod system {
    use super::Process;
    use std::path::Path;
    use std::process::Command;
    use std::time::Duration;

    fn output(tools: &[&str], args: &[&str]) -> String {
        let Some(tool) = tools.iter().find(|tool| Path::new(tool).is_file()) else {
            return String::new();
        };
        // `lsof` exits 1 when any one port has no listener, so its status says nothing here.
        crate::updates::run_bounded(Command::new(tool).args(args), Duration::from_secs(3))
            .map(|output| output.stdout)
            .unwrap_or_default()
    }

    pub fn listeners(ports: &[u16]) -> Vec<(u32, u16)> {
        let ports: Vec<_> = ports.iter().map(u16::to_string).collect();
        let text = output(
            &["/usr/sbin/lsof", "/usr/bin/lsof"],
            &[
                "-nP",
                &format!("-iTCP:{}", ports.join(",")),
                "-sTCP:LISTEN",
                "-Fpn",
            ],
        );
        let (mut pid, mut found) = (None, Vec::new());
        for line in text.lines() {
            if let Some(field) = line.strip_prefix('p') {
                pid = field.parse().ok();
            } else if let Some(name) = line.strip_prefix('n')
                && let Some(pid) = pid
                && let Some(port) = name.rsplit(':').next().and_then(|port| port.parse().ok())
            {
                found.push((pid, port));
            }
        }
        found
    }

    pub fn processes() -> Vec<Process> {
        output(
            &["/bin/ps", "/usr/bin/ps"],
            &["axww", "-o", "pid=,ppid=,pgid=,command="],
        )
        .lines()
        .filter_map(|line| {
            let mut rest = line;
            let mut number = || {
                let (field, after) = rest.trim_start().split_once(' ')?;
                rest = after;
                field.parse().ok()
            };
            let (pid, parent, group) = (number()?, number()?, number()?);
            Some(Process {
                pid,
                parent,
                group,
                command: rest.trim().to_owned(),
            })
        })
        .collect()
    }
}

#[cfg(windows)]
mod system {
    use super::Process;
    use dial_core::platform::processes;

    pub fn listeners(ports: &[u16]) -> Vec<(u32, u16)> {
        processes::listeners()
            .unwrap_or_default()
            .into_iter()
            .filter(|at| at.protocol.starts_with("tcp") && ports.contains(&at.port))
            .map(|at| (at.pid, at.port))
            .collect()
    }

    pub fn processes() -> Vec<Process> {
        let entries = processes::snapshot().unwrap_or_default();
        let created = |pid| processes::details(pid).map(|details| details.created);
        entries
            .into_iter()
            .filter_map(|entry| {
                let details = processes::details(entry.pid)?;
                // Windows keeps a dead parent's PID, which a newer process may now use.
                let parent = created(entry.parent)
                    .filter(|&at| at <= details.created)
                    .map_or(0, |_| entry.parent);
                Some(Process {
                    pid: entry.pid,
                    parent,
                    group: 0,
                    command: details.command_line.unwrap_or(entry.image),
                })
            })
            .collect()
    }
}
