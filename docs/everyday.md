# Everyday Dial

A short loop: state the goal, plan when needed, check the work, and keep what works.

## Start

Run `dial` in your project directory. Type a concrete request and press **Enter**.
Include the outcome you want and any limits: “Fix this failing test without changing the API.”
Use `@` to attach files. Open the command palette (**Alt+K** or **F1**) when you know what you want to do but not its command.

The home screen previews recent conversations when there is room. Press **Down** to focus
one, then **Enter** to resume it; **Up** returns to the input. Safety and setup warnings
stay visible before recent sessions in short windows.

On a first visit, a three-step tour explains the essentials. **Esc** or sending your first
request dismisses it permanently. Its marker is kept in Dial's private user state, not the project.

## Reading conversations in Desktop

The outlined button at the top of the sidebar shows the selected project folder and, on the right, the Dial Desktop version when available. Select it to switch projects.

Select **+** on the right of **Chats** to start a new chat in the selected project.

Your prompts appear on the right. Replies use the full reading column and default to 16 px unless you’ve saved a different size. On touch screens, message controls stay visible.

Expand a work group to inspect individual calls. During generation, **Model metrics** reveals token counts and speed when available. A low cache warning or measured prompt progress stays visible. After a turn, select a file to inspect changes or open the check details to see the evidence. **Unknown** means Dial couldn’t confirm the result, not that a check passed.

Open **View options** (⋯) in the title bar and choose **Layout**. **Chat** keeps your chat list, **Development** also shows the tools panel, and **Focus** puts the conversation first with larger text and both side panels tucked away. Choose **Restore previous layout** to go back. Layout choices do not start recording. Adjust transcript size in Appearance and soften artwork with the background blur control.

In **Appearance**, **Dim behind conversations** fades the artwork evenly across the chat, including when you scroll back.
With **Motion** on, animated backgrounds keep moving on battery power. Canvas artwork uses a lower frame rate to save power. System Reduce Motion still takes precedence.
**Background blur** softens the whole scene behind messages independently of dimming. Set it to **0 px** to keep the artwork sharp.

Use **Find in conversation** (⌘F or Ctrl+F, also under **View options**) for the request outline. Jump to a request, step back or forward, or mark the selected request with the bookmark button. Stars are local to this workspace and chat. Scrolling up pauses automatic following; use the down arrow to return to the latest reply. In long finished answers, use the chevrons to collapse individual sections. Find still searches the original message.

In Desktop, **Related** links requests with distinctive words in common. **Pause display** holds the incoming reply without stopping generation. Resume to catch up in place, or use **New text** to jump to the end. Completion releases the pause.

Long answers with enough supporting paragraphs offer three reading depths. **Essential** shows excerpts including the opening, section leads and ending. **Conversational** adds supporting paragraphs. **In depth** shows the original answer and is the default. Expand a gap in place to see the omitted paragraphs. These are excerpts, not summaries: check the full text for qualifications. Copy and Find still use the original.

Hover over a message or tab to its actions. Expand an attachment for its staging details or a command for its output. A past check result isn't a fresh verification. During [voice mode](voice.md), the input history shows recent levels, not a recording. Draft words can change before sending. The microphone and end controls stay in the dock.

## Plan and delegate

For a small fix, the request is enough. For work that spans turns, use `/goal set <objective>`
to keep the objective in view. Use `/plan on` to plan before editing and `/plan-review` to
reopen a stored plan. Review the proposed scope and checks before approving execution.
Use `/todo` to inspect progress.

Choose the amount of setup you need:

- `/goal set Fix the failing import test` records an objective directly.
- `/goal guided Make startup faster` starts a conversation to clarify the objective.
- `/goal contract Reduce startup time without changing the CLI` starts with a task, constraints, and checkable completion criteria.

The last two are optional, not steps every task must go through. If your objective literally starts with `guided` or `contract`, use `/goal set <objective>`.

Ask Dial to delegate a clearly bounded task when it can run independently, such as a review or a
test investigation. Open `/workers` to inspect the worker's progress, and review its result before
accepting it. See [Subagents](subagents.md) for worker controls and limits.

In Desktop, workers awaiting approval appear first. Match the tool-call ID to the request in the conversation. The role limits what a worker may do; it does not authorize a call. Running chats have their own **Show more** control, separate from recent history.

The title menu, sidebar chat menu and command palette share the current chat’s available actions. If a transcript image or video fails to load, use **Retry**. An interactive example still arriving shows a preparation message instead of incomplete source.

## Steer

While Dial works, type a correction or another request. Follow the input's busy choices to
steer the current work or queue the request. Be explicit about scope: “Stop after the tests;
don't commit.” To stop the current answer, press **Ctrl+C** at the empty composer. With a panel
open or a draft in the composer, the first press closes the panel or clears the draft instead.

## Review

Name the check that would show the goal is met, and inspect the results on the delivered changes.
`/checks` lists the project's check plan and suggests test, lint and type-check commands the project
already declares; seeing a check listed does not mean it ran. `/checks test <name>` runs one now,
`/checks add` saves it, and `/checks edit` changes it in place.

After an edit, read the compact turn report before accepting the patch. It names changed paths
and shows whether the recorded checks passed, failed, or no longer cover the latest edit.
Unverified means Dial has no verdict it can rely on. **Ctrl+O** expands the evidence and tool
output. Unfinished tasks and effects outside `/undo` remain visible; plain answers stay quiet.

Desktop counts **Reused** separately from new passes. It means a previous result still applies, not that the check ran again. **Unknown** means a verdict was not recorded; **Not run** means the check was skipped.

Use `/review uncommitted` for an AI review or `/review files` to inspect checkpointed changes
yourself. Read failures and stale-check notices before treating work as done. A current check is
not necessarily a passing check; inspect the expanded report for the recorded results.
In Desktop, **Changes → Review with AI** is separate from **Commit…**, which shows the staged
paths before you confirm. In Files, **Try again** retries a failed folder or file read.

In the prompt, select the **Pasted text** chip to highlight a multiline or long paste for editing.
The text stays in the prompt. After sending, recognized file mentions open in Files.

In Desktop, expand a changed-file count or deferred completion in the chat to read the
original notice. Chat search reveals matching text even when the notice is collapsed.

In Desktop, expand **Turn results** while a reply is running to read earlier results in
the same chat. These are recorded outcomes, not fresh checks. Wait for the reply to
finish before comparing or restoring checkpoint files. **Recorded details** expands the
full record behind the highlights. In **Checkpoint review**, choose a filename to see
its changes; each row shows the folder beside the name and the full path on hover.

## Undo

Choose what you want to keep before restoring anything:

- **Keep the conversation:** `/undo files` restores files from the most recent checkpoint.
- **Rewind the conversation too:** `/undo 1` restores checkpointed edits and rewinds the turn.
  Bare `/undo` opens a chooser with both, so you can pick without remembering the spelling.
- **Decide file by file:** `/review files` lets you inspect the changes before choosing.

Shell commands and extensions can have effects outside checkpoints. For example, neither form of
undo stops a service. To capture project files changed by shell commands, see
[`shell.undo_snapshot`](shell.md#undo-for-shell-changes).

## Resume

If you remember the conversation title, use `/sessions` or pick it from the home screen. If you
remember a phrase instead, use `/search <words>`, then `/search` to inspect the matching messages.
Press **Enter** on a match to resume its conversation, or **Esc** to keep working here. After
opening a hit, `/search back` returns to the conversation you started from.
After an interruption or failure, send a new message to continue with the saved session and
its unfinished tasks. Tell Dial what to retry or change rather than starting over unnecessarily.

In Desktop, **Types** and **Identities** are below **Chats**, just above **Recently Deleted** when it has entries.

Choose **Open chat inbox** in the command palette or **Inbox** in the chat search filter. Waiting chats appear first, then failed and completed chats, regardless of pins and folders. In the search field, **Esc** clears any search text first, then the filter.

## Settings and models

Use `/settings` for preferences and the command palette (**Alt+K** or **F1**) to discover actions.
Use `/models` for model selection, roles, downloads, favorites, and filters—all in one panel.
In narrow Desktop windows, swipe the Settings page list sideways or Tab through it to reach more pages.
In Desktop Settings, Tab enters a group of choices at the selected option. Use the arrow keys to change the selection, or Home and End to jump to the first and last options. On **Your image…**, press Enter or Space to open the file picker.
Keep permission and sandbox choices appropriate to the project, and read approval prompts
before allowing risky actions.

Use `/mode read-only-tools on` to restrict the tools offered in this session. This is separate from approval policy and sandboxing. Turning it off removes that restriction; it does not grant new permissions.

## Expert workflows

Use `/help all` in terminals that support it to browse advanced actions. Optional workflows such
as [learning](improvement.md), [benchmarks](benchmarks.md), and
[encrypted collaboration](collab.md) still have their own commands or CLI entry points; you do not
need them for ordinary coding work. See [Commands and help](terminal-commands.md#expert-workflows).

## Command line

`dial --help` lists the everyday subcommands: `sessions`, `review`, `commit`, `models`, `config`,
`doctor`, `update` and the rest you use from a shell. Developer and research tools live under
`dial dev`: `benchmark`, `edit-bench`, `improve`, `steering`, `weights`, `policy`,
`reliability`, `rules`, `anonymize` and `gc` (`dial dev --help`). The earlier top-level spellings
such as `dial gc` or `dial weights analyze` still run the same commands; they are only hidden from
help and shell completions.
