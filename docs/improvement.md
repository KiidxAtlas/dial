# Optional learning and harness improvement

Coding and learning have separate lifecycles. Normal terminal, print, RPC and ACP launches use configured model/harness settings and do not approve training examples, apply learned versions, start automatic learned-skill capture, generate project-learning summaries, run startup model evaluations, monitor learning adapters, or queue improvement at startup/exit.

Durable ordinary sessions retain bounded request/target observations for later explicit session teaching, including hosted source models; retention alone never starts training. Legacy automatic-learning preferences remain on disk and cannot opt a coding session back into this work. **Teach this model**, below, additionally records local live trajectories and serves admitted versions.

## Teach this model

Turn on `/settings` → Model → Learning → **Teach this model** (`[improve] teach = true`) to let a local
model learn from the work you do with it. It applies to Dial's MLX runtime and to OpenAI-compatible
servers on this machine or your network (Ollama, LM Studio); hosted models are not training targets.
Hosted sessions can still supply source examples through explicit session teaching below. While it is on, coding sessions with that local model:

- record each turn in the model's learning database, and
- run on the model's latest admitted version: its harness changes and, for MLX models, its LoRA adapter.

A recorded turn becomes a training example only once it is approved. Dial approves a turn when:

| Signal | Recorded as |
|---|---|
| You commit the turn's changes exactly as it left them (any commit tool; checked when the next turn starts, after a turn and on `/improve`) | good (`git:commit`) |
| You press **Alt+Up** (`app.turn.rateGood`) after the turn | good (`user:rating`) |
| Its configured behavioral checks all pass at the latest native/shell/extension effect revision, with no open progress obligations or missing required visual evidence | good (`checks:behavioral`) |
| You press **Alt+Down** (`app.turn.rateBad`) | bad (`user:rating`) |
| You run `/undo` | bad (`user:undo`) |

Your own verdict always wins: a commit never overwrites a rating, an undo rejection, or a saved
historical user verdict. A later turn rating replaces an earlier signal. Files you edit by hand
before committing change the content, so a corrected turn is not credited. Dial watches the last
eight turns that changed files in the project root; changes in added directories are not tracked.
Turns that do not change files need a positive rating or passing behavioral checks to count.
Training still waits for the training threshold, the larger of
`improve.lora_min_examples` and `training.batch_size` (24 by default), approved examples and
runs only when you ask (`/improve train` or `/improve cycle`); a new version serves only after it
passes the evaluation gate. `/improve` shows how many approved turns are recorded. After a local-model
turn, Dial posts a short note at three quarters of the threshold and again when it is reached, at
most twice per session.

### Teach B from a successful session with A

1. Enable `[training] retain_session_requests=true` before work you intend to teach from, then do useful work with model A, local or hosted. The transcript stays in the same session when you switch models.
2. Select your trainable local model B with `/switch`, then run `/improve session` to approve the active session branch for B. Alternatively, `/improve session <model-selector>` names B without changing your coding model. Selectors use the same provider/model or configured-profile resolution as `/switch`.
3. Dial retains source session, turn and provider/model identities, and imports approved source snapshots into B's learning store—not into B's measured performance history. Reopening with `/resume` or `/sessions`, or approving an inherited fork again, does not duplicate those source turns. Existing lower source scores are preserved; an unavailable referenced source store is reported rather than silently treated as approval.
4. The existing curator selects bounded successful assistant targets with their recorded request context and tool schemas. It deduplicates, strips foreign-model reasoning, rejects malformed/oversize records and sealed-evaluation prompts, and keeps related prompts/trajectories together in train or validation. Explicit session approvals do not require `training.learn_from`, and are not limited by the automatic sibling-model mixing percentage.
5. With Enabled and training on, the command queues background curation, training and evaluation for **B**; it no longer uses turn count as a proxy for training-record readiness. B's model-default dataset paths and adapter history are isolated from A's; explicitly configured shared dataset paths remain shared.

   The LoRA still requires supported local MLX weights, sufficient curated training data, a separate validation split, available compute/budget and a passing evaluation gate before activation. The background job reports insufficient data without training. A source session stays entirely on one side of the split, so one session alone cannot supply both training and validation.

   Merely completing a training run does not establish improved quality.

Request retention is opt-in (off by default) and bounded to the latest eight eligible request/target snapshots and 1 MiB per turn, in the private session journal. Failed, incomplete, interrupted, ephemeral and hermetic turns do not supply these ordinary-session records. Observations stay out of provider conversation history and do not authorize training until you approve the session.

They can contain the same private code and text as the conversation; do not approve material you are not allowed to use for training. Source attribution is not a claim that Dial can predict which example will improve B most.

Version 3 records reference a session-scoped dictionary that stores each exact schema array once by its wire-content hash. Forks retain the dictionary; the importer expands references losslessly and still accepts historical expanded v1 and per-turn dictionary v2 records. Each request snapshot records the conversation in the message layout the route actually sent. On loopback Chat Completions endpoints that is one merged initial system message rather than separate system blocks, so a snapshot matches the request the model saw.

Older sessions without retained snapshots can still approve saved local trajectories in the selected model's own store. A transcript alone cannot reconstruct the exact historical requests/tool schemas for cross-model teaching; missing snapshots are not fabricated. Running the command again imports only newly retained source turns. Like existing harvested data, exported datasets and admitted training snapshots are not automatically retracted by later ratings.

Run `dial improve status` to inspect learning, `dial improve cycle` for an explicit gated cycle, or `dial improve train` for explicit training. Inside the terminal, bare `/improve` opens a panel with Status, Jobs, Versions and Setup tabs: Tab and Shift+Tab switch tabs, Up and Down select, Enter acts and Esc closes. Stopping a job and rolling back a version ask for Enter first. `/improve status` prints the same facts as text. `/improve settings` and `/improve models` open the learning controls.

`/improve jobs`, `/improve status` and `/improve stop <state_id>` run at once even while a turn is running. A bare `/improve stop` lists the running job ids instead of guessing one. `/improve versions` and `/improve tasks` print one line per item; `/improve versions` marks the live version.

`/improve rollback [version]` makes the previous version (the parent of the live one) live again after a confirmation, with the same checks as `dial improve rollback`; a version other than that parent is refused. `/improve cycle` and `/improve train` start in the background and post one note when they finish. These operations retain compute, power, budget and evaluation gates.

Learning workers yield to coding at their existing safe handoff boundaries.

**Enabled is the switch that gates starting work.** `/improve cycle`, `/improve train`, `/improve session` (when it would train) and the panel's start action refuse while Enabled (`[improve] enabled`, in `/improve settings`) is off, and say so. `/improve enable` and `/improve disable` pause or resume a model's scheduling but do not change Enabled.

Existing verified trajectories remain available to the explicit learning pipeline. Ordinary coding transcripts stay in the session journal for resume and review; exact request snapshots are saved only when explicitly enabled, and still require approval before teaching. To evaluate task/model performance, run the explicit benchmark and improvement tools.

### Training from Dial Desktop

Open a project and choose **Settings → Models → LoRA training**. Choose the local checkpoint to adapt; this does not switch the chat model. The page shows the detected format (`MLX / Safetensors`, `GGUF`, or `EXL3`), active backend (`mlx` on Apple Silicon or `peft` via PyTorch/CUDA/CPU elsewhere), inline hyperparameter controls (fine-tune type LoRA/DoRA, target modules, rank, iterations, gradient accumulation, learning rate, cosine/constant schedule, optimizer, gradient checkpointing, training window, and gate mode), live training progress, and export/deploy workflows. Review the data requirements, optionally approve the current session, then start training. Approval and starting a job are separate confirmations. The worker keeps running when Settings closes. Reopen the page and select the same base to inspect the outcome or request a stop. Stopping also pauses scheduling for that base until resumed. The page also shows the latest evaluation scores and offers **Roll back** when the live version has a previous one. Rolling back asks first and is refused while a job runs or if the live version changed since you reviewed it.

- **MLX / Safetensors**: Trains directly via MLX on Apple Silicon or PyTorch/PEFT (`training.backend = "auto" | "peft"`) on Linux/Windows/CUDA. Admitted MLX adapters serve natively; exported PEFT adapters also serve with ExLlamaV3/TabbyAPI or vLLM.
- **GGUF**: GGUF weights cannot be trained in place. Choose **Prepare training weights** (available in Desktop and via `dial improve prepare-gguf`) to dequantize a `.gguf` file into a new FP16 safetensors checkpoint without modifying the original. Train on that checkpoint, then export either a **GGUF LoRA** (`llama-server --lora`, built-in GGUF v3 writer) or a **Fused GGUF** (fuse + `convert_hf_to_gguf.py` + optional `llama-quantize`).
- **EXL3**: Dial detects EXL3 checkpoints (`quant_method: "exl3"` / `exl3_config`) and serves them via an external ExLlamaV3/TabbyAPI server (`DIAL_EXL3_SERVER` or PATH, Linux/Windows NVIDIA CUDA only; refused on macOS). Train on the matching unquantized HuggingFace safetensors base checkpoint, then export a **PEFT LoRA** (`--lora-dir`) or quantize a fused checkpoint to **EXL3** (`dial improve export-exl3 --bpw 4.0`, requires NVIDIA CUDA + `exllamav3`).
### Review-only lessons from recurring failures

An explicit improvement cycle also records lesson proposals when the same closed failure category
recurs across at least two distinct recorded trajectories. Current categories cover semantic
validation, configuration precedence and negative search. These are suggestions inferred from
recorded events, not verified diagnoses or evidence that a new rule will improve performance.
`/improve status` and the Status panel show the proposed lesson with its trajectory references.
The cycle report records the proposal step. Storage reuses the learning database, deduplicates by
category, and bounds candidates and references; proposal records contain fixed summaries and IDs,
not copied prompts or code. It adds no inference request.

Proposals remain **review required**, never active guidance. Review the linked trajectories before
manually adopting a project rule or proposing a harness change through the existing evaluation and
admission pipeline. Dial does not automatically edit `AGENTS.md` or `CLAUDE.md`, activate these
lessons, or create a separate `progress.md` ledger. Ordinary sessions without recorded learning
trajectories do not silently become training data to supply these proposals.

## What a cycle does

`/improve jobs` shows each model's worker status and log alongside the shared compute lock.
`/improve stop <state_id>` requests a safe stop for the model ID shown there (the panel asks for Enter first). Updated training
subprocesses cancel promptly; inference/evaluation finishes its current case before stopping.
A stop also pauses future cycles until `dial improve enable` is run for that model. Workers
started with older binaries cannot acknowledge stop requests; the result explicitly reports this.
A recorded `running` state with `control_busy: false` is stale, not evidence of active training.
Compute is held shared by interactive sessions and exclusively by one background job or capability verification at a time.

`/improve` shows the remaining cycle and LoRA cooldowns separately, new-turn prerequisites,
the active stage and elapsed cycle time. The learning views show stage progress
(including self-play task and evaluation-check counts). LoRA training reports its planned iteration
count while waiting for the worker; it does not yet stream per-iteration progress or predict a finish
time. Eligibility also depends on verified training data, so an elapsed cooldown is not a training ETA.

1. **Observe and monitor explicit evaluations.** Keep evaluation tool events, repaired calls and completed evaluation conversations. The event-feature logistic probe ranks risky steps when enough externally scored trajectories exist and its held-out AUC is informative; predicted risk remains separate from ground-truth scores.

   Historical learning-enabled trajectories retain their human verdicts and undo rejections; normal coding journals do not create new learning trajectories. A turn that ends cleanly after its last edit, with every behavioral check run in that turn passing, is recorded automatically as `checks:behavioral` score 100; a later turn rating or `/undo` replaces it.

   `/improve` shows previously recorded verified turns and explicit evaluation results. Shell exit codes alone are telemetry, not task-success labels.
2. **Practice with external checks.** Run 24 generated file-editing, scripting, search and structured-data tasks in disposable, strictly sandboxed workspaces. Files, JSON values, answers and command results are checked deterministically. Later cycles prioritize train families with low verified pass rates, high risk scores or recent tool-error categories; gate/anchor families never enter self-play.
3. **Build training data.** Harvest successful verifier-scored trajectories plus schema-invalid tool attempts that were later corrected and executed without error. A bounded preference pair keeps the malformed assistant response as rejected and the verified correction as chosen; other raw failures are not preference labels. Conversations remain in one train/validation split, and held-out prompts are excluded. `learn_from_sessions = false` excludes future harvesting of live conversations and repairs.
   Reasoning models retain `reasoning_content` on the final assistant target, not earlier turns. The worker uses the model's native reasoning template when available, otherwise its thinking markers; models without either omit that field. Training, preference scoring and likelihood screening share the same token boundary and target mask.
   Canonical inference/training messages omit harness-only metadata such as durable undo checkpoint links.
   Those links remain in the session journal for undo; strict message validation still rejects unsupported fields.
4. **Train locally.** An isolated feedback-model invocation proposes harness changes. Bounded mutations explore prompts, notes, tool selection, temperature, step budgets and edit mode. For supported local checkpoints (MLX on Apple Silicon, PyTorch/PEFT elsewhere), LoRA or DoRA (`training.fine_tune_type = "lora" | "dora"`) targets all linear projections by default (`training.target_modules = "all-linear"`; also `"attention"`, `"q_proj"`, or an explicit module list) using AdamW, cosine LR warmup (`training.lr_schedule = "cosine"`, `warmup_ratio = 0.1`), gradient checkpointing (`grad_checkpoint = true`), gradient accumulation (`grad_accumulation_steps = 4`), rank 16, scale 20, and 100 iterations by default. Incremental runs resume from the active adapter on up to `training.max_train_examples` (256) new verified records plus `training.max_replay_examples` (64) replay records, with validation capped at `training.max_valid_examples` (128). A small reference-free preference pass adds chosen SFT loss plus a 0.1-weighted pairwise logistic ranking loss on repair pairs. The base model stays frozen; rejected candidates do not advance the training watermark.
5. **Validate before activation.** Evaluate against fresh primary and general tasks, plus a frozen anchor suite. The primary (`tools`) suite is adaptive per model within a cycle: the baseline is scored at tier 0, and if it passes at least 90% of its cases (integer arithmetic, so 89.9% stays and 90.0% advances), the suite escalates to tier 1 and the baseline is scored again, then to tier 2 (the cap).

   The candidate runs on the final tier against the same baseline. Tier 1 adds five gate-only hard families (`refactor_behavior`, `search_then_edit`, `config_chain`, `bugfix_tests`, `multi_file_chain`) to the gate slots; tier 2 draws only from those hard families. Tier 0 excludes them, so its mixture is unchanged. The chosen tier is recorded on the `tools` score in the admission report.

   Escalation is not persisted across cycles and applies only to auto-generated suites; manual `[gate]` suites are not tiered. Admission requires primary improvement, enough paired wins, and an exact one-sided sign test on the primary suite (its level is `alpha` divided by the cycle's candidate count; at least `ceil(log(alpha)/log(1/2))` discordant pairs are needed, four at alpha 0.1, so smaller suites cannot pass).

   Guard suites (every non-primary suite) are judged statistically in automatic cycles: a guard is rejected as **Regressed** when its point drop exceeds the tolerance (one percentage point), and as **Unproven** when the point drop passes but a one-sided upper bound on the drop does not.

   The bound uses Clopper-Pearson limits on the discordant paired cases (the discordance rate and the share of discordant cases favouring the baseline, each at half the guard level; the guard level is `alpha` divided by the candidate and guard counts).

   Consequence, stated plainly: a guard with no discordant cases only bounds the drop by the discordance rate, so a clean guard needs about 300 to 440 paired cases to show a one-point tolerance at the default alpha (299 with one guard suite, 408 with three, 437 with four).

   With the default generated guard sizes (about 20 cases) **strict** automatic guard bounds block admission until guard suites are much larger or the tolerance is raised. Configure `[improve] gate_mode`: `"auto"` (default) uses practical point-regression guards on explicit `dial improve train` / Desktop runs (still requiring primary statistical significance and rejecting any guard drop exceeding `max_regression`) while keeping strict Clopper-Pearson bounds for unattended automatic cycles; `"practical"` applies practical guard checks everywhere; `"strict"` enforces Clopper-Pearson guard bounds everywhere. Nothing here proves zero regression: a zero tolerance can never be shown from finite samples. Manual `[gate]` suites keep the legacy point rule (`alpha` = 1, documented and unchanged). Retry-excluded pairs are removed from both sides and never counted as losses.

   The anchor also limits cumulative drift from the original version, compared on the anchor cases the candidate was actually scored on. Private case contents and failed evaluator details never go to the feedback model.
6. **Serve or reject.** At most one candidate is admitted per cycle, with an atomic SQLite baseline check. Rejected candidates never become active. New turns pick up admitted versions; adapter changes restart the local server. The live monitor is observational.

   It compares only task-matched prompts (the same prompt text, with the same explicit score source class, on the active version and its parent), using explicit user verdicts and passing behavioral checks; commits, verifier outcomes, self-play and errored or unfinished turns never count. Retries of one prompt are averaged into a single matched prompt, not independent samples.

   Below `monitor_min_turns` matched prompts it records insufficient evidence. Above that, a one-sided lower bound on the net share of matched prompts that got worse (Clopper-Pearson, alpha spent per new look so repeated checks stay valid, with no look counted for unchanged data) is recorded as an observed, unconfirmed regression.

   It **never rolls back automatically**: an identical prompt does not prove the same code, context or tests, and no anchored corroboration exists for live data yet. Use `dial improve rollback` after reviewing `last_monitor`.

LoRA is enabled by default and requires a supported checkpoint, **24 examples** in the bounded delta/replay batch, a nonempty validation split and a **6-hour training interval**. Training defaults to **100 iterations** (all-linear, rank 16, AdamW + cosine warmup, gradient checkpointing, grad accumulation 4). Both automatic cycles and explicit `dial improve train` runs apply likelihood pre-screening and adapter soup before the sealed gate. A candidate must still pass the full sealed gate before activation. Data-poor cycles can still evaluate harness changes; no gain is guaranteed.

**Gate measurement under infrastructure failure.** Each gate case is measured as a baseline/candidate pair. A transient provider or transport failure (rate limit, 5xx, timeout, lost connection, model load failure) is retried twice, after 2 s and 8 s.

If it persists, the whole pair is excluded from both versions, so they are always compared on the same cases; the admission reason records how many pairs were excluded and the failure category (never prompts or output). Failures caused by the model's own output (thinking loops, rejected tool-call JSON, context overflow) still count as unsolved for the candidate.

Operator stops, budgets, authentication or quota errors, and unrecognized failures abort the evaluation as before. If more than 20% of a private suite is excluded, the evaluation does not complete and nothing is admitted. The cumulative-drift anchor is never cached from a partial measurement: if it cannot be measured, the candidate is rejected for that cycle and retried later.

Evaluation attempts use one shared typed cache: measured solved/unsolved cases and model failures
are retained for both gate follow-up comparisons and model profiles. Infrastructure exclusions are
not cached, preserving the gate's bounded retry policy. A model failure remains an unsolved case
in curriculum denominators; any infrastructure exclusion holds the current tier rather than
promoting on a smaller surviving sample. Baseline/candidate profiles use the same available paired
population. Model-failure cost is unknown, not zero: profiles disclose unmeasured pairs, and workflow
cost/latency admission fails closed when any included pair lacks measurements. LoRA capacity
decisions use a typed gate outcome, not text matching on its displayed reason. Live monitoring no longer compares unpaired means, and it no longer rolls back on its own; matched-prompt observations are diagnostic only. Admission statistics are not a guarantee against model noise or against the gate's finite, generated samples.

**Feedback proposals.** The Feedback-Agent uses the `coach` role (assigned in /roles). Its reply is parsed leniently: repaired JSON of the whole reply, then the outermost JSON object in it. If that fails, it gets exactly one stricter retry asking for only the JSON object. If no proposal can be recovered, the cycle falls back to deterministic mutations and records `feedback_agent_failed`.

## Fast weight candidates without long training runs

Local MLX cycles can construct and filter weight candidates without running gradient descent:

- **Steering search:** extract contrast directions at roughly 25/40/50/60/75% of model depth and compare five strengths using four-fold held-out chosen/rejected likelihood margins. Strength is scaled by the contrast magnitude rather than fixed at 0.5. The selected vector still needs the existing response-contract admission check.
- **Closed-form adapter:** fit a rank-1 LoRA by ridge least squares to approximate an admitted steering vector. Narrow dense MLP output projections receive the change at the block output; wider or expert layouts use the next block's attention output projection, or the current attention projection at the last block. That fallback is an approximation, not identical activation steering. This produces an ordinary, resumable adapter without optimizer iterations.
- **Adapter interpolation:** when a trained candidate and parent adapter exist, compare 25/50/75% candidate mixtures. Rank concatenation represents the exact weighted sum of their weight deltas; averaging LoRA factors separately would not. Only the highest-likelihood mixture proceeds as a soup candidate.
- **Likelihood pre-screen:** score weight candidates on up to 64 validation examples before expensive agent rollouts. A candidate must improve mean target log-probability, win on at least half the paired examples, and not lower an available preference margin. Survivors run through the full correctness/drift gate; likelihood alone never activates an adapter. `/improve` cycle reports retain `prescreen`, `soup` and `steering_lora` evidence.

These paths reduce candidate construction and rejection costs, not all cycle costs: self-play, harness-only candidates and the full gate for surviving adapters still run agent tasks. No improvement is guaranteed, and large-model scoring or ridge solves can still be expensive.

This is not online learning on every prompt: normal requests do not change model weights. The cycle
may train a separate LoRA adapter for a supported local MLX model from accumulated verified examples.
The adapter only becomes active after the external gate admits it; rejected candidates do not alter
the serving model. Hosted endpoints can improve the harness, not their remote weights.

During live work, Dial may attach up to three matching repair hints from the same project to the user message they match. They are stored with that message, never placed in the system prompt, so the cached prompt prefix does not change from turn to turn. Hints show only tool names, argument field names and failure categories—not old argument values—and never bypass current validation or approval.
Dial also retrieves up to two similar externally verified live tasks as advisory examples. Their tool sequence includes tool names and argument keys, never old argument values; self-play and mismatched-project snapshots are excluded. These examples are attached to the user message, not the cached system prefix, and are not used during hermetic evaluation.

The MLX-LM server adapter preserves malformed model tool calls as explicitly invalid, non-executable calls rather than allowing the pinned upstream formatter to crash on missing arguments. These errors remain visible to the agent and the learning pipeline. Its prompt (KV prefix) cache is bounded to a quarter of physical memory (`--prompt-cache-bytes`); mlx-lm's default holds up to ten caches with no byte limit, which can push weights into swap on unified memory.

**Schema-constrained tool calls.** For local MLX-LM models, Dial's server constrains decoding only inside tool-call spans, for the tool-parser formats that mlx-lm ships with: `json_tools` (`<tool_call>{"name": …, "arguments": …}</tool_call>`, e.g. Qwen2.5/Qwen3/Hermes templates), `gemma4` (`<|tool_call>call:NAME{…}<tool_call|>`, strings in `<|"|>`), `function_gemma` (`<start_function_call>call:NAME{…}<end_function_call>`, strings in `<escape>`, and `}` is not allowed inside a string), `glm47` (`<tool_call>NAME<arg_key>…</arg_key><arg_value>…</arg_value>…</tool_call>`, where string values are checked only against enums and other values as JSON), `qwen3_coder` (Qwen3-Coder XML: `<tool_call><function=NAME><parameter=KEY>VALUE</parameter>…</function></tool_call>`, where values are raw text: strings are free apart from enums and a bare `null`, booleans must be `true`/`false`, and integer, number, object and array values are checked as JSON of that type when the parameter closes) and `mistral` (`[TOOL_CALLS]` followed by a JSON array of calls or `NAME[ARGS]{…}`, ending when its JSON is complete).

Each sampled token must keep the call a valid prefix: syntax, a declared tool name, declared argument keys (unless `additionalProperties` allows extras), required keys before the object closes, value types, string enums, and array item types. The model's own distribution is sampled first; only a rejected token is resampled among valid alternatives, so calls that were already valid come out unchanged.

Free text and thinking spans are not touched. `anyOf`/`oneOf`/`$ref` and numeric or length bounds are checked for syntax only, and Rust-side validation still has the final say. A dead end releases the constraint for that call, never stalling generation. It is disabled under speculative or draft-model decoding, distributed decoding, MLX-VLM, other tool formats (e.g. Llama 3 JSON or Kimi) and external servers.

Because constrained calls are always executable, this reduces the malformed-call repair pairs available for preference training.

```sh
dial improve jobs                   # all project models, active locks, stage and recent log
dial improve stop <state_id>        # cancel training / stop after current case; pause future cycles
dial improve status                 # scheduler state, last cycle, scores, probe and layer sensitivity
dial improve versions
dial improve disable                # pause pending/future automatic cycles; a running cycle finishes
dial improve enable
dial improve cycle                  # optional: run a complete cycle now
dial improve train                  # optional: request a gated LoRA/DoRA candidate now
dial improve fuse --out DIR         # fuse active adapter into a standalone checkpoint
dial improve export-adapter --format peft|gguf --out PATH  # export PEFT or GGUF LoRA (--lora)
dial improve export-gguf --quant q4_k_m --out FILE.gguf    # fuse, convert, and quantize to GGUF
dial improve export-exl3 --bpw 4.0 --out DIR               # fuse and quantize to EXL3 (CUDA)
dial improve prepare-gguf MODEL.gguf --out DIR             # dequantize GGUF to FP16 checkpoint
dial improve diagnose
dial improve harvest
dial improve propose proposal.json
dial improve rollback
```

## Verified local-model workflows

These features improve the harness around a model; they do not imply a measured increase in model
quality merely because training ran.

- **Executable repair evidence.** In recorded live sessions, the same declared check must fail, a
  checkpointed file must change, and the check must subsequently pass. Dial retains the command,
  objective, exit results, immutable output, and before/after source bytes with hashes. Sources and
  outputs are retrievable by reading their `artifact://` URI with `read`, including after undo. Related records are retrieved
  within the same project; exact failed-state applicability is checked with a bounded hash scan.
  An unchanged flaky pass, timeout, missing snapshot, or changed command cannot establish a repair.
  Changed tests or environment can still explain a pass: this evidence never sets a trajectory success
  score or bypasses the training admission gate.
- **Measured workflow candidates.** Recurring tool-form and investigation failures propose protocol
  discipline, alternate edit-format, or bounded-investigation harness profiles. Profiles enter the
  existing held-out correctness/drift gate. Paired measurements additionally reject newly lost cases
  and hidden regressions in tool calls, protocol errors, chatter, or generation rounds. Candidate
  rationale, source counts, measurements and model identity persist with the version; existing
  activation/rollback remains authoritative. An efficiency-only gain cannot bypass correctness admission.
- **Targeted practice.** Recurring failure categories prioritize generated configuration-precedence,
  empty-search-versus-error, and behavioral-boundary exercises. Separate held-out contracts test
  transfer to null/clearing rules, search recovery and semantic boundaries. Synthetic variants use
  aggregate categories, not copied project source, user prompts or sealed gate answers.
- **Per-todo evidence packets.** An active task gets a bounded context packet containing its question,
  recorded findings, verification objective and evidence references. At task transitions, eligible old
  successful observation bodies are replaced by artifact references. All user messages, call/result
  pairing, mutation/error results and the most recent twelve messages remain intact. The session is
  append-only; packets stay stable while the task state is unchanged and never modify the system prefix.

Behavioral evidence is opt-in per configured check. Syntax/build checks remain explicitly classified
as syntax-only unless the operator identifies the command as testing behavior:

```toml
[verification]
behavioral_checks = ["regression"]

[[verification.commands]]
name = "regression"
command = "python3 -m unittest discover -s tests"
file_extensions = ["py"]
timeout_secs = 120
```

**Isolated patch search and escalation** are optional specialist tools, disabled by default. Enable
them in user/project configuration, then load `solve` or `escalate` with `tool_load`:

```toml
[solve]
enabled = true
max_candidates = 0
max_steps = 0
max_snapshot_bytes = 0

[escalation]
enabled = true
allow_remote = false
max_evidence_bytes = 12000

[model_roles.coach]
provider = "mlx"
model = "/absolute/path/to/stronger-mlx-model"
```

`solve` takes `goal`, exact relative `allowed_paths`, independent `candidates` (approach strings),
and explicit `checks` (`command`, optional `timeout_secs`). It runs bounded local workers in separate
copies, then each check in another isolated copy. Workers and checks are network-disabled and follow
approval policy. A candidate that changes other files or fails a check cannot win. Among passing
candidates, the smallest changed-byte span wins; application refuses stale source or symlinks and
preserves unrelated dirty/untracked work. Checks establish only what they actually assert, not broad
semantic correctness. Source files are never reset or checked out.

`escalate` takes only `goal`, `question`, `evidence` and `rejected_hypotheses`. It sends no automatic
repository files or conversation history. The coach role must be assigned explicitly in /roles. Local MLX
and exact loopback endpoints are allowed by default; private LAN and public endpoints both require
`escalation.allow_remote = true`. Approval remains separate. Advice is marked unverified, carries
usage/cost accounting, and must be checked locally before becoming a correctness claim. Neither a
solver win nor a stronger-model answer automatically becomes a verified training outcome.

**Automatic escalation** runs only when `[escalation].enabled = true` and the `coach` role is assigned. After `auto_after_failed_rounds` (default `3`; `0` disables) consecutive failed tool rounds in one turn, Dial asks the coach role once for unverified advice, up to `max_auto_per_turn` times per turn (default `1`). It uses the same privacy gate, limits, and cost accounting as `escalate`.

Approval follows the same decision as `escalate`: `ask` prompts you first, `readonly` and plan mode refuse, and a denial skips the call without contacting the coach model. A refusal, denial, or remote-disclosure refusal appears as a skipped notice and still uses the turn's allowance, so one refusal cannot repeat every round. The question contains the turn's user goal and recent failure messages only.

Advice reaches the next model turn as a transient, clearly unverified user message, never as a system instruction, and it activates nothing. Both keys appear under `/settings` → Automatic escalation.

A local main model with a hosted coach model:

```toml
[escalation]
enabled = true
allow_remote = true              # required: the coach endpoint is remote and receives the bounded question
auto_after_failed_rounds = 3
max_auto_per_turn = 1
max_evidence_bytes = 12000

[model_roles.coach]
provider = "openai"
model = "operator-model"         # replace with the exact hosted model identifier
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
```

**Actionable advisor mode** (`--advisor` or `/advisor on`) is a separate, launch-scoped opt-in.
While it is on, the coach also reviews every main-agent round that ran tool calls and continues
the turn (live review; a round that ends with an accepted `finish` gets the completion review instead):
it sees the user goal and a bounded summary of that round's tool results and returns
`{severity: none|aside|concern|blocker, note}`. A non-`none` note is added to the next request as
one advisory guidance note and shown in the UI labelled by severity. Priorities: a blocker ranks
just below Safety and above failure, loop and todo reminders; a concern is a review-tier note; an
aside is a todo-tier note (only the highest-priority advisory note is sent per request). An
unresolved blocker blocks silent completion: it is re-raised once at the completion review
(bounded; the turn is not held further) and, if still unresolved, appended to the final reply as
an unverified advisor blocker. Live review is bounded (at most 24 reviews per user turn), is
skipped in hermetic and plan mode and for workers, and never aborts a turn: a refused or
malformed review produces one notice and switches live review off for the rest of the turn with
no retry. `/advisor completion` keeps the completion-only behaviour described below; with the
advisor off no extra requests are made. Before accepting a completed reply or `finish(completed)`, the coach reviews the original goal,
proposed reply and a bounded ledger of recent tool results (including check failures). It must
identify specific gaps, reference supplied evidence and propose local checks—not just comment
on the answer. Supported findings return to the active tool loop for one repair opportunity;
the coach then reviews the result once more. Normal turn budgets, approvals, sandbox rules and
interrupts still apply. Blocked and needs-input responses do not trigger autonomous repairs.
Reviews share escalation's remote-disclosure gate (`escalation.allow_remote`), evidence limits,
request hooks and usage/cost accounting. `/advisor on` does not enable automatic escalation or
the `escalate` tool. Refused or malformed reviews are reported and not retried automatically.
Review outcomes and counts of local checks after repair are recorded in the turn trace;
remaining findings are shown explicitly. A coach finding—or a review with no gaps—is never
verification or verified training evidence. During-turn escalation also receives bounded recent
tool observations and asks for an alternative approach plus a discriminating local check.

## Learning from other models in this project

A local MLX model can train on work that other models (hosted or local) did in the same project.
It is opt-in and off by default. Enable it in `/improve settings` → Learn from other models,
or in configuration:

```toml
[training]
learn_from = ["claude-sonnet-5-5"]   # or learn_from_all_verified = true
```

1. Run the local model through Dial's own MLX runtime (`provider = "mlx"` with a local checkpoint
   path). LM Studio, Ollama and other endpoint models cannot be trained.
2. Use the other model in this project. For hosted models, use explicit session teaching above to
   approve retained examples for the local model. For learning-enabled local source models, passing
   behavioral checks and positive turn ratings can supply verified turns; self-play can also
   supply checker-verified trajectories.
3. Switch back to the local model. The next improvement cycle harvests the verified records,
   trains a LoRA candidate and admits it only if it passes the gate. To request training without
   a full improvement cycle, use `/improve train` inside Dial (or `dial improve train` in a terminal).
   The in-app command queues training and evaluation in the background; follow it with
   `/improve jobs` or cancel it with `/improve stop`.

- `training.learn_from` names the source models. A name matches the model recorded in that model's
  learning database, with or without a `provider/` prefix (the database does not store the provider).
- `training.learn_from_all_verified = true` admits verified data from every other model in the
  project without listing them.
- `training.learn_from_max_percent` (0–50, default 25, validated at config load) caps the foreign share
  of each batch. When local records are below the training threshold (`max(lora_min_examples, batch_size)`), foreign
  records fill the batch up to that minimum. Above it, foreign records are limited to
  `local * pct / (100 - pct)`.
- `improve.learn_from_sessions = false` excludes live sessions from every model, leaving only
  self-play data.

Only externally verified records are admitted: successful trajectories with score 100 and no
`check:` source, plus tool-recovery pairs. Held-out prompts are excluded exactly as for local data,
and sealed gate data is never read. Foreign records keep their origin in the training `source`
field (`dial:learned:<origin>:<id>:<inner>`, where origin is the sibling's directory name under `~/.dial/projects/`), and
the cycle report counts them under `learned_from`. Reasoning is stripped from foreign assistant
turns, and foreign repairs never produce preference pairs. Adapters still pass the full gate before
activation.

On an endpoint model, the skip reason now names an on-disk MLX checkpoint of the same model when one
resolves, and says to train that checkpoint with `provider = "mlx"`.

### Failure-driven distillation from the coach teacher

Off by default. When this model's verified self-play is weak on some train families, a stronger
teacher can practice the same families. Enable it with the `coach` role assigned (hosted or local)
and the setting on:

```toml
[improve]
distill = true        # /improve settings → Teacher distillation
distill_tasks = 4     # teacher self-play tasks per cycle, 1-64

[model_roles.coach]   # any model; hosted teachers need their provider credentials
provider = "anthropic"
model = "claude-sonnet-5-5"
```

Each cycle (after self-play and before harvest):

1. Families with a verified pass rate below 60% in this model's own self-play are selected, at most four,
   weakest first. Only train families with tools qualify; gate-only and anchor families are never used.
2. Fresh tasks are generated from those families by the same generator and sandbox as self-play.
   Sealed gate prompts are dropped, and at most `distill_tasks` tasks run.
3. The coach solves each task in a hermetic run. The same deterministic verifier judges it, and the
   run gets the same single feedback retry as self-play.
4. Teacher trajectories are stored in a separate database under this model's state directory
   (`teacher/<coach model>/`). They do not change this model's self-play rates, live failures, or
   tool-repair records.
5. Harvest admits only teacher trajectories with a passing verifier score. Their training `source` is
   `dial:learned:teacher-<model>:<id>:<verifier>`, where `<model>` is the coach model name with
   characters outside `A-Z a-z 0-9 . -` replaced by `_`. They use the same split rules as other records and
   share the foreign-record cap (`training.learn_from_max_percent`). The LoRA trainer reads them
   through the usual 32 new and 16 replay records per batch.

Budget and stop gates apply: `improve.max_daily_usd` counts coach spend, a budget stop ends the
teacher phase early, and `dial improve stop` interrupts it. The coach is never used unless its role is
assigned. A failed or disabled teacher does not block the rest of the cycle.

The cycle report contains a `distill` step (`state`, `model`, `families`, `tasks`, `attempted`,
`passed`, optional `error`), and `harvest.from_teacher` counts the admitted teacher records. The same
report appears in `dial improve status` under `last_cycle`.

## Storage, hosted endpoints and unavailable capabilities

`improvement.log`, datasets, adapter artifacts and the SQLite audit history live under the project's private state directory, outside the workspace. For custom use cases, an optional `[gate]` can point to your own independent JSONL suites; cases accept `expected`/`matcher` or a declarative `check`, and optional seeded `files`. Automatic generated tasks measure a bounded coding/tool-use curriculum, not arbitrary real-world correctness. Custom gates use their explicit point thresholds rather than the automatic curriculum's significance rule.

On hosted endpoints, the loop can improve the harness but cannot train weights; automatic evaluation and feedback use that provider and may incur API charges. Background cycles on a cloud main model stay off until `[improve] max_daily_usd` is greater than `0`. Set `[improve] enabled = false` to disable recording and scheduling entirely. Set `[training] enabled = false` to keep the harness loop but prohibit weight training.

Still capability-unavailable: expert growth, routing recalibration, attention retrofit and a hidden-state neural probe. The implemented event-feature risk probe and gradient-norm layer scoring are not implementations or benchmark reproductions of the named research papers.

## Keeping improvement off your machine's critical path

Background cycles start only when the machine is free (`[improve]`):
`idle_minutes` (default 10) since your last coding turn, `require_ac_power` (default true; macOS
`pmset`), not in Low Power Mode, not thermally throttled, and under `daily_compute_minutes`
(default `0` = unlimited), which is also enforced while a cycle runs: it pauses with state
`paused` and resumes when next due. `dial improve cycle` and `/improve cycle` bypass the start-time
checks, but not Enabled. `dial improve status` shows `waiting_for`, `compute_used_today_secs` and
`last_cycle_seconds_by_phase` so you can see whether generation, training or evaluation holds the machine.
Evaluation stops early when a rejection is already certain (a suite over its regression bound, or a
primary suite that cannot reach the required gain even if every remaining case went the candidate's
way). This never changes whether a candidate is admitted, only how many cases run. Cloud main
models never wait for local compute; local models and explicit local roles share it with other sessions.

## Measured harness improvement and repository exercises

Dial bounds initial reasoning according to task complexity (15–60 seconds depending on phase, capped by the configured
reasoning limit), redirects repeated unchanged investigations, and saves completed investigation
findings with source hashes. Investigation todo findings and drop/block reasons allow up to 4,000
characters, including relevant detail and remaining uncertainty; saved codebase notes allow up to
20,000 UTF-8 bytes.
Saved findings are untrusted context: changed sources make them stale,
and replaying an old completed todo cannot make them fresh again. Error recovery hints distinguish
missing paths, malformed calls and failed edits so retries can change approach.

Improvement records tool errors, repeated investigations, interventions, tool calls, tokens and elapsed
time alongside correctness. Task profiles may select an accepted version's known-good parent for a
particular task category only after paired evaluation shows a consistent advantage without lost
correctness. Unmeasured categories retain the active version. `/improve` and `dial improve status`
show the measurements; timing is diagnostic and does not by itself establish improved correctness.

Register real repository exercises for the selected model with an explicit JSON manifest:

```json
{
  "id": "parser-boundary",
  "prompt": "Fix the parser's boundary handling while preserving valid inputs.",
  "split": "train",
  "files": ["src/parser.py"],
  "verification_files": ["checks/parser_boundary.py"],
  "command": "python3 -B checks/parser_boundary.py"
}
```

```sh
dial improve register-task exercise.json
dial improve tasks
dial improve register-task repair.json --trajectory 123
```

Registration captures immutable, explicitly listed UTF-8 source and verification files. Include every
required dependency; checks run offline in an isolated workspace. Verification files are withheld
from the initial solver workspace and restored before verification. Use separate `evaluation`
exercises for held-out checks: duplicate content and prompts cannot cross splits. Repository
exercises supplement the automatic evaluation suites; they do not replace the primary admission
gate. Each cycle replays at most four registered training tasks. Training may make one correction
after an independent failure; evaluation receives no such repair attempt.

`--trajectory` imports a retained behavioral repair, including its original failed source snapshots.
The supplied independent checks must fail before and pass after the recorded change. The manifest
must list all changed files, including deletions; changed verification files are rejected. A repair
record or a successful tool call alone never becomes a successful training label. Syntax-only checks
remain distinct from behavioral evidence.

The optional `solve` and `escalate` tools use the configuration documented under **Isolated patch
search and escalation** above. Candidate search verifies independent patches in isolated workspaces;
escalation supplies compact evidence to an explicitly configured stronger model. Both remain disabled
until configured, and stronger-model advice still requires local verification.

Use `/improve jobs` to distinguish the selected model's idle state from another model's active
compute job, and `/improve stop <state_id>` to request cancellation. LoRA support verification,
training, evaluation, activation and confirmed adapter use are separate states. An available or
verified adapter capability does not mean training has run or that inference used an adapter.

## Weight and activation inspection

Dial can show what is inside the configured local MLX model without changing it. Every surface
runs the same worker operations and stores the latest result per operation under the project's
state directory (`weights/`):

| Operation | What it reports | Loads the model |
|---|---|---|
| `map` | architecture, tensors, parameters and bytes per layer and component (attention, MLP, norms, embeddings), dtypes and quantization | no (safetensors headers) |
| `analyze` | an atlas from 24 built-in probe texts in eight labelled categories (facts, code, maths, story, other languages, instructions, reasoning, repetition): per-layer importance (loss rise when the layer is skipped) overall and per category, with the category a layer serves most; a logit lens (from which layer the final prediction is among that layer's top 10 guesses); each attention head's role (induction/copy, previous-token, attention sink, current-token, same-token, local, long-range, mixed) and each layer's sliding or full attention span; the busiest MLP neurons with the tokens they promote, the snippets that fire them hardest and the category they favour; expert routing with the experts that favour one category and the experts never chosen; and each dense weight matrix's effective rank and outlier rows/columns. `findings` restates the clearest results in plain English (shown first in the terminal and on the dashboard). Takes no input and costs no experiment run; about 2½ minutes on a 26B mixture-of-experts model | yes |
| `investigate` | bounded layer-output interventions, per-case answer-loss changes, and restored-baseline check; default four tiny diagnostic probes | yes |
| `stats` | per-tensor norm, RMS, mean, std, absolute max and outlier ratio; per-layer norms (`--prefix` limits the tensors) | no (lazy reads, quantized weights dequantized in chunks) |
| `activations` | per-layer contrast between 1–64 matched positive/negative conversations sharing a prompt, with a suggested steering layer | yes |
| `trace` | answer-loss increase over 1–16 conversations with each layer skipped, or with each attention head of one layer removed (`--heads N`) | yes |

```sh
dial weights map
dial weights analyze                              # what the layers, heads and neurons do
dial weights investigate                          # bounded experiment, default 24 forward passes
dial weights improve stop endless repetition in long lists   # the model runs the whole edit loop
dial weights stats --prefix model.layers.12
dial weights activations --pairs pairs.json      # [{"positive":[...messages], "negative":[...]}]
dial weights trace --cases cases.json --heads 12 # [{"messages":[..., {"role":"assistant",...}]}]
dial weights status                              # stored results; --json for the raw values
dial weights open                                # loopback dashboard
```

The short path is three commands. `dial weights map` shows the layout, `dial weights analyze` probes
the model and records what its parts do (the model sees the same atlas through `model_weights`), and
`dial weights improve GOAL` opens an ordinary session whose first message is the goal plus the
weight-editing playbook, with the `model_weights` tool enabled for that run. The model measures the
problem, picks components using the atlas and `attribute`, tests them with `try`, writes a copy with
`edit` and judges it with `evaluate`. Every call still asks for approval, and only you can adopt an
edit (`dial weights promote NAME`). The head roles are attention-pattern heuristics measured on six
short texts: leads for the model to check, not proof of function. Mixture-of-experts and
linear-attention layers have no per-head or dense-neuron entries and the result says so.

`dial weights improve GOAL` uses the ordinary terminal engine, or the owned stdio engine with
`--print`. Use `--resume` to continue a saved conversation or `--fork` to work in a separate copy.
Use `--from-claude PATH` or `--from-codex PATH` to import a local conversation.

`dial weights` inspects the configured model; when the saved default is a hosted provider, select
the local checkpoint with `--provider mlx --model <path or repo>`.

In a session, `/weights` prints the stored results and opens the dashboard, `/weights status` only
prints them, and `/weights map|stats|activations|trace …` runs the same command as a background job
(model-loading forms wait for the current turn). The dashboard binds 127.0.0.1 only, refuses other
`Host` names, shows per-layer heatmaps of parameters, weight RMS, activation contrast and
sensitivity plus a grid of attention heads, and refreshes while a job runs. `/improve` has a Weights
tab with the same per-layer bars. The agent can run the operations through the `model_weights` tool
once it is listed in `integrations`; each call that reads the model needs approval.

In Dial Desktop, `/weights` opens in the Terminal panel and uses the project's model, which can differ
from the chat's. `/weights promote` and `/weights revert` are refused there because they switch the
model of the terminal session that runs them; use a Dial terminal session for those.

The browser dashboard's **Adjust weights** tab has a linked slider and number box for each
listed tensor (run `map` or `stats` first), plus a tensor-name filter. These set whole-tensor
scale factors in [-4, 4]: 1 leaves the tensor unchanged, 0 zeros it, and a negative value inverts
it. Up to 32 changed tensors may be submitted together. Draft values update immediately and
survive dashboard polling and tab switches, but are discarded on page reload; **Reset draft**
does not change saved copies or the active model. Analysis measurements remain read-only.

Enter an existing experiment name (`dial weights experiment NAME --budget N`). **Preview / Test**
takes reference conversations as JSON (`[{"messages":[{"role":"user","content":"Question"},
{"role":"assistant","content":"Reference answer"}]}]`), spends one experiment run, and scores
the selected scale in memory without writing model files. **Apply to new copy** takes a new
copy name and uses the normal scale-edit owner to write a separate checkpoint. Neither action
promotes the copy or edits the base model. Evaluate and promote with the existing `evaluate`
and `promote` commands; their held-out checks still apply. Progress/errors appear in the tab,
and preview dose results appear under Experiments. Model work is explicit, not started by
dragging a slider; quantization may round or reject small/noisy changes. The action endpoint
accepts bounded JSON POSTs with a non-simple dashboard header and rejects foreign Origins.

Results contain numbers and tensor names, never prompt or answer text. Inspections never write
model files; [weight edits](#evaluation-gated-weight-edits) write a separate copy.

### Experimental component investigation

`dial weights investigate` (or `/weights investigate`) scores four built-in reference answers
covering arithmetic, copying, JSON and code. It measures intact answer loss, temporarily replaces
selected layers' residual outputs with their inputs, then scores the intact model again to check
restoration. Original checkpoint files are never edited, no adapter is promoted, and no generated
answer is treated as ground truth. The layer still executes: side outputs such as shared keys/values
are not removed. This tests residual-output contributions, not complete removal of every layer effect.

By default, at most four layers are spread across the decoder with a budget of **24 single-case
forward passes**, including the initial and restored baselines. Lower budgets reduce automatic
layer coverage; a budget insufficient for the requested layers is refused. `--budget` accepts 3–256.
Each case is capped at 2,048 rendered tokens. The normal worker timeout and cancellation apply.

```sh
dial weights investigate --layers 0,10,20,29 --budget 24
dial weights investigate --cases answered.json --layers 10,11 --budget 64 --json
dial weights history --op investigate
```

`--cases` accepts 1–16 objects with `messages` ending in the reference assistant answer, as for
`weights trace`. A positive loss delta means that answer became less likely under the intervention;
it does **not** establish general quality, an expert's topic, a neuron's meaning, or a beneficial
weight edit. The small built-in probes are diagnostics, not a validated benchmark. There are no
confidence intervals or claims of universal specialization. Use diverse held-out cases to follow up.

Results are retained by the existing weights history and latest-result store. JSON includes case
fingerprints, baseline and restored losses, scored token counts, exact selected layers, per-case
deltas and budget usage, but never custom prompt or answer text. If the intact baseline is not
reproduced or model metadata changes during the run, the run fails without publishing a result.

This requires a local MLX checkpoint and a compatible installed MLX runtime, not an LM Studio API
endpoint. Use `--provider mlx --model /path/to/checkpoint` (or set `weights.model`) to select it.
The worker loads its own model instance; running it while LM Studio holds the same large model may
use substantial additional memory. It does not unload or modify LM Studio's running model.

### Read-only model knowledge during use

Enable `weights.knowledge` in Settings → Weights to collect a structural map and bounded
turn observations automatically after normal agent turns (off by default). This reuses the
header mapper: no model load, activation probes, downloads, training or weight edits. It needs
an installed Python worker runtime. Each refresh is limited to five seconds (including when
the general worker timeout is unlimited); explicit shorter worker timeouts are preserved. An
unavailable runtime, busy weights job or invalid checkpoint produces a diagnostic, not a failed chat turn.
Hermetic evaluation does not collect knowledge. The improvement stop switch also pauses refreshes.

```toml
[weights]
knowledge = true
# For LM Studio or another external server, explicitly identify the local checkpoint:
model = "/absolute/path/to/local-MLX-checkpoint"
```

Use `/weights knowledge` or `dial weights knowledge` to read the saved report without accessing
the model. `dial weights knowledge --refresh` maps it immediately; add `--json` to export the
tensor-to-role mappings and retained observations. `/weights knowledge --refresh` runs the same
command as a background job. The existing `model_weights` tool's `status` includes the summary.

The report separates **metadata facts**, **structural inferences** from tensor naming conventions,
and **agent-turn observations**. It explains local mathematical effects of edits and quantization
group coupling, not which coefficient means “Python” or which expert is “good at reasoning.”
Unknown names remain unknown. Normal usage never upgrades these explanations into causal claims.

Private project state (`weights/knowledge.json`) retains the latest target's map and newest 64
observations: timestamp, configured model/provider, turn outcome, step count and elapsed time.
It copies no prompt, answer, tool arguments, endpoint or credential. Outcomes concern the whole
configured agent route, not the checkpoint: an explicit target may differ from the serving model,
and external-server identity, fallback routes and adapters are not verified. Turns in LM Studio
outside Dial are not observed. This is not a model-quality benchmark.

Maps are reused while the existing model metadata fingerprint matches; detected target or metadata
changes reset observations so snapshots are not mixed. The fingerprint uses file metadata and
selected configuration hashes, **not a hash of every weight byte**. Saved reports label their
freshness and target mismatch; use `--refresh` after changing a checkpoint. This bounded snapshot
is not a permanent archive of all models. Changing weights or claiming behavioral effects still
requires separate, explicit experiments and evaluation.

Only Dial-owned MLX safetensors checkpoints are supported: GGUF files, hosted providers and external
endpoints are refused. Head tracing needs a standard attention layer; linear-attention layers of
hybrid models (for example some Qwen3.5 layers) report that they have no heads to remove. Stored
tensor rows are capped at 4096; per-layer aggregates always cover the whole checkpoint.

Weights jobs and ledger changes share one exclusive project lock. It is released when the operation
ends, including on errors; descriptors inherited during concurrent process spawning do not prolong
a completed job's lock. Another operation is still refused while the owning job is active.

### Evaluation-gated weight edits

Dial can make a weight edit that removes one behavior direction from selected MLP layers. This
follows the "Sparks of Weight-Space Programming" recipe for a reasoning loop: measure the
direction the MLPs write on looping answers, then project it out of the 64 `down_proj` output
columns per layer that write it most. No gradients are used. Each edit is a new model copy, and it
becomes the project's model only after it beats the base model on held-out cases.

| Step | What it does | Model runs charged |
|---|---|---|
| `experiment NAME --budget N` | creates an experiment with a budget of 1–256 model runs; without `--budget`, shows the experiment | 0 |
| `generate` | greedy answers (temperature 0, seed 42) to 1–32 cases ending in a user turn; reports tokens, token-limit hits, repetition ratio and optional `required`/`forbidden` checks per case; `--tail N` shows the last N ≤ 400 characters of each answer | 1 |
| `direction NAME` | per-layer unit direction between `--negative` (unwanted) and `--positive` (wanted) answers at the MLP output (`--site mlp`, default) or residual stream, with gap and separation per layer and suggested layers. `--span-last N` measures only the last N answer tokens before the end of the answer, or before the end-of-thinking marker with `--span-before think_end`; with a span `--negative` may be left out, and the span is then contrasted with the other tokens of the same positive answers, before and after it. Each layer's MLP writers also get their mean input and output size, which `--method add` needs | 1 |
| `attribute` | ranks attention heads and MLP neurons by the estimated rise in answer loss if each were removed (one backward pass over 1–16 `--cases` ending in the unwanted answer); with `--wanted` answers it ranks by the difference, so components that drive the unwanted answer without being needed for the wanted one come first | 1 |
| `try` | scores an edit in memory at each of `--doses` (up to 5) and discards it: loss change on `--cases` and KL drift from the intact model on up to 8 `--neutral` answers; writes no model files | 1 |
| `edit NAME` | new copy under `weights/edits/NAME` with the direction projected out of the top `--columns` (default 64) output-projection columns of every MLP writer of `--layers` (1–16): a dense `down_proj`, a shared expert's and each routed expert's. `--alpha` (default 1) scales the removal. `--method add` instead adds the direction to the same writers: W += α·n·d·uᵀ/‖u‖², where u and n are the writer's mean input and output size, so a typical input gets α·n (default α 0.1) more along d. Experts get their own u and n; experts never routed to are left alone. On quantized models a rank-one edit is often smaller than its requantization error and is refused unless `--allow-noisy` is given | 0 |
| `evaluate EDIT --cases FILE` | runs the base and the edit on 8–32 held-out cases, compares them case by case, and records pass or fail. For `project_out` and `add` edits it also builds a norm-matched random control, runs it on the same cases and removes it | not charged |
| `promote EDIT` / `revert` | sets the project's main model to the passing edit, or back to its base | — |

```sh
dial weights experiment loops --budget 6
dial weights generate --experiment loops --cases probe.json --max-tokens 1024 --tail 200
dial weights direction loop --experiment loops --negative looping.json --positive finished.json
dial weights edit noloop --experiment loops --direction loop --layers 18,19,20
dial weights evaluate noloop --cases held_out.json --max-tokens 1024
dial weights promote noloop      # only after a passing evaluation
dial weights revert              # back to the base model
```

**Budget.** The experiment's budget is enforced. Each `generate` or `direction` run is charged
before the worker starts, and a run past the budget is refused. Each run records the SHA-256 of the
prompts it showed the model, never the text.

**Direct scaling.** `edit` also takes `method = "scale"` (CLI: `--changes FILE`), where the caller
chooses the weights instead of a measured direction: `changes` is a list of `{tensor, scale, rows?,
columns?}` with exact tensor names from `map`/`stats`, a factor in [-4, 4], and optional first-axis
`rows` and last-axis `columns` (default: the whole tensor). Only the selected elements change.
It costs no model runs, needs no direction, and goes through the same copy, record, held-out
evaluation and user-only promotion as a projection edit. Quantized tensors are requantized only in
the groups holding a selected element, and the result reports the requantization error against the
edit size. An edit whose requantization error exceeds half the edit itself is mostly rounding noise and
is refused unless `allow_noisy` (`--allow-noisy` on `try`) is set; edit an 8-bit or full-precision
copy instead.

A change may name `{layer, heads}` (that layer's attention `o_proj` columns for those heads) or
`{layer, neurons}` (its `down_proj` columns) instead of a tensor, using the indices `attribute`
reports. Rows, columns and layers are checked against the model's tensor shapes before any shard
loads, and worker contract errors are returned to the caller with the limit that was exceeded.

**Understanding before editing.** `attribute` shortlists components, `try` measures a candidate at
several strengths against both the target behaviour and neutral drift, and only a candidate that
lowers loss on the cases while neutral drift stays near zero is worth writing with `edit`.
`attribute` is a first-order estimate: confirm it with `try` or `trace --heads`. `status` lists every
earlier edit with its parameters and requantization error so failed attempts are not repeated.

**Mixture-of-experts and hybrid models.** On Qwen3.5/3.6-style models `analyze` classifies the heads
of the full-attention layers (the gated `q_proj` is split so only the query half is scored), reports
per-layer expert routing (top experts by share and routing entropy) and the output RMS of
linear-attention layers. Gemma 4 mixture-of-experts models (a separate `router` and expert block
beside an always-on dense MLP) get the same routing report. An expert is listed as favouring a
category when its share of that category's routed slots is at least twice its overall share. Expert
weight stacks are not decomposed for the rank report. `attribute` also ranks routed experts and
shared experts on Qwen-style models, and a scale change may name `{layer, experts: [...]}` (those
experts' `down_proj` slices) or `{layer, shared_expert: true}`.

**Reading `analyze` results.** The labels come from a few short texts and fixed thresholds; treat
them as leads for `attribute` and `try`, not proof. A negative importance means the probe loss fell
when the layer was skipped, which happens on instruction-tuned models that score plain text badly.
The logit lens reads each layer's hidden state through the final norm and output embedding, so on
models whose middle layers do not read out that way (Gemma among them) the prediction appears only
in the last layers.

The observation passes (logit lens, heads, neurons, routing, expert profiles) read about 2,500
tokens of text across the eight categories; layer skipping keeps the short set. Each layer's
`writes` gives the change in the log-probability of the actual next token across that layer
(`target_gain`) and the tokens its update pushes up or down more often than other layers do.
On mixture-of-experts models, `experts.profiles` lists the busiest and most specialised experts:
the input tokens and snippets that route to them and the tokens their mean output favours
relative to the other profiled experts. On Qwen3.5/3.6 linear-attention layers,
`linear_attention.memory` gives each head's measured half-life in tokens (from its decay gate on
the text) and its write strength. Self-explanation (`summary.explanations`) asks the model to
describe up to fourteen of the checked parts (largest measured effect first) from snippets in one
half of the text, then tests the description on the other half: `explanation_score` is the rank
correlation between how well the model says the description fits each held-out snippet and how
strongly the part actually fires there (0 = chance, 1 = perfect). `control_score` repeats the test
with a neutral description, and `hard_negative_score` is how often the description tells a real
firing snippet from a look-alike (the same tokens where the part stays quiet; 0.5 = chance).

**Choosing who explains.** `dial weights analyze` asks in a terminal which model writes and rates
the explanations (`--explainer MODEL` skips the question; `@self`, the default, is the analyzed model).
`/weights analyze` offers the same choice as a picker when another chat model is configured. An
outside model, such as a hosted frontier model, gets one request per checked part asking for a short
description from the first-half snippets, then two requests asking it to rate each shuffled held-out
snippet from 0 to 10, once under its description and once under the neutral one. The worker scores
those ratings exactly as it scores the analyzed model's own yes/no answers. The outside model sees
only Dial's built-in probe text and never the activation values. The analyzed model still makes
every measurement. A part the outside model fails to answer is left unexplained, with a note.
`explainer` in the result, the terminal and the dashboard name the model that wrote the explanations.

**Checked parts.** `analyze` checks parts by what removing them does before calling a label
established. Up to 32 candidates (expert specialists, busy experts, neurons with a favoured
category, the most active neurons; at most two per layer and kind) are screened on one half of the
text, and the 16 with the largest effect are tested on the other half, so the test never reuses the
text that picked them. A part is removed only at the positions where it fires (a neuron's
activation set to zero; an expert's router logit masked so those tokens go to their next choice),
and so is a matched control: the co-chosen expert with the closest router weight, or the neuron of
the same layer with the closest activation at those positions. The effect is how far the
next-token distribution moves there (KL in nats over the 64 likeliest tokens plus the rest as one
bucket, a lower bound on the full KL), which is far less noisy than the loss of the single actual
next token. The `causal` check passes when the part beats its control consistently across held-out
texts (signed-rank z of at least 2); a part that fires in fewer than 6 held-out texts is first given
greedy continuations of its category's texts, and if that is still too few its check is `null`
(untested), not failed. `loss_change` says whether removal makes the actual next token less likely
(positive) or more likely (negative). A part said to favour a category must change that
category's held-out texts more than the rest (rank-sum z of at least 2, `category`), and the
category must come out the same on each half of the text (`replicated`). An explanation passes when
it beats the neutral control by 0.25 and tells look-alikes apart at least 60% of the time.
`summary.checked_parts` lists each part with its `checks` and `confirmed` (every applicable check
passed); `findings`, the terminal output and the dashboard say which labels are confirmed, which
check failed or went untested, and which parts have the largest measured effects. The checks cost
two passes (part and control) per firing text per candidate on its screening texts and on the
held-out half.

**Steering and combined edits.** `dial weights edit NAME --experiment E --bundle B --data D
--strength S` folds a steering bundle from `dial steering` into the weights of a new copy (the rank-1
delta is solved as for a baked adapter, then added to the placed projection; no adapter is left).
`dial weights combine NAME --edits a,b` sums 2–4 edits of one experiment on one base into a new copy.
Both are ordinary edits: they need their own passing evaluation before `promote`.

**History and comparison.** Every successful run and evaluation is also kept under
`weights/runs/` (newest 200) with a `run_id`; experiment ledgers link each charged run to its result.
`dial weights history [--op analyze]` lists them, `dial weights show ID` prints one,
`dial weights compare BEFORE AFTER` compares two `analyze` runs layer by layer (importance, routing
entropy, head roles, baseline loss), for example of a base and its edited copy, and
`dial weights prune --keep N` removes older ones. The dashboard shows recent runs, an experiment
timeline, the edited copies with their per-case evaluation rows, `try` dose curves and `attribute`
rankings.

**Getting started.** `dial weights next` suggests the next step from what has been run.
`dial weights cases --session ID --output cases.json` turns a past session's user turns into
generation cases (add `required`/`forbidden` checks by hand). `dial weights improve loops` (also
`concise`, `rambling`, `format`) expands a preset goal.

**Telling the model what you want.** Say the goal in plain words, either as an ordinary message
(with `model_weights` in `integrations`) or as `/weights improve GOAL`, for example
`/weights improve stop endless repetition in long lists`. The model reproduces the problem with
`generate`, shortlists components with `attribute`, tests them with `try`, writes the best with
`edit`, judges it with `evaluate` and reports what it measured. `/weights improve` adds a fixed
playbook to the request; it grants nothing: every `model_weights` call except `status` still asks
for approval, and only you can adopt a passing edit with `/weights promote NAME`.

**Choosing the model that runs the loop.** The weights edited are always those of the model in
force when you run `/weights improve` (or `[weights] model` when set). The model that drives the
loop can be a different one: when other chat models are configured (model roles or favorites),
`/weights improve GOAL` opens a picker with the current model first; `/weights improve --with
MODEL GOAL` chooses directly (`provider/model`, a unique model id, `@role`, or `@main` for the
current model). So you can `/switch` to a local MLX model, run `/weights improve`, and pick a
frontier model to fix that local model's weights. The driver applies to that request only and is
session-only; the session model returns afterwards and no settings are written.

`attribute` options: `focus: repeats` scores only tokens that repeat an earlier 3-token sequence,
`neutral` answers are subtracted so generally important components rank low (`specific`), and each
row reports `agreement` (share of cases it supports). Top neurons list the tokens they
promote/suppress (read from the `down_proj` column through the output embedding, a logit lens) and
top heads their induction attention; `explain: false` skips these.

**Held-out evaluation.** An evaluation also scores both models on built-in general probe text: an
edit that raises that loss by more than 5% is not admitted even when it wins its cases, and the
result shows the change. Each edit keeps its last evaluation with the per-case rows.
An evaluation refuses any case whose prompt the experiment already saw.
Once evaluated, those cases are held out: later runs of the experiment may not use them. A case is
good when the answer stops before the token limit and passes its checks, if it has any. The edit
wins a case when only its answer is good, and loses one when only the base's is. The edit passes
when it has at least 8 cases, more wins than losses, and a one-sided sign-test p ≤ 0.1.

**Random control.** A small edit of any direction can change answers, so an edit made from a
direction must also beat a control: the same edit along a random direction orthogonal to the
measured one, with the same norm per tensor (fixed seed per edit name). The evaluation writes the
control next to the edit, generates with it and deletes it. The edit passes only if it wins more
cases against the control than it loses. Scale, steering and combined edits have no direction to
randomize, and the result says so. The result also reports the mean change in answer tokens and in
thinking tokens (counted up to the end-of-thinking marker, for models that have one), edit minus
base and edit minus control, each with a paired-bootstrap 95% interval.

**Copies.** The edit never changes the base model. Unchanged files are hard-linked into the copy, or
copied when linking is not possible. Only the shards holding edited tensors are rewritten, and the
copy carries a `weights-edit.json` provenance record. Quantized models are supported: edited groups
are dequantized, edited and requantized, and each layer reports its requantization error. Untouched
quantization groups stay byte-identical.

**Promotion.** `promote` needs the edit's own passing evaluation, and the copy must be unchanged since
then (names, sizes and modification times are rechecked). It writes `provider = "mlx"` and the copy's
path as `model` to the project settings. `revert` restores the base the edit was made from.

**Editing a different model from a frontier session.** Weight work acts on the main model by
default, which must then be local MLX. Set `[weights] model = "mlx-community/…"` (or a path) to
point it at a local model instead: the main model can stay a hosted frontier model that drives the
`model_weights` tool while the weights of the other model are inspected and edited. With that
setting, `promote` and `revert` change `weights.model` and never the main model.

In a session, `/weights experiment|generate|direction|edit|evaluate …` runs the same command as a
background job. `/weights promote EDIT` and `/weights revert` switch the session's model at once.
The `model_weights` tool can run experiments, generation, directions, edits and evaluations, but it
cannot promote or revert: only the user can change the model.

## Experimental MLX activation steering

Dial can extract a unit-length behavior vector from matched positive/negative assistant responses,
then add it to one language-decoder transformer layer during inference. This runs in Dial's own
MLX-LM text server and MLX-VLM vision server, including image requests and cached decoding.
The vision encoder stays unchanged. Vision-model extraction and evaluation use the same decoder
weights and model tokenizer for text/tool contracts; these checks do not certify image accuracy.
Hosted providers and external inference servers have no Dial activation hook. Incompatible decoder
architectures bypass the vector and report the reason through `/steering`. Automatic creation is enabled
by default as part of automatic improvement; no vector is used before it passes evaluation.
No random vector is activated automatically. Vector creation is independent of the decision role.

Automatic creation reads only train-split preference pairs matching recorded successful tool repairs.
It waits for at least eight distinct, bounded contrast prompts, sweeps candidate layers across 25–75% of model depth and strength multiples,
and tests eight separate exact tool-call contracts covering read, write, grep and glob. Candidates
must improve over the unsteered model, pass the existing repetition and latency gates, and avoid
reducing the incumbent vector's held-out score. Failed candidates preserve the active vector.
These are response-contract checks, not proof of overall coding improvement. Manual vectors are
preserved. Unchanged completed attempts have a 24-hour cooldown; new evidence can trigger a new attempt. Only a completed admission or a candidate the evaluation gate rejected starts that cooldown. An operator stop, cancellation or transient worker failure leaves the attempt unsettled, so the next run resumes the same fingerprint immediately and the incumbent vector stays active.

`/improve settings` → Activation steering → **Automatic vector creation** controls automatic creation
and, while **Enable manual vector** is off, automatic use. **Enable manual vector** uses the selected
admitted vector whatever its origin, so it can also use an automatic vector while automatic creation
is off. Both paths require passing evaluation. `/steering`
shows collecting `N/8` prompts, candidate extraction/evaluation progress, rejection/admission and
actual runtime use. Jobs share the improvement cycle's compute lease, budget, stop controls and
foreground handoff. Auxiliary roles and sealed harness evaluation remain unsteered.

```sh
dial steering status
dial steering extract --pairs pairs.json --layer 14
dial steering evaluate --cases held-out.json
```

Use `-m MODEL` before `steering` to select the model. Choose a zero-based layer that actually exists;
Dial probes the model's layer count and hidden dimension. Extraction requires 8–64 distinct matched
prompts. The pairs file is a JSON array with this shape for each entry:

```json
{
  "positive": [{"role":"user","content":"Implement a typed addition function."},
               {"role":"assistant","content":"def add(a: int, b: int) -> int:\n    return a + b"}],
  "negative": [{"role":"user","content":"Implement a typed addition function."},
               {"role":"assistant","content":"def add(a, b):\n    return a + b"}]
}
```

Both sides must have identical preceding messages and different final assistant responses. Pick
examples that isolate the behavior you want. The held-out file is a separate JSON array of 8–32
cases, with distinct prompts that did not appear in extraction:

```json
{
  "messages": [{"role":"user","content":"Write a typed integer multiply function."}],
  "required": ["def multiply(", "-> int"],
  "forbidden": ["TODO"],
  "python_ast": true
}
```

Each case needs required text or an `expected_tool`. Tool cases can additionally supply OpenAI
`tools` declarations and `required_arguments`; checks require complete JSON, the expected tool
name and presence of those arguments. These are response contracts, not comprehensive tool-schema
or coding correctness checks. Generation is deterministic and capped at 128 tokens per case.

Evaluation compares baseline and steered responses in alternating order. Admission requires a
strictly better contract pass count, at least 80% passing, no tool-validity/repetition regression,
and bounded first-token latency regression. A passing result is **not full coding accuracy
certification**; inspect real coding behavior before relying on a vector. Admission is tied to
this artifact and exact strength. Model/adapter metadata changes invalidate the binding; the
fingerprint uses paths, file sizes/timestamps and selected config content, not a full hash of every
weight byte. If using LoRA, pass the same `--adapter /absolute/path` to both maintenance commands;
a base-model vector is bypassed when an adapter is loaded.
Download IDs and resolved snapshot paths are compared through the runtime's canonical
model/adapter fingerprint validation, not Rust display-label equality. This accepts aliases of the
same admitted identity without accepting changed weights or missing/changed adapters.

For a manually extracted vector, after evaluation open `/improve settings` → Activation steering
to enable the manual vector and select
the vector name and strength. `/steering` reports the evaluation, completed/total job progress,
and live `loaded`, `used` (with forward-pass count), `bypassed` or `unconfirmed` state. CLI status
reads saved state without starting inference and cannot confirm another session's runtime use.
Changing the profile restarts the inference server and clears its prompt cache. A missing,
unadmitted or incompatible vector is bypassed so coding stays available. Auxiliary model roles
and sealed harness evaluations do not use steering.

Extraction/evaluation are explicit background jobs. They wait for idle compute, obey the existing
`/compute` global pause/resume controls, model stop flags and daily compute budget, and yield to foreground coding.
A checkpoint is saved after each extraction pair or evaluation case; interrupted work repeats only
the unfinished unit. `Ctrl+C` stops the command and its worker; rerun the same command to resume.
After an operator stop, select Start in `/compute` before resuming. Changing the dataset or model
binding starts a fresh checkpoint. Progress and private JSON vectors live under the model's
learning directory in `steering/`; no weights are changed. No checkpoint compatibility is promised
across steering format versions.

## Portable adapter and steering packs

`dial improve export <version> --out pack.tar.gz` writes a verified pack of one LoRA adapter version
(`adapter_config.json` and `adapters.safetensors`) with SHA-256 digests and a base-model fingerprint.
`dial steering export --out pack.tar.gz` does the same for the local steering vector.

`dial improve import pack.tar.gz` checks the manifest, base fingerprint, file list, sizes and digests,
then stores the adapter as a **pending candidate** on the active version. `dial improve evaluate <id>`
runs the normal local gate; nothing activates unless that gate admits it.
`dial steering import pack.tar.gz [--replace]` verifies the pack and stages its vector as a **pending**
import under `steering/pending/imported-<sha12>.json`, re-bound to this checkout with any exporter
evaluation removed. Imports never touch the active vector, and an existing pending import with the
same name is refused unless `--replace` is passed. Evaluate it locally with
`dial steering evaluate --pending <name> --cases <file>`, then make it active with
`dial steering promote <name> [--replace]`. Promotion uses the same structural, model and
evaluation checks as runtime loading, including the exact strength and nonregression gates;
without `--replace` it refuses to overwrite an existing active vector. Import, evaluation,
automatic creation and promotion share per-vector mutation locks. Promotion locks both the
pending and active vectors before checking admission or replacement state, so it cannot move
a vector while another job is evaluating or replacing it. Busy vectors are refused, not queued.
When a vector job ends, it explicitly unlocks its lease before closing the file; descriptors
inherited during concurrent subprocess spawning cannot keep a finished job appearing busy.
Packs carry weights and provenance only; exporter admission records are informational and are
re-verified on import.
