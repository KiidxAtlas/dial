//! Admission after authorization. A lane only orders work: a predecessor's result never
//! grants access, suppresses a launch or passes a check. No command text or logs are shared.
//! Lanes order builds of one directory within a session; [`build_slots`]
//! bound heavy builds across every session on the machine.
pub(crate) mod build_slots;

use crate::tools::Workspace;
use build_slots::{Build, Slot, Slots};
use parking_lot::{Condvar, Mutex};
use std::collections::VecDeque;
use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub(crate) struct Schedule {
    lanes: Mutex<VecDeque<(PathBuf, u64)>>,
    changed: Condvar,
    hash: RandomState,
    samples: Mutex<VecDeque<(u64, Duration)>>,
    space_noted: Mutex<Option<Instant>>,
}

impl Schedule {
    /// Whether the session has not been told about low disk space for `every`; marks it told.
    pub(super) fn space_note_due(&self, every: Duration) -> bool {
        let mut noted = self.space_noted.lock();
        let due = noted.is_none_or(|at| at.elapsed() >= every);
        if due {
            *noted = Some(Instant::now());
        }
        due
    }
}

/// Restrict serialization to literal finite builds. Don't hold a build lane for a server,
/// a shell pipeline, an interactive job or a command with its own target configuration.
/// Test runs are excluded too: Cargo's lock covers their build phase, and holding the lane while
/// tests execute would only delay other builds.
fn lane(ws: &Workspace, cwd: &Path, script: &str) -> Option<PathBuf> {
    if script.contains("CARGO_TARGET_DIR") {
        return None;
    }
    let command = super::bash_interceptor::sole_command(script)?;
    let words = crate::runtime::arguments::split_words(&command);
    let (program, args) = words.split_first()?;
    match Path::new(program).file_name()?.to_str()? {
        "cargo" | "cargo.exe" => {
            let args = match args {
                [first, rest @ ..] if first.starts_with('+') => rest,
                _ => args,
            };
            if !matches!(
                args.first()?.as_str(),
                "build" | "b" | "check" | "c" | "clippy" | "doc" | "rustc"
            ) || args.iter().any(|s| {
                matches!(s.as_str(), "--help" | "-h" | "--watch")
                    || s.starts_with("--config")
                    || s.starts_with("--target-dir")
            }) {
                return None;
            }
            Some(
                std::env::var_os("CARGO_TARGET_DIR")
                    .map(|dir| cwd.join(dir))
                    .or_else(|| ws.cargo_target_dir())
                    .unwrap_or_else(|| ws.root().join("target")),
            )
        }
        "npm" | "npm.cmd" | "pnpm" | "yarn" | "bun" if matches!(args, [verb] if matches!(verb.as_str(), "install" | "ci")) => {
            Some(cwd.join("node_modules"))
        }
        _ => None,
    }
}

pub(super) type Run = (Option<Arc<Ticket>>, Timing);
pub(super) struct Ticket {
    schedule: Arc<Schedule>,
    /// The build directory this command shares with others in the session, if known.
    lane: Option<PathBuf>,
    id: u64,
    machine: Option<Machine>,
}

/// A heavy build's claim on one of the machine-wide slots.
struct Machine {
    slots: Arc<Slots>,
    build: Build,
    hold: Mutex<Hold>,
    supervised: AtomicBool,
}

enum Hold {
    /// Queued since the first attempt, or not tried yet.
    Waiting(Option<Instant>),
    Held(#[allow(dead_code, reason = "held for its lock")] Slot),
    /// Given back, or admitted without a slot.
    Done,
}

impl Machine {
    fn admit(&self) -> bool {
        let mut hold = self.hold.lock();
        let Hold::Waiting(since) = &mut *hold else {
            return true;
        };
        let queued = since.get_or_insert_with(Instant::now).elapsed();
        match self.slots.try_take() {
            Ok(Some(slot)) => *hold = Hold::Held(slot),
            Ok(None) if queued < build_slots::MAX_QUEUE => return false,
            // The limit is advisory: neither a long queue nor unusable lock files stop a build.
            Ok(None) | Err(_) => *hold = Hold::Done,
        }
        true
    }

    fn holding(&self) -> bool {
        matches!(*self.hold.lock(), Hold::Held(_))
    }
}

impl Ticket {
    pub(super) fn reserve(ws: &Workspace, cwd: &Path, command: &str) -> Option<Arc<Self>> {
        let lane = lane(ws, cwd, command);
        let machine = ws.build_slots.as_ref().and_then(|slots| {
            Some(Machine {
                slots: slots.clone(),
                build: build_slots::classify(command)?,
                hold: Mutex::new(Hold::Waiting(None)),
                supervised: AtomicBool::new(false),
            })
        });
        if lane.is_none() && machine.is_none() {
            return None;
        }
        let id = super::execution::next_instance();
        if let Some(key) = &lane {
            ws.schedule.lanes.lock().push_back((key.clone(), id));
        }
        Some(Arc::new(Self {
            schedule: ws.schedule.clone(),
            lane,
            id,
            machine,
        }))
    }

    fn first(&self, lanes: &VecDeque<(PathBuf, u64)>) -> bool {
        let Some(lane) = &self.lane else {
            return true;
        };
        lanes
            .iter()
            .find(|(key, _)| key == lane)
            .is_some_and(|(_, id)| *id == self.id)
    }

    /// Whether the command may start. The first `true` takes a machine slot if one is needed.
    pub(super) fn ready(&self) -> bool {
        // A build still behind its own session's lane must not hold a slot others could use.
        self.first(&self.schedule.lanes.lock()) && self.machine.as_ref().is_none_or(Machine::admit)
    }

    /// The reason the command is queued, when that is the machine-wide limit.
    pub(super) fn machine_queue(&self) -> Option<String> {
        let machine = self.machine.as_ref()?;
        matches!(*machine.hold.lock(), Hold::Waiting(Some(_))).then(|| {
            format!(
                "queued for a build slot: this machine runs at most {} heavy {} at once across all Dial sessions",
                machine.slots.limit(),
                if machine.slots.limit() == 1 { "build" } else { "builds" },
            )
        })
    }

    pub(super) fn wait(&self, stop: impl Fn() -> bool) -> bool {
        while !stop() {
            if self.ready() {
                return true;
            }
            let mut lanes = self.schedule.lanes.lock();
            // Neither a foreground cancellation flag nor another session's slot wakes this one.
            self.schedule
                .changed
                .wait_for(&mut lanes, Duration::from_millis(100));
        }
        false
    }

    /// Give the slot back once the command led by `pid` stops compiling, so running tests or a
    /// server does not hold up other builds. Its exit releases the ticket in any case.
    pub(super) fn supervise(self: &Arc<Self>, pid: u32) {
        let Some(machine) = &self.machine else {
            return;
        };
        if !machine.holding() || machine.supervised.swap(true, Ordering::AcqRel) {
            return;
        }
        let ticket = Arc::downgrade(self);
        let _ = std::thread::Builder::new()
            .name("dial-build-slot".into())
            .spawn(move || {
                let started = Instant::now();
                let mut compiled = started;
                loop {
                    std::thread::sleep(build_slots::SAMPLE_EVERY);
                    let Some(ticket) = ticket.upgrade() else {
                        return;
                    };
                    let Some(machine) = ticket.machine.as_ref().filter(|m| m.holding()) else {
                        return;
                    };
                    // An unreadable process tree says nothing, so it counts as compiling.
                    if machine.build == Build::Opaque
                        || crate::platform::tree_usage::tree_usage(pid).is_none_or(|usage| {
                            usage
                                .processes
                                .iter()
                                .any(|(_, name)| build_slots::is_compiler(name))
                        })
                    {
                        compiled = Instant::now();
                    }
                    if compiled.elapsed() >= build_slots::COMPILER_GONE
                        || started.elapsed() >= build_slots::MAX_HOLD
                    {
                        *machine.hold.lock() = Hold::Done;
                        return;
                    }
                }
            });
    }

    pub(super) fn release(&self) {
        if let Some(machine) = &self.machine {
            *machine.hold.lock() = Hold::Done;
        }
        let mut lanes = self.schedule.lanes.lock();
        if let Some(index) = lanes.iter().position(|(_, id)| *id == self.id) {
            lanes.remove(index);
            self.schedule.changed.notify_all();
        }
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.release();
    }
}

/// Bounded, workspace-local estimates. Hashes are advisory only, never execution identities.
pub(super) struct Timing {
    schedule: Arc<Schedule>,
    key: u64,
    pub(super) started: Instant,
    pub(super) typical: Option<u64>,
}

impl Timing {
    pub(super) fn new(ws: &Workspace, cwd: &Path, command: &str) -> Self {
        let schedule = ws.schedule.clone();
        let key = schedule
            .hash
            .hash_one((ws.root(), cwd, command, ws.cargo_target_dir()));
        let mut times: Vec<_> = schedule
            .samples
            .lock()
            .iter()
            .rev()
            .filter_map(|(k, d)| (*k == key).then_some(*d))
            .take(7)
            .collect();
        times.sort_unstable();
        let typical = (times.len() >= 3)
            .then(|| times[times.len() / 2].as_secs())
            .filter(|s| *s > 0);
        Self {
            schedule,
            key,
            started: Instant::now(),
            typical,
        }
    }

    pub(super) fn record(self) {
        let mut samples = self.schedule.samples.lock();
        if samples.len() >= 128 {
            samples.pop_front();
        }
        samples.push_back((self.key, self.started.elapsed()));
    }
}

#[cfg(test)]
mod tests;
