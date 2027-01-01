# Composer and editor

The prompt editor is a grapheme-aware multiline editor whose editing operations are keymap `Action`s, so bindings remain inspectable and rebindable. Consecutive typing is coalesced into undo units, and so is a run of Backspace or Delete presses; kill operations feed a bounded kill ring with yank and yank-pop. Undo history is bounded by both step count and total size, so a very large draft keeps fewer steps rather than a hundred full copies. Word movement and deletion are implemented by the editor. Up and Down move by wrapped screen rows, so a long one-paragraph draft is navigable; history browsing starts only from the top or bottom row. Long bracketed pastes are represented by a draft placeholder (`[Pasted text #n +X lines]`; long voice dictation uses `[Dictation #n …]`) and expanded on submit, so the visible prompt does not need to render an unbounded payload.

Paste and image chips behave as single characters. The cursor never rests inside one: a move that would land inside skips to the edge in the direction of travel. An edit that touches part of a chip (typing, a word or line kill, a yank) removes the whole chip, and one undo brings it back, so a broken marker is never sent in place of its content.

Collapsed-paste payloads survive draft replacement, clear, undo and redo. They are retained only while their marker is recoverable from the current or saved history-browsing draft, the editor's bounded undo/redo history, or its bounded kill ring; unreachable payloads are discarded during refresh.

Successful submission or queueing ends that draft's undo/redo and paste-payload lifetime. History retains the expanded prompt; a placeholder typed into a later draft cannot resurrect a previously sent payload. Recalling a prompt sent earlier in the same session with chips (Up, or `Ctrl+R`) shows it with its chips again rather than the full expanded text; prompts from earlier sessions are recalled as their full text.

`Ctrl+R` opens above the input (like the `/` menu), lists each prompt once, and searches recent in-memory prompts immediately and queries the configured history provider with the entered case-insensitive substring (up to 500 matching results, not just the newest 500 prompts). Provider lookups are debounced and serialized off the input thread, with only the newest pending query retained. Responses from dismissed searches, older queries or replaced providers are ignored. While a lookup runs, existing matches remain usable; when results arrive the highlighted entry stays selected if it still matches, and a failed lookup keeps the shown matches without stopping later searches. During a turn, the first shared `Ctrl+C` closes an open search and the next one stops the turn. In a terminal narrower than the composer box, the search line still shows in place of the input row.

On Windows, characters typed with AltGr (reported as Ctrl+Alt, such as `@`, `{` or `€` on many European layouts) are typed into every text field; a Ctrl+Alt letter or digit stays a shortcut, and a bound chord still wins. Single-line search and name fields in dialogs share the editor's deletion keys from their end: Backspace, the word delete (`Ctrl+W`, `Alt+Backspace`) and the line delete (`Ctrl+U`).

Windows uses native console keyboard events. Dial does not enable Kitty CSI-u keyboard reporting
on that backend, preventing encoded key releases such as `[99;1:3u` from appearing as typed text.
Unix retains enhanced reporting for terminals that support it, including across suspend/resume.

Autocomplete candidates are ranked on worker threads and delivered back to the composer tagged with the originating query. Results are only applied while that query still matches the active menu. Refresh project candidates outside keystroke handling with `Composer::set_files` and `Composer::set_commands`.

Image file paths explicitly pasted into a prompt are recognized during user-message expansion and converted into integrity-checked local image references. Clipboard image paste uses platform clipboard utilities and stores temporary image files for the lifetime needed by submission. The LLM image layer verifies references and applies model-specific resizing before inference. Tool-originated image references remain constrained by the project permission rules.

Word completion offers the rest of the word under the cursor as dim ghost text when no history or command-argument suggestion applies. Candidates come from two sources. The first is a learned model in `learned-words.json` under the Dial home directory. Prompts are learned when submitted, including queued follow-ups, and older words decay as newer prompts arrive. The second is a project index of identifiers and file stems, built on a worker thread from the workspace file list and cancelled when the list is refreshed. Prefixes shorter than two characters get no suggestion. Text that looks like a credential is never learned. The file is stored with owner-only permissions, and it is capped at 20,000 words. `Tab` or `Right` accepts the suggestion. The setting is `ui.word_completion` (default `true`), which is also the "Word completion" row in Settings. Turning it off stops both suggestions and learning.

When the input is empty and idle, Dial may offer the next prompt as placeholder text, such as committing verified changes, running a named check or continuing an interrupted turn. It comes from the last turn's recorded result, the plan and Git status, without a model request, and never quotes commit messages or other repository text. `Tab` puts it in the draft in the terminal; `→` does in Desktop. It is never sent for you. Nothing is offered while a turn runs or after Dial asked a question, was blocked or failed. Turn it off with `ui.prompt_suggestions = false`.

`Ctrl+S` sets the current draft aside, for example to ask something else first. Press it again on an empty input to restore the draft, or with new text to swap the two. The stash is saved with the session's draft recovery.

## Partial results in Desktop

**Partial search** means the search did not cover everything. Check the expanded result for unreadable files, shortened scans or another page before concluding there were no matches. **Partial read** shows which lines were returned when only part of a file was read. A successful call can still return partial results.

Excluded entries and skipped binary files are reported separately; a complete search can still have exclusions. Raw tool IDs with known actions use the same wording as approvals. Specific actions such as “Wait for” keep their labels.

Opening reasoning keeps it visible when a tool run absorbs it. A turn that changed files without running a check shows **Not tested** under its answer when you point at it or reach it with the keyboard. **Copy** and **Undo files** are always shown there. Save, Quote, Regenerate, Read aloud, **Review** and **Details** appear the same way as **Not tested**, and stay visible on touch screens.

## Video attachments in Desktop

Paste, drop, or choose a local video, then send it with or without a caption. The chat and reopened transcript show the recording separately from the caption. Use **Load video** to play the project's saved copy. Keep that copy with the project to play it later. Inline playback supports MP4, M4V, MOV, and WebM up to 32 MiB, subject to the webview's codecs.

For a project video linked in an answer, choose **Load video** and then **Open video** to use your system player or **Save video…** to copy the file. Keep its original extension. These actions use the current project file, not a recording of what played earlier. If the player cannot decode a loaded file, you can still try the system player.

**Prepared model input** describes what Dial prepared, not what a provider received. It can show native video, sampled frames, or a file reference, plus a timestamped speech transcript reference when one was prepared. Older journals may not distinguish original native video from a file reference. Expand the details to see preparation notes and copy an example for a narrower time range (for example, `read clip.mp4:9s-12s@4fps`). Sampled frames do not cover what happened between samples.

The range example uses the regular `read` tool, not the separate `experimental.video_analysis` investigation tool (off by default). Range reads require installed FFmpeg and FFprobe, explicit confirmation, and authorization to run the local converter. Copying the example does not run it.

## Commands during a turn

In Desktop, slash suggestions and typed commands indicate whether they run now, apply after this turn or ask to stop it. A command refused before dispatch stays in the draft for correction.

In the terminal:
While Dial is working, Enter on a non-empty message sends it as a note that steers the current task.
With `ui.busy_send = "choose"`, Enter opens four selectable intent actions instead.
Use Up/Down and Enter (or their rebound selection/submit keys), or press `1`–`4`, to choose:

- **Let Dial choose (auto)** is selected first. It uses the existing message-routing rules;
  those rules may classify the message for another route rather than unconditionally steering.
- **Send note now** explicitly redirects at the next safe point. Running tools
  finish; “now” does not mean forcibly interrupting them. `Ctrl+Enter` selects it directly while
  the chooser is open when the terminal supports the kitty keyboard protocol.
- **Queue for next turn** waits until the running turn finishes. `Ctrl+Q` or `Alt+Enter`
  (the rebindable follow-up action) still queues directly without opening the chooser.
- **Send to independent worker** requests a worker without redirecting the current task. If separate
  work cannot start, the existing fallback queues it after the turn. `/worker <message>` remains
  available.

Plain letters and editing chords such as `Ctrl+W` are not chooser shortcuts: they close the
chooser and reach the draft, so typing is never swallowed.

Explicit redirect and worker requests retain their pending, received and applied indicators;
selecting an option does not itself claim the agent has applied it. Esc closes the chooser
without changing the draft, collapsed pastes or history. Editing a queued message preserves
its original route. Enter on an empty draft with queued work opens a separate two-option
queue menu: **Keep working** (default) or **Stop and send oldest**; it does not offer the four
draft-intent actions.

Live slash commands run immediately rather than queueing a follow-up or stopping the turn.
`/retry` takes no arguments and requests an immediate provider retry only while a retry wait is
pending. It skips the remaining automatic or server-requested delay without cancelling the turn
or increasing the attempt limit. During active inference or other work with no pending provider
retry wait, it reports that no wait is pending and does not save a request for later. When idle,
`/retry` instead retries the last failed, unanswered turn, as before. See
[LLM transport behavior](llm-transport.md) for automatic retry timing and bounds.

Editor behavior is covered in `crates/dial-ui/src/ui/editor.rs` and composer behavior in `crates/dial-ui/src/ui/composer.rs`; run `cargo test --workspace --lib ui::editor` and `cargo test --workspace --lib ui::composer` from the repository root.
