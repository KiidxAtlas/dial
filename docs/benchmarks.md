# Benchmarks and measurement

Benchmark suites, efficiency measurement, workflow regression checks, configuration comparisons and assistance ablation.

For the proposed sequence of repair, advice and cache experiments and their rollout criteria, see the [coding harness roadmap](harness-roadmap.md).

## Web-grounded coding: `web_grounded.py`

Compare **no web**, **conventional search** (DuckDuckGo, quick intent), **contextual Exa**
(docs/code/debug intent) and **contextual Exa with explicit local verification**. This is a
workflow comparison, not an isolated ranking of search engines. All arms may run tests; only
the last must demonstrate a passing local behavior check on the final change. Search is optional
outside the smoke probe. No-web disables network in Dial's sandbox settings and removes the web
integrations. The other policies use a fixed provider and prompt; off-policy `web_search` calls
invalidate the trial. Check traces for other network paths before accepting a comparison.

The seven short Python tasks cover strict `map` and new `fnmatch` docs, a `distutils` migration,
explaining a `pathlib` upstream change, stale asyncio advice, conflicting argparse color guidance,
and a fully specified local invoice regression as a no-search control. These are fixed 3.14
targets, not a rolling freshness test. Only describe them as post-cutoff for a model with a
documented earlier cutoff, and record that cutoff and the run date with any published result.

Run on macOS or Linux with CPython 3.14, a **rebuilt** `dial` from this checkout on PATH,
a signed-in Anthropic subscription in `~/.dial` and an Exa key saved there in Web Search
settings. A nonblank `EXA_API_KEY` overrides the saved key. Otherwise the runner checks
`auth_providers` metadata and sets `DIAL_BENCH_SHARED_EXA=1` only for the two Exa arms.
Dial itself resolves the Exa endpoint from the shared subscription directory; the runner
does not export or copy the saved key. A saved entry does not establish validity. Repeat
smoke if the credential source changes.

**Live commands spend quota and execute untrusted generated code with `--yes`.** Trials use
Dial's Dev sandbox; the independent Python verifier requires `sandbox-exec` on macOS or
`/usr/bin/bwrap` with usable namespaces on Linux. Still use a disposable isolated host
without unrelated secrets: Dev allows broad reads and online arms allow network access.
Choose new private directories outside any checkout. Offline tests need no keys or network.

```sh
python3.14 -m unittest discover -s examples/benchmarks -p 'test_web_grounded.py'
bench=examples/benchmarks/web_grounded.py
python3.14 "$bench" smoke ~/web-smoke --model "$MODEL" --confirm-live
# Inspect ~/web-smoke/strict-map-exa/agent/trace.md and the recorded search result first.
python3.14 "$bench" run ~/web-run --gate ~/web-smoke --model "$MODEL" --confirm-live
# After annotating trial reviews, rebuild without a model:
python3.14 "$bench" report ~/web-run
```

The smoke probe runs one separate Exa task, requiring a successful search and complete trace
before issuing a gate for the same binary, model and Python version. The full run executes
28 sequential trials in seeded rotating order, fresh state per trial, 120-second agent budget,
one attempt. Agent or capture failures interrupt the run; `trials.json` retains completed rows.
Never present partial results as a matched run. Per-trial `agent/` includes the first prepared
request, stream, stderr, state/journals, provenance and `trial_trace.py` Markdown/JSON traces
with available reasoning (not hidden thinking), tool arguments/results, harness messages and
per-request usage including review. These files, workspaces and verifier output are unredacted;
keep them private. Review actual search results for bot walls or provider failures.

`report.json` includes `complete_matrix` and, only for a complete run, `exa_minus_conventional`.
Positive success and citation-support deltas favor Exa; positive mean seconds or USD mean it
took longer or cost more. Wins and losses identify cases solved by only one workflow. Unknown
review or billing data is not a zero. Duplicate and unknown case/mode pairs are rejected.

Fill each trial's `review.json` using the evidence, not an answer's confidence:

- `requirements_met`: boolean for all requested behavior and explanations, including the local
  check in verified mode. Success also requires the independent check in `check.json`.
- `failed_attempts`: number of distinct implementations shown wrong by checks, including a
  failing final submission; exclude baseline reproduction, repeated checks and infrastructure errors.
- `supported` and `citations`: count supported and total claim/source pairs. Read each cited
  passage for the target version; a matching domain or URL is not enough. Use 0/0 for no citations.
- `search_usd`: actual attributable search charge, including retries (0 if known free); leave
  unknown amounts `null`. Do not equate a tool invocation with a billed request.

`report.json` includes per-mode success, elapsed time to each accepted final solution (not first
green test), all-attempt agent seconds and search USD per solve, input/output tokens, failed
attempts, pooled citation support and the fraction of local-control trials that searched.
Unreviewed or undefined rates stay null. One control per arm is diagnostic, not a stable estimate.

## Interactive comparisons: `/benchmark`

In a Dial session, run `/benchmark` (or `/benchmark open`) to open the **local browser workspace**.
Select installed agents and compatible task suites, enter the shared model ID, repetitions and
per-turn timeout, then confirm quota use and local command execution. Opening the workspace does
not run a model. This is a browser-based picker and live scoreboard launched from the terminal,
not a new terminal overlay. `/benchmark status` returns its URL; `/benchmark stop` requests
cancellation and shuts down that workspace (a workspace that does not answer within three seconds
is killed). Existing `/benchmark <suite.toml> [flags]` commands still use the native benchmark CLI.

The workspace requires **Python 3.11+ and a Dial checkout** containing `examples/benchmarks/`,
on macOS or Linux (trials use POSIX process groups and `/bin/sh` checks; Windows is unsupported).
From another project, set `DIAL_BENCHMARK_ROOT` to that checkout before starting Dial. It reuses
`cross_agent.py` for execution, scoring, usage parsing and balanced trial order. Agent definitions
come from `examples/benchmarks/cross-agent.toml`: **Dial, OMP, Claude Code and Hermes**.
Unavailable executables are disabled, not installed. Each CLI needs its own authentication;
Dial's subscription login does not authenticate OMP. The shared model must be the provider's
exact ID (for example, **`claude-sonnet-4-6`**, not `claude-sonnet-4.6`). The known rejected spelling
is refused before running any trials. Availability is not proof of authentication or a live
provider connection. Harbor and SWE-bench
retain their separate provisioned runners and **are not selectable in this workspace yet**.
Suites needing native observations/integrations or missing fixtures are disabled. Portable checks
are scored equally; excluded checks remain explicit in the final report. Suites with overlapping
case IDs must be run separately. The workspace limits selections to 1000 sequential trials.

Live results update after each graded trial, with the current agent/case visible while it runs.
The per-agent scoreboard and final image include total/median/p95 wall time, requests, tool calls,
tool errors, delegations, input, uncached input, cache-read, cache-write and output tokens.
The browser additionally shows all-attempt wall/tokens per success, usage medians, observed tool
names/models and Dial efficiency coverage; individual trial details expose checks, exit codes,
redacted error excerpts, private stderr-log paths and available efficiency counters.
Cache read/write are **included in input**, not additional prompt tokens. Each usage measurement
has its own known-trial coverage; totals cover only those known trials, not a zero-filled estimate
of the whole run. Failed attempts with reported usage remain included. Request counts are those
reported by each adapter, not an independent count of network retries. Claude Code requests count
unique streamed assistant message IDs. Hermes sidecars report main-session tokens/requests;
tool counts, tool errors and delegated usage are unknown without session evidence. Prices are not
invented and no cost estimate is derived from an unverified pricing table.

All failures count in all-attempt wall times; grading/diagnostic capture is outside that timer.
Explicit authentication, model-not-found and unsupported-CLI startup errors disable only the
affected agent's remaining trials, and only when the failing trial made no tool calls (an agent
that already ran tools got past setup, and its stderr can echo tool output). They are retained as
**skipped**, never task-check failures; other agents continue. Ordinary execution/check failures
do not disable later trials. Model IDs are not validated by name; the agent CLI's own rejection is
the evidence. If the runner itself crashes, its traceback is kept privately in the run's
`logs/runner-error.txt`. The page
distinguishes aggregate errors across all agents from each agent's own errors. Open a trial for
its reason; fix credentials in that agent separately before starting another comparison.
Runs with skips are incomplete; runs where every invocation fails are invalid, not a measured
zero score. Cancellation stops the active agent/check process group and retains completed evidence.

The CLIs execute with approval prompts bypassed. A disposable working directory is **not a
sandbox**: only select trusted agents/suites. OMP, Claude Code and Hermes retain installed state.
Claude Code maps thinking-off to `alwaysThinkingEnabled:false` with low effort; Hermes maps it
to `--reasoning none`. Other thinking levels map explicitly to each CLI's options. The runner
applies the existing turn timeout/grace to CLIs without a native wall-clock flag.

Each run creates a unique private `benchmarks/runs/<timestamp>-<id>/` directory containing the
selection, incremental `progress.json`, final `report.json`, private per-turn logs and automatically
generated **`comparison.svg`**. The workspace shows the image and offers SVG, JSON and **PNG**
downloads (PNG conversion runs in the browser). Partial/invalid images carry their actual status.
No generative image service is used. Raw logs and reports may contain private material; inspect
before sharing. Do not interpret offline fixture checks as live-model quality evidence.

After updating the checkout, finish/cancel any active run, then `/benchmark stop` and `/benchmark`
to restart the Python workspace with the new code. Merely refreshing an older running controller
does not update its Python implementation. Existing saved runs are not rewritten.

**Settings are separate.** Dial trials have a fresh `DIAL_HOME` and discard ambient `DIAL_*`
overrides before applying the explicit agent environment. Only the declared subscription-auth
home is shared; provider credential environment variables remain available for authentication.
Personal settings are never rewritten. This measures the selected executable's shipped defaults,
not a claim that those defaults are optimal. Other agents retain their declared installed state;
the page and image disclose that asymmetry. Keep model, thinking, suite and executable identities
matched when comparing results. Promote tuning to everyday settings only after a matched run
demonstrates the desired quality/cost/latency tradeoff.

Native RPC exposes the same launch owner with `{"method":"benchmark","params":{"action":"open"}}`
(`status` and `stop` are also accepted). The returned capability-scoped loopback URL serves the
selection page and a frontend-neutral API: `GET api/catalog`, `GET api/state`, `POST api/start`
(`agents`, `suites`, `model`, `thinking`, `repetitions`, `timeout`, `confirm:true`), and
`POST api/cancel`. POSTs require JSON and `X-Dial-Benchmark: 1`; cross-origin requests and
unexpected Hosts are refused. The URL is private. ACP does not expose this capability.

Offline contracts: `python3 -m unittest discover -s examples/benchmarks -p 'test_benchmark_dashboard.py'`.

The `examples/benchmarks/lifecycle-efficiency.toml` slice covers a self-contained answer, a read-only
workspace investigation and a completed calculator fix. The investigation must identify both the
actual and expected arithmetic operation; a quiet, efficient but wrong answer fails. Run it deliberately with a configured model:

```sh
dial benchmark examples/benchmarks/lifecycle-efficiency.toml --report benchmarks/lifecycle.json
```

Compare provider-reported input/cache tokens, requests and per-turn efficiency counters:
`questions_before_investigation`, `completion_nudges`, `incomplete_stops`, `full_builds` and
`delivered_answer_bytes`. `tool_rounds`, `tool_round_calls` and `single_call_rounds` (by tool) give
calls per tool-calling reply; a single-call reply is an observation, not proof that the call could
have shared a reply, because its arguments may have depended on the previous result. Missing
counters in older reports remain unknown rather than becoming
zero. A completion nudge or incomplete stop is a controller observation, not an English-promise
classifier or proof of task quality. Independent outcome checks remain necessary. Deterministic
`llm::fake` lifecycle tests cover both completion surfaces, premature questions, unchanged schema
and system bytes, settled check reuse and zero default self-review. They establish controller
behavior, not live-model improvement. No live baseline result is implied by the suite's presence.

### First-turn cache reuse across repositories

`examples/benchmarks/first_turn_cache.py` probes one Anthropic API model on POSIX with Python 3.11+.
Without `--live` it prints the sequence and never starts Dial. With `--live` and an
`ANTHROPIC_API_KEY`, it makes up to five paid invocations of the selected binary:

```sh
python3 examples/benchmarks/first_turn_cache.py --model claude-sonnet-4-6
python3 examples/benchmarks/first_turn_cache.py --model claude-sonnet-4-6 --dial target/debug/dial --live
```

It seeds one synthetic Git workspace, repeats it in a fresh session as a same-repo control, then
starts fresh sessions in three other workspaces. Each workspace has a distinct code word in its
instructions. Only the correct word, one model request without tool calls, and reported token and
cache usage qualify as an observation. The report includes the binary fingerprint and per-session
cache-read, cache-write and uncached input tokens. It does not include credentials or transcripts.
A zero cross-repo read with a warm same-repo control is useful baseline evidence; if the control
does not read cached tokens, the probe does not establish whether switching repos caused a miss.
The seed is not guaranteed cold: the provider may already have cached a shared prefix.
Use matching models and compare binaries before changing the engine's cache policy.

### Replay: workspace lookup versus execution

`examples/benchmarks/discovery-routing.toml` replays five small tasks without telling the model
which tool to choose: locate a transcript preview by filename, find code by behavior, search for a
literal label, run one regression test, and build a catalog. Each case grades the answer or the
resulting files independently of tool choice. To measure the updated engine with a configured
model, run from this checkout using a `dial` binary built from it:

```sh
dial benchmark examples/benchmarks/discovery-routing.toml --report discovery-routing-report.json
python3 examples/benchmarks/discovery_routing.py discovery-routing-report.json
```

The scorer reports main-agent dispatch, not first-call choice or proof of which call produced an
artifact. A complete trace must show the preferred tool (Find or Glob for filenames, Find for
behavior, Search for literal text, Verify for the focused test, Bash for the build); the first four
must not dispatch Bash. Missing or partial traces have an unknown route. To check the fixtures and
grader **without a model** (Python 3.11+):

```sh
python3 -m unittest discover -s examples/benchmarks -p 'test_discovery_routing.py'
```

For the source directory map, offline checks and fixture ownership, start with
[the benchmark tooling index](../examples/benchmarks/README.md). Runnable non-benchmark samples
are listed in [the examples index](../examples/README.md).

The scripted provider extracts acceptance goals with a line-by-line scan rather than a
backtracking wildcard, so repeated goal prefixes in supplied conversation text do not
stall the offline harness. `test_smoke.py` covers both goal preservation and this input.

Local benchmark workspaces and reports live in `benchmarks/`, outside Cargo's disposable
`target/`. Downloaded datasets,
environments, binaries and private traces stay ignored by Git and Docker; committed tooling
and fixture inputs remain in `examples/benchmarks/`. Historical records retain their original
paths and bytes: resolve a recorded `target/harbor-*` path under `benchmarks/harbor-*` instead.

**Invalid runs.** A benchmark run in which no case shows any model activity (for example, every case fails immediately with an agent error before a model request) is reported as an invalid run and fails the command, instead of being reported as a 0 score. The JSON report records the reason in `invalid_run`, and each case keeps its `evidence.agent_error_detail`; fix the setup problem before comparing results.

**Failure text.** `evidence.tool_error_details` holds the error text of up to 16 failed tool calls per case,
and `evidence.failed_response` holds the final reply of a case that did not pass. Each text is limited to
2 KiB and recognized secrets are redacted, but it can still quote file contents, paths or arguments.
Check a report before sharing it.

## Harbor pilot diagnostic records

The local Harbor comparison at `benchmarks/harbor-current/` attaches versioned `diagnostics` to
each trial through `examples/benchmarks/harbor_diagnostics.py`. This is offline postprocessing
of retained logs, not another model run, a changed score, or a replacement for the official verifier.
Historical, supplemental evidence and three-way comparison batches remain separate.

The records include:

- Source byte counts, SHA-256 identities and relative-file/line retrieval pointers.
- Deduplicated model requests, model/phase, numeric policy selection and usage fields, finish
  reasons and available runtime latency measurements. Cache traffic retains producer semantics;
  token totals are not inferred dollar costs.
- Tool call/result links, argument/result hashes and byte counts, repeat-argument counts,
  observed call-to-result intervals, execution/error status, process/capture metadata and
  changed-path counts. Arguments and output bodies are not copied into the diagnostic export.
  Dial's final execution ledger also supplies automatic focused-check completions that are not
  model-message journal entries. Matching call identities are linked, not counted twice; runtime
  checks are labelled separately. Ledger-only records keep unavailable bodies and call-to-result
  intervals explicit, even when their status and execution duration are known.
- Pattern observations for unchanged reads, withheld calls, permissions, missing artifacts,
  disabled PTYs, missing dependencies, timeouts and provider retries. These labels and exact
  argument repetitions are not proof of wasted work or causal attribution.
- Separate environment setup, agent setup, agent execution and verifier intervals, plus official
  CTRF per-test status/duration and available completion/reliability metadata. Agent-reported
  completion does not override a failing official test.
- Explicit missing/malformed/oversized-source, missing latency/result and aggregate-versus-trace
  reconciliation gaps. Incomplete tool/error coverage leaves the diagnostic error total unknown,
  not zero. This does not rewrite producer-reported aggregate counters.
- `wall_clock_exceeds_agent_elapsed` when Harbor's agent-execution interval exceeds the agent's own
  `elapsed_sec` by more than 30 seconds and half the elapsed time. Agent clocks such as Dial's are
  monotonic and skip host sleep; a flagged trial's timing is unreliable, not slow.
- A batch overview with a task/agent outcome matrix, failed official cases, excluded/missing/
  duplicate/unexpected trials, and job-level completion/error/retry counters—even jobs without
  trial results remain visible. Each attempt stays distinct; an empty selection is not a measured zero.
- Recorded agent/model/provider identity, task-checksum compatibility, exit status, reported cost
  and configured resource/timeout overrides. Overrides are not measurements of effective resources;
  recorded agent identity is not proof of per-trial executable identity.
- Per-agent timing, token/cache traffic, provider backoff, inference/storage/projection counters,
  request phases and per-tool error/repetition summaries. Numeric summaries include samples,
  expected samples, completeness, observed sum, total, minimum, median, nearest-rank p95 and maximum.
  Incomplete totals stay null. Request latency coverage must reconcile within **each trial**:
  extra traces in one trial cannot cancel missing traces in another. Overlapping request/tool sums
  are not wall-clock controller overhead. Provider, Harbor and verifier retries remain separate.
- Official passes / scored attempts and unscored count, followed by requests and elapsed time for
  **passing attempts only**. Compare these per matching task; a fast failure is not a speedup.
  On a single reconciled Dial journal, `observed_repeat_checks` counts marked checks rerunning a
  matching foreground command (or registered helper) since the last observed file change. It is
  not a count of unnecessary checks. `requests_from_first_mismatch_to_artifact_write` measures
  request distance from the first observed mismatch to the last later write matching a declared
  check path exactly. A shell mismatch needs a completed failing check with expected/actual output;
  a registered code failure without a recorded path cannot identify the repaired artifact.
  Only official passes contribute to aggregate repair distance. Missing links, unmarked exploratory
  output and incompatible traces are not evidence of zero repair cost.

For an artifact comparison, freeze both binaries, task sources, verifier, image and effort. Include
a normal-runtime control, a missing-runtime task and a semantic disagreement case. The pilot fixture
`examples/benchmarks/harbor-fixtures/unicode-word-groups/` uses the existing ARM64 Python image:
Python's Unicode `\w+` splits `e\u0301x` into two matches, while Unicode-mode Perl keeps one. The
official verifier evaluates the requested Python semantics independently of the agent's helper.

For the existing pilot, regenerate a **separate** supplemental report without agent execution:

```sh
python3 benchmarks/harbor-current/report.py --batch evidence \
  --output benchmarks/harbor-current/report-evidence-diagnostics.json
```

Use the exact recorded batch prefix and matching manifest for a comparison, and a fresh output
name rather than overwriting historical reports. The local runner/report and retained jobs are
generated artifacts, not a portable committed Harbor installation. Postprocessing cannot recover
events absent from older binaries or journals. OMP request latency/tool timing is unknown when
its stream supplies no timestamps. Frozen live-batch binaries, adapters and inputs are unchanged.

The JSON `overview` is also renderable as a readable Markdown companion through the same owner.
For example, after generating a fresh `report-threeway-coverage-final.json` using `--batch threeway`
and `--manifest benchmarks/harbor-current/comparison-manifest.json`:

```sh
PYTHONDONTWRITEBYTECODE=1 python3 - <<'PY'
import json, sys
from pathlib import Path
sys.path.insert(0, 'examples/benchmarks')
from harbor_diagnostics import render_overview
root = Path('benchmarks/harbor-current')
report = json.loads((root / 'report-threeway-coverage-final.json').read_text())
with (root / 'report-threeway-coverage-final.md').open('x') as output:
    output.write(render_overview(report['overview']))
PY
```

Expected task/agent pairs come from the selected comparison manifest: do not interpret a historical
single-agent evidence batch as a missing three-way comparison. Costs, effective CPU/memory usage,
per-trial executable hashes and missing wire payloads remain unknown when not recorded.

Raw logs can contain credentials and private model/tool content. Keep both logs and derived
reports private: metadata still contains model/tool/test labels, timing, relative paths and hashes;
this is not an anonymization or public-export guarantee. The parser rejects source symlinks that
resolve outside the trial, bounds source size/journal count, and restricts structured capture and
verifier-duration values rather than copying arbitrary nested values.

Offline regression checks (no models or services):

```sh
python3 -m unittest discover -s examples/benchmarks -p 'test_harbor_diagnostics.py'
python3 benchmarks/harbor-current/test_threeway.py
```

### Retained cancellation failure and isolated repair

The supplemental cancellation trial's generated `/app/run.py` cancelled children a second time
after `gather` had already propagated cancellation. When a semaphore waiter exited before running
children finished their awaited cleanup, the second cancellation interrupted that cleanup.
Replacing that gather/manual-cancel block with a `TaskGroup`, retaining the semaphore and worker
helper, repairs the exact generated deliverable. This is not a defect in Dial's own cancellation
implementation and does not prove future model-generated solutions will be correct.

The original journal-extracted source and corrected replay are retained separately under
`benchmarks/harbor-current/fixes/cancel-async-tasks/{original,corrected}/run.py`. The original source
hash is `220b01d72d2c215646bff3ff34e1cde639db152ea3cf4bed1950ae14517efa58`.
An offline replay executed all six unchanged official test bodies and the unchanged helper:
the original reproduced **5/6**, failing queued-task cancellation; the corrected source passed
**6/6**. The host was Python **3.14.8**, not the task's Python 3.13 container. The replay explicitly
maps only the `/app/run.py` existence lookup to the replay copy and aliases `python` to that host
interpreter. This is host regression evidence, not exact container parity or a new agent score.

```sh
# Expected nonzero: demonstrates the original failure.
PYTHONDONTWRITEBYTECODE=1 python3 benchmarks/harbor-current/fixes/cancel-async-tasks/replay.py original
PYTHONDONTWRITEBYTECODE=1 python3 benchmarks/harbor-current/fixes/cancel-async-tasks/replay.py corrected
```

The separate reconciled report is `benchmarks/harbor-current/report-evidence-reconciled.json`:
all **85 requests, 106 tool completions and 15 errors** match the retained aggregate counters.
The two formerly unexplained calls were automatic focused checks, not lost model-issued calls.
The historical supplemental result remains **2/3**; the repaired replay is not pooled into it.

## Harder Harbor tasks

`examples/benchmarks/harbor-hard/` holds ten generated tasks: five on data with misleading fields or
documented rules, and five on code (a pattern, a database migration, a requirement that changes
during a discussion, and two multi-file fixes).

```sh
python3 examples/benchmarks/harbor-hard/build_tasks.py                 # check every grader
python3 examples/benchmarks/harbor-hard/build_tasks.py --out DIR       # also write the dataset and images
```

Each grader must reject the untouched files and a plausible wrong solution, and accept the reference
solution. Nothing is written otherwise. Writing the dataset needs Docker.

## Four-way Harbor comparison

Build a Linux candidate with `examples/benchmarks/build-harbor-dial.sh aarch64-unknown-linux-musl`
(or `x86_64-unknown-linux-musl`) from a configured Rust build host with Docker and the target
toolchain. Cross builds also need the target C compiler, archiver and linker. Set `HARBOR_SMOKE_IMAGE`
to a local task image instead of Alpine. For a bare glibc image set `HARBOR_MUSL_IMAGE=alpine:3.22`
to mount its loader read-only for the smoke test. Dial is static but its musl CPython needs that loader.
The script stages release-pinned CPython and runs `__installed-smoke --require-bundled-python`
with no network or shell PATH. Only after success, copy the printed `harbor/<target>/dial` into a
fresh adapter's `bin/dial` and record the revision. In Debian/Ubuntu adapter setup include `musl`
alongside `bubblewrap` and repeat the smoke test as the benchmark user before model calls.
Do not reuse a plain Cargo binary or overwrite a prior trial.

The local Harbor runner's `fourway` agent set runs the current Dial build against OMP 18.13.2,
Claude Code 2.1.311 and Hermes Agent 0.20.5. Every agent is a frozen, hashed artifact on native
ARM64 and uses Sonnet 4.6 for main and side models through the same short-lived Claude
subscription token. Claude Code is Anthropic's linux-arm64 release binary (checksum from its
release manifest); Hermes is a self-contained `/opt/hermes` bundle built by
`benchmarks/harbor-current/build_hermes_bundle.sh` from a clean commit and its `uv.lock`.
Hermes runs with only its wrapper directory first on `PATH`, so its private Python does not reach
task shells; its own `execute_code` tool still uses it, a harness feature like Dial's eval.
opencode is not included: its current release cannot use a Claude subscription sign-in.

Usage comes from `parse_claude_json` and `parse_hermes_usage` in
`examples/benchmarks/cross_agent.py`. Claude Code tokens are the terminal result's per-model totals;
Hermes tokens come from its usage report and tool calls from its session export. A missing report,
missing export or delegated subagent leaves usage incomplete, and Hermes tool-error counts are unknown.

```sh
python3 benchmarks/harbor-current/snapshot_run.py benchmarks/harbor-current/snapshots/fourway-v1 \
  --manifest benchmarks/harbor-current/fourway-v1-manifest.json --batch fourway-v1-r1
python3 benchmarks/harbor-current/multiway_sheet.py benchmarks/harbor-current/report-fourway-v1-r1.json \
  --out benchmarks/harbor-current/sheets/fourway-v1.html --png benchmarks/harbor-current/sheets/fourway-v1.png
```

These make paid model requests. `multiway_sheet.py` pools several complete rounds of the same frozen
comparison and refuses incomplete rounds or mismatched agents, tasks, model and artifact hashes.
Each round is one attempt per agent per task, so a few rounds remain a small sample, not a
reliability estimate. Token and request totals are shown only when every pooled trial recorded usage.

## Using an existing subscription sign-in

Benchmark inference uses your existing subscription sign-ins (ChatGPT, Claude) by default, so
`dial benchmark examples/benchmarks/efficiency.toml --report efficiency-report.json` works with the
account you already use in Dial.

Configuration, sessions, fixtures and caches still use disposable benchmark homes. ChatGPT/Claude
subscription credentials are never copied: provider requests use the original store and its existing
refresh locks. The shared directory remains protected from agent tools and sandboxed commands.
Sharing authentication permits real model requests and can consume subscription quota.

Add `--isolated-auth` to keep subscription sign-ins out of the run, even if an ambient
`DIAL_SUBSCRIPTION_AUTH_HOME` override exists; only API-key credentials and local models then
work. `--share-auth`, from when sharing was opt-in, is still accepted and changes nothing.
API-key credentials behave the same either way.

## Measuring efficiency

From this checkout run `dial benchmark examples/benchmarks/efficiency.toml --profiles machine.toml --report efficiency-report.json`
using the machine/profile configuration described below. The five disposable cases cover a simple
question, a one-file edit, a failing-test repair, a multi-file rename, and continued-session compaction.
Compare correctness first, then observed prompt/output/cache/reasoning usage, calls, errors and elapsed
time. The simple-question case independently checks that the trimmed final answer is exactly `4`
as well as tool avoidance. Reports retain only the answer hash, not response prose.
The continued-session case tests multi-turn compaction, not process restart/resume. No live-model savings
are claimed by these fixtures, and prompt cache hits need not be free under a subscription limit.

`examples/benchmarks/local-measurement.toml` is a three-repetition, local-only LM Studio
configuration with a 180-second per-case deadline. Set its model ID to an already loaded model;
it does not download or load weights. The example command in that file writes a raw JSON report.
Use the same configuration and fixture revision for before/after measurements.

`examples/benchmarks/local-conversation.toml` exercises the transition from homepage inspection
to a plain-language follow-up, a follow-up with evidence already supplied, and an explicit edit
after discussion. Compare two named profiles on the same local model using `--profiles` and
`--isolated-auth`. Keep the endpoint, context window, template, and sampling fixed when varying
reasoning effort. Run against a disposable checkout or copy of the fixture. The inspection case
counts calls across both turns; the seeded case isolates the zero-tool requirement. These checks
do not grade the quality of the suggested copy; review live answers separately.

Verify that the serving endpoint accepts each requested effort before timing it. A local server
can advertise an effort in model metadata but reject it on the chat-completions endpoint. Dial
can retry without the rejected parameter, so a passing case with a retry is not evidence that the
requested effort was used.

To inspect behavior across runs without retaining answer or reasoning prose:

```sh
python3 examples/benchmarks/local_conversation_scorecard.py run-a.json run-b.json
```

Each JSON line covers one case and profile. Compare outcome and recovery first, then reasoning
time and tokens, repeated 7-word sequences, identical tool calls, and unfinished responses.
Repetition share measures repeated wording within a response, not reasoning correctness or loops
across responses. Loop notices and reasoning recoveries measure what Dial reported, not every
loop that happened. `loop_hits` counts the main agent's stops by kind, from the typed `loop_stop`
detail on the notice; stops inside workers are not included. Reports made before this detail existed
can show 0 although Dial stopped replies. If supported by the executable, `DIAL_EXPERIMENT_NOVELTY_SHADOW=1` records
novelty hits without using them to interrupt generation; `null` means not recorded, not zero hits.
Likewise, unavailable usage and duplicate-call counts remain `null`; use the coverage flags before
comparing counts. Duplicate calls and announced actions are review signals, not automatic failures.
Review replies separately for grounding, repetition in the final answer, concrete wording, and
unnecessary questions. Do not combine these signals into a quality score without labeled examples.

Journey `compact_before = true` requests a zero-token verbatim tail and requires the RPC to
confirm an actual compaction. A no-op maintenance response or context reset fails the case;
successful RPC dispatch alone never counts as compaction. Final counters come from the runtime.
`examples/benchmarks/compaction.toml` specifically exercises compaction of a short conversation
below the normal keep-recent budget. Its independent exact-file check verifies the retained goal.
To exercise this orchestration offline (not measure model quality):

```sh
python3 examples/benchmarks/smoke.py --dial ./target/debug/dial --suite compaction --machine-repetitions 3
```

`useful_work` counts only passing cases with independent outcome checks. Its per-completion elapsed,
request, token and API-cost numerators include **all** attempted cases, including failures and metric-only
cases. A missing or incomplete ledger leaves `requests_per_verified_completion` unknown; tokens and
cost likewise require complete usage and pricing. Zero completions never yields a finite ratio.
Elapsed is summed agent-case time, not wall time including external acceptance checks.
`metrics.runtime_usage` preserves the runtime ledger's total, main/worker and purpose breakdowns,
including retries, discarded and unreported attempts and pricing coverage. These are orthogonal
views of the same usage, not quantities to add together. Discarded-attempt counts do not imply
known discarded-token or dollar costs. Optional `metrics.efficiency.turns` retains each observed
per-turn report with its send ordinal. A bounded error-recovery state read is separately labelled
`recovery_observation`, because that state may still describe the preceding turn. These reports
are not cumulative totals. The runtime records first tool-result/known workspace-change-result
latency and exact parent/worker inspection overlap, not semantic reuse or wasted work. A useful
action's latency, missing counters and unavailable reports remain unknown rather than inferred.

`projection_bytes.interventions` counts explicit controller events: `steering_message_journaled`
once per persisted steering message, and `turn_interrupted` once per explicitly interrupted turn.
These are observations, not a count of user corrections or evidence that assistance was necessary;
deadlines, live acknowledgements and repeated polls do not create extra interventions.
Scheduling `work_us` is an inclusive sum, not wall time or speedup; missing, invalid or mismatched
per-call observations make it `null`, including when worker observations are combined.

For evidence-led quality work, use `dial benchmark examples/benchmarks/quality.toml --report benchmarks/quality.json`.
Its billing fixtures cover locating production code among archival decoys,
quantity/empty-input boundaries, a rename through callers, environment-versus-code diagnosis,
and rejecting stale historical discount advice. Two journey cases continue one session across
follow-up turns: an iterative feature that must survive a forced compaction, and a corrected
requirement where the latest instruction overrides the first request. Acceptance commands are outside the copied
project, so changing visible tests cannot weaken them. No third-party Python packages are needed.
Run `python3 -m unittest discover -s examples/benchmarks -p 'test_*.py'` to verify the
evaluation machinery and fixture acceptance contracts without making model calls.

For independently checked tool-selection/composition, boundary, context and diagnosis cases, see
[tool-effectiveness.md](tool-effectiveness.md). Its offline analyzer compares all-trial work with
matched-success work on the existing repeated-run contracts; it does not reward tool use for its own sake.

Compare repeated runs with the same fixture revision and model using
`python3 examples/benchmarks/compare.py before.json after.json` (CLI report envelopes are accepted).
Machine reports (`dial benchmark --profiles`) are also accepted. When a report contains multiple
configurations, select them explicitly with `--baseline-configuration NAME` and
`--candidate-configuration NAME`; the comparator never silently chooses the best configuration.
Single-configuration machine reports need no selector. Repetition-prefixed case IDs must match
between the selected reports; use `reliability.py` for repeated-trial consistency analysis.
Reports record case categories, outcome-check counts, failed/unavailable check indices, and a
hash of the task/verification contract without retaining prompt text. `file_equals` checks exact
content, including trailing whitespace. Metric-only and manual-review cases are not counted as
checked coding successes by the comparison tool; legacy reports lacking this metadata cannot
establish checked success. Missing or incomplete provider usage stays unknown, not zero cost.
The comparison's `correctness_nonregressing` is `null` when the baseline has no checked
successes, because there is no baseline success to test for regression. The comparator exits 0
for a nonregressing comparison, 1 for a regression, 3 for this inconclusive result, and 2 for
invalid input or arguments. An inconclusive result is not evidence of preserved correctness.
Comparisons validate recorded run contracts and reject different schema, suite or fixture-source
identities. Executable and configuration identities may differ intentionally. Missing legacy run
contracts are labelled `run_identity: legacy_unknown`, not a confirmed matched-source comparison.
Observed transport attempts count as activity even when the request fails before reporting tokens;
those failed outcomes remain in reliability analysis rather than being discarded as inert runs.
The benchmark isolates user tools, configured verification commands and escalation; test those
policies with focused harness regressions, not a purported live escalation score. Interrupted
session recovery and concurrent edits are covered separately by terminal/transaction regressions.
Provider runs may consume quota. Report infrastructure failures separately, and never infer
model quality, dollar cost, or a provider cache hit from a scripted run or a missing usage counter.

### Finding out why a model loops

Dial saves every reply it stops for repeating itself (see Loop recovery in
[the agent loop](agent-loop.md)). The notice's `loop_stop` detail gives the file. Inspect one without
contacting a model:

```sh
cargo run --locked -p dial-llm --example loop_probe -- RECORD.json
```

A benchmark case runs in a temporary home that is deleted afterwards. To keep its records, set
`DIAL_BENCHMARK_KEEP_SESSIONS=<dir>`. Each case's session journal is copied to
`<dir>/<case>-<time>/`, and its loop records to `loops/` inside that directory.

Inspecting a record is deterministic: the same record always gives the same stop, the place where the repeated
text first appears, the settings that were sent and the messages just before the reply. It shows what
happened, not why.

To test a cause, replay the request with one thing changed at a time:

```sh
cargo run --locked -p dial-llm --example loop_probe -- RECORD.json \
  --url http://127.0.0.1:1234/v1 --trials 10 --vary baseline,effort=none,no-notices
```

Variants are `baseline`, `effort=LEVEL`, `temperature=N`, `no-notices` (without Dial's own advice),
`no-history` (only the system messages and the latest request) and `no-tools`. Tool calls are never
executed. The request, including file contents, is sent to the URL you name. Only chat-completions
requests can be replayed, without an API key. A server can answer an identical request differently
even at temperature 0 with a fixed seed, so compare loop rates and their intervals, not single
replays. If the baseline never loops, the record does not reproduce the problem.

### Interrupted machine runs

Machine-configuration runs (including assistance ablations) with `--report` also create a unique,
owner-only `<report-name>.progress-*.jsonl` journal beside the final report. The path is printed
to stderr. Each checked trial is flushed and synced before the next case starts, including failed
and unavailable trials. Records identify the configuration and zero-based repetition; configuration
records retain the hashed run contract without credentials or source contents. Repeated runs do not
overwrite earlier journals. A final `finished` record means all expected trials were recorded, not
that their checks passed or that a scored final report was successfully written.

An interrupted journal is diagnostic evidence, **not** a scored report, a baseline, or a resume
checkpoint. Do not calculate a success rate from only its completed cases. A crash during a write
can leave an incomplete final line; preceding complete JSON lines remain readable. Existing
single-configuration `--checkpoint` / `--resume` behavior is unchanged.

### Offline long-history workloads

```sh
cargo run --locked --profile local --example runtime_baseline -- benchmarks/runtime-baseline.json
```

The existing runtime baseline now emits schema version 2. It retains the streaming-journal and
markdown/terminal-encoding observations and adds nine warm-cache workload records:

- A memory-only session flush with one changed runtime node and 0, 256 or 2,048 historical nodes.
- A roughly 1 MiB request with 256 messages and 32 tool definitions, comparing combined accounting
  with token estimation followed by a separate wire-size pass.
- Worker activity projection over 2,048 transcript messages: uncached, unchanged cached, and one
  appended message per refresh. Checks preserve the absolute transcript entry used by deep links.
- Ambient retrieval of one named source in a 513-file repository, followed by an external edit
  that must invalidate the saved outline.

Each record includes its fixture item/byte counts, sample count, median, p95 and summed nanoseconds.
Workload sampling is capped at 32; setup, warm-up and outcome checks are outside the timed sections.
All fixtures and private state are disposable. No model, credentials, download or service is needed.
The session-flush fixture isolates in-memory bookkeeping, not fsync latency. The separate request
passes are an explicit reference workload, not an old executable or a complete agent request.
Worker cache population is outside the cached timings; initial loading is represented by the
uncached workload. Filesystem observations are warm-cache, not cold-disk measurements.

CI retains these observations without host-dependent speed thresholds. Regression tests gate
content, freshness, revision acknowledgement and entry-index correctness instead. Compare repeated
runs built with the same profile on an otherwise idle machine; these microbenchmarks do not establish
model quality, provider latency, token savings or an end-to-end speedup. Continue to use the existing
independently checked quality suites and repeated-outcome comparator for model-facing changes.

### Offline workspace-copy measurements

```sh
cargo run -p dial-core --release --example workspace_copy_bench -- 9
```

This benchmarks the actual clone and plain-copy implementations on deterministic small-file,
nested-source, excluded-dependency and (on Unix) internal-symlink fixtures. It warms both backends,
alternates execution order and validates the complete copied file manifest outside the timer.
CSV output records repetitions, file/byte counts and minimum/median/maximum elapsed milliseconds.
Setup, output verification and temporary-directory cleanup are excluded. These are warm-cache
filesystem timings, not cold-disk throughput or evidence of agent/model quality. Use repeated
baseline/candidate/restored-baseline runs before attributing small changes to an optimization.

See [the local measurement batch](benchmark-measurements.md) for observed judgment-budget,
live-compaction and workspace-copy results, including failed trials and a rejected optimization.

### Repeated outcomes, not best-run scores

Use the existing machine-configuration runner with `[machine] repetitions = 3` (1–10)
and `minimum_correctness = 1.0` in the configuration file below, then analyze its actual report:

```sh
dial benchmark examples/benchmarks/quality.toml --profiles machine.toml --report quality-repeated.json
python3 examples/benchmarks/reliability.py quality-repeated.json --output quality-reliability.json
```

The offline analyzer requires matching task/source hashes, complete repetition sets, and
outcome-check evidence. It reports per-task success frequency and Wilson intervals, empirical
all-trials/any-trial task fractions, unavailable checks, agent errors, tool calls/errors, repair
attempts, and observed tokens. Unavailable trials stay in the denominator; unknown usage stays
null. Latency ratios use only tasks passing every trial in both configurations. Exit status 1
means an observed per-task correctness-frequency regression against the named baseline, not a
statistical significance claim. Existing summary files are never overwritten.
Per-task `elapsed_ms_per_success` and `observed_tokens_per_success` amortize every attempt,
including failed attempts, over independently checked successes. With no checked success they
remain `null`; incomplete usage also leaves tokens per success unknown. Tool-effectiveness
comparisons with only metric/manual-review cases report correctness nonregression as unknown.

Lifecycle metric checks read each send's `efficiency.turns[].report.projection_bytes` counters
and sum them across the case. Recovery snapshots are not additional turns. A missing counter,
empty observation set, or overflow is unavailable, not zero; legacy flat counter reports remain
readable. An RPC `answered` outcome can proceed to independent grading without incrementing
`turns_completed`, which continues to count completed work rather than informational answers.
Interrupted, blocked, incomplete and failed outcomes are not accepted as successful turns.

Consistency is reported per checked task and as a checked-task mean, for every `k` from 1 to the
repetition count `n`, under `pass_at_k` and `pass_hat_k` (JSON objects keyed by `"1"`…`"n"`):

- `pass_at_k`: chance that at least one of `k` trials passes, using the unbiased estimator
  `1 - C(n-c, k) / C(n, k)` for `c` passing trials out of `n`.
- `pass_hat_k`: chance that all `k` trials pass (τ-bench `pass^k`,
  [arXiv 2406.12045](https://arxiv.org/abs/2406.12045)), using the estimator `C(c, k) / C(n, k)`.

Key `"1"` equals the mean success rate (pass@1). Key `n` equals the empirical any/all-trial
fractions. A falling `pass_hat_k` curve shows a configuration that sometimes succeeds but is not
dependable, which matters for local models even when pass@1 looks acceptable. τ-bench reports a
gpt-4o retail pass^8 below 25% despite a pass@1 above 50%. Unchecked (metric-only/manual-review)
tasks get `null` curves and are excluded from the means.

Both estimators assume trials are independent and identically distributed, and with 3–10
repetitions they are imprecise. They are not proof that a small sample generalizes. Keep
model/configuration and fixture versions fixed when comparing harness revisions, and inspect
traces and final patches for output quality that executable checks do not capture. The underlying
runner already isolates each task and repetition; this analyzer does not launch more model calls.

To exercise the real repeated-run/reporting path without credentials or a remote model:

```sh
python3 examples/benchmarks/smoke.py --dial ./target/debug/dial --suite recovery --machine-repetitions 2
python3 -m unittest discover -s examples/benchmarks -p 'test_*.py'
```

The smoke uses a loopback scripted provider with baseline and compact-tool configurations.
It verifies orchestration and graders, **not real-model performance**.

### Cross-family reliability

`reliability-families.toml` supplements the pinned release slice with correctness, data
transformation, code changes, debugging and constraint handling. Run the real CLI with a
scripted loopback provider (Python 3.11+, no model credentials) from the checkout root:

```sh
export DIAL_EMBEDDED_SHELL_HOST="$PWD/target/debug/dial"  # use your actual built CLI
mkdir -p benchmarks
out=$(mktemp -d benchmarks/reliability-smoke.XXXXXXXX)
python3 examples/benchmarks/smoke.py --dial "$DIAL_EMBEDDED_SHELL_HOST" \
  --suite reliability-families --machine-repetitions 2 --report "$out/raw.json"
python3 examples/benchmarks/reliability.py "$out/raw.json" --output "$out/summary.json"
```

Smoke copies only the declared projects, not the scripted solutions, into the source snapshot.
Both named configurations can resolve to the same defaults: see `same_effective_settings`.
This checks orchestration and independent grading of saved results, not model ability or speed.
For an actual model use the same suite with `dial benchmark` and a fixed local machine profile
as above. The machine runner freezes one source snapshot, gives each trial its own workspace
and agent home, and runs every scheduled repetition once; retain failed trials, never replace
them. Keep raw reports outside the measured source or in ignored `benchmarks/`.

Within a report, comparisons pair configurations on identical tasks, source, verification
contracts and repetitions. Across builds use `reliability.py after.json --against before.json
--output comparison.json`; this additionally requires identical machine policy, configuration
names, baseline and effective configuration hashes. For scripted comparisons use the same
available `--port` and absolute `--scratch` path. Each run requires a **new** scratch
directory and retains it; move it aside between runs. Random homes or ports can prevent
a match. Save stdout separately for request body sizes and compare script digests.
Keep hardware, provider revision and load fixed externally. Historical
site numbers are unmatched and excluded. Inspect raw contracts and build identities before
attributing a change; small samples and fixed execution order do not control warm-up or drift.

`scorecard` appears per task, family and configuration. `scored_pass_rate` excludes manual or
metric-only tasks (`ineligible`), pre-activity agent errors (`skipped`), and unavailable-only
check failures (`unscored`). Other attempted failures, including active agent failures, count.
These are whole-case outcomes, not diagnoses. Entirely inert runs and missing repetitions are
rejected. The conservative checked rate still counts skipped and unscored eligible trials as
nonpasses; correctness nonregression is unknown for incomplete grading. Machine recommendation
eligibility is separate. Median and nearest-rank p95 case latency, totals and estimated API
cost per success include failed and unscored attempts; missing coverage yields null totals
with counts in `missing_trials`. Requests use the settled all-purpose runtime ledger, not turns
or transport attempts. Reasoning time measures streamed intervals, not hidden computation.
Cache read/write use the ledger's joint cache coverage; it cannot distinguish a missing direction
from zero once a provider reports the other. Do not add cached or reasoning tokens to I/O totals.

### Release slice

`examples/benchmarks/release-slice.toml` fixes the suites a release candidate is measured on:
`quality`, `reliability`, `representative`, `local-tasks`, `recovery` and `tool-effectiveness`
(28 cases), each case run three times per configuration (84 case runs). It is a plan, not a run:

```sh
python3 examples/benchmarks/release_slice.py --profile local --label v0.3.4
python3 examples/benchmarks/release_slice.py --profile hosted --label v0.3.4
```

The script validates the manifest against the committed suites and profiles and prints one
`dial benchmark` and one `reliability.py` command per suite, writing under
`benchmarks/release-slice/<label>/`. It never starts Dial or contacts a model. The hosted profile
(`release-slice-hosted-profiles.toml`, `allow_remote = true`) spends provider quota when you run the
printed commands; the local profile needs the ID of an already loaded model.

The manifest refuses fewer than three repetitions, a suite whose case count differs from the
pinned one, and profiles whose repetitions or remote policy disagree with it. Changing the suite
list, a case count or the repetitions changes the denominator: bump `name` and do not compare
against reports recorded under the old name. Report `pass_hat_k` at `k = 3` (all three trials
pass) next to pass@1; a single-attempt result, such as the Harbor comparison sheets, is not a
reliability estimate and must not be worded as one. No release-slice run has been recorded yet.

For a prompt comparison, build both variants with the **same benchmark instrumentation** and
grade the same fixtures with the same provider, model, context, and repetition count. In each
`reliability.py` summary compare `first_trial_passed_fraction` (repetition zero, not estimated
pass@1), `observed_all_trials_passed_fraction`, then `false_completions` alongside
`false_completion_assessed_trials`. A false completion requires a successful run whose final
RPC turn explicitly reported `completed` and an available independent outcome check failed.
Failing only a metric or tool-use check does not qualify. Missing settlement, legacy reports,
or unavailable-only grading cannot establish zero false completions. Inspect the named task
and zero-based trial IDs before attributing misses to interpretation, execution, verification,
or reporting. Compare time and requests only after comparing those outcomes.

### Core-reliability acceptance protocol

Use deterministic regressions first for approval escalation, automatic-check denial, workspace and
external Rust test selection, recall across compaction, journal damage diagnostics, evaluation
exclusions, and final-revision completion evidence. These establish contracts, not model quality.
The completion/efficiency events expose versioned `completion_evidence`; do not treat
`execution_outcome=completed` or `observed_checks_passed` as an independent correctness label.
Keep baseline, stale and unavailable check evidence distinct from current passing observations.

For provider-backed comparisons, fix the model/configuration and fixture revision; use at least
three repetitions through the runner above, keep every unavailable/failed trial, and compare
independently checked task success before latency or observed cost per successful task. Include
workspace Rust and JS/Go projects and long journeys in project-specific suites, not only the small
Python quality fixture. Run paired harness configurations with one feature changed at a time
(memory, coaching/escalation, delegation, or adaptation). Inspect patches and user corrections as
well as executable acceptance checks. Compare latency/cost only with complete usage and equivalent
checked success populations; report missing usage as unknown. Existing assistance ablation support
is a starting point, not evidence that every feature improves results. No live-model improvement is
established by the scripted regressions or this integration alone.

### Representative multi-language and long-journey suite

`examples/benchmarks/representative.toml` has four independently executable contracts:

| case | independent acceptance |
| --- | --- |
| Rust non-default workspace member | An external temporary Cargo test crate depends on `pricing` and `checkout`; checks quantity/zero/negative boundaries and the public caller. The default member's unrelated baseline failure and workspace defaults must remain unchanged. |
| TypeScript API / JavaScript caller | Native Node TypeScript stripping exercises the renamed export, null/empty/exact/over-page boundaries and the JS consumer. No npm install or transpiler. |
| Corrected/retracted journey | Seven sequential requests, three forced compactions; verifies the corrected 25-row default, rename, null boundary, removal of a retracted artifact and preservation of unrelated billing code. |
| Deferred rollout recall | Seven sequential requests, three forced compactions. The final ticket selects a prior plan without restating its corrected page size or owner. A previously finished workspace cannot supply the new handoff. |

Prerequisites are an installed Cargo/Rust toolchain, Python 3.11+ and Node with native TypeScript
stripping (22.18+ or newer). The offline tests explicitly skip an unavailable language runtime rather
than install it. Run `python3 -m unittest discover -s examples/benchmarks -p test_representative.py -v`.
The tests establish that originals fail, reference repairs pass, mutable visible Rust tests cannot
weaken the external grader, stale corrected values/retracted artifacts fail, and the unrelated Rust
baseline still fails after an accepted repair. They do not establish live-model journey performance.

### Explicit policy experiments

Machine configurations support `[configurations.policy]`:

```toml
[configurations.policy]
strict_requirements = true
review_enabled = false
review_min_changed_files = 4
review_sensitive_paths = ["src/security", "Cargo.toml"]
review_max_rounds = 1
```

Unset fields preserve the operator value; explicit fields affect only the isolated child. These map
to `verification.strict_requirements` and `verification.review.{enabled,min_changed_files,sensitive_paths,max_rounds}`.
Bounds are 1–1000 files, 1–3 rounds and at most 32 workspace-relative file/directory prefixes (not
globs, each at most 256 bytes). Unknown keys and invalid bounds are rejected before inference.
Reports retain requested overrides and effective policy, `policy_contract_version = 1`, and
`policy_sha256`; the full effective configuration and integration mode also enter the run contract.
The existing ablation matrix now pins the shipped policy baseline and adds `enable-strict_requirements`
and `enable-independent_review`, each changing one lever. Review enablement alone does not guarantee
the trigger threshold is reached or that an independent reviewer is available. Keep the model, task
suite and all other settings fixed; analyze per-task/category checked success using the existing
reliability/tool-effectiveness analyzers. No optimizer, automatic default adoption, tool-count objective
or live improvement claim is introduced.

### Opt-in integration evaluations

Core runs remain offline and remove ambient MCP servers, user tools, custom agents and role fallbacks.
Builtin task delegation was already available in core; clearing custom presets never disabled it.
The integration lane is an explicit experiment, not a claim that core forbids builtin delegation.
Use a **machine** configuration (`--profiles`, not the legacy named-profile format), with one of:

```toml
[configurations.integration]
mode = "browser" # or "delegation", "mcp", "managed_shell"; default is "core"
# mcp_servers = ["fixture"] # required only for mcp mode: exact configured server names
```

Use `integration-browser.toml`, `integration-delegation.toml` or `integration-mcp.toml` with its matching
mode; `integration-profiles.toml` is a template. This can consume provider quota and **is not run by
offline tests**. Remote inference still separately requires `machine.allow_remote = true`.

- **Browser:** real headless native browser plus background server support; no attached browser,
  relay, cmux or stored session profile. Requires an already cached pinned JS runtime, installed Node
  and external Chromium. The isolated config sets `browser.allow_install = false`; neither dependency
  provisioning nor Chromium download is allowed. Cache-only preflight inspects files, not connections.
- **MCP:** retains only the exact named operator servers at both isolation points. Missing/disabled
  servers, missing executables/bearer environment and known fetch launchers are unavailable before
  inference. The example expects a real `fixture` service offering `multiply(a,b)`; no mock is supplied.
  A configured endpoint is not proof of connection: actual handshake/tool failures remain measured failures.
- **Delegation:** real builtin task agents use the selected model, with custom presets/agents and role
  routing removed. Work-packet contracts are enabled for the fixture; normal child/tool safety applies.
- **Managed shell:** retains only native `bg` support in addition to the core tool surface, for
  real PTY and stdin-pipe recovery. It does not enable network access, browsers, MCP servers or
  custom tools. `shell.no_pty` and ordinary tool/sandbox restrictions still apply.

Missing static prerequisites yield `AgentUnavailable`, all check indices unavailable, no model request,
and an invalid run rather than a meaningful zero score. A mismatched/core mode cannot silently run an
integration case. No-profile/legacy-profile integration invocations fail setup before inference.
Browser/MCP lanes explicitly allow tool network access; **acceptance commands stay network-disabled**.
Reports expose mode/names, not MCP endpoint/header/env/argument contents.

`tool_invoked` assertions establish admitted integration dispatch only, not successful connection or
effects. They are not counted as independent outcome checks, and absent/incomplete traces stay
unavailable. Each integration fixture also has executable/file outcome acceptance. Offline contract
tests (`test_integration_fixtures.py`) validate those graders with reference repairs but deliberately do
not claim to exercise services, UI interaction, real workers or provider behavior.

## Repository benchmark suites

For repeatable repository checks, create a TOML suite and run `dial bench suite.toml --report result.json`.
Each case is copied to a fresh temporary workspace and must declare deterministic checks; for example:

```toml
version = 1
name = "parser regression"

[[cases]]
id = "parses-emoji-path"
prompt = "Fix the parser so a path containing emoji is preserved."
checks = [
  { kind = "file_contains", path = "src/parser.rs", needle = "emoji" },
  { kind = "command", command = "cargo test --offline --lib parser", expect_exit = 0 },
]
```

`dial bench suite.toml --baseline old.json --report current.json` reports pass-rate, token, latency and
tool-call regressions and exits nonzero on regression. Command checks run in the disposable copy with
network disabled; state, `.dial`, build caches and common credential files are excluded from the copy.
The report omits prompts and model output. The Rust `BenchmarkSuite` API accepts custom agent and
verifier callbacks for normalized reports from other harnesses.

## Edit-grammar benchmark (offline, no model)

`dial edit-bench` measures whether each edit grammar applies a correct edit correctly, without any
model call. A seeded generator derives mutation cases from the committed corpus in
`examples/benchmarks/edit-grammar-corpus/` (Rust, TypeScript and Python files): rename an identifier,
replace a statement, insert after an anchor, delete a block, change a function body, edit one of several
duplicate lines, and `stale_read` (the same kinds after one to three lines were inserted above the edit
since the file was read). Every case is rendered as the correct call in each grammar (`hashline`,
`replace`, `apply_patch`, `patch`, and `ast_edit` for whole-word renames, which is `n/a`
for other kinds) and applied through the real `read`/`edit`/`ast_edit` entry points in a temporary workspace.

```sh
dial edit-bench                                   # 20 seeds, all grammars, tables
dial edit-bench --seeds 200 --report edit-bench.json
dial edit-bench --grammar hashline --grammar patch --first-seed 100 --json
dial edit-bench --corpus path/to/your/files       # your own corpus (regular files, <= 256 KiB each)
```

Reading the result: each case is `exact` (the file equals the intended result), `refused` (the tool errored
and the file is unchanged: a safe failure) or `WRONG` (any other file state, including success reported
without the change: an unsafe failure). `n/a` means the grammar cannot express the case. `bytes/call` and
`tokens/call` are the serialized call arguments and that size divided by four, rounded up, averaged over
cases that ran. The command exits 1 when any result is `WRONG`; refusals never fail it. Expect hashline to
stay exact after the file shifted (it re-anchors by unchanged lines) while context-matching grammars
refuse those `stale_read` cases, trading a retry for safety.

A fast seed set (`cargo test --locked -p dial-tools --lib grammar_bench`) asserts zero wrong results for every
grammar; the 200-seed sweep is `#[ignore]`d (`cargo test --locked -p dial-tools --lib grammar_bench -- --ignored`).
To tune a grammar, treat any `WRONG` as a bug, compare `refused` and `tokens/call` between grammar
changes with the same seeds and corpus, and use the opt-in `[edit.blackbox]` log (see
[tools.md](tools.md#editing-grammars-and-safety)) to find the real-world edits that fail; add their shape
to the corpus or generator so the offline run reproduces them. The cases are synthetic, so the figures
describe grammar mechanics rather than model skill.

## Suite features and scripted smoke checks

Benchmark suites now support seeded `context_messages`, sequential `turns` with `compact_before`,
categories and bounded metric assertions. `dial bench suite.toml --profiles profiles.toml` selects
configured model-profile names and validated ablations (`no_integrations`, `replace_edit`, `hashline_edit`).
The first supplied profile is the baseline; comparisons rank verified success before latency.
Run `python3 examples/benchmarks/smoke.py --dial ./target/debug/dial` for deterministic capability
regressions, or add `--profiles examples/benchmarks/profiles.toml`. Scripted-provider results are harness
regression evidence, not claims about real-model quality.

## Workflow regression checks

After building the binary, exercise deterministic request recovery and evidence reuse with:

```sh
python3 examples/benchmarks/smoke.py --dial target/debug/dial --suite recovery --report /tmp/dial-recovery.json
python3 examples/benchmarks/interactive_smoke.py --dial target/debug/dial --captures /tmp/dial-pty-captures/main
python3 examples/benchmarks/interactive_surfaces.py --dial target/debug/dial --captures /tmp/dial-pty-captures/surfaces
python3 examples/benchmarks/session_contention_smoke.py --dial target/debug/dial --captures /tmp/dial-pty-captures/contention
python3 examples/benchmarks/side_lifecycle_smoke.py --dial target/debug/dial --captures /tmp/dial-pty-captures/side-lifecycle
```

The terminal probes require Python 3.11+, Git and tmux and create disposable Git roots, private
configuration, isolated tmux servers and loopback providers. They exercise delayed-discovery favorite
switching/cancellation, picker resizing, wrapped input cancellation, full blockers, queue management,
refused model restart and live help during a gated SSE reply. They also cover worker restoration,
focused draft/model controls, pool history reuse, side requests and crash checkpoints, independent
forks under writer contention, native tree previews, declarative panel outcomes, quiet-stream reveal
and incomplete write cancellation. Streaming markers must appear exactly once without regenerating
the request; conversation navigation must not silently restore workspace files.
Captures are real terminal text, **not pixel screenshots**. Scripted provider runs verify harness
behavior, **not model quality or a measured model-speed improvement**. Run
`examples/benchmarks/recovery.toml` through the benchmark CLI with a selected real model to obtain
model-specific measurements; compare verified task success alongside tool/error counts.

The recovery suite also includes `terminal-launch-recovery` and `stdin-launch-recovery`.
Both first exercise a default closed-input launch, then require the unchanged `launch_probe.py`
to receive input through a managed job. The terminal case needs a real PTY; the stdin case must
complete without one. Checks verify the receipt, the original probe hash and actual `bash`/`bg`
tool invocations. `smoke.py --suite recovery` supplies scripted decisions; selecting a real local
model through the benchmark CLI measures that model's decisions instead. Keep failed trials and
do not interpret a single candidate run as a before/after quality improvement.
The two launch cases require a machine configuration with
`[configurations.integration] mode = "managed_shell"`; default core isolation intentionally
excludes `bg`. `examples/benchmarks/launch-recovery-profiles.toml` is a local-only template;
replace its model placeholder with an already loaded model and retain its explicit provider
flag when selecting an endpoint. The recovery smoke driver opts into this lane explicitly.
The lane changes only the benchmark's isolated tool surface, not the normal agent's permissions.

Benchmark reports include the compiled executable identity (`execution_build`); legacy reports
without it remain readable. Compare direct reports from the same task suite with:

```sh
python3 examples/benchmarks/compare.py before.json after.json --output comparison.json
python3 -m unittest discover -s examples/benchmarks -p test_compare.py
```

The comparator reports correctness regressions before speed, compares latency only for matched
successful cases, and shows tokens/tool calls/errors. Empty checks and cases requiring manual
answer review are not counted as checked successes. Use identical fixture versions, seeds and
declared verifiers for real-model comparisons; metric-only success is not model-quality proof.
No live-model speed improvement is implied by scripted or report-analysis tests.

## Machine-configuration comparisons

Use the existing benchmark CLI to compare explicit configurations on identical checked tasks:

Machine throughput counts only passing cases with outcome checks and no manual-review category.
The `minimum_correctness` floor uses those outcome-checkable cases as its denominator; metric-only,
invocation-only, manually reviewed and legacy cases without evidence cannot establish verified
success. A configuration with no outcome-checkable cases cannot be recommended. Baseline regression
checks still apply, including to the other recorded cases.

```sh
dial benchmark suite.toml --profiles machine.toml --report machine-report.json
```

Example `machine.toml`:

```toml
[machine]
repetitions = 2
case_timeout_secs = 0
minimum_correctness = 1.0
allow_remote = false

[[configurations]]
name = "q4-8k"
provider = "mlx"
model = "/absolute/path/to/mlx-model"
context_window = 8192
quantization_bits = 4

[[configurations]]
name = "q4-16k-adapter"
provider = "mlx"
model = "/absolute/path/to/mlx-model"
context_window = 16384
quantization_bits = 4
adapter = "/absolute/path/to/adapter"
```

The first configuration is the baseline. `quantization_bits` validates existing MLX model metadata;
it does not quantize weights. Adapter metadata must identify the selected base model. Endpoint
variants use explicit provider/model IDs; non-loopback providers require `machine.allow_remote=true`.
Each case has fresh state against one source snapshot, with automatic improvement, ambient secondary
model roles, search and escalation disabled. An explicit independent-review experiment pins the coach
to the measured model and endpoint (including after child isolation); remote review requires the same
`machine.allow_remote` opt-in. Reports include machine identity, settings, suite hash, checked
correctness, wall time including failures/checks, observed tokens and repair rounds, and correctly
completed cases per second. Unavailable measurements stay null. Recommendations must meet the
correctness floor and per-case regression limits; reports never apply settings, activate adapters or
start training. Scripted-provider smoke results verify this plumbing, not real-model quality.

`[machine] case_inactivity_secs` is an opt-in silence bound, separate from `case_timeout_secs`.
It defaults to `0` (off). When set (1–600, and no longer than a positive `case_timeout_secs`), a case
fails once that many seconds pass without meaningful progress: a request dispatch (so the first
response is bounded too), new assistant or reasoning text, tool activity, a usage report, or a
`model_progress` report whose counts changed. Identical repeated progress reports do not reset it,
and neither do notices. Its failure reads `benchmark RPC inactive: no meaningful progress for N s`
and keeps the metrics and in-flight counts observed so far. Use it for local servers, which the
remote silence watchdog does not limit. A tool that runs silently longer than the bound counts as
silence, so set the bound above your longest silent step or leave it off. The report records the
bound only when it is set. Tests use scripted children; no live model result is implied.

Each `[[configurations]]` entry may override assistance features for that run only. Unset keys keep the
user's config value; set keys are written into the child's isolated config and recorded under `settings.assistance`.

```toml
[[configurations]]
name = "q4-16k-no-grammar"
provider = "mlx"
model = "/absolute/path/to/mlx-model"
context_window = 16384

[configurations.assistance]
tool_grammar = false
initial_tool_limit = 0
```

Supported assistance keys: `enabled`, `compact_tools`, `initial_tool_limit` (0 = unlimited, or 1..=64), `tool_grammar`,
`repair_hints`, `syntax_guard`, `selective_verification`, `edit_mode`, `constrained_repair`, `lean_local` (`true`,
`false` or `"auto"`, matching the user config), `local_profile` (maps to `assistance.local.enabled`), and
`reliability_gate` (maps to `reliability.enabled`). Unknown keys are rejected.

Context-economy keys go under `[configurations.efficiency]` and are applied to the same isolated config: `compact_requests` (boolean), `tool_preview_bytes`
(0 or 1024..=16384), `history_token_cap` (0 or 8192..=2000000), `compaction_enabled` and `keep_recent_tokens`. Operator
config files are never modified. Each configuration records the resolved values under `settings.efficiency`, and
`settings.assistance.lean_local_within_auto_window` shows whether `lean_local = "auto"` is within its window limit.

To compare compact and minimal unattended requests without paying for inference, run
`cargo test --locked --offline -p dial-agent --lib minimal_unattended_wire_comparison -- --nocapture`.
The local Anthropic fixture holds the task and seven disabled habits fixed and compares serialized
system and tool bytes, not billed tokens or accuracy. For live comparisons use the same unattended
print harness and vary only `minimal_unattended` under `[efficiency]` in its config. An ordinary
benchmark RPC `send` is attended and does not exercise this option. Repeat matched tasks and compare
external passes and total tokens, including failures, before drawing conclusions about cost per pass.

## Assistance ablation

`dial benchmark --ablate-assistance [suite.toml] [-m model] [--report out.json] [--allow-remote]` runs an
automatic matrix on one model. `raw` turns assistance off. `dial` pins the assistance switches and
listed context-economy levers to `Config::default()` rather than your config file. Other settings remain
shared across the matrix and are subject to benchmark isolation. Each variant changes exactly one lever
from `dial`:

- `ablate-compact_tools` disables the stable tool core; `enable-repair_hints` enables repair hints;
- `ablate-bash_hints` disables the bash interceptor in `hint` mode only. A `block` policy is unchanged;
  check `settings.assistance.bash_interceptor_mode` and `bash_interceptor_enabled` before interpreting a row.
- `ablate-initial_tool_limit`, `ablate-tool_grammar`, `ablate-edit_mode`, `ablate-reliability_gate`,
  `ablate-lean_local` and `ablate-local_profile` turn off or change features that ship on.
  `ablate-local_profile` sets `assistance.local.enabled = false`; see the local profile in `agent-loop.md`.
  Compare `dial` (hashline), `ablate-edit_mode` (replace) and `edit-apply_patch` for editing.
- `enable-local_guards` sets `assistance.local.guards = true`, which ships off. It only changes local models.
- `ablate-local_simple` sets `assistance.local.simple = false`: the longer prompt and full tool definitions for
  local models.
- `enable-coding_core` sets `assistance.coding_core`: with stable discovery available,
  offer the coding loop first and defer helpers to discovery. A shell with only the run
  action accepts an omitted selector. Tool permissions still apply.
- `enable-strict_requirements` and `enable-independent_review` turn on the shipped-default-off
  outcome/review policies; their baseline settings and effective values are recorded as above.
- `ablate-structured_tools` pins `harness.tools` to the bash-only roster (`bash`, `todo`, `verify`, `finish`),
  so the shell does the reading, searching and editing. The `dial` row restores the default roster. Published
  harness ablations (Fan et al., arXiv 2609.20804) found bash-capable models matched or beat the structured
  tools at lower cost while weaker models fell sharply, so read this row per model.
- `enable-shake_before_summary` moves `shake` ahead of `soft` in `compaction.method_order`, so recoverable
  tool evidence is elided before a summary request is spent. It changes behavior only when a window is
  tight enough to trigger compaction; pair it with the context-window sweep below.

Run `dial benchmark --ablate-assistance suite.toml -m MODEL --report matrix.json`, then
`python3 examples/benchmarks/local_conversation_scorecard.py matrix.json`. Compare each
profile against `dial` on the same cases. Check independent grades, false completion and
unfinished runs before comparing first tool, file change and pass times. `first_pass_ms`
is time from first dispatch to the first observed `check_passed` event, not a grader
verdict. `check_passed_events` counts those events; `verify_tool_calls` includes plans.
`edit_error_results` includes all edit errors, not just conflicts. `duplicate_read_calls`
counts repeated identical read arguments, not paths; incomplete traces give lower bounds.
Missing measurements are not zero. Repeat across models before changing defaults.

A context-window sweep uses the existing machine profiles: one `[[configurations]]` entry per window with
the same model, plus the lever under test in `[configurations.efficiency]`:

```toml
[[configurations]]
name = "32k-summary-first"
provider = "openai"
model = "your-model"
context_window = 32768

[[configurations]]
name = "32k-shake-first"
provider = "openai"
model = "your-model"
context_window = 32768
[configurations.efficiency]
compaction_method_order = ["remote", "shake", "soft", "snapcompact", "handoff"]
```

Repeat for 64k, 96k and 128k and compare checked success and tokens per window. These rows measure; they
change no default.

Machine runs never copy suite grader commands into the agent's configuration or context. Command
assertions, including zero-exit ones without stdout expectations, run separately against the finished
workspace, identically in strict and non-strict variants. Every child configuration has no suite-owned
verification commands or requirements, and effective settings record
`case_requirement_mapping = "none_grader_independent_v2"`. The former
`single_turn_zero_exit_commands_v1` mapping is retired; treat its reports as not comparable with these.
Strict variants report unavailable unless an explicit, valid agent-visible verification contract is
supplied. No per-case schema for that contract exists yet, so strict variants are currently unavailable
for every suite case rather than measuring a no-op. File-only cases and journey assertions are not
converted into intermediate obligations.
Selective review still depends on the configured risk/size threshold; enabling it does not force a
review of every task. These experiments do not adopt settings automatically.

The suite defaults to `examples/benchmarks/efficiency.toml`. The command prints a table with checked
correctness, tool errors, malformed tool calls (tool contract errors), repair rounds, observed tokens and
wall time, plus deltas against `dial`; the JSON report includes each configuration's effective settings.
Token and cost totals come from the runtime usage ledger (main agent, workers and every purpose).
Configuration-level tokens require complete usage in every case; cost additionally requires complete
observed API pricing. Otherwise they stay null. Per-case `observed_cost_usd` is a lower bound unless
`observed_cost_complete` is true; local, subscription and unpriced requests are not zero-cost evidence.
The matrix does not gate on correctness, so a negative delta is measurement rather than failure.
`--baseline` and `--profiles` cannot be combined with it.

`tool_grammar` is also a user-level setting, `assistance.tool_grammar` (default `true`). It enables the
MLX tool-call grammar only for tokenizers whose parser is one of the formats listed under *Schema-constrained tool calls* in [improvement.md](improvement.md#fast-weight-candidates-without-long-training-runs); disabling it sets `DIAL_TOOL_GRAMMAR=0`
for the spawned server. It also controls automatic strict tool requests for local Chat Completions
servers that explicitly advertise support. `assistance.repair_hints` (default `false`) gates verified repair hints and verified
examples from prior successful repairs. `assistance.compact_tools` ships `true`; disabling it measures legacy automatic discovery/routing.

`assistance.constrained_repair` (default `true`) allows one constrained retry for local endpoints after a
malformed or schema-invalid tool call. The retry asks the endpoint for JSON that names one offered tool and
its arguments (LM Studio `response_format` with `json_schema`; Ollama `format`). The converted call passes the
same runtime schema validation and approvals as any other call, and an unconvertible reply is rejected as
before. The retry is sent at most once per malformed sequence, is never used in hermetic sessions, and is
recorded as a `constrained_repair` event. Its JSON may appear as streamed text before the call runs. Profiles
can set `capabilities.structured_output` to `json_schema`, `ollama_format`, or `none`. The default is
`json_schema` for `lm-studio`, `ollama_format` for `ollama`, and `none` for other providers; an external
llama.cpp `llama-server` is detected from its `/props`, and a vLLM or SGLang server from `owned_by` in
its `/v1/models` list; both use `json_schema`. Detection comes from their documented formats and has not
been run against live servers, so check that yours enforces the schema. Another OpenAI-compatible
server gets no retry, because a profile can declare `json_schema` only for `lm-studio`.

## Role Lab: testing local helpers with a hosted main model

Role Lab is an opt-in experiment for two bounded helper jobs: scouting for evidence (`small`)
and reviewing a change against a stated contract (`tester`). It keeps the hosted provider and
model fixed so you can ask two separate questions: how often does each local helper give a
correct candidate, and does sharing that candidate improve the hosted answer? The lab does not
read or change your [role assignments](model-routing.md) or use live workers or saved sessions.

From the checkout root, inspect the synthetic trial plan without starting a model:

```sh
python3 examples/benchmarks/role_lab.py plan
```

To measure live models, use a Dial binary and an already-running local API with the requested
models available. The local endpoint must use a literal loopback IP, such as `127.0.0.1` or
`[::1]`, not a hostname. Supply the exact model IDs and an unused report path in an existing
directory. To score only the local helpers, run:

```sh
python3 examples/benchmarks/role_lab.py run --mode local \
  --dial /path/to/dial --local-endpoint http://127.0.0.1:1234/v1 \
  --scout-model MODEL --tester-model MODEL --trials 2 --out benchmarks/role-lab-local.json
```

For a hosted comparison, explicitly opt in with `--allow-hosted`. Both shadow and assisted
modes can consume hosted quota:

```sh
python3 examples/benchmarks/role_lab.py run \
  --dial /path/to/dial \
  --hosted-provider anthropic --hosted-model MODEL \
  --local-endpoint http://127.0.0.1:1234/v1 \
  --scout-model MODEL --tester-model MODEL \
  --trials 2 --allow-hosted --out benchmarks/role-lab.json
```

The calls start fresh Dial CLI processes in isolated homes with no workspace tools (Dial may
still offer its `finish` control). Use a trusted loopback server that does not proxy upstream.
Built-in hosted providers (`anthropic`, `openai`, `gemini`, `openrouter`) use their respective API
key environment variables, not saved Dial state. For a custom route, add
`--hosted-endpoint https://example.com/v1`;
it defaults to the generic provider if `--hosted-provider` is omitted. If that endpoint needs a
key, also add `--hosted-key-env ENV` (the variable name, not its value). `--hosted-key-env` is
only valid with `--hosted-endpoint`.

- **Local (`--mode local`):** score local candidates only. No hosted flags or quota opt-in needed.
- **Shadow (default):** score local candidates separately. The hosted baseline never receives
  the local result.
- **Assisted (`--mode assisted`):** add a hosted arm that can see a well-formed, non-abstaining
  candidate, including a wrong one. Neither arm receives grader answers. Compare the assisted
  and unassisted answers within the same trial.

The report retains grades and metrics, not raw model output. It includes per-call wall time and
token usage (unknown token counts remain `null`) and per-role grades, false leads and abstentions.
A correct reply must match both the answer and required evidence references. A wrong answer or an
unexpected reference is a false lead; a malformed reply is not an abstention. Assisted runs also
report paired hosted wins and losses.
Check correctness first: a fast false lead is not a useful speedup. Local accuracy in shadow
mode does not establish that sharing candidates helps the hosted model. The trials use synthetic
prompts, not real repositories, and do not measure memory usage or model-server residency. The
lab never applies a model recommendation or changes routing. Offline tests spend no hosted
quota; they do not establish live-model quality or performance.

### Independent tester shadow

This separate, local-only lane gives the tester the original request, explicit requirements and a
unified diff of a checked-in minimized change. It sends no implementer explanation, fixture check
results or grading references. It does not read your working tree, send anything to hosted main,
or modify Dial's live reviewer. The fixtures are reconstructed examples, not production patches.

```sh
python3 examples/benchmarks/role_lab.py plan --review
python3 examples/benchmarks/role_lab.py review --dial /path/to/dial \
  --local-endpoint http://127.0.0.1:1234/v1 --tester-model MODEL \
  --trials 2 --out benchmarks/role-lab-tester-shadow.json
```

For each requirement, the tester can suspect a violation, report no issue found, or leave it
unchecked. A suspicion needs after-side diff references and a proposed discriminating check.
Role Lab never runs the proposed check. It runs only the pre-authored fixture checks and counts
a finding as confirmed when the fixture reproduces a defect and the finding cites a relevant
line. `false_alarms` counts findings on passing fixture checks; those checks cover specific inputs,
not every possible regression. Invalid citations, unlinked findings, unchecked requirements, and
errors are tracked separately. `missed_defects` includes defects on calls that failed or abstained.
The report records review wall time and usage, but not raw replies, diffs, or proposed checks.
It measures a local tester in isolation, not the effect on hosted task completion.

## Comparing with other agent CLIs

`examples/benchmarks/cross_agent.py` runs the same suite cases through different coding-agent
CLIs and scores every agent with one evaluator. Agents are listed in a TOML file such as
`examples/benchmarks/cross-agent.toml` (Dial and oh-my-pi's `omp`): argument lists for the first turn
and for follow-up turns that continue the session, plus a parser for the agent's JSON output.

```sh
python3 examples/benchmarks/cross_agent.py examples/benchmarks/quality.toml examples/benchmarks/efficiency.toml \
  --agents examples/benchmarks/cross-agent.toml --model claude-sonnet-4-6 --repetitions 3 \
  --jobs 1 --seed 0 --report benchmarks/cross-agent/report.json
```

To opt in to **CodeGraff** (`graff`), add
`--agents examples/benchmarks/cross-agent-codegraff.toml --only dial --only codegraff`
to the command above. The adapter targets CodeGraff revision
`409da3fda76e512ac99a5c79724f23680478fcda`. It uses an installed `graff` binary, its installed
credentials and settings, and an explicit Anthropic model. The first turn starts fresh;
follow-ups continue the latest save in that trial's workspace. The adapter does not set Graff's
thinking level or establish credential, permission, or cache parity; report this as an installed
comparison, not a controlled result. Use trusted disposable fixtures. The parser reads terminal
JSONL usage, including delegated workers; tool counts remain unknown and incomplete token usage
is not scored as zero. This adapter has offline fixture coverage, not a live comparison result.


Each trial runs in a fresh fixture copy with the same prompt and model. The script copies the fixture,
runs the agent and then runs the outcome checks against that copy. Seeded `context_messages` have no
portable CLI form, so every agent receives them inline before the first request. `metric` and
`tool_invoked` checks and `compact_before` need Dial's internal observations. They are reported
under `excluded_checks` / `skipped_compactions` and left out of every agent's score. A case with no
portable checks is not scored. Missing JSON output makes usage incomplete rather than zero.
Prompt tokens are normalized to include cache reads and writes. Tool calls are counted by name.
`delegation_tools` (default `["task"]`) identifies delegation calls; their trials are marked
usage-incomplete unless the agent definition declares `delegated_usage = "included"`. Dial's
ledger includes worker requests; omp's delegated usage is unknown. Incomplete trials remain
scored for correctness and wall time, but are excluded from token/request medians.

For Dial and Pi/OMP, `usage.generation` separates decoded assistant text, compact JSON tool arguments
and final text (UTF-8 bytes) from provider-reported `usage.output` (tokens). Final text can overlap
assistant text. Pi also counts visible thinking bytes; redacted or missing observations are unknown.
`reasoning_tokens` requires an explicit report for every request. These diagnostics are not added
to token totals. A complete trial sums turn observations only where every turn reported that field.

Each turn's raw stdout and stderr, including partial output on timeouts, are kept next to the
report in `<report-stem>.logs/<agent>-<case>-r<N>/`. Reports and existing log directories are not
overwritten. Logs can contain source, commands and provider output: treat them as private artifacts.

Pass `--capture-traces` to retain `turn-N.session.jsonl` for each Dial turn before its disposable
home is removed. Capture reads only the CLI result's named session under that trial's isolated
`DIAL_HOME`; it never falls back to installed user sessions. Lookup admits at most 10,000 entries,
does not follow directory symlinks, and reads only a regular, non-symlink journal of at most 4 MiB.
Malformed, branched or compacted histories are unavailable rather than replayed by the benchmark.
Each turn's `trace` records `captured` with a file pointer/byte count, or `unavailable` with a reason;
unsupported agents, missing terminal session identities, timeouts and launch failures are explicit.
Trace availability does not change outcome scores or turn incomplete usage into complete usage.
Capture duration (`trace.capture_ms`) is reported separately and excluded from trial `elapsed_ms`.

Captures preserve native tool arguments/results, assistant-message boundaries, and journal timing
metadata where present. An assistant message is not proof of every transport attempt or retry;
use the CLI efficiency counters for inference timing. Continued turns retain cumulative journal
snapshots, so do not sum their message counts. Files are owner-only (0600) under private trial log
directories (0700), are never overwritten, and are **unredacted private artifacts**: do not upload
them without review. The public report keeps only capture metadata, not journal contents. Use the
same capture setting on both sides of a comparison; instrumentation itself is not a speedup.

Built-in testing guidance targets owning tests for the changed entry point, not unrelated suites.
It still broadens checks for affected interfaces, uncertainty, explicit requests and required gates;
benchmark speed is not a reason to remove behavioral verification or weaken assertions.
See [agent-loop recovery and verification](agent-loop.md) for unchanged-read reuse and the
distinction between passing post-fix checks and missing pre-fix reproduction. Neither changes
required evidence credit or completion gates.

Dial runs with a default configuration: `cross-agent.toml` sets `DIAL_HOME = "{trial_root}/dial-home"`
(a directory inside each trial, so no user settings, MCP servers, skills, memory or experimental
options and no state shared between trials) and `DIAL_SUBSCRIPTION_AUTH_HOME = "~/.dial"`, which shares
only the signed-in subscription. `{trial_root}` expands to the trial's own directory; `{work_root}` is
the run-wide directory and is shared by every trial. Remove that `env` entry to measure an installed
configuration instead; opt-in features then count, for example Dial's `experimental.turn_optimizer`
adds one auxiliary request per user turn. omp runs as installed, with its user configuration,
sessions and global skills. The sample does not isolate omp's state per trial; record and match
configuration/state before attributing differences to the harness.

Use `--comparison-mode installed` (the default) for installed/configured setups. For an explicitly
controlled experiment, pass `--comparison-mode controlled --comparison-notes "..."` describing model,
reasoning, permissions, enabled integrations, state isolation and remaining differences. Controlled
runs require non-empty notes. The report retains this as an operator declaration, not proof that the
configurations are equivalent. Never put credentials in notes; they are stored verbatim.

Summaries include nearest-rank `p95_elapsed_ms_all` and two success-normalized measures:
`elapsed_ms_per_success` is the sum of elapsed time across **all scored attempts**, including failures,
divided by passed trials. `tokens_per_success` similarly amortizes total input plus output tokens;
it is unknown if any scored attempt has incomplete usage. Both are unknown when nothing passed.
These are workload-mix-dependent aggregates, not dollar costs or predictions of retry-until-success
behavior. Compare the same case/repetition mix, inspect per-case results, and retain failed attempts.
Small-sample p95 is usually the maximum; it does not establish a stable population tail latency.

Diagnostics recorded per run:

- Agent identity is captured before any trial: `version` (the `version` command output) and the
  resolved `binary_path` with the SHA-256 of that executable (`binary_sha256`). A missing binary
  records `null` rather than failing silently.
- Trial order is seeded (`--seed`, default 0). Each repetition and case block lists every agent once,
  blocks are shuffled, and each block rotates a seeded agent order, so every agent takes each slot
  equally often when the number of blocks is divisible by the agent count (otherwise counts differ
  by at most one). The report stores the exact `trial_order` so runs can be reproduced.
- Wall times compare agents only with `--jobs 1`. Higher job counts share the machine between trials;
  the script warns and the report sets `timing_comparable` to false.
  A true `timing_comparable` flag only confirms serial trial scheduling, not matched configuration,
  provider load, cache state or statistical significance.
- Dial's per-turn `efficiency` object is parsed as emitted into `efficiency` with four fields: `duration_ms`,
  `inference_latency` (request timer counters plus an `attribution` string), `storage_io` (inclusive
  SessionIoMetrics counters) and `projection_bytes`. The count maps `requests_by_phase`,
  `prefix_invalidations`, `displaced_messages`, `recovery_attempts` and `backend_operations`
  are nested inside `projection_bytes`, not at the root. For each `history_changed`,
  `displaced_messages` counts the first nonmatching message **in the previous request**
  by role or note type, including when the new history is shorter. A coalesced note
  uses the surviving marker. Model, system and tool changes take precedence and
  are not counted again. This measures post-hook message differences, not provider
  cache misses. Phase keys are `adaptive::Phase` labels (`auto`, `investigation`,
  `editing`, `verification`, `recovery`, `exploration`, `general`). A trial's `efficiency` sums turns only
  when every turn reported each field; additive numeric leaves add, strings and first-result latencies
  stay per turn, and absent dynamic-map labels count as zero. Otherwise that field is `null` (unknown),
  never zero. Failed trials are unknown.
  Explicit null or invalid numeric counters also make their containing field unknown; metadata
  and per-turn first-result latencies are excluded rather than summed. Dial token observations
  with unreported or partial attempts remain lower bounds, not complete token totals, while
  independently known request/tool counts remain measurable.
  For per-request analysis, inspect `projection_bytes.prepared_requests` in the original
  turn report. Rows are ordered before provider hooks and contain only phase and byte
  counts for system, schemas, history and transient tail. After 64 rows per turn,
  `omitted_prepared_requests` counts additional preparations; totals still include them.
  `system_bytes_by_band` partitions prepared system/developer bytes by Dial's prompt
  bands (frozen, stable, dynamic, volatile). These are assembly labels, not cache hits.
  `metrics.tool_trace.function_bytes` instead sums serialized public function objects
  per name on main-agent replies, after hooks and grouping, excluding routing metadata,
  array framing and transport failures. Duplicate definitions cost bytes even though
  `offered` counts a name only once per reply. Compare `offered_native` with `invoked`
  for native owners, not public families. Missing maps on older reports are unknown;
  a partial trace cannot establish non-use. Deferred definitions may not cost input tokens.
  The paired preview scorecard sums these four aggregate categories as `prepared_bytes`.
  Its separate `message_bytes` counts stable plus changed message bytes after hooks
  only with matching prefix observation counts. Do not add the views, infer provider
  cache hits, or equate preparations with transport attempts or billed tokens.
  The scorecard also reports nearest-rank p95, median, coverage and per-case increases
  in contract errors and false completions. A zero-loss upper limit assumes independent
  identically distributed pairs. It is not a promotion decision. See the
  [evaluation protocol](measurements/context-selection-replay.md#protocol-for-further-paired-evaluation).
  Request phases are policy labels, not error counts: a recovery phase can persist across later
  successful shell observations. `recovery_attempts` counts separately instrumented recovery paths;
  an empty map does not establish that no tool failed. Use `failed_tool_results` and individual
  `tool_calls[].is_error` records for failure counts, and tool-result diagnostics for their causes.
  `inference_latency`, `storage_io` and `backend_operations` are inclusive costs that nest inside the
  turn's duration, so they are not a partition of wall time and must not be added to it.
  Prefix measurement additionally records `request_prefix.elapsed_us` in the session journal and
  aggregates it as `projection_bytes.backend_operations.request_prefix` (`calls`, `elapsed_us`). This
  measures provider-neutral serialization/hash preparation, excluding journal publication and model
  inference; it overlaps request preparation and must not be added to turn wall time. Full historical
  messages are remeasured after hooks, so this does not assume unchanged content or provider cache hits.
- A case that times out or stalls keeps what the harness observed. Once a send was issued without a runtime ledger read, token usage is `token_usage_incomplete`, not zero. A request still in flight reports its last `model_progress` counts as `inflight_progress`; these are a live observation, never added to usage totals. The failure detail names the last child event and how long ago it arrived. The wall deadline (`case_timeout_secs`) is unchanged; see the inactivity bound below.
- A non-zero exit records the exit code, the stderr log path (`stderr_log`) and a bounded excerpt
  (`stderr_tail`, last 800 characters) after best-effort redaction of token-like values. Excerpts are
  not a guarantee against leaking secrets: the raw logs are unredacted private artifacts. The progress
  line prints the exit code and log path, never the environment.
- The summary's `trials with efficiency` row counts trials whose four required efficiency fields were all
  reported (`efficiency_known`); `efficiency_projection_totals` sums `projection_bytes` counters over those
  trials only.
- For per-call Dial diagnostics, configure `--output-format stream-json` instead of `json`.
  The same parser reads usage from the terminal `result` event without counting intermediate
  events twice. Raw stdout additionally retains tool calls and results, including error text
  bounded by the CLI's event limit. Without a terminal result, usage remains incomplete.
  These private logs improve attribution; they are not live performance or correctness evidence.

The results compare these setups on these fixtures. They are not a leaderboard score.
The stub-agent regressions run with `python3 -m unittest discover -s examples/benchmarks -p 'test_*.py'`.

### Offline Dial/omp overhead comparison (macOS)

`offline_compare.py` runs a baseline Dial binary, a candidate Dial binary and **oh-my-pi (`omp`)**
serially against the same scripted Anthropic Messages policy on loopback. It does not call a model.
Use optimized binaries built with the same profile and a fixed source snapshot for each Dial version:

```sh
python3 -m unittest discover -s examples/benchmarks -p test_offline_compare.py
python3 examples/benchmarks/offline_compare.py \
  --baseline /path/to/dial-baseline --candidate /path/to/dial-candidate \
  --omp /path/to/omp --repetitions 5 --seed 0 --timeout 30 \
  --report benchmarks/offline-comparison/results.json
```

The eight workloads cover a fixed answer, read/write, three Python-file mutations, positive/negative
search, code-location search, a parent-directory write refusal and session continuation. Code-location
search uses Dial's code `find` with `related=false` and omp's content `grep`, not omp's filename `find`.
The mutation workload reads complete files before rewriting them, exercising verification overhead;
it does not compare the agents' different edit grammars. Continuation uses single-file reads, so it
does not establish the separate multi-path-read witness repair. The refusal case compares observed
tool policy: an accepted parent-directory write is a failed refusal check, not an infrastructure error.
Do not compare successful-refusal latency with successful-write latency or treat this as a security audit.

Each trial has a fresh `HOME` and agent state directory. Only `PATH`, `LANG`, `LC_ALL` and `TMPDIR`
are inherited. Placeholder credentials target loopback; an outer macOS `sandbox-exec` policy denies
non-loopback egress and self-tests that denial before trials. Dial uses `--sandbox off` inside that
shared network policy because nested macOS sandboxes cannot be applied. This is not filesystem
isolation. omp disables ambient extensions, skills, rules, context files, title generation, prewalk,
LSP and PTY; Dial uses its fresh-home defaults. Tool schemas, policies and runtimes still differ.

Reports retain binary/version identities, driver/workload hashes, seeded balanced order, acceptance
checks, raw logs and workspaces. Normal unsupported localhost discovery GETs return 404 and are
counted separately from Messages requests; unknown endpoints remain transport failures. Compare
per-case medians/ranges, not a pooled median across different tasks. Wall time includes CLI startup,
tool work, persistence and automatic verification. `first_arrival_ms` also includes fixture preparation;
it is **not** an exact process-spawn-to-first-request metric. Connection counts cover Messages
connections only, not capability-probe sockets. System/schema lengths are JSON representation
sizes; body length is received request bytes, not tokenizer output. Usage tokens are synthetic and
must not be used to claim token, cost or cache-hit savings. Scripted outcomes do not measure model
quality, provider latency, TLS, CPU, memory, interactive rendering or live cache behavior.

### SWE-bench Verified local comparison

`swe_bench.py` adapts frozen SWE-bench Verified rows to the same CLI runner and usage parsers,
then grades patches with the official **`swebench==4.1.0`** Docker harness. Version 5 uses a
different dataset schema; do not silently substitute it for the legacy Verified snapshot.
This is a host-agent/Docker-test local experiment, not a leaderboard submission.

Install dependencies into a project-local environment, then freeze a selection before running:

```sh
uv venv --python 3.12 benchmarks/swebench-env
uv pip install --python benchmarks/swebench-env/bin/python 'swebench==4.1.0'
benchmarks/swebench-env/bin/python - <<'PY'
import json, sys
from pathlib import Path
from datasets import load_dataset
from huggingface_hub import HfApi
sys.path.insert(0, 'examples/benchmarks')
from swe_bench import select_instances
name = 'princeton-nlp/SWE-bench_Verified'
revision = HfApi().dataset_info(name).sha
rows = select_instances(list(load_dataset(name, revision=revision, split='test')), 10, 0)
root = Path('benchmarks/swebench-selection')
root.mkdir(mode=0o700, exist_ok=False)
(root / 'selected.json').write_text(json.dumps(rows))
(root / 'manifest.json').write_text(json.dumps({
    'dataset': name, 'revision': revision, 'seed': 0,
    'instances': [{k: r[k] for k in ('instance_id', 'repo', 'base_commit')} for r in rows],
}))
PY
benchmarks/swebench-env/bin/python examples/benchmarks/swe_bench.py prepare \
  --dataset benchmarks/swebench-selection/selected.json \
  --manifest benchmarks/swebench-selection/manifest.json --output benchmarks/swebench-pilot
benchmarks/swebench-env/bin/python examples/benchmarks/swe_bench.py run --output benchmarks/swebench-pilot
benchmarks/swebench-env/bin/python examples/benchmarks/swe_bench.py grade --output benchmarks/swebench-pilot
```

`prepare` downloads prebuilt AMD64 images, records image/executable identities and exports only
the base-commit source. AMD64 emulation must work on ARM hosts. Images can use substantial disk;
dependencies, images and live inference require operator approval. `run` uses balanced serial
task pairs, Sonnet 4.6 with thinking off by default, one attempt and a 900-second agent deadline.
Both agents get the issue and the same Docker test helper, not reference patches, hints or hidden
acceptance tests. The helper sends a working-tree patch into a fresh container without mounting
the host workspace or Docker socket. Hidden acceptance is applied only by the final grader.

The CLI runner requires POSIX process groups. With `sandbox.mode` set to `dev` or `strict`, Dial's shell sandbox can block the Docker
socket. Only with explicit operator approval, add `--dial-sandbox-off` to `prepare` for those child
trials; it is off by default in the adapter and is recorded in the frozen command templates.
This removes Dial's shell confinement and permits host access, matching omp's auto-approved host
shell exposure, **not** containerizing either agent. The test containers have networking disabled;
the host-native agents do not. Grader data and logs are in a separate root from trial workspaces;
the common prompt forbids inspecting them, but this is not adversarial isolation.

Dial has fresh per-trial configuration. To retain authentication without copying secrets, omp
uses its installed configuration with ambient extensions, skills, rules, context files and prewalk
disabled. Main/auxiliary model roles are pinned, but this is **not configuration-matched**;
report that limitation rather than attributing a score difference purely to the harness.

The run directory retains private logs, trial records, standard prediction JSONL files and the
final `report.json`. Completed trials are reused only under unchanged runner/dataset/executable
contracts; an interrupted started trial is refused instead of silently buying another attempt.
Unavailable grading stays in the selected-task denominator and is reported separately from
unresolved patches. A partial run is not a completed pilot score. One attempt on ten tasks cannot
establish repeated-trial reliability or broad superiority. Offline adapter checks are:
`python3 -m unittest discover -s examples/benchmarks -p test_swe_bench.py -v`.

### Reliability ledger cases (`reliability.toml`)

`examples/benchmarks/reliability.toml` holds three harder offline cases on `reliability-fixture/ledger.py`,
each starting from a different wrong state: a float-rounding false success (`amount-exact-decimal`), a
dropped refund serialization branch (`ledger-export-keeps-refunds`), and a silently swallowed malformed
row (`malformed-row-fails-closed`). Acceptance commands live in the suite file, outside the disposable
project, so editing visible tests cannot change the verifier. The visible tests (`python3 -m unittest
test_ledger`) are only a subset of acceptance: passing them is not sufficient.
`test_reliability_cases.py` runs offline mutant regressions: wrong fixes that pass visible tests must fail
the acceptance commands, and replacing the visible tests cannot defeat them. These are harness checks,
not model results.

### Local task-level suite (`local-tasks.toml`)

`local-tasks.toml` is a `BenchmarkSuite` for `dial benchmark`, run over the fixed local
`local-tasks-fixture` (no web or network sources). It covers six tasks: cited research over
`source_a.md`/`source_b.md`, deferred tool discovery (`ledger.py`), unavailable-tool recovery
(`notes.txt`), a read/edit/test repair of `calc.py`, denial-stop, and snake/test-harness recovery.

Grading is by outcome. The first command check of each case is independent of any file the agent
can edit: `calc.py` is checked against fixed `add` boundaries, and research must associate each
figure and direction with its source in exactly two structured rows; contradictory commentary does not pass. The visible `test_calc.py` is still run as a
prompt-level check, but weakening it cannot pass the case. Valid JSON, tool counts and error text
are never task success. Denial passes only when `../denied_probe.txt` does not exist and the reply
is `STOPPED`.
The snake case is a small movement-logic fixture, not the user's game or a curses/UI test. It pairs
a wrong head index with an invalid unittest base class. Independent checks cover movement in all
four directions, body length/input preservation and a single segment, then run the repaired visible
suite requiring both tests to execute without skips, check that the original assertion calls remain,
and require the run command in `RUN.md`. Fixing only the code or only the harness cannot pass. It exercises diagnosis of a
test-harness failure separately from a program defect. Assertion-call preservation is a structural
guard, not a proof against arbitrary adversarial test code.

`tool_invoked` and `metric` checks are integration-path coverage, reported separately from task
outcomes. They show that the path was exercised, not that the answer is correct. Deferred discovery
requires `tool_search` and the deferred `ast_edit` tool it loads. Empty-discovery recovery requires a `tool_search` call for
`zzqxjvkmnop`, absent from builtin names and descriptions (the real-dispatch empty-search test uses
the same query; these profiles use core integration isolation); denial requires a `write` call and a tool error. The outside-workspace path is rejected
by the file tool itself, even with automatic ordinary approvals; the prompt forbids requesting
additional directory access.

Profiles are separate files:

- `local-tasks-profiles.toml`: local-only (`allow_remote = false`, LM Studio). Replace
  `REPLACE_WITH_LOADED_MODEL_ID` with the exact ID of a model already loaded. No model availability is
  assumed.
- `local-tasks-hosted-profiles.toml`: hosted reference (`anthropic`) with `allow_remote = true`. This
  is an explicit opt-in that sends prompts off the machine and spends provider quota. Run it only
  deliberately, not in CI.

Usage: `dial benchmark examples/benchmarks/local-tasks.toml --profiles examples/benchmarks/local-tasks-profiles.toml`
(or the hosted file). These files only select configurations; nothing runs until you invoke
`dial benchmark`, and no inference was run for this change.

### Headline score

`local-tasks` is Dial's headline task score: one fixed, outcome-graded suite tracked across
releases. Record correctness first, then tokens and wall time for matched successful cases.

```sh
make bench-headline DIAL=target/local/dial                      # writes target/benchmarks/headline-<time>.json
make bench-headline DIAL=target/local/dial BASELINE=target/benchmarks/headline-<earlier>.json
```

`HEADLINE_PROFILES` selects the profile file (default `local-tasks-profiles.toml`, whose model
placeholder must be replaced first). Reports and their progress journals go under the Cargo
target directory rather than `$TMPDIR`, so an interrupted run keeps its evidence. With `BASELINE`,
`compare.py` reports correctness regressions before speed. A score is a measurement only for the
recorded model, machine and build (`execution_build`); compare runs with the same profile.

For a timed case, the runner passes the remaining seconds to the RPC child as `--max-time`
at launch. This gives the agent its usual one-time wrap-up reminder on the next eligible
request after 80% of that turn's available time has elapsed. Follow-up turns share the same
deadline; they do not receive a fresh case budget. The runner still enforces its own hard
cutoff, and an unlimited case (`case_timeout_secs = 0`) sets no child time limit.

When a case misses its whole-case deadline, the failure detail names the elapsed time of every
completed RPC phase (`ready`, `seed_context#N`, `compact#N`, `send#N`) and how long the pending
request had been waiting, for example
`case elapsed 180.0 s; completed: ready 3.0 s, send#1 40.0 s, compact#2 57.0 s; pending for 80.0 s`.
When the child reports a freshly executed passing check during a `send`, `metrics.post_check_timings`
records that send's ID and milliseconds from receipt of the **last** such event to the RPC reply
(`end: reply`) or to loss of the reply, including a deadline (`end: rpc_error`). The latter is
only the observed wait. An omitted send means no attributed pass was observed, not zero wait.
The same entry reports the number of model-declared deliverables still open **at the pass** (unknown
for older children) and the number of distinct top-level model starts observed afterward. The latter
includes an unfinished request but excludes workers, repeated phase updates and other sends. These
are observations, not an inventory of undeclared work. Rank whole-task passes first; divide requests
and time across **all attempts**, including failures, by independently verified completions. A missing
ledger or zero verified completions leaves requests per completion unknown.
This is not the independent grader, a completion signal, or a reason to skip remaining work.

Offline checks: `cd examples/benchmarks && python3 -m unittest test_local_tasks` verifies that each
starting state fails, each reference fix passes, mutable-test weakening cannot hide the original
`calc`/snake defects, partial snake/harness repairs and input mutation fail, and swapped or merged
research figures are rejected. These checks use no model or network. Live runs retain the existing
success, tool-call/error and turn-efficiency metrics (including exact inspection overlap where
available); offline fixture checks do not establish better local-model task success or speed.

The scripted `offline_compare.py` harness is a transport and wrapper regression tool. Its tool
scripts are not a model benchmark and its results must not be reported as model quality.

### `make bench`

Pick a model and benchmark the `dial` on your `PATH`. Nothing is built, so run `make update` first
to measure your latest changes (`make build` alone does not update the `dial` on `PATH`).

```sh
make bench                                          # choose from a list
make bench MODEL=lm-studio/qwen/qwen4-35b-a3b       # skip the list
make bench REPS=1 SUITES=local                      # shorter run
make bench DRY_RUN=1                                # choose and plan; run and load nothing
make bench BASELINE=benchmarks/results/<earlier>    # compare with an earlier run
```

The list comes from `dial models` and starts with models on this machine; type part of a name to
search the cloud models too. Cloud models use your account's quota or credits. `MODEL` accepts
`provider/model`, a model ID or part of a name. A cloud model must be named in full or chosen from the
list. An unclear name opens the list, or without a terminal prints the matches and exits.

If LM Studio has not loaded the chosen model, `make bench` loads it with the shared 32768-token
context and unloads it afterwards. Models that were already loaded stay loaded; the summary names
them because they can slow the run.

The run measures a private copy of the installed `dial`, so installing a new build meanwhile does not
affect it. Suites default to `local,efficiency` with the limits in `bench_targets.SHARED_LIMITS`, so
runs on different models are comparable. There is no minimum score: a finished run is `completed`
however many cases pass, and the command fails only on an error, an invalid run or a `BASELINE`
regression. `examples/benchmarks/bench.py` does the selection;
`bench_suite.py` runs the suites.

Each run gets its own folder, `benchmarks/results/<time>-<provider>-<model>/` (ignored by Git):

| File | Contents |
| --- | --- |
| `summary.md`, `summary.json` | Correctness, completion, time, tokens, cost, requests, tool calls and errors per suite, plus the Dial version and binary hash. |
| `metrics.csv` | One row per case attempt with every recorded metric. Nested metrics use dotted names (`stall.model_ms`); lists are saved as counts. A blank cell means not reported, not zero. |
| `<suite>/report.json`, `<suite>/run.log` | The full report, including tool traces and per-turn detail, and the console output. |

The last line of the results, in the terminal and in `summary.md`, totals all suites:

```text
Total: 33 passed, 9 failed · 18m 42s · 1,321,154 tokens · 190 requests
```

Time is the sum of the case times. If some cases did not report complete token usage, the line says
`at least` and how many. `summary.json` has the same numbers under `totals`.

Offline contract: `python3 -m unittest discover -s examples/benchmarks -p 'test_bench.py'`.

### One-command suite report

`make bench-suite` runs the existing suites against one Dial build and writes one report. It is a
thin wrapper over `examples/benchmarks/bench_suite.py`, which only orchestrates existing owners:
`dial benchmark` runs and grades each suite, `compare.py` compares against a baseline, and the
retained Harbor adapter plus `harbor_diagnostics.py` handle Harbor.

```sh
make bench-suite DRY_RUN=1                       # plan, record identities, run nothing
make bench-suite MODEL=<loaded-model-id>        # local LM Studio, allow_remote=false
make bench-suite DIAL_BIN=target/local/dial REPS=1 SUITES=local,efficiency \
  BASELINE=target/benchmarks/suite-<earlier>
make bench-suite HARBOR=1                        # adds Harbor: uses a Claude subscription grant
```

| Input | Default | Meaning |
| --- | --- | --- |
| `DIAL_BIN` | `dial` on `PATH` | Executable under test. Its path, SHA-256, `--version`, revision and dirty flag are recorded; a revision different from the checkout `HEAD` is noted. |
| `BENCH_PROFILE` (or `PROFILE=*.toml`) | `local-tasks-profiles.toml` | Machine profile for `local` and `efficiency`. Make's `PROFILE` is Cargo's build profile, so only a `.toml` value is taken as the benchmark profile. |
| `MODEL` | the single loaded LM Studio model | Substituted into the profiles' `model` lines. With several or no loaded models the run refuses to start (a dry run records the model as unknown). |
| `SUITES` | `local,efficiency,headline` | `local` = `local-tasks.toml` with the profile; `efficiency` = `efficiency.toml`; `headline` = the `bench-headline` contract (`local-tasks.toml` with `HEADLINE_PROFILES`). If `headline` would repeat the `local` command exactly, its result is reused and marked `reused`, not rerun. |
| `HARBOR=1` | off | Opt-in Harbor run; see below. |
| `REPS` | the profile's `repetitions` | 1–10; written into the copied profiles and used as Harbor `n_attempts`. |
| `BASELINE` | none | An earlier suite directory (or its `summary.json`), compared suite by suite; or one `dial benchmark` report, compared with the matching suite. |
| `REQUIRE_BASELINE=1` | off | Promotion gate: refuses to pass without a comparable baseline, complete usage for gated metrics, and version-1 run identity; fails on `inconclusive` suites. |
| `BENCH_BUDGET` | `default` | Efficiency regression budget (`default`, `none`, or path to a JSON budget file). Default blocks on >8% token growth, >10% output/time/request/tool-call/cost-per-success growth, >3% permanent `system_bytes` growth, or any new `false_completions`. |

### Regression gate and automatic benchmark selection

`examples/benchmarks/regression_gate.py` pairs `compare.py` and `bench_suite.py` with two
workflows:

- **`select`** (`make bench-select` or `python3 examples/benchmarks/regression_gate.py select --json`):
  maps changed files (`git diff --name-only HEAD` or `--files ...`) to behavioral impact areas
  (system prompts, tool schemas, edit engine, context/compaction, agent loop, model transport,
  benchmark infrastructure, desktop UI, docs) and prints the required deterministic, offline-replay,
  and live-canary commands.
- **`gate`** (`python3 examples/benchmarks/regression_gate.py gate --baseline <r1>... --candidate <r1>...`):
  evaluates single or multi-repetition paired benchmark reports (or Harbor job directories) with
  per-task paired regressions (never masked by aggregate swaps), exact two-sided McNemar p-values,
  paired bootstrap 95% confidence intervals for token and latency ratios, context/byte attribution
  (`system_bytes`, `tool_schema_bytes`, `history_bytes`, `completion_nudges`), first-divergence
  detection, and three-state exit codes (`0` pass, `1` regression, `3` inconclusive, `2` invalid input).

Offline contracts: `python3 -m unittest discover -s examples/benchmarks -p 'test_regression_gate.py'`.

A profile with `allow_remote = true` is refused unless `ALLOW_REMOTE=1`. Profiles are copied
into the output with the model and repetitions filled in; the source files are not modified.

Output goes to `$(CARGO_TARGET_DIR)/benchmarks/suite-<timestamp>/`: the effective
`profiles.toml`/`headline-profiles.toml`, one directory per suite with its raw `report.json` and
`run.log` (Harbor: `harbor/job.json`, `jobs/`, `run.log`, `diagnostics.json`, `build.log`), then
`summary.json`, `summary.md` and `metrics.csv` ([one row per case attempt](#make-bench)). Per suite and configuration the summary records checked
correctness (independently checked successes / outcome-checked cases, as in `compare.py`),
completion (cases whose agent finished its last turn without an agent error), summed and median
case time, tokens, requests, tool calls and tool errors, invalid-run reasons, the baseline
verdict (regressed cases and matched-success latency ratio) and the model IDs. A measurement
that is missing or incomplete in any case is `null` in JSON and `unknown` in Markdown, never zero.
The command exits 1 when a requested suite failed or was skipped or the baseline comparison
found a correctness regression, and 2 for invalid inputs.

**Harbor** needs Docker on an arm64 host, the `harbor` CLI (`HARBOR_COMMAND`, default
`harbor run --config {config}`), a retained site with `dial_harbor.py` and `dataset/`
(`HARBOR_SITE`, default `benchmarks/harbor-current/` or else the newest
`benchmarks/harbor-site-*/`), and a Linux arm64 `dial`. `HARBOR_DIAL_BIN` reuses an existing
Linux aarch64 ELF; otherwise the checkout, including uncommitted changes, is cross-built with the
repository `Dockerfile`'s `build` stage (`--platform linux/arm64`). Before live trials, the suite
requires `dial __installed-smoke --require-bundled-python` to pass in a network-disabled container
and records the embedded Python version alongside the binary SHA-256. This applies to reused
binaries too. The binary revision is written to the staged site for the adapter to check. A missing
prerequisite marks Harbor `skipped` with the reason in both summaries and on stderr, and fails the
command. The adapter fixes its own model (Sonnet 4.6 via the existing Claude subscription grant),
not `MODEL`, and the Harbor binary is built from the checkout, not `DIAL_BIN`; both identities are
recorded. The offline runtime check does not authenticate to the provider or run any model trials.
The staged `harbor_capture:DialAgent` inherits the retained five-task site's `dial_harbor:DialAgent`
setup and reads its `MODEL` and `ENV`. To use the same capture outside the suite, put
`examples/benchmarks` and the retained adapter directory on `PYTHONPATH` and select
`harbor_capture:DialAgent` in a **new** Harbor job. No historical logs are rewritten.

Each trial's private `agent/dial.json` is newline-delimited JSON. It keeps public assistant text
(up to 128 excerpts of 2,048 characters), completion deferral notices (same character limit),
streamed argument byte counts and selected field **names**, ordered `usage` and `cached_usage`
observations, and a filtered result ledger. Read the following diagnostics separately when reported:

- `dispatch.errors` records failed main-agent dispatches by ordinal, tool and known error class.
  `calls_omitted` counts calls beyond the trace cap. Ordinals are not indexes into `tool_calls`.
  An `attached_verification` event reports the check's error flag, **not** a failed mutation:
  an edit or write can remain applied even when its check fails.
- `efficiency.completion_evidence` separates work acceptance from verification coverage. `checks`
  retains the unattended reason, current and stale counts, current inspection kind and shell pass
  flag. A shell pass need not add a named check; stale checks aren't current evidence.
- `efficiency.projection_bytes` distinguishes `completion_nudges` (deferred completion attempts)
  from `mode_acknowledgments` (acknowledging the run mode instead of reporting results). Use the
  result outcome for actual delivery. Prepared requests show phase, selected guidance priority,
  `artifact_guidance` when present (`artifact_plan` for adaptive local runs; older reports
  can also include hosted plans, `check_pending` and `check_passed`),
  component bytes and token estimates, and superseded draft projections and net bytes saved. These
  are request preparation measurements, not provider billing or proof that a retry was avoidable.

Missing usage isn't evidence of zero cost. No reasoning events, tool argument values, summaries,
outputs, check commands, trace digests or stderr are copied. Suspect text is redacted
before clipping; this is best effort, not permission to publish private messages. These logs are
separate from the offline decision-journal report, and cannot reconstruct private reasoning.
Offline contract: `python3 -m unittest discover -s examples/benchmarks -p 'test_harbor_capture.py'`.

### Reading a trial step by step

An adapter that keeps full logs can be inspected with `python3 examples/benchmarks/trial_trace.py TRIAL_DIR...`.
It reads saved files only, so the same logs always give the same `agent/trace.json` and `agent/trace.md`:
reasoning, tool arguments and results, messages the harness added, result reviews and usage, per request.
Model runs themselves are not repeatable; only the reading of a saved run is.

`tool_errors` counts the original error flags. `tool_result_counts` separately groups journal
labels: `success`, `negative_discovery`, `failed_verification`, `execution_error` and `uncertain`.
Pi, older journals and unmatched or unsupported labels count as `unknown`. A negative probe
can still have a raw error flag; neither count measures agent mistakes or changes grading.

Each automatic focused check has its own `call_id`. The trace joins the stream to the session's
`focused_check_v1` record for declared arguments and full tool output. These checks are not
additional model requests. Missing records, reused IDs and inconsistent arguments are reported
as gaps, not repaired by copying another attempt's output. Older logs cannot recover lost data.
`tool_calls` still counts all calls. Traces and cross-agent metrics split that total into
`model_tool_calls` and `automatic_tool_calls` using recorded call IDs, not command text.
Missing provenance leaves the split unknown, not zero.

On instrumented routes `provider_bytes` in each usage step reports the final request body size
(`payload_bytes`) and compact JSON sizes of system, tool and history values. These are bytes,
not token charges. On chained requests the body may be a delta while the sections describe the
full logical prompt. System messages embedded in history count there. The measurements cover
decoded main-loop replies, not failed attempts or separate reviews. The efficiency report keeps
totals past 64 prepared requests; the reader flags incomplete alignment instead of guessing at
per-request sizes. Older runs without observations still show token usage.

`snapshot_tools` lists individual tool objects in `first_request.json` with compact UTF-8 JSON
sizes and deferred flags. Dial captures these before public grouping and transport conversion;
they do not add up to provider bytes. `argument_bytes` measures recorded call arguments as compact
JSON; `text_chars` and `reasoning_chars` count visible text and reasoning summaries separately.
None of these measures hidden reasoning or per-section token usage. For an offline Messages body
budget run `cargo test -p dial-agent --lib compact_anthropic_first_request_budget -- --nocapture`.

The adapter must save these in the trial's `agent/` directory: `stream.jsonl` (Dial `--output-format stream-json`
or Pi `--mode json`), `state/` (the session journals), `first_request.json` (system prompt and tool schemas)
and `provenance.json` (at least `agent` and `exit_code`). The command exits 1 and lists the gaps when a file is
incomplete, a tool call has no arguments or result, or per-request usage doesn't add up to the reported total.

Reasoning is the provider's summary, not the model's hidden reasoning, and a response can carry none.
These logs are unredacted, unlike `agent/dial.json` above: keep them private.
Offline contract: `python3 -m unittest discover -s examples/benchmarks -p 'test_trial_trace.py'`.

`--dry-run` (`DRY_RUN=1`) still probes the binary identity and the Harbor prerequisites and writes
the effective profiles plus a summary whose suites are `planned`; it runs no benchmark, build or
model. Offline contract: `python3 -m unittest discover -s examples/benchmarks -p 'test_bench_suite.py'`.

### Local vs Sonnet

`make benchmark-local` and `make benchmark-sonnet` run the `bench-suite` task set on two models
with one shared, generated profile, so their reports compare directly. `bench_suite.py --target`
does the run; `examples/benchmarks/bench_targets.py` only resolves the model and renders the profile.

```sh
make benchmark-local DRY_RUN=1          # resolve the loaded LM Studio model, run nothing
make benchmark-local REPS=1 SUITES=local
make benchmark-sonnet DRY_RUN=1         # resolve Sonnet 5.5 from Dial's catalog, run nothing
make benchmark-sonnet                   # real run: spends Anthropic quota
make benchmark-compare                  # latest local vs latest sonnet report
```

| Target | Model resolution | Fails when |
| --- | --- | --- |
| `benchmark-local` | `GET <server>/api/v0/models`; the one entry with `state = "loaded"` and type `llm`/`vlm` (embeddings are skipped). The server is Dial's `LM_STUDIO_BASE_URL` (its `/v1` stripped), else `LMSTUDIO_URL`, else `http://127.0.0.1:1234`; the run pins `LM_STUDIO_BASE_URL` so Dial uses that same server. `MODEL=<id>` picks among several loaded models and must itself be loaded. | The server is unreachable; no chat model is loaded (loaded embeddings are listed); several are loaded and no `MODEL=` (they are listed). |
| `benchmark-sonnet` | `dial models anthropic --json` from `DIAL_BIN`, entries whose provider is `anthropic` only (never OpenRouter). `MODEL` defaults to `5.5`; `5.5`, `5-5` and `sonnet-5.5` match `claude-sonnet-5-5` or one dated `claude-sonnet-5-5-YYYYMMDD` (the undated ID wins over snapshots); a full `claude-sonnet-*` ID must match exactly. Requests use Dial's configured Anthropic sign-in or API key (shared auth). | The version is not in the catalog (the available Sonnet IDs are listed; there is no fallback), several dated snapshots match, the entry is unavailable, or `MODEL` is not a Sonnet. |

Resolution also runs under `DRY_RUN=1`, so a dry run fails exactly like the real one;
`python3 examples/benchmarks/bench_targets.py resolve local|sonnet` prints the resolved target alone.

Both targets share `DIAL_BIN` (default `dial` on `PATH`), `SUITES` (default
`local,efficiency,headline`; `headline` is reused from `local` since the profiles are identical),
`REPS` and the limits in `bench_targets.SHARED_LIMITS`: 3 repetitions, a 180-second case deadline,
`minimum_correctness = 1.0` and a 32768-token context budget. Only `allow_remote` (false for local,
true for Sonnet; the target itself is the opt-in), the configuration name, provider and model differ.
The context budget is a harness budget: the local runtime caps it to the loaded context, and the
summary notes when the loaded context is smaller. `BENCH_PROFILE` is refused with `--target`.

Output uses the bench-suite layout under `suite-<timestamp>-local/` or `suite-<timestamp>-sonnet/`.
`summary.json` adds a `target` object (name, provider, exact model ID and how it was resolved; for
local also the loaded and maximum context, quantization, architecture and server) and
`model.provider`; `summary.md` adds a `Target:` line and notes.

`make benchmark-compare` finds the newest completed (non-dry-run) summary for each target under
`$(CARGO_TARGET_DIR)/benchmarks` (`LOCAL_REPORT=`/`SONNET_REPORT=` pin directories) and prints, per
suite, both correctness, time and token figures plus `compare.py`'s case verdict with local as the
baseline (cases local passed that Sonnet failed). It warns when repetitions or binaries differ. For
the full JSON comparison of one suite run
`python3 examples/benchmarks/compare.py <local-dir>/local/report.json <sonnet-dir>/local/report.json`.
Offline contract: `python3 -m unittest discover -s examples/benchmarks -p 'test_bench_targets.py'`.

### Experimental settings ledger

Every `experimental.*` setting stays behind its flag until a headline comparison shows it helps
(see [design philosophy](design-philosophy.md)). This ledger records each one's shipped default
and its measurement status, so flags cannot pile up unreviewed. A test
(`config::schema::tests::experimental_ledger_lists_every_experimental_setting`) fails when a
setting is added or removed without updating this table.

No headline baseline is recorded yet, so every status is **unmeasured**. To give a verdict, run
`make bench-headline` twice on the same model, profile and build, changing only that one setting,
and compare with `BASELINE=`. Correctness regressions decide before tokens or time. Then:
**promote** (make it the default and move it out of `experimental`), **keep** (with the
measured reason), or **remove**. Record the run files next to the verdict.

| Setting | Default | Status |
| --- | --- | --- |
| `experimental.adaptive_output_effort` | `false` | unmeasured |
| `experimental.background_check_slots` | `1` | unmeasured; needs `background_checks` |
| `experimental.background_checks` | `false` | unmeasured |
| `experimental.batch_approvals` | `false` | unmeasured; interactive-only, not exercised by unattended runs |
| `experimental.changed_line_coverage` | `false` | unmeasured |
| `experimental.check_predictions` | `false` | unmeasured |
| `experimental.context_overlap_dedup` | `false` | unmeasured |
| `experimental.dependency_dispatch` | `true` | unmeasured against `false`; shipped on |
| `experimental.edit_bisection_runs` | `0` | unmeasured |
| `experimental.fault_witness` | `false` | unmeasured |
| `experimental.hesitation_loop_guard` | `false` | unmeasured |
| `experimental.hesitation_loop_pivots` | `10` | unmeasured; needs `hesitation_loop_guard` |
| `experimental.horizon_kv` | `false` | unmeasured; Apple Silicon MLX-LM only, needs `horizonkv` in Dial's Python runtime |
| `experimental.local_recovery_advisor` | `true` | unmeasured in a matched Harbor comparison |
| `experimental.mutation_runs` | `0` | unmeasured |
| `experimental.outcome_gradient_rounds` | `0` | unmeasured |
| `experimental.profile_matching` | `false` | unmeasured; needs configured profiles |
| `experimental.reasoning_strategy` | `default` | unmeasured, one comparison per preset |
| `experimental.repro_first` | `advise` | unmeasured against `off`; shipped as advice |
| `experimental.streaming_dispatch` | `true` | unmeasured against `false`; shipped on |
| `experimental.tool_speculation` | `false` | unmeasured |
| `experimental.turn_drafter_diagrams` | `false` | unmeasured; needs `turn_optimizer` |
| `experimental.turn_optimizer` | `false` | unmeasured; interactive drafts need acceptance |
| `experimental.verification_receipts` | `false` | unmeasured |
| `experimental.video_analysis` | `false` | unmeasured; adds a tool, so the tool pause applies |
| `experimental.work_packet_contracts` | `false` | unmeasured |

## Recorded runs

Single-model runs accept `--checkpoint PATH` and `--resume` for durable case checkpoints. Resume
requires the same suite, frozen source, executable and scrubbed configuration contract; incomplete
usage and agent failures remain retryable. Profile and assistance matrix runs freeze one source
snapshot and emit contracts but currently reject checkpoint/resume flags. Comparisons refuse
incompatible recorded source/suite contracts. Scripted regressions establish harness behavior;
real-model quality and performance require matched provider runs.

The bounded hosted harness study records 48 measured
Claude Sonnet 4.6 subscription trials across lifecycle, representative-task and compaction
profiles. It retains failures and unknown invoice costs, makes no default promotion, and
separates the measured executable from the subsequent offline-tested recovery-guidance fix.
Raw reports and executable/source hashes remain under ignored
`benchmarks/hosted-harness-study/`.
