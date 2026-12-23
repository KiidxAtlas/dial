//! Foreground tool work that moves to the background owner once its process looks stuck.
use super::{AdoptedJob, Idle, ToolJob};
use crate::tools::{
    ToolOutput, exec::execution, integrations::ext::Registry, surface::outcome::Effects,
};
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, AtomicU32, Ordering},
    mpsc::{Receiver, RecvTimeoutError, sync_channel},
};
use std::time::{Duration, Instant};

/// Idle time before a tool is handed over. Shorter than for a background job, because the agent can
/// do nothing else while it waits.
const REPORT_AFTER: Duration = Duration::from_secs(30);
const SAMPLE_EVERY: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(50);

/// What the running work reports about its process.
pub struct Activity {
    pid: AtomicU32,
    last_output: Mutex<Instant>,
}

impl Activity {
    fn new() -> Self {
        Self {
            pid: AtomicU32::new(0),
            last_output: Mutex::new(Instant::now()),
        }
    }
    pub fn started(&self, pid: u32) {
        self.pid.store(pid, Ordering::Release);
        self.output();
    }
    pub fn output(&self) {
        *self
            .last_output
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }
    fn quiet(&self) -> Duration {
        self.last_output
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .elapsed()
    }
}

/// Owned work: it stops when the flag is raised and reports its process through [`Activity`].
pub type Work = Box<dyn FnOnce(&AtomicBool, &Activity) -> ToolOutput + Send>;

/// Runs `work` and returns its result, or a launch receipt if its process went idle and `registry`
/// could take it as a background job. When it cannot, the work stays here until it ends.
pub fn run_until_stuck(
    registry: &Registry,
    tool: &str,
    cancel: &AtomicBool,
    work: Work,
) -> ToolOutput {
    let mut idle = Idle::default();
    idle.report_after = REPORT_AFTER;
    idle.sample_every = SAMPLE_EVERY;
    run_watched(registry, tool, cancel, work, idle)
}

fn run_watched(
    registry: &Registry,
    tool: &str,
    cancel: &AtomicBool,
    work: Work,
    mut idle: Idle,
) -> ToolOutput {
    let stop = Arc::new(AtomicBool::new(false));
    let activity = Arc::new(Activity::new());
    let (sender, receiver) = sync_channel(1);
    let worker = (stop.clone(), activity.clone());
    if let Err(error) = std::thread::Builder::new()
        .name("dial-custom-tool".into())
        .spawn(move || {
            let (stop, activity) = worker;
            // Process facts are recorded per thread, so they are collected on this one.
            let _ = sender.send(execution::run(&stop, || work(&stop, &activity)));
        })
    {
        return ToolOutput::err(format!("starting tool: {error}")).with_effects(Effects::None);
    }
    let receiver = Arc::new(Mutex::new(receiver));
    let mut refused = false;
    loop {
        if let Some(output) = settled(&receiver) {
            return output;
        }
        if cancel.load(Ordering::Acquire) {
            stop.store(true, Ordering::Release);
            continue;
        }
        let pid = activity.pid.load(Ordering::Acquire);
        if refused || pid == 0 {
            continue;
        }
        idle.observe(Instant::now(), activity.quiet(), || {
            crate::platform::tree_usage::tree_usage(pid)
        });
        let Some(stall) = idle.current() else {
            continue;
        };
        let (job_receiver, job_stop) = (receiver.clone(), stop.clone());
        let job = ToolJob {
            name: None,
            command: format!("tool: {tool}"),
            work: Box::new(move |cancel| {
                loop {
                    if let Some(output) = settled(&job_receiver) {
                        return output;
                    }
                    if cancel.load(Ordering::Acquire) {
                        job_stop.store(true, Ordering::Release);
                    }
                }
            }),
        };
        match execution::adopt_into(registry, AdoptedJob::Tool(job)) {
            Ok(id) => {
                let mut output = ToolOutput::ok(format!(
                    "possible stall: `{tool}` has had {}, so it moved to the background as job {id}, still running. It has not finished, may still change files, and is stopped if this session ends. You are notified when it ends; do not call it again meanwhile. Use `jobs` (action=wait or kill) to wait for it or stop it.",
                    stall.describe()
                ));
                output.data = Some(serde_json::json!({"background_job": id}));
                return output;
            }
            Err(_) => refused = true,
        }
    }
}

/// The finished result, or `None` after a short wait.
fn settled(receiver: &Mutex<Receiver<ToolOutput>>) -> Option<ToolOutput> {
    let receiver = receiver.lock().unwrap_or_else(PoisonError::into_inner);
    match receiver.recv_timeout(POLL) {
        Ok(output) => Some(output),
        Err(RecvTimeoutError::Timeout) => None,
        Err(RecvTimeoutError::Disconnected) => {
            Some(ToolOutput::err("tool ended without a result").with_effects(Effects::Unknown))
        }
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests;
