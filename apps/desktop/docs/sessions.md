# Sessions in Dial Desktop

Opening a project, reconnecting or reopening a saved chat does not save an extra blank chat. A draft, pin, rename or first prompt saves the startup chat under its own ID. Explicit New chat still creates a saved session. Idle maintenance waits for conversation messages.

How the sidebar lists sessions and what happens when you open one.

## Reading and navigating a session

**Active** groups ordinary chats that need you, are working or are queued, including chats
inside collapsed folders. **Needs you** narrows the list to approvals and questions. Neither
filter changes folder state. A filter that is on is filled in and shows a cross; click it again for
all chats. **Active** is hidden while every listed chat is active. A background update produces at most one enabled alert per chat,
preferring approval requests, then questions, then completion.

After an interrupted or step-limited turn, review recorded progress and add a review request
to the draft. This does not send it, repeat work or recheck old results. Under an answer,
open **Details**, then **Recorded results & checkpoints**, to review a file against disk and optionally compare another retained checkpoint against disk
as of its own preview. The second preview is read-only. Select reviewed files from one turn
and confirm the list to restore them together without rewinding chat.

The recorded results distinguish main-model attempts from observed outcomes. New receipts
show successful and unsuccessful requests and, when available, the last successful model
label for that turn. A later failure does not erase that success. Interrupted attempts may
have no recorded outcome. The history follows the chat branch, not the current account or
endpoint, and does not establish that the model is available now.

To see what Dial has indexed, choose **Project index** in the command palette, or **Settings → Memory → Project understanding**. In that view, use **Needs review** to inspect evidence gaps. Select a source
to see its citations and indexed outline, then return to the original filtered list. Reading
the report does not regenerate it.

In the work timeline, long paths and commands are shortened to keep tool names readable. Hover over a shortened target to see it in full.

Changed files appear below tool calls, with **+added −removed** line counts. Select a file to review it. Larger lists show 20 files first. A finished turn uses recorded before-and-after counts where available, not the current Git diff. When several groups changed the same path, each group keeps its own tool counts. Hover for the source. **Binary** marks non-text changes, **—** means counts are unavailable, and **!** flags overlapping work. Partial totals omit unknown counts.

In a mixed run, expand a summary to see individual routine successes. Find reveals matching calls, and Activity keeps the full log. Expand **Plan** to see all steps. Use **Stop** or Escape to request cancellation. While Dial works, the send button shows the primary action; its menu offers other available destinations.

In **Activity → Background jobs**, session jobs refresh while the panel is open and work is running. Engines can report progress, elapsed time and the typical duration of successful runs. Expand a job to inspect its command and recent output without consuming the log. Session jobs have no time limit: they run until they exit, you stop them or the chat’s engine closes. **Stop** asks you to confirm the exact job; engines without job identifiers are read-only here. Refresh manually to update persistent jobs, which are listed separately and read-only.

Use **+** to choose attachments directly. On macOS, right-click it or press Shift+F10 for clipboard options. Removing an attachment moves focus to the next removal button or back to the prompt.

Hover over or focus a chat to pin it without switching chats. In **Files**, hover over or focus a row to mention it or copy its path. Select a file’s Git marker to review changes. **New file** goes straight to the filename prompt.

Click text in a file preview to edit at that spot, or focus the preview and press Enter. Save with **Save** or Cmd/Ctrl+S. Binary files and truncated previews are read-only.

Expand the +count on a notification to review earlier confirmations before they expire. Quick Open offers **Try again** after a failed file search and **Clear search** for an empty result. Confirmation dialogs focus Cancel first; Escape cancels.

Settings categories collapse and show changed counts. A saved override can equal the default; resetting it restores inheritance. Files marks the selected path. In a multi-hunk diff, focus a hunk navigation button and use Up/Down to cycle. Terminal command rows give outcomes in text; a finished shell alone does not indicate a successful exit.

## The sidebar

In a narrow window, **Show sidebar** or **⌘/Ctrl+B** opens a temporary drawer. Use
**⌘/Ctrl+Shift+F** to open it directly in search. Press **Escape** to return to the chat
without stopping a running turn. The drawer doesn't change your wider layout.

The sidebar follows **Settings → Appearance → Theme** (Light, Dark, or Match system) and the
selected color theme.

The sidebar has three blocks: **Companion chat** at the top, **Chats** in the middle, and a panel at the bottom with **Identities** and then **Types**. Types starts collapsed by default, and Desktop remembers whether you leave it open or closed. While Companion or its research and delegated sessions are running, the Companion chat row shows **Working · N**, where N is the number of those sessions currently running.

In narrow windows, **Needs you** keeps its label but drops the animated dot to leave more of the conversation title visible.

Use **More actions** beside a Type or Identity to open its menu with the keyboard. The command palette lists up to 12 chats before you type; enter a search to match older chats too.
The palette and chat menu both offer **Duplicate**, **Move to another project…** and **Move to Recently Deleted** for eligible chats. `/fork` duplicates a saved, nonempty chat. `/delete` moves it to Recently Deleted. If the chat is busy, finish or stop the turn first.

Sidebar search lists **Chat titles** separately from **Messages**. The filter above the results applies to titles only.
In conversation Find, use **Jump to a request** to move to an earlier prompt without scrolling through the intervening messages. When a final status repeats an answer, the warning stays visible and **Earlier copy of this answer** opens the original text. Finished plans stay available in Plan without showing as active work.

Select the check status in a turn summary to review stale, skipped or failed checks. **Show output** opens recorded output, never runs the command. Turn-end verification describes that revision only; tool receipts alone do not verify later edits.

**Couldn’t load recorded turn results** means Desktop could not read the chat’s history, not that a check failed. Expand it and choose **Reload results** to retry the read without rerunning work.

Long prompts show **Show full prompt** only when text is hidden at the current width. **Speech interrupted** refers to audio playback, not to whether the written answer finished.

Tab to a wide reply table, code block or **Usage & stats** table and use **Left** and **Right** to scroll. A faded edge indicates more content on that side. When a card or diagram cannot render, its source stays available under the disclosure.

If a flowchart preview drops a connection that Desktop detects, Desktop shows the source instead. In an interactive diagram with no preview, choose a part by title or ID to read its explanation without starting playback.

In the image viewer, **Esc** closes the preview. For project images, **Enter** on the viewer itself opens the file in the default app. When a button has focus, **Enter** activates that button instead. In a narrow window, **Open** and **Show in folder** use icons.

The composer’s approval control explains when Dial asks first, separately from sandbox restrictions. Open the context meter to see remaining capacity and compaction options. Settings groups specialized pages under **Advanced tools**; search still reaches them.

In the Companion widget, **Add to draft** appends the report without sending it and folds Research results. Expand the results again to review the report. Switching to another chat or closing the widget asks before discarding unsent work.

An open routine form stays available when narrowing the window hides the sidebar. Enter a valid time before saving. Changing projects resets the form and cancels any pending removal confirmation.

Desktop keeps up to eight unanswered question forms in memory across chat switches, including attached images. Answering or skipping clears the form. These drafts do not survive quitting Desktop.

An unsent prompt draft does survive quitting. If you quit during a turn, the prompt you sent stays in the chat and only text you had not sent returns to the prompt box. Dial does not restart the interrupted turn.

When a permission and a question appear together, scroll inside each card for more details. **Always allow…** previews the matching session or project scope without granting it. Return to **Fewer options** to review queued requests before a batch decision. If a confirmation is replaced, focus returns to **Cancel**.

An automatic reconnect countdown stops if you switch chats or the engine changes. A late refusal from that outage won’t appear in the new chat. In **Capture privacy**, an older status read cannot undo the displayed result of a confirmed pause.

In **Changes**, focus the Git comparison tabs and use Left or Right to switch views, or Home and End to jump to the first or last view. **More file actions → Copy relative path** copies the project-relative file path.

**Review changes** opens a file from the turn. Use the arrows to move between its files, or expand the summary for individual files and evidence. Reopen the same review to resume. **Ask Dial** drafts a question without sending it. **Compare with Git** switches from the turn checkpoint to the Git comparison when available.

Under **Evidence**, a matching retained checkpoint opens a read-only preview directly. If the choice is unclear, select a turn. Restoring a file or hunk still requires confirmation.

The **Changes** tab keeps your open comparison when you switch tabs. Changes, recorded checkpoint results and `/review files` previews stop at 2,000 lines or 512 KiB. When a preview is partial, use **Open file** in Changes to inspect the file. Hunk actions are unavailable; whole-file actions still apply to the entire file.
The engine can refuse a checkpoint comparison before Desktop receives it: interactive checkpoint diffs over 24 KiB require manual inspection and restoration.

Sessions are grouped, top to bottom. Filed chats appear in their folders instead of the status, pin or age groups.

| Group | What is in it |
| --- | --- |
| **Pinned** | Unfiled pinned chats, including those working or waiting for you. |
| **Chat folders** | Chats you've filed, with pins first inside each folder. |
| **Needs you** | Sessions waiting for an approval or answer, in any engine. |
| **Working** | Sessions running a turn, in any engine. |
| **Recents** | Every other session with messages or a saved draft, newest activity first. When they span more than one age, Recents splits into **Today**, **Yesterday**, **This week** and **Older**. |
| **New chat** | The blank session on screen, until it has a message or a draft. |

When you leave an empty chat, Desktop moves it to **Recently Deleted**. Pinned or filed chats,
active work, drafts and queued follow-ups stay put. Restore a blank to keep it for this window,
or pin it to keep it across restarts. Cleanup never permanently deletes a transcript.

A folder header shows how many of its chats are **Working** or **Needs you**, even when collapsed.
A working chat shows a green dot and a waiting one an amber dot. A second line appears only when
there is more to say: the question or approval the session on screen is waiting for, a queued or
background state, a draft. Hover a row for its full status, including the current plan step. Within Recents, the order follows
activity, not attention:

- **Only conversation activity moves a session.** Recents uses the engine's last conversation timestamp, as does `dial -c`. With older engines Desktop preserves the previous position and age group until the message count changes.
- **Selecting a session never changes Recents.** A blank session shows under **New chat**,
  below Recents, so opening or leaving it does not shift other rows.
- Titles and pins update in place.
- Sessions open in another Dial process stay out of Recents and the home screen’s Continue suggestions. Search by title or message to find one intentionally.

Click a chat in the sidebar to return to where you were reading, or to its newest message if you
left it there. Click the chat that is already open to go to its newest message. Selecting a
message search result instead takes you to that message. Each chat also reopens the diff you left open.

Use **Show older chats** for more history. Search covers the whole project, not just visible rows. Filter chat titles by pin, activity or age. Titles match immediately; saved message results follow after three characters, or press Enter for a shorter query. **Find files** sends the same query to Quick Open. No chat is deleted or reused automatically.

Use **New chat** in the sidebar (or `/new`) to start fresh and keep the current chat. The new chat
uses the current chat's model and reasoning level, even while that chat is working.

Use `/clear` to start fresh on the same work. It moves the current chat to **Recently Deleted** and
keeps its model, reasoning level, approval mode, Plan mode, Identity, extra folders and sidebar folder.
The conversation, goals, to-dos and "always allow" choices are not carried over. `/clear <prompt>`
sends the prompt in the new chat. If a turn is running, Desktop offers **Stop and clear**. **Undo**
restores the old chat and opens it again, as it does after you delete the open chat.

In a new chat, press **↑** in an empty prompt to recall prompts from this project's other recent chats.

The Companion header's **+** starts another Companion chat. New chats use the lowest available
numbered name, starting at **Companion chat 2**, without changing any existing names. Use the
title dropdown in the Companion header or the chevron in the main sidebar to switch between
Companion chats for this project. Clicking the sidebar chat name still opens the selected chat.
Names and selection are saved across restarts. Each chat keeps its own transcript, Identity,
research, and delegated work; switching does not stop a turn or move a worker's updates to another chat.

For all chats, choose **Rainy Day Café** or **Moonlit Bamboo** in **Settings → Appearance → Background**.
Moonlit Bamboo shows a moonlit grove with drifting leaves and fireflies.
Set **Show behind** to **Every session** to keep it visible after the first prompt.
Motion pauses while reading earlier messages, selecting conversation text or using Find. Turn **Motion** off for the still image.

In **Settings → Appearance → Companion background**, set **Rainy Day Café** to **Still** or
**Animated** for Companion chats and the expanded widget. Reduce Motion or unavailable video
playback uses the still image. **Off** restores the usual backgrounds.

Ask Companion **“What's going on?”** for a short project update. It can flag pending approvals,
questions and failures, summarize open sessions and report recent research and delegated outcomes
(including the last five already announced). It uses session titles and task goals, plus sampled
counts of workers and background commands where available, not their command lines, output or
worker transcripts. Counts may lag or be unavailable while a session opens, switches or disconnects.
This is not a system process list: it excludes detached persistent jobs and doesn't scan closed
chats or other projects. Open the relevant session to review a request; asking doesn't approve it.

In **Companion chat**, `/clear` deletes only the transcript and keeps saved memory, research, and
delegated work. Right-click **Companion chat** and confirm **Start fresh** to permanently delete
its transcript and saved history for the selected Companion chat, including memory, research, and delegated
chat history. Both actions keep Companion open if you’re already viewing it. Stop the current
Companion turn before clearing; a full reset also requires its background work to be idle.
New chat does not wait for the current turn to finish; that turn stays in its own chat.
Deleting the chat on screen opens another chat from the sidebar, including chats in collapsed folders.
If none remain, or the rest are open in another Dial process, Desktop starts a fresh chat. Deleting a background chat leaves the current chat open.
Rename a chat from its title menu or the sidebar (select a row and press **F2**). Renaming does
not switch chats or interrupt a turn. A chat you have not named shows a short form of its first
message, without openings such as “can you”; hover it for the full text. A chat open in another Dial process must be renamed there.

From the title menu, **Export as Markdown…** and **Export as HTML…** save a transcript inside the
project folder without overwriting a file. You can export during a turn: the file contains the
recorded conversation at the time of export, not text that is still streaming.
**Pack to a file** captures the saved conversation and its recorded companions in a `.dialpack`.
**Label the latest message…** bookmarks the saved entry selected when you open the label editor;
new replies do not move the bookmark. Neither action stops the turn.

Written and spoken updates stay in the conversation in order. Only the activity between them
collapses. Expand a summary inline, or hover or tab to **Open in Activity** to examine that
group in the inspector. The two views expand independently. When Dial has a plan, its current
step appears below the conversation while it works.

The transcript follows incoming output while you're at the bottom. Scroll up or expand a
step to read without being pulled back down. Choose **Return to live** during a turn, or
the down arrow after it finishes, to resume following. A count replaces the arrow label
when new replies are waiting. With reduced motion enabled in your system settings,
the transcript skips the glide and text appears without a fade.

**Speak replies in this chat**, the speaker button directly to the right of the microphone,
is off by default. Turn it on to hear replies to typed or spoken prompts in this open chat.
The microphone works with spoken replies off, and **Read aloud** still plays a single reply on
request. Other chats and Companion keep their own settings.
A speaker beside a message identifies its playback status. **Queued for speech** does not mean playback has finished.
In Companion chat, a spoken acknowledgment appears once, even if the speech tool also reports it.
Distinct spoken updates still appear separately.

Companion keeps earlier reports in history when you continue a delegated session. A new turn
supersedes an older completion, failure or request for input, even if the update was waiting
to be spoken. Approval and answer requests are separate from active work. A quiet session can
be idle, and a lost connection can leave the outcome unknown. Neither a passed check nor a
pause in output confirms that the job finished.

Use **Duplicate** in an idle saved chat’s menu to open a copy of the whole conversation. You can
duplicate a saved chat while a different chat is working or waiting for an approval; that chat
keeps its turn and approval in its original session.

**Fork from this message** and **Edit from this message** ask the active idle engine to copy the
saved conversation up to, but not including, the selected prompt. The source session and working
files are unchanged. Desktop opens the copy only as a separate step, and only if you are still on
the same source tab when the engine replies. If a fork is not confirmed, check the session list
before trying again. Only a known older private engine that advertises the previous fork and
rewind methods uses Desktop’s compatibility path.

Use the list button beside a sent prompt or **Browse session branches** (`/tree`) to search
prompt previews and labels, including paths you left. The browser shows 40 entries per page.
**Compare** shows the selected turn beside the current point. Each file is compared with its
own saved post-edit state, not Git. Unknown means a comparison was unavailable. Checks are
historical: matching one file does not make a previous pass current. **Continue after answer**
is offered when Dial can identify the answer. **Edit from here** puts the prompt back in the
original draft. Neither action sends a message, deletes the old branch or restores files.

**Explore current path in a new worktree** copies the active conversation after confirmation.
Open the repository root and finish any running workers first. The new folder and branch start
at Git HEAD, not the selected historical checkpoint. Uncommitted and untracked files stay in the
original folder. The two checkouts share Git history; this is not a sandbox. Opening the new
project is a separate choice. Dial refuses guarded checkouts with executable Git conversion
filters (including globally configured Git LFS), even if this branch uses no filtered files.

Right-click the sidebar background for **New chat** and **New chat folder…**. The folder icon also
creates a folder. Creating an empty folder exits an active search and clears the chat filter so the new
folder is visible; starting a chat clears the filter too. Filters show matches in collapsed folders.
Drop a chat anywhere on a folder, including over chats already in it, or use
**Move to chat folder…** in the chat’s menu. To remove a chat from its folder, drag it onto the
**Drop to remove from folder** target on the Chats heading, onto an unfiled chat, or into the
blank space below the list. Filing or unfiling a working chat does not interrupt its turn.
Drag a folder by its header and drop it before or after another folder to change the saved order.

Use **Shift-click** to select a range of chats and folders, or **Ctrl-click** (**⌘-click** on Mac)
to toggle individual rows. **Delete** removes selected folders and moves selected chats to
**Recently Deleted**. Chats you didn't select are kept, even if their folder is removed. **Undo**
puts removed folders back in place with their chats.
Permanent deletion asks for confirmation once for the selection. If only some deletions succeed,
the failed sessions stay in Recently Deleted so you can retry them.

Right-click a folder (or use its **…** button) to set its **Default Identity**. **New chat in folder**
files the chat there and starts it with that Identity. Choose **Default Dial** to clear the folder
default. Changing a default or moving a chat between folders does not change any existing chat’s
Identity. You can still switch Identities in each chat.

Set **Default model** in the same menu to start the folder's new chats with that model. **Same as the
open chat** clears it. If the model is no longer available, Desktop says so and leaves the new chat's
model unchanged.

## Choosing a model

The left side of the picker lists favorites, local models and each provider; choose one to see only its models. Below them, **Get models**, **Add provider** and **Roles & presets** open the matching Settings pages. Settings search lists matching controls before related pages.

Expand **Current** to see this conversation’s provider and model ID, the last matching request result,
reasoning level and any reported context limits. The requested and loaded token counts can differ.
An explicit reasoning level overrides the default even if both currently match. **Auto** adapts
local effort. **New chats start with** shows the saved default and its scope when known. **Use for new chats**
saves the current model as that default: for this project if the project already sets its own model,
otherwise for all projects.

Model rows show when a model needs setup or can’t be used. For one that is ready, hover to see whether chat was verified. **Unverified** is not a
failed request, and **Ready** does not guarantee the next request succeeds. Focus a row to see
any setup details. Reload to check the provider list again.

In the model picker, switch **Sort models** from **Grouped** to **Newest** to see models with
provider-reported creation dates first, most recent first. Models without a date stay selectable
at the end. Search and provider filters still apply. The picker keeps this choice after a restart.

**Regenerate with another model** under the last answer asks for confirmation, then regenerates that answer
with the model you pick. The chat returns to its own model and reasoning level afterwards. If a turn
fails and another model answered earlier, **Switch to … and retry** changes the chat to that model
and retries.

## Rich answers in the transcript

Drag to select part of a message. **Ctrl+A** (**⌘A** on macOS) won't select the entire
window from the transcript. It still selects your draft when the composer has focus.

- **Animated walkthroughs:** An Explore card can include a `playback` array of Mermaid node IDs.
  Each step highlights a node and shows its explanation in that order. The walkthrough plays once
  by itself when the card scrolls into view and pauses while it is scrolled away. Pause, replay,
  or step through it manually; after your first click it only moves when you ask.
- **Inline media:** `![What the clip shows](out/demo.mp4)` embeds a project video. Load the clip,
  then use the player’s controls. MP4, WebM, MOV and M4V previews are limited to 32 MiB and depend
  on the webview’s codecs. `![What the animation shows](out/demo.gif)` plays a project GIF inline
  once it scrolls into view; **Stop animation** and **Play animation** control it. Remote media is
  not embedded.
- **Interactive demos:** A fenced `dial-app` block can use `{"kind":"demo","title":"Example","html":"…"}`
  for self-contained HTML, CSS and inline JavaScript. The demo starts in an isolated frame the
  first time it scrolls into view; **Stop demo** discards the frame and **Run demo** starts it
  again. An uncaught script error is shown inside the frame instead of leaving it blank. The frame
  cannot read the chat or use its project APIs. Fetches and external subresources are blocked.
  HTML demos are disabled in the Windows desktop webview, which injects its application bridge
  into child frames. Demos and walkthroughs respect the **Interactive cards** appearance switch.
- **Reduce motion:** When the system asks to reduce motion, walkthroughs, GIFs and demos wait
  for you to start them.

## Opening a session

Desktop starts a private `dial rpc` child process for each running chat and communicates over
stdio (see `src-tauri/src/tabs.rs`). No separate service is required:

- If the engine on screen is idle, the session opens in it (`resume`).
- If that engine is working, it keeps running in the background and a second engine opens the
  session. Clicking a running session returns to the engine that owns it rather than opening a copy.
  If the first engine unexpectedly reports that it is busy, Desktop tries once in a second
  engine in the original project, even if you switched projects while waiting.
- A background engine closes when its turn ends and nothing waits for you.
  Its chat stays in the sidebar while the engine releases the journal.
- A runtime install started in **Settings → Updates** can also finish in the background. Its
  result stays with the session that started it. Switching away discards any review you have not
  confirmed, and reconnecting waits until the install is done.
- Settings writes, engine restarts, and model/reasoning changes name the workspace, engine worker,
  and conversation they started from. Reopening the same conversation does not make a stale
  request valid. A Settings save confirms persistence separately from applying it or restarting.
  Model, reasoning, preset, mode, folder, permission-rule and review-threshold changes made during
  a turn show at once and wait on that worker until the turn ends. A superseded queued choice
  is not reported as applied; confirmation comes from the matching engine reply.
- Stop, approval decisions, approval mode, and question responses also name the worker that
  showed them. Stop, approval decisions, approval mode, and answers wait for that engine's
  reply. Opening the same session on a replacement engine does not make an old action valid.
  A question must be acknowledged before it can be answered or skipped. Retrying an unacknowledged
  question keeps what you typed. The companion can answer single questions by choice or text.
- The window keeps draining replies for parked projects. A reserved Desktop app restart blocks
  new work in both selected and parked projects, including background Companion research.
  A queued Companion message waiting to reopen its saved chat stays queued until the reservation
  clears. Completed replies stay in the original chat; the hidden companion does not replay them
  when you return to the project.
- A chat held by another Dial process can open as **Attached chat** in the Terminal panel. This
  runs `dial attach` in a PTY, not another chat engine. The original process still owns the chat
  and handles its approvals and questions. Detaching closes the view, not the original session.
  Desktop checks whether the selected Dial supports attachment first: older engines could
  interpret `attach <id>` as a new prompt. Old chats named exactly like that command are
  searchable but not suggested in Recents.
- `/dump` and `/trace` use the selected session's exact ID. Desktop will not launch a separate engine for a session-only command that the connected engine cannot serve.
- `/sessions <id-prefix>` opens a chat only if the prefix is unique across the whole project, not just the visible sidebar. If an older engine cannot confirm that, select the chat in the sidebar or update the engine.

While Desktop waits for the engine to open the session and replay its history, it shows the
saved conversation instead of a blank **Loading conversation…**:

1. **From Desktop's copy.** Desktop keeps up to 80 recent records (at most 128 KiB on disk) per
   session, so long chats can show a preview too. The newest prepared previews are reused from
   memory. Copies live under `session-previews/` in the private app folder (owner-only on macOS
   and Linux); each project keeps up to 200, and permanent deletion removes the copy.
   Desktop keeps only those recent records for the preview. Saving the copy runs in the background.
2. **If there is no local copy**, a compatible running engine can read recent saved messages
   without resuming the session. A cache hit skips this request. The full conversation opens where you
   left it, or at the newest message. Scroll up to see older messages.
   Opening a message search result jumps to its match instead.
   The engine reads the journal once for this preview without taking its writer lock.

The preview is read-only: the composer waits, and approvals, questions and the plan appear once
the session has opened. A session Desktop has never shown, opened with an older engine, still
shows **Loading conversation…** until it opens. The project's session list stays on screen while
switching between engines, until the engine now on screen returns a fresh list.

You can type while the engine starts. Press **Enter** or **Send** to queue the prompt for that conversation, and keep typing your next message. If startup fails or you switch away before it is ready, Desktop does not send the queued prompt to a different conversation.

To exercise startup, two sends, and exact saved-chat reopen with a real Engine and a scripted
local provider (no WebView), run from `dial-desktop`:

```sh
DIAL_TEST_ENGINE=/absolute/path/to/dial cargo test --locked --manifest-path src-tauri/Cargo.toml --lib \
  app::session_tests::private_chats_send_and_reopen_the_exact_saved_journal -- --ignored --exact
```

## Investigating a recording

Attach a screen recording and choose **Investigate this recording** next to the media options.
Dial adds an editable investigation request to your draft. Add the symptom or expected behavior and
attach any logs or traces you want to compare, then send. The shortcut does not send anything,
change your media settings, or request changes to the project.

The request asks for a short timeline with source links, likely explanations, and a focused check.
When Dial prepares frames on send, the reply can link directly to those images. They are samples
at approximate seek times, not a continuous record. A model that receives video natively may not
have separate prepared frames to link. Missing dependencies, model support, or unaligned clocks
can limit what Dial can establish.

## Related

- [Browser agent and tabs](browser-agent.md)
- `/git` in a folder of repositories: `/git` uses the only nested repository, or lists them;
  choose one with `/git repo <folder>`. **Changes** offers to open a nested repository as the
  project.
- [Changelog](../CHANGELOG.md)
