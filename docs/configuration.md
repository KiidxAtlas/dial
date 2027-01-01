# Configuration

Setting declarations and paired override relationships live in `dial-llm::config::schema`.
The registry assembles named domain groups; its public order, defaults and metadata remain
stable. UI staging and application publication consume that schema. Clearing a single embedding
URL/model override clears its partner; a bulk reset must explicitly review every stored partner
and never silently adds unreviewed removals.

Desktop saves the provider with a default chat model chosen from the list. With no model set,
Desktop prefers eligible on-device models, then active subscription listings. Within each
group it prefers checked ready routes, then other ready routes, then unchecked listings;
favorites break ties. Failed checks exclude a route. A favorite alone does not authorize a
metered API. Explicit provider and endpoint choices constrain selection. Older bare model names are
resolved in memory only when the route is unambiguous. If no route is available, choose a model
before sending. For architecture summaries, **Follow main model** is an explicit blank value;
reset the setting to restore the factory summarizer.

After the same deliberate model choice in two chats, Desktop may suggest opening Settings
to set a project default. This does not save a model or retain conversation text.

During automatic migration Dial validates the merged settings, locks the saved layers and
rechecks both inputs. If either changed it leaves the newer files alone until a later load.
It does not create an extra copy of credentials or automatically restore previous permissions.

In Desktop **Settings → Home**, **Recent settings changes** shows confirmed settings-row
writes in this chat and engine from the window’s last 30 entries. This in-memory list omits
redacted settings. Undo is limited to supported toggle or number changes with a known saved
layer. It asks first, refreshes and checks the current value. Undoing a new project override
of a global value restores inheritance. Linked writes, free text and resets cannot be undone
here. **Ask about this chat** explains the session’s status, model and reported context use
without sending a request. **Requires restart** lists all restart-tagged settings, not just
pending changes.

**Settings → Appearance → Performance profile** is an optional device preference (**Economy**,
**Balanced** (default), or **Performance**). **Economy** holds moving chat backgrounds still,
skips streaming text fades and suppresses new automatic GIF, demo and walkthrough starts without
interrupting running tasks or changing model resource limits. **Settings → Storage & processes →
Import & export → Restore point** lets you mark the current non-secret, non-permission settings
as a local restore point and preview/confirm differences before restoring.

For native Anthropic models with declared effort support, `--effort low|medium|high|xhigh|max`
pins output effort independently of `--thinking`. For example, `--thinking off --effort low`
makes both controls explicit for a comparison without changing defaults for other runs/providers.
Unsupported combinations fail validation. The runtime journal records secret-free
`inference_controls` events from the native Messages body builder: model, thinking, output effort,
token cap and applicable sampling controls, without prompts or tool data. Compare these effective
controls when benchmarking, rather than CLI flag spellings alone.

Configuration layering, unlimited execution defaults and an annotated example configuration. Feature-specific settings are documented alongside each feature; see the [README index](../README.md#documentation).

## Configuration layers

Layered TOML, user then project-specific: `~/.dial/config.toml`, `~/.dial/projects/<name>-<hash>/config.toml`, then flags. Never read from the project directory.

Loading uses the same bounded private-file reader as settings updates. Missing layers are allowed;
unreadable, invalid UTF-8, oversized, linked or non-regular layers produce a path-specific error rather
than silently falling back to different settings. Files must be owned by the current user without
hard links; symlinked files and user-owned symlink ancestors are refused. Valid files are owner-private.

`dial config list` and `dial config get` use the runtime resolver, including defaults, migrations and
command-line overrides. Hooks append and deduplicate across layers rather than replacing earlier hooks.
Both text and JSON redact credential values recursively (also when requesting an entire table or array);
ordinary token budgets such as `harness.max_tokens` remain visible. Environment-variable names are not
credential values. The settings panel reports read failures instead of displaying empty fallback layers.

`dial config set` accepts `on`/`off` and `yes`/`no` for true/false settings, and negative numbers
as values (`dial config set key -1`). A refused value names what the setting accepts, such as
`expected an integer from 0 to 10000`. An unknown key is reported in one line with the closest
known setting (`did you mean "ui.motion"?`). `dial config get <table>` prints one `key = value`
line per setting, and `dial config reset` says when the key was not set in that file.
`dial config set` and `/config set` also refuse a theme name that does not load (`ui.theme`,
`ui.theme_dark`, `ui.theme_light`; only `ui.theme` takes `auto`) and unknown status-line segments
in `ui.status_left`/`ui.status_right`. Values already saved are not re-checked at startup: an
unknown theme still falls back to the dark theme with a warning, and an unknown segment is skipped.

Every supplied `hooks` layer must be an array; malformed higher-precedence values are rejected,
not silently discarded during append/deduplication. Global settings saves and previews validate
the global-only configuration as well as the effective project configuration, so a project override
cannot mask an invalid global value that would break another project.

Changing the provider discards the previous provider's endpoint metadata before resolving the new
route: its URL, protocol, credentials, headers and account pin are not inherited. Re-selecting the
same provider preserves its configured custom endpoint. `--provider` with `--endpoint` uses the
explicit URL for the requested provider; launch overrides remain in effect across settings reloads.

A running session reloads settings that change on disk, except its model choices. The main model
(`model`, `provider`, `endpoint`, `model_profile`, `context_window`) and `[model_roles]` stay as
they were when the session started, so picking a model in one terminal never switches another
terminal's session. A model picked in a session applies there immediately and is saved as the
default for sessions started later.

Learning stores and adapters are additionally isolated under
`~/.dial/projects/<name>-<hash>/models/<identity>/`, so switching providers/models does not reuse an
incompatible adapter. Sessions, skills, memory and prompt history remain project-scoped.

Service options are settings too. `fast_mode`, `slow_mode` and `extended_context` are the flags behind `/fast`, `/slow` and `/extended-context`; `/settings` → Model → Requests shows and toggles the same rows, and `service_tier` sets an explicit tier that takes precedence over them. Session-only modes (`/mode read-only-tools`, `/mode skillful`, `/advisor`, `/external-thinking`) are not stored in config. `/controls` and the composer control strip expose their existing session owners rather than saving a second configuration.

In Desktop and the terminal, `/fast`, `/slow`, `/extended-context` and `/drafter` toggle the current preference. Add `status` to inspect without changing it, or `on` or `off` to set it explicitly. Desktop takes queued changes into account. `/fast ultra` requests the ultrafast tier.

## Interactive management and coverage

`/settings` exposes persistent configuration, including learning preferences; `/improve settings`
is a focused learning/evaluation view of the same controls. The shared registry in
`crates/dial-llm/src/config/schema.rs` is the definitive inventory for editable controls. Coverage
tests compare it to serialized defaults and
Serde's field inventory, including optional fields and empty collections. Runtime-only fields and
the retired `ui.hyperlinks` compatibility input are excluded.

Simple settings use switches, choices and typed fields. Complex maps and arrays use focused
entry/field editors with Advanced TOML available. Editors manage only the selected global/project
layer, so saving does not copy inherited values or credentials. Sensitive rows and inputs are
masked until explicitly revealed. See [Settings in the terminal interface](terminal-settings.md#settings)
for Changed-only filtering, reviewed bulk removal, source explanations and setup navigation.
During a turn, shell display changes apply immediately on panel close; agent-bound settings are saved
and adopted at the next safe turn boundary.

Settings saves and prompt-history access wait at most 250 ms for each occupied storage lock.
Brief concurrent saves still serialize; longer contention reports a retryable error rather than
freezing command dispatch. Model-selection saves snapshot both affected layers and attempt to
restore both after publication failure. If compensation or directory synchronization is uncertain,
the diagnostic says so; inspect/reload settings rather than assuming nothing changed. This is not
a crash-atomic transaction across two files. A failed history save is reported without preventing
the command from running. History drops oldest entries to fit the 8 MiB serialized JSON limit,
including escaping and array overhead, as well as its entry-count limit.

Agent-bound settings such as `/drafter` rebuild the agent. Configured MCP servers stay connected
across that rebuild when the change leaves their configuration (the `mcp` table, project root and
user directory) alone, so external settings edits and saves from other sessions no longer restart
them or post a reconnect notice. A change to the MCP configuration reconnects the servers; the
composer stays active during that connection pass, both at startup and after settings changes.
Once Enter or another action is queued, subsequent input is held in order until tools are ready;
it does not bypass initialization. Slow or unavailable servers still have their configured connection
deadline and report connection failures normally.

## Settings layout

In Desktop, check the scope beside a setting before resetting it. Device preferences such as appearance and sidebar visibility stay local even when the project scope is selected. Reset restores that preference without resetting its neighbors. Experimental settings describe where a feature works and what changes when you enable it.

For the official Anthropic provider, **Auto** in the model picker checks the active engine’s sign-in state. This predicts the billing route, not the credential used by an earlier request. If the status is unknown, check Providers before sending.

On macOS and Linux, reloading the shell environment in Health & setup also drops obsolete shell imports for newly launched processes. It does not change a running process. On Windows, reopen Desktop.

The shared schema groups settings by purpose: **Common**, **Appearance**, **Keys**, **Model**,
**Connections**, **Safety**, **Tools**, **Memory**, **Learning**, **Experimental**, and **Advanced**,
followed by the panel's setup launchers. Categories run horizontally across the top, with the
active tab kept visible on narrow terminals. Left/Right switch categories; Up/Down move through
the settings below. The scope/search header stays stable, and Appearance previews open only on
explicit F4. Connections groups provider/tool-server configuration;
Safety keeps approval, isolation, allowed directories and permission rules together without implying
that automatic approval provides a sandbox. Learning preferences remain separate from Learn's jobs.
The registry retains historical locations as search metadata and uses its `LAYOUT` section order
within these purpose-based categories. Section counts show saved overrides, not active jobs.
Settings named `experimental.*` are experiments, including the few that are on by default: their
benefit has not been measured, and they may change or be removed. Both Settings screens say so. The
[ledger](benchmarks.md#experimental-settings-ledger) records the status of each one.

Desktop shows the same settings beside its own controls, so some tabs have another name there:

| Terminal tab | Desktop page |
| --- | --- |
| Common | Home |
| Appearance | Appearance, Notifications or Voice |
| Keys | Keyboard & input |
| Model | Advanced → Model tuning |
| Connections | Advanced → Hooks & SSH; provider sign-in and keys are under Models & providers |
| Safety | Safety & permissions; serial ports are under Boards & VMs |
| Tools | Advanced → Tools; web search has its own page and screen replay is under Privacy |
| Learning | Advanced → Learning |
| Experimental | Advanced → Experimental |
| Advanced | Advanced → Runtime |

Memory keeps its name.

Reordering changes only presentation: configuration keys, files and saved overrides are untouched.

## Default baseline

Defaults aim at a safe, low-surprise first run: nothing leaves the machine without approval,
nothing runs unbounded where a runaway is likely, and nothing important is silent. Defaults changed
in this revision, with the reason; saved explicit values are never rewritten.

The built-in `approval` default remains `auto`, so non-interactive runs (`-p`, RPC, ACP, benchmarks)
keep their contract. An interactive first run that never chose a mode instead saves
`approval = "write"` (Edit freely) to the global config and says so once; from then on it is an
ordinary user setting that `/approval` or Settings can change.
Choose `yolo` explicitly to also run eligible tool calls recovered from model text without asking. It does not turn off the sandbox, override permission denials or grant directory access.

Approvals and the sandbox are separate protections. `approval` decides when Dial asks before acting;
`sandbox.mode` limits what a command can reach once it runs, whether or not you were asked. Changing
one does not change the other: with the sandbox off, an approved command runs with your own access.

| Setting | Was | Now | Why |
| --- | --- | --- | --- |
| `ui.notify_errors` | `false` | `true` | The turn-end notification exists for the case where you looked away. A failed, blocked or incomplete turn is the one that needs you, and previously it was the only outcome that stayed silent. `ui.notify = false` still silences everything; an explicit `notify_errors = false` is kept. |

New settings (previously hard-coded) default to the old behavior:

| Setting | Default | Notes |
| --- | --- | --- |
| `web.timeout_secs` | `30` | Total seconds per `web_fetch` / `web_search` request, redirects included; validated to 1..600. Reading a URL through `read` keeps the built-in 30 s. |

`web.search_provider` and `web.jina_reader` already existed as fields; they now also have rows in
`/settings` → **Tools** → **Web** (previously only the whole-table editor reached them).

Reviewed and deliberately kept: the unlimited execution caps and `auto` context windows (see below;
changing them would alter cost and behavior for existing users), `ssh.host_key_checking = "accept-new"`,
and every telemetry, sharing and
background-learning switch (telemetry and sharing stay off; learning only uses local models and
requires AC power).

`DIAL_NO_THINKING_LOOP_GUARD=1` (stream loop detectors) remains an environment-only switch.

## Unlimited execution defaults

Most configurable execution limits and result/context size caps default to `0`, meaning **unlimited**:
worker idle timeout, `harness.max_steps`, `harness.max_tokens`, reasoning guard limits,
solve/escalation budgets, background daily compute, recalled context, history retention, and benchmark
case deadlines. A positive value restores a cap. Other deadlines and previews have finite defaults:
`shell.bash_timeout_secs` 300, hook `timeout_secs` 30, MCP `timeout_secs` 120 and `connect_timeout_secs`
30, extension `timeout_secs` 30, `[tools.<name>]` `timeout_secs` 1800, `[dap.<name>]` `timeout_secs` 600, `request_recovery.silence_secs` 30, `efficiency.ambient_context_bytes`
8192, `efficiency.lightweight_requests` 4, `efficiency.cache_pressure_percent` 75 and
`efficiency.history_token_cap` 262144 (see below). The exception is
`verification.repair_attempts`: `0` selects the default of 3 automatic repair rounds (when
`verification.automatic_checks` is on), because a check that can never pass would otherwise re-prompt
the model forever.
Existing explicit settings are preserved; changing defaults does not rewrite saved overrides.

`harness.max_tokens = 0` means no operator output cap, not a literal zero-token API request.
Dial uses provider-advertised output capacity or a context-derived estimate for planning. Ordinary
hosted main and worker requests omit an optional output cap rather than sending that estimate;
model profiles, required API fields and the provider's own output/context limits still apply.
Local main and worker requests send a finite allowance. Without a stated model limit or an
explicit setting, Dial starts at a quarter of context (1,024–32,768 tokens), reduced to fit
beside the prompt. For example, a 32K window starts at 8K when space permits. Truncation
recovery can request more within the model and context limits.
Context-window settings remain `auto`, rather than pretending a model has infinite context. Training parameters,
approvals, sandboxing, host restrictions, protocol frame protections and loop-safety rules are unchanged.
Unlimited calls can wait indefinitely or consume substantial memory and money; Esc/Ctrl-C still cancels
interactive work. Configure positive limits where that is not acceptable.

`efficiency.history_token_cap` is the window that compaction and history pruning plan against when
the model's window is larger (0 = the model's full window). Every step resends the history, so on a
1M-token model the `auto` compaction trigger would otherwise fire near 850k tokens; at the default
it fires near 223k, while models with windows of 262144 tokens or less are unaffected by the cap.
Change it under `/settings` → **Model** → **Roles & Sampling** → **History token ceiling** (under *Show advanced*) or in
`[efficiency]`; validation accepts 0 or 8192..2000000.

`efficiency.batch_result_percent` (default 30) is the share of the free history window that the
tool results of one reply may fill together, in the parent and in workers. The largest successful
results are clipped first, none below 4 KiB, and each clipped result links to its retained full
text; errors and edits are never clipped. `0` turns the budget off; validation accepts 0..80.
Change it under `/settings` → **Model** → **Roles & Sampling** → **Reply result budget (%)** (under
*Show advanced*) or in `[efficiency]`. See [async execution](async-execution.md#reply-result-budget-and-one-call-batches).

Automatic compaction now applies at the planning window minus its response reserve (normally 85%
of the window), rather than 80% of that usable space. For example, a 200k window triggers near 170k
instead of 136k. Windows up to 65536 tokens retain the conservative 80%-of-usable policy. Background
summaries prepare before the trigger but do not replace history early. Explicit
`compaction.threshold_percent`, token thresholds and model/agent overrides remain in effect; the
independent response-headroom check is unchanged.

Set `efficiency.enabled=false` to disable these shared economy policies. Each completed/failed task
stores an `efficiency` completion snapshot in session control state. Structured print output and RPC
emit an `efficiency` event and include it in their final result/state. The report separates main and
worker usage by protocol/model, records request/retry and usage-coverage counts, and includes main-loop
schema/system/history/request-tail and tool-result byte measurements. These bytes are projections,
not billed tokens; missing provider counts stay distinguishable through coverage fields. Cache-token
semantics differ by provider, and late workers can update the live usage ledger after the completion
snapshot. Compare like-for-like tasks and correctness first; agent completion alone is not independent
proof of correctness or subscription quota savings.

The `inference_latency` object separates observed response wait, model loading, prompt processing,
generation, provider retry backoff, and cancellation in milliseconds, with request/failure/retry
counts. Each inference runtime result also retains its own latency breakdown and nullable
`first_generation_ms`. These are harness-observed wall times, not provider compute or exact token
timestamps: a provider that sends no progress events leaves network, queueing and prefill combined
under response wait. Generation includes reasoning and tool arguments. `generation_stall_ms` is the
part of `generation_ms` spent in silent stream gaps of at least 10 seconds; it is already included in
generation and totals, not added to them. Concurrent worker timings
must not be added to estimate turn duration; compare the report's `duration_ms` separately.
The status distinguishes **waiting for first response** from **provider retry backoff**.

`inference_latency.turn` records when progress first appeared, in milliseconds since the turn was
admitted: `request_started_ms` (when the first model request began, so it includes Dial's own
preparation), `first_output_ms` (first reasoning, tool arguments or text) and `first_text_ms` (first
non-blank answer text). A mark that never happened is null. The turn report shows them as
**Since turn start**.

For reproducible local scheduling measurements (no paid model calls), run:

```sh
cargo test --locked --test integration scheduling_measurements -- --nocapture --test-threads=1
cargo test --locked --test integration scheduling_measurements -- --ignored --nocapture --test-threads=1
```

The first command verifies actual read results, reduced provider round trips from batching, and
managed background work overlapping independent foreground work. The second prints five alternating
serial/batched and foreground/background samples. The read fixture uses a scripted local provider;
the shell fixture simulates latency with two 200 ms waits. Neither measures a real model speedup,
and no timing threshold is used as a correctness assertion.

## Cost budgets and fallback revert

`[budget]` has two hard caps and two warnings, all in USD of observed cost (zero or unset disables
each). `max_turn_cost_usd` and `max_session_cost_usd` stop work at a step boundary. `warn_turn_cost_usd`
and `warn_session_cost_usd` only notify: each warns once when spend first reaches its threshold, and it
warns again only after spend has dropped below the threshold and risen back. Work continues after a
warning. The session total includes subagent spend because workers charge the same ledger. A session
resumed already past a warning threshold is not warned again in that run. Thresholds are read live,
so `/settings` changes apply to the next step. Validation requires finite nonnegative values.

```toml
[budget]
max_session_cost_usd = 5.0     # hard stop for the session, subagents included
warn_session_cost_usd = 2.0    # notice once when the session reaches $2
warn_turn_cost_usd = 0.25      # notice once per turn that reaches $0.25
```

`[retry] fallback_revert` controls when a session returns to its primary model after it failed over to
a fallback (see [model routing](model-routing.md)):

- `cooldown-expiry` (default): the session returns at the first request after the fallback's cooldown
  (the server's retry-after, else 5 minutes). This is the existing behavior, so upgrading changes
  nothing unless you set it.
- `never`: the session stays on the fallback until you switch models with `/model`, for operators who
  prefer a stable route over returning to a primary that may still be rate-limited.

A request in flight is never switched to another model; the return happens only at the next request
boundary. The fallback's first successful reply and each return to the primary are announced.

## Image generation (`[image]`)

`image_gen` is a shared tool: any tool-calling main model can use an available image route, even when that chat model cannot output images. An assigned **image role** wins; otherwise Dial first tries main, then configured image-capable model profiles (stable profile-name order), before the dedicated provider defaults. Image input (`vision`) is independent and never implies image generation. MLX-Serve's native `image` capability enables its PNG Images API. Catalog `experimental_supported_tools` / `supported_tools` containing `image_generation` enables the Responses hosted tool; `output_modalities` containing `image` enables compatible inline-image chat completions.

**Allow layer weight edits** (`image.allow_weight_edits`, default `false`) enables approved
`image_weights` inspection and exact floating-point tensor scaling into a new local `.safetensors`
file. It does not grant filesystem access, overwrite originals or reload MLX-Serve. See
[actual layer-weight edits](image-generation.md#actual-layer-weight-edits-local-checkpoints) for
supported dtypes, memory limits and loading the result into a separate model copy.

An operator can declare the transport for an exact model using its existing model profile:

```toml
[model_profiles.my-image-model]
provider = "chatgpt"
model = "exact-model-id"
[model_profiles.my-image-model.capabilities]
image_generation = "responses"
```

Supported declarations are `responses` (the selected model calls the hosted `image_generation` tool), `chat-completions` (inline base64 image data URLs), `images` (the selected model itself serves `images/generations`), and `disabled` (do not use this model for generation). Declaring support does not grant provider access. ChatGPT's official Codex Responses endpoint can offer the approval-gated hosted image tool even when catalog capability metadata is missing; this is **unverified model/account support**, not a claim that the chat model outputs images. An explicit `disabled` declaration prevents that attempt. ChatGPT uses the selected account's OAuth credentials, with no separate API key and no automatic fallback to API billing after a failure. Account access remains subject to private account restrictions and provider plan/model permissions.

`mlx-serve` declares the native MLX-Serve Images API, which returns PNG. Dial can also save its results as JPEG or WebP through local conversion. Local endpoints can operate without an API key; remote endpoints still require credentials. MLX-Serve discovery defaults to `http://127.0.0.1:11234/v1`; use `MLX_SERVE_BASE_URL` or a configured provider for a different address. Servers on the LM Studio default port 1234 are also identified by their structured MLX-Serve metadata. After a successful rescan, cached rows remain visible as unverified while the server is stopped; start it again before generation.

Desktop uses the cached model catalog for chat, decision, embedding and image choices. Selecting a compatible model saves the route without running inference or spending credits on a test. Refresh the list to discover new models. A listing does not guarantee provider access; errors can still occur on first use.

Choose a generator under **Settings → Model tuning → Image generation**, **Roles**, or **Local models**. Vision input alone does not qualify a model, and local checkpoints still need their components and runtime.

Explicit `[image]` overrides take precedence over all automatic routing. `base_url` (default `https://api.openai.com/v1`), `model` (default `gpt-image-1`) and `timeout_secs` (default `900`, `0` disables; slow local diffusion models can need several minutes per image) configure the dedicated Images API. `api_key_env` names its credential variable; when unset, Dial uses the provider's standard variable or a saved `/providers` key. Changing `base_url` or `model`, or setting `api_key_env`, always uses these settings as written. An assigned image role never falls back to another model on a configuration error.

Without overrides or an assigned role, automatic routing uses main's supported route (including ChatGPT's unverified hosted-tool attempt), then the active OpenAI/xAI provider's image model, then configured image-capable profiles in name order. Capability declarations can come from each profile or its cached catalog; ChatGPT profiles with unknown hosted-tool support are considered after the other profiles. Unavailable automatic candidates and disabled providers are skipped. The default OpenAI Images API is next, then xAI's image default if keyed. This lets local and other chat models use separately configured image services without changing main. Assign the image role to pin a model instead of relying on automatic selection.

With `auto = true` (default), the tool is exposed when a route resolves with the required credentials (including ChatGPT sign-in), or a local no-key endpoint. Discovery reads local state only: no generation, network probing or OAuth refresh occurs. `auto = false` restores the explicit `integrations = ["image_gen"]` opt-in. Calls always require approval. Customized routes and assigned-role errors are reported rather than silently hidden. A provider rejection never triggers another generation route. Output files are validated, never overwritten, and only published after successful completion; previews, incomplete responses and remote image URLs are not accepted as a completed image.

### Per-model image settings (`[image.models.<key>]`)

In Desktop, `/image settings` opens **Settings → Image generation**. `/image generate`, `/image gif` and `/image edit` run in the chat where you type them, with the same approval and plan-mode rules as in the terminal. If the request is refused, the command returns to an empty composer.

`/image settings` opens a panel for the image model the next `image_gen` call would use, through the same routing as above. It works like `/model settings`: `↑/↓` move, `←/→` cycle a choice or step a number, `Enter` types an exact value, `r` resets a row, `s` switches between project and global storage, and every change validates and saves immediately. Each entry matches one exact model identifier. The key is any bare TOML name; the panel derives `image_<16 hex>` from the model. Unset values leave the endpoint's own default. Saving never changes the chat model or its profile.

```toml
[image.models.flux]
model = "mlx-community/flux2-klein-9b-4bit"
size = "1024x1536"   # default when a call omits size; an explicit call size wins
steps = 8            # MLX-Serve, 1–200
seed = 42            # MLX-Serve, 0–4294967295; unset picks a random seed per image
strength = 0.6       # MLX-Serve edits only, 0–1: how far an edit may move from its source
loras = [{ path = "style.safetensors", scale = 1.25 }]   # MLX-Serve, at most 8
cond_weights = [1.0, 0.8, 1.2]   # MLX-Serve, one per tapped text-encoder layer (1 = neutral)

[image.models.gpt]
model = "gpt-image-1"
quality = "high"          # auto, low, medium, high (DALL·E 3: standard, hd)
background = "transparent"
moderation = "low"        # auto, low
```

Each image API receives only the settings it accepts, and the panel shows only those rows:

- MLX-Serve: `size`, `steps`, `seed`, `strength` (edits only), `loras` and `cond_weights`.
- OpenAI Images and the Responses hosted image tool: `size`, `quality`, `background` and `moderation`. DALL·E takes only `size` and `quality`.
- xAI and inline chat-image output: only `size`.

Values set for another API are kept but not sent. A LoRA `path` is absolute, or a `.safetensors` file name inside `~/.mlx-serve/models/loras`; the panel offers the files installed there, and **All LoRAs** edits the full list for stacking. LoRA scales range from −8 to 8, and 1.0 (the default) is full strength. The provider still checks values against the specific model, and rejects any it does not support.

`cond_weights` (the **Layer weights** row) rescales each tapped text-encoder layer's contribution. The number of layers depends on the model (FLUX.2 taps 3, Krea 12; models with a single final hidden state take none), so Dial accepts up to 64 comma- or space-separated numbers and sends them as `cond_weights`; MLX-Serve rejects a wrong count for the model. Blank leaves the model unchanged.

## Screen replay (`[replay]`)

Like a game recorder's instant replay. Off by default; turn it on in Desktop under
**Settings → Privacy → Screen replay**, with `/settings`, or in TOML:

```toml
[replay]
enabled = true   # keep recording the screen into memory
desktop_only = true # optional: avoid a second recorder in standalone CLI and RPC sessions
seconds = 120    # history to keep, 10..600
fps = 4          # maximum captures per second, 1..10
audio = false    # also keep the computer's sound (never the microphone)
```

`desktop_only` defaults to false. Turn on **Record replay only in Desktop** in the settings
used by both clients to avoid duplicate recording when running Desktop and the terminal together.
Restart existing terminal or standalone RPC sessions to apply. These clients won't record or
receive Desktop replay, even when Desktop is closed. This setting doesn't turn replay on.

On Windows, Linux and macOS, engines in one Desktop process share screen capture at matching
frame rates and system audio when enabled. Microphones share only with matching device and
backend settings; custom recorder commands run separately. Only the chat that is recording holds
the screen frames; the others read them from it when needed and keep no copy. If that chat closes,
its frames are gone and another enabled chat starts a new history. Each chat keeps its own copy of
the much smaller audio. Desktop asks before saving a switch that enables
screen, system audio or microphone recording. On macOS, enabling screen or system audio in
Desktop requests missing Screen Recording access at most once per Desktop launch, shared
across projects and both switches. Restoring settings or reading status never triggers that prompt. If macOS
doesn't ask again, allow Dial in System Settings → Privacy & Security → Screen & System Audio
Recording, then restart Dial. Microphone capture uses separate microphone permission.

The engine captures the desktop up to `fps` times a second (default 4). On macOS 14 and later one
capture stream stays open and delivers a picture only when the screen changes, so a still screen
costs almost nothing and the next change is recorded at the full rate. Elsewhere, after three seconds
without a pixel or focus change it samples once a second until it observes a change. Brief events
between samples can be missed. Audio continues independently. The engine keeps the frames in
memory only, as JPEG scaled to at most 1600 px. Frames are never written to disk,
and they are dropped when they age out or replay is turned off. A frame identical to the one
before reuses the encoded image. The last minute
keeps every captured frame; older history is thinned to about one frame a second (keeping focus
changes), and the buffer stays under 256 MiB of distinct frame data, dropping its oldest frames
first. Agents look back with `read sys://screen`, which returns a labelled contact sheet of the
distinct moments in the history. The sheet favours the biggest changes, including brief ones
that came and went, while still covering the window, outlines in yellow what changed since the
previous tile, and lists each tile's anchor with where on screen it changed.
`sys://screen/last/<secs>` narrows the sheet to recent history, and
`sys://screen/ago/<secs>` opens one frame in detail. Replay includes sampled app and window
focus changes when the platform can report them. On macOS it may also report the title of a
focused button, checkbox, radio button, link, or menu button when Accessibility permission is
already granted; it does not request that permission or read input values. An anchor returned
beside a frame or speech segment stays fixed as time passes, until it leaves the buffer:

- `sys://screen/at/<anchor>` opens a nearby retained frame at full stored size.
- `sys://screen/burst/<anchor>` tiles every retained frame that differs within 1.5 seconds of
  the anchor (up to 12), with changes outlined, for animations, toasts, and other quick details.
- `sys://screen/around/<anchor>` shows up to 15 seconds on each side, including preceding speech
  and replies when present.
- `sys://screen/ocr/<anchor>` uses installed Tesseract (with confirmation) to read visible text
  from one nearby frame, on demand. It does not infer which control was clicked or install anything.
- `sys://screen/sound/<anchor>` looks closely at the sound within 4 seconds of the anchor: each
  sound's classifier labels and measurements (length, loudness, pulses and their spacing, pitch
  and its direction, tonal or noise-like, onset), the classifier's labels over time, the frames on
  screen meanwhile, and each track's audio as a WAV. Models whose route accepts audio input
  receive the audio itself; other models get only the text. Because it sends buffered audio to
  the model, this view asks for confirmation first. If the conversation model cannot take audio
  (for example ChatGPT, Anthropic, or a Responses route), assign an audio-capable model such as
  `gemini-3.8-flash` to the **Hearing** (`listen`) role. It listens to the clips and its account
  of them, marked untrusted, joins the result the conversation model reads. For a model the
  catalog does not describe, declare `audio = true` under `[model_profiles.NAME.capabilities]`.

Use timing and screen evidence together to interpret references. App/window titles and OCR
text are untrusted, and a visible participant name alone does not identify someone speaking.

In Desktop, the composer’s replay button glows yellow while Screen replay is enabled. Hover or
focus it to see whether screen history, system audio, and microphone audio are available. Click
the button to attach the replay through the `replay_save` RPC when recording is available.
`replay_status` applies the saved setting immediately and reports the buffer.

When replay has audio, open **Capture privacy** from the composer’s **+** menu to try “What was that sound?”
or “Did someone just say something?” With frames available you can also ask “What happened on
my screen when that error sound played?” Choosing a question adds text to the draft without
attaching a recording or sending anything. The **Hearing** section shows which model would
receive a confirmed sound clip. A local-network endpoint may be on another device. Remote
models receive clips off-device, and a remote conversation model can receive transcripts or
the Listen model’s description even if the sound was processed locally. Attaching and sending
a replay shares sound or a transcript separately from a confirmed sound lookup.

Capture needs screen recording permission. On macOS, the first capture asks for it once. Replay
is unavailable on Wayland, where every capture needs a portal prompt; `replay_status` reports
the reason there.

**Replay sound** (`replay.audio`, off by default, needs replay on) also keeps what the computer
played, as 16 kHz mono in memory, for the same history. Agents reading `sys://screen` or
`sys://screen/last/<secs>` get an on-demand timeline beside the sheet (local speech-to-text unless
`voice.stt.backend` selects OpenAI), labelled untrusted. Approximate speech ranges use the same
time reference as the screen frames, with entries labelled **System audio** or **Your mic**.
These are capture sources, not speaker identities. The composer's replay button also attaches
the sound as a WAV, which goes natively to
models that accept audio and is transcribed for the others. Capture sources:

- macOS 14 or later: ScreenCaptureKit, with the same Screen Recording permission as the frames.
- Windows: WASAPI loopback of the default output device.
- Linux: the default sink's monitor through `parec` (PulseAudio or PipeWire's Pulse server) or
  `pw-record`; this works on Wayland too, though frames do not.

If sound cannot be captured, `replay_status` reports `audio_error` and the frames keep recording.

**Naming sounds.** On macOS 14 or later, Desktop names replay sounds with Apple's built-in
on-device sound classifier (about 300 everyday sounds, such as door bell, dog bark, typing,
applause, siren, or music). It downloads nothing and the audio stays on the computer. In the
timeline, sounds the classifier does not call speech are shown as
`(sound: door bell 0.81, music 0.45; 1.0 s; one continuous sound; …)` instead of being sent to
speech-to-text, so music, alerts and noise are no longer turned into invented words. Speech
still goes to the recognizer, with other confident sounds noted as `(also heard: …)`. Brief
clicks and taps are listed too (the newest 12 per read). Labels are guesses with a confidence
from 0 to 1; the measurements describe the waveform, not what made it. Without a classifier,
sounds are described by measurement only.

On other platforms, set `DIAL_REPLAY_SOUND_CLASSIFIER` to the absolute path of a trusted,
installed offline adapter (an `.exe` on Windows; for example, a wrapper around YAMNet or PANNs)
to name sounds in `sys://screen/sound/<anchor>`. Each read asks for confirmation and execution
authorization before sending the selected audio from both enabled tracks to the adapter
outside the shell sandbox. Ordinary replay reads never start it, and Dial does not install a
model or enforce that the adapter stays offline. The adapter takes no arguments, reads a 16 kHz
mono signed 16-bit PCM WAV on stdin through EOF, and writes one JSON object, for example
`{"version":1,"windows":[{"start_ms":0,"end_ms":1000,"labels":[{"id":"door_bell","confidence":0.6}]}]}`.
Offsets are clip-relative milliseconds, confidences run from 0 to 1, and windows may overlap.
Label ids are reduced to letters, digits, spaces, `_`, `-` and `'`. Output is capped at 1 MiB
and 4096 windows, with a 120-second timeout.

**Optional system-audio speaker diarization.** Set `DIAL_REPLAY_DIARIZER` in the engine's
environment to the absolute path of a trusted installed offline adapter. On Windows it must
be an `.exe`. Then ask the agent to read `sys://screen/speakers/<secs>`. This explicit view
requires confirmation and execution authorization. It sends only the selected buffered system
audio (never the separate microphone track) to the adapter outside the shell sandbox. Dial
does not install a model, start this adapter on ordinary replay reads, or enforce that the
adapter stays offline. Only approve a program you trust with the selected audio.

The adapter takes no arguments. It reads a 16 kHz mono signed 16-bit PCM WAV on stdin through
EOF and writes one versioned JSON object on stdout, for example
`{"version":1,"turns":[{"start_ms":0,"end_ms":900,"speaker":42}]}`. Offsets are nonnegative
integer milliseconds from clip start, end exclusive, and turns must fit within the clip.
Use the same nonnegative integer speaker ID for matching turns within a clip; overlaps are
supported. Output is capped at 64 KiB and 128 turns, with a 120-second execution timeout.
The result gives anonymous speaker turns that link back to screen and speech anchors. It does
not isolate voices, identify anyone, or assert which person spoke on overlapping audio.

**Replay microphone** (`replay.microphone`, off by default) continuously captures your microphone
while Screen replay is on, using the microphone configured for dictation. It requires microphone
access and works with or without **Replay sound**. If both are on, Dial transcribes each track
separately and keeps overlapping speech as separate entries. The attached WAV still mixes them.
Turning off **Replay microphone** clears its in-memory history immediately;
it does not remove transcripts or attachments already sent. `replay_status` reports
`microphone_error` if the recorder fails.

## Context files (`[context_files]`)

`context_files.extra` lists extra plain file names (for example `TEAM.md`) read beside each directory of the project hierarchy, after the built-in files. Names must be bare file names; path separators, `.`/`..`, empty entries, duplicates and the reserved built-ins (`AGENTS.md`, `AGENTS.local.md`, `CLAUDE.md`, `.cursorrules`, `GEMINI.md`) are rejected at validation. `foreign_sources` (for example `"windsurf"`) opts in to foreign user-level memory; `COPILOT_CUSTOM_INSTRUCTIONS_DIRS` adds Copilot instruction directories.

## Stream rules (`[portable_rules]`)

`enabled` loads portable rule files; `max_regenerations` (1–64, default 8) bounds interrupting regenerations per turn; `repeat_after_turns` (0–1000, default 0) lets a fired rule fire again after that many user turns, where 0 means once per session; `judge` (`auto`, `on`, `off`) decides when judged `question` rules are asked, where `auto` requires an explicitly assigned `decision` role. See [Stream rules](stream-rules.md).

## Tool selections

`--tools`, `[harness].tools`, and `[model_profiles.<name>].tools` accept existing backend
names and these public selectors with equivalent backend scopes:

| Selector | Backend scope |
| --- | --- |
| `search.paths` | `glob` (workspace paths only) |
| `search.image` | `image_search` (requires the configured image capability) |
| `plan.finish` | `finish` (the existing turn-completion gate) |
| `edit.structural` | `ast_edit` |
| `edit.revert` | `revert_edit` |
| `shell.run`, `shell.*` | `bash` (not job or watch controls) |
| `code_intel.language_server` | `lsp` |
| `image_generate.generate` | `image_gen` |
| `speech.speak` | `tts` |
| `tools.report_issue` | `report_tool_issue` (local draft only) |

For example, `dial --tools 'search.paths,read,shell.*'` selects the same scopes as
`dial --tools glob,read,bash`. Quote a selector containing `*` to prevent shell expansion.
Bare names such as `edit` and `git` still select their original backends, not every action in
the model-facing family. A family wildcard is an explicit opt-in, not a general glob pattern.
`plan.view`, `plan.create`, `search.text`, and `search.structure` are action-only selections.
They do not add sibling operations unless those are explicitly selected. A native `todo` or
`grep` entry still selects the entire legacy backend. Selectors that cannot yet be isolated,
such as `plan.update` and `git.status`, are rejected rather than granting sibling operations. The
model's discovery catalog may describe callable actions that aren't separately selectable here.

These selections constrain Dial-owned tools; they do not configure tools owned by an external provider.
Selectors do not change policy matching, approvals, sandbox rules, or existing integration
prerequisites. In TOML, keep `integrations` entries in their original backend spelling; a
tool selection does not enable an integration there. Dial resolves these aliases for use at
runtime without rewriting the settings file. Operator and discovered provider names are exact,
not server/extension prefixes. `--tools` retains the legacy turn-completion control exception for owner-only lists. With
scoped planning selectors, `plan.finish` must be explicitly selected; ordinary final replies
still go through the completion gate.
`--no-tools` still clears the optional allowlist when no `--tools` is supplied.

## Example configuration

```toml
remote_model_idle_timeout_secs = 60          # 0 disables; local model servers are never limited

[codebase]
enabled = true
context_max_bytes = 0
history = true               # record per-turn file diffs for code_history and /code-history

[ui]
theme = "dark"                    # dark | light | mono | gruvbox | nord | paper | auto
status = "default"                 # default | minimal | compact | full | nerd | ascii | custom
status_left = ["spinner", "model", "path", "git"]
status_right = ["context"]
status_separator = "powerline-thin"
composer_shape = "line"            # line (default) | box | band
smooth_reveal = true               # false shows incoming text without pacing
prompt_suggestions = true          # false stops offering the next prompt in an empty input
symbols = "auto"                   # auto | unicode | nerd | ascii (auto: ascii on TERM=dumb/linux or a non-UTF-8 locale)
show_tools = true
history_limit = 0

[message_routing]         # routing of a message typed during a turn when no explicit option is chosen
route = "steer"           # steer (deterministic, default) | classify (routing judge decides; failure steers)

[goal]
progress_file = ""         # e.g. ".dial/progress.md": mirror goal, todos and working state after each goal turn

[secrets]                  # mask secrets in provider-bound messages; see llm-transport.md
enabled = true
env = true                  # also mask values of KEY/TOKEN/SECRET/PASSWORD-named environment variables
values = []                 # extra literal secrets (at least 8 bytes each)

[model_roles.small]
provider = "mlx"
model = "mlx-community/Qwen2.5-0.5B-Instruct-4bit"

[model_roles.tester]
provider = "ollama"
model = "your-model-id"
base_url = "http://127.0.0.1:11434/v1"
```

The model picker persists `provider = "mlx"` when selecting local inference, explicitly clearing an
inherited remote endpoint. Helper roles use the same rule. A project role with `provider = "inherit"`
follows the main model even if a global role assignment exists. An admitted harness may pin an edit mode;
the settings panel labels that mode as pinned instead of claiming an ineffective override.

### Live local-model settings

Local requests default to the model's recommended sampling values when Dial loads its weights. Missing values are left to the server; an external local endpoint uses its own defaults. A temperature in the model's own settings and phase-thinking settings still apply; the global `[harness] temperature` and phase sampling apply only with `assistance.local.sampling = "harness"`. Ordinary local edits default to the `replace` edit grammar and lean tool offer (with compact prompt context, a 16 KiB default per-request reasoning cap on lean tiers, and llama.cpp prompt-cache slot pinning enabled by default); specialists remain discoverable. This changes neither the loaded context limit nor permissions.

Before each main local-model request, Dial shows its requested temperature, thinking switch and
output-token limit in the status bar. These are the **last request's overrides**, not measured engine
defaults. Unspecified values say `server default` or `model default`; no settings are shown before
the first request, and switching models clears the previous model's values. Narrow terminals may
drop the segment; custom status layouts can include `inference` in `ui.status_left` or `ui.status_right`.

A **Model settings** transcript notice appears for the first request and whenever those controls
change (including phase thinking and loop-recovery penalties), not for every token or result update.
The full notice and `/policy` include top-p, top-k, min-p, sampling source, explicit reasoning
effort/budget and reasoning-guard limits. No sampler or thinking policy is changed by this display.

```toml
model = "mlx-community/Qwen2.5-7B-Instruct-4bit"
approval = "auto"         # ask | write | auto (built-in default) | readonly; interactive first run saves "write"
integrations = ["bg", "web_fetch", "web_search", "lsp", "ast_search", "ast_edit", "dap"]
context_window = "auto" # use the model's known window, or 131072 tokens if unknown
[sandbox]
mode = "off"              # off (default) | dev | strict
allow_network = true
extra_write = ["~/.cargo", "~/.npm"]
# network_allow = ["crates.io", "*.crates.io", "github.com"]  # optional: filter command traffic by domain
# network_deny = ["pastebin.com"]
# serial_ports = true     # let sandboxed commands open USB serial boards (Arduino, ESP32)
[shell]
backend = "auto"         # auto | system | embedded | powershell
[endpoint]                # optional: OpenAI-compatible server instead of local MLX
base_url = "http://127.0.0.1:1234/v1"
api_key_env = "LMSTUDIO_KEY"
[harness]                 # the part the improvement loop is allowed to change
system_prompt = "Work in small verified steps."
tools = ["read","edit","write","glob","grep","bash","todo","tool_search","tool_load"]
[bash_interceptor]        # bash commands that duplicate a dedicated tool
mode = "hint"             # hint (default): run it and add a one-line pointer | block: refuse it
# enabled = false         # turn it off; patterns = [...] replaces the built-in rules
[tools.lint]              # operator tools: trusted programs, not sandboxed
program = "/usr/local/bin/mylint"
timeout_secs = 1800       # default; a longer call is stopped. 0 disables
[habits]                  # optional working habits in the built-in prompt; see agent-loop.md
regression_tests = false  # true adds a regression test with each bug fix
update_docs = true
comment_style = true
exhaustive_checks = true
data_checks = true
progress_updates = true   # attended sessions only
cite_evidence = true

[task]
prefer_subagents = false  # default: coupled work and focused testing inline; true prefers specialists
[subagents]               # custom scouts: extra instructions, selected with task agent = "security"
security = "Focus on injection, authentication and secret-handling bugs."
[web]
search_url = "https://search.example/api?q={query}"   # optional; default is DuckDuckGo HTML
search_api_key_env = "SEARCH_KEY"                    # optional bearer token variable
search_provider = "auto"                             # auto | brave | tavily | exa | serper | kagi | jina | perplexity
                                                     # | google | bing | searxng | firecrawl | parallel | zai | xai
                                                     # | duckduckgo | startpage | mojeek | ecosia (keys: Settings > Web search, `dial auth key set` or *_API_KEY env vars)
[lsp.rust]                                           # override or add a language server
program = "/opt/homebrew/bin/rust-analyzer"
extensions = ["rs"]
[mcp.docs]                                           # stdio MCP server (trusted program)
program = "npx"
args = ["-y", "@modelcontextprotocol/server-everything"]
timeout_secs = 0
cwd = "."                                            # optional; relative paths resolve against the project root

[dap.python]                 # approved local DAP adapter process
program = "/workspace/bin/python-debug-adapter"
args = []
timeout_secs = 600           # default; an unanswered call ends the session. 0 disables

[verification]
enabled = true
repair_attempts = 0

[[verification.commands]]
name = "focused-tests"
command = "cargo test --offline --lib"
file_extensions = ["rs"]
timeout_secs = 0

[verification.inputs."focused-tests"]   # optional: opt this check into dependency-aware reuse
paths = ["src", "tests", "Cargo.toml", "Cargo.lock"]
environment = ["FEATURE_FLAG"]

[improve]
enabled = true
background = true
interval_secs = 21600
min_new_turns = 5
selfplay_tasks = 24
gate_primary_cases = 30
gate_guard_cases = 20
max_candidates = 0
alpha = 0.1
min_net_wins = 2
lora_min_examples = 24
teach = false              # "Teach this model": record local-model coding sessions and serve admitted versions
learn_from_sessions = true
monitor_min_turns = 8
monitor_drop = 15.0
drift_tolerance = 3.0

[training]
enabled = true
interval_secs = 21600
iters = 32
batch_size = 1
rank = 8
num_layers = 4
max_seq_length = 8192
```

Fresh LoRA training accepts ranks 1–128. Warm-start training can resume a validated composed
adapter with rank up to 1024; its saved layout supplies the effective rank and target keys.
Model identity, tensor shapes and finite weights are still validated before training. This allows
admitted adapter mixtures to continue learning without relaxing the fresh-adapter limit.

Verification reuse is enabled automatically for the exact built-in isolated Python AST check,
without an input declaration, when Dial recognizes a conventional Unix CPython installation.
It hashes the source and inherited environment and snapshots runtime directory membership and
Unix file identity (inode, size, permissions, modification and change timestamps). The runtime
scan is bounded to 16,384 entries and one second; workspace content snapshots retain the limits
below. Site packages are excluded because this check uses `-I -S`. Unknown layouts, wrappers,
virtual environments, loader/shell injection variables, symlinks or exceeded limits fall back to
execution. OS libraries are assumed stable within the turn. Other built-in builds/tests and custom
commands do not have inferred dependency contracts; custom checks still need declarations below.

`[verification.inputs."check-name"]` (keyed by a `[[verification.commands]]` name) is an explicit
operator assertion that the check is deterministic and side-effect free and that `paths` lists all
of its workspace inputs; `environment` names environment variables that also affect it. Paths are
workspace-relative with no globs; a directory is hashed recursively (contents and membership,
including ignored files); symlinks and special files are unsupported. For configured commands, an
absent declaration means the inputs are unknown and the check is never reused; empty `paths` is invalid.
When the declaration holds, a passing
controller-run result may be reused within the same turn by the default `verify` and the completion
gate (never by `verify` naming `targets`, which always runs, and never for reproductions) if fresh bounded
snapshots show the inputs unchanged and no shell or extension effect occurred since; the result is
labeled reused (`ran: false`). Missing, unreadable or oversized inputs disable reuse and the check
runs normally. Keep toolchains and external resources stable, and do not declare checks that depend
on network, time, randomness or other inputs you cannot list; Dial cannot detect an incomplete list.
Checks with identical input declarations share one snapshot during a revalidation pass. A new
pass reads the inputs again; snapshots taken before and after execution are always independent.
Snapshots are limited to 4,096 entries, 64 MiB total file content and 250 ms per capture; hitting
any limit falls back to execution. Checks without a supported input snapshot also invalidate reusable evidence.
The example is illustrative, not a dependency list for every Cargo project: include build scripts,
workspace crates, configuration and fixtures that your command consumes. File timestamps and other
unlisted filesystem metadata are not tracked; do not opt in checks whose results depend on them.

### Request and persistence economy

`assistance.compact_tools` defaults to `true` on ordinary hosted and local routes. It applies a
12 KiB core-schema ceiling as well as `initial_tool_limit`; only explicit `tool_load` adds specialists.
Setting it to `false` retains legacy automatic discovery/routing. Lean local count limits remain.

`retry.max_elapsed_secs` defaults to 150 (0 disables this limit, maximum 3600). The clock starts
when the first attempt fails, so a long reply that drops partway still gets its retries. Waiting
for a shared rate-limit cooldown before the first attempt also counts against the limit. The
default leaves room for backoff and further attempts with the default 60-second remote idle
timeout. If you raise `remote_model_idle_timeout_secs`, allow time for the wait and the next
attempt if you want the retry to have a full idle window. Retry waits are bounded
by the remaining allowance; a pending manual retry can skip the wait while time remains, and
retry transport timeouts use the remaining allowance. It does not cancel an otherwise healthy
first stream or replace the task deadline, silence watchdog or attempt limit.

When retries and fallbacks run out on a temporary failure after the turn has already received a
reply, the turn pauses with its tool results saved; say "continue" to resume. A failure on the
turn's first request is reported as an error, and so is one that leaves earlier effects unknown.

`training.retain_session_requests` defaults to `false`. Enable it before a session whose exact
requests you intend to approve later for teaching. This does not approve training or enable event
logging. Retained records deduplicate exact schema arrays across the session and retain historical
source identities. Ordinary transcripts and execution recovery remain available without snapshots.
