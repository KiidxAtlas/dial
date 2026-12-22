# Architecture

Dial is a Rust control plane (agent loop, tools, UI, storage, learning loop) with a small Python
worker for MLX inference and LoRA training, plus optional operator-installed Python extensions.

## Workspace layout

The repository is one Cargo workspace. The main CLI package lives at `apps/cli` (package `dial`),
holding the binary, a facade library (`src/lib.rs`) and the integration tests (`tests/`). The binary
separates process startup (`src/main.rs`), argument declarations (`src/args.rs`), configuration
overlays (`src/overlay.rs`), launch routing (`src/dispatch.rs`), chat launch (`src/chat.rs`) and
command handlers (`src/cmd/`). Desktop lives at `apps/desktop` (`apps/desktop/src-tauri` for the
Tauri Rust host and `apps/desktop/src` for the Vue frontend), and workspace automation/codegen lives
in `xtask/`. Every library crate lives under `crates/`. The facade re-exports engine modules under
their historical paths (`pub use dial_agent::{agent, …}`), so `dial::<module>` keeps resolving for
the binary, tests and external callers.

Crates are listed lowest layer first, matching `CRATE_LAYERS` in
`tests/integration/architecture.rs`. A crate may depend only on earlier, lower-numbered layers in
this table (see Dependency boundaries).

| Layer | Crate | Modules and contents |
|---|---|---|
| — | `dial-json-repair`, `dial-redact`, `dial-tool-calls`, `dial-hashline` | Standalone libraries published to crates.io (JSON repair, secret redaction, text tool-call parsing and dialects, hashline reads and patches). They depend on no engine crate (`dial-tool-calls` uses `dial-json-repair`); engine crates consume them and keep their historical module paths as re-exports |
| 0 | `dial-protocol` | Plain-data wire vocabulary shared by engine and clients (`methods`, `events`, `errors`, `capabilities`, `commands`, `transcript`, `version`); depends on no other workspace crate |
| 1 | `dial-commands` | Headless command registry and discovery metadata shared by TUI, RPC, `dial-client` and `@kiidxatlas/dial-protocol` codegen; depends only on `dial-protocol` |
| 2 | `dial-local-ipc` | Native local IPC and trusted-path primitives; `dial-core` uses its Unix and Windows filesystem helpers |
| 3 | `dial-build-info` | `build_info`: revision, dirty state and build epoch (`build.rs` emits them) |
| 4 | `dial-core` | `platform`, `runtime` (shared result bodies, execution facts, evidence envelope, cancellation, stream journal, schemas, arguments), `output`, `workspace_copy`, `text`, `units`, `credentials`, `prose`, `build_identity` |
| 5 | `dial-config` | Core Dial configuration types with zero HTTP/AWS/LLM runtime dependencies (`daemon`, `plugins`) |
| 6 | `dial-daemon` | Headless local daemon (`diald` / `dial serve`) coordination primitives (`hub`, `lifecycle`, `pools`, `server`) |
| 7 | `dial-llm` | `config` (settings types, defaults, schema declarations, layered views, validation, paths), `llm` (provider clients, acquisition, streaming, tool-call repair, identity), `url`, `page_policy`; `build.rs` builds the Apple Foundation Models helper |
| 8 | `dial-storage` | `storage`: sessions, checkpoints, artifacts, memory, project understanding, skills, settings outside the workspace |
| 9 | `dial-tools` | `tools` (model-callable tools, grouped below), `setup`, `security`, `voice`, `embedded_shell`, `browser_relay` |
| 10 | `dial-computer` | `computer`: desktop capture and input; `build.rs` sets the desktop cfg and builds the macOS capture helper |
| 11 | `dial-agent` | `agent` (agent loop, grouped below), `learn` (runtime parts only: compute leases, Python worker, adapter profiles, verified records), `judgment`, `adaptive`, `steering`, `weights`, `reliability`, `telemetry`, `stats`, `extensions`, `commit`, `pack` |
| 12 | `dial-training` | Self-training: curriculum, dataset harvesting, evaluation gate, harness and adapter candidates, background improvement cycle. It depends on `dial-agent`; the agent never depends on it |
| 13 | `dial-git-panel` | Headless Git status, diff, hunk staging, revert and commit service shared by TUI, RPC and Desktop |
| 14 | `dial-ui` | `ui` (terminal interface: composer, transcript, overlays, themes); bundled palettes live in `crates/dial-ui/themes/` |
| 15 | `dial-app` | `app` (application wiring, with private slash-command handlers in `app/commands/`), `cli` (subcommands, flags, plain-text tables), `benchmark`, `repl`, `rpc`, `acp`, `schedule`, `changelog`, `checks`, `peer_board`, `policy_history`, `release`, `rewind`, `side` |
| 16 | `dial-client` | Rust stdio client for `dial rpc` (launch, negotiation, correlation, disconnect accounting); its only workspace dependency is `dial-protocol` |
| 17 | `dial-desktop-companion` | Companion's persistent working state and cross-platform screenshot capture (`mind`, `capture`); depends only on `dial-protocol` |

The root `build.rs` only declares rerun inputs; per-crate build scripts own their own outputs.

### File ownership conventions

- A module uses either `name.rs` with children in `name/`, or `name/mod.rs`, never both.
  Keep working conventions within a subsystem; neither spelling warrants a repository-wide rename.
- Physical paths follow logical module ownership. Provider-native compaction lives in
  `dial-llm/src/llm/provider/compaction.rs`; settings declarations consumed by the schema live in
  `dial-llm/src/config/schema/`. `config/settings/` holds the settings module's own children.
- `dial-core/src/platform/` exposes portable primitives by concern (`fs`, `process`, `io`,
  `time`, `sys`). Native implementations live beneath `unix/` and `windows/` behind the same
  portable facade. Edit transaction backends similarly live in
  `dial-tools/src/tools/edit/edit_transaction/{unix,windows}.rs`.
- Slash-command handlers belong to the interactive application in `dial-app/src/app/commands/`.
  Binary-only subcommands remain in `apps/cli/src/cmd/`; reusable CLI helpers remain in `dial-app/src/cli/`.
- Use ordinary `mod` declarations. Reserve `#[path]` for deliberate platform selection where
  the on-disk platform grouping is clearer than duplicating the API hierarchy; do not use it to
  conceal unfinished moves. Tests stay with the logical owner and move with it.
- Keep shared viewer assets in `packages/viewers/` and language-specific runtimes in `runtimes/`,
  and palettes in `crates/dial-ui/themes/`. Source moves must preserve compile-time includes and
  packaging discovery. Build output and private local state are not source modules.
- Embedded tool drivers live beside their Rust owners: browser JavaScript under
  `dial-tools/src/tools/net/browser/`, eval JavaScript under `tools/exec/eval/`, and the Python
  kernel driver under `tools/exec/kernel/`. `make test-drivers` exercises their transport contracts
  locally and in CI without installing Playwright or downloading models.
- Generated caches and runtime state are ignored and excluded from Docker contexts. Do not remove
  active build directories, installed toolchains, private state or unfinished plans as source cleanup.

### Tools sub-domains (`crates/dial-tools/src/tools/`)

| Group | Contents |
|---|---|
| `exec` | bash and its interceptor, sandbox backends, shell, background processes, kernel, eval, speculation, signals |
| `edit` | edit transactions, hashline tags, native edit engines, preview, syntax checks, AST edits |
| `fs` | file, search, walk, select, notebook, archive and document tools |
| `code` | LSP, DAP, diagnostics and navigation |
| `net` | web fetch and the browser tool |
| `vcs` | git and GitHub (`gh_*`) tools |
| `integrations` | external tool extensions (`ext`), MCP, SSH and resources |
| `knowledge` | codebase index, provenance, immutable evidence operations, history and autoresearch |
| `surface` | tool catalog, contracts, outcomes and presentation |

The `tools` root keeps the `Workspace` confinement type, schema plumbing and the registry; the
groups expose the `dial::tools::{edit::hashline, exec::sandbox, fs::documents, integrations::ext,
knowledge::{codebase, provenance}}` paths that the binary and tests use.

### Agent sub-domains (`crates/dial-agent/src/agent/`)

| Group | Contents |
|---|---|
| `run` | turn loop, engine driver, tool-call dispatch, tool exposure, call summaries |
| `model` | backends and routing, Laya, local model profiles |
| `window` | context window, prompt assembly, request prefix |
| `prompts` | shared built-in instruction sources, grouped by purpose; ownership index in `prompts/README.md` |
| `compact` | compaction and compaction runtime |
| `verify` | focused verification, evidence receipts, repair and auto-escalation |
| `outcome` | reconcile delivery candidates with obligations and verification evidence |
| `behavior` | session-wide review, tool recovery, capability discovery and exploration pacing |
| `safety` | approvals and safety rules |
| `workers` | child agents, delegation, isolation, live tasks |
| `workflow` | todos and questions |
| `memory` | self-play and memory helpers |
| `ui` | execution-state reducers that feed views (`state_ui.rs`) and UI adapters |
| `base` | shared helpers, accessors and lifecycle |

`modes/` (goal, plan review, loop runner and others) stays at the `agent` root and is mounted by
`agent/mod.rs`.

Start at [the prompt and core-behavior index](crates/dial-agent/src/agent/prompts/README.md)
when changing instructions. Shared wording lives in `agent/prompts`; assembly, runtime
selection, safety enforcement and budgets remain in their domain owners. Lower-layer
tool contracts and self-contained domain prompts are linked there, not duplicated.

## Dependency boundaries

Enforced by `tests/integration/architecture.rs`.

- **Crate layers.** `CRATE_LAYERS` lists the workspace crates lowest first (the standalone
  `dial-json-repair`, `dial-redact`, `dial-tool-calls` and `dial-hashline`, then `dial-protocol`,
  `dial-commands`, `dial-local-ipc`, `dial-build-info`, `dial-core`, `dial-config`, `dial-daemon`,
  `dial-llm`, `dial-storage`, `dial-tools`, `dial-computer`, `dial-agent`, `dial-training`, `dial-git-panel`,
  `dial-ui`, `dial-app`, `dial-client`, `dial-desktop-companion`). `crates_depend_only_on_lower_layers`
  requires every workspace-crate dependency of a crate, including dev-dependencies, to appear
  earlier in that list. An unlisted crate is a violation, so a new crate is placed in the order
  deliberately. `dial-client` and `dial-desktop-companion` sit after `dial-app` so no engine crate
  can depend on them; each shares only the `dial-protocol` wire vocabulary with the engine.
  `crate_manifests_are_checked_against_the_layer_order` tests that check against fixture manifests.
  `workspace_crates_and_layer_registry_agree` additionally rejects missing, duplicate or unregistered
  crates and crates not selected by `workspace.members`.
- **Module rules.** `modules_respect_their_dependency_boundaries` scans the production code (test
  modules exempt) of every `crates/*/src` root and rejects `crate::<module>`, relative and
  workspace-crate-qualified paths that cross these rules, by module name:
  - `ui` does not use `learn`, `tools` or `config`, except `config::schema`, `config::settings_store`,
    `config::paths`, `config::laya` and `config::image`.
  - `git_panel`, the UI's Git backing service, does not use `ui`, `agent` or `learn`; its
    configuration/tool access is limited to `config::types` and `tools::vcs`.
  - `llm` does not use `ui`, `learn` or `tools`.
  - `tools` does not use `ui`, `learn` or `agent`.
  - `runtime` does not use `ui`, `learn`, `agent`, `tools` or `llm`. Shared argument/schema/template/structural engines and process execution have neutral owners. Journal reclamation uses private storage publication after the session fsync barrier.
  - `storage`, `agent` and `learn` do not use `ui`; `config` does not use `ui` or `learn`.
  - `workspace_copy` does not use `agent`, `benchmark`, `learn`, `config`, `llm` or `ui`.
    Evaluation and worker isolation consume this shared policy; benchmark re-exports retain the
    earlier public copy API. Private dependency materialization keeps its narrower allowlist.

Tests never live inline in `src/`: declare a `#[cfg(test)]` out-of-line module and keep its body
in a separate file. Prefer `mod tests;` with the sibling `tests.rs` (`foo.rs` → `foo/tests.rs`);
domain-named out-of-line test modules and explicit `#[path]` modules are also accepted.
The guard rejects inline test module bodies and `#[test]` functions outside test-gated files.

`modules_have_one_conventional_definition` rejects ambiguous `foo.rs` plus `foo/mod.rs`
definitions across the root and all member source trees. Fixture tests cover both accepted Rust
layouts and violations in nested crate directories.

Changing a rule means editing that test and stating why here.

## Frontend boundary

The interactive terminal runs the engine in its own process. Desktop and other native RPC clients
launch a `dial rpc` stdio child; ACP clients launch `dial acp` over stdio. Print mode also uses an
owned stdio child for its one-shot turn. The processes reuse engine crates, not a live runtime.
Saved sessions can be reopened explicitly, and their journals permit only one writer at a time.
Rules for new and changed features:

- Behaviour, validation and policy live in the engine owner (`agent`, `tools`, `storage`, `config`).
  `ui` and `app` handlers only collect input, call that owner and render its result.
- Operations useful to other clients are exposed through `dial rpc` with a schema entry in
  `docs/rpc-schema.json`, an entry in `METHODS`, and coded protocol-2 refusals (`busy`,
  `invalid_params`, `not_pending`) instead of message-only errors.
- Events carry structured fields (call ids, phases, outcomes, paths, artifact references) next to
  readable text; clients never need to parse terminal prose.
- Every new slash command is classified in `crates/dial-app/src/rpc/parity.rs` as an RPC method,
  client-owned presentation, or terminal-only. A new feature gets an RPC method in the same change
  (calling the same owner the terminal handler calls); terminal-only is a reviewed exception, and
  the parity tests fail when a command is unclassified, names a method plain RPC does not serve,
  or is added to the terminal-only set (`TERMINAL_BASELINE`), which may only shrink.
- Interactive flows (sign-in prompts, forms, confirmations) go through a frontend-neutral
  interface such as `oauth::Interaction`, so the RPC server can answer them with events and a
  reply method instead of a terminal.
- Out-of-process Rust frontends use `crates/dial-client`, which knows only the wire protocol.
  Embedding engine crates directly is possible but unversioned (see
  [client contracts](docs/client-contracts.md)).

Recovery semantics (no replay cursor, no exactly-once retry, outcome unknown after a lost
connection) are part of the protocol contract; `dial-client` reports them rather than hiding them.

## Invariants

- `agent::outcome::completion` owns one state-based decision for plain replies and `finish`.
  Execution obligations and current evidence, not candidate phrasing or repetition, determine
  acceptance. The instruction-scoped recovery budget survives inner-loop reentry.
  Open execution steps refuse `completed` and `answered` on every route; accepted text never closes
  them (only `todo` does). A plain reply that asks the user to decide is nudged once toward
  `finish(outcome=needs_input)` when `finish` is offered, and accepted as `needs_input` after that.
  Check failures not introduced by the turn (unavailable environment, denied approval, timeout,
  unchanged baseline failure, or a failure the request only asked to diagnose) are accepted with
  disclosed gaps (`verify/checks.rs::disclosed_failure`). Optional follow-ups remain separate.
- `agent::behavior` owns interventions on how the agent works. A capability denial in an otherwise
  deliverable plain draft can trigger a catalog reminder, not an outcome blocker. Session review
  keeps its saved session-wide observations and recent trigger window; tool recovery and research
  pacing use their own limits. None changes check receipts, tool admission or approvals.
- Default tool exposure selects a stable core under a serialized byte budget (36 KiB on hosted
  routes, which adds `bg`, repository `git`, `task`, `message` and `ask`; 12 KiB on lean/local
  routes, where `read`, `grep` and `glob` omit per-argument descriptions). Only explicit tool
  loading (`tool_load`, or `tool_search` with `names` or `load: true`) adds specialist schemas.
  `Agent::wire_tool_surface` is the only producer of per-request tool-offer marks and runs after
  accounting and compaction; `llm::tool_offer` turns them into each wire's form (Anthropic
  `defer_loading` plus `tool_reference` results, Responses `allowed_tools`, or the plain callable
  set). Admission (`turn.names` and the offer schemas) stays authoritative, history contracts are
  checked against `tool_offer::callable`, and loading never grants permission. System policy does not enumerate
  the changing offer. Explicit harnesses and legacy opt-out configurations retain their contracts.

- Every compaction method-choice site resolves native capability through
  `compact::compaction::native_capability`/`native_supported` where the backend is known;
  speculation receives it as `SpeculationContext::native_supported`.
- On preserved-thinking models, sent history is append-only: `window::projection::sent_history_policy`
  disables rewriting of sent turns, and `window::sent_notes` records request notes on reply and
  re-sends them in place; compaction starts a new epoch and unbinds retained thinking.

- The session owns the active branch and execution tree. Conversation records are immutable;
  in-flight assistant, reasoning, tool and worker nodes have shared mutable result bodies.
  `crates/dial-agent/src/agent/ui/state_ui.rs` reduces execution callbacks into these bodies before notifying views.
  The terminal binds to the bodies, RPC projects revisioned updates, and request/tool boundaries
  journal initial running and settled snapshots as `runtime` records in the existing branch-aware JSONL file; incremental stream-journal frames retain intervening revisions for recovery. Without an incremental journal, each changed snapshot remains persisted.
  Recovery marks unfinished nodes interrupted; rewind and fork restore only the active branch.
  These records never become provider chat roles. Structured tool data stays separate from its
  model-facing text, so protocol clients do not reconstruct objects from rendered summaries.
  Persistence candidates are tracked by dirty node ID, not discovered by locking every historical
  body. Mutations mark the ID under the body lock; journal acknowledgement clears it only when the
  acknowledged snapshot matches the live body, including its content. Stale acknowledgements cannot
  clear newer changes or replaced bodies, and failed session writes remain pending.
- Ambient codebase retrieval re-hashes selected, walker-admitted source candidates within shared
  byte, file and time bounds. A matched finding additionally requires a fresh whole-scope snapshot
  with dependency, neighbourhood and inventory coverage; that snapshot is built lazily once per
  retrieval, not reused across calls. Partial coverage never certifies a finding. Explicit recall
  retains its complete bounded scan, and candidate validation never trusts only mtime or size.
- Child configuration follows `Config::for_role`: inherit parent controls and model profile unless
  an explicit role assignment overrides them. Automatic steering/adaptation remain main-agent
  controls. Child permissions still use the parent policy; inheritance does not grant permissions.
- Transcript rows are cached by body revision, width, theme and display settings. Stable terminal
  rows reuse their encoding; changed rows are encoded once into one synchronized frame write.
  Resize, scrollback commits and image placement force a full repaint. Git status and per-file
  numstat queries run on cache workers, outside rendering.

- `dial-tools::tools::surface::resources` owns trusted lexical resource declarations, confined
  resolution and conflicts. Parent and child controllers share the prefix planner in
  `agent::run::dependency_dispatch`; runtime policy and computed-effect authorization remain
  with each controller. Native preparation can overlap; transactional commits retain the shared
  workspace lock. Recorded-call analysis invokes that planner without executing tools.
- Tool execution always passes through schemas, approvals, workspace confinement and the
  checkpoint observer: schema validation (`crates/dial-agent/src/agent/verify/repair_cycle/repair.rs`, `call_form_error`) precedes approval
  (`crates/dial-agent/src/agent/run/dispatch.rs`, `dispatch_inner` → `crates/dial-agent/src/agent/safety/approval.rs`), and confinement and checkpointing
  run in `crates/dial-tools/src/tools/mod.rs` and `crates/dial-tools/src/tools/exec/sandbox.rs`.
- Shell confinement is platform-owned: macOS retains `sandbox-exec`; Linux/WSL2 uses
  bubblewrap namespaces (`crates/dial-tools/src/tools/exec/sandbox/linux.rs`). Linux exposes only the system
  runtime, workspace and explicit extra-write directories. Nested private storage is
  excluded from native tools and sandboxed commands, allowing a containing workspace
  such as HOME. Linux masks existing private paths after writable mounts; missing
  denied paths beneath writable roots still fail closed rather than creating host
  directories. Unsafe runtime overlaps and enabled WSL Windows interop are refused.
  Both backends fail closed after real enforcement probes. There is no implicit unsandboxed
  fallback, and approvals never grant one; the only unsandboxed mode is an explicit operator
  opt-out (`Workspace::without_sandbox`), a separate trust mode rather than an approval. MLX remains
  macOS/Apple Silicon only; Linux/WSL2 uses hosted or OpenAI-compatible providers.
- Every completed live edit turn, including text-only completion, surfaces a bounded checkpoint diff; shell and approval-requiring extension calls are tracked as uncheckpointed and require staged/unstaged Git review (`crates/dial-agent/src/agent/mod.rs`, `crates/dial-storage/src/storage/lifecycle/checkpoint.rs`).
- Failed focused checks remain named repair obligations and are re-run alongside checks selected from new changed files; project-aware mappings use Python, Rust, Go and JavaScript test metadata (`crates/dial-agent/src/agent/verify/verification.rs`, `crates/dial-agent/src/agent/mod.rs`).
- Finalization is reentered after stop-hook continuations, so later edits cannot bypass focused verification. Repairs and hooks share the original turn budget and retain separate bounded retry counts. Rejected completion reports keep a clearly labeled candidate work summary alongside the actual failure, blocker or interruption.
- A learned adapter is used only after it passes the evaluation gate; admission and rollback
  invalidate task routes (`crates/dial-training/src/gate.rs`, `crates/dial-agent/src/learn/runtime/profiles.rs`).
- Weight candidates are likelihood-screened on validation targets before rollout evaluation;
  screening can reject, never admit. Exact rank-concatenated adapter mixtures and closed-form
  steering adapters use the same admission, integrity checks and warm-start path as trained LoRA.
- Reasoning is retained only on the final harvested assistant target; training and scoring use
  one template renderer and target mask. Verified live-task examples are advisory user-message
  context, excluded from hermetic evaluation and stripped of historical argument values.
- Training yields compute to foreground coding at a step boundary (`crates/dial-agent/src/learn/runtime/compute.rs`).
- Dial-owned MLX-LM decoding is constrained only inside tool-call spans of the supported
  parser formats (`json_tools`, `gemma4`, `function_gemma`, `glm47`, `mistral`; see
  `runtimes/python/dial_tool_grammar.py`); it never alters free text or thinking, falls back to
  unconstrained sampling at a dead end, and does not replace Rust-side argument validation.
- Per-project state and secrets live outside the editable workspace (`crates/dial-llm/src/config/paths.rs`).

## Checks

```sh
cargo fmt --check
cargo build --locked --all-targets
cargo test --locked --workspace
```

Fast loops (the lib and the integration suite are separate test binaries):

```sh
make test-module MOD=llm::provider   # cargo test --locked --workspace --lib llm::provider
make test-integration                # cargo test --locked -p dial --test integration
make test-nextest                    # cargo-nextest, no retries, hung-test timeouts (.config/nextest.toml)
```

Discoverable check tiers (portable checks never download models):

```sh
make test-rust              # Rust tests; TEST_PROFILE selects dev or ci
make test-python            # Python contracts; reports optional MLX skips
make test-bench-offline      # offline benchmark graders and reporting
make test-smoke DIAL=target/debug/dial  # existing artifact and scripted recovery fixtures
make test-mlx               # optional Apple-Silicon MLX checks; explicitly skips if unavailable
```

`test-smoke` does not build its binary. `PYTHON` selects an already-provisioned interpreter;
the targets do not install packages. CI uses the same Python, grader and smoke entry points.
Portable Python coverage is not evidence that hardware-dependent MLX paths passed.

Lib tests report timings with `RUSTC_BOOTSTRAP=1 target/debug/deps/<crate>-<hash> -Z unstable-options --report-time` (for example `dial_agent`).

## Runtime ownership

- `crates/dial-agent/src/agent/run/turn/step.rs` is the one agent loop. It owns phase order and every decision about a refused, truncated, malformed or empty reply. A worker is an `Agent` with a `Grant` (`workers/child/run.rs`) that runs the same turn: the grant limits its tools, and its owner answers approvals through the worker's `Ui`. `run/engine.rs` holds the recovery and execution-guard state it drives.
- `crates/dial-agent/src/agent/modes/lifecycle.rs` records dispatched tool evidence for the parent's goal mode; workers keep their assignment policy in the worker adapter.
- `crates/dial-core/src/runtime/execution.rs` defines terminal status, effect certainty and committed paths. Tool payload and display text never authorize or reconstruct those facts. The shared tool boundary retains uncertainty through nested error handling, including a transaction whose rollback could not settle every path.
- `crates/dial-core/src/runtime/evidence.rs` owns bounded versioned evidence, source snapshots, coverage and explicit uncertain clock metadata. `dial-storage::storage::artifact` retains authenticated manifests/representations under the existing lifecycle; pack, relocation and GC expand bounded manifest dependencies. `dial-tools::tools::knowledge::evidence` owns authorized capture/freshness and retained inspection/comparison/refinement. Media readers and approved monitor matches retain citations. These payloads never change execution authority, approvals, wake eligibility or verification credit.
- `crates/dial-core/src/runtime/cancellation.rs` separates session termination, turn interruption, inference/read/background scopes and mutation commitment. Atomic commits settle before interruption is reported; uncertain effects never imply rollback.
- `crates/dial-core/src/runtime/stream_journal.rs` appends incremental runtime observations before publication. A body updates its observable state only after the journal accepts the change; write failure stops both callback publication and polling-visible changes. Session recovery overlays newer frames only on their active branch, marks open bodies interrupted, and never projects partial tool arguments as executable calls. Final snapshots live in the main journal. Session relocation, deletion and archiving handle both files.
- `crates/dial-agent/src/agent/run/dispatch.rs` publishes shared-call completion and timing by call ID as each worker finishes; role adapters retain original-order provider conversation settlement.
- `crates/dial-ui/src/ui/widgets/input/pump.rs` owns terminal reads. `crates/dial-ui/src/ui/terminal/term/output.rs` owns bounded FIFO output and control-sequence ordering. Frame admission is nonblocking; terminal diff/history state commits only on acceptance, and handoffs drain before ownership changes.
- `crates/dial-app/src/app/shell/views/frame_pacing.rs` owns adaptive repaint cadence and bounded stall diagnostics. `crates/dial-ui/src/ui/views/transcript.rs` owns budgeted retirement, released render caches, replay and grapheme-safe reveal; presentation never dispatches partial tool arguments.
- `crates/dial-app/src/app/side.rs` owns tools-free side requests over immutable turn context. `crates/dial-storage/src/storage/content/side_thread.rs` owns private thread history and live-prefix checkpoints; recovering a pending answer marks it interrupted, never reissues inference. Explicit promotion forks saved ancestry into a full sibling without changing the main branch.
- `crates/dial-agent/src/agent/workers/live_tasks/pool.rs` owns in-memory bounded pool queues and retained logical slots. Each item keeps its own launch context; incompatible configuration invalidates reuse. Worker settings in `live_tasks/control.rs` are revisioned per worker and applied only at request boundaries.
- `crates/dial-app/src/app/restore.rs` restores the parent conversation before eligible interrupted workers through the ordinary validated resume path. Startup acquires the live control handle before a foreground turn; worker projection correlates job IDs with their current runtime-node incarnation.
- `crates/dial-llm/src/llm/model_meta/identity.rs` owns scoped declarative identity selectors. Loop detection, Devin payload selection and Cloud Code Claude labeling retain their distinct prior matching semantics; a family fact for one axis is not authority for another.
- `crates/dial-llm/src/config/schema.rs` owns shared settings metadata. Defaults come from `Config::default`; model-dependent output bounds use the selected profile. UI and CLI consume the same declaration. Cross-field and provider constraints remain in configuration validation.
- `dial-storage::storage::snapcompact` owns bounded, versioned layer sources and linked retrieval. `agent::compact::snapcompact` owns native rasterization and colored compositing; its `views` module applies route billing and request-only retirement. The public `memory` session action routes to the internal `session_search` owner in parent and child dispatch. Overlay-only workers do not gain raw journal access. Exact recovery uses retained sources, never inversion of blended pixels; canonical journal messages are not retired.
- `crates/dial-llm/src/config/model_sections/selection.rs` owns model-selection setting changes shared by setup and interactive controllers. Preparation validates the explicit candidate before selection is published; presentation never reconstructs configuration precedence.
- Embedding setup uses the same model-selection writer as other role pickers. Switching to a
  local role clears stale remote endpoint/auth fields without clearing explicit embedding overrides.
- `crates/dial-llm/src/llm/model_meta/download.rs` owns inference acquisition and quantization planning. Callers supply cancellation and progress; cached discovery does not fetch weights.
- `crates/dial-core/src/platform/atomic.rs` owns publication mechanics with distinct private-state, workspace-replacement and mode-preserving policies. Ownership/link checks and platform durability constraints are not interchangeable.
- Configuration owns its own types, defaults and persistence (`crates/dial-llm/src/config/settings_store.rs`, `crates/dial-llm/src/config/paths.rs`, and the per-domain modules under `crates/dial-llm/src/config/`). Feature modules consume configuration; configuration never imports agent, tools, storage or app code.
  The schema also owns paired-setting relationships. Named domain groups assemble the registry;
  regression tests pin observable order and reject duplicate or omitted groups. UI owns staging,
  while the application publishes the exact reviewed transaction.
- `runtime::execution::Capture` assigns process-local native invocation identities and parent
  links. Internal settlement receipts are skipped by serialization and cannot be supplied through
  tool payloads. The agent settles committed mutations before verification, while containing eval
  cells preserve nested effect facts without counting settled callback writes twice. Existing
  durable runtime nodes own restart recovery; ephemeral invocation IDs never authorize replay.
- CI records runtime-journal overhead and markdown/terminal encoding p95 without imposing a host-dependent speed threshold.
- RPC has one state projector for worker and cached queries. Typed notices expose their lane;
  ACP preserves source metadata in `_meta.dial` without requiring clients to change text handling.
- Session relocation, archive and deletion include the main journal, incremental stream journal and optional side-thread file. Failed destination cleanup removes only artifacts that operation created; source retirement follows successful destination publication and reopen.
- Steering import, evaluation, automatic creation and promotion share per-vector mutation leases.
  Promotion holds both pending and active leases before checking state and uses the same admission
  gate as runtime loading; `--replace` never bypasses evaluation or a busy lease.

## Cross-surface review scope

The cross-system review follows ownership and shared contracts rather than requiring a rewrite
of each feature. The reviewed areas and resulting decisions are:

| Area | Design decision |
| --- | --- |
| Parent/child agent loop, recovery and tool dispatch | Retain shared lifecycle, execution-effect and cancellation owners; do not add a second orchestration pipeline. |
| Model configuration, setup and settings surfaces | Route embedding-role changes through the canonical selection writer; preserve explicit overrides and open-choice settings. |
| Benchmarks and worker isolation | Share source copying and exclusion policy outside benchmark ownership; keep private dependency materialization semantics separate. |
| Terminal, print CLI, RPC and ACP | Keep adapters over shared events; add independent terminal I/O, bounded rendering, draft-safe dialogs and native transcript navigation without moving execution authority into presentation. |
| Session persistence and runtime streams | Preserve writer leases; native interactive contention creates an independent sibling, while ACP exact resume refuses contention. Move/archive/delete associated side history and distinguish definite publication failure from uncertain durability before rollback. |
| Side conversations and worker controls | Freeze side context without borrowing the running agent; persist streamed prefixes. Keep worker editors and model revisions local, and restore only safely acknowledged starts. |
| Steering, import and automatic improvement | Share mutation leases and admission checks rather than duplicating weaker promotion gates. |
| Provider acquisition and optional learning | Retain acquisition ownership; centralize existing identity policy without changing its scope or running downloads/training. |
| Background execution | Long `eval` cells and named shells hand off through the existing bash adopter into the `bg` table; handed-off cells refuse host callbacks and busy names/runtimes refuse new work. |
| Media and remote reads | `read` keeps one dispatch path: hooks and approval run before vision questions; URL reads reuse the guarded web fetch client; archive formats share one admission walk with entry, size and decode limits. |
| Portable sessions | Packing is versioned and hash-verified; unpack never overwrites and refuses traversal, links and newer schemas. A global transfer ledger makes native interactive resume of a moved-away source fork; exact ACP resume refuses it. |
| Provider resilience | Cache-field refusals narrow a per-endpoint latch; cache warming runs on its own client and folds replay cost into session usage; OAuth accounts share one store and rotate like the API-key pool. |
| Consultation and host integration | `seance` is a read-only worker over stored transcripts; RPC host tools and URI schemes are ordinary tools subject to approval and reset on session switch. |

Verification includes the workspace build and Rust suite, Clippy with `-D warnings`, and real-PTY
scripted-provider probes for streaming controls, worker restoration, navigation, writer
contention and side-session lifecycle.
These checks are not certification of every platform or feature: native Windows ProjFS, Linux
overlay mounts, real provider inference, training and third-party client rendering were not exercised.
ACP metadata preservation does not establish client-side output replacement.

No matched wall-clock, allocation, provider-cache-hit or real-model-success improvement is claimed.
Bounded queues, render budgets and shared ownership establish concrete invariants; comparative
performance and model-quality claims still require matched measurements.
