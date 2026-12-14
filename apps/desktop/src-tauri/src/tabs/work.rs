//! Read-only, per-engine Companion observations. Never wait on an engine under the app lock.
use super::Tab;
use crate::engine::{RpcReply, watch};
use serde_json::Value;
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

const INTERVAL: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct Work {
    session: String,
    turn: Option<String>,
    requested: Option<Instant>,
    observed: Option<Instant>,
    workers: Sample,
    jobs: Sample,
}

#[derive(Default)]
struct Sample {
    pending: Option<RpcReply>,
    counts: Option<String>,
    next: Option<String>,
}

impl Sample {
    fn receive(&mut self, project: fn(&Value) -> Option<String>) {
        let Some(reply) = &self.pending else { return };
        self.next = match reply.try_recv() {
            Ok(Ok(rows)) => project(&rows),
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            _ => None,
        };
        self.pending = None;
    }
}

fn workers(value: &Value) -> Option<String> {
    let mut running = 0;
    let mut queued = 0;
    let mut failed = 0;
    let mut done = 0;
    let mut other = 0;
    for row in value.as_array()? {
        match row["status"].as_str() {
            Some("running") => running += 1,
            Some("queued") => queued += 1,
            Some("failed") => failed += 1,
            Some("done" | "completed") => done += 1,
            _ => other += 1,
        }
    }
    Some(format!(
        "agents: {running} running, {queued} queued, {failed} failed, {done} done, {other} other"
    ))
}

fn jobs(value: &Value) -> Option<String> {
    let mut running = 0;
    let mut stopping = 0;
    let mut exited = 0;
    for row in value["jobs"].as_array()? {
        match row["running"].as_bool()? {
            true if row["stop_requested"] == true => stopping += 1,
            true => running += 1,
            false => exited += 1,
        }
    }
    Some(format!(
        "background commands: {running} running, {stopping} stopping, {exited} exited (result unverified)"
    ))
}

impl Tab {
    /// Called from the foreground project's normal update drain. Use the Activity board's
    /// compatibility/session checks for workers; never ask for process output or durable logs.
    pub(crate) fn sample_work(&mut self, now: Instant) {
        let Some(session) = self
            .session()
            .filter(|_| !self.opening_session())
            .map(str::to_owned)
        else {
            self.work = Work::default();
            return;
        };
        let Some(engine) = &self.engine else { return };
        let work = &mut self.work;
        if session != work.session || self.model.conversation.turn_run_id() != work.turn.as_deref()
        {
            *work = Work {
                session,
                turn: self.model.conversation.turn_run_id().map(str::to_owned),
                ..Work::default()
            };
        }
        // Publish the pair under the time of the request, even on a later drain. Keep
        // the previous pair (with its original age) while the next sample is in flight.
        if work.workers.pending.is_some() || work.jobs.pending.is_some() {
            work.workers.receive(workers);
            work.jobs.receive(jobs);
            if work.workers.pending.is_none() && work.jobs.pending.is_none() {
                work.workers.counts = work.workers.next.take();
                work.jobs.counts = work.jobs.next.take();
                work.observed = work.requested;
            }
        }
        if work
            .requested
            .is_some_and(|at| now.duration_since(at) < INTERVAL)
            || work.workers.pending.is_some()
            || work.jobs.pending.is_some()
        {
            return;
        }
        let running = self.model.conversation.turn_running();
        work.requested = Some(now);
        work.workers.pending = engine
            .watch(
                work.session.clone(),
                watch::Request::Workers { id: None, running },
            )
            .ok();
        work.jobs.pending = engine.rpc("list_jobs", serde_json::json!({})).ok();
    }

    pub(crate) fn work_summary(&self, now: Instant) -> Option<String> {
        let work = &self.work;
        let age = now.duration_since(work.observed?);
        if age > INTERVAL * 2
            || self.model.conversation.turn_run_id() != work.turn.as_deref()
            || self.check_scope(Some(&work.session)).is_err()
            || !matches!(
                self.model.connection(),
                crate::model::Connection::Live { .. }
            )
        {
            return None;
        }
        Some(format!(
            "; session sample ({}s ago): {}; {}",
            age.as_secs(),
            work.workers
                .counts
                .as_deref()
                .unwrap_or("agents unavailable"),
            work.jobs
                .counts
                .as_deref()
                .unwrap_or("commands unavailable")
        ))
    }
}
