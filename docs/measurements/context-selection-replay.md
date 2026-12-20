# Local context selection replay — 2026-12-18

macOS arm64, Rust 1.100.0, offline. The reference was the pre-change working files on top of 356a0dcb, **not** a clean checkout of that commit. The checkout includes concurrent changes. No provider calls, neural inference, or live task outcomes are represented here.

## Preview selection (shadow only)

The replay uses 3,200 actual Rust test discovery rows in eight batches of 400. Every nineteenth row starting at zero is a target. The query is the target function name with underscores expanded. This is intentionally a known-item lookup with unusually strong lexical overlap, not a natural-language benchmark. The three budgets reuse the same 176 targets. For a proposed group, the replay subtracts its length plus 32 bytes from the ordinary preview budget and checks the resulting combined size against the baseline. It counts previously visible targets lost as well as new hits.

| Byte limit | Ordinary hits | Candidate hits | Gained | Lost |
| ---: | ---: | ---: | ---: | ---: |
| 4096 | 24 | 176 | 152 | 0 |
| 8192 | 42 | 176 | 134 | 0 |
| 16384 | 79 | 175 | 96 | 0 |

An earlier candidate lost three previously visible targets at 16 KiB. The revised selector abstains if a visible row already matches as many distinct terms. These are development results, not held-out estimates. Live tool previews remain unchanged by this selector.

Repeat on the current tree (discovery list varies by build):

```sh
list=$(mktemp)
cargo test --offline --locked -p dial-agent --lib -- --list > "$list" &&
DIAL_TEST_LIST="$list" cargo test --offline --locked -p dial-agent --lib preview_discovery_replay -- --ignored --nocapture
```

Recorded input SHA-256: `fb032ddb3f180d72a528df3438b48c714249a696e8bb981b6702a86441945012`.

## Other paired observations

- Search: `find_recall_eval` on a frozen source tree with `dial-engine` and `dial-desktop` roots and the ten `examples/benchmarks/find-recall-cases.json` queries. Top-1 8/10, top-3 10/10 and mean reciprocal rank 0.8833 both ways. One top-three list changed; no gold rank changed. Output 103,825 → 104,146 bytes. No demonstrated recall gain.
- Diagnostics: three compiler-generated `rustc --test` logs (ordinary captured panic, early retry diagnostic, uncaptured panic). On identical input the digest functions retained 5 → 12 of the 12 panic header/assertion/value lines, or 1 → 3 complete groups. Joined digest bytes 945 → 1,004 for 26,014 input bytes. This excludes shell transport and command selection.
- Historical notes: six synthetic overflow histories, 0 → 6 exact quotes, 640 added bytes total. A full evidence budget suppressed the optional quotes. English markers only; this is not semantic correction detection.
- Recovery: synthetic chained artifact case detects 1 → 2 explicit reads. Direct net bytes +105 → +80. The separate sensitivity scenario is −66 bytes including argument costs, a possible repeat and expansion. It does not establish that the repeat was caused by clipping.

Do not enable preview replacement based on these figures. Before promotion, compare paired agent tasks across repositories and models, including success, lost evidence, recovery calls, billed and cached tokens and latency. Keep model, task, source snapshot and inference settings fixed within each pair.

## Paired agent pilot — do not promote

Local LM Studio `qwen/qwen4-35b-a3b`, macOS, isolated `dial benchmark` workspaces,
`--isolated-auth`, efficiency enabled, 4096-byte tool preview setting. A was the
unchanged snapshot; B was a disposable build inserting `[Middle excerpt]` plus the
shadow group before ordinary recovery notices. B re-clipped at limit minus group
length minus 32 and abstained on expansion. The publication counter is not a wire trace.
Both builds used offline locked Cargo builds with dev debug info off. SHA-256:

- A: `0eaf600ede3adef398a9b4a083a9a766eb003ccbd3500d07830eee8ca2d6349f`
- B: `bbc11eb960fe7293663463a79922b7b6b7cc5e7b3ce9039a048108f13b01aaf1`

[Per-case observations and shared fingerprints](context-preview-pilot.json), in
order A3 B3 B4 A4. Six synthetic log tasks per run, with real inference: inspect
via shell cat, then return a policy code (0,3,4,5) or write it with LF (1,2).
The code was midway through 150 lines except short control 5 (five lines).
Case 3 had an obsolete tail code; 4 had a diagnostic. B published one excerpt
on each of 0–3 and none on 4–5 in both runs. No explicit artifact recoveries.

| Pair | Passed A → B | Elapsed sum (s) | Tool calls | Input tokens | Output tokens | Reasoning tokens |
| --- | --- | --- | --- | --- | --- | --- |
| 3 | 6 → 5 | 69.874 → 28.500 | 19 → 17 | incomplete | incomplete | incomplete |
| 4 | 6 → 5 | 48.310 → 28.910 | 18 → 15 | 166776 → 127634 | 5411 → 2512 | 3719 → 1361 |

Both B failures were false completions on case 2: the exact `result.txt` check
for account archival failed. The reports cannot distinguish a missing file from
wrong contents. This is a repeated loss on one task, not two independent failures.
McNemar p=1 per pair does not establish parity. Of the 39,142 fewer input tokens
in pair 4, 36,653 were on that failed case. On the five shared successes the
descriptive difference was 105,466 → 102,977, with 11 → 12 tool calls. Pair 3
included one unreported failed baseline request on case 1. No cache or price
coverage; cache state was not reset. No cost or general speedup claim.

Excluded setup runs: “Run cat …” triggered the named-path completion guard on
all six tasks in both builds. Rewording as inspection fixed the ambiguity. Two
further repetitions with distinct home paths failed configuration fingerprint
matching (A 12/12, B 11/12); the scored runs used a common disposable config home.
This single-model pilot does not cover other repositories or verify preserved
evidence at the provider boundary. Keep the shipped selector shadow-only.

## Saved-output review recheck — still shadow-only

The B3 case-2 trace ended in a successful write. Its input SHA-256 matched the
compact JSON `{"action":"create","content":"S894","path":"result.txt"}`:
right code, missing LF. B4's hash differed; its exact error remains unknown.
The existing request review now checks explicit single-newline instructions
against the named data output. This is a bounded reminder, not an automatic edit
or proof of semantic correctness. A scripted turn test exercises correction and
checks that correct output needs no extra round.

[Recheck observations](context-preview-recheck.json): same A, C = B plus saved-output
review, same suite, configuration and local model, order A5 C5 C6 A6. Both C runs
published on 0–3 only. C5 repeated the B3 write hash, then ran a shell command
and passed the exact file check. Both baseline runs also recovered from that write;
the reports do not establish which reminder caused the correction.

| Pair | Passed A → C | Elapsed sum (s) | Tool calls | Input tokens | Output tokens | Reasoning tokens |
| --- | --- | --- | --- | --- | --- | --- |
| 5 | 6 → 6 | 73.676 → 81.478 | 20 → 17 | incomplete | incomplete | incomplete |
| 6 | 6 → 6 | 34.742 → 31.412 | 17 → 19 | 166812 → 167928 | 3395 → 3221 | 2057 → 1604 |

No false completions or explicit artifact recoveries in this recheck. Pair 5 had
one unreported attempt per arm. The scorecard's `per_success` divides all measured
work (failures included) by each arm's passed cases; zero successes or incomplete
paired metrics yield null. Pair 6 input per success was 27,802 → 27,988. Combined
elapsed time increased 108.418 → 112.890 seconds. No demonstrated input or time
savings, no cache or billing evidence, and no independent replication on new tasks.
This tests the combined changes, not a selector-only comparison with review on both arms.

## Expanded context accounting pilot

[Per-case counters](context-expanded.json) from the same frozen baseline (X) and
repaired experiment (Y), model and endpoint as above. Order X1 Y1 Y2 X2. The
isolated suite concatenated unchanged case blocks from `examples/benchmarks/`:
`efficiency.toml` (failing-test-repair, multi-file-change, continued-session),
`representative.toml` (typescript-boundary-javascript-caller) and `local-tasks.toml`
(research-cited-comparison). These are three disposable fixture projects, not
independent production repositories. The binaries predate per-request detail;
the scorecard uses aggregate counters already recorded on each send.

| Two repetitions combined | X | Y |
| --- | ---: | ---: |
| All checks passed | 9/10 | 9/10 |
| Prepared requests | 56 | 55 |
| System bytes | 476342 | 467833 |
| Tool schema bytes | 586544 | 574740 |
| History bytes | 304362 | 283251 |
| Transient tail bytes | 6289 | 5122 |
| Total prepared bytes | 1373537 | 1330946 |
| Post-hook stable / all message bytes | 76.3% | 73.7% |
| Reported input tokens | 369528 | 358355 |
| Elapsed seconds | 117.646 | 113.208 |

On continued-session, X1 saved the right file and compacted, but an answered
send did not count toward the required three completed turns. Y2 blocked on
the second send before compaction or delivery. Keep both failures and include
all observed sends in costs. No candidate excerpts were published, so shorter
execution is not evidence of a better selector. No provider cache telemetry.
System and tool schemas account for 77.4% / 78.3% of prepared bytes; these
are not measured token fractions or estimates of removable instructions.
The earlier A6/C6 log suite showed 67.5% / 73.0% on the same basis.

## Instruction removal pilot — rejected

[Counters and fingerprints](context-instruction-pilot.json). Same five expanded tasks,
local Qwen endpoint and isolation as above. Both builds used one disposable mixed
working snapshot (not HEAD), including goal guidance, shadow sizing and the worker
dispatch fix. Only the short build removed ``Search text with `search` action=text.``
from the shell rule. Order control1 short1 short2 control2. An earlier setup run
passed 0/5 with four unavailable checks: the CLI read `--worker` as a script path.
Both measured binaries passed a framed worker request. The later exit-note repair
was not in either binary. Cache state and concurrent machine load were uncontrolled.

| Combined repetitions | Control | Short |
| --- | ---: | ---: |
| Verified | 10/10 | 10/10 |
| Requests | 53 | 56 |
| Input tokens | 347147 | 385764 |
| Output tokens | 9186 | 10159 |
| Tool calls | 58 | 66 |
| Elapsed seconds | 107.559 | 117.033 |

All 109 preparations reconciled with the detail rows and stable system band.
Removing 39 bytes per request did not save input per success in either pair.
One contract error per arm; short1 added one on multi-file-change. No false
completions. Five distinct tasks do not establish parity or causation. Keep the rule.

Prefix labels: 20 initial, 39 history changes, 50 unchanged. No provider cache or
price evidence. Each reply exposed 11422 bytes of public function objects vs
10474 prepared schema bytes (different representations; never add). Shell was
largest at 1957 bytes. Native verify and tool_search were offered 109 times each
but never invoked. That does not justify removing verification or discovery.

### Adaptive sizing replay (supersedes the initial replay for current code)

Using the same discovery procedure with `cargo test -q` for the list (SHA-256
`dc04ba1ca980bd6fd4f522b0bdea3d8c2a471d8474dd1bc1c0441180fc56e1ba`),
the shadow plan now abstains on diagnostics and protects matching edge rows.
It tries trimming an extra eighth before falling back to ordinary group sizing.

| Limit | Ordinary hits / 176 | Extra hits | Lost | Downsized | Simulated bytes saved |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 4096 | 24 | 38 | 0 | 12 | 7284 |
| 8192 | 42 | 29 | 0 | 6 | 7014 |
| 16384 | 78 | 23 | 0 | 1 | 2738 |

No live proposals in the instruction pilot. These synthetic savings neither
establish task-level gains nor test adaptive delivery. Keep previews shadow-only.

## Selective exposure pilot — no promotion

[Per-case counters, contracts and separate prefix samples](context-exposure-pilot.json).
Local Qwen, same expanded fixtures and control executable as the instruction pilot.
In the disposable snapshot with full search guidance, skip `finish` in
`stable_core_tools_with` when `tool_search` is eligible and in the catalog.
Order selective1, baseline1, baseline2, selective2. The benchmark fingerprints
match on fixture source, configuration and suite, not executable. This is a
working snapshot, not a clean HEAD comparison. Other host workloads were active.

| Five distinct cases, twice | Control | Selective |
| --- | ---: | ---: |
| Verified | 8/10 | 9/10 |
| Requests / traced replies | 56 / 56 | 59 / 57 |
| Public function bytes per traced reply | 11422 | 11171 |
| Tool calls / contract errors | 67 / 0 | 59 / 2 |
| Elapsed seconds, all attempts | 164.260 | 222.216 |

`glob` filled the vacated slot and enlarged public `search`; `verify` and
`tool_search` remained offered on all traced replies. This was a substitution,
not a pure removal. Citation checks improved in both repetitions (one control
false completion). Selective1 lost continued-session: compaction declined a
larger projected request, and the trace was incomplete. Selective2's TypeScript
case has incomplete usage. Do not compare combined token totals or infer safety.
Pair 1 input per success was 49613 vs 48712, pair 2 unavailable. TypeScript
took longer in both pairs. No evidence for a default change.

### Independent local prefix timing

Direct loopback Chat Completions, no Dial tools, one warm-up pair then four
observations per condition in interleaved order. Seed each pair with one user
message: `Record NNN A`, newline, 256 copies of `The green oak stood near the river.`
each followed by a newline, then `Return A` (NNN = zero-padded pair index from 000).
Repeat unchanged or replace A with B in the header or tail only. Temperature 0,
max tokens 1. Every response reported 2335 input tokens and one completion token.
JSON prefix rows are condition, seed ms, repeat ms. Median repeat round-trip:
49.49 ms identical, 51.04 ms tail edit, 825.61 ms header edit. This is consistent
with prefix reuse on this endpoint, not a measured hit rate, billing reduction,
or end-to-end Dial speedup. No provider cache counters were returned.

## Protocol for further paired evaluation

Use `dial benchmark --report` on separate baseline and treatment executables built
from the same snapshot. The treatment must actually publish the selected group
within the existing budget in an isolated experiment. Current builds only record
shadow proposals. Different binary hashes alone do **not** establish exposure.
Retain a treatment delivery count and verify protected evidence and recovery links
against the actual model-visible transcript. Do not score shadow proposals as deliveries.

Freeze fixtures, checks, profiles, model revisions and sampling settings. Include
long reads, noisy failures, multi-file edits and short no-clipping controls across
repositories. Alternate run order across independent repetitions; keep cold and
warm cache trials separate. Analyze each model profile separately:

```sh
python3 examples/benchmarks/preview_scorecard.py baseline.json candidate.json
```

The offline scorecard checks source, suite and configuration fingerprints, pairs
case IDs and reports gained and lost tasks. Totals include failed attempts; null
means unavailable or incomplete, not free. Reasoning and cache counts are breakdowns,
not extra tokens to add. The exact two-sided McNemar test uses discordant cases;
do not pool repeated tasks as independent samples or infer non-inferiority from a
large p-value. Predeclare acceptable margins and sample size before collecting data.
The scorecard cannot prove critical evidence preservation, provider billing, model
identity behind a mutable endpoint, or safety to promote. Missing evidence blocks
those conclusions.

`history_growth_bytes` and `tool_schema_growth_bytes` sum positive changes between
consecutive prepared requests within each turn. They exclude the first request;
later compaction cannot cancel earlier growth. They are diagnostics, not extra
bytes to add to totals. Missing, truncated or inconsistent request rows give null.

### Coverage and promotion gates

Run `python3.12 examples/benchmarks/context_matrix.py` to reproduce the
[offline inventory](context-matrix.json). Of 143 case entries in 26 suites,
100 fit the nine quotas, including the five expanded pilot cases. The 58 new
cases are in `examples/benchmarks/context-{features,investigate,journeys,maintenance,recovery}.toml`.
Dial's parser checks the manifests and fixture paths. Counts are not executions
or independent repositories. Requested compaction does not guarantee compaction;
final-state safety checks cannot exclude transient actions. Require independent
outcome checks and held-out fixtures before promotion.

Keep each change isolated. Require non-inferiority on verified outcomes,
no critical evidence loss or permission bypass, and no supported increase in
false completions. Inspect paired contract errors even when overall totals tie.
Require lower input per verified success without offsetting generation, cost,
cache or median/tail latency regressions. Missing provider telemetry, incomplete
traces and untested routes are gaps, not passes. Replicate across model families
and operating systems before making any adaptive policy the default.
