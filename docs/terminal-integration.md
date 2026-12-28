# Terminal integration

Use terminal links, titles, progress signals and the optional live side pane.

[Terminal overview](terminal-interface.md) · [Documentation index](README.md)

## Terminal integration

With `ui.terminal_integration` on (the default; `/settings` → Interaction → Notifications), Dial
tells terminals that support it more than the cells it draws. Each item is sent only to terminals
known to implement it, detected from `TERM_PROGRAM`, `LC_TERMINAL` and similar variables:

| Signal | Terminals | What you see |
| --- | --- | --- |
| Links (OSC 8) | iTerm2, Ghostty, kitty, WezTerm, VS Code, foot, Rio | URLs and file paths that exist, resolved against the project, are clickable in scrollback. In iTerm2, `path:line[:col]` opens at that line through Semantic History (⌘-click, using the editor set in Profiles → Advanced). The live region and text that is not a real URL or path are never linked. |
| Working directory (OSC 7) | iTerm2, Ghostty, kitty, WezTerm, foot, tmux | New tabs and splits start in the project. |
| Tab status | any terminal that shows titles | The title ends with a short label: `Working`, `Testing` for a recognized foreground test, `Approve?` for a permission request, or `Question` for an answer. A completed turn with recorded edits shows `Review ready`; this does **not** mean its checks passed. Other completed work shows `Done`; failed, blocked or incomplete work shows `Failed`. A key press clears the end-of-turn label. ASCII keeps the words and omits the colored circle. Disable the suffix with `ui.terminal_integration = false`. |
| Attention | iTerm2 | The dock icon bounces while an approval or question waits. |
| Progress (OSC 9;4) | iTerm2 3.6+, Ghostty 1.2+ | Prompt processing percentage, an indeterminate bar while generating, paused while waiting for you. |
| User variables | iTerm2, WezTerm | `user.dialState` (`idle`, `working`, `waiting`, `done`, `failed`), `user.dialModel` and `user.dialContext` (context used, such as `42%`) for status bar components, badges (`\(user.dialState)`) and tab titles. |

Under tmux, terminal-only sequences go through passthrough, which needs `set -g allow-passthrough on`.
Links are off there because tmux does not keep them by default. Zellij and GNU screen get none of
these. Dial restores progress and variables when it exits, suspends or crashes. The older
`ui.hyperlinks` key is still accepted but ignored.

### Notifications and focus

Turn-end notifications go out for finished, answered ("Reply ready"), failed, blocked and
incomplete turns, and for turns that need your input. Dial asks the terminal for focus reports
(`CSI ? 1004 h`); while the terminal reports that Dial's window has focus, no notification is sent,
because you are already looking at it. Terminals without focus reporting are treated as unfocused, so
notifications are never lost there.

### Automatic light or dark theme

With `ui.theme = "auto"`, Dial asks the terminal for its background colour (OSC 11) at startup and
picks `ui.theme_light` or `ui.theme_dark` from the answer. The query waits at most 200 ms and ends as
soon as the terminal answers a device-attributes query sent with it. A terminal that does not answer
falls back to `COLORFGBG`, then to the dark theme. Keys typed during that instant at startup are
discarded.

### Live side pane

`/watch` enables a private live feed for the current session and runs immediately, even during a
turn. It then tries to open the follower in a split to the right of Dial, keeping focus on Dial.
Run `/watch` explicitly for each saved session; journal-free sessions cannot open a private feed.
`dial watch SESSION_ID --feed-only` follows only the saved feed.

The innermost layer wins, because a multiplexer inherits the outer terminal's variables:

| Detected by | Split command |
| --- | --- |
| `$TMUX` (targets `$TMUX_PANE`) | `tmux split-window -h -d -t PANE -- dial …` (tmux 3.0 or newer) |
| `$ZELLIJ` or `$ZELLIJ_SESSION_NAME` | `zellij run --direction right -- dial …` |
| macOS, `TERM_PROGRAM=iTerm.app` | iTerm2 vertical split of that exact session (Automation permission) |
| `$WEZTERM_PANE` | `wezterm cli split-pane --right --pane-id PANE -- dial …` |
| `$KITTY_WINDOW_ID` and `$KITTY_LISTEN_ON` | `kitty @ --to SOCKET launch --location=vsplit --keep-focus -- dial …` |
| native Windows, `$WT_SESSION` | `wt -w 0 split-pane -V -- dial …` (Windows Terminal; needs the `wt.exe` app execution alias) |

The watcher's executable and arguments are passed as separate arguments, never through a shell.
GNU screen is refused because its split commands act on whichever region is focused and cannot be
pinned to Dial's window. kitty needs remote control on a socket (`allow_remote_control
socket-only` and `listen_on unix:/tmp/kitty` in `kitty.conf`); Dial does not send remote-control
escapes through the terminal it is drawing. When no supported terminal is detected, or the split
command fails or exceeds five seconds, Dial prints the exact command, using the running
executable's path, to run in another terminal:

```sh
/path/to/dial -C /path/to/project watch SESSION_ID
```

On Windows the printed command is quoted for PowerShell, the default Windows Terminal shell:
`& 'C:\path\to\dial.exe' -C 'C:\path\to\project' watch SESSION_ID`. Windows Terminal moves focus
to the new pane; click Dial's pane or press `Alt+←` to return to the composer.

In the dashboard, switch tabs with
`←`/`→`, `Tab`/`Shift-Tab` or `1`–`6`; `↑`/`↓` select, `PgUp`/`PgDn` scroll the details, `Home`/`End`
jump, and `q` or `Ctrl-C` closes the pane, which does not stop the session. The header shows counts and whether a turn is running;
it warns when the session has not published for five seconds (closed, or busy in a step that does
not repaint).

| Tab | Shows | Action |
| --- | --- | --- |
| **Feed** | Edit previews and changed paths, language-server advisories, turn outcomes, `/review` results and screenshots | — |
| **Plan** | The agent's task list with blocked/dropped reasons, findings and evidence | — |
| **Jobs** | Background (`bg`) processes and slash-command jobs such as `/update`, `/gc` or `/benchmark`, with their recent output | `x` stops the selected job |
| **Workers** | Workers with status, current step, usage and recent activity | `x` stops the selected worker |
| **Threads** | `/btw` side questions, including the answer streaming now | `x` stops the streaming answer |
| **Chats** | This session's own conversation, then one per other Dial session in this checkout, with its model, phase, newest message, unread count and overlapping claims | `Enter` opens the conversation |

An open conversation reads like a text-message thread: the other side's bubbles on the left, yours
on the right, grouped by sender with compact ages (`now`, `4m`, `2h`), wake-ups and interruptions as
centred markers, and the newest message just above an inline composer. Type and press `Enter` to
send; `↑`/`↓` and `PgUp`/`PgDn` scroll, `Esc` clears the draft and then goes back to the list, and
`Tab` switches tabs (`q` is text while a conversation is open).

- **This session** sends what you type to this session's own model, like a prompt in its main
  window: it starts at once when the session is idle and otherwise runs after the current turn.
- **A peer** conversation sends to that session's model. Messages are labelled by model; ones
  you typed show as **You**, while the peer sees them as coming from this session. The newest of
  yours shows **Delivered** while queued in the observed inbox, then **Collected · read unconfirmed**.
  **Receipt unavailable** means the inbox cannot be inspected; old snapshots also remain unknown.
  A received message still queued here shows **Queued for** this model. Collection can precede a
  model request; it is not reading, acknowledgment or agreement. Sending is immediate even during a
  turn; waking the recipient depends on its settings and eligibility (see
  [session coordination](session-coordination.md)). Before publication the pane shows **Sending…**.

History lives only in the running sessions' memory (the last 50 messages per peer) and disappears
with the peer.

Every stop asks `y`/`n` first. Requests go through the same controls the main window uses; each
outcome is noted in the conversation under **Side pane** and shown in the pane's footer.
Approvals, questions and anything else that needs a decision stay in the main window; the pane
cannot approve or answer them.

While the pane is attached, slash-command job output goes only to its **Jobs** tab (the conversation
keeps the job's one-line status and result), and the pinned worker block above the composer is
hidden because the **Workers** tab shows it in full. Closing the pane restores both. Preview diff
lines are coloured; this is a display of tool output, not a new verification result. LSP advisories
require a running server under the usual LSP settings and remain explicitly **not verification**.
`/review` keeps its existing execution and queuing behaviour; opening a watcher does not start a
review or model request.

When the pane is attached, screenshots are copied only from verified attachments and shown in its
**Feed**, with a one-line marker in the conversation instead of an inline thumbnail. If publishing
fails or no viewer is attached, Dial keeps the inline preview. Closing the watcher restores inline
images on the next capture. `dial watch SESSION_ID --once`, or a watcher whose output is redirected,
prints the recorded feed as text instead of the dashboard; redirected output contains no colour or
graphics escape sequences.

Feeds are opt-in per session and stored outside the checkout under the project's private state
directory, `live/SESSION_ID/`: the feed, the dashboard state (`state.json`, rewritten only while a
pane is attached) and the pane's pending requests (`inbox/`, removed as the session reads them).
Switching or forking sessions does not redirect an existing viewer; run `/watch` in the new session.
Text previews are bounded and the append-only text feed stops at 16 MiB rather than silently
deleting earlier entries; screenshot copies stop at 64 MiB per session. These files may contain
source and screenshots; they are local private state, not published or sent to an additional
service.
