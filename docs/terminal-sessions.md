# Sessions and history

Resume, search, branch, share and move conversations while preserving their recorded history.

[Terminal overview](terminal-interface.md) · [Documentation index](README.md)

For independent Dial sessions in the same checkout, `/peers` lists live peers and your own ID;
`/peers send <id> <text>`, `/peers claim <paths...>` and `/peers clear` exchange messages and
manage advisory path claims through ordinary transcript notices. Commands wait until an active
turn finishes. See [Session coordination](session-coordination.md) for delivery, safety and opt-out details.

- `/sessions` and `/resume` open the current project's conversation picker. Pinned sessions lead,
  then date groups (Pinned, Today, Yesterday, This week, Older; headers are not selectable), each
  ordered by the last conversation message, not journal maintenance. Empty sessions are hidden unless pinned;
  **Tab** includes them, and the hidden count appears only when some are hidden. Titles take priority
  over IDs and model details; the selected conversation shows its latest prompt and answer, and in
  wide terminals (100+ columns, 18+ rows) a preview pane shows its first and last turns instead.
  Across projects the title reads **Resume · all projects**; on the current session Enter is labelled
  **return to it**. Search
  matches words in any order across titles, prompt/answer previews, model and ID, with exact title
  matches first. The header reads `showing N of M` when the first page (200 per kind) does not hold
  every journal; **Ctrl-A** loads all of them, and a search that matches nothing in the loaded set
  says so.
  Keys: **Ctrl-U** clears search; **Esc** clears a non-empty search first and closes on the next
  press; **Ctrl-B** pins/unpins (**Ctrl-P**/**Ctrl-N** move the selection); **Ctrl-R** renames the selected session (edit the title in the
  search line, **Enter** saves); **Ctrl-F** forks it; **Ctrl-D** deletes it after confirmation (the
  current session is deleted with `/delete`); **Ctrl-G** toggles this project and all projects (all
  projects shows each session's project directory; resuming a session from another project is
  refused with a pointer to `/move`); **Home/End** and **PageUp/PageDown** navigate; **Enter**
  resumes; **F1** shows the picker's key help. **Up/Down**, **PageUp/PageDown** and **Home/End**
  scroll that help on short terminals; **Esc**, **Enter** or **F1** returns to the unchanged picker.
  Picker navigation follows your keymap (`/hotkeys`).
  A session another process owns is marked `[open elsewhere]`. Resume never opens a copy:
  close its owner, use `dial attach ID` to join it, or explicitly fork it with **Ctrl-F** or `dial --fork ID`.
  `/resume <id-prefix>` opens a unique ID directly, including empty sessions; an ambiguous prefix
  opens the picker with that prefix as its search. Choosing the current session notes
  `Already in session`. After a resume, the note shows the title, model, last activity and the
  recorded state: tasks, checks, an unfinished goal, jobs kept outside the session, and jobs that were
  running before and are not restarted. `/tree forks` opens the picker titled **Session forks**, showing fork depth across sessions: each fork is indented under its
  parent, and siblings are ordered most recent first; it includes empty sessions initially. The picker
  keeps up to 200 conversations and 200 empty sessions; listing occurs once per open, and each action
  reloads the list rather than running per keystroke.
  `dial --restore` opens the parent conversation first, then explicitly rebinds eligible interrupted
  workers through the normal safe resume path. Use `-r <id> --restore` to name the parent; without
  an ID it continues the latest conversation. It does not resubmit the main prompt, replay completed
  calls or restart completed/cancelled workers. Refused workers remain interrupted with a reason.
  Chat history saved before the `task` tool gained optional `scope` and `deliverable` fields
  remains usable as-is. Continuing the chat does not rerun those saved calls.
- `/search <query>` searches past messages using the existing local full-text index. Index
  maintenance and SQLite waits run off the interactive command path, both while idle and during
  a turn. Repeated searches retain only the latest pending query; superseded results and results
  from a previous session or workspace are discarded. This does not change the search ranking or
  send the query to a model. Search verifies the indexed byte prefix on every query, so even
  same-size, same-inode rewrites with restored timestamps invalidate old message text. Appends
  are parsed incrementally, but verification still reads prior indexed bytes; its cost grows with
  history size. No search-latency improvement is asserted.
  Use `/search` (or `/search results`) to inspect the latest results. Closing and reopening the
  panel reuses the loaded matches without rerunning the query, whether idle or during a turn.
  The first window loads up to 50 ranked matches; the count says **loaded**, not a global total.
  When more exist, **m** (or `/search more`) expands the window by 50 through the same background
  worker; the previous page remains available while loading or if expansion fails. Reopen
  `/search` when ready. Asking for more while loading or after the last page does not rerun the
  search. At 1,000 loaded matches, refine `/search <query>`
  instead. Each expansion reruns the current index query, so newly recorded messages may change
  the ranking. **/** filters only the loaded window, not the full history.
  Use **Up/Down** to select a hit, **PageUp/PageDown** to read the full bounded matching message,
  and **Enter** to open its conversation through normal safe resume. Terminal and native RPC
  search resolve display titles together for each page, off the UI thread. The preview identifies the
  immutable matching entry; inspecting it never rewinds or appends branch markers, including for
  matches on abandoned branches. **Esc** closes the panel without touching the composer; **F1** or
  **?** shows its keys.
  `/search open <id>` opens a conversation directly; `/search back` returns to the conversation
  where the search excursion started. Drafts stay bound to their conversations, not to search hits.
  During a turn, opening a hit or returning with **b** queues conversation navigation until the
  turn finishes, with a visible notice; loading more matches still runs in the background without
  interrupting work.
  The first index query after upgrading rebuilds the advisory full-text cache to retain entry IDs.
- On Unix, closing the recovery writer releases its session lock even if a starting child process
  briefly holds a copy of the file descriptor. A still-active writer continues to exclude others.
- `/draft` (also `/draft preview`, `/draft restore` or `/draft replace`) opens a read-only,
  scrollable review of this session's oldest saved unsent draft and queue beside current input.
  Queue labels distinguish automatic steering, follow-ups, steer-now and independent requests;
  collapsed text pastes are expanded in the preview, long text is explicitly abbreviated and
  clipboard images are counted without displaying their payloads. **PageUp/PageDown** scroll.
  **Keep current** (the default) or **Esc** cancels without changing saved input. **Restore held**
  refuses a nonempty editor or queue; **Replace reviewed input** explicitly replaces only the
  current input shown in the review. **Discard saved** removes all saved records (the panel shows
  their count), keeping the current editor and queue. If input, saved records or session ownership
  changes during review, the action is refused: reopen `/draft` to review again. Restoration never
  sends a request, and recovered queues remain held until you explicitly `/draft resume`.
  `/draft status` reports availability; `/draft discard` explicitly discards saved records without
  clearing current input and can reset corrupt recovery data only when this process owns the
  session's recovery writer lease. A recovered draft that is still waiting for a free slot is not
  discarded with them: it becomes the only saved record. Input recovery is private and
  session-scoped; it never takes over another process's writer or automatically replaces a newer
  draft. `/search back` restores the newest saved record, the input that conversation held when
  you left it.
- Saved unsent input follows its session: a move to another project (`/move`,
  `/wt create|switch`) carries the saved records to the destination and keeps the editor and queue,
  and deleting a session removes them together with its pasted-image sidecars.
- Session moves keep the source journal until the destination and workspace switch are accepted.
  Failed moves settle the copied journals and transfer-ledger state together; an uncertain
  publication or cleanup is reported rather than described as a successful rollback. Workspace-root
  header replacements flush the replacement and, on Unix, its parent directory. A failure after
  replacement is reported as applied with uncertain durability, not as an unchanged session.
- `/tree` opens the session's own entry tree: every user message and labeled entry, including
  branches abandoned by a rewind, indented where the conversation forked (filled markers are on the
  branch the model sees, hollow ones are abandoned; `<- here` marks where you are). Type to filter
  by text or label, **Enter** moves there. The preview uses the conversation's native transcript
  renderer, including tool evidence. **Ctrl-Up/Down** jump between user turns, **Ctrl-Left** goes
  to the visible parent, and **Left/Right** select siblings. Choosing a user message rewinds to just
  before it and loads its text only when the composer is empty; an existing draft is preserved.
  Choosing a labeled answer continues from it. The move appends a branch marker, so nothing is
  deleted and the previous path stays in the tree. This is conversation navigation, not file rollback;
  use the checkpoint/review controls to change workspace files.
  `/label <text>` bookmarks the latest message (up to 60 characters; `/label` alone clears it;
  the newest label on an entry wins). Labels are journal records the model never sees. Session
  journals carry an integer `schema_version` in their header; older journals load unchanged and a
  journal from a newer Dial is refused with a message to update.
- `/btw <question>` starts a streamed, tools-free side conversation without stopping the main turn.
  Busy questions use the frozen turn-start context, including its active user prompt; they do not
  read the running agent's mutable state. Follow-up questions continue the open thread, and
  `/btw new <question>` starts another. `/btw threads` lists them, `/btw open <id>` displays one,
  `/btw copy` copies its last completed answer, and `/btw cancel` stops only the side request.
  Stopping the main turn does not cancel a side answer. Saved side history is private and bound to
  its parent session; it is not injected into the main model conversation.
  Admitted questions and streamed prefixes are checkpointed before display. Reopening after a
  crash retains the observed prefix as an interrupted exchange and does not repeat the request.
  The private sidecar follows session move/archive/delete operations; independent forks do not
  take over a live side request.
  `/btw promote <id>` creates a full sibling conversation from the saved ancestry and completed
  exchanges. It leaves the main branch, draft and jobs unchanged and returns a `/resume` target.
  Promotion waits for an idle main owner; ordinary side commands run while it is busy.
- `/branch` with no argument opens a list of the nine most recent user messages (keys 1-9);
  `/branch <n>` names one directly. Either way the rewind asks first and says how many messages
  leave the view. `/delete` and `/session delete` ask before removing the current session file
  and the unsent input saved for it; cancelling keeps both.
- `/rename <title>` names a session; `/export [path] [--html]` exports Markdown or self-contained
  HTML without overwriting existing files. `/copy` copies the last answer; `Ctrl-G` opens the
  draft in an external editor.
- `/pack [path]` writes the same archive as `dial session pack`: one zip with the journal, side
  history, stream journal, subagent transcripts and referenced artifacts, each recorded in a manifest with
  a SHA-256 and byte count. `dial session unpack <file>` (or `dial sessions unpack`) installs it into the
  current project. Unpacking verifies every member and artifact before anything is written, refuses path
  traversal, absolute or backslash names, symlinks, oversized members, corrupt bytes, and archives whose
  format or journal schema is newer than this Dial, and never overwrites an existing file. The transfer is
  recorded, so resuming the original path after the session moved away is refused; open it at its destination.
  Worker-only artifact references are included. Orphan side/stream/transcript destinations are
  conflicts even when absent from the archive. If transfer-ledger publication may already have
  happened, the installed destination is retained and the error reports uncertainty; inspect it
  before retrying. Only definitely unpublished failures roll installation back.
  Import also recomputes direct and transitive evidence dependencies from the staged journal,
  stream and worker transcripts; omitted blobs are refused even if already cached locally.
- `dial sessions export`, `pack` and `unpack` resolve relative paths, and the default
  `session-<id>.md`/`.html`/`.dialpack` file name, in the current directory (or `-C <dir>`), not the project root.
  `dial sessions` hides sessions with no messages (left by launches that never sent a prompt) and says how
  many it hid; their ids still resolve. `dial -c -p` with no earlier conversation fails instead of
  silently starting a new one.
- `/export` and `dial sessions export` (Markdown or HTML) and `/dump all` include the subagent transcripts
  that belong to the session, after the parent conversation and with the same redaction. `/dump anon`
  anonymizes them the same way it anonymizes the session.
- `/share` and `dial sessions share` seal the transcript under an 8 MiB cap. When it does not fit, they
  trim in order: inline images are replaced with an `unavailable` marker, long strings are truncated at
  32768, 8192, 2048, then 512 characters, and only then the oldest records are dropped (the session header
  is always kept). Each trim applied is reported. A configured `[share].server_url` (or
  `DIAL_SHARE_SERVER`) receives the share; without one, or with `--gist`, it becomes a secret GitHub gist
  created through `gh`. If `gh` is missing or unauthenticated the command fails with an actionable error
  and does not fall back to another host.
