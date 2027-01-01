# Changelog

Notable changes to Dial Desktop, grouped by version, following
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Dates are the release tag's commit date.
**Unreleased** describes the current checkout, not an installed release. Desktop and the Dial
engine are released separately; the engine's notes are in its own
[CHANGELOG](https://github.com/KiidxAtlas/dial/blob/main/CHANGELOG.md).

## [Unreleased]

### Added

- One-time post-update feedback prompt for existing users upgrading to `0.4.16` (brand-new installs are skipped) with structured focus areas, open feedback, a link to the Dial Discord, and a **Feedback & Community** section in **Settings → Updates**.
- Import shared Identity `.zip` archives from the sidebar’s **Identities** header or **Settings → Identities → Import Identity…**, and export Identities from the Identity editor and **Settings → Identities** in addition to the sidebar menu. Imported Identities keep their instructions, files, links, documentation and saved actions with automatic triggers turned off for review.
- **Project index** in the command palette opens what Dial has indexed about the project: files covered, declarations, and each file's outline and freshness. The view now loads by itself.

### Fixed

- Integrated browser screenshots (`browser_screenshot`) now capture at a 1280×800 desktop viewport by default (with optional `viewport` presets or `width`/`height`) instead of the narrow sidebar size, and background agent page loads use the desktop viewport while the panel is hidden.
- You no longer have to wait for a turn to finish before changing things. The reasoning level or model you pick shows right away and applies when the turn ends. So do presets, session modes, project folders, permission rules, connector blocks, review thresholds, unloading a model and engine restarts.
- A goal can be paused, resumed, dropped or given a new budget while Dial is working on it, and schedules can be added or removed. This needs the updated engine.
- **Roles & presets** shows your saved roles and presets right away instead of waiting for the model list, and changing a role no longer locks the page while the list reloads.
- Permanently deleting many chats at once no longer fails with “RPC request queue is full” and leaves some behind.
- You can delete the open chat when every other chat is open in another Dial process. Desktop starts a fresh chat instead of putting the deleted one back.
- One click opens or closes a chat folder even if the sidebar moves while you press or another window changed the folder. An open folder with nothing to show now says so.
- Removing a chat folder offers **Undo**, which brings the folder back in its place with its chats. Undo after deleting folders and chats together restores both.
- A chat's pin and **…** buttons work on the first click while the empty search box is open.
- **Pinned** and date filters show matching chats inside collapsed folders.
- New chats and folders appear in the sidebar right away when a chat filter is on; the filter is cleared.
- Choosing a message result from the open chat closes the sidebar in a narrow window.
- Quickly **⌘-clicking** or **Ctrl-clicking** a chat twice selects and deselects it instead of renaming it.

## [0.4.13] - 2026-12-22

- **Activity → Background jobs** shows live session job progress and timing when available. Expand a job for recent output, or confirm Stop for that exact process.

- **Settings → Voice → Microphone** has input volume, input sensitivity and noise suppression. **Test microphone** shows your level against the speech threshold without recording anything.

## [0.4.11] - 2026-12-17

- **Live** in the main chat and Companion: share a picker preview or an App guest, choose Guide, Act or Collaborate, and stop sharing from either place. Suggested targets are pointed out without moving the mouse.
- Long chats load in pages, and one search covers titles and messages. Blank startup chats are no longer saved, and abandoned blank chats move to Recently Deleted.
- Turn diffs and matching checkpoint previews open directly, with Git comparison beside the diff. Changes keeps filenames visible and supports keyboard navigation.
- Voice mode shows live drafts, separates microphone and playback controls, and keeps microphone errors visible.
- The model picker can favorite models, and the Context popup shows a single Model context control.
- Desktop shows background compaction alongside the current activity instead of an idle model wait.
- Choose **Moonlit Bamboo** in **Settings → Appearance → Background**.
- Choose a **Chat**, **Development** or **Focus** layout, adjust transcript type size and background blur, bookmark requests, collapse answer sections, and see compact activity receipts and attachment chips.
- Companion minimizes to a small draggable pill with unread, work and capture indicators and direct stop controls; the expanded chat is redesigned.
- Live voice has a voice dock, shows microphone input health and recovery cues, and no longer stays on “Listening” when quiet speech was detected.

## [0.4.10] - 2026-12-13

- Companion distinguishes an unknown worker status from a stall, checks background work and child agents, and drops outdated stall alerts.
- Follow app, engine, model, runtime, integration and guest setup progress. Transfers with known totals show percentages, and finishing a download is distinguished from installing it.
- Desktop 0.4.10 no longer shows the 0.4.9 onboarding in chat or **Settings → Updates**.
- A prompt sent just after a chat connects is no longer refused as busy while Desktop registers its Identity tools.

## [0.4.9] - 2026-12-12

- Select All no longer selects the entire window from a chat, avoiding freezes in long conversations.
- Choose Rainy Day Café for any chat in **Settings → Appearance → Background**.

- Choose a still or animated Rainy Day Café background for Companion in **Settings → Appearance**.
- A floating voice indicator follows wake requests. Open the destination chat from the indicator or dismiss it without stopping the task. In continuous voice, say “Stop”, “Continue”, “Short version” or “Never mind” to control read-aloud.
- Ask Companion “What’s going on?” for work and approvals in the current project, including recent results and available background activity.
- Check capture privacy in the composer, pause capture across Desktop sessions and see where replay audio may go. Hearing suggestions add a question to the draft without sending it.
- **What’s new** links to wake word, Hearing, local decisions and notification settings. Dismiss it or revisit it in **Settings → Updates**.
- Wake word starts on project open when enabled. The microphone glows while listening. “Hey Dial” targets the selected chat, “Hey” plus an Identity’s name uses it for one reply there, and “Hey Companion” or a Companion chat’s name targets Companion.
- Three softly pulsing dots replace the spinning dial while a reply is in progress. They stay still with Reduce Motion enabled.
- Streaming replies appear in small groups without a typing backlog. Scroll up to read, then choose **Return to live** to follow the latest output. Reduced motion skips fades and gliding.
- The activity indicator and expandable tool groups distinguish running, interrupted and failed work. Turn summaries highlight check results and line changes.
- Refined transcript typography, code headers, composer sizing, attachments and panel transitions. Background art stays quieter behind active conversations.
- Clicking an already-open chat in the sidebar jumps to the newest message without reloading the chat.

## [0.4.8] - 2026-12-10

- The composer’s Screen replay icon glows yellow when replay is enabled. Hover or focus it to see what Dial can access: screen history, system audio, and microphone audio.
- Apple Silicon packaging restages missing virtual Mac resources before bundling `Dial.app`.
- **Dial Live**, a background that follows your session, is available in **Settings → Appearance → Background**. It matches the Dial website: a paper faceplate in your light or dark theme with a tuning band and a signal trace. The band tunes to what Dial is doing (thinking, reading, editing, running, browsing, answering, or waiting for you). The trace crackles when a call starts and pulses when a turn finishes, and the needle turns red when a turn fails. It replaces the earlier Dial Signal background, so if you chose that one you now get Dial Live.
- Animations in answers now play by themselves: walkthroughs play when they scroll into view (and pause while scrolled away), project GIFs play inline, and demo cards start on their own. With the system’s reduce-motion setting on, they wait for you as before. A demo whose script fails shows the error inside the card instead of a blank frame.
- In **Settings → Companion → Wake word**, opt in to on-device standby. Say “Hey” followed by a Companion chat’s title to wake it, or “Hey Dial” to wake the current chat.
- Create Companion chats with **+** and right-click their names to rename or delete them from the sidebar or Companion header. Use the Identity pencil editor to set a name for `@` mentions and voice without changing the display title.
- Switch Companion chats using the chevron in the main sidebar. New Companion chats reuse the lowest available number without renaming existing chats.

## [0.4.7] - 2026-12-08

- Right-click an Identity in the sidebar and choose **Show only in this project** to hide it from other projects’ sidebar and Identity picker. **Show in all projects** undoes it. **Settings → Identities** lists every Identity, including ones shown only in other projects, and can change where each one appears.
- **Settings → Skills** can browse and search the skill catalog, then install a selected package for the current project after confirmation.
- The model picker can sort by **Newest** across providers. Models without a reported date stay visible at the end.
- In Companion chat, `/clear` clears only the transcript. Right-click **Start fresh** also deletes saved memory, research, and delegated chat history. Both keep you in Companion when it’s open.

- Opening a chat goes straight to the newest message, even if you scrolled up last time.
- Creating a chat folder from the sidebar brings it into view instead of leaving it hidden by an active search.
- Select chat folders alongside chats with Shift-click or Ctrl/⌘-click, then delete them together without deleting unselected chats.
- Opening a turn summary shows the turn's work timeline, with calls from the same request still joined, instead of a separate flat list of tool calls.
- Companion chat shows a spoken acknowledgment once even when another tool row appears before its speech receipt.
- A narrow sidebar keeps the Identities lock and + button, the Recently Deleted count, and the project name inside the sidebar.
- Clicking a chat folder or chat still opens it when the pointer moves slightly during the click, instead of being ignored as a drag.
- When Dial uses the browser, it no longer opens the side panel or switches to the Browser. Pages load out of sight, and the panel button at the top right and the Browser icon turn the theme's accent color until you open the Browser.
- Finished steps in the plan card turn green with a check mark instead of a plain white dot.

- Chats use the selected Identity as their persona without changing Dial’s approval rules. Switching Identities applies to the next turn, even while live voice is listening, and transcript replies show the Identity that handled the turn.
- The Identity editor has a labeled **Identity name** field for renaming an Identity.
- The model picker has a Voice tab for switching speech programs and choosing a Piper voice.
- The Companion widget uses the chat composer’s searchable model picker, including provider and on-device filters.
- Turn-summary file pills open their checkpoint diffs in the Changes sidebar, including files that Git doesn’t track.
- Dial defaults to the built-in Browser panel for browsing and local previews when its tools are available.
- Companion chat shows a spoken acknowledgment once, recognizes delegated activity before the first send reply, and keeps its automatic status prompts out of chat history.

## [0.4.6] - 2026-12-07

### Conversations
- Pasted and attached recordings play inline in live and reopened chats. Editing a sent prompt preserves its images.
- The transcript groups batched calls and completed work, shows which tools ran, and keeps the current turn’s plan separate from the previous one. The Activity panel shows the last turn’s outcome and verification.
- Saved chats open faster and restore your reading position as the full conversation loads.
- Running turns no longer block read-only chat actions, task recipe drafts, settings changes, or model downloads that can safely run alongside them.
- Suggested image and embedding models can download while a chat runs. Image setup and verification wait for the chat to be idle; embedding settings apply between turns.

### Companion, voice, and appearance
- Companion gives delegation updates as one short sentence, finishes speaking when you switch chats, and no longer reports that a session failed to start when only its acknowledgment is late.
- Read-aloud skips failed-check diagnostics without hiding them in chat. Replies queued for speech show a speaker icon, and Piper setup offers five voices.
- Identity actions open in a dedicated editor. Chat folders support a default Identity and allow dragging chats back out.
- Flowline Library replaces Lantern Watch in the background picker. If Lantern Watch was selected, Desktop falls back to no background.

## [0.4.5] - 2026-12-06

- Desktop builds in Dial’s per-session Cargo directories no longer overwrite the global Desktop tools bridge with a temporary path.
- Running workers in the Workers panel show an animated **Working…** label that respects reduced motion.
- The Companion chat header is now a single compact row of Memory, Research, and Working on. Delegation status text no longer appears there.
- The speaker button beside the microphone opts an open chat into spoken replies, independently of the microphone and Companion. New chats are silent by default.
- The Identity editor has an Actions list for saved prompts. Run them in the active chat, on Identity load, at a repeating interval, or both.
- Click a sidebar Identity to turn it on or off for the current chat. The pencil opens the editor without changing the chat’s selection.
- `/clear` starts a fresh chat and moves the old one to Recently Deleted. **New chat** keeps the old chat and is now labeled in the sidebar.
- The Chats sidebar keeps the search and folder icons visible beside **New chat**.
- Settings puts Companion, Types, Identities, Appearance, Updates, and Usage & stats directly after Overview. Use the Companion, Types, and Identities pages to show or hide those sections in the main sidebar.
- **Settings → Types** lets you choose a default model for new Type conversations without changing the model for ordinary chats.
- **Settings → Models → Providers** explains how to sign in through Antigravity CLI and can check whether the engine can list its models.
- **Model library** filters out unrelated and manual-setup routes for image, embedding, and decision roles. **Download & use** handles setup and assignment for suggested local image and embedding models.
- The Model Library puts one search field at the top and shows suggested models before Hugging Face results. Public browsing and file lists no longer need the Hugging Face download helper.
- Desktop downloads, installer scripts, and support links now use the Dial monorepo.

## [0.4.4] - 2026-12-04

### Companion
- On macOS, Companion stays in place during Space swipes and floats over full-screen apps. You can type in it without bringing the main Dial window forward. It uses native translucency and animates between the pill and expanded view when Reduce Motion is off.
- Companion chat has **Memory**, **Research**, and **Working on** pills for managing saved notes, leads, proposals, research and delegated sessions. **Working on** highlights sessions that need your approval or answer.
- Redesigned the Companion **Memory**, **Research**, and **Working on** panels as compact lists: each row shows a title, one-line detail, state chip, and relative time, with its actions (forget a note, open a report, open or stop a session) underneath. Long text is shortened cleanly, empty lists say what will appear there, and the layout holds in narrow windows and both themes. **Working on** groups sessions into **Needs you**, **Running & queued**, and **Recent**.

### Conversation
- Transcript tool runs distinguish tool errors, command failures, and check results. Confirmed rerun passes appear in the collapsed transcript, while earlier attempts and diagnostics are kept in the expanded rows.
- Failed tool calls now appear as a compact `N failed` pill to the right of collapsed tool runs and rows instead of expanding red error blocks inline; failure details and **Ask about failure** remain inside the expanded row. Live status labels (`Verifying…`, etc.) no longer truncate when target or progress text to their right is long.
- Desktop chats use private `dial rpc` workers and reopen saved conversations by exact session ID.
- Automatic model discovery keeps the current model list and retries quietly if the engine's background reads are full. A manual refresh still reports a refusal.
- Reasoning stays in the transcript as a compact, expandable row with an optional one-line preview. Expand it while Dial is thinking or revisit it after the answer.
- Assistant messages, including diagrams and interactive cards, stay visible in the conversation when more tool calls follow.
- The transcript follows incoming lines smoothly and keeps its place when Turn results load after reopening a session.
- Command approvals distinguish session-only permission from saved project rules and show why a request can only be allowed once when the engine reports its approval scope.
- Collab uses one companion window on macOS, Windows, and Linux. On macOS you can attach a screenshot of a region, a window, or the main display. Closing the companion or switching projects cancels pending capture.
- On Linux, Companion opens fully within the project display even before GTK has applied the hidden window's resize.
- Collab greets you when opened, speaks the greeting if **Speak replies** is enabled, and uses its saved project conversation to pick up where you left off. An updated engine gives it a consistent coworker personality for brainstorming and doing work together.
- Collab research returns its report or failure directly to a review panel in the companion and saved chat. A topic stays focused, and a finished report no longer sends a second model turn or replaces the conversation.
- Session opens that need a second engine stay in the original project after a project switch. Collab messages waiting to reopen a chat are no longer dropped if a Desktop restart is canceled.
- Stop, approvals, and question responses stay with the chat and engine that showed them. A replaced engine cannot receive a delayed click for the old one.
- Question answers wait for Engine to confirm presentation. If presentation is refused, retry without losing your draft.
- Collab and the main composer use the same native per-image limit for pasted images and screenshots.
- Follow-ups stay queued for review when a worker is replaced. A delayed send or steer cannot be delivered to the replacement even if it opens the same conversation.
- Retry, compaction, Undo and Export stay with their originating worker, including when a replacement opens the same conversation while a dialog is pending.
- Collab shows the latest image evidence returned by tools, including browser screenshots, alongside its answer.
- Organize chats into collapsible project-local folders, or move an idle chat to another project from its menu. Dial can propose a project move for you to confirm.
  Project moves require a Dial engine that supports exact-session relocation.
- **Investigate this recording** prepares an editable prompt after you attach a screen recording.
  It asks for a timestamped timeline, clickable sampled frames when available, and a focused check
  that separates what the sources show from a possible explanation.
- Worker Activity and `/workers` show queued draft dependencies and stale worker results. Queued
  workers stay visible without offering a message action before they launch.
- Use `/goal guided` or `/goal contract` for goal workflows and **Session modes** (or `/mode`)
  for **Read-only tools** and **Offer skills**. Their old standalone shortcuts are gone, along
  with `/prewalk`, `/ratchet`, `/tan` and `/outcome`. Project commands and skills are unchanged.

### Settings
- **Settings → Compaction** brings compaction controls together. Choose Auto, a percentage of the model’s available context, or a fixed token count, and apply it everywhere or just in this project.
- Settings report the outcome of each individual write, and linked image settings save together on supported engines. A lost reply is shown as unconfirmed, not as a successful save.
- Editing or removing one custom provider uses that endpoint’s saved layer, not the layer of a different endpoint.
- **Restart engine** confirms the exact session reopened before clearing its restart reminder, even if you switch projects while it starts.
- Presets change the conversation model and reasoning together on supporting engines. Role defaults are saved separately. Older engines can still apply role-only presets.
- Appearance, layout, terminal and preview preferences migrate independently. Workspace panel sizes are kept, and automatic previews remain off unless explicitly enabled.
- Open terminals and board consoles follow system light and dark changes when **Match system** is selected.
- **Roles & presets** and the **Model library** show whether each model is Ready, Needs setup,
  or Unverified for the selected role. Verifying a model asks before using compute or provider
  credits and never changes the assignment.
- **Memory** now includes a searchable view of saved project understanding alongside remembered facts.
  The view shows architecture sections, findings, source paths, and freshness without running a model.
  `/understanding` also displays synthesized sections and their source status.
- **Runtime updates:** **Update all** no longer fails the runtimes that follow an earlier install;
  each one is reviewed again just before its turn, and a plan that changed is shown for a new
  confirmation. Progress, results and the restart prompt survive leaving the page and are cleared
  when the engine restarts. The confirmation no longer shows terminal commands.
  An install that has already started can finish after a conversation switch. Reconnect and
  background-tab cleanup no longer interrupt it, and a restart prompt stays with its engine.
  If a batch pauses, **Resume updates** rechecks the remaining plans without repeating completed
  installs. Changed plans and plans from a previous engine still need fresh confirmation.
- **Model library:** a size that could not be loaded is retried and labelled; a GGUF repository
  with unknown sizes reads **Size unknown**, and one empty or folder entry no longer hides a
  repository's size. Switching from Images to Language with a query runs one search.
  The GGUF picker labels the largest file estimated to fit and shows a smaller eligible option
  with its download size and estimated memory.
- **Embedding models** in the Model library shows available embedders and suggested Ollama
  models that you can download and assign without changing your chat model.

### Fixed
- An engine that lacks a method is recognised again, so image settings, integrations, computer
  use, runtime updates and the doctor, account, share and commit-preview fallbacks say so or use
  the CLI instead of showing a raw error.
- Permanently deleting a session that an older engine no longer has clears it from Recently
  Deleted and continues with the rest.
- A repository whose GGUF total reads zero shows its safetensors parameter count.

## [0.4.3] - 2026-11-29

### Conversation
- A finished turn that changed files or ran checks ends with a summary card: the files it changed
  with their line counts, how its checks ended (or **No checks run**), **Review changes** and, for
  the last turn, **Undo turn**. **Receipts** opens the recorded edits and check output, as the
  turn review did.
- The summary card says how many of the turn's files no longer differ from the last commit, as the
  Changes panel marks them, and dims those files.
- A running test command that reports results ("8 of 12 tests passed") shows passed, skipped,
  failed and remaining counts, with passed and failed in their own colours on the bar.
- Copy and the other message actions are dimmed under each message instead of hidden until you
  hover; the last prompt's and answer's stay at full strength.
- The context meter by the send button always shows the share of the window in use, not only
  from 50%.
- **Thought**, a code block's **Copy** and **Ask about failure** have larger click targets.
- By default, background artwork shows behind new sessions only, so a conversation reads on a
  plain surface. **Settings → Appearance → Show behind → Every session** brings it back.
- A long conversation stays smooth while an answer streams: earlier tool runs, turn summaries and
  the session list are no longer redrawn for every frame of new text, and tool output is scanned
  for dev-server addresses once per call instead of on every update.
- Long conversations render turn receipts only when first opened. Closing and reopening a
  receipt preserves its nested disclosures.
- A question whose options do not fit fades at the edge where more wait, since macOS hides
  scrollbars at rest.
- The plan chip in the title bar and **N more waiting** under an approval have larger click
  targets.
- A long conversation opens faster. Older answers show as plain text until they come within a
  few screens of the view, and are formatted and highlighted then; the newest messages, a find
  match and a jump target are always formatted. Highlighted code is kept by size rather than by
  count, so returning to a long conversation does not highlight its code blocks again.
- The scrollbar of a long conversation starts closer to its real length: a message not yet drawn
  is sized from its text instead of a fixed height.
- **Find** in a long conversation searches after a short pause in typing instead of on every
  key; **Enter** searches at once.
- The working line under a running turn updates once a second, not eight times, when its glyph
  stands still (**Reduce motion**).
- A question from Dial joins the prompt box as one panel, the way a permission request does,
  instead of floating above it as a separate card.
- Short messages such as **Copied** appear under the title bar, not over the session title, the
  plan chip and **Find**.
- The notes Dial writes between tool calls show **Save**, quote, copy and read aloud when you
  point at them or tab into them. The answer that ends a turn keeps them in view. Every note
  carried its own dimmed row before.
- A group of tool calls that all went through is a quiet line between answers. A group that is
  running, has a failure, or was interrupted keeps its bold line.
- The button that jumps to the latest message stands beside the conversation when the window
  has room there, not over the ends of lines, **copy** on a code block, or **Review changes**.
- In a narrow window, a turn's change summary keeps the added and removed line counts and the
  check result together on the line under its title (the counts were split across two lines).
- A diagram's caption names what it shows (**flowchart**, **sequence diagram**, **chart**…);
  every one said "diagram" before.
- A guide card moves between steps with **Back** and **Next** buttons, and **Next** names the
  step it opens. They were small text links. Its checklist rows are closer together and line up
  with the step's text.
- An explore card steps through its diagram with **Previous** and **Next** buttons. A compare
  card's tabs use the app's text font, not the code font.

### Sessions
- The sidebar lists sessions that wait for you under **Needs you** and running ones under
  **Working**, above Pinned (they shared **Active** before). Their rows say so under the title;
  the session on screen names its question, the approval it asks for, or its current plan step.
  [Sessions](docs/sessions.md).
- A new session shows the project's name above the prompt box and the starters below it. The
  starters are ordered for the project: **Review N uncommitted changes** first when there are
  some, then the code tasks when the folder holds code, next to **Continue** for the latest
  session. In a short window the title and prompt box stay in view and the starters scroll.
- Hiding the **Finish setup** card hides it for that project only.
- Opening a session marks its row until the new conversation arrives, without deselecting the
  conversation still on screen. The mark clears if opening fails.
- In a short window, sessions, Identities and Types share one scrollbar, so the session list
  gets more room. Session, Type and Identity actions have larger click targets.
- A line separates the session list from **Identities** and **Types**, whose headings looked
  like two more date groups.

### Side panel
- **Keep the terminal below the other panels** (in the Terminal's toolbar) docks the terminal
  under whichever panel is open, so Changes or Files and a shell show together. The choice is
  remembered.
- **Changes** is laid out in three headed sections under the file list. **Branch** has the
  branch, **New branch**, and **Fetch**, **Pull**, **Push** and **Stash** as one row of buttons.
  **Commit** has the message with **Write with AI** beside its heading. **Repository** lists
  **AI review**, **History** and **Worktrees** as rows. They were nine text links in two
  wrapping rows, and **Worktrees** was cut off in a narrow panel.
- Staging checkboxes in **Changes** are whole; their left edge was cut off by the edge of the
  list.
- Staging checkboxes have a 24-pixel click area without enlarging the checkmark.
- Staging checkboxes are drawn in the theme's colours, with a dash for a partly staged file; the
  system's box was a grey block in the dark theme.
- In **Activity**, the running, done and failed counts sit under a **Tool calls** heading; they
  read as counts of the background jobs above them.
- A finished or dropped plan step's mark is the size of the ring it replaces.
- The open **Files**, **Terminal** or **Browser** tab shows its name beside its icon when the
  panel has room. In a narrow panel, the name of a panel opened from **More panels** no longer
  runs past the edge of the tab bar.

### Notifications
- With desktop notifications off, Desktop offers them once: when a turn has run for a minute, or
  when you return to an approval or question that arrived while the window was in the
  background. **Turn on** enables them; the offer is not repeated.

### Settings
- The menu is shorter: the engine's **Memory** and **Connections** settings are a second tab on
  the Memory and Integrations pages, and **Learning**, **Advanced** and **Experimental** sit
  under **More**.
- **Overview** starts with what needs a look (an update, a stopped engine, no model) and adds
  **This setup**: the session's model, the app and engine versions, and how many settings differ
  from their defaults, with **Review**.
- While Settings or the Identity editor is open, the sidebar behind it cannot be reached with
  the keyboard, and closing returns focus to the control that opened it (or to the prompt box).
- Settings, the Identity editor and the side panels (Changes, Files, Terminal, Browser, Boards,
  Apps) load when first opened, which roughly halves the code read at startup.
- **Models** sits under **Overview** at the top of the menu instead of alone between two groups.
- **Ask before acting** and **Sandbox** use the names the prompt box uses (**Read-only**,
  **Ask first**, **Auto-edit**, **Full auto**; **Off**, **Dev**, **Strict**) instead of the
  engine's lowercase values. In a narrow window the choices move under the description.

### Identities
- Active Identities share excerpt space across attached files, cached links, and enabled docs so
  long sources no longer crowd out later ones.
- A fetched link keeps only the page's article (or main content) and drops navigation, sidebars,
  forms, related-post cards and footers. Text sent to the model also drops menus before the title,
  repeated paragraphs and repeated footer blocks, including from snapshots saved earlier; the
  saved snapshot itself is unchanged. A link's badge shows how much it sends, and **Edit** shows
  the exact text the next turn sends.

### Appearance
- Text colours meet a 4.5:1 contrast ratio on every surface they are used on. In the dark theme
  faint text, the clay accent and error red are lighter; in the light theme the accent, success
  green, warning amber, error red, violet and teal are darker. Labels on an accent or error
  fill use dark ink in the dark theme (white there was about 3:1).
- The smallest window is 640 × 520 (was 640 × 440), so the conversation keeps room above the
  prompt box.
- A conversation scrolling under the title bar, and a session list longer than the sidebar, fade
  at the edge instead of being cut through a line.
- The send button with nothing to send is a quiet grey instead of a washed-out accent.
- Section labels in the model picker and **Session modes** are sentence case like the command
  palette's (**Downloaded models** was the only label in capitals).
- The sidebar's **New Identity** and **New type** buttons share a column, and the scope hint in
  **Settings → Overview** sits on the centre line of its switch.

## [0.4.2] - 2026-11-27

### Sessions
- Opening an older session shows its conversation at once instead of **Loading conversation…**:
  first the copy Desktop kept from the last time it was shown (no engine needed), then the copy
  the running engine reads without opening it. You can read while the session opens; sending
  waits until it is open. The live read needs an engine with `session_messages`.
- You can type and press Send while the engine starts. The prompt waits for that conversation.
- Sessions held elsewhere and legacy `attach <id>` rows stay out of Recents but remain searchable. Desktop checks for attach support before opening the terminal view.
- Clicking a session no longer reorders the sidebar or moves it between age groups (Today,
  Yesterday, This week, Older). Only new messages move a session. [Sessions](docs/sessions.md).
- Switching to a session that is running in another engine no longer brings back that engine's
  older copy of the list; the list on screen stays until a fresh one arrives.
- A new, blank session shows at once under **New session**, below Recents, so it never pushes
  existing conversations down. It joins Recents once it has a message or draft.
- A new session appears in the sidebar immediately, before the engine confirms it, and holding
  ⌘/Ctrl+N no longer creates several "Untitled" sessions.

### Git
- `/git` works from a folder that is not itself a repository: with exactly one nested repository
  it uses that one; with several it lists them and asks you to choose with `/git repo <folder>`.
  Choices must be folders inside the project that are their own repository; links out of the
  project are refused. Needs an engine with this support.
- **Changes** lists the nested repositories of a non-repository project and opens one as the
  project to use its Git actions.

### Browser
- The Browser panel has tabs: open, switch and close them from the tab bar. Each tab keeps its
  page and form state while another is shown; up to 16 tabs, and closing the last leaves a blank
  one. Links that open a new window open as a new tab. [Browser agent](docs/browser-agent.md).
- The agent can list, open, select and close tabs (`browser_tab`). `browser_open` now waits for
  the requested address to finish loading in the active tab and fails instead of returning an
  older page.

## [0.4.1] - 2026-11-27
- Accumulated Desktop changes for 0.4.1, including attaching to a session that is running in
  another Dial process from the sidebar.
- Release-platform fixes for native test fixtures, Windows workspace paths and WebView2 profile
  cleanup after the browser smoke test.

## [0.4.0] - 2026-11-26
- Release 0.4.0. Git test repositories no longer depend on the host's `core.autocrlf`.

## [0.3.5] - 2026-11-25
- Computer-use preferences apply to the effective settings layer (the project's integrations
  when it has its own list, otherwise the global preference).

## [0.3.4] - 2026-11-25
- Windows terminals report their exit: ConPTY closes when its shell ends. Linux builds.

## [0.3.3] - 2026-11-23
- Attach any file to a prompt; Windows consoles are hidden.

## [0.3.2] - 2026-11-22
- Automatic model discovery; provider sign-in and setup work without an RPC connection.

## [0.3.1] - 2026-11-21
- Types design progress and views, image actions, the model library, tabs and terminal updates.

## [0.3.0] - 2026-11-21
- Release 0.3.0.

## [0.2.1] - 2026-11-20
- Updated background presets; Enter with pasted images sends correctly.

## [0.2.0] - 2026-11-20
- Release 0.2.0.

## [0.1.2] - 2026-11-19
- Voice mode, changes review, notifications and persistent follow-up queues.

## [0.1.1] - 2026-11-19
- Browser, files and terminal panels; self-updating app and Dial engine management; Windows
  signing; release workflow.

[Unreleased]: https://github.com/KiidxAtlas/dial/compare/desktop-v0.4.13...main
[0.4.13]: https://github.com/KiidxAtlas/dial/releases/tag/desktop-v0.4.13
[0.4.11]: https://github.com/KiidxAtlas/dial/releases/tag/desktop-v0.4.11
[0.4.10]: https://github.com/KiidxAtlas/dial/releases/tag/desktop-v0.4.10
[0.4.9]: https://github.com/KiidxAtlas/dial/releases/tag/desktop-v0.4.9
[0.4.8]: https://github.com/KiidxAtlas/dial/releases/tag/desktop-v0.4.8
[0.4.7]: https://github.com/KiidxAtlas/dial/releases/tag/desktop-v0.4.7
[0.4.6]: https://github.com/KiidxAtlas/dial/releases/tag/desktop-v0.4.6
[0.4.5]: https://github.com/KiidxAtlas/dial/releases/tag/desktop-v0.4.5
[0.4.4]: https://github.com/KiidxAtlas/dial/releases/tag/desktop-v0.4.4
