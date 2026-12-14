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
    workers: Sample,
    jobs: Sample,
}

struct Counts {
    summary: String,
    active: bool,
}

#[derive(Default)]
struct Sample {
    pending: Option<RpcReply>,
    counts: Option<Counts>,
    requested: Option<Instant>,
    observed: Option<Instant>,
}

impl Sample {
    fn receive(&mut self, project: fn(&Value) -> Option<Counts>) {
        let Some(reply) = &self.pending else { return };
        self.counts = match reply.try_recv() {
            Ok(Ok(rows)) => project(&rows),
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            _ => None,
        };
        self.pending = None;
        self.observed = self.requested;
    }

    fn due(&self, now: Instant) -> bool {
        self.pending.is_none()
            && self
                .requested
                .is_none_or(|at| now.duration_since(at) >= INTERVAL)
    }

    fn fresh(&self, now: Instant) -> Option<(&Counts, Duration)> {
        let age = now.checked_duration_since(self.observed?)?;
        (age <= INTERVAL * 2).then_some((self.counts.as_ref()?, age))
    }
}

fn workers(value: &Value) -> Option<Counts> {
    let mut running = 0;
    let mut queued = 0;
    let mut failed = 0;
    let mut done = 0;
    let mut other = 0;
    for row in value.as_array()? {
        match row["status"].as_str() {
            Some("running" | "starting") => running += 1,
            Some("queued") => queued += 1,
            Some("failed") => failed += 1,
            Some("done" | "completed") => done += 1,
            _ => other += 1,
        }
    }
    Some(Counts {
        active: running + queued > 0,
        summary: format!(
            "agents: {running} running, {queued} queued, {failed} failed, {done} done, {other} other"
        ),
    })
}

fn jobs(value: &Value) -> Option<Counts> {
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
    Some(Counts {
        active: running + stopping > 0,
        summary: format!(
            "background commands: {running} running, {stopping} stopping, {exited} exited (result unverified)"
        ),
    })
}

impl Tab {
    pub(crate) const WORK_INTERVAL: Duration = INTERVAL;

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
        // One delayed RPC must not hide positive evidence from the other. Age
        // each response from dispatch, never from the drain that receives it.
        work.workers.receive(workers);
        work.jobs.receive(jobs);
        if work.workers.due(now) {
            let running = self.model.conversation.turn_running();
            work.workers.requested = Some(now);
            work.workers.pending = engine
                .watch(
                    work.session.clone(),
                    watch::Request::Workers { id: None, running },
                )
                .ok();
        }
        if work.jobs.due(now) {
            work.jobs.requested = Some(now);
            work.jobs.pending = engine.rpc("list_jobs", serde_json::json!({})).ok();
        }
    }

    fn current_work(&self) -> Option<&Work> {
        let work = &self.work;
        if self.model.conversation.turn_run_id() != work.turn.as_deref()
            || self.check_scope(Some(&work.session)).is_err()
            || !matches!(
                self.model.connection(),
                crate::model::Connection::Live { .. }
            )
        {
            return None;
        }
        Some(work)
    }

    pub(crate) fn has_active_work(&self, now: Instant) -> bool {
        self.current_work().is_some_and(|work| {
            [&work.workers, &work.jobs]
                .iter()
                .any(|sample| sample.fresh(now).is_some_and(|(counts, _)| counts.active))
        })
    }

    pub(crate) fn work_summary(&self, now: Instant) -> Option<String> {
        let work = self.current_work()?;
        let workers = work.workers.fresh(now);
        let jobs = work.jobs.fresh(now);
        let age = workers.map(|(_, age)| age).max(jobs.map(|(_, age)| age))?;
        Some(format!(
            "; session sample ({}s ago): {}; {}",
            age.as_secs(),
            workers.map_or("agents unavailable", |(c, _)| &c.summary),
            jobs.map_or("commands unavailable", |(c, _)| &c.summary)
        ))
    }
}
