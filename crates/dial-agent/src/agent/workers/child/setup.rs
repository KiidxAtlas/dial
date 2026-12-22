//! What a worker is granted before its first request.
use super::*;

/// The complete tool grant of one worker: its agent type's tools, narrowed by the task, the model
/// profile, the project root it runs in and, on resume, the tools it held before.
pub(super) fn granted_tools(
    env: Env,
    job: &Job,
    memory: Option<&std::sync::Arc<crate::storage::memory_backend::MemoryRuntime>>,
    live_coordination: bool,
) -> Vec<String> {
    let mut names = toolset(job.spec, &env.harness.tools, env.ext);
    if env.config.task.can_spawn_at(job.depth)
        && env.harness.tools.iter().any(|name| name == "task")
        && !matches!(
            crate::agent::workers::subagents::spawn_policy(env.config, job),
            crate::agent::base::agent_defs::Spawns::None
        )
    {
        names.push("task".into());
    }
    names.retain(|name| {
        !matches!(
            name.as_str(),
            "context_notes" | "new_context" | "ask" | "checkpoint" | "rewind"
        )
    });
    if env.config.compaction.experimental_context_management {
        names.extend(
            ["context_notes", "new_context", "session_search"]
                .into_iter()
                .map(str::to_owned),
        );
    }
    if env.config.compaction.snapcompact.overlay
        && job.spec.name != "seance"
        && !env.harness.tools.is_empty()
        && env
            .config
            .active_model_profile()
            .is_none_or(|profile| profile.capabilities.tools != Some(false))
    {
        names.push("session_search".into());
    }
    if env.config.ask.enabled && env.harness.tools.iter().any(|name| name == "ask") {
        names.push("ask".into());
    }
    // A selected runtime serves `memory` itself. Without one, provenance's own registered
    // `memory` stays available to the child like any other extension tool; a read-only child
    // is refused its mutating actions when it calls them.
    names.retain(|name| {
        name != crate::storage::memory_backend::TOOL_NAME
            || (memory.is_none() && env.ext.contains(name))
    });
    if let Some(memory) = memory {
        // Mirror the root offer unless an operator pinned the harness list.
        let pinned = env.config.harness.tools != config::tools::default_tools();
        let name = crate::storage::memory_backend::TOOL_NAME;
        let readable = memory
            .actions()
            .iter()
            .any(|action| crate::storage::memory_backend::reads(action));
        if memory.offers_tool()
            && (job.spec.mutates || readable)
            && (!pinned || env.harness.tools.iter().any(|loaded| loaded == name))
        {
            names.push(name.to_owned());
        }
    }
    let checkpoint = env.config.checkpoint.enabled
        && job.allowed_tools.is_some_and(|tools| {
            tools.iter().any(|name| {
                crate::agent::workflow::exploration::TOOL_NAMES.contains(&name.as_str())
            })
        });
    if checkpoint {
        names.extend(
            crate::agent::workflow::exploration::TOOL_NAMES
                .into_iter()
                .map(str::to_owned),
        );
        names.push("session_search".into());
    }
    if let Some(allowed) = job.allowed_tools {
        names.retain(|name| allowed.contains(name));
    }
    if checkpoint {
        for name in crate::agent::workflow::exploration::TOOL_NAMES {
            if !names.iter().any(|offered| offered == name) {
                names.push(name.into());
            }
        }
    }
    if let Some(allowed) = env
        .config
        .active_model_profile()
        .and_then(|profile| profile.tools.as_ref())
    {
        names.retain(|name| allowed.contains(name));
    }
    for name in &mut names {
        *name = crate::agent::run::tool_exposure::controller_name(name).to_owned();
    }
    if !["checkpoint", "session_search"]
        .iter()
        .all(|required| names.iter().any(|name| name == required))
    {
        names.retain(|name| {
            !crate::agent::workflow::exploration::TOOL_NAMES.contains(&name.as_str())
        });
    }
    if env
        .config
        .active_model_profile()
        .is_some_and(|profile| profile.capabilities.tools == Some(false))
        || (!env.config.compaction.snapcompact.overlay && !private_history_available(env, &names))
    {
        names.retain(|name| name != "session_search");
    }
    drop_root_bound(&mut names, env.ext, env.workspace.root());
    names.sort();
    names.dedup();
    if live_coordination
        && !names.is_empty()
        && env
            .config
            .active_model_profile()
            .and_then(|p| p.tools.as_ref())
            .is_none_or(|tools| tools.iter().any(|n| n == "message"))
    {
        names.push("message".into());
    }
    if let Some(allowed) = &job.resume_tools {
        names.retain(|name| allowed.contains(name));
    }
    // A worker without an action contract must not inherit the entire native backend.
    names.retain(|name| {
        ![&env.config.harness.tools, &env.harness.tools]
            .into_iter()
            .any(|tools| {
                crate::agent::modes::restricts_owner(tools.iter().map(String::as_str), name)
            })
    });
    names
}
