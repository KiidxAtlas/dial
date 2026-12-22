# Architectural Redesign — Phase 0 Baseline Inventory

**Date:** 2026-12-21\
**Plan:** [docs/architectural-redesign-plan.md](../architectural-redesign-plan.md)\
**Machine-readable snapshot:** [architectural-redesign-baseline.json](architectural-redesign-baseline.json)\
**Generator:** `python3.14 scripts/arch_inventory.py --json-out docs/measurements/architectural-redesign-baseline.json`\
**Checkout:** `perf/preflight @ 8d354e7cedb4` (dirty working tree preserved)

> This baseline is read-only measurement gathered before any production refactoring. Phase 8 will re-run the exact same script and checks to produce the before/after comparison.

---

## 1. Exact Codebase Size Breakdown

| Lang | Category | Files | Raw lines | Code lines | Comment | Blank |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `rs` | **prod** | 1,832 | 776,596 | 690,593 | 51,052 | 34,951 |
| `rs` | test | 1,464 | 455,001 | 428,154 | 6,957 | 19,890 |
| `rs` | vendor | 133 | 36,072 | 26,341 | 5,508 | 4,223 |
| `web` (TS/JS/Vue/CSS) | **prod** | 357 | 71,036 | 63,575 | 3,781 | 3,680 |
| `web` | test | 103 | 9,218 | 8,449 | 149 | 620 |
| `web` | generated | 4 | 2,924 | 2,892 | 4 | 28 |
| `py` | **prod** | 162 | 31,204 | 27,143 | 565 | 3,496 |
| `py` | test | 55 | 12,117 | 10,623 | 103 | 1,391 |

**Hand-maintained production total (Rust + Web + Python):** `878,836` raw lines (`781,311` code lines).\
**Tracked separately:** `2,924` generated Web lines (`packages/protocol/generated/*`, `apps/desktop/src/core/ipc/generated.ts`), `36,072` vendored Rust lines (`vendor/`).

### Largest Rust production crates/trees (by code lines)

1. `crates/dial-tools` — 428 files, 164,405 code (183,487 raw) + 90,738 test code
2. `crates/dial-agent` — 383 files, 152,696 code (170,809 raw) + 115,046 test code
3. `crates/dial-app` — 225 files, 74,055 code (82,556 raw) + 40,301 test code
4. `crates/dial-llm` — 232 files, 73,589 code (83,431 raw) + 44,745 test code
5. `apps/desktop/src-tauri` — 131 files, 61,861 code (69,629 raw) + 28,357 test code
6. `crates/dial-ui` — 104 files, 61,778 code (69,641 raw) + 43,249 test code
7. `crates/dial-storage` — 86 files, 30,945 code (34,773 raw) + 17,182 test code
8. `crates/dial-computer` — 69 files, 30,121 code (34,236 raw) + 7,565 test code
9. `crates/dial-core` — 68 files, 14,821 code (17,563 raw) + 5,619 test code

Full per-crate breakdown is stored in [architectural-redesign-baseline.json](architectural-redesign-baseline.json).

### Concentration hotspots

- **252 Rust production files ≥ 800 raw lines.** Top 10:
  - `apps/desktop/src-tauri/src/app/collab.rs` (6,066 raw / 5,631 code)
  - `apps/desktop/src-tauri/src/app.rs` (5,664 / 5,192)
  - `crates/dial-agent/src/agent/verify/checks.rs` (4,831 / 4,379)
  - `crates/dial-ui/src/ui/overlay/models.rs` (4,421 / 4,065)
  - `crates/dial-llm/src/llm/provider.rs` (3,760 / 3,378)
  - `crates/dial-agent/src/agent/run/dispatch.rs` (3,460 / 3,254)
  - `crates/dial-agent/src/learn/training/curriculum.rs` (3,120 / 2,921)
  - `crates/dial-agent/src/agent/workers/live_tasks.rs` (3,028 / 2,854)
  - `crates/dial-app/src/rpc.rs` (3,020 / 2,820)
  - `crates/dial-agent/src/agent/workers/child/turn.rs` (2,965 / 2,886)
- **359 Rust production functions ≥ 150 lines** (after literal/comment-aware brace matching). Top 10:
  - `crates/dial-app/src/rpc.rs::run_control` (1,743 lines)
  - `crates/dial-ui/examples/ux_gallery.rs::main` (1,608 lines)
  - `crates/dial-agent/src/agent/run/dispatch.rs::dispatch_inner` (1,166 lines)
  - `crates/dial-agent/src/agent/run/turn/round/settle.rs::settle_call` (1,107 lines)
  - `apps/desktop/src-tauri/src/model.rs::message` (1,018 lines)
  - `crates/dial-app/src/rpc/actor.rs::handle_request` (1,006 lines)
  - `crates/dial-agent/src/agent/workers/live_tasks.rs::start_inner_with_promotion` (820 lines)
  - `crates/dial-agent/src/agent/workers/child/turn.rs::dispatch_round` (770 lines)
  - `crates/dial-llm/src/llm/provider.rs::chat_with_control_events_inner` (768 lines)
  - `crates/dial-agent/src/agent/ui/chat.rs::chat_attempt_with_ui` (750 lines)

---

## 2. Crate Dependency Graph & Observed Structural Drift

### Direct workspace dependencies (from `Cargo.toml` manifests)

| Package | Workspace deps |
| --- | --- |
| `dial-json-repair`, `dial-redact`, `dial-hashline`, `dial-protocol`, `dial-local-ipc`, `dial-build-info`, `dial-config` | *(none)* |
| `dial-tool-calls` | `dial-json-repair` |
| `dial-commands` | `dial-protocol` |
| `dial-daemon` | `dial-config`, `dial-protocol` |
| `dial-client` | `dial-protocol` |
| `dial-desktop-companion` | `dial-protocol` |
| `dial-core` | `dial-local-ipc`, `dial-protocol`, `dial-redact` |
| `dial-llm` | `dial-core`, `dial-json-repair`, `dial-tool-calls` |
| `dial-storage` | `dial-core`, `dial-llm`, `dial-redact` |
| `dial-tools` | `dial-core`, `dial-hashline`, `dial-llm`, `dial-storage` |
| `dial-computer` | `dial-core`, `dial-llm`, `dial-tools` |
| `dial-agent` | `dial-computer`, `dial-core`, `dial-llm`, `dial-storage`, `dial-tools` |
| `dial-git-panel` | `dial-agent`, `dial-core`, `dial-llm`, `dial-tools` |
| `dial-ui` | `dial-agent`, `dial-commands`, `dial-core`, `dial-git-panel`, `dial-llm`, `dial-protocol`, `dial-storage`, `dial-tools` |
| `dial-app` | `dial-agent`, `dial-build-info`, `dial-computer`, `dial-core`, `dial-llm`, `dial-protocol`, `dial-storage`, `dial-tools`, `dial-ui` |
| `apps/cli` | all 13 engine/app/config/daemon/client crates |
| `apps/desktop/src-tauri` | `dial-client`, `dial-core`, `dial-desktop-companion` |
| `xtask` | `dial-commands`, `dial-protocol` |

### Key structural findings

1. **`ARCHITECTURE.md` drift (resolved in Phase 0.11):** `ARCHITECTURE.md` did not yet list `dial-commands`, `dial-config`, `dial-daemon`, `dial-git-panel`, `dial-desktop-companion`, `dial-local-ipc` (partially), `apps/cli`, `apps/desktop/src-tauri`, or `xtask` in its main workspace layout/table.
2. **Split configuration ownership:** `dial-config` exists with 0 deps and only `103` raw prod lines (`daemon.rs`, `plugins.rs`), while the actual settings schema remains in `crates/dial-llm/src/config/schema.rs` (1,459 lines) and `crates/dial-llm/src/config/` (51 direct `.rs` files).
3. **`dial-git-panel` pulls in `dial-agent`:** Only to re-export `pub(crate) use dial_agent::commit;` (a candidate boundary cleanup for Phase 6/8).
4. **`dial-ui` depends directly on `dial-agent`, `dial-llm`, `dial-storage`, and `dial-tools`:** Broad surface for presentation code; Phase 6/9 should tighten boundaries.
5. **Flat-directory allowlist (`FLAT_DIR_ALLOWLIST`):** 28 legacy directories exceed 15 direct `.rs` files; 4 are already 1 file below their ceiling (`agent/run` 29/30, `agent/verify` 31/32, `agent/workflow` 15/16, `dial-llm/src/config` 51/52) and can be ratcheted immediately.

---

## 3. Pillar 14 — 20-Cluster Duplicate Implementation Audit

| # | Cluster | Verified prod `.rs` matches / concrete duplicates | Canonical target owner | Target phase |
| --- | --- | --- | --- | --- |
| 1 | Shell argument interpretation | 18 files referencing `shlex`/`split_args`/`parse_command` | `dial-core::platform::argv` | Phase 2 |
| 2 | Workspace path normalization | `normalize_path` defined in `dial-agent/src/agent/safety/rules.rs:1441`, `dial-tools/src/security/cloud.rs:461`, `dial-tools/src/tools/net/web/fetch.rs:567` (7 files total) | `dial-core::platform` (workspace lexical norm; URL norm stays in `web/fetch.rs`) | Phase 2 |
| 3 | File type detection | 12 files matching `detect_file_type`/`mime_type`/`media_type_for`/`is_binary` | `dial-core` / `dial-tools::tools::fs` | Phase 2 |
| 4 | Token estimation | `estimate_tokens` in `dial-llm/src/llm/media.rs:173` and `dial-storage/src/storage/memory_backend/semantic_store.rs:179` (+ window meter) | One neutral owner in `dial-core` / `dial-llm` | Phase 4 |
| 5 | Runtime discovery | 25 files matching `system_program`/`find_binary`/`python_binary`/`node_binary` | `dial-core::platform::capabilities` + Phase 5 resolver | Phase 5 |
| 6 | Provider endpoint validation | 3 files (`dial-agent/src/telemetry.rs`, `dial-llm/src/config/validate.rs`, `dial-tools/src/tools/integrations/mcp/oauth.rs`) | `dial-llm::url` / `config::validate` | Phase 5 |
| 7 | Tool-name normalization | 3 files (`agent/run/tool_compat.rs`, `dial-app/src/cli/tool_flags.rs`, `dial-llm/src/config/tools/integrations.rs`) | `dial-tools::tools::surface` | Phase 2 |
| 8 | Timeout calculation | 145 files reference `timeout_secs`/`default_timeout`/`command_timeout` | Policy helper in `dial-core::runtime` | Phase 2 |
| 9 | Retry scheduling | 33 files; `is_retryable` defined in `dial-llm/src/llm/errors.rs:40`, `dial-tools/src/tools/code/lsp/client.rs:442`, `dial-tools/src/tools/exec/eval/embedded.rs:79` | Shared retry policy + adapter diagnostics | Phase 2 / 5 |
| 10 | Cancellation propagation | 8 files reference `AtomicBool.*cancel`/`is_cancelled`/`CancellationScope` | `dial-core::runtime::cancellation::Scope` | Phase 2 |
| 11 | Session loading | 7 files (`desktop/app.rs`, `dial-app/src/app/commands/session.rs`, `app/core.rs`, `app/shell/sessions.rs`, `rpc/maintenance.rs`, etc.) | `dial-storage::storage::session` | Phase 7 |
| 12 | Artifact presentation | Spread across `dial-storage::storage::artifact`, `dial-ui`, `dial-app/src/rpc`, `apps/desktop` | `Artifact` metadata contract + thin frontend renderers | Phase 6 |
| 13 | Diff generation | 9 files (`storage/checkpoint.rs`, `checkpoint/review.rs`, `tools/edit/diff.rs`, `document_transaction.rs`, `apply_patch.rs`, etc.) | Single diff owner in `dial-core` / `dial-tools` | Phase 6 |
| 14 | Model capability detection | Centralized rule tables in `dial-llm/src/llm/identity.rs` + scattered profile/flag checks in `agent/model/` | Scoped capability resolver (Pillar 10) | Phase 5 |
| 15 | Configuration merging | Spread across `dial-llm/src/config/`, `apps/cli/src/overlay.rs`, `dial-config` | Single config layer merger in `dial-config` / `config/` | Phase 6 |
| 16 | Tool-output truncation | 53 files; **`truncate_chars` defined 6 times** (`dial-core/src/text.rs:67`, `agent/window/prompt.rs:1104`, `computer/desktop/macos/ax.rs:1255`, `dial-hashline/src/text.rs:40` [standalone crate], `storage/session/message.rs:98`, `tools/net/web/content.rs:113`); **`truncate_bytes` twice** (`dial-core/src/text.rs:29`, `agent/commit/text.rs:9`) | `dial-core::text` (keep `dial-hashline` standalone) | Phase 2 |
| 17 | Failure classification | `classify_failure` in `apps/desktop/src-tauri/src/updates.rs:94` and `dial-agent/src/learn/training/gate.rs:437` (+ `failure_guidance.rs`, `llm/errors.rs`) | Typed Phase 1 diagnostic enum | Phase 1 / 3 |
| 18 | Progress calculation | Spread across `agent/workflow/progress.rs`, `agent/ui/state_ui.rs`, `dial-ui`, `apps/desktop` | Engine-owned structured state | Phase 3 / 6 |
| 19 | Standard command recognition | Scattered across `agent/verify/checks.rs`, `agent/workflow/efficiency/commands.rs`, `tools/exec/bash_interceptor.rs` | Structured check outcomes + tool contracts | Phase 3 |
| 20 | Secret redaction | 37 files call redaction; `redact_text` in `dial-redact/src/redact.rs:59` (canonical) and `dial-tools/src/setup/embeddings.rs:322` | `dial-redact` | Phase 2 |

---

## 4. String-Based Behavioral Decision Audit

- **Error-prose `.contains(...)`/`.starts_with(...)` checks (case-insensitive broadened scan, prod `.rs` outside `tests`):** **25 hits** across `dial-agent`, `dial-app`, `dial-ui`, `dial-tools`, `dial-llm` (examples: `learn/training/gate.rs:473`, `learn/runtime/task_policy.rs:151-161`, `agent/verify/verification.rs:298`, `app/shell/model_verification.rs:56`, `tools/vcs/tea.rs:365`, `tools/vcs/glab/runner.rs:183`, `tools/vcs/gh_run_watch.rs:738`, `tools/fs/suggest.rs:25,47`).
- **Tool-name string literals outside `dial-tools` (`dial-agent`, `dial-ui`, `dial-app`, prod `.rs`):** **1,359 hits**, including 40+ files doing direct `matches!(..., "bash" | "read" | "write" | "edit" | ...)`. Top owners include `agent/run/{dispatch,tool_exposure,dependency_dispatch,public_tools,tool_runner,engine}.rs`, `agent/verify/{checks,verify_tool}.rs`, `agent/safety/{approval,guard}.rs`, `agent/workers/{child,subagents}.rs`, `agent/behavior/failure_guidance.rs`.
- **Direct model-name substring/prefix checks in prod `.rs`:** **3 hits** (`dial-llm/src/llm/identity.rs:187,229` for `claude-`, `dial-llm/src/llm/decision/runtime.rs:35` for `LLAMA_ARG_`). `identity.rs` already consolidates family rules into declarative `Axis` tables; Phase 5 ensures family facts never silently grant capabilities.

---

## 5. Prompt, Tool Schema & Contract Surface Baseline

- **Central built-in prompts (`crates/dial-agent/src/agent/prompts/`):** 10 `.rs` files, **811 lines**, **52,063 bytes total**. Largest: `recovery.rs` (16,878 bytes), `system.rs` (11,238 bytes), `modes/goal.rs` (6,202 bytes), `compaction.rs` (5,905 bytes).
- **Default tool-offer serialized byte budgets (`crates/dial-agent/src/agent/run/tool_exposure.rs`):**
  - Hosted core budget: `36 * 1024` bytes (`HOSTED_CORE_SCHEMA_BYTES`)
  - Lean/local core budget: `12 * 1024` bytes (`CORE_SCHEMA_BYTES`)
- **Tool schema compatibility list (`crates/dial-tools/src/tools/surface/contracts.rs`):** **32 tools** in `ADDITIVE_PROPERTIES`.
- **RPC public contract (`crates/dial-protocol/src/`):** **196 methods** in `METHODS`, **65 events** in `EVENTS`, **10 `ErrorCode` variants**.
- **Slash-command parity (`crates/dial-app/src/rpc/parity/tests.rs`):** **11 commands** remaining in `TERMINAL_BASELINE`: `autoresearch`, `debug`, `gc`, `image`, `images`, `modelpreset`, `relay`, `security`, `setup`, `update`, `weights`.

---

## 6. State Ownership & Execution Path Map (Baseline)

| Concern | Current authoritative owner | Secondary/derived consumers |
| --- | --- | --- |
| Execution status & effects | `dial-core::runtime::execution::Execution` | `tools::surface::outcome`, journal, RPC, UI |
| Evidence envelope | `dial-core::runtime::evidence::EvidenceBundle` | `storage::artifact`, `tools::knowledge::evidence`, `agent::verify::evidence`, `agent::workflow::evidence` (**4 layers — consolidate in Phase 1/3**) |
| Cancellation | `dial-core::runtime::cancellation::Scope` | Plus ad hoc `AtomicBool` flags in 8 prod files |
| Stream journal & live bodies | `dial-core::runtime::stream_journal` + `agent::ui::state_ui` | Terminal, RPC projector, recovery |
| Turn transitions | `agent::run::turn::transition::Transition` | `engine.rs`, `turn_loop/*`, `turn_recovery.rs` |
| Completion acceptance | `agent::outcome::completion` | `verify/checks.rs` (4,831 lines), `modes/lifecycle.rs`, `workers/worker_acceptance.rs` |
| Context projection | `agent::window::projection` | `window/context.rs`, `compact/*`, `sent_notes.rs`, `snapcompact` |
| Capabilities | `dial-protocol::capabilities` + `dial-core::platform::capabilities` | `dial-llm::llm::identity`, `agent::model::local_profile`, `setup/`, UI |
| Generated TS contracts | `xtask/src/codegen.rs` | `packages/protocol/generated/{protocol,capabilities,commands}.ts`, `apps/desktop/src/core/ipc/generated.ts` |

Execution paths to unify onto Phase 2's shared lifecycle envelope: native tools, `bash`/shell (`tools/exec/shell.rs`), `bg` jobs, `eval` (QuickJS/Node), Python kernel (`tools/exec/kernel.rs`), MCP/SSH/extensions, hooks, child workers (`workers/child`), live task pool (`workers/live_tasks`), and side threads (`storage/side_thread.rs`).

---

## 7. Initial 9-Question Change-Radius Benchmark (Baseline)

| Change | Current state / estimated edit surface | Target |
| --- | --- | --- |
| 1. Add an ordinary tool | `dial-tools` impl + `contracts.rs` (`ADDITIVE_PROPERTIES`) + `catalog.rs` + `resources.rs` + `tool_exposure.rs` + `dial-agent` tool-name matches + docs/tests | Tool impl + contract declaration + contract test |
| 2. Add a provider | `dial-llm/src/llm/` adapter + `identity.rs` + `config/` + `agent/model/` + setup/UI | Provider adapter + capability declaration + fixture |
| 3. Add a configuration setting | `config/schema.rs` + `config/types` + validation + docs (+ desktop/CLI consumers where ungenerated) | 1 declaration + `cargo xtask codegen` |
| 4. Add a new execution runtime | `dial-core/platform/capabilities` + `dial-tools/exec/` + `setup/` + `agent/model/` + diagnostics | Runtime adapter + capability probe |
| 5. Add a verification method | `agent/verify/checks.rs` (4,831 lines) + mappings + receipts | Emit structured evidence through Phase 1 contract |
| 6. Add a failure category | `llm/errors.rs` + `agent/behavior/failure_guidance.rs` + `learn/training/gate.rs` + `desktop/updates.rs` + `dial-protocol/errors.rs` | 1 typed diagnostic variant |
| 7. Expose capability to another frontend | Engine owner + `rpc/` method + `docs/rpc-schema.json` + `parity.rs` + TS/client consumers | Engine action + `cargo xtask codegen` |
| 8. Change error wording | Mostly safe except 25 prose `.contains(...)`/`.starts_with(...)` sites | **0** behavioral changes |
| 9. Change task completion requirement | `agent/outcome/completion.rs` + `verify/checks.rs` + `verify/obligations.rs` + `prompts/` | 1 obligation/policy rule |

---

## 8. Deletion & Migration Map (All 15 Categories Assigned)

| Deletion category | Assigned phase |
| --- | --- |
| Internal error-string matching (25 hits) | Phase 1 (types) → Phase 3 (delete sites) |
| Tool-name lists outside `dial-tools` (1,359 literal hits) | Phase 2 (exec/effects) → Phase 3 (kernel) → Phase 9 (guard) |
| Frontend business logic | Phase 6 |
| Hand-maintained mirrored contracts | Phase 6 (`xtask codegen`) |
| Repeated execution lifecycle implementations | Phase 2 |
| Ad hoc completion flags | Phase 3 |
| Competing evidence stores (4 layers) | Phase 1 (contract) → Phase 3 (consolidate) |
| Repeated context reconstruction | Phase 4 |
| Duplicated retry logic (33 files / 3 `is_retryable`) | Phase 2 / Phase 5 |
| Obsolete compatibility branches | Phase 5 (providers) / Phase 7 (storage) |
| Repeated prompt corrections (`recovery.rs` 16.9 KB, `system.rs` 11.2 KB) | Phase 3 |
| Redundant wrappers and pass-through functions | Phase 8 |
| Dead configuration options | Phase 8 |
| Repetitive test fixtures (1,464 Rust test files) | Phase 1 (testkit) → Phase 5 (fixtures) → Phase 8 |
| Unnecessary public APIs (incl. `dial-git-panel -> dial-agent`) | Phase 8 |

---

## 9. Baseline Verification Results (Honest Status)

| Check | Status | Notes |
| --- | --- | --- |
| `cargo fmt --check` | **Passed** | Exit 0 |
| `python3.14 scripts/arch_inventory.py` | **Passed** | Wrote JSON snapshot cleanly |
| `cargo xtask codegen --check` | **Blocked (sandbox)** | `sccache: error: Operation not permitted (os error 1)` inside standard sandbox |
| `make test-bench-offline PYTHON=/opt/homebrew/bin/python3.14` | **Partial / sandbox-blocked** | 449 tests ran: 19 errors + 2 failures. Default `/usr/bin/python3` is 3.9 (no `tomllib`). With Python 3.14, 18 errors were loopback socket `PermissionError` in sandbox, 2 failures were `rust-workspace-nondefault-member` (Cargo/sccache in sandbox), and **1 real non-sandbox error** to investigate: `test_tool_audit.py::test_behavior_execution_receipt_roundtrip_and_live_opt_in` (`ValueError: behavior report must live under benchmarks/`). |
| `make test-logic` / `make test-integration` / `make test-smoke` | **Not run (Phase 0)** | Blocked by `sccache` in sandbox; run outside sandbox or when starting Phase 1 |
| Live-model `bench-headline` / Linux / Windows | **Skipped (not run)** | No model run requested; macOS host only |

---

## 10. Pending Reconciliation Note

- Pillars 01–07 and the opening of Pillar 08 from the earlier Dial conversation (outside the pasted continuation) can be merged into Phases 1–3 whenever provided.
- `test_behavior_execution_receipt_roundtrip_and_live_opt_in` should be checked before trusting `tool_audit` as a Phase 0/8 benchmark gate.
