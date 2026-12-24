# Commands and help

Find actions through the goal-first palette, slash completion and command help.

[Terminal overview](terminal-interface.md) · [Documentation index](README.md)

- **Action palette:** `Alt-K`, `F1` or `/palette` starts with a short list of goals: start or
  continue work, review changes, manage ongoing work, configure Dial, browse all actions, or
  **Search local** across Actions, Settings, Sessions and Help (`all:` remains supported).
  The action list uses a compact scrolling panel with nearby hints; pickers and Plan/Progress retain
  their full-height views. Choose a goal to drill into relevant commands; return to the goal list before closing. Up to
  three actions you ran from the palette this session (idle or during a turn) lead the goal list, marked *recent*. While
  nothing is typed, digits `1`–`9` run the matching visible row (pickers keep digits for filtering).
  Search is fuzzy; a phrase of two or more words that matches nothing that way ("undo the last
  changes") is matched by its words against command names and descriptions instead.
  Type at any point to search available actions, including expert workflows and enabled skills,
  without replacing your chat draft. Command names and task-oriented labels both match.
  The selected action shows its exact slash command, description and, while busy, whether it
  runs now, waits or stops the turn. Required arguments are collected before execution.
  Pasting never runs an action. Provider discovery waits until Models or Providers opens.
- **Pickers and `/help`:** run bare, `/approval`, `/effort` (`/reasoning` and `/thinking` too), `/profile`,
  `/theme`, `/queue` and `/permissions remove` open a searchable list in the TUI with the current value
  marked; `Enter` applies it and `Esc` cancels. `/queue` rows edit on `Enter` and remove on a second
  press of `Delete` or `x` (on an empty search) on the same row; the first press names the item, any
  other key cancels, and `Backspace` only edits the search. The argument forms still work in scripts
  and text output.
  `/help` opens the goal-first palette; `/help text` prints the command list and `/help all` includes
  the advanced sections. The footer lists the keys the current mode uses; Esc clears before going back.

- **Slash commands:** typing `/` opens a list of everyday built-ins and your `.dial/commands/*.md`.
  Type part of a name to find more, including available expert workflows. `Up`/`Down` move
  (wrapping, with a position counter for long lists), `Tab`/`Right` complete, and
  `Esc` dismisses without losing the draft. Without navigating, `Enter` sends exactly what you
  typed, so a full command runs at once; after you move the highlight with `Up`/`Down`, `Enter` accepts and
  runs the highlighted command. File mentions (`@path`) complete the highlighted file on `Enter`, also mid-draft while you type the mention; paths with spaces are inserted quoted (`@"My Notes.md"`). Built-ins
  win over a custom command with the same name. `/clear`, `/resume`, `/palette`, `/commands`, `/tree`,
  and `/branch` still work but are hidden from menus in favor of `/new`, `/sessions`, `/help`,
  `/help commands` and `/sessions this|branch`. Use `/review files` to inspect checkpointed changes
  and `/undo files` to restore files without rewinding the conversation.
- **Starting fresh:** `/new` and `/clear` start a new session with the same model, reasoning level,
  extra folders, plan mode and approval mode. Add a prompt (`/clear explain the parser`) to send it there.
  If the previous session has messages, the notice shows the `/resume` command that returns to it.
- **Unavailable commands:** commands that need a Git repository, an active session or an idle
  session stay searchable in completion and the palette but are dimmed with the missing
  prerequisite; running one prints the reason instead of failing later. Availability comes from
  cached state, so typing never probes the filesystem.
- **CLI equivalents:** `/help <command>` (or any alias) explains the command and shows its matching
  `dial …` entry point, for example `/help rename` shows `also: dial sessions rename`.

## Expert workflows

Start ordinary work with a goal, review a plan when needed, delegate bounded work, and inspect
the check results before accepting the change. See [Everyday Dial](everyday.md#plan-and-delegate).
Use `/goal guided <idea>` for an interview or `/goal contract <task>` for structured completion criteria. Use `/help all` to find advanced workflows such as `/loop`. Availability depends on the terminal and its connection; see the [documentation index](README.md) for other entry points.

## File completion cache

File mentions (`@path`) use an ignore-aware background scan of the project root, refreshed
at most once every 30 seconds. Scans have a 10-second time budget, a 50,000-entry cap
(files and directories), and an 8 MiB budget for cached path names, not file contents.
They do not follow symlinks. These bounds keep traversal and memory use limited without
running the scan on the input thread.

A **File completion** notice identifies the actual cause: the time budget, entry cap,
path-name budget, or unreadable paths. Each cause is reported only once for the current
project root, even when files change or the condition goes away and recurs. Changing the
root resets this warning history; new causes are still reported.

For limits, start in a narrower project directory or exclude large generated/dependency
directories through `.gitignore` or `.ignore`. For unreadable paths, check that the root
exists and its directories are readable. A partial cache only limits suggestions: type
a path explicitly to attach a file that was not indexed.

## Hubs and panels

Related actions share one entry point. Some older spellings still run but are hidden from menus.

Every panel shows its keys with **F1** or **?**, and typing `/` in a panel's search field is never
swallowed. Lists in Settings and Providers stop at their first and last rows rather than wrapping.

- **`/mode`** picks plan mode, approval, Read-only tools, or the skill catalog (`/mode skillful`). `/plan` and `/approval` stay listed.
- **`/dirs`** adds, removes or lists workspace directories (`/add-dir`, `/remove-dir` still work).
- **`/collab`** hosts, joins, leaves, stops or lists live collaboration rooms (`/join`, `/leave`).
- **`/learn`** opens the learning and self-improvement actions (`/improve` still works).
- **`/share`** offers an encrypted link, a transcript export, a dump, or **Copy last answer**
  (`/export`, `/copy`, `/dump` still work). `/trace` stays separate.
- **`/git`** opens Status, Diff, Commit and Log tabs; `Tab`/`Shift-Tab` switch tabs and keep the
  commit draft. `/git tab status|diff|commit|log` opens a tab directly, `/git <revision>` still
  shows that revision (even one named `status`), and `/git commit run [flags]` runs `/commit`.
  Git mutations run in a single background job per panel with a persistent busy indicator; another
  operation against the same repository is refused until it finishes, even after closing and reopening
  the panel. Closing does not cancel an in-flight Git write. Workers are also bounded across repositories.
  Reopening shows a still-running operation and its eventual completion or error, without retrying it.
  Recovered outcomes stay visible until the next input. The latest outcome per repository is kept for
  this process only (up to 32 repositories / 128 KiB of retained paths and text, 4 KiB per message;
  oldest outcomes are evicted).
  Failed commits retain the draft. Both the commit composer
  and AI staging prompt support the shared editor bindings, cursor movement and paste. `Ctrl-G`
  in the composer generates a message for explicitly staged changes only: it never stages files.
  File discard requires a second deliberate `Delete`; hunk and marked-line discard require a
  second deliberate `x`. Navigation or repository refresh cancels an armed discard.
- **`/activity`** opens Attention, Workers, Processes, Downloads, Compute, Schedule and Queue tabs;
  Left/Right or `Tab`/`Shift-Tab` switch them. `/workers`, `/processes`, `/compute`, `/schedule`
  and `/queue` open their tab; `/activity downloads` embeds the existing Models download owner.
  `Ctrl-Shift-F11`/`Ctrl-Shift-F12` reaches inner tabs; `Alt-PageUp`/`Alt-PageDown` and `Ctrl-Tab`
  are alternatives where the terminal forwards them. Attached terminals keep their input.
  Attention distinguishes loading, observed empty results and unavailable sources. Worker and
  process entries open the exact selected owner, without starting, retrying or attaching work.
  Back from an Attention drill-down restores its filter and selection; switching sibling Activity
  tabs does not add extra Back steps.
  `/queue` opens this same Queue tab whether idle or working. Picker actions identify the original
  message, so a stale selection cannot edit or remove its replacement. Typed `/queue edit N` and
  `/queue remove N` target one current row; extra arguments leave the queue unchanged.
  To edit a second message, finish or cancel the first edit—even if its draft text is empty.
- **`/extensions`** browses MCP servers, skills, tool groups and hooks; `/extensions
  mcp|skills|tools|hooks` opens a tab and `/hooks` opens the Hooks tab.
- **`/stats`** opens searchable Usage / cost, Tokens, Sessions and Tools tabs across sessions.
  `/stats <range>` and `/stats --port <port>` behave as before; `/usage` (provider quotas, with
  each account's plan or tier such as `Plus`, `Pro` or `Max 20x`) and
  `/cost` (this runtime's accounting) stay separate. Quota summaries retain each bucket's name
  alongside its window, plus unlimited and overage notes. Usage above 100% represents reported
  overage and is not capped at 100%.
- **`/inbox`** lists this session's notifications. **Mark all read** appears above entries; choose
  **Show unread only** or use `/inbox unread` (`/inbox all` restores the full list).
  `Enter` reads a notice and marks it read; `/inbox read-all` clears the unread count.
  Repeats within one minute coalesce with an occurrence count and reopen read notices. At the
  200-entry bound, read notices are removed first; unread eviction is explicitly counted, not silent.
  **`/doctor`** lists local diagnostics and reviews a fix before applying it. **`/accounts`** lists saved logins
  without showing credentials. **`/set <key> [value] [--project]`** shows a setting and its source
  or saves a validated value.

## Topic help

Use `/help <topic>` to print a documentation path and a short introduction. Topics include
`composer`, `command-reference`, `shortcuts`, `sessions`, `models`, `settings`, `turns`,
`terminal`, `everyday`, `stop-scopes`, `undo-meanings`, `tools` and `setup`. If a name is both a
command and a guide (for example, `/help models`), the response includes usage and the guide.
An unknown name shows the topic index rather than the full command list. `/help commands` lists
custom commands; `/help text` and `/help all` keep the plain-text built-in command lists. Topic
help never opens an external program or starts a model request.
