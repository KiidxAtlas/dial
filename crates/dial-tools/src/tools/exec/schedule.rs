//! Admission after authorization. A lane only orders work: a predecessor's result never
//! grants access, suppresses a launch or passes a check. No command text or logs are shared.
use crate::tools::Workspace;
use parking_lot::{Condvar, Mutex};
use std::collections::VecDeque;
use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub(crate) struct Schedule {
    lanes: Mutex<VecDeque<(PathBuf, u64)>>,
    changed: Condvar,
    hash: RandomState,
    samples: Mutex<VecDeque<(u64, Duration)>>,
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
    key: PathBuf,
    id: u64,
}

impl Ticket {
    pub(super) fn reserve(ws: &Workspace, cwd: &Path, command: &str) -> Option<Arc<Self>> {
        let key = lane(ws, cwd, command)?;
        let id = super::execution::next_instance();
        ws.schedule.lanes.lock().push_back((key.clone(), id));
        Some(Arc::new(Self {
            schedule: ws.schedule.clone(),
            key,
            id,
        }))
    }

    fn first(&self, lanes: &VecDeque<(PathBuf, u64)>) -> bool {
        lanes
            .iter()
            .find(|(key, _)| key == &self.key)
            .is_some_and(|(_, id)| *id == self.id)
    }

    pub(super) fn ready(&self) -> bool {
        self.first(&self.schedule.lanes.lock())
    }

    pub(super) fn wait(&self, stop: impl Fn() -> bool) -> bool {
        let mut lanes = self.schedule.lanes.lock();
        while !stop() {
            if self.first(&lanes) {
                return true;
            }
            // A foreground cancellation flag can be set without a scheduler wake.
            self.schedule
                .changed
                .wait_for(&mut lanes, Duration::from_millis(100));
        }
        false
    }

    pub(super) fn release(&self) {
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
