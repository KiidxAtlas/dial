//! Queued output consumers use the ordinary live worker launch, but do not run a
//! thread, acquire a provider slot or create an isolated copy until inputs exist.
use super::{LiveTasks, Readiness, SlotWork, Ui, body_status, epoch_ms, settle_result, slot};
use crate::agent::workers::child_transcript::ChildTranscript;
use serde_json::json;
use std::sync::{Arc, atomic::Ordering};

pub(super) struct PendingOutputWorker {
    pub(super) work: SlotWork,
    pub(super) transcript: Option<Arc<ChildTranscript>>,
    pub(super) limit: usize,
    pub(super) plan_mode: bool,
    pub(super) label: String,
    pub(super) wake: super::mailbox::Wake,
    pub(super) lease_owner: Option<(super::Layout, String)>,
    pub(super) role: super::Config,
}

pub(super) fn pending_phase(readiness: Readiness) -> String {
    match readiness {
        Readiness::Waiting(keys) => format!("waiting for {}", keys.join(", ")),
        Readiness::Ready => "waiting for worker capacity".into(),
        Readiness::Blocked(_) => "output dependency blocked".into(),
    }
}

impl LiveTasks {
    pub(super) fn executing_workers(&self) -> usize {
        self.jobs
            .iter()
            .filter(|(id, job)| {
                job.worker.is_some() || (job.running() && !self.pending_outputs.contains_key(*id))
            })
            .count()
    }

    pub(super) fn advance_output_workers(&mut self, plan_mode: bool, ui: &mut dyn Ui) {
        let mut ids: Vec<_> = self.pending_outputs.keys().cloned().collect();
        ids.sort_by_key(|id| id.trim_start_matches("task-").parse::<u64>().unwrap_or(0));
        let mut executing = self.executing_workers();
        for id in ids {
            let Some((job, pending)) = self.jobs.get(&id).zip(self.pending_outputs.get(&id)) else {
                continue;
            };
            let readiness = self.outputs.readiness(&id);
            let cancelled = job.interrupt.load(Ordering::SeqCst);
            let terminal = if cancelled {
                Some(("cancelled", "worker cancelled before launch".into()))
            } else if plan_mode != pending.plan_mode {
                Some((
                    "incomplete",
                    "plan mode changed before worker launch; submit a new task".into(),
                ))
            } else if let Readiness::Blocked(reason) = &readiness {
                Some(("incomplete", reason.clone()))
            } else {
                None
            };
            if let Some((status, reason)) = terminal {
                self.settle_pending_output(&id, status, &reason, Some(ui));
                continue;
            }
            if !matches!(readiness, Readiness::Ready) || executing >= pending.limit {
                let phase = pending_phase(readiness);
                if body_status(&job.body)["phase"] != phase {
                    job.body.progress(&phase, 0);
                }
                continue;
            }
            let Some(permit) = super::super::task_slots::reserve(&pending.role) else {
                let phase = pending_phase(Readiness::Ready);
                if body_status(&job.body)["phase"] != phase {
                    job.body.progress(&phase, 0);
                }
                continue;
            };
            let Some(PendingOutputWorker {
                work,
                transcript,
                label,
                wake,
                lease_owner,
                ..
            }) = self.pending_outputs.remove(&id)
            else {
                continue;
            };
            let lease = match lease_owner
                .map(|(layout, session)| {
                    crate::agent::workers::worker_resume::lease(&layout, &session, &id)
                })
                .transpose()
            {
                Ok(lease) => lease,
                Err(error) => {
                    self.finish_unstarted_output(
                        &id,
                        "failed",
                        &format!("worker lease acquisition failed: {error:#}"),
                        transcript.as_deref(),
                        Some(ui),
                    );
                    continue;
                }
            };
            if let Err(error) = self.team.enlist(&id, &label, wake) {
                self.finish_unstarted_output(
                    &id,
                    "failed",
                    &error,
                    transcript.as_deref(),
                    Some(ui),
                );
                continue;
            }
            let body = job.body.clone();
            let mut data = body_status(&body);
            if let Some(fields) = data.as_object_mut() {
                fields.remove("waiting_for_outputs");
            }
            data["phase"] = json!("starting");
            let now = epoch_ms();
            if let Some(queued) = data["started_ms"].as_u64() {
                data["input_wait_ms"] = json!(now.saturating_sub(queued));
            }
            data["started_ms"] = json!(now);
            body.settle(String::new(), Some(data), crate::runtime::Phase::Running);
            let work = Box::new(move |slot: &mut slot::SlotState| {
                let _lease = lease;
                let _slot = super::super::task_slots::enter_reserved(permit);
                work(slot);
            });
            match slot::run_on(Default::default(), work, format!("dial-{id}")) {
                Ok(worker) => {
                    if let Some(job) = self.jobs.get_mut(&id) {
                        job.worker = Some(worker);
                    }
                    executing += 1;
                }
                Err(error) => self.finish_unstarted_output(
                    &id,
                    "failed",
                    &format!("starting live subagent: {error}"),
                    transcript.as_deref(),
                    Some(ui),
                ),
            }
        }
    }

    pub(super) fn stop_pending_outputs(&mut self) {
        let ids: Vec<_> = self.pending_outputs.keys().cloned().collect();
        for id in ids {
            self.settle_pending_output(
                &id,
                "interrupted",
                "worker owner stopped before launch",
                None,
            );
        }
    }

    fn settle_pending_output(
        &mut self,
        id: &str,
        status: &str,
        reason: &str,
        ui: Option<&mut dyn Ui>,
    ) {
        if let Some(pending) = self.pending_outputs.remove(id) {
            // Release the parked work without running it.
            let PendingOutputWorker {
                work, transcript, ..
            } = pending;
            self.finish_unstarted_output(id, status, reason, transcript.as_deref(), ui);
            drop(work);
        }
    }

    fn finish_unstarted_output(
        &mut self,
        id: &str,
        status: &str,
        reason: &str,
        transcript: Option<&ChildTranscript>,
        ui: Option<&mut dyn Ui>,
    ) {
        self.outputs.finish(id, false);
        self.team.retire(id, status);
        if let Some(job) = self.jobs.get(id) {
            let mut value = json!({"id":id,"status":status,"steps":0,"result":reason,"finished_ms":epoch_ms(),"execution_id":job.body.read(|node| node.id.clone())});
            if let Some(sink) = transcript
                && let Err(error) = sink.finish(
                    json!({"status": status, "steps":0, "finished_ms": value["finished_ms"]}),
                )
            {
                value["transcript_error"] = json!(format!("{error:#}"));
            }
            settle_result(&job.body, &value);
            if let Some(control) = &job.control {
                control.finished.store(true, Ordering::SeqCst);
            }
            if let Some(ui) = ui {
                ui.result_node(&job.body);
                if !job.delivered {
                    self.completed.push(job.status());
                }
            }
        }
    }
}
