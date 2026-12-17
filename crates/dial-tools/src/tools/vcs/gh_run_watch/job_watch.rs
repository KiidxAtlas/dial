//! Incremental job notifications for the approved idle monitor. Joining GitHub I/O is
//! never required on the terminal thread; stopping the source cancels any in-flight poll.

use super::failure::GithubJobFailureKey;
use super::github_webhook::Cursor;
use super::*;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

const POLL_INTERVAL: Duration = Duration::from_secs(15);
const RATE_LIMIT_INTERVAL: Duration = Duration::from_secs(60);

enum PollUpdate {
    Failure(GithubJobFailure),
    Finished(PollState, Result<(), String>),
}

pub(in crate::tools) struct JobWatch {
    workspace: Workspace,
    repo: String,
    head: String,
    next_poll: Instant,
    cancel: Arc<AtomicBool>,
    state: Option<PollState>,
    in_flight: Option<Receiver<PollUpdate>>,
    webhook: Option<Cursor>,
    delivered: HashSet<GithubJobFailureKey>,
    terminal_error: Option<String>,
}

#[derive(Default)]
pub(super) struct PollState {
    cache: JobsCache,
    reported: HashSet<GithubJobFailureKey>,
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
            return Err("head_sha must be the full 40-character GitHub commit SHA. Resolve the intended commit first (e.g. `git rev-parse --verify HEAD` for the local tip); don't pass a branch or short SHA.".into());
        }
        let webhook = github_webhook::subscribe(&repo, head);
        Ok(Self {
            workspace: ws.clone(),
            repo,
            head: head.to_ascii_lowercase(),
            next_poll: Instant::now(),
            cancel: Arc::new(AtomicBool::new(false)),
            state: Some(PollState::default()),
            in_flight: None,
            webhook,
            delivered: HashSet::new(),
            terminal_error: None,
        })
    }

    pub(in crate::tools) fn label(&self) -> String {
        format!("GitHub Actions {} @ {}", self.repo, self.head)
    }

    pub(in crate::tools) fn poll(&mut self) -> Result<Vec<GithubJobFailure>, String> {
        let mut events = self.webhook.as_mut().map(Cursor::drain).unwrap_or_default();
        if let Some(receiver) = &self.in_flight {
            loop {
                match receiver.try_recv() {
                    Ok(PollUpdate::Failure(failure)) => events.push(failure),
                    // Deliver already-discovered failures before handling any later poll error.
                    Ok(PollUpdate::Finished(mut state, result)) => {
                        self.in_flight = None;
                        self.next_poll = Instant::now() + POLL_INTERVAL;
                        match result {
                            Ok(()) => state.rate_limits = 0,
                            Err(error)
                                if is_rate_limited(&error)
                                    && state.rate_limits < MAX_POLL_FAILURES =>
                            {
                                state.rate_limits += 1;
                                self.next_poll = Instant::now() + RATE_LIMIT_INTERVAL;
                            }
                            Err(error) => {
                                self.state = Some(state);
                                self.terminal_error = Some(error);
                                break;
                            }
                        }
                        self.state = Some(state);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.in_flight = None;
                        self.terminal_error = Some("GitHub poll worker stopped".into());
                        break;
                    }
                }
            }
        }
        events.retain(|failure| self.delivered.insert(failure.key.dedupe_key()));
        if !events.is_empty() {
            return Ok(events);
        }
        if let Some(error) = self.terminal_error.take() {
            return Err(error);
        }
        if self.in_flight.is_none() && Instant::now() >= self.next_poll {
            let mut state = self.state.take().ok_or("GitHub poll state unavailable")?;
            let (workspace, repo, head, cancel) = (
                self.workspace.clone(),
                self.repo.clone(),
                self.head.clone(),
                self.cancel.clone(),
            );
            let (sender, receiver) = mpsc::channel();
            std::thread::Builder::new()
                .name("dial-github-job-watch".into())
                .spawn(move || {
                    let result = state.collect(&workspace, &repo, &head, &cancel, &mut |failure| {
                        let _ = sender.send(PollUpdate::Failure(failure));
                    });
                    let _ = sender.send(PollUpdate::Finished(state, result));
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
        emit: &mut dyn FnMut(GithubJobFailure),
    ) -> Result<(), String> {
        check_cancel(cancel)?;
        fetch_runs_for_commit(ws, repo, head, cancel, &mut self.cache, &mut |run| {
            for job in &run.jobs {
                if let Some(failure) = GithubJobFailure::from_poll(repo, run, job)
                    && self.reported.insert(failure.key.clone())
                {
                    emit(failure);
                }
            }
        })?;
        Ok(())
    }
}
