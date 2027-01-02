# RPC and ACP

`dial rpc` speaks the newline-delimited JSON control protocol on stdin/stdout; `dial acp` exposes ACP v1 over stdio. Stdout is owned by one blocking writer thread. It uses a private unlinked spool when the consumer falls behind, preserving complete ordered frames without changing shared descriptor flags. Protocol producers reserve positions before mapping events, so concurrent notifications and replies cannot reorder.

Unlike the interactive terminal, whose engine runs in the terminal process, Dial Desktop and
other native RPC clients launch this child themselves. Starting another child does not attach
to a running turn or transfer a session's writer lock.

Native RPC can negotiate `ready` with an empty `model` on first run. Clients can list sign-in providers and choose a model without sending an inference request. If the configured model's API key is missing, native RPC still starts and sends a `notice` with the reason. `send` is `refused` until a key is saved or another model is chosen; neither needs a restart. ACP still requires a configured model and its credentials.

`list_models` without `refresh` reads offline listings. With `refresh: true`, the chat list includes available models from the provider scan, even when the signed-in provider has no explicit configuration or its subscription catalog wasn’t written to disk. Discovery does not make an inference request or change the active model.

`--append-system-prompt TEXT` may follow the subcommand (`dial rpc --append-system-prompt …`), so a client that starts the engine can add standing guidance for its own surface; Dial Desktop uses it to tell the model which rich answer blocks it draws. Older engines refuse the flag after `rpc`; clients can check with `dial rpc --append-system-prompt x --help`, which exits 0 only when it is accepted. `--append-system-prompt-local TEXT` gives a shorter version that replaces it while a local model uses the lean profile, including after a model switch.

RPC query methods remain available during active turns; commands that mutate or interrupt the active conversation retain their turn semantics. ACP requests are served by one core worker that runs one turn at a time: a prompt for a session other than the active one is refused until the running turn ends, and the running turn is never cancelled on another session's behalf. ACP permission requests are sent to the client as `session/request_permission`. Negotiated client filesystem methods are supported: when the client offers `fs.writeTextFile`, plain text writes use `fs/write_text_file`; with `fs.readTextFile` too, reads use `fs/read_text_file` so editor buffers are visible. Terminal, authentication and MCP bridge methods remain unsupported and are refused rather than executed with ambient authority. See the [client parity matrix](client-contracts.md#client-parity) and [uncertain editor writes](#uncertain-editor-writes).

[rpc-schema.json](rpc-schema.json) is a hand-maintained JSON Schema (draft 2020-12) of the plain `dial rpc` request, response and event frames; ACP uses JSON-RPC 2.0 and is not covered. Tests in `crates/dial-app/src/rpc/tests.rs` fail when its request methods, event names or limits drift from the implementation (method names are checked against the dispatch arms, event names against every emitted `"event"`). Print mode (`dial --print`) answers exactly one prompt per invocation: the positional words are joined with spaces and piped stdin is appended as context. Piped stdin is read up to 4 MiB; larger input, or a pipe still open after 10 minutes without reaching end-of-file, fails before any request is sent, and nothing is truncated silently. The same 10-minute deadline applies to `--image -`. Stdin is read whenever it is not a terminal, even when the prompt is given as an argument, so a supervisor that leaves stdin open without writing to it (for example `ssh host dial -p …` without `-n`) should redirect it from the null device: `</dev/null`, or `<NUL` on Windows. `--image <path>` (repeatable) attaches images to that prompt through the same pipeline as `@path` in the TUI; if the selected model does not accept image input, the run fails before any request is sent. `--image -` reads one image from stdin instead (PNG, JPEG, GIF or WebP, detected from the leading magic bytes; oversized or non-image input is refused before any request is sent). Stdin then carries image bytes and is not appended as prompt text; a terminal stdin is refused, and at most one `-` is accepted. Stdout is drained before exit. `stream-json` omits repeated full-history snapshots.

Schema definitions do not grant capability: only the methods advertised in this connection's
`ready.methods` are supported. The schema also retains definitions from the retired shared
transport for compatibility.

For an image-bearing tool result, `data.artifact.uri` identifies its retained image. Native clients can request `read_image_artifact {uri}` even during a turn; it returns `media_type` and base64 `data` for a verified PNG, JPEG, GIF or WebP in this project's artifact store. Recovered tool messages carry the references in `dial_images`.

`dial rpc --session-id EXACT_ID` opens an existing saved session in its own stdio process. It requires the exact ID in the launched project and acquires the exclusive journal lock before reporting readiness. It never forks or creates a new chat on contention or a missing ID.

## Print mode and session automation

`dial -p --output-format json "prompt"` emits one result object; `--output-format stream-json`
emits newline-delimited system, text, tool, todo, notice and usage events followed by the result.
The `system` event names the session, model, folder, tools and `approval` mode in force.
Text mode reports the effective approval mode on stderr before sending the prompt. Both JSON formats
include `approval` in the final result when reported. Print and RPC default to `auto`, interactive to `write`.
In `stream-json`, a `result_review` event carries the request, reasoning, reply and usage of Dial's
end-of-turn result review, which runs outside the conversation and is not in the session journal.
JSON modes reserve stdout for JSON. Results include session ID, answer, tool outcomes, usage and duration.
Use `--allow read,edit` for named tool approval instead of blanket `-y`; read-only mode and deny rules
still win. With both a prompt argument and piped stdin, stdin is appended as fenced context.
On Linux, a print run blanks its prompt argument in its own command line once it has been read, so
`ps`, `pgrep -f` and `pkill -f` no longer show or match it. A command the agent runs, such as
`pkill -f qemu` when the prompt mentions qemu, therefore no longer kills Dial itself. Other platforms
still show the prompt; pass it on stdin to keep it out of the process list there.
Print runs offer a smaller tool set than the terminal: `ask` is disabled, and `task`/`message`,
`todo`, `find` and `memory` are listed as loadable instead of offered,
unless `task.prefer_subagents=true` keeps `task`. The model can still `tool_load` any of them.
`eval` stays in the initial offer whenever containment and a cell runtime are available and it
fits the route's core budget (always on hosted routes).
Session `bg` jobs end when a print run exits. Dial warns as soon as one is launched, tells the
model once before the run ends which explicitly started jobs are still running, and refuses
completion for as long as any of them runs, so an answer cannot describe a service that the exit
is about to kill. A server the task needs afterwards should be restarted with
`bg action=start persist=true name=<name>` (without `ready`); otherwise the model should stop it.
A process started with `&` inside a `bash` call (without detaching via `setsid`/`disown`) is
stopped when that call returns. The first attempt to finish after such a command is deferred once
with that advice, unless a later `bg` start or detached launch succeeded. An unattended run counts
Eval assertions as verification only when they are bound with a `dial.read` receipt to a file the
run changed.
Print runs also stop as blocked after `efficiency.evidence_stall_rounds` work rounds without new
independent evidence. A read-only shell command with new output counts as evidence while nothing
has been edited since the last grounded round; after an edit, a changed check verdict or an
independent read must ground the work first.
Exit status: `0` completed, `1` error, `2` incomplete, blocked, needs input, no answer or interrupted, `3` a required tool approval was denied (takes precedence over 2).

`--output-schema FILE` makes the final answer structured: FILE is a JSON Schema checked before any request
(an unreadable, malformed or invalid schema fails the run with no model call). The answer is validated with the
same validator and bounded correction budget (`task.max_schema_retries`) that subagent `output_schema` uses;
fenced JSON is accepted. On success stdout carries the validated compact JSON (text mode prints it; `json` and
`stream-json` put it in a new `structured` field of the result object, next to `text`). A still-invalid answer
prints nothing, reports the validation error on stderr (and in the result's `error` field), and exits `2`.
A turn that ends without an answer (blocked, needs input, incomplete, failed or interrupted) is not validated
or corrected, not even when a correction turn ends that way: it has no `structured` value, its `error` gives the
reason, and it exits `2`. A blocked or needs-input turn keeps its question or blocker as `text`, which text mode prints.
`-o FILE` / `--output-last-message FILE` also writes the final answer (the validated JSON when a schema is in
force) to FILE through an atomic replace. When the turn produces no answer, or the answer fails `--output-schema`, FILE is neither created nor
overwritten. If the answer cannot be written (for example, its directory is missing), the result still
carries the answer and session ID, sets `error_kind: "output_file"`, names the failed write in `error`, and exits `1`.
These flags apply to one-shot print mode; `dial sessions pack` keeps its own `-o`.

`dial review [--uncommitted | --base BRANCH | --commit SHA | PROMPT...]` runs the TUI `/review` workflow
non-interactively. With no target it reviews the uncommitted changes. The four target kinds are mutually
exclusive (clap rejects combinations), and refs must be single words. The target is frozen by the same review
code the TUI uses. The run is read-only: the approval policy is forced to `readonly` and reviewers have no
write tools. It honours `--output-format` and `-o` on the subcommand, as well as root
`--output-format`, `--mode text|json`, and `--allow` (which cannot override read-only mode).
It uses the print exit codes.

`dial sessions` lists this project's sessions by latest activity (`--all` lists every project). On a
terminal it prints a table (id, relative age, message count, title, and project with `--all`) with
the resume and export commands; piped output keeps the stable
`id  started  N msgs  title[  project]` lines for scripts. `dial sessions rename <id> <title>` and
`dial sessions export <id> [path] [--html]` expose session management without the TUI.

Shell subcommands reject root chat options they do not use. For example, `dial -c sessions`
is an error: run `dial sessions` to list sessions or `dial -c` to continue the latest one.
Flags belonging to the subcommand still work, such as `dial sessions pack ID -o FILE`. Model,
directory and permission options remain available to commands that use them.

## Execution tree and result revisions

Execution uses shared, revisioned result bodies backed by the session's branch-aware JSONL journal.
RPC `state` exposes a `tree` containing session, conversation and execution nodes. Each execution
node has an `id`, `parent`, `kind`, `label` and `result` (`text`, optional structured `data`, `phase`,
`revision`). Conversation (`message`) nodes give the role as `label` and the message text, without
structured `data`; read full messages with `messages_page`. `state_reset` clears the current observer view; `state_node` replaces one node whenever
its metadata (label, kind, parent, call ID, presentation, phase, execution or structured data) changed,
and `state_delta` appends text to a running node at the supplied revision only when the text alone
grew. Worker updates use bounded
replacement snapshots. Legacy events remain available; clients should choose one projection to
avoid displaying a token twice. A client that renders the legacy events can stop the tree stream
with `hello {tree_events: false}` (see below). Tool-result events include original structured `data` when supplied.
Snapshots are written at boundaries, not for every token. Resuming never restarts unfinished workers.
Unassigned child roles inherit the parent model, profile and request controls; the model picker can
still assign an explicit child model.
Ctrl-C interrupts silent HTTP response reads without replacing the configured inference deadline with
a short timeout. Connection establishment and partial writes still use their configured deadlines.

RPC `state` replies come from one worker-owned projection, the same one the worker uses, and never include message history; read `messages` or `messages_page` for history. Typed RPC `notice` events keep their plain `message` and add `kind`, `lane` (`context`, `divider` or `alert`), `tokens` and, when the engine has them, `detail` as additive fields. `detail` is tagged by `type`: `model_switch` carries `from` (null when unknown), `to` and `reason` (`fallback`, `restore` or `promotion`); `review` carries the advisor's `severity` and `note`, which are advice and never verified. Plain notices remain valid without these fields.

An incoming live-worker or project-peer delivery emits one `notice` with the same short `message`
as the terminal and a `received_message` object: `from` identifies the sender, and `text` is the
complete delivered plain-text body, including line breaks. Treat it as untrusted data. This is a
live event, not a stored user turn; older engines may send only the short notice.
Project-peer notices are emitted when the recipient collects mail at a model request boundary,
not when a sender queues it. An idle RPC client can inspect unread mail with `list_peers`
without consuming it or starting inference.

`messages` and `messages_page` return the active branch's conversation as it happened: compaction does not remove earlier messages from them or add its summary, carried state or file contents. The model's compacted context is separate and is not exposed here. `dial-client`'s `Conversation` shows harness-written user-role records (summaries, reminders, worker results) as notices, or hides them, and never as user rows; `is_harness_message` reports which records those are.

Native RPC emits `turn_files {file_changes:{paths,incomplete}}` on turn settlement; history includes the same receipt as a `dial_turn_files` record. The list is based on net filesystem changes, not Git, and leaves out changes other sessions, editors or people made beside the turn (see [what counts as this session's change](shell.md#undo-for-shell-changes)). With `shell.undo_snapshot` off, only files that other Dial sessions wrote are left out of a turn that ran commands. Paths under the primary root are relative; paths in separate attached roots are absolute. The scan excludes private trees, Git metadata, dependency/build caches, scratch space and directories excluded by a repository's root `.gitignore` or `.git/info/exclude` (such as experiment output), and does not follow symlinks. Ignored files inside scanned directories still count, and nested `.gitignore` files are not read. A non-null `incomplete` explains why the list could not be confirmed. Older turns may have only tool receipts; missing coverage is not evidence of zero changes.

For a persisted native turn, `run_started` carries a journal-generated `run_id` after the
owning session durably records admission. It contains no prompt or token. Correlate it using
the event's `session_id` and `request_id`, not an ID in tool output or model text. The turn
reply carries the same `run_id` on successful dispatch results (including an incomplete outcome),
and `turn_files` carries that ID and `run_terminal {outcome,effects_unknown,step_limit}` after
the terminal journal record is confirmed. An RPC error alone cannot establish the disposition.

`prompt_recorded` follows `run_started` once the user's prompt itself is in the session journal,
before the first request to the main model. A client can then drop its unsent copy of the prompt.
A prompt rejected by a `user_prompt_submit` hook, draft review or an interrupt before that point
gets no `prompt_recorded`. Turns that Dial starts itself do not send it.

An idle `recovery_snapshot` may include `latest_run {run_id,terminal}` for the active branch.
`terminal` has the same three fields, or is null when the outcome is unknown. Legacy and
ephemeral sessions may omit `latest_run`; absence does not mean that no effects occurred. This
is point-in-time evidence, not an event replay cursor or a request deduplication key. Never
automatically retry a mutating request whose disposition is unknown.

Use `run_status {session_id,run_id}` for an exact read after reconnect or restart. The session
must be active; this method never opens or mutates another session. It returns the same bounded
terminal fields (or null) and can find a run on an archived branch of that session. `not_found`
means there is no matching receipt in the active session, not that an action had no effects.

`send_once` is native-only. It takes the usual `send` fields plus the exact active
`session_id` and a caller-chosen `submission_id` (1–128 ASCII letters, digits, underscores or
hyphens). Use only when advertised. On explicit resend with the same ID and identical
parameters it returns `{session_id,run_id,duplicate:true,terminal,events}` instead of running
again. A changed payload or different active session yields `conflict`. The terminal field is
null when the original disposition is unknown: a duplicate response is not a success verdict.
Neither the client nor the engine automatically resends a mutating request. This does not
guarantee exactly-once effects in external tools or services.
Services advertising `ready.features.keyed_send_options` accept `literal` and native strict
`require_slash_command` on `send_once` as on `send`. Strict command admission and literal mode
are mutually exclusive; strict command admission cannot be combined with unattended mode.

`run_status` optionally accepts `after_event` (0, 1 or 2) and adds `events`: a bounded,
per-run metadata outbox, with ordinal 1 for admission and 2 only for a recorded terminal
receipt. The same journal records commit both state and this projection; this is not replay of
stream tokens, prompts, tool traffic, or the service's process-scoped event sequence.

If the connection died before you learned the run ID, use the read-only
`submission_status {session_id,submission_id,after_event?}` with the original key. It returns
the same evidence as `run_status`, without the prompt and without resending. A currently
unavailable or damaged journal is not evidence that the key is available for reuse.

Run records add versioned fields inside existing journal control messages. Opening legacy
journals does not rewrite them; a compatible older writer can still append ordinary messages
without interpreting the run fields, but cannot use `send_once`. Keep the original journal and
companions for rollback. Unknown run-record versions or interior integrity errors fence keyed
admission and lookup rather than treating a missing claim as safe to retry.

`messages_page` accepts an unsigned `offset` or a decimal-string `cursor` (offset takes precedence),
and an unsigned `limit` defaulting to 50 and clamped to 1–500. Invalid types, malformed cursors and
offsets past the snapshot end are errors, not a silent restart at page zero. An offset at the end
returns an empty page with no next offset.

A page also stops at `limits.messages_page_max_bytes` (4 MiB) of serialized messages, so a page of
large records stays well inside the client's 64 MiB frame limit. A single larger record is returned
whole if it fits the hard limit. Follow `next_offset` until it is absent. A record is never
clipped or replaced by a stand-in. A record larger than `limits.message_record_max_bytes` (62 MiB,
the largest frame a page can carry) is not paged: the request whose first record it is fails with
`refused`, and the message names the record's index. Pages before it end at it, so no record is
skipped silently. Clients must treat that refusal as an incomplete history, not as the end of it. To keep
the record's exact stored bytes, call `session_diagnostic` with `{"session_id":"<id>","action":"dump_all"}`: it writes a
private archive of the session's raw journal (the path is in the reply). That archive can contain secrets;
do not share it without review.

## Persistent RPC and ACP transports

`dial rpc` is a persistent version-1 JSON-lines control endpoint. Requests have `id`, `method` and `params`;
responses correlate by `id`, while unsolicited events have `event`. Methods include `send`, `state`,
`messages`, `compact`, `seed_context`, `new_session`, `resume`, `rename`, `plan`, `steer`, `abort`,
`task_start`, `task_status`, `task_message`, `task_cancel`, `approve` and `shutdown`. Also: `set_model` (`provider`, `model_id`; the model must be in the bundled catalog, one of the configured current/role/favorite/profile models, a downloaded local model, or a chat model in a provider listing saved by an earlier `/models` refresh; models whose metadata declares embedding, rerank, image or audio use are refused, and any other selection is an error that leaves the model unchanged. Remote provider listings are not queried), `set_thinking` (`level`, one of the reasoning-effort names, or `default` to drop the session's level so the model's configured or catalog default applies again; unknown names are errors. A model without a `[model_profiles]` entry can still take a level when the bundled catalog or its saved provider listing declares reasoning levels; the profile Dial builds is session-only), `get_session_stats` (session ID, message count, cost, usage and metrics), `get_available_commands` (the built-in slash commands with `kind` `builtin`, then this project's custom commands (`custom`) and enabled skills (`skill`, named `skill:<name>`)), `export` (`format` `html` or `markdown`; optional relative `path` without `..`; default `dial-session-<id>.html` or `.md` in the project root; returns the written `path`), `set_host_tools` and `host_tool_result` (see below).
After a `list_models` refresh, `set_model` resolves the exact `(provider, model_id)` against the same chat choices, including scan-only rows. The client sends the wire ID, not the label or an endpoint. Unknown IDs and known non-chat models leave the current model unchanged.

`new_session` parameters are all optional. `keep_from` names a saved session whose model and reasoning
level the new one starts with, and `keep_folders` (requires `keep_from`) also keeps its extra folders.
`plan_mode` and `approval` set those modes. The conversation, goals and to-dos are never copied.

`export` can run during a turn. It captures the active branch's journaled messages, including the
current prompt if recorded, but not incomplete streaming text. An optional `session_id` binds the
request to that exact active chat. The target must stay inside the project and cannot overwrite an
existing file. Subagent transcripts include the complete records available when read.

For a single live worker, `task_start` accepts the optional `inputs` array described in
[worker draft collaboration](subagents.md#worker-draft-collaboration). `task_status` includes
`collaboration` on collaborating rows, both in the list and for a specific `id`. Its `queued` flag
distinguishes workers waiting to execute from workers using an execution slot; the legacy `status`
for either is `running`. `phase` describes the live wait; `waiting`, `stale`, `unconsumed`, and
`blocked` list output keys, and `outputs` lists current published revision references. Draft
values are not in status. `task_message` still sends text; publication and consumption use the
model's `message` tool.
Clients should require `ready.features.worker_draft_collaboration: true` before sending `inputs`
to an engine. On supporting engines, `task_status` also works during a turn without tree events;
the busy reply covers live workers, not pool reports. Use idle `task_status` to inspect pools.
`task_board` (no params; also answered during a turn) returns the session's
[team board](subagents.md#team-board): `posts`, `open`, `claims`, `checks`, `peers` and
per-worker `counters`. Board text is untrusted worker data, not verification.

Native clients can pass `session_id` to `set_model` and `set_thinking`. A request for a session that is no longer active fails without changing the active session.
When `ready.features.prepare_local_model` is true, a client selecting a managed local model (`provider: "mlx"`, including GGUF) can pass `prepare_local_model: true`. A `local_ready: true` reply means the session server completed startup. A failure returns its diagnostic, not a ready result. No conversation turn is created. Older engines load on the first request.

Native engines that advertise `set_model_selection` in `ready.methods` accept a single session
write for the chat model and its reasoning effort. Send `session_id`, `provider`, `model_id`, and
`level` (an effort name, or `default` for the selected model's configured or catalog default).
Optional `inventory` and `prepare_local_model` work as for `set_model`. The reply is the
`state.current_model` shape, with `local_ready: true` when preparation was requested and succeeded.
A refused selection does not replace the session's saved model or reasoning effort. This method
does not change role defaults or reload settings; `set_model` and `set_thinking` remain available
for independent choices. Clients must not emulate a paired change with two writes on older engines.

`send` text and ACP prompts that start with a custom command (`/name args`) or a skill (`/skill:name task`) are expanded exactly as in the terminal before the turn starts; an unknown skill is an error. A built-in command name (`/compact`, `/model`, …) is refused with an error naming the alternative, rather than sent to the model as if the command had run; clients use the matching method. Text that only happens to start with a slash (a pasted path) is sent as typed.

`send` attachments (native `dial rpc` only): `images` (paths: absolute, `~`, or relative to the workspace root) and `inline_images` (base64 image bytes, for pasted screenshots) attach images to the prompt through the same owner as `dial -p --image`. `@file` references in the text expand as in the terminal. A file that cannot be read, invalid base64, or a model that does not accept image input (`ready.image_input`) fails with `invalid_params` before the turn starts.

With a vision model, an explicit `images` file attachment is labeled with its filename, not its local directory. The inference provider sees that filename. Pasted `inline_images` and tool images do not get this label.

When `ready.features.client_context` is true, `send`, `retry`, and `live_listen` accept a transient
`client_context` object. Dial Desktop sets `collab_mode: true` for turns in the project’s Collab
chat so the model treats informal handoffs as a cue to investigate in the current turn, compare
sources with project context, and bring back a recommendation. Durable facts and corrections use
the configured project memory backend, shared with other sessions for the same project; verified
repository observations can use codebase memory when enabled. The hint neither opens a separate
store nor overrides memory settings, network approvals, or publishing permissions. It doesn't
start turns, publish, or schedule check-ins on its own.

When `ready.features.identity_context` is true, `send`, `retry`, and `live_listen` can carry the
active Identity for one turn. Its AGENTS.md supplies alignment; attached files, cached links, and
enabled project or stack docs supply reference data. The model is asked to consider all configured
categories and use relevant sources, reading listed paths if excerpts are unavailable or incomplete.
Supplying a source does not establish that the answer relied on it.

Desktop local voice: `live_send_held` accepts the current `live_voice_preview.held_token` as `params.token` on explicit user request. Active drafts request a full check; changed words require a new confirmation. Held drafts reuse the checked result. Never send client text. Replaced tokens and speech resuming during the check invalidate the request.

Live voice (`docs/voice.md`): `live_start` (optional `voice`, `instructions`, `muted`), `live_mute` (`muted`), `live_stop`, and `live_listen` (records one utterance and runs it as a turn; not available over ACP). While a live session is active, `send` text gets its instructions, and unmuted answers are read aloud. A successful `live_listen` result includes `playback_started`: when false, listen again without waiting for a `live_speech` event, even if the user has since enabled spoken replies.
Turn results for `send` and `retry` also include `playback_started` when supported; it means the
final answer was queued for speech, not that its audio has already started or finished playing.
A turn that leaves an application watch armed also returns `watching: true`: keep the engine running,
since a fired watch can start an automatic turn for an interactive client.

Clients that schedule automatic speech can track `live_speech_queue` events: add the event's
`delta` to the pending lane count (`1` on first enqueue, `-1` on drain or stop). Wait for zero
before starting an announcement, even if an individual clip's `live_speech` has ended.

Approval responses must name the currently pending `approval_id`; future/stale/replayed decisions fail.
The `approval` event carries `approval_id`, `tool`, `summary` and, when the request belongs to a call card, the call's `call_id`. `approval_resolved` (`approval_id`) follows once the request is decided, so clients can retire it.
When `approval_preview` is present, its `session` and `project` fields describe the available reusable matchers (`null` means that scope is not offered). `unavailableReason` explains why an approval cannot be reused, when known. `undo` says what `/undo` can restore after the call (also in `summary`; older engines omit the field). `always` means the current session, not every project; `project` requests a saved rule. Display metadata does not grant access or change the engine's policy.
Abort and task messaging/cancellation remain usable while inference or an approval wait is active.
Consumers must handle out-of-order response IDs and asynchronous events.

Host tools (`host_tools` capability, native `dial rpc` only): the host declares tools with `set_host_tools` (`tools`: 1–64 entries, each `name` matching `^[a-z0-9_]{1,64}$`, a 1–1024 character `description`, an object `parameters` JSON Schema and an optional `timeout_ms` from 1 to 600000, default 60000; names must be unique and must not collide with built-in tools). A second declaration in the same session is refused, and a refused declaration is not registered. Host tools belong to the session they were declared in: `new_session`, `resume` (of another session), `fork_session` and `close_session` (of the current session) drop them from the session being left and clear the registration, so the host declares again for the session it wants. Parked sessions never hold host tools. The model sees them as ordinary tools with their own schemas and contract identity. Each use needs normal approval (`approval` event) before the host is asked. When the model calls one, the server emits `host_tool_call` (`call_id`, `tool`, `arguments`) and the host answers with `host_tool_result` (`call_id`, then either `output`, a string, or `content`, an array of MCP content blocks, plus optional `is_error`). `content` is rendered as an MCP tool result is: text blocks verbatim, and the first PNG, JPEG, GIF or WebP image whose bytes match its `mimeType` is attached for models that accept images, the way MCP screenshots are. Giving both or neither is refused. `set_host_tools` replies `result_content: true` on engines that accept `content`. Answers name a call that is still pending; stale or unknown `call_id`s are refused. A call with no answer within `timeout_ms` fails with a timeout error to the model; aborting the turn fails the waiting call as cancelled, and so does a session switch that drops the tools. `host_tool_result` is handled by the controller, so it works while a turn is running. ACP does not expose `set_host_tools` or `host_tool_result`: ACP refuses them as unknown methods (`-32601`), and no host tools are offered in ACP sessions.

Host URI schemes (`host_uris` capability, native `dial rpc` only): `set_host_uri_schemes` (`schemes`: up to 16 unique names matching `^[a-z][a-z0-9+.-]{0,31}$`) declares the schemes the host serves. A later call replaces the list, and an empty list stops serving. The built-in and reserved schemes (`file`, `ssh`, `pr`, `issue`, `conflict`, `artifact`, `http`, `https`) are refused. Reading `<scheme>://…` with the `read` tool sends a `host_uri_request` event (`call_id`, `scheme`, `operation` `read`, `url`); the host answers with `host_uri_result` (`call_id`, `output`, `is_error`). Outputs are capped at 256 KiB, and an oversized output is an error. A read with no answer within 30 s, or one that is interrupted, fails. Reads of host schemes need approval, and `offset` and `limit` are rejected. Declarations are dropped on the same session switches as host tools.

Sign-in (`auth` capability, protocol 2 and native `dial rpc` only): `auth_providers` lists providers (`provider`, `name`, `signed_in`, `needs_terminal`; `needs_terminal` now only means the flow asks for typed values). `login` (`provider`) starts a sign-in; its response, sent when the flow finishes, is `{provider, message}`. While it runs the server emits `auth_url` (`provider`, `url`, `instructions`), `auth_progress` (`provider`, `message`) and `auth_prompt` (`provider`, `prompt_id`, `message`, `placeholder`, `allow_empty`, `secret`). `secret` is true when the answer is a credential (an API key, pasted code or cookie), so the client masks the field. Answer a prompt with `auth_code` (`prompt_id`, `code`). `auth_cancel` (`provider`) cancels a running sign-in. `logout` (`provider`) cancels a running sign-in for that provider, then signs out and replies `{provider, message}`. Only one sign-in runs at a time, and an unanswered prompt times out after 600 s. Tokens and entered codes are never echoed: the prompt event carries only its `prompt_id`, and the answer is not repeated in any event or result. Every provider can sign in this way, including those that type an API key, choose a region or paste a cookie.

`auth_providers` includes the Claude and ChatGPT subscriptions (`anthropic` and `openai`); ChatGPT sign-out affects the active account. The optional `key_providers` list gives `{provider, name, key_saved}` for supported hosted endpoints. Pass its opaque `api-key:…` provider ID to `login` to receive a masked API-key prompt. The engine chooses the catalog endpoint, performs its normal provider-specific verification and saves the key. No client-supplied destination is accepted.

`auth_accounts` lists saved accounts for `openai` (ChatGPT) and registered OAuth providers. Pass `provider` and optionally `action` (`list`, `select`, or `remove`). For `select` and `remove`, pass the exact `key` from the list. Removing a ChatGPT account attempts remote revocation and forgets only that registration. By contrast, `dial auth logout openai` asks to forget all local registrations without revoking remote grants.

For custom providers in the saved configuration, `endpoint_keys` lists `{provider, name, key_saved, can_remove}`. Use the returned ID with `login`; the destination comes from the saved configuration. OAuth-only providers are not listed here. Older engines may omit `endpoint_keys`.

`search_keys` lists the web search services Dial can store a key for: `{provider, name, key_saved, can_remove, service, variable, in_environment, key_url}`. `service` is the `web.search_provider` value; `in_environment` means `variable` is set in the engine's environment and overrides a saved key. Pass the `api-key:search:…` ID to `login` or `remove_api_key`; keys are saved without an online check. `search_order` names the providers `auto` would try now, in order. Older engines omit both.

A key-provider entry advertising `can_remove: true` supports `remove_api_key` (`provider`, `confirm: true`). After confirming with the user, pass the same opaque ID. The engine removes only the resolved endpoint’s locally saved key across projects and replies `{provider}`. Environment variables, subscription sign-ins and the key at its issuer remain unchanged. Older engines omit `can_remove`; do not fall back to `logout`.

Provider setup without a chat: `dial rpc --provider-admin` serves only sign-in and key methods. Started without `--dir`, it also serves `get_settings`, `set_setting` and `reset_setting` for the user's own `providers.<id>` endpoints (`get_settings` also takes `providers`), and `list_models` with `refresh: true` as a connection test. It also sets up what applies to every project: `list_extensions`, `extension_action`, `list_skills`, `skill_action` (always `scope: "user"`), `mcp_logout`, `set_setting` for one whole `mcp.<name>` server, and `set_settings` for exactly `provider` and `model` together (`get_settings` reads either). These ignore the working folder's own configuration and skills. A connector row with `needs_project: true` saves a project's path, so installing it here is refused. Other keys, `scope: "project"` and a working folder that saves its own endpoints are refused with `invalid_params`; a second test while one runs is `busy`. With `--dir`, use the project's own engine for these. Check `ready.methods`, because older engines omit them.

MCP sign-in uses the same events: `mcp_login` (`server`) runs `/mcp login` for a configured remote server, with `provider` set to `mcp:<server>` on its events and for `auth_cancel`. It replies `{server, message}` when the flow ends (a local program has no sign-in and is refused; an unknown server is `not_found`). The grant applies when the server reconnects: `apply_settings {reconnect: true}`. `mcp_logout` (`server`) cancels a running sign-in and removes the stored grant, replying `{server, removed}`.

Session administration, models and settings (native `dial rpc` only for the `session_admin` and `settings` groups). These controller methods answer while a turn runs:

- `list_sessions` (`offset`, `limit` 1–500 default 50, `include_empty`): this project's sessions in picker order, pinned first then latest activity. Each entry has `session_id`, `title`, `started`, `updated`, `messages`, `user_messages`, `model`, `parent_id`, `first_message`, `last_message`, `last_answer`, `pinned`, `current` and `open_elsewhere`. The page has `offset`, `total` and `next_offset`. Sessions without a user request are omitted unless `include_empty` is true; the current session is always listed. Over ACP, `session/list` keeps its own ACP shape.
  `last_conversation_activity` orders the list; `journal_updated_at` (also returned as legacy `updated`) includes metadata writes.
- `resolve_session` (`prefix`): returns the unique `{session_id}` across all journals in the project, including empty ones. It never opens a session. Missing prefixes return `not_found`; empty or ambiguous prefixes return `invalid_params`.
- `session_messages` (`session_id`, optional `recent: true`): reads the saved conversation of one
  session of this project without resuming it or claiming its writer lock. Returns `{session_id,
  messages}`. Without `recent`, the reply is the full active branch in the same shape as `messages`;
  an oversized reply returns `refused`. With `recent`, the reply considers only the newest 80
  records and omits records that would exceed a 120 KiB message budget. This is a read-only display
  preview, not a recovery snapshot. Unknown ids return `not_found`.
- `search_sessions` (`query`, optional `limit` 1–1,000 default 50): read-only full-text history
  search through the same local index as `/search`. The nonblank query is capped at 4,096 UTF-8
  bytes after trimming. Returns `{query, limit, hits, has_more}`; hits contain `session_id`,
  `entry_id`, `role`, `snippet`, bounded `preview`, `when` and best-effort `title` (empty when
  unavailable). Increase `limit` to expand the ranked window; refine the query beyond 1,000.
  Each request queries current history, not a stable snapshot. Runs on a bounded connection-owned
  read job while turns continue; saturation returns `busy`, malformed inputs `invalid_params`,
  and index failures `failed`. Search never opens or rewinds a conversation; use `resume` to open one.
- `pin_session` (`session_id`, `pinned`): idempotent; `changed` reports whether anything changed.
- `delete_session` (`session_id`, optional `missing_ok` boolean, default `false`): removes another session of this project together with its pin and the unsent input a terminal saved for it. The active session and journals held by another writer are refused. A session that does not exist is `not_found`; with `missing_ok: true` a session confirmed absent by the exact id lookup returns `{session_id, deleted: false}` instead. Any other failure, including an unreadable journal, stays an error, and `missing_ok` never hides it. The pin is dropped as soon as the journal is gone, even when a side-thread or stream-journal cleanup fails afterwards; that failure is reported as `failed` with a message saying the session was deleted, so a client must not report the session as kept. Repeating `delete_session` for that id removes the leftover side-thread, stream-journal and saved-input files and answers `{session_id, deleted: true}`; while they still cannot be removed it reports `failed` again.
- `fork_session` (optional `session_id`, default the active session): an actor method like `resume`, refused while a turn runs. It forks the session into a new one and switches to it, running the same branch and switch hooks as `/fork`. Returns `session_id`, `forked_from` and `plan_mode`.
- `fork_before` (`workspace_root`, `session_id`, `prompt`, one-based `occurrence`, total `matches`): native stdio. While idle, it checks the exact active workspace and session and resolves the occurrence against the persisted active client transcript before creating a copy. Text matches a string content value or the concatenated text parts; harness user-role records also count. A changed count returns `conflict`. It runs the branch gate, not the switch gate, and returns `{session_id, forked_from}` without changing the source, activating the copy, or restoring files. Treat a lost reply as unconfirmed, not safe to retry.
- `list_models` (optional `provider`, optional `purpose` `chat` (default), `image`, `embedding` or `decision`): every model `set_model` accepts without a network round trip. That covers the main, current, role, favorite and profile models, the bundled catalog of the providers they and `[providers]` name, downloaded local models, and the saved `/models` listings of those providers. Models whose metadata declares a non-chat kind (embedding, rerank, image, audio) are left out. Each row has `provider`, `model_id`, `label`, `sources`, `current` and `thinking_levels`, plus catalog or local metadata when known (`context_window`, `max_output_tokens`, `vision`, `reasoning`, `default_thinking`, `pricing`, `kind`, and `image_output`, true when the model also generates images). Live provider listings are not queried.
  With `purpose: "image"` the reply lists the models that generate images instead, for `image.model`: downloaded local models and saved `/models` listings of any provider whose metadata declares image output (the same test as the terminal's `/settings` picker; names are never guessed, and an explicit `disabled` excludes a model). Each row has `provider` (the id a role assignment saves), `provider_label` (the name to show, e.g. `gguf` for a local GGUF file on `mlx`), `model_id`, `label`, `sources`, `current` (it is the configured `image.model`), `base_url` and `image_api` (the `image.base_url` and `image.api` values that model needs). With `purpose: "embedding"` the reply lists, from the same sources, the models whose metadata declares the embedding kind (the terminal's embedding role rule), for the `embedding` role; rows have the same fields without `image_api`, and `current` marks the assigned `model_roles.embedding`. With `purpose: "decision"`, chat judges and dedicated Omni and TypeSafe services are listed for `model_roles.decision`. `current` means explicitly assigned to that role, not the conversation model. Service rows report whether setup prerequisites are present, not endpoint health. TypeSafe handles shared judgments; active-message steering uses chat or Omni. Another `purpose` is `invalid_params`.

  The legacy `laya` learning view reports the current decision selection, not service health. RPC rejects attempts to set the retired `laya` mode. To enable local Omni advice, assign `omni/d1-omni-2b` to the [decision role](model-routing.md#unified-decision-role).
  The embedding list also includes installed local Ollama embedders and refreshes the on-disk checkpoint list even when reusing a provider scan. Downloaded checkpoints that Dial cannot run are marked `enabled: false` with a `setup_hint`.
  Set `refresh: true` to scan providers. All four purposes use that scan, including models without a disk listing. Subsequent lists and switches reuse the scan on this connection without contacting providers. A newer refresh replaces it; rebuilding the configuration or changing projects clears it. Listing a model does not verify inference access or quota. A refresh reply also carries `checked`: `providers` (how many providers were probed), `capable` and `candidates` (image-capable and image-candidate models), `checked_at`, and `provider_status`, one `{id, label, base_url, state, detail, models}` per scanned provider (only the requested `provider` when one is given) so a client can show why a provider listed nothing. `state` is the provider picker's state (for example `reachable`, `unavailable`, `not-set-up`, `auth-required` or `disabled`), `detail` its readable reason, and `base_url` is null when unknown or when it would carry credentials.
  Compatible downloaded chat models also carry `local_engine: {selected, choices, setting}`. `choices` lists compatible runtime IDs, not installed binaries; `auto` keeps the format default. Save a choice using `set_setting` on the supplied key. Local `set_model` reads the saved pin on load; no settings rebuild is required.
  For GGUF, explicit choices require a known chat loader for the architecture in the file header. Inkling GGUF offers only Atomic on Apple Silicon; `auto` is not offered when the format default cannot load it. Unknown headers get no engine picker. `selected` is the saved preference (initially `auto`), not proof of compatibility: if absent from `choices`, prompt for a new choice without silently rewriting it.
- `list_models {inventory: true, purpose?, provider?, refresh?}` opts into `inventory_version: 1`, including when there are no rows. Omit `purpose` for the entire inventory or supply one of `chat`, `image`, `embedding`, `decision` to project it. Rows include `role_readiness`, a map whose absent keys mean the role does not apply. Each value contains `state` (`ready`, `needs_setup`, `unverified`) and may carry `reason_code`, `detail`, `evidence` (`metadata`, `runtime`, `route`, `declared`, `probe`), `checked_at` (Unix seconds), and `capabilities`. A server declaration is labeled separately from a successful probe. Chat input vision and tool calling, image generation and editing, and shared judgment and active-message steering are independent capabilities. Embedding verification can report the observed `dimension`. An ambiguous provider/model identity is listed but cannot be verified or assigned without a unique route. Legacy requests without the flag retain their existing behavior.
- `verify_model_role {role, provider, model_id}` resolves the engine-owned route and explicitly tests the role contract. It can use provider quota or local compute; clients should ask before starting it. It returns `{role, readiness}` without assigning the model. It cannot be triggered by listing, refreshing metadata, or saving a selection. Duplicate or stale probes are refused; two per-connection verification slots are independent of settings/model reads, and the connection cancel token reaches active verifiers. Results without a known revision are short-lived and connection-scoped. A matching revision and route can reuse redacted private evidence. Explicit probe failures override server declarations.
- Use `role_selectable[role]` (or `enabled` in a purpose projection) to offer choices, not `role_readiness[role].state == "ready"`. Pass `inventory: true` to `set_model` or `set_role_model` to apply the same rules to the engine-resolved route. Configured chat models, compatible decision adapters, known embedding models and resolved image generators can be selected without probing, including from saved listings after restart. The selection does not imply successful inference. Missing setup, ambiguous routes, failed checks and unknown image or embedding support still block selection. `image_selectable` remains an alias for `role_selectable.image`.
- `set_role_model` requires `inventory: true` for `small`, `coach`, `tester` and `memory` (use chat eligibility). `companion` and `task` may save a chat preference without readiness: use `inventory: true` and `route_id` to pin an exact route, or omit both to use the regular chat catalog. Existing project overrides for `image`, `embedding`, `decision`, `companion` and `task` are updated in place; otherwise the role is saved globally. Saving a role does not apply settings to running sessions.
- `image_settings` (no params): the image route `image_gen` resolves from the saved settings, for a client's image settings page. `ok: true` brings `model`, `api` (display name of the image protocol), `settings` (the `image.models` fields that protocol receives), `edits`, and `key` and `entry`: the `image.models.<key>` entry `/image settings` edits for that model (an empty one under a derived key when none exists). `ok: false` brings `error`, the reason generation would fail. Both carry `role` (the assigned `model_roles.image`, or null) and `options`: `sizes`, `qualities`, `backgrounds`, `moderations`, `max_steps`, `lora_scale_limit` and the installed MLX-Serve `loras`. Save changes with `set_setting` on `image.models.<key>` (the whole entry), then `apply_settings`.
- `delete_local_model` (`model`, optional `dry_run`): deletes a downloaded local model as Ctrl+D in `/models` → Get models does. `model` is a local model path or label that local discovery lists (Hugging Face cache, LM Studio, MLX-Serve); its whole folder in that store is removed. Replies `{label, model, folder, bytes, source, deleted}`; `dry_run: true` only reports. An unknown or out-of-store model is `not_found`, one the saved configuration or the session selects is `refused`, and a failed delete is `failed`.
- `settings_schema`: the settings reference (`dial config reference`): each setting's `path`, `label`, `description`, `kind`, `constraints`, `default` and `restart`.
- `get_settings` (optional `key`): every effective setting as `{key, value, redacted}`, or `{key, value}` for one key. Credentials are redacted. Each entry also carries `scope`, the saved layer that sets that exact key: `project` when the project layer sets it (it overrides the global layer), else `global`; a key neither layer sets (a built-in default) has no `scope`.
- `set_setting` (`key`, non-null `value`, `scope` `global` or `project`, default `global`) and `reset_setting` (`key`, `scope`) use the same validation and locked write as `dial config set`/`reset`. They change the saved files only (`restart_required`): the running engine keeps its configuration until `apply_settings`. Values are never echoed.
- `set_settings` (`values`: a non-empty object keyed by setting path, `scope` as above) validates and publishes linked changes together in one saved layer. Values cannot be null and paths cannot overlap. Success returns `{saved: true, restart_required}` without echoing the values. Check `ready.methods` before using it; do not downgrade a linked change to separate writes.
- `apply_settings` (`settings` group, actor method): reloads the saved settings with the process's command-line flags and applies them to the running session, as the terminal does after `/settings` or `/reload`. An approval change applies in place; when nothing else changed the reply is `{applied: "live", rebuilt: false, approval}`. Any other change rebuilds the agent around the same session, keeping the conversation, todo list, plan mode, approval, permission rules, cost, a model chosen with `set_model`, the resident local model and background processes; MCP servers whose configuration is unchanged stay connected. The reply is `{applied: "rebuild", rebuilt: true, host_tools_reset, tools, model, image_input}`. `{reconnect: true}` rebuilds even when nothing changed and reconnects every MCP server instead of keeping its connection, as `/mcp reconnect` does; the reply adds `reconnected: true`. Host tools and URI schemes are dropped on a rebuild (`host_tools_reset`) and must be declared again; parked sessions must be `resume`d again. Invalid saved settings or an unreachable model fail with `invalid_params` and leave the agent unchanged; running workers fail it with `busy`. Engines without `apply_settings` can restart into the same session instead: `dial-client`'s `Client::restart_and_resume` does that.

`state` also carries `current_model` (`provider`, `model_id`, and `thinking` with the explicitly chosen `level` (null when none), `default_level` (the catalog's default when no level is chosen), the declared `levels`, and `settable`, which is true when `set_thinking` can choose a level for this model).

For new sessions, `get_default_thinking` reads the saved default model and its available levels. Pass `scope: "global"` for the everywhere default or `"project"` for the effective project default. `set_default_thinking` takes that scope, the returned `provider` and `model_id`, and a supported `level` (or `default` to remove the explicit level from that layer). Neither method switches the current conversation.

Checkpoints and undo (native `dial rpc` only, `checkpoints` group). These call the same owners as `/review`, `/changes` and `/undo`, through the session's checkpoint journal:

- `list_checkpoints`: checkpointed turns that changed files, newest first, each `{turn, label, files}`. A session without checkpoints lists none.
- `checkpoint_files` (`turn`): the files that turn changed, each with `path`, `writers`, `later_turns` and `overlap` (a reason string when another writer or a later turn touched the file, else null). Also returns `label` and `skipped`.
- `checkpoint_diff` (`turn`, `path`): the diff restoring that file would apply, and a `token` binding it to the file's current bytes. Interactive review refuses formatted diffs over 24 KiB rather than returning an incomplete diff with a restore token.
- `restore_checkpoint_files` (`turn`, `files: [{path, token}]`, optional `overlap_confirmed`): restores the reviewed files, all or none. A stale token, or an overlapping file without `overlap_confirmed`, is `conflict`, and nothing is written.
- Pass `session_id` to `checkpoint_diff` and `restore_checkpoint_files` for conversation review: the session must still be active, and restore requires an unchanged final edit with no overlap. The diff compares the pre-turn file with its current contents; `safe_restore` and `conflict` describe eligibility. `evidence {action:"turns"}` lists the latest 50 retained turn results on the active branch with their checkpoint numbers, files and recorded handoff, newest first.
- `evidence {action:"model_request"}` reads the last main request observed by the active engine session (`provider`, `model`, `succeeded`), or `null` if unavailable. It does not contact a provider. Compare both identifiers before displaying the result for a selection; a previous success is not a health check.
- `undo_preview` (optional `turns`, default 1): what `undo` would change, without changing anything. Returns `files` (`restored`, `removed`, `unrestorable`, `edited_since`, or null when no checkpoint would be restored), `messages`, `prompt` and `blocked` (why undo would refuse, or null). `edited_since` names files known to have changed after the turn; undo would discard those edits. A session-change hook can still refuse the undo.
- `undo` (optional `turns`, default 1): an actor method like `/undo`, refused while a turn runs. Restores the files of the dropped turns, then rewinds the conversation, keeping a summary of the abandoned branch. Returns `files` (`restored`, `removed`, `warnings`), `dropped`, `note`, `rollback_error`, `rewind_error`, `cleanup_error` and `conversation_kept` (true when a file rollback failed and the conversation was left intact). A session-change hook veto is `refused`. Nothing left to undo returns `dropped: 0`.
  Read `outcome` (`complete`, `partial`, or `no_change`) before offering a follow-up. For a partial undo, report file changes and whether the conversation was rewound separately; `dropped` counts messages, not user turns.

Extensions (native `dial rpc` only, `extensions` group): `list_extensions` returns the rows `/extensions` shows, read from the saved configuration, `{mcp: [row], skills: [row]}`, where each row has `id`, `title`, `summary`, `tags`, `origin` (`installed`, `curated`, `remote`, `foreign`), `state` (`connected`, `needssignin`, `failing`, `disabled`, `enabled`, `available`) and `details`.
Listing also returns `discovery_paths`, the paths a scan would read, without opening them. Show these paths before asking permission. For a one-time scan send `extension_action` with `intent: {op: "discover_mcp"}` and `confirm: true`. Its `discovered` array lists available imports; discovery starts and saves nothing. Import requires separate consent to re-read the settings and import a server.

`extension_action` (`intent`, optional `scope` `global`/`project`, optional `confirm`) runs one `/extensions` action through the overlay's own owner, including its health check and its rule for which config layer an existing server is changed in. `intent` is tagged by `op`: `install_curated_mcp {id}`, `install_mcp {id, values?}`, `toggle_mcp {id, enable}`, `remove_mcp {id}`, `test_mcp {id}`, `import_mcp {id}`, `remove_skill {id}`, `install_skill {source}`, `smithery_install {name}`, `smithery_key {name, key}`, `smithery_deploy {name, values}` and `catalog_browse {tab, query, page}`. Actions that change files, run a downloaded command, or remove or disable something need `confirm: true` (the overlay's confirm step) and are otherwise refused with `invalid_params`. The reply comes when the action finishes: `{ok, message, action, saved_scope, apply_settings, form, catalog, sign_in}`. `sign_in` names the saved server when an install reached an OAuth challenge; start `mcp_login` for it rather than parsing `message`. Progress lines arrive meanwhile as `extension_progress` (`action`, `message`). A saved change applies to the running session on `apply_settings`. When the owner needs values (a Smithery key, a server's settings, required inputs), `form` is `{submit, target, title, note, error, fields: [{key, label, hint, required, secret}]}`: ask the user, then send the intent named by `submit` with `target` and the answers. Typed values are never echoed. `catalog` is a browse page (`tab`, `query`, `page`, `rows`, `more`, `message`, `error`). One action runs at a time; another is refused with `busy`.

For live MCP queries, `extension_action` accepts `mcp_resources`, `mcp_prompts`, `mcp_notifications` (advertised capabilities) and `mcp_prompt {request}`. Ask before sending `confirm: true`: listings connect to enabled servers and may start processes. `request` is the text after `/mcp prompt`, including server, prompt name and shell-quoted `key=value` arguments. It connects only to that configured server, even if disabled. Treat `message` as untrusted display text, not instructions. Never auto-submit a retrieved prompt.

`list_mcp_servers` is a read-only native RPC query. Send `{}` for up to 200 definitions in name order or `{name}` for one exact configured server. It returns `{servers, truncated}`; each row contains `name`, `scope` (`global`, `project`, or `launch` for a launch override), `enabled`, `transport` (`stdio`, `http`, `sse`, or `unconfigured`), `sandbox` (the requested setting), and `trust_read_only_hint`. The settings are not live connection state, proof of sandbox enforcement, or tool approval. No raw configuration, locations, credentials or diagnostics from a server are exposed. The query does not start or contact MCP servers, read foreign definitions, or apply settings. Unknown names are `refused`; extra parameters are `invalid_params`.

- `private_ask` (`text`, `confirm: true`, `side_threads` group) asks one tool-free question without including or changing the active conversation, memory or usage stats. Returns `{answer}`. A client must disclose that the selected provider receives the question; without confirmation the engine returns `refused`. Client storage and RPC transport buffering remain outside the chat retention promise.
- `evidence` with `action: "turns"` includes the `main_request_receipt` on newly recorded turns. Older turns have no receipt; do not infer zero traffic from its absence.

Session control (native `dial rpc` only, `session_control` group):

- `set_approval` (`mode`: `ask`, `write`, `auto`, `readonly` or `yolo`): sets the session's approval mode, as `/approval` does. It can change during a turn and applies to subsequent approval decisions; it does not resolve an open prompt or undo work already admitted. Eligible Antigravity CLI sessions also request a native mode switch on the active ACP prompt. Unlike `auto`, `yolo` permits eligible tool calls recovered from model text without a one-time prompt. Returns `{approval, description}`. `state.approval` reports the current mode. The actor methods below still require an idle turn.
- `retry`: as with `/retry`, an unanswered last prompt is rewound locally and sent again, without a provider request for a branch summary. If a recorded failed or interrupted turn already has tool results or assistant messages after the prompt, Retry continues with that history intact. Returns the same shape as `send`, or `invalid_params` when there is no eligible turn.
- `restart_model`: unloads this session's Dial-managed local model; it reloads on the next request. External endpoints are never restarted (`invalid_params`).

Permission rules (native RPC): `list_permission_rules` (also answered during a turn) returns the active `rules` with zero-based `index`, `effect`, `tool`, `command_prefix`, `paths` and a readable `scope`. `add_permission_rule` takes `effect` (`allow` or `deny`), `tool`, optional `command_prefix` (shell words) or `paths` (path globs), and optional `persist`. `remove_permission_rule` takes a returned `index` and optional `persist`. A change is session-only unless `persist: true` is requested. Re-list before removing a rule, since indices change after removal.

For MCP only, `effect: "deny"` accepts a tool-name prefix of the form `mcp__<prefix>*` (nonempty ASCII letters, digits, `_` or `-`). Use the configured row's `deny_selector` from `list_extensions`, not a guessed server ID. Display every affected namespace before confirmation: normalized or truncated names may overlap. The rule also applies to subsequently discovered tools. This restricts calls, not server startup or lifecycle notifications. Never use these selectors for grants.

For a reviewed removal, call `list_permission_rules` with `{review_session: SESSION_ID}`; the reply echoes the checked `session_id` and adds a `saved` boolean to each rule. `remove_permission_rule` may include `expected: {session_id, rule: {effect, tool, command_prefix, paths}, saved}`. This is a precondition, not a grant: a different session, index, rule or saved scope returns `conflict`. With `persist: true`, reviewed removal requires that the matching project rule is still present under the permissions lock. A session-only removal never writes the project store. Legacy request shapes and controller admission are unchanged.

Workspace directories (native `dial rpc` only, `workspace` group): `list_dirs` (controller method, answers during a turn) returns `{root, dirs, read_only_dirs}`, also reported as `state.workspace`. `dirs` are readable, writable and saved with the session; `read_only_dirs` come from `--read-only-dir` and last until the process exits. `add_dir` and `remove_dir` (`path`: absolute, `~`, or relative to the primary root; actor methods) change the workspace as `/add-dir` and `/remove-dir` do, persist it, and return `{changed, path, dirs}`.

Background compute: `compute_status {}` returns `{busy, background_paused}` without enumerating jobs or projects.

Background jobs (`jobs` group; controller methods, not ACP; usable during a turn): `list_jobs` returns the session's `bg` jobs, each `{name, instance, command, status, running, stop_requested, terminal, stdin}`; with `output: true`, a running terminal job carries its visible screen. `stop_job` (`name`, optional `instance`) stops one and returns `{name, stopped}`; an unknown job is `not_found`. `send_job_input` (`name`, `instance`, `text`, optional `enter`) sends up to 16 KiB to that exact running job, through its terminal or its open stdin pipe (`stdin: true`). It answers `not_found` for an unknown job, `conflict` when another job took the name, `refused` for a job that accepts no input and `not_pending` once it stopped.

Direct images (`session_control`; interactive native controllers, not ACP): `generate_image` takes `action` (`generate`, `gif` or `edit`), `prompt` and, for `edit`, `source`. It makes one `image_gen` call without a model turn, under the same approval, plan mode, `abort` and image preview events as a model call. The engine picks a new file name and returns `{action, output, text, is_error, interrupted}`. A denied call is `refused`.

Usage (native `dial rpc` only, `usage` group; controller method, answers during a turn): `usage` returns `{providers: [{provider, plan, report, error}]}` for every signed-in provider with a usage endpoint, as `/usage` shows. `plan` is the account's readable plan or tier (`Plus`, `Pro`, `Max 20x`, a Copilot or Z.AI plan, a Gemini tier) or `null` when the provider does not report one; `report` is the provider's limits, notes and metadata. One provider's failure is its `error`; the others still report. Spending a saved reset (`/usage reset`) stays terminal-only.

Checks, evidence, policy, skills and reliability (native `dial rpc` only; ACP does not serve them). Checks: `list_checks` (read) returns what `/checks` shows: `{enabled, changed_files, automatic, configured, suggested}`; the automatic plan comes from the uncommitted changes, and an empty or non-repository tree reports none. `suggested` lists test, lint and type-check commands the project declares that are not configured; they do not run until added. `add_check {name, command, file_extensions?, timeout_secs?, confirm: true}` `edit_check {name, command?, file_extensions?, timeout_secs?, confirm: true}` and `remove_check {name, confirm: true}` (write) change the project check list as `/checks add`, `/checks edit` and `/checks remove` do; an edit keeps the fields it omits. A check is a shell command that runs after edits, so all three need `confirm: true`, and the change applies on `apply_settings`. Evidence: `evidence` (read) answers `checks` (the checks recorded at turn completion), `check {name}` (the retained log of one recorded check by exact name), `inspect {reference}` and `lineage {references}`; it writes nothing. `evidence_correct {reference, correction}` (write) appends a human correction, which is also added to the conversation as unverified evidence data. `evidence_compare {reference, other}` (write, because it stores a new investigation record) runs the semantic comparison; unlike `/evidence compare`, its result is not added to the conversation, so the agent sees it only when the client sends it as a message. Evidence text is redacted as `/evidence` shows it; redaction covers the patterns the storage redactor knows (for example bearer authorization headers), not every secret format. Policy and reliability: `policy` (`/policy`) and `reliability` (`/reliability`) are reads of the adaptive request policy and the tool reliability report for this session. Skills: `list_skills {action?: list|sources|installed|search, query?}` (read) answers the `/skills` views with the owner's text; `search` fetches each configured registry index over the network, so it is the one read that leaves the machine, and its query is limited to eight words and 200 bytes. `skill_action {action, name?, spec?, path?, scope?: project|user, dry_run?, update?, confirm?}` (write) runs one `/skills` change on a worker thread, one at a time: `enable` runs at once, `disable`, `install`, `update`, `remove` and a non-dry-run `import` need `confirm: true`, and a second change while one runs is refused `busy`. Typed fields become owner arguments; no shell line is parsed. Refusals use the coded errors above (`invalid_params` for a malformed or unconfirmed request, `conflict` for a duplicate check, `not_found` for an unknown check, `busy` for a concurrent skill change).

Check edits judge duplicates and missing names against the saved files, under the settings locks, not the session's snapshot. `add_check` for a name the user or project file already defines is `conflict`, and `edit_check` or `remove_check` for a name the project file lacks is `not_found`. A removed name can be added again before `apply_settings`, and a repeated add never writes a second entry. `list_checks.changed_files` reads Git's NUL-delimited status, so paths with spaces, non-ASCII names or `->` text are reported verbatim.

Code history and statistics (native `dial rpc` only, `diagnostics` capability; both run off the agent, so they answer during a turn). `code_history {action?: search|show, query?, path?, branch?, limit?, id?}` (read) answers `/code-history`: `search` (the default) returns `{action, versions}` newest first, filtered by words, a `path` file or directory and a `branch`, with `limit` 1–200 (default 30); `show {id}` returns `{action, version, diff}` or `not_found`. It is `refused` while `codebase.history` (or `codebase.enabled`) is off. Clearing the history deletes every recorded diff, so `action: "clear"` is `refused` and stays a confirmed terminal action (`/code-history clear`). `stats {range?}` (read) answers `/stats <range>` with `{range, report}`: session transcripts are synced into the local statistics index, then reported for `24h`, `7d`, `2w`, `30d` or all time; no provider is contacted.

`changelog {args?}` (native RPC, `diagnostics`) reads the bundled Engine release notes without waiting for an active turn. Omit `args` for Unreleased and the newest release, or pass `"full"`, `"last"` or `"last N"` (a positive integer). Returns `{entries: [{title, date, released, markdown}]}` in changelog order; `date` is null when absent. Invalid arguments return `invalid_params`.

`diagnostic_report` (native RPC, `diagnostics`) returns `{text}`, the redacted text of `/debug report`: engine version, platform, saved provider, model, approval and sandbox settings, memory readiness and capability ids by status. It leaves out conversations, endpoints and installed paths, and answers during a turn.

Schema (`schema` group, controller method): `get_schema` returns this protocol's JSON Schema, the same document as `docs/rpc-schema.json`, so a client in any language can generate request and event types from the engine it is connected to.

Command parity: `get_available_commands` gives every discoverable slash command an `rpc` field saying where a client finds it: `{surface: "method", method}` (call that method), `{surface: "client", reason}` (presentation the client renders itself, such as themes, key bindings or the activity panel) or `{surface: "terminal", reason}` (only the terminal serves it today; the reason names the alternative when there is one). Custom and skill commands are `{surface: "method", method: "send"}`. A test fails when a new command is added without a classification.

### Native workflow operations

These operations are advertised only by native RPC, not ACP. Check `ready.methods`; use the
published JSON Schema for exact tagged variants. Actor mutations return `busy` during a main
turn rather than silently queueing a session change behind it.

- **Language servers:** `lsp {action: "status", path?: "src/main.rs"}` reports the active
  session's LSP state. Navigation (for example `hover` with `path`, one-based `line` and
  optional `column`) uses the session's existing language servers. Replies are `{"text": "…"}`;
  Rust callers can use `dial_client::Client::lsp`. This method never invokes a model or grants
  permission to install, start or reload a server. Raw requests, commands and edits are not exposed.
  An idle RPC actor is required. The standalone `dial lsp status [path]` inspects server candidates
  without a model; it cannot borrow language servers from another Dial process.

- **Responsiveness:** `background_command` asks the running turn to move its current command to the
  background; the reply confirms the request, not the move. `suggest_prompt` returns
  `{session_id, prompt}`, the next prompt to offer in an empty input or null. It makes no model
  request and answers during a turn (null then). Clients must let the user send it.
- **Modes:** `get_modes` inspects state; `set_mode` controls vibe, skillful, plan,
  advisor and external thinking through their existing session owners. Drafter,
  fast/ultra/slow and extended-context preferences use the same settings plans as the terminal
  and adopt through a validated rebuild. Drafter is project-scoped; fast/slow and extended
  context retain the terminal's global scope. Unsupported provider tiers are refused.
  `get_modes.tier_support` reports the selected provider and whether Dial accepts fast, ultra and slow requests for it. This does not check model or account entitlement. Unsupported preferences can still be switched off.
- **Goals:** `goal {action: get|set|guided|pause|resume|drop|budget, ...}` uses the existing
  coordinator. Actions that return a continuation run through the ordinary turn lifecycle,
  with cancellation and compute admission; they are not completion shortcuts.
  During a turn, `pause`, `resume`, `drop` and `budget` reply at once with `queued:true` and the
  goal they will leave. They apply when the current turn ends, before the goal continues, so a
  pause stops a goal that keeps working. `set` and `guided` are still refused as `busy`.
- **Side conversations:** `side_thread` supports `list`, `ask`, `open`, `answer` and `cancel`.
  During a main turn, asking uses its frozen pre-turn context, not half-written history.
  `side_state` events report persisted streaming prefixes and structured exchange outcomes.
  Configurations requiring Dial's foreground compute admission refuse side inference over RPC
  rather than borrowing or reacquiring an actor lease. Externally managed endpoint routes remain
  subject to the existing lease-exemption policy; this is not a blanket loopback restriction.
  `side_promote {thread_id}` creates a sibling conversation without switching the main session.
  Switching, rewinding, compaction and relocation invalidate old snapshots. Clipboard handling
  remains the client's job. Handoff uses `compact {method:"handoff", require_method:true,
  instructions?:"..."}` through the existing compaction owner.
- **Session maintenance:** `archive {view: projects|sessions|prompts, ...}` returns structured
  history. `pack_session {path?}` refuses overwriting an existing archive. `label_session
  {label}` labels the active leaf (empty clears it). `branch_session {turns, confirm:true}`
  rewinds conversation only, never restores files. `move_session {path, confirm:true}` validates
  the destination before relocation and replies only after rebuilding with the destination
  layout/configuration; controller queries then use that same destination. Unsent input a
  terminal saved for the session moves to the destination project; if that fails, the failure is
  logged to stderr and the move still succeeds.
  `move_saved_session` takes the same destination and confirmation, plus an exact `session_id`.
  It only moves a saved journal with no live writer and leaves the connection in its source project.
  The reply includes `moved`, the canonical destination `path`, and the unchanged `session_id`.
  `rename_session {session_id, title}` renames the exact journal in the current project without
  switching chats. The active chat can be renamed during a turn; another chat must have no live
  writer. The reply confirms `{session_id, title}` after saving the normalized title.
- **Schedules (native RPC only):** `list_schedules`, `add_schedule`, `remove_schedule`,
  `schedule_status` and `schedule_log` reuse the project scheduler store. `schedule_log {id}`
  returns `{id, found, text, truncated}` for the exact attached-project schedule ID, including
  removed definitions with retained logs. It reads up to the last 32 KiB of the current log; a
  missing log returns `found:false`. All of these answer during a turn. Add/remove require explicit `confirm:true`; confirmation does not grant tool permissions. `add_schedule` with `replace:true` and an `id` edits that schedule in place, and `paused:true` saves it switched off (`list_schedules` then reports `next_run: null`). Status probes the existing lease; these requests do not start a scheduler.
- **Learning:** `research_status` reports stored versions, metrics, admission evidence and the
  session's actual version/steering state. `research_action` evaluates a pending candidate or
  promotes an evaluated steering vector with explicit confirmation and the existing admission
  gates. Responses distinguish unchanged evaluation, next-turn adoption when improvement is
  enabled, stored admission while improvement is disabled, and steering's next-model-load
  activation when enabled. No request silently enables improvement or steering.
- **Runtime updates (native `dial rpc` only):** `runtime_update` checks and updates the installed
  external runtimes and tools that `/setup updates` covers (see
  [setup.md](setup.md#keeping-external-runtimes-and-tools-current)). Every action needs network
  access: under a strict sandbox or with network access disabled it is `refused`.
  - `{action:"check"}` returns `{rows:[{id, status, detail}]}`, one row per installed registered
    tool, and installs nothing. `status` is exactly `Current`, `Available` (a reviewed update can be
    applied), `Manual` (no supported automatic update; `detail` carries the guidance) or `Failed`
    (this tool's check failed; it is never reported as current). A check runs off the agent in its
    own lane, so it answers during a turn and takes no read slot: at most two checks per connection
    are in flight, a third is `busy`, and closing the connection cancels them.
  - `{action:"review", id}` returns `{detail, receipt}`: the plan as text (destination and exact
    commands) and a single-use receipt bound to this review, `null` when the tool has no supported
    update. A new review of the same `id` replaces the previous one.
  - `{action:"apply", id, receipt}` runs the reviewed plan and returns `{detail}` once the tool
    was verified current afterwards. `review` and `apply` run in order on the agent.
    Optionally supply a fresh `progress_id` (integer 1–9007199254740991) on `apply` to receive
    `runtime_update_progress` events with the same `progress_id` and a display `message`.
    Transfer counters describe the current step only; await the response for success or failure.
  - Errors: `invalid_params` for an unknown action or a missing `id` or `receipt`; `not_found` when
    `id` names no registered tool; `conflict` when the receipt does not match the pending review,
    no review is pending (never reviewed, already used, or revoked by a failed review), or the
    installation or the available update changed since the review. A `conflict` ran nothing:
    review again and confirm with the new receipt (a mismatched receipt does not consume the
    pending review, so its own receipt stays valid). Anything else (the tool is not installed, a
    query or update command failed, verification did not come back current) is `failed`.
- **Project peers (native `peer_coordination` capability):** `list_peers {session_id}` reads the same-checkout `/watch` board without draining mail, including live peer instance IDs, recent messages and observed inbox status. `send_peer_message {session_id,to,text}` queues a human letter for the exact live peer instance and returns `{session_id,to,queued:true}` only after acceptance. `to` is a peer instance ID from the board, not a session journal ID or worker label. Both methods work during an active turn without making model requests. The required `session_id` identifies **your active session**: requests during a switch/rebuild can return `busy`, stale session IDs return `conflict`, and disabled coordination or denied sends return `refused`. A queued message is not a read receipt; a recipient sees it at its next model-request boundary. These are not relay room or child-task operations.
  `claim_peer_paths {session_id,scopes}` replaces that active session's advisory scopes; paths
  must be nonblank, portable and workspace-relative. `clear_peer_claims {session_id}` releases
  only its scopes. Neither accepts a peer target. Both require the idle actor, use the existing
  coordination owner and return its claim receipt with `session_id`. Neither starts inference
  or operates a relay room.
- **Collaboration:** `collaboration_start {confirm:true,read_only?:bool}` hosts the current
  conversation using the existing encrypted room owner; read-only is the default.
  `collaboration_invite {confirm:true}` deliberately returns a secret bearer link; clients must
  not log or expose it. Status and events never include that link. `collaboration_stop` tears
  down the hosted room. Hosting ends on disconnect or conversation replacement.
  `collaboration_status`, `collaboration_join {link,name?,confirm:true}` and
  `collaboration_leave` also use the room owner. Joining means admission is pending, not that
  the guest can write. Guest prompts and aborts retain host admission checks and never fall back
  to local inference. Relay service administration remains outside this API.
- **Hooks, SSH, worktrees and imports:** `list_hooks` returns the saved lifecycle hooks with
  their effective `fails_closed` mode and the canonical `events`; `ssh_hosts` merges
  `~/.ssh/config` aliases with `[ssh_hosts]` and marks each `origin` (`dial` or `ssh_config`).
  Both read the saved configuration, so an edit made with `set_setting`/`reset_setting` (keys
  `hooks` and `ssh_hosts.<name>`) is listed at once. `list_worktrees` (bare `/wt` or `/wt list`)
  returns worktrees with `primary` and `current` flags. `create_worktree {branch?, carry_changes?,
  confirm}` adds one beside the repository without moving a session or cleaning the source, and
  `remove_worktree {path, confirm}` deletes an unused, unchanged one and keeps its branch. Neither runs
  repository hooks, and both refuse when Git conversion filters are configured. `list_changes`
  returns the `/changes` Git snapshot as `files` with `path`,
  `added`, `removed`, and `untracked` fields. Counts are null for binary and new files.
  `project_understanding {query?}` and `project_experience` return the same reports as the
  respective CLI `--json` commands. They do not run a model; rebuilding understanding and
  inspecting the active session's investigation ledger remain separate terminal actions.
  `import_candidates {source: claude|codex}` lists
  the Claude Code or Codex transcripts recorded for this project; `import_session {source,
  path}` converts one of exactly those paths into a new session (any other path is
  `not_found`) without switching to it.
- **Session tree and computer use:** `session_tree` lists the open session's `/tree` nodes (user
  messages and labeled entries, abandoned branches included) with `depth`, `current` and
  `on_active_branch`. Pass `compare_entry_id` to compare one listed point with the active point:
  the shared ancestor, answer excerpts, recorded files against sealed checkpoint post-images and
  historical checks, **not** a rerun. Missing evidence is unavailable, not a match. `tree_navigate
  {entry_id}` continues from a node or returned answer with an appended branch marker; a user
  message comes back as `prefill` and is not sent. Neither action restores files. `fork_worktree`
  requires the active `workspace_root`, `session_id` and explicit `confirm: true`; it copies the
  conversation into a new sibling Git worktree at HEAD, without switching the source.
  `computer_status` reports whether computer use is enabled in the saved
  configuration and the native backend's permission probe, or why it is unavailable; turning it
  on or off is a `set_setting` write of `integrations` followed by `apply_settings`.

`recovery_snapshot` returns a combined idle transcript and live-state snapshot with an event
sequence fence. Its messages are the original turns on the active branch, even after compaction:
reopening a session restores the conversation and Desktop's ↑ prompt recall, not the model's
summary. It refuses active workers and oversized histories rather than certifying a
racing or truncated recovery. Process preceding messages before applying it. `state.live`
contains only pending approvals, question and todo with their fence; it cannot certify transcript
recovery. See [client recovery](client-contracts.md#rust-client).

**Continue from another local surface.** Open the running session in Desktop's sidebar (Attached chat in Terminal), or use `dial attach ID` in another terminal in the same project. The view follows recorded prompts and replies; it is not a token stream. Enter queues a plain-text prompt for the original CLI or native RPC engine when idle. Only one prompt can wait at a time; approvals and questions remain in the original window. Ctrl+C in the attached terminal detaches without stopping the owner. Closing the owner discards any not-yet-consumed prompt; reopen the saved session to resume normally. Both engines need attachment support. This is local to the same user and project, not a network share.

Native RPC clients can `send_attached_prompt` with `{session_id,text}`. A `queued:true` reply means the live owner's inbox accepted the prompt, not that a turn finished. Do not automatically retry a lost response.

`steer` accepts input only for an active turn, not merely a busy actor, and any supplied session ID
must match that turn. Admission closes when the turn settles. Unconsumed queued input is discarded
with a `notice` of `kind: "steering_discarded"` and `count`; it never leaks into the next turn. Send
that input again explicitly if still wanted. Session activation clears prior live state and reseeds
the activated session's todos. Unchanged side-conversation polls reuse their current projection.

`review {target?}` uses the engine's frozen, read-only Git review workflow (including the
project/user review guidance). It accepts an empty target, `uncommitted`, `base <ref>`,
`ref <ref>` or `commit <ref>`; it cannot take a path, session ID, remote PR, or tool arguments.
An interactive controller must be at the Git root. The reply is `{text}` and does not start a
chat turn. Even though the workspace is not changed, inference can incur cost; never replay a
lost reply automatically.

`security_scan {base?, include?, confirm: true}` runs `/security scan` to its end and returns the
stored report; `abort` stops it. It runs several paid reviewer tasks, so never replay it. `security_report
{scan?}` lists stored scans or returns one, most severe finding first, with `not_reviewed` naming what the
scan did not cover. `security_disposition {scan, finding, status}` records a decision about a finding.

### One writer per saved session

Each `dial rpc` process is the single writer of its active session's journal. `list_sessions` marks journals held elsewhere `open_elsewhere`; both `resume` and `delete_session` refuse a held journal with `busy`. Use `fork_session` explicitly to work independently. Native `session_diagnostic` takes an exact `session_id` and `action` (`dump`, `dump_all`, `dump_anon`, `anonymize`, or `trace`); it returns the local output path and warning or the loopback trace URL without switching sessions.

### Event envelope

Every plain-RPC event (not replies, not ACP frames) carries `seq`, `session_id` and `request_id`:

- `seq` starts at 1 with `ready` and increases by one per event in stdout order. A gap means frames were lost: refresh `state` and `messages_page` instead of trusting an incrementally built view. `dial-client` counts gaps in `Client::lost_events`.
- `session_id` is the session the engine was serving when it produced the event. An event that already names a session keeps its own value.
- `request_id` is the id of the request whose processing produced the event, or null for background work between requests.

`ready` also carries `engine_version`, the engine build version. Use it for display and diagnostics. Decide features from `methods` and `capabilities`, never by comparing versions.

Tool cards: after `tool_call`, the engine emits `tool_card` (`call_id`, `label`, `target`, `tone`, `body`, `facts`, optional `preview`), the same card the terminal renders. It can be sent again for the same `call_id` as the call progresses; the latest card replaces the earlier one. `tool_result` adds `status` (`ok`, `error`, `blocked`, `skipped`, `timeout`, `aborted`), `effects` (`none`, `known`, `unknown`) and `changed_paths` (absolute paths). Render these fields instead of parsing `summary` or `text`.

A shell command's `tool_result` can also carry `observed_paths`: absolute paths of project files that differed after the command from just before it. They come from comparing the project, not from the command. Files another Dial session wrote meanwhile are left out, but another program may still have written them. The field is omitted when empty, and `changed_paths` keeps only what a tool reported itself.

Native `edit_preview` (`index`, `id`, `text`) replaces the provisional draft for a streaming
edit call. Empty text clears it. Drop drafts on retry, execution, cancellation or disconnect;
never append them to tool output or persist them as evidence. A call may have no draft.

Tool output and progress: `tool_output` (`call_id`, `name`, `delta`) streams text into the row of the call named by `call_id`; `call_id` is empty when the dispatch had no id, and clients then fall back to `name`. `tool_progress` (`call_id`, `name`, `text`) carries the latest live status snapshot of one running call and replaces the previous one. ACP maps both to `tool_call_update` on the same tool call: progress shows after the streamed output and never erases it. Stream-json print output carries `call_id` on `tool_output` when the dispatch had one. A retry that discards a failed attempt's streamed answer emits a typed `notice` with `kind` `retry` and `lane` `context`, after the partial answer is marked interrupted. Worker retries do not emit it.

When a client stops reading stdout, the engine queues frames (in memory, then spooled to disk) rather than dropping them. The client receives them in order once it reads again. The private spool is capped at 1 GiB of outstanding bytes; delivered space is reused even when traffic keeps the queue continuously nonempty. The same bound limits the spool file's physical size. Exhausting the outstanding-byte budget fails the connection rather than silently dropping frames.

### Ready frame

The first event on every connection is `ready`. Besides `protocol_version` (the version this connection speaks: `1` until the client negotiates otherwise), `session_id`, `model`, `tools`, `image_input` and `question_input`, it carries what a client needs to negotiate and size its requests:

- `supported_protocol_versions`: array of versions the server serves (currently `[1, 2]`). Refuse to continue when none is one you implement.
- `methods`: request methods this transport accepts. `capabilities`: the capability groups those methods belong to (`prompt`, `query`, `plan_mode`, `sessions`, `session_admin`, `maintenance`, `context_seed`, `tasks`, `steering`, `abort`, `approvals`, `questions`, `live_voice`, `model`, `export`, `host_tools`, `host_uris`, `auth`, `settings`, `checkpoints`, `extensions`, `schema`, `session_control`, `workspace`, `jobs`, `usage`, `benchmarks`, `checks`, `evidence`, `diagnostics`, `skills`, `shutdown`). Over ACP the `questions`, `live_voice`, `host_tools`, `host_uris`, `auth`, `session_admin`, `settings`, `checkpoints`, `extensions`, `schema`, `session_control`, `workspace`, `jobs`, `usage`, `benchmarks`, `checks`, `evidence`, `diagnostics` and `skills` groups are absent. The method table, capability groups and error codes are defined once in the `dial-protocol` crate, which the engine and `dial-client` share.
- `limits`: `max_request_bytes` counts the JSON payload without the newline (1 MiB for native RPC, 8 MiB for ACP, 96 MiB for the private `--print` worker). The stdio engine drains an oversized line and answers with an error. The remaining limits are `max_pending_steering` (8), `max_seed_messages` (200), `max_seed_message_bytes` (1 MiB), `max_memory_command_bytes` (8192), `messages_page_default` (50), `messages_page_max` (500) and `tool_result_event_bytes` (24 KiB; `tool_result` event text is clipped, the model-visible result is not).

`hello` also takes `interactive` (boolean, default false; native `dial rpc` only, echoed in the reply). A GUI where a person answers sets it to true: the engine may then ask for things it otherwise refuses over RPC, such as the directory-access grant the model requests to work outside the workspace (sent as an ordinary `approval` event). The engine may also start turns itself on such a connection, to continue a task when its [background work finishes](background-services.md#results-after-the-turn-ends) or an [application watch](application-monitoring.md) it armed fires. Such a turn begins with `run_started` whose `request_id` is null, its events also carry a null `request_id`, and it ends with a `collaboration_turn` event rather than a response. While it runs, `state` reports `busy`, and `steer`, `abort` and `approve` work as usual. Scripts leave `interactive` false and keep the non-interactive behaviour. `dial-client`'s `Launch::interactive` sets it.

`hello` also takes `tree_events` (boolean, default true; echoed in the reply). A client that renders the legacy `text`/`reasoning`/tool events sets it to false: the engine then stops sending `state_reset`, `state_node` and `state_delta` on that connection, so streamed text is not sent twice, and instead emits `inference_done` (`id`, the execution-tree node id) once when each top-level model request completes successfully, the model-round boundary `state_node` gave. The `state` query still returns the tree. Engines that leave `tree_events` out of the reply predate the option and keep sending tree events. `dial-client`'s `Launch::tree_events` sets it.

`model_progress` is request-local, optional telemetry (`progress.phase` is `loading`, `processing`, or `generating`). A `progress: null` clears the previous sample, for example when a managed model finishes loading and the engine is waiting for the first server response. Treat no sample as an indeterminate wait, not prompt processing; older engines may send no telemetry at all. Clear it at the inference or retry boundary, and let streamed reply text or reasoning take precedence over prefill telemetry. A local server still silent after 120 seconds before generation produces an ordinary `notice`; the notice itself does not stop the request.

`model_progress` can also mark foreground conversation compaction with `compacting: true` at entry and `compacting: false` on return, including errors. Keep this status across internal inference and retry boundaries; clear it at turn end or disconnect. Background summaries do not set it.

`background_compacting: true` on `model_progress` indicates a summary running alongside the active turn. This field is independent of `progress`; when `progress` is absent retain the latest inference sample. Clear the background indicator on `false`, foreground compaction, turn end or disconnect.

Protocol negotiation (`hello`, `params.protocol_version`): send one `hello` as the first request to move the connection to the highest version you speak. The response carries the negotiated `protocol_version` and `supported_protocol_versions`. A client that never sends `hello` stays on version 1 and sees exactly the v1 frames. Version 2 changes one thing: failed requests carry a stable `error.code` next to `error.message`. Codes are:

- `busy`: another operation owns the session (a turn or maintenance is running, the session is closing) or the steering queue is full. A prompt (`send`, `send_once`, `retry`) that arrives while an idle request such as `task_status` or `set_host_tools` holds the session waits up to five seconds for it instead of being refused; a running or queued turn still refuses it immediately. Read jobs do not take the session's busy slot. Each connection has four general read slots (including repository reads, `usage` and `list_models` with `refresh: true`), four separate slots for session listing, search, resolution and saved transcript previews, and six slots for local settings, integration status and offline model lists. Runtime update checks have their own two slots. A full lane refuses further requests for that lane with `busy` rather than queuing them. When the connection ends, new reads are refused, cancellable reads (`usage` and runtime update checks) receive the connection's cancel token, and answers not yet delivered are dropped; non-cancellable reads finish on their own under their owner's limits. Retry after a request in the same lane settles.
- `invalid_params`: the request is malformed or a value is out of range (missing `text`, `approval_id` or `protocol_version`, an unknown approval `decision`, an invalid history cursor, an unparsable question payload or answer, a built-in command name sent as a prompt).
- `not_pending`: the targeted turn, approval or question is not, or no longer, pending (`steer` with no active turn, a stale or already answered `approval_id`, a mismatched, unacknowledged, expired or replayed question). Drop the stale card rather than retrying.
- `not_found`: the named session, setting, checkpoint turn or file does not exist.
- `refused`: a policy or hook declined the operation (for example a session-change hook vetoing `undo`). Nothing changed.
- `conflict`: the target changed since the client last read it (a stale checkpoint review token, an unconfirmed overlap). Read again before retrying.
- `unknown_method`, `unsupported_protocol_version` (no served version is at or below the requested one) and `internal_error` (the actor failed; the session is terminated).
- `failed`: every other request failure.

Version 1 errors carry `message` only. Version 2 clients should branch on `code`, not on message text, and treat unknown codes as `failed`.

For Rust frontends, the `dial-client` crate implements this negotiation, request correlation and disconnect accounting; see [client contracts](client-contracts.md#rust-client).

All three are derived from the same constants the reader and handlers enforce.

`dial acp` exposes the ACP initialize/session/prompt/cancel/permission/mode flow over bounded JSON-RPC
stdio with streamed assistant/tool updates. Loaded sessions retain exclusive writer ownership; parked
sessions are not concurrently writable. ACP does not advertise unsupported filesystem/terminal
capabilities. Both automation transports use bounded serialized stdout and stop honestly on stalled
or broken consumers instead of reporting partially delivered success.

The implementation keeps the controller (`rpc.rs`) separate from the agent-owning actor
(`rpc/actor.rs`). Only the actor mutates sessions or performs model/tool work; the controller
serves cached queries, routes approvals and questions, and initiates cancellation/cleanup.
Each parked ACP session owns its tools and plan mode in one record, so switching and closing
cannot leave independently keyed execution state behind. This separation does not change wire
methods, approval authority, queue limits or cancellation deadlines.

Every activation runs the cancelable `session_before_switch` hook before cancelling
outgoing work or removing a parked session, including implicit ACP selection by a
session-scoped request. A veto leaves the active session and parked writer intact.
Forking runs both the branch and switch gates. Activation restores only the incoming
session's saved, still-existing directory roots and rebinds its checkpoint observer;
outgoing session roots, sensitive native-access grants and file handles do not carry
over. Invalid incoming workspace/checkpoint setup fails before outgoing work is torn down.

ACP renders `notice`, `background` and `fatal` events as unchanged `agent_message_chunk` text. Each chunk also carries standard `_meta.dial` with `event` and, only when present, `kind`, `lane`, `tokens`, `name` and `replace`, so clients can tell sources apart. This is metadata preservation only; ACP does not implement client-side replacement of background output.

ACP sessions offer three `configOptions`: `mode` (Agent or Plan), `model` (values are `provider/model` from the same offline listing as `list_models`) and, when `set_thinking` can choose a level for the model, `thought_level`. Its first choice, `default` ("Model default", with the catalog default level in parentheses when known), drops the session's level so the model default applies again. Changing the model or level answers with the updated options and a `config_option_update`. A prompt that changed the model or mode (for example through `exit_plan`) also sends `config_option_update`. `session/request_permission` offers Allow once, Allow always, Allow always in this project (`project`) and Deny.

ACP correlates tool calls and final results by the RPC `call_id`, not the tool name, so overlapping
calls to the same tool retain distinct output and completion status. An approval with a `call_id`
attaches to that call's card; an approval without a matching card gets a placeholder that the call's
own `tool_call` adopts or that `approval_resolved` removes. Name-only legacy output is attached to
the latest active call of that name; it does not override explicit call identities.

RPC `tool_timing` events also carry `call_id`, alongside `name` and `seconds`. Concurrent calls to
the same tool publish their own timing and result as each finishes; clients should correlate by
call ID rather than attach a duration to the most recently displayed tool name.

Native RPC and ACP both retain the requested identity on resume. Contention or a moved-away source is refused without creating a sibling or changing the active session.

A prompt response maps the authoritative outcome. Completed turns return a plain `stopReason` of
`end_turn`; interrupted turns return `cancelled`; a turn that used its whole step budget returns
`max_turn_requests`. Failed, blocked, needs-input and incomplete turns return `end_turn` with
`_meta.dial.outcome` (the Dial outcome) and `_meta.dial.report` (the final report text). Because ACP
stop reasons cannot say this, such a turn also ends with a visible `agent_message_chunk`
("Dial: the turn ended as needs input.", with `_meta.dial.event` `outcome`). The RPC prompt
result carries the same information as `outcome` and a boolean `step_limit`.

ACP plan entries map each todo status explicitly: `pending`, `in_progress` and `completed` map directly;
abandoned tasks are `completed` and blocked tasks are `pending`. ACP has no status for either, so
their entry text is prefixed `[abandoned]` or `[blocked]` with the task note appended in
parentheses, and `_meta.dial.status` and `_meta.dial.note` carry the same values.

In-flight ACP request IDs are rejected before prompt preparation or cancellation has side effects.
Cancellation requests with IDs receive their own replies; cancellation notifications never produce
responses and cannot consume the pending prompt's final response. Cancelling a parked session does
not interrupt the active session.

### Uncertain editor writes

ACP client filesystem writes wait up to 30 seconds for the editor's response. Refusal before
delivery has no write effects; timeout, cancellation, lost acknowledgement or an error after
delivery leaves effects unknown. Diagnostics retain the originating call identity and never
claim that the editor did not write merely because Dial did not observe success. No local write
is substituted after a client error, and confirmed earlier files in a batch remain reported.

On the current connection, an uncertain write blocks another write to that path. Its late response
remains correlatable after cancellation or prompt completion. Only acknowledgement followed by
a successful fresh read releases the barrier; a read racing an unacknowledged write cannot do so.
The pending-write registry is bounded at 128 paths and refuses further writes when full. A client
that never acknowledges requires inspection rather than automatic replay. Reconnecting is not
evidence that an earlier request finished; these in-memory correlations are not a crash journal.

## Building a client

See [client compatibility and conformance](client-contracts.md) for the version policy, schema-checked
request fixtures, cancellation/reconnect handling, revision rules and an executable contract matrix.
The [workflow examples](../examples/workflows/README.md) compose existing skills, session exports and
verified learned-artifact packs without adding a transport or workflow interpreter.
