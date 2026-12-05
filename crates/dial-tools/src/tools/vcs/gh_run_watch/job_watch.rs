//! Incremental job notifications for the approved idle monitor. Joining GitHub I/O is
//! never required on the terminal thread; stopping the source cancels any in-flight poll.

use super::*;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

const POLL_INTERVAL: Duration = Duration::from_secs(15);
const RATE_LIMIT_INTERVAL: Duration = Duration::from_secs(60);
pub(super) const LOG_TIMEOUT: Duration = Duration::from_secs(5);

type JobKey = (u64, u64); // run ID, job ID (GitHub assigns new job IDs on rerun)
type PollResult = (PollState, Result<Vec<String>, String>);

pub(in crate::tools) struct JobWatch {
    workspace: Workspace,
    repo: String,
    head: String,
    next_poll: Instant,
    cancel: Arc<AtomicBool>,
    state: Option<PollState>,
    in_flight: Option<Receiver<PollResult>>,
}

#[derive(Default)]
pub(super) struct PollState {
    cache: JobsCache,
    reported: HashSet<JobKey>,
    rate_limits: u32,
}

impl JobWatch {
    pub(in crate::tools) fn new(ws: &Workspace, repo: &str, head: &str) -> Result<Self, String> {
        let parsed = repo_ref(repo);
        if repo.len() > 300
            || parsed
                .slug
                .split('/')
                .any(|part| matches!(part, "." | ".."))
        {
            return Err("github_repo must be [HOST/]OWNER/REPO".into());
        }
        let repo = checked_repo(repo)?;
        let repo = if parsed.host.is_none() {
            format!("github.com/{repo}")
        } else {
            repo
        };
        if head.len() != 40 || !head.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("head_sha must be the full 40-character GitHub commit SHA".into());
        }
        Ok(Self {
            workspace: ws.clone(),
            repo,
            head: head.to_ascii_lowercase(),
            next_poll: Instant::now(),
            cancel: Arc::new(AtomicBool::new(false)),
            state: Some(PollState::default()),
            in_flight: None,
        })
    }

    pub(in crate::tools) fn label(&self) -> String {
        format!("GitHub Actions {} @ {}", self.repo, self.head)
    }

    pub(in crate::tools) fn poll(&mut self) -> Result<Vec<String>, String> {
        if let Some(receiver) = &self.in_flight {
            let (mut state, result) = match receiver.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return Ok(Vec::new()),
                Err(TryRecvError::Disconnected) => return Err("GitHub poll worker stopped".into()),
            };
            self.in_flight = None;
            self.next_poll = Instant::now() + POLL_INTERVAL;
            match &result {
                Ok(_) => state.rate_limits = 0,
                Err(error) if is_rate_limited(error) && state.rate_limits < MAX_POLL_FAILURES => {
                    state.rate_limits += 1;
                    self.next_poll = Instant::now() + RATE_LIMIT_INTERVAL;
                    self.state = Some(state);
                    return Ok(Vec::new());
                }
                _ => {}
            }
            self.state = Some(state);
            return result;
        }
        if Instant::now() >= self.next_poll {
            let mut state = self.state.take().ok_or("GitHub poll state unavailable")?;
            let (workspace, repo, head, cancel) = (
                self.workspace.clone(),
                self.repo.clone(),
                self.head.clone(),
                self.cancel.clone(),
            );
            let (sender, receiver) = mpsc::sync_channel(1);
            std::thread::Builder::new()
                .name("dial-github-job-watch".into())
                .spawn(move || {
                    let result = state.collect(&workspace, &repo, &head, &cancel);
                    let _ = sender.send((state, result));
                })
                .map_err(|error| format!("starting GitHub poll worker: {error}"))?;
            self.in_flight = Some(receiver);
        }
        Ok(Vec::new())
    }
}

impl Drop for JobWatch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl PollState {
    pub(super) fn collect(
        &mut self,
        ws: &Workspace,
        repo: &str,
        head: &str,
        cancel: &AtomicBool,
    ) -> Result<Vec<String>, String> {
        check_cancel(cancel)?;
        let runs = fetch_runs_for_commit(ws, repo, head, cancel, &mut self.cache)?;
        let mut events = Vec::new();
        for run in runs {
            for job in &run.jobs {
                let key = (run.id, job.id);
                if job.status.as_deref() != Some("completed")
                    || !is_failed_job(job)
                    || job.conclusion.as_deref() == Some("cancelled")
                    || !self.reported.insert(key)
                {
                    continue;
                }
                let log = fetch_job_log(ws, repo, job.id, LOG_TIMEOUT, cancel)?;
                events.push(render_failure(repo, &run, job, log.as_deref()));
            }
        }
        Ok(events)
    }
}

pub(super) fn render_failure(repo: &str, run: &Run, job: &Job, log: Option<&str>) -> String {
    use crate::tools::exec::background::plain_terminal;

    let field = |value: &str| plain_terminal(value).chars().take(200).collect::<String>();
    let repo = repo_ref(repo);
    let host = effective_host(&repo);
    let mut text = format!(
        "GitHub Actions job {} [{}] in {} (run {}, job {}).\nhttps://{host}/{}/actions/runs/{}/job/{}",
        field(&job.name),
        job_state(job),
        field(run.workflow_name.as_deref().unwrap_or("unknown workflow")),
        run.id,
        job.id,
        repo.slug,
        run.id,
        job.id,
    );
    if let Some(step) = &job.failed_step {
        text.push_str(&format!("\nFailed step: {}", field(step)));
    }
    match log.and_then(|log| tail_log_lines(log, TAIL_DEFAULT)) {
        Some(tail) => {
            let tail = plain_terminal(&tail);
            let start = tail.ceil_char_boundary(tail.len().saturating_sub(2048));
            text.push_str("\nLog tail (bounded):\n");
            text.push_str(&tail[start..]);
        }
        None => text.push_str("\nLog tail unavailable; see the job link for logs."),
    }
    text
}
