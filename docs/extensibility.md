# Extensions and project context

Dial has two extension boundaries. Trusted operator integrations can register tools and commands through the Rust `Extension` SDK, configured custom tools, MCP servers and lifecycle hooks. Workspace-provided guidance and skills are untrusted input: they are read-only, size-limited, and never execute programs. Dial never reads configuration from the workspace.

## Lifecycle hooks

Configure hooks with `[[hooks]]`; `event` names a lifecycle point, `command` is an argv array (never shell text), and `matcher` optionally selects tool calls by anchored regular expression. Hooks receive a JSON event on stdin. A JSON response can rewrite `input` before a tool call or `content` after a tool result, and can return a stop/block verdict where supported. Hook arrays append across configuration layers, preserving global hooks when project settings are loaded. The default deadline is 30 seconds. `fail_closed` defaults to true for `pre_tool_use` and false for observational events; set it explicitly when policy requires otherwise.

Supported lifecycle points include user prompt submission, session start/end, before compaction, before subagent spawn, before provider requests, pre/post tool use, and stop. Matchers are compiled and cached. A failing fail-closed policy hook prevents the action; hook failures must not be silently converted into permission.

`message_end`, `tool_call` and `tool_result` are aliases of `assistant_message`, `pre_tool_use` and `post_tool_use`. A `user_prompt_submit` reply `{"prompt":"..."}` replaces the user message for later hooks and the model request; the replacement must be non-empty and at most 256 KiB, or the turn fails.

## Custom tools

`[tools.<name>]` declares `program`, optional `args` and `timeout_secs` (default 1800; `0` disables the limit), plus `description` and a JSON Schema `parameters` object. When parameters are supplied, the tool receives the full JSON arguments object on stdin; otherwise it receives a single `input` string. Custom programs are operator-trusted and run outside the workspace sandbox. Do not configure workspace-controlled executables. To write tools and hooks in Python, see the [Python plugin SDK](#python-plugin-sdk).

## Context and skills

Instruction files such as `AGENTS.md` and `CLAUDE.md` are discovered from the project hierarchy. Instruction files may import others with `@path` (for example `@docs/style.md`): imports expand in place inside an `<import file="…">` block naming their source, at most 5 levels deep, 32 imports per file, and 32 KiB per file. Targets must stay inside the project tree or the home directory; cycles, escapes (including symlinks), and `@` tokens inside fenced or inline code are left as written or refused with a visible `[@path not imported: …]` marker. `@path` references in a user message are expanded into read-only, size-limited content confined to the project root (absolute, `..` and escaping symlinks are refused). Dial also discovers supported context, command, and skill files from common coding-agent directories (including `.claude`, `.codex`, `.gemini`, `.cursor`, `.windsurf`, `.cline`, and `.github`). These files are model context, not executable configuration.

## Skill packages

`dial skills install` (and `/skills install`) fetches skills from a Git repository into Dial's
content-addressed store. Source syntax is `url[@ref][#path]`:

- `url`: any URL the system `git` accepts, including `file://` for local repositories. `git` runs
  with prompts disabled, a 300-second timeout, and `init --template=` so user git hooks and templates
  never load.
- `@ref`: a branch, tag, or commit. Omitted means the remote's default branch.
- `#path`: a relative directory inside the repository. Omitted means the whole repository. `..`,
  absolute paths and drive prefixes are refused.

A package is every directory containing `SKILL.md` under the selected path. Installed skill names
come from frontmatter `name`, falling back to the source directory name; the package name is derived
from the selected path. Symlinks or special files inside a skill are errors; symlinks elsewhere are
ignored. Limits: 256 skills, 2000 files, 32 MiB total, 8 MiB per file, depth 12.

Packages are scoped: project (`.dial/`, the default) or user (`--user`). Precedence is project skills,
then user skills, then installed packages, then other tools' skill folders. A package cannot install a
skill name that another package already provides, and an already-installed package name is refused in
either scope.

Install scripts never run. Updates re-fetch the locked URL and ref and compare commits; a
matching commit reports "already up to date". Registry entries are not re-resolved on update, so an
update follows the URL and ref recorded at install time. `dial skills remove <name>` deletes the lock
entry and prunes the store.

Installed packages are recorded in `skill-packages.lock.json` (version 1) under the project's `.dial/`
directory or Dial's user directory.

### Registry protocol

Dial ships no default registry. Add one under `skills.registries` in settings (name → index URL).
`dial skills search <query>` and `/skills search <query>` query every configured registry. A failing
registry is reported on its own line and does not stop the others.

An index is one JSON document:

```json
{
  "version": 1,
  "skills": [
    {
      "name": "code-review",
      "description": "Review diffs for correctness",
      "url": "https://github.com/acme/dial-skills@v1.2#skills/code-review"
    }
  ]
}
```

- `version` must be `1`. Unknown fields are rejected.
- `url` uses the source syntax above. `dial skills install <registry-name>` resolves an entry by name.
- Schemes: `file://`, `https://`, `http://` only. Size cap 1 MiB. 30-second timeout. Redirects are
  not followed. For a local index use an absolute file URL, such as
  `file:///C:/Team%20Skills/index.json` on Windows or `file:///opt/team%20skills/index.json`
  on Unix. Remote hosts in file URLs are not supported.

## Browsing extensions

In the terminal, use `/extensions` to find and install MCP servers and skills. Listings load in the background when the browser opens. Press `/` to type a filter; MCP catalogs are searched when typing pauses, or immediately with Enter. Arrow keys leave the search field with the filter retained: Up/Down select results and Left/Right switch tabs. Page Up/Down and Home/End also navigate results; `/` resumes editing and Esc clears the filter. Enter in the search field finishes searching, without installing or re-fetching an already loaded query. On a result, Enter (or `i`) requests installation and then waits for confirmation. Searching an index installs nothing.

In Desktop, open **Settings → Connectors** (formerly Extensions). Typing filters installed and curated entries locally. Choose a category to narrow curated entries. **Search** sends the query to the MCP catalog; **Load more connectors** fetches another page. **Back to curated** returns to the local selection. Check credential labels, maintenance warnings and **Setup details** before installing. “No key declared” does not guarantee that authentication is unnecessary.

**Connect** on a hosted app saves the service's own MCP endpoint and opens its sign-in page. No API key or client ID is needed. Dial includes 53 such apps across these categories:

- **Developer:** GitLab, Sentry, Vercel, Supabase, Neon, Netlify, Cloudflare, Grafana Cloud, Honeycomb, incident.io, LaunchDarkly, Postman, Buildkite, Railway, Prisma Postgres, Sanity and Jam.
- **Analytics:** PostHog, Amplitude, Mixpanel and Hex.
- **Workspace:** Notion, Atlassian (Jira and Confluence), Linear, monday.com, ClickUp, Airtable, Dropbox, Todoist, Coda, Granola, Fireflies, Cal.com and Egnyte.
- **Automation:** Zapier and Make.
- **Business:** Stripe, PayPal, Square, Intercom, Attio, Close, Klaviyo, Mailchimp, Mercury, Ramp and Polar.
- **Design:** Canva, Webflow, Miro, Framer and Wix.
- **Web:** Apify.

On 2026-12-17, each endpoint asked for sign-in with a Bearer challenge and described its OAuth setup for that exact address (Atlassian publishes none, so Dial uses its origin). Each also accepted dynamic client registration with PKCE. The provider decides what the grant allows, and a service can still refuse a client or require a paid plan.

Gmail, Google Calendar, Drive, Outlook, GitHub, Slack, HubSpot, Box, Asana and Figma need a client app registered with the provider beforehand, so they are not one-click. Zapier can act on many of those apps through Zapier's own account connections, and Zapier sees that data.

Use **Sign in** for remote servers that require OAuth. **Test** checks access; enabled configuration alone does not prove a live connection. **Sign out** clears the saved OAuth grant and requests a reconnect; it does not revoke provider access, remove API keys or disable the server. Turning a server off requires confirmation.

Choose **Use in chat** or type `@` and part of an enabled server name in the composer. File matches come first, followed by up to five connector suggestions. Use the arrow keys and Tab to insert an editable reference. This does not send the draft, restrict the session to that connector, or grant permissions. Retrieved data may be sent to the selected model provider.

**Block in session** adds a temporary deny rule for the connector's tool-name prefix. The confirmation lists other installed connectors sharing it (names can be normalized or shortened). This blocks matching tool calls, including later additions, and hides those connectors from `@` suggestions. It does not stop a server, lifecycle notifications, already running calls or independent access through other tools. The block lasts for the running engine session, not across restarts. **Unblock in session** removes only the reviewed session rule, never a saved project restriction or another permission rule.

Search and setup fields accept pasted text without submitting it; single-line fields discard control characters. A rejected catalog request clears its loading state, and earlier install progress and setup forms remain subscribed until completion.

MCP result tags appear before descriptions so credential requirements are visible while browsing. Declared API key/token requirements are distinguished from optional credentials and ordinary required settings. `auth unknown` means the listing does not establish the server's authentication requirements, not that it is key-free. Smithery's platform API key is distinguished from the server's own settings. Open details with `v` for declared inputs and metadata limitations; no credential values are displayed in these labels.

Installed/imported MCP command displays omit arguments and remote URLs because either may carry credentials; the saved execution configuration is unchanged. Installations recheck name availability under the settings locks and refuse conflicts rather than overwrite a server installed by another session. Smithery names use the same bare-key normalization as other MCP catalogs.

## Skill catalog

In Desktop, open **Settings → Skills → Browse catalog**. Filter by skill, publisher, or task. **Install** shows the package source before downloading. After confirmation, Dial installs the package for the open project, or for every project when none is open. Added packages are managed on the same page. In the terminal, the **Skills** tab of `/extensions` uses the same catalog and installs to user scope.

Dial ships a curated starter list from [Anthropic](https://github.com/anthropics/skills), [OpenAI](https://github.com/openai/skills), and [Vercel](https://github.com/vercel-labs/agent-skills). Browsing the bundled entries does not contact those repositories. Browsing also reads any indexes configured in `skills.registries`; use **Refresh** to fetch those indexes again. Neither browsing nor installing runs skill scripts. Review third-party skills and their licenses before using them.


## Configuration files

Repository files are never read as configuration. Settings come from the user's global `~/.dial/config.toml`, the per-project `config.toml` in Dial's state directory (`~/.dial/projects/<name>-<hash>/config.toml`, outside the workspace and user-owned), and command-line flags, merged in that order. Hooks may be configured in either file. `/settings sources` reports effective key provenance. Live reload keeps the last valid configuration when a changed file cannot be parsed.

## Plan mode

Each approved plan is saved privately under Dial's state directory (`plans/<session>/<title>.md`), and the implementation turn is told that path. Plan mode uses the launch-only `--plan <model>` override, otherwise an explicitly assigned `coach` model, otherwise main, and restores the model in force before plan mode when leaving it. An approved plan is supplied as context when handing work to subagents.

The most recently approved plan is also recorded in session control state and carried word for word in compaction's exact carry, so a long implementation keeps the approved steps rather than a summary's paraphrase. Plans larger than 16 KiB carry their first 16 KiB, marked truncated, with the path of the full file.

To keep plans with the project, enable `plan.autosave`:

```toml
[plan]
autosave = true
autosave_dir = ""   # empty: .dial/plans in the workspace; relative paths stay inside it; absolute paths are used as given
```

Each approval then also writes `<title>-plan.md` there. An existing file is never replaced: a taken name becomes `<title>-plan-2.md`, and so on, using an exclusive create so concurrent sessions cannot overwrite each other. A failed autosave is reported and does not block the approval.

## Durable tool contracts

Assistant tool batches record each admitted tool's name, semantic revision and canonical parameter/strictness hash in `dial_tool_contracts`. Code-mode calls also bind the admitted callback catalog. Documentation-only changes do not change identity. Session continuation and worker resume validate recorded identities against currently available tools. Saved calls are history, never instructions to replay effects; removed tools do not regain authority from old records.

Extensions increment `Tool::contract_revision()` when identical arguments acquire a new meaning. A changed tool must attest compatibility through `accepts_historical_contract` or provide `project_historical_call` for a settled historical call. A projector is checked for deterministic output and applied only to the provider-facing copy; repeating projection is idempotent after its identity advances. Unpaired calls and callback catalogs require explicit compatibility. Unsupported histories fail with an actionable diagnostic. Compatibility does not rewrite the original record or relax validation for new calls. Built-in identities start at revision 1; built-in semantic revision changes belong in `tools/contracts.rs`. Legacy unversioned sessions remain readable and use current validation for new calls.

Settled native edit calls remain readable when switching among Dial's five supported edit dialects. This compatibility accepts only known built-in revision-1 schemas, with no extension claiming the tool name. Future calls use the newly selected dialect. Training captures use the same projected history and tool schemas sent to the provider.

Execution results carry typed terminal status, effect certainty and committed paths separately from tool-owned payloads. MCP requests rejected before transport admission have no effects; timeouts, cancellation or transport loss after admission leave effects unknown. A terminal protocol reply settles the request. Unknown effects stop the shared lifecycle for inspection and never trigger automatic replay.

For stdio MCP, a terminal reply also waits for local writer bookkeeping before the request returns, so a fast server reply cannot be mistaken for a blocked pipe and close a healthy connection. The existing cancellation and request deadlines still bound that wait; an actually blocked write is torn down and reaped rather than left running.

On normal session startup, Dial can offer previously discovered tools from a private, 24-hour cache without launching the stdio server. Only tool-only servers without server instructions, lifecycle hooks or trusted read-only hints are eligible. Inventory reports these servers as `not_started`. The first use starts the server and rechecks the live catalog before dispatch; a removed or changed definition is refused, and the next turn offers the updated catalog. Cached tools never bypass approval. Explicit discovery still connects live.

## Discover, import and toggle skills

Browse compatible skills from Claude, Codex, Agents (`.agents`/`.agent`) and pi
in this project and your home directory with `dial skills sources` or `/skills sources`.
Browsing does not activate them. Import portable `<name>/SKILL.md` folders explicitly
from those locations or any locally checked-out repository; no downloading or script execution.

```sh
dial skills sources
dial skills import ~/.claude/skills --dry-run
dial skills import ~/.claude/skills --user
dial skills import ~/.agents/skills --user
dial skills import ./vendor/skills/code-review
dial skills list
dial skills disable code-review          # this project
dial skills enable code-review --user    # user default; project overrides still win
dial skills import ~/.claude/skills --user --update --dry-run
dial skills import ~/.claude/skills --user --update
```

Sources can be one skill or a directory of immediate skill folders. Default
destination is `.dial/skills`; `--user` uses `$DIAL_HOME/skills` (normally
`~/.dial/skills`). Project skills shadow user skills. `/skills` lists installed skills,
their on/off state and location. Chat supports `/skills import <path> [--user] [--dry-run]
[--update]`, `/skills enable <name> [--user]` and `/skills disable <name> [--user]`.
Quote paths containing spaces. Invoke enabled skills with `/skill:<name>`.

Toggles persist by skill name in `skills.json` outside the workspace: project state by
default, or Dial's user directory with `--user`. A project setting overrides the user
default, including for same-name shadowed skills. Disabling never deletes a skill; it
removes it from completion, the model catalog and skill-tool loading. Imports and toggles
refresh chat completion immediately and the model catalog on the next turn. While a turn runs,
submitting a draft opens a choice between adding direction now and queuing for after the turn;
Ctrl+Q or Option/Alt+Enter still queues a follow-up directly. Empty Enter with queued work opens a
keep-working/stop-and-send choice, defaulting to keeping the current work running. Sending the
oldest queued message requires explicitly choosing stop and confirming. Other queued messages
are preserved. Slash commands run immediately or are deferred. Previously loaded skill text
remains in conversation history; disabling is not a sandbox or a way to erase that text.

Folders need lowercase/digit/hyphen names and frontmatter with a nonempty
`description`; any declared `name` must match. Invalid entries and conflicts
are reported as skipped. `.dial-import.json` records source paths and hashes.
`--update` only replaces imports from the same source with no local content
changes. Updates are explicit; back up local edits before resolving conflicts.

Symlinks and special files are refused. Limits: 64 KiB per bundled file (80 KiB for the root
`SKILL.md`, including its metadata), 200 files,
8 MiB per skill, five nested directories. Executable permissions are not copied;
invoke reviewed scripts with their interpreter. Harness-specific tool names and
dependencies may need adaptation. Importing does not grant extra permissions.

For the recommended authoring pattern, versioned examples, loader budgets and utility evaluation,
see [Writing and evaluating skills](skills.md). Skills are procedures, not executable tools;
`/skill:<name>` requests guidance rather than running a script.

## Python plugin SDK

[`packages/sdk-python`](../packages/sdk-python/README.md) (`dial_sdk`, standard library only, Python 3.9+) lets you
write custom tools and lifecycle hooks as decorated Python functions in one file. It adds no new
runtime: a plugin compiles to ordinary `[tools.<name>]` and `[[hooks]]` entries, so everything in
[Custom tools](#custom-tools) and the hooks section below applies unchanged, including trust (plugins run
unsandboxed with your privileges), timeouts, approval and `pre_tool_use` gating.
Registration rejects non-integer or out-of-range `timeout_secs` before emitting TOML (tools: 0–3600,
hooks: 0–600; zero means no timeout). The engine still validates generated configuration.

- `@plugin.tool` turns a function into a tool. Its parameters become the JSON Schema `parameters`
  (`str`, `int`, `float`, `bool`, `List[T]`, `Dict`, `Optional[T]`, `Literal[...]`;
  `Annotated[T, "description"]` or `Annotated[T, {"minimum": 1}]` adds schema keywords). A parameter
  without a default is required and unknown arguments are refused. The docstring is the description.
  The return value is the result: strings as is, anything else as JSON. `raise ToolError("why")`
  fails the call; Dial reports the exit code and the tail of stderr to the model.
- `@plugin.hook(event, matcher=...)` runs a function on any lifecycle event (aliases accepted). It
  receives the event object (`event.tool`, `event.input`, `event.output`, `event.cwd`) and returns
  `None` to continue, `Block("reason")` to refuse (exit 2), a string as a notice, or
  `Reply(input=..., content=..., additional_context=..., prompt=..., payload=..., messages=...)`.
- `python3 plugin.py config` prints the TOML to add to `~/.dial/config.toml` or the project's state
  `config.toml`. Tools are named `<plugin>_<tool>` and run with the same interpreter and the script's
  absolute path. `manifest` prints the same as JSON; `tool NAME` and `hook NAME` are what Dial runs.

A configured tool that fails now reports `configured subprocess failed (exit N): <stderr tail>`
(up to 4 KiB), for SDK and hand-written tools alike. See
[`packages/sdk-python/examples/word_tools.py`](../packages/sdk-python/examples/word_tools.py).

## Rust embedding SDK

The Rust SDK exposes `extensions::{Extension, ExtensionHost, Command}` and versioned
`tools::integrations::ext::Tool` with atomic registration. Operator-trusted extensions can register
tools and prompt commands; executions still pass the agent's normal validation/approval boundaries.
It is a Rust embedding API, not a loader for arbitrary workspace programs.

Implement `Extension::name` with a nonempty, unique name and install through
`ExtensionHost::install` before starting a turn. `Extension::api_version` defaults to
`extensions::SDK_VERSION`; each tool's `extension_api_version` defaults to
`tools::integrations::ext::EXTENSION_API_VERSION`. These are separate API versions, not the tool's
semantic `contract_revision`. Version mismatch diagnostics identify the extension (and tool when
applicable) and report expected and actual versions.

Each tool must provide a function schema whose name matches `Tool::name`, with object parameters
and a positive semantic revision. Tool names contain 1–128 ASCII letters, digits, underscores or
hyphens and cannot replace existing tools. Command names use the same characters and must be
nonempty and unique within the host; command handlers return prompt text, not direct tool execution.
An invalid tool, command or collision rejects the entire installation: no sibling tools or commands
are registered and the extension name remains available for a corrected retry. Native extension
code itself is operator-trusted; registration does not sandbox arbitrary Rust code.

`Agent::swap_session` returns `Result<Session>`: workspace/checkpoint preparation failures leave
the current session untouched and must be handled before updating controller state. Controllers
with explicit launch-wide directory access can prepare through
`prepare_session_workspace_with_roots` and publish through `swap_session_prepared`; session-only
grants always come from the incoming session, not the outgoing workspace.

## Lifecycle hooks, path permissions, isolated workers and schedules

**Hooks.** `[[hooks]]` in your user or project-state config (never the repository) run programs at
`user_prompt_submit`, `pre_tool_use`, `post_tool_use`, `stop`, `session_start`, `session_end`, `before_compact`, `before_subagent_spawn`, `before_provider_request`, `context`, `assistant_message`, `after_provider_response`, `session_before_branch` and `session_before_switch`. The event arrives as JSON on stdin.
Exit 0 continues (stdout is shown; for `post_tool_use` it is appended to the tool result), exit 2 blocks
(`pre_tool_use` refuses the call, `user_prompt_submit` rejects the message, `stop` makes the agent continue with the reason for up to 3 rounds; stderr is the reason).
Other exits only produce a notice. On `pre_tool_use`, a timeout or missing program blocks by default (`fail_closed` defaults to true; set `fail_closed = false` for notice-only); on other events it only produces a notice. `matcher` is an anchored regex on
the tool name. Hooks are trusted and unsandboxed like `[mcp.*]`, apply to subagents too, are off in
sealed evaluations, and disable parallel read batching so every call passes `pre_tool_use`.
`before_provider_request` rewrites the model request before each call. `{"payload":..}` replaces the body; handlers chain in order, each seeing the previous replacement. A block (`{"block":..}` or exit 2) refuses that request with an error instead of sending it.

**More lifecycle events.** Aliases are accepted for the names that differ in other harnesses (`before_branch`, `before_switch`, `message_end`, `provider_response`).

- `context` fires before each provider request (before `before_provider_request`) with `{"messages":[..]}`, the request's message list. `{"messages":[..]}` in the answer replaces the list for that one request only (every entry needs a `role`; replacements over 256 KiB or malformed are skipped with a notice). Persisted history is never changed. A block refuses the request.
- `assistant_message` fires when a final assistant reply (one with no tool calls) is complete, with `{"text":..,"step":..}`. It is observe-only: the reply is already saved and cannot be replaced or withheld. A hook may return `additional_context`, which reaches the next request.
- `after_provider_response` is observe-only and fires after each main-session model response with `{"model","stop_reason","latency_ms","tool_calls","usage":{prompt_tokens,completion_tokens,reasoning_tokens,cache_read_tokens,cache_write_tokens}}`. Exit 2 or a block changes nothing.
- `session_before_branch` (`/branch`, `/undo`, `/retry` rewinds, `/fork`, ACP `fork_session`) and `session_before_switch` (`/new`, `/resume`, `/sessions`, RPC `new_session` and `resume`) are cancelable. The payload has `reason` and the target ids; exit 2 or `{"block":reason}` refuses the change and leaves the session as it is, showing the reason. Use `fail_closed = true` to make a crashing hook refuse too.
- `additional_context` (also `additionalContext`) is a result field on `pre_tool_use`, `post_tool_use`, `user_prompt_submit`, `assistant_message` and `context`. The text (clipped to 4 KiB per answer, repeats dropped, discarded when the same event blocks) becomes a transient harness note on the next model request. It is delivered once, is never written to session history, and never changes a tool result.
- `before_compact` can return `additional_context` for an explicit summary operation. Notes are attributed untrusted data, bounded to 4 KiB each and 8 KiB aggregate, budgeted as transient user input in portable and native summary requests, and discarded if a hook refuses. They do not become system instructions or stored conversation. Background compaction does not run this hook.

```toml
[[hooks]]
event = "pre_tool_use"
matcher = "write|edit"
command = ["sh", "-c", "grep -q '\\.env' && { echo 'no .env edits' >&2; exit 2; } || exit 0"]
timeout_secs = 0
```

**Path permission rules.** `/permissions deny --persist write --path .env --path 'secrets/**'` keeps the rule
(`--persist` must directly follow `allow` or `deny`). Globs are project-relative, a pattern without `/` matches at any depth, and matching is
case-insensitive on macOS. They apply to `read`, `write`, `edit` and `ast_edit`; hashline patch headers
are inspected, an undeterminable target is denied by deny rules and never granted by allow rules, and an
allow rule must cover every file a call touches. They do not cover `bash`, `grep` or `glob`.
The permissions UI repeats this limitation when adding, listing or removing path rules. A
native `deny read '*.pem'` is not a shell sandbox and does not prevent `bash` from reading
that file; choose the appropriate sandbox and approval policy for shell commands.

**Isolated workers.** `task` accepts `isolation: "copy"` for mutating agents (`worker`, `test-runner`, and custom agents that set `mutates`); read-only agents are refused. The worker edits a private
copy of the project (dirty and untracked files included; `.git`, `.dial`, secrets and build caches
excluded). Afterwards only changed files are merged back, each only if the project's file is still what the
copy started from; others are reported as conflicts, never overwritten, and the full copy is kept. Merges
go through checkpoints (`/undo` works). On remote endpoints isolated workers run concurrently. This is a
file copy, not `git worktree`, so it works with dirty trees and non-git projects.

### Schedules

`dial schedule add "prompt" --every 30m --watch 'src/**/*.rs' [--allow read,edit | -y]`,
`dial schedule add "prompt" --at 08:00 [--days weekdays]`,
`list`, `remove <id>`, `log <id>` and `run [--once]` (a foreground scheduler, one per project; keep it in
tmux or launchd). Runs are ordinary `dial -p` children, read-only unless `--allow`/`-y` was given at add
time, one at a time. Schedules run only while a scheduler does: `dial schedule run`, or Routines turned on in
Desktop. `/schedule` in the terminal says whether one is running.

Clock times (`--at`, repeatable or comma-separated: `08:00`, `8am`, `6:30pm`) run in the computer's
local time zone and follow daylight-saving changes; `--days` limits them to `weekdays`, `weekends`,
a range such as `mon-fri` or a list such as `mon,wed,fri` (default every day). A time that passes
while no scheduler runs (the computer slept, or Dial was closed) still runs once if a scheduler sees
it within six hours; older ones are skipped rather than replayed. `list_schedules` reports each
entry's `next_run`. In Desktop, the **Routines** button under Companion chat lists these schedules
and creates new ones from a prompt, a time and a day picker, with a preview of the next three runs;
saving asks for confirmation and,
when no scheduler is running, offers to run routines in the background. Routines that read email
need a mail connector (Settings → Connectors). **View** opens the latest run’s chat. Chats linked
to saved routines by their retained run logs stay out of the sidebar, including sidebar search.
The sidebar count shows unpaused routines while the scheduler is running, or zero when it is off.

Nobody answers approval prompts during a scheduled run, so `schedule add` stores one
of two policies: read-only (the default, also `--approval readonly`) with the `--allow` list, or every
tool call approved (`-y`/`--yes`, `--approval auto` or `--approval-mode yolo`). Any other approval mode
(`--approval ask`, `write` or `yolo`; `--approval-mode always-ask` or `write`) is refused with an error
and nothing is saved, as is `-y` combined with an explicit approval mode other than `auto`. Watch
triggers wait for edits to settle. A run starts on the watched content it sees
at launch; that content is the acknowledged baseline. Any change to the watched files between launch and the
end of the run is kept as a pending change, whether the run wrote it or an editor did: the two cannot be told
apart, so an edit made while the run is active is never absorbed silently. The pending change gets exactly one
coalesced follow-up run after the usual settle delay. If that follow-up changes the watched files again, the
schedule is paused for review: neither intervals nor watch triggers start it, and the pause survives restarts.
Re-adding the schedule (`remove` then `add`, which creates a new definition) is the acknowledgment that clears
it. A run that keeps editing its own watched files therefore runs at most twice per burst, then pauses.
Schedule run state (last-run times and watch baselines) is one file, `schedule-runtime.toml`, in the
project's private state directory, written atomically so the two parts never diverge. While it is absent, a
legacy `schedule-state.toml` + `schedule-watch.toml` pair is read. Once the new file exists the legacy pair is
ignored and never deleted by dial; remove those two files by hand when you no longer need them. The file is
read strictly: a missing file starts fresh, but a corrupt or unreadable file stops `dial schedule run` with an
error naming the file rather than re-running every interval schedule. Move the named file aside to reset history.
Definition and checkpoint publication flush the file and, on Unix, synchronize its parent directory
before acknowledging success. A post-publication sync error reports uncertain durability: the new
file may already be visible, so inspect it rather than assuming the write never happened.
In the terminal, `/schedule add` accepts the same repeated or comma-separated `--allow` values
and reports the resulting access policy when saving. `/schedule run` runs due entries once in
a background job. Use `/schedule log <id>` for retained output. `dial schedule run` runs the
scheduler in the foreground unless `--once` is supplied. A named allow list does not grant
approval to unlisted write tools.

Failed child starts preserve the pending watch trigger and interval timestamp; retries use a
separate exponential backoff from 2 seconds up to 60 seconds. Filesystem notifications are bounded
and coalesced; overflow or incomplete watcher coverage requests a conservative full rescan.
If run state cannot be saved, no new run starts until a save succeeds: the scheduler retries at the end of
each pass and reports the error once, and `dial schedule run --once` returns it. This only stops further
launches; a crash or disk failure can still lose a completion that was not yet durable. A watch whose post-run
fingerprint cannot be computed keeps its last trustworthy baseline and is compared against it next time; if
that run was a follow-up, the entry pauses for review instead. Nothing is silently re-baselined. A watch whose
fingerprint fails is retried every 30 seconds, and events,
pending follow-ups or a missing baseline do not re-hash it sooner.
Directory create/remove and rename notifications also request a full rescan: a directory path
need not match a watched file glob, and some backends emit no descendant notifications.
Watch fingerprints include file content, so same-size edits with restored mtimes are detected.
Verification streams at most 16 MiB per file and 64 MiB across a shared batch of overlapping watch
sets; an unreadable, changing or over-budget file reports incomplete coverage rather than unchanged
content. This adds bounded disk I/O, not a measured scheduler speedup. Older metadata-only baselines
remain readable and conservatively cause one change observation.

## Git tools, budgets, custom agents and HTTP MCP

**`git` tool** (an integration, on by default). Structured `status`, `diff`, `log`, `show`, `branches`
(no approval) and `add`, `unstage`, `commit`, `branch_create`, `switch`, `push`, `pr_create` (approval),
plus `pr_view`, `pr_checks`, `issue_view` through the `gh` CLI. Arguments are validated and never pass
through a shell; external diff drivers and textconv are disabled, read actions run without repository hooks, and approved `commit` and `push` run repository hooks unless `git.bypass_hooks` is set; push never forces.
Host-side reads, including history and ref reads, disable configured clean/smudge/process filters
for the invocation. Worktree comparisons can therefore show raw content or report modified files
that would be clean after conversion. Tool output names disabled drivers, not their commands. The
read is refused if configuration cannot be checked, a driver cannot be disabled, or a textconv
driver is configured. Use approved `bash` when the converted view matters.
Path permission rules apply to `git` `paths`. Default prompt commands `/review`, `/commit-work` and `/pr` use
it; a file in `.dial/commands/` with the same name replaces them. The former `commit` prompt command is now `/commit-work`, since `/commit` is the commit command that generates the message and commits.

**Budgets.** `[budget] max_session_cost_usd` and `max_turn_cost_usd` stop a turn between model
requests. A turn's observed-cost allowance is shared across automatic verification repairs,
stop-hook continuations and auxiliary work; continuations do not reset it. These are observed-cost
boundaries, not invoice ceilings: missing pricing/usage and in-flight requests can add charges.
A model without known pricing cannot be stopped by an estimated charge (`/cost` shows pricing availability).
`[budget] warn_session_cost_usd` and `warn_turn_cost_usd` only notify: each warns once when spend first reaches the threshold, never stops work, and is read from the live configuration. Session spend includes subagents, since they charge the same ledger.

**Custom agents.** `[agents.<name>]` with `base` (`scout`, `reviewer` or `planner`), `prompt`,
optional `description`, `tools` (can only narrow the base's tools) and `max_steps`. Writers are not
configurable because approving a worker launch is decided without the configuration.

**Task model routing.** Delegation uses the first assigned model in a purpose-specific chain:
implementation workers try `task`, `coach`, then `small`; scouts and custom read-only agents try
`small`, then `task`; reviewers and test-runners try `tester`, `coach`, `task`, then `small`;
planners try `planner`, `coach`, `task`, then `small`. Main is used only if no helper in that chain
is assigned. This does not change maintenance roles or select unconfigured providers. Explicit
operator agent definitions and explicit per-call `model_profile` selections remain deliberate
overrides of the automatic role routing. See [Model routing](model-routing.md).

**HTTP MCP.** `[mcp.<name>]` takes `url` instead of `program` (https, or http on localhost) with
`bearer_env` naming an environment variable that holds a token, optional `headers`, and OAuth 2.1
sign-in (protected-resource and authorization-server discovery, dynamic client registration, PKCE)
via `/mcp login <name>`. Streamable HTTP with JSON or SSE replies and session ids is supported. `transport = "sse"` selects
the legacy HTTP+SSE transport: the event stream opens first, its `endpoint` event names where
requests are POSTed (it must stay on the server's origin), and replies arrive on that stream.
HTTP redirects are refused: configure the final endpoint URL so credentials and session IDs are
never forwarded to an unvalidated destination. OAuth refresh retries apply to HTTP 401 only;
HTTP 403 retains its status instead of being reported as an expired token.
Stored OAuth grants are bound to the exact validated server URL, not just its configured name:
changing the URL (including its path or query) requires `/mcp login <name>` again. Older grants
without a resource binding also require sign-in again. Discovered OAuth metadata, authorization,
token and registration endpoints must use HTTPS, except for localhost/loopback HTTP; private LAN
addresses and `.local` names do not qualify for that exception. Stored token endpoints are checked
again before refresh. These rules do not change other providers' OAuth endpoint policies.

Lifecycle signals coalesce in bounded storage rather than accumulating an unbounded queue.
Closure takes priority; notification degradation still invalidates cached definitions. A stale
tool catalog can retry validation when a caller needs the server, under a bounded catalog deadline,
cancellable lock/request waits and a one-second retry cooldown. Calls using stale or changed
definitions remain refused until validation succeeds; concurrent invalidation is not erased by
an older successful listing.

Startup and refresh share the same tool-list policy: at most 256 parsed tools and 50 pages per
server, with explicit cutoff notices for a bounded prefix. Streamable-HTTP notification reconnects
send `Last-Event-ID` when the server supplied a usable SSE cursor (at most 1,024 bytes). Empty or
unusable IDs clear resumability; NUL-containing IDs are ignored. Legacy SSE remains cursorless.
Replay depends on server support and does not remove conservative notification-health degradation
or guarantee duplicate-free delivery. These contracts are locally fixture-tested, not verified
against live external servers.

**MCP discovery and install.** `/extensions` (MCP tab) immediately shows the curated list and loads
the first page from the official MCP registry, Smithery, npm and GitHub in the background (read
concurrently), even with no query. `/` filters loaded rows while typing; Enter searches every remote
catalog. The list scrolls
endlessly: moving the cursor within five rows of the end loads the next catalog page, and `n` still
loads it on demand. To find local servers configured by other apps, press `f` in the MCP tab.
Review the project and home settings paths, then confirm to scan them once. Opening or refreshing
the browser does not scan those files. `i` on a `found` row separately confirms a re-read and
import into Dial. Remote MCP results for the submitted query retain the provider's relevance matching instead
of being hidden by an additional literal-text filter; rows whose name equals the query come first,
then rows whose name contains it, each group in listing order. The official registry requests latest versions
and follows its cursors; browsing is not limited to ten pages. Its search matches listing names
only. Smithery listings remain visible even
when their connection details are unavailable; those details are fetched when installing, not while
browsing. A server listed by several providers on a page appears once with every source badge:
listings fold together when their owner-qualified names match or their installs run the same npm
or PyPI package, and a GitHub row folds into the one listing that names its repository.
Provider failures are reported alongside any available results, not treated as a complete catalog.

npm and GitHub cover servers that are not published to a catalog. npm rows are packages tagged
`mcp` whose manifest declares a command (libraries are left out); they run as
`npx -y <package>@<version>`, or `npx -y --package=<package>@<version> <command>` when the package
has several commands and exactly one is named like the package or contains `mcp`. GitHub rows are
repository search results (an empty query browses `topic:mcp-server` by stars). A repository is
resolved only when installing: its root `package.json` or `pyproject.toml` must name a package
published on npm or PyPI whose metadata names that same repository as its source, and the package
must have one clear command (PyPI packages run as `uvx --from <package>==<version> <command>`).
Otherwise the row says why and links the repository to set up by hand. Neither listing declares
environment values, so a server that needs them fails the install health check and nothing is
saved. Anonymous GitHub search allows about ten searches a minute; `GITHUB_TOKEN` or `GH_TOKEN`
raises the limit and is sent only to `api.github.com`.
These catalogs are not an exhaustive list of every MCP server: a server must be published to one
of them to appear in remote search. `i` installs; installation always asks for confirmation first.
Before a server that runs as an `npx` or `uvx` package is started for its install health check
(from `/extensions`, an import, or the `mcp_servers` tool), Dial asks [OSV.dev](https://osv.dev) whether that package and version are
reported as malicious: an OpenSSF `MAL-` record, or an advisory tagged CWE-506 (embedded malicious
code). If so, the server is not started or saved, and the advisory ids are shown. Only the package
name, ecosystem and pinned version are sent. Ordinary vulnerability advisories do not block a
server, and when OSV cannot be reached within 5 seconds the install continues unchecked.
The curated list includes the [official Nuxt MCP server](https://nuxt.com/docs/4.x/guide/ai/mcp),
available as `nuxt` even without registry access. It uses Nuxt's documented stdio bridge,
`npx -y mcp-remote https://nuxt.com/mcp` (Node.js/npm required).
It also includes `graphify`, the local MCP server of [Graphify](https://github.com/Graphify-Labs/graphify),
which answers questions about a code knowledge graph: `query_graph`, `get_node`, `get_neighbors`,
`shortest_path`, `god_nodes` and more. It runs `uvx --from graphifyy[mcp] graphify-mcp` (uv required)
with `cwd = "."`, which resolves against the project root of each session (also under `-C`), so
one installed entry serves every project's own graph. It needs no account or key and reads
`graphify-out/graph.json` there (or under `$GRAPHIFY_OUT`). Build or refresh the graph in the project
first, for example `uvx --from graphifyy graphify extract . --code-only` (a local tree-sitter pass;
nothing leaves the machine), and consider adding `graphify-out/` to `.gitignore`. The server starts
without a graph and loads the file on each call, so a rebuilt graph is picked up without a
reconnect. The hosted `https://api.graphify.com/mcp` endpoint is a different server that needs a
Graphify Cloud account and `/mcp login`.
Required environment values are requested in a masked
form and saved in that server's `[mcp.<name>]` entry (`env`); Dial never guesses them. Servers that
need a header or a templated URL are not installed from here: the details pane names what to add by
hand. Each install starts the server once and saves nothing unless it starts and lists tools, with
one exception: a remote server that answers HTTP 401 with an OAuth (`WWW-Authenticate: Bearer`)
challenge is reachable but needs your account, so its `[mcp.<name>]` entry is saved and Dial tells
you to run `/mcp login <name>`; after the browser sign-in, `/mcp reconnect` connects it (`/mcp test
<name>` checks it). Dial never starts that sign-in by itself. A 401 without an OAuth challenge, a 403, or a
server configured with its own `Authorization` header or `bearer_env` still saves nothing. Imports
from other tools and Smithery installs follow the same rule. npm
and PyPI packages are pinned to the version the registry lists; `npx`, `uvx` or `docker` must be on
PATH. Config names are the last segment of the listing name (`io.github.acme/notes` → `notes`).

A global install preserves existing MCP entries whose command or URL is supplied by the current
project configuration. The new entry must work as a standalone global definition; Dial does not
copy project settings into it or overwrite an existing server. If Dial reports that an enabled
entry needs a `program` or `url`, check the server named in the error, not just the one being
installed. Complete that entry in the scope where it should run, or remove it if it is obsolete.

Configured servers start connecting while Dial opens, in parallel with the session and the first
agent, each within its own startup budget. Normally the first model request does not wait for
servers still connecting. If `--tools` explicitly names an MCP tool that has not registered yet,
Dial waits for the startup pass before rejecting unknown names. Each ready server otherwise
joins at a turn's first request independently of slower servers;
servers whose sanitized or shortened tool-name prefixes can collide join together so names stay
stable across runs. Passive arrivals never change the system prompt or cached prefix mid-turn.
Meanwhile each request carries a transient notice naming them as still connecting, outside the cached system prompt. `tool_search`, `mcp_servers` and loading a tool not yet
registered wait for them. Exiting before they connect cancels the connection and stops their
processes.

The agent has the same reach through `mcp_servers`: `list` (default), `search` with optional
`query` (reads listings only, downloads and starts nothing) and `install` with `id` from a search
result (`npm:<package>` and `github:<owner>/<repo>` ids resolve as above). Only `install` needs approval. It returns `needs_input` with the variable names when values
are required, and the user enters them in `/extensions`. It returns `needs_sign_in` after saving a
server that asks for an OAuth sign-in; the user then runs `/mcp login <name>`. An installed server takes effect in the
next session; `/mcp` shows its status. Smithery servers still install through their settings form
(`/extensions` → `i`, or `/mcp smithery-install`). Archived upstream packages (Brave, Slack,
GitLab, Puppeteer) are listed with that note because they still install.

`list` distinguishes the server's negotiated capabilities from Dial's own `client_capabilities`.
Dial advertises roots with `listChanged=false` and answers server `ping` and `roots/list`
requests. It does not advertise sampling or elicitation; `sampling/createMessage` and
`elicitation/create` appear in `unsupported_client_requests` and receive `-32601` with an
explanation if attempted. A connected server can still require an unsupported callback for a
particular tool workflow. Connection success is not full protocol compatibility, and neither a
server request nor its capability declaration authorizes model calls or human-input prompts.

Large MCP tool results that consist solely of one JSON array (or a one-field object containing
it) show the exact number of entries **in the reply** and a few example field names from its
first three entries instead of dumping the rows. This applies from 8 KiB and only after Dial
retains the complete protocol result. Follow the artifact link to inspect the values; `eval`
callbacks still get the original structured data and can select fields without printing the full
payload. Errors, separate text or media, and objects with pagination fields keep their ordinary
presentation. The entry count is not a count of all pages on the server.

MCP lists refresh while the session runs. A server that sends `notifications/tools/list_changed`, `resources/list_changed`, or `prompts/list_changed` is re-listed once: tool announcements are debounced for 100 ms and a refresh that is already running is not repeated, so a burst of announcements costs one `tools/list`. Tools change only at the next model request, never mid-request. A tool the server removed refuses calls with "removed by its server", and a tool whose definition changed gets a new identity and is offered from the next request. A failed re-list keeps the previous list and shows a notice. Each session keeps at most 16 notices, dropping the oldest first. Resource and prompt listings are cached until the server announces a change.

In Desktop, `/marketplace` and `/extensions` open the connector catalog; add `skills` to open Skills. `/mcp` opens server settings. Use `/mcp test`, `enable`, `disable`, `remove`, `login` or `logout` with a server name; `/mcp reload` reconnects. `/mcp resources`, `/mcp prompts` and `/mcp notifications` ask before connecting to all enabled servers. Notifications lists supported capabilities, not past events. `/mcp prompt` connects only to the named server (even if disabled) and shows the response for review without sending it to the model.

RPC discovery names the default operation, `list_mcp_servers`. It reads redacted definitions without connecting. Use `list_extensions` for catalog rows, `extension_action` for tests and configuration changes, `mcp_login` or `mcp_logout` for credentials, and `apply_settings` with `reconnect: true` to reload.

In the terminal, `/mcp prompt <server> <name> [key=value…]` appends the response below your draft for review. Cancel with the usual job cancel. Both clients accept shell quoting (`topic="release notes"`), reject malformed arguments, sanitize text and replace non-text content with `[<type> content omitted]`.

## Structural guidance

Portable rules may declare `astCondition` (one pattern or a bounded list) and an optional
`astLanguage`. Structural matching inspects finalized source-bearing tool arguments before effects,
including native editor replacement and insertion fragments. It does not parse incomplete streamed
JSON or claim to lint the complete prospective file. File scopes use the editor's native target
parser, including rename destinations. On a judged `question` rule,
`astCondition` only prefilters which tool calls are judged. Invalid grammar and matching-budget
failures stop the proposed execution. See [Stream rules](stream-rules.md) for the full rule format.
