//! Experimental `streaming_dispatch`: start admitted read-only calls while the reply still streams.
//!
//! A streamed call is complete when the provider explicitly closes it, or moves to a later index.
//! Without a provider completion signal, the last call waits for the reply. Results are keyed by the exact
//! normalized call and are offered only to the ordinary parallel-read admission after the reply
//! ends, so a mis-detected or changed call simply runs as usual. When a call in the reply runs
//! outside the parallel-read path, results it may have changed are discarded as possibly stale:
//! bookkeeping and hook-free reads keep everything, a call with a resolved footprint drops only
//! conflicting results, and anything else discards the stream and cancels its in-flight reads.
use crate::agent::run::dependency_dispatch::{Footprint, bookkeeping, footprint_for};
use crate::agent::run::dispatch::image_question;
use crate::agent::*;
use dial_core::runtime::cancellation::Scope;
use std::collections::BTreeSet;

/// Streaming tool-argument observer driven by the chat loop.
pub(in crate::agent) trait ToolStream {
    /// One argument fragment for the tool call at `index`.
    fn arguments(&mut self, index: u64, id: &str, name: &str, delta: &str);
    /// An explicitly closed provider call; arguments replace accumulated fragments.
    fn completed(&mut self, index: u64, id: &str, name: &str, arguments: &str);
    /// A new attempt begins: partial calls from the discarded attempt never complete.
    fn restart(&mut self);
}

/// Owned execution context for early reads; nothing here reaches agent, session or UI state.
#[derive(Clone)]
struct Runner {
    workspace: Workspace,
    config: Config,
    ext: Registry,
    /// Parent turn/interrupt cancellation scope.
    parent: Scope,
    /// This stream's own child cancellation scope: cancelled when the stream is discarded,
    /// retried, or dropped, and inherits cancellation from `parent` via [`Scope::child`].
    cancel: Scope,
    /// Coverage of earlier visible reads, frozen when the stream started (`ReadReuse`).
    reuse: crate::agent::workflow::investigation::ReadReuse,
}

impl Runner {
    /// Whether a delivered outcome was cut short by this stream rather than by the user.
    fn discarded(&self) -> bool {
        self.cancel.is_locally_cancelled() && !self.parent.is_cancelled()
    }
}

/// Controller-side admission data, evaluated on the UI thread before a read starts.
pub(in crate::agent) struct Admission {
    pub(in crate::agent) hooks: Vec<crate::config::types::HookConfig>,
    pub(in crate::agent) always: Vec<crate::agent::safety::approval::PermissionRule>,
    pub(in crate::agent) schemas: Vec<Value>,
    pub(in crate::agent) names: Vec<String>,
    pub(in crate::agent) failed_calls: BTreeSet<[u8; 32]>,
}

#[derive(Default)]
struct Partial {
    id: String,
    name: String,
    arguments: String,
}

type Outcome = (ToolOutput, f64);
type TimedOutcome = (Outcome, Instant, Instant);

/// One started read: its result channel and the workspace resources it observed.
struct Started {
    receiver: Receiver<TimedOutcome>,
    footprint: Option<Footprint>,
}

/// Eligible unloaded catalog tools admitted by `direct_deferred_calls`, so streaming prefetch
/// can resolve read-only deferred calls without sealing the rest of the reply.
pub(in crate::agent) struct DeferredTools {
    pub(in crate::agent) wire_tools: Vec<Value>,
    pub(in crate::agent) schemas: Vec<Value>,
    pub(in crate::agent) names: Vec<String>,
}

pub(in crate::agent) struct StreamingDispatch {
    runner: Arc<Runner>,
    admission: Admission,
    wire_tools: Option<Vec<Value>>,
    deferred: Option<DeferredTools>,
    limit: usize,
    partial: BTreeMap<u64, Partial>,
    closed: BTreeSet<u64>,
    started: HashMap<ReadKey, Started>,
    clean: bool,
    sealed: bool,
    started_count: u64,
    reused_count: Arc<std::sync::atomic::AtomicU64>,
    reply_ended: Option<Instant>,
    overlap_us: Arc<std::sync::atomic::AtomicU64>,
    invalidated_count: u64,
    retried_count: u64,
}

type ReadKey = (String, String, String);

fn key(call: &ToolCall) -> ReadKey {
    (
        call.id.clone(),
        call.name.clone(),
        crate::agent::safety::guard::normalized_arguments(call).to_string(),
    )
}

/// Transferred to the existing worker pump. Never wait on it before launching sibling calls.
pub(in crate::agent) struct EarlyRead {
    receiver: Receiver<TimedOutcome>,
    reused: Arc<std::sync::atomic::AtomicU64>,
    reply_ended: Option<Instant>,
    overlap_us: Arc<std::sync::atomic::AtomicU64>,
    runner: Arc<Runner>,
}
impl EarlyRead {
    /// None when the stream cancelled this read; the caller then runs the call as usual.
    pub(in crate::agent) fn receive(self) -> Option<Outcome> {
        let (outcome, started, finished) = self.receiver.recv().ok()?;
        if self.runner.discarded() {
            return None;
        }
        self.reused.fetch_add(1, Ordering::SeqCst);
        if let Some(ended) = self.reply_ended {
            let overlap = finished.min(ended).saturating_duration_since(started);
            let micros = u64::try_from(overlap.as_micros()).unwrap_or(u64::MAX);
            self.overlap_us.fetch_max(micros, Ordering::Relaxed);
        }
        Some(outcome)
    }
}

impl StreamingDispatch {
    pub(in crate::agent) fn new(
        workspace: Workspace,
        config: Config,
        ext: Registry,
        interrupt: impl Into<Scope>,
        admission: Admission,
    ) -> Self {
        let limit = config.task.parallel_read_limit();
        let parent = interrupt.into();
        let cancel = parent.child();
        Self {
            runner: Arc::new(Runner {
                workspace,
                config,
                ext,
                parent,
                cancel,
                reuse: Default::default(),
            }),
            admission,
            wire_tools: None,
            deferred: None,
            limit,
            partial: BTreeMap::new(),
            closed: BTreeSet::new(),
            started: HashMap::new(),
            clean: true,
            sealed: false,
            started_count: 0,
            reused_count: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            reply_ended: None,
            overlap_us: Default::default(),
            invalidated_count: 0,
            retried_count: 0,
        }
    }

    /// Route early `read`s through the controller's frozen read coverage, as the ordinary
    /// parallel-read group does, so overlapping rereads return evidence links, not full text.
    pub(in crate::agent) fn with_reuse(
        mut self,
        reuse: crate::agent::workflow::investigation::ReadReuse,
    ) -> Self {
        if let Some(runner) = Arc::get_mut(&mut self.runner) {
            runner.reuse = reuse;
        }
        self
    }

    pub(in crate::agent) fn with_wire_tools(mut self, tools: Vec<Value>) -> Self {
        self.wire_tools = Some(tools);
        self
    }

    pub(in crate::agent) fn with_deferred_tools(mut self, deferred: Option<DeferredTools>) -> Self {
        self.deferred = deferred;
        self
    }

    /// The same admission the parallel-read group applies, minus checks that need the live
    /// controller; those run again before any result is used.
    fn admits(&self, call: &ToolCall, from_deferred: bool) -> bool {
        let runner = &self.runner;
        let admission = &self.admission;
        let (schemas, names) = match (from_deferred, &self.deferred) {
            (true, Some(deferred)) => (&deferred.schemas, &deferred.names),
            _ => (&admission.schemas, &admission.names),
        };
        !admission
            .failed_calls
            .contains(&crate::agent::run::engine::failed_identity(call))
            && crate::agent::safety::approval::parallel_read(
                &runner.ext,
                &call.name,
                &call.arguments,
            )
            && ["pre_tool_use", "post_tool_use"].iter().all(|event| {
                !crate::agent::safety::hooks::wanted_for_tool(&admission.hooks, event, &call.name)
            })
            && !crate::agent::safety::approval::denied_by_rule(
                &admission.always,
                call,
                runner.workspace.root(),
            )
            && super::directory_access::pending_directories(
                &runner.workspace,
                &runner.ext,
                &call.name,
                &call.arguments,
            )
            .is_empty()
            && image_question(call).is_none()
            && call_form_error(call, schemas, names).is_none()
    }

    /// Reserve the bounded speculative window for distinct work, just like the final
    /// parallel group. Only that group may fan out a result after per-call admission:
    /// keep the original ID in the key for exact extraction or ordinary fallback.
    fn unstarted_key(&self, call: &ToolCall) -> Option<ReadKey> {
        let candidate = key(call);
        if self
            .started
            .keys()
            .any(|(_, name, args)| *name == candidate.1 && *args == candidate.2)
        {
            return None;
        }
        Some(candidate)
    }

    fn complete_if(&mut self, partial: Partial, authorize: &mut dyn FnMut(&ToolCall) -> bool) {
        if self.sealed
            || self.started.len() >= self.limit
            || partial.id.is_empty()
            || partial.name.is_empty()
        {
            return;
        }
        let arguments = if partial.arguments.trim().is_empty() {
            json!({})
        } else {
            match serde_json::from_str::<Value>(&partial.arguments) {
                Ok(value) if value.is_object() => value,
                _ => return,
            }
        };
        let mut call = ToolCall {
            id: partial.id,
            name: partial.name,
            arguments,
            malformed_arguments: false,
        };
        let mut from_deferred = false;
        if self.wire_tools.as_ref().is_some_and(|tools| {
            super::public_tools::decode(&mut call, tools).is_err()
                || super::public_tools::verify_native_offer(&call, tools).is_err()
        }) {
            let decoded = self.deferred.as_ref().and_then(|deferred| {
                let mut candidate = ToolCall {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    arguments: call.arguments.clone(),
                    malformed_arguments: false,
                };
                (super::public_tools::decode_routed(&mut candidate, &deferred.wire_tools).is_ok()
                    && super::public_tools::verify_native_offer(&candidate, &deferred.wire_tools)
                        .is_ok())
                .then_some(candidate)
            });
            match decoded {
                Some(candidate) => {
                    call = candidate;
                    from_deferred = true;
                }
                None => {
                    self.sealed = true;
                    return;
                }
            }
        }
        if crate::agent::window::file_handles::expand(&self.runner.workspace, &mut call).is_err() {
            return;
        }
        if !crate::agent::safety::approval::parallel_read(
            &self.runner.ext,
            &call.name,
            &call.arguments,
        ) {
            // Bookkeeping settles on the controller and observes no workspace state, so reads
            // after it stay valid; any other effect seals the read prefix.
            if !bookkeeping(&call) {
                self.sealed = true;
            }
            return;
        }
        let Some(key) = self.unstarted_key(&call) else {
            return;
        };
        if !self.admits(&call, from_deferred) || !authorize(&call) {
            return;
        }
        let footprint = footprint_for(
            &self.runner.workspace,
            self.runner.workspace.edit_mode(),
            &self.runner.ext,
            &call,
        );
        self.spawn(key, call, footprint);
    }

    /// Start one admitted read on its own thread; its result waits in the stream until the
    /// controller's parallel-read group extracts it.
    fn spawn(&mut self, key: ReadKey, call: ToolCall, footprint: Option<Footprint>) -> bool {
        let (tx, rx) = mpsc::sync_channel(1);
        let runner = self.runner.clone();
        let spawned = thread::Builder::new()
            .name("dial-streamed-read".into())
            .spawn(move || {
                let started = Instant::now();
                let signals = crate::tools::exec::signals::CallSignals::new();
                let cancel_flag = runner.cancel.flag();
                let cancel = &*cancel_flag;
                let output = crate::tools::exec::execution::run(cancel, || {
                    crate::tools::exec::signals::scope(&signals, || {
                        if runner.cancel.is_cancelled() {
                            return interrupted_tool();
                        }
                        let read = |args: &Value| {
                            crate::tools::exec::execution::native_read(
                                &ToolContext {
                                    workspace: &runner.workspace,
                                    config: &runner.config,
                                    mutation_authorizer: None,
                                    confirm: None,
                                },
                                &runner.ext,
                                &call.name,
                                args,
                                &|_| {},
                                cancel,
                            )
                            .unwrap_or_else(|| ToolOutput::err("parallel tool unavailable"))
                        };
                        // Admission already excluded hooked calls, as the parallel group requires.
                        if call.name == "read" {
                            runner
                                .reuse
                                .execute(&runner.workspace, &call.arguments, read)
                        } else {
                            read(&call.arguments)
                        }
                    })
                });
                let finished = Instant::now();
                let elapsed = finished.duration_since(started).as_secs_f64();
                let _ = tx.send(((output, elapsed), started, finished));
            });
        if spawned.is_ok() {
            self.started.insert(
                key,
                Started {
                    receiver: rx,
                    footprint,
                },
            );
            self.started_count += 1;
        }
        spawned.is_ok()
    }

    /// Overlap an approval prompt with later reads. `barriers` are the resolved, hook-free
    /// footprints of the calls about to run (a serial call or a native wave), at least one of which
    /// waits for a human first; none has run. Start the admitted reads among `later` (up to the
    /// next effect; bookkeeping is skipped) whose footprints are disjoint from all of them. Their results stay in the stream, used only when the controller reaches
    /// those calls after the barrier settles ([`settled_beside`](Self::settled_beside) drops any
    /// the barrier's actual effects reached). A denied barrier never runs, so its reads stay valid.
    /// Returns how many reads started.
    pub(in crate::agent) fn start_beside(
        &mut self,
        barriers: &[Footprint],
        later: &[ToolCall],
        authorize: &mut dyn FnMut(usize, &ToolCall) -> bool,
    ) -> usize {
        if !self.clean {
            return 0;
        }
        let mut started = 0;
        for (offset, call) in later.iter().enumerate() {
            if self.started.len() >= self.limit {
                break;
            }
            if !crate::agent::safety::approval::parallel_read(
                &self.runner.ext,
                &call.name,
                &call.arguments,
            ) {
                if bookkeeping(call) {
                    continue;
                }
                break;
            }
            let Some(key) = self.unstarted_key(call) else {
                continue;
            };
            if !self.admits(call, false) {
                continue;
            }
            let Some(footprint) = footprint_for(
                &self.runner.workspace,
                self.runner.workspace.edit_mode(),
                &self.runner.ext,
                call,
            ) else {
                continue;
            };
            if barriers.iter().any(|barrier| barrier.conflicts(&footprint))
                || !authorize(offset, call)
            {
                continue;
            }
            if self.spawn(key, call.clone(), Some(footprint)) {
                started += 1;
            }
        }
        started
    }

    /// The barrier [`start_beside`](Self::start_beside) overlapped has settled with `output`.
    /// Drop early results whose resources its recorded changes reached (they re-run in order);
    /// unknown effects discard the stream. A denied or failed call changed nothing.
    pub(in crate::agent) fn settled_beside(&mut self, output: &ToolOutput) {
        if !self.clean {
            return;
        }
        if output.execution.effects == crate::runtime::execution::Effects::Unknown {
            self.invalidate();
            return;
        }
        let changed = &output.execution.changed_paths;
        if changed.is_empty() {
            return;
        }
        let root = self.runner.workspace.root().to_owned();
        let before = self.started.len();
        self.started.retain(|_, started| {
            started
                .footprint
                .as_ref()
                .is_some_and(|read| !read.touches(&root, changed))
        });
        self.invalidated_count += (before - self.started.len()) as u64;
    }

    pub(in crate::agent) fn has(&self, call: &ToolCall) -> bool {
        self.clean && self.started.contains_key(&key(call))
    }

    pub(in crate::agent) fn extract(&mut self, call: &ToolCall) -> Option<EarlyRead> {
        if !self.clean {
            return None;
        }
        self.started.remove(&key(call)).map(|started| EarlyRead {
            receiver: started.receiver,
            reused: self.reused_count.clone(),
            reply_ended: self.reply_ended,
            overlap_us: self.overlap_us.clone(),
            runner: self.runner.clone(),
        })
    }

    #[cfg(test)]
    pub(in crate::agent) fn take(&mut self, call: &ToolCall, _ui: &mut dyn Ui) -> Option<Outcome> {
        self.extract(call)?.receive()
    }

    pub(in crate::agent) fn statistics(&self) -> (u64, u64) {
        (self.started_count, self.reused_count.load(Ordering::SeqCst))
    }

    pub(in crate::agent) fn end_reply(&mut self) {
        self.reply_ended = Some(Instant::now());
    }

    pub(in crate::agent) fn record_scheduling(
        &self,
        scheduling: &mut crate::agent::workflow::efficiency::Scheduling,
    ) {
        let (started, reused) = self.statistics();
        scheduling.stream(started, reused);
        scheduling.early_read_overlap_us += self.overlap_us.load(Ordering::Relaxed);
        scheduling.early_reads_invalidated += self.invalidated_count;
        scheduling.early_reads_retry_discarded += self.retried_count;
    }

    /// Discard every early result and cancel the reads still running.
    pub(in crate::agent) fn invalidate(&mut self) {
        self.clean = false;
        self.invalidated_count += self.started.len() as u64;
        self.started.clear();
        self.partial.clear();
        self.runner.cancel.cancel();
    }

    /// `call` ran outside the parallel-read path with `hooked` lifecycle hooks: keep only the
    /// early results it cannot have changed. Bookkeeping and hook-free parallel reads change no
    /// workspace state; a resolved, hook-free footprint without verification drops conflicting
    /// (or unresolved) results only; anything else discards the stream.
    pub(in crate::agent) fn ran(
        &mut self,
        call: &ToolCall,
        hooked: bool,
        footprint: Option<Footprint>,
    ) {
        if !self.clean {
            return;
        }
        let verifies = crate::agent::verify::verify_tool::check_option(call).is_some();
        if bookkeeping(call)
            || (!hooked
                && crate::agent::safety::approval::parallel_read(
                    &self.runner.ext,
                    &call.name,
                    &call.arguments,
                ))
        {
            return;
        }
        match footprint {
            Some(footprint) if !hooked && !verifies => self.retain_disjoint(&[footprint]),
            _ => self.invalidate(),
        }
    }

    /// A native wave with these admitted footprints ran: drop results that may overlap it.
    pub(in crate::agent) fn retain_disjoint(&mut self, footprints: &[Footprint]) {
        let before = self.started.len();
        self.started.retain(|_, started| {
            started
                .footprint
                .as_ref()
                .is_some_and(|read| footprints.iter().all(|ran| !ran.conflicts(read)))
        });
        self.invalidated_count += (before - self.started.len()) as u64;
    }

    #[cfg(test)]
    pub(in crate::agent) fn started(&self) -> usize {
        self.started.len()
    }

    #[cfg(test)]
    pub(in crate::agent) fn cancelled(&self) -> bool {
        self.runner.cancel.is_cancelled()
    }
}

impl Drop for StreamingDispatch {
    /// Unconsumed early reads are unwanted once the round ends; extracted reads already settled.
    fn drop(&mut self) {
        if !self.started.is_empty() {
            self.runner.cancel.cancel();
        }
    }
}

impl StreamingDispatch {
    pub(in crate::agent) fn arguments_if(
        &mut self,
        index: u64,
        id: &str,
        name: &str,
        delta: &str,
        authorize: &mut dyn FnMut(&ToolCall) -> bool,
    ) {
        if !self.clean || self.closed.contains(&index) {
            return;
        }
        let earlier: Vec<u64> = self.partial.range(..index).map(|(&k, _)| k).collect();
        for done in earlier {
            self.closed.insert(done);
            if let Some(partial) = self.partial.remove(&done) {
                self.complete_if(partial, authorize);
            }
        }
        let entry = self.partial.entry(index).or_default();
        if !id.is_empty() {
            entry.id = id.to_owned();
        }
        if !name.is_empty() {
            entry.name = name.to_owned();
        }
        entry.arguments.push_str(delta);
    }

    pub(in crate::agent) fn completed_if(
        &mut self,
        index: u64,
        id: &str,
        name: &str,
        arguments: &str,
        authorize: &mut dyn FnMut(&ToolCall) -> bool,
    ) {
        if !self.clean || !self.closed.insert(index) {
            return;
        }
        // A later explicit completion is also the next-index signal for buffered earlier calls.
        // In particular, never start a read past an already observed mutation.
        let earlier: Vec<_> = self
            .partial
            .range(..index)
            .map(|(&index, _)| index)
            .collect();
        for done in earlier {
            self.closed.insert(done);
            if let Some(partial) = self.partial.remove(&done) {
                self.complete_if(partial, authorize);
            }
        }
        self.partial.remove(&index);
        self.complete_if(
            Partial {
                id: id.to_owned(),
                name: name.to_owned(),
                arguments: arguments.to_owned(),
            },
            authorize,
        );
    }

    pub(in crate::agent) fn restart_reads(&mut self) {
        // A discarded provider attempt cannot donate results to the next reply.
        self.retried_count += self.started.len() as u64;
        if !self.started.is_empty() {
            self.runner.cancel.cancel();
            let next = self.runner.parent.child();
            Arc::make_mut(&mut self.runner).cancel = next;
        }
        self.started.clear();
        self.partial.clear();
        self.closed.clear();
        self.sealed = false;
    }
}

impl ToolStream for StreamingDispatch {
    fn arguments(&mut self, index: u64, id: &str, name: &str, delta: &str) {
        self.arguments_if(index, id, name, delta, &mut |_| true);
    }
    fn completed(&mut self, index: u64, id: &str, name: &str, args: &str) {
        self.completed_if(index, id, name, args, &mut |_| true);
    }
    fn restart(&mut self) {
        self.restart_reads();
    }
}

#[cfg(test)]
mod tests;
