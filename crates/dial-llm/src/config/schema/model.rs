//! Model setting declarations. Defaults derive from typed configuration fields.
use super::*;
const CACHE_WARM: EnumValues = &[
    ("off", "Off"),
    ("streaming", "While streaming"),
    ("idle", "Streaming and idle"),
];

const CONTEXT_WINDOW: Kind = numeric!(
    AutoInt,
    2048..=crate::llm::model_config::MAX_CONTEXT_WINDOW as i64,
    step = 1024
);

// A profile may extend the editor's range, never shrink it below the built-in cap.
pub(super) const fn output_tokens(profile_limit: Option<u32>) -> Kind {
    const BASE_MAX: u32 = 8192;
    let max = match profile_limit {
        Some(limit) if limit > BASE_MAX => limit,
        _ => BASE_MAX,
    };
    numeric!(Int, 0..=max as i64, step = 256)
}

pub(super) static MODEL: &[SettingDef] = &[
    field!(
        codebase.context_max_bytes,
        MO,
        "Project understanding",
        "Context budget (bytes)",
        "Maximum saved project context added to a user turn; 0 means unlimited, subject to model context capacity.",
        numeric!(Int, 0..=24000, step = 1024),
        true
    ),
    field!(
        "context_window" => context_limit,
        MO,
        "Context",
        "Current model context",
        "Auto follows this model's capacity and the cloud/local default. Enter auto or a token cap. Model changes reset this override to Auto; smaller loaded server limits still apply.",
        CONTEXT_WINDOW,
    ),
    field!(
        cloud_context_window,
        MO,
        "Context",
        "Cloud context default",
        "Auto uses each cloud model's reported capacity. Enter a token cap to compact cloud history earlier; a numeric current-model override takes precedence.",
        CONTEXT_WINDOW,
    ),
    field!(
        local_context_window,
        MO,
        "Context",
        "Local context default",
        "Auto uses downloaded model metadata or the local server's loaded capacity. Enter a token cap for local models and local/LAN endpoints. This budgets history without preallocating model memory.",
        CONTEXT_WINDOW,
    ),
    field!(
        service_tier,
        MO,
        "Requests",
        "Service tier",
        "Explicit provider request tier. none sends no tier; an explicit tier takes precedence over fast and slow mode. Each provider sends only the tiers it accepts.",
        Kind::Enum(SERVICE_TIER),
    ),
    field!(
        fast_mode,
        MO,
        "Requests",
        "Fast mode",
        "Request priority processing (/fast). Ignored when an explicit service tier is set.",
        Kind::Bool,
    ),
    field!(
        slow_mode,
        MO,
        "Requests",
        "Slow mode",
        "Request flex processing (/slow). Ignored when fast mode or an explicit service tier is set.",
        Kind::Bool,
    ),
    field!(
        extended_context,
        MO,
        "Requests",
        "Extended context",
        "Request the extended context window where the provider offers one (Anthropic API key only).",
        Kind::Bool,
    ),
    field!(
        thinking_auto,
        MO,
        "Requests",
        "Auto thinking",
        "Reuse a fresh matching reasoning choice, clamped to the model's supported efforts. On a cache miss, ask only if decision advice is enabled and the decision role is assigned. Otherwise keep the model default.",
        Kind::Bool,
    ),
    field!(
        decision_advice,
        MO,
        "Requests",
        "Decision advice",
        "On by default when a decision model is assigned. Sends task data to that provider for live auto thinking and advice on retrieval, failures, escalation, workers, context and verification. This can add latency and cost. No advice requests are made without an explicit assignment.",
        Kind::Bool,
    ),
    field!(
        harness.temperature,
        MO,
        "Roles & Sampling",
        "Temperature",
        "Sampling temperature. An explicitly configured value wins on hosted models, including 0.2. Local models follow their own defaults unless Local sampling is set to Harness; to change one local model, use its model settings.",
        numeric!(Float, 0.0..=2.0, step = 0.1),
    ),
    field!(
        harness.max_tokens,
        MO,
        "Roles & Sampling",
        "Max output tokens",
        "Output limit per model call; 0 means no operator cap (local hosts choose their API default). Shared by reasoning and the answer; explicit model-profile limits still apply.",
        output_tokens(None),
    ),
    field!(
        harness.max_steps,
        MO,
        "Roles & Sampling",
        "Max steps per turn",
        "Model steps allowed before a turn stops; 0 means unlimited, including automatic repair. Explicit settings survive harness changes.",
        numeric!(Int, 0..=64, step = 1),
    ),
    field!(
        worker_timeout_secs,
        MO,
        "Local worker",
        "Worker timeout (s)",
        "Deadline for local workers and local model silence. 0 means unlimited; cancellation remains available.",
        numeric!(Int, 0..=86400, step = 60),
        true
    ),
    field!(
        improve.teach,
        MO,
        "Learning",
        "Teach this model",
        "Local models only (MLX, Ollama, LM Studio). Turns that prove good become training examples: passing behavioral checks, committing the changes, or Alt+Up. /undo and Alt+Down mark a bad turn. The latest version admitted by /improve train serves your sessions. Hosted models are never recorded.",
        Kind::Bool,
    ),
    field!(
        remote_model_idle_timeout_secs,
        MO,
        "Roles & Sampling",
        "Remote idle timeout (s)",
        "Remote model stream silence limit: waits for the first event and for silence between events. Defaults to 60 s, so a stalled connection fails and retries. 0 means unlimited. Keep-alives do not reset a positive limit, except Anthropic pings after the reply has started (Anthropic may stream only keep-alives while it thinks or writes a large call), for at most 10 minutes after the last real progress. A request that asks an OpenAI-style server to reason may wait up to 5 minutes (or this limit, if longer) for its first event, and once the server is silently reasoning, silence may last that long until the answer starts. Local model servers are not limited.",
        numeric!(Int, 0..=86400, step = 30),
        true
    ),
    field!(
        retry.max_attempts,
        MO,
        "Roles & Sampling",
        "Provider retry attempts",
        "Attempts per model request (including the first) for transient failures, throttles and incomplete streams.",
        numeric!(Int, 1..=50, step = 1),
        true
    ),
    field!(
        retry.max_delay_secs,
        MO,
        "Roles & Sampling",
        "Longest retry wait (s)",
        "Longest single server-requested or backoff wait honoured; a longer retry-after ends the request.",
        numeric!(Int, 1..=3600, step = 10),
        true
    ),
    field!(
        retry.wait_for_quota_reset,
        MO,
        "Roles & Sampling",
        "Wait for quota reset",
        "When a usage quota is exhausted, wait for its reset (within the longest retry wait) instead of failing fast.",
        Kind::Bool,
        true
    ),
    field!(
        retry.rotate_accounts,
        MO,
        "Roles & Sampling",
        "Rotate subscription accounts",
        "Retry once with another signed-in, policy-allowed ChatGPT account when the pinned one stays rejected after a refresh or exhausts its quota.",
        Kind::Bool,
        true
    ),
    field!(
        compute_locks,
        MO,
        "Local worker",
        "Compute locks",
        "Coordinate background training and maintenance with sessions. Sessions with local models share compute and never wait on each other; background work waits for them and yields to coding. Turn off to run background work concurrently; it may exhaust RAM/GPU memory. Pause and stop controls still apply. The external Omni service never requires this lock.",
        Kind::Bool,
    ),
    field!(
        efficiency.history_token_cap,
        MO,
        "Roles & Sampling",
        "History token ceiling",
        "Window that compaction and pruning plan against when the model's context window is larger; 0 uses the full window. Every step resends the history, so a 1M-token model would otherwise carry requests of several hundred thousand tokens. The default compacts near 223k. Applies when the efficiency policy is on.",
        numeric!(Int, 0..=2000000, step = 8192),
        true
    ),
    field!(
        efficiency.task_packet,
        MO,
        "Roles & Sampling",
        "Task evidence packet",
        "Append a transient packet with the active todo, recorded findings and constraints to every request while a task is in progress. Off sends only a one-line task focus.",
        Kind::Bool,
        true
    ),
    field!(
        efficiency.batch_result_percent,
        MO,
        "Roles & Sampling",
        "Reply result budget (%)",
        "Share of the remaining context window that the tool results of one reply may fill together. The largest successful results are clipped first and keep their full text as an artifact; errors and edits are never clipped. 0 turns the budget off.",
        numeric!(Int, 0..=80, step = 5),
        true
    ),
    field!(
        codebase.enabled,
        MO,
        "Project understanding",
        "Saved codebase context",
        "Cache source outlines and reusable architectural findings per project across sessions. Refresh changed sources and retrieve only relevant bounded context each turn. Stored outside the project; disabled in sealed evaluations.",
        Kind::Bool,
        true
    ),
    field!(
        codebase.synthesize_architecture,
        MO,
        "Project understanding",
        "Architecture synthesis",
        "After successful turns, use the architecture model to maintain concise architecture observations from source evidence; citations are retained when provided. One bounded call per source state, run before the turn returns. /understanding build runs it manually.",
        Kind::Bool,
        true
    ),
    field!(
        codebase.ambient_context,
        MO,
        "Project understanding",
        "Ambient codebase context",
        "Attach a bounded brief of fresh saved architecture notes, findings and source outlines relevant to each user message (no extra model request; stale findings are only named). Off by default; retrieval is then left to the loadable codebase_memory tool.",
        Kind::Bool,
        true
    ),
    field!(
        codebase.history,
        MO,
        "Project understanding",
        "Code change history",
        "Record the diff each turn makes to each project file, with the git branch and prompt, so code_history and /code-history can search why and when code changed across sessions. No model calls. Changes made outside Dial are not recorded.",
        Kind::Bool,
        true
    ),
    field!(
        codebase.architecture_model,
        MO,
        "Project understanding",
        "Architecture model",
        "Local MLX model for saved architecture summaries. Default: Qwen2.5-3B Instruct 4-bit, a compact summarizer. Requires the MLX runtime and model weights. Blank follows the main model; an explicit Small role in Models & roles takes precedence.",
        Kind::Choice(ARCHITECTURE_MODELS),
        true
    ),
    field!(
        retry.fallback_on,
        MO,
        "Roles & Sampling",
        "Fallback trigger",
        "Which failures move a request to its fallback chain: any recoverable failure, only usage limits (throttling and quota), or everything except usage limits.",
        Kind::Enum(FALLBACK_ON),
        true
    ),
    field!(
        retry.fallback_revert,
        MO,
        "Roles & Sampling",
        "Fallback revert",
        "When the main session returns to its primary model after a fallback. Cooldown expiry returns at the first request after the fallback's cooldown; never stays on the fallback until you switch models. A request in flight is never switched.",
        Kind::Enum(FALLBACK_REVERT),
        true
    ),
    field!(
        cache.warm,
        MO,
        "Cache warming",
        "Prompt cache warming",
        "Replays the settled prefix shortly before the provider's cache lifetime ends, when the saved cache read is worth more than the replay. Off never replays. Streaming replays only while a run is active. Idle also replays after the run ends, for up to an hour. Applies to native Anthropic endpoints only.",
        Kind::Enum(CACHE_WARM)
    ),
    field!(
        retry.max_elapsed_secs,
        MO,
        "Roles & Sampling",
        "Retry elapsed budget (s)",
        "Stop starting or waiting for retries after this elapsed request time; 0 is unlimited. A successful first attempt keeps its model timeout.",
        numeric!(Int, 0..=3600, step = 10),
        true
    ),
];

pub(super) static EFFICIENCY: &[SettingDef] = &[
    field!(
        efficiency.compact_requests,
        MO,
        "Roles & Sampling",
        "Compact requests",
        "With efficiency enabled, shorten tool help and show 4 KiB previews of successful archived shell output on hosted routes (16 KiB for diffs and file contents). Does not limit reasoning or answer length.",
        Kind::Bool,
        true
    ),
    field!(
        efficiency.minimal_unattended,
        MO,
        "Roles & Sampling",
        "Minimal unattended profile",
        "Use short guidance and defer Eval to discovery for unattended compact requests with the standard tool offer. Keeps verification, permissions and budgets unchanged.",
        Kind::Bool,
        true
    ),
    field!(
        efficiency.preserve_task_inputs,
        MO,
        "Roles & Sampling",
        "Preserve task inputs",
        "Capture bounded root-level inputs before an unattended task starts. Independent bytes are retained outside the workspace; hidden, credential-like, oversized and linked sources are skipped. The model is told only when an original disappears or shrinks.",
        Kind::Bool,
        true
    ),
    field!(
        efficiency.evidence_stall_rounds,
        MO,
        "Roles & Sampling",
        "Evidence stall limit",
        "Unattended work rounds without new independent observations or changed check verdicts before stopping blocked. A hypothesis checkpoint occurs halfway. 0 disables the guard for an ablation.",
        numeric!(Int, 0..=256, step = 4),
        true
    ),
    field!(
        efficiency.small_case_guard,
        MO,
        "Roles & Sampling",
        "Small-case checkpoint",
        "Before the first large unchecked write, queue one controller notice requesting a tiny independent known-answer case before further generation. Does not discard the admitted write.",
        Kind::Bool,
        true
    ),
];

pub(super) static HABITS: &[SettingDef] = &[
    field!(
        habits.regression_tests,
        MO,
        "Working habits",
        "Regression tests",
        "Add a regression test with each bug fix. When off, Dial still adds tests if you ask or the project already keeps them.",
        Kind::Bool,
        true
    ),
    field!(
        habits.update_docs,
        MO,
        "Working habits",
        "Update docs",
        "Update documentation affected by a change.",
        Kind::Bool,
        true
    ),
    field!(
        habits.comment_style,
        MO,
        "Working habits",
        "Comment style",
        "Use clear names, comment only what is not obvious and fix comments a change makes stale. Also applies to workers that edit files.",
        Kind::Bool,
        true
    ),
    field!(
        habits.exhaustive_checks,
        MO,
        "Working habits",
        "Exhaustive checks",
        "When asked for every case, list the candidates systematically and check for omissions and extras.",
        Kind::Bool,
        true
    ),
    field!(
        habits.data_checks,
        MO,
        "Working habits",
        "Data checks",
        "Compare computed values with their source and test near misses when plausible rules disagree.",
        Kind::Bool,
        true
    ),
    field!(
        habits.progress_updates,
        MO,
        "Working habits",
        "Progress updates",
        "Report key findings, decisions, blockers and delays while working. When off, Dial updates only if you ask or it is blocked. Does not apply to unattended runs.",
        Kind::Bool,
        true
    ),
    field!(
        habits.cite_evidence,
        MO,
        "Working habits",
        "Cite evidence",
        "Include file and line references in answers. When off, Dial still reports what it checked and anything that failed or is unverified.",
        Kind::Bool,
        true
    ),
];

pub(super) static GROUPS: &[&[SettingDef]] = &[MODEL, EFFICIENCY, HABITS];
