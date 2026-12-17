# `dial-core` suite comparison (macOS arm64, December 2026)

This compares two sets of library tests on the **same production sources**, not two
revisions of the workspace. The active side was a working-tree snapshot based on
`8ab46875` (including staged changes). The ZIP side differed only in these files under
`crates/dial-core/src`, restored from [the reference ZIP](../rust-focused-tests.md#archive-accountability):

- `platform/atomic/tests.rs`
- `runtime/clock/tests.rs`
- `text/tests.rs`

To check the input snapshot, SHA-256 of the active crate's 113 `src/**/*.rs` files
concatenated in sorted relative-path component order (`sorted(Path('src').rglob('*.rs'))`)
was `8544785e24379ea38ff0a51bb7bfa4daf653c1237c88db58645b8be2d4119e8d`;
`Cargo.lock` was `033c43042081e6a15ba8f6853cfed5278da679e05f929fa4750e57ad39d7f80a`.

## Results

All three ZIP runs passed 228 tests and all three active runs passed 233. Both sides
ignored two tests per run. Times are wall seconds, in observation order within each side.

| Step | ZIP samples | Active samples | ZIP median | Active median |
| --- | --- | --- | ---: | ---: |
| Clean build | 14.4504, 15.7422, 19.7322 | 15.9418, 12.7585, 22.2438 | 15.74 | 15.94 |
| Warm no-op | 1.0161, 0.4139, 1.5510 | 0.8014, 0.8512, 2.4008 | 1.02 | 0.85 |
| Test binary | 3.5041, 2.9449, 3.6445 | 3.6226, 3.6780, 3.8259 | 3.50 | 3.68 |
| Incremental build | 3.2007, 3.6212, 3.4423 | 1.6966, 2.7320, 3.0949 | 3.44 | 2.73 |

The incremental build was faster in each active pair; test execution was slower in
each. With only three pairs, variable machine load and one literal edit, this does not
establish a general speedup, regression or workspace timing bound.

## Build and execution method

Rust and Cargo 1.100.0, default parallelism, `TMPDIR=/tmp`. Use two private source
copies outside the repository. After setup pilots, run pairs ZIP/active, active/ZIP,
ZIP/active sequentially. For **each** of the six observations:

1. Point `CARGO_TARGET_DIR` at a new empty location. From the workspace root run
   `cargo test --profile dev --offline --locked -p dial-core --lib --no-run -q`.
   This includes dependency builds, but does not flush Cargo's source or OS caches.
2. Repeat unchanged for the warm no-op.
3. Run the resulting library test binary directly with `--quiet` from `crates/dial-core`.
4. In `src/text/tests.rs` in that crate, change `truncate_bytes("hello", 10)` to
   `truncate_bytes("hello", 11)`, leaving the expected output unchanged. Repeat the
   build from step 1 with the same target and confirm the executable timestamp changed.
   Restore the original bytes before the next observation.

Use Python `time.perf_counter()` around each subprocess through successful exit, not
Cargo or libtest's internal timer. Source preparation and cleanup are outside the timers.

## Coverage: blocked before comparison

A preflight with `rustc -C instrument-coverage probe.rs` and
`LLVM_PROFILE_FILE=probe.profraw ./probe` produced a raw profile. The pinned compiler
uses LLVM 23.1.5. `llvm-profdata merge -sparse probe.profraw -o probe.profdata`
rejected raw version **11** (expected **10**) with both Homebrew LLVM 22.1.8 and
Apple LLVM 21.0.0. Rustup's matching LLVM tools were not installed. No tools were
installed, profile headers modified or unstable compiler options enabled.

With matching tools, use separate fresh targets and profile directories per side.
Set `RUSTFLAGS='-C instrument-coverage'`, rebuild as above, and run the unedited
suite with `LLVM_PROFILE_FILE` pointing to an absolute `.../%m-%p.profraw` pattern.
Merge only that side's profiles and run `llvm-cov export` on the corresponding test
binary with `-instr-profile=<merged.profdata>`. Compare covered and missed production
lines by crate-relative path and line number, excluding test modules and dependencies.
Branch coverage needs a compiler mode that actually emits branch mappings; absent
branch data is not parity. Neither line nor branch equivalence is established here.

## Follow-up: instrumented comparison at b803bbe9

On macOS ARM64, rustup's `llvm-tools` for 1.100.0 (LLVM 23.1.5) read the
profiles from the installed `nightly-2026-11-08` (also LLVM 23.1.5). In a
temporary `git archive` snapshot, restore just the three ZIP files listed above
for the reference build. Use separate target and build directories per side:

```sh
RUSTFLAGS='-C instrument-coverage -Zcoverage-options=branch' \
  cargo +nightly-2026-11-08 test --locked --offline --profile dev -p dial-core --lib --no-run
```

Run each binary four times from the crate directory, alternating order between
pairs. Collect separate profiles per run as above; use `llvm-profdata merge -sparse`
then `llvm-cov export -format=lcov`. Count distinct nonzero DA and BRDA records
across runs under `crates/dial-core/src/`, excluding relative paths containing `test`.
Compare by file and line (also block and branch for BRDA), not just percentage.

| Four-run union | ZIP overlay | Active |
|---|---:|---:|
| Passed per run (2 ignored each) | 225 | 230 |
| Lines | 5769 / 7788 | 5800 / 7788 |
| Branch outcomes | 1199 / 1756 | 1202 / 1758 |

All reference lines were hit. Two additional mapped outcomes are the sync choice at
`platform/atomic.rs:162`. The only reference-only outcome, `runtime/process.rs`
`BRDA:601,1,3`, fired in three reference runs and zero active runs. Ten more
`runtime::process::` runs per binary (nine tests each) hit that same outcome twice
on the reference and once on active. The check depends on pipe state after exit;
the difference was not reproducible as missing coverage. These are observed unions,
not deterministic guarantees. This comparison covers one crate, not the workspace.

## Composer selection cost

Five rounds on the working tree based on b803bbe9, reversing order each round.
Time `cargo test --offline --manifest-path crates/dial-ui/Cargo.toml --lib --quiet -j1`
with `time.perf_counter()` through exit, after a `--no-run` build. Append the
specified filter or none. All 15 runs passed. Times in seconds:

| Filter | Passed | Samples | Median |
|---|---:|---|---:|
| `ui::composer::tests::newline_keys_insert_and_enter_submits_without_trimming_or_sending_blanks` | 1 | 71.753, 0.419, 0.528, 0.505, 0.502 | 0.505 |
| `ui::composer::tests::` | 165 | 1.058, 0.505, 0.456, 0.490, 0.535 | 0.505 |
| None | 1557 (4 ignored) | 15.165, 17.424, 22.483, 16.310, 27.490 | 17.424 |

The module median was 97% below the crate median. Running one case before the
whole module offered no median saving over starting with the module. Keep the
71.753 s outlier: a prebuild did not guarantee a warm run. Other development
was concurrent; the cause was not isolated. This measures command latency, not
agent planning, recovery after edits, or a historical-vs-active suite speedup.
