# Sessions in Dial Desktop

How the sidebar lists sessions and what happens when you open one.

## The sidebar

The sidebar follows **Settings → Appearance → Theme** (Light, Dark, or Match system) and the
selected color theme.

Sessions are grouped, top to bottom. Filed chats appear in their folders instead of the status, pin or age groups.

| Group | What is in it |
| --- | --- |
| **Needs you** | Sessions waiting for an approval or answer, in any engine. |
| **Working** | Sessions running a turn, in any engine. |
| **Pinned** | Pinned sessions that are idle. |
| **Chat folders** | Chats you've filed, including working, waiting and pinned chats. |
| **Recents** | Every other session with messages or a saved draft, newest activity first. When they span more than one age, Recents splits into **Today**, **Yesterday**, **This week** and **Older**. |
| **New session** | The blank session on screen, until it has a message or a draft. |

A working or waiting row says so under its title, even inside a folder; the session on screen names
its question, the approval it asks for, or its current plan step. Within Recents, the order follows
activity, not attention:

- **Only conversation activity moves a session.** Recents uses the engine's last conversation timestamp, as does `dial -c`. With older engines Desktop preserves the previous position and age group until the message count changes.
- **Selecting a session never changes Recents.** A blank session shows under **New session**,
  below Recents, so opening or leaving it does not shift other rows.
- Titles and pins update in place.
- Sessions open in another Dial process stay out of Recents and the home screen’s Continue suggestions. Search by title or message to find one intentionally.

The search and folder icons are always visible just to the left of **New chat**. Use search to
filter titles, or switch to **Messages** to search saved conversations.

Use **New chat** in the sidebar (or `/new`) to start fresh and keep the current chat. Use `/clear`
to start fresh and move the current chat to **Recently Deleted**, where you can restore it.
Stop a running chat before clearing it. Companion has its own reset action.

**Speak replies in this chat**, the speaker button directly to the right of the microphone,
is off by default. Turn it on to hear replies to typed or spoken prompts in this open chat.
The microphone works with spoken replies off, and **Read aloud** still plays a single reply on
request. Other chats and Companion keep their own settings.

**Fork from this message** and **Edit from this message** ask the active idle engine to copy the
saved conversation up to, but not including, the selected prompt. The source session and working
files are unchanged. Desktop opens the copy only as a separate step, and only if you are still on
the same source tab when the engine replies. If a fork is not confirmed, check the session list
before trying again. Only a known older private engine that advertises the previous fork and
rewind methods uses Desktop’s compatibility path.

Use the folder icon or right-click in the Sessions list to create a chat folder. Drop a chat anywhere on a folder,
including over chats already in it, or use **Move to chat folder…** in the chat's menu. Filing a
working chat does not interrupt its turn. Drag a folder by its header and drop it before or after
another folder to change the saved order for this project.

## Rich answers in the transcript

- **Animated walkthroughs:** An Explore card can include a `playback` array of Mermaid node IDs.
  Play highlights each node and shows its explanation in that order. Pause, replay, or step
  through it manually; walkthroughs never start on their own.
- **Inline media:** `![What the clip shows](out/demo.mp4)` embeds a project video. Load the clip,
  then use the player’s controls. MP4, WebM, MOV and M4V previews are limited to 32 MiB and depend
  on the webview’s codecs. `![What the animation shows](out/demo.gif)` gives the reader Play and
  Stop controls for a project GIF. Remote media is not embedded.
- **Interactive demos:** A fenced `dial-app` block can use `{"kind":"demo","title":"Example","html":"…"}`
  for self-contained HTML, CSS and inline JavaScript. **Run demo** opens an isolated frame only
  when requested, and **Stop demo** discards it. The frame cannot read the chat or use its
  project APIs. Fetches and external subresources are blocked. HTML demos are disabled in the
  Windows desktop webview, which injects its application bridge into child frames. Demos and
  walkthroughs respect the **Interactive cards** appearance switch.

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
  Model and reasoning changes made during a turn wait on that worker. A superseded queued choice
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
2. **If there is no local copy**, a compatible running engine can read recent saved messages
   without resuming the session. A cache hit skips this request. Once the live transcript is ready,
   Desktop restores the saved reading position or follows the newest message. Older rows are
   drawn as you scroll up.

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
