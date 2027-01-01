# Requirement-aware evidence

Dial can map **declared requirements to observed verification**, without interpreting an English completion claim as proof. This is opt-in operator configuration; ordinary answers still need no checklist.

For requests that ask for every qualifying result, Dial's built-in guidance asks the model to enumerate candidates systematically and check for omissions unless [`habits.exhaustive_checks`](agent-loop.md#working-habits) is off. This guidance does not replace an independent completeness test.

In unattended runs, Dial can defer completion once when the only passing check compares a file's contents against a short value the run itself printed earlier. The follow-up asks for independent evidence, such as comparing the saved output with a separately enumerated result set. This heuristic does not certify completeness.

Automatic verification counts checks that did not start separately from executions that
failed. Refused launches are not evidence of a code failure. A skipped check still leaves a
verification obligation. Completion receipts distinguish the observed result from its
current relevance after later changes.

A check counts only when it is declared, and its exit status decides. Declare one with foreground
shell `check:true`, a configured command, `verify`, or `dial.check` with the relevant read in Eval.
Anything else, including an unmarked test runner or a bare assertion in an Eval cell, produces a
process result and no verification credit. Declaring a check does not bypass masking, freshness,
coverage or required verification rules. When the input was read and a check passed, an unattended
run gets a [result review](#result-review).
By default the model decides how to confirm its result, and an unattended run can finish without a
recorded check. The model's statement that it compared the result is accepted but earns no
verification credit. A latest check that failed and was not followed by a pass still blocks
completion, with one exception: a later check that exits 0 in a form that earns no credit
(`diff a b; rm tmp`, `pytest | tail -5`) lifts the block if its checks print their failures and the
output shows none. Dial then finishes without asking for a rerun and discloses that the pass was
not counted. Silent checks (`[[ … ]]`, `grep -q`), redirected output and `|| true` keep blocking. With `verification.completion_evidence = true`, Dial withholds completion without a
passing check, and asks once for a comparison with raw records if no check reads the inputs the
request names.
The former `verification.explicit_checks_only` setting is
now the only behavior and is dropped from saved configuration.

## Match the evidence to the claim

- **File contents:** Read the current saved file to verify what it says. For generated data, assert
  values against independently derived expectations. Pick inputs where plausible rules disagree:
  a swapped allocation can preserve shape and total. A read does not prove the application uses it.
  With Eval helpers, `await dial.contrast('split', 'shares.json', s => JSON.stringify(JSON.parse(s)) === '[7,3]', '[3,7]')`
  checks a saved 70:30 split of ten units and rejects an inverted split. Python uses the same
  arguments without `await`. Supply a pure boolean predicate and a same-format near miss. Both
  verdicts must be explicit; exceptions aren't rejections. This is one optional local `dial.check`,
  not independent proof of the chosen rule.
- **Shell checks:** Mark the command with `check:true` and make it fail on a mismatch, for example
  `grep -q '^ok$' result.txt`, `jq -e '.count == 4' result.json` or an inline script that raises.
  `console.assert` only logs, so it never fails a check. Preserve upstream failures too: `|| true`
  or a trailing display command can hide a failed check. `!` counts only before one plain `grep`,
  `rg`, `git grep` or `test` with its errors visible (`! grep -q TODO src/a.py`); like
  `if grep …; then exit 1; fi`, it also passes when the file is missing.
- **Live behavior:** Observe the real service response and check the status and fields that matter.
  An HTTP success alone does not prove the body or side effects are correct. To record a passing
  check, use a configured check or a foreground shell check that exits nonzero on a mismatch.
- **Appearance:** Inspect fresh pixels from the relevant running page or window. A build, source
  read, or DOM inspection does not establish appearance.

Report separately what was done, what was observed, and what was not verified. A read-only answer
does not need a test pass. Useful observations are not automatically passing check receipts and do
not replace explicitly required checks.

## Inspect the mapping before running checks

The agent can call `verify` with `{"plan": true}` to inspect the existing contract without
starting commands or changing settings. The result connects configured check names and commands,
the current focused selection, requirement IDs, working-state deliverable IDs, and visual targets.
It includes recorded evidence statuses at the current effect revision; it does **not** revalidate
external input freshness, record a pass, or establish that the declared checks cover the task.

The change-to-check view lists checkpoint-tracked paths (including skipped before-images),
Rust/Python verification boundaries where known, selection reasons, and related-test gaps.
A stale check's previous verdict and observation revision are separate fields, not a current
pass. This is not a working-tree diff or a symbol dependency graph. Fresh worker handoffs can
include a short parent-scope summary; it does not certify the worker checkout or its results.

For shell checks, Dial credits exit 0 only when bash's own rules guarantee that any failing
check would have made the script exit nonzero. It parses the command and tracks `set -e` and
`set -o pipefail` statement by statement. A pass counts when the final statement is the check;
when earlier checks stop the script on failure (`set -e`, `|| exit 1`, `|| { echo why; exit 1; }`,
`test X && exit 1`); when they record it in a variable (`check || fail=1`) that the script requires
to be 0 at the end (`[ $fail = 0 ]`, `exit $fail`); or when a trailing message follows such guarded
work. The variable must start at 0, never be reset, and not be set in a subshell. Upstream pipeline
stages that only read or filter text (`head -1 f | grep -qx …`) need no `pipefail`, because the
check sees empty input if they fail. A zero exit is not credited when a working upstream stage
runs without `pipefail`, when `|| true` / `|| echo` or `!` follows a check, when a check runs in
the background, when a later display follows unguarded work, or when an earlier check's failure
is ignored. It is also not credited when `set` appears only conditionally or in a subshell, or
when a pipe cannot be parsed. Plain sequencing of setup steps (`make; ./run_tests`) is
unaffected: the final check observes the result. A rejected run can still produce useful output,
and its note names the construct and a fix.

The latest 32 source-bound Eval checks in the turn are reported separately under
`artifact_local_checks`. The plan and completion evidence compare each source's current bytes
to its recorded SHA-256 and mark its freshness `current`, `stale`, or `unavailable`.
A matching digest means the same bytes were observed, not that the assertion ran again or that
its logic was correct. Editing another file does not invalidate this observation. Missing files
or lost read access leave freshness unknown. These receipts never satisfy a declared requirement.
Each receipt's `observation` gives the helper used and its outcome, such as example counts for
`dial.cases` or whether `dial.contrast` rejected the near miss. The cell reports these details; they
do not show that the expectations were independent.
After a validation command exits 127, a successful Eval cell may settle the missing-check reminder
for standalone artifacts: bind a passing assertion to **each** checkpointed changed file in that
cell, using its whole-file `dial.read` receipt. Dial rechecks those digests before completion. An
unbound assertion or a check of an unrelated file does not cover an edit. This does not turn Eval
into a passing shell test; disclose any intended consumer you could not run.
The same evidence is requested for newly created CSV/TSV, JSON/JSONL, regex, and shell/Python/JS
outputs without an applicable focused check, even when no shell command has failed.

The text preview shows up to 16 checks and requirements; structured check rows are capped at 64
with an explicit omitted count. Structured requirement coverage retains the configured mapping.
No declared requirements means `not_independently_assessed`, not successful coverage. Establish a
mapping with named `verification.commands` and `verification.requirements.<id>.checks` as below;
the plan never invents commands or writes operator configuration. Run a discovered check by name
with `verify {"targets": ["input-boundaries"]}`, or use ordinary focused verification after edits.
`plan: true` cannot be combined with execution arguments; omitted or false preserves normal runs.

Use the exact current check name when possible. A `cargo check: crates/example` label also
selects that package's manifest check after the automatic selection changes, provided the
manifest still exists inside the workspace. This does not replace a broader workspace gate.
For mixed edits, built-in Python syntax checks precede Cargo compilation. Reproductions and
registered helpers run before ordinary checks so their effects do not stale later results.
If a helper name is ambiguous, include `acceptance: ` or `repro: ` explicitly. Helper names
belong to the current turn; a missing registration cannot be recovered from its label alone.

## Declare checks and requirements

```toml
[verification]
automatic_checks = true
behavioral_checks = ["input-boundaries", "error-contract"]
# Optional: refuse completed outcomes when declared evidence is missing or stale.
# strict_requirements = true

[[verification.commands]]
name = "input-boundaries"
command = "python3 -m unittest tests.test_boundaries"
file_extensions = ["py"]

[[verification.commands]]
name = "error-contract"
command = "python3 -m unittest tests.test_errors"
file_extensions = ["py"]

[verification.requirements.input-domain]
checks = ["input-boundaries"]
# Optional: enforce this contract when this working-state deliverable is claimed satisfied.
deliverables = ["boundary-handling"]

# A change can accept the new input but break the existing error contract.
# Track that invariant separately on the same deliverable; one pass cannot cover both.
[verification.requirements.preserved-errors]
checks = ["error-contract"]
deliverables = ["boundary-handling"]

# Optional: needs current native rendered pixels delivered to a model request.
# [verification.requirements.appearance]
# visual = true
# visual_target = "url:http://localhost:3000/"
```

Requirements name unique configured checks, not arbitrary commands or model-authored prose. A requirement needs at least one check or a visual obligation. Up to 50 requirements and 16 checks per requirement are accepted; invalid, duplicate or ambiguous check references fail configuration validation. Optional `deliverables` lists up to 32 unique working-state deliverable IDs per requirement and requires verification enabled. `visual_target` requires `visual = true` and an exact native locator: `url:<canonical URL>`, `window:<native ID>` or `display:<native ID>`; ambiguous display selectors such as `active` or `all` are not exact targets. Legacy configurations default to no declaration.

When automatic verification is enabled, a declared check is selected regardless of its extension filter: requirements are obligations, not just changed-file hints. Normal check authorization, cancellation, deadlines and repair policy still apply. With automatic checks disabled, model-requested configured commands can supply the same evidence; no process is automatically started merely by declaring a requirement.

`completion_evidence.requirements` records each requirement, its check names/statuses, mapped
deliverable IDs, visual target/status, and the exact effect revision. Every mapped check must have
an observed passing result for the latest revision. Missing, stale, failed, cancelled, timed-out,
zero-test and environment/permission-unavailable results leave the requirement uncovered. A later
edit or uncheckpointed operation invalidates earlier evidence. Baselines cannot satisfy a later
revision.

A visual obligation needs native rendered browser or desktop pixels delivered in a subsequent
successful model request. Native capture receipts bind the actual image bytes and media type by
digest; a tool name, printed screenshot claim, DOM/source text, arbitrary image attachment or
pending capture does not suffice. With `visual_target`, the receipt must also match that exact
target at the current revision. Without it, any current native rendered capture can satisfy the
visual obligation, including one whose target identity is unknown. A URL/window/display locator
does not identify a build, prove that the latest code was served, or establish visual correctness.
Compound desktop runs discard captures invalidated by later or overlapping native mutations.
Eval retains capture receipts only from its final tool callback; a later callback clears earlier
receipts rather than assigning old pixels the compound call's final revision.

In an unattended turn that changed workspace or environment state, current native pixels of an
explicit `visual_target` can satisfy the general verification gate when every declared requirement
is observed. A capture without an exact declared target cannot substitute for a check at that gate.
This does not waive focused checks, standalone-artifact checks, or requested-run obligations;
the receipt still reports screenshots separately from checks.

Coverage is `declared_requirements_observed` only for this declared mapping. Open tasks still take
precedence as `open_obligations`. Undeclared requests remain `not_independently_assessed`. The report
does not claim that the contract covers the entire user request or that the tests are sufficient.
By default uncovered declarations remain an explicit evidence gap; `strict_requirements = true`
instead refuses completed settlement until every declared check and visual obligation has current
observed evidence. Independently of strict mode, a working-state deliverable claimed `satisfied`
must satisfy every requirement mapped to its ID: unrelated passing checks, arbitrary citations or
omitted `check:` references cannot bypass the mapping. Its controller acceptance is `observed`,
`needs_verification`, or `unassessed` when no contract maps to it, separately from the model's
claimed status. The mapping does not create a missing working-state deliverable or bypass the
existing human confirmation needed to remove/cancel one.

Both explicit `finish` and plain replies use these guards, with a final freshness check after
hooks. Missing/unavailable evidence produces an honest blocked or incomplete outcome, not
unbounded retries or a renderer permission grant. Strict mode requires verification enabled;
an empty contract creates no obligations.

Uncovered declarations also prevent positive behavioral outcome credit and successful executable
recipe capture/reuse credit, even when an unrelated behavioral check passed. Empty legacy
declarations retain the existing evidence rules; neither declarations nor summaries are new learning labels.

Executable-recipe reuse and isolated candidate verification use the same focused-check classifier:
only an observed completed process with exit code zero and no recognized zero-test report can pass.
Printed `[exit code: 0]` text is not process evidence. Cancellation, unknown effects, missing
completion and zero-test runs cannot earn success credit; clipped output without an available
complete artifact remains unverified. A wrapper's observed zero exit still does not prove that
every inner command succeeded, so verification commands must propagate inner failures.

## Model-registered helper diagnostics

`verify` acceptance helpers remain distinct from operator-declared requirements. They rerun
after an effect revision changes; an opaque shell operation can invalidate evidence even when
it was intended only to inspect files. A repeated identical failure is reported with a short
notice rather than another copy of the diagnostic. Each rerun still records its actual status,
process outcome and retained log reference, and still blocks successful completion. Changed
diagnostics, changed helper commands and failures after a passing run are reported in full again.
Explicit registration also reports the full diagnostic. Short notices do not reuse failed checks
or imply that unchanged diagnostics establish unchanged inputs.

An identical command cannot be registered as two different acceptance helpers. Rerun the
existing helper by name. A timeout is not evidence of a code defect. Inspect partial effects
and active jobs before retrying. For a cold build, an approved managed job can prepare the
build cache, but does not replace the original check. Rerun that check by name, not with
`failed` (which selects only code failures). For Cargo, use one positional test filter per
invocation or a shared module filter, and check which tests actually ran.

## Requested run targets

When the latest admitted user request starts with a run verb (`run`, `launch`, `start`, `execute`, `play`) and names an existing workspace path, completion needs an observed run of that path. Filler such as "please", "okay" or "can you" may come first. A verb followed by `by`, `with`, `on`, `a`, `review` or a gerund ("start by…", "start editing…", "launch a review of…") does not count. A path span is up to four words and must contain a `/` or a file extension, so `local testing/` resolves and plain prose does not. Questions, explanations and requests that only mention a path create no obligation. Autonomous, peer and hermetic turns create none either. A steering message that itself asks to run named paths replaces the obligation, keeping runs already observed for paths it still names; other steering keeps the open obligation. `verification.target_evidence = false` turns the rule off.

A run counts when it names the path: directly, by absolute path, from a `cwd` inside the directory, or by file name from the file's directory. Each `;`, `&&` or newline segment of a shell command is read separately. `cd DIR` moves the working directory for later segments. Redirection operands (`> file`, `>> file`) and segments led by a plain inspection or a file utility (`ls`, `cat`, `grep`, `printf`, `sed`, `cp`, `chmod` and similar) never count, so writing or editing the path is not a run of it. Driving a tracked job with `bg` `input`, `resize`, `close_stdin` or `kill` does not make its run stale. Only controller facts decide:

- **Foreground `bash`.** The observed `ProcessOutcome` and the shell's launch facts.
- **`bg start`.** Structured `job` data (`name`, `pid`, `terminal`) and any readiness observation. A readiness failure still reports the job, which stays observable.
- **`bg wait` or `bg output`.** The job's current process state, attributed to the effect epoch and source snapshot at which the job was launched, never refreshed by a later observation.

Printed output is never interpreted. Process evidence requires that the latest observed run names the requested path, is still running, reached readiness, or exited zero, and has no newer effect after launch. It also binds to the requested source identity captured before dispatch: completion rereads that identity, so an external edit invalidates evidence even without a controller edit epoch. Directory identities use the existing bounded, confined content manifest, including ignored/hidden members and directory membership. Missing, inaccessible, escaped or over-budget identities remain unknown, not fresh. Hook-rewritten launches without a bound source snapshot remain unverified. A checkpointed edit, opaque shell command or possibly modifying extension call also makes a prior launch stale. Observing an older job does not refresh its launch identity. A `bg start` whose state was never observed, a nonzero exit, a signal, timeout or cancellation cannot satisfy the obligation, with one exception: when the request asks why something fails without asking for a repair ("run X and tell me why it fails"), nothing was edited, and no untried terminal launch could change the result, a current failed run answers the request and is disclosed as a gap with the accepted answer. Directory argument matching remains lexical: passing a path inside that directory as an argument can count as a run, but cannot certify behavior.

Both plain success replies and `finish` (`completed` or `answered`) share the guard. If the model tries to finish before its first non-bookkeeping tool attempt and a launch tool is available, Dial uses the instruction's one completion reminder to ask it to run the named path or report a blocker. Dial never launches it automatically. A repeated claim, a missing launch capability or a run that was attempted but lacks satisfactory evidence still ends incomplete, retaining the candidate and the missing prerequisite. Explicit blockers need no successful run. The report states observed exit status and launch facts; permissions and turn budgets still apply.

`completion_evidence.requested_targets` records each path's status, launches, terminal launches, latest run and source freshness. Its `behavior` is always `not_assessed`, with `behavior_verified: false`. A run that stayed up or exited zero establishes process evidence only; neither it nor passing checks on a substitute target proves the requested application behavior. A program that exits zero without doing its work can satisfy the process obligation while behavior remains unverified.

## Recovery by cause

Parent and worker settlement share bounded, cause-specific advice. Typed policy/permission refusals call for respecting the boundary, not changing tools to bypass it. Timeouts and interruptions call for inspecting completed effects, not assuming rollback. Skipped operations remain unexecuted. Recognized selected-runner setup failures are kept separate from observed code/assertion failures; only the latter should drive application repair. Stale/unseen source failures call for a targeted fresh range, not a new repository inventory. Unknown effects still stop automatic continuation before any recovery advice can authorize a retry. Unclassified extension errors retain their diagnostic rather than receiving a guessed cause.

Controller retry-barrier refusals carry private typed provenance; matching text from a tool cannot
turn a permission denial into a correctable retry. Unknown effects retain explicit permission and
cancellation restrictions: inspection does not authorize crossing a boundary or resuming cancelled
work. On session recovery, an unterminated stream-journal frame is not a committed observation;
malformed interior frames are retained and prevent reclamation rather than silently losing evidence.

Recovery results can carry bounded `recovery_advisory` records alongside producer data. Each
record identifies the source call, evidence basis, required observation and capability state;
native launch suggestions include schema-validated arguments only when the recipient can use
the tool. Fixed worker allowlists never imply a parent loader. These records and their rendered
guidance are advisory, not retry authority, permission grants or an execution queue.

Configured checks with arbitrary names can declare the runner separately:

```toml
[verification.runners.input-boundaries]
program = "python3"
module = "unittest"
```

Declarations must name an existing unique configured check. Only completed launches with a literal matching runner and narrowly recognized missing program/module diagnostics are classified as environment-unavailable. Affirmative compiler, source-located diagnostic or assertion evidence can establish `code_failed`; a complete nonzero exit alone is `failed_unknown_cause`. Both remain failed checks, but an unknown cause does not authorize automatic application repair or earn reproduction credit: inspect bounded diagnostic/runner evidence to distinguish a source defect from a setup prerequisite, without weakening the acceptance criterion. Exact bounded diagnostics matching a nonbehavioral pre-edit code failure outside declared requirements remain disclosed without automatic unrelated repair, and such a failure no longer refuses completion; changed, absent or oversized diagnostics remain actionable. The pre-edit observation comes from the configured baseline under `automatic_checks`, or otherwise from the first run of that check before the instruction's first effect (never on a debugging request). Environment-unavailable, permission-denied and timed-out checks are likewise disclosed with an accepted answer unless the same check passed before the first effect; see [agent loop](agent-loop.md#completion-and-loop-gates). Requirement membership does not invent behavioral credit. Rust source compilation selects each owning package, including non-default members; manifests, lockfiles and shared root changes intentionally broaden to workspace checks.

The completion gate's evidence answer is taken after its own run. Every applicable check needs
current passing evidence or an explicitly supported disclosure; one passing check cannot hide a
different stale, unobserved or undisclosed failed check. The reminder names only the checks that
remain unverified. An earlier failure does not block once a later current pass or valid disclosure
supersedes it.

An applicable check that fails only in files modified concurrently outside the turn is disclosed
as `Unrelated`, not counted as a pass or sent for automatic repair. Dial needs complete diagnostics,
unambiguous local paths outside the turn's edit witnesses, and either a file modification during the
turn or a live peer claim for every error path. Mixed, unlocated or ambiguous errors still block.
This does not satisfy declared requirements, registered reproductions or required regression checks.

A run that names a file changed in this turn and fails with a parse or compile error located in
that file also refuses completion. Examples are a Python traceback frame `File "main.py", line 3`
followed by `SyntaxError`, or a compiler `main.c:3:5: error:`. The refusal holds until the file
changes or the same consumer runs it successfully: the same Eval language, or the same program
for `bash`. A different consumer passing does not discharge it. For example, `gcc` compiling a
polyglot file says nothing about its Python half. Runtime exceptions are not gated. If the file
cannot be fixed, finish as blocked and name the failure.

Focused Rust source checks explicitly select their owning package, including a root package
excluded by workspace `default-members`. Deleted declaration files still leave obligations to
inspect external callers. Changed JavaScript test files are selected directly, with literal Jest
paths rather than path regular expressions. Go checks use the nearest module, disable cached
results, and do not treat a run that matched no tests as passing behavioral evidence.

## Selective independent review

```toml
[verification.review]
enabled = true
min_changed_files = 4
sensitive_paths = ["src/auth", "crates/protocol"] # component prefixes, not globs
max_rounds = 1 # repair opportunities, 1..3
```

When `enabled` is unset, configured coach review remains selective for changed-file thresholds
(`min_changed_files`), sensitive prefixes, uncheckpointed effects, or a changed artifact while
operator-declared requirements lack current observed evidence. A change in a project with no
declared requirements is selected only by the first three. Its route must pass the escalation privacy gate
(loopback, or `escalation.allow_remote = true` for hosted). Without a usable coach, one
**in-context self-review** can accompany an already-needed request after the first produced
artifact. It asks which concrete requirement remains unverified and reuses current evidence;
it is skipped when declared coverage is current and no concrete gap is recorded. Artifact
detection includes checkpointed edits and files modified this turn after opaque shell commands
(bounded, ignore-aware modification-time scan). Up to three small produced files (4 KiB total)
and bounded declared requirement statuses accompany the reminder to avoid ceremonial rereads.
If no early reminder occurred, a completion-only self-review is requested only for a concrete
controller-observed gap: uncovered declarations, open obligations, or failed/stale/unavailable
check evidence. Missing English coverage alone is unassessed, not a reason for another model
request or a claim of success. Input identities are refreshed through the existing check owner
before deciding; no review creates or refreshes a passing check. Existing verification and
obligation gates still apply. `enabled = false` disables automatic review; `enabled = true`
explicitly requests independent coach review, retaining its prerequisites. Explicit launch
advisor flags retain their existing opt-in behavior.

Review is disabled in hermetic and plan mode and cannot expand the launch tool allowlist. The instruction-scoped allowance survives stop-hook continuations; the self-review spends it once. A new user instruction gets a fresh allowance. Coach refusals or malformed reviews are disclosed without automatic retries. `strict_requirements` stays off by default.

Independent review and the completion fallback receive a bounded proposed reply, recent evidence,
declared-check coverage and up to two **partial scoped checkpoint diffs**. The earlier reminder
reuses the conversation plus bounded current requirement evidence and produced artifact text.
Review checks request/artifact consistency, including whether corrected derived values reached
regenerated outputs, and asks for a brief final outcome/checks/gaps report. It does not run tools
or certify the full patch. Findings remain unverified suggestions; local executable checks are
authoritative, and unresolved findings stay disclosed. Self-review creates no passing evidence.
This is bounded judgment, not measured proof of better real-model outcomes.

## Result review

A model that misreads its input tends to repeat the mistake in its own check. When an unattended
run changes something, names readable record files (`csv`, `tsv`, `jsonl`, `ndjson`, `log`, `txt`)
and only its own checks have passed, Dial sends one extra request to the session's model before
delivering. The request has no tools and none of the conversation's reasoning. It contains:

- the user's request;
- the first five lines, and up to eight with the least common layouts, from each of up to six
  input files;
- the commands that ran and their output, clipped to the newest 40 KB.

Files that a permission rule denies or asks about are not sampled. If the review reports an error,
Dial sends the record and its counterexample back once and asks the agent to test them. The finding
counts as tested only when a fresh passing check (shell `check:true`, Eval `dial.check` or `verify`)
asserts on the flagged record itself, or uses both the flagged input and the saved result. Printing
either file, or checking them in separate commands, does not count. This shows that the comparison
ran, not that it was a good one. Otherwise the answer states the finding as untested. There is no
second review. A review that times out (120 seconds) or returns no verdict is skipped and recorded in
the session. A review never counts as a passing check. Completion evidence reports it as
`checks.result_review_status`: `not_run`, `skipped`, `no_finding`, `unresolved` or `tested`.

The review is also skipped when a passing shell check already recomputed the result another way. The
check must read every named input with `grep`, `awk` or inline Python and compare the values with the
saved result. Its patterns must share no literal text with the turn's other commands, and it may pick
fields by position (`$3`, `split()[2]`) only if they did not. Comparing a whole field with fixed
values (`$3 == "[ERROR]"`, `$3 ~ /^\[(ERROR|INFO)\]$/`) counts as a field read, not as shared text.
Splitting into lines, or at a visible separator such as `] `, is not the same as reading whitespace
fields. Shell functions that the check defines and calls are read too. Repeating a reading repeats
its mistake, so that still gets a review, as do checks Dial cannot read this way (script files and
Eval).

It is skipped when a project test or configured check passed, in attended, hermetic and plan-mode
runs, and past a deadline or cost cap. It is off by default and has its own setting, independent of
`verification.review`:

```toml
[verification]
result_review = true
```

## Quality review before finishing

```toml
[verification]
quality_review = true # off by default
```

With `quality_review` on, the first finished answer to a request that changed files (or ran shell
commands whose effects are not checkpointed) is held back once. The agent is then asked to review
its own work with its tools before delivering: render or open anything visual and inspect a fresh
screenshot, reread the changed code, run relevant tests, linters or type checks, fix material
problems, and report what it reviewed, what it changed and what remains unverified. The request
names up to 12 changed files.

The review happens at most once per user instruction, for both plain answers and `finish`, and
runs before any coach review. It is skipped for answers that changed nothing, in plan mode, in
hermetic runs and past a deadline or cost cap. It costs at least one extra model request. The
review is the model's own judgment: it creates no passing check evidence, and the completion
gates still apply to the reviewed answer. It is also available as **Review work quality before
finishing** under Verification in `/settings`.

## Tool discovery

Discovery keeps exact-name priority, eligible-catalog boundaries, deterministic ranking, bounded activation and abstention for unknown queries. Common singular/plural capability terms share lexical evidence (for example `symbol definition` can match `symbols definitions`). This is deliberately not a semantic router or proof of an optimal tool choice. Measure selection and composition on independently checked tasks using [tool-effectiveness.md](tool-effectiveness.md); using more tools is not the objective.

Catalog and discovery results include advisory `readiness` (`ready`, `missing_prerequisite`,
`approval_required`, `unsupported`, or `unknown`) and operation-specific prerequisites where
known. These are side-effect-free observations from configuration and owner-held metadata, not
service probes. Automatic routing defers known blockers. Explicit discovery preserves exact-name
priority and ranks readiness only after equal relevance; blocked exact names remain discoverable.
Unknown tools remain eligible, and explicit discovery/load does not hide tools merely for missing
prerequisites. Readiness grants no permission and provides no live-service proof.
