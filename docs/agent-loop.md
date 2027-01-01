# Agent loop and context maintenance

## Response length and progress

Dial asks for a short answer by default, with more detail on request or when accuracy requires it.
Interactive updates are for requested milestones, material findings, decisions, blockers and delays,
not routine tool calls. Desktop favors prose unless a visual is requested or clearer.
Dial asks the model to use concise tool arguments, avoid reconsidering settled decisions without
new evidence and reuse applicable checks on unchanged inputs. Required checks still apply.
This guidance does not cap output or lower the selected reasoning effort.

For successful hosted shell commands that print source or diffs, compact requests default to a 16 KiB preview when Dial retains the full result. An explicit `tool_preview_bytes` budget or shell output selection replaces that default. Noncompact requests can keep listings up to 24 KiB intact. Context and batch limits still apply.

Failed checks with a missing Perl module or a trailing search that may have found no matches retain their exit status and earn no pass. Before selecting implicit checks, Dial settles pending verification and revalidates inputs so a current build need not run again. Explicit commands still execute.

When a foreground check takes at least 30 seconds but earns no pass, the receipt reports its cost and recommends isolating the missing assertion. A fail-fast shell can capture a command's status with `rc=0; command || rc=$?`, compare it with `test "$rc" = 1`, then print a result. A direct `python3 -m package` probe in that form can verify a requested executable package directory even when that directory was also indexed as an input. Printing a result alone still proves nothing.

### Working habits

Dial's built-in prompt has a short fixed part (safety, trust, honest reporting and core working
rules) and optional habits. Turn a habit on or off in **Settings → Model → Working habits**
(**Advanced → Model tuning** in Desktop) or under `[habits]`. Restart Dial to apply a change; the provider's
prompt cache is then rebuilt once.

| Setting | Default | When on |
| --- | --- | --- |
| `regression_tests` | off | Add a regression test with each bug fix. When off, Dial still adds tests if you ask or the project keeps them |
| `update_docs` | on | Update documentation affected by a change |
| `comment_style` | on | Use clear names, comment only what is not obvious and fix stale comments. Also applies to workers that edit files |
| `exhaustive_checks` | on | When asked for every case, list candidates systematically and check for omissions and extras |
| `data_checks` | on | Compare computed values with their source and test near misses |
| `progress_updates` | on | Report key findings, decisions, blockers and delays while working. Does not apply to unattended runs |
| `cite_evidence` | on | Include file and line references in answers. When off, Dial still reports what it checked and anything that failed or is unverified |

Custom system prompts, templates and the short local prompt (`assistance.local.simple`) do not use
these settings. Habits are guidance to the model: they do not change approvals, the sandbox or
verification gates.

## Automatic sleep prevention

Dial automatically requests idle-system-sleep prevention while a foreground agent turn or
delegated worker is running. Each turn/worker owns its own request, so a background worker
can keep the machine awake after the foreground turn ends. Requests are released on completion,
error, cancellation, or process exit; leaving Dial open at an idle prompt does not keep it awake.
An active turn includes tool execution and waits for approvals or answers within that turn.

This does not change saved power settings, inhibit display dimming or screen locking, or request
that manual sleep be blocked. OS policy, lid closure and critical-battery behavior still apply.
macOS uses an IOKit idle-system-sleep assertion, Windows uses a system-required power request,
and Linux uses systemd-logind's idle inhibitor. Linux requires a reachable system bus and logind
permission; environments whose desktop power manager does not honor logind idle inhibitors may
still sleep. If acquisition fails, Dial reports a notice once per process (later turns and
workers still try again, silently) and continues the work without claiming
sleep protection. Hermetic evaluations do not request host power changes. Standalone commands
outside agent turns and background servers left running after a turn are not covered.

## Latest user request and corrected targets

Non-hermetic parent requests use the latest admitted user turn or steering directly when it is
visible in projected history. Built-in instructions give it precedence over conflicting older
plans without adding a reminder after each tool call. When neither that journal entry nor its
exact compaction carry is visible, Dial adds one request-only fallback based on admitted user
provenance, not summary prose, model claims or peer messages. Long messages retain a bounded
UTF-8-safe head and tail with an omission marker; the exact original remains in session history.
When the turn optimizer is enabled, the reviewed draft remains the model-facing instruction;
Dial does not reissue the raw original as a tail notice.

Git-ignored targets can be inspected through an explicit `read` or search `path` without changing
workspace permissions. Projection regressions verify retention of corrected targets, not whether
a live model acts on them correctly.

## Efficient tool use

Built-in full and compact prompts set one order of work: frame the outcome, acceptance criteria and
unknowns; gather with one planned batch of the most precise offered tools; then decide, act, verify
and report. Evidence suffices when each claim about the project (that something exists, is missing
or works) rests on a lookup made for it, or says in plain words that it is inference. Reuse returned paths and
excerpts; calls that need an earlier result stay sequential. One-call profiles and request-specific
limits still take precedence. This is prompt guidance, not forced scheduling or a measured
model-efficiency improvement.

When an offered tool can resolve an unknown that would change the next action, Dial's built-in
guidance asks the model to call it rather than guess, then use the result before deciding or
answering. This applies to hosted models through their native tool calls; reasoning summaries do
not trigger execution.

Before acting, the built-in prompts ask Dial to identify the governing field, contract or state
from evidence. Reuse what's already known; inspect only what's missing, such as a small sample of
real input before a data transformation. This adds no required planning step or model call.

The built-in policy states general batching guidance once; the `bash` and `finish` schemas retain
their ordering exceptions. Smaller schemas do not expand the automatic stable offer. Delegate
only clearly independent work. Compact search footers still report counts, incomplete coverage,
and a continuation cursor when available; they do not prove absence outside the searched scope.

When new evidence changes completed work, use `plan` with `action: "update"`,
`op: "record_finding"`, the completed step's 1-based `index`, a `finding`, `evidence`,
and one `tasks: [{"content": "…"}]` entry. This records the new observation under the
completed step without touching its original finding or evidence, and appends one required
execution step. New links use a stable ID (`late_findings[].follow_up_id` matches the follow-up's
`id`), not the title or position. Older findings without IDs still display their recorded titles.
An identical retry does not add duplicate work. Record it before starting the new work; Dial does
not require planning for ordinary edits or settled questions.

Replanning with `plan.create` and a nonempty `tasks` list replaces ordinary unfinished work while
retaining completed records and ID-linked steps. A replan, or a plan that outgrows 50 steps, archives
all but the three most recently listed closed steps and renumbers the rest. Closing, starting,
dropping or blocking a step never renumbers the plan, so several updates sent together can cite the
same numbers. Updates may name a step with `match`, a case-insensitive part of its text, instead of
`index`; a missing or ambiguous match is refused and changes nothing.
Supply only the new work; do not repeat retained steps. Use an explicitly empty `tasks` list to reset
the entire plan only when the user asks to discard it.

## Streaming delivery and cancellation

Model-to-controller payload delivery applies backpressure with eight queued frames, each containing
at most 16 KiB of string data, fragmented on UTF-8 boundaries. This is a 128 KiB queued-string bound,
not a total request-memory bound: the provider's current callback, one blocked frame, the terminal
reply and the controller's current event are separate. Event reassembly is capped by the existing
model-stream byte limit and fails explicitly rather than silently truncating an event.

Cancellation discards queued payloads and partial reassembly before waiting for the provider;
late text, reasoning and tool events are not delivered. A separate single terminal slot preserves
provider completion/error ownership. UI/journal failures disconnect delivery before joining so a
full queue cannot by itself prevent shutdown. These transport regressions use local fixtures;
they do not establish live-provider cancellation latency or measured memory/performance gains.

Foreground local and hosted model requests record lifecycle milestones in the existing per-session
`.streams` journal: request start, first observed response content, reported provider retries,
cancellation or discard when observed, and settlement. Foreground tool nodes also record start and
settlement, with a changed-path count when supplied by the typed result. These fields contain no
prompt, answer, or reasoning text. They are written as the events happen, so an interrupted session
can retain partial observations without requiring a final reply. Missing milestones do not imply
that the provider or tool did no work. Timestamps are wall-clock milliseconds; use the request
latency fields for elapsed durations. This is not a trace of provider internals or background jobs.

Session behavior measures the current reasoning phase from the first visible reasoning chunk;
it cannot see hidden reasoning. Reaching the time threshold (30 seconds by default) updates the
dashboard. Up to three review restarts per turn share a single budget. A reasoning-only request
can restart with a transient review if the prior tool round stalled, or if a tool-enabled request
keeps repeating a phrase (including on its first request). After the reasoning-time threshold,
the detector looks for at least four disjoint matches
of a ten-word phrase in a recent 2,048-word window, ignoring punctuation and case. After twice the
threshold (60 seconds by default), disjoint matches of an eight-word phrase also qualify.
An ongoing eight-word loop qualifies at the first threshold if it reaches twice the match
count (normally eight), covers at least half the words from first to last match, and the
stream spans the threshold. Higher Repeats settings raise the count; zero disables the
phrase signal. Elapsed time alone does not count
as repetition. Repetition is a heuristic, not a verdict about correctness. A reply already producing
answer text or tool calls is not interrupted. Signed-thinking
routes, provider-owned agents, and repair requests remain excluded; user stops and inference limits
remain in force.
An eligible tool-enabled request also gets a review when a single span reaches 50,000 visible
reasoning characters and its first and last chunks are at least twice the reasoning threshold
apart (normally 60 seconds). Silence after a burst does not count. Zero reasoning seconds
disables this signal. Reviews encourage batching independent lookups and checking changes
together where supported, without removing any required checks.
Transient model notes pair each metric with its evidence once; the UI retains its full scores
and bars. Automatic escalation and live round reviews require another step after refunds so
the model can use the advice. Completion review is independent of that check.

On interrupted retries, automatic effort prefers a lower supported level (low, then minimal
on the focused follow-up). Local phase hints use the server's recovery choice when available.
Explicit pins remain in force. The next normal request resumes the usual policy.

For an unpinned local `openai-effort` profile that explicitly lists `none` among its
`reasoning_efforts`, enable `[adaptive]` with `enabled = true`, `reasoning = true` and
`phase = "auto"`, and set `[assistance.local] thinking = "phase"`. A productive tool
batch can then turn reasoning off for one routine continuation (not exploration or
recovery). An interrupted reasoning retry can also use `none`. One stalled or failed
batch prefers `low`; a second without productive recovery prefers `high`, falling back
to `medium` if that raises effort. Neutral rounds do not erase failure history. These
choices change neither the retry limits nor the checks required to finish.

With automatic adaptive reasoning enabled, other OpenAI effort and Responses profiles
can lower effort for one request after a productive batch without failures. Investigation
targets `low`, editing and verification `minimal`, only when supported and below the
current effort. Local models still require phase thinking. This never disables reasoning
on hosted routes or overrides an explicit effort.

Artifact verification guidance is on by default for local models when local
assistance and verification are enabled. It does not require adaptive reasoning
or phase thinking. On the first tool-enabled request, Dial points to likely data output and
constraint lines and asks the model for one executable consumer check against the
saved file. These line references are hints, not a complete interpretation of the
task. A local repair brief distinguishes a current code failure from
one observed before a subsequent edit. A superseding pass ends that repair advice.
Model-written checks still use ordinary tool approvals and cannot replace required
checks. No extra model call is scheduled for planning or grading.

On local, tool-enabled routes, a retry already carrying interruption guidance gets one
focused follow-up if it is still only reasoning after 15 seconds of visible reasoning (or
sooner if the chat's reasoning threshold is lower). The follow-up asks for one concrete
action, an answer, or a specific blocker; it does not start another advisor request. This
uses the existing per-turn restart budget. A follow-up is not redirected again by this
rule, and a reasoning threshold of zero disables it.

The repetition retry asks for the smallest check that could disprove a plausible candidate. It
asks for an explicit failure on mismatch, a rerun after correction, and verification of any saved
artifact with its actual consumer. If no useful check applies, it does not ask for a tool call.

When the retry barrier withholds an identical failed tool call, it prompts the model to summarize
what the evidence rules out and choose a materially different diagnostic if the cause is unclear.
That diagnostic does not replace required verification: rerun the required check after fixing the
cause, or report the gap.
For repeated command exits with known effects and no committed paths, the model can
receive a shorter retry restriction after the first full notice in a turn. This only
shortens identical generic guidance, not the diagnostic, stored result or retry rule.

The bars use observations saved across the session: longest visible reasoning span (including the
live span while it streams), read imbalance, unchanged repeat rate, and wandering rate. Recent
calls still supply examples and trigger reviews; a past pattern does not by itself trigger another review.
Each session can change its thresholds between turns: visible reasoning seconds, stale reads without
actions, unchanged repeats, and switches between stale lookups. Zero disables the signal; wandering
is off by default. Desktop's manual nudges use the regular steering queue instead of these triggers.

#### Local recovery advisor

**Settings → Advanced → Local recovery advisor** (`experimental.local_recovery_advisor`)
is on by default and can be turned off with `experimental.local_recovery_advisor = false`.
After the existing repetition detector stops a reasoning-only request, Dial
can ask the active local model, on the same route, to consolidate the complete visible reasoning
and select one concrete next action from the approaches already considered. This runs after the
stopped request settles. The advisor has no tools. Dial sends only the selected action to the
original model as a one-shot instruction to execute it without reopening the analysis. Any tool
call the original model makes still goes through normal admission and permissions.
The trace is transient and redacted before use; if it exceeds 256 KiB, Dial skips the advisor
instead of sending a partial trace. The generic review restart still uses only its short excerpt.
The advisor does not override temperature. Tie-break instructions do not guarantee determinism.

Without an eligible action or a valid selection before the short deadline, Dial uses the existing
review restart. A reply already producing an answer or tool call wins; user stops and turn limits
still apply. This runs in the main chat loop, not in hosted inference or delegated worker loops.

#### Hesitation loop guard

**Settings → Advanced → Hesitation loop guard** (`experimental.hesitation_loop_guard`) is off
by default. When enabled, Dial watches streamed reasoning across every provider for repeated spaced
self-interruption pivots (`wait,`, `hold on`, `on second thought`, `let me reconsider/double-check`,
`actually, wait/no`) inside a rolling window and retries with a redirect once the count reaches
**Settings → Advanced → Hesitation loop pivot limit** (`experimental.hesitation_loop_pivots`,
default `10`, range `3..=30`). If a redirected reply comes back empty, Dial retries once directly.

## Launch-context recovery

Native shell execution carries typed controller-owned launch facts across foreground commands,
named sessions and managed pipe/PTY jobs. Shared parent/worker feedback uses these facts to
distinguish an invocation without a terminal or open stdin from an unavailable capability.
Bounded terminal/input diagnostics are advisory signals, including applications that exit zero;
they are not status, authorization or behavioral verification. Eligible deferred tools are named
with loading instructions; policy, unsupported routes, cancellation, uncertain effects and
incomplete output retain their boundaries. Recovery never silently replays a command, changes
its target, enables PTY globally or interprets a shell command as a tool call.

Repeated-read recovery uses exact file content identities and the existing visible directory
listing. A directory listing change (including a visible nested addition/removal) releases only the
matching read feedback; unrelated or excluded/deeper-than-listing changes do not. Directory
identities are recovery bookkeeping, never edit witnesses, authorization or verification credit.

Existing managed jobs are inspected and controlled by their identity, not duplicated. Both direct
starts and auto-background adoption require an observation before named-target completion credit.
Requested-target evidence remains tied to the current effect epoch and records behavior as
`not_assessed`. Offline and real-local-model launch/input cases are in
`examples/benchmarks/recovery.toml`; scripted results establish harness behavior, not model quality.

## Failed prerequisites and tool receipts

Within one parent or worker tool batch, a failed native mutation withholds unstarted actions
whose source dependencies overlap or cannot be established, including checks and opaque launches.
Diagnostic reads, job observations and proven-disjoint native actions remain available. Results
already prefetched or executed retain their actual outcomes. The next model request may inspect
or correct the prerequisite within the same permissions; no operation is replayed automatically.
A failed `bg start` is likewise a prerequisite of later `wait`, `output`, `input`, `close_stdin` and
`resize` actions on the same job name in that batch: they are skipped unexecuted, because the job
does not exist. `kill`, `list` and actions on other jobs still run, and a start refused because
the name is already running does not skip actions on the running job.

Native calls in one response run together as a wave only when their resources are provably disjoint. A read-only `bash` command is narrowed to its own files only when it is one plain `cat`, `wc`, `head`, `tail` or `stat` whose operands are literal workspace paths (a directory operand covers its contents) that the native resource rules admit: not a symlink, a hard-linked file, a path outside the workspace, or a missing file. Options are matched against an exact per-program list; an unlisted, abbreviated, bundled or `=`-suffixed option keeps the whole-workspace read, as do pipes, redirection, expansion, globs, stdin reads, `wc --files0-from` and file handles. A `cwd` argument narrows only when it is an existing directory reached without a symlink. Such a read waits behind any write to a path it does not name. `--` ends option parsing. `stat -f` is read as GNU's boolean `--file-system` flag, so on BSD or macOS, where `-f` takes a format, the format is an unresolved operand and the command falls back to the broad read.

After a write fails, a different working directory does not prove a later shell command is independent. In the same batch, shell launches with unknown dependencies are skipped; diagnostic reads and native actions with provably disjoint paths remain available.

An observational native no-op does not advance the source-mutation revision solely because its
tool is named `edit`, `write` or `ast_edit`.

Failure recovery preserves committed paths even when a later recording step failed; source-contract
advice must not describe those edits as unapplied. Correct the named cause and continue only the
failed or unfinished operation, not the whole turn. Unknown effects require inspection, and
controller-owned permission/interruption boundaries still decide whether continuation is allowed.
Recovery notices refer to the original result rather than copying its output when a tool-call loop
repeats. An unexecuted duplicate is not fresh evidence. A filtered command's exit status may hide
upstream failures; inspect unfiltered output and upstream status before crediting a check.

With efficiency enabled on routes that allow projection, a large, fully retained nonzero
command result with no recorded changes can show its opening and the context around the first
recognized diagnostic, followed by the rest of the failure and a link to the original.
An ambiguous failure stays visible. Repeated read-only results can share the previous output
even when elapsed time differs. These choices apply to new results, not the stored journal.

The working prompt favors reusing supplied evidence and batching targeted lookups instead
of surveying the environment. With efficiency and `compact_requests` enabled, an unqualified
single local text read uses at most 12 KiB for its first page. Follow the continuation or ask
for a range or explicit budget. Only displayed rows count as edit witnesses. Batches and
explicit selections keep their usual limits.

Compact unattended runs index multi-action groups by name for discovery. The built-in prompt
asks for a representative check before scaling up, revisiting assumptions and output fields
when evidence conflicts. Batch safe scratch cleanup with the change and check, preserving the
check's status. A bounded unattended wait on a moved command skips routine check-ins, not
failure or stall notices. A recognized background server launch is setup only; a separate
foreground assertion must still expose its own failure.
Simple preparation such as `sleep` or `cd` may precede a timeout-wrapped client. A trailing
diagnostic can still mask an assertion: use `set -e` or explicitly propagate the client status.

With `efficiency.small_case_guard`, the first compact unattended request can point to up to
eight constraint lines and one possible uncertainty in the task, skipping fenced examples.
These are suggestions for a small counterexample, not evidence of acceptance. With
`efficiency.minimal_unattended`, Dial omits this line selection. The minimal built-in prompt
asks for independent expectations, boundary cases and verification of each behavior, including
when a model profile allows only Bash. An unrecognized output comparison still earns no
credit; Dial distinguishes that evidence gap from a timed-out check. Verified shell
source views and reads can cite overlapping rows while keeping new lines visible. `fresh:true`
requests the full read again. New Python cache directories no longer trigger directory-change
advice; Dial does not delete them.

`efficiency.minimal_unattended = true` opts into shorter instructions and defers Eval on
compact unattended runs with stable tool discovery. The initial core is read, edit, write,
shell and tool discovery. Explicit tool loads, approvals and verification still apply.
The default is off; attended sessions and lean-local or coding-core profiles keep their own offers.

A simple foreground `command -v`, file predicate (`test -e/-d/-f/-x`) or single-file
`grep`/`rg` probe returning 1 with complete, empty output and no recorded changes can report
a negative result instead of general failure coaching and an exact-retry barrier. This does
not prove absence or grant verification credit. Exit status and raw errors remain recorded.
Explicit checks, pipelines, redirects and uncertain effects do not take this shortcut.

Tool-loading receipts describe effective next-request availability, not just requested pins.
Loading and unloading the same tool in one request is refused before mutation; removing a pin
does not necessarily remove a core offered schema. Persistence failure remains an error. Search
readiness breaks relevance ties only, and never hides an eligible exact blocked name or widens
a worker's tool allowlist.

## Context maintenance

The agent re-evaluates context pressure at request boundaries using the larger of the serialized-request estimate and the calibrated provider-token estimate. Successful compaction returns to the loop and the replacement request is measured again; it is not limited to one proactive compaction per user turn. Failed attempts are associated with the unchanged request snapshot so the same dead end is not retried until history changes.

Failed blocking compaction applies the same growth-based retry floor to speculative launches, so
small tool results do not restart the failed method chain in the background. New user steering
clears that backoff. Successful background claims, overflow recovery, investigation rewinds and
context rollovers release duplicate-evidence restrictions just like blocking compaction: an
earlier result that left the active history cannot be required as visible evidence.

Context-economy decisions and request-overhead telemetry use the shared provider-neutral wire
estimate, including structured text, native replay and attached images while excluding internal
bookkeeping. Large structured/image suffixes therefore protect a warm prefix just like plain text.
Developer instructions count with system overhead, not conversation history. These estimates are
not billed token counts. Contradictory cache-write TTL buckets (including arithmetic overflow)
leave API cost unknown instead of producing a guessed or inflated charge.
When a request overflows even after ordinary maintenance, the existing lean-tool fallback also
uses the lean instruction variants. It does not keep paying for full workflow prose after reducing
the schemas; configured rules, project context, safety boundaries and explicitly loaded tools remain.
The built-in overflow environment keeps deferred tools listed by exact name without expanding
their capability previews. Ordinary lean-local prompts retain their bounded capability hints;
operator replacement prompts and templates retain their existing inventory behavior.
With efficiency enabled, non-hermetic sessions use compact built-in engineering, execution,
workflow, delivery and delegation prose, including hosted models. Full specialized-tool rules,
visual-verification guidance and the callable schemas stay in place; this does not enable the
lean local tool profile. Deferred MCP tools use a bounded, untrusted per-server index when
`tool_search` is available, instead of repeating every tool's name and description. Discovery
still searches the entire eligible catalog and loads schemas for the next request. Native tool
previews, operator instructions, custom templates/replacement prompts and project context are
preserved. Without search, the full MCP inventory remains. Disabling efficiency restores the
full built-in prose and inventory. Prompt-byte savings alone do not prove a live-model speedup.

In unattended sessions, compact guidance avoids repeating tool mechanics and asks for a brief
answer unless the user requests detail. Exact response formats, evidence, skipped checks and
blockers still take precedence.

The compact built-in environment also refers to the supplied callable schemas instead of repeating
their tool-name inventory. The schemas, deferred discovery catalog and capability-scoped rules are
unchanged; custom templates and replacement prompts retain their existing environment inventory.
This removes duplicated input text, not tool access, checks or user/project instructions.

An earlier shared-policy compression retained profile selection, tool schemas, permissions,
completion checks and operator-supplied content. Its rendered fixture (17 offered tools, empty
project/operator context, default reasoning strategy) measured the historical comparison below;
later wording changes, including answer-delivery guidance, are not reflected in these numbers:

| Presentation | Policy bytes before → after | Total message-text bytes before → after |
| --- | --- | --- |
| Full | 12,805 → 9,528 | 13,709 → 10,432 |
| Compact | 8,535 → 6,245 | 9,311 → 7,021 |
| Lean | 8,535 → 6,245 | 9,439 → 7,149 |
| One-call | 8,357 → 6,177 | 9,261 → 7,081 |

Reproduce current sizes with
`cargo test --locked -p dial-agent --lib compact_policy_stays_within_its_byte_budget -- --nocapture`.
These are UTF-8 text bytes, not tokenizer counts, serialized provider requests or live Harbor
prompts. Tool schemas and task context are excluded. Compact mode omits the optional diagram
style suggestion; one-call, trust, disclosure and capability-scoping rules remain. Model quality,
request counts, elapsed time and token-use effects are unmeasured pending controlled evaluation.
Rebuild/restart Dial to use the source changes; an existing binary is not patched in place.

The built-in prompt puts the requested outcome and its success condition before tool selection. Answer from sufficient evidence; investigate when the answer or next action depends on a missing fact. If explanations compete, choose a check whose result would distinguish them. Progress notes communicate meaningful findings, decisions or delays rather than narrating each call. Final answers lead with the result and disclose material verification gaps.

Dial is guided to group known work, including independent checks, up to the point where a result could change the next action. Each check must still expose its outcome. This is a scheduling decision within the offered call limit, not a reason to skip verification or launch speculative work.

The shared tool policy guides reading before editing, using `edit` for existing files and `write`
for new files or full replacements, without pushing edits into shell scripts or forbidding them.
For standalone artifacts the built-in prompt asks for acceptance attached to `write` when
`verify` is offered or loadable, as in unattended runs, otherwise foreground `bash` with `check:true` and `check_paths`. Batch
routes can send both calls in one response; single-call routes wait for write success. When
generating by shell, chain generation and a saved-file assertion with `&&` in one declared
check. Even without checkpoints, the first such command can check a newly created requested
file. Redirecting to that file alone does not count as examining it. A failed write blocks
dependent checks even when the shell command itself is read-only. An expected/actual
mismatch should identify the failing input, so the next request can repair and rerun the same check.
The runtime inventory resolves executable names on the shell's configured path, excluding hidden
paths. If neither Python name resolves, it advises choosing an available helper before drafting one;
a different engine is only partial evidence for Python-specific behavior. No probing turn or
installation is required, and a resolved path is not a guarantee that execution will succeed.
Once the requirements and required checks are satisfied, further probes need a concrete uncertainty.
The existing `verify` tool revalidates declared inputs before reusing a pass; the shell pace
guard remains advisory because command identity alone cannot prove an external environment fresh.
The shell pace guard compares complete commands, working directories and named sessions rather
than shared pipeline heads. Different filters, shell prefixes and presentation separators do not
make an inspection redundant. Its advice refers to captured output only: a downstream filter may
have discarded producer output before artifact capture.
Normal, nonminimal default offers prepare the mandatory containment gate before including `eval`;
failed preparation omits its automatic offer, including retained task routing. Passive readiness
only reads the cached result, while explicit loads, pinned and child selections retain control
operations. Cell execution still fails closed. Repositories offer `git` without a loading round.
Pinned selections and model/mode restrictions still apply; registration policy is unchanged.
When Bash cannot find Python, recovery recommends an `eval` cell only if the current tool
offer includes it and its language launcher resolves. JavaScript is not a substitute for a
Python-specific validation requirement: run an equivalent behavioral check or report the gap.
When a foreground validation command exits 127 and a subsequent edit has no applicable check,
Dial asks for a check against the saved result. The completion gate allows one recovery, not an
unlimited retry loop. Reading the file back is not a passing check; if no suitable runtime exists,
report what could not be verified.
Python checks reporting a located `RuntimeWarning: coroutine ... was never awaited` are unverified,
even with exit zero; the coroutine did not establish behavioral coverage. Testing guidance calls
out queued work and awaited cancellation cleanup, not syntax-only or synchronous cleanup stand-ins.
Final verification guidance also checks deliverable file sets without temporary build outputs and
uses the expected caller/environment rather than test-only overrides (for example, a temporary
PATH export cannot prove an executable is installed on the caller's PATH). These changes target
observed extra turns and missed requirements; unit tests establish contracts, not a model speedup
or a successful fresh benchmark.

Built-in guidance asks agents to scale effort to uncertainty, impact and reversibility, reuse
visible evidence, and implement once the path is supported. New or contradictory evidence can
reopen investigation; successful edits alone do not prove correctness. Isolated tests with test
doubles are permitted but cannot substitute for live integration evidence. Failed checks require
diagnosis, not weakened assertions. Preview instructions follow the configured browser/server
capabilities rather than naming unavailable tools. Delegation handoffs carry the outcome, owned
scope, shared interfaces, evidence references and checks with an owner. Shared builds/checks wait
for relevant edits to settle; repairs or changed inputs still need rechecking. These are prompt
policies, not enforced scheduling or proof of live-model compliance; they do not add model
requests, enable delegation automatically, or change tool and approval permissions.
Delegation is selective by default: coupled implementation and focused testing stay in the
main loop; independent parallel work, fresh-context review and context isolation can use workers.
`task.prefer_subagents = true` (Settings → Tools → Subagents → Prefer subagents) instead adds
specialist-first and tester-owned verification guidance. Neither setting enables withheld tools,
changes worker permissions/concurrency, or bypasses configured completion checks. Both full and
lean prompt variants use the preference; custom replacement prompts remain operator-owned.
No live-model quality, latency or cost improvement is implied by this prompt-policy change.

When provider retries and fallback are exhausted after settled tool effects, a retryable
failure (including rate limiting or a dropped stream) can pause a foreground turn as
incomplete. Say `continue` in that session to use the recorded results. Dial does not
dispatch partial calls from the failed stream or automatically repeat completed tools.
Inspect current files and external effects before retrying; this is not a rollback or
a guarantee of recovery from process loss. Unknown effects still require investigation.

Within a turn, Dial compares successful investigation results with evidence still visible
to the model. An entirely redundant observation can return just a notice pointing to the
earlier call. Searches run again before comparison so new matches are visible. Changed
content, partial failures, explicit fresh reads and verification checks are not discarded.
After a failed Eval cell, three consecutive cells (including the failure) without a
passing check can prompt a single reminder to reuse the checker and batch cases. This
is advice, not a duplicate verdict: distinct diagnostics and results remain visible.
After a repair to an artifact with a failed attached acceptance check, Dial can suggest
the original `verify` target. The suggestion neither runs the command nor grants credit.

Workspace access is standing context, not a new task. Recovered instructions follow the
mode notice. When a check is missing, Dial can show how to bind an assertion to the saved
file or request a foreground shell check that fails on mismatch. Printing isn't a check.

Final reports reconcile common standalone success statements with the controller outcome
and check coverage. A rejected summary cannot assert “Task complete. Final state verified.”
An accepted edit without current check evidence can still be delivered, but a blanket
verification claim is qualified. This does not validate arbitrary prose or rewrite raw
streamed drafts, quoted examples or scoped test results.

Full and compact built-in parent prompts share the same testing-decision policy. Agents are
asked to inspect owning coverage first and reuse it when it catches the regression: a code
change alone does not require a new test. New tests address a specific uncovered behavior,
invariant or failure boundary, at the lowest sufficient layer, without duplicating input
matrices. Worker/test-runner role guidance and the example test-runner skill follow the same
decision rule. Reports briefly identify reused coverage or the gap requiring new tests.
For fixes the built-in policy asks for a behavioral invariant, the original case and
meaningful variations such as boundaries, repetition and ordering. The portable eval
[`dial.regression` helper](execution-and-web.md) can generate and replay a focused test.
The model selects the invariant and generator; the prompt alone is not evidence of coverage.
Checks are optional unless required by configured/user gates; when warranted they start focused
once relevant edits settle, not after each edit. While work runs, advance independent steps
without changing its inputs. When blocked, wait directly for the dependency that unblocks you;
check status only when it changes the next action, such as when diagnosing a stall.
A model-registered acceptance helper runs on registration and stays in the turn's verification
selection. To rerun it automatically between
edit batches, opt in with `verification.auto_registered_checks = true`. Diagnose errors before a
rerun and disclose gaps rather than inventing required optional checks. When three model rounds
in a row each make one lookup (`read`, search or safe shell, ignoring a `todo` call beside it),
the turn can advise batching independent lookups with known arguments. Reuse complete numbered
source already returned. Collect known files and ranges into one `read` with `paths`, even on a
one-call route; keep dependent lookups separate. The advice can repeat every three such rounds.
Lookup, edit and shell batching tips are marked as Dial notices to apply silently. They yield
to task and completion reminders; they are not new requests or evidence of completion.
With verification enabled and `verification.completion_evidence` off, the model decides how to
confirm its result. An unattended run is not sent back because no check was recorded or because
Dial did not see an input being read; a stated comparison such as "I compared it and it matches"
is enough to finish. The statement earns no verification credit: `completion_evidence` still
records whether a check was observed. The built-in guidance asks the model to plan the
confirmation up front, do it in the call that produces the result, and skip checks that can't
change the answer. If the latest check failed and no later check passed, Dial asks once for a fix
or a concrete blocker, then ends the turn `incomplete`. A later check that exited 0 but that Dial
could not parse lifts this block without counting as a pass.
For a missing runner, Dial checks the launch diagnostic against the command. A complete
capture's own artifact link is not another diagnostic. Ambiguous or incomplete output does
not establish a missing runner, and an unavailable runner never earns a passing receipt.
Read-only answers, opaque commands alone and genuine stops for input or permission are exempt.
On Unix, a read-only inspection ending in `2>/dev/null` preserves current evidence, including
in a read-only pipeline. Blank lines between read-only inspections, on every platform, also
preserve it. An inspection does not itself count as a passing check or bypass approval.
`openssl x509` and `openssl rsa` with `-noout` and only printing options are inspections too.
After any other finished shell command, a passed shell check stays current only if it declared
`check_paths` and those files, plus every output of the turn, keep the same content and mode. A new
output, a missing file, a background process or an undeclared check expires it.
When a round whose only work call was a successful `edit` or
`write` is followed by a round whose only work call is another edit or a `bash`/`verify` call, and
that happens twice without a multi-call round between, the turn adds advice to send the next edit
or the check in the same response as the edit, and repeats it every second occurrence. A failed
edit's follow-on is not counted, and one-call routes get no such advice. Both notes are advisory:
the follow-on may have needed the earlier result. When a shell command runs every Cargo, pytest or
Go test after a turn changed at most eight files, Dial suggests the related tests it would select,
once per turn. The run is not stopped, and nothing is suggested when a change maps to a whole test
target. Broader runs need affected interfaces,
unresolved risk, an explicit request or a required project gate. Passing evidence is reusable
only while relevant code, command, configuration and environment remain unchanged; uncertain
inputs need rechecking, and reuse is not a new execution. This guidance does not relax
completion checks or project gates. Test-authoring time, run time and live-model compliance
have not been measured; no efficiency or outcome improvement is claimed.

For an unlimited foreground output setting, the model's advertised output ceiling is bounded by
the context remaining beside the current prompt; it is not reserved in full before admission.
Explicit output limits and the compaction policy's response reserve remain authoritative.

Both foreground and worker admission preserve the configured response reserve, using the effective
model/profile context cap. The lean fallback runs when the prompt would consume that reserve,
not only after it fills the entire window. Lean discovery keeps exact loadable names and omits
their optional descriptions; discovery still supplies those on demand. If immutable instructions
and pinned schemas still cannot fit, the request fails before inference without silently unloading
explicit tools or discarding the session's unfinished work.
The lean presentation also shortens built-in engineering and execution guidance while retaining
approval, trust, preservation and verification rules; operator-supplied instructions are not shortened.

Ambient provenance recall and saved-codebase records are appended only when absent from the current
visible branch, even with optional efficiency settings disabled. Exact note records and source/finding
rows are deduplicated individually, so a changing neighbour does not repeat unchanged evidence.
Revisions, content, source digests and provenance must still match; changed records reach the model.
Earlier messages and cacheable prefixes are not rewritten. Compaction or branching that removes a
record permits retrieval again. This is exact-record admission, not semantic merging or a combined
ambient byte budget. Automatic semantic/Hindsight recall also admits facts against the latest user
subject, not arbitrary words from prior assistant discussion; explicit recall remains broad.

With efficiency enabled, foreground and worker requests can replace a new repeat of a successful
read-only call (at least 512 bytes) with its own artifact pointer if that saves at least
256 bytes. Tool, parsed arguments and output must match; reads also need the same stamped
path, source digest and range. For equal or growing grep pages of at least 1 KiB each,
byte-identical numbered rows in the same positions may instead be folded, retaining new
file witnesses, changed rows, coverage and continuation. The original result and sent prefix stay
unchanged. No execution is skipped, no model request added and no verification credit inferred.
Errors, ambiguous IDs, partial execution records, mutations, explicit refreshes and artifact reads,
media and opaque replay are excluded. Preserved-thinking models and hermetic foreground requests
admit no new pointers. A changed call, result or anchor invalidates its projection. If compaction
removes the anchor, read witnesses and row deltas revert to full output; standalone exact-repeat
pointers remain retrievable. Pressure pruning is a separate policy.

Compact unattended runs list large loadable groups by name; discovery still supplies exact
actions. Repeated failures can use shorter retry advice. Long, fully retained command failures
can omit progress before the first diagnostic, keeping the start, nearby context, the diagnostic
and everything after it, with an artifact link to the full result.

When a foreground Python cell reports a truncating write attempt on a previously read file,
Dial compares the file's end-of-cell digest with the later disk observation. A match is a hint,
not proof of authorship. Unexpected changes still need inspection. A different digest follows
the usual external-change path. This grants neither edit anchors nor verification credit.

Native shell source views can reuse unchanged rows from visible reads and vice versa. Eval
output can supply context when it shows an entire file matching a recorded read digest. Raw
shell output is not trusted as source evidence. Use `fresh: true` to get numbered rows again.

A bare `wait` after background probes in the same shell can settle the temporary jobs without
triggering a service warning. A wait inside a subshell does not settle the parent's service.
If a compound check ends with inspection and the aggregate failure is ambiguous, Dial retains
the exit status and asks for isolated verification rather than treating it as a confirmed code
failure or granting a pass.

Ordinary coding tasks no longer carry unrelated `web_search`/`web_fetch` schemas. Explicit web
research or URL intent routes the relevant tools locally before inference; missing matches remain
discoverable with `tool_search`/`tool_load`, and explicit pins, configured tool restrictions and
hermetic offers retain their meaning. Routing does not itself call a model or execute a tool.

With `thinking = "auto"`, Dial looks for a fresh matching cached effort judgment only once per
turn, when an effective request profile first declares selectable reasoning efforts. A supported
fallback can trigger the lookup; later steps and repair rounds reuse the result, including a miss.
On a miss, Dial keeps the model default unless [live decision advice](model-routing.md#optional-live-decision-advice) is enabled with an explicit decision role. Then the first eligible request may obtain and cache an effort choice. External-thinking and hermetic turns skip the lookup. There is no background inference.

Streaming accounting retains the latest provider-reported counters from each failed/retried
attempt, without adding cumulative snapshots together or counting the accepted final reply twice.
`partial_reported_attempts` distinguishes these observations from complete responses; their
usage remains incomplete and unpriced. Missing counters and unreported attempts are never
filled from prompt estimates. Model, purpose, worker and turn attribution remain attached.

Overflow recovery uses a fit-only compaction target: the request only needs to fit the model's context window and output reserve, even when the normal auto-continue threshold would pause the turn. Compaction preserves complete assistant/tool groups while tolerating orphan or duplicated tool-call records in irregular imported history.

When a provider reports a larger prompt than Dial estimated, later projections are calibrated on that count. A request that grows adds the estimated difference; a request that shrinks (after compaction or a lean offer) keeps the measured ratio rather than the whole gap, so only the share of the gap on the fixed context and the kept tail is reserved. Compaction fails as a fixed-context overflow only when the system prompt, tool definitions, transient context, retained state and the response reserve alone exceed the window. In that case, or whenever overflow compaction cannot make room, Dial retries once with lean instructions and tools: discovery-loaded tools are released (explicit loads stay), `tools` discovery stays offered, and a fixed-context overflow plans the retry against the compaction response reserve instead of the model's full output ceiling. If even the lean request cannot fit, the turn stops and recommends a larger-window model or a new session; saying "continue" would resend the same request.

Portable summaries update the previous committed summary with newly summarized history instead of summarizing the summary as transcript. A cut within a user turn gets a distinct turn-prefix summary, while the recent suffix remains verbatim. Every subsequent turn-prefix or branch window explicitly integrates the prior output using the original format.

Update instructions prioritize active requests, approval boundaries, unrelated work, unresolved failures, running tasks, current edit-witness distinctions and verification gaps; resolved incidents retain their supported resolution and retrieval pointer rather than repeated diagnostic transcripts.

File-operation inventories prioritize recent mutation targets, with at most 16 targets per list and 4,096 combined path bytes; older read inventories do not accumulate across summaries. These lists are attempted targets from call arguments, not edit witnesses or evidence of successful reads or modifications; legacy tags remain readable, and full calls/results remain in session history.

Summarizer input is divided at message boundaries, conservatively discounted against the selected summarizer window, and a rejected window is halved and replanned. Single messages too large for a window are clamped with an explicit omission marker.

Parent and child conversations share transport reply recovery in `agent/run/turn_recovery.rs`:
empty or malformed output has finite recovery, while nonempty prose goes to the state completion
owner. Candidate wording, quotes, optional future work or repetition never establish completion.
The shared completion gate owns the single instruction-scoped work/investigation nudge described
below; productive work remains unlimited when `max_steps = 0`.

### Turn reliability boundaries

One turn state covers a whole user turn: verification-repair and stop-hook rounds resume it and
count only their own steps. One-shot notes stay queued until a model reply is actually received,
so a request discarded by overflow, failover or regeneration does not lose them. These boundaries
end a turn with a stop report and keep completed work, instead of failing it:

- 24 consecutive steps without a model reply (compaction, fallback or context retries making no
  progress). Context-overflow retries count consecutively, and an overflow that compaction cannot
  fix retries once with lean instructions and tools, then stops the turn.
- Recoveries of any kind without productive progress (unusable replies, rejected previews,
  regenerations, length stalls and stalled tool rounds) share one ledger and stop after 16
  setbacks. There is no growing corrective prompt or redirect-at-six request. Configured local
  escalation still applies at its existing authorized, cost-bounded steps; no stronger model is
  selected implicitly. Parent and worker tool results settle once per model round, before a
  terminal answer is published, not once per failed call. Novel returned observations, novel
  committed mutations and new actual verification observations can reset the ledger; successful
  bookkeeping, reused checks, repeated observations and no-op/reverted edits cannot. A mixed batch
  retains real productive work even when another call fails. Bookkeeping-only rounds are neutral:
  they neither consume nor erase recovery debt. Automatic continuation and context rewriting do
  not erase that debt. This is an execution-fact boundary, not proof that an observation is relevant
  or that the requested task is correct.
  When independent evidence stalls, the next retry can carry a temporary suggestion to isolate
  a failing prerequisite, verify an edit or change the source of an observation. This applies
  to foreground and delegated turns without extending their budgets. During compaction the
  bounded historical check summary favors unresolved checks over passes. An incomplete newer
  receipt masks an older success for that command; retained receipts do not establish freshness.
- `--max-time` and `[budget]` cost caps are checked when a step is admitted, between the calls of
  one tool round, before settlement makes further model calls and while a reply streams; a
  request's timeout is clamped to the time left. A running `bg` wait, including `timeout: 0`, ends
  when the deadline passes; the job keeps running. A capped model that reports no price gets a
  one-time notice that the cap cannot stop it.
- With a finite step limit, the last step asks for a report and runs no tools. At 80% of the
  `--max-time` window or a cost cap, the model is asked once to prioritize finishing. With
  `--max-time`, a `time_left` notice gives the minutes left at the start and again at half time,
  and a `bash`/`eval` call whose `timeout` reaches past the deadline, or a `bg wait` with
  `timeout: 0`, gets a `[Time]` note with the time left, so long work is planned to leave a usable
  result before the run ends.
- The `portable_rules.max_regenerations` limit and a refusal to continue after uncertain effects.

### Answer delivery and work completion

Plain replies, `finish`, and explicit clarification use one controller completion decision. Open
deliverables, live jobs, stale or failed required evidence and unverified edits cannot be accepted
as completed or bypassed with `outcome=answered`. A refused candidate is kept beside its observed
unmet prerequisite and the turn ends `Incomplete`. Optional follow-ups remain separate, and explicit
blockers and necessary questions retain their non-success outcomes after investigation.
Dial does not infer a missing deliverable from a sentence in the report. Use a recorded step or
required deliverable to track outstanding work, `Incomplete:` to report an unfinished attempt, or
`finish(outcome=blocked)` to name a missing prerequisite. Quoted examples and optional follow-ups
are not evidence that the requested work failed.

For `finish(outcome=answered)`, `summary` is the reply shown to the user. Give the finding itself,
not just the fact that you investigated. For a version comparison, lead with what changed; use
tag or changelog status to qualify the findings. This is answer guidance, not a wording check.

When asked to act, do the work rather than promise it. When asked only for a plan, give the plan.
Routine reports normally need just a sentence or two with the result, the decisive check and any
material gap. This is a default, not a cap on a requested answer.
If a `blocked` or `needs_input` summary repeats its reason exactly, the reply shows it only once.

A genuine plain clarification is returned as `needs_input` without asking the model to repeat it
through `finish`. The optional typed form, `finish(outcome=needs_input)`, can supply a question and
up to eight choices. The plain reply classifier runs before waiting for background jobs; rhetorical
questions and questions inside code do not request input. The lean-route investigation reminder still
applies if available workspace evidence could answer the question.

Open steps authored or explicitly resumed for the active instruction refuse `completed` and
`answered`. Earlier or unscoped planning steps stay in the ledger without vetoing a new answer.
A final reply never closes todos or removes required deliverables. Use `todo done` for finished work,
or record a real prerequisite with `todo block` and report it with `finish(outcome=blocked)`.
The separate UI notice counts retained work without adding a disclaimer to an accepted answer.

With verification enabled, an unattended turn that recorded a workspace or environment effect
needs current evidence before either `completed` or `answered`. Any of these, run after the last
effect, counts:

- a configured foreground check, `verify`, or `bash` with `check:true`;
- a passing Eval assertion bound to the current file contents, or a clean Eval cell that names a
  changed file and fails on mismatch (`assert`, `raise`, `throw`);
- a successful foreground `bash` command that runs tests (`pytest`, `cargo test`, `npm test`,
  `go test`, `jest`/`vitest`, or a directly invoked helper such as `python3 test_regex.py` or
  `./check_output.sh`), without `--no-run`, `--collect-only` or `--list`;
- a successful foreground `bash` command that names a changed file (not only as a `>`, `tee` or
  `-o` write target) and fails on mismatch: `assert`, `exit 1`, `diff`/`cmp`, `test`/`[ ]`,
  `grep -q`/`-x`, `curl --fail`, Perl `die unless`;
- when the effects changed no recorded file (installs, services, configuration), such an
  assertion about the environment;
- for documentation-only edits (`.md`, `.txt`, `.rst`, `.adoc`), reading a changed file back on
  the final state;
- a current native capture, when an exact visual target is declared and all declared
  requirements are observed.

The usual pipe-masking and display-only rules apply to shell commands. Words that a command only
prints (`echo 'assert'`, `printf 'cargo test'`) and `console.assert` do not count, and neither
does Dial's automatic parse or compile check of a changed file (`python AST:`, `cargo check:`),
nor a build, lint or type-check run, which shows the code loads but not that it does what was
asked. Pure lookups owe no post-edit check; diagnostic wording does not waive the gate after an
effect. A passing shell check or current Eval evidence covering the changed files can resolve an
earlier validation launch gap (exit 127).

Missing evidence with no failing check does not by itself end a turn `incomplete`. After the one
verification reminder, or at a stop boundary where no reminder can follow, the completion is
accepted when the model examined the result on the final state, and the gap is listed under
`disclosed_gaps`. Examining means a successful `bash` or Eval call that showed output and named a
changed file, a `read` of one, a browser inspection, or, when no file change was recorded, a
read-only inspection. A turn still ends `incomplete` when a check fails, required work is open,
or nothing was examined after the last change.

`verification.completion_evidence` (Settings → Verification → "Require verification evidence to
finish") controls this requirement, and it is **off by default**: the rules above apply only once
it is turned on. Off, the narrower edit and unread-input review described above still applies.
Failing checks still block completion while `verification.enabled` is on.

`completion_evidence.checks.current_shell_pass` reports a passing shell check for the current
revision. It contributes to `verification_coverage` without inflating ledger counts or proving
named requirements. File-bound Eval receipts remain separate under `artifact_local_checks`.

Default unattended runs offer `eval` on the first request when `eval.auto_offer` is enabled,
containment is available and a configured runtime resolves. The tool asks the model to inspect
real records before computing, distinguish field values from incidental mentions with a near
miss, and check saved results independently of the original parser. These are instructions,
not a new verification gate. `find` and `verify` remain available on demand.

The compact shell description for local and unattended runs tells the model to set
`check:true` for tests and exit nonzero on mismatch. This does not change which checks count.
Shell checks may print `head` or `tail` diagnostics in a failure branch that unconditionally
exits nonzero. A masked comparison followed by cleanup still earns no pass.

With verification and the small-case guard enabled, compact runs inspect a leading JSON
report (up to 64 KiB) from a successful foreground shell call. When a false aggregate
coincides with mixed boolean flags in a row, Dial reports the row number and flag counts.
It also counts totals matching plain column sums with the same field suffix. These are
observations, not proof of a missing term or a change to the check verdict.

In an unattended run, the first successful `bash`, `eval`, `edit` or `write` result after which
verification is owed carries a one-time `[Dial]` line saying that finishing is accepted only
after a check passes on the final state (a foreground `bash` check:true without an unchecked
pipe). The model can mark its own verification run as that check, instead of trying to finish,
being deferred, and spending a request on a separate check.
Only local models with adaptive artifact checks get a first-request plan for a named
data output. Hosted runs rely on the tool result and the completion review rather than
separate messages to plan verification or announce a pending or passing check.
When source records and a check are both missing, the corrective prompt asks for a comparison
with the saved result rather than just reading the input.
Advice never grants verification credit.
Unattended delivery rules live in the system context, not a repeated user message.
If the model only acknowledges the run after making changes, Dial asks once for the result or
a concrete blocker. If an earlier deferred answer was only a single-file receipt, Dial can
resubmit it through normal completion checks after a fresh passing shell check and a matching
file snapshot. It never replays a narrative or test count this way.
With the stricter completion gate off, Dial does not prompt for a check after a saved file or at
completion. A latest check that failed with no later pass still ends the turn `Incomplete`, as do
open work and failed required checks.

After a turn with effects, Dial checks up to 16 explicit `First line:`, `Last line:`,
`Header:`, `Footer:`, `Required line:` or `Exit:` constraints against small named workspace
text files (up to 64 KiB each). Use a single token or quoted text per alternative, separated
by ` or `. A mismatch prompts one review against the original request, even after passing
tests. Unattended runs also get that review for explicit requirements, constraints, success
criteria or acceptance criteria headings. This is advice, not a proof of coverage or a hard
gate: ambiguous file associations and free-form instructions still need independent checks.

With `verification.completion_evidence` on, in an unattended run with effects, when the request names an existing input (a directory or a
data file such as `.csv`, `.json`, `.log` or `.txt`) and no
passing `check:true` command on the delivered state mentions it, completion is deferred once: the
model is asked to open a few raw records, say which field or position carries each requested
value, recompute at least one delivered value from the input by reading only that field, and
compare it with the saved deliverable. A check that reads only the output shows its shape, not
that the input was read correctly. The match is lexical (the path's final component in the
command, or in a small workspace script the command names), so it cannot prove a read, and it is
skipped when a focused or configured check passed. Without a passing check, a direct file read
of the named input (or a file under it) also avoids the reminder. Effects alone don't trigger
this reminder. When possible it shows the layout of up to three lines from one workspace data
file, masking words and numbers. This preview is not verification evidence. It reads at most
4 KiB and looks at most 32 entries into a named directory, without descending into subdirectories.
New deliverables are not source inputs. A transformation can still refer to an existing input
in place; its replacement is not a sample of the original. The preview never reads outside the
workspace. For transformations the built-in guidance asks for field identification before
computation and an independent recomputation of a saved value, not just a format check.
Some zero exits are not counted as a passing check, and the result says why:

- a command that only displays or lists files (`cat`, `head`, `tail`, `ls`, `wc`, `echo` ...),
  which shows a deliverable exists but cannot fail when it is wrong;
- a command that ends with a display command after the checked work
  (`pytest > log 2>&1; echo exit=$?; tail log`), so its exit status is the display command's;
- a test run that excludes a test seen failing earlier in the turn (pytest `--deselect` or
  `-k "not NAME"`, libtest `--skip`), unless the request names that test.

Some check failures say nothing about this turn's code. They are disclosed with the accepted answer
("Accepted with disclosed gaps") and in `completion_evidence.disclosed_gaps` instead of ending the
turn `Incomplete`:

- an unavailable verification environment, a denied permission or a timeout, unless the same check
  passed before this instruction's first effect;
- an unchanged pre-existing code failure outside declared requirements (not on a debugging
  request, which is about such a failure);
- any check or requested run failure when the request asks why something fails without asking for
  a repair ("run X and tell me why it fails") and nothing was edited.

A failure introduced by this turn's edits still refuses completion. Later edits or shell/extension
effects defer a failed check only when `automatic_checks` is on, because the post-turn pass then
reruns it. With `automatic_checks` off (the default), nothing reruns it for the model, so the check
blocks completion until it is rerun and passes. A passing check registered under a different name,
including a weaker `verify` acceptance helper, does not discharge it; replacing an acceptance
helper under the same name does. When this blocker ends the turn `Incomplete` after the completion
nudge, the report keeps the nudge's observed check output. The first run of a check before
the instruction's first edit, shell effect or extension effect becomes that check's baseline, also
when `automatic_checks` is off.

On lean local routes, a fresh workspace work request with no observed tool attempt gets at most
one investigation reminder. The reminder is advisory: if the model repeats a tool-free answer,
Dial accepts it unless its closing line says work is unfinished.
Hosted and full-tier local routes skip this reminder. Peer and monitor callbacks carry an existing
task rather than creating a new obligation. Investigation, missing work and post-edit evidence share
one initial model reminder per instruction. The round reports binding gaps before any applicable advice;
known advisory gaps share that round rather than taking successive requests. A newly observed
quality gap can still earn its original bounded reminder. Spending the binding reminder on
unfinished work does not skip the final check:
after the task closes, Dial runs applicable checks that have never run and refreshes stale passes.
Finishing again does not automatically retry a failure or refusal. An observed attempt is not proof
that the resulting finding is correct.

#### Completion and loop gates

**Outcome** decides whether a plain answer or a `finish` candidate can be delivered. It uses
the active instruction, open obligations and current verification evidence. A binding gap can
trigger bounded recovery or an `Incomplete`/`Blocked` report; behavior scores do not decide that.

**Behavior** steers how the agent works. Session review uses saved session-wide observations
and recent triggers; tool-failure guidance stays with the result it explains, and research pacing
keeps its own observation window. The capability-search reminder also belongs here: it is only
offered for an otherwise deliverable plain draft on a lean route, when an eligible tool is not
already offered. Observation pacing is advisory-only: it never stops a turn or accepts a delivery
candidate. Neither system changes the rules for tool admission or approvals.

| Gate | Trigger | Extra model rounds | Routes |
|---|---|---|---|
| Completion nudge | Open deliverables, unverified edits, failed checks or other binding gaps | One initial reminder per instruction. Progress on work or checks can earn a second. Further reminders require fewer unblocked items and no increase in total outstanding work. A binding gap without another permitted round ends `Incomplete` or `Blocked`. | All |
| Unstarted named run | A success claim before any non-bookkeeping tool attempt, with a launch tool available and no higher-priority blocker | Shares the completion nudge; a second claim without the run ends `Incomplete` | All routes tracking requested targets |
| Hard completion blocker | A blocker with no open steps or deliverables to work on (for example a failure introduced this turn after the nudge) | 0, ends `Incomplete` | All |
| Disclosed gaps | Environment, permission, timeout, unchanged pre-existing or asked-to-diagnose failures | 0, accepted with a notice. Unavailable or denied checks are also reported in the final answer. | All |
| Open execution steps | `kind=step` todos open for the active instruction | Shares the completion nudge; accepted text never closes steps | All |
| Plain clarification | A genuine decision or information request for the user | No protocol retry; `finish` is optional | All |
| Investigation nudge | Fresh workspace work request with no observed tool attempt; questions about the assistant's own replies ("why did you say that") are exempt | Shares the completion nudge; advisory, so a repeated tool-free answer is accepted | Lean local only |
| Capability-search reminder | An otherwise deliverable plain answer denies a capability, with an eligible unoffered tool and no search since the budget was last reset | 1 per instruction or resumed round | Non-hermetic lean local and locally escalated routes, before a stop boundary |
| Unverified-edit check run | Current edits with no passing applicable check (`automatic_checks` off) | 0, the controller runs the checks itself | All |
| Missing validation runner | A directly invoked runner is observed missing, with no other binding completion blocker | Uses the existing completion nudge to try recovery. If still unavailable, accept the finished work and report that tests did not run; record no pass. | Routes with completion evidence enabled |
| Research cue | At least two observation rounds with 60 s of cumulative model-request time and no progress; otherwise 24 rounds on lean routes or 60 elsewhere | 0, one request-tail cue per observation window (advisory-only; never stops the turn) | All |
| Subagent step limit | A worker reaches its role's default or the task's `max_steps` | 1 reserved tool-free summary request | Workers |
| Coach review | Configured coach review and a change with uncheckpointed effects, `min_changed_files`, a sensitive path or uncovered declared requirements | Up to `verification.review.max_rounds` | Where a coach route is usable |

Planning distinguishes three records: user-required durable deliverables belong in the working
state (`todo` `state_*` ops); execution steps are `todo` items with `kind=step` (also the default for omitted
kinds and older snapshots); optional experiments and future checks use `kind=follow_up`.
Pending follow-ups are not automatically started, and blocked follow-ups do not gate completion.
Reports list all open tasks in plan order, including earlier steps and optional follow-ups.
Only execution steps tied to the active instruction count toward its next action and completion
gate. Resume restores these ties separately from the public task records; a replacement plan
does not inherit them by position. Required deliverables are assessed independently of step scope.
Required deliverables must not be relabeled as optional todos to bypass completion safeguards.

Full and compact prompts prioritize the active request, hard boundaries, investigation before
asking, coherent action, scoped checks and a short honest report. Optional experiments, broader checks and unapproved external or
live-service testing are not delivery prerequisites. Missing evidence and prerequisites must be
disclosed; configured/user gates, approval boundaries and durable obligations remain in force.
These semantics do not establish a live-model compliance or quality improvement.

Automatic focused-check repairs keep their existing turn-wide allowance (three by default), but
can stop earlier for no progress: after a repair, the same outstanding confirmed code-failure
diagnosis with unchanged complete declared check-input snapshots records `repair_no_progress`
and leaves the turn failed with its diagnostics, without rerunning an unchanged failure. A no-op or reverted edit cannot buy another
round merely by advancing a mutation counter. If a check lacks a complete input witness, the
fallback compares effect revisions; unknown dependencies are not certified unchanged. This is
an early-stop safeguard, not proof that a changed input is a useful repair. Infrastructure,
permission, cancellation, timeout and unverified problems never become automatic code repairs;
their existing failure obligations remain visible. No extra reviewer-model request is added.

The check ledger also records what happened after an observed code failure. An actual rerun
of the same command can link its verdict to the failed call and both effect revisions. A
pass without changes means the failure did not reproduce. A rerun after checkpointed edits
is distinct from one after only uncertain shell or extension effects. Neither identifies a
causal edit. Reused results and passing a different check do not supply this link or resolve
the original failure.

When `[verification].automatic_checks` is off and applicable checks are missing for current edits,
the completion gate runs them through the same approval and freshness owner as `verify`.
Implicit completion batches skip checks that already passed at the current revision after
refreshing declared inputs. Stale checks still run. Batches with pending background checks or
revision-changing helpers keep the full selection. Explicit requests are unchanged.
An unresolved check receives at most the shared
completion nudge, then remains incomplete with its diagnostic, unless its failure is a disclosed
gap (above). Read-only and already-verified
work has no default completion self-review. Configured independent coach/advisor review remains
available under its own explicit policy. A deadline or cost boundary prevents further recovery.
An interrupt during a tool round keeps finished parallel results and records
calls that never started as not run. A panicking read-only tool is a failure with no effects
(except `bash`, or a tool that committed before panicking). A timed-out or killed check counts as
failed; a cancelled one settles nothing. Calls repeating in an exact short cycle (period 2 or 3)
get an advisory note, as does one call that returns the same result at least 6 times within the
last 10 tool rounds among otherwise varied calls. Recurrence requires observed, non-null results:
missing results and synthetic duplicate/refusal answers do not count. A new non-transient user
request ends that window; transient harness notices do not. Full result values are compared,
so a rerun whose output changed is not counted toward the same recurrence.
A file changed by three committed edits (counted once per call) with no
passing check in between gets a checkpoint asking for a minimal known-answer or round-trip check
and the first divergent value. Further whole-file `write` calls supplying at least 4 KiB to that
path are withheld before mutation until a check passes. Focused edits, smaller writes and other
files remain available, so a failing implementation can still be repaired. A completed passing
foreground check, asserting eval cell or fresh passing `verify` run clears the counts; merely
loading a checker, a skipped check or a successful status observation does not. Custom shell
checks declare `check: true` and must preserve nonzero failure statuses.

With reliability enabled, opposite results on the same named assertion and saved bytes in adjacent Eval backends prompt a comparison of harnesses and runtime semantics, not a diagnosis. The notice neither blocks execution nor earns verification credit.

Three failed `edit` or `write` calls to one file that commit nothing also raise the rewrite-pressure signal for the experimental adaptive output-effort setting (`experimental.adaptive_output_effort`, Anthropic reasoning models only); they add no checkpoint and withhold no write.

A repeated routine nonzero `bash` exit (the process ran to completion, output is complete, no paths were committed) gets one compact recovery line with its streak count, not the full state block. Uncertain effects, committed work and partial capture keep the full report.
On repeated correctable failures, Dial asks the model to compare the diagnostics and, if the same problem remains unexplained, make an observation that distinguishes possible causes. The streak counts failures by tool and kind; it does not establish a common cause. The nudge changes neither retry admission nor permission boundaries.

Completion refusals for retained failed checks include a JSON `verify` call with the exact
check names (bounded by the tool's target limit). Repair the cause before rerunning it;
additional failures may remain. A differently named passing check does not discharge the
failure, and recovery guidance does not change approvals or weaken acceptance requirements.

The foreground turn and child workers run one loop, `agent/run/turn/step.rs`, which decides how
to recover from a reply. A reply cut off at the output limit with no text or tool call uses the
single per-turn reasoning-gate recovery (a second hit stops). Otherwise the limit is raised, the
partial answer is kept with a continuation request, or recovery stops as incomplete. A raised limit
doubles each time, up to the model's stated output maximum (operator profile, live metadata or
bundled catalog; 32,768 tokens when none is stated) and what the context window can spare. A tool
call that still does not fit is not run; the next request states the limit and whether the model
or the context window bounds it, without prescribing how to restructure the call. A dropped tool
call with invalid JSON, or a tool call written as plain text, is a form failure. It is never run,
and it gets one shared correction. Each role keeps its own UI, journaling and message placement.
Each request's tail is assembled once by `run::guidance::assemble`: advisory notes are curated to
one by priority, then plain harness notes merge into one message. Marked context stays separate.

Completion guidance honors a user's requested final-response format when work is complete and no
blocker, unverified check or safety-relevant gap requires disclosure. This is model guidance, not
an enforced output guarantee; completion gates and inference labels remain unchanged.

When a configured fallback is ready, failures it accepts (`retry.fallback_on`) get two attempts
and at most a 10 s wait on the primary before failing over. Immediate reasoning-parameter recovery,
OAuth refresh and credential/account rotation share that per-class attempt budget; rotation cannot
extend it to the larger `retry.max_attempts` limit. Without an applicable fallback, the ordinary
attempt budget remains in effect. A primary that cannot be rebuilt when the fallback's cooldown
ends keeps the fallback and is retried 5 minutes later. With `retry.fallback_revert = "never"` the
session does not return at cooldown end at all; see [model routing](model-routing.md).

After a run of successful observations without a novel committed change or accepted task
resolution, Dial asks once to produce and check the result, report an already checked result, or
seek only the specific missing evidence. The cue can arrive early after at least two observation
rounds with a minute of cumulative model-request time. Idle time and tool execution are not
charged to this timer. It is evaluated between rounds, never interrupts a request, and does not
change available tools or verification. The round-count fallback stays at 24 on lean local
foreground turns and mutating workers, and at 60 elsewhere. Only capped routes stop at 27 rounds;
a worker's reserved final summary still takes precedence over that stop.

Batches count as one round. Successful skill, memory recall, capability discovery and peer-list
lookups count too. No-op edits, todo polling, failures, automatic continuation and compaction do
not reset the window. Novel committed changes, accepted task resolution and new user steering or
worker coordination reset it.

Focused full and lean prompts also connect discovery to action: once a likely target is supported,
state the concrete defect or hypothesis and run the smallest check that distinguishes it before a
reversible implementation. Reopen discovery for contradictory evidence or a specific missing fact,
not simply to reconfirm the same target. A focused question is appropriate when ambiguity changes
scope or correctness; advisory questions still require an answer, not an edit.

Completed edit-preview rejections also consume bounded no-progress recovery, even with an unlimited
task budget. Exhaustion returns an incomplete result with the preview diagnosis and executes no
tools from the rejected generation. Request attempts remain visible in reports, while finite
continuation budgets use charged steps: refunded replies and controller-induced retries do not
consume the allowance reserved for verification repairs or stop-hook continuations.

Worker coordination is checked while waiting for provider capacity and again immediately before
dispatch. Messages arriving during generation cancel only that inference scope and are retained
in order for the replacement request. Superseded replies cannot dispatch tools; physical provider
usage remains accounted for, while the existing coordination retry allowance is preserved.

After successful worker inference, delivered request-only harness notes are retired even when
buried in history; failed requests retain them for retry. Operator instructions, coordination,
marked context/evidence and safety guidance remain. A worker's reserved final summary request
may retain tool schemas for provider-history compatibility, but cannot dispatch structured tool
calls, text-form calls or recoverable inline edits. Such attempts end incomplete with an explicit
unexecuted-call diagnostic and any available findings; they do not gain extra execution budget.

Background worker findings arrive once in the parent's next request with status, a bounded report and a reference to the complete artifact. Typed assignments, rule state and result data remain in the execution journal rather than being repeated in the model-facing summary. Use the delivered findings before repeating a worker's investigation. Todos are optional progress bookkeeping.

`done` needs no finding/evidence payload and does not run a verification round. Accepted completion reconciles pending progress; explicit blockers and running work remain completion prerequisites. Plain final replies and explicit `finish` share these prerequisites and the final configured verification/repair pipeline.

A failed check cannot become a completed turn, and unfinished replies share bounded reply recovery rather than a separate todo-reminder budget. Routine inspection does not force a separate todo-only request; the configured reasoning-recovery plan gate still applies when it is needed.

Worker waits for the shared workspace-operation lock observe cancellation before dispatch. A
batch launch reports individual persistence-lease failures without hiding workers already started.
Artifact-retention and transcript-finalization errors are explicitly labelled in the model-facing
summary, separately from the worker's candidate answer; a failed persistence operation is not
silently presented as successful work.

Workers publish their terminal runtime result before releasing their lease or exposing completion,
so status does not wait for the parent's event pump. An early acknowledgement suppresses later
redelivery of the same execution. A local worker cannot resume until its previous thread has been
joined; admission retains that thread's slot in the meantime. Batch admission scans persisted task
identities once and validates workspace/model compatibility before publishing runtime nodes.
Artifact or transcript publication failures mark the task failed rather than reporting a clean
success. Cancellation hooks run outside the active-tool mutex.

Experimental child context carry omits the assignment when its protected brief remains visible,
and omits current coordination already present verbatim in user history. History replacement still
carries missing instructions forward; rules, identity and safety framing remain. Worker
output-length recovery honors the same effective profile/inherited context cap as request sizing.

Turn efficiency reports count delivered worker results once per live execution, retain bounded
hashes of successful worker `read`/`grep`/`glob`/`find` calls, and count exact parent call overlap
after delivery. They retain at most 256 identities and explicitly flag truncated coverage.
Call arguments/source are not copied into the metrics. Different arguments/ranges are not matched;
changed source can make the same inspection necessary. Delivery and overlap do not establish
whether findings were understood, reused, or wasted, and never block legitimate verification.
Worker cost/token overhead remains in the usage ledger's worker and purpose views. First tool-result
and first known workspace-change-result latency are observations, not proof of a useful action;
tool-free turns leave these fields unknown. Semantic reranking has a bounded index-only response;
busy-input routing avoids inference when either concurrency limit leaves no worker slot.

Request telemetry counts controller phases (`requests_by_phase`), admitted requests before the
first observed workspace change, prefix invalidations, and stable/changed serialized message
bytes. These observations do not establish that a request was avoidable. Prefix identity is
provider-neutral after hooks; system and developer messages share an instruction identity.
Changed developer instructions now count as `system_changed` rather than `history_changed`, so
historical invalidation categories are not directly comparable. Schema-array bytes include JSON
separators. Stability is not a provider cache-hit claim.
Decoded reply text and serialized argument byte counters exclude hidden reasoning and failures
without a decoded reply. Recovery counters do not change recovery limits.

`projection_bytes.backend_operations` reports calls and inclusive elapsed microseconds for check
input capture, refresh/reuse, verification source hashing and native-edit preflight. `storage_io`
reports process-local write/sync counter deltas from inner-turn admission to efficiency-report
construction, excluding publication of the report itself and outer-turn cleanup. Nested costs
overlap and must not be added as a wall-time partition. Equal-state control publications flush pending runtime boundaries without appending a state record
or advancing memory authority; durable acknowledgements and input freshness remain intact.

Session history is append-only; tree navigation selects an abandoned branch without deleting it, and branch summaries are optional context for navigation.

With legacy `assistance.compact_tools=false`, task-tool routing is local and deterministic. Tools routed on one turn stay offered on later turns
(up to twelve, oldest dropped first; four in lean and minimal local profiles) so the system prompt and
tool array, and with them a provider's prompt cache, do not change back and forth between turns;
a tool that stops being an eligible candidate, or that is explicitly unloaded, is dropped. The first request selects native specialists by workflow intent and MCP tools by indexed capabilities/domain relevance. Unique tool-name capabilities can also match explicit inspection requests without a server name; ambiguous and generic matches remain conservative.

Complete single-target reads of `package.json`, `Cargo.toml` and `pyproject.toml` can add bounded dependency-domain signals; unsupported requirement forms are skipped. Successful MCP discovery can expose matching same-server consumers for the following model request, including one additional tool slot when the count budget is full. Both serial and parallel results feed the same observer.

Selection never executes tools or changes permissions; pinned harnesses, child allowlists and ordinary approval policy remain authoritative. Automatic additions are monotonic within the turn, capped at six tools and 24 KiB of schemas (seven tools after a successful discovery). Lean and minimal local profiles route MCP tools and the native web pair, capped at two tools and 8 KiB (three tools after discovery).

Clear web/research intent prioritizes eligible `web_search` and `web_fetch` ahead of incidental MCP matches; ordinary coding turns still omit them. The byte caps remain unchanged and overflow fallback disables automatic additions to preserve headroom. Explicit unloads suppress reactivation until the next external request. Selection introduces no extra inference or project reads.

Intent rules read request prose, not the names it mentions: code spans and identifier-like tokens (`$request_method`, `server.py`, `/usr/bin`) do not count, while a URL still signals URL intent.

Tool names that are ordinary words (`task`, `message`, `goal`, `monitor`, `data`, `verify`, `find`, `finish`, `memory`, ...) route only when marked as tool names, so "Your task is to" does not offer `task` and "verify the result" does not undo the print-run deferral of `verify`.

A web server, app or page to build is not web-search intent, a page needs a visual term (not just "verify") before `browser` is added, and asking to keep a service running is not runtime watching for `monitor`. In the Terminal-Bench task instructions this keeps the nginx setup task from adding seven specialist schemas (48.0 KB of schemas per request down to 24.9 KB in the offline real-registry offer).

Fewer billed tokens per live run are expected, not measured.

Source-format routing distinguishes input inspection from output creation: for example, analyzing
plain-text logs and writing `summary.csv` does not by itself select the CSV reader or evidence tools.
This also holds for comma-separated instructions such as `Analyze text logs, write summary.csv`;
commas within filenames remain part of the name rather than globally splitting the request.
Output target phrases after creation verbs (`write`, `export`, `save`, `create`, `generate`,
`produce`, `output`) do not supply input-format signals. Other words and genuine input clauses
remain available for source routing, including `Write a script to parse sales.csv and summarize it`.
Plain CSV/JSON transformations with a generated CSV/JSON target, such as `From orders.csv,
create paid-summary.json`, favor the existing computation workflow rather than automatically
adding `data`. This applies in interactive and print runs. Explicit inspection/analysis,
workbook inputs and stated large-data work retain the specialist; `Analyze sales.csv and write
summary.json` still selects it. Routing does not open files or infer their actual size. Explicit
tool requests, catalog discovery and retained selections remain available. The
`evidence` tool is routed only for citation intent (evidence, citations, quotes,
cited sources), no longer alongside every routed format tool.
This is conservative lexical routing, not natural-language understanding: explicitly named tools and
ordinary discovery remain available. Schemas, validation, permissions and routing budgets are unchanged.
Reduced schema bytes are an offline measurement, not evidence of fewer live requests or better answers.

Lean and one-call prompts list each native loadable tool on its own line with the first sentence of its description (at most 80 characters, about 1.2 KB in total), so a small model does not have to guess what a bare name does. Tools past that budget, placeholder families such as `dap_<adapter>` and every MCP tool stay on the `Names:` line, so each loadable name is still listed exactly.

Lean and one-call prompts also include a bounded set of short, untrusted MCP capability descriptions. Some descriptions can be omitted when the hint budget is full; `tool_search` can discover other eligible tools. A server being connected does not guarantee selection or permission to execute a tool.

In legacy automatic discovery, when an offered tool rejects a call because of an argument it does not declare, and exactly one to three unoffered eligible catalog tools declare every rejected key, those tools are loaded for the next request. The refusal names them (for example, an argument only `bg` accepts sent to another tool). The call is not executed or rewritten, and constrained repair is skipped for it.

Explicitly unloaded tools, `tool_search`/`tool_load` and ambiguous matches are never loaded this way. When `bg` is eligible but not offered and `tool_load` is, the `bash` description and the automatic-background notice say that `bg` is a Dial tool to load, not a shell command.

If a final answer says a capability is unavailable ("cannot", "not available", "unable to" in the same sentence as a tool, terminal, browser, network, display or similar), the instruction has not called `tool_search` or `tool_load`, and unoffered eligible tools exist, Dial sends the answer back once with a request to search the catalog. If the model then gives the same answer, it is accepted.

Code blocks are ignored, and hermetic runs, stop boundaries and new instructions reset or skip the reminder. This is a lexical heuristic for one extra request, not proof of a capability or a permission grant.

When tool discovery is available, model guidance prefers relevant eligible native or MCP specialists already offered over generic shell/web substitutes. If a needed capability is missing, it asks for task/domain discovery and use of the returned next-round schemas, not rediscovery of offered tools. This guidance is not gated on an MCP inventory, does not require calls for tool-free answers and grants no execution permission. It is prompt guidance, not evidence of increased live-model tool use; routing limits and approval policy are unchanged.
Discovery entries retain `enabled_next_round` and add `status` plus `next`. `tool_search` and
`tool_load` report `already_offered` for a tool that was in the offer before the call,
`loaded_next_request` for one the call activated, and `not_loaded` otherwise; read-only `*`
listings report `offered` or `not_loaded`, since they cannot tell an earlier load in the same
request from the current offer. An eligible result below the automatic activation cutoff explicitly
points to `tool_load`; an activated result points to its exact tool name on the next request,
never the current batch. Explicit loads survive compact/minimal offer budgets, subject to the
existing mode and allowlist restrictions. Tools outside the eligible catalog are not advertised.

Catalog and discovery entries also report advisory `readiness` and `operation_readiness` from
current configuration and owner-held metadata, without starting processes or probing services.
Automatic routing defers known missing-prerequisite or unsupported candidates and prefers ready
candidates when relevance is otherwise tied. Unknown readiness is not unavailability; eligible
tools remain explicitly discoverable/loadable. A ready tool still needs ordinary authorization,
and readiness neither proves service health nor guarantees a successful call.

An empty search keeps its original result and receives a controller note: no tool was loaded;
use an already offered tool or an exact loadable name if known, otherwise narrow the capability
query with new information or report the current configuration limit. It is not permission to
fall back to an unapproved shell command or invent research results.

If a simple Bash command invokes a registered Dial tool name and a completed process returns
exit 127 with a matching `command not found` diagnostic, the result explains that the name is
a tool rather than an executable. The same applies to `bg`, which Bash runs as its job-control
builtin, when it exits non-zero with `bg: no job control`. The guidance points to the offered schema or an exact `tool_load` call
for the next request. Dial does not reinterpret or execute the shell arguments as a tool call,
install a similarly named program, or release the unchanged-call retry barrier. Missing programs
not in Dial's catalog, incomplete processes, compound commands, and policy denials retain their
ordinary diagnostics; this coaching never grants filesystem, network or execution permission.

For repeated grep calls, Dial can replace identical rows at matching positions with a count and
a pointer to the full result. Large additions do not cancel a delta that already saves 512 bytes.
Successive deltas reference a full result, never another delta. Changed file tags keep their fresh
rows, and losing the original result restores the full page.

Duplicate recovery withholds only the exact repeated call, including reads. Different ranges and files remain available, changed source identities clear the affected restriction, and new user steering resets the turn's recovery state. A withheld call is reported explicitly as unexecuted; its cached observation still contributes to the shared repetition bound rather than being misclassified as a new execution failure.

Failed-operation retry summaries quote up to 600 characters of the original multiline diagnostic
(lines kept; the full text stays in the earlier result), before recovery notices are appended; a
refusal does not replace it with another refusal. For shell
checks declaring `check_paths`, those workspace-relative files take precedence over the whole-Git-tree
fallback: unrelated edits do not release the retry barrier, but a change to a declared input does,
including an external repair outside Git. Checks without declared inputs retain the existing
whole-tree/unknown-dependency recovery rules. Source changes make a retry eligible, not verified.

Native syntax diagnostics also catch literal newlines in short Python strings, which the linked
tree-sitter grammar otherwise accepts. Triple-quoted strings, escaped line continuations and
multiline f-string expressions remain supported. This uses the existing syntax advisory/refusal
policy, including explicit disable and dialect escape hatches; it does not silently rewrite source
or replace Python's own syntax checks and focused behavioral tests.

Read restrictions track every target in `read.paths`, not just `read.path`; a changed or removed
target releases that batch's restriction without releasing unrelated calls. Unchanged reads use
short pointers when their earlier full results remain visible, including adjacent or overlapping
ranges jointly covered by several reads, successful native edits, or `glob`/`find` source previews.
Only complete numbered rows count; missing lines, changed snapshots and pruned results still return
full content. Identical-read and covered-range pointers share one compact format and are used only
when shorter than the model-visible source after file-handle projection. Pointers do not repeat file
labels. Tiny successful reads retain their source text rather than longer duplicate coaching;
duplicate accounting and retry barriers still apply.
After a successful fresh reread, the pointer identifies unchanged source rather than a failed read
or stale snapshot. It directs the model to reuse visible text without shell/artifact rereads, and
to finish only when acceptance is verified and no blockers remain. This does not release retry
barriers or prevent a legitimate read after a source change or loss of the earlier full result.

For explicit native text selections, parent and worker read dispatch can reuse complete rows
before invoking the native read renderer. Coverage is turn-local and requires a matching full
raw-file SHA-256 plus an original result still visible in full. Fully covered selections return
an evidence link; partial overlaps read only the missing ranges. The structured `read_reuse`
receipt identifies the source hash, covered ranges and their original call IDs, executed ranges,
and whether the renderer was skipped entirely. Hash validation still reads the source; reuse is
not a fresh observation or passing verification check. If an external edit races a partial read,
Dial reads the original selection of the new version rather than combining versions.

This optimization does not infer containment between different searches or shell commands.
Raw/outline/document/notebook reads (including aliases), multi-path requests, implicit structural
summaries, unavailable identities, and calls with tool hooks keep ordinary execution. Missing or
clipped rows, presentation-reduced results and pruned evidence never establish coverage. Lost
edit witnesses also force a real read, so reuse cannot obstruct edit recovery. Exact read-only
batch deduplication and input-validated check reuse retain their existing owners and authorization rules; no discovery
quota or limit on legitimate verification is introduced.

Busy input defaults to **Let Dial decide**: at the next safe request boundary, a bounded auxiliary model request classifies the exact user message as steering or independent work. Changes of approach, corrections, dependent or overlapping work, and ambiguity steer the current task through its existing steering journal.

Clearly independent requests start a background worker in an isolated project copy using the existing task authorization, spawn hooks, concurrency limits and result delivery. Splitting leaves the parent's current instruction and completed inference intact. Worker findings are not new user instructions; any copy integration follows the existing worker workflow.

Routing failures, invalid decisions or failed admission visibly fall back to steering; cancellation restores unhandled input in order. When spawning is unavailable, steering is the only admissible route and no classifier request is made. Steering discards queued advice about the previous task's failures, repetition and completion, preserving protocol data, worker findings and safety boundaries.

**Queue for next turn** remains an explicit opt-out. Automatic input does not cancel in-flight inference or tools while awaiting a decision, so a long operation can delay routing. No classifier is run when there is no pending input.

**Send note now** (the default for Enter) and **Send to independent worker** are explicit routes.
Send note now bypasses classification and cancels stale inference through the existing steering path;
started edits and tools retain their effects and only interruptible waits are stopped. The composer
shows pending, received, then applied after the steering journal accepts the direction. If the turn
ends before application, the direction is preserved as follow-up input. Send to independent worker bypasses
classification and starts at once, during streaming or tool execution, without changing the foreground instruction; failed admission preserves the message
as follow-up input rather than silently steering the foreground task. These choices do not grant
worker permissions or bypass isolation, approval, or concurrency limits.

Any routable queued message (not only Send note now) also stops the current wait early: `agent.wait`,
`agent.question_wait`, `jobs.wait`, and a foreground `shell.run` command that has not yet moved to the
background. The awaited work keeps running and its result still arrives at a later request
boundary; the wait reports that it stopped for a new message, and the message is routed at the
next step boundary. Input deferred until after the turn does not stop waits.

### Event-driven continuation

When a live foreground agent yields without tool calls, or requests `plan.finish` with a completed status, Dial
suspends inference if session-owned completion-blocking work is still running. This includes
shell/eval work adopted by `jobs`, live workers and tool-free side questions. The next model
request waits for a terminal result or worker message, new routable user input, cancellation,
or a turn deadline/cost boundary. The final step-limit wrap-up request is never suspended.
Explicit blockers and requests for human input still end normally. Hermetic evaluation keeps
its existing step behavior.

The wait uses the existing platform wake channel. Background output/exit, worker control
events and side-question completion notify it; registration precedes state inspection to avoid
losing a completion between checking and sleeping. Spurious wakes and ordinary progress do not
trigger inference. A local check at most every 250 ms keeps legacy host input, UI heartbeats,
approvals and budget checks responsive; it does not send model polling requests. Explicit
`agent.wait` and `agent.question_wait` also use this wake channel and preserve their timeout
meanings. `jobs.wait` retains its existing event-driven exit/regex/readiness conditions.

Completion only resumes the existing turn: results keep their ordinary delivery and trust
framing, and must be incorporated before completion is accepted. Waiting is not verification
or proof that a child succeeded. New input is handled by ordinary step admission, not consumed
by the wait. Explicit `bg start` services do not block task completion. Waits are process-local,
do not grant permissions, and are not automatically replayed after session restart.
These runtime guarantees do not establish measured token or latency savings with live models.

Live-steering receipt settlement keeps its original acknowledgement deadlines but polls while
servicing heartbeats, workers, aborts and newer steering. Replanning journals the accepted prefix
and uncertain suffix once, in submission order, before later input. Cancellation is not rollback
and does not replay completed tools.

Explicit evaluation/learning runs capture the actual inference request and target. Normal coding launches disable trajectory and recovery-sample recording, learned candidates, automatic learned-skill capture, project-learning updates and startup evaluations without rewriting saved learning preferences.

When exporting a verified example to the training template, valid tool-result error flags are removed as execution metadata while the evidence text is preserved. Malformed flags and unknown fields remain rejectable. An HTTP 200 response to a WebSocket upgrade establishes SSE-only transport for that session, so an unsupported upgrade is not retried at every request.

Stop hooks can resume a completed candidate within their existing three-round bound. Every resumed candidate returns through focused verification before another stop-hook decision; hook resumptions do not reset the repair allowance or turn step budget. Persistent blocking ends with a blocked outcome, and a hook cannot restart a turn that needs user input, has failed, has unknown effects, or was interrupted.

Rejected completion reports keep the candidate work summary separately labelled beneath the final verification or hook diagnostic, so callers retain useful work details without mistaking them for accepted completion.

## Evidence-driven verification and escalation

Focused checks distinguish application failures from unavailable test infrastructure.
Recognized missing selected toolchains and offline Cargo dependency-cache failures are
environment-unavailable, never passing checks; compiler errors, assertions and missing
application imports remain code failures. A command that executes zero tests supplies
no passing behavioral evidence, including in the persisted behavior-check cache.
If Cargo cannot compile the tests, recovery guidance recommends checking the affected package's test targets with the same features and target, then rerunning the original check. A successful compile is not a passing test. For rejected edits, the agent is guided to reuse the diagnostic's current header and numbered lines rather than reread them.
Round settlement retains verification statuses and bounded receipt history.
New-turn admission clears checkpoint association and current checks before validation or prompt
hooks can fail. A rejected prompt therefore cannot inherit the preceding turn's changes, checks or
code-history label. Opt-in historical verification receipts remain separate and still require
freshness validation before reuse.

Optional [requirement evidence contracts](requirement-verification.md) map operator-declared
requirements to configured checks and current rendered pixels. Their coverage is separate from
the execution outcome and never implies undeclared behaviors are covered. Parent and worker
settlement provide cause-specific safe next actions without automatic installation, permission
bypasses or replay of uncertain effects.

Tool failures carry a single recovery-state summary from shared parent/worker settlement:
the observed tool status, effect certainty, count of recorded committed paths, retained output
coverage, and the cause-specific next action. A typed recovery value is derived from execution
facts; the same decision is rendered in model-visible text because provider adapters can omit
internal annotations. It distinguishes correction before retry, inspection before retry, waiting
for user direction after interruption, and respecting a withheld permission/policy boundary.
Zero recorded paths does not assert that nothing changed; interrupted output remains partial
evidence. The original diagnostic stays intact. These summaries neither replay operations nor
grant permission. Unknown effects still stop automatic continuation, and earlier completed work
is not rolled back by a later failure.

An executed failed tool result immediately arms an execution-side **failed-operation retry barrier** in
the shared parent/worker engine. The same tool with the same normalized arguments is refused
before execution; changing a call ID, intent annotation or bash timeout does not evade it.
For a completed nonzero shell exit, changing output focus or re-quoting literal arguments
in a simple `&&` chain does not change the failed operation. This comparison does not
grant approval or check credit. Similar missing-program or scratch diagnostics on different
commands guide recovery without blocking those commands. SQLite reads track sidecars;
a WAL preflight refusal tracks the log itself. A refusal is not another failed execution.
Corrected arguments and different diagnostic calls remain available. Todo updates, compaction
and automatic/directed continuation do not release this barrier, and neither do successful reads,
with one exception: a successful `read` of a file that a failed `edit` or `write` targeted
releases that call, because the read supplies the line witnesses the call lacked (for example a
tag from an earlier session). When directory access is approved, a `read` that failed at the
workspace access boundary may be retried if the workspace now resolves its target. This does not
release unrelated failures or bypass tool approvals and protected-storage restrictions. A retry
that fails again re-arms the barrier. A successful novel committed source mutation releases only
failed file operations that depend on a changed path; unrelated file failures and access barriers
stay withheld. Operations without known file inputs (including arbitrary shell commands) retain
the whole-workspace mutation/tree-change fallback, not guessed command dependencies. New steering
or coordination starts a new recovery context. Failed post-commit operations retain their effects
but do not release the barrier. A failed `bg` call that named a job is released when that job's
lifecycle actually changes: a successful `start` or `kill` of the same name, or `kill` with
`all`. Observations and failed starts do not release it, and failures naming other jobs stay
withheld. A successful `bg` `start` also releases failures with no known file, access or job
dependency (for example a browse or `curl` refused before a server listened); file-, access- and
other-job failures stay withheld. This is normalized-call guarding, not semantic equivalence checking:
changed scripts can still repeat the same underlying mistake.
Already-started parallel operations keep their real results; the guard does not retroactively
claim they were unexecuted. Successful results containing background warnings (for example,
Vue Router missing-route warnings) do not become failed executions by text matching.
Typed preflight, schema and permission refusals do not arm it: they were not executed, and
their existing admission requirements still govern the next call.
When a refused retry's shell error points at the command line itself (for example `No module
named …` or `command not found`), the refusal also names the rejected command and asks for its
program, module and path names and argument spacing to be corrected.
A retry-barrier refusal is reported with the `retry_barrier` recovery kind in parent and worker
sessions alike: it is a correctable repeat, not a permission boundary, so its guidance asks for
changed arguments or a changed dependency rather than reporting a missing permission.

Shell, browser and `eval` results carry a short advisory notice for command shapes models misread:
`filter_exit` when exit status 1 came from a final `grep`/`rg` filter that matched nothing (the
earlier stages' statuses are hidden without `pipefail`), `async_job` when a `bash` command starts a
bare `&` job (the call's process group is stopped when it returns; use `bg` for servers),
`nothing_listening` when a browser request found no listener, and `eval_no_subprocess` when an
`eval` cell failed trying to start a program (kernels block process creation by design; run the
command with `bash`). Statuses, barriers and effects are unchanged.

An identical call set repeated across consecutive replies is a separate, history-derived guard.
At five repeats the model receives a redirect and at six a stronger notice; the next identical
reply is answered with references to the earlier results instead of running. Each reference quotes
the newest result in the streak that came from actually running the call, never a retry-barrier
refusal or an earlier reference, so the original diagnostic stays visible. Repeating the same call
set once more after a reference ends the turn as **blocked**, naming the call, its arguments and
its last executed result. A different call at any point runs normally. Calls refused by the
controller (retry barrier, contract or preflight) are not counted as shell or extension effects
in the turn report's "Outside /undo" line.

Two advisory guards look at recent tool rounds of a request and refuse nothing. One reports a short
cycle of identical call sets. The other reports a call that returned the same result in six of the
last ten rounds, ignoring the elapsed time Dial appends. For lookups (`read`, `grep`, `glob`,
read-only shell commands and similar) the arguments may differ, so six reworded searches that all
find nothing are reported too. Edits, builds and failed calls count only when they are identical.

Provider-generation failures separately explain that no tools were dispatched from that failed
response, while earlier operations in the turn remain retained. The original error chain and
provider retry classification are preserved; recovery guidance does not automatically replay tools.

Automatic coach consultations retain their failure streak, evidence and attempt cap
through final-verification repair reentries in the same user turn. A new user turn
resets that allowance. Attempts count before authorization/routing, so denied or failed
consultations cannot repeatedly bypass the cap. Existing approval policy still applies.

Semantic evidence retrieval limits contributions from any single file before global
candidate truncation. This keeps smaller candidate files eligible for semantic ranking;
it remains bounded retrieval, not an exhaustive or resolved call-graph guarantee.

Four verification aids are always on (not experimental):

- **Caller obligations.** When a turn changes the header of a named declaration (function,
  method, type), up to 20 files that mention that name as a whole word and were neither read nor
  edited this turn are listed under `caller_obligations` in completion evidence. Mentions are
  lexical, not resolved symbols, so the list is a review prompt, not proof that a caller is broken.
  Short or very common names are skipped. Under `verification.strict_requirements`, open
  obligations block completion; hermetic runs skip the scan.
- **Requested run targets.** A request that starts with a run verb and names an existing
  workspace path is not completed until a run naming that path was observed to stay up or exit
  zero with no later effect after its launch; see
  [requirement-verification.md](requirement-verification.md#requested-run-targets).
- **Empty-search memory and declaration recovery.** A local `grep`, `glob`, or complete lexical
  `find` with no matches names up to three earlier empty searches in an overlapping scope. Two distinct empty patterns
  against the same explicit file queue one advisory declaration-read correction, rather than
  encouraging another representation guess. Intentional absence checks remain valid and are
  never refused. The correction uses the next request's actual call policy: only batch-permitted
  requests suggest gathering independent evidence together. It reuses ordinary advisory priority,
  delivery/retry tracking and repeat suppression; safety and failure guidance take precedence.
  Reading the targeted file retires its earlier probes. Workspace changes clear the memory.
  Paged, remote, incomplete and failed native searches do not count. A literal single-file
  `grep -c` with an attributable zero count and exit 1 also counts; ambiguous compound shell
  scripts and pipelines are deliberately not classified as empty searches.
  For lexical `find`, progress follows returned source spans, their revisions, and newly completed
  scopes, not changes to the query wording. A partial scan returning no rows is not evidence of
  absence. This affects progress accounting, not whether a check passed.
- **Request call policy.** Each foreground request records `tool_call_policy` in the existing
  workflow event stream and saves `reliability.call_policy` in session control and the existing
  request-policy history. `/reliability` shows `batch` or `one_call` and its causes: declared model
  capability, saved reliability evidence, contract-failure recovery, or a small local tier without
  passing batch evidence. No one-call constraint is not a promise that arbitrary shell commands
  execute concurrently. The shell output-trimming hint no longer gives policy-blind batching
  advice. These are diagnostics and advisory recovery, not changes to approvals or scheduling.
  The regression suite is `examples/benchmarks/registry-discovery.toml`, run through the existing
  cross-agent runner for joint answer and ordered-trace grading. See
  [`registry-discovery.md`](../examples/benchmarks/registry-discovery.md) for offline commands and
  the optional live-model tier; offline passes do not establish model-quality improvements.
- **Worker evidence audit.** A delegated job's handoff envelope gains `evidence_audit`: each cited
  `path[:line[-end]]` reference is checked in the parent workspace as `valid`, `stale` (the file
  exists but the lines do not), `invalid` or `unparsed`. An acceptance item reported `met` whose
  every cited reference is invalid is downgraded to `not_verified` (`cited_evidence_invalid`).
  This checks existence only, not content.

## Shared execution ownership

`agent/engine.rs` owns the lifecycle driver used by parent and worker adapters, result settlement, output-length recovery, repetition checkpoints, unchanged-read reuse, reply recovery, committed-content edit-loop steering, and the uncertain-effect stop boundary. `tools/execution.rs` owns native dispatch, pre-start cancellation, panic containment, and callback effect propagation. A callback tool cannot hide an uncertain nested result by catching its error or returning success; subsequent callbacks are refused.

Mutation settlement consumes controller-native invocation receipts, not provider call IDs or
attached verification JSON. Receipt deduplication lasts for the assistant batch; a returned
receipt also preserves settlement across ordinary result copies. Each callback settles its
committed paths before a subsequent check, including when a containing cell later fails.
Compound batch/cell results retain those paths and receipts without counting the same effects
again. Mutation and verification outcomes remain separate. Process-local receipts are skipped
on serialization; durable runtime nodes continue to own restart recovery and never replay an
unfinished invocation automatically. A native eval reset repairs matching namespace retry
dependencies without clearing the uncertain-effect stop.

`agent/turn.rs` is the parent adapter for durable session state, live steering and learning policy. `agent/child.rs` is the worker adapter for private history, assignment permissions and worker request budgets. Both adapters advance the same lifecycle driver and share inference transport, authorization helpers and the parallel scheduler.

Their preparation and persistence callbacks retain explicit role responsibilities. New common execution policy belongs in the shared engine, not copied into both adapters. `agent/tool_runner.rs` handles foreground UI events and routes callbacks back to their owner.

Read-batch admission applies recovery restrictions to every candidate, not just the first call.
The presence of pre-tool hooks conservatively routes calls through serial admission so rewritten
arguments can be validated and authorized before execution; hook-free reads remain parallel, and post-tool-only
hooks do not disable concurrency. Parent and worker hook rewrites both recheck their executable
schema and path authority. Mutable authorization and recovery decisions are never cached for
an entire turn.

Parallel dispatch publishes each completed call and its timing immediately, correlated by call ID
even when several calls use the same tool name. The return vector and persisted provider-facing
settlement retain original call order. Presentation does not change schema/approval admission,
hook authorization, effect accounting or journal-before-publication requirements.

Unknown effects end the current turn as incomplete after saving results and skipping unstarted actions. They bypass automatic stall recovery, context transitions and memory maintenance. A refusal before execution records no effects. A timeout or interruption after execution starts does not imply rollback. Recovery from a missing durable tool result records an explicit unknown effect and never replays the call. Productive `max_steps = 0` remains unlimited.

Successful edits can also loop: a model may keep inserting and removing the same lines, and each success used to clear repetition checkpoints. `agent/mutation_cycles.rs` hashes the actual committed content of each path the transaction owner reports in `Execution::changed_paths`, resolved and canonicalized through the workspace (including added roots). It never parses tool text or diffs.

**Edit-churn guard (opt-in).** With `reliability.edit_churn_guard = true` (default `false`), every third committed edit or failed attempt on one file without a passing check adds an advisory note to the tool result and a Recovery event, and a large (4 KiB or more) whole-file `write` to that file is withheld until a passing check names it. With the default, nothing is counted, so neither the note nor the withheld write occurs.

One return to an earlier version is an allowed revert. A version committed for the third time, with other versions in between, is an edit loop. An edit loop never ends the turn. The edit's result tells the model that its edits are undoing each other. The exact calls (normalized arguments) that produced the alternating versions are refused for the rest of the turn.

Different edits, the same file through other arguments, other files and every other tool remain available, and the turn continues to completion. A mutation that only returns a file to content it already had is not progress, so it cannot clear other recovery restrictions. Consecutive identical versions count as one visit. Reads, todos and other files do not clear this history; only new steering resets it.

History is bounded to 64 files, 16 recent versions per file and 64 refused calls, so novel edits remain unlimited. Uncertain effects keep their stop. Deleted, unreadable or files over 16 MiB are not tracked.

## Reviewed gaps

The gaps reviewed for this work and their implementation owners are:

| Area | Dial owner and boundary |
| --- | --- |
| Historical image lifetime | `storage/media.rs` retains verified bytes; `llm/images.rs` verifies and projects them. |
| Parent/worker consistency | Shared `agent/engine.rs`, `tools/execution.rs`, authorization, scheduler and inference transport; explicit role adapters. |
| Uncertain effects | `runtime/execution.rs` owns typed facts; tools, session repair and worker resume apply them. |
| Concurrent edits | `tools/document_transaction.rs` coordinates cooperating writers and rebases disjoint ordinary text proposals. |
| Prompt stability | `llm/prompt.rs` bands and `llm/wire.rs` final outbound payload fingerprints. |
| Historical tool contracts | `tools/contracts.rs` persists schema identity and tool revisions and requires explicit compatibility. |
| Terminal backpressure | `dial-ui` input/output pumps and frame pacing own bounded transport, paint admission and scrollback work; refused frames remain pending. |
| Streaming presentation | Transcript reveal and call-ID argument previews are observational; incomplete arguments never enter tool execution. |
| Side conversations | App side controller owns independent requests; storage owns checkpoints and session-bound sidecar lifecycle. |
| Worker controls | Live runtime incarnation, retained worker editors and per-request settings revisions; pools retain only compatible logical backend/history state. |
| Extension forms | SDK bounded declarative panels and app native dialogs, with typed outcomes and fail-closed generation handling. |
| Identity matching | `llm/identity.rs` shares declarative scoped axes without widening unrelated detector/provider match sets. |
| Lifecycle regression gate | CI runs all four real-terminal probes in `examples/benchmarks/` against the built binary and local scripted providers. |

The terminal gates exercise resize, cancellation, busy-turn commands, file review, retained image
pixels after deletion, SIGKILL/reopen without replaying a completed write, worker restoration and
focused controls, pool conversation reuse, draft-safe questions, side-stream recovery and lifecycle,
concurrent-writer forks, native tree previews, extension panel submission/cancellation, quiet-stream
reveal and incomplete write previews. Captures are terminal text, not pixel screenshots. These
fixtures establish behavior, not real-model quality, cache savings or relative harness performance.
Provider-backed performance measurements belong in the efficiency benchmark described in
[benchmarks.md](benchmarks.md#measuring-efficiency).

Execution metadata stays separate from tool payload and display text. Document transactions report actual committed paths; progress guards never parse diff prose. Presentation hooks cannot clear execution failures or effect uncertainty. Configured subprocess tools share cancellation and started-process uncertainty handling.

## Coding workflow

The [prompt and core-behavior index](../crates/dial-agent/src/agent/prompts/README.md)
is the navigation entry point for instruction changes. Shared built-in wording lives in
`agent/prompts/{system,compaction,recovery,modes}`; runtime owners still select and assemble
it and enforce permissions, budgets and completion. Existing operator overrides and public
instruction paths are preserved. Tool-specific contracts and domain prompt renderers stay
with their owners and are linked from that index.

Dial's default system guidance is Dial's own design: engineering principles, tool policy, scope/research/implementation/verification, and delivery.
It reuses current evidence, groups coherent edits, discourages repeated baseline checks and
routine narration, and verifies after the change rather than after each micro-edit. Dial retains
its own approvals and untrusted-context boundaries.
Custom operator guidance, fixed-prompt overrides and appended prompts remain supported.
Dial favors clear names over comments that repeat the code. Document public contracts and
explain non-obvious decisions where they matter. For example, “Read-only classification
preserves evidence; it never grants approval” explains a boundary that a future edit could
break. Keep comments current as code changes, preserving attribution, licenses and compatibility
notes. Reviews flag comment issues only when they pose a concrete risk, not as style preferences.

When shell Python is missing, recovery guidance
encourages reuse of existing Python Eval state for equivalent checks, not a substitute for a
required shell command.

Reading source records after writing an output does not verify that output. The completion
record distinguishes inspection from a passing check. After a reminder, a claim to have
recounted from unread inputs does not repair an unsupported shell check. After tool use,
an unrelated acknowledgment of unattended mode gets one retry; repeating it stops the turn
as incomplete.

Efficiency diagnostics include visible tool-result bytes on the first 64 prepared requests
that receive results within the detail window. Inference latency separately retains the first
64 finished requests in completion order (wait, generation and total microseconds, plus failure
status). Totals include later requests. Prepared and finished requests are different populations;
do not assume matching indexes when requests are retried or interrupted.

The built-in policy is shared across models, with no model-family prompt forks. Identical
write, reporting and role-boundary rules are compile-time fragments in `prompts/system.rs`;
engineering, trust and focused execution also have single shared sources. Existing lean,
one-call, worked-example, concise-reporting, capability-scoping and delegation-preference
adjustments are indexed with their selection and assembly owners in the prompt README.
The shared-fragment and explicit workflow-composition refactors preserve prompt bytes. Separate
wording changes make the active request contract override batching and todo pairing (including
reliability recovery on full-tier routes), and make verification follow the selected delegation
preference and existing check ownership rather than mere availability of delegation. Tool gating,
context-overflow fallback, escalation and request enforcement are unchanged. New model-specific
wording requires measured outcome differences, not a family-name assumption.

Custom templates deduplicate complete normalized lines/blocks, including note bullets, rather
than embedded substrings. Admitted notes are filtered individually, including when only some
notes are rendered. Transformed or inline-wrapped values may be repeated conservatively; operator
templates, replacement prompts and appended guidance remain supported. These selection and wording
changes have assembly coverage, not measured model-quality or performance gains. Escalation decay
or success-driven step-down remains deferred pending an explicit policy and outcome evidence.
Prompt assembly tests and scripted harness checks do not establish reduced looping in a model;
use the [efficiency benchmark](benchmarks.md#measuring-efficiency) for live-model comparisons. Rebuild/restart
Dial to use source changes; existing custom/admitted operator guidance is not overwritten.

The prompt/orchestration audit added regression coverage for independent browser/server tool
offers across full, lean, concise and one-call profiles; delivered-note retirement across requests;
reserved-summary zero dispatch; three-window summary folding; and failed/denied file-operation
provenance. These establish request assembly and runtime admission behavior, not model reasoning
quality. For model comparisons, hold model, tool permissions, fixtures and budgets constant and
repeat the existing `efficiency.toml` and `tool-effectiveness.toml` suites. Gate on independent
task outcomes and preserved constraints before comparing latency, tokens, failures or redundant
calls. Do not optimize call counts at the expense of correctness or infer a quality improvement
from prompt length alone.

The centralized-policy review keeps guidance proportional to the task: one-call mode
limits tool use rather than requiring it, and recovery can end in a direct answer or a
concrete blocker without manufacturing work. Repeated-call detection establishes call
identity, not equal results or unchanged external state. Its notices identify quoted data
as untrusted and render it with native Rust formatting, so placeholder-looking content
in a tool name, argument, call ID or result is not recursively substituted. Reused results
are explicitly not fresh observations. These wording changes do not relax duplicate-call
admission, approvals, retry caps or verification requirements.

Optional planning/goal prompts should reuse current evidence, scale plans to actual
deliverables, permit legitimate regression-test changes without weakening acceptance,
and stop honestly for missing permission or prerequisites. Summary prompts preserve
failures, uncertainty, unresolved requests and approval restrictions while discarding
obsolete detail; a summary or worker claim is not promoted into verified evidence.
There is no extra prompt framework or model call in this path. Behavioral tests cover
assembly and literal evidence preservation; real-model outcome/cost improvements still
require the controlled comparisons above.

## Evolving intent and goal progress

For foreground turns, only admitted user turns and steering update the current instruction.
Goal continuation, budget, peer and monitor messages do not become user requests. Session control
records original user text (including pre-draft text), its journal entry ID and whether it
arrived as a turn or steering. Slash-goal commands submit the unescaped objective/idea (or the
resume/budget command); rendered goal and interview guidance attaches as ambient context, never
as the original user text. The latest original is exact; earlier context retains at most eight
user messages within 16 KiB and explicitly counts omitted messages. Session history remains
the recovery source, not an inferred or model-rewritten task contract. Saved legacy effective
instructions have unknown provenance (they may be coordination text) and stay separate from
admitted user messages. Oversized legacy context is explicitly omitted with its journal reference.

Goal continuations reuse unchanged provenance already visible beside the stored objective.
After compaction or resume, Dial skips the duplicate trail only when the exact carry's visible
content matches its structured record and the complete request still matches session control.
A changed earlier constraint, new steering entry or missing carry restores the trail if it isn't
already visible in a continuation. Guidance distinguishes
refinements from replacements, cancellations and separate tasks; compatible constraints remain,
but a historical objective cannot override an explicit newer request. Material ambiguity calls
for focused clarification, not an interview for every ordinary request. No semantic classifier
or additional model call decides what the user meant. Critical compaction and notes-backed
context rollover carry the same runtime-owned provenance separately from model working state;
the existing critical-carry size gate still fails closed. Identical latest original/effective text
is stored once with a lossless in-contract JSON pointer; distinct drafts and originals stay separate.
Fresh worker handoffs carry a bounded snapshot with explicit overflow and a request to recover
omitted context from the parent.

For substantial work, optional working-state `deliverables` (`todo` `state_update`/`state_patch`)
record concrete outcomes, status and evidence references. Notes-only `state_update` preserves these
obligations; `state_patch` preserves every
omitted field. Declaring an obligation records the current runtime user-message provenance without
claiming that the model captured the whole request. Removing, cancelling or redefining one requires
an explicit human scope confirmation through the existing question surface. Refusal, timeout or an
unattended surface leaves the whole update unchanged. Confirmed redefinitions reopen the obligation
and discard old evidence; legacy cancellations without a runtime receipt still block completion.
`/goal contract <task>` starts a turn that asks the model to record the task as a contract first:
`goal`, `constraints`, and one `open` deliverable per observable "done when" condition. It asks
about ambiguity before starting, and if blocked it stops, records what it tried and marks the
deliverable `blocked`. It adds no new gate: the existing deliverable and evidence rules below
decide completion.
Simple answers need no declaration. A `satisfied` record requires `evidence_refs`, but is still a
model claim. Explicit `check:<name>` references must resolve exactly one existing selected/configured
check with a current passing observation; missing, stale, failing, unavailable or unknown links block
completion. Resolution does not execute checks or grant permission. File/artifact refs do not certify
freshness, coverage or correctness. Completion evidence and the existing advisor review reconcile
each declared outcome with its claimed status, current linked-check results and unverified references;
undeclared requirements remain unassessed. Existing check and strict-requirement gates remain authoritative.

Goal-mode boundaries compare recorded deliverables, findings/blockers, open work, claims and
controller-observed check statuses, ignoring working-state revision churn. An unchanged boundary
adds advisory feedback to identify a concrete remaining gap. This is not an extra stop rule:
unrecorded observations and edits may still matter, changed bookkeeping is not proof of progress,
and the existing activity/stall, blocker and budget limits are unchanged. The recovery ladder's
successful-tool signal remains operational recovery telemetry, not goal satisfaction.

`goal.progress_file` (Settings → Advanced → Agent loop; empty by default) names a
workspace-relative file, for example `.dial/progress.md`, that Dial rewrites after each goal-mode
turn with the objective, status and budget, the todo list and the working state (goal,
deliverables with their evidence references, claims, open work, decisions, constraints). It makes
a long goal's progress readable outside the session and easy to commit. The file is a user-visible
deliverable, not Dial's private state: the path must be relative without `..`, it resolves through
the workspace's roots and symlink checks, writes into protected Dial storage or Git metadata are
refused (for example `.dial/` when the workspace is your home directory and `~/.dial` is Dial's own
directory), and the checkpoint observer records the previous content like any native edit. Naming
the path is the opt-in, so no per-write approval is asked; plan mode writes nothing, unchanged
content is not rewritten, and a failed write is reported as a diagnostic without failing the turn.
Its todos and working state are the agent's own records, not verification. Dial does not commit
the file.

These are provenance/completion correctness changes with deterministic harness coverage, not
a measured improvement in model reasoning, completion rate, token use or latency. Evaluate the
existing opt-in drafter before expanding or enabling it: compare matched model/thinking,
permissions, fixtures, state isolation and budgets, with repeated runs for both agents. Include
multi-turn cases that (1) refine one deliverable while retaining a denylist, (2) replace a request,
(3) cancel work mid-turn, (4) ask an unrelated question during a goal, (5) resume after compaction,
and (6) produce successful but irrelevant tool activity. Score full deliverable satisfaction,
constraint preservation, evidence freshness, premature completion and correct stopping before
comparing cost. Scripted doubles test runtime behavior, not these live-model outcomes.

## Focused verification, completion and tool output

After edits, dial derives focused Rust and Python syntax checks from checkpointed changed paths.
Rust source checks select the owning package manifest, including non-default workspace members;
manifest, lockfile and shared-root changes intentionally broaden to workspace compilation.
Python checks find the nearest owning Python metadata/environment boundary within the workspace,
including nested projects, and run source paths and related tests relative to that root.
`uv.lock` selects `uv run --offline --no-sync python`; an existing `.venv/bin/python` or Poetry
configuration selects that project's runner. Root uv workspace locks can supply a shared runner.
A file with no project runner falls back to `python3`; when that interpreter resolves neither as a
path nor on `PATH`, its AST check is not planned, so a leftover helper in an image without Python
is not reported as an unexplained failure. Project runners and `python_command` keep their checks.
An operator can explicitly override argv with `[verification].python_command`, for example
`python_command = ["/absolute/project/.venv/bin/python"]`; this is argv, not an interpolated shell
snippet. There is no interpreter fallback after a selected runner fails. Setup failures stay
unverified until the environment is corrected and checks pass; installs/network retain approval.
Control state exposes `verification_results` with per-check `passed`, `code_failed`,
`environment_unavailable`, `permission_denied`, `cancelled`, `timed_out`, or `unverified` status,
along with the exact command/runner. Cancelled or empty checks never count as passing checks.
`[verification].commands` can add operator-owned sandboxed commands (name, command, optional file
extensions and timeout). Only confirmed `code_failed` diagnostics enter automatic bounded repair;
environment, permission, cancellation, timeout and unverified failures remain visible without
asking the model to edit code to fix missing prerequisites. Mixed runs send only actionable code
diagnostics to repair. Initial work, verification repair and stop-hook continuations share one
finite `max_steps` budget; zero remains unlimited. The edited tree and final diagnostics remain
visible for `/undo` or manual repair. Behavioral credit and final verification use the same
observed-process verdict; printed success without complete process evidence earns no credit.
When a process exits zero but lacks the evidence required for a pass, `verify` reports the
observed exit separately from the unverified verdict and gives the reason credit was withheld.
Registered acceptance helpers report the same distinction; exit zero alone does not release
the existing completion gate.
Behavioral outcome credit uses the latest controller-observed result for each command at the final
effect revision (native edits, opaque shell attempts, and extension effects). A failing pre-edit
baseline is preserved separately and can become a passing repair; it does not permanently poison
credit. Conversely, a pass before a later effect is stale and cannot earn final-revision credit,
except where operator-declared dependency-aware reuse (below) proves the check's inputs unchanged.
Bounded exact diagnostic fingerprints distinguish an unchanged nonbehavioral baseline failure
from new diagnostics. Unchanged unrelated failures stay disclosed but do not request automatic
scope expansion; changed/absent/oversized fingerprints remain conservative. Declared behavioral
checks and registered reproductions remain actionable. Configured runner declarations and opt-in
strict outcome settlement/selective review are described in [requirement-verification.md](requirement-verification.md).
Recognized manually executed checks are bound after their own call settles. Cancelled, unavailable,
zero-test, or incomplete-process results never supply passing credit.
Semantic result classification uses complete presentation only when marked exhaustive; otherwise
it reads the complete retained artifact through the bounded byte API (at most 1 MiB). Missing,
partially retained, oversized or unavailable raw evidence stays unverified rather than earning test
credit from clipped/minimized text. Ordinary exit-code checks still need no positive test count.
Subset verification reconciles obligations by command: passing B cannot erase a retained failure
of A; only a current successful execution or valid declared-input reuse of A clears it.

**Dependency-aware verification reuse.** Reuse is enabled by default for the exact built-in
isolated Python AST check on recognized Unix CPython installations. Dial tracks the source,
environment and installed runtime identity; unsupported layouts and unknown dependencies fall
back to execution (see [configuration.md](configuration.md) for limits and host-runtime assumptions).
The runtime identity is observed afresh before and after each check run; one revalidation pass
observes it once for all of its checks. Its files are identified by metadata alone (no content is
read), so capturing a stdlib of about 8,500 entries costs tens of milliseconds.
Other built-in checks remain conservative. Operators can enable reuse for configured
`[[verification.commands]]` checks with `[verification.inputs."check-name"]` (`paths`, optional
`environment`). This explicitly asserts that the check is deterministic and side-effect free,
and that the listed paths are its complete workspace inputs. Directories are hashed recursively,
including ignored files; symlinks and special files are unsupported. A configured command without
a declaration is never reused. This does not cache arbitrary shell commands.

Reuse is turn-local and applies only to a prior passing, controller-run result of the same check with
the exact same command and configuration. Dial takes fresh bounded snapshots of the supported or
declared inputs before and after the earlier run and compares them with the
current state; reuse also requires that no shell or extension effect epoch changed since that
result. Reproductions (`verify` `repro`) are never reused. Any missing, unreadable, oversized or
changed input disables reuse for that check and the real check runs; a failed snapshot never
suppresses a check. A reused result names the check without echoing its command. The structured
receipt retains the command, `ran: false` and the original observation revision. During background
selection, identical declarations share one snapshot; post-run checks still capture fresh inputs.
A manual `verify` naming `targets` always executes; the default `verify` and the completion gate
may reuse. Toolchains and external resources
must be stable: do not declare checks that depend on network, time, randomness or other inputs you
cannot list. This covers verification only; other subsystems do not yet use it.

`verify` `repro` registers a model-written reproduction (name plus shell command, at most four per
turn, same name replaces and clears its history) and runs it at once. Once the turn has changes, a
registration without `targets` also runs the rest of the gate's selection in the same call, so one
call reports every applicable check; before any change, or with `targets`, only the named checks run.
It is selected by the completion gate like any focused check and is lost at turn end. Its command is untrusted model
text: it runs through the same approval path as a model `bash` call (Ask prompts, Write prompts for
destructive forms, Readonly and deny rules refuse, `pre_tool_use` hooks may block, never run with
hook-rewritten text) and with the bash default deadline. Each run is a disclosed opaque shell effect
and is kept out of the evidence revision, so rerunning a reproduction neither stales other evidence
nor stands in for a fix. A reproduction earns one behavioral credit only when a controller-run
`code_failed` result was observed at an earlier effect revision and it passes at the final one.
One that never failed (or failed only through a model `bash` call, an unavailable environment, or a
denial) is reported `not_shown_to_reproduce` and earns no behavioral credit, though its pass still
counts as an ordinary current passing check. A pass with no effect since the failure earns nothing.
A failing or stale reproduction withholds all behavioral credit, as a failing configured behavioral
check does. Completion evidence lists each reproduction's state under `checks.reproductions`.
A post-fix pass without a pre-fix failure also explains that repeated reads or unchanged reruns
cannot establish that missing history. The model must not undo the fix to manufacture credit;
it reports any required fail-then-pass evidence gap and still satisfies remaining acceptance checks.
Registration validates every requested check name before changing reproduction state. A rejected
selection preserves the previous reproduction, its observations and retained failure obligations.
An empty `targets` array without an explicit `repro` is rejected: it cannot establish a passing
result or prediction. Omit `targets` to select all applicable checks, or name a nonempty subset.
Do not combine `repro` with the `failed` target: registration must run the initial attempt, whereas
`failed` selects previously observed code failures. A registered reproduction whose last
verification run failed with a code error stays selected even if the same command later
passed in a shell. A shell pass does not settle the reproduction. Register first, then rerun with `targets`
(check names, test files or `file::test`, or `failed`). Unresolvable targets are errors even when
no focused checks currently apply.
Executable repair records use that same classified, typed execution evidence, not printed exit
markers. Unverified runs invalidate a matching failure baseline rather than pairing an old failure
with a later pass. Related-test planning reuses JS package/runner metadata and Go directory scans
only within one planning invocation; later invocations observe changed manifests and tests.
Behavioral provenance still hashes fresh bounded source state, but no longer loads dependency
outlines that its record does not use.

After a file edit, Dial compares the file's declarations with those before the edit and reports the
functions, types and constants that were removed, or whose signature or body changed, with the files
and enclosing functions that use them. Comment and layout changes report nothing. The comparison uses
the local symbol index, makes no model call and arrives with a later request. An edited file stays
recorded until its report is taken, so a busy worker or a second edit delays the report instead of
losing it. Edits made by shell commands are indexed but not reported.

Workers that share the project folder get the same reports about their own edits, and their searches
use the same index. A worker in an isolated copy gets neither, because the index describes the
project folder and not the copy.

Each report leaves an `edit_hint` record in the session, or in the worker's transcript, with its text
and an `outcome`: `delivered` when a request the model answered carried it, or `not_sent` when more
important advice took its place. The record sits before that answer, so later tool calls can be
compared with the files the report named. It is never sent to the model.

Automatic post-edit related-source hints are best effort, not part of edit settlement or verification.
Each cache owns at most one hint worker, using an independent read-only database connection;
busy admission skips optional work. Turns poll without waiting and cancel pending hints on effects,
new steering or turn exit. Ready hints are revision-bound advisory notes for a later request, not
edit witnesses. Automatic hints use source-validated lexical neighbors; explicit impact retrieval
retains the richer saved-architecture context. Mandatory pre-edit source checks are unchanged.
Approval-denied writes are not treated as successful verification. `todo` is optional progress bookkeeping for long multi-step work, not a verification checkpoint; the prompt and schema tell the model to skip it for short tasks and to send each update with a real tool call. `done` closes the current item and starts the next; findings and references are optional notes, including for legacy investigation entries.

No separate tool-activity, citation or text-delivery gate applies. Final prose never closes execution steps on any route; open steps refuse completion until `todo` closes or blocks them. Explicit blockers and running workers remain completion prerequisites. Failed checks remain failures independently of todo state.

For generated files, the built-in guidance favors one `eval` cell that reads the inputs, computes the result, writes it and checks the saved bytes. Use `shell` for external programs.

On multi-call routes, Dial can send several `eval` calls in one model response. Each has its own approval and result. Use foreground cells for ordered work in a shared language namespace; wait for a result before composing a cell whose source depends on it.

Plain final replies and `finish` use the shared state gate and final configured verification/repair
pipeline. A smaller set of outstanding checks or fewer required items can earn a second reminder.
After that, each reminder requires a strict decrease in open items not explicitly blocked, without
growing the overall queue. Marking a prerequisite blocked counts toward that decrease; waiting
dependants still count as outstanding but are not suggested as next steps.

When a blocked finish leaves ready work alongside a recorded blocker or multiple unblocked items,
Dial asks the model to record missing prerequisites and continue independent permitted work.
Empty/malformed replies and invalid todo
arguments keep their separate recovery limits. An inner-loop rebuild does not renew completion
recovery, and interruption and uncertain effects never grant extra continuation.
When continuing a reply cut short by the output limit, Dial resends one-shot notices with the
continuation request. Saving a fragment does not acknowledge the notices.

In interactive turns, a reply such as “I need permission to upload the report” can trigger one
reminder to request the specific permission instead of stopping. This applies to plain replies
and explicit blocked outcomes. The reminder grants no access. Normal tool and directory approvals
still apply; a chat answer cannot replace them. Unattended and read-only runs skip this reminder.

Final answers default to one or two sentences for simple edits and two to four for fixes.
These are writing guidelines, not output limits. Requested detail, risks, verification gaps and
next decisions take priority. Desktop keeps file and check receipts available separately, so
the answer need not repeat the activity log. This does not reduce execution or verification.

Default guidance starts with focused source inspection and moves to implementation once the path is known. It does not force a plan after an arbitrary number of reads. The optional reasoning-recovery plan gate still applies when explicitly enabled. Progress lists help substantial multi-step work; concise investigations and informational answers need no checklist.

Optional source notes survive resume, and ordinary coding does not automatically harvest them into project learning. Identical successful observations remain subject to the shared read/investigation guards; changed sources and new user steering permit fresh observations.

### Completion evidence is not execution status

Every settled turn publishes additive `completion_evidence` in session control, includes it in the
efficiency event, and exposes it as `evidence` in the completion event. `TurnReport` and its existing
execution outcomes remain compatible. The versioned evidence distinguishes execution outcome,
unassessed deliverable coverage versus explicitly open obligations, current/stale check results,
missing/observed/not-required pixels, and effects outside checkpoints. Baseline and latest check
observations remain separate. Passing checks establish what ran, not independent proof of all
requirements. A simple answer needs no todo list and is not forced into verification ceremony.

Write receipts identify the saved revision. For supported data files, `saved_structure` reports
`bytes_match` when read-back succeeds and `scope: structure_only`: `valid` requires both a matching
revision and a successful format check, not correct values. The completion ledger lists known
parse/compile-only passes in `checks.passing_syntax_only_checks`, a subset of `passing_checks`.
Other passes are not automatically behavioral. Check the actual result against the requirements,
independently derived expectations, and relevant boundaries or exclusions.

Accepted `completed` reports never close execution steps: open steps refuse completion on every route.
Optional follow-ups stay open and are disclosed in the report/evidence. Missing
visual evidence remains an honest limitation, not a fabricated screenshot or a bypass of browser
approval. Automatic behavioral learning credit additionally requires no outstanding obligations or
missing required pixels. Native, shell, and extension effect revisions invalidate old visual evidence.
Explicit requests for visual inspection or verification also mark visual evidence as required; a
capture counts only after its pixels are delivered to a subsequent model request. This records
observation, not proof that the surface is correct.

Recovery transitions have explicit lifetimes. Automatic and directed continuations reset transient
reply recovery but retain evidence restrictions and committed-content edit-cycle history;
they cannot retry an unchanged refused edit by resetting the engine. New steering or worker
coordination can release obsolete call restrictions, but no transition releases an uncertain-effect
barrier. Inspection and a fresh turn are required after uncertain execution; completed effects are
never replayed or assumed rolled back.

Mid-turn requests end with a never-stored reminder of the current todo step, next step and recent findings.
Because it sits after the newest tool result, every earlier byte stays identical between requests and a
prefix (KV) cache only needs to process the appended reminder. Tool results are clipped to the
context-dependent per-model budget (4–48 KiB); optional `efficiency.tool_preview_bytes` further
reduces successful retrievable inspections. Errors and mutation results retain their diagnostics.
Clipping keeps both ends plus error, panic, failed-test and traceback lines from the omitted middle;
full output stays in artifacts. `bash` also bounds the output it holds in memory.
Each successfully prepared main-agent request journals `request_prep.elapsed_ms`: wall time from
the request boundary through history projection, contract checks, hooks and prefix observation,
including synchronous maintenance or waits along that path. It excludes the ensuing primary model
inference; it is not a pure CPU-time measurement or a timing of child requests.

Command execution and output storage are reported separately. If artifact writing/finalization fails,
`bash` retains its inline diagnostics and actual exit status, reports a capture error, and never
advertises a failed artifact as complete. `bg` continues capturing bounded live output when artifact
storage fails instead of stopping an otherwise healthy process. Cleanup drains output for up to
300 ms; output whose EOF was not reached is explicitly labeled partial.

## Shared context economy (all providers)

Dial's shared agent loop applies these controls to cloud and local models without changing output
limits, reasoning budgets, approvals or verification requirements:

- Ordinary hosted and local routes default to a stable core, with separate serialized-schema
  budgets (31 KiB hosted, 12 KiB local). On compact local routes, Dial omits per-argument
  descriptions for `read`, `grep` and `glob` to make room for routine workspace search alongside
  the edit and shell tools. Argument names, types and validation are unchanged; full explanations
  remain available in argument-error feedback. Eligibility, the byte ceiling and
  `initial_tool_limit` can narrow the offer. Lean local routes retain their eight-tool count
  limit. `tool_search` loads eligible specialists on explicit request; listing alone does not
  load a schema. Explicit pins survive resume. If pre-dispatch context accounting leaves too
  little room, Dial can drop optional schemas rather than rebuilding the oversized prefix on
  the wire. Eligible explicit loads and active mode controls remain. If required tools still
  do not fit, dispatch is not guaranteed.
  The cached system band uses generic schema authority rather than enumerating offered or
  loadable tools. Built-in loading preserves that policy band; explicit MCP loads may add bounded
  server instructions. Mode changes,
  configured policy/profile changes and explicit loads can still change request bytes; provider
  cache hits must be measured. Set `assistance.compact_tools=false` to retain the older automatic
  discovery/routing behavior. Pinned harnesses and sealed evaluations keep their explicit offers;
  schema loading never widens allowlists, sandbox boundaries or approval authority.
- Local model profile (`[assistance.local]`) applies only to locally served main models (the same
  routes as `lean_local`). Hosted routes and hermetic runs are unchanged, and explicit pins win
  over every local-profile policy below. Its keys are `enabled` (default `true`), `small_window`
  (default 16384; 0 disables the small tier, otherwise 1024..=1048576), `edit_mode` (default `replace`),
  `sampling`, `escalate_after` (default 2), and the keys below.
  - After a recognized check reports a classified code failure, the next local request can show
    one repair brief: the current goal, the checked and current revisions, whether a checkpointed
    edit followed the check, and a short quotation of the failure when available. Locations, inputs
    and assertion values come from the diagnostic, not a guessed cause. A superseding pass or denial
    for that check suppresses the brief; steering discards it. It starts no extra request or check,
    grants no retry or completion credit, and yields to safety and blocker guidance.
  - Tiers: a lean local route whose planned window is at most `small_window` gets the small tier:
    a fixed minimal tool set (`read`, `write`, `edit`, `bash`, `grep`, `glob`, `todo`, `finish`, `verify`,
    `tool_search`, `tool_load`) plus explicitly loaded tools; everything else loads on demand. A
    pinned `[harness] tools` list keeps its own offer. A lean route above that window gets the lean
    tier (the `lean_local` profile above). Other routes get the full tier.
  - Small-tier calls: the small tier works one tool call per response through the reliability
    one-call interface (`parallel_tool_calls: false` where the protocol accepts it, a per-request
    one-call contract; in a reply with several calls, a leading read-only call runs and the rest are
    skipped unexecuted, otherwise the whole batch is rejected unexecuted), and its prompt says one
    call per response instead of asking for batches. A saved `dial reliability check` record for
    this exact configuration keeps batching only when its two-call batch fixture and all recorded
    fixture cases pass; `reliability.enabled = false` turns the one-call default off. The record is
    read once at each turn boundary, so the prompt and contract use the same snapshot and a record
    replaced or invalidated during a turn takes effect only on the next turn. Binding includes the
    configured context window and sampling policy. Fixture success is a contract/execution
    measurement, not a coding-quality score or proof that a larger offer is optimal.
    This small-tier default and its passing-batch exception are independent of the broader
    `measured_interfaces` opt-in. Base-model fixture evidence is not reused with LoRA or steering.
  - Worked example: when the small tier uses its one-call default, built-in guidance ends with one
    compact example loop (targeted `grep`, ranged `read`, one `edit` in the active grammar's argument
    shape, an edit with `verify` when offered or otherwise a focused `bash` check, then a short answer). It is fixed
    per grammar and offer. Passing saved batch evidence or disabled reliability omits it, as do
    missing required capabilities, custom templates and replacement system prompts.
  - Prompt scope: tool-specific sentences of the fixed guidance (`skill`, saved project maps for
    `codebase_memory`, the LSP) appear only when that tool is offered, like the preview and
    delegation sections.
  - Edit mode: local routes default to `replace`, while hosted routes keep `hashline`. Precedence is the
    `--edit-mode` override, model profile `edit_mode`, `[harness] edit_mode`, `[edit] model_variants`,
    an explicit `assistance.local.edit_mode` other than `inherit`, then `[edit] mode` (an explicitly
    configured `[edit] mode` wins over the built-in local default). Hermetic evaluation ignores the local
    override. The single `edit` tool also accepts the other native edit grammars without loading more tools.
    The mode only chooses which grammar the model is shown, so a run may mix them call by call. Patch text
    in `input` may also carry a `path` when it names the only file in the patch; a different path is refused.
    A single `{name, command}` check sent as `verify` runs as the call's `acceptance` check, with the same
    shell approval.
  - Sampling: `model` (default) leaves externally hosted local models to their serving host's API
    defaults, including LM Studio and Ollama. Dial omits `temperature` instead of substituting a
    learned harness value or guessing the host's numeric default. It outranks the global
    `[harness] temperature` and experimental phase sampling, which are usually chosen for a hosted
    model. A temperature in the model's own settings or `adaptive.pin_sampling` still wins. A thinking switch alone does not pin unrelated sampling settings.
    `harness` opts into Dial's harness temperature. This host-default policy also applies when the
    local assistance profile is disabled. Dial's own runtime (no endpoint) still uses shipped
    `generation_config.json` / GGUF sampling metadata when available.
  - Earlier thinking: Dial normally removes a local model's thinking from finished turns. When the
    model's chat template (or LM Studio's `model.yaml`) keeps it by default, Dial leaves it in.
  - Completion reminders: a turn gets at most one reminder for missing evidence or optional advice.
    Failing checks and unfinished plan steps keep their own reminders.
  - Output allowance: with `max_tokens = 0`, local requests use the model's stated output
    limit or start at one quarter of context (1,024–32,768 tokens), reduced to fit beside
    the estimated prompt. This applies to external local hosts too, including Ollama's
    `num_predict`. Explicit limits and bounded recovery requests remain explicit.
    Independent workers use the same policy at each request boundary, including after a worker
    model switch; finite role/task/recovery output budgets remain explicit.
  - Escalation: `escalate_after` failing rounds (malformed tool calls, or failed `edit`
    or `write` calls) step the session up. Step 1 switches to the minimal tool set and lean prompt;
    step 2 switches to the `replace` edit grammar unless a pin chooses otherwise (it is skipped when
    the grammar is pinned or already `replace`). When the latest edit or write failed, one successful
    intervening round preserves the streak; a second clears it. A successful edit or write allows the
    next successful round to clear it. This is not tracked per file. A reached step takes effect at
    the next model-request boundary, even within the same user turn, after settled calls. The prompt,
    tool offer and edit grammar refresh together without replaying effects or resetting the turn's
    budgets. The reached step is remembered per model in `local-profile.json` in the user directory
    and applied at the first turn of the next session.
    A llama.cpp server whose `/props` reports that the model's chat template cannot render tools
    natively (`chat_template_caps`) starts every session at step 1 instead of waiting for failures;
    that step comes from the server, not from the record, so it is not saved. Ollama (`capabilities` without `tools`) and LM Studio (a `capabilities` list without `tool_use`) start there the same way. When replies come back with tool calls as plain text twice in a session, a notice names the parser setting for the detected server (vLLM `--enable-auto-tool-choice --tool-call-parser`, SGLang `--tool-call-parser`, llama-server `--jinja`); the count is also kept in `local-profile.json`. vLLM and SGLang are recognised from `owned_by` in `/v1/models`, receive the thinking switch and penalties, and their `max_model_len` is the planned window. 0 disables escalation.
    With `reliability.enabled` and `reliability.measured_interfaces` enabled, a bound fixture record
    with a failed native-tool case (including a call recovered from plain text) also seeds step 1,
    even above the small-window threshold. It does not select another edit grammar or override pins.
  - Route diagnostics: `dial reliability` separates declared capabilities, server-reported facts,
    saved fixture measurements and the selected interface. Configured context and sampling are
    policy, not measurements; effective context is shown only when a session supplies it. The CLI
    may probe local-server metadata, never inference. `/reliability` uses the turn's existing
    snapshot without disk reads or server probes; an unmeasured CLI interface is unknown, not a
    guessed capability score.
  - Short prompt and simple tools (`assistance.local.simple`, default `true`): on lean local routes with
    the default tool list, the system prompt keeps the engineering, trust and safety rules and
    replaces the longer policy sections with a few lines. The first offer is `read`, `edit`, `write`,
    `search`, `shell` and `tools`, each with only its common arguments. Calls are still checked against
    the complete definition, so omitted arguments work, and a rejected call explains them.
    - Other tools, including `verify` and `plan`, stay loadable through `tools`. The prompt lists
      kinds of tools and MCP server names instead of every tool name.
    - A group with a loaded specialist keeps its full definition. Under the hashline, patch and
      apply_patch edit grammars, `edit` and `read` do too.
    - `assistance.coding_core`, a custom tool list and `lean_local = false` turn it off. Hosted models
      are unchanged. Set it to `false`, or use **Settings → Local model assistance → Short prompt and
      simple tools**, for the longer version; `ablate-local_simple` in
      `dial benchmark --ablate-assistance` compares the two.
    - Measured on `local-tasks` with `qwen/qwen4-35b-a3b` and hashline editing, three rounds each: 12 of 18
      cases passed with it and 10 of 18 without, using about 35% fewer prompt tokens. That is too few
      runs to show a difference in task success; other models and `replace` editing are unmeasured.
  - Guards (`assistance.local.guards`, default `false`): local main models run without Dial's loop
    detection, session review, repeated-call refusals, stall stops, recovery advice, edit holds, result
    review and completion reminders. The key works even when `enabled = false`. The effect of this
    default on task success is unmeasured; compare it with `enable-local_guards` in
    `dial benchmark --ablate-assistance`. Set it to `true`, or use **Settings → Local model assistance →
    Guards and reminders**, to restore them. With guards off:
    - Approvals, the sandbox, edit safety, step/time/cost limits, configured checks, limits on
      failed or empty model replies and the stop after uncertain effects still apply.
    - An answer is never sent back for more work, but open plan steps or a failed check still mark the
      turn incomplete. Repairs after configured automatic checks still run.
    - A model that repeats itself keeps going until you stop it or a limit is reached. With no step,
      time or cost limit set, only its output allowance ends a repeating reply.
    - Descriptions elsewhere on this page of reminders, advice, retry barriers and loop stops apply to
      local models only when guards are on. Hosted models always keep them.
  - Benchmark lever: `ablate-local_profile` in `dial benchmark --ablate-assistance` turns the
    profile off (`assistance.local.enabled = false`) against the `dial` row.
  - Thinking (`assistance.local.thinking`, default `model`): leaves thinking to the model, server
    and explicit model profile, without automatic phase switching on main or side requests. The
    exception is a retry after a reply went in circles (see Loop recovery). Set `phase` to opt into
    reasoning on a turn's first request and after failed tool rounds or a successful `todo` update. A plan change
    and failure in the same round count once. Routine continuations and review retries of
    interrupted reasoning use thinking off without changing the next normal request. This requires a server thinking switch
    (llama.cpp and MLX-LM: `chat_template_kwargs.enable_thinking`; MLX-VLM: top-level
    `enable_thinking`; Ollama: `think`).
    LM Studio has no on/off switch, but honours `reasoning_effort` for models that list reasoning
    options: with `phase`, planning and recovery-from-failure steps ask for `medium` or else `low`,
    routine steps `low`, and side requests `none` where offered. With `model`, nothing is sent and
    the model's own default applies (which can be `high`). An explicit model-profile
    `thinking`, `reasoning_effort`, `thinking_budget` or `chat_template_kwargs.enable_thinking`
    wins, except on a retry after a reply went in circles.
  - Model residency (`keep_loaded_secs`, default 0 = server default, max 86400): by default Dial
    neither extends the host's residency time nor unloads its model at session exit. A positive
    value opts into keeping it loaded after requests (Ollama `keep_alive`, LM Studio `ttl` for
    just-in-time loaded models). An explicit model-profile `keep_alive` wins. With that opt-in,
    an Ollama model this session loaded can be unloaded at exit; an already loaded model is left alone.
  - Prompt cache (`prompt_cache`, default on, llama.cpp only): sends `cache_prompt` and an
    `id_slot`. The main session uses slot 0; with multiple slots, side requests use the last slot
    and workers use the others so they do not evict the main prompt cache. Turn off to leave
    cache/slot selection to the server. Prompt-cache hits reported by the server are still counted
    and shown in the status line (`N cached`) even when turned off.
  - Side models (`side_models`, default `warn`): a side role (`small`, `coach`) assigned to a
    different model on the main model's local server makes the server swap models for summaries,
    ranking and edit repair. `warn` keeps the assignment and says so once per session, with the
    measured load time when known. `reuse_main` sends those side requests to the loaded main model
    (thinking off where switchable). `allow` keeps the assignment without a notice.
  - Context fit (`context_advice`, default on): the server's reported loaded window informs
    compaction and the context meter. Auto does not send Ollama `num_ctx`; an explicit
    `context_window`, `local_context_window`, or model-profile context limit still does. A memory
    estimate can produce advice, but never silently changes the host's loaded context or replaces
    its reported capacity. Missing loaded metadata remains a planning fallback, not a verified host limit.
  - Loop recovery (`loop_penalty`, default off): when the repetition detector stops a local
    generation, Dial discards it and samples again. The detector runs on every model and
    stops text repeated back to back, a reply that quotes the same code block three times, and a
    reply that keeps restating the same few sentences with other text in between. The retry asks for the lowest reasoning effort
    the server offers, or turns thinking off where there is only a switch, whatever `thinking` is
    set to. A thinking level set in the model profile is lowered for that retry only; the saved
    setting does not change. The effect on task success is unmeasured. When a local model is stopped
    for thinking too long without answering or using a tool, up to two retries in a row are also
    stopped after 15 seconds of thinking (sooner with a lower reasoning threshold); the next one may finish.
    The retry also names what was repeated and the tool calls that already have results. From the
    second retry on, it asks for one tool call or a final answer. Repeating does not end the turn:
    Dial keeps asking until the model moves on. From the third stop in a row, each new attempt is a
    step of the turn, so Stop, new messages, the step limit, `--max-time` and cost caps apply before
    it. As a last safeguard, 24 such steps in a row (26 stopped replies) without a usable reply end the turn.
    Side requests, such as reviews, still give up after three stops.
    Each stop on the main agent is saved in the `loops` folder of the project's private state
    directory (newest 50): the request as sent, the reply, what repeated, and what the next reply
    did. Secrets are redacted and Dial never sends the files anywhere. See
    [Finding out why a model loops](benchmarks.md#finding-out-why-a-model-loops). With `loop_penalty` on, the retry also carries presence/repetition
    penalties of 0.5/1.1; explicit model-profile penalties win. A local server Dial does not
    recognise has no penalty field, so it is sent none and the request report and the evidence
    counters record none. Dial never sends llama.cpp's DRY sampler: llama.cpp applies it to the
    prompt too, so it penalises copying a path or `old_string` exactly from a file.
  - Evidence and suggestions (`suggestions`, default on): per-model counters (failing rounds, edit
    outcomes per grammar, measured decode and prefill speed, cache-hit tokens, loads, side-model
    swaps, repetition loops, context overflows) are kept in `local-profile.json`, keyed by provider
    and model. When the evidence supports a change, `/model settings` lists it under Suggestions with
    its evidence. Enter applies that one change; nothing is applied silently. A speculative-decoding
    draft model is suggested only for MLX models with a smaller installed model whose tokenizer is
    identical. Once one is applied, decode speed with it is recorded against the earlier baseline;
    after 20 samples each, clearing it is suggested unless it is at least 5% faster. When the main
    model is local, at least 6 tool rounds and 30% of all rounds failed, no `coach` role is assigned
    and automatic coach escalation is off, the `[escalation]` key that turns it on is suggested
    (`enabled`, else `auto_after_failed_rounds` or `max_auto_per_turn` at its default); the coach
    model itself is chosen in `/roles`, never by the suggestion. With `suggestions` off only the
    escalation step is recorded.
  - While a prompt is processed, the status line shows the time left (`~Ns left`) from the measured
    processing rate.
  Edit these keys in `/improve settings` under Local model assistance.
- Ambient codebase retrieval is off by default (`codebase.ambient_context = true` opts in); the
  model can load `codebase_memory` for the complete view. It makes no model request: it
  selects task-relevant sources/findings whose cited sources still match their saved hashes, clips
  finding summaries (at most four, with source links), keeps only task-matching outline lines, omits
  the directory inventory, bounds stale notices to topic names, and states that the user's
  instructions take precedence and that the brief is not an edit grant. Automatic codebase and
  persistent-note lookup abstain on conversational follow-ups; longer queries require more than
  incidental word overlap. Architecture sections do not expand automatically just because they
  cite the same source. Explicit recall/navigation keeps its broader scope.
  Relevance is enforced for parent and child automatic codebase context even with efficiency disabled.
  Long prompts need several distinct matching terms unless they name a file explicitly; a single
  incidental path component is not sufficient to admit an entire subsystem.
- Tool results are bounded by the per-model limit (48 KiB for large windows, about an eighth
  of the window for small ones). With efficiency on, `efficiency.compact_requests = true` is on by
  default and shows a 4 KiB preview of successful retained hosted shell output (still 16 KiB for
  diffs and files), and less tool help inline; setting `compact_requests = false` restores the
  8 KiB shell preview and longer inline help. It keeps the same arguments, validation
  and recovery help. Unattended compact runs on hosted models start with `read`, `edit`, `write`,
  `shell`, `eval` and `tools`; `search` and the rest load on demand. In compact mode a nonzero `tool_preview_bytes` replaces the automatic shell
  cap; explicit shell output selections skip that cap. Model and batch limits still apply. A clipped
  preview links to the retained artifact; failed or incomplete commands skip the automatic cap.
  Results of work-dependent tools (`bash`, `eval`, `verify`, `bg`, `task`, `browser`, web, SSH,
  database and similar) end with `[elapsed …]` wall time, and any other tool's result does once it
  takes 5 seconds or more, so the model can see what a call cost before planning the next one.
  Compact unattended runs omit this note on successes under 5 seconds, without changing
  timing records. Verified shell source views may cite unchanged, still-visible rows from
  another call while printing new rows; the command still runs.
  `efficiency.tool_preview_bytes` can reduce successful inspection results further; errors, read/edit
  snapshots, explicit artifact retrieval and unretained output are never reduced.
  Settled background pipe output and completion notifications also use the shell output minimizer
  when the full, previously unread capture fits the retained ring and has a complete artifact.
  Recognized Cargo progress and passing Rust test lines are omitted on success or failure while
  diagnostics, failing tests, totals and raw artifacts remain. Partial/delta, tail-selected and PTY
  results remain unfiltered; `shell.minimize_output` controls it.
  Homogeneous sequences of recognized Cargo checks can share the same filter; mixed arbitrary
  stdout, pipelines, and executable `cargo run`/`cargo bench` output remain unfiltered.
  Successful retained hashline edits show one fresh anchored representation to the model rather
  than repeating an equivalent diff. UI/raw evidence keep the diff; absent, stale, truncated,
  empty or otherwise non-equivalent projections fall back to the complete representation.
  Large Git status inventories show exact status counts and bounded path samples with the complete
  raw listing in an artifact; `git status` accepts the existing `path` filter for focused inspection.
  Skills can use author-maintained compact entrypoints and on-demand bundled references. Arbitrary
  instruction bodies are never silently summarized or truncated; oversized/invalid bodies refuse
  loading rather than supplying partial policy.
- Brief, non-complex tasks omit redundant tool-argument examples for the first few requests. An
  explicit plan, a tool error, debugging work or exhausting that allowance restores full guidance;
  todo enforcement and finish/verification gates do not change.
- In efficiency mode, a successful single-file `write` can replace an earlier successful draft
  of at least 1,024 bytes at the same path with an artifact pointer in the model request. The
  latest body, receipts, failed writes, native replay and original session remain intact.
  This requires rewritable history and artifact storage.
- Under context pressure, older large observations (artifact-backed or inline read-only)
  repeated successfully later can now be reduced in batches by default; failures, mutations,
  unrelated ranges and the protected recent suffix stay intact. Pressure begins no later than the
  effective automatic-compaction threshold, so this reduction can avoid an unnecessary summary.
  `compaction.supersede_reads` permits additional supersession and `compaction.drop_useless` permits
  broader old-observation pruning. On models with preserved thinking none of this applies: pressure
  pruning, superseded reads, dropped observations and repeated-notice placeholders all rewrite sent
  turns, which those models reject once a thinking block is replayed, so the projection only appends
  there whatever the two settings say. Placeholders written before switching to such a model stay
  as they were. Tail protection uses a fifth of the effective pressure threshold (at least
  4,000 tokens), not the entire advertised window. Once projected, placeholders stay stable;
  archived evidence is never mutated.
  Exact successful read-only duplicates (same call arguments and text, with retained originals)
  consolidate under pressure even below the pruning batch size; the newest copy remains in full.
  Short observation text and harness notices stay verbatim when a pointer would be larger.
  Observations are results of search/read tools (`read`, `grep`, `glob`, `find`, read-only `lsp`,
  `ast_search`, `dep_source`, web search/fetch) and the bounded read-only investigation tools
  (`data`, `database`, `document`, `network_inspect`, `runtime_inspect`, `audio`, `visual`,
  `video`); tools that also record state, including `evidence`, keep their results.
  Compaction still uses configured token/percentage/model/agent policy with output/reserve headroom.
  With `compaction.drop_useless`, an old artifact-backed read-only failure can condense only after
  a later exact tool-and-arguments retry has explicit successful metadata and known effects.
  The placeholder retains the failed attempt ID, matching success ID and diagnostic artifact.
  Recent or unresolved failures, mutations and uncertain effects remain intact; no shell/build
  resolution is inferred from prose or an unrelated later pass.
- Side-request answers and failures have one canonical persisted conversation message. Poll, wait
  and cancel results contain lifecycle/delivery references rather than repeating answer bodies.
  Reporting guidance answers the active question without repeating a delivered completion report;
  this is model guidance, not runtime censorship or a guarantee of concise prose.
- Very large windows are planned against `efficiency.history_token_cap` (default 262144) rather
  than their full size, because every step resends the whole history. With `threshold_*` on `auto`,
  the trigger is the planning window minus its reserve (15%, at least 16k): about 223k on a
  1M-token model instead of about 850k, and about 170k on a 200k model. Windows up to 65536
  tokens retain an additional 20% margin on usable space. With async compaction, Dial estimates
  how many tokens will arrive during a summary using recent request growth and the last successful
  summary duration (initially 60 seconds). This can advance preparation up to a third of the
  threshold while preserving the normal minimum lead. Completed summaries are held until due.
  If the next request cannot fit, Dial waits for a running summary under its existing deadline
  before falling back to foreground maintenance. The response-headroom check is unchanged. The prefix
  stays byte-stable between compactions, so caching is unaffected; compaction still keeps
  `keep_recent_tokens` of recent history verbatim, a summary of up to 16k tokens, and the
  carried-forward read/modified file lists. Requests sent while a background summary is still
  running may exceed the cap up to the real window's safe budget. Set the cap to 0 (or
  `efficiency.enabled = false`) to plan against the full window; an explicit
  `compaction.threshold_tokens` / `threshold_percent` or model threshold is applied to the capped
  window.
- The transient task evidence packet is off by default (`efficiency.task_packet`). Dial no longer
  repeats a todo focus after each tool result.
- Request accounting measures serialized JSON bytes once for context estimates, overhead events and
  economy metrics, without allocating full JSON strings just to count their bytes. Owned projected
  messages are normalized in place; immutable session evidence and provider validation are unchanged.

```toml
[efficiency]
enabled = true
compact_requests = true         # shorter requests and hosted shell previews (default)
ambient_context_bytes = 8192    # per ambient source; 0 = unlimited
tool_preview_bytes = 0          # no explicit successful-result preview limit
lightweight_requests = 4         # 0 disables the lightweight contract
cache_pressure_percent = 75     # 50..79; below the normal compaction threshold
history_token_cap = 262144      # planning window for larger models; 0 = the model's full window
```

## Loop feedback and experimental workflows

Main and child recovery
release a withheld read when its supporting file changes externally, without invalidating unrelated
call feedback. Retrieval includes `source_sha256` so findings can be tied to the source version;
hashes and storage history are identity/freshness information, not proof that a finding is correct.

**Experimental workflows** are under `/settings` → **Experimental**. All default to off except
`repro_first` (`advise`); set `repro_first = "off"` to opt out of that advice. Fault witnessing is
opt-in, independent of normal verification. Enable or disable each independently:

- `experimental.work_packet_contracts` exposes a `work_packet` on single or batched `task` jobs:
  define `scope`, `interface`, and 1–16 `acceptance` conditions. The child must report evidence
  for each condition; this is a handoff contract, not an automatic verifier.
- `experimental.verification_receipts` retains up to 20 execution receipts in session reliability
  state. Each records check names, redacted commands, statuses, and hashes for changed checkpoint
  files; it stores neither output nor source text. A passing receipt records execution status only,
  not correctness or complete coverage.
- `experimental.context_overlap_dedup` removes exact repeated paragraphs from earlier ambient
  instruction files when the same paragraph occurs later. Unique paragraphs, file labels, order,
  and the existing conservative containment behavior remain.
- `experimental.profile_matching` exposes `model_profile` on a `task` call. The delegated call
  uses that named profile for all jobs in the call; only profiles already configured by the
  operator are accepted. This is explicit routing, not automatic benchmarking or model selection.
- `experimental.fault_witness` (default off): opt in to comparing a passing configured command
  named in `verification.behavioral_checks` against this turn's checkpointed starting files in
  an isolated copy. Automatically discovered related suites and registered `check.repro`
  reproductions are excluded: reproductions already track their own fail-then-pass evidence.
  Only the first eligible passing command with checkpointed changes is compared. There is at
  most **one attempt per user turn**, including inconclusive results; later edits do not reset
  the budget. Its command deadline is the configured timeout capped at **60 seconds** (also
  60 seconds when the normal check has no deadline); copying the workspace is additional overhead.
  No per-suite `NOTICE` cards are emitted. The compact diagnostic is appended to the check output
  and retained under `counterfactual_checks` in completion evidence with its compared revision
  and timeout. It is historical diagnostic evidence, not a reusable pass for later edits.
  Passing without the edits shows no change sensitivity in that comparison; it does not invalidate
  normal verification or require another test. Failure is not automatically proof of the intended
  regression either (for example, reverted test files may no longer compile). Neither verdict
  earns observed pre-fix reproduction or repair credit.

  To opt in, explicitly enable `fault_witness = true` under `[experimental]` and declare a small,
  deterministic regression command by name in `[verification].behavioral_checks` and
  `[[verification.commands]]`. Merely configuring a command, or running all related suites, does
  not select it for comparison. Existing explicit `fault_witness = true` values remain enabled,
  but now follow these narrower selection and budget rules. No private settings are rewritten.
- `experimental.edit_bisection_runs` (0–16, 0 = off): when a check that passed earlier this turn
  fails after edits to two or more files, halves of those files are reverted to their content at
  the last pass in isolated copies to name the file whose change broke it, within this many runs
  (the first run confirms that reverting everything restores the pass).
- `experimental.mutation_runs` (0–16, 0 = off): once per turn, after a behavioral check passes
  (named in `verification.behavioral_checks`, or a test runner selected for a `verify` target),
  up to this many single-line mutants of lines the turn added or changed (a flipped comparison or
  boolean operator, swapped `true`/`false`, an integer off by one; never inside strings or
  comments) are run against it in isolated copies, each capped at 60 seconds. Mutants the check
  still passes are listed in the check output (`path:line` with the original and mutated text)
  and under `test_strength` in `counterfactual_checks`: either a missing test case or equivalent
  code. Two consecutive inconclusive runs stop the sample.
- `experimental.changed_line_coverage` (default off): when that kind of behavioral check runs
  after edits to Python (`.py`) or JavaScript (`.js`, `.mjs`, `.cjs`) files, line coverage is
  collected through the environment only: a `sitecustomize` collector on `PYTHONPATH`
  (`sys.monitoring` on Python 3.12+, else `sys.settrace`, restricted to the changed files; an
  existing project `sitecustomize` still runs) and `NODE_V8_COVERAGE`. The recorded command is
  unchanged. If the check passes, its output names changed lines it never executed and changed
  files it never loaded. Interpreters started with `-I`/`-S`, processes that exit through
  `os._exit` and other languages report nothing. The scratch directory is removed
  before the check inputs are recaptured.
  All these counterfactual and coverage settings are evidence only: they never change check
  status, repair credit or the real workspace. Copies exclude dependency and build directories,
  so compiled checks rebuild from cold, and shell effects outside checkpoints are not reverted.
- `experimental.repro_first` (`off`, `advise`, `gate`; default `advise`): on a debugging task whose
  request explicitly asks for verification (a word starting with "verif", such as "verify" or
  "verification"), the first edit to a non-test, non-documentation source file before any
  reproduction failed this turn (a failing `bash` test command or a `code_failed` `verify`) gets a
  note (`advise`) or is refused once (`gate`). The `advise` note follows an edit that already
  applied, so it asks for a focused check of the reported behavior rather than a reproduction;
  `gate` asks for the reproduction before the edit. It fires at most once per turn; the next
  attempt proceeds. The built-in prompt recommends a failing reproduction when feasible; that
  recommendation alone does not refuse an edit or register a check.
- `experimental.outcome_gradient_rounds` (0–10, 0 = off): after this many consecutive checked
  rounds with edits in which the error count (failing checks plus failing libtest, pytest, Go or
  Jest tests) does not drop below its best, a loop note suggests changing hypothesis.
- `experimental.check_predictions` adds an optional `expect` (`pass` or `fail`) to `verify`. A
  mismatch between prediction and outcome is reported in the result text and in
  `data.prediction`; it does not change the check status. Sessions recorded with or without the
  property resume under either setting.
- `experimental.streaming_dispatch` (default on) starts parallel-safe reads while the reply is
  still streaming. Anthropic and Bedrock content-block stops, Responses finished output items,
  Cursor MCP execute requests, and native Ollama's sealed argument objects can explicitly close a
  call, allowing even the last or only read to start before the reply ends. Other streams retain
  the next-tool-index fallback; merely parseable partial JSON never starts a call. Reads require
  the normal parallel-read admission (no hooks for the tool, no deny rule,
  valid offered form, at most `task.max_concurrency` per request). Results are reused only for
  identical calls after ordinary admission runs again, and only while preceding calls were grouped
  reads or admitted disjoint native work; otherwise they are discarded. Forced single-call mode remains excluded: an invalid
  multi-call reply must execute nothing. Hermetic runs are also excluded. Concurrent file changes
  can make early results older than serial reads; set the option to `false` to disable it.
  Child loops share this observer and require live owning-controller authorization before starting
  early reads. An observed effect seals the early-read prefix; later calls wait for dispatch.
  A provider retry cancels outstanding early reads from the discarded attempt.
  When a decision hinges on a missing fact, request the targeted tool early and end the reply at
  the calls. Results are available on the next model request, not to the current generation.
  Once there is a plausible candidate, prefer a cheap, reversible check that can inform the next
  decision over rethinking the design without new evidence.
  Scheduling metrics distinguish starts, reuse, invalidation, and retry discards. The overlap
  metric sums each recorded reply's longest reused read overlap with generation; it isn't
  wall-clock time saved. Compare complete turns with streaming on and off to measure speedup.

## Human questions and investigation checkpoints

`ask` accepts an ordered `questions` array with unique `id`, `question`, optional `header`,
`options` (`label`, optional `description` and `preview`), `multi` and a zero-based
`recommended` index. The human can select options, provide custom input and notes, attach
explicit image paths, chat instead, skip, or cancel. Skipping tells the agent to continue
without an answer (`s` in the terminal, **Skip** in Desktop); cancelling stops the turn. Previews are text; no clipboard or graphical
preview support is implied. CLI questions use the controlling terminal and fail explicitly
without one. Child questions go through the live owning controller, never an independent stdin.

```toml
[ask]
enabled = true
timeout_seconds = 0
notify = true

[checkpoint]
enabled = false
```

Zero question timeout waits for a real answer; plan mode disables timeout selection. RPC
advertises `ready.question_input` and emits a `question` event. Clients first send
`question_presented` with the exact `question_id`, `generation` and `session_id`; only then
does the configured deadline start. `question_answer` carries that same token, `kind`
(`answers`, `chat`, `skip` when `ready.question_input.skip` is true, or `cancel`) and ordered results with `id`, `selectedOptions`,
optional `customInput`, `note`, `customInputImages` and `noteImages`. Image arrays contain
explicit human-supplied file paths. Invalid, stale and replayed answers are rejected;
`question_closed` reports the outcome. ACP explicitly advertises no custom question-input
bridge. Authentic question/answer metadata is retained; `/tree` is session navigation,
not a promise of message-level re-answering.

Enable `[checkpoint] enabled = true` to offer paired `checkpoint` and `rewind` tools.
`checkpoint` accepts a nonempty investigation `goal` up to 8 KiB; activation occurs only
after its complete tool group is journaled. `rewind` accepts a nonempty `report` up to
64 KiB. Its immediate result requests a rewind; it does not claim that a branch commit
already happened. The owner verifies the checkpoint archive and current policy before
installing the report on the immutable conversation branch. This is context management,
not Git/file undo: completed effects, usage, todos, working state, notes and permissions
remain. New external input invalidates the investigation without discarding that input.
`new_context` and `finish` cannot silently bypass an active investigation.
When permitted, `memory` with `action = "session"`, `query = ""`, `history = true`, and
`all_branches = true` pages canonical evidence from that same session. Child journals are
private to the task lifetime and do not claim post-task persistence; the child cannot search
other sessions. A model profile that withholds session recovery cannot enable an
investigation whose evidence would be inaccessible.

## Compaction policies

`/compact [soft|remote|snapcompact|handoff|shake] [focus]` selects a manual method;
unrecognized first words are focus instructions. Snapcompact and Shake reject focus text.
RPC `compact` accepts the closed `CompactionOptions` object and returns the actual outcome;
manual maintenance never silently resumes an old turn. Its `compacted` and `context_reset`
flags distinguish compaction from a committed notes-backed reset.
With no per-call overrides or summary focus, an already-safe history entirely within the configured
keep-recent budget is a successful no-op, even if adaptive small-window budgeting would retain less.
No summary request is made and no compaction is counted.
A manual compaction that has history to work with but where no method can make the next request
smaller is also an unchanged result, with a notice naming each method's reason, rather than an
error. Soft, Remote and Handoff skip the summary request when the history they would replace is
under 512 estimated tokens, because a summary of that little text is not shorter than its source.
Automatic compaction that fails this way keeps its retry floor into the next user turn, so a new
message does not rerun the same failing method chain until the request has grown.
CLI overrides include `--compaction-strategy`, `--compaction-threshold-tokens` and
`--compaction-reserve-tokens`; the numeric flags accept positive integers or `auto` to clear
an inherited value. Omission follows persisted configuration.
All editor and compaction policy fields, including typed model/agent maps, are available through `/settings`.

Automatic method selection skips native Remote compaction when the route has no compatible
capability (unless a custom summary endpoint is configured). The capability is resolved once from
the live backend and used alike by the blocking method order, background speculation, the worker's
failure bookkeeping and the `/compact` preview: an explicit `compaction.native_models` entry wins;
when that map declares no models at all, a first-party `api.anthropic.com` Messages route (API key
or subscription) uses native compaction where the model's catalog record documents on-demand
compaction. `remote_enabled = false` turns it off. A failed native attempt falls through to Soft in
the default method order, and a permanent background failure skips native for that session and
model. Explicit `/compact remote` still reports an unsupported route honestly. Portable Soft/Handoff
requests send an explicit empty `tools` array to OpenAI-compatible servers. On eligible stateless
cloud routes, parent Soft and Handoff first try the actual live request prefix: the projected live
request, byte for byte, plus one appended transient instruction, keeping its system messages, tool
schemas and cache namespace. Chat-completions and Responses routes force `tool_choice: none`;
Anthropic Messages keeps the live turn's own `tool_choice`, because a different `tool_choice`
invalidates the cached messages, and its two rolling breakpoints land on the same live messages, so
the summary reads the entries the live turn wrote. A returned tool call is never dispatched; it
rejects the summary like any unusable reply. An alternate `small` role, archive migration, active
portable-rule guidance or a request-rewriting hook keeps the portable path. Requests that cannot fit
or receive a non-control provider failure use portable windows instead. The summary can overlap the
retained verbatim tail; the appended instruction asks the model to prioritize earlier context.
Retaining raw recent groups and exact critical carry does not depend on the model obeying that
lossy-summary preference. A live-prefix summary is only cheaper where the route caches prompt
prefixes and the live request was recently sent; no cache-hit rate is claimed.

After compaction, Dial re-reads this turn’s attempted edit targets, newest first, then the files
named in the summary’s next steps and in unfinished todos. Small text files are carried whole. For a
larger file, Dial carries current lines around an edit it can locate or a line the next steps name
(`src/a.rs:120` or `src/a.rs:120-140`), with the path and line range. A larger edited file it cannot
locate an edit in is listed by path; a larger file named without a line is skipped. The file-text
limits remain eight files, 12 KiB per file, 32 KiB total, and about 5% of the window. Files named in
next steps are dropped if they would keep the compaction from fitting. Binary, missing and
out-of-workspace paths are skipped, as are paths that read rules, the sandbox or secret screening
would refuse. Next-step files also need the `read` tool to be available with no tool hook on it.

With hashline editing, carried rows are numbered and each file has its current `[path#TAG]` header.
Once the compaction is committed, the complete rows it showed can back an edit, exactly as a read
would. A file that changed in between is not recorded, so an edit with that tag is refused. This does
not change which edits need approval. A newer carry replaces the older one.

On models with preserved thinking (catalog fact `preserved-thinking`: Claude Fable 5.1, Mythos 5.1,
Opus 5.5, Sonnet 5.5 and Haiku 5.5), each signed thinking block is checked against the exact history
that preceded it, and an edited history is rejected on enforced accounts. A client-side compaction
(Soft, Handoff, Shake, Snapcompact) replaces that history, so the retained and grown turns are
re-inserted without their thinking blocks; text, tool calls and other provider blocks are unchanged.
Native Anthropic compaction keeps the retained turns' thinking valid and is left as returned.

Request notes (the session-mode notice, task context, guidance, background, hook and monitor
notices) follow a request's history and are rebuilt for the next request. On preserved-thinking
models that would edit what each reply's thinking is bound to, so once a reply arrives the notes
its request carried are recorded in a branch-local session record (never stored history, never
shown in the transcript) and re-sent as the same wire messages at the same place on every later
request; history projection, previews and live-prefix summaries see them too. A note whose kind
and text equal the latest re-sent note of that kind is not sent again, so the mode notice or an
unchanged task context costs context only when it changes, and an identical one-shot note is not
repeated. A compaction or context reset starts a new record epoch. Recording needs the owning
durable session; in-memory sessions keep notes transient. Other routes are unchanged. Subagent
requests still send their notes once, and a hook that rewrites earlier messages is not covered.
Portable foreground and background summaries use the `small` role when assigned, otherwise the
current model, including inside subagents. Internal summary budgets never inject output-limit
overrides into ChatGPT-plan requests; explicit unsupported sampling or output-limit settings in a
selected profile still produce a validation error.
Shake only elides recoverable tool evidence: if the
result still exceeds the safe request budget it tries the next configured method, never drops
conversation messages or commits an oversized replacement.
Every method is also measured with what the commit adds: the exact request and state carry, the
re-attached files and, except for Shake, the evidence notes. A method whose saving is smaller than
that falls through to the next one, so a tiny Shake no longer prevents a summary that would make room.
Summary prompts normally ask for 600 words or fewer. When the replaced history is short, the word limit
shrinks to about half the space the summary can use before it stops saving tokens. If no space is left
and the request already fits, Dial skips the summary request.
History cuts keep the latest unread assistant call and all of its tool results together, even if a
generated attachment or steering message follows the batch. Responses native compaction is skipped
while such a batch is pending because that route cannot independently keep it verbatim. If the
retained tail still cannot fit, Dial refuses to commit an oversized compaction.
If Responses explicitly rejects an encrypted compaction item, Dial can recover once per turn
from the canonical archive since the last explicit context reset. It validates the rebuilt request
against the safe prompt budget before replacing the projection and retries without rerunning
completed tools. If the archive does not fit or the replacement cannot be committed, Dial stops.
The compaction banner compares the previous and replacement **final projected requests** using
the same provider calibration. Automatic continuation requires a reduced request below the
compaction trigger and within the safe prompt budget, with `auto_continue` enabled and no
durability warning. The stricter recovery band still gates speculative results with live growth;
it does not pause an otherwise safe foreground continuation.

Preparation reserves estimated space for regenerated evidence notes, exact session-control carry
and the positive provider-token calibration offset before requesting a summary. Superseded exact
carry is replaced, not counted again in the portable history tail. Portable replacements put the
exact current request and approved plan before summary prose, which focuses on next actions,
blockers, evidence and requirements not otherwise carried. Provider-owned native prefixes keep
their required replay order. Portable summaries retain whole assistant/tool groups according to
the remaining budget (including image-token policy), rather than a fixed fraction of the context
window. If the emitted summary needs more space, one bounded incremental pass folds only newly
hidden groups into it. An indivisible newest group that cannot fit
with required context is refused before a summary request is spent. These are planning estimates;
commit still validates the exact live projection, output reserve, strict reduction and snapshot
freshness before replacing history.

Compaction request accounting and whole-group tail selection use bundled offline OpenAI tokenizers
for explicitly recognized official model IDs (`gpt-4o`, `gpt-4.1`, `gpt-5`, `o1`, `o3`, `o4-mini`,
`gpt-4`, `gpt-3.5-turbo`, on the `openai` provider). Other IDs, snapshots and provider IDs retain
the byte estimate; tokenizer selection is not inferred from a suggestive model name. Explicitly
overriding an `openai` route's endpoint still uses its declared provider/model tokenizer; configure
a distinct provider ID for an incompatible gateway or local alias.
The bounded token-count cache retains digests and counts, not prompt text. Structured-message
counts still estimate provider framing; images, opaque replay and compaction-output floors remain
conservative. Provider usage calibration and exact final-projection fit checks still apply. The
context category breakdown remains byte-based telemetry, not an exact tokenizer or billing report.

Oversized individual transcript messages are split into ordered UTF-8-safe summary-input fragments,
not silently truncated. Every fragment is folded into the carried summary; canonical stored
assistant/tool groups are unchanged. A lower window learned from an overflow also applies to
remaining sibling fragments. Exhausting the bounded fragment/request work budget fails explicitly
with incomplete coverage rather than committing a partial summary. This establishes input coverage,
not that a model will remember every detail in its lossy output.

Parent split-turn summaries may run their independent history and turn-prefix folds concurrently
on separately owned cloud backends. Incremental windows within each fold remain sequential.
Local/shared inference, an active worker or provider-request hook, and `task.max_concurrency = 1`
keep the sequential path. Each request takes the existing `task.provider_concurrency` slot and
observes cancellation and a bounded deadline; both folds settle before a result is accepted.
Failure in either fold requests sibling cancellation through a split-local flag, never by setting
the user's interrupt flag. Both folds are joined before returning the original failure; a normal
method fallback can proceed unless the user actually stopped the operation. Cancellation remains
cooperative with the existing bounded provider-request machinery.

Once a portable summary starts, its input replaces large successful observations with their
artifact pointers when doing so saves space. This does not rewrite stored history, errors,
mutations, or observations without a retrieval artifact.

Projection of the live request *before* a summary starts remains opt-in with `supersede_reads` and `drop_useless`
(both default `false`). Unique observation pruning requires `drop_useless`; mutations, skills,
unresolved failures and unknown effects are not disposable observations. The protected recent tail
stays expanded. New prune batches must free at least 8,000 **net estimated tokens**, after counting
the concrete artifact pointers; pointers that would expand context are never credited or applied.
Stored evidence is unchanged and projected pointers remain stable. A smaller projected request can
postpone ordinary compaction, but a cache-prefix rewrite can cost more than it saves: compare actual
uncached input, cache reads/writes, retrieval calls and total request cost before changing defaults.
No live-provider latency, cost, recall or cache-hit improvement is claimed for these mechanisms.

```toml
[compaction]
enabled = true
strategy = "context-full" # context-full | handoff | shake | snapcompact | off
method_order = ["remote", "soft", "shake", "snapcompact", "handoff"]
threshold_percent = "auto"
threshold_tokens = "auto"
reserve_tokens = "auto"
keep_recent_tokens = 20000 # default scales: smaller on windows <= 65536, 10% of large windows; other values exact
mid_turn_enabled = true
auto_continue = true
remote_enabled = true
remote_endpoint = "inherit"
remote_streaming_v2_enabled = true
v2_retained_message_budget = 64000
model_thresholds_enabled = true
async_enabled = true
idle_enabled = false
idle_threshold_tokens = 200000
idle_timeout_seconds = 300
handoff_save_to_disk = false
supersede_reads = false
drop_useless = false
experimental_context_management = false
summary_instructions = "inherit"

[compaction.model_thresholds]
# "provider/model" = "80%"   # exact or longest trailing-* selector
# "provider/model*" = "f120000" # fixed tokens; bare number is a scaled model-policy base
# "provider/model" = "inherit" # clear this exact lower-layer entry

[compaction.agent_threshold_overrides]
# "reviewer" = 90000        # exact named agent; bare numbers are fixed here

[compaction.promotion]
enabled = false # switch to a larger-window model before compacting or retrying an overflow
[compaction.promotion.targets]
# default = ["@long"]  # keys: default | provider/model | provider/*; see docs/model-routing.md

[compaction.native_models]
# Empty (default): first-party Anthropic routes use native compaction where the model documents it.
# Any entry makes the map authoritative for every route.
# "provider/model" = "responses-v2" # explicitly declared compatible endpoint/model
# Other values: responses-v1, responses-v1-v2, anthropic, none

[compaction.snapcompact]
shape = "auto" # model-aware preset; wire family is the fallback
system_prompt = "none" # none | agents-md | all; protected instructions remain outside
tool_results = true
overlay = false # opt-in: one distinct 50%-opacity color layer per compaction
# frame_size = 1568 # override auto size (64..2576); explicit shapes keep their native default
# max_edge = 1568 # optional cap for a host that resizes images (64..2576)
image_detail = "auto" # auto | high | original; high for older/unknown routes

[compaction.snapcompact_models]
# "provider/model" = { kind = "fixed", tokens = 4096 }
# Alternatives: { kind = "pixel_ceiling" },
# { kind = "patches", patch_size = 32, tokens_per_patch = 1, base_tokens = 0 },
# { kind = "area", pixels_per_token = 750, base_tokens = 0 }
```

Native compaction requires an explicit compatible route declaration, or a first-party Anthropic
route whose model documents on-demand compaction while `native_models` is empty; protocol selection
alone is not evidence that an endpoint supports it. A custom summary endpoint resolves credentials for its
own URL. Image archives use actual bundled fonts, PNG dimensions and declared model billing;
unknown billing uses a conservative pixel ceiling, which never comes out smaller than the text it
replaces, so automatic method selection skips Snapcompact for a model without a
`snapcompact_models` entry; `/compact snapcompact` or `strategy = "snapcompact"` still tries it. All 17 font/
layout variants are selectable in settings. Characters a shape cannot draw (no bitmap or Silver ink,
including Arabic in every bundled font, controls and bidi/format marks) are rendered as exact JSON
`\uXXXX` escapes (surrogate pairs above U+FFFF), with literal backslashes doubled to distinguish
existing escapes. Decode that rendering layer before interpreting transcript JSON. The durable
source keeps the original characters; escaped text consumes normal cell and frame budget, and
overflow fails instead of truncating. Opaque native payloads and non-replayable image formats
still produce errors, not silent source loss.

Auto selects black-ink layouts by model: **11on16-bw** (natural 8×13 glyphs, 11px
advance, 16px row pitch) for Claude; **8on22-bw** (8px advance, 22px pitch) for
Gemini, GPT/Codex and Kimi; **8on16-bw** for GLM. Known model identities take
precedence over the gateway's wire family. Unknown models fall back to 11on16-bw
on Anthropic-family wires and 8on22-bw elsewhere. Opus 4.7+ and Fable/Mythos use
1932px-wide frames; Gemini uses 2048px; other lines use 1568px. Frame heights hug
the rendered rows, with a 64px floor. Explicit shapes retain their original size
(2576px for 5x8, 1568px otherwise); `frame_size` overrides either choice and
`max_edge` caps it without rescaling glyphs. Set the cap in a route/model override
when a gateway downsizes images; Dial does not infer host image limits.

`image_detail = "auto"` uses `original` for GPT 5.4+ on OpenAI-family wires and
`high` otherwise, including older GPT models and unknown compatible endpoints.
Explicit `high` always applies to new text frames; `original` still requires
the supported reading-route tier above, not merely a configured override.
Generated `original` hints are clamped to `high` with a notice in outbound request
copies on unsupported reading routes (including after a model switch); retained
pixels and source records are not changed. The same resolved geometry/hint applies
to new archive frames and clean layer views. Source PNGs remain at high detail;
changing a preset does not rewrite old layers or reflow their retained masks.
Size bounds apply to newly rasterized text, not preserved source PNGs or stored
masks. A mixed-generation overlay keeps the largest retained page dimensions
instead of resizing old glyphs to a new preset.

Dial uses the bundled X.org bitmap fonts and Silver font. Layout alone does not
establish efficiency or recall. Dial keeps exact-source serialization, checks
that the full next request fits without truncation and estimates image billing
conservatively. No model-name-based billing discount is applied; use
`snapcompact_models` only for a measured route's image-tokenization rule.
`cargo run --locked --example snapcompact_demo` writes synthetic native-renderer
previews to `scratch/snapcompact-tuned-preview/`; it makes no model requests.

With `overlay = true`, each Snapcompact generation draws a different colored text layer at
the same page coordinates over earlier generations, using 50% opacity. Layers are retained
separately with their exact sources; the composite is not an invertible encoding, and software
recovery never guesses text from blended pixels. Overlapping ink from later layers progressively
obscures earlier colors. Existing compaction methods and defaults do not change. Turning the flag
off does not discard layers already present in a session. In layered mode, `tool_results = false`
replaces visual tool-result bodies with explicit omission markers; exact records remain available
through software recovery. Original PNGs are also retained with the exact source records, so
layer metadata and separately attached source images both consume bounded storage.

The `memory` session action exposes `view:"layers"` for the current session (or a child's
own private journal). Call `memory` with `action:"session", view:"layers", query:""` to list
layers, select `layer:<id>` to recover one, or supply terms for matching and explicitly linked
records. `format:"text"` is the default exact-text path; `format:"image"` generates a clean view
from preserved source, not from the composite. Results are bounded and include continuation
information; follow that information rather than treating a page as the entire archive. Only
the two latest successful views remain expanded in model-facing requests. Earlier tool results
and source layers remain in the canonical journal. Overlay recovery alone does not grant raw
history. Layered compaction refuses if the active tool set withholds layer recovery. Archive
size, image/frame and prompt-budget limits fail closed rather than silently dropping a generation.

Overlay readability, model recall and token savings have not been established by a blind
provider/model benchmark. Colors are a visual presentation, not a reliable bit channel.

Async maintenance owns a frozen snapshot and independent cancellation. Only the current owner
may claim a still-valid prefix; changed branches/models/configuration invalidate it. Accepted
provider usage remains charged even when the result is discarded. Idle maintenance is opt-in,
requires real inactivity without pending user/tool/child/background work, and does not restart
completed tasks. Local compute follows foreground lease ownership rather than duplicating a model.
Experimental context management exposes branch-owned `context_notes` and explicitly requested
`new_context`; notes are untrusted data, and a reset is acknowledged only after paired tool results,
protected-state budget validation and durable journal commit. Rollover needs both notebook tools
and permission for `memory` session recovery with `history:true`. A stable compact offer reserves
room for eligible recovery tools before adding optional schemas. Restrictions still apply; disabling a required tool does not
silently substitute a summary or reset.
Reset outcomes identify `kind = "new_context"` with no compaction method and genuine archive
evidence. Child notebooks and archives are owned private task sessions, never the parent's session.

Handoffs commit within the same session. With `handoff_save_to_disk = true`, the authentic
summary also receives a private `artifact://` URI. Export errors and post-commit
`journal_warning` fields describe an already-applied operation, not a rollback or invitation
to retry. Notes-mode idle pressure produces guidance; it never silently resets context.

Bundled image-archive renderer/font notices are in `crates/dial-agent/src/agent/compact/snapcompact/fonts/` and `THIRD_PARTY_NOTICES`:
public-domain bitmap fonts, Unscii CC0 and Silver by Poppy Works/Wolfgang Wozniak under CC BY 4.0.

## Experimental reasoning strategies

Open `/settings` → Experimental → Reasoning → **Reasoning strategy** to select an advisory
workflow preset. The frontier-inspired choices are Dial interpretations of public guidance and
research, not vendor modes, model identities, or replicas of private reasoning. They work with
any configured backend: selecting a GPT-inspired preset does not select a GPT model. No preset
edits or exposes private chain of thought, changes weights, or changes provider thinking/effort
controls. **Default (unchanged)** adds no guidance. Existing saved strategy values keep their meaning.

| Strategy | Approach |
|---|---|
| GPT-inspired: Goal directed | Work directly toward explicit goals, constraints and observable success criteria; avoid unnecessary process. |
| Claude-inspired: Grounded | Inspect relevant source context, ground claims in evidence, and keep implementation and verification focused. |
| Gemini-inspired: Synthesis | Combine relevant context and examples, resolve bounded subproblems, and reconcile their results in the requested format. |
| DeepSeek-inspired: Cross-check | Develop a candidate solution and make one bounded check of its decisive claim; report evidence limits. |
| Evidence first | Establish observations and distinguish them from assumptions before acting. |
| Hypothesis driven | Use a bounded hypothesis and a discriminating check to resolve uncertainty. |
| Plan then act | Establish a proportionate plan before implementation and adapt to results. |
| Decompose | Divide a complex task into coherent parts and verify their integration. |
| Compare alternatives | Compare a small number of viable approaches against the task's constraints. |
| Critique and refine | Review a candidate approach for concrete flaws before finalizing it. |
| Verification first | Decide what evidence would demonstrate the requested outcome before changing it. |
| Minimal change | Prefer the smallest complete change at the existing owner, not a partial fix. |

The public sources behind these interpretations are [OpenAI's reasoning best practices](https://developers.openai.com/api/docs/guides/reasoning-best-practices)
(direct prompts, goals and constraints), [Anthropic's prompting guidance](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/claude-prompting-best-practices)
(context and grounded responses), [Google's prompt design strategies](https://ai.google.dev/gemini-api/docs/prompting-strategies)
(context, examples and output requirements), and [DeepSeek-R1's model summary](https://github.com/deepseek-ai/DeepSeek-R1#2-model-summary)
(self-verification and reflection). These are bounded workflow adaptations, not copies of each
vendor's full prompting recipe: they do not inject thinking tags, require reasoning transcripts,
change sampling settings, or require multiple model samples. DeepSeek's research describes
trained model behavior; this prompt preset does not reproduce that training or its measured results.

The same bounded guidance is used by built-in main-agent prompts (full, lean and concise)
and new or resumed workers. A setting saved during a turn applies after that turn; existing
live workers retain their launch configuration. Main-agent custom replacement prompts and
system-prompt templates opt out, and hermetic agent runs retain their unchanged prompt.
All presets remain subordinate to user scope, role boundaries, approvals, tool availability,
budgets and verification requirements. They do not force extra model calls or disclose private
reasoning; user-facing output should remain concise findings and supporting evidence.

The setting can also be persisted through the ordinary configuration path:

```toml
[experimental]
reasoning_strategy = "evidence_first"
```

Other stored values are `default`, `hypothesis_driven`, `plan_then_act`, `decompose`,
`compare_alternatives`, `critique_and_refine`, `verification_first` and `minimal_change`.
Presets are experimental guidance, not a guarantee that a model follows the approach or that
reasoning quality, latency or token cost improves. Compare outcomes on representative tasks.

## Live task and phase policy

Dial now selects request controls between model steps, without a classifier model call, training,
or a compute lease of its own. `/policy` shows the last effective request settings, the reason for
selection and bounded recent request metrics; it also works while the agent is busy. Open
`/settings` → Model → Adaptive policy for controls. CLI inspection and previews load no model:

```sh
dial policy
dial policy "Investigate why the build fails" --json
```

A CLI preview uses the configured baseline; an active session may use a different evaluated harness
version. The live session report is the record of what that session requested, not confirmation
that the backend enforced it. Unset numeric overrides are labelled `unset`, rather than claiming
a measured server default or proving a field was absent from the wire request. Sampling selection
and server enforcement are labelled separately; capability-unverified sampling stays unverified.

Initial phase comes from the task. Observed source reads select investigation, successful edits
select editing, recognized checks select verification, and errors or reasoning interceptions select
recovery. Design/alternatives requests start in exploration. Control calls do not clear recovery.
A recognized check is an observed execution event, not proof that the whole task is correct.
Later reads after an edit remain focused on implementation. New turns reset phase detection.
Pin a phase to override this heuristic. Settings saved during a running turn apply after that turn;
phase selection itself changes at each request boundary.

By default, phase-specific pre-action time limits are enabled; output-budget adaptation and **phase sampling are off**.
Explicit model-profile output/temperature/top-p/thinking/effort overrides win. Reasoning-model output
budgets are preserved, and supported unpinned reasoning effort can adapt only within the exact
model's declared capability list. Existing reasoning and retry guards remain authoritative.
Truncated output retries escape the phase token cap; partial tool calls still cannot execute.
Editing keeps the baseline output budget. Task evidence packet size can shrink for verification or
recovery, while cached source messages and tool permissions remain unchanged.

Enable Experimental phase sampling to try configurable temperature presets and top-p choices:

| Phase | Default temperature | Default top-p | Output limit |
|---|---:|---:|---|
| Investigation | 0.20 | 0.95 | min(baseline, 2048) |
| Editing | 0.15 | 0.90 | baseline |
| Verification | 0.05 | 0.80 | min(baseline, 1536) |
| Recovery | 0.10 | 0.90 | min(baseline, 2048); expanded during length recovery |
| Exploration | 0.50 | 1.00 | min(baseline, 4096) |

These are experimental operator-enabled presets, not measured optimal values. Unknown endpoint
capabilities keep their previous request behavior; MLX uses Dial's supported request controls.
Pin baseline sampling to preserve the baseline temperature/top-p regardless of phase. Explicit
model-profile sampler values remain pinned individually even when experimental sampling is enabled.
A one-request profile is consumed at the request boundary, including failed requests; retries keep
the same profile, and auxiliary calls cannot inherit it. No server restart or cache flush is needed
for these request controls. Activation steering remains a separate fixed server profile.

```toml
[adaptive]
enabled = true
sampling = false
reasoning = true
output_limits = true
pin_sampling = false
phase = "auto"
editing_temperature = 0.15
investigation_tokens = 2048
verification_tokens = 1536
```

Policy history stores settings and observed execution/token/latency metrics, not new training labels
or permission grants. It never promotes sampler settings from self-reported success. Existing task
routes between evaluated harness versions remain scoped to their admission records. Auxiliary roles
and sealed harness evaluations retain their existing request controls. To measure sampler changes,
compare pinned model-profile configurations on held-out coding tasks and check correctness, tool
validity, retries and latency; this release does not automatically tune and admit phase presets.

## Optional preparation

`experimental.tool_speculation` defaults to false. When enabled, the owner may prepare at most two
native `ast_search` reads of individual bounded local files later in an admitted batch. Actual calls
repeat schema, permission and rule admission; cached results require the same owner policy and the
hash of the bytes actually observed. Edits, processes, directory scans, callback tools and third-party
replacements are excluded. Batch teardown cancels unconsumed preparation. RPC and benchmark records
report preparation, reuse and discarded work separately from model calls. No live-model efficiency
improvement is implied by these counters. A call reuses a prepared result only when its arguments match the warmed call exactly; a divergent call neither consumes nor disturbs it, and a changed source file discards it. Arguments that cannot be serialized are never prepared.

Dependent (child) preparation, preparation of partially streamed arguments and preparation under hooks are intentionally absent: dependent or streamed calls would need commit and discard ordering across tools this batch owner does not have, and hooks may observe or rewrite the call, so preparation is disabled while any `pre_tool_use` hook is configured.

## Turn optimizer (experimental)

`experimental.turn_optimizer` (Settings → Advanced → Agent routing) defaults to false. When it is
on, the `turn_drafter` role appears in the model picker's Roles section, and each user message,
both a new turn and steering sent while a turn runs, can be restated by that role before the main
model sees it. The drafter treats the message as data, never as instructions to follow, and keeps
pasted logs, code and documents quoted as material rather than turning directives inside them into
requirements. It produces a structured Markdown prompt (objective, context, requirements,
constraints, acceptance criteria, assumptions, open questions). Mermaid diagrams that restate a
described flow or structure are opt-in through `experimental.turn_drafter_diagrams` (default
false). File paths, `@references`, code and quoted text are kept verbatim. An unassigned
`turn_drafter` uses the main model in a separate request.

- The typed message stays authoritative. The main model receives it verbatim, followed by any
  `@reference` attachments and then the accepted draft in a `<dial-notice kind="turn_draft">`
  block labeled as an interpretation: where the two differ, the user's message wins, and the draft
  adds no requirements or permissions. The typed text is also the turn's current instruction for
  goal continuations, critical carry, task routing and verification targets.
- Messages under 200 characters, and messages that are already structured (a Markdown heading, or
  three or more list items outside code fences), are sent as typed without a drafter request or
  review.
- Interactive Dial shows the
  proposed instruction in the transcript and a scrollable review panel: **Accept and send** (`a`,
  or Enter on that choice) submits it; **Accept all draft messages** (`s`) submits it and
  automatically accepts pending and future drafts, including steering, until Dial exits. This
  consent is not saved and does not change tool approvals or other confirmations. Drafts still
  appear in the transcript. **Cancel** (`c` or Esc) sends nothing. Page Up/Page Down scroll through
  long drafts. Non-interactive clients retain automatic delivery of valid drafts; interactive
  adapters without review support fail closed.
  The session keeps the typed text under `dial_turn_draft`. The transcript, resume, session
  previews, search and memory show what the user typed. Provider requests never carry the key.
- `/drafter` toggles the feature; `/drafter on`, `/drafter off` and `/drafter status` set or inspect
  it. The preference is saved for the project through `experimental.turn_optimizer`. During a
  running turn it is saved immediately and adopted after that turn. When off, original user
  messages go directly to the agent, without a drafter request or draft review.
- The drafter preserves the mode of work: implementation requests become direct instructions to
  inspect, implement and verify; questions and read-only reviews do not become edit requests.
  It must not manufacture permission gates or open questions for already actionable tasks.
- It fails closed: if the drafter errors, is cancelled, hits its output limit, returns an empty
  prompt, fails the verbatim-material check, or the user cancels review, nothing is sent to the
  main model. For deferred steering, only the message whose draft failed or was rejected in
  review is lost (the error says so); later steering stays queued and is drafted before the next
  message. An interrupt also drops the steering queued behind it.
- Before review, a deterministic check requires explicit code/quoted spans, path-like tokens,
  `@references` and numeric tokens from the typed message to remain in the draft. The check
  does not echo missing text in errors, make another model request, or send raw text as a fallback.
  It checks presence, not semantic equivalence: changed negation, reordered constraints and added
  requirements still need human review. Unquoted commands and arbitrary identifiers are not
  comprehensively recognized. This is a correctness guard, not evidence of improved model quality.
- Steering is drafted at the next step boundary, because the main stream holds the model connection
  while it generates. Codex live mid-stream steering is therefore not used while the optimizer is
  on, and steering takes the local replan path. Steering left over from an interrupted turn is
  drafted before the next turn's message.
- Messages the harness writes itself (goal-mode continuation and budget prompts) and sealed
  evaluation agents are not drafted.

Each draft is an extra model request per drafted message, so it adds latency and cost.

## Request preparation and tool concurrency

`task.max_concurrency` remains the worker-branch admission budget (1..=64). It also sets the
parallel read window for ordinary and streamed tool calls; dependency-aware native-call waves
retain their separate ceiling of 32. These are tool-call windows, not additional worker pools.
The policy is centralized in `TaskConfig::parallel_read_limit` and `dependency_wave_limit`;
validated configurations retain their previous scheduling limits.

Request-prefix telemetry hashes the final provider-neutral request after hooks. Serialization
uses request-local reusable scratch space and fixed-size hashes; the tracker retains no message
contents. Historical messages are measured afresh because projection, compaction and hooks can
rewrite them. The ignored `request_prefix_preparation_benchmark` provides an offline long-context
microbenchmark; it is not a provider-cache or end-to-end latency benchmark.
