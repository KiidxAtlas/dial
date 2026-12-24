# Rust focused-test selection

With assistance and selective verification enabled, automatic verification maps changed Rust paths to focused `cargo test` commands. The mapping lives in
`crates/dial-agent/src/agent/verify/verification.rs` and reads only `Cargo.toml` (via `toml`) and the
changed sources. It never runs `cargo metadata`.

## Mapping

- The owning package is the nearest `Cargo.toml` at or above the file. It must parse and contain a
  `[package]` table; virtual workspace manifests own nothing.
- Targets come from explicit `[lib]`, `[[bin]]`, `[[test]]`, `[[example]]` tables plus Cargo's
  auto-discovery (`src/lib.rs`, `src/main.rs`, `src/bin/*`, `tests/*.rs`, `tests/*/main.rs`,
  `examples/*`), honouring `autobins`/`autotests`/`autoexamples = false`.
- Test filter per file:
  - Crate roots and file-form test targets run the whole target; a crate root with `mod tests`
    runs `tests::`.
  - Files under `tests/<name>/` run `<module>::` against that integration target. Helpers without
    `#[test]` run the whole target.
  - `src` modules use `<module>::tests::` when they declare `mod tests` (inline or `mod tests;`),
    and `<module>::` when they hold `#[test]` items. Below a `tests` segment, a file with test
    cases selects its own module; a helper without cases selects the enclosing `tests::` subtree.
  - A `shared/` directory or a `security`, `permissions`, `sandbox`, `schema` or `schemas`
    module selects the whole owning target. A broader selection absorbs narrower filters for
    the same target in either order. This is not reverse-dependency analysis. Manifest and
    lockfile changes broaden the compile check to the workspace when available.
- Command: `cargo test --offline --manifest-path <Cargo.toml> (--lib | --bin N | --test N | --example N) [filter] --quiet -j1`.
  The package directory is quoted; the name is the Cargo target name.

## Explicit gaps

`RelatedTestPlan::limits` (from `related_test_plan_with_runner`) names root-aware gaps;
`coverage_limits` reports only path-level gaps. The agent publishes the plan's limits alongside
verification results. Gaps are never a pass:

- no owning package, virtual or unreadable manifest, or non-package manifest;
- deleted or renamed-away paths;
- files outside any registered target's source tree (shared `tests/common/mod.rs`, unregistered
  `src/bin` files, `[[test]]` autodiscovery disabled);
- crate roots or modules without their own tests (compile check only);
- non-identifier module names, absolute or parent-relative paths, unreadable or oversized sources;
- path-only: `build.rs`, `benches/`, and `Cargo.toml` changes.

Selection is bounded and syntactic, not a full Rust module resolver. `#[path]`, conditional modules,
generated tests, and ambiguous lib/bin ownership can produce incomplete or zero-test filters.
Zero-test execution is classified as unverified. Run the broader package/workspace suite to close
these coverage limits; focused green checks do not establish full feature correctness.

## Which tests to run when

- While working: the changed module (`make test-module CRATE=dial-llm MOD=llm::resilience::retry`)
  or `make check-affected`. Incremental builds are on by default.
- Before a release or a wide refactor: `make test-nextest` for the whole workspace. It leaves four
  cores free and does not retry a flaky test.

Delete a test when another one fails for the same defect, or when it only restates a default or
exact wording that no program reads. Before deleting it, break the code it covers and check that a
remaining test fails. Keep tests for permissions, sandboxing, data loss, old sessions, cancellation,
wire formats and past regressions.

## Migrating a suite without losing regressions

Keep cases beside their owner so the filters above still select them. Use one table per
observable behavior. Include the input or case name in failures; in Python use `subTest`,
and in Node register a named `test` per row. Keep separate tests where setup, failure
semantics or platform gates differ. Never merge away a name used by a behavior manifest.

- **State transitions:** drive the same object through an ordered trace and check each step,
  including repeated events and resets (provider steering and composer history).
- **Bounded properties:** exercise combinations against an independent oracle. The Git patch
  test checks all 15 nonempty subsets of four changes in both directions with `git apply
  --cached --check`. Exact patch examples still verify *which* edits were selected.
- **Scenarios:** use the existing integration fixtures. For denied writes check approval
  events, the filesystem and the model's follow-up, not just the final answer.

Run `make test-module CRATE=dial-llm MOD=llm::auth_state::catalog` or the affected native test file
first. `cargo xtask test-logic --only rust` broadens to the Rust workspace; `web`, `python`
and `contracts` select the other sections. Use `make test-logic` for all four, then
`make test-behavior` for platform scenarios and `make test-builds` for build checks.
Browser fixture tests and live provider checks require their own environments.

For a single scenario group, use `cargo test -p dial --test integration agent::tool_recovery::`
or `make test-module CRATE=dial-llm MOD=llm::provider::tests::anthropic::streams`.
The parent modules hold shared fixtures; a short test name still works as a substring
filter, but an exact filter must include the new group. Check `--list` before using `--exact`.

The six `tests/contracts/<os>-<surface>.txt` manifests include common rows with
`shared cli`, `shared desktop`, `shared unix` or `shared mcp`. Put platform exceptions in
the top-level manifest. Shared files cannot include other groups. Repeating a target and
filter is an error. Inspect the effective selection with
`cargo xtask test-behavior --os macos --print`; printing does not run the tests.

`test-logic --only web` runs the Desktop build, browser-free Node suites, drivers,
viewers and npm wrapper. From `apps/desktop`, use `pnpm test:ui` for browser scenarios.
`test-logic --only python` includes SDK, guest, benchmark, packaging and offline runtime
tests. Set `DIAL_PYTHON` to the interpreter with the CI dependencies; CI requires pytest.

From `apps/desktop`, run `node --test --test-name-pattern='session prefixes' src/commandRunner.test.mjs`
for the session lookup boundary, then `node --test src/commandRunner.test.mjs` for command routing.
Measure through process exit: pending toast timers can outlive both the assertions and Vite.
Dismiss test-owned toasts in teardown rather than forcing Node to exit.

For a Rust workspace run, put temporary fixtures **outside** the checkout. Otherwise Git
discovery in a supposedly empty fixture can find Dial's own repository, changing tool offers,
ignore rules and nested repository tests. On macOS, for example, run `TMPDIR=/tmp make test`.
On macOS the embedded-host launcher resolves symlinked Cargo target and build directories
before invoking Cargo. Using `/tmp` instead of `/private/tmp` for the same executable
reproduced a sandbox launch denial and a replay peer rejection. When invoking test binaries
directly, use physical paths for both the test executable and `DIAL_EMBEDDED_SHELL_HOST`.
The launcher also runs the host from a checked copy in `<profile>/embedded-host/`. Cargo replaces
`<profile>/dial` on each build, even when nothing changed, and macOS took about 4 seconds to first
launch the new file. That exceeded the short command deadlines in some tests.

### Measurement snapshot (macOS arm64, December 2026)

See the [repeated Rust build comparison](measurements/migration-builds.md) for three more
alternating pairs, the subsequent line and branch comparison and composer timings.
The [Desktop mutation follow-up](measurements/migration-mutations.md)
checks authorization, cancellation, recovery and persistence, including an untouched draft
that both previous suites missed.
See also [five scoped coverage comparisons](measurements/scoped-coverage.md),
[edit and verification costs](measurements/verification-cost.md),
[contract decisions](measurements/contract-decisions.md) and the
[standalone alias regression](measurements/alias-review.md).

These are local samples, not timing gates. Measure through process exit and compare the same
production code. The archive is not the baseline for every measurement:

| Comparison | Before | After |
| --- | ---: | ---: |
| Desktop command routing, before/after teardown, five alternating pairs (median) | 7.99 s | 2.11 s |
| Nine other Desktop bridge suites, before/after teardown, three pairs (median) | 9.07 s | 2.20 s |
| `dial-core` dev test build, clean, ZIP vs active atomic/text suites, one pair | 16.51 s | 16.10 s |
| Same, incremental test literal change | 1.89 s | 2.14 s |
| Same, warm no-op build | 0.39 s | 0.33 s |
| Same, full crate execution | 2.74 s | 2.90 s |

The Rust build comparison used separate target directories, `cargo test --profile dev --offline
--locked -p dial-core --lib --no-run`, and a concurrent workspace build. It predates the new
credential test. One pair does not establish faster compilation or runtime parity.
For the prebuilt `dial-llm` test executable, the full provider filter took 4.12 s (six runs).
Across all 16 provider groups the median of five-run medians was 92 ms, but the slowest group,
`anthropic::streams`, still took 4.10 s. These figures exclude Cargo and are not weighted by
how often each file changes.

For a fault-detection comparison, first verify the unmodified session-prefix case passes in
both suites. In a temporary source copy, remove each side of the `sessionByPrefix` incomplete-page
guard separately, then bypass the whole guard. The first two faults require independent cases:
a missing cursor with too few rows, and a matching count with a continuation cursor. In all
three runs, check that the failure is an unexpected resume, not a setup or import error.

For protected writes, run `platform::atomic::tests::` in isolated copies. Remove one check at
a time: private-file link count, credential link count, credential owner-only mode, directory
mode refusal (allow repair instead), or extended credential ACL refusal. The ZIP detected
2/5 and the active suite 5/5, retaining both previous failures. Require a passing unmodified
baseline and a test assertion failure for each detection, not a compiler or harness error.

For Desktop side answers the unchanged ZIP fails setup against the current bridge. Supplying
only missing `connection` and `sessions` fixture fields gave a usable comparison: 4/7 versus
7/7 faults detected. The added cases check workspace identity, session changes during a
successful poll and the saved question. V8 reported 347/1,065 generated command-runner lines
in both and 67/98 versus 71/100 observed branches. These are generated JavaScript counts
with variable denominators, not TypeScript or workspace coverage.

### Archive accountability

The ZIP with SHA-256 `3f4610bf8d088dc3da3793fadbf909dcb4f74299d43abafa48a3dddc57111f43`
passed CRC verification. At `8ab46875`, 1,538 of 1,634 originals matched HEAD at their paths;
the remaining 96 original blobs were absent from reachable Git history. Index entries are not
a permanent backup. Do not retire the ZIP until all originals are recoverable independently.
An independent local ZIP and per-file SHA-256 manifest were verified outside the checkout
for all 1,634 files, including those 96. The subsequent local commit
`aee5f63b7d84712d55795b3a54c3d6feb9a0ff45` contains the complete ZIP. Recover it
with `git show aee5f63b7d84712d55795b3a54c3d6feb9a0ff45:archive/tests/original.zip`
redirected to a new file in a binary-safe shell. The recovered bytes passed CRC,
archive SHA-256 and every individual manifest digest. Keep that commit reachable;
local Git history alone does not establish off-device recovery.

The [assertion audit](measurements/rust-assertion-audit.md) supersedes the simple name
scan below. It excludes three declarations inside generated source strings and compares
individual checks, including moves. Counts refer to the documented snapshots.

The initial working-tree audit found 1,545 files identical, 87 different and two absent.
Windows storage tests moved to `memory_backend/files/tests.rs`. A follow-up scan of 13,738
Rust test declarations found 13,361 same-path names, 363 names elsewhere and 14 without
a name match. Of the moved candidates, 357 matched text from the test attribute through
the next unindented closing brace. The other six involved restricted tool offers (3), a
timeout fixture, a provider import and steering announcements. This is triage, not a parser
or proof of equivalence: shared helpers, configuration and production code can change.

The 14 missing names break down as follows:

| Archived cases | Active check or contract change |
| --- | --- |
| Completion diagnostics (4) | `the_completion_gate_blocks_errors_not_proven_exclusively_foreign` blocks own, unlocated, mixed and uncorroborated errors. |
| Forward patch selection (3) | `forward_selection_recounts_only_selected_changes` compares complete patches for one addition, one removal and an unselected removal. |
| Composer (3) | `newline_keys_insert_and_enter_submits_without_trimming_or_sending_blanks` covers failed enhancement detection; `trimming_history_restores_the_draft_whether_the_browsed_entry_survives_or_not` checks both navigation sequences. |
| Session budget (1) | `grouped_session_byte_budget_is_independent_of_result_limit` accepts 1024 bytes now; zero checks refusal, guidance and unchanged input. |
| Removed `dial-tool-api` pagination (1) | `directory_reads_support_offset_and_limit_pagination` checks first, last and past-end pages. Directory offsets are one-based, not the old zero-based result struct. |
| Removed scoped paths and manifest lookup (1) | `paths_cannot_escape_workspace`, the `multi_root_tests` resolver cases and `workspace_member_inline_tests_use_their_own_manifest_and_lib_target` cover traversal, dangling links on Unix, missing children and nested manifest selection. |
| Removed resource claims and contract hashes (1) | `native_footprints_reject_conflicts_and_unknown_or_aliased_resources` checks read/write conflicts; `contract_digest_is_stable_across_key_order_but_tracks_parameter_types` checks digest stability, length and type sensitivity. |

The last three rows map surviving behaviors, not compatibility with the deleted API.
Keep its retirement decision open. Same-name cases and non-Rust suites still need review.

`archive/tests/original.zip` is a reference snapshot, not a test target. It stores working
tree bytes under repository-relative names, including test fixtures and mixed source files.
Selection used test/fixture paths and test declarations in tracked and non-ignored files,
excluding vendored code and local benchmark runs. It is not a complete build or a guarantee
of discovery. Inspect one original without overwriting current work, for example:

```sh
unzip -p archive/tests/original.zip crates/dial-tools/src/tools/vcs/git_patch/tests.rs
```

Compare original inputs, assertions and refusal paths before retiring cases. For deeper
checks, compare branch reports and surviving mutants on identical production revisions
where coverage and mutation tooling is available. A smaller suite or a passing focused
run is not evidence of equivalent fault detection.
