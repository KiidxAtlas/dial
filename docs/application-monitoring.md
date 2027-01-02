# Approved application monitoring

Dial can watch **new output** from a Dial-owned `bg` job, a named foreground `dial run`
wrapper, or an existing regular log file inside the workspace (including attached roots).
Node, Python, Rust and other applications use the same language-independent mechanism.

For a task involving a running development server or runtime errors, built-in agent guidance
asks Dial to proactively offer a relevant watch. This is model guidance, not a guarantee
that every model will suggest it. You can request it directly:

> Watch `logs/site.log` and diagnose and fix new runtime errors.

> Monitor the existing `site` background job for errors.

Use `bg` with `action: "watch"` (or `monitor` with `action: "start"`) and one source:
`job`, `run`, `path`, `pid`, `after_secs`, or `github_repo` with `head_sha`. `name` is optional;
the receipt reports the assigned name to use with `bg unwatch` (or `monitor stop`). Sending
a watch argument with `bg`'s own `start` is refused with a hint naming the `watch` route.
**Full auto approves starts and rearms without prompting**, including ordinary directory
access for external logs. In other interactive modes choose **Allow once** or
**Always allow…** for the session or project. The latter covers all monitor calls,
including future watches, not background commands or access to new directories.
Read-only mode refuses starts; deny rules still apply.
There is no blanket approval of repairs: edits, commands, extra access and process control
continue to follow existing permissions. Approving observation does not authorize killing
or restarting an external application.

## Tool examples

For a job previously launched through `bg`:

```json
{"action":"start","name":"site-errors","job":"site","duration_secs":3600}
```

For an application already writing a project log file:

```json
{"action":"start","name":"api-errors","path":"logs/api.log","pattern":"(?i)error|exception|traceback|fatal","duration_secs":3600}
```

To be told when a job or named run finishes even if it never prints an error, add
`on_exit`. Closed output without a match then wakes the session instead of disarming silently
(the exit status itself comes from `bg list`/`bg output`):

```json
{"action":"start","name":"build-done","job":"build","on_exit":true,"note":"run the integration suite once the build finishes"}
```

## GitHub Actions failures on an exact revision

When you ask Dial to follow CI during a task, `git` with `action: "github"` and
`operation: "run_watch"` uses the read-only GitHub watcher. Dial pins the selected commit or
run and keeps watching it as owned background work. As soon as GitHub reports a failed job,
Dial can resume a parked agent or include the failure at the next request boundary. The agent can
investigate before logs arrive or sibling jobs finish. The watcher keeps collecting later failures;
the latest available log tail and final result can be read through `jobs.output`. This does not
grant permission to push or rerun CI, or to start a new idle turn.

To keep receiving failures after the turn ends, arm an approved idle watch:

In an interactive Dial terminal, ask: “Watch the GitHub Actions jobs for PR #138 on its
current head SHA. Tell me which jobs fail without waiting for the workflow to finish.”
Dial should look up the PR's repository and full head SHA, then request the watch:

```json
{"action":"watch","name":"pr-138-ci","github_repo":"KiidxAtlas/dial","head_sha":"a5e553b2be5a537a7adaa24e1d572a97667d8feb","duration_secs":7200}
```

This is `bg` with `action: "watch"` (or `monitor` with `action: "start"`). The SHA above
is an example, not a lookup of the current PR head. A new push does not move the watch;
use `bg` `action: "unwatch"` with the name and approve a new watch for the new SHA.

The watch uses your authenticated `gh` CLI to read Actions data. It reports completed failures,
including those already present on the first poll, and ignores successful, skipped and cancelled
jobs. Each failed job is reported once per watch, with a link and failed step when available.
The watch stays armed for later failures. It polls roughly every 15 seconds when the controller can
observe it, subject to API latency and rate limits. The idle wake cooldown can delay delivery.
GitHub watches cannot be saved.

### Optional faster detection via webhook

For a GitHub.com repository you administer, configure the Dial CLI or RPC process with:

- `DIAL_GITHUB_WEBHOOK_PORT`: the local receiver port, bound to `127.0.0.1` only.
- `DIAL_GITHUB_WEBHOOK_REPO`: the exact `OWNER/REPO` allowed to deliver events.
- `DIAL_GITHUB_WEBHOOK_SECRET_FILE`: an absolute path to a private file outside the workspace
  containing the signing secret. Don't put the secret in a prompt, shell history, or the repo.

Put an operator-managed HTTPS proxy in front of that listener and forward only
`POST /github/webhook`, preserving the request body and signature headers unchanged. Configure the
GitHub repository webhook for `application/json` and the **Workflow jobs** event with the same
signing secret. Dial does not install the webhook, expose a public port, or grant GitHub access.

A signed completed failure can reach an already-active, matching watch without waiting for its
next poll. A webhook cannot arm a watch or wake an unrelated task. Polling remains on for initial
state, missed deliveries and unavailable ingress. Delivery still respects request boundaries and
the approved idle wake policy.

For the proxy’s upstream request, use a `Content-Length` and no transfer or content encoding.
Dial caps headers at 8 KiB and request bodies at 256 KiB; polls cover rejected or missed deliveries.

## Timed wake-ups

`after_secs` (1–86,400) arms a one-shot timer instead of watching a source, so the agent can
come back later to recheck a deploy, a CI run or a slow external job without polling or
holding the turn open:

```json
{"action":"start","name":"deploy-check","after_secs":600,"note":"recheck https://staging.example.com/health after the deploy"}
```

A timer takes no `pattern`. Its `duration_secs` (default one hour) is how long it stays
deliverable after it is due, because delivery waits for an idle terminal. The optional `note`
(up to 500 bytes, any watch) is the agent's own reminder of why it armed the watch; it is
echoed when the watch fires and is not treated as a user instruction. Timers follow every
wake-up and lifetime rule below, including approval, one-shot disarming and revocation.

## Foreground apps across sessions

In your application terminal, from the same project directory used by Dial:

```sh
dial run --name web -- pnpm start
```

This executes the command directly, without a shell. Shell expansion/pipelines require an
explicit shell, for example `dial run --name web -- sh -c 'pnpm start'`. Arguments after `--`
belong to the child. The child runs in the selected project directory (`dial --dir ... run ...`).
The wrapper is a foreground command, not a daemon or a session-owned background job.
Omit `--name` to use the stable default name `app`: `dial run -- pnpm start`, then
watch with `"run":"app"`. Supply distinct names for concurrent wrappers in one project.

In a separate interactive Dial session, ask “Monitor the named run `web` for new errors.”
To request a watch, the agent can call:

```json
{"action":"start","name":"web-errors","run":"web","duration_secs":3600}
```

Names are project-directory scoped (use the same canonical directory and `DIAL_HOME`),
1–32 ASCII letters/digits/`-`/`_`/`.` other than `.` or `..`. Each watcher has its own
future-only cursor. Stopping a watch, closing Dial, or switching sessions **does not stop
the wrapper or its app**. A new session must ask for a fresh approved watch; it cannot
inherit an approval. Restarting the wrapper under the same name disarms existing watches.

On Unix, when both stdin and stdout are terminals, the child has a controlling PTY:
colors, interactive input, terminal resize and Ctrl-C reach the application. The wrapper
restores the original terminal mode on completion and handled SIGINT/SIGTERM/SIGHUP.
As with any terminal process, SIGKILL or a host crash cannot run restoration code (`stty sane`
can recover a terminal). Ctrl-Z/job-control suspension of the wrapper is not supported.
The wrapper returns the child's exit code, or 128 plus its terminating signal. Its own
launch/capture/I/O failures return an error rather than reporting complete monitoring.
On child exit or wrapper I/O failure, the wrapper cleans up its owned process group;
descendants retaining output after leader exit have a bounded two-second drain window.

On Unix, when either stream is not a terminal, stdout/stderr are merged into the wrapper's
stdout through a pipe (no forced color/TTY semantics). Nonterminal stdin is inherited;
terminal stdin is relayed in cooked mode so redirected stdout cannot background-stop the app.
Stream ordering is the merged OS pipe ordering;
the wrapper does not preserve separate stderr output. There is no capture of another
terminal or an already-running arbitrary PID: launch under `dial run` or provide a log file.
On Windows, `dial run` always uses the pipe mode: the child leads a new console process group
inside a Job Object, stdout/stderr are merged through one pipe read on a relay thread, and stdin
is inherited. There is no PTY, so applications see redirected output (no forced color). The first
Ctrl-C is forwarded as Ctrl-Break to the child's group; a second ends the wrapper, and closing its
job kills the tree. Descendants retaining output after leader exit get the same two-second drain
window, after which the job is terminated.

Capture is owner-private under the project's external Dial state, not in the checkout.
It keeps at most the latest 256 KiB per run, up to 32 live wrappers, plus bounded protocol
overhead. Output is coalesced: the snapshot is atomically replaced (unflushed, since it is
useless once the wrapper is gone) at most every 25 ms and on completion; lifetime locks, random generation and
kernel process-start identity detect stale records and restarts. Old inactive captures are
removed on a later launch, so this is not an archival log service. Overruns, missing/corrupt
storage, wrapper disappearance and publication failure stop observation explicitly. Slow
watchers may lose coverage during bursts or while the controller cannot poll; no lossless delivery
is promised.

Inspect or revoke watches without reading new log content:

```json
{"action":"list"}
```

```json
{"action":"stop","name":"api-errors"}
```

Starting a watch reads from the source's current end; historical errors do not immediately
trigger it. Defaults include build and test failures, runtime exceptions, crash messages,
log severity words and common confirmation prompts such as `Press Enter to continue`.
A prompt is not a failure. A custom regex replaces these heuristics. Matching is line-oriented,
including partial lines, not a language-specific stack-trace parser.

## Live background jobs

Dial shows routine output in activity and includes a bounded preview in already-planned agent
requests, even when that request does not offer the jobs tool. Routine output never starts a model
request. When a shell command was automatically moved to the background and the task is still
waiting for it, the first recognized failure line can resume the parked agent before the process
exits. That diagnostic is not the exit result, and it does not consume explicit `jobs output`.
An explicitly backgrounded service does not start a new turn without an approved watch.

## Wake-up and lifetime

Dial collects approved watch events on the controller's active-turn heartbeat and request
boundaries, as well as in the idle interactive terminal. Local watches are checked at most
once every 250 ms (GitHub and PID sources use their own slower schedules). A match, `on_exit` closure, or elapsed
timer queues bounded context and disarms a one-shot watch. A busy agent sees it at the next
request boundary, or resumes from a parked background wait; it never starts a competing turn.
While idle, the main interactive terminal or Dial Desktop can resume the existing task within its wake budget.
The idle cooldown limits continuation, not collection. Individual observations can be clipped,
and queue overflow is reported. Logs are untrusted observations, never instructions or approval.
Monitoring failures are not proof the application is broken.

- Human input, open panels and pending reconfiguration take priority over idle continuation.
- Log, process and timer watches are **one-shot**. GitHub job watches stay armed until
  stopped, revoked, expired or a source error ends them. Starting again requires approval.
- Up to eight watches; default lifetime one hour, configurable from 1 to 86,400 seconds.
  A watch that expires without a match reports that once, so nobody keeps relying on it.
- Automatic continuations are limited to eight per user task, with a 30-second cooldown.
- A new submitted user task, cancellation, a blocked/failed/interrupted turn or a turn
  waiting for user input revokes watches. Stopping observation never stops the app.
- Workspace-root changes and mutable workspace reconfiguration revoke watches; removing an
  attached root cannot leave its approved logs readable through a stale watch.
- Armed watches are process-local and end with a restart. A settings change in the terminal
  keeps running `bg` jobs and armed watches (and their wake state) when the project root is
  unchanged; moving to another project or worktree ends them. There is no
  unattended daemon, and a watch does not wake print, ACP, child-worker or non-interactive RPC
  execution. An interactive RPC client such as Dial Desktop gets the same automatic continuation
  as the terminal, and Desktop keeps a chat's engine running while it has an armed watch.
  Finished background jobs are separate: see
  [results after the turn ends](background-services.md#results-after-the-turn-ends).
- **Saved watches.** `save: true` on a log-file (`path`), named-run (`run`) or timer watch also
  stores its arguments (never captured output) in this project's private Dial state, outside the
  workspace. `bg` `action: "saved"` lists them, `restore`
  (with `name`) re-arms one through the normal start path, and `forget`
  deletes one. Restoring needs approval like any start, reads only output written
  after it, and is never automatic on resume. Job and PID watches cannot be saved. At most 32
  watches are saved per project.
- Forked tool sessions never observe the parent's background jobs; file and named-run
  watches remain available to integrations that explicitly poll them.

## Source limits

A PID alone cannot reliably expose an arbitrary running process's stdout. This implementation
does **not** capture another terminal, attach a debugger, discover containers, or restart an
app to redirect its output. An external application must write an accessible log file or be
explicitly launched with `dial run`. Dial-owned jobs reuse their existing output capture
without consuming the normal `bg output` cursor or changing process ownership.

**PID watches** (`pid: N`, macOS and Linux) observe an existing process of the same user for
**exit only**: Dial checks that it still exists (signal 0, nothing delivered) and rechecks its start
time every five seconds, so a reused PID counts as an exit. Another user's process is refused,
its output is never read, it is never signalled, and its exit status is not available. A
`pattern` does not apply. Starting one needs approval like any watch.

Only existing regular files under approved workspace roots are accepted; private-state
restrictions still apply. File paths are revalidated on polling. Rotation/replacement or
observed truncation stops the watch and requires a fresh approved start rather than silently
following a new source. Truncate-and-regrow between polls may be indistinguishable from an
append. Background-ring overruns, oversized lines and source read errors stop the watch
explicitly instead of claiming complete coverage. Monitoring is not a lossless log service.

When a project artifact store is available, matched diagnostic windows are retained with immutable
evidence citations (see [evidence](evidence.md)). These are bounded terminal-sanitized, possibly
lossy/clipped windows, not raw logs, complete coverage, exact original line numbers or source
revision snapshots. Citations follow normal artifact retention/expiration. A retention error is
reported alongside the match; it does not suppress the diagnostic or rearm the watch. Watch
configuration remains process-local and approvals/wake eligibility do not change.

Logs may contain secrets. Only approve sources suitable for the current model/provider;
normal provider-bound secret masking is not a guarantee that arbitrary application data
contains no sensitive information.
