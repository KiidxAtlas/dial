# Five focused Rust coverage comparisons

macOS arm64, isolated `git archive b803bbe9`. This is a module sample, **not** a full
workspace run. Each row counts covered lines and branch outcomes in that crate's
source, not percentages or assertions. These are the pre-follow-up results.

| Crate | Passed ZIP → active per run | Lines ZIP → active | Outcomes ZIP → active | Reference-only lines / outcomes |
|---|---:|---:|---:|---:|
| agent | 100 → 102 | 13204 → 13273 | 3175 → 3199 | 0 / 0 |
| tools | 59 → 59 | 7202 → 7202 | 1518 → 1519 | 0 / 0 |
| storage | 38 → 38 | 3290 → 3290 | 405 → 405 | 0 / 0 |
| llm | 110 → 111 | 6466 → 6495 | 991 → 992 | 1 / 1 |
| ui | 267 → 266 | 9850 → 9853 | 2716 → 2721 | 0 / 0 |

## Reproduce the sample

For each `crates/dial-<crate>/src/` directory, substitute only the following
`<module>/tests.rs` from `archive/tests/original.zip` on the reference side.
Use the same production files and dependencies for both. Pass each module with
slashes replaced by `::` and `::tests::` appended as a libtest substring filter.

- agent: `agent/verify/checks`, `agent/run/dependency_dispatch`, `agent/run/dispatch/background`
- tools: `tools/fs/files`, `security/cloud`
- storage: `storage/archive`, `storage/session/pack`, `storage/artifact/evidence`
- llm: `llm/catalog`, `llm/auth`, `llm/images`
- ui: `ui/composer`, `ui/overlay/models`

Use `RUSTFLAGS='-C instrument-coverage -Zcoverage-options=branch'`,
`CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_PROFILE_DEV_INCREMENTAL=false` and a private
build target. Build `cargo +nightly-2026-11-08 test --locked --offline --lib
--no-run --message-format=json -j6 -p dial-<crate>`. Run the reported executable
from its crate directory with `--quiet` and the filters. Keep LLVM profiles
separate by side and crate, including child processes. Merge via LLVM 23.1.5
`llvm-profdata merge -sparse` and `llvm-cov export -format=lcov` as in the
[core comparison](migration-builds.md). Use the union of three runs for agent,
tools and llm; one run each for storage and ui. Compare positive DA and BRDA
keys including file, line and branch identifiers. Exclude paths outside the
crate's `src`, relative paths containing `test` and `/fixtures/`. This lexical
filter is approximate. Both sides had identical mapped keys for each final pair.

## Compatibility and omissions

The unmodified historical overlays did not all build. Tools needed
`use std::process::Command;` in cloud tests, llm needed `use std::io::Write;`
in auth tests. Four storage digest expressions required formatting individual
bytes as `02x` instead of formatting the entire SHA-256 array with `:x`.
No production change or altered expected digest was used. Archived provider UI
events no longer compile. Archived system reads failed on the obsolete expectation
that a positive limit is an error. Both modules were excluded **on both sides**;
see [contract decisions](contract-decisions.md). These exclusions are not passes.
LLM ignored one case per side; agent ignored only the added opt-in wait benchmark
(`measure_background_wait_downtime`). A first-run gap at `agent/run/waiting.rs:97`
was absent in the three-run comparison. No timing-sensitive hit is guaranteed.

## Regression checks

- The reference-only LLM records were `llm/cancel/tcp.rs` line 288 and the
  unchanged-timeout outcome at line 285. No regression in production was inferred.
  In a temporary copy, replacing `if wanted != *current` with `if true` passed
  116 tests (the LLM filters above plus `llm::cancel::tcp::tests::`). The new
  `unchanged_timeout_skips_the_socket_option_but_a_new_timeout_is_applied` case
  failed specifically on the redundant setter. It also checks a failed setter
  leaves the cached value intact. Alone on clean code it hit line 288 once and
  the two line-285 outcomes three times and once respectively.
- Separately, shifting `Anchor::After` by one in `parse_anchor` passed the old
  `empty_put_bodies_and_sections_name_the_corrected_operation` in a temporary
  hashline copy. The revised check requires `After(3)` and body `x`, caught
  `After(4)`, and all 23 unmutated hashline unit tests passed. This is a
  targeted escape, not a claim that the entire suite would miss the mutation.
