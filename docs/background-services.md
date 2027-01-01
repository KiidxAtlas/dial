# Background services

The `bg` tool starts process-group-owned jobs with a bounded live output ring and a content-addressed artifact. Artifact spools are capped at 16 MiB (no configuration key changes this); when a stream exceeds the cap, the spool preserves its head and newest tail with an explicit truncation marker. The artifact digest identifies the bytes actually stored. PTY artifacts preserve raw terminal bytes; model-facing output is rendered from the terminal screen.

## Ordinary session jobs (unchanged default)

Jobs are session-owned unless a call explicitly supplies `persist: true`: use `list`, `output`, `wait`, `input`, `resize`, and `kill` while the session is active. The `/bg` panel lists ordinary session jobs and their status, and shows a PTY job's rendered screen. Enter on a PTY job attaches the keyboard to it; Ctrl-] (or Ctrl-5) detaches. Pipe input and PTY input are explicit tool actions. Processes are stopped when their owning background tool is dropped.

When `bg` is offered on a model request, Dial includes a short preview of new output from each running session process (the newest 1 KiB of pipe output or rendered PTY screen). The preview itself does not wake an idle model, consume `bg output`, or prove readiness.

Do independent work first. Dial delivers session job exit notices and available artifact references on the next model request, including when another job was being observed. Each new failure line from a running pipe job is delivered once, so a later failure arrives while an earlier one is being fixed; identical lines are not repeated and a job announces at most 20. A failure line is a diagnostic, not an exit verdict. Neither a notice nor a wait proves that a check still applies to the current files. Fixing a reported failure while the job keeps running is fine; recheck whatever that edit affects.

Output sent to a file is followed too, so `cargo test > log` does not hide failures until exit: Dial reads `>`, `>>` and `2>` targets that are literal paths or start with `$TMPDIR` (at most three), and only once the job has written them. Targets named through other variables or globs are not followed. When a command moves to `bg` on its own in an attended session, a `wait` on it ignores `timeout` and returns on exit, a failure line, a possible stall or new input.

When blocked, use a plain `jobs wait`. In the agent, an ordinary session wait can yield for another job's completion, an actionable failure, a worker or peer message, a worker result or a plan step that became ready. A yield leaves the target running and doesn't satisfy the wait. With several jobs running, an agent wait may omit `name`: it follows the first running job without a terminal or open stdin and yields when any other job needs attention. Direct native calls must still name the job.

An agent wait on a command that moved to the background by itself has no periodic timeout in interactive sessions, because the command will end and every actionable event already ends the wait. Waits on jobs you started or explicitly backgrounded, and all unattended waits, default to 60 seconds. Direct native calls and jobs with piped input retain the three-second inspection window. PTY and readiness waits default to five seconds. Streaming waits still report elapsed time and output size to the UI. Timeouts leave the job running; check for prompts or redirected logs before waiting again. Set `timeout: 0` for an unlimited session wait. User input still ends the wait.

When the model has finished but a command that moved automatically is still running, Dial waits for it and resumes the turn with the result: up to 10 minutes in interactive sessions, after which the model is woken once to check for a stall, and three seconds unattended. The same actionable events end that wait early. This is a one-time wait, not periodic model polling. Continue independent work first. The job still needs a terminal result for verified completion. `bg wait`, `output` and `list` can run beside workspace reads and edits; `kill` still requires normal approval.

Only when a specific terminal receipt is required and other events can wait, use `jobs` action `wait` with
`until_exit: true` (native `bg` accepts the same option). For non-PTY jobs this defaults to unlimited in interactive sessions and 60 seconds unattended; set a timeout to bound it. It waits through failure lines after the first
and returns the terminal status and captured output together. A failed exit includes bounded
diagnostic context and a retained log reference when available, even if earlier output was
already read. This is process evidence, not a verification verdict. Timeout and user interruption
still apply and do not stop the job. The first failure line, whether reported before the wait or printed during it, ends an `until_exit` wait early once per job, because the result may already be decided. A job that exits within three seconds of printing it returns its normal exit receipt instead. Repeat the wait to block until the exit anyway. Failures from Node's test runner (`✖ name (12ms)` and TAP `not ok`) count. Use ordinary waits for early diagnostics and `until` or
`ready` for readiness; those selectors cannot be combined with `until_exit: true`.

For incremental, non-consuming observation of a session pipe job, call `bg output` with
`cursor: "start"`, then pass the returned `next_cursor` in a later `output` call for the same
job. This starts at the ordinary unread position without moving it. Repeat calls can use
independent cursors; a cursor for another or replaced job is refused. Ring loss is reported
explicitly, and output remains bounded. PTY, durable, and structured tool jobs continue to use
their ordinary observation paths.

A `bg start` whose work matches a job that is still running (the same script, however it is launched or piped, or the same command text) succeeds and adds `Already running the same work: NAME (command)`, since two copies compete for CPU and write the same outputs. A foreground `bash` call that detaches a process with `setsid` or `disown` gets a `detached_job` notice that the process is untracked by Dial and should be checked before the work is started again; a `&` job beside a fixed `sleep` of 20 seconds or more gets an `async_sleep` notice that the sleep waits its full length even after the job finished or failed.

### Results after the turn ends

A turn may end while jobs or local workers still run. When one of them finishes, or a job is reported as possibly stuck, Dial continues the same task by itself instead of holding the result until your next message. This works in the interactive terminal, Dial Desktop and other RPC clients that declare themselves [interactive](rpc-and-acp.md).

- Results that arrive together, or within the 10-second cooldown, share one automatic turn. At most eight follow each prompt you send.
- Your prompts go first. Desktop also lets a spoken answer finish before continuing.
- A server that keeps running does not start a turn; its exit does.
- Stopping a turn, or a turn that fails, turns this off until your next prompt. Results still reach that prompt.
- A durable (`persist: true`) job started by this session is reported once when it finishes, with the end of its output, even after a restart. If its owner process died first, Dial says the outcome is unknown.
- If Dial exits or crashes while session jobs run, resuming the session names those jobs once and says their outcome is unknown, so the agent doesn't wait for them.
- An automatic turn has the same permissions, approvals and Identity as the prompt it continues. It is not recorded as something you typed.
- Print mode, unattended sends, ACP, child workers and non-interactive RPC clients never start turns this way.

### Exit status of a pipeline

`cargo test | tail` exits with the status of `tail`. When this hides the status of a command Dial recognizes (Cargo, pytest, Go and common JavaScript tests, and package installs) and the pipeline exits 0, the result says so and names the command. Other programs, such as `make`, are not covered. Use `set -o pipefail`, or run the command without the pipe.

### Shared build directories

Within one session, including its local workers, Dial starts one build at a time per Cargo target directory and one bare install per `node_modules`. This covers a command that is only `cargo build`, `check`, `clippy`, `doc` or `rustc`, or a plain `npm`/`pnpm`/`yarn`/`bun` `install` or `ci`. Test runs, compound commands, pipelines, interactive jobs, named shell sessions and commands that choose their own target directory are never queued.

A queued `bg start` holds a job slot, reports `queued` instead of a PID and starts when the earlier build exits. Killing it before then means it never runs. A foreground command waits at most until the point where it would have moved to the background (60 seconds at most), then runs anyway; one sent to the background explicitly starts at once. Ordering is the only effect: an earlier build's result never skips, approves or verifies a later one. This ordering covers one session; the machine-wide limit below covers all of them.

### Build slots shared by all sessions

Every Dial session of the same user on a machine shares a limit on heavy builds, whatever project they are in. It covers Cargo, make, ninja, CMake, Go, Swift, Gradle, Maven, Bazel, .NET, `tsc` and package-manager build commands, also inside pipelines, compound commands and `sh -c`. Other commands are never held back.

- `shell.build_slots` sets the limit. The default `0` picks it from the machine: one build per 6 CPU cores or per 12 GiB of memory, whichever is lower, between 1 and 8.
- A build that finds no free slot becomes a queued background job, says so, and starts by itself. The agent can do other work and is told when the build ends. A command that has to stay in the foreground (`expected_exit_codes`, `output`, `idle_timeout`) waits only as long as described above, then runs without a slot.
- A build returns its slot when it exits, or earlier once no compiler has run for 30 seconds, so long test runs and servers do not hold up others. Tools that compile inside their own process or a daemon keep it until they exit. No command keeps one for more than 20 minutes.
- The limit only orders work. A build queued for 10 minutes starts anyway, and so does every build if the lock files in `state/build-slots` under Dial's user directory cannot be used. The operating system frees the slot of a session that crashes.
- With less than 10 GiB free on the project's volume, starting a heavy build also adds a note about it, at most every 30 minutes per session.
- Sessions keep separate Cargo build directories, because Cargo runs only one build at a time in a shared one.
- Builds started outside Dial, by an older Dial version or by `persist` jobs are not counted.

### Progress and typical duration

Waits, `list` and the Desktop Activity panel show a phase such as compiling or testing when Dial recognizes Cargo, Node or pytest output. Cargo and Node test runs show running totals, such as `8 of 12 tests passed, 1 failed`; Node announces no total, so only results so far are shown. This also works when the command sends its output to a file Dial can name (`cargo test > run.log`), but not to a file named by a shell variable. While Dial waits, the conversation shows this status, how long the command usually takes and the command itself when it is short, and says when the job has printed nothing for 15 seconds. After three successful runs of the same command in a session, they also show its typical duration. When a build or test step has finished but the job has printed nothing for 15 seconds since, the phase also names what is still running, such as `build finished; still running my-bench, no output for 40s`. A job that has run for more than three times that long and has been quiet for at least a minute is described as a possible stall. Dial never stops a job for this, and none of it is evidence of a result.

### Stuck jobs

Dial also notices a job that is running but doing nothing: for two minutes it printed nothing new, its processes used almost no CPU (under 2% of one core) and none of them started or exited. That is what a deadlocked test looks like. The CPU reading covers the job's process group and all its descendants.

Two kinds of activity do not count as work. The `sleep` processes of a polling loop (`while ! test -f done; do sleep 5; done`) may come and go. A line printed again with only its numbers changed (`waiting for server (12s)`) is not new, unless it holds a percentage or a fraction such as `3/20`. The report says when it saw either.

- Any wait on that job, including `until_exit`, `until`, readiness and `timeout: 0` waits, returns `possible stall:` with the idle time, the process names and the last output. A wait whose own timeout is shorter still ends at that timeout.
- When nothing is waiting on the job by name, the report also resumes the agent. Shell commands in the background are reported again if they stay idle; jobs started with `bg start` are mentioned once, because a watcher or an interactive program is often idle. A started job that listens on a TCP port is treated as a server and not reported.
- A job with a terminal or open stdin is reported as possibly waiting for input.
- An eval cell that moved to the background is checked through its interpreter process.
- A foreground command with `expected_exit_codes` or an `output` filter normally stays in the foreground. If it looks stuck, it moves to the background and the call returns `possible stall`; those two options then no longer apply. This follows the automatic background setting and is off when that is off.
- An eval cell with `background: false` moves the same way, after which its host tool calls are refused. Host tool calls and displayed output made before that count as activity.
- A custom tool (`[tools.<name>]`) that is idle for about 30 seconds moves to the background and the call returns `possible stall`. The tool keeps running and may still change files; the agent is told when it ends. This needs background job control and is off when automatic backgrounding is off. It does not apply to a tool called from inside an eval cell.
- A debugger call that the adapter has not answered for 30 seconds returns `possible stall` and leaves the session open. The late answer appears as a `lateResponse` event in `action=output`. If `initialize`, `disconnect` or `terminate` is not answered, the adapter is stopped.
- Commands that follow a CI run (`gh run watch`, `gh pr checks --watch`, `glab ci status --live`) are quiet for minutes when all is well, so they are first reported after 10 minutes.
- Repeating the wait keeps waiting. Further reports come at twice the previous idle time (about 2, 4, 8 minutes and so on) until the job does something.

Dial does not stop the job: a long `sleep` or work running on another machine looks the same. When a typical duration is known, nothing is reported before it has passed. `persist` jobs and tool jobs are not checked, nor are jobs whose CPU use cannot be read, such as `sudo` children on macOS. Other foreground commands, checks, and MCP and SSH calls are bounded by their own timeout. A custom tool or debugger call has a final limit as well: it is stopped at `timeout_secs`, 30 minutes for a custom tool and 10 minutes for a debug adapter unless you change it (`0` removes the limit). Stopping a debugger call ends its session. A polling loop whose check starts other programs that are still running when Dial looks, or a job that prints dots without a newline, may not be detected.

### Long waits

A session wait without a time limit (`timeout: 0`, or an attended `until_exit` without `timeout`) still returns now and then, so the agent can judge whether the job is worth waiting for:

- After 10 minutes it returns `check-in:` with the job's progress, its latest output and any log files its output is redirected to. The job keeps running and repeating the wait continues it. Later check-ins come after another 20 and 40 minutes of waiting, then hourly. With a known typical duration, none comes before twice that time.
- In unattended runs, an unlimited plain wait on a command Dial moved to the background checks in after 60 seconds, then after 2, 4 and 8 minutes and so on. It suggests replacing an oversized check with a smaller one. A bounded wait uses its deadline instead of periodic check-ins; actionable events can still end it early. The job keeps running.
- An `until_exit` wait returns `wait yielded:` when another job's result or a message has been ready for 30 seconds. Other plain waits return for that at once.

Explicit shell background starts report the launcher PID, which can differ from a child server's PID. In unattended Bash sessions without offered or loadable job controls, Dial refuses a detected unjoined `nohup` or `setsid` launch ending in `&` before running any part of the script. Run setup separately and start the service with `background:true`. This does not make it persistent.

On Linux, a disposable container runner that owns cleanup can set `DIAL_EXTERNAL_SERVICE_OWNER=container` when starting Dial with `--sandbox off`. This permits an explicit foreground script containing `setsid … >log 2>&1 </dev/null &` in that profile. Dial still reaps the original process group; `nohup` alone is insufficient. The detached service is not tracked or checked for readiness by Dial. The runner must destroy the container after verification, including on failure or cancellation. This setting does not extend session jobs or bypass command approval.

After a handoff, an unattended foreground command starting with a literal `sleep` that would exhaust a hard timeout of at least 60 seconds can return without starting. Dial waits at most 15 seconds for a job update, leaves notifications intact and reports that the command did not run. No follow-up in that command receives verification credit.

The PTY viewer preserves the emulator's indexed/RGB foreground and background colours, bold,
italic, underline and inverse attributes, styled blanks, wide characters and cursor visibility.
It follows the child's application-cursor mode and sends xterm modifier parameters for navigation
and function keys (for example Ctrl+Left). When the child enables bracketed paste, pasted text is
sent unchanged between paste delimiters; otherwise newlines are converted to terminal carriage
returns. Detaching or changing jobs clears the previous child's input modes. The panel does not
enable child modes itself or interpret process output as host-terminal escape sequences.

Readers settle for at most 300 ms after leader exit. On cleanup they drain for at most another 300 ms, with a bounded join wait; a descendant retaining an output descriptor cannot hold the controller's readers indefinitely. Incomplete captures are marked partial. POSIX descendants that escape their process group remain a residual cleanup limitation (Linux's sandbox PID namespace adds containment).

PTY start and resize require at most 262,144 cells (`rows × cols`), in addition to individual axis
limits, and reject larger screens before allocation. Windows output readers use nonblocking pipe
inspection so quiet open pipes cannot defeat cleanup deadlines; queued input delivery and failure
wake waiting controllers rather than relying on another output event.

PTY starts without explicit `ready` automatically observe the newly started job for up to one second after spawn, returning its rendered initial screen and controller-owned process/capture status. Observed exit ends the observation sooner; a nonzero or signal exit is reported as an error while retaining the job handle for inspection. The existing reader-settlement allowance can add up to 300 ms, plus spawn/scheduling overhead. The wait is interruptible and never sends input or starts a replacement process. A running screen is neither explicit readiness nor behavioral verification. Explicit readiness retains its existing wait path; ordinary pipe starts remain asynchronous. The same observation applies to `bash` with `pty: true`.

`ready.port` counts a port as ready only when a socket listening on it belongs to the job's own process group, and a connection to it succeeds. On macOS and Linux ownership comes from `lsof`. Linux without `lsof`, as in minimal containers, uses the kernel's `/proc/net/tcp` and `/proc/net/tcp6` listener tables matched against the job's socket descriptors. Windows uses the IP Helper socket table. On macOS without `lsof`, port readiness reports that ownership cannot be verified; use `ready.log` instead.

## Structured tool jobs

The main controller also accepts an explicitly selected finite tool operation instead of a shell
command. Supply exactly one of `command` and `call`:

```json
{"action":"start","name":"stats","call":{"name":"data","arguments":{"path":"measurements.csv","action":"aggregate","columns":["duration"]}}}
{"action":"wait","name":"stats","timeout":30}
```

The nested tool must already be offered. Its schema, file handles, portable rules, pre-tool hooks
and exact-call approvals are checked before work starts; approval of `bg` never grants the nested
call permission. Initial eligible operations are `data`, `web_fetch`, `web_search`, and `document`
operations without PDF process prerequisites. Eligibility is an explicit implementation opt-in,
not an MCP read-only hint. Workspace mutations, recursive jobs, controller/interactive operations,
and unknown tools are refused. Child-worker controllers do not yet admit tool-backed launches.
If a matching `post_tool_use` hook needs the completed nested result, run that operation in the
foreground: background admission refuses rather than skipping the hook. Newly discovered process
or confirmation prerequisites also fail closed, without a stored approval callback.

Use the existing `list`, `output`, `wait` and `kill` controls. These are completion-blocking finite
jobs, unlike shell services; a turn cannot claim completion while they are running. Tool jobs
have no process exit code. `wait`/`output` retain the original structured data, failure flag and
execution facts; results above the 32 KiB inline data limit point to a structured JSON artifact.
The job retains at most 8 MiB per serialized result. Larger results fail explicitly. Artifact
capture happens when reading the result; missing or partial storage is disclosed, and omitted
structured data without a complete artifact is a delivery error. Finished records remain subject
to the ordinary job-table retention limit.

`kill` requests cooperative cancellation. A running tool remains managed and keeps its name and
capacity slot until it actually returns; an ignored cancellation request is not a stopped thread.
Session shutdown requests cancellation but cannot forcibly terminate a native callback. Web jobs
use independent clients and job-owned cancellation so cancelling one cannot reset or cancel another.
Tool launches reject shell-only options, including `cwd`, PTY/stdin/dimensions, readiness and
persistence/lifetime. Tool waits support completion only, not regex/port readiness.

## Explicit restart-surviving pipe jobs (Unix only)

No saved setting is changed or enabled. On Unix, an explicitly approved start can instead use:

```json
{"action":"start","persist":true,"name":"build","command":"make check","lifetime":3600}
```

This starts a private, finite-lifetime owner process, not a system service installation. It owns the same background process table and bounded output capture used by ordinary jobs. The one-use launch contract is delivered through stdin; commands and environment credentials are not stored in a replay manifest. Shell backend, original strict/developer confinement, denied paths, additional writes, network policy, working directory and explicit operator sandbox opt-out are carried from the approved launch. A restart never grants new permissions or reruns a command.

After a controller exit/restart, use `persist: true` **on every call** to address the separate durable namespace:

```json
{"action":"list","persist":true}
{"action":"output","persist":true,"name":"build"}
{"action":"wait","persist":true,"name":"build","timeout":30,"until":"finished"}
{"action":"kill","persist":true,"name":"build"}
```

Control uses a Unix socket within an owner-only private directory, not HTTP or a network listener. Directory ownership/modes and the recorded supervisor PID **plus kernel start identity** are checked before reconnecting. Status/output reattachment does not launch anything. Missing, dead or unverifiable owners without a finished record are reported interrupted/unknown, never successful or automatically restarted. A completed job retains a bounded final observation; a subsequent named `kill` forgets that finished record. `kill` with `all: true` addresses only the selected namespace.

The kernel owner identity is recorded before the one-use launch contract is sent and before any command starts. Initialization failures retain a terminal error observation instead of an anonymous quota reservation. Inspection never prunes these records: after the owner's exit is confirmed, explicitly use named `kill` to forget a failed launch and release its slot. A timeout or cancellation before launch acknowledgment preserves the owner identity and reports uncertainty; inspect it rather than retrying the command blindly. A helper spawn failure before any contract is delivered releases its empty reservation immediately. An unknown/unverifiable owner is never automatically pruned or replayed.

If an owner is confirmed dead but left no final observation (for example, the controller was killed during contract transfer), an explicit named `kill` can still forget its record and release the slot. The result remains interrupted/partial-effects **unknown**: this does not imply the command never started or that surviving descendants were stopped. No stored PID is signalled and no command is replayed. Live or unverifiable owner identities remain fail-closed; inspection and admission never automatically remove unknown records.

Limits and differences:

- Explicit name required; at most eight retained jobs per workspace, including completed records. When all eight are taken, a new start drops the oldest successful job whose result was already read with `output` or `wait`. Forget other completed records with a named `kill`.
- Lifetime defaults to one hour and must be 1–86,400 seconds. Expiry stops the owned job and reports that effects may be partial. This is controller-restart survival, **not** reboot persistence, indefinite scheduling, or automatic recovery after owner failure. OS logout/session policies may terminate the owner. Abrupt supervisor death can prevent group cleanup, just as abrupt controller death can for ordinary jobs.
- Pipe-only with closed stdin. Durable PTY/input/resize and `ready` fail closed. `/bg` lists retained project records read-only alongside session jobs. Native RPC `list_jobs` with `include_persistent:true` returns separate `persistent_jobs` (or `persistent_error`) without reading logs or contacting the owner. The heartbeat stays session-scoped.
- Durable wait is cancellable and capped at 300 seconds, including `timeout: 0`; cancelling a wait does not kill the surviving command. Explicit kill remains approval-requiring. A killed/expired job does not imply writes were rolled back.
- A session (non-`persist`) `wait` that runs the full 300-second cap while the job is still running adds a hint to wait once without `timeout`. That wait has no deadline of its own and still ends on a failure line, a new user message, an interrupt or the run's `--max-time`, instead of repeating bounded waits.
- On Windows the owner listens on a loopback TCP port instead of a Unix socket. It publishes the port with a random token in an owner-only `control.json`, and drops connections that do not present the token first. Control authority is still being able to read your private job directory. The owner starts in a new process group without a console window, leaving the controller's job when the job allows breakaway.

No command in the examples is run automatically, and no persistent services are installed or started at application startup.
