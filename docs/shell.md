# Shell tool

The `bash` tool runs a command with the shell chosen by `shell.backend` (default `auto`): Dial's embedded Bash-compatible engine on macOS, Linux and Windows. Bundled utilities resolve before the machine's `PATH`, so installing Git Bash or changing GNU/BSD utilities does not change the default command implementation. Builds without `embedded-shell` fall back to system Bash (`/bin/bash` on Unix, Git Bash on Windows), then PowerShell on Windows. The tool runs from the workspace root. Supply `cwd` to select an existing directory inside the workspace. A simple leading `cd PATH &&` is extracted into the working directory only when PATH resolves to a directory inside the workspace; shell expansions and compound commands are left to the shell. Any other `cd` is not extracted and runs inside the shell, where the sandbox (if enabled) still applies.

In the embedded shell, all stages of a pipeline run at the same time, including loops, groups and
functions. Bundled commands can read process substitutions such as `diff <(sort a) b`.

If the configured backend can run PowerShell, Dial does not apply Bash-based read-only or
reusable approval rules to those commands. Read-only mode refuses them; Ask and Write require
one-time approval instead of inferring that a command is safe from its Bash syntax.

If the SQLite guard blocks a writable open that risks discarding a write-ahead log (WAL),
preserve the originals. When a byte mask is verified by frame checksums and a final commit,
the guard describes how to reconstruct the pair in a fresh workspace directory under `$TMPDIR` in Bash. Query the
copy read-only, not in immutable mode (which skips the WAL). Dial does not repair the source.

Sessions recorded before the `bash` command schema advertised a length limit can still resume. Their recorded commands and results are kept as history, not rerun; new calls use the current schema.

By default, commands run with stdin at EOF and stdout/stderr captured, without allocating an interactive terminal. Native foreground, named-session and managed shell routes report controller-owned launch context in `execution.shell_launch`, mirrored in `shell_launch` result data and a short factual note. This identifies stdin (`eof`, `pipe` or `terminal`), captured output, terminal allocation and the managed job name when known. Job observations retain the launch context; pre-start refusals and non-shell eval cells do not invent it. These facts describe Dial's launch, not redirections or terminals a descendant may create, and do not establish that the host lacks interactive capabilities. A zero exit code is process status, not proof that the requested application behavior worked; an application can print an error or skip its work and still exit zero.

Commands are placed in a dedicated process group. The tool combines stdout and stderr, streams output while running, and bounds retained output while preserving diagnostic lines. The configured timeout defaults to 300 seconds; a positive `timeout` argument requests a shorter duration, capped by the configured limit. A timeout of zero in configuration disables the deadline. On Unix, stopping a running command also stops descendants that moved to another process group in the same session, as `timeout` does with its child; a process that started its own session is left running. Long-lived services should be started with the managed background tool rather than detached from foreground Bash.

Stopping a command and cleaning up after it are reported separately: if Dial cannot establish that external processes stopped, it reports uncertain effects rather than assuming nothing ran.

With default settings and managed jobs available, a `check:true` shell call that omits both
`timeout` and `background` can move to a managed job after 30 seconds. That handoff isn't
a passing check. Other eligible shell commands move after 60 seconds in interactive sessions
and in unattended runs without an explicit timeout. A positive `shell.auto_background_secs`
takes precedence. The handoff notice omits commands longer than 256 bytes, not their output.

If the volume is full when opening an output artifact, the shell can still start with bounded
in-memory capture (foreground head/tail or background ring). Dial flags the artifact failure,
reports retained and omitted bytes on output reads, and preserves the process status separately.
An output delivery error does **not** mean the command did not run. Other artifact open errors
still prevent launch. This fallback cannot help if scratch files or job state cannot be created.

Foreground output links say `partial` if capture stopped before EOF or the artifact omitted
bytes. `complete` describes the output, not whether the command succeeded. For successful
exit-zero commands whose full output is shown inline, Dial can omit the generated link while
keeping the artifact reference in the structured result. Failed commands keep their links.

For downloads, set a deadline in the transfer itself (for example, `curl --max-time 120`),
especially for background jobs: timing out a job wait does not stop the transfer. Check the partial
file's size or the job's output before waiting again. Increase the deadline only when the observed
progress justifies it and the remaining task budget allows it.

After a command exits, output cleanup waits at most 300 ms for EOF and makes a final bounded
nonblocking read even if scheduling consumed that allowance. Already-ready output and EOF are
retained; a pipe still held open is reported as incomplete capture, not silently accepted as success.

The sandbox may deny network access or writes outside the project. On Unix, Dial sets `TMPDIR`
to the workspace's `.tmp` directory when launching the shell. Use `"$TMPDIR"` for temporary files
instead of hard-coding `/tmp`. A failed foreground command that reports a recognized permission or
read-only write error at `/tmp` may get this suggestion. It does not identify the cause of the
denial or change sandbox access, exit status, or the captured output. Do not retry a denied command
unchanged; adapt it to the sandbox or explain the limitation.

### Following a command

Use `data.execution_id` to connect a shell launch to its receipts across foreground-to-job
handoff, output reads and waits. Reusing a job name starts a different execution. The ID is
not a control handle. Keep using the job name and the returned `next_cursor` for incremental reads.

For recognized diagnostics, completed pipe receipts can include `data.output_index`. It counts
signals and samples the first six one-based **raw** line numbers per kind. Use them with the
complete output artifact, not the folded preview. `partial` marks interrupted capture, skipped
binary or overlong lines, or output beyond 100,000 lines. These hints and parsed test totals
never determine exit status. A failed command can also suggest checking the project's test
wrapper, package scripts or Python environment. Dial doesn't run those suggestions automatically.

A plain job wait can return early on a possible Cargo lock or input prompt without consuming
output. Inspect the job before responding. Use `until_exit: true` to skip these early returns.
Desktop keeps the first recognized error visible on a collapsed failed command; open the
source link to jump to its line or expand the command for the receipt.

Coordinated sessions and workers can share simple, identical foreground checks on the same
Git source snapshot and working directory. A shared result is labeled and never counts as local
verification. Repeat the command to launch locally. Explicit `check: true`, pipelines, custom
launch options and unrecognized invocations aren't shared. A source match does not guarantee
identical environments or ignored files.

## Exit status and inspection results

By default only exit 0 succeeds. For a foreground inspection with documented nonzero results,
set `expected_exit_codes`, for example:

```json
{"command":"grep needle file.txt","expected_exit_codes":[0,1]}
```

This accepts grep's match/no-match results, but exit 2 remains an error. The raw exit code and
output are preserved; accepted nonzero results are labeled and the requested codes are included
in result data. No output-text heuristic can turn a command into success. Do not use this to
ignore unexpected errors or missing prerequisites. Use native `grep`/`glob` for ordinary lookups.

The list contains 1–8 integers in 0–255. It is refused with `check:true`, `background:true`,
`pty:true` or `trace:true`; explicit-code commands stay foreground even during automatic adoption
or steering, unless they look [stuck](background-services.md#stuck-jobs). They retain their timeout and cancellation controls. Capture failures and uncertain
cleanup remain failures.
Acceptance checks still require the actual successful exit, not an accepted inspection result.

For foreground inspection, select the final output view without adding a shell pipeline:
`output: {"head": 20}`, `output: {"tail": 20}`, or
`output: {"pattern": "error|warning", "context": 2, "limit": 20}`. The view numbers lines
from the complete retained log. It does not change the command's exit status or raw artifact.
On failure or when Dial cannot safely select from a complete capture, the ordinary bounded
output is shown instead. This option is not for check, background, PTY, or trace calls.

For compound commands, the shell status belongs to the final executed step. Dial warns when
recognized failure output (such as a Python traceback) appears despite exit 0, without changing
the process status. Split independent inspections and use `&&` for dependent work rather than
masking errors with `|| true`.
For optional file discovery, use `search.paths` with a `pattern` and directory `path`; zero
matches is a normal result. With shell hints enabled and path search offered, a failed inspection
containing a simple wildcard `ls` can suggest this lookup without rerunning the command or
changing its status. Verification checks do not get this hint.

`trace: true` (Linux with `strace` installed) runs the command under `strace -f` and appends a
summary: programs executed, abnormal exits and fatal signals, paths looked up but not found,
permission failures, network connects and binds, and files written and read. Library, locale and
interpreter search probes are filtered out, and the summary reports how many were. The raw trace
stays under `.tmp/` for `grep`. Tracing cannot be combined with `background`, `pty` or `session`.
On other platforms, or without `strace`, the call is refused and nothing runs.

Dial leaves `trace`, `session` and `pty` out of the offered `bash` parameters when the platform,
the shell backend or `shell.no_pty` rules them out. A call that passes one anyway is still refused.

System Bash enriches missing-command diagnostics for known Python, pip and Node alternatives using
builtin lookup in the failing command's current PATH/cwd; it never runs a candidate to probe it.
Availability is not compatibility. Existing operator missing-command handlers and ERR traps are
preserved. Bash 3 uses a conservative simple-command fallback, so conditional failures and complex
syntax can omit the hint. Embedded and PowerShell backends do not invent host-PATH
evidence for their results. Recovery guidance uses supplied availability instead of probing again;
when no evidence is present, alternatives should be checked together once after correcting the cause.

Dev-policy and unsandboxed child environments use an explicit runtime/toolchain allowlist,
rather than guessing secrets from variable names. Unknown inherited variables and credential-
bearing URL values are excluded. MCP operator-configured `env` entries are applied separately
as explicit grants; do not place credentials there unless the server is trusted to receive them.
This environment filtering does not turn an approved unsandboxed command into a sandbox.

## Changed files and long scripts

A finished foreground command lists what it added or changed in its working directory: the size of
each new file, the number of entries in each new directory, and the directory's own files whose
content was rewritten. Up to two small text files also show their first three lines as one quoted
string (at most 160 characters), so a separate `cat` is often unnecessary. Dial never previews files
that look private by name, are readable only by their owner, contain a recognized credential, or are
binary, linked or larger than 64 KiB. A check lists only new files, without previews, so repeated
results stay comparable.
None of this counts as a check.

For a single interpreter reading a quoted heredoc of 1,000–65,536 bytes (`python3 - <<'EOF'`),
Dial can save the script under `.tmp/scripts/` and show the command that runs the file. A small
fix then needs an edit, not the whole script again. Python reruns preserve `-u` and `-B` flags.
An edited copy is never overwritten, and the newest 32 are kept. For a failed foreground Python
heredoc, even a short one, Dial can show the missing source line for the innermost `<stdin>`
traceback frame. Scripts with recognized credentials are neither saved nor used for that hint.

A passed `check:true` command of 200 bytes or more is saved for the turn as `saved-check-N` when
`verify` is available, unless it used its own `cwd` or `session`. Rerun it with
`verify {"targets":["saved-check-N"]}`. It is never run automatically.

## Interactive programs

For a terminal application (curses, a TUI, a REPL or an interactive CLI), call `bash` with `{"command":"<actual command>","pty":true}`. This allocates a terminal at launch through the existing managed `bg` runner. Without explicit readiness, startup observes the existing job for up to one second after spawn (ending sooner on observed exit), then returns its rendered screen and structured `job` data (`name`, `pid`, `terminal`) with process/capture facts. Exit-reader settlement can add up to 300 ms, plus spawn and scheduling overhead. An observed early nonzero or signal exit is an error, not a successful launch receipt. Use the returned name with `bg` `output`, `input`, `wait`, `resize` and `kill`; discover/load `bg` first if it is deferred. For example, `{"action":"input","name":"<returned name>","text":"help\n"}` sends input, and `{"action":"wait","name":"<returned name>","timeout":5}` waits up to five seconds without killing the job.

PTY mode is opt-in (`pty` omitted or false retains the pipe behavior). It always returns a managed job, regardless of `background`, `async` or the automatic-background threshold. Explicit `timeout` and named `session` are rejected before launch in this mode: use `bg wait` for bounded observation and `bg kill` to stop the job. There is no implicit process deadline for a PTY job. A running pipe process is never converted or rerun automatically in a terminal.

For an explicit job name or initial terminal dimensions, use `bg` directly: `{"action":"start","name":"app","command":"<actual command>","pty":true,"rows":30,"cols":100}`. `bash -i` changes shell mode but does not allocate a terminal. A failed pipe launch is not a reason to change application code to bypass its interactive path or hand the task back untested.

If a completed command reports a terminal requirement after a nonterminal launch, shared parent/worker recovery distinguishes that diagnostic from the observed launch facts and offers an eligible terminal-backed route. Closed-input diagnostics instead point to `bg` with `stdin: true` when available; needing input does not necessarily mean needing a terminal. Deferred tools must be loaded before use. Disabled, excluded or unsupported routes remain boundaries, not reasons to install tools, change application code or try a wrapper. Advice is not permission and does not replay the command: inspect possible effects and retain its target, command and working directory. Named-session state cannot be migrated into a fresh PTY job.

A running job and its initial screen do not establish readiness or prove the application worked. Observe that existing job with `bg output` or `bg wait` rather than starting a duplicate. A successful observation call does not mean its child exited successfully; exit status, running state, readiness and behavior verification remain separate. Startup observation sends no input, replays no command and is interruptible. Explicit `ready` requests retain their own wait semantics; ordinary pipe starts remain asynchronous. Unknown effects, interrupted execution and incomplete capture retain their existing recovery restrictions. Printed diagnostic text never changes execution status or grants a retry.

Tool allowlists, `shell.no_pty`, sandbox policy, platform support and approvals still apply. PTY launches do not receive the read-only inspection exemption: a terminal can enable pagers or interactive actions, so even an inspection command follows ordinary approval policy and is refused in read-only mode. Discovering a tool does not grant permission to execute it; a refusal is a boundary, not a reason to use a shell wrapper to evade it. Session-owned jobs stop when the Dial session ends.

## Shell backends

Set `shell.backend` in Settings (Tools tab) or in `config.toml`:

- `auto` (default): Dial's built-in shell on every OS, regardless of installed system shells. Without the `embedded-shell` build feature, it falls back to system Bash, then PowerShell on Windows. System Bash discovery uses `/bin/bash` on Unix; on Windows, Git for Windows' `bash.exe` from `%ProgramFiles%\Git\bin`, `%ProgramFiles(x86)%\Git\bin`, `%LOCALAPPDATA%\Programs\Git\bin`, or PATH. A Git installation is recognized by its `cmd\git.exe` beside `bin\bash.exe`, so WSL's `bash.exe` launcher is never used.
- `system`: bash only. On Windows this means Git Bash; it fails with an actionable message when no bash is found.
- `embedded`: Dial's built-in shell. It needs no system bash, so it works on minimal systems and containers.
- `powershell`: Windows only. Runs commands in Windows PowerShell. Elsewhere it fails with a clear message.

The active shell is shown in the start-up banner (the `shell` row), for example `bash (C:\Program Files\Git\bin\bash.exe)`, `built-in shell`, or `PowerShell`.

The built-in shell runs as a child process of `dial` itself (no extra install). It is included in the default build; a build without the `embedded-shell` feature reports a clear error if `embedded` is selected. Its builtins and utilities run inside that host child process, not as separate programs, so on macOS and Linux they inherit the OS sandbox applied to the process: the sandbox grants the running `dial` binary read and execute access, and every builtin or utility runs under the same sandbox rules as the system shell and the commands it starts.

On Unix, a managed embedded shell checks once a second that its direct parent is still present. If that parent exits unexpectedly, the host stops itself and, when it leads its own process group, that group. Persistent jobs watch their separate durable owner, so quitting Desktop does not end them. Descendants that leave the group are not covered.

The built-in shell provides the POSIX shell language (pipelines, redirections, `&&`/`||`, variables, `$(( ))`, globs, functions, `case`/`if`/`for`/`while`) with the standard shell builtins (`cd`, `echo`, `printf`, `test`/`[`, `export`, `read`, and so on). Dial also ships these commands so scripts run without GNU or BSD coreutils:

- files: `basename`, `cat`, `cp`, `dirname`, `find`, `head`, `ls`, `mkdir`, `mktemp`, `mv`, `realpath`, `rm`, `tail`, `touch`, `wc`
- text and streams: `cut`, `env`, `grep`, `sed`, `seq`, `sort`, `tee`, `tr`, `uniq`, `xargs`
- processes: `kill`, `wait` and `which` on every OS, and `sleep` on Windows only (Windows has no system `sleep`; Unix keeps the system one)

Bundled utilities resolve before `PATH`; installing GNU/BSD coreutils does not replace them for the options they support. When a bundled utility is given an option or argument outside its subset (for example `grep -P`, `sed -i` or `find -newer`), it runs nothing itself and the program of the same name on `PATH` runs instead with the same arguments, input and redirections; only when `PATH` has none does the command fail with a usage error (exit 2). So the same script behaves identically everywhere within the bundled subset, and beyond it depends on the host's utilities. Other commands such as `git` and `node` still need to be installed and are looked up on `PATH`. Run `<command> --help` for a bundled utility's supported options. Select `shell.backend = "system"` when a script requires the host's shell and utilities.

When no visible `python3` resolves, builds with bundled CPython can append its launcher directory to the child shell's `PATH`. Persistent workers and one-shot commands use the same fallback. Existing executables take precedence, and the system `PATH` is unchanged. Launch diagnostics (`shell_backend`, `python3_source`) describe setup, not proof that a command ran Python.

`xargs` and `find -exec` dispatch argument vectors through the shell engine, so they can call shell functions and bundled utilities as well as external programs. Arguments are passed as values, not reparsed as shell source. Each invocation gets a copy of the shell state; changing its directory or variables does not change the calling shell. `xargs` commands read from the null device, while `find -exec` inherits stdin. `find -print0 | xargs -0 ...` preserves spaces and newlines in filenames.

Limits of the built-in shell:

- Utilities implement documented subsets, not every GNU/BSD option; see above for what happens outside them. `grep` supports `-E`, `-F`, repeated `-e`, `-q`, `-h`/`-H`, `-o`, `-x`, `-w` and `-s` alongside its basic matching options. `head -c N` supports byte-limited output, and `tail -n +N` prints from line N. `cp` and `rm` accept `-R` as well as `-r`, and `cp`/`mv` accept `-f`.
- `sed` supports `p`, `d`, and `s/RE/REPLACEMENT/` with `g`, `p`, `i` and numeric occurrence flags; `-n`, repeated `-e`, numeric/`$`/regex addresses and address ranges are supported. Hold space, labels, in-place editing and other sed commands run the system `sed` from `PATH` when there is one.
- `kill` defaults to `TERM`, as Bash does. On Unix it sends the real signal to the named PID, or to the process group for `kill -- -PGID`; it does not signal a PID's children. Windows has no signals: any signal other than 0 terminates the named process and its descendants (so `npx.cmd` takes its `node.exe` with it), and the job's status is 128 plus the signal number. `kill %N` and `kill $!` signal every external process the job started and end the job itself, including a loop of builtins. `kill -0` checks that a process exists. `which` searches `PATH` (with `PATHEXT` on Windows) and does not report bundled utilities. `mktemp` supports `-d` and `-p DIR`; `realpath` supports `-e` and `-m`; `seq` supports `-w` and `-s`; other options are handed to the `PATH` program as described above.
- `grep` translates basic regex operators by default: `(` is literal, `\(` opens a group, and `\|` alternates. With `grep -E`, use Rust regex syntax directly (`(` opens a group and `|` alternates). `grep` and `sed` do not implement the full POSIX regex grammars.
- `find` supports one root, `-name`, `-type f/d`, `-maxdepth`, `-print`, `-print0`, and `-exec ... \;` / `-exec ... {} +`; it does not implement Boolean expressions. `xargs` supports `-0`, `-r`, `-n` and `-I`, not parallel execution.
- `find` tests must precede actions, and repeated tests are rejected rather than silently overwritten. `xargs` collects its input before dispatch, so use finite input lists. Command arguments use UTF-8 strings; this is not a byte-transparent replacement for every Unix utility.
- `$!` after `cmd &` is never empty. It names the job's external process (for a pipeline, its last external member; for a subshell, its first external child), waiting up to one second for that process to start. A job that starts no external process (a builtin loop, or `sleep N &` on Windows, where `sleep` is in-process) gets a virtual PID in `0x40000000..=0x7FFFFFFF`, which no real process uses; `kill` and `wait` accept it, but `ps` and other programs do not know it. `wait PID` and `wait %N` return that job's exit status (127 for an unknown PID or job); `wait` with no operands waits for every job and returns 0; `wait -n` returns the status of the next job to finish (127 with no jobs); `wait -p VAR` stores the PID waited for; `-f` is accepted. `/dev/tcp/HOST/PORT` and `/dev/udp/HOST/PORT` redirections work as in Bash (no connect timeout, numeric ports only). On Windows, sockets are relayed through pipes for external commands: bytes a child does not read may be lost, and UDP datagram boundaries are not kept.
- On Windows, `sandbox.mode = "dev"` uses Low integrity; `strict` or disabled network uses an AppContainer. `off` (the default) is unconfined. These policies also apply to the embedded host and commands it starts; selecting embedded execution does not bypass confinement. See [Windows security](windows.md#security).

## Per-session Cargo build output

Commands Dial runs (`bash`, the built-in shell and background shell jobs) set `CARGO_TARGET_DIR` to a directory unique to the session: `<workspace>/.tmp/cargo-target/<session id>`. Concurrent sessions therefore stop contending for one `target/` build lock. The directory is fixed per session, not per command, so builds reuse their cache. It lives in the workspace scratch directory, which the sandbox already allows Dial to write.

- Each command Dial runs refreshes a `.dial-last-used` marker in an existing session directory. A new session that has no directory yet takes over (renames) the most recently used directory of another session idle for at least 30 minutes, so its first build is incremental rather than cold. When a session starts, other sessions' directories unused for three days are deleted in the background, so finished sessions do not keep gigabytes of build output indefinitely. Live workspaces and their clones retain a shared session lease; adoption/pruning requires exclusive ownership through the rename/removal. Existing native and cross-target profile `.cargo-lock` files are locked through maintenance too; unreadable or ambiguous layouts are skipped. Lease acquisition errors refuse workspace setup rather than exporting an unprotected target. Resuming a session keeps its directory and its warm cache.
- After adoption, background cleanup keeps up to **16 GiB** of other idle, Dial-marked Cargo targets per workspace, preferring newer caches that fit. Set `DIAL_CARGO_IDLE_MIB` in Dial's environment to change the limit in MiB (`0` retains no nonempty eligible caches). When free space is known, the limit is also capped at one quarter of the available bytes above a 512 MiB reserve. This counts logical file sizes, including each hard link. It excludes active, locked, recently used (under 30 minutes), and adopted targets, so this is not a hard limit on total disk usage. The three-day expiration still applies.

- With less than **512 MiB** available on the session target volume, Dial refuses recognized direct Cargo builds (including `check`, `clippy` and `test`) before launch. Free space or select another target volume. This is a last-resort check, not an estimate of build size. Cleanup, explicit target overrides, named shell sessions and unknown free space do not trigger it. Scripts and wrappers can still run builds.
- An explicit `CARGO_TARGET_DIR` in Dial's inherited environment or named-shell state is kept as is.
- A `--target-dir` flag on a Cargo command still wins, because Cargo applies it after the environment.
- Copied workers (`isolation = "copy"`) run in their own root, so they get their own directory under that copy.
- The setting applies only to commands Dial starts. It does not change your global environment or shell profile.

## Named embedded sessions

With the embedded backend (including the default `auto` in standard builds), a `bash` call may supply `session` to retain its
working directory and exported string variables for later calls in this Dial workspace. Named
sessions reject overlapping commands, including while a command is owned by a background job.
Explicit and automatic background handoff retain the session claim until the job settles.
Normal completion publishes state even for a nonzero exit code; cancellation, timeout, a signal
or an incomplete state exchange invalidates it. Functions, unexported variables and process-restart
persistence are not retained. Protected host variables and credentials are excluded, and each
command keeps the ordinary sandbox policy. Saved exports contain only changes from the host's
inherited environment, so unchanged runner variables do not consume the 128-variable, 256 KiB
state budget. Previously retained session changes remain available on later commands.

## Output minimizer

With `shell.minimize_output = true` (default), foreground `bash` output of a recognised noisy command is shrunk before the model reads it. A filter applies when the command is one simple command (optionally with leading `NAME=value` assignments or `2>&1`), or a sequence (`a && b`, `a; b`) whose segments are `cd` or recognised commands that all select the same filter, such as `cd web && npm install` or `cargo check && cargo test`. Mixed sequences, pipelines, redirections and substitutions are never filtered.

| Command | Dropped | Collapsed |
|---|---|---|
| `cargo build/check/clippy/test/run/doc/bench/nextest/install/fetch` | `Compiling`, `Checking`, `Fresh`, `Documenting`, `Downloaded`, index updates | runs of `test ... ok` / nextest `PASS` |
| `git status` | `(use "git ..." ...)` hints, `hint:` lines | |
| `git push/pull/fetch/clone` | object-transfer progress, `hint:` lines | |
| `git commit/checkout/switch/merge/rebase/...` | `hint:` lines | |
| `npm`/`pnpm` install-like, `yarn` install | notices, funding and audit lines, progress | |
| `pytest`, `python -m pytest` | session header, progress dots | `PASSED` lines |
| `go test` | `=== RUN` / `PAUSE` / `CONT` | `--- PASS`, `ok pkg` |
| `pip install`, `python -m pip install`, `uv pip install`, `uv sync`, `uv add` | `Collecting`, `Downloading`, `Using cached`, `Requirement already satisfied`, wheel-build and progress-bar lines | |
| `jest`, `vitest`, `npx`/`bunx jest`/`vitest` | | `PASS` / `✓` lines |

For every command, ANSI escape sequences are stripped and carriage-return progress redraws are reduced to their last frame. After one of the filters above, a run of five or more identical lines (a lock wait or retry message printed over and over) is folded to one copy and `[... N more identical lines folded by the output filter ...]`. Lines that differ in any character, numbers included, are never folded, and output of commands without a filter (file contents, diffs, listings) is never folded.

The same filter can fold five or more byte-identical blocks of two to eight complete lines
when the run saves enough space. Blank lines and recognized diagnostics prevent block folding.

Guarantees: a line mentioning error, warning, panic, fail, traceback, exception or fatal is never dropped or collapsed by the minimizer (a frame overwritten by a carriage return that carries one is kept on its own line), with one exception: a test run (`cargo test`/`nextest`, `pytest`, `jest`/`vitest`, `go test`) whose only such lines are passing runner summaries is replaced by one line, for example `test result: ok. 412 passed; 0 failed; 3 ignored (9 suites; passing run summarized by the output filter)`. Any warning, failure, panic or error keeps the line-by-line filter. The exit status and the `[exit code: N]` line are untouched; the result is used only if it saves at least 256 bytes and a tenth of the output. The text gains a line `[output filtered (cargo): 41230 -> 3810 bytes; ...]` and the `[complete output: artifact://...]` link still holds the raw output, readable with `read`. The foreground shell's inline preview keeps 4 KiB from the beginning and 4 KiB from the end, plus bounded middle diagnostics and explicit omission counts. Complete artifact spooling is independent of this preview bound. Longer output is filtered from the complete copy in its artifact (up to 4 MiB) when nothing was elided, and the filtered text is used only if it fits the inline view; otherwise the head-and-tail view, with its middle diagnostics, is shown. Without an artifact store (so the raw output could not be recovered), or after a capture or artifact error, nothing is filtered. Background (`bg`) output is minimized only when a finished job's complete output is read at once. A failed recognised command starts with a `[failure digest: …]` block: for test runs, each failing test (up to 10) with up to 8 lines of its panic or assertion detail, otherwise the first error lines with their locations. The digest is omitted only when every one of its lines is already visible near the top of the shown output.

If a diagnostic crosses the eight-line cutoff or follows noisy setup output, the digest
can keep its heading and up to three following detail lines, with a hard limit of twelve
detail lines per test. Rust panic headers work with or without a numeric thread ID.
Vitest `FAIL … > …` reports also start test blocks.
Captured Rust panics and recognized assertions take priority over earlier retry
messages in the extra space. Uncaptured Rust panics can keep up to three following
detail lines. At most ten failing summaries are included, with an omitted count.

A compound command or pipeline (`step 2>&1; ls`, `make | tail`) reports the status of its last step, so an earlier step can fail behind `[exit code: 0]`. When such a command exits zero but its output contains a recognised failure line (the digest's error and test-failure forms, or the shell's own `command not found`/`not found` report), the result gains `[exit 0 is the last step's status; earlier output reports a failure: …]` with at most two of those lines. It is an observation, not a changed status: the exit code stays 0 and nothing is retried. A sole command's zero status is its own and never gets the note.

A command that exits 127 because a program is missing (`bash: NAME: command not found`, zsh's `command not found: NAME`, or dash's `sh: 1: NAME: not found`) gets a `missing_program` notice. For common programs it names a known substitute or the providing package, for example `od -A x -t x1z` for `xxd`, `dpkg-dev` for `dpkg-source`, and JavaScript `eval` or `perl` for a missing Python. These are suggestions only: whether the substitute exists in that environment is not checked, and nothing is installed.

## Git guard

`shell.git_guard` refuses git commands that discard uncommitted work, so agents sharing one checkout cannot destroy each other's edits:

- `workers` (default): the guard applies to delegated workers that edit the parent's live checkout (tasks that are not `isolation: "copy"`). The main agent and isolated copies are not restricted.
- `always`: every `bash` and `bg` command is guarded.
- `off`: never.

Refused forms: `git stash` (push, save, drop, clear, pop, apply; `list`, `show`, `create`, `store` run), `git reset --hard`, `git checkout -f`, `git checkout .`/`:/`/`*`, `git checkout -- <path>` (and `git checkout <path>` when a file of that name exists), `git restore` of the working tree (`--staged` alone is fine), `git checkout <rev> -- <path>` and `git checkout <rev> <path>` (they overwrite the file with the revision's copy), `git rm -f`, `git checkout-index -f`, `git clean -f` (not with `-n`; also `git -c clean.requireForce=false clean`), and `git switch -f`/`--discard-changes`. Forms that keep work run normally: `git reset`, `--soft`, `--mixed`, `git reset <path>`, `git checkout -b`, `git checkout --ours|--theirs -- <path>`, `git restore --staged`, `git clean -n`.

The command is read before it runs, following `-C <dir>`, `-c k=v` and other global options, a preceding `cd`, `env`/`command`/`exec`/`nohup`/`builtin` and `timeout`/`sudo`/`doas`/`nice`/`ionice`/`stdbuf` wrappers, `sh -c '...'` scripts, subshells and `if`/`while` bodies. A git command whose directory resolves outside every workspace root is allowed (it is another repository). Only clear matches are refused: a script that cannot be lexed (unterminated quote), `git` reached through a variable, alias or script file, and arguments that need expansion are never refused on a guess. The refusal is a blocked tool error naming the form and the safe alternatives; to proceed, ask the user to run it or to set `shell.git_guard = "off"`, or run the worker isolated.

## Undo for shell changes

Tool edits are checkpointed before they happen; a shell command's effects are not. With
`shell.undo_snapshot = true` (on by default; **Settings → Tools → Shell → Undo shell changes**)
`/undo` and `/undo files` also restore most files that `bash` changed. Set it to `false` to skip
the copy, in which case `/undo` leaves files that `bash` changed as they are:

- Before a turn's first `bash` command that may change files, Dial copies the project's source
  files into the session's private checkpoint storage. Read-only commands (`ls`, `git status`,
  `git diff` and similar) never trigger a copy.
- After each such command, files that changed while it ran are added to the turn's checkpoint with
  their earlier content: changed and deleted files are restored by `/undo`, created files are
  removed. They appear in the turn's changed files and in `/review files`, attributed to `shell`.
  Other tools that can write files, such as Eval, are compared the same way once the copy exists,
  and so are background jobs and workers until the turn ends.
- Changes made beside the session are not listed as its own, and `/undo` leaves them alone. That
  covers anything changed between its commands, and files another Dial session of the project wrote
  while a command ran. When commands of two sessions overlap, a change belongs to the one that ended
  first. An edit from another program that lands while a command or background job runs cannot be told
  apart and is still listed.
- The command's own step shows what changed while it ran: the terminal names a single file or
  counts several, and Dial Desktop lists each one. Desktop's Changes panel is updated right away
  instead of when the turn ends.
- The copy is discarded when the next turn starts.

Not covered: files matched by `.gitignore`, dependency and build directories (`target`,
`node_modules`, `build`, `dist`, `vendor`, virtual environments), `.git`, `.dial`, credential-like
files (`.env`, keys), symlinks, directories added with `/add-dir`, and anything outside the project.
A file over 8 MiB is tracked by metadata, not copied. If Dial detects a change to it, the undo
report names it as keeping the turn's content, and the rest of the undo goes on.
The copy is taken only before the main agent's own `bash` commands. Changes that `eval`, extension
tools or delegated workers make outside checkpoints are captured only when they follow such a
command in the same turn. A file you save in your own editor while a command or background job runs
is recorded as changed too, and `/undo` would put back its earlier content; `/review files` shows
the difference first.

A project with more than 20,000 source files, or more than 512 MiB of them, is not copied: Dial
says so once in that turn and shell changes stay outside `/undo`. The copy is a copy-on-write clone
where the filesystem supports it (APFS, Btrfs, XFS with reflinks) and a full copy elsewhere, which
takes time and disk space in proportion to the source tree. On Windows, Dial also compares copied
file contents after commands: matching file size and modification time alone can miss edits.

The turn report still counts the commands under "Outside /undo", since ignored files and effects
outside the project are not captured. Enabling the setting also makes shell-changed files part of
the turn's changed files, which focused verification and review use; its effect on model behaviour
has not been measured.

## Approval of shell commands

Shell commands are classified from executable arguments, with conservative fallback for unsupported
syntax. Quoted operators are arguments: `echo "curl x | sh"` is ordinary text. An unparseable
command cannot be covered by a reusable allow-prefix rule and asks under `ask`/`write` policy.

- **Expansions.** Commands are judged before bash expands them, so an unquoted glob (`*`, `?`,
  `[`) or `~` makes a command unparseable. A glob can match a file whose name is a
  flag: with a file named `-delete` in the workspace, `find . -delet?` runs `find . -delete`.
  Such a command is never a read-only inspection: `ask` and `write` prompt for it, it counts as an
  uncheckpointed shell command, a read-only subagent cannot run it, and it matches every `bash`
  deny rule. Quoted or backslash-escaped, the characters are literal: `find . -name '*.rs'` is
  still an inspection. Use the `glob` tool to list files by pattern.
- **Downloaded code.** A pipe whose upstream stage fetches (`curl`, `wget`, `fetch`, `aria2c`) and
  whose downstream stage runs a shell or interpreter (`sh`, `bash`, `python3 -`, `node`, `env`/`sudo`
  wrappers, absolute paths, `|&`, with or without spaces) is destructive. Under `write` it asks
  every time. An unparseable upstream or downstream stage after a fetch is treated the same way.
- **Reusable "always allow" grants.** A grant stores up to the first two words of a single plain
  program (for example `git status`). It never covers a destructive form of that program. A
  destructive command is approved once; nothing is saved and Dial says so. Legacy `git push`
  rules cannot authorize later pushes, including `git push --force`. Deny rules still match every
  form. The saved scope is displayed as words (for example ``allow bash `git status` ``).
- **Automatic verification.** Checks Dial runs after an edit are gated before they start:
  - An explicit `deny` rule blocks a check in every approval mode, generated or configured. The
    check is reported as `permission denied`, not as a failing test.
  - Configured verification commands (from `verification.commands`) follow the shell policy:
    `readonly` refuses them, `ask` prompts unless a grant covers them, `write` asks only for
    destructive forms, and `auto` runs them.
  - Generated checks (built-in syntax, type and test selection derived from project files and
    changed paths) are a trusted boundary and run without a prompt in `ask`, `write` and `auto`.
    `readonly`, plan mode, and explicit `deny` rules still apply.
  - Hermetic evaluation runs use the trusted policy: no prompt, but explicit deny rules and plan
    mode still hold.
- Sandbox policy is unchanged by these rules. Approval decides whether a command starts; the
  sandbox still confines what it can write.
