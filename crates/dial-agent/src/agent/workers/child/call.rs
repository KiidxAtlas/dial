//! Child call admission, hook rewriting, execution and settlement.
use super::*;
use crate::llm::ToolCall;
use std::path::PathBuf;
use std::{
    cell::{Cell, RefCell},
    ops::ControlFlow,
};

type CallbackGate<'a> = std::sync::Mutex<crate::agent::safety::rules::CallbackGate<'a>>;

/// Callbacks one worker code cell may make; `tool.batch` entries each count.
const CODE_CALLBACK_LIMIT: usize = crate::agent::run::dispatch::MAX_BATCH_ENTRIES;

struct PreparedCall {
    call: llm::ToolCall,
    private_control: bool,
    memory_tool: bool,
}

/// Shared only among synchronous callbacks for this call. Each approver borrow is scoped
/// to a single policy operation; no callback is stored alongside data that it borrows.
struct CallContext<'a, 'owner, 'rules> {
    env: Env<'a>,
    job: &'a Job<'a>,
    surface: ToolSurface<'a>,
    approver: &'a RefCell<&'owner mut dyn Approver>,
    children: Option<&'a ChildBackends>,
    preview_abort: Option<&'a Cell<bool>>,
    callback_gate: Option<&'a CallbackGate<'rules>>,
    approval_denied: Cell<bool>,
}

fn refuse(text: String) -> ToolOutput {
    ToolOutput {
        execution: Default::default(),
        data: None,
        text,
        is_error: true,
    }
    .with_status(tools::ToolStatus::Blocked)
    .with_effects(crate::tools::surface::outcome::Effects::None)
}

pub(super) fn run(
    env: Env,
    job: &Job,
    surface: ToolSurface<'_>,
    call: &llm::ToolCall,
    approver: &mut dyn Approver,
    mut rerank: Option<RerankContext<'_>>,
    callback_gate: Option<&CallbackGate<'_>>,
) -> ToolOutput {
    let approver = RefCell::new(approver);
    let children = rerank.as_ref().map(|context| context.children);
    let preview_abort = rerank.as_ref().map(|context| context.preview_abort);
    let context = CallContext {
        env,
        job,
        surface,
        approver: &approver,
        children,
        preview_abort,
        callback_gate,
        approval_denied: Cell::new(false),
    };
    let prepared = match prepare_child_call(&context, call, &mut rerank) {
        ControlFlow::Continue(prepared) => prepared,
        ControlFlow::Break(output) => return output,
    };
    let original = &prepared.call;
    if (original.name == "find" && original.arguments.get("sources").is_none())
        || original.name == "evidence"
    {
        match crate::agent::model::roles::retrieval_request(
            env.workspace,
            &original.name,
            &original.arguments,
            env.interrupt,
        ) {
            Ok(Some(request)) => {
                let mut output = semantic_find(
                    env,
                    job,
                    surface,
                    SemanticCall {
                        call: original,
                        request,
                    },
                    rerank,
                    &approver,
                    callback_gate,
                );
                if let Some(reason) = gate_blocked(callback_gate) {
                    output.is_error = true;
                    output.text.push_str(&format!("\n[{reason}]"));
                }
                return output;
            }
            Ok(None) => {}
            Err(text) => return refuse(text),
        }
    }
    let code_tool = env
        .ext
        .get(&original.name)
        .filter(|tool| tool.supports_tool_dispatch())
        .cloned();
    let _serial = if code_tool.is_some()
        || matches!(original.name.as_str(), "edit" | "write")
        || env
            .ext
            .get(&original.name)
            .is_some_and(|tool| tool.manages_workspace_serialization())
        || approval::parallel_read(env.ext, &original.name, &original.arguments)
    {
        None
    } else {
        match env.workspace.serial_operation_checked(|| {
            if env.interrupt.load(Ordering::SeqCst) {
                Err(())
            } else {
                Ok(())
            }
        }) {
            Ok(guard) => Some(guard),
            Err(()) => return crate::agent::interrupted_tool(),
        }
    };
    if env.interrupt.load(Ordering::SeqCst) {
        return crate::agent::interrupted_tool();
    }
    if original.name == "edit"
        && env.workspace.edit_settings().streaming_abort
        && preview_reads_authorized(env, original, &approver)
    {
        let preview = tools::preview_edit(env.workspace, &original.arguments);
        if tools::preview_edit_should_abort(&preview) {
            if let Some(abort) = preview_abort {
                abort.set(true);
            }
            return refuse(format!(
                "Completed edit preview failed; no edit was executed: {}",
                preview.text
            ));
        }
    }
    let rewritten = match rewrite_child_call(&context, original) {
        Ok(rewritten) => rewritten,
        Err(reason) => return refuse(reason),
    };
    let call = rewritten.as_ref().unwrap_or(original);
    if env.interrupt.load(Ordering::SeqCst) {
        return crate::agent::interrupted_tool();
    }
    approver
        .borrow_mut()
        .tool_started(&call.id, &call.name, env.ext);
    if env.interrupt.load(Ordering::SeqCst) {
        approver.borrow_mut().tool_finished(&call.id);
        return crate::agent::interrupted_tool();
    }
    let output = if call.name == "find" && call.arguments.get("sources").is_some() {
        ranked_search(&context, call, rerank)
    } else {
        execute_child_call(&context, original, call, &prepared, &mut rerank, code_tool)
    };
    approver.borrow_mut().tool_finished(&call.id);
    finish_child_call(&context, call, output)
}

fn ranked_search(
    context: &CallContext<'_, '_, '_>,
    call: &ToolCall,
    rerank: Option<RerankContext<'_>>,
) -> ToolOutput {
    use crate::tools::code::navigation::RankedSources;
    let sources = match RankedSources::parse(&call.arguments) {
        Ok(Some(sources)) => sources,
        Ok(None) => return refuse("missing ranked search sources".into()),
        Err(error) => return refuse(error),
    };
    let env = context.env;
    let workspace = sources.workspace().then(|| {
        let owner = ToolCall {
            arguments: sources.workspace_args(&call.arguments),
            ..call.clone()
        };
        match crate::agent::model::roles::retrieval_request(
            env.workspace,
            "find",
            &owner.arguments,
            env.interrupt,
        ) {
            Ok(Some(request)) => semantic_find(
                env,
                context.job,
                context.surface,
                SemanticCall {
                    call: &owner,
                    request,
                },
                rerank,
                context.approver,
                context.callback_gate,
            ),
            Ok(None) => execute(env, &owner, None, None),
            Err(error) => ToolOutput::err(error),
        }
    });
    if env.interrupt.load(Ordering::SeqCst) {
        return crate::agent::interrupted_tool();
    }
    let memory = sources
        .project_memory()
        .then(|| ranked_project_memory(context, call, sources));
    if env.interrupt.load(Ordering::SeqCst) {
        return crate::agent::interrupted_tool();
    }
    sources.render(workspace, memory)
}

fn ranked_project_memory(
    context: &CallContext<'_, '_, '_>,
    call: &ToolCall,
    sources: crate::tools::code::navigation::RankedSources,
) -> crate::tools::code::navigation::SourceResult {
    use crate::agent::run::dispatch::ranked_search::memory_permission_calls;
    use crate::tools::code::navigation::{MEMORY_MAX_BYTES, SearchSourceFailure as Failure};
    let env = context.env;
    let names = context.surface.names;
    if !crate::agent::run::public_tools::memory::ranked_source_offered(|route| {
        names.iter().any(|name| name == route.owner)
    }) {
        return Err(Failure::unavailable(
            "project memory is not offered to this worker",
        ));
    }
    if context.surface.provenance != approval::CallProvenance::Structured {
        return Err(Failure::refused(
            "a recovered call does not grant access to an additional source",
        ));
    }
    for permission_call in memory_permission_calls(call, sources) {
        if ["pre_tool_use", "post_tool_use"].into_iter().any(|event| {
            crate::agent::safety::hooks::wanted_for_tool(
                &env.config.hooks,
                event,
                &permission_call.name,
            )
        }) {
            return Err(Failure::refused(
                "project memory requires an explicit call under current hook policy",
            ));
        }
        if let Some(reason) = gate_intercept(
            context.callback_gate,
            env.workspace.root(),
            &permission_call,
        ) {
            return Err(Failure::refused(reason));
        }
        context
            .approver
            .borrow_mut()
            .authorize_from(
                &permission_call,
                "Read saved facts from the current project only",
                (false, env.workspace.shell_policy()),
                approval::CallProvenance::AuxiliaryRead,
                env.interrupt,
            )
            .map_err(|_| {
                Failure::refused("project memory is denied or requires separate approval")
            })?;
    }
    let root = env.workspace.root();
    let query = call.arguments["query"]
        .as_str()
        .expect("validated ranked query");
    let limit = sources.memory_limit();
    if let Some((children, memory)) = context
        .children
        .and_then(|children| children.memory.as_ref().map(|memory| (children, memory)))
    {
        if memory.id() != crate::config::memory_backend::MemoryBackendId::Semantic {
            return Err(Failure::unavailable(
                "selected backend has no local project fact index",
            ));
        }
        let authority = children.memory_authority();
        memory.bind(authority.clone());
        return memory
            .search_project(&authority, root, query, limit, MEMORY_MAX_BYTES)
            .map_err(|error| Failure::failed(format!("{error:#}")));
    }
    if env.config.memory.backend != crate::config::memory_backend::MemoryBackendId::Provenance {
        return Err(Failure::unavailable(
            "worker has no local project fact bank",
        ));
    }
    let result = env
        .ext
        .get("memory")
        .filter(|tool| tool.serves_root(root))
        .and_then(|tool| tool.project_memory_search(root, query, limit, MEMORY_MAX_BYTES));
    result
        .ok_or_else(|| Failure::unavailable("worker has no local project fact bank"))?
        .map_err(|error| Failure::failed(format!("{error:#}")))
}

pub(super) struct GroupContext<'a, 'rules> {
    pub children: &'a ChildBackends,
    pub callback_gate: Option<&'a CallbackGate<'rules>>,
    pub pending: &'a mut Vec<String>,
    pub steps: u32,
}

/// Run an admitted native resource wave through the existing parallel executor. All policy and
/// computed-path callbacks remain on this child controller, including the live parent approver.
pub(super) fn run_group(
    env: Env<'_>,
    job: &Job<'_>,
    surface: ToolSurface<'_>,
    calls: &[ToolCall],
    approver: &mut dyn Approver,
    context: GroupContext<'_, '_>,
) -> Vec<(ToolOutput, f64)> {
    let GroupContext {
        children,
        callback_gate,
        pending,
        steps,
    } = context;
    let approver = RefCell::new(approver);
    let preview_abort = Cell::new(false);
    let contexts: Vec<_> = calls
        .iter()
        .map(|_| CallContext {
            env,
            job,
            surface,
            approver: &approver,
            children: Some(children),
            preview_abort: Some(&preview_abort),
            callback_gate,
            approval_denied: Cell::new(false),
        })
        .collect();
    let mut results = vec![None; calls.len()];
    let mut ready = Vec::new();
    let mut positions = Vec::new();
    for (index, call) in calls.iter().enumerate() {
        match prepare_child_call(&contexts[index], call, &mut None) {
            ControlFlow::Break(output) => results[index] = Some((output, 0.0)),
            ControlFlow::Continue(prepared) => {
                if call.name == "edit"
                    && env.workspace.edit_settings().streaming_abort
                    && preview_reads_authorized(env, call, &approver)
                {
                    let preview = tools::preview_edit(env.workspace, &call.arguments);
                    if tools::preview_edit_should_abort(&preview) {
                        return calls.iter().map(|_| (refuse(format!("Native child wave not started: completed edit preview failed: {}",preview.text)),0.0)).collect();
                    }
                }
                ready.push(prepared.call);
                positions.push(index);
            }
        }
    }
    let bounds: Vec<_> = ready
        .iter()
        .map(|call| {
            crate::agent::run::dependency_dispatch::footprint_for(
                env.workspace,
                env.workspace.edit_mode(),
                env.ext,
                call,
            )
        })
        .collect();
    let mut authorize = |call: &ToolCall, tool: &str, paths: &[PathBuf], unbounded: bool| {
        let ready_index = ready
            .iter()
            .position(|c| c.id == call.id)
            .ok_or("unknown native child call")?;
        let source_read = matches!(call.name.as_str(), "edit" | "write") && tool == "read";
        if (tool != call.name && !source_read)
            || !bounds[ready_index]
                .as_ref()
                .is_some_and(|b| b.permits(paths, unbounded, source_read))
        {
            return Err("native child effect exceeded its admitted resource contract".into());
        }
        contexts[positions[ready_index]].authorize_mutation(call, tool, paths, unbounded)
    };
    let mut ui = RuleUi {
        observer: &approver,
        steps,
        stream: children.transcript.clone(),
        stream_error: None,
        registry: env.ext,
    };
    let outputs = crate::agent::run::dispatch::parallel_tools_with_mutations(
        crate::agent::ParallelToolContext {
            workspace: env.workspace,
            config: env.config,
            ext: env.ext,
            interrupt: env.interrupt,
            ui: &mut ui,
            pending_steering: pending,
            deadline: None,
        },
        &ready,
        None,
        None,
        Some(&mut authorize),
        Some(&children.cancellation.turn(env.interrupt.clone())),
        None,
    );
    for (index, (output, seconds)) in positions.into_iter().zip(outputs) {
        results[index] = Some((
            finish_child_call(&contexts[index], &calls[index], output),
            seconds,
        ));
    }
    results
        .into_iter()
        .map(|r| r.expect("every admitted child call settled"))
        .collect()
}

fn prepare_child_call(
    context: &CallContext<'_, '_, '_>,
    call: &llm::ToolCall,
    rerank: &mut Option<RerankContext<'_>>,
) -> ControlFlow<ToolOutput, PreparedCall> {
    let CallContext {
        env,
        job,
        surface,
        approver,
        children,
        preview_abort,
        callback_gate,
        ..
    } = context;
    let env = *env;
    let callback_gate = *callback_gate;
    let ToolSurface {
        schemas,
        names,
        provenance,
    } = *surface;
    let mut expanded = call.clone();
    if let Err(error) = crate::agent::window::file_handles::expand(env.workspace, &mut expanded) {
        return ControlFlow::Break(refuse(format!("File reference refused: {error}")));
    }
    let call = &expanded;
    if preview_abort.is_some_and(std::cell::Cell::get) {
        return ControlFlow::Break(refuse("This call was not executed: an authorized completed edit preview failed earlier in this assistant batch.".into()));
    }
    if matches!(call.name.as_str(), "edit" | "write")
        && let Some(option) = crate::agent::verify::verify_tool::check_option(call)
    {
        return ControlFlow::Break(refuse(format!(
            "{} {option} requires the foreground controller's test runner; no mutation was executed. Child workers can run their scoped tests through bash.",
            call.name
        )));
    }
    if let Some((kind, why)) = call_form_error(call, schemas, names) {
        let help = (kind == "schema")
            .then(|| parameter_help(env, &call.name))
            .flatten();
        let text = match help {
            // The full parameter list replaces the short guide: one field list, not two.
            Some(help) => {
                let problem = why
                    .split_once(crate::runtime::arguments::GUIDE_SEPARATOR)
                    .map_or(why.as_str(), |(problem, _)| problem);
                format!(
                    "invalid tool call: {problem}. Not run; fix the arguments and call again.\n{help}"
                )
            }
            None => format!("invalid tool call: {why}"),
        };
        return ControlFlow::Break(refuse(text));
    }
    if let Some(context) = rerank.as_ref() {
        let journal = context.children.journal.borrow();
        if journal.pending.is_some() || journal.exploration.requested_rewind() {
            return ControlFlow::Break(refuse("private context transition already staged; further unstarted calls and callbacks are refused".into()));
        }
    }
    if let Some(reason) = gate_intercept(callback_gate, env.workspace.root(), call) {
        return ControlFlow::Break(refuse(reason));
    }
    if call.name == "task" {
        match crate::agent::safety::hooks::pre_tool_with(
            &env.config.hooks,
            env.workspace.root(),
            &call.name,
            &call.arguments,
            env.interrupt,
            &mut |notice| approver.borrow_mut().notice(notice),
        ) {
            Err(reason) => return ControlFlow::Break(refuse(reason)),
            Ok(Some(arguments)) if arguments != call.arguments => return ControlFlow::Break(refuse(
                "A spawn hook changed the task; submit revised arguments for a fresh policy check."
                    .into(),
            )),
            _ => {}
        }
        if let Err(denial) = approver.borrow_mut().authorize_from(
            call,
            &format!("[{}] {}", job.label, describe(call)),
            (
                approval::needs_approval(env.ext, call),
                env.workspace.shell_policy(),
            ),
            provenance,
            env.interrupt,
        ) {
            return ControlFlow::Break(refuse(denial.message().into()));
        }
        let env = if let Some(context) = rerank.as_mut() {
            let context_cap = Some(child_window(env, context.backend));
            context.backend.release();
            Env { context_cap, ..env }
        } else {
            env
        };
        let mut output = crate::agent::workers::subagents::nested(
            env,
            job,
            &call.arguments,
            names,
            &mut **approver.borrow_mut(),
        );
        crate::agent::safety::hooks::post_tool_with(
            &env.config.hooks,
            env.workspace.root(),
            &call.name,
            &call.arguments,
            &mut output,
            env.interrupt,
            &mut |notice| approver.borrow_mut().notice(notice),
        );
        return ControlFlow::Break(output);
    }
    if call.name == "message" {
        if provenance == approval::CallProvenance::RecoveredText
            && let Err(denial) = approver.borrow_mut().authorize_from(
                call,
                &describe(call),
                (false, env.workspace.shell_policy()),
                provenance,
                env.interrupt,
            )
        {
            return ControlFlow::Break(refuse(denial.message().into()));
        }
        if call.arguments.get("output").is_some() {
            return ControlFlow::Break(crate::agent::workers::live_tasks::output(
                crate::agent::workers::live_tasks::output_action(&call.arguments)
                    .and_then(|args| approver.borrow_mut().peer_output(args)),
            ));
        }
        return ControlFlow::Break(crate::agent::workers::live_tasks::output(
            approver.borrow_mut().peer_message(&call.arguments),
        ));
    }
    let private_control = matches!(
        call.name.as_str(),
        "context_notes" | "new_context" | "checkpoint" | "rewind"
    );
    // Provenance children (no selected runtime) run `memory` as an extension tool.
    let memory_action = crate::storage::memory_backend::call_action(&call.name, &call.arguments)
        .filter(|_| children.is_none_or(|children| children.memory.is_some()));
    let memory_tool = memory_action.is_some();
    if memory_action.is_some_and(|action| !crate::storage::memory_backend::reads(action)) {
        if env.plan_mode || !job.spec.mutates {
            return ControlFlow::Break(refuse("denied: selected memory mutation is unavailable during plan review or to a read-only child".into()));
        }
        match approver.borrow_mut().memory_capture_allowed(env.interrupt) {
            Ok(true) => {}
            Ok(false) => {
                return ControlFlow::Break(refuse(
                    "denied: current owner read-only/plan policy blocks selected memory mutation"
                        .into(),
                ));
            }
            Err(error) => {
                return ControlFlow::Break(refuse(format!(
                    "selected memory mutation authority unavailable: {error}"
                )));
            }
        }
    }
    let needs_approval = !private_control
        && if memory_tool {
            matches!(memory_action, Some("retain" | "learn"))
        } else {
            approval::needs_approval_for_shell(env.ext, call, env.workspace.shell_policy())
        };
    if !job.spec.mutates && needs_approval {
        return ControlFlow::Break(refuse(read_only_refusal(&call.name)));
    }
    let summary = format!("[{}] {}", job.label, describe(call));
    if let Err(denial) = approver.borrow_mut().authorize_from(
        call,
        &summary,
        (needs_approval, env.workspace.shell_policy()),
        provenance,
        env.interrupt,
    ) {
        return ControlFlow::Break(refuse(denial.message().into()));
    }
    if env.interrupt.load(Ordering::SeqCst) {
        return ControlFlow::Break(crate::agent::interrupted_tool());
    }
    ControlFlow::Continue(PreparedCall {
        call: expanded,
        private_control,
        memory_tool,
    })
}

impl CallContext<'_, '_, '_> {
    fn authorize_mutation(
        &self,
        call: &llm::ToolCall,
        tool: &str,
        paths: &[std::path::PathBuf],
        unbounded: bool,
    ) -> std::result::Result<(), String> {
        let Self {
            env,
            job,
            approver,
            children,
            preview_abort,
            callback_gate,
            approval_denied,
            ..
        } = self;
        let callback_gate = *callback_gate;
        if env.interrupt.load(Ordering::SeqCst) {
            return Err("native effect cancelled before authorization".into());
        }
        if preview_abort.is_some_and(std::cell::Cell::get) {
            return Err(
                "native effect refused after an authorized completed edit preview failed".into(),
            );
        }
        if children.is_some_and(|children| {
            let journal = children.journal.borrow();
            journal.pending.is_some() || journal.exploration.requested_rewind()
        }) {
            return Err("private context transition staged before this effect".into());
        }
        if !job.spec.mutates {
            return Err("denied: read-only subagent cannot execute a native mutation".into());
        }
        if let Some(reason) = gate_blocked(callback_gate) {
            return Err(reason);
        }
        let scope = if tool == "read" {
            crate::agent::workers::subagents::MutationScope::SourceRead
        } else {
            crate::agent::workers::subagents::MutationScope::Workspace
        };
        let approved = approver.borrow_mut().authorize_mutation(
            call,
            tool,
            paths,
            unbounded,
            env.interrupt,
            scope,
        );
        if approved.is_err() {
            approval_denied.set(true);
        }
        approved?;
        if scope == crate::agent::workers::subagents::MutationScope::SourceRead {
            return Ok(());
        }
        let observed = crate::agent::safety::rules::mutation_call(
            env.workspace.root(),
            env.workspace.additional_roots(),
            call,
            paths,
            unbounded,
        )?;
        if let Some(reason) = gate_intercept(callback_gate, env.workspace.root(), &observed) {
            return Err(reason);
        }
        Ok(())
    }
    fn confirm(&self, call: &llm::ToolCall, summary: &str) -> bool {
        let Self {
            env,
            job,
            approver,
            approval_denied,
            ..
        } = self;
        if env.interrupt.load(Ordering::SeqCst) {
            return false;
        }
        let summary = format!("[{}] {summary}", job.label);
        let authorized = approver
            .borrow_mut()
            .authorize_with_cancel(call, &summary, true, env.interrupt)
            .is_ok();
        if !authorized {
            approval_denied.set(true);
        }
        authorized
    }
}

fn rewrite_child_call(
    context: &CallContext<'_, '_, '_>,
    call: &llm::ToolCall,
) -> std::result::Result<Option<llm::ToolCall>, String> {
    let CallContext {
        env,
        surface,
        approver,
        callback_gate,
        ..
    } = context;
    let callback_gate = *callback_gate;
    let ToolSurface {
        schemas,
        names,
        provenance,
    } = *surface;
    let root = env.workspace.root();
    let mut rewritten;
    match crate::agent::safety::hooks::pre_tool_with(
        &env.config.hooks,
        root,
        &call.name,
        &call.arguments,
        env.interrupt,
        &mut |notice| approver.borrow_mut().notice(notice),
    ) {
        Err(reason) => {
            approver.borrow_mut().policy_explanation(
                call,
                &approval::PolicyExplanation {
                    reason: approval::PolicyReason::HookVeto,
                    rule_scope: None,
                },
            );
            Err(reason)
        }
        Ok(None) => Ok(None),
        Ok(Some(arguments)) => {
            // Only schema-valid read-only rewrites are supported here. The original
            // authorization does not cover a rewritten path or other policy inputs.
            rewritten = llm::ToolCall {
                arguments,
                ..call.clone()
            };
            if !crate::agent::run::public_tools::same_grouped_action(call, &rewritten) {
                return Err("pre_tool_use rewrote the admitted tool into another public action; submit the revised action as a new call".into());
            }
            if let Err(error) =
                crate::agent::window::file_handles::expand(env.workspace, &mut rewritten)
            {
                return Err(format!("File reference refused: {error}"));
            }
            if approval::needs_approval_for_shell(env.ext, &rewritten, env.workspace.shell_policy())
                || call_form_error(&rewritten, schemas, names).is_some()
            {
                return Err("A pre_tool_use hook rewrote this call into one that needs approval or fails its schema; subagents only run rewritten read-only calls. Retry with arguments the hook accepts unchanged.".into());
            }
            if let Err(denial) = approver.borrow_mut().authorize_from(
                &rewritten,
                &summarize(&rewritten),
                (false, env.workspace.shell_policy()),
                provenance,
                env.interrupt,
            ) {
                return Err(denial.message().into());
            }
            if let Some(reason) = gate_intercept(callback_gate, env.workspace.root(), &rewritten) {
                return Err(reason);
            }
            Ok(Some(rewritten))
        }
    }
}

/// `tool.batch([...])` from a worker code cell. Consecutive entries that are offered, hook-free
/// parallel reads this worker's approver authorizes and the portable-rule gate admits run together
/// through the ordinary parallel-read group (the worker's own read path). Every other entry is an
/// ordinary serial callback (`serial`) with its own admission and approval, and closes the read
/// group before it. Results keep entry order; each group is admitted only after the entries before
/// it settled. Steering that arrives meanwhile stays queued for the worker's round loop.
fn child_code_batch(
    context: &CallContext<'_, '_, '_>,
    parent: &llm::ToolCall,
    calls: impl ExactSizeIterator<Item = Result<ToolCall, String>>,
    steps: u32,
    serial: &mut dyn FnMut(ToolCall) -> ToolOutput,
) -> Vec<ToolOutput> {
    let env = context.env;
    let provenance = context.surface.provenance;
    let hooks_free = ["pre_tool_use", "post_tool_use"]
        .iter()
        .all(|event| !crate::agent::safety::hooks::wanted(&env.config.hooks, event));
    let shareable = |entry: &ToolCall| {
        env.config.eval.parallel_batches
            && hooks_free
            && provenance == approval::CallProvenance::Structured
            && approval::parallel_read(env.ext, &entry.name, &entry.arguments)
    };
    let count = calls.len();
    let mut outputs = Vec::with_capacity(count);
    let mut pending = calls.peekable();
    while pending.peek().is_some() {
        let mut reads = Vec::new();
        let mut next = None;
        for entry in pending.by_ref() {
            match entry {
                Ok(call) if shareable(&call) => {
                    if let Some(reason) =
                        gate_intercept(context.callback_gate, env.workspace.root(), &call)
                    {
                        next = Some(Err(reason));
                        break;
                    }
                    if let Err(denial) = context.approver.borrow_mut().authorize_from(
                        &call,
                        &summarize(&call),
                        (false, env.workspace.shell_policy()),
                        provenance,
                        env.interrupt,
                    ) {
                        next = Some(Err(denial.message().into()));
                        break;
                    }
                    reads.push(call);
                }
                other => {
                    next = Some(other);
                    break;
                }
            }
        }
        if reads.len() == 1 && count > 1 {
            outputs.push(serial(reads.pop().unwrap()));
        } else if !reads.is_empty() {
            outputs.extend(child_shared_reads(context, parent, &reads, steps));
        }
        if let Some(entry) = next {
            outputs.push(match entry {
                Ok(call) => serial(call),
                Err(reason) => refuse(reason),
            });
        }
    }
    outputs
}

/// One admitted group of worker callback reads through the parallel-read group.
fn child_shared_reads(
    context: &CallContext<'_, '_, '_>,
    parent: &llm::ToolCall,
    calls: &[ToolCall],
    steps: u32,
) -> Vec<ToolOutput> {
    let env = context.env;
    for entry in calls {
        context.approver.borrow_mut().notice(&format!(
            "[{} callback] {}",
            parent.name,
            summarize(entry)
        ));
    }
    let mut ui = CallbackReadUi(RuleUi {
        observer: context.approver,
        steps,
        stream: context
            .children
            .and_then(|children| children.transcript.clone()),
        stream_error: None,
        registry: env.ext,
    });
    let mut steering = Vec::new();
    let results = crate::agent::run::dispatch::parallel_tools_with_reads(
        crate::agent::ParallelToolContext {
            workspace: env.workspace,
            config: env.config,
            ext: env.ext,
            interrupt: env.interrupt,
            ui: &mut ui,
            pending_steering: &mut steering,
            deadline: None,
        },
        calls,
        None,
        None,
        None,
    );
    debug_assert!(steering.is_empty(), "callback reads never take steering");
    let outputs = calls
        .iter()
        .zip(results)
        .map(|(entry, (mut output, _))| {
            let image = match crate::agent::callback_image(env.workspace, entry, &mut output, None)
            {
                Ok(image) => image,
                Err(error) => {
                    output.is_error = true;
                    output.text.push_str(&format!(
                        "\n[Preparing callback image evidence failed: {error:#}]"
                    ));
                    None
                }
            };
            context.approver.borrow_mut().notice(&format!(
                "[{} callback result] {}",
                parent.name,
                crate::agent::truncate(&output.text, 2000)
            ));
            if let Err(error) = crate::agent::callback_image_payload(&mut output, image) {
                output.is_error = true;
                output.text.push_str(&format!(
                    "\n[Encoding callback image payload failed: {error:#}]"
                ));
            }
            output
        })
        .collect();
    context
        .approver
        .borrow_mut()
        .tool_started(&parent.id, &parent.name, env.ext);
    outputs
}

/// The worker's progress surface for a callback read group. It never takes steering: a message
/// arriving mid-cell stays queued for the worker's round loop instead of being consumed here.
struct CallbackReadUi<'a, 'b, 'c>(RuleUi<'a, 'b, 'c>);

impl crate::agent::Ui for CallbackReadUi<'_, '_, '_> {
    fn tool_call_with_args(&mut self, call_id: &str, name: &str, summary: &str, args: &Value) {
        self.0.tool_call_with_args(call_id, name, summary, args);
    }
    fn tool_result_with_id(&mut self, call_id: &str, name: &str, output: &ToolOutput) {
        self.0.tool_result_with_id(call_id, name, output);
    }
    fn notice(&mut self, message: &str) {
        self.0.notice(message);
    }
}

fn execute_child_call(
    context: &CallContext<'_, '_, '_>,
    original: &llm::ToolCall,
    call: &llm::ToolCall,
    prepared_call: &PreparedCall,
    rerank: &mut Option<RerankContext<'_>>,
    code_tool: Option<std::sync::Arc<dyn crate::tools::integrations::ext::Tool>>,
) -> ToolOutput {
    let CallContext {
        env,
        job,
        surface,
        approver,
        children,
        preview_abort,
        callback_gate,
        ..
    } = context;
    let env = *env;
    let surface = *surface;
    let callback_gate = *callback_gate;
    let ToolSurface { schemas, names, .. } = surface;
    let private_control = prepared_call.private_control;
    let memory_tool = prepared_call.memory_tool;
    // Mutation/confirmation policy stays bound to the original authorized call, as before.
    let authorize_mutation = |tool: &str, paths: &[std::path::PathBuf], unbounded: bool| {
        context.authorize_mutation(original, tool, paths, unbounded)
    };
    let confirm = |summary: &str| context.confirm(original, summary);
    let prepared = children
        .and_then(|children| child_speculation_key(env, job, call, &children.namespace))
        .and_then(|key| {
            env.workspace
                .speculation
                .take_named(env.workspace, &call.name, &call.arguments, &key)
        });
    if let Some(output) = prepared {
        output
    } else if let Some(tool) = code_tool {
        let mut callbacks = 0usize;
        let mut questions = Vec::new();
        let steps = rerank.as_ref().map_or(0, |context| *context.steps);
        // Per-callback admission shared by single callbacks and serial `tool.batch` entries.
        let blocked = || {
            if env.interrupt.load(Ordering::SeqCst) {
                return Some(crate::agent::interrupted_tool());
            }
            if preview_abort.is_some_and(std::cell::Cell::get) {
                return Some(ToolOutput::err(
                    "code-mode callbacks are blocked after an authorized completed edit preview failure",
                ));
            }
            gate_blocked(callback_gate).map(ToolOutput::err)
        };
        let callback_names: Vec<_> = names
            .iter()
            .filter(|name| {
                !matches!(name.as_str(), "task" | "finish" | "exit_plan")
                    && !env
                        .ext
                        .get(name)
                        .is_some_and(|tool| tool.supports_tool_dispatch())
                    && crate::agent::run::public_tools::callback_owner_available(name)
            })
            .cloned()
            .collect();
        let mut callback_schemas: Vec<_> = schemas
            .iter()
            .filter(|schema| {
                schema["function"]["name"]
                    .as_str()
                    .is_some_and(|name| callback_names.iter().any(|n| n == name))
            })
            .cloned()
            .collect();
        crate::agent::run::public_tools::project_with(
            &mut callback_schemas,
            crate::agent::run::public_tools::callback_route_available,
            Some(env.ext),
        );
        let prepare = |mut entry: ToolCall| -> Result<ToolCall, String> {
            if let Some(refusal) = blocked() {
                return Err(refusal.text);
            }
            if entry.name == crate::tools::exec::eval::BATCH_CALLBACK {
                return Err("tool.batch entries cannot nest tool.batch".into());
            }
            crate::agent::run::public_tools::decode(&mut entry, &callback_schemas)?;
            entry.name =
                crate::agent::run::tool_compat::canonical_name(&entry.name, &callback_names)
                    .into_owned();
            if !callback_names.contains(&entry.name) {
                return Err(format!(
                    "tool {:?} is not available in this code-mode scope",
                    entry.name
                ));
            }
            crate::agent::run::dispatch::prepare_callback_arguments(
                &mut entry,
                schemas,
                &callback_names,
                env.workspace,
                true,
            )?;
            crate::agent::run::public_tools::verify_native_offer(&entry, &callback_schemas)?;
            Ok(entry)
        };
        let mut nested_call = |mut nested: ToolCall| -> ToolOutput {
            if let Some(refusal) = blocked() {
                return refusal;
            }
            let intent = if let Some(children) = children
                && crate::agent::run::dispatch::callback_needs_intent(
                    env.ext,
                    &nested,
                    &env.config.hooks,
                ) {
                match children
                    .journal
                    .borrow_mut()
                    .session
                    .begin_nested_tool(&call.id, &nested.name)
                {
                    Ok(intent) => intent,
                    Err(error) => {
                        return crate::agent::run::dispatch::journal_intent_refused(error);
                    }
                }
            } else {
                None
            };
            nested.id.clear(); // A callback is not a real accepted native turn-control call.
            let context = rerank.as_mut().map(|context| RerankContext {
                backend: &mut *context.backend,
                adapter: context.adapter,
                steps: &mut *context.steps,
                budget: context.budget,
                children: context.children,
                preview_abort: context.preview_abort,
                capture: context.capture,
            });
            approver.borrow_mut().notice(&format!(
                "[{} callback] {}",
                call.name,
                summarize(&nested)
            ));
            // The shared gate runs once in call_tool, before nested authorization.
            let mut output = call_tool(
                env,
                job,
                surface,
                &nested,
                &mut **approver.borrow_mut(),
                context,
                callback_gate,
            );
            if let Some(children) = children {
                crate::agent::run::dispatch::settle_callback_intent(
                    &mut children.journal.borrow_mut().session,
                    intent,
                    &mut output,
                );
            }
            let image =
                match crate::agent::callback_image(env.workspace, &nested, &mut output, None) {
                    Ok(image) => image,
                    Err(error) => {
                        output.is_error = true;
                        output.text.push_str(&format!(
                            "\n[Preparing callback image evidence failed: {error:#}]"
                        ));
                        None
                    }
                };
            approver.borrow_mut().notice(&format!(
                "[{} callback result] {}",
                call.name,
                crate::agent::truncate(&output.text, 2000)
            ));
            if let Err(error) = crate::agent::callback_image_payload(&mut output, image) {
                output.is_error = true;
                output.text.push_str(&format!(
                    "\n[Encoding callback image payload failed: {error:#}]"
                ));
            }
            if nested.name == "ask" {
                questions.push(json!({"parent":call.name,"arguments":nested.arguments,"text":output.text,"data":output.data,"is_error":output.is_error}));
            }
            approver
                .borrow_mut()
                .tool_started(&call.id, &call.name, env.ext);
            output
        };
        let mut dispatch = |request| {
            if let Some(refusal) = blocked() {
                return refusal;
            }
            callbacks += 1;
            if callbacks > CODE_CALLBACK_LIMIT {
                return ToolOutput::err("code-mode callback limit exceeded (128 per cell)");
            }
            match request {
                crate::tools::integrations::ext::ToolCallback::Schemas => ToolOutput {
                    execution: Default::default(),
                    data: Some(Value::Array(
                        callback_schemas
                            .iter()
                            .cloned()
                            .map(|mut schema| {
                                crate::llm::tool_offer::strip_bookkeeping(&mut schema);
                                schema
                            })
                            .collect(),
                    )),
                    text: String::new(),
                    is_error: false,
                },
                crate::tools::integrations::ext::ToolCallback::Call { name, arguments }
                    if name == crate::tools::exec::eval::BATCH_CALLBACK =>
                {
                    let calls =
                        match crate::agent::run::dispatch::code_batch_calls(&arguments, &call.id) {
                            Ok(calls) => calls,
                            Err(refusal) => return ToolOutput::err(refusal),
                        };
                    // Each entry counts against the cell's limit, as the driver counts them.
                    callbacks += calls.len().saturating_sub(1);
                    if callbacks > CODE_CALLBACK_LIMIT {
                        return ToolOutput::err("code-mode callback limit exceeded (128 per cell)");
                    }
                    let outputs = child_code_batch(
                        context,
                        call,
                        calls.into_iter().map(prepare),
                        steps,
                        &mut nested_call,
                    );
                    crate::agent::run::dispatch::code_batch_output(outputs)
                }
                crate::tools::integrations::ext::ToolCallback::Call { name, arguments } => {
                    match prepare(ToolCall {
                        id: String::new(),
                        name,
                        arguments,
                        malformed_arguments: false,
                    }) {
                        Ok(nested) => nested_call(nested),
                        Err(reason) => refuse(reason),
                    }
                }
            }
        };
        let mut output = crate::tools::exec::execution::with_dispatch(
            env.ext,
            tool.as_ref(),
            &ToolContext {
                workspace: env.workspace,
                config: env.config,
                mutation_authorizer: Some(&authorize_mutation),
                confirm: Some(&confirm),
            },
            &call.arguments,
            &|_| {},
            env.interrupt,
            &mut dispatch,
        );
        if !questions.is_empty() {
            if !output.data.as_ref().is_some_and(Value::is_object) {
                output.data = Some(json!({"code_output":output.data.take()}));
            }
            output.data.as_mut().expect("object code result")["dial_question_results"] =
                json!(questions);
        }
        output
    } else if matches!(call.name.as_str(), "edit" | "write") {
        let context = std::cell::RefCell::new(rerank.as_mut());
        let repair = |request: &tools::EditRepairRequest| -> std::result::Result<String, String> {
            let mut context = context.borrow_mut();
            let context = context
                .as_mut()
                .ok_or("edit repair requires the active child model controller")?;
            if !env.config.model_roles.contains_key("coach") {
                return Err("edit repair requires a configured coach model role".into());
            }
            let repair =
                crate::agent::run::edit_runtime::repair_request(request, env.harness.max_tokens)?;
            let text = child_role_chat(
                env,
                context.backend,
                context.adapter,
                ChildRoleCall {
                    role: "coach",
                    purpose: llm::usage::Purpose::Repair,
                    request: &repair.chat,
                    steps: context.steps,
                    budget: context.budget,
                    model_override: None,
                    timeout: None,
                    operation: None,
                },
                approver,
                context.children,
            )
            .map_err(|error| format!("{error:#}"))?;
            let response = repair.complete(&text);
            if response.is_err() {
                with_child_role_backend(
                    env,
                    context.backend,
                    "coach",
                    llm::usage::Purpose::Repair,
                    None,
                    context.children,
                    |backend, _, _| backend.record_discarded_response(),
                )
                .map_err(|error| format!("{error:#}"))?;
            }
            response
        };
        let ctx = ToolContext {
            workspace: env.workspace,
            config: env.config,
            mutation_authorizer: Some(&authorize_mutation),
            confirm: Some(&confirm),
        };
        if call.name == "edit" {
            tools::edit_with_context(&ctx, &call.arguments, Some(&repair), env.interrupt)
        } else {
            tools::write_with_context(&ctx, &call.arguments, Some(&repair), env.interrupt)
        }
    } else if private_control || call.name == "session_search" {
        let result = (|| -> Result<ToolOutput> {
            let children = rerank
                .as_ref()
                .context("private history tools require the actual child controller")?
                .children;
            let mut journal = children.journal.borrow_mut();
            match call.name.as_str() {
                "context_notes" => {
                    let mut output = crate::agent::window::context_notes::execute_notes(
                        &mut journal.session,
                        &call.arguments,
                        &children.namespace,
                        env.config.compaction.experimental_context_management,
                        env.interrupt,
                    );
                    if let Some(data) = output.data.as_mut().and_then(Value::as_object_mut) {
                        data.remove("durable");
                        data.insert("private_task_lifetime".into(), json!(true));
                    }
                    output.text.push_str(
                        "\n[Private child journal: available only until this task ends.]",
                    );
                    Ok(output)
                }
                "new_context" => {
                    anyhow::ensure!(
                        !call.id.is_empty(),
                        "new_context requires a real accepted native tool call and paired result; it is not a code callback"
                    );
                    anyhow::ensure!(
                        !journal.exploration.busy(),
                        "rewind the active investigation before new_context"
                    );
                    let (output, request) =
                        crate::agent::window::context_notes::request_new_context(
                            &journal.session,
                            &call.arguments,
                            &children.namespace,
                            &call.id,
                            env.config.compaction.experimental_context_management,
                            env.interrupt,
                        )?;
                    journal.pending = Some(request);
                    journal.control_call = Some(call.clone());
                    Ok(output)
                }
                "checkpoint" | "rewind" => {
                    anyhow::ensure!(
                        env.config.checkpoint.enabled,
                        "private checkpoint tools are disabled"
                    );
                    anyhow::ensure!(
                        ["checkpoint", "session_search"]
                            .iter()
                            .all(|required| names.iter().any(|name| name == required)),
                        "private checkpoint requires both lifecycle tools and permitted raw memory session recovery"
                    );
                    let (owner, _) =
                        crate::tools::surface::facade::owner_view(&call.name, &call.arguments);
                    anyhow::ensure!(
                        env.config
                            .active_model_profile()
                            .and_then(|profile| profile.tools.as_ref())
                            .is_none_or(|allowed| allowed
                                .iter()
                                .any(|name| name == &owner || name == &call.name)),
                        "private checkpoint operation is unavailable under this model tool allowlist"
                    );
                    let policy = child_policy(env, job, schemas, &journal.rule_policy)?;
                    let output = journal.exploration.request(
                        call,
                        &children.namespace,
                        policy,
                        crate::storage::session::Session::exploration_timestamp(),
                        env.interrupt,
                    );
                    if !output.is_error {
                        journal.control_call = Some(call.clone());
                    }
                    Ok(output)
                }
                "session_search" if call.arguments.get("view").is_some() => {
                    let context = rerank
                        .as_ref()
                        .context("layer recovery requires the actual child controller")?;
                    let selection = env.config.selection();
                    Ok(crate::agent::compact::snapcompact::views::call(
                        &journal.session.messages(),
                        &call.arguments,
                        crate::agent::compact::snapcompact::views::ViewContext {
                            policy: &env.config.compaction,
                            identity: crate::config::compaction::CompactionIdentity {
                                provider: &selection.provider,
                                model: &selection.model,
                                agent: Some(job.kind),
                            },
                            window: child_window(env, context.backend),
                            vision: context.backend.accepts_image_input(),
                            family: context.backend.compaction_snapcompact_family(),
                        },
                        env.interrupt,
                    ))
                }
                "session_search" => {
                    anyhow::ensure!(
                        private_history_available(env, names) && call.arguments["history"] == true,
                        "private journal recovery requires authorized memory action=session with history:true"
                    );
                    Ok(crate::storage::session::session_search_tool::call_owned(
                        None,
                        &journal.session,
                        &call.arguments,
                    ))
                }
                _ => unreachable!(),
            }
        })();
        result.unwrap_or_else(|error| ToolOutput::err(format!("{error:#}")))
    } else if call.name == "ask" {
        match children
            .context("ask requires the actual private child identity")
            .and_then(|children| {
                crate::agent::workflow::questions::prepare(
                    &call.arguments,
                    env.config,
                    false,
                    &children.namespace,
                )
                .map_err(anyhow::Error::msg)
            }) {
            Ok(request) => {
                let outcome = approver.borrow_mut().ask_questions(&request, env.interrupt);
                crate::agent::workflow::questions::output(&request, outcome, env.interrupt)
            }
            Err(error) => ToolOutput::err(format!("{error:#}")),
        }
    } else if memory_tool {
        let result = (|| -> Result<ToolOutput> {
            let context = rerank
                .as_mut()
                .context("memory tools require the genuine child controller")?;
            let memory = context
                .children
                .memory
                .as_ref()
                .context("selected child memory backend is not active")?;
            let authority = context.children.observe_memory()?;
            let mut runner = ChildMemoryRunner::new(
                env,
                ChildMemoryTarget {
                    backend: context.backend,
                    adapter: context.adapter,
                    steps: context.steps,
                    budget: context.budget,
                },
                approver,
                context.children,
                Some(call),
                job.spec.mutates,
                context.capture,
            );
            *context.children.memory_pending.borrow_mut() = Some(call.clone());
            let data = memory.execute_tool(&authority, &call.arguments, &mut runner)?;
            Ok(ToolOutput {
                execution: Default::default(),
                text: serde_json::to_string_pretty(&data)?,
                data: Some(data),
                is_error: false,
            })
        })();
        result.unwrap_or_else(|error| ToolOutput::err(format!("{error:#}")))
    } else {
        shared_check(context, call, || {
            execute(env, call, Some(&authorize_mutation), Some(&confirm))
        })
    }
}

/// Live workers share identical check commands (same command, cwd and source tree) through the
/// team board: a teammate's finished result answers once, and a running one is awaited instead of
/// compiling twice. Asking again runs the command here. A shared result is never this worker's
/// own verification, and a run is published only when the tree was unchanged throughout.
fn shared_check(
    context: &CallContext<'_, '_, '_>,
    call: &llm::ToolCall,
    run: impl FnOnce() -> ToolOutput,
) -> ToolOutput {
    use crate::agent::verify::shared_runs::tree_fingerprint;
    let root = context.env.workspace.root();
    let identity = (call.name == "bash" && context.approver.borrow().live_coordination())
        .then(|| call.arguments["command"].as_str())
        .flatten()
        .filter(|command| crate::agent::memory::selfplay::is_check_command(command))
        .and_then(|command| {
            let cwd = call.arguments["cwd"].as_str().unwrap_or_default();
            tree_fingerprint(root, command, cwd)
                .map(|fingerprint| (command.to_owned(), cwd.to_owned(), fingerprint))
        });
    let Some((command, cwd, fingerprint)) = identity else {
        return run();
    };
    if let Some(shared) =
        context
            .approver
            .borrow_mut()
            .check_before(&command, &fingerprint, context.env.interrupt)
    {
        return shared;
    }
    let output = run();
    let background = output
        .data
        .as_ref()
        .is_some_and(|data| data["background_job"].is_string());
    let exit = (!background)
        .then(|| output.process_outcome())
        .flatten()
        .filter(|process| process.started && !process.timed_out && !process.cancelled)
        .and_then(|process| process.exit_code)
        .filter(|_| {
            tree_fingerprint(root, &command, &cwd).as_deref() == Some(fingerprint.as_str())
        });
    context
        .approver
        .borrow_mut()
        .check_after(&command, &fingerprint, exit, &output.text);
    output
}

fn finish_child_call(
    context: &CallContext<'_, '_, '_>,
    call: &llm::ToolCall,
    mut output: ToolOutput,
) -> ToolOutput {
    let CallContext {
        env,
        approver,
        preview_abort,
        callback_gate,
        approval_denied,
        children,
        ..
    } = context;
    let callback_gate = *callback_gate;
    let root = env.workspace.root();
    if let Some(reason) = gate_blocked(callback_gate) {
        output.is_error = true;
        output.text.push_str(&format!("\n[{reason}]"));
    }
    if preview_abort.is_some_and(std::cell::Cell::get) {
        output.is_error = true;
        output.text.push_str("\n[An authorized completed edit preview failed; further callbacks and unstarted batch actions were refused.]");
    }
    if !approval_denied.get() {
        crate::agent::safety::hooks::post_tool_with(
            &env.config.hooks,
            root,
            &call.name,
            &call.arguments,
            &mut output,
            env.interrupt,
            &mut |notice| approver.borrow_mut().notice(notice),
        );
    }
    if output.is_error
        && let Some(children) = children
    {
        let mut journal = children.journal.borrow_mut();
        journal.exploration.reject_result(call);
        if journal
            .pending
            .as_ref()
            .is_some_and(|request| request.tool_call_id.as_deref() == Some(&call.id))
        {
            journal.pending = None;
            journal.control_call = None;
        }
    }
    output
}

#[cfg(test)]
mod tests;
