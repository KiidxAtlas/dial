# Model routing

For recognized Claude model IDs, Dial sends sampling controls such as `temperature` and
`top_p` only when the first-party catalog entry confirms support and the request mode
permits them. Newly discovered versions without that evidence use the provider's defaults,
even when a profile pins sampling values. This does not change non-Claude model defaults.

`[model_roles]` assigns provider/model selections to the shared role registry. `task` handles implementation workers; `coach` handles planning and stronger advice; `decision` handles typed judgments via a chat model, TypeSafe or local Omni. The former `planner` and `plan` assignments migrate to `coach`, and `judge` migrates to `decision`; explicit current assignments win. Grounding and image-embedding models remain available as feature settings under `[vision.grounding]` and `[vision.image_embedding]`, with old role selections migrated intact. Legacy Laya decision routes migrate to Omni, without inheriting endpoints or credentials. Other legacy aliases (`smol`, `tiny`, `commit`, `compaction`, `architecture` → `small`; `subagent` → `task`; `slow`, `stronger`, `advisor`, `feedback`, `feedback-helper`, `experience` → `coach`) retain their migrations. Legacy `default` fills unassigned helper roles, and retired `vision` is dropped.

In the TUI, `/roles` opens role assignments. Select a role with Enter, then search or
browse providers and favorites to choose its model. Switching provider groups keeps
the chosen role; Enter assigns to that role, and Escape returns to its row without
changing it. Background catalog refreshes preserve the selected role. Selecting the
Roles group explicitly leaves the current assignment flow.

Use Ctrl+B in the picker to choose Global or Project scope. An explicit model assignment
in either scope takes effect in the current project. A Global assignment saves the new
default and clears only this project's override for the selected role (including an
explicit “follow main” marker); other roles, settings, and other projects' overrides
remain unchanged. A Project assignment changes only this project. Choosing the main
model globally also clears this project's model, provider, endpoint, profile selection,
and context-window override so the old route cannot mask the new choice.

`[retry]` bounds provider retries. `max_attempts` defaults to 10, `max_delay_secs` to 300, and quota resets are not waited out unless `wait_for_quota_reset = true`. `[retry.fallback_chains]` is keyed by a role name (`default` for the main session, or a worker role such as `task`, `small`, `tester`, `coach`), by an exact `provider/model` identity, or by a `provider/*` wildcard. When several keys match, precedence is: role key, then exact `provider/model`, then `provider/*`; only the first match is used. Each value is an ordered list of bare model names (same provider), qualified `provider/model` selectors, or `@role` references.

With quota waits enabled, Dial waits for the later of the quota reset and `Retry-After`. If that exceeds the retry budget, Dial stops rather than retrying early. Temporary throttles without a delay hint use exponential backoff with jitter. Request timing counts these waits in `retry_backoff_ms`, not `generation_ms`.

`retry.fallback_on` chooses which failures move a request to its chain: `"any"` (default) is throttling, quota, transient and authentication failures; `"usage-limit"` is throttling and quota exhaustion only; `"except-usage-limit"` is transient and authentication failures only. Payload, context-overflow and fatal errors never fall back.

The main session returns to its primary model once the fallback's cooldown (the server's retry-after, else 5 minutes) elapses, when `retry.fallback_revert` is `cooldown-expiry` (the default). With `never`, it stays on the fallback until you switch models with `/model`. A request already in flight is never switched; the return happens at the next request boundary, and both the fallback's first reply and the return to the primary are announced. Delegated workers consult the chain for their role after their configured routes. A worker moves to a fallback model only when its provider failed before it did any work, and is never restarted partway through a job; it does not return to the primary because each worker is a single job. A worker pinned to a named model profile is not substituted.

### Guided backup models

`/model backups` opens an offline draft editor for this same retry policy. Choose cached chat
models, saved favorites/profiles or role references; type on the model-choice row to filter,
use Left/Right to browse, and Enter to append. On the ordered-backups row, Ctrl+Left/Right
selects an entry, Shift+Left/Right (or Alt+Left/Right) reorders it, and Ctrl+Delete removes it. Direct comma-separated
selectors remain available for endpoints/models that are not cached. On the key row, Enter
loads the existing chain for `default`, a helper role, `provider/model`, or `provider/*`.

The preview uses runtime precedence and selector resolution, including suppression of unsafe
substitution by exact-model privacy policies. Choose Global or Project before review; Project
overrides continue to win over a Global save. Only the edited chain key is changed in the chosen
layer. Trigger and return policy are shared by all chains. The cooldown is still the server's
retry-after or five minutes, not a new configurable timer.

Nothing is saved until **Review changes** and the explicit `y` confirmation. Review warns that
conversation/source/tool data may reach a different provider with different pricing and retention.
No provider requests, credential tests, downloads or model discovery run here. Escape returns
from review to the draft, then closes without saving. Concurrent settings changes reject a stale
review; close and reopen to refresh it. Saves follow existing request-boundary adoption, never
switching a request already in flight.

Cross-provider fallback and context-promotion selectors resolve the configured provider's endpoint,
authentication variable, protocol, headers and URL templates before using bundled defaults. A
private gateway configured for a provider is not replaced with that provider's public API URL.

Example:

```toml
[retry.fallback_chains]
default = ["openai/gpt-4o-mini", "@small"]
task = ["openrouter/anthropic/claude-sonnet-4-5"]
"openai/*" = ["gpt-4o-mini"]    # any openai model without a more specific chain
"anthropic/claude-sonnet-4-5" = ["openrouter/anthropic/claude-sonnet-4-5"]

[model_roles]
small = { provider = "openai", model = "gpt-4o-mini" }
task = { provider = "anthropic", model = "claude-sonnet-4-5", thinking = "medium" }
```

Each assigned role may set its own `thinking` level: `off`, `minimal`, `low`, `medium`, `high`, `xhigh` or `max` (`on` is not accepted; `auto` applies only to the main model). The level is applied to every request made by that role, including subagents that use it, through the role model's catalog reasoning metadata or its `[model_profiles]` entry. Without `thinking`, the role uses the model's default effort. Set it from the TUI with `/effort <role> <level>`, and clear it with `/effort <role> default`; the role must be assigned in `/roles` first. A level the role model does not support is rejected when you set it. If a hand-edited level cannot be applied, the role keeps the model default. A `@role:level` suffix on a subagent route still overrides the role level for that one worker.

Thinking overrides also apply when an auxiliary request reuses the loaded main backend (including
same-model native MLX roles and `assistance.local.side_models = "reuse_main"`). In that case the
level is resolved against the loaded main model's reasoning controls, without swapping weights.
Local phase hints do not overwrite explicit role thinking, and pending main-request controls are
restored after the auxiliary call.

### Context promotion

`[compaction.promotion]` is off by default. When enabled, a conversation that is about to be compacted (over the compaction trigger) or that the provider rejects for context overflow first switches to a configured larger-window model, and compacts only if no target qualifies.

```toml
[compaction.promotion]
enabled = true

[compaction.promotion.targets]
default = ["@long"]                      # main session; ordered list, first qualifying target wins
"openai/gpt-4o-mini" = ["openai/gpt-4o"] # exact provider/model
"anthropic/*" = ["claude-long"]          # any anthropic model without a more specific key
```

Keys resolve like fallback chains (`default`, then exact `provider/model`, then `provider/*`; only the first match is used) and targets use the same selector forms (bare model on the same provider, `provider/model`, `@role`); the resolver is shared with `retry.fallback_chains`. A target is used only when it differs from the live model, its context window is strictly larger than the current one, it can be constructed (credentials resolve), and the current request plus the output reserve fits its prompt budget. A threshold promotion must also raise the history budget. Hermetic sessions never promote. Lists must be non-empty, at most 32 entries each, at most 128 keys.

A promotion is not a fallback: it has no cooldown and nothing returns to the earlier model. It lasts until you switch models (`/model`), which resets the route. It replaces an active fallback; a later fallback fails over from the promoted model and returns to it. After an overflow, the rejected request is retried on the promoted model. Promotion is announced as a model event, and the promoted route is session-only: a rebuilt or resumed session starts on the configured model again.

Model capabilities and supported reasoning levels come from the bundled catalog when known, with explicit operator profiles remaining authoritative. Auto follows the selected model's known context window; if it is unknown, Dial plans for 131,072 tokens. Output budgets remain separately bounded rather than reserving the entire context window.

## Model roles in the picker

In Dial Desktop, picking a model or reasoning level in the composer while a turn is running
shows your choice at once and queues it for the next turn. Reopen the picker to replace that
choice, including by choosing the current model again. The running turn keeps its original
model and level.

The model picker (`/roles`) assigns the shared chat/helper roles; `/improve models` also exposes learning controls. Each row shows its assigned model or fallback identity, not proof that a consumer is enabled or has run. Unassigned roles use main except `decision` (small, then main), `memory` (required for model-backed memory), and `embedding` (lexical recall when unset). Vision tool models are feature settings, not role rows. Clearing a role removes its explicit assignment.
Missing memory model assignments do not prevent Dial from opening: the selected memory backend stays inactive with a setup error. Assign its required roles in /roles; the terminal reopens memory when the saved roles take effect, without a restart (a running `dial rpc` keeps its launch configuration until it is restarted). No backend or chat-model fallback is silently selected.

In the picker, `Tab` switches between the sidebar and list; `Enter` or `Right` enters the selected list. In **Roles**, highlight a role and press `Enter` to choose its model, or `x` / `Delete` to clear its assignment (main cannot be cleared). Role selection starts with a fresh search and kind filter; `Esc` returns to the same role. `Ctrl+A` on a model opens the role-assignment chooser.

| Role | Used for | Falls back to |
|---|---|---|
| `main` | Conversation and coding agent | Always assigned (the session model) |
| `task` | Implementation tasks and workers | For task-tool delegation: `coach`, then `small`, then `main` |
| `companion` | Desktop Companion conversation, status and routing | `main` |
| `small` | Compaction, commit messages (all tiers), architecture synthesis, solve patch-search workers; preferred when assigned for scout and custom read-only subagents | `main` for maintenance; task-tool subagents follow `task` when `small` is unassigned |
| `decision` | Judged rules, busy routing and cached effort; Omni adds retrieval and Companion hints. Explicit assignment enables live effort advice, strategy and failure triage by default | `small`, then `main` for routing and explicitly enabled rules only; no inherited advice calls |
| `coach` | Planning, escalation, advisor/completion review, feedback proposals, experience teacher, and edit repair | Plan mode: `main`; planner subagents: `task`, `small`, `main`; other consumers retain their activation gates |
| `tester` | Reviewer subagent (including `/security` scan batches and finding validation), test-runner subagent and review-workflow model calls | Task-tool reviewer/test-runner: `coach`, `task`, `small`, then `main`; other review workflows: `main` |
| `memory` | Memory extraction and consolidation (`local`) and sharpshooter model calls, including sharpshooter decision memory (`memory.sharpshooter.model_role`). Required when a model-calling memory backend is enabled | No chat fallback for model-calling memory; backend stays inactive until assigned |
| `embedding` | Semantic memory recall through an embedding-capable endpoint | Lexical recall |
| `image` | Image generation through `image_gen`, including image models served by MLX-Serve and downloaded checkpoints Dial runs on stable-diffusion.cpp | Try `main`, then shared configured image profiles and keyed provider defaults. ChatGPT may offer an unverified hosted-image attempt when metadata is absent. Explicit `[image]` overrides still win. |
| `listen` (Hearing) | Hears tool audio, such as `sys://screen/sound/<anchor>` clips, when the main model's route cannot take audio input, and returns its account to the main model as text. Needs a model with declared audio input on a Chat Completions or Gemini route (for example `gemini-3.8-flash`); declare others with `audio = true` under `[model_profiles.NAME.capabilities]` | None. A main model with audio input hears the clips itself; otherwise the result says how to assign one |
| `turn_drafter` | Experimental turn optimizer: rewrites each user message into a structured prompt before the main model sees it. Listed in /roles only while `experimental.turn_optimizer` is on (see [agent-loop](agent-loop.md#turn-optimizer-experimental)) | `main` (a separate request with the drafter's own system prompt) |

### Companion and Task models

In Desktop, open **Settings → Companion** and choose the **Companion model** and **Task model**.
Both roles use the chat model picker. Choosing a model saves its provider, endpoint and account
when applicable, without requiring a test request first. If a previously saved name matches
multiple routes, click **Choose exact route** to reopen the picker with that model in the search box.
Task model uses the shared **Task** role. You can also assign **Companion** and
**Task** in `/roles`, or set `model_roles.companion` and `model_roles.task` using the
provider/model format above. Select **Main model (fallback)** to clear the assignment and follow the main model for that Companion engine.
Assignments apply when that engine starts.

The conversation engine has no tools. It picks one action: `answer` for simple conversation, `status` for live work, `ask` when scope or authorization is unclear, or `delegate` for clear work that needs tools, multiple steps, or code changes. A handoff starts a separate session on the task model, using that session’s normal approvals. Conversation and voice controls never wait for or cancel that worker.

### Task-tool routing and deliberate overrides

Delegated jobs choose the first **explicitly assigned** role in the following purpose-specific chains:

| Task type | Default model-role chain |
|---|---|
| Implementation worker | `task` → `coach` → `small` → `main` |
| Scout / custom read-only | `small` → `task` → `main` |
| Reviewer / test-runner | `tester` → `coach` → `task` → `small` → `main` |
| Planner | `coach` → `task` → `small` → `main` |

Main is the last resort when no helper in that chain is assigned. Dial does not select an unconfigured catalogue model or provider. These are missing-assignment defaults, not provider-error retry chains: they do not silently restart a job on another model after work has begun. They apply only to task-tool delegation; unassigned maintenance roles retain their existing behavior.

Explicit operator agent definitions and an explicit per-call `model_profile` are deliberate overrides of this routing. They are not silently replaced by the preferred helper role or by `task`.

## Unified decision role

The `decision` role picks one answer from a fixed list, usually as `{"choice": "..."}`. It uses `[model_roles.decision]` when assigned, otherwise small and then main. Cached reasoning-effort answers have a 30-day TTL in SQLite under Dial's user directory (`cache/judgment.db`; override with `DIAL_JUDGE_CACHE_DB`); judged-rule answers have a seven-day TTL. The cache retains 5000 recent rows and keys model identity, question, choices, and context. Busy-message routing has its own bounded request path.

### Local d1-Omni-2B

Use a recent [llama.cpp release](https://github.com/ggml-org/llama.cpp/releases) with System One (b11960+), including both **llama** and **llama-server** in the same directory. On macOS install with Homebrew (`brew install llama.cpp`); on Linux extract the matching CPU or GPU release and add its bin directory to PATH; on Windows extract the matching ZIP with DLLs and add the folder containing llama-server.exe to PATH. Alternatively run `/setup llama-cpp use <path>` with the full server executable path, or set DIAL_LLAMA_SERVER in Dial's environment, which takes precedence. After changing PATH in your shell profile, choose **Reload** under **Settings → Updates → Health & setup → Shell environment** in Desktop; on Windows, reopen Desktop.

You can save **Settings → Roles & presets → Decision → LiquidAI D1 Omni 2B (local)** before starting the server. Selecting the model does not install it or verify that it is online.

1. Run `dial omni install` to download the [official Q8 GGUF and media projector](https://huggingface.co/LiquidAI/d1-Omni-2B-GGUF) into llama.cpp's cache (~2.17 GB on disk, not a RAM estimate; see the model license). Dial does not bundle weights.
2. Assign **Decision → d1-Omni-2B** in the picker or use the configuration below. Leave `base_url` unset for automatic startup. On the first eligible user turn Dial starts the installed model offline, reuses a running Omni on port 8080 and retries on later turns if it stops. Listing models never starts a server. There are no automatic downloads.
3. Look for **Omni · Online** and the decision in the transcript. If offline, check llama.cpp and the model installation. For foreground diagnostics or an explicit `base_url`, run `dial omni start` and use `dial omni check` from another terminal. Explicit endpoints are user-managed. The server sleeps after 120 idle seconds; Dial releases its own child when the last session using it closes.

For offline provisioning, Dial also accepts the official pair `d1-Omni-2B-Q8_0.gguf` and `mmproj-d1-Omni-2B-Q8_0.gguf` together in `models/d1-omni-2b/` under the Dial user directory. These take precedence over llama.cpp's cache.

```toml
[model_roles.decision]
provider = "omni"
model = "d1-omni-2b"
# base_url = "http://127.0.0.1:8080" # set only for an externally managed service
```

Only use a local service you trust. Dial sends decision inputs to /v1/systemone without chat credentials. It can advise on initial repository scope or, for confirmed Companion turns, which evidence to check using text/transcript and up to one attached image and one WAV. The floating voice widget sends a transcript, not microphone audio. These fixed hints do not capture media, grant permission, launch workers or suppress checks. Busy routing requires at least 0.90 confidence to split. If the service is unavailable, advice is omitted and busy messages steer; explicit Omni judgments do not fall back to chat. Cache identity includes the configured endpoint and model.

Separately, [Companion Live](voice.md#dial-live-in-companion) can send a pair of before/after JPEGs to an already-running Omni service when a picker target becomes stale. This requires opt-in for each share. The comparison does not start a service or fall back to chat. Only recognized hints with confidence of at least 0.80 are shown.

The old Python service is retired. Legacy [laya] settings do not launch a service; select Decision explicitly if you previously enabled only retrieval advice. Clear Decision to return to the unassigned policy.

`thinking = "auto"` (`--thinking auto` or terminal `/effort auto`) looks for a fresh cached reasoning judgment matching the prompt and decision model. Dial clamps the choice to supported efforts. On a miss, Dial keeps the model default unless an assigned decision model can provide live advice.

### Optional live decision advice

`decision_advice` defaults to `true` and requires an explicit `model_roles.decision` assignment. This includes existing assignments: task data can go to that provider and incur latency and charges. No advice calls inherit small or main. Set `decision_advice = false` before any TOML tables to disable these calls without disabling cache reads, Omni retrieval hints, judged rules or separately enabled busy routing. `message_routing.route = "classify"` uses TypeSafe's typed endpoint when assigned; routing decisions are not cached.

- On ordinary direct user turns, one classification recommends where to look, whether the work is separable, what evidence to preserve and how to check it. This replaces the ordinary Omni retrieval hint when enabled. Companion's media path stays separate. A label selects fixed text, never an instruction from the provider. It cannot launch workers, remove context, grant access or waive checks.
- With auto thinking enabled and a compatible model, a cache miss can now produce and cache a choice once per turn.
- At the first eligible automatic coach escalation (otherwise after two consecutive failed rounds), Dial can classify the failure once per turn from flags and counts, not tool output. A matching local recovery suggestion can defer the coach by one failed round without consuming the consultation allowance. Unavailable or unsupported choices retain normal escalation.
- Before choosing a triage, the decision model may read up to two read-only facts that Dial computed in advance: `check_state` (files changed, whether a check passed on the current state, failing checks and effects outside checkpoints, as counts and flags) and, once outcomes were recorded, `precedent` (per choice, how often the next round succeeded over the last 90 days). Each read is one more request; Omni and TypeSafe cannot request facts and receive them with the context instead. Outcomes are stored in `cache/judgment.db` (at most 2,000 rows) only for an explicitly assigned decision role, and a cached triage answer is reused only while every fact it read is unchanged. `decision_outcome` trajectory events record each stored outcome.

Each advice request uses a cooperative 1–2 second budget (managed Omni startup is separate). Empty inputs, inputs of 4,000 or more characters, hermetic runs and interrupted requests skip live advice. Strategy and triage answers reuse the seven-day judgment cache. When trajectory recording is active, `decision_advice` events include elapsed time, choice, cache status and cost when reported.

With local Omni running on port 8080, run `cargo test --locked -p dial-agent --lib decision_strategy_benchmark -- --ignored --nocapture` to compare initial and repeat latency and label accuracy against constant and keyword baselines. It reports the original 18 synthetic requests separately from eight held out while refining the strategy prompt: four that require tracing past changes and four that use similar terminology without needing history. This measures classifier behavior, not downstream task success or token savings. See the [local inference baseline](measurements/local-inference.md) for results and the companion memory retrieval benchmark.

The desktop model picker's local **Auto** is a separate adaptive-effort mode; desktop `/effort auto` selects **Default**.

`portable_rules.judge` still controls judged-rule calls: auto requires an explicitly assigned decision role, on permits its small/main fallbacks, and off disables them.

Plan mode and planner agents remain available without a planner model role. Plan mode uses an explicitly assigned coach or main; `--plan <model>` supplies a launch-only override without changing the coach assignment. Planner subagents use the chain above. Grounding and image search remain opt-in via their [vision feature settings](model-vision.md).
