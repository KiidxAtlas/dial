# Repeated edits, focused selection and evidence reuse

For one warm `dial-core` production edit, selecting checks took **0.53 ms** at the
median. Running the two selected Cargo commands serially took **about 3 seconds**.
Optimizing path selection would save little here. Reusing a passing check took
**under 0.3 ms** in a separate, small declared-input experiment. That saving does
**not** apply automatically to Rust: `Agent::capture_check_inputs_inner` in
`crates/dial-agent/src/agent/verify/checks.rs` accepts configured input contracts
and infers inputs for generated Python AST checks, not arbitrary Cargo commands.

## Scope and reproduction

macOS arm64, Rust 1.100.0. Copy tracked working files based on `b803bbe9` to an
isolated directory (not a clean checkout: the verification owners had local edits).
SHA-256 prefixes: `Cargo.lock` `6de1041bb4ee`, `crates/dial-core/src/text.rs`
`fec235c9da9d`, `scripts/install.sh` `e5d1846b9ee3`; under
`crates/dial-agent/src/agent/verify/`, `checks.rs` `6a277a5ab453`,
`verification.rs` `d36f993417fe`, `verify_tool.rs` `81f8c0aaa07e`.
Use an isolated target, offline Cargo, four build jobs maximum, dev/test debug
info disabled, incremental builds and a warm dependency cache. No model or network.

In the copy only, use a temporary test in `verify_tool/tests/incremental.rs` so it
can call the existing `hermetic_agent` and `incremental_config` helpers and private
agent APIs. Build with `cargo test --locked --offline -p dial-agent --lib --no-run`
and invoke the test binary directly from the copy's root with the probe filter and
`--nocapture`. Use `Instant` elapsed whole microseconds around each operation,
reported below in milliseconds. The two experiments used separate agents. For
each, the first iteration initialized the scenario; retain it separately and use
the next six alternating edits for medians. The target already contained pilot
builds. Concurrent work on the host was not controlled.

## Rust: checkpoint, select, run

Start with `Config::default()` and set `assistance.enabled` and
`assistance.selective_verification` true. Attach `Checkpoints` with separate
temporary state. For each new `begin_turn`, set `agent.step_checks.turn` and:

1. Time `before_write`, writing the whole file and incrementing
   `agent.step_checks.mutations`. In `truncate_bytes` alternate
   `max_bytes.min(text.len())` with `text.len().min(max_bytes)` (first iteration
   writes the latter). This changes compiled source, not just a timestamp.
2. Time `agent.current_focused_checks()` including obtaining changed paths from
   the checkpoint. Assert exactly two checks. In every iteration they were:

   ```sh
   cargo check --offline --all-targets --quiet --manifest-path 'crates/dial-core/Cargo.toml'
   cargo test --offline --manifest-path 'crates/dial-core/Cargo.toml' --lib 'text::tests::' --quiet -j1
   ```

3. Time each returned command via `/bin/sh -c` through captured process exit,
   in returned order. Both succeeded every time; the test command always reported
   7 passed, 225 filtered out. Add durations **within** each iteration for totals.

| Operation (ms) | First | Next six, in order | Median of six |
|---|---:|---|---:|
| Checkpoint + write | 1.188 | 0.682, 1.412, 1.313, 1.484, 1.362, 1.332 | 1.347 |
| Select | 1.949 | 0.364, 0.574, 0.531, 0.669, 0.482, 0.532 | 0.532 |
| Cargo check | 959 | 883, 842, 877, 978, 954, 861 | 880 |
| Cargo test | 2371 | 2101, 1972, 2130, 2140, 2176, 1916 | 2116 |
| Total | 3333 | 2985, 2816, 3009, 3120, 3132, 2779 | 2997 |

This is neither a full turn nor a timing of the agent's execution gate. It excludes
turn setup, patch generation, approvals, parallel scheduling and receipt handling.
In an earlier pilot with the agent built but these Cargo commands not yet warm,
the first pair took 10.07 + 16.49 seconds; the next six edit totals had a 3.86 s
median. The pilot then failed to find Cargo inside the hermetic verification
shell, including on a retry with an explicit toolchain PATH. The table uses only
the successful final probe; do not read these samples as a latency bound.

## Configured check: when a second process is avoidable

Use `incremental_config("/bin/sh -n scripts/install.sh")` with the `contract`
input paths set to just `scripts/install.sh` (16,108 bytes originally) and no
declared environment variables. This checks syntax without running the installer.
Use a fixed shell/runtime. In each iteration make four timed calls to
`agent.verify_tool` with `NullUi`. Outside the timers, advance the mutation counter
once per write. Assert success, `status=passed` and both `ran` and `reused` flags
on every call.

| In order per iteration (ms) | Result | First | Next six, in order | Median of six |
|---|---|---:|---|---:|
| Toggle `Optional destination:` / `Optional install destination:` in help text; verify `{}` | Ran | 66.654 | 21.267, 18.753, 20.318, 19.474, 19.671, 18.790 | 19.573 |
| No change; verify `{}` | Reused | 0.256 | 0.226, 0.118, 0.273, 0.269, 0.134, 0.153 | 0.190 |
| Write iteration number to unrelated `probe-note.md`; verify `{}` | Reused | 0.101 | 0.279, 0.145, 0.230, 0.249, 0.126, 0.089 | 0.188 |
| Explicit `{"targets":["contract"]}` | Ran | 27.923 | 18.427, 20.163, 20.783, 20.321, 17.427, 20.129 | 20.146 |

All 12 expected reuses in the six measured iterations avoided execution; all 12
input changes or explicit requests ran the check. The existing
`complete_inputs_reuse_across_unrelated_edits_in_check_and_gate_without_fabricating_runs`
test also passed separately. The timings cover a single file, not a workspace
input tree or a Cargo contract. The syntax check is not an installer behavior
test. Neither experiment compares archived and migrated suites, measures test
authoring time, nor establishes a cross-platform speedup or regression parity.
