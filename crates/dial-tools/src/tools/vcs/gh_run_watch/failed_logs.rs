//! Deliver metadata on the watch thread. A single cancellable worker downloads logs without
//! blocking additional failure notices or REST polling.

use std::collections::HashSet;
use std::sync::{Arc, mpsc};

use super::failure::GithubJobFailureKey;
use super::*;
use crate::tools::exec::background::plain_terminal;
use crate::tools::vcs::github_webhook::Cursor;

const LOG_TIMEOUT: Duration = Duration::from_secs(5);
type LogRequests = mpsc::Sender<u64>;
type LogResults = mpsc::Receiver<(u64, Option<String>)>;

pub(super) struct FailureProgress {
    reported: HashSet<GithubJobFailureKey>,
    logs: HashMap<u64, Option<String>>,
    requested: HashSet<u64>,
    notices: HashMap<u64, GithubJobFailure>,
    worker: Option<(LogRequests, LogResults)>,
    stop: Arc<AtomicBool>,
    webhook: Option<Cursor>,
}

impl FailureProgress {
    pub(super) fn new(webhook: Option<Cursor>) -> Self {
        Self {
            reported: HashSet::new(),
            logs: HashMap::new(),
            requested: HashSet::new(),
            notices: HashMap::new(),
            worker: None,
            stop: Arc::new(AtomicBool::new(false)),
            webhook,
        }
    }

    pub(super) fn pump(
        &mut self,
        ws: &Workspace,
        repo: &str,
        progress: &mut dyn FnMut(WatchUpdate<'_>),
    ) {
        let events = self.webhook.as_mut().map(Cursor::drain).unwrap_or_default();
        for event in events {
            let id = event.key.job_id;
            self.notify(event, progress);
            self.request(ws, repo, id);
        }
        self.collect_logs(progress);
    }

    pub(super) fn observe(
        &mut self,
        ws: &Workspace,
        repo: &str,
        run: &Run,
        progress: &mut dyn FnMut(WatchUpdate<'_>),
    ) {
        for job in &run.jobs {
            if is_failed_job(job) {
                if let Some(failure) = GithubJobFailure::from_poll(repo, run, job) {
                    self.notify(failure, progress);
                }
                self.request(ws, repo, job.id);
            }
        }
    }

    fn notify(&mut self, failure: GithubJobFailure, progress: &mut dyn FnMut(WatchUpdate<'_>)) {
        if self.reported.insert(failure.key.dedupe_key()) {
            progress(WatchUpdate::Failure(&failure));
            self.notices.insert(failure.key.job_id, failure);
        }
    }

    fn request(&mut self, ws: &Workspace, repo: &str, job_id: u64) {
        if !self.requested.insert(job_id) {
            return;
        }
        let worker = self
            .worker
            .get_or_insert_with(|| spawn_worker(ws, repo, self.stop.clone()));
        if worker.0.send(job_id).is_err() {
            self.logs.insert(job_id, None);
        }
    }

    fn collect_logs(&mut self, progress: &mut dyn FnMut(WatchUpdate<'_>)) {
        let Some((_, receiver)) = &self.worker else {
            return;
        };
        loop {
            match receiver.try_recv() {
                Ok((id, full)) => {
                    if let (Some(failure), Some(tail)) = (
                        self.notices.remove(&id),
                        full.as_deref()
                            .and_then(|log| tail_log_lines(log, TAIL_DEFAULT)),
                    ) {
                        let tail = plain_terminal(&tail);
                        let start = tail.ceil_char_boundary(tail.len().saturating_sub(2048));
                        let text = format!(
                            "GitHub Actions log tail for {}:\n{}",
                            failure.job_url(),
                            &tail[start..]
                        );
                        progress(WatchUpdate::FailureLog(&failure, &text));
                    }
                    self.logs.insert(id, full);
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    for id in &self.requested {
                        self.logs.entry(*id).or_insert(None);
                    }
                    break;
                }
            }
        }
    }

    pub(super) fn finish(
        mut self,
        runs: &[Run],
        tail: usize,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(WatchUpdate<'_>),
    ) -> Result<Vec<FailedLog>, String> {
        let pairs = failed_pairs(runs);
        loop {
            check_cancel(cancel)?;
            self.collect_logs(progress);
            if pairs.iter().all(|(_, job)| self.logs.contains_key(&job.id)) {
                break;
            }
            sleep(WAIT_SLICE);
        }
        Ok(pairs
            .into_iter()
            .map(|(run, job)| {
                let full = self.logs.remove(&job.id).flatten();
                let tail = full.as_deref().and_then(|log| tail_log_lines(log, tail));
                FailedLog {
                    run,
                    job,
                    full,
                    tail,
                }
            })
            .collect())
    }
}

impl Drop for FailureProgress {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn spawn_worker(ws: &Workspace, repo: &str, stop: Arc<AtomicBool>) -> (LogRequests, LogResults) {
    let (request, pending) = mpsc::channel();
    let (complete, results) = mpsc::channel();
    let (ws, repo) = (ws.clone(), repo.to_owned());
    #[cfg(test)]
    let override_program = super::super::gh_common::test_support::gh_override();
    // If the worker cannot start, its receiver disconnects, leaving logs unavailable.
    let _ = std::thread::Builder::new()
        .name("dial-github-job-logs".into())
        .spawn(move || {
            #[cfg(test)]
            let _override = override_program.as_deref().map(|program| {
                super::super::gh_common::test_support::GhOverride::install(std::path::Path::new(
                    program,
                ))
            });
            for job_id in pending {
                let Ok(log) = fetch_job_log(&ws, &repo, job_id, LOG_TIMEOUT, &stop) else {
                    break;
                };
                if complete.send((job_id, log)).is_err() {
                    break;
                }
            }
        });
    (request, results)
}

#[cfg(test)]
mod tests;
