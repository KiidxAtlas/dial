//! The native execution boundary shared by foreground, worker and parallel controllers.
//! Admission, hooks and role-owned capabilities stay with the controller. Once admitted, native
//! dispatch, pre-start cancellation, panic containment and effect certainty have one implementation.
use crate::runtime::execution::{Capture, Diagnostic, DiagnosticCode};
use crate::tools::{
    ToolOutput, ToolStatus,
    integrations::ext::{Registry, ToolContext, ToolEvent},
    surface::outcome::Effects,
};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::{cell::RefCell, path::PathBuf};

pub(super) mod test_progress;

/// A process instance follows a command across controllers. It is distinct from each tool
/// invocation observing it, and is never an authorization token or a replay handle.
pub(super) fn next_instance() -> u64 {
    static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);
    NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed)
}

/// Preserve the cursor's process epoch so neither saved cursors nor execution IDs alias after restart.
pub(super) fn execution_id(instance: u64) -> String {
    static EPOCH: std::sync::LazyLock<u64> = std::sync::LazyLock::new(rand::random);
    format!("{:016x}:{instance}", *EPOCH)
}

pub(super) fn with_instance(mut output: ToolOutput, instance: u64) -> ToolOutput {
    let data = output.data.get_or_insert_with(|| serde_json::json!({}));
    if let Some(data) = data.as_object_mut() {
        data.insert("execution_id".into(), Value::String(execution_id(instance)));
    }
    output
}

thread_local! { static MUTATION: RefCell<Option<crate::runtime::cancellation::MutationCancellation>> = const { RefCell::new(None) }; }

pub fn mutation_scope<R>(
    scope: &crate::runtime::cancellation::MutationCancellation,
    action: impl FnOnce() -> R,
) -> R {
    struct Restore(Option<crate::runtime::cancellation::MutationCancellation>);
    impl Drop for Restore {
        fn drop(&mut self) {
            MUTATION.with(|scope| {
                *scope.borrow_mut() = self.0.take();
            });
        }
    }
    let prior = MUTATION.with(|current| current.replace(Some(scope.clone())));
    let _restore = Restore(prior);
    action()
}

pub(crate) fn before_commit() -> Result<(), String> {
    MUTATION.with(|scope| {
        if scope
            .borrow()
            .as_ref()
            .is_some_and(|scope| scope.commit.is_cancelled())
        {
            Err("session terminated before document commit".into())
        } else {
            Ok(())
        }
    })
}

pub(crate) fn committed(paths: impl IntoIterator<Item = PathBuf>) {
    crate::runtime::execution::committed(paths);
}
pub(crate) fn unsettled() {
    crate::runtime::execution::unsettled();
}

/// Keep a more specific diagnostic from a nested producer. Effects depend on whether
/// anything ran and how it stopped, not on the diagnostic alone.
pub(super) fn stopped(output: ToolOutput, source: &str, status: ToolStatus) -> ToolOutput {
    let output = output.with_status(status);
    if output.execution.diagnostic.is_some() {
        return output;
    }
    let code = match status {
        ToolStatus::Aborted => DiagnosticCode::Cancelled,
        ToolStatus::Timeout => DiagnosticCode::Timeout,
        ToolStatus::Blocked => DiagnosticCode::PermissionDenied,
        _ => return output,
    };
    let diagnostic = Diagnostic::new(code, &output.text).with_source(source);
    output.with_diagnostic(diagnostic)
}

pub(super) fn cancelled(source: &str, message: impl Into<String>) -> ToolOutput {
    stopped(ToolOutput::err(message), source, ToolStatus::Aborted).with_effects(Effects::None)
}

pub(super) fn denied(source: &str, message: impl Into<String>) -> ToolOutput {
    stopped(ToolOutput::err(message), source, ToolStatus::Blocked).with_effects(Effects::None)
}

pub fn before_start() -> ToolOutput {
    cancelled("execution", "interrupted by the user before this ran")
}

/// Whether the managed `bg` owner is registered and has room for another job right now.
pub fn adoption_available(registry: &Registry) -> bool {
    registry
        .get("bg")
        .is_some_and(|tool| tool.accepts_adoption())
}

/// The `bg` owner as a shell [`Adopter`](crate::tools::exec::shell::Adopter).
struct BackgroundAdopter<'a>(&'a Registry);

impl crate::tools::exec::shell::Adopter for BackgroundAdopter<'_> {
    fn unattended(&self) -> bool {
        self.0
            .owner("bg")
            .is_some_and(|owner| owner.is_unattended())
    }

    fn wait_for_handoff(&self, cancel: &AtomicBool) -> Option<ToolOutput> {
        use std::time::{Duration, Instant};
        // The public jobs facade may not expose the underlying owner's event predicate.
        let owner = self.0.owner("bg")?;
        let requested = owner.requested_background_work();
        let moved = owner
            .awaited_work()
            .into_iter()
            .any(|job| !requested.contains(&job));
        if !moved && !owner.has_job_event() {
            return None;
        }
        // Observe only: never consume a notification or claim a successful shell exit.
        let waiter = crate::platform::wake::Waiter::new().ok()?;
        let started = Instant::now();
        let reason = loop {
            if cancel.load(Ordering::Acquire)
                || super::signals::wait_interrupted()
                || super::signals::steering_requested()
            {
                return Some(before_start());
            }
            if owner.has_job_event() || owner.awaited_work().is_empty() {
                break "A background job update is available.";
            }
            let left = Duration::from_secs(15).saturating_sub(started.elapsed());
            if left.is_zero()
                || waiter
                    .wait::<std::io::PipeReader>(
                        None,
                        None,
                        Some(left.min(Duration::from_millis(250))),
                    )
                    .is_err()
            {
                break "No job update observed during the bounded wait.";
            }
        };
        Some(ToolOutput::err(format!(
            "Command not started: its leading sleep exhausts the foreground timeout. {reason} Use jobs wait if available; run any follow-up separately."
        )).with_effects(Effects::None))
    }

    fn available(&self) -> bool {
        adoption_available(self.0)
    }
    fn adopt(&self, job: crate::tools::exec::shell::ForegroundJob) -> Result<String, String> {
        adopt_into(
            self.0,
            crate::tools::exec::background::AdoptedJob::Shell(Box::new(job)),
        )
    }
    fn queue(
        &self,
        job: crate::tools::exec::background::QueuedShell,
    ) -> Option<Result<String, String>> {
        Some(adopt_into(
            self.0,
            crate::tools::exec::background::AdoptedJob::Queued(Box::new(job)),
        ))
    }
}

/// Hands a foreground job to the managed `bg` owner, which keeps it running after its controller
/// returns.
pub fn adopt_into(
    registry: &Registry,
    job: crate::tools::exec::background::AdoptedJob,
) -> Result<String, String> {
    registry
        .get("bg")
        .ok_or_else(|| "managed background tool is unavailable".to_string())?
        .adopt_job(job)
}

pub fn with_dispatch(
    registry: &Registry,
    tool: &dyn crate::tools::integrations::ext::Tool,
    context: &ToolContext<'_>,
    args: &Value,
    emit: &(dyn Fn(ToolEvent) + Sync),
    cancel: &AtomicBool,
    dispatch: &mut dyn FnMut(crate::tools::integrations::ext::ToolCallback) -> ToolOutput,
) -> ToolOutput {
    run(cancel, || {
        let mut uncertain = false;
        let mut changes = Vec::new();
        let mut callback_mutation = false;
        let mut callbacks_settled = true;
        let mut output = tool.call_with_dispatch(
            context,
            args,
            emit,
            cancel,
            &|job| adopt_into(registry, job),
            &mut |request| {
                if uncertain {
                    return ToolOutput::err("callback refused after uncertain effects")
                        .with_status(ToolStatus::Skipped)
                        .with_effects(Effects::None);
                }
                let output = dispatch(request);
                if !output.execution.changed_paths.is_empty() {
                    callback_mutation = true;
                    callbacks_settled &= output.execution.mutation_settled;
                }
                changes.extend(output.execution.changed_paths.iter().cloned());
                uncertain |= crate::tools::surface::outcome::effects(&output) == Effects::Unknown;
                output
            },
        );
        output.execution.changed_paths.extend(changes);
        output.execution.changed_paths.sort();
        output.execution.changed_paths.dedup();
        // These paths describe nested effects, not another mutation by the containing cell.
        output.execution.mutation_settled = callback_mutation && callbacks_settled;
        if uncertain && crate::tools::surface::outcome::effects(&output) != Effects::Unknown {
            output.with_effects(Effects::Unknown)
        } else {
            output
        }
    })
}

pub fn run(cancel: &AtomicBool, action: impl FnOnce() -> ToolOutput) -> ToolOutput {
    contained(cancel, Effects::Unknown, action)
}

/// Build the canonical ordered [`OperationEvent`](crate::runtime::operation::OperationEvent)
/// stream for a settled tool execution using the shared Phase 1 contract.
pub fn lifecycle_events(
    label: &str,
    cancelled: bool,
    output: &ToolOutput,
) -> Vec<crate::runtime::operation::OperationEvent> {
    let invocation = output.execution.invocation;
    let operation_id = invocation.map_or(0, |inv| inv.id);
    let parent_id = invocation.and_then(|inv| inv.parent);
    let initial = if output.is_error {
        crate::runtime::Phase::Failed
    } else {
        crate::runtime::Phase::Completed
    };
    let phase = crate::tools::surface::outcome::normalize(initial, output);
    crate::runtime::operation::settle_events(
        operation_id,
        parent_id,
        label,
        cancelled,
        phase,
        &output.execution,
    )
}

fn contained(
    cancel: &AtomicBool,
    panic_effects: Effects,
    action: impl FnOnce() -> ToolOutput,
) -> ToolOutput {
    if cancel.load(Ordering::SeqCst) {
        return before_start();
    }
    let capture = Capture::begin();
    let mut panicked = false;
    let mut output =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(action)).unwrap_or_else(|_| {
            panicked = true;
            ToolOutput::err("tool worker panicked").with_effects(panic_effects)
        });
    // Timeouts come only from owners that kill and reap the process group first, so they are
    // ordinary known failures. An abort, or an error raised under cancellation, stays unsettled.
    if output.execution.effects == Effects::Unknown
        || (output.execution.effects == Effects::Known
            && (ToolStatus::from_output(&output) == ToolStatus::Aborted
                || (output.is_error && cancel.load(Ordering::SeqCst))))
    {
        unsettled();
    }
    let facts = capture.finish(!output.is_error && !cancel.load(Ordering::SeqCst));
    output.execution.invocation = facts.invocation;
    if let Some(status) = facts
        .status
        .filter(|status| matches!(status, ToolStatus::Aborted | ToolStatus::Timeout))
        && (status == ToolStatus::Aborted || output.execution.status != Some(ToolStatus::Aborted))
    {
        output = stopped(output, "execution", status);
    }
    output.execution.changed_paths.extend(facts.changed_paths);
    if facts.native_edit_retry.is_some() {
        output.execution.native_edit_retry = facts.native_edit_retry;
    }
    output.execution.changed_paths.sort();
    output.execution.changed_paths.dedup();
    // A panic after a recorded commit is uncertain even for a call admitted as a read.
    let committed_then_panicked = panicked && !output.execution.changed_paths.is_empty();
    if committed_then_panicked && facts.effects != Effects::Unknown {
        unsettled();
    }
    if facts.effects == Effects::Unknown || committed_then_panicked {
        output.with_effects(Effects::Unknown)
    } else {
        output
    }
}

/// Ordinary tools only. Controller-owned tools (memory, task, checkpoints, approvals) cannot be
/// reached through this function and must re-enter their owning controller for callbacks.
pub fn native(
    context: &ToolContext<'_>,
    registry: &Registry,
    name: &str,
    args: &Value,
    emit: &(dyn Fn(ToolEvent) + Sync),
    cancel: &AtomicBool,
) -> Option<ToolOutput> {
    native_with(
        Effects::Unknown,
        context,
        registry,
        name,
        args,
        emit,
        cancel,
    )
}

/// [`native`] for a call the controller admitted as a parallel read. A panic is a known failure
/// with no effects, except for shell commands: a process may have started and outlived it.
pub fn native_read(
    context: &ToolContext<'_>,
    registry: &Registry,
    name: &str,
    args: &Value,
    emit: &(dyn Fn(ToolEvent) + Sync),
    cancel: &AtomicBool,
) -> Option<ToolOutput> {
    // `native_read` has no approval callback. Do not launch an opaque shell here even if
    // a controller queued it using stale scheduling metadata.
    if name == "bash" && context.workspace.shell_policy() != super::shell::ShellPolicy::Bash {
        return Some(denied(
            "execution",
            "This shell cannot run in a read-only execution path; submit the call for approval.",
        ));
    }
    let panic_effects = if name == "bash" {
        Effects::Unknown
    } else {
        Effects::None
    };
    native_with(panic_effects, context, registry, name, args, emit, cancel)
}

fn native_with(
    panic_effects: Effects,
    context: &ToolContext<'_>,
    registry: &Registry,
    name: &str,
    args: &Value,
    emit: &(dyn Fn(ToolEvent) + Sync),
    cancel: &AtomicBool,
) -> Option<ToolOutput> {
    if !crate::tools::BUILTIN.contains(&name) && !registry.contains(name) {
        return None;
    }
    Some(contained(cancel, panic_effects, || match name {
        "bash" => {
            match crate::tools::opt_bool(args, "pty") {
                Ok(true) => {
                    return super::shell::bash_tool_pty(context.workspace, args, |start_args| {
                        registry.get("bg").map_or_else(
                            || ToolOutput::err("managed background tool is unavailable; no terminal was started").with_effects(Effects::None),
                            |background| background.call_streaming(context, start_args, emit, cancel),
                        )
                    })
                    // Helper errors are pre-launch validation; background results retain their
                    // own execution facts, including uncertainty after a partial launch.
                    .unwrap_or_else(|error| ToolOutput::err(error).with_effects(Effects::None));
                }
                Err(error) => return ToolOutput::err(error).with_effects(Effects::None),
                Ok(false) => {}
            }
            let tests = std::sync::Mutex::new(test_progress::TestProgress::default());
            let stream = |bytes: &[u8]| {
                emit(ToolEvent {
                    kind: "output".into(),
                    name: name.into(),
                    text: String::from_utf8_lossy(bytes).into_owned(),
                    artifact: None,
                });
                let status = tests.lock().unwrap_or_else(|e| e.into_inner()).feed(bytes);
                if let Some(text) = status {
                    emit(ToolEvent {
                        kind: "progress".into(),
                        name: name.into(),
                        text,
                        artifact: None,
                    });
                }
            };
            let adopt = BackgroundAdopter(registry);
            let mut output = super::shell::bash_tool_streaming_with_adopter(
                context.workspace,
                args,
                context.config.shell.bash_timeout_secs,
                context.config.shell.auto_background_secs,
                &stream,
                cancel,
                &adopt,
            )
            .unwrap_or_else(ToolOutput::err);
            super::shell::accept_nothing_found(args, &mut output);
            output
        }
        "read" => crate::tools::read_with_context(
            context,
            args,
            cancel,
            crate::tools::model_output_limit(context.config.context_window),
        ),
        name if crate::tools::BUILTIN.contains(&name) => {
            crate::tools::execute(context.workspace, name, args, 120)
        }
        name => registry
            .get(name)
            .expect("registered tool")
            .call_streaming(context, args, emit, cancel),
    }))
}

#[cfg(all(test, unix))]
mod process_outcome_tests;

#[cfg(test)]
mod tests;
