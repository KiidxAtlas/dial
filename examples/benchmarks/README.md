# Benchmark tooling and fixtures

The usage and measurement contract lives in [docs/benchmarks.md](../../docs/benchmarks.md).
This index explains ownership; existing paths remain stable for suites, CI and integration tests.

## Pick a check tier

| Tier | Entry point | What it establishes |
| --- | --- | --- |
| Offline evaluator contracts | `make test-bench-offline` | Graders, fixture acceptance, report analysis and runner contracts; no model or built Dial required. |
| Scripted real-binary recovery | `make test-smoke DIAL=target/debug/dial` | Runs the selected existing artifact against a scripted local provider and real tools; does not measure model quality. |
| Scripted provider offers | `python3 examples/benchmarks/profile_offer_smoke.py --dial target/debug/dial` | Requires exact `read.file` offer and admitted call trace for the candidate as well as a checked answer. Measures compact UTF-8 JSON tools on lean and hosted requests; hosted policy runs through loopback, not a hosted model. Add `--before /path/to/previous/dial` to compare with a legacy artifact. |
| Real terminal lifecycle | `interactive_smoke.py`, `interactive_surfaces.py`, `session_contention_smoke.py`, `side_lifecycle_smoke.py` | CI/preflight probes using an existing binary and terminal prerequisites such as tmux. Captures are text, not screenshot verification. |
| Live-model evaluation | `dial benchmark <suite.toml> --profiles <profiles.toml> --report benchmarks/report.json` | Independently graded cases with supplied model/provider configuration; can consume quota. |
| Pick a model and run | `make bench` (`bench.py`; `MODEL=` skips the picker) | Benchmarks the `dial` on `PATH` without building and saves all metrics under `benchmarks/results/`; cloud models consume quota. |
| One-command suite report | `make bench-suite` (`bench_suite.py`; `DRY_RUN=1` runs nothing) | Runs the existing suites against one build and merges their reports into `summary.json`/`summary.md`; can consume quota, Harbor only with `HARBOR=1`. |
| Local vs Sonnet | `make benchmark-local`, `make benchmark-sonnet`, `make benchmark-compare` (`bench_targets.py`) | The same suites on the loaded LM Studio model and on Anthropic Sonnet (default 5.5) with one shared profile; Sonnet spends Anthropic quota. |

## First target call and retry overhead

`python3 examples/benchmarks/smoke.py --dial target/debug/dial --suite first-call`
(Python 3.11+, built Dial with Python Eval; optional `--report <fresh-path>` for the engine
report). Save stdout separately for per-case wire counts. The existing loopback provider
issues either a valid call or one deliberate fault followed by its paired valid call. A
tool load, when needed, counts toward cost but not as the first target attempt. The probe
requires the specific diagnostic, corrected result, exact tool error and dispatch counts
and one final answer. Extra requests fail the probe. Use the same command and environment
on both binaries for an A/B, not `dial benchmark` alone: the script supplies the faults.

On macOS, both the installed Dial and a local `cargo build --locked -p dial --bin dial
--no-default-features` build passed all six cases (22 provider requests each). Both used
`TMPDIR=/private/tmp`. Each trial included one tool load. Each injected fault cost one
additional call, tool error and request. The table compares that extra request traffic
against the corresponding control, in bytes. The binaries have different build settings;
this is a recovery check, not an isolated measurement of the code changes.

| Control → fault | Installed | Local slim build |
| --- | ---: | ---: |
| Python sum → missing language | 26175 | 26083 |
| Same sum → unsupported skill callback | 27451 | 28095 |
| Same sum → real division by zero | 26805 | 26713 |
| Verify preview → plan with targets | 25755 | 25950 |

The two controls succeeded first try; all four injections required correction by design.
The Python control is reused, not three observations. Bytes are summed HTTP request bodies,
not tokens. Wall times include startup and vary with warmup; negative differences are not
speedups. No model chose these calls. This does not measure prompt effectiveness, web
provider retries, delegation choices, general safety or real-world error incidence.

## Directory map

- **Suites** (`efficiency.toml`, `quality.toml`, `reliability.toml`, `representative.toml`,
  `tool-effectiveness.toml`, `interpretation.toml`, `local-tasks.toml`, `recovery.toml`,
  `capabilities.toml`, `compaction.toml`) declare cases and acceptance.
- **Release slice** (`release-slice.toml`, `release_slice.py`) pins the suites, case counts and
  three repetitions a release candidate is measured on. The script validates the plan and prints
  commands; it never runs a model.
- **Profiles** (`profiles.toml`, `local-measurement.toml`, `*-profiles.toml`) select agents,
  models and limits. They are not suites. Browser/MCP integration suites require explicitly
  provisioned integrations; ordinary offline checks do not install them.
- **Graders and analysis** (`test_*.py`, `compare.py`, `reliability.py`, `tool_effectiveness.py`)
  check evaluation contracts or analyze existing reports. Analysis is not a fresh measurement.
- **Tool audit** (`tool_audit.py`, `tool-audit.json`) inventories configured tool families,
  maps owner checks to explicit coverage dimensions, records executable evidence and refuses
  unsupported closure claims. `make test-tool-audit` is offline; native and live evidence stay
  separate. See [tool audit coverage and closure](../../docs/tool-audit.md).
- **Cross-agent evaluation** uses `cross_agent.py` and `cross-agent.toml` with installed agent CLIs.
  [Registry discovery](registry-discovery.md) additionally checks ordered trace behavior;
  answer-only `dial benchmark` runs do not establish that behavior.
- **First-turn cache probe:** `first_turn_cache.py` uses synthetic Git workspaces and a same-repo
  control to measure Anthropic cache reads across fresh Dial sessions. Plan mode does not run Dial;
  [live mode](../../docs/benchmarks.md#first-turn-cache-reuse-across-repositories) requires explicit quota opt-in.
- **Codebase-memory A/B pilot:** `codebase_memory_ab.py` runs fresh-session `with`/`without` trials through the real CLI (`dial -p --output-format json`, `dial understanding --json`, `dial stats --json`). The `lexical` target (`--dial-engine <checkout>`) copies only `navigation.rs`, `workflow/investigation.rs` and `run/engine/evidence_tests.rs` into each trial and grades `progress_keys` and its proving test externally; `fixture` is synthetic and for stub tests. `run` makes paid model calls unless `--dial` is a stub; `test_codebase_memory_ab.py` uses a stub that proves plumbing, isolation and grading only, not a measurement.
- **Decision advice A/B pilot** (opt-in, Python 3.11+): with a trusted local OpenAI-compatible
  tool-calling model already loaded and a user-managed Omni server on `127.0.0.1:8080` (verify with
  `dial omni check`), run from the repository root:

  ```sh
  python3 examples/benchmarks/decision_advice_ab.py run --dial dial --model LOADED_ID --endpoint http://127.0.0.1:1234/v1 --pairs 4 > advice.json
  ```

  This sends the same read-only investigation to the loopback main model in alternating order,
  using the lexical pilot's three files and strict owner/test answer check, without a seed or
  forced memory lookup. Each arm has a fresh home, configuration and workspace, memory off and
  automatic thinking. Off leaves Decision unassigned with advice disabled (otherwise Omni can
  still give retrieval hints); on assigns Omni with advice enabled. Use the same checkout, binary,
  server versions and settings. The script neither installs models nor supplies hosted credentials.
  Use local services that do not forward data; local endpoints alone do not guarantee this.

  Inspect checked counts and errors first. CLI failures/timeouts produce a nonzero exit and remain
  in the report. Positive paired deltas mean more time or usage with Omni. Medians cover only
  pairs passing both arms; missing token coverage stays null. Wall time includes CLI startup;
  requests/tokens are Dial ledger observations, not Omni server accounting. Print mode doesn't
  prove advice was delivered: verify activity in server logs. This measures the configuration,
  not a specific hint. One repeated task with potentially warm server caches isn't general
  coding-quality evidence.
- **Role Lab:** `role_lab.py plan` previews synthetic scout/tester trials without a model;
  `role_lab.py run --mode local` grades local candidates using a loopback API; the hosted modes
  require explicit quota opt-in and can measure what changes when the fixed hosted main model
  sees the candidates. `role_lab.py review` tests a local reviewer against checked-in minimized
  diffs with independent checks. See [Role Lab](../../docs/benchmarks.md#role-lab-testing-local-helpers-with-a-hosted-main-model).
- **Specialized probes:** `offline_compare.py` uses scripted loopback responses and synthetic
  token counts; `swe_bench.py` is an optional Docker/SWE-bench workflow with downloads and model
  calls; `retrieval_measurements.py` runs Rust retrieval measurements without a model.
- **Committed fixture inputs** live in `*-fixture/`, `project/`, `representative-rust/`,
  `representative-ts/` and `edit-grammar-corpus/`. The latter feeds `dial edit-bench`.
  Synthetic documents such as the interpretation XLSX are deliberate test inputs, not clutter.
  `generate_interpretation.py` regenerates committed synthetic interpretation inputs.

## Reports and comparisons

Write reports, downloaded datasets, benchmark environments and terminal captures under
`benchmarks/`, not Cargo's disposable `target/` or beside fixture inputs. This local workspace
is ignored by Git and Docker (except its README); traces and derived metadata may be private.
Compare matching suite/fixture revisions, model configuration and repetitions. Check correctness
before latency, tokens or cost; retain failed and invalid runs. Unknown usage is not zero usage.

`tool_invoked` is integration-path coverage, not a checked outcome. For grouped tools use
`{kind="tool_invoked",tool="search",action="text"}` to require that exact admitted operation.
A sibling operation, same-family schema, or unsuccessful trace lookup does not satisfy it.
Reports with only legacy name counts remain readable; they cannot prove a qualified action.
Dynamic MCP tool checks still use their exact `mcp__server__tool` owner names.
See the owning measurement guide for exact invocation, dependencies and interpretation limits.
