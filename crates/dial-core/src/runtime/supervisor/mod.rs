//! Supervised background job registry with structured cancellation and completion wakeups.
//!
//! Replaces hand-rolled `start-thread / cancel / try_recv / delivered / wake` job loops
//! with a single reusable [`Supervised<T>`] handle and bounded [`Supervisor<T>`] registry.

use crate::platform::wake;
use crate::runtime::cancellation::Scope;
use std::collections::VecDeque;
use std::sync::mpsc;

/// Settled outcome of a [`Supervised`] job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome<T> {
    /// The worker returned a value normally.
    Completed(T),
    /// The worker thread exited or panicked without sending a result.
    Disconnected,
}

/// Error returned when [`Supervisor::spawn`] refuses or fails to start a job.
#[derive(Debug)]
pub enum SpawnError {
    LiveLimitReached { max_live: usize },
    RetentionLimitReached { max_retained: usize },
    SpawnFailed(std::io::Error),
}

impl std::fmt::Display for SpawnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LiveLimitReached { max_live } => {
                write!(f, "at most {max_live} concurrent jobs may run at once")
            }
            Self::RetentionLimitReached { max_retained } => write!(
                f,
                "collect completed jobs before starting more (retention limit {max_retained})"
            ),
            Self::SpawnFailed(err) => write!(f, "failed to spawn worker thread: {err}"),
        }
    }
}

impl std::error::Error for SpawnError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::SpawnFailed(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for SpawnError {
    fn from(err: std::io::Error) -> Self {
        Self::SpawnFailed(err)
    }
}

/// One background job running on a named thread under a child cancellation [`Scope`].
#[derive(Debug)]
pub struct Supervised<T> {
    id: String,
    scope: Scope,
    receiver: mpsc::Receiver<T>,
    outcome: Option<Outcome<T>>,
    delivered: bool,
}

impl<T: Send + 'static> Supervised<T> {
    /// Spawn a background job under `scope` and signal [`wake::signal`] when it finishes.
    pub fn spawn(
        id: impl Into<String>,
        scope: Scope,
        work: impl FnOnce(Scope) -> T + Send + 'static,
    ) -> std::io::Result<Self> {
        let id = id.into();
        let (sender, receiver) = mpsc::channel();
        let worker_scope = scope.clone();
        std::thread::Builder::new()
            .name(id.clone())
            .spawn(move || {
                let result = work(worker_scope);
                let _ = sender.send(result);
                wake::signal();
            })?;
        Ok(Self {
            id,
            scope,
            receiver,
            outcome: None,
            delivered: false,
        })
    }

    /// Non-blocking poll of the job's result channel.
    pub fn poll(&mut self) -> Option<&Outcome<T>> {
        if self.outcome.is_none() {
            match self.receiver.try_recv() {
                Ok(value) => self.outcome = Some(Outcome::Completed(value)),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.outcome = Some(Outcome::Disconnected);
                }
            }
        }
        self.outcome.as_ref()
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    pub fn cancel(&self) {
        self.scope.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.scope.is_cancelled()
    }

    pub fn is_running(&self) -> bool {
        self.outcome.is_none()
    }

    pub fn is_finished(&self) -> bool {
        self.outcome.is_some()
    }

    pub fn outcome(&self) -> Option<&Outcome<T>> {
        self.outcome.as_ref()
    }

    pub fn is_delivered(&self) -> bool {
        self.delivered
    }

    pub fn mark_delivered(&mut self) {
        self.delivered = true;
    }
}

impl<T> Drop for Supervised<T> {
    fn drop(&mut self) {
        if self.outcome.is_none() {
            self.scope.cancel();
        }
    }
}

/// Bounded registry of [`Supervised<T>`] background jobs sharing a parent cancellation [`Scope`].
#[derive(Debug)]
pub struct Supervisor<T> {
    prefix: &'static str,
    max_live: usize,
    max_retained: usize,
    sequence: u64,
    parent: Scope,
    jobs: VecDeque<Supervised<T>>,
}

impl<T: Send + 'static> Supervisor<T> {
    pub fn new(prefix: &'static str, max_live: usize, max_retained: usize) -> Self {
        Self {
            prefix,
            max_live,
            max_retained,
            sequence: 0,
            parent: Scope::root(),
            jobs: VecDeque::new(),
        }
    }

    pub fn with_parent_scope(mut self, parent: Scope) -> Self {
        self.parent = parent;
        self
    }

    /// Poll all jobs without blocking.
    pub fn pump(&mut self) {
        for job in &mut self.jobs {
            job.poll();
        }
    }

    /// Spawn a new job if concurrency and retention limits allow, returning its generated ID.
    pub fn spawn(
        &mut self,
        work: impl FnOnce(Scope) -> T + Send + 'static,
    ) -> Result<String, SpawnError> {
        self.pump();
        if self.running_count() >= self.max_live {
            return Err(SpawnError::LiveLimitReached {
                max_live: self.max_live,
            });
        }
        while self.jobs.len() >= self.max_retained {
            let Some(index) = self
                .jobs
                .iter()
                .position(|job| job.is_delivered() && job.is_finished())
            else {
                return Err(SpawnError::RetentionLimitReached {
                    max_retained: self.max_retained,
                });
            };
            self.jobs.remove(index);
        }
        self.sequence += 1;
        let id = format!("{}-{}", self.prefix, self.sequence);
        let child_scope = self.parent.child();
        let job = Supervised::spawn(id.clone(), child_scope, work)?;
        self.jobs.push_back(job);
        Ok(id)
    }

    pub fn cancel(&self, id: &str) -> bool {
        if let Some(job) = self.jobs.iter().find(|job| job.id() == id) {
            job.cancel();
            true
        } else {
            false
        }
    }

    pub fn cancel_all(&self) {
        for job in &self.jobs {
            job.cancel();
        }
    }

    pub fn running_count(&self) -> usize {
        self.jobs.iter().filter(|job| job.is_running()).count()
    }

    pub fn running_ids(&self) -> Vec<String> {
        self.jobs
            .iter()
            .filter(|job| job.is_running())
            .map(|job| job.id().to_owned())
            .collect()
    }

    pub fn has_undelivered(&self) -> bool {
        self.jobs
            .iter()
            .any(|job| !job.is_delivered() && job.is_finished())
    }

    pub fn mark_delivered(&mut self, id: &str) -> bool {
        if let Some(job) = self.jobs.iter_mut().find(|job| job.id() == id) {
            job.mark_delivered();
            true
        } else {
            false
        }
    }

    pub fn contains(&self, id: &str) -> bool {
        self.jobs.iter().any(|job| job.id() == id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Supervised<T>> {
        self.jobs.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Supervised<T>> {
        self.jobs.iter_mut()
    }
}

impl<T> Drop for Supervisor<T> {
    fn drop(&mut self) {
        self.parent.cancel();
    }
}

#[cfg(test)]
mod tests;
