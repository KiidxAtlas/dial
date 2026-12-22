# Dial architectural redesign: less code, fewer decisions to maintain

**Implemented · 2026-12-21.** All five workstreams replaced parallel implementations and migrated their callers. The measured change is **2,312 fewer production Rust lines** against the uncommitted sources at the start of this pass. This is not a release qualification or a model performance claim.

## Structural redesign: results

The comparison uses `git diff --no-index --no-renames --numstat` against a snapshot of 2,565 Rust sources in `crates/dial-{agent,app,llm,tools,ui}/src` and `apps/cli/src`, **not HEAD**. It includes the deleted ledger and its test module, and the new resume tests. Categories follow `scripts/arch_inventory.py`. Test changes in `tests/integration/architecture.rs` are outside this snapshot.

| Area | One owner now replaces | Production + / − | Tests + / − |
| --- | --- | ---: | ---: |
| Work and verification | `TodoList` persists scoped tasks. `Obligations` separates all reportable tasks from current required steps for completion, retry and next action. Requirement coverage and linked checks share revision and ambiguity rules. No `TaskLedger` or `strict_blocker_from` callers remain. | 219 / 294 | 174 / 122 |
| Agent lifecycle | Child turns propagate errors to `finish` instead of reconstructing failures at each exit. Exhaustion still preserves findings, history and receipts. | 295 / 591 | 55 / 2 |
| Context | `HistoryTail` carries a complete cut and its cost. Selection and projection share history accounting without charging fixed messages twice or splitting tool groups. | 232 / 354 | 19 / 2 |
| Execution | `ForegroundRun::finish` publishes capture, interruptions, artifacts and process facts. `ShellExit` retains distinct child, worker and in-process cleanup and diagnostics. | 393 / 502 | 108 / 75 |
| Providers | `Exchange` forwards one attempt with its profile, limits, cancellation and event sinks. `Wire::proxy` routes compatible protocols; adapters still own authentication and request shaping. | 388 / 827 | 210 / 218 |
| Configuration | `field!` derives the dotted key and accessor together, except for explicit stored names. `numeric!` maps an inclusive range to editor metadata without turning the step into a validation rule. | 191 / 1,215 | 9 / 1 |
| Application | `ReadJobs::dispatch` owns admission and replies for six RPC lanes. Lane limits, cancellation, connection identity and error codes remain distinct. | 329 / 576 | 56 / 10 |
| Test wiring | Resolve the relay child from its module and check the certificate fixture path at compile time. | 0 / 0 | 4 / 4 |
| **Total: 62 production files, 31 test files** | **−2,312 production, +201 tests; −2,111 raw lines overall** | **2,047 / 4,359** | **635 / 434** |

Two boundaries surfaced in verification. A complete failed shell capture can include Dial's artifact link; diagnosis excludes only the matching trailer, not arbitrary output. A restricted unattended run without discovery must not defer its only eligible core action. Neither change makes a missing check pass or grants additional permissions.

**Verification on macOS.** `cargo test --locked --lib` across the four affected crates passed on the final per-crate runs: `dial-agent` 3,348 (11 ignored), `dial-tools` 3,288 (31 ignored), `dial-llm` 1,569 (16 ignored), `dial-app` 1,365 (1 ignored). `cargo test --locked -p dial --test integration -- architecture:: compatibility:: shell_sessions:: cli_print::rpc_lifecycle::` passed 96 (1 ignored: requires fixed localhost ports). `make preflight-quick` passed, including formatting, workspace Clippy, codegen, 37 tool audits and 51 architecture tests already included in the integration count. `git diff --check` passed. All 409 typed schema key/accessor pairs matched the snapshot in order within each file.

**Fresh verification (uncommitted checkout).** `make preflight-fresh` passed all seven stages on macOS, including CLI and Desktop behavior, native builds and the CLI artifact contract. Nextest reported 14,012 passed (two marked leaky), 96 skipped. `make test-bench-offline PYTHON=python` passed 449 tests after the audit manifest, filters and roster reader were aligned with moved modules. The coordination subprocess now selects its helper by module path. The repeated-read fixture uses complete rows: a clipped 3,600-byte line is not eligible for reuse.

**Reproduction.** Used `DIAL_PYTHON=python`, `CARGO_INCREMENTAL=0`, the embedded host and a short private temporary directory under `/private/tmp` to stay within macOS socket path limits. An installed MLX model affected two app defaults tests; both passed with an empty temporary `HF_HUB_CACHE` without changing selection policy. The macOS linker previously warned about compact unwind encoding limits.

**Platform limits.** With `RUSTC_WRAPPER` cleared for Zig, `cargo xtask test-builds --mode cross --os linux` passed x86-64 GNU, x86-64 musl, ARM64 musl and the slim check. Windows GNU `cargo check --locked --profile ci -p dial --target x86_64-pc-windows-gnu` passed after making the agent's existing `shlex` dependency portable. MSVC lacked `assert.h`. Cross-checks do not establish native Linux or Windows behavior. Repeat preflight on the release commit and run matched live-model benchmarks before claiming token, latency or task-success improvements.

These five workstreams replace the ten-phase checklist. They identify places to look for removable complexity, not a sequence of systems to build. The [original inventory](measurements/architectural-redesign-baseline.md) preserves the ownership map, duplicate candidates, change scenarios and historical checks. Use [ARCHITECTURE.md](../ARCHITECTURE.md) for current boundaries and invariants.

## Shared turn phases and state owners · 2026-12-21

- **Shared by parent and worker:** `run/settlement.rs` (image capture, command advice, result presentation, attached images), `Admission` in `dispatching/dependency_dispatch.rs`, and `Truncation::is_setback` for output limits. Permissions, persistence, UI and accounting stay separate: those differences are intended.
- **Worker drift fixed:** repeated-read evidence, `image_gen` attachments, and advancing answers being charged as failed recovery.
- **State:** `StepChecks` holds `OncePerTurn` (hints that fire once) and `OutsideEffects` (effects checkpoints cannot see). `Agent` holds `BackgroundWaits` and `SteeringQueues`.
- **Dispatch:** `dispatch/discovery.rs` owns tool search and loading; `dispatch/turn_control.rs` owns `todo`, `ask` and `finish`. `settle_call` delegates eval and shell check verdicts. Authorization order in `dispatch_inner` is unchanged.
- **One agent loop:** `run/turn/step.rs` owns phase order and the refusal, truncation, malformed-call and empty-reply decisions. A worker is an `Agent` with a grant and runs the same turn, including overflow recovery, guidance regeneration, tool dispatch and history; an architecture test rejects a second loop.
- **Completion rules:** no rule was shown to be redundant, so none was removed; four delivery reviews now share one precondition. Candidates for matched benchmark runs: the caller-interface, performance, reference-tool, unread-input and self-confirming reviews in `completion_advice`.
- **Architecture suite:** removed the empty-directory, token-estimate and hex-loop scans. They checked style, not layering, contracts or security.

- **Size:** production Rust +2,353 / −2,379 lines and tests +398 / −114 since this stage began, including concurrent edits. The gain is shared behavior and clearer ownership, not less code.
- **Checks on macOS:** `make preflight-fresh` passed, including 14,016 Rust tests (96 skipped). `cargo check` passed for `x86_64-pc-windows-gnu` (four unused-code warnings) and `x86_64-unknown-linux-gnu`. No tests ran on Windows or Linux, and the MSVC target is unchecked.

## Tool families · 2026-12-21

A scan found 113 hand-written groups of three or more tool names in 52 production files. Many are deliberate, different policies. The groups that repeated a whole family now ask `dial-tools/src/tools/surface/families.rs`: `is_file_edit`, `is_file_search` and `changes_named_files`. Consumers with extra tools name only the extras.

- **Drift fixed:** approval prompts said `/undo` could not restore `revert_edit` or notebook changes, although both are checkpointed. ACP reported `ast_edit`, `revert_edit` and `ast_search` as `other`.
- **Guard:** `tool_families_have_one_owner` rejects a `matches!` outside the owner that lists a whole family. It does not inspect `match` arms or constant arrays.
- **Cost:** about 19 more production lines, including the 30-line owner. The gain is one place to add a member, not less code.
- **Next candidate:** speculation eligibility is repeated in `exec/speculation.rs`, `dispatching/tool_runner.rs` and `workers/child.rs`.
- **Unresolved:** LSP file renames and formatting also reach the checkpoint observer in places, but their prompts still say there is no checkpoint. Confirm what `/undo` restores before changing that text.

## Previous wiring and cleanup · 2026-12-21

| Decision | What changed | Production + / − | Tests + / − |
| --- | --- | ---: | ---: |
| Resume and compaction | `intent::runtime_user_request` builds the same projection for exact carry and goal continuation. A visible, unchanged record replaces a second copy of the trail, not the guidance. `commit_compaction` commits the validated candidate instead of rebuilding the retained tail and reapplying provider transformations. | 75 / 100 | 117 / 0 |
| Foreground output | Embedded and system commands use the capture result for artifact labeling and `omit_inline_link` for redundant trailers. Stopping before EOF means partial output, even without a read error. Failed commands retain the link. | 21 / 11 | 53 / 1 |
| **Final pass relative to its start** | Four production files **−15**; four test files **+169**. Earlier edits to the same shell files are excluded. | **96 / 111** | **170 / 1** |

**Matched replay.** `resumed_goal_reuses_only_the_complete_visible_intent` closes and reopens the journal and projects a continuation. The continuation fell from **889 to 702 UTF-8 bytes**; the earlier constraint and current steering each appeared once instead of twice. The test also checks pending work, an evidence reference, unverified claims, changed provenance, a changed draft and clipped or unmarked carry. The speculative-compaction cases preserve new messages once, with and without signed thinking. This measures one fixture, not provider tokens, latency or task success.

**Checks on macOS:** `cargo test --locked` selections passed for `dial-agent` (382 passed, 1 ignored), `dial-tools` (134 passed, 1 ignored) and `dial-llm` (18 passed). The existing integration binary ran 51 architecture checks against the working tree. `cargo clippy --locked -p dial-agent -p dial-tools --all-targets -- -D warnings` and `cargo xtask test-logic --only contracts --no-clippy` passed, including formatting, code generation and 37 tool audits. The shell tests used the existing local CLI as `DIAL_EMBEDDED_SHELL_HOST`.

**Remaining verification:** run `make preflight-fresh` from a reproducible checkout with sufficient disk space, check platform behavior on Windows and Linux, and use paired live runs before claiming model savings. The focused checks do not substitute for those gates. No change to public session formats, authorization or provider-specific replay rules is required for this pass.

## Earlier wiring checkpoint · 2026-12-21

**Implemented:** the following decisions now have one owner. The counts are raw `git diff --numstat` lines from the index to the working tree, including concurrent edits in these files. They are not a comparison to HEAD or a claim about the entire repository.

| Decision and scope | Production + / − | Tests + / − |
| --- | ---: | ---: |
| **Completion.** `TodoList::open_tasks` feeds progress, turn summaries, evidence and `Obligations`. `working_state::open_deliverables` feeds blockers, the check-passed notice and the borrowed obligation list. `checks` classifies shell receipts once per observation. Scope: `todo`, `working_state`, `turn_loop`, `obligations`, `checks` and their changed tests. | 175 / 199 | 383 / 14 |
| **Model interaction.** In `dial-llm/src/llm`, request and compaction paths share endpoint defaults, native routing, subscription access, retry initialization and billing. Tool offers share projection; provider wire formats stay separate. | 327 / 587 | 107 / 13 |
| **Execution.** In `dial-tools/src/tools/exec`, `execution::stopped` preserves specific diagnostics and `shell::finish_foreground` publishes process, launch and retention facts for one-shot, in-process and worker commands. The net addition buys typed reasons and prevents worker launch metadata from replacing process facts. | 105 / 92 | 111 / 37 |
| **Application.** `Agent::rule_draft` owns attempts, feedback, amendments and candidate selection. Terminal `/rule` and RPC `rule_author` keep their review, permission and save flows. Includes the actor and fake-server tests. | 95 / 119 | 98 / 18 |
| **Total: 31 production files (−295), 14 test files (+617)** | **702 / 997** | **699 / 82** |

**Intentional boundaries.** Evidence serializes full tasks, including retained steps and optional follow-ups; only current required steps gate delivery. Counting open items does not validate historical state, and a reported claim does not establish a passing check. A malformed record still blocks completion. Do not cache obligations across verification runs that may change the evidence. Custom summary endpoints resolve credentials and billing against their own URL. Shell backends own process cleanup, not the diagnostic mapper.

**macOS verification:** `cargo test --locked` passed the `dial-llm` library (1,569 passed, 16 ignored), targeted agent completion, evidence, todo and rule cases (211 passed), shell, execution, Git guard, background and workspace cases (226 passed, 1 ignored, `DIAL_EMBEDDED_SHELL_HOST` set to the local CLI), RPC rule, parity and diagnostics cases (6 passed), and the architecture integration suite (51 passed). `cargo xtask test-logic --only contracts --no-clippy` passed including codegen and 37 tool audits. Separate `cargo clippy --locked -p dial-llm -p dial-tools -p dial-agent -p dial-app --all-targets -- -D warnings`, `cargo fmt --check` and `git diff --check` passed. This is not a full release preflight, a Windows/Linux run or a live provider benchmark.

<details>
<summary>Earlier checkpoints and test environments (historical; superseded interfaces and counts)</summary>

### Completed checkpoint: `turn_changed_paths`, single-lookup contract check, `Obligations`/`settlement` & Workstream 3 boundary/cancel wiring (2026-12-21)

- **Workstream 1 (net `-22` production lines across 3 files: `+33 / -55`; tests `+51 / -0`):**
  1. **`checks.rs` (`+18 / -34`):** Extracted `turn_changed_paths(&self) -> Vec<PathBuf>` and reused it across `contract_completion_blocker`, `disclosed_failure`, and `validate_completion`; called `evidence.current_status(&check.command, revision)` once per required check in `contract_completion_blocker` instead of twice per missing check. Added `contract_completion_blocker_tracks_missing_shell_and_evidence_status` in [`checks/tests.rs`](../crates/dial-agent/src/agent/verify/checks/tests.rs).
  2. **`obligations.rs` (`+3 / -3`):** Derived `blocked_deliverables` from `open_deliverables.iter().any(|item| item["status"] == "blocked")` instead of rescanning `working["deliverables"]`.
  3. **`settlement.rs` (`+12 / -18`):** Combined the two consecutive `TurnOutcome::Completed` blocker guards (`workflow_contracts.blocker()` then `strict_blocker(...)`) with `.or_else(...)`, preserving exact short-circuit order.
- **Workstream 3 (net `+11` production lines across 4 files: `+18 / -7`):**
  1. **Cross-crate workspace-refusal constants:** Added `Workspace::OUTSIDE_WORKSPACE_ASK_HINT` and `Workspace::PROTECTED_STORAGE_REFUSAL` in [`dial-tools/src/tools/mod.rs`](../crates/dial-tools/src/tools/mod.rs) (`+7 / -2`) and replaced the duplicated prose literals in [`engine.rs`](../crates/dial-agent/src/agent/run/engine.rs) (`+2 / -2`) and [`failure_guidance.rs`](../crates/dial-agent/src/agent/behavior/failure_guidance.rs) (`+1 / -1`).
  2. **Typed pre-start cancellation in `bg`:** Replaced both raw `ToolOutput::err("cancelled before background action")` returns in [`background/mod.rs`](../crates/dial-tools/src/tools/exec/background/mod.rs) (`+8 / -2`) with `crate::tools::exec::execution::cancelled("bg", ...)`, setting `ToolStatus::Aborted`, `Effects::None`, and `DiagnosticCode::Cancelled`.
- **Verification (exact results, `--config 'build.rustc-wrapper=""'` for sandboxed Cargo):**
  - `rustfmt --edition 2024 --check` on `checks.rs`, `checks/tests.rs`, `obligations.rs`, `settlement.rs`, `tools/mod.rs`, `engine.rs`, and `failure_guidance.rs`: **passed**. *(Skipped formatting unrelated peer edits in `background/mod.rs`, `background/tests.rs`, `git_guard.rs`, `shell.rs`, and `shell/tests.rs`.)*
  - `cargo test --locked -p dial-agent --lib --` (Workstream 1 selection: `contract_completion_blocker_tracks_missing_shell_and_evidence_status`, `completion_evidence_reconciliation_matches_direct_across_link_states`, `unresolved_check_links_block_completion_with_exact_reason`, `current_shell_pass_does_not_satisfy_unobserved_or_stale_named_check`, `deliverable_contract_gates_claims_independently_of_cited_refs_and_strict_mode`, `reconciliation_distinguishes_claims_current_checks_and_stale_evidence`, `obligations::`, `requirements::`, `task_ledger::`, `outcome::completion::`): **50 passed; 0 failed** (`0.40s`).
  - `cargo test --locked -p dial-agent --lib -- agent::behavior::failure_guidance::tests::`: **28 passed; 0 failed** (`0.02s`).
  - `cargo test --locked -p dial-agent --lib -- agent::run::engine::tests::`: **77 passed; 0 failed** (`0.21s`).
  - `cargo test --locked -p dial-tools --lib -- tools::tests:: tools::exec::execution:: tools::exec::background::tests::`: **65 passed; 34 failed** (all `tools::tests::` passed; the 34 failures are sandboxed nested test-binary spawns returning `running 0 tests` / exit 0 and loopback port probes in `background::tests::` and `bash_pty_*`).
  - `cargo clippy --locked -p dial-agent --all-targets`: **passed (0 warnings; sandbox `swiftc` warning only)**.
  - `cargo clippy --locked -p dial-tools --all-targets`: **passed (0 warnings in `dial-tools`; 1 pre-existing peer `collapsible_if` warning in `dial-llm/src/llm/local/local_hints.rs:235` and sandbox `swiftc` warning)**.
  - **Not run / sandbox-gated:** Nested subprocess/PTY/loopback tests in `dial-tools`, Linux/Windows builds, Apple on-device Swift build, and live-model benchmarks.

### Completed checkpoint: `validate_completion` auto-run & single-snapshot `strict_blocker` (2026-12-21)

- **Changes (net `-2` production lines across 2 files: `+77 / -79`; tests `+8 / -0`):**
  1. **Deduplicated auto-run loop in `validate_completion` ([`checks.rs`](../crates/dial-agent/src/agent/verify/checks.rs), `+67 / -78` net `-11`):** Extracted `run_uncounted_missing_checks` so both `strict_requirements` and `contract.is_active()` share the `"missing" | "stale" | "not_observed"` filter and `step_checks.observations` save/restore invariant while preserving sequential execution order.
  2. **Reused `coverage` snapshot in `non_run_completion_blockers` ([`requirements.rs`](../crates/dial-agent/src/agent/verify/requirements.rs), `+10 / -1`):** Extracted `strict_blocker_from(config, &coverage)` (`strict_blocker` delegates to it for `settlement.rs` and tests) so `non_run_completion_blockers` computes `requirements::snapshot` once for both `deliverable_blocker` and `strict_blocker_from`. Added parity assertions in [`requirements/tests.rs`](../crates/dial-agent/src/agent/verify/requirements/tests.rs).
- **Verification (exact results, `--config 'build.rustc-wrapper=""'` for sandboxed Cargo):**
  - `rustfmt --edition 2024 --check` on `checks.rs`, `requirements.rs`, and `requirements/tests.rs`: **passed**.
  - `cargo test --locked -p dial-agent --lib -- agent::verify::requirements:: agent::verify::checks::tests::completion_evidence_reconciliation_matches_direct_across_link_states agent::verify::checks::tests::deliverable_contract_gates_claims_independently_of_cited_refs_and_strict_mode agent::verify::checks::tests::reconciliation_distinguishes_claims_current_checks_and_stale_evidence agent::verify::checks::tests::current_shell_pass_does_not_satisfy_unobserved_or_stale_named_check agent::verify::checks::tests::unresolved_check_links_block_completion_with_exact_reason agent::verify::obligations:: agent::workflow::task_ledger:: agent::outcome::completion::`: **49 passed; 0 failed** (`0.42s`).
  - `cargo clippy --locked -p dial-agent --all-targets`: **passed (0 warnings; sandbox `swiftc` warning only)**.
  - **Not run / sandbox-gated:** Nested `sandbox-exec` tests, loopback HTTP tests, Linux/Windows builds, Apple on-device Swift build, and live-model benchmarks.

### Peer-reported checkpoint: Workstream 2 tool-offer filtering & Messages schema consolidation (2026-12-21)

- **Reported by peer session `c934f1dd8aef76eede0f4bbda884fcb6` (not independently re-run in this session):**
  - `dial-llm/src/llm/tool_codec/tool_offer.rs::project_tools` shares callable/allowed filtering and avoids cloning then replacing the whole `tools` list.
  - `dial-llm/src/llm/provider.rs::project_anthropic_parameters` consumes discarded branches without cloning and preserves order.
  - Index → worktree delta: production `+84 / −131` (net `−47`), tests net `+65`.
  - Peer-reported verification: `cargo test --locked -p dial-llm --lib --quiet` (`1568 passed, 16 ignored`), scoped `fmt` and `diff --check` passed on macOS. No live benchmark or token-saving claims.

### Completed checkpoint: single-pass `completion_evidence` & dead/duplicate deletions (2026-12-21)

- **Changes (net `-26` production lines across 7 files: `+27 / -53`):**
  1. **`completion_evidence` single-pass links & requirements ([`checks.rs`](../crates/dial-agent/src/agent/verify/checks.rs), `+16 / -7`):** Extracted `reconciliation_from(working, &links, &coverage)` and `unpassed_check_links_from(&links)` so `completion_evidence` computes `deliverable_check_links` and `verify::requirements::snapshot` once instead of twice, while keeping `deliverable_reconciliation(&self, working)` unchanged for `agent/base/accessors.rs` and `agent/modes/advisor.rs`. Added `completion_evidence_reconciliation_matches_direct_across_link_states` in [`checks/tests.rs`](../crates/dial-agent/src/agent/verify/checks/tests.rs) verifying identical JSON for `unpassed_check_links`, `deliverable_coverage`, `requirements`, and `reconciliation` across unobserved, ambiguous, stale, and passed links.
  2. **Removed dead `TaskLedger::sync_todos` ([`task_ledger.rs`](../crates/dial-agent/src/agent/workflow/task_ledger.rs), `+0 / -13`):** Deleted the `#[cfg_attr(not(test), allow(dead_code))]` helper (zero production callers) and unused `PacketCache` import; updated [`task_ledger/tests.rs`](../crates/dial-agent/src/agent/workflow/task_ledger/tests.rs) to call `TaskLedger::store_todos`.
  3. **Removed dead `RoundEvaluation::hard_stop` ([`progress_machine.rs`](../crates/dial-agent/src/agent/run/turn/progress_machine.rs), `+0 / -5`; [`settle.rs`](../crates/dial-agent/src/agent/run/turn/settle.rs), `+0 / -1`):** Deleted the `#[cfg_attr(not(test), allow(dead_code))]` field, redundant `RoundSignals::repeat_streak`, and duplicate `repeated_call_hard_stop` call inside `evaluate_round` (`settle.rs` already called it before `evaluate_round`); updated [`progress_machine/tests.rs`](../crates/dial-agent/src/agent/run/turn/progress_machine/tests.rs) to assert `repeated_call_hard_stop` directly.
  4. **Removed duplicate `redact_value` ([`diagnostics.rs`](../crates/dial-app/src/rpc/admin/diagnostics.rs), `+9 / -19`):** Deleted the private recursive copy and reused `crate::storage::redact::redact_value(&mut recorded_checks)`; updated [`diagnostics/tests.rs`](../crates/dial-app/src/rpc/admin/diagnostics/tests.rs).
  5. **Collapsed two pass-through `truncate_chars` wrappers:** Replaced `agent/window/prompt.rs::truncate_chars` with `pub use dial_core::text::clip_single_line as truncate_chars;` (`+1 / -3`), and deleted the single-use private wrapper in `dial-computer/src/computer/desktop/macos/ax.rs` (`+1 / -5`).
- **Remaining `allow(dead_code)` / duplicate checks left untouched (distinct policies):** `memory_backend::redact_value` strips `dial_provider_content`/`reasoning_content`; `embeddings::redact_text` redacts dynamic per-server env secrets; `embedded::is_retryable` (`io::Error`) and `lsp::is_retryable` (`RpcError`) check distinct error types; `tea.rs`/`glab/runner.rs` parse external CLI stderr; `vmware/binding.rs::is_loopback` intentionally rejects `localhost`; `schedule.rs::write_atomic_with_sync` takes a `sync` hook for fault-injection tests.
- **Verification (exact results, `--config 'build.rustc-wrapper=""'` for sandboxed Cargo):**
  - `rustfmt --edition 2024 --check` on all 11 touched Rust files (including updated test files): **passed**.
  - `cargo test --locked -p dial-agent --lib -- agent::verify::checks::tests::completion_evidence_reconciliation_matches_direct_across_link_states` (+ 13 other `checks`/`obligations`/`task_ledger` tests): **14 passed; 0 failed**.
  - `cargo test --locked -p dial-agent --lib -- agent::workflow::task_ledger:: agent::run::turn::progress_machine:: agent::window::prompt::tests::truncate_chars_folds_every_line_break_and_counts_characters`: **6 passed; 0 failed**.
  - `cargo test --locked -p dial-app --lib -- rpc::admin::diagnostics::`: **1 passed; 0 failed**.
  - `cargo test --locked -p dial --test integration -- architecture::`: **51 passed; 0 failed**.
  - `cargo clippy --locked -p dial-computer -p dial-agent -p dial-app --all-targets`: **passed (0 warnings; sandbox `swiftc` warning only)**.
  - **Not run / sandbox-gated:** Nested `sandbox-exec` tests, loopback HTTP tests, Linux/Windows builds, Apple on-device Swift build, and live-model benchmarks.
  - Note: Unstaged concurrent edits in `crates/dial-llm/` and `crates/dial-agent/src/agent/prompts/system.rs` were preserved untouched and are not counted in the 7-file delta above.

### Completed checkpoint: collect open deliverables once (2026-12-21)

- **Change:** Added `Obligations::into_open_deliverables(self) -> Vec<Value>` in [`obligations.rs`](../crates/dial-agent/src/agent/verify/obligations.rs) and removed both direct `working_state::open_deliverables` and `working_state::completion_blocker` calls from [`completion_evidence`](../crates/dial-agent/src/agent/verify/checks.rs) (now reading `obligations.completion_blocker().is_some()` and `obligations.into_open_deliverables()` from the single `TaskLedger::obligations` snapshot).
- **Remaining callers:** `working_state::completion_blocker` now has only one production caller (`obligations.rs:129`). `working_state::open_deliverables` has two: `obligations.rs:55` and the UI notice closure in `checks.rs:653` (where no `Obligations` snapshot is in scope).
- **Line delta (production):** `checks.rs` `+4 / -5`, `obligations.rs` `+4 / -0` (net **`+3` production lines**).
- **Change scenario 9 result:** This removed repeated collection/projection inside `completion_evidence`, **not** a policy consolidation — completion policy still spans `agent/outcome/completion.rs`, `agent/verify/checks.rs`, `agent/verify/obligations.rs`, `agent/workflow/working_state.rs`, and `prompts/`.
- **Test coverage fix & additions ([`checks/tests.rs`](../crates/dial-agent/src/agent/verify/checks/tests.rs)):**
  - Fixed baseline failure in `retained_task_blocked_step_and_follow_up_separate_reporting_from_blockers`: `set_deliverables` overwrote `control_state` and dropped `current_instruction_entry_id`.
  - Extended `malformed_stored_deliverables_block_completion_without_panicking` with an unreadable deliverable status (`"bogus"`).
  - Added `current_shell_pass_does_not_satisfy_unobserved_or_stale_named_check`.
- **Verification (exact results, `--config 'build.rustc-wrapper=""'` for sandboxed Cargo):**
  - `rustfmt --edition 2024 --check` on the 3 touched files: **passed**.
  - `cargo clippy --locked -p dial-agent --all-targets`: **passed (0 warnings; sandbox `swiftc` warning only)**.
  - `cargo test --locked -p dial-agent --lib -- agent::verify::obligations:: agent::workflow::task_ledger:: agent::verify::checks::tests::`: **65 passed; 26 failed** (baseline was 59 passed, 27 failed: the 1 real failure was the `set_deliverables` bug above, now fixed; the 26 failures are nested macOS `sandbox-exec` probe exits inside this sandbox).
  - **Not run / sandbox-gated:** `optional_blocked_follow_up_is_retained_without_blocking_completed_delivery` failed on loopback HTTP (`io: Operation not permitted (os error 1)`); nested `sandbox-exec` checks, Linux/Windows builds, and Apple on-device Swift build were not runnable in this sandbox.

</details>

## Cleanup checkpoint (2026-12-21)

Removed functions with no caller in Rust, tests, docs or scripts, plus the code only they used (context health, exact run and relocation claims, checked config publication). Merged seven duplicate helpers into existing owners and deleted `apps/desktop/timer-bench.nqwHqt`, a committed copy of Desktop sources. Rust production lines: +61 / −642 (net −581); the copy was a further 20,224 lines.

Kept on purpose:

- `dial-client` methods and the daemon shutdown handle: callers may live outside this repository.
- Child `Approver` overrides: their bodies match, but the trait default is the fail-closed path for approvers that do not override it.
- The Desktop contact-sheet renderer: Desktop does not depend on `dial-tools`, so sharing it needs a new lower-layer owner.

**Resolved:** `voice.tts.lead_in_ms` had no effect because `voice/tts/lead_in.rs` was never compiled in. It is now connected to file and streamed playback.

## Five workstreams

Prioritize decisions repeated across production paths or costing an extra model turn. After the first change, rank candidates by callers affected, code that can actually be removed, runtime cost and regression risk. Work on one independently reversible change at a time.

| Workstream | Candidate for deletion | How to verify the result |
| --- | --- | --- |
| **1. Agent kernel** | Repeated completion checks, parent/worker retry decisions, progress reconstruction and prompt corrections that restate enforced policy. | Change one rule in fewer places. Replay accept/reject, retry/stop and worker wakeup cases; no extra turns or false completion. |
| **2. Model interaction** | Rebuilt summaries and repeated reminders across compaction and resume; duplicate capability or tool-offer conversions in providers. | Compare requests for a fixed history. Preserve referenced reads, pending work, cacheable prefixes and provider wire fixtures. Measure input and reasoning tokens. |
| **3. Execution** | Parallel effect classification, timeout calculations and result handling across foreground, background and child jobs. | Exercise success, denial, cancellation, timeout, lost output and unknown effects. Keep permissions, artifact integrity and backend-specific cleanup intact. |
| **4. Application boundaries** | Engine policy repeated in RPC, CLI, TUI, Desktop or mobile; mirrored configuration validation and session reconstruction. | Change one rule in the engine. Compare client actions and refusal codes, check generated contracts and replay supported sessions and checkpoints. |
| **5. Maintenance, alongside every change** | Unused adapters, exports, dependencies, test setup and speculative abstractions, including those added during this redesign. | Check external consumers, platform features and supported versions. Preserve named test scenarios. Retire compatibility code only at a documented migration boundary. |

## How to decide what to keep

- **Before editing**, name the decision, callers, existing owner and code expected to disappear. Save a focused passing case and a near miss. For a bug, reproduce the failure first. If the paths implement different policy, stop or narrow the change.
- **Prefer subtraction.** Call an existing implementation directly. Add an abstraction only when it removes more complexity than it introduces. Migrate callers and delete the old path together. If a caller must remain, name it and leave that consolidation open.
- **Prove the result.** Rerun the same cases, check for remaining callers and compare the files needed to change the rule. Count production additions and deletions across all affected files, including new ones. Separate tests, generated code and unrelated edits. Explain any net growth with a concrete maintenance or runtime benefit.
- **Keep the change reversible.** Do not accept lost behavior, weaker authorization, missing evidence or platform regressions. If the only gain is a smaller file, a new type or a moved function, do not report simplification. Byte-identical prompt deduplication saves maintenance, not model tokens.

Follow [repository checks and compatibility rules](../AGENTS.md). Run focused tests first, then affected integration, contract, codegen and platform checks. At a release checkpoint run `make preflight-fresh` from a reproducible checkout. Record missing model, device or OS coverage explicitly; a local pass does not establish cross-platform parity.

## Outcome scorecard

**2026-12-22 working tree based on `8d354e7c`.** The [baseline JSON](measurements/architectural-redesign-baseline.json) and this inventory include uncommitted work. These are whole-tree observations, not savings attributable to the refactor. Re-run `python scripts/arch_inventory.py` with the same scope; keep the original baseline unchanged.

| Inventory | Baseline | Working tree | Change |
| --- | ---: | ---: | ---: |
| Production code lines (Rust, web, Python) | 781,357 | 765,461 | −15,896 |
| Rust production code lines | 690,593 | 673,143 | −17,450 |
| Rust production files | 1,832 | 1,891 | +59 |
| Rust production files ≥800 raw lines | 252 | 247 | −5 |
| Rust production functions ≥150 lines | 359 | 335 | −24 |

The inventory counts 673,143 Rust + 63,678 web + 28,640 Python code lines. The baseline JSON's Python count (27,189) differs from the historical Markdown snapshot (27,143). Neither file moves nor the removal of a benchmark copy should be counted as production simplification.

The latest cleanup shares read admission and checkpoint lookups, worker question and capture callbacks, background wait formatting, media assembly, and Desktop visibility and wait predicates. Across those 18 production files the scoped raw diff is +371/−530, separate from tests and inventory tooling. Keep permission routing separate: remote workers send requests to the owner while isolated workers must translate paths. Before consolidating more wait logic, check which operations consume output and which only preview it.

| Report for each change | Before and after |
| --- | --- |
| Maintenance | Decision owners and callers, implementations deleted, production lines added/removed/net, files needed for the same change scenario. |
| Correctness | Named cases passed, failed, ignored or not run; compatibility, permission and evidence checks; remaining exceptions. |
| Agent behavior | Task outcomes, elapsed time, model requests, tool calls, reasoning tokens, input/output tokens and unnecessary retries per matched task. |

No matched runtime improvement is established by the inventory. For model-facing changes, replay the same inputs first. Compare benchmarks side by side using the same tasks, model, settings, budgets, tools and environment. Report successes and failures across all eligible trials before comparing cost on paired successes. Separate skipped or ineligible trials from failures, and unavailable metrics from zero. `make test-bench-offline` checks the harness, not live agent performance.

Keep before/after evidence with the change. Update this plan at checkpoints with the next concrete deletion candidate and unresolved risks, not a running log of edits.

<details>
<summary>Transition notes from the previous plan (2026-12-21)</summary>

These entries preserve the latest implementation notes. The numbers and checkboxes refer only to the retired checklist, not current acceptance or independent verification. The intermediate JSON snapshot predates the working-tree measurement above.

- [x] **3.4 Consolidate failure classification, recovery & retry policy:** Added typed-diagnostic-first `task_policy::recovery_hint_for(tool, diagnostic, output)` in `crates/dial-agent/src/learn/runtime/task_policy.rs` (deduplicating the 7 shared `HINT_*` recovery strings across typed and legacy paths), migrated both callers (`agent/run/turn/round/settle.rs` and `agent/workers/child/turn.rs`), replaced `select_tools`'s string error check (`dispatch.rs`) with typed `SelectToolsError`, and wired `dial-tools` execution producers (`exec/execution.rs`, `exec/shell.rs`, `exec/shell/inprocess.rs`, `exec/background/mod.rs`, `exec/git_guard.rs`) to populate `Execution.diagnostic` (`Cancelled`, `Timeout`, `PermissionDenied`). *(Remaining legacy prose rules in `failure_guidance.rs` / `task_policy.rs` stay only for untyped producers.)*
- [ ] **8.1 Remove all temporary migration adapters & shims** added during Phases 1–7. *(Slice done: retired the last `#[deprecated]` shim in the workspace — `crates/dial-agent/src/learn/training/download.rs`, deprecated since `0.3.4` with zero prod callers — removed its re-exports/`#[allow(deprecated)]` suppressions in `learn/mod.rs` and `learn/runtime/mod.rs`, and removed its alias-only test in `tests/integration/compatibility.rs`.)*
- [ ] **8.3 Collapse unnecessary pass-through wrappers & empty/tiny modules:** *Slices done:* replaced pass-through wrapper bodies in `crates/dial-storage/src/storage/session/message.rs` (`truncate_chars`) and `crates/dial-agent/src/commit/text.rs` (`truncate_bytes`, `take_chars`, `collapse_ws`) with direct `dial_core::text` re-exports; removed the private `truncate` wrapper in `crates/dial-tools/src/tools/integrations/mcp/names.rs` (calling `dial_core::text::take_chars` directly); replaced duplicate `sha256_hex`/`digest`/`hash`/`digest_hex` helpers across `apps/desktop/src-tauri/src/{files.rs,types.rs,types/history.rs,types/source.rs}` and `crates/dial-storage/src/storage/content/snapcompact.rs` with `dial_core::sha256_hex`; replaced hand-rolled atomic writes in `apps/desktop/src-tauri/src/{files.rs,launcher.rs}` with `dial_core::platform::atomic::write_replacing` (proper Windows replace/DACL semantics); eliminated 19 hand-rolled `while !...is_char_boundary` truncation loops across `apps/desktop/src-tauri`, `dial-ui`, `dial-git-panel`, `dial-app`, and `dial-agent` (plus `dial-tool-calls` and `dial-client` via std `floor_char_boundary`), and collapsed `dial-core/src/runtime/structural.rs::squash`, `dial-computer/src/computer/desktop/ax.rs::escaped_truncated`, and `dial-agent/src/agent/safety/hooks.rs::clip_to` onto `dial_core::text`. *(Broader repository wrapper cleanup remains open.)*
- [ ] **8.9 Full scorecard re-measurement:** The intermediate `scripts/arch_inventory.py` snapshot in `docs/measurements/architectural-redesign-post.json` records Rust prod `776,596 → 778,377` raw (`+1,781`) / `690,593 → 691,931` code (`+1,338`, `1,832 → 1,901` files), Rust test `455,001 → 457,245` raw (`+2,244`), Web prod `71,036 → 71,090` raw (`+54`), Web generated `2,924 → 2,953` raw (`+29`, `4 → 5` files), and Python unchanged (`31,252` prod / `12,117` test raw). Repeat after Phase 3/5/6/7 consolidation and Phase 8 deletions, then compare every scorecard metric with the Phase 0 baseline before closing this item (the 25–40% overall reduction target is **not** achieved yet).
- [x] **9.1 Extend `tests/integration/architecture.rs` with new automated rules** *(9 guards kept with positive/negative fixture tests: `ui_does_not_branch_on_error_prose`, `no_model_name_prefix_checks_outside_dial_llm`, `frontends_do_not_classify_provider_errors`, `frontends_do_not_import_agent_completion_or_verify_policy`, `ui_frontends_do_not_access_tool_exec_or_effects`, `contract_selectors_resolve_to_real_paths`, `embedded_assets_are_not_gitignored`, `no_handrolled_loopback_host_checks`, and `no_handrolled_char_boundary_truncation_loops`; `FLAT_DIR_ALLOWLIST = &[]`; remaining rules follow future Phase 3/6/7 work)*:

</details>
