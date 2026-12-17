# Phase 9: internal compilation costs (macOS arm64)

Compared separate `git archive b803bbe9` trees, one with the Makefile and editor
register changes applied. Cargo ran offline and locked, with separate target and
build directories. Archives lack Git metadata. Other builds overlapped these
runs, so these are observations, not a controlled estimate of small differences.

## Focused tests

After building the default CLI, time `make test-module CRATE=dial-hashline MOD=tests::`
three times with `/usr/bin/time -p`. All six runs passed the same 22 tests.

| Route | First (s) | Repeat 1 | Repeat 2 | Median of three |
| --- | ---: | ---: | ---: | ---: |
| Build and smoke-check CLI first | 59.99 | 7.41 | 6.72 | 7.41 |
| Library only | 8.19 | 0.57 | 0.58 | 0.58 |

The first run includes test compilation and can include host rebuilds. The gain
is avoiding the CLI entirely, not making rustc faster. On the working tree a
fresh target passed 23 tests in 8.56 s without producing a CLI. The host remains
required for the editor in `dial-tools` (60 matching tests passed).

To check the allowlist, start with `dial-tools`, then repeatedly add every package
whose Cargo metadata dependencies include a member of this set, including dev and
optional dependencies. Of 23 library packages, 16 fell outside the set. Compared
`make -n test-module MOD=tests:: CRATE=…` with this classification for each;
workspace and unknown selections also retained the host. Recheck when adding edges.

## CLI builds

`cargo build --offline --locked -p dial --bin dial --timings`, adding
`--no-default-features` for slim. Each clean row is one sample, not a median.
RSS is the maximum reported by `/usr/bin/time -l`, not aggregate compiler memory.

| Build | Clean (s) | Repeat (s) | RSS (bytes) | Binary (bytes) | Timing units |
| --- | ---: | ---: | ---: | ---: | ---: |
| Default before | 177.66 | 1.52 | 2931326976 | 490295288 | 774 |
| Default after | 179.01 | 1.33 | 2932310016 | 490367288 | 774 |
| Slim after | 231.73 | 2.28 | 2057715712 | 406876568 | 546 |

No demonstrated whole-build or binary-size improvement. The slim sample overlapped
heavy compilation; don't interpret its wall time as a feature penalty. The macOS
linker warned about compact unwind offsets on both sides. Default incremental
storage was about 2.7–2.8 GiB. Before changes, `dial-tools` ran from 52.00 to
120.02 s, overlapping `dial-agent` (109.42–154.21 s); durations are not additive.

## Invalidation probes before changes

Append, remove, then append a trailing comment in each file in a disposable tree,
rebuilding the default CLI with `--message-format=json` each time. Count compiler
artifacts with `fresh=false`, including separate library and binary targets.
Restoring the previous file before the next group can affect the first sample.
These measure invalidation, not changes to semantics or exported types.

| Source | Seconds | Median | Non-fresh artifacts |
| --- | --- | ---: | ---: |
| UI clipboard | 22.50, 23.69, 24.64 | 23.69 | 5 |
| Agent dispatch | 41.24, 33.41, 43.62 | 41.24 | 7 |
| Shell | 66.11, 69.16, 42.63 | 66.11 | 9 |
| Storage checkpoint | 40.78, 58.83, 41.87 | 41.87 | 10 |
| LLM retry | 40.19, 33.00, 45.04 | 40.19 | 11 |
| Image configuration | 50.70, 48.47, 48.71 | 48.71 | 11 |

The immediate unchanged build had zero timing units. Switching invocation environment
and output mode later yielded one 55.95 s rebuild starting at `dial-llm`, followed
by two fully fresh runs. Cause not isolated. `dial-build-info` was non-fresh for
all six source groups; narrowing watches could make dirty-state reporting stale.

## Decisions and limits

- Scanned 67 normal internal path declarations across 24 members. Every dependency
  name appeared in source; this is not proof of necessity. Storage imports config
  and LLM APIs, tools import storage, and the Git panel uses agent commit generation.
  No direct removal or new crate boundary was justified by this scan.
- The largest generic-looking dispatch and settlement functions use lifetimes,
  not multiple type specializations. Derive counts alone don't prove unused traits.
  No profile, linker, derive or generic changes without a measured benefit.
- The production contact sheet renderer is duplicated in Desktop and tools. Neither
  should pull in the other for this helper. Register lookup already had a shared
  owner in `dial-hashline`; reuse it and publish only the names changed by the edit.
- This was a source-pattern screen, not exhaustive semantic equivalence analysis or
  symbol-level profiling. No isolated relink, profile sweep, repeated clean-build
  medians or release benchmarks. Linux and Windows checks covered `dial-hashline`
  test compilation only, not execution or the full application.
