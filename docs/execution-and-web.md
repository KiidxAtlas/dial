# Execution and web tools

Native invocation identity is separate from the provider's tool-call ID, which may be empty for
callbacks. Process-local receipts keep mutation accounting independent of tool result JSON.
Each callback's committed paths are accounted before verification; the containing cell reports
those paths without advancing their mutation revision again. Verification failure leaves the
mutation applied. Unknown effects stop continuation and are never automatically replayed.
Receipts are not restored from JSON: existing durable runtime nodes remain recovery authority.
A successful native `eval` reset releases failures dependent on that language's old namespace;
a printed reset claim, a failed reset, or resetting another language does not. Reset never clears
the uncertain-effects stop.

Desktop calls share a 32-entry native request queue. A full queue returns `InputBusy` without
admitting the request. Waiting callers observe cancellation; explicit close has one two-second
budget for admission, acknowledgement and exit. Drop cancels and detaches without waiting.
Cancellation cannot forcibly stop a blocked platform API; process isolation remains the hard
termination boundary. A timeout does not prove that previously dispatched input had no effect.

## Background job controls

`/processes` (also `/bg`) lists the current session's background jobs. Enter or click a job
to inspect it. Pipe-based jobs show their retained output without consuming the `bg output` or
`bg wait` cursor. The view follows the newest output by default; arrows and Page Up/Page Down
scroll, Home shows the oldest retained rows, and End resumes following. Esc returns to the list.
Output older than the bounded capture ring may remain in the job's output artifact when
artifact capture is configured, subject to the artifact's own retention cap.

Only running PTY jobs accept keyboard input and paste. While attached to one, Esc and Ctrl+C
belong to the process; Ctrl+] detaches. Exited jobs and pipe-output views are read-only.
`bg wait` reports output-capture failures as errors even when the observed process has exited;
the exit status and capture diagnostic remain visible together.

`bash` also accepts `pty: true` as a convenience entry point into this same managed terminal
runner. It returns a `job` handle immediately; use its `name` with the controls above. It does
not create a second shell-session mechanism. Explicit `timeout` and `session` are incompatible
with this mode, and `shell.no_pty` remains enforced. See [interactive programs](shell.md#interactive-programs).

`bash` also takes an opt-in `idle_timeout` (seconds, at most the command's `timeout`) for foreground
commands. When the command prints nothing for that long, its process group is killed and the result
says `no output for Ns; process group killed by idle_timeout`; the outcome is a timeout. It measures
silence, not elapsed time, so a quiet command shorter than the limit is unaffected, and omitting it
leaves the wall-time `timeout` as the only limit. It is refused with `background`, `pty` or `session`.

The sandboxed `bash` PATH holds only trusted package bin directories (`/opt/homebrew/bin` and
`/usr/local/bin` when present), the Command Line Tools bin, and the system bins. The operator's
inherited `PATH` is never added to the sandbox.

Execution metadata separates the observation (`snapshot`, `wait`, `readiness`, `input`, or
`termination`, plus whether it was satisfied) from the child's exit code/signal. In particular,
successful `bg wait` observation of exit 3 does not mean the command succeeded. Output metadata
reports capture, retention, and presentation completeness independently. Byte totals count
observed bytes, not unread estimates; generated labels and omission markers are not original
output. Clipping or summarizing a model-facing result downgrades presentation only. Artifact
retention caps can remove the middle of a stream even when capture reached EOF.

At a tool-free yield or `finish completed`, the foreground harness waits for completion-blocking
background work without asking the model to poll. New input, cancellation and turn limits
remain responsive. Explicit `bg start` command services and, in attended sessions, commands
launched with `bash background: true` are not automatically awaited. For an earlier output
condition, use the existing `bg wait` `until` regex or approved readiness conditions;
ending a wait never establishes that the command passed. See
[event-driven continuation](agent-loop.md#event-driven-continuation).

`bg start` also accepts a structured `call` instead of `command` for explicitly supported finite
native tool operations. These jobs **are** completion-blocking, preserve structured results and
use cooperative cancellation. See [structured tool jobs](background-services.md#structured-tool-jobs)
for eligible operations, approvals, hooks and retention limits.

Log readiness observes new bytes with a wait-local cursor, separate from display and notification
readers. It preserves split UTF-8, terminal escapes and multiline regexes within a contiguous
256 KiB observation. If the display ring has already discarded unobserved bytes, or that observation
budget is exhausted, the wait reports incomplete readiness explicitly rather than silently missing
a banner or changing regex anchors by dropping its prefix. Narrow startup output or use approved
port readiness when more output is expected. Arbitrary regex matching still scans its bounded
observation on growth; this is not a measured matching-speed improvement.

## Persistent kernels and evaluation

The portable `dial` helpers work in Node, embedded JavaScript and Python. JavaScript calls use
`await`; Python calls are synchronous. In Python, `import dial` and `from dial import readText`
resolve to the same helpers unless the environment already provides a real `dial` module. All I/O
uses the normal admitted tools, approvals, confinement and execution records:

- `read(path)` returns exact UTF-8 content, byte count and SHA-256. `readText`, `readJson` and
  `readBytes` return decoded values. Data reads require one literal local path, limited to 1 MiB.
- `readLines(path, offset, limit)` pages a text file of any size by line (1-based `offset`, at
  most 1 MiB per page; `next_offset` continues and is null at the end), and `lines(path)` iterates
  every line (a generator in Python, an async iterator in JavaScript). These page session JSONL
  and logs that exceed the 1 MiB whole-file limit. The underlying call is
  `read {path, format: "text", offset, limit}`.
- Helpers are methods of `dial`, not globals: in Python an undefined bare helper such as
  `readText(...)` fails with a hint naming `dial.readText(...)`. Truncated cell output keeps its
  start and says how many characters were dropped.
- Embedded JavaScript has no Node modules except `require('fs')` and `require('path')`. Their `fs` calls go through the same governed tool callbacks, so `writeFileSync(path, data, {expectedSha256})` is the only explicit overwrite form and nothing is read implicitly.
- `writeText`/`writeJson` use the text editor transaction. They never read a file implicitly. Overwriting an existing file needs a whole-file `dial.read` of it in the session and `expectedSha256` (Python: `expected_sha256=`) set to that receipt's SHA-256; the write tool still checks the digest and approvals still apply. Without it, the refusal says what to read first. `writeBytes` stages a new binary file, limited to 1 MiB. Its parent must exist; it never overwrites an existing output or source.
- `run(command, options)` calls `bash`. Mark an acceptance command with `check: true`, preserve
  its failing exit status, and name the files it exercises in `check_paths`. A passing foreground
  command releases repeated-rewrite pressure only for those paths.
- `batch(entries)` calls `tool.batch` and raises on failed prerequisites before subsequent code
  runs. The error retains ordered `results`, including completed effects. Use `collect: true`
  (Python: `collect=True`) to inspect mixed outcomes. Existing `tool.batch` retains its collecting
  behavior. No batch rolls back completed work. Receipts include native status, effects, changed
  paths and process/output facts. Arbitrary batch failures never trigger replay; serial fallback
  requires an explicit `unsupported_batch` result with `executed: false`.
- `check(name, boolean)` records a local assertion and raises when false. To bind it to a saved
  file, pass the whole-file `dial.read` result for a literal workspace-relative path as its third argument. For example, in Python:
  `src = dial.read("result.json")`, then `dial.check("output type", type(json.loads(src["content"])) is list, src)`
  (after `import json`). The receipt names the file, its SHA-256 and the Eval backend that ran the
  assertion. Use the consumer the task requested: a Node receipt is not evidence about Python.
  A caught assertion failure is still a failure. Neither a receipt nor stdout proves coverage or
  replaces a registered acceptance check.
- `snapshot(paths)` retains exact artifacts for 1–16 source files and rechecks their hashes. The
  compact manifest omits content. Preserve the database/WAL/SHM set before recovery tools open it.
  Individual captures and a second hash pass are **not an atomic live-database snapshot**;
  quiesce its writer or use the database's consistency mechanism. Normal artifact retention applies.
- `fresh(receipt)` reopens an authorized source and compares its SHA-256. Recompute derived data
  after input changes. If execution loses its namespace, inspect prior effects before rebuilding.

Keep bulk data in the persistent namespace and print a concise result. Prove an algorithm on a
tiny independently expected case before generating a large implementation. For example:

```js
var source = await dial.read("input.json");
var rows = JSON.parse(source.content);
await dial.check("tiny sum", [1, 2, 3].reduce((a, b) => a + b, 0) === 6);
var total = rows.reduce((sum, row) => sum + row.amount, 0);
await dial.check("input unchanged", await dial.fresh(source));
await dial.writeJson("summary.json", { count: rows.length, total });
console.log({ count: rows.length, total });
```

Choose independent checks for the actual task; this illustrative sum does not establish that
arbitrary input records or every acceptance condition are correct.

### Reuse cases across cells

Use Eval for calculations and data processing, and Shell for external programs. Eval cells cannot
start processes, so `subprocess`, `os.system` and `child_process` fail; Dial tells the model this
in Eval's description.
Eval keeps variables between cells of the same language (Python or JavaScript).
Keep the examples and checker in one cell, then change only the candidate in later cells:

```python
import re
yes, no = ['id=0', 'id=42'], ['id=', 'id=42x', 'xid=1']
def test_id(pattern):
    return dial.cases('whole ID', lambda s: re.fullmatch(pattern, s) is not None, yes, no)

test_id(r'id=[0-9]+')  # 5
```

`dial.cases(name, predicate, yes, no[, source])` records one `dial.check` and returns the
number tested on success. Both groups must be nonempty lists (Python also accepts tuples).
Return a boolean, not a match object. A mismatch fails the cell with a count and up to five
zero-based positions, not input contents. Predicate exceptions propagate. In JavaScript use
`await dial.cases(...)`; async predicates run in order. To check a saved pattern, build the
predicate from a fresh `dial.read` result and pass that receipt as `source`. Otherwise the
check is local. Use the actual program for CLI behavior, not an Eval simulation.

### Counterexample search

`dial.search` and `dial.compare` look for an input that breaks a claim, instead of relying on the
handful of cases you thought of. Inputs come from `dial.gen` generators: `int(lo, hi)`,
`float(lo, hi)`, `string({alphabet, min, max})`, `array(gen, {min, max})`, `tuple(...gens)`,
`record({key: gen})`, `pick(values)`, `oneOf(...gens)`, `bool()` and `constant(value)`, plus
`.map(f)` and `.filter(keep)`. Edge cases (0, ±1, bounds, empty strings and arrays) are tried
first, then seeded random inputs that grow with the run index. A failing input is shrunk toward a
minimal one.

```js
// A property: returning false or throwing is a failure.
var r = await dial.search(xs => sorted(xs).length === xs.length, {gen: dial.gen.array(dial.gen.int())});
// Differential: a regex against a plain reference implementation.
var line = dial.gen.tuple(dial.gen.pick(["10.0.0.1"]), dial.gen.pick(["2024-01-02"]), dial.gen.bool())
  .map(([ip, date, swap]) => swap ? `${date} ${ip}` : `${ip} ${date}`);
var c = await dial.compare(s => (s.match(re) || [])[0] ?? null, reference, {gen: line});
// {passed:false, counterexample:"10.0.0.1 2024-01-02", failure:"Error: left null vs right \"2024-01-02\"", ...}
```

Options are `runs` (default 200), `seed` (default fixed, so results reproduce), `cases`
(explicit inputs tried first), `timeoutMs` (default 10 s) and, for `compare`, `equal(a, b)`.
In `compare`, both sides throwing counts as agreement. Python has the same names and is
synchronous: the generator is passed positionally and options as keywords
(`dial.compare(f, g, dial.gen.string(alphabet="ab"), runs=500)`, with `timeout` in seconds). A
pass is evidence over the inputs tried, not proof.

`dial.regression(invariant, examples, gen)` generates a replayable test in the current
eval session. Supply a pure boolean property, nonempty original examples and a generator
for meaningful variations. Search stops at the first failure and shrinks it. Replay tries
the examples, both the discovered and reduced failing inputs (if any), then generator
edges and seeded variations again. A timeout, exception or non-true verdict cannot pass.
Only replay calls `dial.check`; generation alone is not verification.

```python
# Keep the oracle unchanged while replacing the implementation under test.
normalize = lambda x: x
suite = dial.regression(lambda x: normalize(x) == abs(x), [3], dial.gen.int(-5, 5))
assert not suite['passed']
normalize = abs
suite['test']('magnitude')
```

In JS use `await dial.regression(invariant, examples, {gen})` and `await suite.test(name)`.
Use the search options for bounded sampling. Keep inputs immutable. For durable coverage,
put the uncovered case in the project's tests; the helper never writes files automatically.

The environment prompt reports whether the configured JavaScript and Python eval launchers
resolve before the model generates a helper. A `python3` launcher is reported as such; a bare `python` is reported as an unverified launcher, not as Python 3. Discovery reports a missing prerequisite when no python3 launcher resolves. These are executable-path observations: interpreter version, containment and
actual execution still need validation. Loading `eval` installs no interpreter; its status,
reset and cancel actions remain loadable without one. Release binaries prefer their pinned,
embedded Node runtime for the default `eval.node = "node"`; explicit Node 22+ executable
overrides remain supported outside the editable workspace. Unbundled source builds use host
Node when it resolves, otherwise Dial's embedded QuickJS engine (the default `embedded-js`
feature). Release builds also carry CPython and its standard library. With no project environment
or interpreter override, Python Eval uses that payload, even if the shell has no `python3`.
Source builds without a payload need a host Python 3.8+ for Python Eval. Ordinary Cargo builds
do not download Python, and Dial does not add a Python executable to the system `PATH`.

Whenever `bash` is offered, the environment prompt also lists which helper languages the shell
`PATH` provides (python3/python, node/bun/deno, perl, ruby, a C compiler, go, rustc, java) and
which are missing, whether or not `eval` is offered. It reports executable names found on `PATH`
when the prompt is built, not versions or what a sandbox later admits.

For an arbitrary foreground acceptance command, `bash` accepts `check: true`, for example
`{"command":"cmp -s expected.bin actual.bin","check":true}`. Its completed process verdict
is recorded as verification. Background/PTY launches do not qualify. Preserve failures instead
of masking them with `|| echo`, a trailing successful command or an unchecked pipeline. The
declaration does not establish that a command covers the requested behavior or infer a verdict
from printed words. Conventional test/build runners retain automatic recognition.
For example, when a consumer expects a list of strings, call that consumer on the saved file
and compare the returned list. Counting matches also passes for a list of tuples of the same
length. A substitute runtime tests only the behavior the runtimes share.

Eval defaults to **Python**. Choose **Settings → Tools → Eval code mode → Default eval language**
or set `default_language` under `[eval]` in `settings.toml`:

- `"python"` shows only Python (`py`). `dial.readJson(path)` and other Python helpers are synchronous; don't await them.
- `"javascript"` shows only JavaScript (`js`). Await I/O, for example `await dial.readJson(path)`.
- `"both"` shows both languages with separate state. Omitting the language selects Python.

The selection changes the agent's tool schema, launcher information and helper examples, not just
the suggested language. It isn't a security boundary. `status` and `reset` use the same default;
`cancel` without a language still targets both runtimes.
Dial rejects obvious opening syntax mismatches before execution and never retries a cell in
another runtime. Choosing Python does not install it. Use the requested consumer for verification.

Each language keeps its own namespace between successful cells. Recorded `kernel` calls from earlier sessions replay as `eval` Python cells. Interrupting a running Python cell first sends SIGINT; an interrupt that does not unwind within five seconds escalates to terminating the kernel. Failed transport, cancellation and timeout paths discard the namespace. Effects already performed remain; loss of the final cell result is recorded as uncertain. Python interpreters may be selected from the project virtual environment (`.venv`/`VIRTUAL_ENV`) or conda environment when configured/approved, but execution remains subject to the mandatory process-creation fence. The cell deadline pauses while a tool callback requested by the cell is running, so callback time is not charged to the cell.

Prefer installed utilities, standard libraries and installed project packages. Dial warns when a
piped install may hide failure and suggests alternatives on repeated attempts. Confirm availability
in the consuming runtime; a successful output filter doesn't prove installation.
In Python, `import importlib.util; importlib.util.find_spec('pkg')` checks whether the kernel
can locate a top-level module. In Node, use `await import('pkg')` from the workspace root;
reserve `node:` for built-ins. For a nested CommonJS dependency, use
`(await import('node:module')).createRequire(path.resolve('app/package.json'))('pkg')`.
Imports persist across cells. Dial does not install missing packages on import.

Python tool callbacks are synchronous: `tool.write({'path': path, 'content': content})`,
`tool.write(path=path, content=content)` and `tool.call('write', {...})` share the same
controller authorization, validation and effect recording. The shorthand accepts either one
argument dictionary or keyword arguments, not both. Result dictionaries also tolerate `await`
for compatibility: `await tool.write({...})` returns the same completed receipt. The callback
still executes synchronously, and awaiting its result again never repeats the call or makes it
concurrent. Denials and failures still raise `ToolError`. JavaScript uses
`await tool.write({path, content})`. For generated data/report files, serialize computed values
and invoke the write callback in the producing cell, then validate the delivered file as needed,
instead of printing data for the model to transcribe into a later write. Source/config changes
still use the dedicated write/edit tools; callback syntax grants no additional access.

Eval automatically summarizes workspace paths from successful exact or paged `read` callbacks
and controller-recorded file changes, including in `tool.batch`. It shows at most three short
paths per kind and caps tracking at 64 distinct paths per kind. This is not a full file access
log: native interpreter I/O (such as Python `open()`) is not tracked by this receipt.

For many lookups whose results you only need to aggregate or filter, use one cell.
`tool.batch([{name, args}, ...])` (JavaScript and Python) returns the results in entry order, each
a `{is_error, text, data}` object (a failed entry does not throw). In Python the entries are
dictionaries (`tool.batch([{"name": "read", "args": {"path": "a.txt"}}])`) and the result list,
like other callback receipts, also tolerates `await`. Consecutive entries that are offered,
hook-free, read-only calls (`read`, `grep`, `glob`, safe `bash` inspections and the like) run
together on the parent controller through the ordinary parallel-read group, with one journal
flush before and one after each group. Any other entry is an ordinary serial callback with its own
validation and approval, and it closes the read group before it; reads after it form a new group
once it has settled. A single read between two serial entries is an ordinary callback too.
Results keep entry order. Each entry counts against the cell's callback limit. Worker cells
group batches the same way through the worker's own parallel-read path: a run of entries joins a
group when each is an offered, hook-free read that the worker's approver authorizes and portable
rules admit; other entries run one at a time as ordinary worker callbacks. Steering that arrives during a
worker batch stays queued for the worker's next boundary. A controller without batch support
refuses the reserved callback, and the driver then runs the entries one by one. A single read-only
callback is journaled with its result (one flush) rather than before and after.

For generated artifacts, keep the computation, serialization, approved write and validation
in one **foreground** cell (`background: false` keeps callbacks available). Carry computed
values directly from original files into the serializer; do not copy source rows or printed
numbers into a later cell. For example, for a `values.csv` input with `status,value` columns
and integer values, a Python cell can filter paid rows and produce a small JSON artifact:

```python
import csv
import io
import json
from pathlib import Path

source = Path("values.csv")
original = source.read_bytes()
rows = list(csv.DictReader(io.StringIO(original.decode("utf-8"))))
paid = [row for row in rows if row["status"] == "paid"]
computed = {"count": len(paid), "total": sum(int(row["value"]) for row in paid)}
path = "summary.json"
tool.write({"path": path, "content": json.dumps(computed)})
saved = json.loads(Path(path).read_text())
assert saved == computed
assert set(saved) == {"count", "total"}
assert isinstance(saved["count"], int) and isinstance(saved["total"], int)
assert source.read_bytes() == original
print("validated paid totals")
```

Choose assertions for the actual task: CSV headers and row counts, required periods/keys,
types, totals and boundary cases, as appropriate. Equality to the computed object checks
delivery, not whether the computation itself is correct. Reading the saved file inside the
same cell is useful validation; a later model round that merely displays an already checked
file is not. A failed assertion leaves an already completed write in place and must be reported;
do not replay the write just because validation failed. Callback denials still stop the cell.
The printed summary is not controller-recorded check evidence. Use owning configured checks
for that evidence; neither a successful write receipt nor arbitrary assertion text establishes
semantic correctness. If original inputs changed, reread and recompute instead of reusing stale
namespace variables.

Before processing unfamiliar inputs, inspect a small bounded sample sufficient to establish
their format; expand only for a concrete unanswered question. Print a short validation summary
rather than entire datasets. These are workflow preferences, not hard tool-call limits or
permission exemptions. Source/config edits retain their dedicated tools and owning checks.

### Backgrounding `eval` cells and named `bash` sessions

An `eval` cell moves to the background when it is still running at the same handoff threshold as `bash`: 60 seconds in interactive sessions by default, or `[shell] auto_background_secs` when set. The threshold is measured from the start of the cell, including runtime startup. `background: true` starts the cell in the background at once; `background: false` keeps it in the foreground unless it [looks stuck](background-services.md#stuck-jobs). `title` (at most 256 bytes) labels the job.

A moved cell is a `bg` job: read it with `output`, wait for it with `wait`, or stop it with `kill`, and it appears in `list`. Its runtime stays busy until the cell finishes; a foreground `eval` on the same runtime is refused with `runtime busy in background job <id>`. Host tool callbacks from a moved cell are refused with "this cell was moved to the background; host tool calls are unavailable there — rerun with `background:false` to keep it in the foreground". Killing the job stops the cell and discards its namespace.

If the background table already holds its maximum of running processes, a cell that would move stays in the foreground and its result starts with `backgrounding unavailable: <reason>; the cell stayed in the foreground`. A `background: true` request is served the same way, so check the job list when you need the cell detached.

A `bash` command that names a session (`session`) may move to the background under the same threshold. While the job runs, the session name is busy: a foreground command for it is refused with `session busy in background job <id>; wait or kill it`. When the job exits cleanly, the shell state it published (working directory and exported variables) is applied on the session's next use. A failed, timed-out, or killed job discards the session state, and killing a job releases the name.


`eval` supports Python and JavaScript on macOS and on Linux x86_64/aarch64. Linux requires a real
kernel seccomp probe: `no_new_privs`, denial of process fork/vfork and non-thread clones, forced
`clone3` fallback to checked thread creation, and denial of session/process-group changes. The
mandatory fence remains active with filesystem sandboxing explicitly off. With sandboxing enabled,
Bubblewrap still supplies filesystem/network containment; it applies the fence after its own
namespace setup. A trusted network bridge fences the final interpreter rather than its own startup.
Missing kernel support or failed installation refuses execution; there is no uncontained fallback.
On Windows, Python and JavaScript kernels (Node or embedded QuickJS) launch through Dial's
native no-child-process mitigation. With `sandbox.mode = "dev"`, they also run at Low integrity;
`"off"` retains the process fence but runs with the user's normal filesystem/network privileges.
Windows cannot enforce `"strict"` or network isolation; see [Windows security](windows.md#security).
Discovery and `status` report platform support, not approval or interpreter availability.
Reset, cancel and status remain usable on unsupported platforms.

JavaScript eval uses the bundled Node runtime by default in release binaries, or the configured
operator-installed Node 22+ executable. Unbundled builds without a resolving Node use the
embedded QuickJS engine, which runs as a re-exec of `dial` (hidden worker argument) under
the same containment and fd-3 JSON protocol. Node uses its persistent REPL evaluator for lexical
declarations and top-level `await`; the embedded engine keeps lexical bindings across cells,
supports top-level `await` and ES built-ins including BigInt, and has no `require`, `process`,
`module` or other Node APIs. Its asynchronous completion value comes from rewriting a trailing
expression statement, so it can differ from Node in edge cases. In both runtimes a top-level
`const`, `let` or `class` declaration is rewritten to a reassignable binding before the cell runs,
so re-running an edited cell (or retrying one that threw after declaring a name) redefines the name
instead of failing with a redeclaration error; nested scopes, strings and comments are unchanged.
Under Node, assigning to a name that a builtin module also uses (`fs`, `path`, …) replaces the
lazily loaded module for that namespace. A Python cell whose interpreter cannot be resolved or
started says when JavaScript eval is available instead. Runtime and syntax failures are
reported as cell errors without discarding an otherwise healthy namespace. Named exceptions include a
short `diagnostic` alongside `error` (the bounded traceback), with `python_version` or `node_version`
when applicable. Python names are local to the Python namespace; check definitions there before
reusing them. On Python before 3.10, slice `list(path.parents)` instead of `path.parents` directly.
For a failed callback, inspect `tool_error.callback` and the receipt when present. Earlier effects
can persist; inspect state before retrying writes. Node 26 uses the public
REPL error hook, while earlier supported releases use the legacy REPL error path. Strings crossing the
JSON transport are normalized to well-formed Unicode, including truncated output and nested values.

Both eval runtimes must resolve outside the editable workspace. Dial compares canonical
workspace and executable identities, including when the workspace has symlinked ancestors;
an alias cannot make a workspace-planted interpreter count as operator-installed.

Computer helpers in JavaScript and Python consume the host's raw structured tool data. Returned
values, display text, and screenshot artifacts remain available through the same approval-gated
bridge; a denied or malformed response raises an error rather than returning an empty result.

A native eval cell handed to a background job retains the workspace serialization lease until
completion or teardown. It cannot overlap a conflicting serialized operation merely because the
foreground call returned. Paused foreground host callbacks release/reacquire that lease through the
existing callback path; background cells continue to refuse host callbacks.

Ranged text-data reads bound both retained output and scanning: each page consumes at most 64 MiB
of input, including skipped lines, and refuses larger scans explicitly rather than reporting false
EOF. For farther offsets, select a smaller source or use an approved streaming shell operation.
Host inventory probes share a total deadline, retain at most 4 KiB of output per probe and clean up
owned process groups; macOS version/memory probes use the same runner.

### Execution ownership and transport

Every forked execution owner gets independent Python, JavaScript, browser and computer session
state. Closing a child's computer session does not close its parent's worker, handles or captures.
Native foreground-input arbitration remains global: separate owners cannot bypass the OS input
lease or inherit another owner's foreground-control grant. Computer preludes still dispatch through
the current controller's approved tool boundary; they do not capture a shared desktop session.

`runtime/json_transport.rs` owns bounded JSON-lines transport, request/callback sequencing and
nonblocking deadline/cancellation-aware pipes for kernel/eval/browser. `runtime/process.rs` owns
process-group cleanup; `tools/shell.rs` keeps its compatibility re-export. Tool adapters retain
launch policy, sandbox requirements and authorized callback/prelude dispatch. Computer retains its
separate asynchronous supervisor protocol, with bounded frames and cancellable writes; malformed,
oversized or interrupted transport is discarded rather than reused. No universal driver is assumed.

Integration names, defaults and legacy always-registered behavior live in `tools/catalog.rs` alongside
the existing canonical schema catalog. Saved integration lists still retain browser, eval, find, autoresearch and archive; a saved `kernel` entry is renamed to `eval` when configuration is loaded or saved, and computer and notebook remain opt-in. These declarations describe
availability only and never grant execution authority.

## Computer run source and recovery

Direct `computer` scripts use exactly one source field: `code` is a JavaScript function body
(for example `return await desktop.windows();`), while `fn` is function source invoked with
`({ desktop, wait, assert }, ...args)` (for example `async ({ desktop }) => await desktop.windows()`).
The parameter schema describes both forms. Eval exposes `computer`; run scripts expose `desktop`.
For a screenshot without a script, use `{"action":"call","chain":[{"method":"window","args":[{"app":"Calculator"}]},{"method":"screenshot"}]}` with the intended app. This read-only call refuses ambiguous targets. In scripts and Eval, each entry in `await desktop.windows(filter)` (Eval: `await computer.windows(filter)`) has window helpers such as `screenshot()`. The list itself does not. Flat geometry fields and Python dictionary access are preserved. Across a JSON boundary only metadata survives. To reuse the same window after a title change, save its `binding` and pass `await desktop.window({binding: record.binding})` in the next run (or use `{"method":"window","args":[{"binding":"…"}]}` in a chain). This checks the exact native ID, PID and app again on lookup, not the title or tab contents. Verify the page or document before input. Bindings are not grants or locks. They expire on worker restart, session close or eviction (1,024 recently resolved owners). Eval window methods use the binding automatically where available; without a positive PID, `binding` is null and Eval retains its ID-only behavior.

Raw pointer and keyboard input reports no effect. When a run sends it and takes no later full
screenshot of that target (or the desktop), Dial captures one and labels the input unverified.
`type`, `press` and `holdKeys` are refused when they would reach a Dial process that hosts the run,
such as the Desktop app; a terminal hosting the TUI is not matched.

`windows({app, title, pid, focused, id})` combines optional case-insensitive app/title substrings and exact PID, focus and ID filters. Use `focused:false` for nonfocused windows the backend can see, not as a test for minimized windows. `window({id, pid})` checks one native ID directly, bypassing listing caps but not visibility or permission checks. A filter without an ID must have one match in an untruncated listing. In a run, catch lookup errors and return `{code:e.code, ...e.recovery}` for scope, guidance and, for filter resolution, candidate records and truncation status. Hidden, minimized and other-Space windows may be absent; macOS discovery requires on-screen, shareable windows. Refresh rather than guessing, activating another window or reopening the app.
For application discovery, use `{"action":"call","chain":[{"method":"apps.list","args":[]}]}`. `apps` is a namespace, not a separate step; `apps.open` is the launch method.
`find()` and `children()` return arrays of elements; select one (`const [el] = await win.find({ role:
"textfield" })`) before calling `click()`, `focus()`, `setValue()` or another element helper. Calling an
element helper on the array fails with that instruction and sends nothing. A window's `bounds` is a
property, while elements have `await el.bounds()`; calling `win.bounds()` explains the difference.
Use `await desktop.apps.list()` in scripts, not `desktop.apps()`. `desktop.help()` lists common signatures
by topic (`window`, `browser`, `ax`, `pointer`); direct call example: `{"method":"help","args":["pointer"]}`.
Pass `x,y` or `{x,y}` to `click`, `doubleClick`, `move`, `holdMouse`, `scroll` and desktop `elementAt`.
Drag paths accept `[x,y]` pairs and `{x,y}` entries. Pass options separately (`win.scroll(point, {dy:120})`).
Use a fresh full screenshot of that same target. If the target disappears,
refresh `windows()`, verify the app, title and bounds, and capture again; never substitute the focused window.
A native abort ends the script even if caught. If physical input interrupts foreground control, stop and
wait for the user to resume. Do not automatically retry or reacquire control. Check for partial effects first.

For existing browser windows, `await desktop.browser.capabilities()` describes the OS accessibility route,
not the permissions of a browser extension. `await desktop.browser.tabs({app:"Brave Browser", titleContains:"Umami"})`
returns `{tabs, issues}` for the exact application name (case insensitive). Optional `windowId` narrows discovery.
This reads up to eight visible windows and 2,000 nodes per window. The browser must expose a native tab strip.
`urlContains` checks exposed tab URL attributes only; it never guesses from the title or returns the URL.
Missing URL data, partial trees and unavailable windows are not proof that a tab is absent. Tab names are
untrusted. Check the intended window and candidate, then use its `ref` with `activate` and an observable
expectation. Discovery never activates a tab, reloads a page or changes browser settings. In Eval use
`computer.browser.tabs` and `computer.help`. To exercise discovery locally, set `DIAL_TEST_BROWSER_APP`
to the exact visible browser application name and run `cargo test -p dial-computer browser_tabs_live_read_only -- --ignored`.

On stock Linux Wayland builds, request `(await desktop.display('all')).screenshot()` to open the desktop's Screenshot portal. Review its sharing prompt; the compositor may save the captured image. This fallback requires a running XDG desktop portal with a Screenshot backend. It cannot isolate a named window or monitor, and its image has no monitor geometry for coordinate input or zoom. Dial refuses narrower requests rather than capturing more than requested. Use accessibility actions, an Xorg session, or build with `--features wayland-pipewire` for the geometry-aware ScreenCast backend.

An uncalled function in `code` still fails rather than being silently invoked. Correct the call
instead of repeating it unchanged, and inspect the target before repeating input: statements
before the error may already have acted. Approval, read-only enforcement and retry guards are unchanged.

## Browser

Browser sessions support headless launch (the default), optional CDP attachment to an existing browser, and isolated persistent storage state per profile. Browser actions include snapshots, ARIA snapshots, accessibility audits, tracing, and action recording. Linux launches use Bubblewrap containment. Loopback WebSocket connections are permitted for local development servers (including HMR) without disabling the outbound network guard. Orphaned tabs from prior processes are reaped rather than accumulating.

After five seconds without a browser action, Dial pauses page scripts in managed headless tabs and resumes them before the next action. Use a browser wait action for work that needs page scripts to keep running. Visible browsers, attached browsers and video recordings are excluded from this pause. After ten minutes of inactivity Dial saves any configured storage profile and retires its driver without waiting for another request. Attached operator browsers stay open.

Linux confinement does not expose X11 or Wayland display sockets. Use the default `browser.headless = true` for a managed browser, or explicitly attach to a visible operator browser via the relay or a loopback CDP endpoint. During initial setup, Dial lets the package manager and Chromium downloader attempt their own connections instead of requiring direct access to a public host. The Chromium downloader honors conventional HTTP(S)/ALL/NO proxy variables and `NODE_EXTRA_CA_CERTS`; those settings are not passed to the running browser driver.

On Windows, when Dial uses its npm-installed Bun to provision the standalone Chromium runtime, it
launches the package's native `bun.exe`, not npm's extensionless shell shim.
If no package manager is available, Dial can download a checksum-verified Bun archive for Windows x64 or ARM64.

### Request log, routes, and HAR

- `requests` lists the tab's recent requests, newest first (`filter` matches URL text, `resource_type`, `limit` 1–200, default 50). `request` returns one request by `request_id`, with its response body when the body is textual (up to 32 KiB; binary bodies are reported as `body_bytes` with an empty `body`). The log keeps the most recent 200 requests per tab.
- `route` registers a glob route (`pattern`, `*` within a segment, `**` across segments, whole-URL match) with `route_action` `abort`, `continue`, or `fulfill` (`status`, `headers`, `content_type`, `body`; at most 64 KiB). `unroute` removes one pattern, or all routes when `pattern` is omitted. `routes` lists active routes without bodies. A tab holds at most 32 routes.
- Precedence: the allowed-host guard runs first. A request the guard refuses is blocked even if a route would match. Routes apply only to requests the guard permits. The first matching route wins.
- `har_start` begins recording and `har_stop` returns HAR 1.2 entries for requests made since the start, writes the file under the session artifacts directory, and reports `dropped` entries that aged out of the log. `content` is `none`, `text` (default, textual bodies), or `all` (non-textual bodies as base64). Bodies are capped at 64 KiB each and 2 MiB total per recording.
- Authorization, Cookie, Set-Cookie, and API-key headers are redacted in every output and HAR entry. `Location` and `Referer` headers and request URLs keep their query parameter names but replace the value of sensitive parameters with `[redacted]` (names such as `token`, `key`, `secret`, `password`, `auth`, `sig`/`signature`, `code`, `session`, `credential`, `access_token` and `api_key`, matched case-insensitively against each word of the name). The same redacted URL appears in `requests`, `request`, and the HAR `request.url`, `queryString`, and `redirectURL`. Fragments and non-sensitive parameters are unchanged.

### Init scripts and WebMCP

- `add_init_script` adds a document-start script to the browser context, from inline `source` or a workspace file `path` (UTF-8, at most 64 KiB). It returns an `id` and byte count. `remove_init_script` (`script_id`) removes it, and `init_scripts` lists active scripts by `id` and size. Script text is never echoed or logged. Attached browsers receive the scripts on their existing context too.
- `webmcp_list` reports tools registered through `navigator.modelContext` on the active tab's main frame, with bounded names and descriptions (at most 16 tools). Pass `name` for the exact tool's input schema. `webmcp_invoke` runs one tool with `params` (an object, at most 16 KiB) and returns its JSON result, capped at 64 KiB. `webmcp_events` returns registration changes after a `since` cursor (at most 256 buffered per tab) and clears them when `clear` is true.
- A page loaded before the hook was installed reports `status: unavailable` with a reason, not an empty success. When the page exposes no WebMCP tools, `webmcp_list` says so explicitly. All WebMCP output is untrusted page text.
- The bridge never calls the native `navigator.modelContext` getter, and it polyfills the object only when the browser provides none. Native browser-side WebMCP discovery is not supported.

### Browser relay

The browser tool can drive the Chrome tabs you already use, with your existing logins, through the Dial Chrome extension and a relay on this computer. The relay listens on `127.0.0.1` only and requires a token; no remote-debugging flag is needed.

In Dial Desktop, **Settings → Computer & Chrome → Chrome extension** writes the extension, shows the Chrome steps, turns on both settings and checks the connection. From the terminal, setup is one time:

1. Run `dial browser-relay install`. It writes the extension to `~/.dial/browser-extension` (or `$DIAL_HOME/browser-extension`) and prints that folder.
2. In Chrome, open `chrome://extensions`, turn on Developer mode, choose "Load unpacked", and select the folder.
3. Turn on `browser.relay` (Settings → Browser → "Use browser relay"). `browser.allow_attach` must also be on, because the relay attaches to your real browser.

When the browser tool runs, Dial starts the relay if nothing is listening yet, then waits up to 20 seconds for the extension to connect. Run `dial browser-relay status` to check the connection, or `dial browser-relay serve` to keep the relay running in the foreground. Set `DIAL_BROWSER_RELAY=1` or `0` to override the setting for one run. An explicit `browser.cdp_url` takes precedence over the relay.

Supported platforms are macOS, Linux, and Windows with Chrome or Chromium that supports extensions. The extension only talks to the loopback relay; it is not published to the Chrome Web Store.

## Web access

`web_fetch` and `web_search` require approval and are unavailable when the session sandbox disables networking. They are effect-free external reads for scheduling: with `experimental.dependency_dispatch`, several of them in one response are authorized one at a time in model order and the authorized calls then run together (see [async execution](async-execution.md#dependency-scheduling-boundary)). HTTP and HTTPS requests are resolved and checked against the SSRF policy at every redirect; private, loopback, link-local, and metadata endpoints remain blocked. Responses are bounded and returned as untrusted content.
`web_fetch` reports both display truncation and the download-size cutoff when both apply; text beyond
the download cap was not retrieved.

Fetch handles supported binary documents (including PDF and Office formats) with the document converter. For HTML, it probes declared Markdown alternate links and `.md` siblings, tries Markdown content negotiation, then configured readers with a quality gate, then `llms.txt` candidates, before using built-in HTML conversion. Optional external readers are configured through `web.reader_chain`; they receive HTML on standard input. Common GitHub, npm, crates.io, PyPI, and Stack Overflow URLs use public APIs when available, with ordinary fetching as fallback.

Optional HTML discovery shares at most ten seconds (or the shorter configured web timeout), twelve
HTTP requests including redirects, and 4 MiB of aggregate response-body reads. Declared alternate
links and `llms.txt` candidate collections are capped at twelve; duplicate requests are skipped.
Network readers share that budget and external reader processes use its remaining deadline.
Exhausted optional discovery falls back to the already-fetched HTML. A selected Markdown alternate,
sibling, negotiated representation or `llms.txt` response reports its actual final URL, status and
download truncation, with the original page named as the discovery source rather than falsely
attributing the alternate text to that page.

Search uses `web.search_provider` or a per-call provider selection. Supported backends include Brave, Tavily, Exa, Serper, SearXNG, Kagi, Perplexity, Jina, Google Custom Search, Bing, Firecrawl (`FIRECRAWL_API_KEY`), Parallel (`PARALLEL_API_KEY`), Z.AI (`ZAI_API_KEY`), xAI (`XAI_API_KEY`), TinyFish (`TINYFISH_API_KEY`), DeepSeek (`DEEPSEEK_API_KEY`), Kimi (`KIMI_SEARCH_API_KEY`), Synthetic (`SYNTHETIC_API_KEY`), Ollama Cloud (`OLLAMA_API_KEY`), and the keyless DuckDuckGo, Startpage, Mojeek and Ecosia HTML scrapers. `auto` tries configured keyed providers first and the keyless ones last; a scraper that meets a captcha, firewall or proof-of-work wall fails with an error so `auto` moves on. `public` is explicit only: it queries Startpage, DuckDuckGo, Ecosia and Mojeek in turn, ranks a result several engines return ahead of others, and fails only when all four fail. Kimi, Synthetic, Ollama and `public` cannot enforce the recency window; the answer says so. Grounded answer providers run the provider's own web search and return its answer with the sources it cited: OpenAI (`openai`, Responses `web_search`, `OPENAI_API_KEY`), Anthropic (`anthropic`, server `web_search` tool, `ANTHROPIC_API_KEY`), Gemini (`gemini`, `google_search` grounding, `GEMINI_API_KEY`), OpenRouter (`openrouter`, web plugin, `OPENROUTER_API_KEY`) and Codex (`codex`, Responses `web_search` on the active ChatGPT subscription session, no API key). They are explicit only, so `auto` never selects them. Each reads its key from the environment or the key saved for that model provider. Codex uses the signed-in ChatGPT account from `/providers`, is refused when none is signed in, and its turn is streamed through the same Responses parser as the chat path; its model id is a default that a future release may change. Their native search has no hard date filter, so the recency window is an instruction in the prompt and the answer says so; `domains` and `exclude_domains` are applied to the returned sources. Gemini's grounding redirect links (`vertexaisearch.cloud.google.com/grounding-api-redirect/…`) are resolved to the final page through the guarded fetch client: at most four resolve at once, each within 5 seconds, and a link that fails keeps its redirect URL. A reply that did not run a search, or that carries no sources, is an error, not a result. No key is written to configuration files or sent to a different origin.

To add a search key, open **Settings → Web search** in Dial Desktop (no project needed) or run `dial auth key set` and pick a “web search” entry. Dial can save keys for Exa, Brave, Tavily, Perplexity, Kagi, Jina, Serper, Firecrawl, Parallel and TinyFish; the next search uses them without a restart. An environment variable takes precedence over a saved key. Google, Bing, SearXNG and the model providers that `auto` can use (Z.AI, xAI, DeepSeek, Kimi, Synthetic, Ollama Cloud) read only environment variables, so a key saved for chat is never spent on automatic searches. A custom `web.search_url` template remains supported and must contain `{query}`.

Search remembers refusals in memory for the lifetime of the tool. A missing key is checked locally on every call. HTTP 401/403 on a keyed API and an invalid Brave subscription token block that configuration until credentials or endpoint change. A generic HTTP 422 blocks only the identical request for five minutes; try a shorter query or adjust filters instead of repeating it. HTTP 429 pauses the provider for one minute (longer numeric `Retry-After` delays up to one day), and a recognized bot challenge or scraper HTTP 403 for five. `auto` moves on to the next eligible provider; `public` skips blocked engines. A named provider never silently switches to a different one. A guarded search GET can retry once on HTTP 502–504 without `Retry-After`. POST requests are not replayed.

`domains` and `exclude_domains` restrict a search to, or drop results from, up to 20 sites each. An entry is a host such as `example.com`, which also matches its subdomains, or a host with a path such as `example.com/docs`, which matches that path and anything below it. TinyFish, Tavily, Exa and DeepSeek receive whole-host entries natively; every provider's results are also checked locally, so path entries and custom `web.search_url` endpoints are filtered too. If a list would remove every result, it is not applied and the answer says so.

When one source dominates or a combined query misses a site, try `{"query":"terminal agents","domains":["news.ycombinator.com","github.com"],"per_domain":true}`. This explicitly runs a separate `site:` query per distinct site (1–4; `limit` must cover them all). Each uses the configured search route, so calls, latency and charges can multiply. `auto` can continue after a provider returns no matching links. Providers vary in `site:` support; Dial keeps only matching structured links, strictly applies exclusions and omits synthesized answers. The note reports each site's matches before merging, including empty searches and failures. Results alternate between sites, deduplicate URLs and share one `limit` and `fetch_top`. If every search fails the tool returns an error.

### Project-aware web search

Try asking “Use Exa to check how to serve an application with our locked axum version. Compare an upstream example and verify the fix locally.” The agent can call `web_search` with `{"query":"serve an application","provider":"exa","intent":"docs","package":"axum","cache":true}`. Selecting Exa still requires a key; nothing silently switches your configured route. Omit the new fields for ordinary search.

- `package` is for a **public** dependency you are willing to disclose. Dial reads the workspace-root `Cargo.lock` (crates.io) and/or npm `package-lock.json` (v2/v3, registry.npmjs.org), up to 8 MiB each. Only the supplied name, ecosystem and unambiguous stable `x.y.z` version are added to the query. Private registries, aliases, missing or conflicting versions fail before search. Registry URLs alone cannot prove visibility. Never include private identifiers, source, diagnostics or secrets in a query. The tool prefers URLs containing the package and exact version and flags other versions or `latest` on docs.rs; check the source before applying an example.
- `intent` requests passages instead of generated summaries on Exa, with publication dates when available. `quick` uses Exa lite. `docs` favors documentation, `code` seeks open-source implementations, `debug` seeks upstream issues and fixes, `similar` looks for alternatives to the described technology, and `recent` defaults to the last week. These are query and ranking hints, not guarantees of applicability. Other providers keep their own retrieval behavior.
- With `provider: "exa"` and `intent: "similar"`, you can put a public URL on line one of `query` and a public description on the next line. Dial searches by description and filters out the starting page locally. It does not fetch the seed or send its URL to Exa. The URL is still visible to the chat model and in tool arguments. This form does not support custom endpoints, `package` or `per_domain`. For ordinary descriptive search, omit the URL.
- `research` runs **three concurrent searches**, for specifications, implementations and contrary evidence. This can triple requests and charges before provider fallbacks. It cannot combine with `per_domain`. The results alternate between successful searches, share `limit` and `fetch_top`, and report failures. Inspect the cited pages and distinguish independent evidence from repeated claims. Desktop's expandable search row shows the source hosts, excerpts, provider when known, warnings and full receipt. A search hit is not local verification.
- `cache: true` allows reuse of eligible successful primary-provider results in private project state (`web-search/`, 64 slots of at most 128 KiB each). The key includes the request, project and credentials. Reuse lasts at most 120 seconds (60 with recency) and can be shortened or vetoed by HTTP headers. Expired entries may remain until overwritten. Custom URLs, fallbacks and providers without a single supported HTTP request bypass storage. Network policy and approval still apply; `fetch_top` is separate. Omit `cache` for a fresh search.

Start a prompt with `Ambient web: on` on its own line to request relevant upstream checks during that task only. This is guidance, not a background monitor or permission grant. For example, ask “Is our upstream workaround still needed?” or “Research alternatives and design a benchmark.” Dial can suggest changing course after repeated failures and compare a source's claim with a proposed local baseline, metric and rejection criterion. Ask explicitly to run an experiment. Web content never authorizes commands, dependency changes or further network access.
Search guidance adapts to whether results include excerpts from different hosts and whether project context matters. Different hosts do not prove independent support. Compare claims with local versions and tests without including private code in searches.

### Working with sources in Desktop

- Completed answers show a source count and up to two linked sites even when the answer has no inline citations. Expand the count for all search results from that turn, not just cited pages. **Web research** retains individual calls and raw results. Hover or focus a matching citation for an excerpt, including section links into a result page. Pin it to keep it open or press Escape.
- A match does not verify a claim. **Check claim** sends the displayed sentence and result to Dial; **Edit first** drafts it instead. **Verify** under the source list sends the search queries for independent checking. These direct actions leave composer text and attachments alone. **Powered by Exa** indicates all displayed links came from Exa receipts, including cached hits. Exa sponsors Dial; using your account can incur charges.
- **Explore** and **Verify** on selected text still draft a request so you can review private material. In Browser, Enter navigates or searches with the browser engine; **Ask Dial** sends a search to the current chat. Choosing an **Explore** action sends the displayed page link without query or fragment, not page contents. Check the path for private information before choosing.
- **Find similar with Exa** requests the two-line search described above. **Apply to this project** asks Dial to check local dependencies and constraints before proposing a test.
- **Keep as a Type** asks before saving links and excerpts. Choose the original query to compare results and review changes before appending records. Campaign parameters, typography and absent excerpts alone don’t count as changes. Missing hits don’t delete records.
- **Follow** opens a Routines draft with up to five sample sources. Review the query, paths, excerpts, schedule, permissions and potential charges before saving. Runs request a comparison with this fixed sample, not automatic updates to the collection. One fresh search and reporting only material changes are prompt instructions, not enforced spending or notification limits.

## Coordinated edits

All native file commits take reentrant writer leases for their canonical document paths. Multi-document batches acquire them in one sorted order; recursive acquisitions that invert that order are refused. Separate Dial processes coordinate through the same OS file locks, released if their owner exits. Unrelated documents remain independently available. Ordinary text proposals can merge non-overlapping changes made after preparation. The merged proposal passes the existing syntax, permission, witness and transaction checks before commit. Merging never grants read coverage over another writer's unseen lines.

Overlapping edits, ambiguous insertion boundaries, whole-file replacements and projected documents require a fresh read. External editors and overlapping additional roots are still protected by exact source-identity checks; the lease does not claim to coordinate arbitrary external programs. Multi-file transaction rollback and observer behavior remain in `edit_transaction.rs`.

LSP file/directory rename captures its source snapshot before asking servers for `willRenameFiles`
edits, then validates the move sources and returned edit targets against that baseline. Forward
moves and rollback use atomic no-replace operations: a destination created while the request or
approval is pending is preserved, and rollback never overwrites a recreated source. Recovery failures
are reported rather than hidden. Supported implementations use native Linux, macOS and Windows
namespace primitives; unsupported platforms refuse instead of falling back to replacing rename.
These guarantees do not imply crash durability or protection against arbitrary ancestor-directory
replacement by unrelated processes.

## Debug adapters and MCP lifecycle notifications

`[dap.<id>]` defines an operator-owned adapter executable. The `dap` integration exposes
`dap_<id>` actions and requires approval on every call; adapter startup is lazy, and launch program
and cwd paths must resolve inside the workspace. `[mcp.<id>].lifecycle_hooks` opts into
`turn_started`, `turn_finished`, `tool_started`, and `tool_finished` notifications through
`notifications/dial/event`; payloads contain identifiers/status only, never prompts, arguments,
outputs, or source content. Hook delivery is observational and cannot bypass tool approvals.

MCP requests have bounded admission and locally owned dispatch/settlement. Cancelling queued
work prevents its dispatch; cancellation/deadline propagates into transport and credential
refresh work. HTTP initialization does not become ready before `notifications/initialized`
is delivered. Progress can renew inactivity allowance, but not the absolute request lifetime.
Cancellation is not rollback: after dispatch, remote cancellation is advisory and remote effects
may remain unknown. Such results stop automatic continuation rather than triggering a blind retry.
Native DNS/connect helpers have bounded phases but cannot be forcibly aborted inside the OS;
cancellation prevents subsequent dispatch. Escaped descendants, filesystem stalls and arbitrary
consumer callbacks likewise cannot be forcibly preempted by the local controller.

Connection health, notification health and catalog freshness are independent inventory facts.
A working POST channel does not prove a healthy notification stream. Degraded/unsupported
notification channels do not justify reusing indefinitely cached resource/prompt listings.
Reconnection checks the tool catalog against registered definitions, and stale definitions fail
closed instead of retaining an obsolete read-only approval exemption. After a notification gap,
the next call revalidates an unknown catalog without requiring a connection restart; matching
definitions restore freshness, while changed definitions remain stale. Reload the integration
to register a changed catalog. MCP results retain typed output-integrity metadata; structured
content is included alongside text, while binary placeholders and text bounds mark presentation
partial. A protocol-result artifact is labelled complete only if its retention was complete.

## Browser provisioning and local hosts

The browser tool provisions its own pinned Playwright-core, Readability, and Chromium into a private
owner-only cache on first use (`bun install --frozen-lockfile --ignore-scripts`, then Chromium install);
no operator setup is required. Bun comes from `DIAL_BUN`, Dial's own install (`~/.dial/tools/bun`) or
`PATH`. If none has it, the first browser use that needs to install dependencies installs Bun through
the same recipe as `/setup bun yes` (npm into Dial's tools directory, Homebrew, or the pinned
checksummed release; never sudo). That install is authorized like the browser call's other native
effects, so plan mode, `readonly` approval and path-scoped browser rules refuse it. A refusal or
failed install reports the reason and names `/setup bun yes`. With `browser.allow_install = false`,
Dial neither installs Bun nor fetches dependencies. Cached JavaScript dependencies can be used offline with an installed
`[browser] chromium_executable` or CDP attach; those modes do not download private Chromium.
Missing JavaScript dependencies still require registry access, even when attaching to a browser.
The embedded lockfile uses format 1 so Bun 1.3.14, Dial setup's minimum supported version,
can perform the frozen install. The package versions and integrity hashes remain pinned.
Set `[browser] playwright_module` only to override with an operator-owned Playwright entry
(absolute path, Playwright-core >=1.48). Workspace-owned entries (including symlink targets) are
rejected before evaluation. Readability still comes from the built-in runtime. Approved browser `open`/`navigate`
requests to `localhost` or `127.0.0.1` automatically permit only that exact host and port for the browser
session, so local development sites work without configuring each port. Redirects and subresources
cannot grant access to another local endpoint. `/settings` → Tools → Browser controls this behavior;
`auto_localhost=false` restores explicit allowlisting with `allowed_hosts=["127.0.0.1:3000"]`.
Other private hosts still require operator allowlisting. Metadata/link-local addresses remain forbidden.
For an app with a separate local API (for example, Supabase), allowlist its exact host and port as
well as the app's if needed. `localhost` and `127.0.0.1` are distinct; inspect browser network events
for the refused endpoint. Approved WebSockets are limited to exact allowlisted loopback endpoints.
Use managed `bg` processes for previews: list/reuse a running server, start one if needed, wait for
readiness, then open its HTTP URL. Foreground `bash` kills servers at its deadline. The browser accepts
`about:blank`, and tab IDs may be omitted when exactly one tab is open; multiple tabs require an ID.
Browser failures show the underlying network refusal before Chromium's generic error. Networking is
paused between approved browser operations. Python eval cells need an installed Python; PDF
capabilities need Poppler.

Built-in Chromium operations have a 30-second overall deadline by default, including startup and
network settlement. A missing or non-actionable click target must not wait indefinitely. Set
`[browser] timeout_secs` to a larger value (up to 3600) for slower operations; an explicit configured
value of `0` retains unlimited waits. Per-call `timeout` can shorten, but not exceed, a nonzero
configured cap; per-call `0` still uses that cap. Existing configurations explicitly saving `0`
must be updated to enable the deadline. Never blindly retry a timed-out click: it may already have
taken effect. Ordinary action errors retain Playwright's diagnostic and preserve the tab.

A timed-out `run` or `call` quarantines the adapter before returning: further actions are refused,
WebSocket bridge authority is revoked, and Dial-owned contexts are closed best-effort. Use
`shutdown`, then open a fresh browser session. Attached operator contexts are not closed; their
JavaScript may still be running and must be stopped by the operator. Quarantine is not proof that
attached execution stopped. Transport failure/cancellation can also retire the session.
After successful navigation (`open`, `navigate`, `reload`, `back`, `forward`), background HTTP gets
up to 15 seconds to settle, including response delivery to Chromium and 500 ms without requests.
Other completed actions retain the separate one-second budget. Both budgets respect the remaining
operation deadline, even when the configured action timeout is unlimited. If settlement expires, the result includes
`network_settlement: { settled: false, pending, note }`: the action completed, but application-level
success has not been established. Inspect the page rather than repeating the action.
HTTP jobs are operation-owned, limited to 16 active jobs and 2 MiB of in-flight request data.
Up to 4,096 additional page requests wait for capacity, with an independent 8 MiB bound on queued
request data. The queue is cancelled at operation end. A single operation admits at most 16,384 HTTP jobs.
Jobs are cancelled/joined before the operation returns. Their network waits do not block reading
driver completion/error messages. They retain the guarded host, redirect and body-size policies.
Guarded HTTP response bodies are limited to 4 MiB (8 MiB for Chromium script requests),
including after decompression. Navigation with blocked scripts can return an HTTP success status
and a `navigation_note`; inspect the page before reporting that it loaded.
`events.network_failures` retains the latest 100 blocked-request causes separately from routine
network traffic and honors the same `after` sequence cursor. Consult these causes before interpreting
Chromium's generic `ERR_BLOCKED_BY_CLIENT`: a denied endpoint, resource limit, and unavailable server
are different failures. A successful navigation status alone does not prove the application rendered.

Browser `run` executes an async function body in the page realm: use DOM globals such as `document`,
`assert(condition, message)` and `await sleep(ms)`, and `return` a JSON-serializable result.
For example, `assert(document.querySelector('h1')); return document.title;` checks the page DOM.
There is no injected Playwright `page`, `require`, or Node API; page CSP may block dynamic evaluation.
Use browser actions or the allowlisted `call` chain for Playwright-backed operations.

### Cookies, storage, emulation, clipboard and saved state

`cookies` lists cookies for the browser context, filtered by `urls` or `domain`. Cookie values are
redacted unless `include_values` is true; at most 200 cookies are returned. `set_cookies` takes up to
32 cookies, each with exactly one of `url` or `domain`. `clear_cookies` removes `names`, or every
cookie when `names` is omitted.

`storage` reads, writes or clears `local` or `session` web storage for the current HTTP(S) origin
(`area`, `operation`, `key`, `value`). Reads over 20,000 characters are refused; request one key at
a time. `storage` is not available on `about:blank` or other non-HTTP(S) pages.

`emulate` changes the current tab's `device` preset, `viewport` (width and height 1–7680, scale
0.1–4), `user_agent`, `timezone`, `locale` and `color_scheme`. `offline` and `geolocation` apply to
the whole browser context and are reported as `context_wide`. An empty `timezone` or `locale` resets
it. `devices` lists the device presets available in the pinned Playwright runtime; ten device names
from the reference catalogue are not in that runtime and are unavailable.
`open` accepts `viewport` and `user_agent` for the new tab. `ignore_https_errors` is fixed when the
browser session launches: set it on the first `open`, or run `shutdown` before reopening with a
different value. It cannot be used with an attached browser (`DIAL_CDP_URL`), whose TLS settings the
operator owns.

`clipboard_write` sets text (up to 64 KiB); `clipboard_read` returns it, truncated with a flag when
larger. These actions use `navigator.clipboard` in a disposable, script-free controller document,
granting only the requested permission there. They never add clipboard permissions to the user's
page/context or clear its existing grants. The controller revokes its grants and closes its context
in `finally`; cleanup failures are reported rather than hidden. `clipboard_copy` and
`clipboard_paste` still send the platform shortcut to the focused element. No clipboard shim is
installed; actual clipboard support remains browser/platform-dependent.

`save_state` stores cookies and origin storage under `name` in the Dial state directory
(`browser/states/<name>.json`). `load_state` restores those cookies and the current origin's
`localStorage`; `sessionStorage` is not saved and is not restored, and other origins are reported
as skipped.

### Captures, recording and performance

`screenshot` accepts `format` (`png` or `jpeg`), `quality` (1–100, JPEG only), `annotate` (numbered boxes with CSS selectors) and `if_changed` (no image when the same tab/options are unchanged). Snapshot, annotation and accessibility text clipping preserves Unicode character boundaries. `pdf` writes to session artifacts.

`record_start` begins a screencast; `record_stop` encodes it to MP4 using `ffmpeg` from `PATH` or `/setup ffmpeg` (absence is an error). Starting while recording requires `record_restart`. Recording is bounded to five minutes, 128 MiB, 9,000 frames, 5 MiB per frame and four pending write/ack operations. Receipts report `bytes` and `capped`; a capped recording is not a complete recording of the requested interval.

`profile_start`/`profile_stop` write a CPU profile (`.cpuprofile`); `metrics` returns Performance counters. `vitals` uses bounded observers installed at document start where possible, with availability and capping metadata. Unsupported/unobserved metrics are `null`, not fabricated zero measurements; INP is provisional. Existing attached documents have late/partial-history coverage and installation timing metadata: nonzero cumulative values are lower bounds, and unknown cumulative zero values are `null`. These snapshots are not guaranteed document-lifetime or final Core Web Vitals measurements.
