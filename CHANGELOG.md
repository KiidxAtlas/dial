# Changelog

Notable changes to Dial, grouped by version, following [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Release attribution uses local release-tag trees from `v0.1.4` through `v0.2.6`; dates use the tag's calendar date. Tags establish source contents, not successful publication or live-provider compatibility. Older untagged notes are explicitly marked below. Unreleased describes the current checkout, not an installed release. Later entries supersede earlier defaults and behavior; optional integrations still require their documented prerequisites and approvals.

**Capability guide — current checkout, not first-release attribution.** The entries below track changes rather than repeat every unchanged feature. These guides cover Dial's main capability areas, including features inherited by the earliest available release tag:

- **Models and inference:** hosted and local providers, API-key/subscription authentication, model discovery/downloads, role routing, thinking, fallback and cache controls ([providers](docs/provider-catalog.md), [downloads](docs/model-downloads.md), [routing](docs/model-routing.md), [transport](docs/llm-transport.md)).
- **Coding and verification:** bounded file/search/AST tools, editing grammars and notebooks, Git/jj/GitHub/GitLab workflows, LSP, debugger adapters, checkpoints/undo, focused checks and requirement evidence ([tools](docs/tools.md), [verification](docs/requirement-verification.md)).
- **Execution and access:** foreground/background shell jobs, persistent JavaScript/Python evaluation, web search/fetch, Chromium and native desktop control, approved SSH and added-directory access; platform and sandbox limits apply ([execution/web](docs/execution-and-web.md), [shell](docs/shell.md), [SSH](docs/ssh.md), [directory access](docs/directory-access.md)).
- **Sessions and terminal UI:** streaming conversations, command palette, settings/keymaps/themes, branches/resume/export/portable archives, side conversations, live work dashboard and voice ([terminal](docs/terminal-interface.md), [composer](docs/composer.md), [voice](docs/voice.md)).
- **Delegation and collaboration:** role-scoped workers, isolated copies/pools, peer coordination and encrypted host/guest collaboration ([subagents](docs/subagents.md), [peers](docs/session-coordination.md), [collaboration](docs/collab.md)).
- **Extensibility and clients:** MCP discovery/OAuth/tools/prompts/resources, lifecycle hooks, skill packages, the Rust embedding SDK, print mode, RPC and ACP ([extensions](docs/extensibility.md), [skills](docs/skills.md), [protocols](docs/rpc-and-acp.md)).
- **Memory and improvement:** persistent project/user memory, saved source understanding and change history, explicit local learning, evaluation gates, benchmarks and autoresearch experiments ([memory](docs/memory-and-learning.md), [improvement](docs/improvement.md), [benchmarks](docs/benchmarks.md), [autoresearch/archive](docs/autoresearch-and-archive.md)).
- **Media and investigations:** image generation/editing/search/grounding, documents/audio/data/video, retained citations, research/timelines, offline runtime/HAR/SQLite investigations and approved monitoring ([images](docs/image-generation.md), [vision](docs/model-vision.md), [evidence](docs/evidence-investigation.md), [system investigation](docs/system-investigation.md), [monitoring](docs/application-monitoring.md)).
- **Operations and distribution:** setup/doctor, runtime maintenance, schedules/background services, redacted encrypted sharing, local statistics/optional telemetry, signed release installers and updates ([setup](docs/setup.md), [services](docs/background-services.md), [sharing/statistics](docs/share-stats-telemetry.md), [releases](docs/release-and-install.md)).

## [Unreleased]

### Added

- Companion in Dial Desktop wakes when work changes state, also with spoken replies off: when a job it delegated finishes, fails, stops, stalls, needs you or moves again after being blocked, when another open chat in the project fails, disconnects or needs you, and when a promised check-in comes due. Nearby changes share one update, updates wait for your draft, speech and the current turn, and automatic turns are limited. **Pause background research** turns this off. See [voice](docs/voice.md).
- An application watch that fires now continues its task in Dial Desktop and other interactive RPC clients, as it already did in the terminal. Turn results include `watching: true` while a watch is armed.

## [0.4.16] - 2027-01-01

### Changed

- Model roles have short, direct names, the same in Dial Desktop and the terminal: Main, Small, Task, Companion, Coach, Tester, Memory, Decision, Embedding, Image and Listen. Saved assignments, presets and `model_roles` settings keep working unchanged.
- Dial Desktop conversations are redesigned. Each answer has one work line that shows the plan, the latest note and the current action, then folds to its result, such as **Changed 2 files, 12 tests passed**. The plan lists only steps from the current request. Changed files, **Copy** and **Undo files** sit under the answer; checks, **Review** and **Details** appear on hover or keyboard focus, replacing the plan card, the files summary and the always-visible Turn results. Scrolling and everything that opens now move on one eased motion. A failed answer says what went wrong in plain words above the original error, with **Try again** and **Use another model**; short choices in a question sit side by side. The reading-depth tabs and **Pause display** are removed.

- In Dial Desktop, the conversation no longer moves up and down while a plan is showing and calls start and finish. A question now appears inside the plan step that needs it, and choosing an answer sends it; the work continues in the same plan and records what you answered. If you are reading further up, or the window is short, the question stays above the message box. Screenshots Dial takes for itself no longer appear as results, and **Undo files** stays visible, but unavailable, while Dial works.

- In Dial Desktop, a running plan no longer shifts up and down as calls start, pause and finish, and starting a note while Dial works no longer changes the height of the message box.
- Built-in chat backgrounds in Dial Desktop no longer have a dark column behind the conversation, and keep moving while you type or scroll. Your own images keep the column so text stays readable.
- Dial Desktop animations are faster and share one set of times, so side panels, menus, plan steps and anything that opens or closes move alike. On macOS they now run at the screen's full refresh rate, up to 120 frames a second, instead of about 60. In very short windows the current answer stays in view above the message box.

- Waiting for a background command now shows how far it is: tests passed and failed so far, how long it usually takes and what is running, instead of a job number and a byte count. Counts cover Node test runs and output sent to a log file, and waits for a line of output show progress too.

- Reopened Dial Desktop chats keep each answer's recorded check results and **Undo files**. They were saved but not read back.

- In Dial Desktop conversations, files, folders and web addresses are clickable in plain text and inline code, including `file:line` references and shortened file names. Local images given by absolute path show in the answer, web addresses in your own messages are links, and file names on tool rows open the file. Names such as `main.rs` no longer link to a website.

- Computer use adds standard desktop capabilities across macOS, Windows, and Linux: window management (`win.setBounds`, `win.moveTo`, `win.resize`, `win.minimize`, `win.maximize`, `win.restore`, `win.close`), `desktop.cursorPosition()`, split `mouseDown`/`mouseUp`/`keyDown`/`keyUp`, clipboard-preserving `win.paste(text)`, native on-device screen OCR (`win.ocr()`, `win.findText()` via Apple Vision, Windows Media OCR, and Linux Tesseract), `el.scrollIntoView()`, portable file-dialog `win.selectPath(path)`, image clipboard read/write (`desktop.clipboard.readImage`/`writeImage`), and `desktop.apps.quit` / `desktop.openUrl` / `desktop.openPath`.

- Slow uncounted shell checks now flag the cost of replay. Dial recognizes guarded status comparisons for requested Python packages without mistaking a final success message for a masked failure.

- The web-grounded coding benchmark can use the Exa key saved in Dial without a second environment setup. Trials use Dev isolation and run the independent verifier in an OS sandbox.

- Dial Desktop shows a one-time feedback notice on first load after upgrading to `0.4.16` for existing users (skipping brand-new installs). It does not cover the chat; **Give feedback** opens the form. **Settings → Updates → Send feedback…** also opens it. Submissions go through `https://dial.rootatlas.dev/api/feedback` to the team’s private Discord channel, including any optional contact details, app version and platform.
- Dial Desktop can import shared Identity `.zip` archives from the sidebar **Identities** header or **Settings → Identities**, and export them from the sidebar menu, Identity editor, or **Settings → Identities**. Imported actions keep their saved prompts with automatic triggers disabled until reviewed. [Identities](apps/desktop/docs/identities.md)
- Dial Desktop uses one design standard: the same row actions, buttons, tabs, tags, dialog headers and focus rings on every screen, including Routines, Local models, Boards and Checks. Row actions now look like buttons. **Model library** is titled **Local models** everywhere, matching the Settings menu. Tests block new one-off styles. [Design standard](apps/desktop/docs/design-standard.md)
- The Dial Desktop Browser panel can stop the local servers Dial started, including a local model’s server. Each address shows the program behind it, and addresses from this chat that no longer answer say **Not running**.
- Redesigned the Dial Desktop model picker. Favorites, local models and every provider are listed down the side, one click each, with the providers you use first. The current model and its reasoning level stay at the bottom, and the window keeps its size while you filter. A local model’s engine, files and memory estimate moved into its settings (the gear).
- Dial Desktop setup pages show less at once. **Connectors** keeps Use in chat and the switch on each row, with Test, Block, Sign in, Sign out and Remove under **Manage**. Computer use and the Chrome extension have their own **Computer & Chrome** page, and model profiles moved to **Roles & presets**. **Local models** opens on chat and image models, with embedding models, decision models and inference engines under **More**. A saved key names its provider.
- Dial Desktop settings start with setup. **Home** shows whether a model, connectors, skills and web search are ready, with a button for each. **Models & providers** is one searchable list where each provider offers sign-in, an API key or both. **Updates** sits directly under **Home**. Expert pages move to a folded **Advanced** group; search and existing links still reach every page. Connectors, skills and the model for new chats can be set up before opening a project; `dial rpc --provider-admin` serves the same requests. [Settings](apps/desktop/README.md), [RPC](docs/rpc-and-acp.md)

- Minimal unattended runs emphasize independent checks of each requirement instead of selected request lines. Bash-only profiles omit native editing instructions. Verification feedback distinguishes timeouts from unrecognized output checks.
- Implicit verification skips current passes in mixed batches, recognizes failure-preserving shell diagnostics, and flags conflicting row and aggregate results in structured shell output. [Verification](docs/agent-loop.md)
- Shell background starts identify the launcher PID. Unattended runs flag unmanaged detached launches when job controls are unavailable and avoid a second full timeout on an oversized sleep after handoff. [Background services](docs/background-services.md)
- Unsandboxed Linux container runners can explicitly own cleanup of `setsid` services after unattended verification. [Background services](docs/background-services.md)
- Shell previews retain more complete source listings, verification distinguishes missing Perl modules and possible search misses from assertion failures, and pending verification no longer forces unrelated current builds to rerun. [Agent loop](docs/agent-loop.md)

- Web search supports explicit public dependency versions, Exa passages, implementation and upstream discovery, parallel research and optional private caching. Desktop shows expandable sources. Task-scoped ambient hints, failure recovery and research-to-experiment guidance use existing approval gates. The [web-grounded benchmark](docs/benchmarks.md) is opt-in; live task impact is unmeasured.
- Desktop shows a compact source list under web answers. Section links can preview the original page’s excerpt. **Check claim**, source **Verify** and Browser **Explore** actions send directly without using the composer draft. Selected text still opens for review. Keep results in Types, compare refreshes, or follow sources in Routines.
- Browser can request a descriptive Exa search that excludes the starting page locally. Desktop adds Exa attribution, query-specific refresh comparisons and evidence samples in Follow drafts. Offline benchmark reports compare matched workflows.

- [Compact unattended runs](docs/agent-loop.md) suggest checks for specific task lines and offer an opt-in `efficiency.minimal_unattended` profile. Foreground checks can follow simple server setup without losing credit when their status is preserved. New Python cache directories produce less noise.
- Compact unattended Anthropic requests omit unused specialist definitions until needed. Shorter tool guidance, timing notes and citations for overlapping source views reduce repeated text. [Transport](docs/llm-transport.md) · [Trace measurements](docs/benchmarks.md#reading-a-trial-step-by-step)
- Dial shortens compact unattended prompts, reuses unchanged source views across tools and distinguishes Python write attempts from unexplained changes. Waited verification probes and ambiguous compound failures get more precise handling. [Agent loop](docs/agent-loop.md)
- [Benchmark traces](docs/benchmarks.md#reading-a-trial-step-by-step) report provider request sizes and match automatic check attempts to full journal results by unique ID. Local text reads now accept `raw: true` for unnumbered lines, including batches.
- Web search is easier to set up. Dial Desktop has a **Settings → Web search** page that shows which services searches use and saves a key for Exa, Brave, Tavily, Perplexity, Kagi, Jina, Serper, Firecrawl, Parallel or TinyFish, with no environment variable, restart or open project needed. `dial auth key set` offers the same services, RPC clients get them in `auth_providers.search_keys`, the **Search provider** setting lists every provider, and a missing key now says where to add one.
- Dial's built-in prompt is shorter, and seven working habits are now separate switches under Settings → Model → Working habits (`[habits]`): regression tests, docs, comments, exhaustive checks, data checks, progress updates and cited evidence. Regression tests with each bug fix are now off by default; Dial still adds tests when you ask or the project keeps them. Effects on task quality and cost are unmeasured. [Agent loop](docs/agent-loop.md#working-habits)
- Companion now talks like a cofounder: it draws out rough ideas before planning them, disagrees once with reasons, brings back why you started when a choice drifts from it, and saves the reason along with a decision. Selected Identities keep their own voice. [Voice](docs/voice.md)

### Added

- Computer use now supports Set-of-Mark annotated screenshots (`win.screenshot({annotate: true})` / `win.observe({annotate: true})`) with content-prioritized selection, badge collision avoidance, and visual contrast-region fallback (`v1`..`vN`) on sparse-AX/canvas apps; native single-lease `win.batch(steps, {takeover?, stopOnDialog?})` across macOS, Windows, and Linux X11 to eliminate per-step focus flicker; change-aware `win.waitUntil({ax?, axGone?, text?, changed?, settled?, dialog?})` backed by zero-PNG-encode `captureDiff` and `screenshot({skipUnchanged: true})`; smart web/native `el.fill(text, {takeover?, submit?})` and `el.activate()` click fallback for non-`AXPress` web links; `win.dialogs()` for discovering same-process sheets and modal dialogs; and an opt-in cross-platform live GUI test harness (`crates/dial-computer/tests/live_gui_harness.rs`).

### Fixed

- Dial Desktop release builds compile the bundled FFmpeg and ffprobe on Windows x64 and Arm64. This build failure delayed Desktop 0.4.16; the 0.4.16 CLI was not affected. Pull requests that change the media build now run it on both.

- Selected text in a Dial Desktop chat stays in place when a turn ends or the prompt box gets shorter.

- On macOS and Linux, a command stopped by its time limit or by cancellation no longer leaves programs started through `timeout` running and using CPU. [Shell](docs/shell.md)
- Hardened computer use across macOS, Windows, and Linux and the desktop JS worker: foreground takeover and background focus guards now handle windowless frontmost states without failing focus restoration (macOS and Windows); window enumeration filters transparent, system-layer, and untitled auxiliary sibling windows (macOS and Windows) and no longer requires macOS Screen Recording for AX-only inspection; foreground interruption applies a pointer movement deadzone on macOS, Windows, and Linux X11 so tiny trackpad jitter does not cancel actions; macOS `ScreenCaptureKit` retries transient capture failures after refreshing shareable content; background keyboard refusals avoid spurious key-release errors; and the JS worker proxies all `El` methods on `ref()`, accepts 3-argument `scroll(point, delta, options)`, guards against unhandled promise crashes, and trims oldest inline screenshots when needed to stay under the 12 MB IPC frame limit.
- Long thinking on native Anthropic routes no longer ends after five minutes with "reached the idle limit". Thinking updates without text now keep the reply open like `ping` events, for up to 10 minutes after the last real progress. [Transport](docs/llm-transport.md#remote-idle-limits-and-prompt-cache-keys)
- Unattended runs also skip the end-of-turn result review when the independent recount is written as a shell function, or when it reads whitespace fields and the code that produced the result split text only into lines or at a visible separator. [Verification](docs/requirement-verification.md#result-review)
- The built-in shell no longer hangs when a loop, group or function writes more than a pipe holds to the next command (`for f in *.log; do cat "$f"; done | grep -c x`). Its bundled commands can now read process substitutions, so `diff <(sort a) b` works instead of reporting a missing `/dev/fd/63`. [Shell](docs/shell.md)
- Unattended runs no longer spend a request, or end "Incomplete", because a check that followed a failure passed in an unusual form (`diff a b; rm tmp`, `pytest | tail -5`). If such a check prints its failures and the output shows none, Dial finishes and discloses that the pass was not counted. Checks that fail silently or discard their status still block. [Verification](docs/requirement-verification.md)
- Unattended runs now skip the end-of-turn result review for recounts it used to miss: Python that splits on spaces, `awk` that compares a whole field with fixed values, and shell loops that look up each computed row with `grep -x`. [Verification](docs/requirement-verification.md#result-review)
- A shell check that records mismatches (`diff a b || fail=1`) and ends with `[ $fail = 0 ]` or `exit $fail` now counts, as does one that picks a value with `[ … ] && name=value`. A flag that is reset, set in a subshell or ignored at the end is still refused.
- A check that saves its status, prints a message that depends on it and exits with it (`diff a b; rc=$?; [ $rc -eq 0 ] && echo MATCH; exit $rc`) now counts, as does a final comparison after a loop that selects files with `[[ … ]]`. [Verification](docs/requirement-verification.md)
- `efficiency.compact_requests` is now on by default (shorter tool descriptions and 4 KiB hosted shell previews), `verification.result_review` is now off by default, and batch-thresholded pressure pruning now also reclaims large inline read-only observations without a saved artifact. [Agent loop](docs/agent-loop.md) · [Verification](docs/requirement-verification.md#result-review)
- Shell checks that save a script and then run it, or that use `[[ … ]]` while capturing values, are no longer refused as passing checks. If Dial cannot parse a check that exited 0, it says so without asking for a rerun, and an earlier failure no longer blocks completion. Unattended runs also skip the extra result review after an independent recount with `awk` or inline Python, not only `grep`. [Verification](docs/requirement-verification.md#result-review)
- Compact hosted requests again default to 16 KiB previews for successful shell commands that print files or diffs when the full output is saved. Explicit output selections and preview budgets still take precedence. [Agent loop](docs/agent-loop.md)
- A shell check may now use `!` before one plain `grep`, `rg`, `git grep` or `test`, so asserting that text is absent no longer costs a second attempt. Unattended runs skip the end-of-turn result review when a passing `grep` check already recomputed the saved result with different patterns. [Verification](docs/requirement-verification.md#result-review)
- Models receive shorter tool results and startup text. A successful edit no longer repeats a block the model just sent (clients still get the full diff), `hashline` results omit the source digest from the model's copy, the workspace layout is limited to 1,000 bytes with hidden folders last, and unloaded tool operations are listed by group. Effects on task quality and total token use are unmeasured. [Tools](docs/tools.md#editing-grammars-and-safety)
- A syntax error in a helper script such as `check_run.py` no longer counts as a failure of a changed file whose name it contains (`run.py`), which could end finished work as incomplete. A check that saves its status, cleans up and exits with it (`check; rc=$?; rm tmp; exit $rc`) now counts as a check.
- An edit header that repeats or omits leading directories (`app/app/x.py` for `app/x.py`) now resolves when its tag identifies one previously read file. On macOS and Linux, an edit that fails in a missing directory no longer blocks edits to other files in the same reply. The prompt also says how to write paths when a project contains a directory with its own name. [Agent loop](docs/agent-loop.md)
- Ordinary unattended shell commands without a requested timeout now yield to job control after 60 seconds by default. Long scripts no longer repeat in the handoff notice. [Shell](docs/shell.md)
- Eval now tells the model when Python is bundled and lacks project packages. [Runtime selection](docs/release-and-install.md)
- Dial shortens long lead-ins to command errors in model context and keeps new timings on repeated observations. [Agent loop](docs/agent-loop.md)
- Dial distinguishes negative probes from failed checks in [trial traces](docs/benchmarks.md), favors targeted lookups and pages broad single-file text reads in [compact mode](docs/agent-loop.md).
- Unlimited unattended waits on automatically backgrounded commands check in after 60 seconds and suggest a smaller check. Built-in Eval guidance is shorter for everyone, and the prompt asks for checks that finish in seconds. [Background services](docs/background-services.md#long-waits)
- Unattended runs with `efficiency.compact_requests` start with six tools and load the rest on demand. Effects on task quality and cost are unmeasured. [Agent loop](docs/agent-loop.md)
- Compact unattended prompts favor short representative checks and group discovery. Timed unattended waits skip routine check-ins, clipped multi-file shell listings share preview space, and benchmark reports distinguish model calls from automatic checks.
- `dial rpc` and `--output-format stream-json` now report the end-of-turn result review as a `result_review` event with its request, reasoning, reply and usage. Previously only its token count was visible. [Print mode](docs/rpc-and-acp.md#print-mode-and-session-automation)
- `efficiency.compact_requests` (on by default) shortens tool descriptions and retained hosted shell previews. Repeated search deltas reuse the full page and Anthropic cache markers retain the previous request boundary across tool exchanges. Cross-agent reports separate generated bytes from reported tokens. Live quality, token and cost effects are unmeasured. [Agent loop](docs/agent-loop.md) · [Benchmarks](docs/benchmarks.md#comparing-with-other-agent-clis)
- Dial now asks for shorter replies, fewer routine updates and concise tool calls without changing reasoning effort or verification requirements. [Agent loop](docs/agent-loop.md#response-length-and-progress)
- Providers: when quota waits are enabled, an earlier quota reset no longer overrides a longer `Retry-After` delay.
- Desktop release builds include FFmpeg and ffprobe. Missing recording tools and recognized setup hints now offer setup above the chat input, without a trip to Settings. [Setup](docs/setup.md)
- Dial’s MLX vision loader now recognizes Qwen4 MoE checkpoints and their image processor. Unsupported MLX architectures now include recovery instructions. Desktop puts Get models in the picker header and groups providers by chat readiness instead of showing a permanent sidebar.
- Desktop separates downloaded models from discovery and can prepare a download for the current chat. Failed managed loads preserve the previous selection. MLX setup and updates restore the previous environment on installation or import failure.
- Images read from an added or read-only directory now reach the model instead of failing with "image resolves outside the project: prefix not found". When an image cannot be attached, the model is told it has not seen it.
- Verification no longer credits a failing check launched through `env` when later shell steps hide its exit status. A directory test target runs every test found or is refused, and a selected Node test must be shown to have run.
- Edit and write receipts describe the text finally saved, including after format-on-write. Exact artifact copies are not reformatted, and a write that only sets `executable` now takes effect. `replace_all` no longer rescans the file for every match.
- Search and read: directory pages always advance, artifact and SSH searches honor `output` modes with one fetch, and edits are authorized only for search rows actually delivered. Multi-file reads report files opened separately from complete coverage.
- Tool calls recovered from model text use only the final group of calls and convert arguments by their schema. Streaming keeps malformed argument types so validation can report them.
- A background Eval job keeps its error status and runtime state. Exact built-in tool lookups no longer wait for MCP servers to connect. [Tools](docs/tools.md)
- Native Git/jj calls refuse `path` with `paths`, and filters or commit scopes the selected tool would have ignored. Shell options this host cannot run are no longer offered. [Shell](docs/shell.md)
- Tool results repeat less revision and coverage metadata, and parameter descriptions state which options conflict.
- Plan updates honor `match` instead of closing the active step, and closing a step no longer renumbers the plan, so several updates sent together reach the intended steps. [Agent loop](docs/agent-loop.md)

## [0.4.15] - 2026-12-29

### Changed

- Desktop: the Boards panel gives each plugged-in board one line at the top, with one button for the next step and one menu for the rest. The selected board is drawn straight away with each pin’s functions beside it, its wires on it and its latest output below; wiring cards in the chat use the same drawing. **Board**, **Console** and **Code** replace the older tabs and the Advanced step. A board you just plugged in, or used last, is selected for you; an unrecognised one offers its likely types as buttons.
- Desktop: Boards adds the Pimoroni Tiny 2040 and ESP32-CAM pinouts, and draws a board that is wired through another one with the wires between them.
- Desktop: Boards draws 26 boards with every pin in its real place, up from 4, including common ESP32, ESP8266, XIAO, Arduino and STM32 boards. **Show** also wires 39 parts to the chosen board’s own pins: OLED and colour displays, sensors, motors, sound, storage and radios. It marks where a resistor divider or level shifter is needed.
- Desktop: the serial console explains a silent board, a likely wrong baud rate, an ESP chip in flashing mode and power loss, and adds **Find**, copying and line times. A busy port now says what to close.

### Fixed

- Desktop keeps animated chat backgrounds moving on battery power when Motion is enabled, while respecting system Reduce Motion.

## [0.4.14] - 2026-12-28

### Added

- Desktop: restored the **+** button to the right of the folder icon in the **Chats** heading.
- Desktop: read long answers at three levels of detail, pause incoming text without stopping generation, and jump between related requests in Find.
- `/help` names the matching `dial` command for every slash command that shares a name with one, such as `/search` and `dial sessions search`.
- A failed hook names its event and command, and `/hooks` shows which config file defines each hook. `/evidence` separates stale check results from unknown ones.
- The terminal model picker says what a local model still needs and lists it after usable ones. Models that cannot chat on this computer come after those and say why. The five most recently used models that are ready to chat follow favorites. In Desktop, `/update` opens Updates and checks for a new version, even when the engine has stopped; `/update VERSION` still runs in the terminal. `dial doctor --json` and the `doctor` RPC report the setup status name that the terminal and Desktop show. A remapped Cancel key now works across terminal panels.
- Status and action words agree across Dial: work is Running, Done, Failed or Stopped, and **Stop**, **Remove** and **Delete** each mean one thing. Replacing your commit message with an AI one and forgetting saved browser tabs offer **Undo** instead of asking first.
- Desktop runs `/image generate`, `/image gif` and `/image edit` in the chat where you type them, with progress and **Stop**. Activity shows a running terminal job's screen and can send input to jobs with a terminal or an open stdin pipe. RPC clients get `generate_image` and `send_job_input`.
- Desktop runs `/debug dump`, `/debug transcript` and `/debug memory` in the open chat, and an expanded background job says it has no time limit. `/memory diagnose` reports status when memory is off or uses saved project facts, instead of failing or searching for the word.
- Quitting Desktop while a turn waits for the model no longer puts the prompt you already sent back in the prompt box. RPC clients get a `prompt_recorded` event once a prompt is saved in the session.
- Desktop and RPC checks keep unknown freshness separate from stale, and chat path comparisons mark reused check results.
- Desktop runs `/loop` in a chat. Its limit, next step and **Stop loop** stay above the prompt box; queued follow-ups and unsent drafts go before the next run.
- `dial doctor` and Desktop's Health & setup list the debuggers for the languages found in the project, each ready or with one next step. `dial doctor --report` prints the same redacted report as `/debug report`.
- Built-in terminal themes keep text readable on panels, message bands and code blocks. Desktop's image, training, computer use, Chrome extension and local engine settings say whether they save everywhere or for this project.
- Connector tests list the tool IDs offered by the server. Web search distinguishes answers without sources from empty results and identifies each failed page by result number and URL.
- Print mode reports the effective approval mode on text stderr and in JSON results. Desktop keeps expanded reasoning visible across tool calls, identifies searches with exclusions and shows worker isolation and recorded costs in Activity.
- Memory: Desktop shows fact sources and revisions, supports corrections from semantic search results and uses `/memory save-global` for Everywhere. Provenance facts point to chat for corrections.
- Terminal: Shortcuts wraps conflict and key support warnings, and Escape exits key recording first. Desktop keeps model download controls available in the chat picker after Settings closes.
- Desktop groups Settings by the same eleven purposes as the terminal. Find Usage under Providers and Health under Updates, or search for either by name. Unavailable slash commands stay in the draft for correction.
- Chat modes shows whether the selected provider accepts Fast and Slow requests. You can still turn off a saved preference after switching providers.
- Desktop: typing `/fast`, `/slow`, `/extended-context` or `/drafter` now toggles the preference just like selecting it. Use `status` to inspect it without changing it. Extra arguments no longer trigger a write.
- Desktop and RPC can list MCP resources, prompts and notification capabilities and fetch a prompt for review after confirmation.
- `/relay` now controls Desktop’s own collaboration relay rather than starting a separate terminal. `/image settings` opens Image generation in Desktop.
- Desktop shows which semantic facts were recalled, their rank and matching terms. Project understanding distinguishes an uncited file from unused code.
- Desktop separates reused checks from fresh passes. Running chats now page separately from recent history.
- Terminal history search keeps the selected result when clearing a filter and accepts Enter alongside custom confirmation keys. Status colors have stronger contrast.
- Desktop settings show more device defaults and individual resets. The command palette uses the same available chat actions as the title menu.
- Workers waiting for a decision show the tool-call ID and role limits. Job output is withheld when Dial cannot confirm that it belongs to the listed process.
- Desktop handles lost guest video, ambiguous boards and terminal closure more explicitly. Broken transcript media can be retried and incomplete interactive examples show progress.
- Type history hides obsolete restore actions after a conflict. Companion protects unsent drafts during chat switches.
- Claude Auto billing shows the expected route or an unknown state. Shell reload clears obsolete imports for new processes on macOS and Linux.
- Desktop’s chat Inbox groups waiting, failed and completed chats. MCP confirmations expire when you change projects, chats or engines, and a scheduled settings reload is no longer reported as already applied.
- Desktop: `/context` compares cleanup options, `/share` separates local copies from uploads, and `/workers` and `/agents` share a list. Worker actions stay with their original chat and engine. Loaded project videos can open in the system player or be saved from the transcript.
- Desktop: slash suggestions show when mode and worker commands take effect. Permission rules show familiar approval actions alongside the exact engine IDs.
- Desktop: tool rows flag incomplete searches and partial file reads without marking the call as failed.
- Desktop: clearer model readiness, saved billing and training prerequisites, voice routing and experimental settings. Conflicting file saves reopen draft recovery and reconnecting a board clears the previous console. Windows installers explain skipped components and next steps.
- Desktop: a menu bar icon on macOS and a notification area icon on Windows open Dial, start a chat, open
  Settings or quit.
- Desktop: `dial://open?path=…` opens a project and `dial://prompt?text=…` adds text to your message. Dial
  always asks first, and a link never sends a message.
- Experimental `experimental.horizon_kv` setting (off by default) to attach HorizonKV (`horizonkv.attach`)
  to Dial's local Apple Silicon MLX-LM server for NVMe KV-cache offloading, with an `hkv` status indicator
  next to the model name and a one-click `horizon-kv` setup/install workflow in Settings (and `/setup horizon-kv yes`).
- Desktop computer use: cross-OS physical mouse/keyboard foreground interruption (`CancelReason::UserInput`)
  on Windows (`WH_MOUSE_LL`/`WH_KEYBOARD_LL`) and Linux X11 (XI2 raw pointer/key events), matching macOS.
- Desktop computer use: pluggable System 1 local UI loop (`UiWorldModel`, `System1Runner`, baseline
  `AxHeuristicWorldModel`), full-duplex mid-flight `SteeringChannel`, opt-in private `TrajectoryRecorder`
  (`DIAL_COMPUTER_TRAJECTORY_DIR`), and a click-through Desktop overlay HUD (`overlay.html`) for target
  highlights, agent cursor, risk pause prompts, and Tutor Mode pointer beacons.
- `dial man` prints the manual page. [Scripting](docs/scripting.md)
- `--color`, `--quiet`, `--verbose` and `--no-pager` work with every `dial` command, and more commands
  that only read accept `--json`. A failed `--json` command prints `{"error": "…"}`.
  [Scripting](docs/scripting.md)
- Themes `high-contrast` and `high-contrast-light` keep text at a contrast of 7:1 or better.
  [Settings](docs/terminal-settings.md#easier-to-read)
- `--dry-run` on `dial schedule remove`, `skills remove`, `auth logout` and `config reset` shows what would go.
- When `dial -p` stops because a model, API key or sign-in is missing, a terminal offers to set it up. The error names the endpoint that needs the key.
- In a terminal, `dial` offers to sign in, save a key or choose a model when that is why a command failed.
- Terminal: `?` in an empty, idle composer opens the shortcuts list. [Shortcuts](docs/terminal-shortcuts.md)

### Changed

- Turn review, the side pane and the worker inspector say "tool results" and "not recorded" instead of "receipt".
- Terminal: Enter during a turn now steers the current task, as in Desktop. Set `ui.busy_send` to `choose` to be asked each time. [Turns](docs/terminal-turns.md)
- Setup without Homebrew can install a pinned Ollama on glibc Linux and Windows x64, and FFmpeg on Windows Arm64. [Setup](docs/setup.md)
- Desktop: the launch check now reports setup, webview and prompt timings separately and detects an editable prompt without polling.
- Desktop: `/status` and `/dirs list` distinguish read-only folders granted at launch from writable folders saved with the chat.
- Desktop: `/learn` and `/improve` open Learning, `/marketplace` opens Extensions, and `/debug report` shows the engine’s redacted diagnostics. Terminal-only MCP requests explain where to run them.
- `/evidence` uses plainer wording, and `/evidence compare` shows the changed lines and citations instead of a JSON record. The `evidence_compare` RPC text changes the same way. [Evidence](docs/evidence-investigation.md)
- Saved evidence from checks, documents, images, data and logs leads with a plainer one-line claim.
- Turn reports, the tool evidence view, notices and Desktop turn results say "saved" or "tool results" instead of "retained", and still warn against repeating uncertain work.
- Desktop: `/weights` opens in the Terminal panel. `/weights promote` and `/weights revert` are refused there, because they would switch only that terminal session's model.
- RPC command discovery now points `/mcp` to the read-only server list instead of sign-in.
- Desktop: queued engine restarts can be cancelled independently per chat. Quote prompts from the keyboard, fit or save images, and retain media choices when restoring a draft.
- Desktop: staged commits strip Git comment lines as in the terminal. The overlay listens to engine updates without exposing unused controls to webviews.
- Desktop: distinguish Git and checkpoint comparisons, show blocked and skipped plan steps, pause console scrolling to read board output, and open board and VM setup guides in place.
- Terminal: keep approval mode visible on narrow welcome screens and explain how to leave a watch without stopping its session.
- Desktop: separate **Review with AI** from staged commit confirmation, retry failed file reads,
  and navigate pasted text and file mentions by keyboard. Conversation and workspace landmarks
  now have distinct names. Fast mode recognizes explicit priority and ultrafast tiers.
- Terminal: `/cost`, `/usage` and `/stats` open one **Usage** panel on the matching tab. [Commands](docs/terminal-commands.md)
- Terminal: `/setup` is the place to start; `/doctor` now only checks that the model, sign-in and tools work.
  [Setup](docs/setup.md)
- Terminal: in panels, function keys always need `Shift`, even after a global shortcut is rebound. First-launch
  guidance is now choose a model, choose approvals, type a request.
- Desktop: Welcome checks the engine by itself, then leads to one next step, and can create a small sample
  project to try Dial on. [Desktop](apps/desktop/README.md)
- Desktop: the model picker shows provider names as their makers write them, keeps raw model IDs out of the way
  until you search for them, and lists models that need setup last.
- Desktop: missing macOS permissions for computer use say why Dial needs them and open the right settings pane.
- Desktop: when Kokoro is unavailable, Health & setup offers supported Piper voices directly.
- Desktop: the palette prioritizes Stop over Companion reset and shares chat action availability with the menus. Sidebar search separates chat titles from messages.
- Desktop: failed loads in Settings say what went wrong and offer **Try again**; empty lists say what to do next.
  Removing a hook, check or SSH host can be undone, and a relay whose port is taken offers the next one.
- Desktop: selected controls keep readable text in every colour theme, and Reduce Motion no longer leaves
  colours lagging behind.
- Desktop: **LoRA training** shows the latest evaluation scores and can roll back to the previous version.
  RPC `training_action` adds `rollback`. [Training](docs/improvement.md)
- Desktop: engine, embedding and capability setups show the same progress row with **Cancel**, and every
  Model library list says **Downloaded** the same way. [Setup](docs/setup.md)
- Terminal: `/handoff` and `/shake` now show the same preview and confirmation as `/compact`.
  `/help context-cleanup`, `branching`, `sharing` and `worker-commands` compare commands that sound alike.
- Desktop: moving several chats to Recently Deleted and removing an extra folder no longer ask first; both
  offer **Undo**.
- Desktop: model tuning and Anthropic billing say **Everywhere** for the shared scope, as Settings does.
- Desktop: importing settings lists the accounts to connect again and marks programs missing on this computer.
- `/debug report` prints a redacted report for bug reports. RPC serves it as `diagnostic_report`, and Desktop's **Copy diagnostics** includes it.
- Settings say that `experimental.*` options are experiments whose benefit has not been measured.
- Desktop: after a runtime update, the engine restart can wait for the running turn, as in Settings.
- Desktop: usage and `/cost` mark spend as partial, unknown or not billed per request instead of showing `$0.00`.
- Desktop: local model errors now say whether memory, context, loading or the server failed, with matching fixes.
- `dial <command>` output shares one layout: tables and text fit the terminal, results go to stdout, and
  hints and errors go to stderr.
- Resuming a session lists its unfinished goal, the jobs that kept running outside it, and the jobs that
  stopped and are not restarted. A session open in another Dial process now offers a copy or `dial attach`;
  Desktop can duplicate one too. [Sessions](docs/terminal-sessions.md)
- `/loop status` shows the limit and next step, `/loop stop` ends the loop, and both work during a turn.
  `/loop` with new arguments replaces a running loop. `/schedule` says whether a scheduler is running.
- Opening Dial in a clean Git repository no longer adds an untracked `.tmp` folder to `git status`.
- The `/` menu is shorter and now offers `/activity` (workers, processes and the queue) and `/share`. `/skills`,
  `/rename` and `/fork` no longer show until you start typing them. Commands you ran this session come first.
- `dial sessions show`, `resume`, `delete` and `pack` offer a list when you leave out the session, and
  `dial sessions` shows each session's model when there is room.
- `/config`, `/auth` and `/ps` open settings, accounts and processes, matching the shell commands.
- Every `dial` confirmation now asks `[y/N]` and accepts `y`, and `dial auth logout` accepts `--yes`.
- `dial config list --changed` leaves out values Dial works out itself.
- `dial update` links to the release notes of the version it installed.
- Terminal: the Git status notice is written in words and folds with other routine details, and notices
  about waiting for background work are shorter.
- The start screen shows how many files have changed, offers a starter that suits a clean project, and
  uses a smaller logo once you have three recent sessions. [Composer](docs/terminal-composer.md)
- Faster starts: Dial scans the project while the model request is under way instead of before it (tools
  that change files still wait for the scan), and later turns no longer wait for Git status. Semantic
  memory search can delay a turn by at most 2 seconds, down from 5.
- Typing a message reopens an expired connection to a hosted model. OpenAI API keys now use the same
  persistent connection as ChatGPT Codex, with HTTP when it is refused; set `codex_websocket = false` to
  turn it off. [Transport](docs/llm-transport.md)
- Terminal: the first words of an answer appear at once, streaming is smoother, and a running tool shows
  its elapsed time after 3 seconds.
- Desktop: **Security scans** (command palette or `/security`) starts, stops and reads security scans, opens
  the file behind a finding and records your decision. Reports now lead with the most severe findings and
  keep the list of files a scan did not review. RPC adds `security_scan`, `security_report` and
  `security_disposition`. [RPC](docs/rpc-and-acp.md)
- Desktop: `/code-history` results show the change, prompt and time, and open the diff or the chat that made it.
- `/wt create` puts the worktree beside the repository; it used `~/.dial/wt`, where Dial then refused to
  open it. Pull and merge request checkouts do the same. `/move` now refuses such a folder too. Desktop creates, opens and removes worktrees itself; RPC
  adds `create_worktree` and `remove_worktree`. [Worktrees](docs/session-coordination.md)
- Desktop commits now follow `git.bypass_hooks`, like `/git`, `/commit` and `dial commit`.
- `/evidence` leads with each claim, then its source, limits and citation, instead of storage records.
  Desktop lists recorded checks with their result and an **Open log** action, and opens checks whose
  names contain spaces. [Evidence](docs/evidence-investigation.md)
- `/checks` suggests the test, lint and type-check commands a project declares, and can now edit and
  test a check. RPC adds `edit_check`, `list_checks.suggested` and `run_shell` `timeout_secs`.
  [Everyday use](docs/everyday.md#review)
- Check results separate passed, failed, stale, reused, not run and unknown. A check that timed out, was
  cancelled or could not run is now unknown in Desktop instead of a failure or regression, and the
  terminal uses the same words. [Turns](docs/terminal-turns.md)
- Undo names the files it will restore or delete, and known later edits it would discard, before you
  choose it in the terminal chooser or confirm it in Desktop. RPC: `undo_preview`. [Turns](docs/terminal-turns.md)
- `Ctrl+B` in the terminal, or the button on a running command in Desktop, moves the command to the
  background without cancelling it. RPC: `background_command`. [Turns](docs/terminal-turns.md)
- An empty input can offer the next prompt, based on the last turn, the plan and Git status. Dial never
  sends it for you. RPC: `suggest_prompt`; setting: `ui.prompt_suggestions`. [Composer](docs/composer.md)
- `/queue send N` in the terminal and **Send now** in Desktop pass a queued message to the running turn.
- Terminal: `Ctrl+S` sets the draft aside and brings it back.
- The turn report shows how long the first request, first output and first text took.
- Desktop: choose Claude subscription or Anthropic API billing in the model picker without
  removing either credential. [Providers](docs/provider-catalog.md)
- Text search for a function, type or constant name now also shows where it is declared and which files
  use it, when the matches listed do not already show that.
- Subagents that work in the project folder now get the same notes as the main agent about code affected
  by their edits. Subagents in isolated copies do not.
- Sessions and subagent transcripts record whether each of those notes reached the model.
- `dial understanding` and `/understanding` show how many of the project's files are indexed and the size
  of the symbol index. `project_understanding` returns them as `source_files` and `symbol_index`.
- `/jobs` now opens background processes, matching the `jobs` tool and `list_jobs`. It used to open
  workers; use `/workers` for those. [Subagents](docs/subagents.md)
- Commands are grouped by what they do in help and the palette: `/worker` is under Tasks, `/evidence`
  under Changes, `/label` and `/pack` under Sessions, `/peers` under Tools and `/changelog` under Upkeep.
- `dial --help` now says that the sandbox is off by default, and that `--yolo` and
  `--approval-mode yolo` mean Full auto, not the riskier `--approval yolo`.
- Desktop: **Settings → Providers** adds, edits, tests and removes custom endpoints without an open
  project. Saving a new remote endpoint asks for its key, and the environment variable field is under
  **Advanced**. [Desktop](apps/desktop/README.md)
- Installers end by listing what was installed, what was skipped and why, and what to do next. The
  CLI-only `install.sh` and `install.ps1` now say how to get Dial Desktop.
- Desktop: after signing in or saving a key, **Settings → Providers** offers a ready model from that
  provider. After switching accounts it offers **Reconnect now** for the open chat.
- Desktop: **Settings → Health & setup → Shell environment → Reload** reads PATH and API keys from your
  shell profile again and restarts the current chat's engine, so you no longer have to reopen Desktop
  after editing the profile (macOS and Linux). [Desktop](apps/desktop/README.md)
- Setup, `/doctor` and Desktop Health list capabilities this computer cannot run under "Not available on
  this computer" instead of suggesting setup. `doctor` reports them with `supported: false`.
  [Setup](docs/setup.md)
- `/setup <id> use <path>` runs a local model server you already have, such as your own llama.cpp build,
  in every project; `use default` stops using it. The shell form is `dial doctor --fix <id> --use <path>`
  or `--use-default`, and the RPC method is `use_executable`. The server's
  `DIAL_*` variable still takes precedence. [Setup](docs/setup.md)
- `dial -p --output-format stream-json` reports the approval mode in its first event.
  [Print mode](docs/rpc-and-acp.md#print-mode-and-session-automation)
- Terminal `/review` results are headed **AI review**, and `/review files` results **File review**, so a model's
  report is not mistaken for a kept or reverted file.
- Desktop's capture privacy button names what is in use and now includes Live screen sharing, from this
  window or another.
- Skipping a question in Desktop lets Dial continue without an answer; it used to stop the turn. The
  terminal question dialog has the same choice on `s`, and RPC clients can send `kind: "skip"`.
  [Questions](docs/agent-loop.md#human-questions-and-investigation-checkpoints)
- Renaming a saved chat no longer sometimes reports it as open in another process just after it closed.
- Deleting or moving a chat right after it closed no longer sometimes fails because it still looks open,
  and a finished improvement operation no longer briefly blocks the next one. Both now release their
  file lock explicitly instead of waiting for processes being started to let go of it.
- Ollama setup no longer needs Homebrew on macOS or Windows on Arm: Dial can download a pinned,
  checksum-verified copy after you review the plan. Linux and Windows x64 still link to Ollama's
  installer. [Setup](docs/setup.md)
- Approval modes have the same names everywhere: Desktop's "Auto-edit" is now "Edit freely". A Desktop chat
  in YOLO shows that mode and can switch out of it, and the terminal home screen explains and warns about YOLO.
- `/permissions` and Desktop show whether each rule is saved in the project or only for this session, and
  removing a saved rule from one session says that the project still holds it. `/dirs` and Desktop show each
  extra folder's access and lifetime, including `--read-only-dir` folders.
- FFmpeg setup no longer needs Homebrew on macOS, Linux or Windows x64: Dial can download pinned,
  checksum-verified `ffmpeg` and `ffprobe` builds together after you review the plan. Video and audio
  reads, browser recording and Desktop attachments use them. [Setup](docs/setup.md)
- Desktop: reviewing several setups at once now says how many others need a manual step and are not included.
- Desktop: after installing its own engine, Dial offers to add the `dial` command to your terminal and shows
  any line it would add to your shell profile. [Desktop](apps/desktop/README.md)
- Desktop: "Manual step needed" rows in Health now open the instructions page, copy the command, or copy
  the instructions.
- Desktop Boards: describe what you want to make and Dial drafts the whole request, from parts and wiring to
  checked firmware. The project runs in the chat: wiring is drawn one wire at a time, a button
  tells Dial to carry on, and the upload's card shows live readings or the crash. The Boards panel shows the
  same project, with the console, pins, code and capture under Advanced.
- Desktop Boards: a crash in the console now shows what went wrong and links to the source lines, looked up
  in the firmware you built. Dial can upload and then check that the board prints an expected text, read
  files and scan I²C on Python boards, look up safe pins, and check wiring before drawing it.
  The panel now keeps one bar for the board, folds the device list and details under it, and gives the
  console and editor the remaining height. A finished upload returns to the console.
- Desktop: opening a side panel in a narrow window no longer shifts the whole window sideways.
  [Desktop](apps/desktop/README.md)
- Language servers installed with npm no longer need npm on `PATH`. Dial uses its own Node.js, setting it
  up first if needed. [Setup](docs/setup.md)
- Desktop: tool calls, chats and Companion work that someone ended now all say "Stopped", as the terminal
  does, instead of "Cancelled" or "Aborted". [Desktop](apps/desktop/README.md)
- Desktop: a slash command that cannot run right now stays in the menu, dimmed, with the reason and what
  to do next, instead of disappearing. [Desktop](apps/desktop/README.md)
- `/settings`: a changed setting now names its built-in default and says what `Delete` resets it to.
  [Settings](docs/terminal-settings.md)
- Desktop: `/skills disable` turns a skill off at once, like the switch in Settings. Install, update,
  import and remove still ask. [Desktop](apps/desktop/README.md)
- `/queue up N` and `/queue down N` reorder queued messages in the terminal, as Desktop already could.
  [Turns](docs/terminal-turns.md)
- `/hotkeys`: while you edit a shortcut, the panel shows which action already uses that key, before you
  save, and warns when your terminal may not be able to send it. [Shortcuts](docs/terminal-shortcuts.md)
- 20 built-in terminal themes have adjusted status, diff or selection colours, so that text stays
  readable, including on the selected row. [Settings](docs/terminal-settings.md)
- Commands that sound alike now say how they differ: `/compact`, `/handoff`, `/shake` and `/fresh`;
  `/fork` and `/branch`; `/export` and `/pack`; `/learn` and `/improve`. Related commands are listed
  together, and the retired `/laya` is hidden from menus but still runs.
  [Commands](docs/terminal-commands.md)
- When Dial hands the terminal to your editor, a sign-in or the shell (Ctrl+Z), it now leaves a line
  saying how to return. [Terminal shell](docs/terminal-shell.md)
- Terminal panels name your own key for closing or cancelling if you changed it, and the worker search
  box now accepts it. [Shortcuts](docs/terminal-shortcuts.md)
- An empty `/watch` feed says which session it follows and that closing it stops nothing.
  [Side pane](docs/terminal-integration.md)
- `dial doctor --fix`: `Ctrl+C` now asks a running setup to cancel; pressing it again quits at once.
  [Setup](docs/setup.md)
- Desktop: Settings › Providers & accounts lists connected providers first and has one **Add provider**
  button. Its **Local server** choice finds a running Ollama or LM Studio. Settings › Local models
  recommends one model that fits this computer, with one-step setup. [Desktop](apps/desktop/README.md)

### Fixed

- Desktop Settings: Appearance, Notifications and Voice open directly under Interface, removing the extra Appearance tab.
- Desktop Settings: the page list snaps to whole buttons in narrow windows so labels and keyboard focus stay visible.
- Desktop Settings: Tab now stops once per group of choices. Arrow keys move between options, including theme and background tiles.
- Desktop: switching date ranges in Usage & stats no longer reloads provider limits or lets a late response replace the selected range’s totals.
- Desktop: conversation text no longer jumps under a selection when a turn ends.
- Desktop text stays readable over your own background image in the empty and open chat, in every palette.
- Workers save their whole conversation again, including the assignment and tool results. In 0.4.13
  only the last reply was kept, so `--restore`, worker resume and the worker viewer lost the rest.
- Baseten Chat Completions profiles can now select `max` when explicitly declared by the model profile.
  [Transport](docs/llm-transport.md)
- Explicit `--tools` MCP selections no longer fail just because the server is still connecting at startup.
- Claude, Amazon Bedrock and Devin: a reply that hits the output limit partway through a tool call now
  retries with a larger limit when space permits. Dial now knows Sonnet 5.6's 128K output ceiling.
  [Transport](docs/llm-transport.md)
- xAI Grok (`xai-oauth`): OAuth sign-in now routes inference through `https://cli-chat-proxy.grok.com/v1`
  with the required Grok CLI token-auth and client-identity headers (including on legacy configs saved
  with `https://api.x.ai/v1` and on native compaction requests), discovers OIDC endpoints dynamically,
  and preserves account identity when refreshing grants.
- Dial Desktop no longer fails to start with "handshake failed: provider credentials are missing" when the
  selected model's provider has no API key. The engine now starts, so you can add a key or choose another
  model without restarting. [RPC](docs/rpc-and-acp.md)
- Voice no longer keeps listening indefinitely when turn detection thinks you are not finished. A held
  turn is sent after about five seconds of silence, or two when its words already read as a complete
  sentence. [Voice](docs/voice.md)
- Voice turns that read as a finished sentence or question are sent sooner, and words that trail off
  are held. Background music or clatter no longer keeps a live turn open. [Voice](docs/voice.md)
- Grok: Dial sends a single object schema for tools with root alternatives, preventing HTTP 400
  on `jobs` even when it loads mid-conversation. Local validation still enforces each action's rules.
- Local models no longer stop with "The model request reported no progress for 30s" while writing a large
  file. LM Studio can send nothing until the whole tool call is ready, so Dial now waits up to 10 minutes
  there. [Transport](docs/llm-transport.md)
- `dial rpc` accepts goal pause, resume, drop and budget changes during a turn and applies them before the
  goal continues. Permission rules can be listed, and schedules added or removed, during a turn too.
- Model lists load faster when you have GGUF models. Reading a model's header no longer rereads the file
  for every word in its vocabulary.
- The automatic source map now covers projects with more than 2,048 files. It fills in over a few messages
  and stays complete, instead of dropping files to make room for others.
- The project files Dial adds to your messages are now chosen by words that few other files use, at most
  three at a time. Everyday words no longer pull in unrelated files. [Memory](docs/memory-and-learning.md)
- Edits sent as patch text no longer fail because the model also gave the file's `path`. A path that
  doesn't match the patch is still refused.
- An edit or write no longer fails when the model puts a shell check (`name` and `command`) in `verify`.
  Dial runs it as the edit's `acceptance` check, with the usual shell approval.
- When a local model server runs out of memory, Dial now says so and suggests ways to free memory,
  instead of saying the request is too large for the model's context.
- The short prompt for local models now has one rule for final answers: when you ask for an exact reply,
  the model is told to send only that, with no added summary.
- Benchmark reports now include the error text of failed tool calls and the final reply of failed cases,
  shortened and with recognized secrets removed. [Benchmarks](docs/benchmarks.md)
- Eval's description now says that cells cannot start processes and that programs belong in the shell.
  It no longer recommends installed utilities, which led models to try `subprocess` and fail.
  [Eval](docs/execution-and-web.md)

### Additional changes

- `dial update` verifies the active version after a Homebrew or Cargo update and fails when
  the package manager reported success without installing a newer build, instead of saying the
  update finished while the old version remains active. With `--version`, it checks for the version
  you asked for. (#201)
- Local models now start with a much shorter system prompt and six simple tools: read, edit, write,
  search, shell and tools. Everything Dial sends before your first message drops from about 20 KB to
  about 5.5 KB, or about 7 KB with hashline editing, not counting your project instructions. Other tools can still be loaded when needed,
  and hosted models are unchanged. To go back, turn off **Settings → Local model assistance → Short
  prompt and simple tools** (`assistance.local.simple`). [Agent loop](docs/agent-loop.md)
- Local models now run without Dial's guards and reminders by default: no loop detection, session
  review, repeated-call refusals, stall stops, recovery advice or completion reminders. Approvals, edit
  safety, step/time/cost limits and configured checks still apply, and hosted models are unchanged. A
  stuck local model now runs until you stop it or a limit is reached. Turn guards back on under
  **Settings → Local model assistance → Guards and reminders** (`assistance.local.guards`). The effect
  on task success is unmeasured; `enable-local_guards` in `dial benchmark --ablate-assistance` compares
  the two. [Agent loop](docs/agent-loop.md)
- When a local model gets stuck thinking, Dial now lowers thinking for the retry even if you saved a
  thinking level for that model, and keeps limiting thinking on later retries and later steps. Your
  saved level is unchanged. [Agent loop](docs/agent-loop.md)
- Unattended runs no longer send finished work back just because no check was recorded. The model plans
  how to confirm the result, does it while producing it, and can finish by saying what it compared.
  Dial still records whether it observed a check, and a failed check still blocks finishing. Turn on
  **Settings → Verification → Require verification evidence to finish** to require a check.
- Experimental provider-agnostic hesitation-loop guard (`experimental.hesitation_loop_guard`, off by
  default, with configurable threshold `experimental.hesitation_loop_pivots`, default `10`, under
  **Settings → Experimental → Agent loop**) plus empty-answer recovery after loop redirects across
  all providers (LM Studio, Ollama, llama.cpp, OpenAI-compatible endpoints, MLX, and hosted models).
  Benchmark `loop_hits` tracks `hesitation` stops alongside other loop kinds.
- When a model keeps repeating itself, Dial now tells it what it repeated and what is already done, and
  lowers thinking for the retry on local servers that support it, LM Studio included. Repeating no
  longer ends the turn: Dial keeps asking until the model moves on, within the turn's step, time and
  cost limits. Only 26 repeating replies in a row stop it, with an explanation. Each stop is saved
  privately on this computer; the `loop_probe` example shows where the repetition began and replays
  the request with one setting changed at a time. The effect on task success is unmeasured.
- Benchmark reports count loop stops again. `loop_hits` showed 0 because it looked for old notice text.
- The `replay_scheduling`, `runtime_baseline` and `snapcompact_demo` examples run again.
- Compaction: when removing old tool output and reasoning saves less than the state Dial must carry
  forward, Dial now goes on to write a summary. It used to stop with "compaction would not reduce the
  actual next projected request", most often in short sessions with local models. Summaries of short
  histories also get a smaller word limit, so they are less likely to come out longer than the original.
- `make bench` benchmarks the `dial` on your `PATH` without building it. Choose a local or cloud model
  from a list, or name one with `MODEL=`; a model LM Studio has not loaded is loaded for the run. Each
  run saves its summary, full reports and a `metrics.csv` with every recorded metric under
  `benchmarks/results/`. `make bench-suite` reports now include `metrics.csv` too. Results end with one
  line of totals: passed and failed, time, tokens and requests.
- Symbol index: Dial now keeps a local index of the project's functions, types and constants and of the
  code that uses them, updated in the background without model calls. Ranked search shows matching
  declarations and their users. After a file edit, Dial tells the model which other code uses what
  changed. `codebase_memory` `impact` also accepts a function or type name. Uses are matched by name,
  not resolved by a compiler.
- Possibly dead code: `codebase_memory` `action="unused"` lists declarations that nothing, or only tests,
  appear to use, with any place the name still appears as text. It makes no model calls and deletes
  nothing. Limit it to files or folders with `sources`.
- Testing: after a small change, Dial is told to run the tests for what it changed instead of moving on
  to every test. If it starts a whole Cargo, pytest or Go run anyway, it is shown the related tests.
- Screen replay uses much less energy on macOS 14 and later. It keeps one capture stream open instead of
  taking a new screenshot for every frame, and `replay.fps` is unchanged. In Desktop, only the chat that is
  recording holds the frames, where each open chat used to keep its own copy. If that chat closes, the
  history starts again in another one.
- Sessions: each session now lists only the files it changed itself. With several chats open on one
  project, the Changes panel, the finished-turn file list and `/review files` also showed the other
  chats' edits, and `/undo` could revert them. Sessions of one project now record which files they
  wrote so that others can leave them out. An edit from another program that lands while a command
  runs is still listed.
- Outdated saved notes no longer block edits repeatedly. An edit is held at most once per file each turn,
  and not at all if the file was already read, including batched, line-range and `@fN` reads. A failed
  notes lookup no longer refuses the edit, edits sent as `input` or `files` are covered too, and the
  project is scanned only when a saved note cites the file.
- Shell commands that print several files or ranges (`sed -n`, `cat`, `head`, `tail`, with `echo`
  separators, `| head` or `| cut -c`) are now shown to the model as native reads, as a single `cat FILE`
  already was. It can edit those lines without reading them again. The shell result is kept if any file
  is refused or no longer matches the output, or if the batch does not fit the limit.
- When the model uses the shell only to look things up (`sed -n`, `cat`, `grep`, `find -name`, also
  with `| head` or `| cut -c`), the hint after the result now gives the exact `read` and `search` calls
  that replace the command, grouped to send together. Before, it only named the tools.
- Local models: `assistance.local.sampling = "model"` (the default) now outranks the global temperature
  and phase sampling, so a value chosen for a hosted model no longer changes a local one. A temperature
  in the model's own settings still wins.
- Local models: thinking from earlier turns stays in the history when the model's template keeps it, and
  a finished answer gets at most one reminder for missing evidence or optional advice.
- When a hosted provider rejects a tool's schema, Dial now retries with a simpler copy instead of failing
  the message: first without the rejected keywords, then with basic types, and last without the one tool
  the provider names. It tells you what changed and remembers what worked for that model for 30 days.
  `/tools schema [name]` (and the `schemas` view of `session_panel`) shows the schemas as sent.
- Local models: an answer no longer starts with a stray word such as Gemma's `thought` when the server
  drops the model's special tokens. Dial now learns a model's reasoning markers from its own chat
  template, for its own runtime, LM Studio on the same machine and llama.cpp, without running the model.
- A model that goes round in circles is now stopped and asked to take the next step. Dial already caught
  text repeated back to back; it now also catches a reply that quotes the same code block three times, or
  keeps restating the same few sentences, with different text in between. This works for every model.
- Local models: Desktop sends a much shorter guide for drawing answers, and Identity tools load only
  when needed on every model. Clients can do the same with `--append-system-prompt-local`.
- Model settings: each model can have its own added system instructions, sent after Dial's prompt and
  your project's instructions. Local models (Dial's runtime, LM Studio and Ollama) also get stop strings.
  Changes apply on the next request.
- Grok: requests no longer fail with HTTP 400 "property schema 'false' is not supported" when the
  `jobs` or `agent` tool is offered. Calls are still checked against the full rules before they run.
- Background jobs: waits now notice polling loops and jobs that only repeat the same status line as
  possible stalls. A wait without a time limit checks in after 10 minutes, then less often, and an
  `until_exit` wait no longer holds back another job's result for more than 30 seconds.
- Background jobs: when a build or test step is done but the command goes on silently, the job now says so
  and names what is still running, instead of looking finished.
- Builds: all Dial sessions on a machine now share a limit on heavy builds, in any project and for most
  build tools. Extra builds queue, say so and start by themselves. The limit follows CPU cores and memory;
  set `shell.build_slots` to choose it. Starting a build with under 10 GiB free adds a low-disk note.
  [Build slots](docs/background-services.md#build-slots-shared-by-all-sessions)
- `/clear` keeps your setup. The new chat has the same model, reasoning level, extra folders, plan mode
  and approval mode, and in Desktop the same Identity and sidebar folder. `/clear <prompt>` starts it with
  that prompt. In the terminal, `/new` does the same, and both show the `/resume` command that returns to the
  previous session.
- Desktop: **New chat** uses the current chat's model and reasoning level, even while that chat is working.
- Desktop: **Undo** after `/clear`, or after deleting the open chat, opens the old chat again. `/clear`
  during a turn offers **Stop and clear**.
- Desktop: a chat reopens where you were reading, with the diff you left open. In a new chat, **↑**
  recalls prompts from the project's other recent chats.
- Desktop: the model picker has **Use for new chats** and remembers its sort order, and chat folders can
  have a default model.
- Desktop: **Regenerate with another model** regenerates the last answer without changing the chat's model.
  When a turn fails, one click switches to the last model that answered and retries.
- RPC: `new_session` accepts `keep_from`, `keep_folders`, `plan_mode` and `approval`.
- Desktop: conversations sit on a soft column over background artwork, and the starters on an empty
  chat have their own pane. Animated backgrounds keep moving.
- Desktop: sidebar chats take one line. A green dot means working and an amber dot means it needs you;
  a second line appears only when there is more to say. An active filter is filled in and has a cross.
- Desktop: chats you have not named show a short form of the first message, without openings such as
  "can you". An empty chat is called "New chat" everywhere.
- Desktop: live tool activity stays on one line, and engine notes set their source apart.
- Desktop: the model picker lists each model on one line in wide windows, with reasoning beside the
  current model.
- Desktop: the smallest interface text is 12px, and amber is kept for the main accent and for things
  that need you.
- Local models: Dial no longer sends llama.cpp's DRY repetition sampler, which made models misspell
  file paths and code they had to copy exactly. A reply stopped for looping is retried without
  penalties unless `assistance.local.loop_penalty` is on.
- The agent is told when it keeps rewording a search or read that returns the same answer, and when a
  repeated command differs only in how long it took.

## [0.4.13] - 2026-12-23

- Desktop: the latest answer shows its speed and the output tokens for the whole request again,
  including replies started by finished background work.
- Desktop: notifications always appear in the top middle of the window.
- Desktop: scrolling up shows one round arrow button, centred above the prompt box, and animated
  backgrounds keep moving while you read.
- Agents are told when a session they were messaging has ended, and a send to it lists the live
  sessions. With peer wake-ups on, this wakes an idle session.
- Peer wake-ups now work in Dial Desktop and other interactive RPC clients.
- A silent "nothing found" exit (`grep`, `lsof`, `test`, `diff`) from an agent's `bash` call is no
  longer an error, unless the call is a check.
- A missing background job message says that ordinary jobs do not survive a restart.
- A full set of saved jobs now drops the oldest successful job whose result was already read.
- A test binary that needs the embedded shell host says to use `make test-module`.
- A browser action that failed can be repeated after a later successful call on the same browser.
- Computer scripts accept `desktop.wait`.
- macOS: listing displays for computer use no longer risks crashing Dial. External monitors are now
  named by number, such as "Display 2", instead of by model.
- Security: the private Python runtime uses `transformers` 5.25.0, which fixes GHSA-p9cj-vqc4-6qf6.
- Updated third-party libraries, including those for TLS, voice capture, SQLite, file watching, and
  Linux and Windows desktop control. A brief audio glitch does not end voice capture.
- Fixed a build failure on Windows in this development version.
- Windows: computer use can now bring a window to the foreground while you are using another app. When Windows' foreground lock refuses the switch, Dial sends a zero-distance mouse move first (the pointer does not move and no key reaches the focused app), then retries; the flashing-taskbar fallback remains for cases Windows still refuses.

- Background jobs: in the terminal, Dial Desktop and interactive RPC clients, a job or worker that finishes after the turn has ended now continues the task by itself, instead of waiting for your next message. At most eight automatic turns follow each prompt, and stopping a turn turns them off. The effect on task outcomes is unmeasured. [Results after the turn ends](docs/background-services.md#results-after-the-turn-ends)
- Background jobs: resuming a session names jobs that were lost when Dial exited, and `persist` jobs report their result once when they finish. Explicitly backgrounded, interactive and `bg start` jobs, moved eval cells and foreground commands with `expected_exit_codes` or `output` are now also reported when they look stuck; servers are not. A stalled worker is reported to the agent. [Stuck jobs](docs/background-services.md#stuck-jobs)
- The note on a background command that redirects its output now names a quoted file such as `"$TMPDIR/x.log"`, not `2>&1`.
- A custom tool that sits idle for about 30 seconds moves to the background, and a debugger call left unanswered for 30 seconds returns with its session still open, so the agent is told instead of waiting for the time limit. [Stuck jobs](docs/background-services.md#stuck-jobs)
- **Changed default:** a custom tool (`[tools.<name>]`) is now stopped after 30 minutes and a debugger call after 10, instead of never. Set `timeout_secs` to change this, or `0` for no limit. An eval cell with `background: false` moves to the background when it looks stuck. [Stuck jobs](docs/background-services.md#stuck-jobs)
- Shell: when a pipeline such as `cargo test | tail` exits 0, the result says that this is not the build or test command's own status.
- Application watches report when they expire without a match, and the terminal sends a notification when an approval is waiting.
- While `cargo test` runs in the foreground, the tool row now shows how many tests have passed, failed and remain.
- Dial Desktop has a demo chat that shows every kind of transcript row, tool outcome, review, diagram and card (`--preview=demo`, or `?state=demo` in the UI preview).
- Desktop chat: pointing at a changed file highlights the calls that changed it. Opening tool calls, call details or a turn review draws a line from the row to what it opened. The turn review shows failed, stale, not-run and passed checks separately, each in its own colour. Engine notices share one aligned column, with model fallbacks, retries and Omni outages highlighted. All of this motion respects reduced motion.
- Desktop chat: collapsed tool summaries put edits, checks and lookups before planning, and "N more" counts calls instead of categories. Task lists show drawn checkboxes, compare cards slide between tabs, guide steps line up, demo cards can be made taller, and the jump buttons sit beside the text when there is room. Code in the light theme has more contrast.
- Desktop chat: everything that opens now also closes smoothly (tool runs and calls, reasoning, messages, turn reviews, file lists, long prompts, answer sections, notices and sources), and the row you click stays where it is. Tool-call dots and lines share one centre.
- Desktop chat: diagrams are redrawn with solid nodes, rounded lines, slim arrowheads, wider chart bars and a tighter frame. Timelines, Gantt, Git and quadrant charts use Dial's colours, and quadrant charts accept `Low --> High` axes.
- Background job rows now say what they are doing: **Wait for `bg1 · cargo test`** (also Check, Stop and Send to) instead of **Bg `wait`**.

- In interactive sessions, a command still running after 60 seconds now becomes a background job by default: the model carries on and gets the result when it exits. A longer `timeout` no longer holds the model or kills the job, and a finished turn waits up to 10 minutes (was 60 seconds) for it.

- Desktop: each model in the model picker has a settings button that opens its per-model settings (context size, sampling, reasoning, tools and the other `/model settings` rows), saved for all projects or one. Every setting is an input, switch or menu, only choices that can be saved are offered, and settings waiting on another link to it. `/model settings` and Desktop also gain OpenRouter routing, Gemini explicit caching and model support rows. New RPC methods: `get_model_settings` and `set_model_setting`.
- Shell: a command such as `find … -iname … | while read …`, where a bundled command hands unsupported options to the system program and a later pipeline stage reads its output, no longer hangs until killed.
- Local models: asking why the assistant said something no longer triggers a workspace inspection and a second answer. Local models are also told to answer simple chat directly and to check their tool list before describing it.
- Computer use: after a script sends raw pointer or keyboard input without looking again, Dial takes a screenshot itself and says the input is not verified. Typing and key presses are refused when they would go to Dial's own window. A `call` step given one object as `args` is accepted.
- Local models: `assistance.local.thinking = "phase"` now works with LM Studio models that list reasoning options, asking for low effort on routine steps.
- Background jobs: Dial now notices a job that is running but doing nothing, such as a deadlocked test. After two minutes without output, CPU use or process changes, a wait on it returns `possible stall` with the process names instead of blocking indefinitely. Dial never stops the job itself. [Stuck jobs](docs/background-services.md#stuck-jobs)
- Background jobs: failures a command writes to a `>` redirect target are reported while it runs, so `cargo test > log` no longer hides them until exit. Only literal paths and a leading `$TMPDIR` are followed. In attended sessions, waiting on a command Dial moved to the background no longer returns early because of the model's `timeout`.
- Background jobs: once a running job has reported a failure, the next `until_exit` wait returns at once with that failure instead of blocking on a result that is already decided. Repeating the wait blocks as before.
- Background jobs: an `until_exit` wait now also returns once when the job's first failure appears during the wait, instead of blocking until a failing run ends. A job that exits within three seconds still returns its normal exit receipt. Failures from Node's test runner (`✖ name (12ms)` and TAP `not ok`) are now recognized.
- Background jobs: a running job now reports each new failure, not only its first, so failures can be fixed as they arrive.
- `make preflight` no longer stops when files are edited during a run. The remaining stages still run, and the run reports at the end that it has to be repeated.
- Background jobs: builds that share a Cargo target directory, and plain package installs that share a `node_modules`, now take turns within a session and its local workers instead of competing. A queued job can be stopped before it starts. Earlier results never skip or approve a later command. [Background jobs](docs/background-services.md#shared-build-directories)
- Background jobs: with several jobs running, the agent can wait without naming one and returns when any of them needs attention. Waits on a command that moved to the background by itself no longer time out every 60 seconds in interactive sessions, and starting a job now points out plan steps that can proceed meanwhile.
- Background jobs: waits, the job list and Desktop's Activity panel show the build or test phase, elapsed time and, after three successful runs in a session, the typical duration. The RPC `jobs` rows add `elapsed_secs`, `activity` and `typical_secs`.
- Desktop: Activity lists background jobs with their recent output, and can stop a session job after confirmation.
- Workers: a batch started with `after` now releases a step only once the steps before it finish and pass their required checks. [Subagents](docs/subagents.md)
- Verification: a check result shared by another session is withdrawn if the files it covered change before it is used.
- Claude: new models get on-demand tool loading as soon as they are released, without waiting for a Dial update. Session records now show the thinking mode actually sent for models known only from the live catalog.
- Providers: when a ChatGPT plan's usage limit is reached, Dial now says so at once instead of retrying for minutes. An Antigravity "quota reached" notice is now reported as an error instead of being returned as the model's answer.
- Grok: tool requests no longer fail with HTTP 400 "tool parameter root must be an object type", on xAI directly or through a gateway.
- Starting several Dial processes at once no longer occasionally fails with "unsafe private storage target".
- Desktop: the outlined sidebar project selector shows the folder name in larger type with the Dial version on the right.
- Desktop: the sidebar's Chats heading has a + button that starts a new chat, next to Search and New folder.
- Shell: follow a command across background handoff, locate diagnostics in saved logs and see possible lock waits or input prompts. Coordinated checks can join an identical run without claiming local verification. Desktop shows the first recognized failure and a source link when available.
- Unattended runs now offer `eval` up front when available. Eval guidance asks the model to inspect actual fields before computing, test a near miss and independently verify saved results.
- Unattended runs: results saved from Eval or an extension now get the same one-time request for a source comparison as shell results. A result-review finding counts as tested only when a passing check compares the flagged input with the saved result or asserts on the flagged record. Eval receipts show how `dial.cases`, `dial.contrast` and `dial.regression` were judged, and worker reports include the worker's own check status.
- Desktop: the latest answer shows speed and total tokens beside its actions instead of an expandable Stats panel.
- Desktop: chat now uses tinted prompts, larger default reply text, compact work groups and quieter completion summaries. Streaming tables and code keep their horizontal reading position as they grow. Turn on reduced motion in your system settings to skip entrance effects.
- Desktop: the microphone and speaker are back beside Send in connected chats. Turn voice mode and spoken replies on or off independently without opening the **+** menu.
- Models: Dial accepts optional signed local model-card snapshots without changing endpoints. The picker uses route-specific discovery and profile limits, explains readiness and distinguishes conversation reasoning overrides from new-session defaults.
- Inference: distinguish native, observed, estimated and end-to-end rates, inspect request timings and see whether Codex used a fresh or reused socket, a delta, or HTTP fallback.
- Local models and history: configure idle unloading and opt into preload without sending a prompt. Large session restores avoid copying journal payloads during replay.

- Terminal: chat now uses a borderless prompt, contextual shortcuts and a single working indicator. Answers stream smoothly and table rows appear together. Routine successes close in one line; Ctrl+O reveals timestamps, setup notices and the full report. Failures and recovery steps stay visible.
- Verification: in unattended runs that compute a result from named record files, Dial now asks the session's model once, in a fresh context without tools, whether the code misread the input. A reported record goes back to the agent to be run, and the answer states a finding when no later command used the flagged input. This costs one extra request, plus any work on a finding. Set `verification.result_review = false` to turn it off. A check attached to a `write` or `edit` also no longer skips the reminder to compare the result with the raw input.
- Shell and verification: Python heredoc reruns preserve `-u` and `-B`, and failed scripts can show the missing traceback line. Reused checks no longer repeat the command in text. Repeated grep pages can omit unchanged rows even when the new rows are long.
- Compaction: files named in the next steps or in unfinished todos are now re-read and carried along with the files edited this turn, around the named lines when a file is large. Carried rows have line numbers and a current edit tag, so work can continue without reading them again.
- Agent: a failed check now shows the functions its failing code names, which of their lines changed this turn, and whether the same check passed before those changes (`unknown` when Dial has no record). Failures from newer Rust toolchains, which print a thread id, get their source excerpt again.
- Shell: a successful `cat FILE`, `head FILE` or `sed -n 'A,Bp' FILE` is now shown to the model as a native read, with line numbers, an edit tag and the larger read limit, instead of a clipped result and a hint to use `read`. The same read rules, hooks and sandbox limits apply, and the shell result is kept if the file no longer matches what the command printed.
- Providers: a long reply that drops partway is now retried. The `retry.max_elapsed_secs` limit starts when the first attempt fails instead of when the request is sent, so time spent streaming no longer uses up the retry allowance.
- The compact shell description now tells models to mark tests with `check:true` and exit nonzero on mismatch. In two paired Harbor runs of the five parallel Terminal-Bench tasks on Claude Sonnet 4.6, both versions passed 10/10. Mean summed agent time was 264s before and 200s after; completion reminders rose from four to six. This small sample does not establish a consistent speedup.

- Verification: background checks (`experimental.background_checks`, off by default) now start once after a batch of edits instead of after an edit within it, and the model is told only when a result changes.
- Agent: when provider retries run out after tool work that changed nothing, such as reading files, the turn now pauses and keeps its results, as it already did after edits. Say "continue" to resume.
- Agent: a worker's assignment is now carried exactly when its conversation is compacted, and is still not recorded as something the user said.
- LSP: `symbol_neighborhood` now also reports the symbol's definition, its callers in test files and its type definition.
- Verification: an unattended run whose work has no recognized check now finishes normally and states the gap, instead of ending `Incomplete`. It still ends `Incomplete` when the latest check failed, required work is open or a required check has not passed. `verification.completion_evidence` keeps its stricter behavior.
- Search & Verification: unambiguous single-file `grep` results now automatically enclose declarations up to 40 lines (within a 4 KiB budget) with valid edit witnesses; failed-check source excerpts now enclose failing declarations (up to 24 lines) or centered setup/assertion context and recognize Python tracebacks; `verify` failure guidance notes `verify: ["failed"]` on repairing edits; `scripts/analyze-round-trips.py` now reports diagnostic decision density, existing flag adoption, and repair/same-file-read predictors.
- Agent: more direct built-in prompts. The system prompt, recovery notices and the `read`, `edit`, `search`, `write`, `bash` and `eval` descriptions now tell the model to choose the best solution rather than the first that works, make every call count, and check the result before replying. Permissions, limits and required checks are unchanged. The effect on model results has not been measured.
- Voice: new microphone settings for input volume, input sensitivity and local noise suppression (`voice.stt.input_volume`, `voice.stt.input_sensitivity`, `voice.stt.noise_suppression`). The defaults keep the current behavior. The `mic_test` RPC method reports microphone levels without recording.
- Shell: a finished command now lists the size of new files, names files it rewrote, and shows the first lines of up to two small text files. Files that look private are never previewed.
- Shell: a long inline script is saved under `.tmp/scripts/`, with the command to run it, so a small fix no longer needs the whole script again.
- Verification: a long passed shell check is saved for the turn as `saved-check-N`, which `verify` can rerun by name. The check reminders now also suggest saving and checking a file in one call.
- Verification: a passed shell check that declared `check_paths` now stays current after a later command when those files and the turn's outputs are unchanged. Printing certificate or key facts with `openssl x509` or `openssl rsa -noout` no longer expires a check.
- Verification: a passed check now stays current after a read-only shell inspection that contains blank lines. Unattended runs are also told to attach an `acceptance` check to `write`, which they could already use.
- Verification: unattended runs now recognize a declared shell check that creates and checks a requested output in the first command, even without checkpoints.
- Edits: in a multi-file hashline edit, a section whose text already matches is reported as unchanged and no longer blocks the other files. The edit tool also tells the model which other edit formats it accepts.
- Shell: files a command changes now appear on that command's step and in Dial Desktop's Changes panel as soon as it finishes. Before, only edit tools reported files there, so edits made by a script stayed hidden until the turn ended. This uses the `shell.undo_snapshot` comparison; `rpc` clients receive the files as `observed_paths`.
- Performance: short commands that Dial runs itself, such as Git reads, are collected as soon as they finish instead of on a fixed 5 ms check. Edits outside a Git repository no longer start Git to look for files that usually change together.
- Agent: hosted runs no longer receive a separate artifact plan. Dial no longer adds pending or passed check messages between tool rounds. Tool receipts, corrective reviews and verification requirements are unchanged.
- Verification: a check now counts only when it is declared: shell `check:true`, a configured command, `verify`, or `dial.check` in Eval. Dial no longer guesses from command text or Eval code whether something was a test. `verification.explicit_checks_only` is removed from saved settings because it is now the only behavior.
- Agent: Dial no longer edits phrases such as "all tests passed" out of an answer. The status line and the verification record still report what was actually checked.
- Edits: removed the Sloppy edit style. A saved `sloppy` choice now loads as `hashline`.
- Shell: removed the in-process shell runner and the reused shell worker. A saved `shell.backend = "inprocess"` now loads as `auto`; every bundled Bash command runs in its own process, which adds about 9 ms to commands that used the worker.
- Commit: `dial commit` now writes the message with one model call, makes at most one automatic format repair, validates it and asks for confirmation. `--legacy` is still accepted but does nothing.
- Internal: a worker now runs the main agent's own turn, limited by its assignment, instead of a second implementation. Recovery, approvals, hooks, scheduling and tool results follow one set of rules, and the owner still answers a worker's approvals.
- Agent: when a hook rewrites a worker's tool call, the worker's owner is asked to approve the rewritten call, not the original one.
- Internal: self-training moved from the agent into its own `dial-training` crate. Commands and settings are unchanged.
- Agent: tool calls from a worker's code cells are now admitted by the same code as the main agent's, so retired tool names resolve to their replacements there too.
- Agent: workers now follow the main agent's rule for older reads. On routes with prompt caching and on local models, sent history stays unchanged until the context runs short, so a worker keeps its prompt cache.
- Agent: Dial no longer infers a required check runtime from request phrases such as "verify with Python". Declare a named check to require one.
- Agent: completion no longer reviews work based on request phrases such as "until done" or "diagnose this project", literal lines parsed from the request, or commands that look like service writes. Failed checks, open work, unread inputs and stopped background jobs still count.
- Agent: removed mid-run coaching based on guesses about repeated wording, similar probes, unchecked Eval cells, todo-only replies and text drawings. Repeated-call, failure-streak and rewrite guards still apply, as does the notice when runtimes disagree on the same check.
- Terminal: a calmer look. The input is the only box on screen, with the status line on its own row beneath it. Tool calls, checks, workers, recaps, errors and the work panel lose their frames: each is one row with its facts at the right edge and its output on a thin rail. The launch screen shows its warnings, sessions and starters as plain text, and settings hides the saved-only filter when nothing is saved.
- Desktop: a simpler layout. Project and New chat lead the sidebar, chats run as one list, and Identities and Types open from its foot. The composer keeps the prompt, model, approval mode and Send, with everything else in its + menu; voice, capture and context indicators appear when they matter. The model picker stays a centered floating window, now wider with providers listed down its side. Changed files are listed once in the turn summary, and find, layout and Companion share the title bar's ⋯ menu.
- Desktop: a calmer main window. Chat titles stay on one line and use the full row, the composer keeps its controls together when space is tight, jump buttons no longer cover message actions, turns without file changes show a plain line instead of a card, and Changes groups its repository views in one row. Undo for the last turn now lives only beside its prompt. In the light theme, cards are lighter than the page and code blocks are light too; every colour theme uses hairline borders and soft shadows.
- Agent: unattended runs no longer spend an extra model round on guesses from request wording (speed, function names, reference tools) or on whether a passing check reused printed values. Failed checks, missing evidence and unread named inputs still prompt a review.
- Voice: `voice.tts.lead_in_ms` now works. By default, 250 ms of silence plays before the first clip after an idle second, so Bluetooth outputs don't cut off the first words. Set it to 0 to turn it off.
- Approvals: prompts for reverting an edit or changing a notebook now say `/undo` restores the file. They previously claimed there was no checkpoint.
- ACP: structural edits, reverts and structural searches now report the `edit` and `search` tool kinds instead of `other`.
- Claude: Dial omits optional sampling controls unless the model explicitly supports them, including newly discovered Opus, Sonnet and Haiku versions.
- Desktop: reopening the model picker during a running turn now lets you replace a queued model choice without waiting for the turn to end.
- Agent: restricted unattended runs keep eligible core tools visible when discovery is unavailable. A failed check's own output link no longer hides a missing runner; Dial discloses the gap rather than counting a pass.
- Internal: unified task assessment, child-turn failures, history budgeting, foreground shell results, provider request forwarding and RPC job admission. Typed settings now derive their keys from the configuration fields, with explicit mappings for renamed keys.
- Agent: worker reads now keep the source evidence used to recognize repeated reads, and images a worker generates with `image_gen` are attached to its next request.
- Agent: a worker's long answer that keeps advancing across output limits no longer uses up its failed-recovery allowance.
- Internal: parent and worker turns share tool settlement, call admission and output-limit rules. Turn state is grouped by owner; tool discovery and turn control have their own dispatch modules.
- Internal: removed unused functions and a stray benchmark copy, and merged duplicate failing-test, browser-argument, provider-usage and Desktop helpers.
- Agent: resumed goals no longer repeat a user-message trail already present in full after compaction. Changes to earlier constraints or steering still reach the next request.
- Shell: foreground output links now mark interrupted captures without EOF as partial. Failed commands retain their artifact links even when the output fits inline.
- Harness: compare a smaller coding tool offer, explicit-only verification and all three edit modes in assistance ablations. The scorecard now reads matrix reports and separates observed check passes, duplicate reads and edit errors from case grades.
- Agent: a blocked step no longer ends a turn prematurely when independent work is ready. Dial can keep prompting as the queue shrinks and redirect a bare “Should I continue?” on explicit requests to work until completion.
- Agent: continuing after an output limit keeps pending notices, including background job updates.
- Agent: when Dial reports missing permission without asking, interactive turns can now prompt it once to request the specific approval before stopping.
- Agent: routine coding replies now default to a short result and relevant checks or caveats, with more detail for larger tasks and on request.
- Desktop: Mermaid diagrams no longer flash source code while the answer streams or the preview loads.
- Desktop: changed-file lists, deferred completions and long work notes now expand on demand both in the chat and inside tool runs. Turn results highlights blockers and checks above a compact file list, and interactive demos follow the chat theme. Refined attachment previews, starter actions and tool output.
- Desktop: visual answers can now show simple Mermaid timelines, mind maps and pie charts with an expandable data table.
- Desktop: diagram previews also support Gantt charts, Git graphs, quadrant charts, Sankey diagrams and treemaps via lazy-loaded Mermaid.
- Desktop: reopened chats now show what each tool call acted on (command, path or pattern) instead of a bare tool name, and the model picker, composer bar and tool runs are calmer and more compact.
- Fixed a redundant verification prompt when Python recomputes results alongside a row-count check. With managed jobs available, long `check:true` shell calls can now yield after 30 seconds by default instead of five minutes.
- Dial recognizes more verification commands, including Python and JavaScript loop assertions, `jq -er`, `rg -q`, and shell comparisons that show a diagnostic diff before exiting nonzero.
- Settings → Tools → Eval code mode now offers Python (default), JavaScript or Both. Single-language modes show only that language's Eval schema, helpers and launcher guidance. Both defaults to Python.
- Dial recommends installed tools and standard libraries before new dependencies, warns about repeated or piped installs, and recognizes check scripts followed by a success marker without treating printed output alone as verification.
- The Harbor benchmark builder now bundles release-pinned Python and checks Python Eval in a Linux container before staging the binary.
- Related probes share a cost-based reminder to reuse persistent Eval state. Workspace access notices distinguish scope from instructions, and missing final checks can show a file-specific assertion example.
- Dial suggests reusing failed acceptance checks after repairs and batching Eval cases after unsuccessful probes. Under context pressure, earlier compaction limits no longer shield the entire history from pruning.
- Desktop polish from the UI audit: in Settings, WebKit-based webviews no longer shorten page names in a full-size window, form fields use the app font instead of the browser's default, key caps and model-library text follow the shared type and corner scale, the Settings page list no longer scrolls sideways in WebKit, and the sidebar's Identity lock reads **Agent lock** without claiming a value until its setting loads. A permission request still on screen after Dial disconnects can no longer be allowed or denied, since the decision cannot reach the engine; the card says why. In short windows (such as 200% zoom), a card with several permission requests leaves room to scroll the conversation, the empty chat's starter buttons no longer sit under the ⌘K tip, and moving keyboard focus into the conversation puts away the side panel that floats over it ([UI audit](apps/desktop/docs/ui-audit/README.md)).
- Releases can announce themselves in the community Discord: set the optional `DISCORD_RELEASE_WEBHOOK` repository secret and each newest stable release posts its CHANGELOG notes to #change-logs. The **Announce release on Discord** workflow posts one that is already published ([release and install](docs/release-and-install.md)).
- Dial reconciles common completion claims with verification evidence, points back to redundant investigation results, and preserves settled work for explicit continuation after transient provider failures. Fix guidance covers original and varied cases; Python and JavaScript eval can generate replayable regression tests from behavioral invariants.
- Local main and worker requests now send a context-aware output allowance. Local Chat Completions servers that advertise strict tools get strict schemas for compatible functions without forcing prose into JSON.
- On Apple Silicon, compatible Dial processes share the managed MLX text embedding worker for memory and code search. Decision advice also distinguishes requests to trace past changes from questions that merely mention Git.
- Desktop leaves more room for the chat title beside **Needs you** in narrow windows and keeps the keyboard focus outline inside scrollable usage tables.
- Desktop shortens long project names in the middle, so projects that share a prefix stay distinguishable. A keyboard-focused table drops its edge fade to show the whole focus outline. A command or check without a recorded result no longer shows a green status, in its row or in the run that groups it. Closing Find in a conversation keeps the message you were reading in place instead of jumping. A turn's summary no longer counts a command or check without a recorded result as passed; it is shown as unknown. Edit and Regenerate wait up to 2 seconds for a just-opened chat's saved draft to load before asking you to wait, and repeated clicks during that wait act once. A model's favorite star no longer reverts until the refreshed model list arrives. In a short window, a question that cuts off options says how many more there are and scrolls to them, and the offline banner stays compact.
- Changed Desktop’s conversation blur to avoid rectangular seams in background artwork on macOS.
- Fixed Muse Glimmer 1.5 downloads after the original model revision disappeared from Hugging Face.
  Existing Metal and CUDA exports remain usable.
- Local preflight can resume successful stages and run independent logic suites in parallel.
  Use `make check-affected` for focused feedback or `make preflight-fresh` to rerun everything.
- Architectural redesign stabilization: restored ignored `crates/dial-agent/src/agent/verify/review/coverage/{sitecustomize.py,tests.rs}` into the Git index (with `.gitignore` negation for global `coverage/` rules); added the `embedded_assets_are_not_gitignored` guard (+ negative fixture) to catch untracked-and-ignored `include_str!`/`include_bytes!` assets; repaired 24 stale module-path selectors in `tests/contracts/{macos-cli,shared-mcp,windows-cli}.txt` and added the `contract_selectors_resolve_to_real_paths` guard (+ negative fixture); removed unused speculative `ContextCategory`/`RetentionPolicy` from `agent/window/context_breakdown.rs` (eliminating a name collision with `storage::lifecycle::retention::RetentionPolicy`); switched `cli/commands/annotate.rs` to hash the `ArtifactStore::open` handle directly (removing raw path joining, duplicate symlink checks, and a TOCTOU window); replaced `gh_run_watch.rs::bare_artifact_id` with `storage::artifact::artifact_id`; unified duplicate POSIX single-quoting helpers inside `dial-tools` (`exec/shell/trace.rs::quote` and `integrations/ssh/url.rs::sh_quote`) onto `exec::kernel::shell_quote`; unified 5 hand-rolled loopback URL/host checks (`dial-storage/memory_backend/{semantic,hindsight}.rs`, `dial-app/setup/presets.rs`, `dial-agent/workflow/solve.rs`, `apps/cli/cmd/benchmark/mod.rs`) onto `dial_llm::llm::{is_loopback_url, is_loopback_host}` (fixing an IPv6 `[::1]` bug in `hindsight.rs`, guarded by `no_handrolled_loopback_host_checks`); wired `tools::exec::execution::lifecycle_events` + `dial_core::runtime::operation::project_view` into real `tool_outcome` settlement in `agent/run/turn/round/settle.rs`, consumed its canonical `operation.state` in `learn::training::workflow::Metrics` (`cancelled_operations`, `interrupted_operations`), and projected `operation` (`OperationView`) onto live RPC `tool_call`, `tool_result`, `approval`, and interactive `question` events (`docs/rpc-schema.json`); wired `dial_core::platform::capabilities::resolve` into `doctor` RPC (additive `resolved` field); wired `ArtifactStore::meta` into `report_tool_issue`; eliminated 6 duplicate `bounded` truncation helpers (`tools/integrations/report_tool_issue.rs`, `storage/memory_backend/semantic.rs`, `cli/ops/watch.rs`, `cli/ops/watch/state.rs`, `security/coordinator.rs`, `ui/terminal/term_state.rs`); consolidated duplicate `sha256_hex`/`digest`/`hash`/`digest_hex`/`fact_hash` and manual `:02x` hex loops across `apps/desktop/src-tauri`, `dial-storage` (`snapcompact.rs`, `skills/packages/git.rs`), `dial-llm` (`gitlab_duo.rs`, `cursor.rs`, `copilot.rs`), `dial-tools` (`live_db.rs`), and `dial-agent` (`judgment/probe.rs`, `learn/training/mutate.rs`, `agent/workflow/efficiency.rs`, `agent/memory/training.rs`, `agent/workers/mailbox/board.rs`, `agent/verify/gates/worker_acceptance.rs`) onto `dial_core::{sha256_hex, hex}`; removed dead `Obligations::open_deliverables` (`#[allow(dead_code)]`); migrated `advisor_cancel` in `agent/run/turn/step/generate.rs` onto `dial_core::runtime::cancellation::Scope::child()`; silenced the cfg-dependent `clippy::derivable_impls` false positive on `AxRegistry::default` with a narrow `#[cfg_attr(..., expect(...))]`; bridged `dial_llm::llm::model_meta::profiles::ModelCapabilities::to_protocol_capabilities()` (re-exporting capability types from `dial_core::platform::capabilities`, keeping unspecified fields `Unknown`) and populated `doctor`'s `resolved.model` when an active matching `model_profile` is configured; propagated `OperationView` into Desktop `Model`/`ApprovalView`/`QuestionView` and Vue `Composer.vue`/`QuestionCard.vue` (gating `Allow once`/`Deny`/`answerable` on `operation.available_actions` with legacy fallback); extracted 1,112 lines of pure analysis helpers from `agent/verify/checks.rs` into `checks/analysis.rs` (`4,831 → 3,752` lines, −22.3%); moved `OperationState`/`WaitingReason`/`OperationAction`/`OperationView` into `dial-protocol/src/operation.rs` (re-exported from `dial-core`), generated `packages/protocol/generated/operation.ts` via `xtask codegen`, upgraded `dial-client::Event::operation()` to return validated `Option<dial_protocol::OperationView>`, switched Desktop `apps/desktop/src/types.ts` to re-export those generated types (zero hand copies), and added the `no_manual_hex_format_loops` guard (+ negative fixture) in `tests/integration/architecture.rs` (11 custom guards total, including `no_handrolled_char_boundary_truncation_loops`); routed `cli/commands/gc.rs` and `tools/fs/write.rs` artifact URI parsing through `storage::artifact::artifact_id`; deduplicated `HEADER` and `HEADER_UNATTENDED` in `agent/prompts/system.rs` via `base_header!`; exposed `Event::operation()` in `dial-client` for structured `OperationView` consumption; eliminated 19 hand-rolled `while !...is_char_boundary` truncation loops across `apps/desktop/src-tauri`, `dial-ui`, `dial-git-panel`, `dial-app`, and `dial-agent` (plus `dial-tool-calls` and `dial-client` via std `floor_char_boundary`), collapsed `dial-core/src/runtime/structural.rs::squash`, `dial-computer/src/computer/desktop/ax.rs::escaped_truncated`, and `agent/safety/hooks.rs::clip_to` onto `dial_core::text`, and replaced `apps/desktop/src-tauri/src/{files.rs,launcher.rs}` hand-rolled atomic writes with `dial_core::platform::atomic::write_replacing` (proper Windows replace/DACL handling); retired the deprecated `dial::learn::download` compatibility shim (deprecated since `0.3.4`; use `dial::llm::download`) along with its `#[allow(deprecated)]` suppressions and alias-only integration test; replaced `select_tools`'s string error check in `agent/run/dispatch.rs` with typed `SelectToolsError`; wired `dial-tools` execution producers (`exec/execution.rs`, `exec/shell.rs`, `exec/shell/inprocess.rs`, `exec/background/mod.rs`, `exec/git_guard.rs`) to populate `Execution.diagnostic` (`Cancelled`, `Timeout`, `PermissionDenied`) so `task_policy::recovery_hint_for` receives typed diagnostics instead of falling back to prose, and deduplicated the 7 shared `HINT_*` recovery strings in `task_policy.rs`; routed `dial-tools::tools::vision::image_mime` through `dial_llm::llm::images::sniff_mime` (single magic-byte table) and removed the pass-through `truncate` wrapper in `tools/integrations/mcp/names.rs`; migrated pure settings schema metadata (`EnumValues`, `Kind`, `KindName`, `pair_partner`, `search_terms`, `is_sensitive`) into `dial-config`; promoted `clippy::rc_buffer`, `clippy::empty_drop`, and `clippy::lossy_float_literal` to workspace `"deny"` (fixing `Arc<str>`/`Arc<[T]>` caches, `i32 → f64 → f32` audio scaling, and 8 stale `super::super::` test imports across `dial-tools` and `dial-ui`); and honestly reclassified unwired Phase 1–4 contract definitions in `docs/architectural-redesign-plan.md`; avoided double recomputation of `deliverable_check_links` and `requirements::snapshot` in `completion_evidence` (via `reconciliation_from`/`unpassed_check_links_from`), deleted dead `TaskLedger::sync_todos` and `RoundEvaluation::hard_stop` (`#[cfg_attr(not(test), allow(dead_code))]`), removed duplicate `rpc/admin/diagnostics.rs::redact_value`, and collapsed `agent/window/prompt.rs::truncate_chars` and `computer/desktop/macos/ax.rs::truncate_chars` onto `dial_core::text`; deduplicated `validate_completion`'s `strict_requirements`/`contract` auto-run loop via `run_uncounted_missing_checks` and reused the single `requirements::snapshot` via `strict_blocker_from` inside `non_run_completion_blockers`. Earlier progress: typed `DiagnosticCode`/`Diagnostic` (`task_policy::recovery_hint_for`), `estimate_tokens_from_bytes` consolidation, and emptied `FLAT_DIR_ALLOWLIST` (27/27 directories `≤15` direct `.rs` files).

### Fixed

- Claude replies are no longer discarded and restarted after 60 seconds of silence while the model is thinking or writing a large tool call; those phases now allow up to 5 minutes.
- Agents are again told when a repeated shell command returned the same result. A new run identifier in each result had hidden the repeats.

## [0.4.12] - 2026-12-20

- The agent preserves cached conversation prefixes during compaction and keeps referenced file reads available. It can also start eligible read-only tools while a reply is still streaming.
- Verification now explains why a shell check did not count. A passing replacement acceptance check for the same file can clear an obsolete helper failure without dismissing configured checks or reproductions.
- Database tasks now warn about potentially hidden SQLite write-ahead log data before the first query.
- Desktop asks before discarding an unsent Companion widget draft on chat changes or close. Adding a research report to the draft folds the results to leave the reply readable.
- Narrowing Desktop no longer closes a routine form with the sidebar. Changing projects cancels pending routine deletion; a failed schedule lookup no longer looks like an empty list.
- Desktop preserves code selections while highlighting loads, ignores command shortcuts during IME composition and withdraws obsolete restore prompts when the review changes.
- Desktop keeps image viewer controls visible in narrow chats, reports broken previews, and no longer opens a file externally when Enter activates Close.
- Desktop falls back to source when a flowchart draws fewer connections than expected. If an interactive diagram fails, its explanations remain available by name.
- Desktop supports keyboard scrolling in wide reply tables, code and Usage & stats tables, preserves horizontal position when unchanged code gains highlighting, and keeps unavailable card sources visible in narrow chats.
- Desktop stops fading long prompts that already fit and labels interrupted speech separately from a discarded answer.
- Desktop keeps Stop in view when a question and permission compete in a short window. Replaced confirmations return focus to Cancel, late capture status reads no longer overwrite a confirmed pause, and reconnect countdowns and refusals stay with their outage. Failed turn history reads now offer **Reload results**.
- Desktop adds command highlights, dockable Files, Browser, Workers and Terminal panels, a searchable worker roster, per-chat layout restoration, editor draft recovery and optional browser tab recovery.
- Run in Background keeps work in Desktop when closing a window. On macOS and Linux, Persistent shell and the opt-in primary chat host (`DIAL_DESKTOP_SESSION_DAEMON=1`, Detach and Quit) can keep work running independently.
- Desktop answers can combine declarative cards in a versioned `surface`. New headless workspace scenarios capture screenshots and accessibility snapshots; `npm run bench:ui` in `apps/desktop` reports keyboard responsiveness.
- Desktop keeps unsaved drafts with renamed folders, checks the exact turn before detaching, and restores plain-text shell history. Workers now emphasizes names and assignments. UI benchmarks also cover session switches, command highlights, worker updates and editor typing.
- Desktop requires a fresh keypress for each approval. **Send next** sends one paused follow-up; **Resume queue** explicitly restores automatic sending.
- Desktop keeps selections stable during streaming, distinguishes failed tool attempts from completed changes and keeps historical file links tied to their original comparison. Discarded replies no longer offer Regenerate.
- Desktop keeps keyboard focus inside menu prompts, preserves paused notification timers on repeats and leaves more room for conversation when notifications stack.
- Desktop keeps notifications clear of search and confirmation dialogs, contains keyboard navigation in overlays and closes stale menus and palettes when the conversation changes.
- Desktop gives final answers more prominence than progress notes. File previews expand in place and flag hidden overlaps. Check details distinguish recorded turn results from individual attempts.
- Narrow Desktop windows use a temporary sidebar, keep Stop beside question and approval controls, and give file paths and Settings controls room to wrap. Git sync and stash actions expand on demand.
- Transcript cards isolate calculator and checklist state, support keyboard navigation and avoid activating enclosing links during media playback. `npm run bench:transcript` in `apps/desktop` exercises large conversations.
- Reduced fixed request overhead and shell-result bloat by default across CLI and Desktop when efficiency mode is enabled: tightened `read`/`edit` tool descriptions (keeping the hashline example), stripped six redundant/rare `bash` parameter descriptions (`parameter_help` retains full text on error), tightened `Environment` file-handle and loadable-tool prose, elided redundant `[complete output: artifact://...]` trailers on complete exit-0 embedded shell results, and capped successful retained hosted `bash` outputs at 8 KiB with head/tail and `artifact://` recovery links. Added hard fixed-prefix ratchets in `dial-agent` tests.
- Fixed shell verification tracking so uncounted exit-0 follow-up probes (such as display-only, masked, or input-only commands) no longer clear an earlier passing `check:true` receipt on the same revision, ignored unambiguous call keyword arguments when detecting self-confirming numeric literals, and told the model to pass `check:true` on follow-up independent checks.
- Efficiency mode shortens unattended tool instructions and routine answers. Shorter links let more exact repeat results fit the existing deduplication rules without changing verification credit.
- Desktop skips Git-ignored top-level folders when discovering nested repositories and no longer refreshes Changes for temporary nested Git index locks.
- Unattended artifact tasks now prompt for a focused check alongside the write, including `check:true` for shell commands, and a result rather than a mode acknowledgment. Efficiency mode can omit superseded draft bodies from model requests. Harbor benchmark logs retain filtered request diagnostics.
- For named data outputs, unattended runs now suggest inspecting unknown inputs before combining setup, creation and verification when safe.
- For named outputs including calendars and pattern files, unattended runs now check the evidence after the tool batch and prompt for verification before drafting an answer. After a fresh shell check, a mode acknowledgment can fall back to an unchanged single-file receipt through normal completion checks.
- Unattended verification reminders distinguish intermediate files from named outputs and ask for a source-to-output comparison when reading input alone would leave the result unchecked.
- Desktop’s [Inference engines browser](docs/provider-catalog.md#browse-inference-engines) lets you search by name or format, check installed engines, and download or build one without selecting a model.
- Desktop can download [Muse Inference and Glimmer 1.5](docs/provider-catalog.md#muse-inference) separately and run Glimmer with a per-model engine choice on supported Macs and NVIDIA Linux hosts. The picker also discovers Glimmer 1.5 and 1.0 on external Muse servers. Live inference performance is unmeasured.
- Benchmark regression gates now enforce efficiency budgets, paired per-task Harbor comparisons, three-state verdicts (`pass`, `regression`, `inconclusive`), context/token attribution, first-divergence detection, dirty-checkout `worktree_sha256` fingerprints, and automatic benchmark selection (`examples/benchmarks/regression_gate.py`, `make bench-select`, `REQUIRE_BASELINE=1`, `BENCH_BUDGET`, and percentage-based `RegressionThresholds` in `dial-app`).
- Unattended verification now reserves a corrective request even after early write guidance. SQLite guard messages prioritize verified recovery on a disposable copy. The offline preview scorecard measures history and schema growth between requests.
- Request-prefix diagnostics now identify the first displaced message by role or note type, without logging its text. Efficiency reports aggregate those counts under `projection_bytes.displaced_messages`.
- Persistent shell workers now share the one-shot bundled Python fallback. Unattended runs distinguish input inspection from output verification, and retry unrelated run-mode acknowledgments once. Efficiency diagnostics include bounded request timing and result sizes.
- The embedded shell now dispatches persistent worker requests before script loading and reports the same accepted exit codes and diagnostic notes as one-shot commands.
- Efficiency reports break down the first 64 prepared requests per turn, system bytes by prompt band and projected function bytes by tool. Paired scorecards flag per-case regressions and missing usage. Adaptive previews remain shadow-only. Goal and compaction guidance distinguish user inputs from workspace evidence; outcome impact unmeasured.
- Embedded shell and hosted-transport improvements: Windows drive-path normalization (`/c/...`, `/mnt/c/...` → `C:/...`) in `Io::path`, a Unix POSIX advisory-lock guard for in-process shell builtins (skipping SQLite/WAL/SHM/lock files in recursive `grep` and declining direct reads to `PATH`), a single-threaded Tokio runtime for one-shot embedded shell hosts, best-effort background HTTPS TLS prewarming into the shared connection pool on TUI/RPC startup, and ignoring `<dial-notice>` envelopes when counting user turns in `examples/benchmarks/offline_compare.py`.
- Persistent sandboxed shell worker, session repack, and portable builtins: added `dial __embedded-shell --worker` (length-framed stdin/stdout pipes, per-command timeout/abort, crash respawn) to reuse one warm embedded-shell process inside the OS sandbox; added opt-in atomic `Session::repack` and the `repack_session` RPC method (`docs/rpc-schema.json`); skipped local-server capability probes (`/props`, `/api/ps`, `/api/show`, `/api/v0/models`, `/v1/models`) for hosted API protocols (Anthropic, Gemini, Bedrock, Vertex); and added cross-platform `date`, `diff`, `readlink`, and `stat` builtins with `Io::decline` fallback to `PATH`.

- When a request explicitly asks for a single final newline on a named data output, Dial can flag a missing or repeated line ending from the saved file before finishing.
- Desktop’s **Session branches** now searches prompt previews and labels, compares a selected turn with the active point using historical checks and checkpoint evidence, and lets you continue after an answer without restoring files. A separate confirmed action copies the current conversation into a new Git worktree at HEAD.
- Desktop and the terminal can show provisional edit drafts during generation when access permits. Drafts never apply changes. With syntax checking enabled, local punctuation repair now runs by default across hosted and local models. It reports repairs and preserves the tier's existing advisory or refusal policy on abstention. Set `edit.auto_repair.enabled = false` to opt out. Coach repair remains opt-in on blocking tiers only.
- Custom Type buttons can update a record directly or propose a request for review before sending it to the Type chat.
- Custom Type apps can request streaming text generation, Browser sign-in, publication through the Type chat and routine drafts. Each action requires review.
- Improved shell failure grouping and historical evidence hints. Turn metrics now distinguish direct artifact reads from possible repeat work and measure task-aware preview candidates without changing live previews.
- Desktop Types preserve the original answer before extraction. Sources compares headings and links with current items; History restores earlier versions. Built-in layouts add linked views, dated metrics, reusable templates and one-time refresh requests. Agent writes now require fresh Type screenshot evidence or report a visual review gap.
- Shell failure digests recognize Rust panics with numeric thread IDs and preserve assertion details that cross the initial test-output cutoff.
- Dial guides edits toward brief comments about contracts and non-obvious decisions. Reviews tie comment findings to concrete risks. No model-quality improvement has been measured.
- GitLab Duo Agent workflows now use Dial-specific agent, prompt and tool identifiers.
- Provider fixes after an audit against provider documentation:
  - **Cloudflare AI Gateway** and **Snowflake Cortex** requests now reach the documented `/v1/messages` URL after sign-in. Cloudflare authenticates with `cf-aig-authorization` and Snowflake with `Authorization: Bearer` instead of `x-api-key`. `SNOWFLAKE_ACCOUNT` is now read.
  - **Anthropic**: once a message has started, keep-alive pings hold the stream open for up to 10 minutes, so a slow first token no longer stalls and retries. `anthropic-version` is sent once. Claude sign-in accepts a pasted redirect URL or code when port 54545 is busy.
  - **OpenAI / ChatGPT / Azure**: reasoning requests ask for summaries (`reasoning.summary: auto`). Codex WebSocket requests carry the same identity headers as HTTP, plus turn-state echo. ChatGPT sign-in uses a device code over SSH or when port 1455 is unavailable. Azure accepts `/openai` bases, and an Azure provider with no `base_url` now loads from `AZURE_OPENAI_BASE_URL`/`AZURE_OPENAI_RESOURCE_NAME`. xAI gets `x-grok-conv-id`; Meta handoffs drop tools instead of sending `tool_choice: none`; abliteration and Sakana skip encrypted reasoning and the idle limit.
  - **Chat Completions**: thinking uses each host's own switch (Z.ai, Qwen/Alibaba, NVIDIA Qwen, Kimi/Moonshot, Xiaomi, Venice, Cline, OpenRouter `reasoning`). OpenRouter `reasoning_details` are replayed to the same model. DeepSeek and Kimi cached tokens are counted. Mistral tool-call ids are normalized; Cerebras and Featherless no longer receive `stream_options`. `stepfun-cn` reads `STEPFUN_CN_API_KEY`. Fireworks receives full `accounts/fireworks/models/…` ids, ClinePass receives `cline-pass/…` ids and ZenMux receives `max_completion_tokens`. Hyperbolic uses its current `api.hyperbolic.ai/inference/v1` URL.
  - **GitHub Models** was retired by GitHub on 2026-07-30 and is removed from the catalog; a saved selection reports that instead of failing obscurely.
  - **Amazon Bedrock**: turns without tools but with tool history now succeed (for example `/btw`); adaptive thinking is summarized; context, guardrail and filter stops are mapped; `AWS_BEARER_TOKEN_BEDROCK` is read; tool-result images are moved out for non-Claude models; effort, region and cache TTL follow the model. Orphaned `bedrock-mantle` catalog rows were removed.
  - **Google Vertex**: native history survives token refresh; priority uses the Vertex header; explicit Gemini caching is skipped on Vertex and cache failures no longer abort a turn; Express API keys always use the global host; the global and `us`/`eu` multi-region locations work; Claude on Vertex uses `:rawPredict` when not streaming.
  - **GitHub Copilot** routes Claude models to Messages and GPT-5+/MAI/Grok models to Responses, sends initiator and vision headers, supports GitHub Enterprise sign-in and reads `COPILOT_GITHUB_TOKEN`. **GitLab Duo** routes GPT models through the OpenAI proxy with upstream model ids, uses the gateway's `/v1/messages` path, caches its access token and reads `GITLAB_TOKEN`. **Cursor** accepts history images, retries a refused conversation once on a new id and reads `CURSOR_ACCESS_TOKEN`/`CURSOR_API_KEY`. **Factory Droid** sends a Bearer token. Sign-in providers with only an environment token or saved key now list their models without signing in.
  - **Ollama**: a `/v1` base URL works for chat; Ollama Cloud caps `num_predict` at 393,216 and drops replayed thinking; minimal/xhigh efforts are mapped; mid-stream errors keep the server's message; an empty `length` finish reports a context overflow.
- In the terminal, Esc now stops a running turn once nothing is left to close (menus, search, choosers and panels still take Esc first), including a repeated Esc while a slow stop is in progress. Esc and Ctrl+C also work while a request waits for a provider slot. Idle Esc is unchanged.
- In Desktop, Stop and Esc pressed right after sending are honored: before the engine has the prompt, the prompt is returned to the draft; after that, the stop is sent once the turn starts.
- OpenAI-style streams (Chat Completions, Responses, Codex WebSocket) that request reasoning wait up to 5 minutes for the first event and during silent reasoning instead of stalling after 60 seconds. Requests without reasoning keep the 60-second limit, and Stop still ends the wait at once.
- Local context filtering now tracks preview savings after artifact reads, avoids folding requested artifacts again in the same turn, and preserves more targeted historical locations. Behavior search can break lexical ties with aliases. Shell filtering recognizes repeated blocks and more late test failures. These changes require no separate scoring service.
- Computer helpers can recheck saved window owners, discover accessible browser tabs, query structured accessibility trees and verify an activation against an expected result. Pointer helpers also accept `{x,y}`; `help()` shows signatures.
- URL reads support paged results with cache and partial-response indicators. Web search can target domains separately, and session search can narrow results by role and tool.
- Chat Completions requests (including strict OpenAI-compatible providers such as Groq, Apple on-device helper, and remote `/chat/completions` compaction) now strip every internal `dial_*` message property (such as `dial_mode_notice`, `dial_client_context`, and `dial_identity_context`) before sending messages over the wire.
- Dial describes Eval as a persistent workspace for calculations and data processing, and Shell as the way to run external programs. Python and JavaScript cells can reuse positive and negative examples with `dial.cases` and report failing positions in one check.
- Batching tips are labeled as Dial notices and no longer displace task or completion reminders.
- Unattended runs now mark unsupported delivery claims incomplete after one verification request for edits or unchecked work with unread inputs. Current shell passes appear in coverage without counting as named requirements.
- Unix shell inspections that discard stderr with `2>/dev/null` no longer invalidate current verification evidence. Displaying output still does not count as a passing check.
- Dial recognizes conditional exit checks in inline Python and Node commands, plus `grep --quiet` and `jq -e`. Printed assertion examples in literal snippets no longer count as checks.
- Simplified built-in tool guidance and combined overlapping verification prompts.
- Observation pacing is now advisory-only on all routes: long observation runs on lean local turns and workers still receive a progress cue without ending the turn incomplete.
- Switching a session from a local default model to a hosted model (including Antigravity CLI) now updates the active local/lean profile and offered tools (`ask`, edit grammar, and local-route state) instead of staying stuck on the startup config.
- Desktop can assign local Omni to Decision before server startup on older engines that support dedicated decision services.
- Desktop dims chat backgrounds evenly instead of adding a dark strip behind messages.
- Dial accepts raster `:img` reads and case-insensitive path globs, shows unread edit boundaries, preserves Node test exceptions and adds browser selector timeout evidence. History separates tool errors from blocked calls, failing commands/checks and turn outcomes. Connector guidance uses discovered names and flags Railway CLI prerequisites.
- Settings adds user-marked safe restore points (excluding credentials, approvals and replay keys, with preview and confirmation before writing), actionable provider/model failure classification with locality-preserving alternatives, and structured failure/request status codes in redacted health diagnostics.
- Agent compaction and recovery add qualitative context-health assessment (`healthy`, `noisy`, `pressured`, `critical`) and explicit continuation policies that never auto-resume after user cancellation or missing approvals.
- Desktop upgrades Economy mode to three Performance Profiles (**Economy**, **Balanced**, **Performance**), adds deterministic live/away task summaries, evidence-backed project impact hints, checkpoint file-set comparison, and opt-in project verification command preference suggestions.
- Desktop saves compatible chat, decision, embedding and image choices directly from the model inventory. Picking a model no longer runs a test request, and saving roles no longer forces a provider scan.
- Turn results now distinguish observed main-model successes and failures from attempts and retain the last successful model label when available.
- Desktop remembers panel visibility, serial port and console defaults, VM provider order and setup detail preferences on this device.
- Desktop prefers on-device chat models, skips failed checks and no longer treats a favorite alone as authorization for a metered API. Configuration migrations defer writes when either saved layer has changed.
- Stalled turns receive targeted recovery advice. Compaction prioritizes unresolved checks, and verification distinguishes skipped work from failed runs.
- Failure triage by an assigned decision model can now read a counts-only `check_state` fact and, once outcomes exist, how earlier triage choices worked out (`precedent`) before choosing. Chat decision models request at most two facts; Omni and TypeSafe receive them with the context. Cached triage answers are reused only while the facts they read are unchanged.
- Unattended completion no longer counts a masked shell check (a check whose failure is swallowed, such as one ending in an `echo` fallback) as examined output, so a swallowed failing check cannot complete the run.
- Desktop adds active-chat filters, grouped notifications, interrupted-turn review drafts, checkpoint comparison and multi-file restore.
- Settings adds recent changes with limited undo, local chat diagnostics and Economy mode. Project understanding highlights evidence gaps, and repeated model choices can prompt a project-default suggestion.
- Desktop adds **Serial boards** and **Virtual machines** under Settings → Features, with shortcuts to Boards and the VM picker.
- Desktop lists signed-in providers and saved API keys at the top of **Providers & accounts**, with a **Manage** shortcut for each.
- Desktop keeps the provider with the default chat model, recovers unambiguous older selections and chooses an available model when unset. Architecture model now shows a single checkmark for **Follow main model**.
- Desktop lists pinned chats first, then chat folders, then the remaining chats. Keyboard shortcuts follow the same order.
- Desktop groups Companion chat and Routines in matching outlined rows, shows the active routine count and separates sidebar sections with dividers.
- Desktop keeps routine result chats out of the sidebar. Choose **View** on a routine to open its latest chat.
- Schedules can run at set local times: `dial schedule add "…" --at 08:00 --days weekdays` (also `/schedule add` and the `add_schedule` RPC `at`/`days` fields). A time missed while the computer slept runs once if a scheduler sees it within six hours; older ones are skipped. `list_schedules` reports `next_run`. In Desktop, **Routines** under Companion chat creates them with a prompt, a time and day picker and a preview of the next runs.
- Desktop Settings groups pages under General, Models, Agent and System. Related pages are tabs of one menu entry: **Features** holds Companion, Voice, Types, Identities, Routines and Schedules; **Appearance** holds Notifications and Keyboard; **Tools** holds Safety & permissions and Checks; **Model settings** holds model behavior, Compaction and Images. Model library is now **Local models**. Links to the old page names still open the same page.
- Settings → Features → Routines lists every routine with edit, remove and an on/off switch for each, a switch for all routines, and a sidebar toggle. RPC `add_schedule` accepts `paused` and `replace` (with an existing `id`) to pause, resume or edit a schedule in place, keeping its run history.
- Desktop no longer pops the Browser panel open when the agent opens a page while the panel is out of sight. The page loads in the background and the panel buttons light up, as intended.
- Safer defaults: secret masking (`secrets.enabled`) and shell undo snapshots (`shell.undo_snapshot`) are now on; peer wake-ups (`coordination.auto_wake`) and semantic memory auto-retain (`memory.semantic.auto_retain`) are now opt-in. Settings saved explicitly in `settings.toml` keep their values.
- Host computer use tries background actions first and requests foreground control when needed. Enable **Background only** in Tools → Computer use to prevent interactive fallback.
- Computer use can verify up to four background accessibility actions in one call, look up controls before capturing pixels, and show compact in-memory previews. Combined observations overlap encoding with accessibility reads, and verification waits adapt to response time.
- Dial shows generation when Anthropic opens its first response block, before buffered thinking or tool arguments arrive. Esc and Stop no longer wait for a pending model DNS lookup.
- Right-click a Desktop Identity and choose **Export Identity…** to save its definition and resources as a ZIP.
- Desktop groups MCP setup under Settings → Connectors. Browse curated categories, review setup and credential requirements, load more catalog results, sign out of remote servers, or mention an enabled connector in a draft with `@`. Disabling a server now asks for confirmation.
- One-click connectors: **Connect** in Settings → Connectors adds 53 hosted apps and opens their browser sign-in without an API key. They include Notion, Atlassian, Linear, GitLab, Stripe, PostHog, Zapier, Miro and Granola. Notion and GitLab now use their hosted OAuth servers instead of integration tokens. Remote MCP sign-in also works when a server publishes no protected-resource metadata, as Atlassian does not.
- Block connector tool calls for the running session without disconnecting the server. Desktop hides blocked connectors from `@` suggestions; the engine enforces the deny rule even in automatic mode.
- Desktop keeps changed files visible under tool calls, preserves line counts on replay, and uses recorded net changes for turn totals when available.
- Screen replay skips repeated encoding and slows to one sample per second on a still screen. Desktop engines share compatible microphones. Use [Record replay only in Desktop](docs/configuration.md#screen-replay-replay) to avoid duplicate capture in standalone sessions. Hidden Desktop windows suspend decorative video and unnecessary status updates.
- Desktop lets you click directly in a text file preview to edit it, without a separate **Edit** button.
- Desktop truncates long tool targets before they can squeeze names like **Read** and **Search** onto multiple lines.
- Desktop shows image models under expanded provider headings and saves compatible image routes without requiring a test generation.
- Desktop asks before enabling Screen replay, system audio or microphone capture. Screen and sound share a single macOS Screen Recording permission request per Desktop launch, without prompting on startup.
- `verify` with `targets: ["failed"]` now reruns a failed reproduction even if the same command later passed in a shell. Only a passing verification run clears the failure.
- Desktop voice offers **Send Now** on active and paused local drafts. Dial checks the words before sending and asks for another click if they change. Steady low hum is less likely to keep “Hearing you…” active. Complete held sentences can still recover after a short pause.
- Companion reads research follow-ups once when spoken replies are on, even with the microphone listening. It waits for active speech and transcription to finish and keeps background follow-ups for the selected chat.
- Desktop Settings → Providers lists stored subscription accounts correctly again. It had shown each line of the engine's JSON reply (`{`, `},`, `]`) as a separate account with **Use this account** and **Remove** buttons. Saved accounts were never changed, so the list is correct after updating.

## [0.4.11] - 2026-12-17

- Restored the earlier guidance for computing and checking generated files in one `eval` cell. Tool permissions and runtime checks are unchanged.
- Unattended data tasks distinguish generated outputs from inputs and ask for an independent value check. Shell recovery recognizes disposable SQLite copies and repeated script failures. Local binary reads give selector guidance, and benchmark traces classify tool failures without saving their text.
- Eval advertises required cell arguments and points to the callbacks actually available. Grouped tools give clearer correction guidance. Web search skips repeated provider refusals, and Desktop distinguishes invalid calls, unavailable providers and expected command exits from failed checks.
- Unattended runs no longer retry solely for unchecked effects when completion evidence is off. The unread-input reminder can show a bounded, masked sample of the record layout.
- Companion now minimizes to a tiny draggable pill with unread, work and capture indicators, direct stop controls and a redesigned expanded chat.
- Desktop adds Chat, Development and Focus layouts, adjustable transcript type and background blur, request bookmarks, collapsible answer sections, compact activity receipts, attachment chips and a live voice dock.
- Live voice detects quiet speech that previously left Dial showing “Listening” despite a positive speech detection.
- Live voice boosts quiet, detected microphone speech for recognition and reports stalled audio streams after five seconds without samples.
- Live voice confirms microphone samples before showing readiness, follows native default input changes, and retries foreground system capture with bounded backoff. Desktop shows input and recovery cues.
- Voice adds fast, natural and patient pause styles, better echo rejection, offline MLX vocabulary profiles and worker recovery, matching draft reuse, spoken code pronunciation, interruption of stale side replies, timing diagnostics and endurance replay.
- Windows: owner-only durable writes (Desktop browser endpoint, session previews) create a missing parent directory owner-only instead of failing with "private creation requires a protected parent directory".
- Harness loop and tool-surface improvements: unattended runs now use an 11 KiB core schema budget (deferring `glob` and `eval` alongside session helpers while keeping them loadable and directly callable); loop-breaking advisories (`RepeatGuard`, `EditChurnGuard`, `StallGuard`) are delivered as separate transient harness turns via `NoticeBus`; repeated identical tool calls at the loop threshold temporarily withhold the looped tool from the next request's schema; `CallCycle` now detects period-4 cycles; committed file edits reset failure streaks and red test runs no longer escalate failure streaks; completion nudges are capped at 2; zero-LLM `Shake` compaction runs first on default routes; per-hop prompt `cache_read_delta` and cache-drop diagnostics are recorded; and non-hashline `edit` adds deterministic multi-tier matching (trailing/trimmed/collapsed whitespace, Unicode-normalized, and stripped `LINE:` prefixes) plus a post-edit current-state hint.
- Focused `make test-module` runs skip the CLI build for ten more libraries that do not use the embedded shell.
- Removed the fox from the Moonlit Bamboo background.
- Slim CLI builds no longer compile Tokio or Futures for disabled integrations. Default builds retain all capabilities. See [optional integrations](docs/release-and-install.md#faster-builds-and-optional-integrations).
- CLI builds share SHA-256 and XZ implementations across integrations and reuse Desktop’s channel library. Linux desktop input uses the existing XXH64 implementation.
- Embedded shell builds reuse the existing LRU cache library and exclude Brush’s snapshot test framework. Slim macOS builds request only the Apple framework bindings needed for clipboard support.
- Automatic adaptive reasoning can lower effort after productive tool rounds. Dial also detects dense reasoning loops earlier, folds more repeated observations and accepts combined verification batches above 16 targets while retaining each call's limit.
- Dial skips automatic coaching and live round reviews when no step remains to use the advice. Session review prompts now report each metric once.
- Background waits can yield to other job and worker results, and plans can declare `depends_on` to surface independent work before waiting. See [background jobs](docs/background-services.md) and [plans](docs/tools.md).
- Four reusable parts of Dial are now standalone crates prepared for crates.io: `dial-json-repair` (repairs the JSON models write for tool arguments), `dial-redact` (secret detection and redaction for text and JSON), `dial-tool-calls` (reads tool calls that open-weight models write as text and renders requests in each family's text tool protocol) and `dial-hashline` (tagged line-anchored reads and the `PUT`/`CUT` patch grammar). Dial consumes them from the workspace; tool behaviour and module paths are unchanged.
- `eval` code cells now require `language=py` or `language=js`. Missing languages and obvious syntax mismatches get a correction before any code runs.
- Local phase thinking now switches off for interrupted reasoning retries and no longer carries a plan change past a failed round. Session review avoids repeatedly redacting the same reasoning excerpt during streaming.
- Rust verification focuses nested test files and avoids duplicate runs when a broader target covers them. Security, schema and shared-directory changes select the owning target. See [focused tests](docs/rust-focused-tests.md).
- Verification plans reject execution arguments, standalone acceptance checks reject mixed registrations, and ambiguous Computer window filters report candidates rather than choosing one. Oversized plan text and partial unloads of shared tool owners are refused instead of silently changing state.
- Desktop agents can edit or delete Identities selected in other chats. Deletion still requires confirmation and returns affected chats to the default. The agent lock and approval rules still apply.
- A context overflow no longer stops with "compaction could not make room (immutable ... cannot fit)" when history compaction could have helped. The provider's prompt count now scales with the request after compaction instead of charging the whole gap measured on the full history to the fixed context. When overflow compaction still cannot make room, Dial retries once with lean instructions and tools (releasing discovery-loaded tools; explicit loads and `tools` discovery stay) and, for a fixed-context overflow, the compaction response reserve. The stop message no longer suggests "continue" when nothing can shrink. [Agent loop](docs/agent-loop.md).
- Desktop automatically moves abandoned blank chats to Recently Deleted instead of showing an Empty chats section.
- RPC `auth_accounts` now supports listing, selecting and removing individual ChatGPT accounts with `provider: "openai"`. The terminal provider panel honors `DIAL_SUBSCRIPTION_AUTH_HOME` for Claude and ChatGPT.
- Terminal: long lookup runs collapse around the first and latest targets, routine lookup answers close in one line, and prompt history shows matches in context. Queue shortcuts follow the active input and steering previews stay readable in split panes.
- Live workers now share a session team board. `message` takes an optional `kind` (`finding`, `question`, `blocker`, `answer`, `interface_change`) that posts to the board and routes by kind. New workers get a board digest. Mutating workers claim the paths their scope names, with overlaps reported at start and published to project peers. Identical check commands reuse or await a teammate's run on the same source tree. Workers reach project peers by asking the parent to relay. `tasks[]` starts accept `after` dependencies that pass each prerequisite's `task-N/result`. Worker results and benchmark `worker_execution` report collaboration counters. The new `task_board` RPC method returns the board. [Subagents](docs/subagents.md#team-board).
- Team board posts are stamped with the revision of each workspace file their text names (for example `src/lib.rs:12-40`). When a cited file changes or is removed, the worker digest marks the post stale and `task_board` lists the paths in `stale_cites`. [Subagents](docs/subagents.md#team-board).
- Desktop adds **Moonlit Bamboo** under Appearance → Background, with a high-resolution animated grove and a still scene for reduced motion.
- Desktop: a chat whose engine was busy when Desktop registered its Identity tools now registers them again before the next prompt. Previously the refusal was ignored, so the agent could not find `identity_manage` and fell back to other routes.
- Terminal turn recaps wrap follow-up shortcuts with their labels instead of cutting off actions. Narrow panes also show the shortcuts without a frame.
- Desktop model picker now supports favoriting models (in-place star toggle, `Ctrl+F` shortcut, a `Favorites` filter pill, and `Favorites` + `Recent` sections sorted to the top of the list), persisted in the engine's `model_favorites` setting so favorites stay in sync with the terminal UI.
- An agent that calls an eligible tool it has not loaded no longer needs a separate load step, even when the call shares a reply with other calls (including a `tools` load) or uses an alias of the tool's name. The system prompt, skill hints and `tools` discovery now say to call such tools directly, in no more prompt text than before; local models, plan mode, pinned tool lists, request hooks and hermetic runs keep the load-first wording. Unloaded tools, restricted offers, approvals and the sandbox still apply. [Tools](docs/tools.md).
- Removed the unused, unpublished `dial-tool-api` crate and its `dial_tools::api` re-export. Built-in tool schemas and wire contracts are unchanged.
- Saved conversations now replay original prompts, provider reasoning and worker tool results consistently across the Rust client, terminal and ACP. [Client contracts](docs/client-contracts.md).
- Consolidated shared low-layer primitives (`dial-core::text`, `dial-core::platform::{atomic,lock,git}`, `dial-core::runtime::{cancellation,supervisor}`, `dial-llm::llm::wire_exchange`, `dial-protocol::{events,transcript}`, and typed settings schema metadata):
  - Native compaction now uses the shared remote auth/retry recovery path (`prepare_remote_auth` / `recover_remote_attempt`) for OAuth refresh, account failover, and cooldowns.
  - ACP session replay now classifies harness-written `user`-role records via `dial-protocol::transcript` so internal summaries, reminders, and worker results never replay as user messages.
  - Desktop preference and metadata writes now use crash-safe, concurrent-safe durable atomic publication (`dial_core::platform::atomic::write_durable` / `write_durable_owner_only`).
  - Terminal UI now handles `background_compacting` in its status line alongside foreground activity.
- Managed embedded shells on Unix stop when their direct owner disappears, so an interrupted session does not leave a shell loop running.
- `cargo xtask test-logic` rejects missing or unknown `--only` values instead of silently skipping checks for an unknown section. The web suite now includes live pointing, browser capture and computer worker contracts.
- Grouped agent and provider scenarios by behavior, shared repeated platform test filters across manifests, and separated browser tests from Desktop logic discovery. Python discovery now includes offline benchmark and release-policy tests.
- Desktop again lets you read earlier turn results during a running reply. Checkpoint comparison and restore still wait for the turn to finish.
- Test cards in the transcript keep test errors separate from test failures. A pytest run with setup, teardown or collection errors now counts them (`1 failed · 1 error`), lists erroring tests marked `error` with their reason, and no longer falls back to the raw log when every problem is an error.
- Desktop's Context popup now shows one Model context control and the compaction trigger, instead of separate local and hosted context defaults.
- Verification shares identical input scans within a pass and coalesces equivalent adjacent acceptance checks in a batch of edits.
- Background cleanup budgets idle Cargo caches per workspace. Embedded shell hosts now use two runtime workers instead of one per CPU.
- Voice releases idle recognition models after two minutes and avoids repeated draft decoding for clients that only need final transcripts.
- Live voice reuses a resident MLX Whisper recognizer for streaming drafts and final transcripts on Apple Silicon with Dial-managed weights and runtime.
- Live voice keeps the local turn models loaded between requests instead of launching Python for every audio and transcript check.
- Live voice checks for speech as microphone audio arrives and starts [turn checks](docs/voice.md#speech-timing) sooner for short requests, with more time for pauses in longer speech.
- Desktop [voice mode](docs/voice.md) shows live drafts, separates microphone and playback controls, and keeps microphone errors visible even if they arrive during startup.
- Automatic [voice turns](docs/voice.md#speech-timing) now require local speech and completion models. Install them separately with `python3 scripts/setup-turn.py`. Silence alone no longer sends a message.
- Dial starts background summaries earlier in fast-growing chats and keeps working past the planning threshold when the model still has room. Desktop shows background compaction alongside the current activity.
- Desktop shows when a long conversation is being compacted instead of reporting an idle model wait. Dial asks for shorter summaries while preserving open work and essential evidence.
- Opening or reconnecting Desktop no longer saves blank startup chats. Drafts and explicit New chats remain discoverable. Idle maintenance skips empty chats. Companion avoids reopening retired chats for text-only or throttled notices.
- Desktop pages long chat histories, searches titles and messages together and jumps to earlier requests. Repeated answers fold without hiding warnings. Turn summaries distinguish verification from tool receipts. The composer, settings and workspace adapt to narrower windows.
- Desktop opens turn diffs and matching checkpoint previews directly, remembers review position, and puts Git comparison and questions beside the diff. Attachments, file actions, chat pinning, plans, send options and settings take fewer steps to use.
- Desktop groups routine tool calls, clarifies running turns and attachments, and makes long chat titles easier to scan. Settings shows default comparisons and collapsible categories. Files, diff navigation, terminal status, notifications, search recovery and confirmation dialogs are clearer in compact windows.
- Desktop Changes keeps filenames visible ahead of long folders, supports keyboard navigation between Git views and confirms path and diff copies.
- Checkpoint review stops formatting oversized diffs at the existing 24 KiB limit instead of building the entire rejected result.
- Desktop restores accessible speaker markers for voiced messages and bounds checkpoint previews before sending them to the webview.
- Desktop keeps unfinished chat, Type and Identity names intact while updates arrive.
- Quick Open keeps file matches visible while refining a search and ignores unrelated chat updates.
- Changes refreshes only when the comparison changes and rechecks checkpoint identity before restoring.
- The command palette shows up to 12 chats before typing and searches the full list on demand.
- Structured settings unlock after unsuccessful saves without losing the draft.
- Enter and Tab wait for pending file mentions instead of sending a message or leaving the composer.
- Unanswered question drafts survive chat switches in memory, and submission waits for image reads.
- Desktop hides the native Browser behind dialogs, command results and the Identity editor.
- Context menus return keyboard focus to their opener. Types and Identities expose a More actions button.
- Removing an Identity document, link, file or action now asks for confirmation by name.
- Identity refreshes retain unsaved fields on surviving resources.
- Changes retains the open diff and scroll position across inspector tabs.
- Desktop prepares engine registration alongside window startup and shows the window before Companion setup.
- Voice setup briefly reuses ready checks and shows dismissible progress during setup.
- Desktop avoids fetching every chat page after supported rename, pin and turn updates.
- Identity imports reject oversized drops before reading, run off the UI thread and report individual failures.
- Large diffs show a bounded preview and disable hunk actions on partial content.
- Turn summaries load recorded patches when each file is first expanded.
- Firmware build logs update in batches and flush the last output before showing the result.
- The App pane pauses guest frame requests while hidden and catches up when shown.
- Desktop keeps edits typed during a save, queues terminal input during startup and shares only the selection or visible terminal rows. Files reports incomplete content searches.
- Desktop reduces repeat work in long chats, Companion, project searches and draft saves. Keyboard selection in grouped pickers follows focus, and Recently Deleted reports partial failures in bulk deletion.
- Chat Live can share an existing App guest and let you approve one guest-only click while guidance streams. Dial checks the guest screen again before sending input.
- Live previews can mark a tentative target while a typed answer streams. Only the final answer can trigger progress checks or desktop highlighting.
- Live picker shares can opt into tool-free checks on large changes, including unmarked scenes (30 checks or five minutes per typed request). Companion adds global hold-to-talk during Collaborate shares and display-only local speech drafts.
- Desktop Live chat and Companion add tool-free Dry run and manual or opt-in progress checks. Picker shares can follow up to five marked steps per typed request. Take over or Esc in chat ends sharing and requests cancellation of the running turn.
- On macOS, physical input interrupts foreground computer actions and releases task control.
- Desktop Live requests a slower picker preview between snapshots, points inside chat and Companion previews without moving the mouse, and clears old targets when a new request starts.
- Dial pauses idle headless browser scripts and automatically retires unused drivers after ten minutes. On macOS 14+, single-display Screen Replay scales large frames before transfer to reduce CPU and memory traffic.
- Desktop labels composer actions, compacts Live sharing, improves chat selection and heading contrast, and keeps Live instructions and pointing markers out of titles and replies. Completed response statistics are collapsed and empty change summaries are hidden.
- Desktop groups recent chats by age, softens built-in artwork behind the prompt, and keeps Live previews and submission status inside the composer.
- Desktop’s main chat now offers [Live](docs/voice.md#dial-live-in-main-chat) with Guide (typed sends without model tools), Act and Collaborate, plus shared capture status and Stop across chat and Companion.
- Companion’s **Live** preview can attach screen snapshots on send or speech detection, show suggested targets, and briefly mark the main display on macOS. Voice snapshots are tied to the utterance that triggered them. [Sharing and retention](docs/voice.md#dial-live-in-companion).
- Live opens a picker preview without encoding a startup screenshot. Stopping during startup releases the stream even if playback stalls or the picker returns late.
- Live returns to the moving picker preview when the screen changes substantially behind a suggested target. The comparison stays on-device.
- With separate consent for each picker share, Live can ask local Omni whether a change looks like an error, completion message or different page. Hints never trigger actions.
- While Companion is open, a global shortcut can show Live sharing choices or stop sharing on macOS, Windows and X11. The in-widget shortcut remains available where global registration fails.
- Computer use can group up to four verified accessibility actions in one approved JavaScript run. `win.act.sequence` stops if the target window changes, control is lost or a step cannot be verified.
- Dial can redirect sustained reasoning without a tool call or answer and reduce automatic reasoning effort on the retry, without changing saved model settings.
- Opt-in local phase reasoning can use `none` for a productive continuation and raise effort after repeated stalls or failures, within declared model capabilities.
- Local artifact verification guidance is on by default. Dial identifies likely constraints before writing, checks literal line rules after edits and focuses repair advice on current failures.
- Dial now checks explicit line requirements against small named files before finishing and asks for a review when a passing check may have missed required punctuation or alternatives.
- Wake word shows that it is listening as soon as the detector hears “Hey Dial”, even when the request follows without a pause, instead of only after the whole sentence is transcribed.

## [0.4.10] - 2026-12-13

- Setup and doctor reuse compatible installed runtimes, including Node.js, Bun and the Python Hub client. Desktop checks for a usable `hf` CLI, and browser setup checks installed browsers before downloading. Explicit launcher paths are preserved.
- Terminal OAuth sign-in keeps authorization links and device codes out of redirected logs. Desktop Type image fields accept only embedded PNG, JPEG, GIF and WebP data, and Windows credential checks reject malformed access-control entries without reading past their bounds.
- Publishing an engine release now starts a separate Desktop release from the same commit when both versions match.
- Desktop Companion no longer treats lost worker telemetry as a stall. It checks journal and live work together and retracts stale stall alerts.
- Desktop chats share live screen and system-audio replay sources instead of starting a pair per engine. On macOS, replay no longer requests access in the background or relaunches a denied helper on a timer.
- Desktop and terminal installs now show download sizes, percentages when known, and separate verification and setup steps. A failed engine update no longer triggers a combined Desktop restart.
- Desktop’s Piper picker now distinguishes installed voices from the saved selection and shows download progress and retry actions.
- Desktop shows wake-word standby, detection and live request transcription above the composer in regular chats as well as Companion.
- RPC prompts no longer fail as `busy` when they arrive while a brief idle request, such as a task status poll or host tool registration, is still running; they wait for it instead.

## [0.4.9] - 2026-12-12

- CI now shares compiled Rust tests between shards, batches native library checks and routes documentation, Desktop CSS and Python SDK edits to focused checks. Linux push jobs support an optional larger runner.
- Monitor prompts now support **Always allow…** for the session or project. Desktop uses the same label for all reusable permissions.
- Dial now offers Allow/Deny for missing directory access on more native tool paths, including Git working directories and code navigation. Full auto grants ordinary paths without a prompt.
- Full auto now grants ordinary external directories and arms background watches without prompting, including watches on external logs. Protected storage and explicit policy restrictions still apply.
- Desktop Types now gives models a short runtime summary for new apps and a save-only path for existing apps. The full build guide is available on demand.
- Type apps can use HTML bindings to render and edit saved items and remember settings without writing JavaScript.
- Desktop builds searchable Types with generated forms directly from fields. Choose a collection, tracker or cookbook, or supply custom HTML for specialized apps.

- Eliminated first-use setup blockers across TUI, CLI, and tools: wired `setup_blocker` and prerequisite auto-bootstrapping (`uv`, `node`, `model-downloads`) into `/setup`, first-turn local runtimes, `/models`, `/settings`, and npm/uv LSP recipes; resolved and auto-installed Dial-managed `node`/`uv`/`bun` runtimes for MCP servers, browser, and computer-use workers; defaulted Piper TTS voice selection and offered inline dictation enablement/setup on first voice press; added auto-Chromium provisioning for HTML/Markdown page rendering, embedded `rusqlite` fallback for `db_query` SQLite, managed DAP lookup plus `debugpy`/`qemu`/`tea` recipes, `dial omni install` fallback via Dial's downloader, interactive `term.suspend` OAuth prompts for terminal-input providers in `/providers`, automatic Chrome browser-relay extension extraction, macOS Privacy pane deep-links on `/computer on`, inline `/models`/`/roles` and `improve.enabled` transitions for `/setup presets` and the Compute Panel, and `capabilities.rs` detection of Dial-installed local runtimes and `~/.dial/plugins`.

- Fixed false ChatGPT account policy errors when selecting a signed-in model through `--models` or saving project picker choices. Stale account selections and unauthorized explicit pins remain blocked.
- Desktop returns immediately when a guest screen is requested during startup and reports virtual Mac companion timeouts instead of a closed control channel.
- Removed unused configuration fields (`[mcp_settings]`, retired `[laya]` settings, DAP `launch_defaults`/`attach_defaults`, and `bash_interceptor.patterns[].allowSubcommands`) and the unused desktop workflow scorecard module; existing config files carrying those keys migrate automatically on load.
- Fixed `autoresearch` to run benchmarks in the caller's workspace with bounded timeout/cancellation and regex metric extraction, isolated per-call cancellation tokens for concurrent `image_search` calls, stopped treating `ast_edit` dry-run previews as mutations, added `ApplyPatch`/`patch` path extraction for experience capture, tracked actual subdirectory `cwd` in executable repair evidence, honored explicit `parallel_tool_calls = false` and live `contract_recovery` in reliability gating without requiring `measured_interfaces`, routed Apple Foundation Models through the retry loop with profile sampling, fell back to portable replay on Bedrock replay-scope mismatches, and aligned `/shake` usage with its supported `elide` mode.
- Auto-enabled documented native compaction for first-party OpenAI Responses (`api.openai.com`) and ChatGPT Codex routes, extended adaptive phase reasoning effort to `AnthropicAdaptive`, `GeminiLevel`, and `OllamaThink` profiles, added a Rust checkpoint fingerprint fast-path so `weights.knowledge = true` appends turn observations without spawning Python when checkpoint headers are unchanged, and added a review-gated dismiss lifecycle for recurring-failure lesson proposals (`/improve dismiss-lesson <category>` and RPC `research_action` `dismiss_lesson`).
- Fixed collaboration RPC hosting to honor `collab.allow_guest_answers` and bridged `RpcUi::request_question` to publish and receive guest answers, deduplicated `HostToolSpec` in RPC against `dial-protocol`, exposed rich `dial-commands` descriptors and categories in `get_available_commands`, and added reviewed `stage_hunk`, `unstage_hunk`, `stage_lines`, `unstage_lines`, and `discard` actions to `git_panel` RPC.
- Hardened platform capability probes (`dial-core`) to report Windows `job_object` sandbox limitations accurately, check for installed local inference runtimes on macOS, avoid reporting Linux desktop notifications on headless sessions, and align `dial-learn` plugin lookup precedence with `PluginPaths`; updated Linux `voice.stt.input_device` auto-capture to pass named devices to `arecord`/`parecord`/`ffmpeg` instead of failing on absent native `cpal`.
- Shrunk the RPC `TERMINAL_BASELINE` from 20 to 11 commands by mapping already-served commands (`shake`, `steering`, `laya`, `improve`, `learn`, `marketplace`, `profile`, `providers`, `loop`) to their RPC/client surfaces; made `dial-desktop-companion` screenshot capture types cross-platform with Linux and Windows backends; implemented the `dial-daemon` local Unix-socket IPC server (`SessionHub` + `WarmPoolRegistry` + idle timeout + graceful `--stop`), wired `dial serve` and `dial-client`'s `DaemonConnection`, and added `dial-tool-api` to workspace dependencies and `dial-tools`.
- Desktop prevents Select All from selecting the entire session window, which could freeze long chats.
- Desktop keeps written and [spoken updates](docs/voice.md#read-answers-aloud) visible between compact activity summaries. Open a run in Activity to inspect the work without losing your place.
- [Decision advice](docs/model-routing.md#optional-live-decision-advice) is on by default for explicitly assigned decision models, including existing assignments. Set `decision_advice = false` to opt out of sending task data for live effort, strategy and failure advice. Busy-message classification now uses TypeSafe's typed API instead of chat.
- [Wake word](docs/voice.md) enables local dictation, opens the microphone and prepares the fast “Hey Dial” detector automatically. Settings shows when the microphone is listening. The voice panel shows a live draft and sends only the final request after you stop speaking.
- [Background jobs](docs/background-services.md) return control after three seconds by default for plain session waits and automatic parking. Streaming waits show elapsed time and output size even during quiet builds.
- Desktop’s [Rainy Day Café](apps/desktop/docs/sessions.md) is available for all chats in Settings → Appearance → Background.

- [Wake standby](docs/voice.md#wake-word-standby-in-companion) responds faster to short addresses and supports a local streaming detector for standalone “Hey Dial” via `/setup hey-dial`.
- In continuous [live voice](docs/voice.md#interrupting-a-spoken-reply), “Stop” silences playback without cancelling work. Resume a spoken clip with “Continue”, hear a shorter version with “Short version”, or dismiss it with “Never mind”.
- Desktop can pause replay and microphone capture across its engine sessions without changing saved preferences. Replay status reports the active Hearing fallback for privacy guidance.
- Companion work summaries include project session activity, outstanding approvals, recent delegated outcomes and available agent and background command counts. Exited commands are not assumed to have passed.
- Eval now recommends Python first when available and shows both Python and JavaScript selectors. Existing calls without a language still run JavaScript.
- Eval guidance favors installed libraries over reimplementing complex logic. Node import hints distinguish project packages from built-ins and explain nested dependency resolution.
- SQLite inspection reads private copies with matching WAL data and flags incomplete snapshots. Embedded JavaScript handles binary files directly, failed transfers name both operands, and recovery distinguishes repeated obstacles from changed inputs.
- Dial’s built-in guidance prioritizes solution quality within the requested scope. Write receipts distinguish saved bytes and structure from correct values, and completion evidence counts known syntax-only passes separately.
- Tool calls accept exact zero-fraction integer strings and single complete records for closed record lists before normal validation. Failed reads give byte and encoding guidance, JSON data helpers tolerate a leading UTF-8 BOM, and [tool traces](docs/tool-effectiveness.md) separate explicit repair from requests following errors. Two stalled rounds consisting only of the same withheld retry now stop early.
- Desktop and Companion distinguish a delegated session’s current turn from earlier results. Resuming work supersedes pending announcements; silence or a lost connection is not a completion receipt.
- Tool discovery shares repeated descriptions within a result. [Provider retries](docs/llm-transport.md) report whether the scheduled wait came from a provider hint or automatic backoff.
- Dictation and live voice ignore loud broadband noise such as hiss when detecting speech; that noise no longer raises the opening speech threshold or keeps dictation recording through pauses.
- Desktop [wake words](docs/voice.md#wake-word-standby-in-companion) route “Hey Dial” and named Identities to the selected chat. “Hey Companion” and named Companion chats still go to Companion.
- Selecting [Omni for Decision](docs/model-routing.md#local-d1-omni-2b) starts the installed local model on the first user turn. The transcript shows successful decisions or how to recover if unavailable.
- Desktop voice setup respects selected recognizers, speakers and custom Whisper.cpp paths. Reopening [Companion standby](docs/voice.md#wake-word-standby-in-companion) rechecks the current local recognizer, and new replies use saved speech settings.
- Screen replay captures up to 10 frames a second (`replay.fps`, default 4, previously a fixed 1), shares memory between identical frames and thins history older than a minute. Replay sheets favour the biggest and briefest changes, outline what changed and say where; `sys://screen/burst/<anchor>` shows every frame of a fast moment. Replay transcripts send whole phrases with padding to the recognizer, ignore steady background hum and short clicks, flag stock phrases recognizers invent for short sounds and repeated loops, and mark microphone lines that are the speakers' sound picked up again. [Screen replay](docs/configuration.md#screen-replay-replay)
- Agents can now tell what a replay sound was. On macOS, Apple's built-in on-device classifier names non-speech sounds in the replay timeline (door bell, dog bark, typing, music…), with confidences and measurements such as length, pulses, pitch and onset, instead of passing them to speech-to-text; brief clicks are listed too. The new `sys://screen/sound/<anchor>` view adds labels over time, the frames on screen, and the audio itself for models that take audio input, after confirmation. Other platforms can plug in an offline classifier with `DIAL_REPLAY_SOUND_CLASSIFIER`. Tool results can now carry audio to audio-capable models. [Screen replay](docs/configuration.md#screen-replay-replay)
- A new **Hearing** (`listen`) model role lets any conversation model hear replay sound: when the main model cannot take audio input, the Hearing model (for example Gemini) listens to the clips from `sys://screen/sound/<anchor>` and its account joins the result. Model profiles can now declare `audio` and `video` input for models the catalog does not describe. [Model routing](docs/model-routing.md)
- Local decisions now use optional LiquidAI d1-Omni-2B via llama.cpp on macOS, Linux and Windows. Legacy Laya decision roles migrate without downloading weights. Omni adds retrieval and Companion evidence hints and requires high confidence to split busy messages. [Setup and migration](docs/model-routing.md#unified-decision-role)
- Parked agent turns can receive early background build diagnostics before exit, and approved watches collect during active turns and idle cooldowns. Routine output does not start model requests.
- GitHub Actions watches can wake a parked agent on the first failed job, before sibling jobs or log downloads finish. An opt-in signed webhook can reduce detection latency; polling remains available.
- Release packaging pull requests use GitHub auto-merge, so slow CI no longer times out the release job. Required checks still gate the merge.
- Identical failed tool retries now prompt a different diagnostic without waiving required verification. Shell guidance recommends bounded downloads and checking progress before waiting again.
- Remote provider requests share rate-limit cooldowns per route within a Dial process, and preserve the throttle error when a retry cannot fit the remaining budget.

## [0.4.8] - 2026-12-10

- Fixed post-inference completion suffixes (such as the visual-inspection note) splitting into a separate assistant bubble and causing Desktop’s work fold to hide the real final reply.
- Computer use adds verified desktop actions (`win.act.press`, `win.act.fill`, `win.act.saveExport`) with precondition checks (window bounds, focus, title, unambiguous targets) and typed `verified`/`not_applied`/`unknown` outcomes, session task records (`desktop.task.*`) for recovery and exact-blocker handoffs, and an end-to-end PDF export workflow and failure-driven scorecard suite.
- Desktop’s Changes panel shows the current file when a Git or chat comparison is unavailable or empty, and opens the file directly in the built-in viewer and editor.
- Windows computer use rejects screenshots taken across a window move or resize and avoids walking unneeded UI Automation children in shallow accessibility snapshots. [Windows](docs/windows.md#computer-use-in-dial-desktop)
- Computer-use screenshots identify their target ID, app and window title to help distinguish side-by-side windows. [Windows](docs/windows.md#computer-use-in-dial-desktop)
- Local inference gets one focused follow-up when a Session Activity retry keeps reasoning without an answer or tool call. [Agent loop](docs/agent-loop.md)
- Companion wake standby recognizes “Hey Companion” and can switch to another named Companion chat in the current project. [Voice](docs/voice.md#wake-word-standby-in-companion)
- Manage multiple Companion chats from the header: create with **+**, then right-click any chat to rename or delete it. The Identity pencil editor also lets you set an addressing name separately from the display title.
- Screen replay, like a game recorder's instant replay. It is optional and off by default; turn it on under Settings → Overview. When it is on, the last few minutes of the screen are kept in memory only, at one frame a second. Agents can look back with `read sys://screen`, and the composer's replay button attaches the replay to a message. A separate **Replay sound** switch (off by default) also keeps what the computer played, never the microphone: agents read a timestamped transcript, and a saved replay attaches the sound as a WAV for audio-capable models. New RPC methods are `replay_status` and `replay_save`. Frames are not available on Wayland; sound needs macOS 14+, WASAPI on Windows, or `parec`/`pw-record` on Linux. Effect on model outcomes is unmeasured. [Configuration](docs/configuration.md#screen-replay-replay)
- **Replay microphone** is a separate, off-by-default toggle. It adds your microphone to replay transcripts and attached audio while Screen replay is on. Switching it off clears buffered microphone audio. [Configuration](docs/configuration.md#screen-replay-replay)
- Screen replay puts microphone and system audio in a source-labeled transcript on the same timeline as screen frames. Attached replay WAVs still mix both sources. [Configuration](docs/configuration.md#screen-replay-replay)
- Screen replay includes sampled window focus, stable anchors for a phrase's lead-up and replies, and on-demand OCR of retained frames. [Configuration](docs/configuration.md#screen-replay-replay)
- Replay can show anonymous system-audio speaker turns when a trusted local diarizer is configured. [Configuration](docs/configuration.md#screen-replay-replay)
- Sessions recorded before the `bash` command schema added a length limit can resume without rewriting or rerunning their recorded commands. [Shell](docs/shell.md)

## [0.4.7] - 2026-12-08

- Security: require one-time approval in Ask and Write modes when the shell can run PowerShell, restrict the local mistral.rs server to loopback, harden Windows credential-file ACL checks, and reduce private identifiers in local signing and session archive diagnostics.

- The skill catalog bundles a starter selection from Anthropic, OpenAI, and Vercel and is browsable in Desktop under **Settings → Skills**. [Extensions](docs/extensibility.md#skill-catalog)
- Desktop’s model picker can sort newest first using provider-reported dates. [Sessions](apps/desktop/docs/sessions.md#choosing-a-model)
- Antigravity CLI (`agy`) chats show `agy`’s own reads, edits, searches and commands as ordinary tool rows with their results, instead of `[agy] ▸/✓` notice pills, and the rows come back when the chat is reopened. They are display only: Dial never runs or replays them.
- Address a Desktop Identity for one request with `@name` in chat or “Hey name” in live voice, without changing the chat’s selection. [Identities](apps/desktop/docs/identities.md)
- Companion uses delegated job reports and quick read-only verification to answer status questions and give automatic updates without guessing. [Voice](docs/voice.md)
- Create, switch, and rename Companion chats from the chat header without adding sidebar rows. [Sessions](apps/desktop/docs/sessions.md)
- Companion can wait for “Hey Dial” or the active Identity’s name using opt-in, on-device recognition. [Voice](docs/voice.md)

- Desktop chats use the selected Identity as their persona without changing Dial’s approval rules. Switching Identities applies to the next turn, even while live voice is listening. Companion keeps its workflow, and transcript replies show the Identity that handled the turn. [Identities](apps/desktop/docs/identities.md)
- The Desktop Identity editor has a labeled **Identity name** field for renaming an Identity.
- The Desktop model picker has a Voice tab for switching speech programs and choosing a Piper voice. [Voice](docs/voice.md)
- The Companion widget uses the chat composer’s searchable model picker, including provider and on-device filters.
- Turn-summary file pills open their checkpoint diffs in the Changes sidebar, including files that Git doesn’t track.
- Companion chat shows a spoken acknowledgment once, without hiding distinct spoken updates. [Voice](docs/voice.md)
- Companion recognizes delegated activity before the first send reply, and keeps tracking late starts instead of reporting an unconfirmed start as failed. [Voice](docs/voice.md)
- Companion’s automatic status prompts stay out of chat history. The reply still appears and is read aloud when spoken replies are enabled. [Voice](docs/voice.md)

## [0.4.6] - 2026-12-07

- Dial defaults to Desktop’s built-in Browser panel for browsing and local previews when its tools are available, even when they have to be loaded first. [Browser panel](apps/desktop/docs/browser-agent.md)
- The integrated Chromium browser accepts script bundles up to 8 MiB, without raising the 4 MiB limit for other responses. Navigation warns when blocked scripts may have left the page incomplete. [Browser](docs/execution-and-web.md)
- Desktop no longer opens a new turn with the previous turn's finished plan. The plan card appears once the agent sends a new plan; an unfinished plan still carries over.
- The local recovery advisor is enabled by default. It selects one next action from a stalled reasoning trace and gives it to the original model. [Agent loop](docs/agent-loop.md#local-recovery-advisor)
- Companion no longer reports that a delegated job failed to start when its session is already doing work but the first-turn acknowledgment is delayed.
- Companion finishes speaking when you select another chat, without restarting the reply when you return. [Voice](docs/voice.md#read-answers-aloud)
- Desktop read-aloud and automatic speech read the assistant reply once without the failed-check diagnostic from the completion report. The diagnostic remains visible in chat. [Voice](docs/voice.md#read-answers-aloud)
- Desktop shows pasted and attached recordings as playable video cards in chat and reopened transcripts, with model input and inspection details separate from the caption. [Composer](docs/composer.md#video-attachments-in-desktop)
- Desktop adds Flowline Library, an animated bookshelf drawn in colored lines that reshape books into objects and turn a page.
- Desktop removes the Lantern Watch background. New installs and anyone who had Lantern Watch selected now use no background; other selections are unchanged.
- Desktop shows the TTS speaker icon to the left of chat messages queued for automatic speech, before playback begins. [Voice](docs/voice.md#read-answers-aloud)
- Companion skips the canned opening when it has no acknowledgment to say, instead of repeating your prompt as “I’ll look into: …”. [Voice](docs/voice.md#read-answers-aloud)
- Opening a saved chat without a cached preview no longer parses its journal twice. Desktop copies only recent records for previews and writes preview files in the background.
- Updating a few older chat rows no longer resends the rest of the transcript to the webview.
- Foreground shell can select a bounded view of retained output without piping away its exit status; exact search can expand a chosen hit into editable context; managed pipe jobs support independent output cursors; and `verify` explains why an exit-zero check did not earn credit.
- Dial guides agents to wait directly for the worker they need instead of checking status first, and to batch known file reads without combining dependent lookups. [Agent loop](docs/agent-loop.md#efficient-tool-use)
- Dial's research reminder can arrive after a few slow observation rounds, not only after many fast ones. It asks the agent to act on available evidence or identify the specific missing fact without interrupting generation or removing tools. [Agent loop](docs/agent-loop.md)
- Dial asks for targeted evidence before reasoning through guesses and records whether reused streaming reads actually overlapped generation, separately from reads discarded on retry or invalidation. [Agent loop](docs/agent-loop.md)
- Cursor MCP and native Ollama can signal complete tool calls early, so eligible reads can start while the reply still streams. Provider retries cancel speculative reads from the discarded attempt.
- Workers can post routine progress without waking the parent model. Session builds and tests can wait directly for exit and get a diagnostic and retained log reference together. [Subagents](docs/subagents.md#live-tasks) · [Background services](docs/background-services.md)
- Foreground shell results warn when a Python traceback is followed by a successful final step that masks the failure. The raw exit code is unchanged. [Shell](docs/shell.md#exit-status-and-inspection-results)
- Session Behavior can nudge a reasoning-only request once per turn when it keeps repeating a phrase. The repetition retry asks for a decisive check with an explicit failure verdict, not more design comparison. Elapsed time alone still requires a prior stalled tool round. [Agent loop](docs/agent-loop.md#streaming-delivery-and-cancellation)
- Foreground session journals retain request and tool milestones even when a session ends before a final reply. [Agent loop](docs/agent-loop.md#streaming-delivery-and-cancellation)
- Foreground shell suggests `"$TMPDIR"` for recognized Unix scratch-write failures without changing permissions or exit status. [Shell](docs/shell.md)
- Desktop joins tool calls that Dial requested together in one model response with a solid green line through their dots when you expand a tool group, so batched calls are easy to spot. This works for live turns and reopened chats.
- Desktop restores your reading position when you return to a chat, even if a short saved preview appears before the full conversation loads.
- Tool results include more context without new calls: failed `bash` and `verify` checks can show a short, editable source excerpt; a single exact `search.text` hit can include numbered source; native Git labels paths with staged and unstaged changes; and exact `tools.discover` matches can show the callable action and required arguments. [Tools](docs/tools.md#compact-file-references-and-tool-context)
- Fixed a Companion Research startup race where Identity tool registration could make the engine reject the research prompt as busy. Failed research now shows the engine's reason when available.
- Desktop puts Types below Identities in the sidebar and collapses Types by default. Companion chat, Chats, and the Identities/Types panel are visually separate, and the Companion chat row shows **Working · N** while N of its sessions are running.
- The plan tool can append a late finding without overwriting the original inspection. The follow-up has a stable identity, and replanning preserves completed records and linked steps. [Agent loop](docs/agent-loop.md#efficient-tool-use)
- Desktop New Chat no longer loses its startup reply if you leave it while it opens, and fresh engines avoid reloading unchanged configuration. Running turns no longer block renaming chats, moving idle saved chats, starting live voice, checking runtime updates, reviewing recorded results, or saving model-role and LoRA settings. Actions that would replace the running turn or its runtime still wait.
- Desktop lets you draft from task recipes, duplicate an idle chat, export or pack the recorded conversation, bookmark a saved message, and start suggested model downloads while a turn is running. Image runtime setup and activation wait until the chat is idle.
- Desktop Identity actions open in a popup with a name, trigger, and instruction. Create scheduled actions directly or drag manual actions into the schedule to run on start, at a specific time, or at a repeating interval.
- Right-click the Desktop sidebar to create a chat or folder. Chat folders can set a default Identity for chats created inside them.
- Desktop chats can be dragged out of folders onto the Chats heading, an unfiled chat, or the blank space below the chat list.
- Desktop offers Jarvis, Hfc Male, Ryan, Cori, and Mei when you select Piper in Voice settings, instead of downloading Lessac Medium by default. Dial verifies the chosen voice files and tests speech before switching.
- Desktop Companion live voice waits about 1.8 seconds by default before submitting, keeping short mid-sentence pauses in one request. Quiet speech can clear the calibrated threshold in a quiet room, and the **Hearing you…** indicator follows confirmed speech rather than microphone level or the endpoint wait.
- Desktop Companion reads delegation updates as one short spoken sentence. Job details, diagnostics, and journal data stay in the widget instead of being read aloud.
- Desktop Companion plays queued model speech updates to completion in order before reading the final reply and skips consecutive duplicate lines.
- **Removed the reasoning gate.** Dial no longer stops, discards or retries a generation for long, large or repetitive reasoning, so a local model can no longer end a session with "Stopped: reasoning gate hit again". The `[reasoning_guard]` table and the `assistance.local.reasoning_share` and `time_budget` keys are gone; older configs that still set them load without error. Wrapping up thinking manually, cancellation, provider retries and output-limit recovery are unchanged.
- **Activity → Session behavior** updates as visible reasoning streams, preserving completed work when an eligible request is restarted. [Agent loop](docs/agent-loop.md#streaming-delivery-and-cancellation)
- Session behavior bars use saved session-wide observations rather than a rolling ten-call score. Recent calls still drive review triggers and provide examples.
- Split agent guidance into **Outcome** (evidence-backed delivery) and **Behavior** (session review, capability discovery, research pacing and tool recovery), preserving existing gates and retry limits.
- Desktop **Activity** shows the last recorded turn outcome and verification alongside the live Session Behavior bars.
- Completed work stays complete when a test runner cannot start; Dial reports the verification gap separately. Required checks and observed failures still gate delivery.
- Desktop **Activity → Session behavior** has per-chat automatic nudge sliders and a manual **Nudge** button for each category.
- Local Chat Completions profiles can opt into `thinking_tool_calls`: a model can emit an explicit tool handoff anywhere in its thinking. Dial discards the speculative answer, runs the call under recovered-text approval, and continues with the result on the next model request. [Transport](docs/llm-transport.md#local-tool-formats)
- Built-in agent guidance asks models, including hosted models, to call an offered tool instead of guessing when the result would change their next action. [Agent loop](docs/agent-loop.md#efficient-tool-use)
- Waiting on background jobs costs far fewer model requests. `bg wait` without `timeout` now waits until the job exits or prints its first failure line (a failed test, `error:`, a panic, a traceback), instead of returning after five seconds; PTY jobs and unattended runs stay bounded. Timed-out waits return a short summary and leave the output unread. Job waits and reads can run in one batch beside edits. CI hints no longer send `gh run watch` output to `/dev/null` and add `--log-failed`; a GitHub watch given a stray `job` explains the fix. `/cost` metrics now report time and requests spent waiting. [Background services](docs/background-services.md)
- Built-in agent guidance now asks Dial to identify the field, contract or state that governs an action before taking it, using existing evidence and inspecting only what's missing. No mandatory planning or model call is added. [Agent loop](docs/agent-loop.md#efficient-tool-use)
- Eval results summarize workspace file reads and changes observed through Dial callbacks, without tracking native interpreter I/O or requiring a new helper.
- Default anchored `read` adds a short JSON/CSV/TSV shape line when it fits. Syntax-checked edits call out recognized declaration-header changes without looking up callers. `verify` leads with a short Rust or pytest equality failure when one is visible, and compaction carries a few artifact-backed observations labeled historical rather than fresh.

## [0.4.5] - 2026-12-05

- Interactive turns can finish while explicitly backgrounded shell jobs keep running. Desktop distinguishes waits for required background work from model activity and keeps the elapsed time when you reopen a running chat.

- Desktop moves Types and Identities below Chats and just above Recently Deleted in the sidebar.
- Desktop and Companion offer local dictation and spoken-reply setup at the controls that use them. Windows builds include native microphone capture and explicit window/installer icon configuration. Companion Research now launches with read-only approval and checks the worker's effective policy before sending the task.

- Windows Desktop no longer opens AppData as a project on launch. It reopens the most recent existing project instead, or shows the welcome screen if there isn't one.
- Computer use now guides Dial to inspect, act, and verify when a native shortcut fails, using authorized desktop screenshots, mouse, and keyboard as a fallback rather than immediately asking the user to take over.
- Desktop’s sidebar now follows Light, Dark, or Match system across all color themes. Light mode uses softer outlines around the composer and other controls.
- From a Dial checkout, `make cli` runs the local terminal build and `make gui` launches Desktop with the engine from the same checkout, without replacing an installed copy. See [Windows setup](docs/windows.md#run-an-unreleased-checkout).
- Desktop Companion’s Conversation and Work model pickers save the chosen chat route without making a test request first.

- The speech tool and automatic spoken acknowledgments now follow the session's speaker switch, not the microphone. Only Desktop chat and Companion conversations with spoken replies on can offer the speech tool; delegated workers and background sessions never get it.

- Live voice now subtracts the reply waveform from microphone audio during playback and its short echo tail, instead of relying on a loudness comparison. This prevents matched speaker leakage from becoming a transcript or triggering barge-in while still letting you talk over replies ([voice](docs/voice.md#live-voice)).

- Desktop Companion’s speaker button controls spoken replies and delegation updates independently of the microphone, and remembers the setting across restarts ([voice](docs/voice.md#live-voice)).

- Companion acknowledges typed and spoken requests before starting tools or handing off work, without waiting for playback. It uses text only when muted and doesn't speak the acknowledgment twice ([voice](docs/voice.md#live-voice)).

- Desktop Companion no longer drops a reply's plan, such as a delegated job, when your next message was queued while it worked. The queued message starts the moment the reply lands, and Companion used to look only at the newest turn, so the earlier reply was never handled. Replies from a turn that finished before a delegation update are also recorded now.

- Spoken replies are no longer broken up at sentence boundaries. Live voice and Desktop Companion synthesize the whole reply once it settles and play it as one continuous clip, for every TTS backend (`say`, eSpeak NG, Kokoro, Piper, OpenAI and Windows playback), instead of playing the first sentence early and the rest as a second clip. Progress updates, side replies and worker announcements are also one clip each. Barge-in, Stop, mute and the speech queue order are unchanged. Over RPC, `live_playback` now always reports `clip: 0` ([voice](docs/voice.md#live-voice)).

- `make bench-suite` runs the local-tasks, efficiency and headline suites (Harbor opt-in with `HARBOR=1`) against one Dial build and writes raw reports plus one `summary.json`/`summary.md` under `$(CARGO_TARGET_DIR)/benchmarks/suite-<time>/`, recording the binary hash/version, model, correctness, completion, time, tokens, tool calls/errors and a `BASELINE` comparison, with missing values left unknown. `DRY_RUN=1` plans without running anything ([benchmarks](docs/benchmarks.md#one-command-suite-report)).

- `make benchmark-local` and `make benchmark-sonnet` run the `bench-suite` task set on the model loaded in LM Studio (`allow_remote = false`, recording its exact ID and loaded context) and on Anthropic Sonnet 5.5 (`MODEL=` overrides; the exact ID comes from Dial's model catalog and a missing version fails instead of falling back), sharing one profile so the reports compare. `make benchmark-compare` puts the latest two side by side ([benchmarks](docs/benchmarks.md#local-vs-sonnet)).

- Desktop Companion uses the chat model picker for both roles, saves the selected endpoint and account, and lets you repair ambiguous older assignments without editing config.

- CI refreshes shared Rust caches on build-input changes, runs web and Python checks before the Rust suite, and reports testing phase timings. Container CI catches source changes and validates Compose-only changes without an image build.

- Fixed first-use browser dependency installation with Bun 1.3.14 by shipping a compatible lockfile without changing the pinned browser packages.

- Fixed global MCP installs failing when an existing MCP entry gets its command or URL from the current project. The fix applies to local and hosted servers, without replacing existing entries.

- The Desktop sidebar’s project button shows the current Desktop version beside the chevron.

- Desktop now confirms Undo, Identity deletion, and other interface actions in a Dial dialog instead of an operating-system popup. File and folder pickers remain native.

- Health & setup no longer suggests Homebrew on Windows. Standalone eSpeak NG, whisper.cpp and previously Brew-only language servers have platform-specific setup routes or name the prerequisite that is actually missing. Kokoro does not require a separate eSpeak installation.

- Live voice is now hands-free like a phone call. The engine keeps one microphone open for the whole voice session, from start until you turn the microphone off, end voice mode, or the session ends, instead of reopening it for each turn. Everything you say is kept: sent at once when Dial is idle, or shown as **Queued** and sent in order after the current turn and any reply being read, including while Dial works, reads a reply or a worker update, or when you speak several times in a row. Talking over audio stops only the audio; turns, delegated work and the microphone carry on. Dial's own replies do not trigger it (macOS voice-processing echo cancellation on the default input; a playback-relative gate elsewhere). Worker updates are read aloud without closing the microphone. **Mute replies** no longer closes the microphone; tap the orb to turn the microphone off and on. The Bluetooth headset rule still applies: Dial listens through another microphone, or closes the headset microphone while a reply plays. This also fixes the busy “the microphone is already listening” error. Over RPC, `live_start` takes `listen: true` (plus `client_context` and `identity_context` for heard turns), `live_mute` takes `microphone` independently of `muted`, and new `live_listening`, `live_hearing`, `live_utterance`, `live_queue` and `live_turn_done` events replace `live_queued`, `live_monitor`, `live_barge_in_done` and turn-time `live_listen` monitoring. `live_listen` still records one utterance for clients that do not opt in. See [the decision record](docs/adr-voice-continuous-capture.md).

- Speaking while Companion works no longer waits for the turn. The audio stops at once, your words appear right away as your note in the running turn, and Companion answers them aloud in a sentence or two, written by the conversation model from what you said and what it is doing now, not a canned “got it”. The turn keeps going: running tools are not interrupted, and it reads your words before its next model request, so “use staging instead” changes what it does next. Its final reply still plays afterwards. Only Stop, mute or abort cancel a turn. When muted, the answer is shown as text. Local models that need exclusive compute skip the spoken answer and only take the steering. Over RPC, `live_utterance` carries `steered: true` for such speech (no `live_transcript` or `live_turn_done` follows), the new `live_side_reply` event carries the answer, and its audio and errors use `phase: "side_reply"` ([voice](docs/voice.md#speaking-while-companion-works)).

- Added a local-only, opt-in `DIAL_EXPERIMENT_NOVELTY_SHADOW=1` trial to observe reasoning novelty hits without canceling the request.

- Fixed Companion's automatic status updates about delegated jobs stopping after one tool call with “this turn used its 1-step limit”. They now follow `harness.max_steps` like other turns (`0` means unlimited), so Companion can check a job's real state before reporting.

- Companion now knows what each delegated job is doing without searching its journal. The Desktop app reads each job's session journal and adds, for in-flight and finished jobs: the current step (the running tool and a short summary of its arguments, or where the last turn ended, instead of “current step: unknown”), the last three tool calls, the latest check, test or build result with pass and fail counts and the first failing test or error line, the files changed, any approval or question it waits on, and its last reply text, shortened. These facts appear in Companion's briefing and in finished, failed and stalled notices, limited to about 600 characters per job and labeled as untrusted session data. A job is no longer flagged as stalled while its session keeps writing, including streamed output in the `.streams` file next to its journal.

## [0.4.4] - 2026-12-04

- Small local models on lean routes now see a short signature for key loadable tools (`web_search`, `web_fetch`, background `jobs`, `browser` and `ask`) in the system prompt: the parameters or actions each takes, what it is for, and the exact name to load. They can reach these tools before needing them instead of guessing. Hosted routes and context-overflow fallbacks keep the plain names-only inventory.

- Fixed live voice closing the microphone while Dial worked on a spoken request, so you couldn't speak until the reply ended. The microphone now stays open while Dial works and reads the reply. Speaking stops playback but never the request; what you said shows as queued in the voice panel and is sent once the request finishes, in order. Cancel and Stop still stop the request and drop queued speech. Muted voice keeps the microphone closed, and the talk-over setting and the Bluetooth headset microphone choice still apply. Over RPC, `live_listen` during a running turn is accepted and reports `{"monitoring": true}` instead of a busy error, with new `live_queued` and `live_monitor` events.

- Companion's automatic status updates about delegated jobs now get the session's normal tools, so Companion can check a job's real state before reporting instead of relying on the saved status alone. Normal approvals still apply.

- Fixed Companion reporting delegated jobs as stalled while they were still working. A job is now flagged idle only after 3 minutes (was 30 seconds) with no engine message of any kind and no write to its session journal under `~/.dial/projects/<project>/sessions/`; a flagged job that shows activity again returns to running and its row is updated. Every delegation notice and each row of the board's delegation list now include facts the app measured for that job — last activity age, current step or tool when known, and journal line count — and Companion's status prompt asks it to report only those facts and to say “unknown” when one is missing.

- Fixed live voice replies being cut off partway by room noise, a video, or taps reaching the microphone. Talk-over now needs 300 ms of speech-like (voiced, low zero-crossing) sound, with voiced frames making up at least two thirds of the onset, instead of any sound above the level threshold. Each spoken clip now ends with a `live_playback` RPC event that gives the stop reason (`clip_end`, `barge_in` with the microphone RMS and threshold, `stopped`, `superseded`, `error`, `skipped`), samples played of the total, and stream underruns.

- Desktop shows what Dial says aloud with the speech tool (`speech` `action: speak`, or `tts`) as its own message in the conversation, in order and marked with a small speaker labelled “Spoken”, instead of only inside the folded tool calls. The text can be selected, copied, quoted and found like other replies. A spoken line the turn’s answer repeats stays folded so it is not shown twice, and failed or rate-limited speech calls show no message, only their row in the fold.

- Companion now adds a short status line after each reply, taken from the saved delegation and research records rather than the reply’s wording: “Started: <goal>” once the job’s row is saved and its first turn is accepted (research: once its read-only worker has the task), or “Couldn’t start: <goal> (<reason>)” if saving or acceptance fails. A reply that says work is starting (“I’m on it”, “starting now”) without queuing anything ends with “Nothing started”. The lines show in the widget and the Companion chat; in live voice only the “Couldn’t start” lines are spoken.

- Fixed Companion’s `remember` action so it can save confirmed decisions and preferences to the configured project memory backend when writes are allowed.

- Fixed Companion live voice so a finished, failed, cancelled or stalled delegation is spoken during hands-free listening instead of appearing only as text. A recording that has heard nothing is ended, the update is read (or Companion’s spoken status reply), and the microphone reopens once. If the user is speaking or a transcript is pending, the update waits until their turn ends. Muted voice shows it as text and leaves the microphone open; Stop is respected.

- Companion hands-free voice listens again after an empty transcript or a temporary recognition failure when voice is still on and unmuted.

- Companion’s live voice prompt now asks it to call the speech tool before starting a longer tool step or handing off a job, and to speak newly reported completions or failures once, separately from the final reply.

- Companion can queue up to four independent jobs from one handoff. Companion chat explains why a handoff was rejected or how many jobs exceeded the limit.

- Local macOS Desktop rebuilds use a persistent login-keychain signing identity when available, so microphone and accessibility permissions can survive rebuilds. If the identity is unavailable, the build warns before falling back to ad-hoc signing.

- Fixed spurious Desktop rename errors at Companion startup and when renaming a chat from the sidebar. Companion can start work without a custom title, and sidebar renames wait for the opened conversation to load.

- Fixed Companion ignoring its chat’s selected Identity on send, retry, and live voice. The selected Identity’s instructions and references now supplement Companion’s built-in behavior and project briefing.

- Fixed Companion chat’s **Working on** count to match its active and waiting delegations, without counting finished or interrupted sessions.

- Companion and the main Desktop composer now send attached images with spoken prompts, including when you talk over a reply. Images stay in the tray until a spoken turn accepts them.

- Companion verifies that a delegated job was saved and that its session acknowledges a first turn within about 10 seconds of queuing. Otherwise it marks the job failed without resending the prompt.

- Companion starts a short, text-only turn when delegated work finishes, fails, is cancelled, or goes 30 seconds without activity after accepting its prompt. Updates wait for the current Companion turn and its tools, are reported once, and are read aloud only when live voice is enabled and the microphone is free. Older engines show the status without starting a turn.

- Desktop Settings has a **Companion** page for the conversation and work models, **Talk over replies**, live voice instructions, and a shortcut to the project's Companion Memory tab.
- Desktop waits for the turn and its workers to finish before reloading a conversation, instead of asking you to stop the turn. Identity tool calls no longer trigger unnecessary reloads.
- Live voice starts with the first sentence and prepares the rest as one clip while it plays, reducing pauses in replies, progress updates, and worker announcements.
- `ffplay` now exits after each speech file by default, including when explicitly configured, so live voice can advance to the next clip or reopen the microphone.
- When following GitHub Actions during a task, Dial streams each failed job and its available log tail without waiting for the other jobs, then returns the combined result.
- An approved idle GitHub Actions watch reports individual job failures on a pinned commit SHA, including the failed step and a short log tail when available, without waiting for the workflow to finish.
- On macOS, Desktop Companion uses a stationary floating panel so it stays put when you swipe between Spaces or use a full-screen app. The composer accepts keyboard input without bringing the main Dial window forward, and the widget uses native translucency.
- Desktop Companion chat has Memory, Research, and Working on panels for managing project notes, research reports, and delegated sessions.
- Desktop remembers each chat’s Identity, including Default Dial. The Identities sidebar starts with agent changes locked; when you unlock it, agents can request approved changes and their edits and chat switches are labeled.
- Desktop Companion can send a short note when its research or a promised check-in turns up something worth sharing. It waits for a lull, respects Pause, and remembers the note so the next conversation can pick up from it.
- Desktop Companion shows your recognized words as soon as each phrase is transcribed. Voice settings and errors distinguish microphone recognition, reply generation, and read-aloud, including that macOS `say` does not need an API key.
- Fixed Companion voice requests being rejected because the full persona exceeded the engine’s Identity description limit. The full persona and working instructions are still sent as alignment.
- Desktop Companion lets you turn a misheard phrase into an editable draft without overwriting what you've typed. **Stop voice** ends hands-free listening instead of letting the mic restart after a cancellation.
- In hands-free voice, Companion can queue short spoken progress updates with the `speech` tool without holding up tool work. The final reply follows queued updates, with a three-second maximum wait.
- Desktop Companion keeps talking while independent workers run, answers status questions from live session state, and uses separate Companion conversation and Task worker model roles. Stop voice cancels audio, not the work.
- Hands-free Companion prepares the next sentence while the current one plays across all speech backends. Piper keeps its model loaded across sentences; OpenAI can stream PCM. The microphone waits for final playback, not progress updates.
- In hands-free Companion, talk over replies, progress updates, and worker announcements to stop speech and start your next utterance without tapping. **Talk over replies** is on by default on macOS; headphones work best on routes without system echo-aware detection.
- Desktop Health & setup downloads, verifies, and selects the local English Kokoro-82M voice in one click. Speech output runs offline without Python or an API key and uses Companion’s existing sentence-by-sentence playback.
- The completion gate discloses checks that fail only in files changed concurrently by others, instead of blocking the turn. Those checks still show as failed; errors in the turn's own edits or without a clear location still block.

- Windows pseudoconsole sessions keep their own terminal input and output even when the process launching them has redirected standard streams.
- Terminal Enter submits typed prompts even when the terminal also reports an Enter key release; pasted multiline input keeps its line breaks.
- Shell check credit follows bash's own failure rules instead of one accepted script shape. `set -e` scripts, `|| exit 1` / `|| { echo why; exit 1; }` guards, `test X && exit 1`, reader pipelines into `grep -q`, and a trailing success message now count. `|| true`, `|| echo`, `!` on a check, unguarded work before a trailing display, and working pipeline stages without `pipefail` still do not, and `make test || echo failed` is no longer credited. The rejection note names the construct that hid the failure.
- Desktop tool runs distinguish tool errors from command and check failures and surface confirmed passes on rerun.
- Desktop Health & setup reviews optional capability installs together, distinguishes manual prerequisites, and rechecks readiness after installing. Recording attachments share the same checks and offer one setup prompt for their missing tools.
- Companion shows when the microphone is listening and surfaces recognition failures instead of silently retrying them. Whisper setup reuses an installed CLI when the model is missing.
- Desktop no longer refreshes workspace panels for writes to Dial's per-session `.tmp/cargo-target` build cache.
- Desktop coalesces overlapping Git refresh requests in the Changes panel and timeline. RPC sessions unload managed local models after two idle minutes, without closing the chat.
- Recover unambiguous `glob` arguments in `search.paths`, give `memory.session` callers a same-action correction for `max_bytes`, and point failed optional wildcard shell lookups to path search without masking their exit status.
- Unattended verification counts the ways a run actually checks its work: test runs (`pytest`, `cargo test`, `npm test`, `python3 test_x.py`), `bash` or Eval commands that name a changed file and fail on mismatch (`assert`, `diff`, `test`, `grep -q`, `curl --fail`), environment assertions after install/config-only changes, and reading back documentation-only edits. Any passing check clears an earlier exit-127 validation gap. Missing evidence with no failing check no longer ends a turn `incomplete` when the result was examined on the final state; the gap is disclosed instead. This requirement is now **off by default**; turn it on with `verification.completion_evidence` (Settings → Verification → "Require verification evidence to finish"). Failing checks still block either way.
- Desktop: `types_run` now accepts `action` (`inspect`, `click`, or `fill`), `selector`, and a `value` for fill instead of executing a JavaScript `script`.
- Tool schemas, argument normalization, batching, and core tools were hardened to reduce first-try failures and hot-path overhead: projected `edit` preserves its full configured grammar; grouped tool descriptions cover every callable action without duplicating `task` under side questions; public routes normalize common aliases, legacy parameter names, stringified scalars, and optional `null`s; `single_call` no longer traps sessions after a leading read succeeds; `glob`/`grep` handle `;`-separated patterns and single-walk auto-context without replaying skipped cursors; `patch` handles empty-file additions and delete-all hunks cleanly; `bash` increases inline tail-biased capture to 16 KiB and allows `background: true` for preview servers; `find` participates in parallel dependency waves; and hot-path workspace protection checks avoid redundant `canonicalize()` syscalls while closing dangling-symlink escapes in `ScopedPath`.
- Session lists, search and saved transcript previews have their own RPC read slots, so provider model discovery and other general background reads cannot block them.
- Goal setup now lives under `/goal guided <idea>` and `/goal contract <task>`; `/guided-goal` and `/contract` are no longer built-ins. Use `/mode read-only-tools` to restrict the tools offered and `/mode skillful` to control whether the skill catalog is offered. The standalone `/vibe` and `/skillful` commands are gone.
- Removed `/prewalk` and its automatic model handoff, `/ratchet` and its evaluation runner, `/tan` and its one-request background clone, and `/outcome` and its manual numeric score entry. Foreground forks, worker tasks, project checks, and previously recorded ratings are unchanged.
- Everyday command discovery and guidance put goals, plan review, workers and checks first. Expert workflows remain available through explicit search, `/help all` where supported, or their existing entry points.
- **Removed commands:** replace `/review-file` with `/review files` to inspect checkpointed edits, and `/rollback` with `/undo files` to restore files without rewinding the conversation. `/plan-yolo` and its automatic approval and model handoff are gone; use `/plan` and explicitly review the plan instead. The built-in `/graphify` browser launcher is gone; the separate Graphify MCP integration is unchanged.
- **Removed:** the experimental shared-engine launch, attach and watch modes. The interactive terminal runs its own engine; Desktop and other native RPC clients launch a child engine over stdio. Saved conversations stay in place, and their one-writer journal locks still apply. The terminal's `/watch` and `dial watch` live feed are unchanged.
- Keep working in the same turn after a premature finish when tracked work or outstanding checks have shrunk. A blocked step no longer ends the turn while other tracked work can proceed; unchanged finish attempts still stop.

- Run valid calls to eligible deferred tools on the first attempt, without pinning their schemas or skipping normal approvals.
- Oversized tool images now produce a bounded model preview instead of failing at retention. Evidence inspection explains when to use a manifest citation versus a plain artifact read.
- `memory.history` can list recorded failures across recent project sessions without including prompts or call arguments. Retained text supports the `:-N` tail selector, and invalid Git operation selectors point to the offered native Git call.

- **Removed:** the **Google Antigravity** and **Google Gemini CLI** sign-in providers, their `antigravity` and `cloud-code-assist` protocols, their `/usage` quota reports and the Antigravity account model listing. The **Antigravity CLI (`agy`)** provider is unchanged. Saved provider entries, model profiles, roles and favorites that used the removed providers are dropped from configuration on the next load so it still validates; a top-level model selection that names one reports the provider as unknown until another model is chosen.
- RPC `state` tree message nodes carry the role and text but no longer repeat the full message as `data`, so a long session's `state` reply stays under the client frame limit. Read messages with `messages_page`.
- Plan creation guidance no longer passes the private todo selector. Desktop calls to `apps` show the required `apps.list` or `apps.open` method, and edit recovery no longer assumes memory pressure when the current source witness is missing.
- Embedded `grep` treats unescaped basic-regex parentheses as literals instead of rejecting them as unclosed groups.

- Unattended turns can satisfy the general verification gate with current native captures of explicitly declared visual targets when all declared requirements are observed. This does not waive required checks or turn screenshots into behavioral test passes. Built-in guidance also distinguishes file readbacks and live service responses from test results.
- Antigravity CLI (`agy`) chats show provider-run tools in the transcript, including edit previews when supplied. Tool activity, plans, and permission notices stay separate from model reasoning.

- Existing chats can continue after the `task` tool adds optional `scope` and `deliverable` fields. Saved calls stay unchanged and are not rerun.

- Anthropic Messages accepts Dial's grouped tool definitions again: unsupported root schema combinators are omitted on that wire without changing runtime action validation.

- Unattended runs defer completion once when the request names an existing input directory or data file that no passing check on the delivered state mentions; the follow-up asks for a value recomputed from the raw records. Built-in guidance now asks the model to sample real input and name the field holding each value before computing, and to test each stated exclusion as the consumer will run it. The match is lexical and does not prove the input was read. Effect on live-model outcomes is unmeasured.

- Built-in batching guidance now asks for every call with known arguments in one response (lookups, disjoint edits, an edit with its check, plan updates, waits, then finish) and states that a call needing a failed edit is skipped. Efficiency metrics add `tool_rounds`, `tool_round_calls` and `single_call_rounds` by tool so a benchmark can compare calls per reply. When a lone successful edit is twice followed by a lone edit or check in the next reply, the turn adds advice to send them together. Effect on live-model outcomes is unmeasured.

- `edit` and `write` accept `acceptance: {name, command}`: a shell check that runs once the change succeeds, in the same call. It is the `verify` acceptance registration (same name and command limits, four names per turn, same evidence ledger) and its command is approved like a shell command; approving the edit never approves it. A malformed check or disabled verification refuses the call before it mutates, a failed mutation runs nothing, and a failing or denied check leaves the change applied and reports separately. Mutations in one response run their checks once, after the last. Child workers refuse the option. Standalone-artifact guidance now points at this field instead of a separate `verify` call. The hosted core schema budget rises from 30 KiB to 31 KiB so the field (about 245 bytes on each tool) does not push `task` and `message` out of the first-request offer. Effect on live-model outcomes is unmeasured.

- RPC `work_plan` returns the tasks and progress view that `/todo` shows, so `/todo` is no longer terminal-only.

- Model calls to `search.paths` and `search.text` now route to the offered `glob` and `grep` tools without changing their workspace or approval boundaries.
- `search.ranked` returns separately labeled workspace results and permitted local project facts, with source-specific limits and partial failures. Exact path, text and structural searches remain workspace-only.
- `search.structure` exposes AST-grep captures and source observations independently of `search.text`; legacy `grep` still accepts `ast: true`. `search.image` explicitly selects the configured image embedding owner and is never part of ranked search.
- Constrained tool-call repair now follows the exact public request surface. Legacy ranked searches retain their workspace-only meaning in projected history, and action-qualified tool selection refuses to silently change sibling operations.
- `plan.finish` routes to the offered `finish` tool. RPC regression tests cover failing a check, repairing the saved file and rerunning that check, and attempting to finish without a repair.
- Notebook reads and revision-checked edits have separate `read.notebook` and `edit.notebook` actions. `read.database`, `code_intel.scan`, and `debugger.ida` remain separately enabled and keep their existing approval boundaries.
- Snapcompact overlay recovery uses `memory` with `action:"session"` and `view:"layers"`. An overlay-only worker can recover its own layers, not browse raw journals or other sessions. Layered compaction still refuses if recovery is withheld.
- CLI and configured tool selections accept exact public selectors such as `search.paths` and explicit `shell.*`; unsupported narrower actions are refused rather than enabling a wider backend scope. Existing backend and policy names are unchanged.
- The headless client example now reports settled tool results using the same outcome decoder as Desktop's conversation model. See the local write-and-verify smoke test in [client contracts](docs/client-contracts.md#write-and-verify-smoke-test).

- RPC voice mode and explicit read-aloud use the voice settings currently saved for the project, including changes saved from another Desktop tab.
- Native RPC clients can save linked settings atomically in one configuration layer with `set_settings`. Existing single-setting methods remain supported.
- Native RPC clients can switch a session's conversation model and reasoning effort together with `set_model_selection`. Existing single-choice methods remain supported.
- Desktop and native RPC clients can change approval mode during a running turn. New approval decisions use the selected mode without closing existing prompts; eligible Antigravity CLI sessions update native Auto on the active ACP prompt.
- The transient `client_context.collab_mode` hint gives the project companion a consistent AI coworker persona, cues it to build on ideas and saved decisions, and encourages initiative without changing approvals.
- Collab treats informal handoffs as requests to investigate, compare primary sources, and propose a concrete next step. It uses configured project memory and codebase memory rather than keeping a second set of facts in the widget.
- Google Antigravity requests thought summaries for Gemini model variants without changing the selected effort.
- Dial Full auto now selects the Antigravity CLI's native Auto mode when eligible, so routine edits and safe commands no longer require repeated confirmation. `agy` can still ask about irreversible actions.
- Supported native Gemini routes request thought summaries even without a saved thinking profile, while keeping the provider's default effort.
- RPC approval requests include available reusable scopes or a one-time-only explanation so clients can show the choices the policy supports.
- RPC `move_saved_session` moves an idle saved chat by exact ID without switching the connection's project.
- Damaged SQLite WAL diagnostics report a uniform byte mask only when the decoded WAL passes header, frame, and commit checks, avoiding repeated raw-byte inspection. The shell guard still blocks the original writable open and no files are modified ([tools](docs/tools.md)).
- Native model inventory lists discovered chat, image, embedding, and typed decision routes with separate readiness and evidence. Explicit role verification checks real responses without assigning models or running inference from a listing ([RPC and ACP](docs/rpc-and-acp.md)). Semantic indexes no longer mix equal-size vectors from incompatible model spaces ([model embeddings](docs/model-embeddings.md)).
- The embedding picker discovers installed Ollama models and downloaded checkpoints. Apple Silicon can use supported MLX embeddings such as EmbeddingGemma directly from the cache. Ollama setup accepts bare environment host addresses and gives an actionable error for disabled or invalid endpoints ([model embeddings](docs/model-embeddings.md)).
- Runtime updates can apply verified package-manager updates, SHA-256-verified Dial archive replacements, and the bundled browser manifest through one reviewed flow. Dial leaves unproven or unsafe installations alone and explains the blocker ([setup](docs/setup.md#keeping-external-runtimes-and-tools-current)).
- Capped parallel `grep` pages no longer walk the same directories twice to report coverage. Result order, cursors, and search budgets are unchanged ([tools](docs/tools.md)).
- Native tool audits can build once and time exact library tests separately from Cargo and embedded-host preparation ([tool audit](docs/tool-audit.md)).
- RPC settings, computer status and offline model lists have their own bounded read slots, so slow provider probes and session-history reads no longer refuse them merely by filling the general read slots ([RPC and ACP](docs/rpc-and-acp.md)).
- Large single-array MCP tool results show the count and sample field names after Dial retains the full protocol reply. Small, mixed and failed replies keep their ordinary presentation ([extensions](docs/extensibility.md)).
- Warm tool-only stdio MCP catalogs can be offered without starting the server. First use revalidates the live definition before dispatch, with no cached approval exemption ([extensions](docs/extensibility.md)).
- LSP `symbol_neighborhood` reports direct callers and callees from one preparation of the symbol ([tools](docs/tools.md)).
- Added an opt-in Anthropic first-turn cache probe with a same-repository control and three cross-repository trials ([benchmarks](docs/benchmarks.md#first-turn-cache-reuse-across-repositories)).
- `git status` honors a `paths` list for Git and jj instead of silently reporting the whole repository. `verify` refusals for mixed known and unknown targets distinguish what can be retried from what remains unresolved; they run no checks ([tools](docs/tools.md)).
- Single-file `grep` can show one complete matching line in spare page space so it can be edited without a separate read. When `edit` still needs more source, its recovery selector excludes lines the refusal already showed ([tools](docs/tools.md)).
- `verify` receipts lead with the settled focused-scope verdict, before diagnostics. Each result adds `current_status` (what still counts at the end of the batch) beside `status` (what the run observed), and a stale pass says why. The focused completion blocker uses the same status wording; freshness rules are unchanged ([tools](docs/tools.md)).
- `edit` refuses a `+` content row that holds the `[PATH#TAG]` header of a file read in this session when an operation follows it or it ends the body. Such a row is a later section prefixed by mistake; it was previously written into the first file as text. Headers of unread files and headers followed by ordinary content stay writable ([tools](docs/tools.md)).
- Controller-run verification checks no longer carry the shell's advisory tool-usage `[hint]` line in their diagnostics or completion blockers. Only the exact line `bash` would add is removed; `bash` calls are unchanged.
- Lexical behavior `find` gives more weight to terms uncommon across scanned files and shows distinct files before additional excerpts from the same file, without changing exact or path lookup ([tools](docs/tools.md)).
- Lexical behavior `find` shares numbered excerpt space across files, can show context beyond a short top hit, and can center later previews on nearby query terms. It can also use spare bytes for a fourth excerpt without displacing the earlier ones, changing ranked rows or increasing the response budget ([tools](docs/tools.md)).
- Lexical `find` can now show numbered lines from a highly ranked Vue component using only space left after its existing previews. File ranking and edit-witness rules are unchanged ([tools](docs/tools.md)).
- Automatic reasoning effort (`/effort auto`, `--thinking auto`) reuses a fresh matching cached judgment or keeps the effective model's default effort. Auto effort no longer calls a provider, starts Laya, or runs background inference. Judged rules and busy-message routing are unchanged ([model routing](docs/model-routing.md)).
- Partial anchored reads can return typed follow-up arguments for unseen rows and lossless recovery of clipped rows; ambiguous targets are not guessed ([tools](docs/tools.md)).
- Raw `read` suggests a larger budget rather than an unchanged retry when the first selected row doesn't fit. Mtime-sorted `glob` emits one unambiguous page footer. Cargo `dep_source` accepts `project_root` to select a nested lockfile without changing the default lookup ([tools](docs/tools.md)).
- Increasing a small `read` budget no longer makes raw or numbered text rows disappear ([tools](docs/tools.md)).
- Partial raw `read` results provide replayable continuation, budget retry, and exact byte recovery arguments ([tools](docs/tools.md)).
- Filtered raw `session_search` resumes after the last examined entry, so a small result limit no longer skips matches ([tools](docs/tools.md)).
- `glob` no longer offers an mtime continuation when the traversal is incomplete; it labels the ranking partial and suggests narrowing the scope ([tools](docs/tools.md)).
- `data` can reopen a saved CSV and validate its ordered header and exact record count against explicit expectations, with a receipt for the checked bytes. This is a format and count check, not a completeness guarantee ([tools](docs/tools.md)).
- `verify {"plan":true}` explains how checkpoint-tracked paths relate to selected checks, where test selection is incomplete, and when an earlier verdict is stale. Fresh workers can receive a bounded parent-scope summary without inheriting acceptance evidence ([verification](docs/requirement-verification.md)).
- Live workers can publish named, revisioned drafts and queue other workers on those inputs without occupying an execution slot. `/workers` and RPC task status show waiting and stale dependencies, including during a turn over RPC. Stale inputs block promotion of collaborating isolated changes ([worker drafts](docs/subagents.md#worker-draft-collaboration)).
- `codebase_memory recall` and `navigate` can recover a few relevant indexed files a partial freshness scan missed. They re-hash those files under the normal ignore and workspace rules before showing their outlines or symbols. Broad recall and ambient retrieval are unchanged; partial scopes still cannot certify saved findings or check results ([memory](docs/memory-and-learning.md)).
- Semantic automatic recall and compaction rank facts by the current or inherited user subject rather than prior assistant prose. This keeps relevant facts from losing the limited result slots to an earlier topic ([memory](docs/memory-and-learning.md)).
- `make clean` checks current Cargo build and artifact locks, including for the default release benchmark caches. `DRY_RUN=1` previews without creating session lease files ([releases](docs/release-and-install.md#checking-a-commit-locally-before-pushing)).
- With automatic task routing enabled, requests to investigate a screen recording or a supported local video file now offer `inspect kind=video` when eligible and `evidence` for reconstruction. This does not enable experimental video, run FFmpeg, or change approvals ([tools](docs/tools.md)).
- Compact local requests make room for routine workspace search on the first model request without increasing the tool-schema budget. Full argument help and explicit specialist loading remain available ([agent loop](docs/agent-loop.md)).
- Added an opt-in [Role Lab](docs/benchmarks.md#role-lab-testing-local-helpers-with-a-hosted-main-model) benchmark for local scout and tester candidates. It scores their reliability on synthetic tasks and can compare a fixed hosted model with and without their advice, without changing any role assignments.
- Role Lab adds a local-only [tester shadow lane](docs/benchmarks.md#independent-tester-shadow): the tester sees the request, requirements, and diff without implementer commentary. Independent fixture checks score cited findings, missed regressions, false alarms, and unchecked requirements without changing live routing.
- Piped stdin is bounded: print mode and `dial private` refuse piped text over 4 MiB, and any piped stdin (including `--image -`) still open after 10 minutes without end-of-file fails before any model request. Previously an endless or oversized pipe could exhaust memory or hang the run indefinitely ([print mode](docs/rpc-and-acp.md#print-mode-and-session-automation), [private chat](docs/share-stats-telemetry.md)).
- Dial now gives a premature “run this file” reply one chance to make the requested tool call instead of immediately ending incomplete. Routine replies are prompted to lead with the result and check; identical blocker or question text is shown only once. Live-model effects are unmeasured ([agent loop](docs/agent-loop.md#answer-delivery-and-work-completion)).
- Local Chat Completions model profiles can select a [text tool format](docs/llm-transport.md#local-tool-formats) for calls and result replay. Native tools remain the default; text calls retain their approval policy. Managed model sampling also reads the checkpoint's repetition penalty.
- `dial schedule add` refuses conflicting approval flags without saving a schedule, and no longer accepts an approval mode and then ignores it: `--approval auto` (or `--approval-mode yolo`) is stored as `auto`, `readonly` stays the default, and modes a scheduled run cannot honour (`ask`, `write`, `yolo`, `always-ask`) are refused ([schedules](docs/extensibility.md)). `-y` with a non-auto `--approval` now fails for every command, not only `schedule add`. `dial schedule log` and the terminal's `/schedule log` reject ids that are not file-name safe, and the CLI reports an unreadable log as an error. The RPC schema now accepts the optional `missing_ok` flag used for permanent session deletion.
- Terminal draft recovery retries temporary writer failures and stores each retained draft within its own size limit. When the saved slots are full, the current draft reopens in the editor instead of blocking recovery. Deleting a session (`/delete`, the session picker, `delete_session`) also removes its saved drafts and pasted images, and moving one (`/move`, `/wt create|switch`, `move_session`) carries them to the destination and keeps the editor and queue. `/draft discard` no longer destroys a recovered draft that was waiting for a free slot. Unchanged input is not rewritten on every session switch and at exit, a store that cannot be opened is retried with a backoff of up to 32 seconds instead of every second, a skipped background save no longer clears a recorded save error, and a damaged pasted-image sidecar is rewritten instead of blocking every later save. A refused `/delete` no longer leaves an empty session file behind. `/search back` now restores the draft you left in that conversation rather than its oldest saved record ([composer](docs/terminal-composer.md), [sessions](docs/terminal-sessions.md)).
- Periodic terminal draft checkpoints no longer reopen pasted-image files when the recoverable input is unchanged. Forced checkpoints still validate the saved files, and failed saves still retry ([composer](docs/terminal-composer.md)).
- CLI subcommands reject unsupported chat, print and session flags rather than silently ignoring them. Flags consumed by the subcommand and global options still work ([CLI](docs/rpc-and-acp.md)).
- Desktop shows the exact runtime update plan before confirmation, through the new RPC method `runtime_update` ([RPC](docs/rpc-and-acp.md)). Checks run in their own lane (at most two per connection; a third is `busy`) and occupy neither the turn slot nor the read slots. A stale or mismatched receipt, a missing review or a changed plan is `conflict` and an unknown id is `not_found`; an incorrect receipt no longer invalidates a valid review. Applying `mlx-runtime` no longer invalidates the reviewed plans of other runtimes, so updating several in a row works.
- Local text tool formats no longer hide ordinary Markdown as soon as it starts with a bracket or code fence. Successful dialect calls are not counted as native-parser faults. A `generation_config.json` that sets only `repetition_penalty` no longer hides the GGUF header's sampling values (a config that sets any sampler value is still used on its own).
- Local text tool formats, fixes: DeepSeek and Kimi call sections accept whitespace between calls and before the closing marker, and Mistral accepts whitespace after its call marker. `glm` keeps a string parameter's unquoted value exactly instead of retyping or trimming it. `pythonic` names may contain dashes and dots (MCP tools), and a tool it still cannot spell is refused with a clear error instead of being advertised. A call that could not be written back into history is no longer lifted, and `qwen3-coder` and `glm` escape their own delimiters inside values, so one unusual reply no longer fails every later request. A bare closing think tag before a call no longer prevents the call from being lifted. A reply with more calls than a one-call step allows is no longer a request failure; the one-call rule answers the surplus as it does for native calls. The `tool_dialect` validation error names the refused provider, and the docs list the provider ids that accept the setting.
- A failed tool call on a route with a local tool format no longer stores a tool-recovery sample, because the stored messages were not the request the model saw. A model's shipped repetition penalty follows the same opt-outs as model sampling (an operator temperature or adaptive sampling keeps it off the wire), a checkpoint that ships only a penalty is reported as “local server defaults”, and no loop-recovery penalty is reported for a local server Dial does not recognise, which is sent none.
- With strict requirement checks on, a success claim before the first tool attempt gets the documented one reminder to run the named path instead of ending incomplete at once ([requirement verification](docs/requirement-verification.md)).
- A session moved to another project and later moved back can be resumed again. Moving a session writes the destination journal under a hidden temporary name with its writer lock held, so another Dial process cannot list or resume a half-moved session. Repeating `delete_session` after a failed side-thread or stream-journal cleanup removes the leftover files instead of answering `not_found`. A damaged `session-pins.json` is reported once per process instead of on every session listing.
- `dial rpc` and `dial acp` refuse chat, print and session options and `--mode`/subcommand conflicts instead of ignoring them; `dial rpc --no-ui` is accepted. `dial doctor --fix <unknown>` exits 1 with the message on stderr, and `dial doctor --fix <id> -y` is accepted like `--yes`. `dial config set` rejects a value that contains extra TOML assignments. CLI errors name the flag values as typed, and the stdin-timeout error advises redirecting stdin from the null device.
- KoboldCpp and Xinference local servers are discovered like the other built-in local providers ([provider catalog](docs/provider-catalog.md)).
- Docs: `README.md`, the quickstart and `docs/release-and-install.md` say that `dial.rootatlas.dev/install` serves the website's installer (the CLI plus Dial Desktop) and give `--cli` for a CLI-only install; `docs/tools.md` matches `docs/windows.md` on Windows sandbox modes.
- Keep runtime and routine workspace state in UI notices, while model requests retain applicable client focus, deadlines, shared claims, changed files and actionable background observations.
- Shortened batching, delegation, search and recovery guidance in model requests without expanding the default tool offer or changing check credit; search results retain coverage gaps and continuation cursors.
- Use the visible user request or exact compaction carry instead of repeating steering and todo focus after tools. Portable compaction leads with exact user intent and keeps summary prose focused on next actions, blockers and evidence.
- Reasoning and research recovery keep productive tools available and replace forced todo and JSON checkpoint rounds with concise next-step guidance and a bounded observation window.
- Shorten failure and loop notices while retaining retry barriers, uncertain effects and check failures. Repeated-call notices point to the original result, and todo-only batching advice appears only when it is actionable.
- Deliver plain clarifications without a protocol retry, keep earlier planning steps from blocking a new answer, and group known completion gaps with binding checks first.

## [0.4.3] - 2026-11-29

- Engine releases request each protected signing environment once: one Windows job signs both architectures, and the manifest job validates and uses the release key under the same approval.
- Custom endpoints no longer inherit first-party catalog metadata by provider name. Live reasoning declarations use the selected route and account. First-party Fable and Mythos 5.2 requests support deferred tools, and Fable 5.2 appears in the Claude subscription fallback list.
- Bundled catalog lookups distinguish case-sensitive model IDs. Claude Fable 5.2 now reports its documented vision support, token limits, prices, and effort levels.
- Supported Gemini models now request thought summaries even when the thinking budget or level is left at the provider default.
- Dial now requests thinking summaries for Claude Fable 5.2 on the first-party Anthropic API when adaptive thinking is enabled.
- Anthropic stream stalls report whether the message started and whether a ping arrived since the last progress, without logging reply content.
- Retry replays an unanswered prompt without first asking the provider for a branch summary. After tool work, it can continue a failed or interrupted turn without rewinding its saved results.
- Continuing an Anthropic chat no longer sends a malformed saved text block back to the model. Dial repairs recoverable assistant history without rerunning tools and identifies unrecoverable text blocks locally.
- Resume keeps the requested session identity. Attach or fork explicitly if another process owns it. Recents and `-c` follow conversation messages rather than journal maintenance. Piped and JSON turns honor the same print options and missing-history checks as `-p`.
- `/dump` and `/trace` are available over RPC for an exact session. Replay preserves explicitly authored prompts even when they quote recovery notices.
- RPC clients can read the bundled Engine release notes with `changelog`, using the same views as `/changelog`.
- Active Identities ask the model to consider all four configured source types, read relevant
  sources when excerpts are missing or insufficient, and distinguish available sources from ones used.

## [0.4.2] - 2026-11-27

- Codebase memory can surface saved file-specific invariants when you read or edit a file. Notes from previous failed approaches appear only when a new failure matches. Both are tied to the source content so stale notes stay out of context. [Memory and learning](docs/memory-and-learning.md#path-scoped-invariants-and-failure-triggered-dead-ends).
- Hardened the npm installer against remote script substitution, removed raw tool-output previews from fast compaction, and marked quoted workspace filenames as untrusted in local-model context.
- Updated Rust dependencies and the pinned CI and release-signing actions.
- Local chat requests avoid redundant conversation copies before sending tool results back to the model. Continuation still carries structured tool results and any reasoning emitted by the model.
- Desktop clients can inspect a local LoRA base, approve a session for it, and queue or stop gated training without changing the chat model. [Training workflow](docs/improvement.md#training-from-dial-desktop).
- Clarified the Homebrew install and upgrade commands for the CLI formula and the macOS Desktop cask. [Install guide](docs/release-and-install.md#other-distribution-channels).
- Native RPC `session_messages {session_id}` returns one saved session's conversation without resuming it or taking its writer lock, so clients such as Dial Desktop can show a session at once while it opens. `/git` in a folder that isn't a repository uses its only nested repository or lists them; `/git repo <folder>` picks one. [RPC and ACP](docs/rpc-and-acp.md).

## [0.4.1] - 2026-11-27

- Dial's built-in guidance now calls for checking omissions when a request asks for every qualifying result. [Verification](docs/requirement-verification.md).
- Unattended runs ask for independent evidence when a file check only compares against a short value the run already printed. [Verification](docs/requirement-verification.md).
- Tool statistics distinguish commands and checks that reported a problem from execution failures, leaving ambiguous historical errors unclassified.
- Unscoped behavior search visits source before recognized build output and previews matching code instead of large enclosing declarations. Compaction favors current edit locations in large files, and lexical search progress tracks returned evidence rather than query wording. The search and file-carry budgets are unchanged.
- Continue a running local conversation from another terminal (`dial attach ID`) or from Desktop's session sidebar, without making a fork. The original engine retains tool approvals.
- Keep original prompts and replies when reopening a compacted session, including Desktop's ↑ prompt recall. The model still resumes from its compacted context.
- The CLI keeps the launch dial moving and the composer responsive while it checks installed toolchain versions. [Terminal rendering](docs/tui-rendering.md).

## [0.4.0] - 2026-11-26

- After a reminder to finish an open task, Dial runs outstanding checks before reporting the result instead of stopping merely because it already gave the reminder. [Agent loop](docs/agent-loop.md#completion-and-loop-gates).
- Reopened or compacted sessions in Dial Desktop and other RPC clients show the conversation as it happened. RPC `messages` and `messages_page` now return the active branch's full conversation instead of the model's compacted view, and `dial-client` shows harness-written records (compaction summaries, carried state and files, reminders, worker results) as notices or hides them instead of as user messages. [RPC](docs/rpc-and-acp.md).
- RPC `state` reports the current model’s effective context window so clients can show configured limits rather than catalog capacity.
- Local models: nested and multi-quant LM Studio GGUF downloads appear individually in Models. Qualified GGUF labels resolve offline, and split-weight memory estimates count only the selected shards. [Model downloads](docs/model-downloads.md).
- Local models: GGUF files selected from the Hugging Face cache load again. The selected path kept the snapshot filename instead of resolving to its extensionless blob, which previously failed with "no complete downloaded weights".
- Local models: with the engine left on Auto, an Atomic-only GGUF architecture now loads with Atomic Engine, the only loader for it on Apple Silicon, instead of asking for a manual engine choice. Hosts without a supported loader still get the existing error.
- Local models: starting a model server first stops GGUF servers left running by a Dial process that died without cleanup (SIGKILL or a crash). A server stops only if its recorded owner has exited and its recorded process identity still matches; servers owned by running Dial processes and detached `ps restart` servers keep running.
- Git reads, including `dial commit --dry-run`, and native computer helpers no longer panic when a Unix process inherits a non-UTF-8 environment variable. Child processes still receive only the allowed runtime variables.
- Browser setup no longer requires a direct connection before trying a download behind a proxy. Linux explains how to use a visible browser without exposing host display sockets; stock Wayland builds support consented whole-desktop screenshots through the Screenshot portal.
- Windows: standalone browser setup uses the npm-installed native `bun.exe` rather than trying to launch the POSIX shim and failing with “not a valid Win32 application.”
- Windows: on x64 and ARM64, browser setup can download verified Bun without npm. Voice setup recognizes the private `piper.exe`, and file tools expand `~/` using `USERPROFILE` when `HOME` is missing or empty.
- Windows: the confined Chromium driver can use release-bundled Node without exposing private state. Explicit Node and uv setup have checksum-verified Windows downloads. LSP handles canonical drive roots, and LSP and Cleanse discover native virtualenv tools and project checkers.
- Windows: the Backup models panel ignores key releases, so Tab and arrows move one row, choices toggle once and review `y` saves once instead of acting on both the press and the release.
- Windows: the status line and welcome screen show the project as `C:\…` or `~\…` instead of the `\\?\C:\…` verbatim form, and the abbreviated status path keeps its last two folders on `\` paths.
- Linux: copying an answer in the terminal UI falls back to `xsel` when `wl-copy` and `xclip` are missing, as computer-use clipboard writes already did, instead of relying on terminal OSC 52 support.
- After an edit, the language-server note reports how many earlier errors the edit resolved and, for up to three new errors, the server's quick-fix titles (preferred fixes first).
- Edit results name files that usually change together with the edited file in recent git history (`[history hint]`, once per file per session).
- Shell output of recognised noisy commands folds runs of five or more identical lines to one copy and a count. Lines that differ in any character, and output of other commands, are never folded. [Shell tool](docs/shell.md).
- `dir:outline` lists the files the rest of the directory references most first (PageRank over top-level names), so the output budget keeps the central files. [Tools](docs/tools.md).

## [0.3.19] - 2026-11-25

- Document how to check the Windows computer-use backend and verify approved input in a disposable window.

## [0.3.18] - 2026-11-24

- RPC clients can list lifecycle hooks with their effective failure mode, every addressable SSH host, the repository's worktrees, and Claude Code or Codex transcripts for the project, and import a listed transcript as a new session (`list_hooks`, `ssh_hosts`, `list_worktrees`, `import_candidates`, `import_session`). `/hooks` and `/ssh` are no longer terminal-only. [RPC operations](docs/rpc-and-acp.md#native-workflow-operations).
- RPC clients can browse and move through a session's branches (`session_tree`, `tree_navigate`) and read computer-use status and OS permissions (`computer_status`); `/tree` and `/computer` are no longer terminal-only. [RPC operations](docs/rpc-and-acp.md#native-workflow-operations).
- RPC clients can list, set, and remove API keys for custom endpoints saved in Dial’s provider configuration. Clients select the provider by ID rather than supplying a destination URL. [RPC authentication](docs/rpc-and-acp.md).
- On Linux, a foreground `bash` pipeline whose reader stalls because a detached daemon outside the command's process group keeps the pipe write-end open (such as `postfix start | tail`) now stops only the stalled reader after 20 seconds of silence and appends a note explaining that the daemon is still running, instead of parking until timeout and auto-backgrounding.
- Unattended runs now warn immediately when a session-scoped `bash background:true` or `bg start` job is launched (naming `persist=true name=<name>` without `ready`), and detached `setsid`/`disown` shell launches no longer trigger or retain the false "Dial stopped it when that call returned" completion deferral. [RPC and print mode](docs/rpc-and-acp.md).
- Shell check verification now accepts `set -o pipefail` as the unconditional first statement with preceding setup statements and pipelines inside the final `&&`-chain (including redirected pipeline stages), while still rejecting `||`, `!`, `&`, later `set` commands, and earlier unchecked pipelines. [Requirement verification](docs/requirement-verification.md).
- Requested execution targets (`verify::targets`) now track regular files larger than 16 MiB (such as VM disk images) using confined metadata stamps instead of reporting `source_identity_unknown`, and a passing `bash check:true` verification probe after launching a target no longer marks that launch stale.
- `read` now accepts colon-separated line ranges (`path:START:END`, `path:L5:L9`) as an alias for `path:START-END`, and `edit` accepts `N:M` as a range separator alias alongside `N.=M` and `N,M`.

- Opening the extensions browser or listing extensions over RPC no longer reads other apps' MCP settings. Finding those servers now requires a separate confirmed scan before import. [Extensions](docs/extensibility.md).
- `dial private` starts a text-only chat without Dial history, memory capture or usage statistics; native RPC offers `private_ask`. Coding turn reports now show count-only main model attempts and transcript storage. The welcome screen suggests explaining code without editing. [Privacy](docs/share-stats-telemetry.md) · [Quickstart](docs/quickstart.md).
- When no `python3` is on the `bash` PATH, builds that embed CPython put it last on PATH as `python3` and `python` (standard library only), so shell commands and scripts can use Python on hosts and containers without one. [Release and install](docs/release-and-install.md).
- With `--max-time`, the model is told the minutes left at the start and at half time, and a `bash`/`eval` `timeout` or `bg wait` that would run past the deadline gets a note with the time left. [Agent loop](docs/agent-loop.md).
- In unattended print runs, a foreground `bash` command that reaches its `timeout` becomes a `bg` job instead of being killed, so long training runs or builds keep their progress. [Tools](docs/tools.md).
- `bg start` says when a running job is already doing the same work (the same script or command). `bash` commands that detach with `setsid`/`disown`, or pair a `&` job with a fixed `sleep` of 20 seconds or more, get a notice explaining the cost. [Background services](docs/background-services.md).
- An unattended run is told once, on its first tool result that changes anything, that finishing needs a passing `bash` check:true on the final state. The model can mark its own verification run as that check instead of being sent back after it tries to finish, which saves about two model requests per task. [Agent loop](docs/agent-loop.md).
- An unattended run whose only passing check expects values its own commands printed earlier, and that the request does not state, is asked once to compare them with independent evidence before finishing. This now also applies when the check was written in answer to the generic unverified-completion nudge, which previously suppressed it. [Agent loop](docs/agent-loop.md).
- A shell check is no longer counted as passing when it only displays or lists files (`cat move.txt`), when a trailing display command hides its exit status (`pytest > log; echo exit=$?; tail log`), or when it excludes a test that failed earlier in the turn (`--deselect`, `-k "not …"`, `--skip`) and the request does not name that test. The result says why. [Agent loop](docs/agent-loop.md).
- An unattended run whose request names a function (`function named "ars"`) is asked once, before finishing, to compare each signature with the request's wording and call it that way in a fresh process outside its own test helpers, since a harness the model wrote calls the function its own way. [Agent loop](docs/agent-loop.md).
- An unattended run whose request asks for speed (`as efficient as possible`, `optimize`, `faster`) is told at its first tool result to run a slow original only once, saving its output and time to files to compare against. Before finishing, it is asked once to time the delivered version in a fresh process, with a check that fails unless it is faster, since a matching-output check does not show speed. [Agent loop](docs/agent-loop.md).
- An unattended run whose request names a tool as the ground truth (`primer3's oligotm tool should be considered the ground truth`) is asked once, before finishing, to run that tool on its result in a check, when no passing check ran it, since a reimplemented formula can disagree with the tool. [Agent loop](docs/agent-loop.md).
- An unattended run no longer finishes as verified on Dial's automatic parse or compile check of a changed file (`python AST: filter.py`, `cargo check:`) alone. It is asked for a check of what the file does, since a script that parses can still change output it was told to preserve. [Agent loop](docs/agent-loop.md).
- A request no longer ends with the agent's own reply when a repeated notice after a background wait was removed as a duplicate. Anthropic refused such a request (`This model does not support assistant message prefill`), which ended an unattended run with an error after its work was done; the notice is now kept when it is the only message after the reply.
- An unattended run that has already been told a background job is still running (after the 60-second wait) no longer resends that notice after every reply. Each reply previously continued the turn, so a job that never ends, such as a setup command whose daemon kept its output open, made the model repeat its final answer every few seconds until `--max-time`. [Tools](docs/tools.md).
- On Linux, `dial -p` blanks its prompt argument in its own command line after reading it. A command that kills processes by command line (`pkill -f qemu`, or a loop over `/proc/*/cmdline`) no longer kills Dial when the prompt mentions the same word; an unattended run previously ended with exit 143 and no answer. [RPC and print mode](docs/rpc-and-acp.md).
- An unattended run whose `bash` command wrote to a service or repository (`git push`, an HTTP `POST`/`PUT`, a database `INSERT`, a Redis `SET`) is asked once, before finishing, to remove test data its own checks left there and then rerun a check, since a later caller starts from that state and the cleanup makes the earlier check stale. A shell `set -o pipefail` before a read-only database query no longer counts as a write. [Agent loop](docs/agent-loop.md).
- A `bash` or `eval` result that draws a picture with text characters now gets a one-time hint, for models that accept images, to draw it to a PNG and `read` it as a picture instead. [Agent loop](docs/agent-loop.md).
- Unattended print runs no longer wait 60 seconds at the end of a turn for a job the model started with `bash` `background: true`, such as a server; the run is told at once that it is still running and how to keep or stop it. Commands Dial moved to the background itself keep the bounded wait. [Tools](docs/tools.md).
- A shell check rejected because its zero exit came through a pipe now says what shape is accepted: `set -o pipefail;` as the very first statement (not after `cd dir &&`), followed by one pipeline, or the bash `cwd` argument instead of a leading `cd`. A refused `bg` persist=true start with `ready` now says nothing was started and points to `bg wait until=`.
- The notice for a command moved to `bg`, and a timed-out `bg wait until=`, now say when the command writes its output to a file (which `until` never sees) or runs a fixed `sleep` of 10 seconds or more beside forked work (which delays the job's own exit). [Tools](docs/tools.md).
- Interactive native file calls and shell working-directory requests pause for directory access before execution. Allow continues the original call; Deny blocks it without a model retry. [Directory access](docs/directory-access.md).
- `bg` `ready.port` works on Linux without `lsof`. Dial proves the listener belongs to the job from the kernel's `/proc/net/tcp*` tables, so servers in minimal containers can be waited on by port. [Background services](docs/background-services.md).
- The note after a `bash` command that leaves new entries in its working directory now also names files and directories created up to three levels down, such as a `gcc -o out/cmain` build product beside a deliverable, so stray outputs are visible before a grader sees them. Each new directory is named once. Dependency, VCS and cache trees such as `.git`, `node_modules` and `target` are listed without being walked.
- Completion is refused while a file changed this turn last failed to parse or compile for one of its consumers, such as a Python `SyntaxError` traceback or a `file.c:3:` compiler error naming it. The refusal holds until the file changes or that same consumer runs it successfully. A different consumer passing, such as compiling the C half of a polyglot whose Python half did not parse, no longer lets the run finish as done. Runtime exceptions are not gated, because a script may raise on bad input by design. See [requirement verification](docs/requirement-verification.md).
- The notice after a `bash` command that backgrounds a process with `&` or `nohup` now says that a check in the same call does not show the process is still up, and names `persist=true`. The notice no longer fires for an `&` inside a here-document body. In unattended runs, finishing after such a command is deferred once with the same advice, because the process was stopped when its call returned. A later successful `bg` start clears it. [RPC and print mode](docs/rpc-and-acp.md).
- An unattended run's Eval assertions count as verification only when they are bound with a `dial.read` receipt to a file the run changed. A passing assertion about an unchanged input file no longer lets the run finish as verified. [Requirement verification](docs/requirement-verification.md).
- Recovery notes after a failed tool call are one line whenever effects are known, nothing was committed and the call can simply be corrected, including repeated failures. Repeats previously carried a four-line state block. The multi-line block remains for uncertain effects, committed work, partial output and withheld retries.
- On Linux, `bash` cleanup of external commands and `bg` pid watches read `/proc` instead of running `ps`, so they work in containers without `procps`.
- A run's `--max-time` deadline now also ends a `bg` wait that is already running, including an unlimited `timeout: 0` wait. The run then stops as incomplete at the deadline. Before, the wait held the run until the job exited or an outer supervisor killed the process, leaving no report. The job itself keeps running. [Agent loop](docs/agent-loop.md).
- On macOS, a worker's isolated copy of a project virtual environment whose interpreter is a framework Python, such as Xcode's or python.org's `python3`, now starts. The copy links the read-only interpreter, because a copied framework binary cannot load its runtime. An interpreter the user can write is still copied.
- The agent can see a running session job's latest output on its next request with `bg` available. A bounded `bg wait` now returns unread output on timeout instead of only saying the job is still running. [Background services](docs/background-services.md).
- Unattended print runs now refuse completion for as long as an explicitly started `bg` session job is still running, instead of only once per job name. A run that restarted its server without `persist=true` could previously finish reporting the server as running, then kill it on exit. See [RPC and print mode](docs/rpc-and-acp.md).
- The unattended evidence-stall guard counts new output from read-only shell commands as evidence while nothing has been edited since the last grounded round. Investigations done entirely in the shell, such as inspecting a disk image with `od` and `grep`, no longer stop as blocked after 32 rounds; edit-and-rerun loops are still bounded.
- Unattended print runs (`dial -p`, piped input, `dial review`) no longer park until `--max-time` when a `bash` background job, such as a server, keeps running at the end of a turn. After 60 seconds Dial tells the model to keep it with `bg` persist=true, wait for it with a bound, or stop it, and does not wait on that job again. Interactive sessions still wait for running work. [Tools](docs/tools.md).
- After a validation command is missing (exit 127), a passing Eval cell whose checks are not bound to the edited files now says which files remain unverified and how to bind each with a `dial.read` receipt, so the agent can recover before completion is marked incomplete. The completion requirement is unchanged.
- Find can locate files and directories by name as well as code by behavior. The default coding offer includes Find when the route budget permits; Search (`grep`) remains the tool for matching file contents. See [workspace discovery](docs/tools.md#tool-roster-safety-and-context-sources).
- Native RPC clients can inspect live project peers and send human messages during a turn, using the same board and inbox as `/watch`. Requests are bound to the active session and report actual queue admission.
- Incoming worker and project-peer RPC notices include the sender and complete message body for clients that show expandable deliveries. The terminal's brief notice is unchanged.
- RPC `get_settings` entries carry `scope` (`project` or `global`) naming the saved layer that sets each key, and a `list_models` refresh reports `checked.provider_status` with each scanned provider's state and reason, so clients can show where a value comes from and why a provider listed no models. Both fields are additive. [Settings and model listing](docs/rpc-and-acp.md).
- Desktop's local chat engine picker filters GGUF choices by checkpoint architecture and platform. A saved engine that no longer fits must be reselected, not silently replaced. [Model listing](docs/rpc-and-acp.md).
- Local server discovery uses platform-specific install locations: Windows does not search Unix paths, and Homebrew's `/opt/homebrew/bin` fallback is macOS-only.
- Downloaded Atomic-only GGUF models name the required runtime in the catalog and are unavailable locally on unsupported hosts, rather than suggesting a llama.cpp installation.
- GGUF capability checks and terminal setup now use the same per-model engine choice as inference. Installing llama.cpp no longer makes an Atomic-only model appear ready.
- The agent is guided to group checks that need no intermediate decision and to distinguish possible causes before retrying an unexplained recurring diagnostic. Check requirements and retry permissions are unchanged.
- Built-in guidance puts the requested outcome before tool selection, encourages checks that distinguish competing explanations, and asks for progress updates on meaningful developments rather than every tool call.

- Native clients can request that a managed local model load during selection, before sending a prompt. Startup failures are returned by `set_model`.

## [0.3.17] - 2026-11-23

- A shell pipeline cannot earn verification credit merely by mentioning `pipefail`. Scheduled edits honor the same verification and repro-first gates as serial edits. On lean local routes, a repeated progress reply without any inspection no longer completes an explicit workspace diagnosis.
- Context-overflow retries can shed optional tool schemas without losing explicit loads. Benchmarks now check the substance of cited comparisons and diagnoses, exercise recall of a corrected plan after compaction, and report open declared deliverables and observed model starts around the last passing check. The release slice is now 28 cases (84 trials per configuration); do not compare that denominator with older reports.
- A successful foreground research checkpoint retires its JSON-only correction before ordinary work resumes. Opt-in context notebooks expose their recovery tools, and skill hints name an available loading route. Compatible read-only shell batches use ordered authorization before parallel execution.
- When Dial has no context-window metadata for the selected model, Auto now budgets 131,072 tokens instead of 32,768. Known model capacities and explicit caps still take precedence.
- ChatGPT model lists no longer keep models the account has lost. A local Codex model cache adds models only when a newer Codex client than the version Dial reported wrote it, so a model the plan stopped serving leaves `/models` instead of failing every request with `model_not_found`. That error now says to choose another model, and Native RPC failure replies carry the diagnostic without the recovery guidance written for the model.
- Multi-call routes now guide the agent to send known eval cells together rather than spend a model round on each cell.
- Agent recovery guidance now favors reusing anchors supplied by rejected edits and checking the affected Cargo test targets after compile failures before rerunning the original tests.
- Comparison replies are guided to give concrete differences. Completion no longer depends on matching a release recap or an unfinished-work phrase; tracked obligations and explicit non-success reports remain authoritative.
- Scheduling reports now name the tool behind each wave barrier (`barrier_tools`, keyed `reason:tool`), and `replay_scheduling` restores each session's file handles so recorded `@fN` paths are judged as they were live. One plain `ls`, `grep` (pattern excluded) or filtering `find` with literal operands now reads only those paths, so it can run beside an edit elsewhere. Shell commands proven to write nothing, such as `git status`, `git diff`, `rg … | head`, `df` and `du`, now run alongside reads in the same response instead of ending the group; they still need approval as before and never run beside a write. Checkpoints no longer snapshot around these commands.

- Workers inherit admitted `CLAUDE.md` and `AGENTS.md` guidance independently of parent prompt formatting. Other ambient context stays parent-only. Built-in guidance recommends a failing reproduction for bug fixes; only the configured reproduction gate refuses an edit.
- Custom prompts use the template field that supplied a block, not a text match, to decide whether to repeat it. Request reminders use the admitted journal entry rather than comparing message bodies.
- Diagnosis-only detection distinguishes a requested fix from a negated or quoted one. The adaptive editing phase uses committed paths; a successful no-op does not count as an edit. Repeat recovery follows the recorded call reference for new duplicate answers and retains a fallback for older histories.
- Native RPC accepts optional Desktop Type metadata alongside `send.text`. The Type briefing supplies model context without becoming part of the user's request for classification or verification.
- Refreshed RPC chat listings include the connected providers found by the scan, including subscription models that have no saved listing.
- Graphical clients can set up Claude and ChatGPT subscriptions and save hosted provider API keys through the native sign-in protocol.

- After recorded effects, unattended `completed` and `answered` deliveries need current check evidence regardless of how the request is phrased. An undeclared shell command cannot earn this credit by mentioning an assertion or a test runner (`docs/agent-loop.md`).

- Open execution steps refuse `completed` and `answered` on hosted and local routes; a final reply no longer closes them. A blocked step keeps its reason and remains outstanding. For a necessary user decision, `finish(outcome=needs_input)` is the preferred pause; a plain-question fallback remains available (`docs/agent-loop.md`).

## [0.3.16] - 2026-11-22

- Native model pickers reuse the provider scan for chat, image and embedding choices. Switching a chat model uses the endpoint Dial discovered, including local servers and listings that are not saved to disk.
- Desktop can select Google Antigravity models even when the sign-in token has no account ID. The listing stays private to that grant and project.
- Native RPC clients can connect before choosing a first model.

## [0.3.15] - 2026-11-21

- The edit-churn guard ("Repeated edits to one file without a passing check; asking the model to reconsider", plus its withheld large rewrites) is now off by default. Set `reliability.edit_churn_guard = true` to restore it (`docs/agent-loop.md`).
- Native RPC clients can retrieve retained tool screenshots by content hash with `read_image_artifact`, including during a turn.
- Successful vision requests label explicitly attached files with their filenames, without including local directories. Tool images and inline bytes do not gain labels.
- After a failed write, a shell launch is not treated as independent just because it names a different working directory.
- Dial Desktop Type context no longer triggers visual inspection on non-visual requests.

## [0.3.14] - 2026-11-21

### Added

- RPC clients that render the legacy text and tool events can send `hello {tree_events: false}` so the engine stops streaming the execution tree (`state_reset`, `state_node`, `state_delta`) and each streamed token is no longer sent twice. Successful top-level model requests are then marked with `inference_done`; `dial-client` gains `Launch::tree_events` and `Client::tree_events`, and its `Conversation` accepts either boundary ([docs/rpc-and-acp.md](docs/rpc-and-acp.md)).
- `host_tool_result` accepts `content`, MCP content blocks, instead of `output`, so a host tool can return an image: the first PNG, JPEG, GIF or WebP whose bytes match its type is attached for models that accept images, as MCP tool images are. `set_host_tools` replies `result_content: true` where this is supported; malformed results are refused with `invalid_params` ([docs/rpc-and-acp.md](docs/rpc-and-acp.md)).

### Changed

- Agent prompt: the built-in policy now asks the model to act on what the user means and finish end to end (make implied changes instead of proposing them; resolve blockers before reporting them). It is 57 bytes shorter per request: two low-value lines were removed, and the per-turn restated-request notice is 95 bytes shorter. Effect on live completion is unmeasured.
- `--append-system-prompt` is now a global flag, so it may follow `rpc` and `acp`. Clients that start `dial rpc` (Dial Desktop) can add standing guidance for their surface ([docs/rpc-and-acp.md](docs/rpc-and-acp.md)).
- The default provider retry budget is now 150 seconds: a first remote request that goes silent for the default 60 seconds no longer uses up the entire budget before a retry can start. Explicit retry budgets are unchanged ([configuration](docs/configuration.md#request-and-persistence-economy)).

## [0.3.13] - 2026-11-20

### Added

- Approvals: manage allowed commands in **Settings → Common → Allowed commands** or `/permissions`, or choose **Always allow** for this session or project on an eligible prompt. A project grant no longer persists unrelated session-only grants. `/approval yolo` opts into running eligible calls recovered from model text; Full auto still asks. Explicit denies and sandbox limits apply to both. [Tools](docs/tools.md).
- Local models: Inkling-2-Mini uses MLX-LM for both text and images. A native tool call can follow a visible answer frame without printing its tool markup. MLX setup and approved updates now sync to Dial's bundled Python lockfile. [Setup and updates](docs/setup.md#keeping-external-runtimes-and-tools-current).
- Debugger: `dap` reads memory (`readMemory`, a hex/ASCII dump) and disassembles (`disassemble`) when the adapter advertises support, and `sessions` lists every open debug session in the Dial session, including subagents'. [Tools](docs/tools.md).
- Plan mode: approved plans are saved with the session, optionally autosaved to `.dial/plans` (`[plan] autosave`), and carried word for word through compaction. [Extensions](docs/extensibility.md).
- Collaboration: with `[collab] allow_guest_answers`, writable guests can answer the host's `ask_user` choice questions (`/collab answer <n>`, RPC `collaboration_answer`); tool approvals and permission prompts stay host-only. The relay now serves the browser viewer at `/` under a hash-pinned content security policy, and `/collab start` prints the viewer link. [Collaboration](docs/collab.md).
- Language servers: sessions and their forks that launch the same server for the same root share one process; cancelling one session's requests leaves the others running. `/cleanse` runs `swiftlint` at `.swiftlint.yml` or `Package.swift` roots. [Tools](docs/tools.md).
- Autoresearch: `/autoresearch auto [iterations] [--patience N]` runs a self-driving loop. Each iteration asks the agent for one change; Dial commits it, benchmarks it, and keeps it only if it beats the best run, otherwise it resets the branch. The loop stops at the iteration cap, after `patience` iterations without improvement, or when a turn waits for you. [Autoresearch](docs/autoresearch-and-archive.md).
- RPC client check: `sdk/client-smoke` is an independently built consumer that starts a supplied `dial` binary with a temporary project and home, expects negotiated protocol v2, an empty history page and a coded `invalid_params` refusal, and sends no prompt. [Client contracts](docs/client-contracts.md).
- Docs: a [coding harness roadmap](docs/harness-roadmap.md) proposes the repair, advice and cache experiments and their rollout criteria; the edit-repair pilot's raw rows are in `docs/measurements/edit-repair-pilot.csv`.

### Changed

- Hosted models: ordinary agent calls inherit the provider’s temperature and optional output limit instead of sending Dial’s planning defaults. Known no-sampling Claude models also drop sampling overrides on gateway routes. [LLM transport](docs/llm-transport.md#hosted-generation-defaults).
- Gemini: a tool call cut off in the output-limit frame no longer aborts recovery or enters replay history. Proxied streams report wrapped provider errors instead of treating them as a dropped connection.
- Terminal: process help no longer passes clicks to jobs behind it, and history previews page by the visible rows. Compact screens keep send choices, attachment warnings, process states and output titles readable.
- Terminal: Appearance preview hints now match its controls. Home warnings, provider details, role assignments and the saved-settings filter stay readable in compact layouts. [Terminal shortcuts](docs/terminal-shortcuts.md).
- Terminal: long searches keep the caret visible, compact settings lists keep the selected field in view, and Compute and Improve keep the active tab in view. Models and Providers agree on readiness marks; cached metadata is not a live success. [Terminal shortcuts](docs/terminal-shortcuts.md).
- Terminal: model and image settings no longer apply shortcuts again on key release. Appearance preview and the Peers board honor remapped navigation, panel footers prioritize the way out, and question hints respect the ASCII theme. [Terminal shortcuts](docs/terminal-shortcuts.md).
- Collaboration: the browser viewer ignores a log entry missing its payload, matching terminal guests and leaving the index available for a valid entry. [Collaboration](docs/collab.md).
- Tool-call compatibility handles string-encoded nullable numeric and boolean arguments locally, including extension arguments. Quoted field names in open maps are preserved. [Tool reliability](docs/tools.md#tool-reliability-and-measured-interfaces).
- Provider retry notices count the original request toward the attempt limit and identify the attempt that actually failed when the cause changes. [Turn status](docs/terminal-turns.md).
- Opt-in `edit.auto_repair.enabled` now tries one local delimiter restoration only on an existing syntax refusal. It reuses the edit's parse results, adds no repair message to ordinary tool output, and does not turn on syntax checking. Coach fallback requires `edit.auto_repair.coach`. [Editing](docs/tools.md).
- The assistance benchmark can ablate shell hints without relaxing blocks. Codex WebSocket continuations avoid copying the old transcript into their outgoing delta. Neither change establishes a model-quality or latency improvement. [Harness roadmap](docs/harness-roadmap.md).
- Python plugin registration accepts the engine’s lifecycle aliases and rejects invalid hook/tool timeouts before emitting configuration. [Extensions](docs/extensibility.md#python-plugin-sdk).
- Fixed rolling statistics ranges in `/stats`, the Stats panel, RPC and the dashboard. All now use the CLI's cutoff and exclude older activity. [Statistics](docs/share-stats-telemetry.md).
- The local stats dashboard and both standalone viewers share one stylesheet. The stats page pins its script and stylesheet by hash; a missing collaboration link is shown as an error rather than a neutral message. [Statistics](docs/share-stats-telemetry.md) · [Collaboration](docs/collab.md).
- Model and image settings now honor the same page bindings. Worker details and lists agree on status marks, and a running job no longer uses the success color. [Terminal shortcuts](docs/terminal-shortcuts.md).
- Human-readable file sizes use binary unit labels (`KiB`, `MiB`, `GiB`) across CLI and approval views. Machine-readable byte counts are unchanged.
- Model diagnostics (the text response test and the coding/tool check) share one bound: a single attempt on the configured route with no account rotation, quota wait or fallback chain, a 20-second budget, and an output limit clamped to the request's own. Esc and the budget cancel the same way.
- While a turn runs, the composer hints for Ctrl+C (close history search, clear the draft, or stop the turn) and Enter come from the same decision the key handlers act on, so the advertised action is the one taken.
- Panel footers drop hints for unbound keys instead of showing a bare label, keep `F1 keys` reachable when space runs out, and use ASCII separators and `...` clipping under the ASCII glyph preset.
- Forge tools (`github`, `gitea_pr`, `glab_mr`) share one access policy: only each tool's read-only operations skip approval and run in parallel; any other call, including a missing or unknown `op`, needs approval and runs alone.
- API-key sign-in for the Alibaba coding and token plans uses one shared prompt that never starts a validation request after cancel or empty input. The local stats server validates the requested range before opening the database.
- Internal: a codebase-wide consolidation moved duplicated logic to single owners: calendar arithmetic (`platform::time::calendar`), byte-size labels (`units`), the persistent eval lifecycle shared by JavaScript and Python, the edit transaction shared by Unix and Windows, and shared panel, footer, list-cursor and text-clipping helpers. Apart from the entries above, no behavior change is intended.

### Security

- Build-time runtime payloads (`scripts/prepare-node.py`, `prepare-python.py`) are copied into a private snapshot, bounded and SHA-256 checked there, and extracted only from that verified copy, so a file that changes after hashing never reaches the extractor.
- Private project databases are opened through one owner: plain file names inside the state directory only, created owner-only and never through a link, with WAL and a busy timeout.

### Fixed

- Local models: Inkling’s framed replies separate thinking from answer text. On managed MLX, native tool calls use the normal approval policy instead of prompting as calls recovered from text. [LLM transport](docs/llm-transport.md).
- The release workflow's package metadata job no longer fails after a successful release because its pull request never receives the checks `main` requires. With the optional `RELEASE_PACKAGING_TOKEN` secret it waits for that pull request's CI and merges it; without the secret it opens the pull request and records a manual-merge warning instead of timing out. [Release and installation](docs/release-and-install.md).

## [0.3.12] - 2026-11-20

### Added

- Dial runs downloaded MLX image packs itself on macOS with Apple Silicon. Assigning one (or a model in `~/.mlx-serve/models`) to the `image` role makes `image_gen` start MLX-Serve on loopback for the call and stop it afterwards; when MLX-Serve is missing, the call first installs its pinned, checksum-verified 26.11.3 release into Dial's `tools/mlx-serve` folder. `/setup mlx-serve` installs it ahead of time and `DIAL_MLX_SERVE` selects another build. Other systems still list MLX packs as unavailable, with the reason. [Image generation](docs/image-generation.md).
- RPC `list_models` takes `purpose: "image"` to list the models that generate images (downloaded local models and saved provider listings that declare image output), with the `base_url` and `image_api` each needs, and `purpose: "embedding"` to list declared embedding models, so clients can offer `image.model` and the image and embedding roles as choices. RPC `image_settings` reports the image route `image_gen` would use (or why it fails) and the per-model generation settings for it, like `/image settings`. Chat rows also report `image_output` when the listing says. [RPC and ACP](docs/rpc-and-acp.md).

### Fixed

- Leaving first-run model setup with Esc or the new **Skip for now** choice (which replaces Quit setup) now opens Dial without a model instead of exiting; prompts then explain how to pick one with `/model` or `/providers`. [Setup](docs/setup.md#first-launch-and-model-readiness).
- Fixed duplicate Anthropic listings in `/providers` and `/models` when a saved model inherited the built-in route's credentials. [Provider catalog](docs/provider-catalog.md#anthropic-subscription-sign-in).
- Google Antigravity model discovery now lists the signed-in project's model IDs rather than marking bundled models available without checking. Listings larger than 256 KiB use the normal catalog size limit; `/providers` reports request failures. [Provider setup](docs/provider-catalog.md).
- `/models` groups Google Antigravity effort variants into one row. Picking an effort there or with `/effort` selects the corresponding model ID from the project's listing (for example, `gemini-4-neon-high`).
- Fixed Antigravity Neon's effort IDs falling back to a 32K context window instead of using the listed input capacity or the Neon family's 524,288-token catalog window.
- Fixed `/effort low` and `/effort high` for Gemini 3.1 Pro on Google Antigravity, including the effort profile saved by Dial 0.3.12. [Provider setup](docs/provider-catalog.md).
- Python `eval` cells can now `import dial` (or `from dial import readText`) and get the built-in helpers instead of `ModuleNotFoundError`; a real `dial` module in the environment still takes precedence. [Execution](docs/execution-and-web.md).
- A refused write or read under a system temp directory (`/tmp`, `/var/tmp`, the OS temp dir) now suggests the workspace `.tmp/<name>` scratch path instead of only offering a directory-access request. [Directory access](docs/directory-access.md).
- The "Could not prevent automatic sleep" notice now appears once per process instead of on every turn and worker, so headless and container runs without a system D-Bus are not flooded; each turn still tries to acquire the guard. [Agent loop](docs/agent-loop.md#automatic-sleep-prevention).
- Harbor trial diagnostics flag `wall_clock_exceeds_agent_elapsed` when the harness wall clock far exceeds the agent's own elapsed time (for example, host sleep), so affected timings are not read as slow agent work. [Benchmarks](docs/benchmarks.md#harbor-pilot-diagnostic-records).

## [0.3.11] - 2026-11-19

### Added

- Benchmark traces record every main-agent call that reached dispatch as a bounded per-call record: tool, a digest of its arguments, declared argument names only, duration, ok/error outcome, execution and read-reuse status, and an error digest. Raw argument values, paths, error text and undeclared argument names are never stored, and the report validator refuses records outside that shape. [Tool effectiveness](docs/tool-effectiveness.md#tool-trace-main-agent).
- Offline core-family coverage table for the tool audit, backed by a dispatcher smoke test for read, write, search, shell and the edit Replace method. Behavior cells remain open until a live benchmark report covers them. [Tool audit](docs/tool-audit.md#core-family-coverage-table-offline-executed).
- The same `edit` tool accepts Hashline, Replace, Patch, ApplyPatch and Sloppy arguments. `--edit-mode`, `[edit].mode`, and the per-model **Edit style** setting choose which grammar to show, not which to accept. Editable text reads provide Hashline anchors with any preference. [Editing](docs/tools.md#editing-configuration).
- Foreground shell calls can opt into `idle_timeout` independently of the wall deadline. Strict Unix PATH includes both trusted package-bin locations when available. Eval file helpers support explicit SHA-256 overwrite preconditions rather than silently reading and retrying a refused write. [Execution](docs/execution-and-web.md).
- After a validation command cannot launch, a source-bound Eval check can settle the standalone-artifact reminder without being reported as a shell test or satisfying an operator requirement. [Verification scope](docs/requirement-verification.md).
- Release binaries and the Docker image include CPython and its standard library for Python Eval. Dial uses the bundled interpreter when no project environment or explicit interpreter override is selected; it does not put `python3` on the shell `PATH` or bundle third-party Python packages. Eval also distinguishes Node from embedded JavaScript and explains malformed calls before startup. Standalone-artifact checks are directed to use the requested consumer and compare output types as well as values. See [execution](docs/execution-and-web.md) and [Docker](docs/docker.md).
- Eval checks can bind a local assertion to a saved file’s SHA-256 and the runtime that ran it. Verification reports distinguish changed or unavailable bytes from a current match without rerunning the assertion. See [execution](docs/execution-and-web.md#persistent-kernels-and-evaluation).
- Benchmark reports can show how long a turn continued after its last observed passing check, even when the turn timed out. See [benchmarks](docs/benchmarks.md#headline-score).
- Local model requests can show a one-response repair brief after a classified code failure, quoting the diagnostic alongside the revision it checked. Clean passes and permission refusals do not trigger it. See [agent loop](docs/agent-loop.md).
- Live voice clients can run a hands-free conversation: `live_transcript` reports what `live_listen` heard before its turn runs, and `live_speech` (`speaking` true/false) brackets each spoken reply so a client knows when to listen again. Dial Desktop's voice mode uses both. See [voice](docs/voice.md#live-voice).
- Live voice: `live_level` reports the microphone level about ten times a second while `live_listen` records, and `live_speak` reads any text aloud (or stops reading) in or out of a live session, so clients can show a level meter and offer **Read aloud** on a reply. Recordings now measure the room's noise for their first 300 ms and keep only sound that stays clearly above it, so a fan or room noise is no longer transcribed as speech and sent as a turn. `voice.stt.input_device` (**Microphone** in Settings → Voice) records from a named microphone instead of the system default. See [voice](docs/voice.md#live-voice).
- Windows release archives ship a timestamped, Authenticode-signed `dial.exe` for x64 and ARM64. The signed checksum manifest covers the final archives.
- `verification.quality_review` (off by default; **Review work quality before finishing** in `/settings`) asks the agent, once per request that changed files, to review its finished work before answering: render and inspect visual changes with a fresh screenshot, reread changed code and run relevant checks, fix material problems and report what remains unverified. See [requirement verification](docs/requirement-verification.md#quality-review-before-finishing).
- `dial update --check` reports whether a newer release exists and how `dial update` would install it, without changing anything; `--json` prints one object (`current`, `latest`, `update_available`, `installation`, `method`, `can_update`, `update_command`, `error`) for frontends such as Dial Desktop, which uses it to keep the engine updated. See [release and installation](docs/release-and-install.md#install-a-release).
- `/models` → Roles lists model presets below the roles. Create one from the current roles, then apply, update, rename or delete it in place. `/modelpreset` gains `new`, `update`, `rename` and `apply`. A preset now restores the Conversation model and every role's thinking level. Picking a model for a role asks for its thinking level right away, `t` changes a role's level, and each role shows its level next to the model name. See [models and roles](docs/terminal-models.md).
- The transcript gives more events their own card. Model switches read `from → to` with the reason. Advisor reviews are a quoted card marked unverified. Recoveries are an amber card. Investigation rewinds draw a divider like compaction. Provider errors name a recognised cause and the usual fix. A call approved at the prompt keeps an `approved` mark. Completed `git commit`/`git push` and `web_search` calls are summarised as commit, push and sources rows. Runs of skill, tool or learning notes fold into one counted row. RPC `notice` events add an optional typed `detail` (`model_switch`, `review`). See [turns](docs/terminal-turns.md#transcript-cards) and [RPC](docs/rpc-and-acp.md).
- Plain `dial rpc` serves `code_history` (`/code-history` search and show) and `stats` (`/stats <range>`) as read-only methods that answer off the agent, so clients no longer need the terminal for them. Clearing code history stays a confirmed terminal action. See [RPC](docs/rpc-and-acp.md).
- Asking what was decided, agreed or preferred now offers the `memory` tool automatically. `memory`, `session_search` and `history` descriptions point to each other, and [tools](docs/tools.md) has a guide to which recall tool answers which question.
- [Benchmarks](docs/benchmarks.md#experimental-settings-ledger) keep a ledger of every `experimental.*` setting, with its default and measurement status. A test keeps the ledger in step with the declared settings.
- More transcript cards. A completed `verify` reads as one row with its counts, or as a card that lists each check that did not pass with the first error to fix: red for code failures, amber for environment, permission or timeout results. `git status` shows the branch, tracking state and per-file rows. `git diff` shows the changed files with their line counts. A settled card now keeps the view the tool built from its structured result instead of rebuilding it from the text alone. See [turns](docs/terminal-turns.md#transcript-cards).
- Eval cells that repeat one code shape three times in a row, with no passing check or committed source change, get the same advisory note as repeated edits. See [agent loop](docs/agent-loop.md).

### Changed

- Read-only `bash` inspections of literal workspace files (`cat`, `wc`, `head`, `tail`, `stat`) can run in the same native wave as writes to other files, and they wait only behind writes to the files they name. Every other read-only shell form still waits behind writes. See [agent loop](docs/agent-loop.md#failed-prerequisites-and-tool-receipts).
- A repeated routine nonzero shell exit gets one compact recovery line with its streak count, not the full recovery block. Three failed `edit` or `write` calls to one file that commit nothing also count toward the experimental adaptive output-effort signal. See [agent loop](docs/agent-loop.md).
- Unpinned local model routes now default to Hashline instead of Replace, matching hosted routes. Explicit `[edit] mode` applies unless a higher-priority pin or explicit local override selects another mode. See [editing](docs/tools.md).
- Pressing `x` (or `Delete`) on a role in `/models` → Roles now unsets its assigned model immediately without opening a confirmation screen, matching direct model selection.
- Once a portable summary starts, its input replaces large successful observations with artifact pointers when that saves space. Stored history, errors, mutations and observations without a retrieval artifact are unchanged. See [the agent loop](docs/agent-loop.md).

### Fixed

- Strict tool generation leaves the `edit` tool's preferred grammar as guidance, so the model can still send any supported edit grammar. Other eligible tools remain strict.
- Unsigned release candidates check out the exact commit of their GitHub Actions event rather than accepting a checkout ref from the caller.
- Updated resvg and Cargo dependencies, refreshed the hashed FastAPI CI dependency, and synchronized Homebrew and AUR metadata with the published 0.3.10 archives.
- Model-registered acceptance checks no longer rerun after every edit batch by default. While jobs or tests run, Dial directs the model to do independent work first. Explicit checks and completion checks are unchanged. See [the agent loop](docs/agent-loop.md).
- Desktop scripts and Eval can take a screenshot on an entry from `windows()` without a second lookup in user code. Existing window metadata remains available. See [computer run source and recovery](docs/execution-and-web.md#computer-run-source-and-recovery).
- Model tool calls tolerate more unambiguous spelling variations without adding aliases to tool definitions or bypassing validation and approval. See [tool reliability](docs/tools.md#tool-reliability-and-measured-interfaces).
- The [compact transcript](docs/everyday.md#review) names changed paths and shows the check verdict without expanding tool output. The [terminal tab](docs/terminal-integration.md#terminal-integration) now says what Dial is doing or waiting for instead of relying on a colored circle.
- Benchmark timeouts and stalls keep what the harness observed. A case that timed out after a send with no runtime ledger now reports token usage as unknown rather than zero, even when no usage event arrived. Live `model_progress` counts for an unfinished request are kept as a separate `inflight_progress` observation (never summed into totals), and the failure names the last child event and its age (`docs/benchmarks.md`).
- Benchmark machine runs can opt into `case_inactivity_secs`, a silence bound separate from the wall deadline. It defaults to off and restarts only on meaningful progress (dispatch, new output, tool activity, usage, or changed progress counts), so repeated identical reports and notices do not keep a stalled local server alive. A silent case fails with its metrics and in-flight counts kept (`docs/benchmarks.md#machine-configuration-comparisons`).
- Control-state publications that repeat the stored state no longer flush the runtime when nothing is waiting, so an idle no-op publication leaves runtime-flush counters unchanged. Publication counters still count every attempt and equal state, and any waiting runtime snapshot still persists on that publication.
- [Architecture](ARCHITECTURE.md) now states the hosted core tool budget the code enforces (25 KiB, not 24 KiB). The embedded eval engine reuses the controller's frame limit, and a test keeps the Node, embedded and Python driver limits equal to it.
- Timed benchmark cases pass their remaining time to the agent, so it can prioritize finishing before the runner's unchanged hard cutoff. Follow-up turns share the deadline; unlimited cases stay unlimited. See [benchmarks](docs/benchmarks.md#headline-score).
- Batched reads, including `tool.batch` callbacks, refill a `task.max_concurrency` window as calls finish and return results in request order. Capped provider routes reserve slots for queued requests in arrival order. See [asynchronous execution](docs/async-execution.md).
- Foreground verification can batch consecutive, individually authorized read-only inspections with known inputs and effects, up to four or `task.max_concurrency` if lower. Check freshness and results are settled separately; tests with unknown effects, reproductions and coverage checks stay serial. Auxiliary roles on capped providers report queue wait separately from transport time. See [asynchronous execution](docs/async-execution.md) and [LLM transport](docs/llm-transport.md).
- Ready MCP servers can join at the start of a turn without waiting for slower connections. Servers whose tool-name prefixes can collide join together, and passive arrivals do not change the offered tools mid-turn. See [extensibility](docs/extensibility.md).
- Generated images remain in chat when `/watch` is attached; the watch pane receives a copy. Screenshots still move to the watch pane. See [image generation](docs/image-generation.md).
- Some opaque HTTP 400 `invalid_request_error` responses now point to authentication in `/providers`, including re-authentication for subscription or OAuth routes. Dial does not retry the request automatically on the strength of that hint.
- `bg` accepts `job` and `name` aliases and scans spilled logs for readiness matches after output outgrows the ring buffer. Background job lifecycle changes can release retry barriers for commands that depend on a service.
- `task push` accepts a single `message` or `task` and can send it to an individual worker or resume a finished job. Individual workers support `peek`, and `resume` waits briefly for a settling worker before refusing.
- `verify` accepts `repro:` and `acceptance:` prefixes on targets, longer reproduction names and a `node --test` fallback. `history` infers an omitted action, `session_search` accepts a query when reading raw history, tool loading suggests eligible alternatives for unknown names, and `todo` working-state note fields accept objects or strings as well as lists.
- `read` and `grep` expand leading `~/` and `$TMPDIR/`; search can use an explicit scratch scope, a safe single-file symlink, or a Rust module directory when its corresponding `.rs` file is missing. Reads into package caches can suggest `dep_source`, and small single-file read budgets leave room for source rows.
- Hashline `edit` can append with `PUT >$:` after a file snapshot has been witnessed, can re-anchor across larger diffs, and names a smaller reread range when anchors in a large file go stale.
- Embedded JavaScript Eval provides `require('fs')` and `require('path')` shims; file operations still use governed tool callbacks. Embedded `grep` accepts escaped basic-regex operators, and `env` with arguments uses the program on `PATH`.
- Browser `run` exposes a page-realm `page` helper, not a host Playwright handle. Browser `run` and `call` accept `observe`. Desktop window screenshots retry once if the window resizes mid-capture, and moving an already-visible window to the current Space is a no-op, including in fullscreen. macOS background keyboard refusals explain the takeover and accessibility alternatives.
- Failure of a dedicated `turn_drafter` model can fall back to sending the original message, but interruptions do not. Empty `{}` calls missing required arguments point out possible truncation. Local image-server startup diagnostics offer memory troubleshooting for SIGKILL or reported allocation failures.
- Daily coding reliability: applicable checks no longer borrow another check's passing verdict; current focused checks do not relabel stale shell checks. Focused selection handles root workspace packages, deleted API callers, changed JavaScript tests and nested Go modules. See [verification](docs/requirement-verification.md).
- Recovery preserves permission/cancellation boundaries despite uncertain effects or forged retry text; stream recovery rejects uncommitted tails and refuses lossy reclamation. Completion footers retain uncertainty and observed-phase timing, and efficiency records explicit steering/interruption events. Benchmark reports retain missing timing/usage as unknown and include failed attempts in per-success work. These are contract fixes; live-model quality and speed effects are unmeasured. See [terminal turns](docs/terminal-turns.md) and [benchmarks](docs/benchmarks.md).
- Keyboard shortcuts: recap cards accept Shift+function keys as well as Alt/Option+digits, including U.S./ABC Option glyphs on macOS. Mac hints prefer function keys for application shortcuts with Option alternatives, and Windows Settings shows Ctrl+4 first. The shortcut recorder no longer saves Command or Windows-key combinations as unmodified keys.
- Provider turns: Chat Completions recognizes refusals and tool names streamed before arguments. Responses counts streamed refusal text as progress, avoids reparsing each output event, and routes token-limited calls to length recovery without executing or replaying them. Local text-call repair no longer converts truncated or filtered replies into actions. GitLab Duo Agent honors the configured stream idle limit, and Devin no longer waits for EOF after its completion trailer. See [LLM transport](docs/llm-transport.md#remote-idle-limits-and-prompt-cache-keys).
- Responses treats a completed refusal as a declined turn and waits for terminal status before rejecting a tool item missing arguments, so a token-limit stop can recover. GitLab Duo Agent WebSocket setup now honors the request timeout rather than a fixed 30 seconds, and a stalled upgrade can be cancelled.
- Generated artifacts: Dial pairs a write with an offered check of the saved file and avoids recommending Python helpers when neither shell name resolves. Failed writes no longer allow dependent read-only shell checks to validate stale contents. Harbor diagnostics separate official outcomes from passing-run cost and observed repair work.
- `verify` and `finish` tool cards name what they check or how the request ended (`Verify repro: test_add`, `Verify rerun failed checks`, `Finish completed`) instead of showing the call's raw JSON arguments, in the terminal and in clients that read `tool_card` events.
- An unavailable validation helper followed by a standalone file edit no longer silently ends in successful completion without a current check. Dial asks for a focused behavioral check or a concrete blocker.
- When Bash cannot find Python, Dial recommends only an already-offered, launcher-backed eval cell and distinguishes behavioral validation from file inspection.
- `dial benchmark` no longer fails every case with "Continue with ChatGPT in /providers first" for people signed in with a ChatGPT or Claude subscription: benchmark runs now use existing subscription sign-ins in place by default (tokens are still never copied, and the store stays protected from agent tools). `--isolated-auth` restores the old isolation; `--share-auth` is still accepted. See [benchmarks](docs/benchmarks.md#using-an-existing-subscription-sign-in).
- Dial’s tool guidance now favors reading inputs, computing, writing, and validating a new generated artifact in one run when the inputs and output contract are clear. This avoids prompting separate inspection and write turns without relaxing source-edit rules or required checks.
- A reply cut off at the output limit is retried with up to the selected model's stated output maximum (from its model profile, live metadata or the bundled catalog) instead of a fixed 32,768 tokens, so a large `write` can fit in one call; models that state no maximum keep the 32,768-token ceiling, and a smaller stated maximum is no longer exceeded. When a tool call still cannot fit, the recovery note states the limit and why it cannot grow instead of telling the model to write the file in parts and grow it with `edit`s.
- A missing print prompt, invalid output schema, or missing required model no longer leaves a fork behind. Mistyped `/new`, `/exit`, and undo counts now show usage before interrupting work. Checkpoint group restore uses the version shown in its confirmation; opening the file list skips diffing files that have never been marked reviewed.
- History search results can be reopened with `/search` while idle or working, without rerunning the query. Loading more keeps the previous page available; repeated requests no longer restart a pending or exhausted search. Terminal and RPC search now resolve titles in one catalogue pass per page.
- `/queue` now opens the same Activity tab while idle and working. Picker actions track the selected message, and extra arguments to edit/remove leave the queue unchanged. Queue actions and the busy context count no longer copy every message body.
- `/help models` and other names shared by commands and guides now show both. Unknown names list the available topics, and text help reflects the configured busy-send action. The [quickstart](docs/quickstart.md) distinguishes file-only restore from conversation undo.
- On Unix, closing a session's input-recovery writer explicitly releases its lock. A duplicated descriptor no longer prevents that session's saved draft and queue from reopening.
- Mistyped `/plan`, `/approval`, `/laya`, `/tree`, `/fork`, `/cancel` and `/message` arguments now show usage at once, idle or working, instead of stopping the turn or waiting until it ends to fail. `/workers <id>`, `/message` and `/cancel` answer in text rather than raw JSON, and read the same on both routes. `/undo` and `/undo files` name the files they restored and removed in the same words; `/undo` with no turn to rewind says so. Usage messages are capitalized consistently.
- An idle session whose selected-memory maintenance pass keeps failing no longer retries it every 30 seconds and appends a runtime record each time (one hour idle wrote 121 records, about 1.5 MB, to one session file). Each failed pass doubles the wait, up to 30 minutes, until a pass finishes or a turn runs, and the record now carries the reason the pass did not finish.
- The built-in `openai` provider now uses the Responses API instead of chat completions. Over chat completions every tool step discarded the model's reasoning, and Responses-only models such as `gpt-5-codex` and the `-pro` models could not be reached with an API key. An endpoint that sets `protocol` explicitly is unchanged.
- A `read` that returns 300 or more lines of a source file now ends with a one-line hint to start with `:outline` or `:sym=NAME` next time. Reads below the output cap were returned in full with no such nudge; in one session, reads made up 189 KB of 512 KB of tool output, mostly whole files and 500-line ranges.

### Removed

- The `ui.status_transparent` setting (**Transparent background** in `/settings`) is gone. It stopped having any effect once the status line no longer painted a background. Config files that still set it keep loading; the value is ignored.

## [0.3.10] - 2026-11-17

### Added

- Native RPC `search_sessions` exposes bounded, read-only history search with entry IDs, previews, titles and `has_more`; it runs through background read jobs and returns coded validation/admission failures. See [RPC and ACP](docs/rpc-and-acp.md).
- `sandbox.serial_ports` (off by default) lets sandboxed shell commands open USB serial adapters, so Arduino and ESP32 boards can be flashed and monitored with `arduino-cli`, `esptool` or PlatformIO under the `dev` or `strict` sandbox. Only USB serial devices are granted (macOS `/dev/cu.usbserial*`, `usbmodem*`, `SLAB_USBtoUART*`, `wchusbserial*`; Linux `/dev/ttyUSB*`, `/dev/ttyACM*`). See [tools](docs/tools.md).
- Native RPC now serves working modes, goal continuations, persistent side conversations, session archive/branch/label/pack/move operations, schedule management, gated learning inspection/admission, and collaboration hosting, invitation, joining and teardown. Contracts remain native-only; terminal workflows without complete equivalents retain honest parity classifications. See [native workflow operations](docs/rpc-and-acp.md#native-workflow-operations).
- `recovery_snapshot` supplies a consistent idle history/live-state recovery fence for RPC clients; oversized histories and active workers are refused rather than silently truncated or combined from racing queries.
- RPC now exposes the checks, evidence, policy, skills and reliability workflows through validated requests and coded refusals; skill changes require explicit confirmation. Other terminal-only workflows remain deferred. See [RPC and ACP](docs/rpc-and-acp.md).
- Downloaded local models can be deleted: Ctrl+D on any downloaded local model in `/models` (every model list and Get models) shows what will be removed and how much space it frees, then removes its folder from the Hugging Face cache, LM Studio or MLX-Serve store. Models outside those stores, linked folders and models the configuration selects are refused. RPC clients use `delete_local_model` (with `dry_run`). See [model downloads](docs/model-downloads.md#deleting-local-models).
- `/usage`, the status-line usage segment and the ChatGPT account label in `/providers` now show the account's plan or tier (for example `Plus`, `Pro`, `Max 20x`, a Copilot or Z.AI plan, or a Gemini tier). Claude's plan is read from its profile. RPC clients get the same data from the new `usage` method.
- Dial runs downloaded image checkpoints itself on macOS, Linux and Windows. Assigning one to the `image` role makes `image_gen` start stable-diffusion.cpp's `sd-server` on loopback for the call, load the checkpoint (a single `.safetensors`/`.ckpt` file, a Diffusers UNet layout such as SD 1.x/2.x/XL, or a transformer layout such as FLUX, SD3 or Krea 2) and stop the server afterwards. Configured steps and seed apply, and source-image edits work. `/setup sd-cpp` installs a pinned, checksum-verified `sd-server` release (macOS arm64, Linux x64, Windows x64) into Dial's `tools/sd-cpp` folder; `DIAL_SD_SERVER` selects another build, such as Vulkan or CUDA. MLX-quantized packs (mflux, MLX-Serve) cannot be read by stable-diffusion.cpp, so the picker lists them as unavailable and gives the reason.
- Downloading and running image models takes yes/no answers instead of manual setup. The Images shelf in `/models` → Get models now finds Diffusers text-to-image repositories, which Dial runs, and downloads only the files stable-diffusion.cpp loads (half-precision weights when offered, no duplicate checkpoints or sample images). Enter on a downloaded MLX-quantized pack offers to download the original model it was converted from, with its size. The first `image_gen` call without an installed `sd-server` asks to install it.

### Fixed

- ChatGPT subscription: newly released models no longer fail with `model_not_found` because Dial reported an outdated Codex client version. The reported version now follows the latest published Codex CLI (checked at most daily during model discovery) or a newer local Codex install. **Sign out** of a ChatGPT account now removes the account and its cached model list instead of keeping an empty registration, and resetting the provider also clears cached model lists. See [providers](docs/provider-catalog.md).
- Question dialogs keep choices and footers stationary when switching between long and short previews. Custom answers, notes and attachment paths have labelled borders and normal-contrast input text. `/usage` keeps quota bucket names and unlimited/overage notes instead of showing indistinguishable monthly rows. See [questions](docs/terminal-turns.md) and [commands](docs/terminal-commands.md).
- Broader UI workflow fixes: Home yields to prompt-history search and honors configured launch hints; external-editor returns preserve queued edits, and arrow navigation respects wrapped rows. Provider forms keep active input and errors visible on short panels. Removal and installation reviews wrap long consequences and paths and scroll independently. Busy history actions no longer disappear, Attention drill-down retains its origin, and session-picker help scrolls. Question dialogs keep essential controls visible and expose complete question/details text. Compact model/provider captions distinguish saving to this project from all projects. See [composer](docs/terminal-composer.md), [settings](docs/terminal-settings.md), [sessions](docs/terminal-sessions.md) and [questions](docs/terminal-turns.md).
- Provider API-key and add-provider forms wrap long help, validation errors and endpoint details. PageUp/PageDown scroll the complete copy independently of the pinned input, preserving editor navigation and credential masking. See [settings](docs/terminal-settings.md).
- UI integration follow-up: key sheets and peer boards scroll at short heights; more panels support safe mouse selection; Ctrl+B consistently changes settings scope while header Ctrl+S saves. Activity includes Downloads, reports unavailable Attention sources, opens exact workers/processes and uses stable queued-message identities. Inbox preserves unread notices preferentially, counts overflow and recurring arrivals, offers an unread filter, and uses explicit notification metadata. Desktop cards avoid raw call JSON, compact status hides account IDs, Stats reuses report layouts, and collapsed previews bound huge source lines. F10 Controls can inspect one retained tool call without expanding the entire transcript. See [shortcuts](docs/terminal-shortcuts.md), [commands](docs/terminal-commands.md) and [rendering](docs/tui-rendering.md).
- Terminal UI audit fixes: Git hunk/line discards require confirmation, message generation no longer stages implicitly, Git mutations run off the input thread, and Git text fields use the shared editor/navigation. Job terminals preserve emulator styling, child paste mode and modified keys. Path browsing is asynchronous with persistent partial-list warnings and native path semantics. History search loads more results with honest counts and background title lookup. Models have wrapped, scrollable details and adaptive metadata columns; the action palette is compact with discoverable local search. Collapsed tool output avoids laying out hidden source lines. See [terminal commands](docs/terminal-commands.md), [models](docs/terminal-models.md), [settings](docs/terminal-settings.md), [sessions](docs/terminal-sessions.md), [background services](docs/background-services.md) and [rendering](docs/tui-rendering.md).
- Runtime hardening bounds ranged-read allocation, combined PTY dimensions, environment version probes, browser recordings and controller stdout backlog. Background eval retains workspace exclusion; Windows background output and queued-input wakeups honor lifecycle deadlines.
- Browser execution timeouts quarantine the adapter and revoke its WebSocket bridges without closing attached operator pages. Captures preserve Unicode boundaries, and performance receipts distinguish unavailable, provisional and partial-history measurements.
- RPC/ACP session activation and steering are tied to the active turn; exact ACP resume refuses contention rather than creating hidden forks. Clients settle tracked goal responses, preserve remote collaboration outcomes, retire retry drafts without inventing effects, and report disconnected tool outcomes as unknown. Unchanged side polls avoid rebuilding history.
- Session packs include worker artifact references and refuse orphan companions; uncertain transfer publication retains the destination. Settings compensate both affected layers on failure, prompt history fits the serialized byte limit, and schedule acknowledgment includes directory synchronization on Unix.
- Auxiliary provider admission uses the actual routed role without duplicate permits; steering validates canonical model fingerprints rather than display labels, and daily compute accounting splits UTC-boundary usage.
- Update installation locks release explicitly before descriptor teardown, so a concurrently inherited descriptor cannot keep a finished update's lock held.
- Option shortcuts (`Option+K` palette, `Option+M` models, `Option+R`, `Option+P`, `Option+O`, `Option+S`, `Option+A`, `Option+W`, word movement and others) now work in macOS terminals whose Option key types characters, such as iTerm2's default "Option key sends: Normal". Previously they typed `˚`, `µ`, `®` and similar into the draft. With a U.S. or ABC layout the character is read back as its bound Option shortcut; other layouts keep typing it. See [keyboard shortcuts](docs/terminal-shortcuts.md).
- Pending memory deltas remain eligible for consolidation after a partial batch; lease exclusion and the configured maintenance interval still apply.
- Embedding code search uses bounded descriptor reads, reports truncated traversal, isolates vector caches by route, and incrementally evicts cached vectors within a byte budget. File collection and ranking no longer hold the shared embedder mutex.
- Rust-client history preserves explicit tool outcome facts and treats missing legacy success metadata as unknown. History alone no longer clears event-gap recovery. Transport queues now enforce byte budgets as well as frame counts, and dropping a client transfers child cleanup to a background reaper instead of waiting on the caller thread.
- Scheduler run timestamps, watch baselines and pending/review state are saved atomically together, with legacy history still readable. Failed saves pause new launches, persistent watch errors honor their retry backoff, and edits during a run receive one debounced follow-up; further changes pause the schedule for review instead of looping or disappearing. Remove and re-add a reviewed schedule to resume it.
- RPC administrative reads and usage requests share a four-job admission limit and return `busy` when saturated. Connection closure cancels supported work and suppresses late results. `/checks` and RPC check edits validate and update saved configuration under the same locks, including repeated additions and remove/re-add sequences before settings are applied. Git check planning preserves quoted filenames and handles nested project roots and renames.
- Rust client restarts return `Restarted { client, handoff }`: an owned, bounded old-connection stream that distinguishes incomplete waits from completion, including failure recovery. `Conversation::new_connection` resets connection sequence tracking and invalidates old prompts and turn IDs without discarding history. Callers must drain the handoff before adopting the new stream; see [client contracts](docs/client-contracts.md).
- Replacing or disabling a telemetry exporter closes open turns as interrupted and flushes them to their original destination, preserving parent spans.
- Memory consolidation preserves meaning-changing near-duplicates instead of deleting facts on word similarity. Repeated recall queries reuse a bounded, route-aware query-vector cache, and Ollama embedding autostart respects the recall deadline without holding its state lock through readiness polling.
- Tool output and replacement progress snapshots retain call IDs across the runtime and RPC, keeping parallel calls of the same tool separate. RPC tool outcomes retain structured data and effects, and discarded provider attempts have an explicit retry boundary.
- The Rust client's conversation reducer supports request-correlated turns, abandoned retry attempts and indexed tool rows. Refused restarts return the running client; synchronous calls bound deferred messages by count and bytes without dropping them. The headless example now exits unsuccessfully when a turn fails or the engine disconnects early. See [client contracts](docs/client-contracts.md).
- Scheduling refuses unreadable or malformed run/watch history rather than treating it as an empty history and re-running work. Telemetry flush/shutdown barriers wait for queue admission within a deadline and report delivery or acknowledgement failures instead of silently dropping them.
- FLUX.2 image models (such as FLUX.2 klein) now load in `image_gen`. stable-diffusion.cpp misreads their Diffusers transformer as FLUX.1 and refused its tensors, so Dial now downloads and loads the repository's original single-file transformer with the Diffusers VAE and Qwen3 encoder; a FLUX.2 download made earlier is refused with a note to download it again.
- `image_gen` on a ChatGPT account without the hosted image tool (for example a free plan) now reports that the account lacks it instead of a bare `HTTP 400: Tool choice 'image_generation' not found`, and stops offering `image_gen` for that account until Dial restarts.
- The model picker no longer tells you to serve every downloaded image checkpoint with MLX-Serve. Checkpoints Dial can run are selectable, and the rest show why they cannot run. It used to say only "the provider reports it as unavailable".
- Upgrading a ChatGPT plan no longer requires signing in to the ChatGPT subscription provider again. Dial kept the old access token, which records the plan it was issued for, until it expired, so the new plan's models and limits stayed unavailable. Model discovery now renews a token older than ten minutes, and a request refused for credentials or plan limits renews the sign-in once and retries on the new plan.
- `/providers` no longer lags. Every frame re-read and locked the saved-credentials file once per listed provider to show "key saved". The panel now asks once per endpoint and asks again only after a key is saved or removed, the configuration changes, or providers are rescanned.
- `image_gen` no longer fails with "must return exactly one image" when a model returns several images. Each image is saved: the first to the requested output, the rest as `name-2.ext`, `name-3.ext` and so on. Existing files are never overwritten, and one call writes at most eight images. This covers the Responses hosted tool (including ChatGPT sign-in), chat-completion images, OpenAI-compatible Images APIs, Gemini, Imagen, ComfyUI, fal and Replicate.
- Generated images now always appear in the chat. `/image generate`, `/image edit` and `/image gif` showed only the text result, and a model call that returned several images previewed only the first. Every written image is now previewed, and each is attached for vision models. In iTerm2 the preview's clickable path opens the image in its viewer instead of sending it to the text editor with a line number.
- Generated images stay in the chat while a `/watch` pane is attached. The pane used to take every image, so `image_gen` and `/image` results showed only "Screenshot sent to the watch pane"; now only screenshots move there and generated images are previewed inline and copied to the pane.

### Changed

- **Terminal UI polish.** Approval prompts explain why confirmation is needed, and tool cards say **awaiting approval**. Turn reports now separate model time from tool runs and approval waits. Shift+Tab no longer cycles into Full auto. Answers and completions already seen on screen no longer create unread Inbox notices; an explicitly unfocused terminal can still receive completion notices.
- The command and action menus return more relevant search matches. F10 Controls shows the planning action that applies and spells out context usage. Settings summarizes overrides once and counts hidden tabs. The model picker preserves model ID casing, aligns capability icons and explains provider failures. The all-projects session picker names its scope and labels Enter on the current session **return to it**. See [settings](docs/terminal-settings.md), [models](docs/terminal-models.md) and [sessions](docs/terminal-sessions.md).

## [0.3.9] - 2026-11-16

### Fixed

- Windows terminal setup no longer requests Kitty keyboard reports that the native console input backend cannot decode, preventing key-release sequences such as `[99;1:3u` from appearing in the composer.
- Checkpoint discovery now fails closed on directory-read errors and numeric symlink/non-directory entries. Rollback, conversation undo and selective restore no longer skip unavailable history.
- Failed RPC client handshakes terminate the child immediately instead of adding the five-second graceful-drop wait to connection timeouts.
- The Rust client's `mcp_login(server)` now returns a request id instead of blocking for completion, allowing callers to poll authorization URLs and prompts and answer them before login finishes.
- `/rollback` now refuses unreadable checkpoint manifests before touching files, rather than skipping newer turns and undoing more work than requested.
- The Rust RPC client queues writes through a bounded FIFO worker, so a non-reading engine cannot trap request submission, call timeouts or shutdown. Queue-full refusals send nothing; admitted requests retain unknown-outcome accounting on timeout or disconnect.
- Malformed Unicode request targets in the sandbox network proxy now return HTTP 400 instead of panicking the connection handler.
- Composer paste and image chips are now atomic: the cursor skips over them, and an edit touching part of one removes the whole chip (one undo restores it). Previously a chip broken by typing or a word kill was sent as its literal marker, silently dropping the pasted text or image.
- On Windows, AltGr characters (reported as Ctrl+Alt: `@`, `{`, `€` on many European layouts) now type in the composer and every dialog text field instead of being dropped. A Ctrl+Alt letter or digit stays a shortcut.
- Up and Down in the composer move by wrapped screen rows, so Up in a long one-paragraph draft no longer jumps straight into history.
- History search (`Ctrl+R`) keeps the highlighted entry when slower provider results arrive, and a failed provider lookup no longer stops later searches for the rest of the session.
- During a turn, the shared `Ctrl+C` closes an open history search first (as when idle); the next press stops the turn and keeps the draft. The hint says "close search".
- The double-Left gesture for the worker hub now needs two Left presses in a row; another key in between resets it.
- Long voice dictation collapses to a `[Dictation #n …]` chip instead of one labelled as a paste.
- A question that times out and picks an answer for you now says which option it chose, on the next question and in the transcript.
- In a terminal narrower than the composer box, an open history search or `/` menu now shows its line instead of taking keys invisibly.
- Composer undo coalesces a run of Backspace or Delete presses into one step, and undo history is bounded by total size, so editing a very large draft no longer keeps up to a hundred full copies.
- Recalling a prompt sent earlier in the session with paste or image chips shows the chips again instead of flooding the box with the expanded text.
- Single-line search and name fields in dialogs (session and tree pickers, history, stats, settings, models, downloads, Git) now accept the editor's word delete (`Ctrl+W`, `Alt+Backspace`) and line delete (`Ctrl+U`) alongside Backspace.
- Provider retry status no longer suggests `/retry now`, which was refused with a usage error; it says `/retry skips the wait` and names the bound stop key. The retry note no longer says "; stops" with no key when interrupt is unbound, and a later attempt that fails for a different reason is now noted instead of hidden.
- The Responses compaction stream now recognizes ChatGPT plan-sharing limits (and the other codes the main stream knows) through one shared table, so an exhausted plan is reported as a quota error instead of being retried ten times as a transient failure.
- An unrecognized Responses failure now names the provider's own code, error type and rejected parameter when they are plain identifiers (`code: unclassified_failure, provider code: …, type: …, param: …`), or says the provider sent no code; provider messages are still never shown. A failure the provider marks as `invalid_request_error`, or that names a rejected parameter, is no longer retried ten times. A rejected `reasoning…` parameter (for example `ultra` effort on a ChatGPT plan whose catalog lists it but whose server refuses it) says to choose a lower level with `/effort`.
- The status bar shortens a long `[account …]` id to its first 8 characters.

- Exact and fuzzy `old_string` edits no longer rewrite stray carriage returns elsewhere in the file: a lone `\r` (or the extra `\r` of a `\r\r\n` line) in an untouched line was turned into a line break. The replacement now works on the same CRLF-only normalized text the edit pipeline reads and witnesses.
- Provider rate-limit window headers sent as a bare number (`x-ratelimit-reset-requests: 60`) are read as seconds from now, or as an epoch timestamp when that large, instead of being discarded as a 1970 date; quota-reset waits now see them.
- A finished provider retry wait can no longer clear or consume a newer wait on the same retry control.
- Rejected credentials (HTTP 401/403) now give the repair advice once. The error repeated "check the API key or sign in through /providers" from both the provider error and its wrapper (nearly three times for Anthropic); a provider-specific variable such as `OPENAI_API_KEY` is still named when the provider error does not.
- Notebook edits keep a lone `\r` inside a cell's source. The editable notebook view split such a cell line in two and the saved cell turned the `\r` into a line break; notebooks now use the same CRLF-only normalization as other files.
- The terminal's Git status probe and `@diff` attachments no longer run repository-configured `filter.<name>.clean`/`process` drivers. Like the `git` tool, they now disable filter drivers, so a repository cannot run its own program outside the sandbox every few seconds.
- The Git guard now also refuses `git checkout <rev> [--] <path>`, `git rm -f`, `git checkout-index -f`, `git -c clean.requireForce=false clean`, and the destructive forms behind `timeout`, `sudo`, `doas`, `nice`, `ionice` and `stdbuf`.
- The `dev` sandbox denies reads of credential files that exist under the home directory: GitHub CLI tokens, Git credential stores, `.netrc`, `.npmrc`, `.pypirc`, RubyGems and (outside Linux) Cargo registry credentials.
- `/undo` and `/rollback` no longer stop forever at a file too large to checkpoint (over 8 MiB). The file is named as keeping the turn's content and the rest of the turn, and older turns, are restored. RPC `undo` reports these under `files.unrestorable`.
- Undoing a turn that created a file no longer deletes an empty directory that existed before the turn; only directories the turn created are removed.
- The sandbox network proxy replaces the client's `Host` header on plain `http://` requests with the host it checked, so an allowed address cannot be asked for a different virtual host.
- Paint throttles and refresh timers no longer subtract from `Instant::now()`, which could panic when Dial started within seconds of boot.
- Backspace in overlay inputs (session, tree, model, settings, extension, history, stats and Git message fields, and the watch pane) removes a whole character such as an accented letter or emoji, not one code point of it.
- Output sanitizing ends an unfinished escape sequence at a newline: a stray ESC no longer joins two lines, and an unterminated OSC/DCS no longer hides the rest of the output.
- The release workflow now finishes the Homebrew formula and AUR metadata update on its own. Its `release-packaging/<tag>` pull request received no CI run (pushes made with the workflow token start none), so main's required checks blocked the merge every release and Homebrew stayed on the previous version until someone merged it by hand. The packaging job now dispatches CI on that branch, waits for the required checks and then merges.

## [0.3.8] - 2026-11-14

### Added

- `/benchmark` opens a local agent/suite selection workspace with sequential live results, cancellation, private JSON evidence and an automatic SVG comparison image plus browser PNG export. The shared launch owner is available through native RPC. Dial trials use fresh settings homes and discard ambient Dial overrides; personal tuning is unchanged and model-quality effects are unmeasured. Python 3.11+ and a checkout are required; Harbor/SWE-bench remain separate runners ([benchmarks](docs/benchmarks.md#interactive-comparisons-benchmark)).
- Tool audit inventory, evidence receipts, behavior-report evaluation and coverage/closure gates, with offline contract tests and a CI ratchet against silently dropping coverage or findings. Missing native, operation-specific and live evidence remains explicit, not a passing audit ([tool audit](docs/tool-audit.md)).

### Changed

- Release binaries no longer use cross-crate thin LTO (`[profile.release] lto = false`). On a warm dependency cache, which is what release candidate jobs restore, a local Apple Silicon rebuild of the workspace crates dropped from 150 to 105 seconds and the binary shrank by about 1.7 MB, with no measurable `--version`/`--help` startup difference. Optimization level, codegen units, stripping and features are unchanged ([releases](docs/release-and-install.md#release-speed-and-measurement)).
- **Shorter CI critical path:** the portable Linux suite runs on two runners by Nextest hash
  partition, and the installed-binary, real-terminal and runtime checks run in their own job beside
  them instead of after them; the required `fmt, build, test (ubuntu-22.04)` check now gates on all
  three. The focused Windows and macOS contracts compile their selected test targets in one parallel
  Cargo build before running filters ([releases](docs/release-and-install.md)).

### Fixed

- Steering vector jobs explicitly release their mutation leases before closing file descriptors, so concurrent subprocess launches cannot prolong a finished job's lock. Portable Python test prerequisites now check FastAPI before collection and point to the pinned isolated CI environment.
- Task waits drain worker completion events and join the finished worker before reporting settlement, so immediate contract re-verification no longer races pending completion bookkeeping.
- Real MLX thinking tests include added tokenizer markers in their scripted logits and use the pinned parser's function-call syntax, preserving complete tool calls through reasoning redirection.
- Shell output cleanup makes a final bounded nonblocking read before declaring capture incomplete, so a descheduled waiter can observe already-ready output and EOF without extending the cleanup deadline or hiding a pipe that remains open.
- Benchmark comparisons now include wall-time, request, tool and input/output/cache metrics with explicit measurement coverage in live results, JSON and SVG/PNG exports; add installed Claude Code/Hermes choices, expose redacted per-agent setup errors, refuse the known Sonnet model-ID typo and skip repeated fatal setup failures without grading them as task failures ([benchmarks](docs/benchmarks.md#interactive-comparisons-benchmark)).
- Benchmark comparisons recognize Claude Code's expired-OAuth result and Hermes' missing Anthropic credentials as setup failures, so those agents stop after one trial with the redacted cause instead of repeating unauthenticated trials as execution errors.
- Benchmark source snapshots skip gitignored local data (such as a `benchmarks/` venv with absolute interpreter symlinks), so `dial benchmark` and `/benchmark` no longer fail copying it.
- When the user asks for an exact reply, Dial now sends only that reply, plus any blocker or unverified check, instead of adding its routine report. The `eval` description says that relative paths resolve in the project directory and that generated files should read input files instead of copying their data into code. Measured on `claude-sonnet-4-6`, hosted headline profile, 3 repetitions: pass rate rose from 2/6 to 5/6. The local efficiency suite (8 cases × 3) still passes 24/24, with 8% fewer requests and input tokens and 11% less wall time ([benchmarks](docs/benchmarks.md#headline-score)).
- Under `--sandbox dev` (and in `dial benchmark --share-auth`), editing a Python file no longer leaves the turn incomplete. The automatic `python AST` check used Dial's managed interpreter in protected Dial storage, which the sandbox hides. It now falls back to `python3` when sandboxed commands cannot launch that interpreter.
- The headline suite's `deferred-tool-discovery` case required calls to `tool_load` and `ast_search`, which were folded into `tool_search` and `grep`, so the case could never pass. It now asks the agent to discover, load and use the deferred `ast_edit` tool on `ledger.py`, which benchmark isolation keeps eligible; offline suite tests guard the change.
- The reliability suite's `amount-exact-decimal` prompt now states the accepted amount format. Its hidden check already rejected surrounding whitespace, `1.` and `.5`, which the old wording ("at most two fractional digits") allowed, so `claude-sonnet-4-6` failed it in 11 of 11 runs while its own tests passed. With the format stated it passed 5 of 5; the checks are unchanged, and an offline test keeps the prompt naming each rejected form.
- Restoring a retained file version preserves unchanged edit witnesses learned in intervening versions. Tool guidance reuses numbered source evidence instead of requiring redundant reads while preserving read-before-edit, evidence-based decisions and existing prompt budgets across built-in profiles.
- Foreground shell inspections can declare `expected_exit_codes` without hiding raw statuses or weakening acceptance checks. Child and in-process shell output share exit explanations ([shell](docs/shell.md#exit-status-and-inspection-results)).
- Tool-effectiveness comparisons preserve unknown candidate token usage instead of crashing or treating it as zero; audit efficiency gates keep missing usage inconclusive ([tool audit](docs/tool-audit.md#behavior-evaluation)).
- The release container image is published again: container staging refused the release archive's `LICENSE.node` (the bundled Node.js runtime's license, new in 0.3.7), so the v0.3.7 image was not published. The license is now staged and installed under `/usr/share/doc/dial/` ([docker](docs/docker.md)).

### Removed

- The "How Dial compares" documentation page (`docs/comparison.md`) and its links from the README, documentation index and quickstart.

## [0.3.7] - 2026-11-13

### Added

- Embedded shell on Windows gains the commands Unix hosts already had: `kill` (`-s`/`-n`/`-SIG`, `-l`, `%job`), `sleep` (cancelled with the run), and bundled `which`, `tee`, `seq`, `mktemp` and `realpath`. Bundled `kill`, `wait` and the new utilities run on every OS and resolve before PATH; Unix keeps the system `sleep` ([shell](docs/shell.md)).
- Agent-efficiency workflow support: source-backed task navigation packets, fair-share multi-file read previews, read-only `verify {plan:true}` requirement/check discovery, compact worker check/gap handoffs, three focused workflow skill examples, and parent/worker execution measurements in benchmarks. These extend existing owners; permissions and verification authority are unchanged. Live-model correctness, latency and token-cost effects are unmeasured ([tools](docs/tools.md), [skills](docs/skills.md), [subagents](docs/subagents.md), [requirement evidence](docs/requirement-verification.md), [tool effectiveness](docs/tool-effectiveness.md)).

- `dial rpc` covers more of the terminal for a future GUI. New methods: `set_approval`, `retry` and `restart_model` (`session_control`); `add_dir`, `remove_dir` and `list_dirs` (`workspace`); `list_jobs` and `stop_job` (`jobs`, answered during a turn); `apply_settings`, which applies saved settings to the running session, in place for approval and otherwise by rebuilding the agent around the same session as the terminal does; and `get_schema`, which returns the protocol's JSON Schema for client code generation. `send` takes `images` and `inline_images` attachments. `hello {interactive: true}` lets a client where a person answers receive directory-access prompts. `get_available_commands` rows carry an `rpc` field naming the method for each slash command, or why it is client presentation or terminal-only; a test keeps every command classified. `state` reports `approval` and `workspace`. `dial-client` gains matching helpers and `Launch::interactive` ([RPC and ACP](docs/rpc-and-acp.md), [client contracts](docs/client-contracts.md)).

- `/memory view` lists every saved fact in readable form: the project bank, then the user-wide bank, most recently updated first (up to 500 per bank), with each fact's reference, revision, age and source. With the semantic backend the view also shows the auto-retain state and how many turns are queued. `/memory view project|user` (`project|global` for provenance) shows one bank, and RPC `memory {"command":"view"}` returns the same data as JSON ([memory](docs/memory-and-learning.md)).

- The remaining terminal-only setup flows work over `dial rpc`: `extension_action` runs any `/extensions` action (install, import, enable, disable, remove, test, Smithery steps, catalog browsing, skill installs) through the overlay's owner, with `confirm` for risky actions and `extension_progress` events; `mcp_login`/`mcp_logout` sign in to remote MCP servers through the `auth_*` events; and `login` now serves every provider, including those that type an API key, pick a region or paste a cookie (`auth_prompt` gains `secret` so a GUI masks credentials). `apply_settings {reconnect: true}` reconnects MCP servers after a sign-in. `dial-client` gains `Conversation`, a toolkit-neutral view model that folds history and live events into display entries, and `extension_action`/`mcp_login` helpers. A parity test now refuses new terminal-only slash commands: every new terminal feature also gets an RPC method ([RPC and ACP](docs/rpc-and-acp.md), [client contracts](docs/client-contracts.md)).

- `make bench-headline` runs the fixed `local-tasks` suite as Dial's headline task score, writes the report and its progress journal under the Cargo target directory instead of `$TMPDIR`, and with `BASELINE=` compares against an earlier headline report (correctness before speed). A benchmark case that misses its whole-case deadline now names the elapsed time of each completed RPC phase and how long the pending request waited. No live run was performed for this change ([benchmarks](docs/benchmarks.md#headline-score)).
- Contributing policy: new opt-in integrations and built-in tools are paused until the headline score has a baseline ([contributing](CONTRIBUTING.md)).

### Changed

- Shell execution now defaults to Dial's embedded Bash-compatible engine on macOS, Linux and Windows, with bundled utilities resolved before PATH. Explicit system Bash and PowerShell backends remain available; builds without the embedded engine retain system fallbacks. Bundled `xargs` and `find -exec` dispatch through the shell engine rather than bypassing its builtins and functions; common `grep` and `sed` operations are supported without host utilities. The embedded host retains existing sandbox and process-lifecycle boundaries ([shell](docs/shell.md)).
- Release binaries now embed a SHA-256-pinned, target-specific Node runtime for the computer worker and default JavaScript eval/browser launchers, eliminating a separate Node installation for those launch paths. Explicit runtime overrides and unbundled source-build fallbacks remain available. Installed-artifact gates exercise the real computer worker's startup, ping/pong and acknowledged shutdown with no host Node on PATH; musl checks run in Alpine with its documented system libraries ([release runtime](docs/release-and-install.md#bundled-execution-runtime-and-installed-feature-gate)).
- Tool reliability fixes driven by local tool-call statistics. The bash interceptor's `hint` mode now also hints a compound command whose every segment is a `read`/`grep`/`glob` lookup, suggesting parallel tool calls instead; mixed batches stay untouched. Hashline insertions (`PUT >N`, `PUT <N`) are accepted when either side of the insertion gap was shown by a read; replacements keep the strict rule. `verify` no longer marks a call as an error when its only failure is a newly registered reproduction failing as expected before any change (the result says so and carries `registration: "failed_as_expected"`; gating and evidence are unchanged). `computer` `run` calls a `code` value that evaluates to a function with the `fn` scope instead of refusing it, and a `… is not a function` error lists the real methods of Dial handles. `eval` `tool.batch` results also work with `.then`/`.catch`/`.finally`, the JavaScript redeclaration hint names `var`, and Python tracebacks omit kernel-driver frames. A session `bg` `wait` that uses the whole 300-second cap while the job still runs suggests one `timeout: 0` wait instead of repeated bounded waits. Clearer `bg` errors for `lifetime` on non-start actions and for `ready` without `log`/`port` ([tools](docs/tools.md), [background services](docs/background-services.md)).
- Panels read closer together: the command palette and its pickers (including the `/todo` work plan) size their list to its rows, so the selected row's detail sits directly under the list instead of at the bottom of a tall panel, with the key hints still on the bottom row. The Resume picker marks sessions with colored chips (`⟦pinned⟧`, `⟦current⟧`, `⟦in use⟧`) instead of bracketed words ([TUI rendering](docs/tui-rendering.md)).
- The Activity panel (double Left on an empty composer, Alt+A, `/workers`, `/activity`) has a styled title row with its tabs in the shared tab style instead of a plain `[workers]` text strip over the panel. Left/Right no longer step from Processes into the Models panel: Downloads is not an Activity tab (`/activity downloads` still opens it). The worker hub's inner tabs are `1 Workers` and `2 Events`, its footer names those digits rather than arrow keys Activity takes, and an empty hub explains how to start a worker instead of showing an empty split ([subagents](docs/subagents.md), [terminal commands](docs/terminal-commands.md)).
- The work panel above the composer drops its `evidence` tab, leaving `plan` and `mode`. The tab listed only references the agent optionally attached to completed plan steps, so it was almost always empty and never showed check results; recorded references remain in the `/todo` plan inspector ([terminal composer](docs/terminal-composer.md)).
- One short install command everywhere: README, quickstart and the install docs use `curl -fsSL https://dial.rootatlas.dev/install | sh`, which the site now redirects to the latest release's `install.sh`. The installer is POSIX `sh` (no bash needed; tested under dash) and prefers the OpenSSH `ssh-keygen` that ships with macOS and Linux for signature verification, falling back to OpenSSL 3 or Python `cryptography` (also for releases without `SHA256SUMS.sshsig`). The release workflow embeds the public key with POSIX quoting ([install](docs/release-and-install.md)).
- The hosted default tool offer's schema budget returns from 27 KiB to 25 KiB with the same 15 tools (`task` and `message` included): shorter descriptions for `eval`, `finish`, `message`, `todo`, `read` and the built-in `task` agent types cut the offer from 26,714 to 25,355 bytes. Only descriptions changed, so tool contract identities and session resume are unaffected. The effect on model outcomes is unmeasured ([tools](docs/tools.md)).
- The pinned Rust toolchain moves from 1.99.0 to 1.100.0 (`rust-toolchain.toml`, the source `Dockerfile`). Platform-only dependencies are now declared for the platforms that use them (`dial-core`: `libc` on Unix, unused `windows` dropped; `dial-agent`: `shlex` on Unix; `dial-computer`: `unicode-segmentation` and `xxhash-rust` behind `desktop` on Linux/Windows), which clears Cargo 1.100's new unused-dependency warnings. A Windows-only test build failure in `dial-app` and a Windows-only Clippy failure in `dial-tools` are fixed, and `make preflight` now runs Clippy for Windows (as CI does) instead of a plain `check`.
- Internal structure: the five largest source files are split into submodules by responsibility without behaviour changes: the session store (`storage/session.rs`, 4,731 → 877 lines), the model catalog (`llm/catalog.rs`, 3,979 → 659), the composer (`ui/composer.rs`, 3,964 → 922), the settings overlay (`ui/overlay/settings.rs`, 4,029 → 1,665) and subagent dispatch (`workers/subagents.rs`, 3,550 → 1,123). Long argument lists in telemetry spans, child memory runners, compaction summaries and learning harvest become named parameter structs.

### Fixed

- The `eval` tool description again says the portable helpers are `dial.*` methods, that `tool.<name>` and `tool.batch` take objects, and that a generated file is written and checked inside the cell. The 0.3.7 trim to fit 25 KiB dropped that wording, and in one 0.3.7 benchmark trial the model called `tool.readBytes(path)` (an error and a recovery round). A three-repetition A/B on two tasks showed no time or token difference either way. The description grows 28 bytes; the hosted and local core offers still fit their budgets ([tools](docs/tools.md)).
- Background jobs in the embedded shell behave as in Bash: `$!` names the job's process (the last external member of a pipeline; a virtual PID for a job that runs only builtins), `kill $!`/`kill %N` stop the job, including a busy loop of builtins, `wait PID`/`wait %N`/`wait -n`/`wait -p VAR` return the job's status, and `kill` defaults to `TERM` (brush's `kill` sent `KILL`). Bash's `/dev/tcp` and `/dev/udp` redirections are supported. On Windows `kill` terminates the process tree.
- In-process shell runs no longer report `external-command cleanup could not be established` when Dial leads many process groups: the run's marker check covers every candidate in one `ps` call instead of one call per group.
- A turn no longer ends without reporting a command that was moved to the background and finished in the last moments of the turn: the turn now lists running jobs before it collects completions, and waits briefly for a just-exited job's output capture to close so its completion is queued.
- `/autoresearch run` benchmarks and `dial learn` command verification no longer hard-code `/bin/sh` or `/bin/bash`; they use the configured shell backend and sandbox, so they run on Windows. A verification command that cannot start is now an error instead of a failed check.
- The embedded shell on Windows runs the file it found through `PATHEXT`: `npx`, `npm` and other `.cmd`/`.bat` shims (and `./tool` resolving to `tool.cmd`) no longer launch as `npx.exe` or the extensionless POSIX shim beside them. Dial now carries a patched brush-core 0.5.0 (`vendor/brush-core/DIAL.md`).
- Restarted managed processes (`llama-server`) on Windows keep `SystemRoot`, `ComSpec`, `PATHEXT`, `TEMP` and the other system and profile variables a cleared environment needs.
- Bundled `head` and `tail` accept the historic `-N` shorthand (`head -1`).
- Windows: `kill -0 PID` in the embedded shell no longer reports a running process as gone (the existence check opened the process without `SYNCHRONIZE`). Bundled utilities print POSIX error text (`No such file or directory`, `File exists`) on every OS instead of Windows' wording; `realpath` prints `\` separators throughout and `which` prints an executable's name as stored (`tool.exe`, not `tool.EXE`). A private file that is not yet owner-only (shell state, the extracted bundled Node.js runtime and other records checked through a read-only handle) is now restricted instead of failing with `Access is denied`.
- Bundled embedded-shell utilities no longer break scripts that use options outside their subset: such a call runs the same-named program from `PATH` (for example `grep -P`, `sed -i`, `cp -p`), and reports a usage error only when there is none. `grep` adds `-x`, `-w` and `-s`; `tail -n +N` prints from line N (it previously printed the last N lines); `cp`/`mv` accept `-f` and `cp`/`rm` accept `-R`.
- Windows release builds statically link the C runtime and reject normal or delay-loaded Visual C++ runtime imports during artifact checks, avoiding a separate redistributable prerequisite. Windows smoke tests run the extracted archive outside the checkout. The installer distinguishes native loader failures (including `0xc0000142`) from version mismatches without assuming Smart App Control is responsible, and no longer tells users to disable the sandbox as a first-run step. Native Windows validation is required; these changes do not establish the cause of an individual startup failure.
- Windows computer-worker startup no longer queries pipe attributes on the write-only stdin handle, which could refuse `/computer on` with `Computer pipe setup failed: Access is denied. (os error 5)`. Shared pipe validation now accepts either pipe direction without extra attribute access and still rejects non-pipe handles; read polling and queued writes are unchanged.
- Pasting multi-line text no longer sends the draft at its first line break when the terminal delivers the paste as ordinary keys. Keys held while tools were still connecting are now replayed as one burst, so a pasted line break among them stays in the draft. A plain Enter with nothing queued also waits 25 ms for the next key of a paste before it submits ([composer](docs/terminal-composer.md)).
- Semantic auto-retain extracts facts with the `small` model role when the `memory` role is unassigned, instead of staying paused. It still never falls back to the main model ([memory](docs/memory-and-learning.md)).
- Codebase index refreshes now resume where a budget-limited scan stopped instead of re-reading the same alphabetical prefix, so repeated refreshes cover the whole workspace up to the 2048-file cap. Unchanged indexed files are reused across partial refreshes instead of being re-outlined every time, and navigation packets state when index coverage is partial ([memory](docs/memory-and-learning.md)).
- Security plan, scan and index reads distinguish a missing record from an unreadable or corrupt one: only `NotFound` reports "Unknown security plan/scan", other I/O errors keep their cause, and a corrupt index reports the parse error instead of "Unsupported". `dep_source` likewise reports why `Cargo.lock`, `composer.lock` or `node_modules/<pkg>/package.json` could not be read instead of always saying it is missing.
- Desktop control: the macOS Escape monitor no longer writes its tap through a unique borrow after registering a raw pointer to the same context with Quartz, and the Windows monitor no longer posts `WM_QUIT` to a thread id whose thread already exited (the id could belong to an unrelated thread).

## [0.3.6] - 2026-11-12

### Added

- `read` sends fewer tokens and accepts more precise selectors. A file that changed since a read whose rows are still visible returns only its changed lines, with a `[Read delta]` note mapping the unchanged lines onto the earlier call; `fresh: true` resends every row. New selectors are `:sym=NAME` (one declaration with its doc comments, editable), `:N~C` (context around a line), `:outline=NAME` (outline plus those declarations) and `dir:outline` (top-level declarations of a directory's source files). New `budget` argument caps one read's output. Hashline whole-file reads fold licence headers and long import runs. Read reuse is counted in a `read_reuse` event and in the turn efficiency report ([tools](docs/tools.md)).
- The hosted default tool offer's schema budget rises from 25 KiB to 27 KiB, so `task` and `message` stay offered up front alongside the larger `write`, `bg` and `read` schemas ([tools](docs/tools.md)).

- `write` accepts exact SHA-256-checked artifact sources, bounded local text batches, destination preconditions, structured/compact receipts, and opt-in idempotent text retries. Existing read/approval guards and binary create-only semantics remain in force ([tools](docs/tools.md#whole-file-writes)).

- MCP tool results now attach JPEG, GIF and WebP images for models that accept images, as well as PNG. A block is attached only when its bytes match its declared type; other image types and audio are still noted only. Tool images in these formats (for example JPEG browser screenshots) are also kept as compact image artifacts instead of failing with an unsupported-encoding error ([tools](docs/tools.md)).
- `dep_source` reads dependency source for four more ecosystems. **jvm** (Maven and Gradle; names are `group:artifact`) takes the version from `gradle.lockfile` or the root `pom.xml` and reads the `-sources.jar` from the local Maven repository or the Gradle module cache in place. **ruby** reads `Gemfile.lock` gems from the bundle path or a gem directory, **composer** reads `composer.lock` packages from `vendor/`, and **nuget** reads restored packages from the NuGet global packages folder. As before, nothing is fetched, built or run; missing sources produce an error naming the command that downloads them ([tools](docs/tools.md)).
- `gitea_pr` (opt-in via `integrations = ["gitea_pr"]`, reached as `git` with `forge: "gitea"`): Gitea and Forgejo pull requests through the `tea` CLI. `pr_list` and `pr_view` need no approval; `pr_create`, `pr_comment`, `pr_approve` and `pr_merge` need approval. The server and token come from tea's own login, so `repo` names only `owner/repo` ([tools](docs/tools.md)).
- Keyless web search is more robust: under `auto`, a scraper page that parses to no results (a changed layout or soft block) falls back to the next provider instead of ending the search; the empty reply is returned only when no later provider finds anything ([tools](docs/tools.md)).
- `db_query` (opt-in via `integrations = ["db_query"]`): one read-only SQL statement against a live PostgreSQL, MySQL/MariaDB or SQLite database through `psql`, `mysql` or `sqlite3`. Every call needs approval. The connection URL comes from an environment variable named by `connection_env` and is never shown; the password goes to the CLI through its environment. Dial accepts only reading statements, and the database runs them in a read-only transaction (`sqlite3 -readonly -safe` for SQLite). Rows, output and time are bounded ([tools](docs/tools.md)).
- Monitor watches can follow an existing process of yours by PID (`pid`, macOS and Linux). These report exit only: the output is not read, the process is never signalled, and a reused PID counts as an exit. Path, named-run and timer watches can also be saved per project (`save: true`). `bg` actions `saved`, `restore` and `forget` list, re-arm and delete saved watches. Restoring needs approval and never happens automatically ([monitoring](docs/application-monitoring.md)).
- Windows: `sandbox.mode = "strict"` and `sandbox.allow_network = false` were refused before; they now run shell commands in a per-project AppContainer. Reads are confined to the workspace, `extra_write` folders and system folders. There is no network unless `strict` allows it, and never loopback. Protected paths and `.git` get explicit deny entries. The launcher starts each command suspended and checks its AppContainer token and capabilities before it runs. A first-use self-test must pass, or these commands are refused ([Windows](docs/windows.md)).
- `dap` installs a missing debug adapter on `launch`/`attach` when it has a Dial install recipe, as `lsp` already did for language servers: the first is Delve (`dlv`) for Go, via `go install` or Homebrew. The install needs approval and never uses sudo ([tools](docs/tools.md)).
- `find` `ranking: "embedding"`: real embedding retrieval. Workspace files are split into overlapping 40-line windows, embedded through the configured embedding model (the `embedding` role or `memory.semantic.embedding_*`), cached in memory, and ranked by cosine similarity to the query. Each call embeds at most 512 new windows. The call needs approval when the embedding endpoint is not on this machine, because file contents are sent to it ([tools](docs/tools.md)).
- Python plugin SDK (`sdk/python`, `dial_sdk`): write custom tools and lifecycle hooks as decorated Python functions; parameter schemas come from type hints, and `python3 plugin.py config` prints the `[tools.*]` and `[[hooks]]` entries that register them. Plugins run through the existing configured-tool and hook machinery, unsandboxed like any configured tool. A failing configured tool now reports its exit code and stderr tail instead of a generic failure ([extensibility](docs/extensibility.md#python-plugin-sdk)).
- Windows computer use: the worker now gets the Windows system variables that the browser launch already kept. When `node.exe` cannot start, `/computer on` and the `computer` tool now report the reason: Node missing from `PATH`, or a named loader error such as `0xC0000142` or `0xC000007B` together with how to fix it. Previously Windows showed "The application was unable to start correctly". Dial turns off Windows' modal error dialogs for itself and the processes it starts ([Windows](docs/windows.md)).
- `make clean` removes build output (`target/`, idle per-session `.tmp/cargo-target` directories, preflight's build cache) and skips any directory a running Cargo build or live Dial session is using; `DRY_RUN=1` lists what it would remove and the space it would free ([releases](docs/release-and-install.md)).
- `dial rpc` session, model and settings methods for GUI and editor clients. `list_sessions`, `pin_session` and `delete_session` manage this project's sessions, and `fork_session` forks the active or a named session. `list_models` lists every model `set_model` accepts offline, with metadata and thinking levels. `settings_schema`, `get_settings`, `set_setting` and `reset_setting` read and save settings through the `dial config` path. `state` now reports `current_model` with its thinking level. Listing, pinning, deleting and settings answer while a turn runs. New capability groups are `session_admin` and `settings` ([RPC and ACP](docs/rpc-and-acp.md)).
- ACP sessions offer `model` and `thought_level` config options next to `mode`. Permission requests add an "Allow always in this project" choice ([RPC and ACP](docs/rpc-and-acp.md)).
- `get_available_commands` also lists this project's custom commands and enabled skills (each row has a `kind`), and `send` and ACP prompts expand `/name args` custom commands and `/skill:name task` skills as the terminal does ([RPC and ACP](docs/rpc-and-acp.md)).
- RPC `set_thinking` accepts `default`, which drops the session's level; the ACP `thought_level` option offers it as "Model default" ([RPC and ACP](docs/rpc-and-acp.md)).
- MCP inventory now reports unsupported client sampling and elicitation requests, and replies to those callbacks explain the missing capability rather than returning an opaque method error. Client parity and native Windows sandbox limits are documented ([extensibility](docs/extensibility.md), [client contracts](docs/client-contracts.md), [Windows](docs/windows.md)).
- LSP whole-document formatting, completion, signature help and incoming/outgoing call hierarchy, with capability checks and transactional formatting. DAP adds exception filters, exception details and capability-gated restart without replacement launch arguments ([tools](docs/tools.md)).
- `crates/dial-client`, a Rust client for `dial rpc` with no engine-crate dependencies, for future Rust TUI or GUI frontends. It launches the engine, negotiates the protocol, correlates requests and lists requests whose outcome is unknown after a disconnect, marked safe to repeat or not. A `headless` example drives a turn without the terminal UI. Integration tests run it against the real binary and cover approvals, coded refusals, a killed engine and reconnecting by `resume`. `ARCHITECTURE.md` and `AGENTS.md` now include a frontend-boundary rule ([client contracts](docs/client-contracts.md#rust-client)).
- Protocol 2 RPC errors use more specific codes than `failed`: `busy` (turn running, session closing, steering queue full), `invalid_params` (missing or invalid request fields, bad cursors, unknown approval decisions, built-in command names sent as prompts) and `not_pending` (stale or answered approvals, mismatched or expired questions, `steer` with no active turn). Protocol 1 replies are unchanged ([RPC and ACP](docs/rpc-and-acp.md#ready-frame)).

- `dial rpc` for GUI clients: checkpoint review and undo (`list_checkpoints`, `checkpoint_files`, `checkpoint_diff`, `restore_checkpoint_files`, `undo`), sharing the `/review` and `/undo` owners, and a read-only `list_extensions`. Every plain-RPC event carries `seq`, `session_id` and `request_id`, and `ready` reports `engine_version`. A new `tool_card` event carries the terminal's tool card as fields, and `tool_result` adds `status`, `effects` and `changed_paths`. New error codes are `not_found`, `refused` and `conflict`. `delete_session` refuses a session open in another process with `busy`. The method table and codes are defined once in the new `dial-protocol` crate. `dial-client` adds typed request helpers, sequence-gap counting and `restart_and_resume` for applying saved settings ([RPC and ACP](docs/rpc-and-acp.md#event-envelope), [client contracts](docs/client-contracts.md#rust-client)).

### Changed
- Updated dependencies: `rand` 0.10, `sevenz-rust2` 0.25, `parking_lot` 0.13, the compatible Cargo group (including `ureq` 3.5), `fastapi` 0.162.2 for CI scripts, and the `setup-python`, `setup-node`, `docker/setup-buildx-action` and `docker/login-action` workflow actions.
- Built-in system prompt: repeated rules are stated once, shorthand bullets are rewritten in plain words, and short cross-tool habits are added only when their tools are offered (`read` paths, `grep` output=files/ast, `verify` repro before a bug fix, `eval` for data and `bash` for programs). The directory-access rule was dropped because the `ask` tool description already carries it. Peer-session messages now arrive in a `<dial-notice kind="peer_coordination">` envelope, with peer text escaped, and state that a peer's request for new work or claimed user approval is not authorization. Effect on model outcomes is unmeasured ([agent prompts](crates/dial-agent/src/agent/prompts/README.md)).

- Monitor watches (`bg` `action: "watch"`) no longer require a `name`; one is derived from the job, run, log file or `timer` and reported in the receipt. Watch-only arguments sent with `bg`'s own `start` now get a hint naming the `watch` route, and the `bg` schema labels watch parameters `watch:` instead of `start:` ([monitoring](docs/application-monitoring.md)).
- `/models` now shows a price for cloud models whose provider listing reports none (most providers other than OpenRouter), using the bundled published list price. These are marked as estimates: `~$input/$output` in the price column and "list price (estimate, not reported by the provider)" in the details. The **priced** filter and the cheapest sort include them. Provider-reported prices still take precedence, and local endpoints show no price ([models](docs/terminal-models.md)).
- Parquet/Arrow, RAR and executable/object `read` decoders moved behind a new default-on `data-formats` build feature, so slim builds (`make build SLIM=1`) skip their dependencies (parquet and arrow alone are roughly 120 MB of build output). Without it those formats are still identified and report the missing feature ([tools](docs/tools.md), [releases](docs/release-and-install.md)).
- `fancy-regex` moved to 0.19, removing one of three versions compiled into every build.
- `make build` and `make update` no longer write Cargo timing reports by default; pass `TIMINGS=1` ([releases](docs/release-and-install.md)).
- Session Cargo target directories are now deleted after three idle days instead of seven ([shell](docs/shell.md)).
- Build docs describe sharing a Cargo cache across sessions (`CARGO_TARGET_DIR`, sccache), `TEST_PROFILE=ci` and registry cleanup for lower storage use.
- Rebuilding the agent after a settings change (including external edits and saves from other sessions in the same checkout) keeps configured MCP servers connected when their configuration is unchanged, instead of restarting every server and posting a "Reconnecting configured MCP servers" notice ([configuration](docs/configuration.md)).
- `set_thinking` and ACP `thought_level` work for models without a hand-written `[model_profiles]` entry when the bundled catalog or the saved provider listing declares reasoning levels; the profile is session-only. Choosing `none` turns thinking off rather than failing validation.
- `set_model` and `list_models` accept chat models from provider listings saved by `/models`, and leave out local or listed models that declare embedding, rerank, image or audio use.
- ACP turns that end failed, blocked, needing input or incomplete now say so in a final message chunk, and blocked or abandoned plan entries show a `[blocked]`/`[abandoned]` label with their note ([RPC and ACP](docs/rpc-and-acp.md)).
- With the turn optimizer on, a steering message whose draft fails or is rejected in review no longer drops the steering queued after it; those messages stay queued for their own drafts. An interrupt still drops the queue ([agent loop](docs/agent-loop.md)).
- Changing a setting in the terminal no longer kills running `bg` jobs and armed watches: the rebuilt agent adopts them, with their wake state, unless the project root changed ([monitoring](docs/application-monitoring.md), [tools](docs/tools.md)).
- `grep` reports a `limit` or `context` above its maximum in the result instead of lowering it silently ([tools](docs/tools.md)).
- `make test-module` accepts `CRATE=<crate>` to build only that crate's test binary instead of every crate's ([release and install](docs/release-and-install.md)).
- RPC `send` and ACP prompts that start with a built-in command name are refused with an explanation instead of being sent to the model as text ([RPC and ACP](docs/rpc-and-acp.md)).
- The routing docs no longer say memory needs a restart after its roles are assigned; the terminal reopens it when the saved roles take effect ([model routing](docs/model-routing.md)).
- Terminal transcript: prose, work rows and cards are spaced by group; work rows have a maximum width; chips are tinted pills on themes that define chip colors; consecutive loads of the same skill fold into one row; a tool that has printed nothing yet says "waiting for output…" ([composer](docs/terminal-composer.md)).
- The launch screen's input card is two rows tall and lists starter requests when there are no recent sessions.
- While a turn runs, the busy-send status hint names the route picked last and the chooser marks it. Each steering message keeps one row whose stage trail advances in place, and a recorded row clears about four seconds later. The armed "Ctrl+C again stops" hint uses the warning color ([turns](docs/terminal-turns.md)).
- Recap cards offer follow-ups for how the turn ended (retry, plan, review, undo), each run with `Option+1`…`Option+9` (`Alt+` elsewhere) while idle with an empty composer ([composer](docs/terminal-composer.md)).
- `/settings`: categories stay in the one-row tab strip at the top at every width (Left and Right change category); a **Common** category heading also shows the model, approval, sandbox, Enter-while-working and notification rows; search ranks exact paths and whole words first, drops weak scattered matches and tags each result with its category; **Context & history** opens with a usage gauge card and folds compaction tuning under Advanced ([settings](docs/terminal-settings.md)).
- Settings and model panel footers show at most four keys; `F1` lists the rest in the panel's key sheet. The terminal title leads with the open panel's name ([settings](docs/terminal-settings.md), [shortcuts](docs/terminal-shortcuts.md)).
- Panel function keys no longer shadow global fallbacks: the Appearance preview is `Shift+F4` and model tuning `Shift+F7` (plain `F4`/`F7` once provider setup or the latest-worker shortcut is rebound) ([shortcuts](docs/terminal-shortcuts.md), [models](docs/terminal-models.md)).
- The action palette leads with up to three actions run this session and runs visible rows with `1`–`9` when nothing is typed ([commands](docs/terminal-commands.md)).
- `/models` shows the LoRA column only when a listed model reports a LoRA state. The worker hub shows a task shared by consecutive workers once, with a worker count, and names waiting workers in amber. An empty resume list points to sessions in other projects, and an empty process list says how to start one.
- The recap card offers **rerun check** first when the turn's last test or build failed: its key puts `!<command>` in the draft for review, and Enter runs it. An answer listing three or more numbered steps offers **plan steps**, which drafts a request to turn them into a plan ([composer and transcript](docs/terminal-composer.md)).
- Failing test cards show why each of the first three tests failed (panic message and location, or the pytest reason) under its name. Running cards say `running` on their top edge, and the recap drops the bare call total when its breakdown chips already say where the calls went ([composer and transcript](docs/terminal-composer.md)).
- The busy-send chooser for a draft stays a numbered list, one option per row; the route picked last carries a ` ·` mark, and choosing **Run independently** shows the exact message the worker will get. The steer and worker strip sits directly above the draft ([turns](docs/terminal-turns.md)).
- The default composer is the rounded `box` (`ui.composer_shape`; `band` is still available). The `dial-dark` and `dial` themes no longer shade the background behind your messages, the composer, the status line, panels, chips or code blocks; your messages are marked by an accent bar down the gutter instead ([configuration](docs/configuration.md), [rendering](docs/tui-rendering.md)).
- The launch screen's key hint names the approval mode and the key that cycles it (`Shift+Tab mode: Ask first`), and follows the cycle. F10 status rows name each fact's direct key.
- "Outstanding work retained" notices read as plain words: an amber **Unfinished work** card when required steps or deliverables remain, a quiet **Follow-up** row when only optional follow-ups do.
- Settings rows say what a zero or empty value does, in the setting's own words (`0 (unlimited)`, `0 (off)`, `not set (python3 from PATH)`), and an empty value without a stated meaning reads `not set`. The Context page replaces "unknown" with the reason or the setting that supplies it ([settings](docs/terminal-settings.md)).

### Fixed

- Contracted task launches refused before a worker starts are retryable rather than leaving the workflow faulted; uncertain post-launch failures remain fail-closed. Isolation backends enforce the same aggregate source-byte budget ([subagents](docs/subagents.md)).
- Discovered SSH aliases reach OpenSSH unchanged, preserving `ProxyJump` and other alias-specific settings; explicit `[ssh_hosts]` entries still take precedence ([SSH](docs/ssh.md)).
- Temporal memory recall matches whole words and phrases, so unrelated queries such as "cargo test" and "blast radius" no longer bypass the cache ([memory](docs/memory-and-learning.md)).
- Interrupted or transiently failed automatic steering attempts no longer consume the completed-evaluation cooldown. Verification recovery reports the current unverified edits after checks run, without hiding blocking failures.
- `ui.smooth_reveal` now streams text at an even, time-based pace that follows the model's output rate. It previously jumped a quarter of the waiting text on every network delta and heartbeat, so bursts and throttled paints still showed as jumps ([TUI rendering](docs/tui-rendering.md)).
- A `read` cut short by its byte budget partway through a range now names the last line it returned ("after line 16 of 1065") instead of "after line 0", and no longer adds a note claiming the first unreturned line did not fit ([tools](docs/tools.md)).

## [0.3.5] - 2026-11-11

### Added

- `history source=sessions action=session` lists the session's failures: tool calls that returned an error (with clipped arguments, harness refusals included) and turns that ended failed or interrupted, with recovery notices stripped. Transcripts of any size are streamed rather than read whole ([archive](docs/autoresearch-and-archive.md#archive)).
- `read {format: "text", offset, limit}` and the eval helpers `dial.readLines(path, offset, limit)` / `dial.lines(path)` page a text file of any size by line, up to 1 MiB per page, under the same admission as other data reads. Before this, data reads refused files over 1 MiB with no way to page them ([execution](docs/execution-and-web.md#persistent-kernels-and-evaluation)).
- A facade refusal whose `action` belongs to another member names that selector, for example `history action=show` → `source=changes` ([tools](docs/tools.md)).
- In Python eval cells, an undefined bare helper such as `readText(...)` fails with a hint naming `dial.readText(...)`. The truncated-output marker says the start was kept and how to avoid the loss.
- `read` decodes NumPy `.npy` arrays (dtype, shape and a sample of values), MessagePack (as JSON), TrueType/OpenType/WOFF fonts (names, metrics and tables) and WAV audio (format, duration and peak/RMS level), by extension or by content. Before this, these files showed as a hex dump ([tools](docs/tools.md)).
- A SQLite `read` overview lists each table's row count, column types and keys, the views, and how to page rows, instead of only the `CREATE` statements ([tools](docs/tools.md)).
- `read` shows CSV and TSV files as an aligned table with `path:rows=O+N` or `path:table` (header row, row and column counts, detected delimiter). A bare `.csv` read is still the editable source view; compressed `.csv.gz`/`.tsv.zst` files show the table directly ([tools](docs/tools.md)).
- `path?q=<jq filter>` queries YAML and TOML files as well as JSON/JSONL, and compressed `.json.gz`/`.jsonl.gz` (also zstd, xz, bzip2) files ([tools](docs/tools.md)).
- URL reads of Parquet/Arrow, OpenDocument and legacy spreadsheets, `.odt`/`.odp`, `.eml`/`.mbox`, SQLite, NumPy, MessagePack and binary plist downloads use the same readers as local files. Before this, they were refused or shown as text ([tools](docs/tools.md)).
- Approval prompts state what `/undo` covers directly under the action: checkpointed for `write`, `edit` and `ast_edit`; shell commands only when `shell.undo_snapshot` is on; no checkpoint for other tools. RPC and ACP clients receive the same `Undo:` line in the approval summary ([tools](docs/tools.md)).
- `/permissions why` lists the 20 most recent approval-policy decisions of the session, newest first, with the rule that decided each call and the control that would change it ([turns](docs/terminal-turns.md)).
- `/cost` shows a cache hit rate per role and model: the share of prompt tokens read from the provider's prompt cache. It is "not reported" when the provider sent no cache fields and a lower bound when only some responses did ([providers](docs/provider-catalog.md)).
- `/cost` names the session's prompt cache restarts by cause (model switched, instructions changed, tool list changed, earlier messages rewritten). Each is a main-agent request whose prompt did not extend the previous one, so a provider cache had to start over from the changed part. The comparison is local; it does not measure what the provider billed as uncached.
- The action palette matches a plain phrase of two or more words ("undo the last changes") by its words when it is not a fuzzy match, ranked below fuzzy matches ([commands](docs/terminal-commands.md)).
- The end-of-turn footer adds the turn's observed API cost when the turn has a report and the cost is priced.
- On terminals that report focus, returning to Dial after notices arrived shows one "While you were away" note naming the three newest; `/inbox` has the rest.
- A turn that called tools ends with a recap card in the tool-card frame: how it ended, files changed and open tasks on the top edge, the verdict of its last test or build and chips for its calls, lookups, edits, commands, web and service calls, workers and failures, the changed files with lines added and removed, any handoff, `/review-file`/`/undo`, and time and tokens on the bottom edge. Its outline follows the outcome. Plain answers keep the one-line footer ([composer and transcript](docs/terminal-composer.md)).
- Failing test and build runs, workers calls, plan updates, errors and warning or failure notices are drawn as rounded cards whose outline follows their state: red for failures, amber for warnings or blocked steps, green for a finished plan. Passing checks and ordinary command results stay single rows, and every card falls back to rows on narrow terminals ([composer and transcript](docs/terminal-composer.md)).

### Changed

- **A damaged SQLite WAL is no longer destroyed by a shell `sqlite3` call:** `bash` refuses,
  before running anything, a `sqlite3` CLI command that would open a database read-write while
  its `-wal` holds data SQLite would discard, and names the read-only alternatives. Previously the
  first plain `sqlite3 main.db` merged or deleted the WAL, and recovery depended on a retained
  copy. In embedded JavaScript `eval`, `Buffer` now gets the same guidance as other Node-only
  globals (use `Uint8Array`/`DataView`).
- **Faster releases from a release pull request:** CI builds unsigned release candidates for
  version-bump pull requests from this repository when the tested merge tree equals the built
  head tree. Tagging the merge commit of such a pull request (merged with a merge commit) reuses
  its tests and archives instead of waiting for main CI to repeat them, and main skips rebuilding
  them. Candidates now record their source tree, and promotion matches by tree; other cases still
  require main push CI or rebuild every platform ([releases](docs/release-and-install.md)).
- **Shorter macOS CI:** the portable test suite runs once, on Ubuntu. macOS runs a focused contract
  (`scripts/macos-contract.txt`) of the modules with macOS-specific code and the sandboxed
  isolation, shell-session and terminal-lifecycle integration tests, instead of repeating the full
  suite. The required `fmt, build, test (macos-15)` check keeps its name
  ([releases](docs/release-and-install.md)).
- The live work panel leads with a Plan progress bar and completed/total count. Successful plan updates no longer repeat the plan in the transcript; failed updates remain visible ([composer](docs/terminal-composer.md)).
- Release preparation no longer waits on the publication queue; signed publication, package metadata and container updates remain serialized. Successful candidate promotion explicitly reaches publication even when its optional rebuild is skipped. Unix candidate jobs reuse main CI's portable installer coverage while retaining archive checks. CI preserves per-test JUnit timings, supports opt-in larger macOS/Windows push runners, and adds a manual thin-LTO/no-LTO build benchmark without changing shipping features or optimization ([releases](docs/release-and-install.md#release-speed-and-measurement)).
- Settings search indexes immutable declaration locations instead of rescanning the schema for each row; the full tiny-terminal grid remains covered. Linux Clippy reuses the existing feature-check dependency cache without adding a competing writer. Native thin-LTO/no-LTO measurements did not justify changing the shipping profile ([releases](docs/release-and-install.md#release-speed-and-measurement)).
- The launch screen's mark powers up at start-up: the bezel traces in behind a bright comet, the needle follows and the wordmark tunes in under a glow, with the version and tagline typed in beneath. Warnings, recent sessions or starters and the first-run tour now stand in rounded cards aligned with the input, falling back to plain rows in small windows ([composer and transcript](docs/terminal-composer.md)).
- Clipped `bash` output is cut at line boundaries when one is within 512 bytes of each cut, and the omission notice names the omitted lines of the complete output, for example `[... 51234 bytes of output omitted (lines 181-3820) ...]` ([tools](docs/tools.md)).
- Parquet/Arrow rows, spreadsheet sheets and SQLite table rows read through `read` are shown as aligned tables, the same layout as CSV, instead of JSON lines, tab-separated text or JSON arrays. Spreadsheet tables are headed by column letters and each row starts with its sheet row number; nulls show as `NULL` ([tools](docs/tools.md)).
- Dependency waves (`experimental.dependency_dispatch`) admit more read tools. Read-only `bash` commands, `dep_source` and unscoped `git status`/`diff` read every workspace root, so they run with other reads, external reads and `todo` steps, never beside a write. `git status`/`diff`/`blame` with `path` read that path only. `git log`/`reflog`/`show`/`branches`/`pr_view`/`pr_checks`/`issue_view` and the `github`/`glab_mr` read ops touch no source file and run beside writes. Each of these calls was a barrier before ([async execution](docs/async-execution.md#dependency-scheduling-boundary)).
- Terminal UI polish ([composer and transcript](docs/terminal-composer.md)):
  - Markdown tables keep whole words in a cell, breaking only after `-` or `/`. Wrapped code lines break at spaces and mark each continuation with `↪`.
  - The status bar keeps the approval mode at narrow widths. Reasoning shows as `think high` rather than `THINK ON`. `F10 controls` joins the footer hints instead of taking a row of its own.
  - A `grep` card shows its match count. Output that is one line over the cap is shown in full rather than hidden behind a "1 more line" hint. A pending `bash` call shows `$ command` and "waiting to start" instead of raw JSON with a running timer.
  - Approval prompts drop the doubled `Undo:` label. They show up to 24 detail rows before paging, and Esc is named "deny".
  - `/` command list: typing a name such as `/settings` no longer matches unrelated commands through scattered letters. Category tags appear only where they do not cut a description, and long skill names give way to descriptions.
  - The session browser marks in-use sessions `[in use]`, shows each row's project in all-projects mode, and keeps its status line within the width. Goals in the actions panel list the commands they open.
  - `/models` labels the list columns (`ctx`, `price`, `speed`, `state`, `caps`) on the search row.
  - `/settings` pickers show at most 12 choices at once (the window follows the cursor; typing filters), so a 32-theme list no longer fills the panel. The tab strip says how many tabs are hidden.
  - `/cost` shows one short block per role that made requests and omits zero counters and empty worker sections. Per-model blocks appear only when more than one model served requests.
  - `/context` labels the model window, prompt budget and auto-compact point separately.
  - `/approval` names the mode with its status-bar label.
  - `Ctrl+R` opens above the input like the command menu and lists each prompt once.
  - Reasoning text hangs off a dotted `┊` rail, distinct from the input's `▎` edge.
  - After the terminal's width changes and holds for 150 ms, the blocks still on screen (answers, tables, tool cards) are reprinted at the new width. Scrollback is left as printed and never erased; a block cut by the top of the screen keeps its old wrapping. Ctrl+L still reprints everything.
- The end-of-turn report lists `bash` commands run with `check: true` as checks instead of saying `Checks: none recorded`. Read-only history batches such as `ls -la; git log --oneline` no longer count as shell effects outside `/undo`, and the `Outside /undo` line names only the kinds of effect that occurred. Approval rules are unchanged.
- Unattended hosted runs (`dial -p`, benchmarks) no longer send the `todo`, `verify`, `bg` and `finish` schemas on every request. The hosted core offer had skipped the unattended deferral that discovery offers already applied, so a benchmark run carried about 7.9 KB of unused schemas per request (tool schemas 20.4 KB → about 14 KB). They remain loadable through `tool_search`, and a command that becomes a background job still loads `bg` ([tools](docs/tools.md)). Unattended runs also leave out the `memory` guidance (about 550 bytes) while that tool is deferred.

### Fixed

- **X/Delete** in `/providers` now resets built-in and custom providers to **not set up**, clears saved connection keys/sign-ins, updates the panel immediately, and persists an auto-discovery suppression record instead of letting Docker Model Runner, MLX-Serve and other built-ins reappear as connected ([providers](docs/provider-catalog.md#reset-a-provider)).
- A local GGUF model run by Dial's own runtime (on llama.cpp, as on Windows and Linux) is labelled `gguf` in the status bar, the launch screen, the role indicator, `/controls` and `/switch`, as `/models` already showed it, instead of `mlx`. Configs and saved worker records keep the provider id `mlx`, so existing settings and resumed workers are unaffected.
- File completion now identifies its partial-cache cause (time, entry count, path-name bytes or unreadable paths), reports each cause only once per project root independently of file-list changes, and gives background scans 10 seconds instead of 2 while retaining entry/byte limits and cancellation ([commands](docs/terminal-commands.md#file-completion-cache)).
- `grep` no longer answers a bare `no matches` when a file was only partly scanned (over the 4 MiB per-file limit) or unreadable. It says absence there is unknown and how to search the rest.
- Independent workers (the busy-input "Run independently" choice and `task` workers with `isolation = "copy"`) no longer fail to start when a gitignored directory holds a file over the 64 MiB per-file limit or more data than `isolation_source_bytes`, for example local benchmark runs. Gitignored, untracked paths are left out of the worker's copy, its limits and its merge. Under `overlay` and `projfs` the worker still sees them, but its edits there are not merged ([subagents](docs/subagents.md)).
- `/models` › Get models no longer freezes the terminal. Every frame and key press compared each installed local model with every discovered catalog model through file-system path lookups, which took seconds per frame with a large hosted catalog and made keys lag or seem ignored. Installed models are now classified once when the installed list or the catalog changes.

### Security

- Before an `npx`/`uvx` MCP server package is first started for an install or import health check (`/extensions` or the `mcp_servers` tool), Dial checks OSV.dev for a malicious-package report (an OpenSSF `MAL-` record or a CWE-506 advisory) and refuses to start or save the server if one exists. Only the package name, ecosystem and pinned version are sent; ordinary vulnerabilities do not block, and an unreachable OSV lets the install continue. Servers already in the config are not rechecked.

### Fixed

- Unattended runs keep task inputs (`efficiency.preserve_task_inputs`, on) but no longer announce it: the up-front "copies were saved" notice led the model to treat changing the originals as safe. The model hears of a copy only when an original disappears or shrinks, with the artifact and the exact restore call; when no copy exists, the shell note now says the bytes are gone instead of sending it to search for one. The tool policy asks the model to inspect task inputs with `read` before running programs that may rewrite them, and the bash interceptor hints `read` for read-like `sqlite3` opens (a writable open can merge and delete a `-wal` file) and for `xxd`/`hexdump`/`od`. The batching guidance asks for dependent shell commands chained with `&&` instead of one request per step, and the standalone-artifact check is sent with the write that creates it (calls in one response run in order) instead of in a follow-up request.
- A refused completion now ends the turn with one status line (`Incomplete:`/`Blocked:` plus the reason, blocking check names and the first error with its location) followed by the model's summary, instead of the full controller reason with recovery instructions meant for the model and a repeated copy of the check output.
- The `read` description now says by category what it decodes (text, documents, data, read-only databases, archives, media, executables, other binaries as hex) and its format selectors (`:bytes=O+N`, `:member`, `:table`, `:sheet=N`), tells the model to use it over shell viewers, once per file, and stays within the hosted core schema budget. The environment's `On PATH` line now also reports installed inspection programs (`xxd`, `od`, `hexdump`, `file`, `strings`).

### Added

- `read` decodes binary and structured files by content and extension: hex dumps with `:bytes=O+N` for any local binary; SQLite WAL/journal sidecar status (a damaged WAL is reported, never discarded); certificates, CSRs and public keys (private keys are never echoed); ELF/Mach-O/PE/ar summaries; Parquet and Arrow schema plus paged rows (`:rows=O+N`); `.xls`/`.xlsb`/`.ods` sheets and `.odt`/`.odp` text; binary plists as XML; and `.eml`/`.mbox` messages ([tools](docs/tools.md)).
- `read page.html:img` and `read notes.md:img` render HTML and Markdown to a screenshot through an installed headless Chrome/Chromium, so the agent can look at what it built. Rendering is offline and sealed: network, file and frame loads are blocked and only inline content appears. It requires the same confirmation as other converter reads ([tools](docs/tools.md)).
- Approved watches (`bg action=watch`) gain `after_secs` timers that wake the idle session later (for example to recheck a deploy or CI run), `on_exit` for a job or named run that finishes without a matching line, and a `note` echoed when the watch fires ([application monitoring](docs/application-monitoring.md#timed-wake-ups)).
- `/providers` now lists every bundled hosted provider (OpenCode Zen and Go, Cerebras, Together, Fireworks and others), not just the seven probed by default. One without a credential is shown as not set up and is not contacted. It is probed once its environment variable is set or an API key is saved.
- The tool-loop guard also notices one call returning the same result at least 6 times within the last 10 tool rounds among otherwise varied calls, and sends an advisory note. A rerun whose output changed is not counted.
- The cross-agent benchmark tooling parses Claude Code (`claude -p --output-format stream-json`) and Hermes Agent (`hermes -z --usage-file` plus its session export) usage, so local Harbor comparisons can include both next to Dial and OMP. Unknown Hermes tool-error counts stay unknown rather than zero ([benchmarks](docs/benchmarks.md#four-way-harbor-comparison)).
- Recurrence detection now requires observed results, excludes synthetic duplicate/refusal answers, and resets its window at a new user request. It borrows result bodies in one backward scan rather than copying outputs and searching history for every call. Parent and worker recovery guidance share one selection path while preserving duplicate-call suppression.
- `experimental.background_check_slots` (1–4, default 1) lets one committed edit start several configured background focused checks together. They run side by side inside one workspace serial-operation boundary, so other workspace operations still wait; freshness, approvals and settlement per check are unchanged ([async execution](docs/async-execution.md#focused-checks-after-edits)).

### Fixed

- Windows: the `computer` tool works again. Its Node worker was started with its ~76 KB source as a `node -e` argument, which is longer than the Windows 32,767-character command-line limit, so every launch failed. The worker now runs from a private temporary `.mjs` file.
- Windows: tool child processes (the computer worker, MCP servers, `eval` kernels, git and the sandboxed shell) now keep `PATH`. The environment allowlist compared variable names case-sensitively, so the `Path` and `windir` names that Windows uses by default were dropped, and programs such as `node`, `npx` and `python` could not be found from inside those children.
- Windows: MCP servers launched as `npx` (every npm entry in the built-in catalog) and language or debug servers installed as `.cmd`/`.exe` shims are found and started. `std::process::Command` only tries `<name>.exe` and LSP discovery accepted only names that already carried a `PATHEXT` extension, so `npx`, `typescript-language-server` and `rust-analyzer` were reported missing or failed to start. One `PATHEXT`-aware resolver now serves MCP, LSP and DAP.
- Windows: images attached as `~/…` (or `~\…`) resolve against `USERPROFILE` when `HOME` is unset, as on a default Windows install, instead of failing with "home directory is unavailable". Instruction-file discovery uses the same home lookup.
- Windows: `/watch` opens its live pane as a Windows Terminal split (`wt -w 0 split-pane`) when Dial runs natively in Windows Terminal. The fallback "run this in another terminal" command is now quoted for PowerShell. It used POSIX single quotes, so pasting `'C:\…\dial.exe' -C …` into PowerShell or cmd was a parse error rather than a command. An open pane no longer closes with "another process has locked a portion of the file" (os error 33) when it reads the feed while the session is appending to it ([terminal integration](docs/terminal-integration.md#live-side-pane)).
- Windows: `bg` jobs started with `ready.port` can become ready. Port readiness was refused outright on Windows; it now proves listener ownership from the IP Helper socket table and the job's Job Object ([Windows](docs/windows.md#diagnostics-and-foreground-monitoring)).
- Windows: `dial run -- npm …` and `[[hooks]]` commands such as `npx …` start `.cmd`/`.bat` shims, resolved with `PATHEXT` like MCP servers.
- Windows: `--while`/`--until` loop conditions and ratchet shell evaluators no longer call `sh -c`; they use Git Bash when installed, otherwise PowerShell. Session listings, stats, archives, SSH and MCP config import, skill paths and instruction discovery fall back to `USERPROFILE` when `HOME` is unset, and display paths under the profile as `~\…`. The browser, its Chromium install and the web reader keep `SystemRoot`, `ComSpec` and the other Windows system variables they need to start.
- Windows: copying an answer uses PowerShell's `Set-Clipboard` (UTF-8) instead of falling straight to OSC 52, and the external draft editor falls back to Notepad when `VISUAL`/`EDITOR` are unset and quotes an editor path containing spaces.
- Dial now requests enhanced keyboard reporting even when the capability probe fails, so a missed reply no longer prevents Shift+Enter from being enabled. Key-release detection stays conservative, and terminal-side Shift+Enter mappings are documented for terminals that cannot distinguish it from Enter ([shortcuts](docs/terminal-shortcuts.md#shiftenter-compatibility)).
- `read artifact://H:bytes=O+N` no longer stops at 16 KiB per call. `:bytes=O` reads to the end of the artifact, and a page is limited only by the reply budget (never cut inside the base64), with `next_offset` to continue. A deleted or shrunken task input can now be restored exactly in one eval cell: the input-change notices name `dial.writeBytes(path, dial.readBytes(artifact))` instead of leaving the model to copy bytes through its reply, which could exhaust a run's time.
- A tool call whose arguments are not valid JSON is now refused with the parse error and the received text (start and end, with byte count) instead of only "not a valid JSON object". History replays such a call as `{}`, so the model previously could not see what it had sent and had to guess at the fix. This applies to Anthropic, OpenAI Responses and Chat Completions replies.
- Live benchmark lifecycle checks now read and sum per-turn efficiency counters from their recorded RPC shape, without double-counting recovery snapshots or treating missing counters as zero. Benchmark RPC accepts an `answered` outcome without incrementing work-completion counts; blocked/incomplete turns and independent correctness checks remain enforced.
- Failed-check completion refusals now include an executable `verify` target list, including escaped check names, so recovery reruns the retained checks rather than registering unrelated replacements. Completion requirements and verification approvals are unchanged.
- Choosing a file whose path contains a space from the `@` menu now inserts a quoted mention (`@"docs/My Notes.md"`), so the whole file is attached instead of a truncated path.
- Custom slash-command templates keep prices and longer numbers literal: `$5.00`, `$10` and `$1,000` are no longer read as positional placeholders. `$1`–`$9` before a space or ordinary punctuation still expand.
- Piping Dial's output into a reader that stops early (`dial config | head`, `dial completions zsh | head`) now exits quietly with status 141 instead of panicking.
- The `@` file menu matches file paths only. Before, a word such as `@tile` could match the shared "project file" description and Enter replaced it with an unrelated file. Typing a file's exact path sends on the first Enter.
- `@` mentions inside Markdown code blocks and inline code are no longer read as file references. Unresolved scoped packages and decorators (`@angular/core`, `@pytest.fixture`) no longer block the first send with a "not found" warning ([composer](docs/terminal-composer.md#attachment-preflight)).
- Slash-command arguments keep apostrophes and plain backslashes: `/cmd don't panic` passes `don't`, and `C:\dir` stays as typed. Quoted words still group.
- `Ctrl+R` history search covers every remembered prompt (`ui.history_limit`), not only the newest 500.
- Reply-only turns send a "Reply ready" notification. Notifications are skipped while the terminal reports that Dial has focus ([terminal integration](docs/terminal-integration.md#notifications-and-focus)).
- `ui.theme = "auto"` asks the terminal for its background colour (OSC 11), so light-background terminals that do not set `COLORFGBG` get the light theme.
- `dial config set` accepts `on`/`off`/`yes`/`no` for true/false settings and negative numbers. A refused value names the allowed range or values. Unknown keys get a one-line error with the closest setting. `config get <table>` prints one line per setting, and `config reset` reports a key that was not set ([configuration](docs/configuration.md)).
- `dial -r <id>`, `dial -p` without a prompt and `dial review --base/--commit <unknown ref>` report the real problem before "no model configured".
- `dial sessions` explains an empty list. `dial models` shows downloaded local models by their short name (`mlx-community/…`) instead of the cache path; `--json` keeps full paths. `dial ps` labels tool processes with the package or script they run (`npm @upstash/context7-mcp`).
- RPC refuses an unknown method before it marks the session busy, and ACP answers an unknown method with `-32601` (method not found) whether or not it has params.
- `dial models recommend` lists only chat models; local embedding checkpoints are recognized from their model card (`pipeline_tag`) when the config does not say. `dial models --help` no longer offers `refresh`, which explains that models are discovered on every run.
- `dial stats` no longer counts failed requests as model time or in average latency, names each turn count once (`1 interrupted · 3 undone`), and says `1 project`.
- `dial sessions` hides sessions with no messages and says how many; `dial sessions export/pack/unpack` resolve paths in the current directory instead of the project root; `dial -c -p` with nothing to continue fails instead of starting a new session ([sessions](docs/terminal-sessions.md)).
- `dial watch <id>` says whether the session is unknown or has not run `/watch`, instead of "No such file or directory".
- `dial config set` and `/config set` refuse unknown themes and status-line segments ([configuration](docs/configuration.md)).
- Failed turns show the provider error without the recovery note meant for the model, in print mode and the transcript. A refused connection says that nothing is listening and how to check the endpoint.
- Invalid `--thinking`, `--max-time` and other model flags no longer repeat the flag and value; `dial ps kill abc` and bad `dial schedule` durations explain the expected input instead of Rust parse errors.
- Every user-facing command argument has help text. `dial skills list` no longer ends with `/skills` slash syntax. `dial doctor` counts missing optional tools in one line; `dial doctor --all` lists them ([setup](docs/setup.md)).
- The git panel aligns image captions by display width, so wide file names no longer push the row out.
- Subcommand `--help` lists only that command's options; model, permission and session options still apply and are listed by `dial --help`. `dial understanding` and `dial experience` note that the `/` commands they mention run inside an interactive session.

### Changed

- First-run setup asks "where should the model run?" with Local model first, Hosted provider second and Quit setup last; the highlighted choice is Local when a local server or fitting model is found, else Hosted (never Quit). Choosing the main model closes the panel and goes straight to the home screen.
- An interactive first run that never chose an approval mode now saves `approval = "write"` (Edit freely) as the user's own global setting and explains it once. The built-in default stays `auto`, so `-p`, RPC/ACP, benchmarks and existing configurations behave as before ([configuration](docs/configuration.md#default-baseline)).
- The per-request model-settings notice appears only when a user-adjustable control (thinking, reasoning level, temperature, output budget) changes on the same model, as `thinking on → off · /policy for details`; the first request and model switches are silent. The controls row under the composer names only what differs from a fresh session (planning on, assistance on, pending saved changes, a hidden approval or reasoning level).
- `/switch provider/model` accepts ids copied from the model picker for local servers (LM Studio, Ollama, MLX and the other bundled local endpoints) without configuring the provider first.
- The landing tips are padded to one width and centred as a block, so their numbers line up.
- Panels follow one rule, idle or busy: `Esc` steps back a level and `Ctrl+C` closes the panels without stopping the turn. Previously `Ctrl+C` did nothing in an idle panel, and during a turn it closed the worker viewer instead of arming its worker cancel.
- The command menu wraps the selected command's description onto a second row when a listed description does not fit, instead of cutting it off; the menu keeps one height while the selection moves.
- Model picker rows that do not fit shorten the provider prefix to `…/` before cutting the model name, so similar models stay distinguishable (`…/qwen/qwen3.6-35b-a3b`).
- While a turn runs, the send chooser reopens on the route picked last in the session; Enter still confirms, and the queue chooser never preselects stopping.

- Terminal UX: `Shift+Tab` now cycles ask → write → read-only and never lands on full auto (choose it with `/approval auto`; from auto it returns to ask). While a turn runs, the command menu marks commands that stop the turn. Every command description is filled in and lowercase, unclear ones (`/seance`, `/laya`, `/tan`, `/shake`, `/prewalk`, `/switch`, `/model`) say what they do, and `/seance` moves to the Session group. The work-panel shortcut names its real tabs, the attachment warning says "submit again to send anyway", and the shortcuts page lists `Shift+Tab`, `Ctrl+T`, `Ctrl+X`, `F10`, `Ctrl+G` and `Alt+Up/Down`.
- `grep` and `glob` page with one string `cursor`: copy the footer's `next_cursor`, or pass a number such as `"20"` to skip results. The separate `skip` parameter, the object cursor and `remaining_skip` are gone; sessions recorded with them, and calls that still use them, are converted ([tools](docs/tools.md)).
- `eval` keeps its edge-case guidance in the parameter descriptions rather than the tool description, which shortens the always-offered core tool set.
- `@file` completion also opens while you type a mention in the middle of a draft; moving the cursor over an existing mention does not open it.
- On macOS `Ctrl+K` is cut-to-line-end in the composer again; the model selector's primary macOS shortcut is now `F2` (`Option+M` and `/model` still work, and `Ctrl+K` can be rebound to it).
- Message timestamp headers show local time instead of UTC (UTC, labelled, only when the platform cannot convert a time).
- `Ctrl+D` on an empty idle composer now needs a second press to exit, like `Ctrl+C`, so a stray key cannot end the session.
- CI is shorter: the Intel macOS test job is gone (the Intel build is still cross-compiled, smoke-tested under Rosetta and published), the installed-binary, real-terminal, slim-build and runtime-overhead checks run on Ubuntu only, per-push Linux feature checks cover minimal, default and all features (the full powerset still runs weekly), the container image builds only when container inputs change, and main pushes that build release candidates skip the duplicate musl checks. The release workflow no longer runs the dial.rootatlas.dev refresh job, which failed on every release.
- The `eval` tool description now suggests one `tool.batch` cell for many lookups whose results are only filtered or aggregated, and selective-delegation guidance tells the model to start workers with `task` action=start, keep working, and collect with `wait`.

## [0.3.4] - 2026-11-10

### Security

- Removed polynomial-time goal parsing from the scripted benchmark provider; repeated untrusted acceptance-goal prefixes no longer stall the harness.

### Added

- The browser weights dashboard has linked sliders and numeric inputs for tensor scale drafts, filtering and reset, with explicit in-memory Preview/Test and Apply-to-new-copy actions. Existing experiment budgets, immutable base checkpoints and evaluation-gated promotion remain enforced.
- `dial weights investigate` runs bounded, temporary layer-output ablations against built-in or supplied reference answers, checks restoration of the intact baseline, and saves case-specific effects without writing checkpoint weights.
- `dial weights analyze` learns much more about a model: 24 probe texts in eight labelled categories give per-layer importance per category (and the category each layer serves most), a logit lens, four more attention-head roles (current-token, same-token, local, long-range) plus each layer's sliding/full attention span, the snippets that fire each top neuron, expert routing on Gemma 4 mixture-of-experts models with the experts that favour one category and those never chosen, and each dense weight matrix's effective rank and outlier dimensions. A plain-English `findings` list leads the terminal output and the dashboard. A run takes longer (about 2½ minutes on a 26B mixture-of-experts model, was about 30 seconds) and the probe text now starts with the tokenizer's BOS token.
- `dial weights analyze` goes deeper: the observation passes read about 2,500 tokens of text; each layer reports what its update writes (the change in the right token's log-probability and the tokens it pushes up or down); mixture-of-experts models get expert profiles (the tokens and snippets routed to each busy or specialised expert and what it writes); Qwen3.5/3.6 linear-attention layers report each head's memory half-life; and the model describes its own experts and neurons in words, scored against held-out snippets and a neutral-description control.
- `dial weights analyze` checks its labels before calling them established. Candidate experts and neurons are screened on one half of the probe text, and the 16 with the largest effect are tested on the other half. Each part is removed only where it fires, alongside an equally active control part removed at the same positions; the part must move the next-token distribution (KL over the likeliest tokens) more than its control, consistently across held-out texts (signed-rank test). Rarely firing parts get model-written continuations of their category's texts, and parts that still fire in too few texts are reported as untested rather than failed. A category claim must change that category's texts more than the rest, the category must hold on both halves of the text, and the self-explanation (now written for the checked parts with the largest effect) is tested on held-out snippets and look-alikes. `summary.checked_parts`, `findings`, the terminal and the dashboard mark each part confirmed, failed or untested, and list the largest measured effects in either direction.
- `dial weights analyze` can have another model, such as a hosted frontier model, write and rate the part explanations while the analyzed model still makes every measurement. In a terminal it asks which model to use (`--explainer provider/model`, or `@self` for the analyzed model, skips the question), and `/weights analyze` shows a picker when other chat models are configured. The outside model sees only built-in probe text; its 0–10 ratings of shuffled held-out snippets are scored like the model's own answers, and the result, terminal and dashboard name the explainer.
- Weight edits can now follow the "weight-space programming" recipe more closely. `dial weights direction --span-last N [--span-before think_end]` measures only the last tokens before the answer end or the end-of-thinking marker, and with a span no unwanted answers are needed: the span is contrasted with the rest of the same answers. `dial weights edit --method add` (tool `method: "add"`) adds the direction to each MLP writer at α (default 0.1) times its mean output size. `project_out` and `add` now edit every MLP writer of a layer, including the shared expert and each routed expert of a mixture-of-experts model, where they previously refused. `evaluate` builds a norm-matched random-direction control and requires the edit to beat it. It also reports answer and thinking token changes with paired-bootstrap 95% intervals. `generate` counts thinking tokens. Directions measured before this change cannot be used with `add`; measure them again. `dial weights edit --allow-noisy` accepts an edit smaller than its requantization error, as the tool's `allow_noisy` already did; rank-one edits of quantized expert stacks usually need it.
- Opt-in `weights.knowledge` collects read-only local checkpoint maps and bounded, content-free agent-turn observations. `dial weights knowledge [--refresh] [--json]` and `/weights knowledge` separate structural role explanations from non-causal usage evidence; no weights or inference activations are modified.
- `dial stats` reports turn outcomes: the settled share, the outcome breakdown, interrupted, undone and rated turns, and p50/p90 turn time (`turns` in `--json`). Only turns finished after this change are counted.
- Errored tool calls record a fixed error class from typed result fields, shown per tool in `dial stats` and as `by_tool[].error_classes`. A failing `verify` check (`check_failed`) is now distinct from a `verify` call that could not run (`verify_refused`).
- `examples/benchmarks/release-slice.toml` and `release_slice.py`: a fixed 27-case, three-repetition release slice with hosted and local profiles. The script validates the plan and prints the commands; it runs nothing. No release-slice run has been recorded.
- `docs/plans/surface-inventory-2026-11.md` lists experimental flags and optional modes with the evidence available for each. Nothing was removed.
- Context hygiene replaces new large exact repeats of successful read-only results with stable archive pointers before context pressure, without extra model calls or changing the earlier cached prefix. The original results remain in the session archive; errors, mutations and preserved-thinking replay are protected.
- `read` accepts `sys://procs`, `sys://procs/<pid>`, `sys://ports` and `sys://host`: live, read-only process, listening-socket and host/toolchain state (`/proc` on Linux, `ps`/`lsof` on macOS; command lines redacted). The session environment section now includes a compact machine and installed-tool inventory.
- `bash` takes an optional `trace: true` (Linux with `strace`) that appends a summary of executed programs, failed exits, missing paths, permission failures, network activity and files written. It is listed as an additive property, so recorded sessions still resume.
- Eval helpers `dial.search` and `dial.compare` with `dial.gen` generators (JavaScript and Python) do property and differential counterexample search, trying edge cases first and shrinking failures.
- `experimental.mutation_runs` (default 0) reports single-line mutants of the turn's changed lines that a passing behavioral check fails to detect. `experimental.changed_line_coverage` (default off) names changed Python/JavaScript lines a passing behavioral check never executed. Both are evidence only.
- Windows parity ports: changed-line coverage uses the configured shell's environment syntax; in-process shell stops attempt token-checked external-process cleanup; `sys://` process/socket views use Toolhelp and IP Helper; `dial run` gains a bounded Job Object pipe relay; SSH URL transfers use SFTP on Windows hosts without a POSIX shell. Native Windows runtime verification is pending; strict/read/network sandbox parity remains unavailable and fails closed.
- Computer runs gain `win.findOne(query)` (JavaScript), which returns the first matching element or throws naming the query.
- `peers list` exposes `sent[].status` as `delivered`, `collected` or `unavailable`. Inbox collection does not establish model reading or acknowledgment; legacy `read` is false while queued and null otherwise. The side pane retains these distinctions, including unknown legacy snapshots.
- Shell and browser results add short advisory notices for three misread command shapes: exit 1 from a final `grep`/`rg` filter that matched nothing (`filter_exit`), a bare `&` job in `bash` that is stopped when the call returns (`async_job`), and a browser request with no listener (`nothing_listening`). Statuses and barriers are unchanged.
- A failed `eval` cell that tried to start a program (Python `subprocess`/`os.fork`, Node `child_process`) now carries an `eval_no_subprocess` notice: kernels block process creation by design, so the command should run with `bash`. Previously the model saw only a raw `PermissionError: [Errno 1] Operation not permitted` traceback. The block, status and retry barriers are unchanged.
- Tool error statistics classify shell exit 127 as `command_not_found` and 126 as `not_executable` instead of a generic `nonzero_exit`.
- CI checks unused workspace dependencies with pinned, checksum-verified cargo-machete; `make lint-deps` runs the same audit locally, and preflight reports when the tool is unavailable.
- Public API compatibility review and contract tests retain template partial registration and settings-publication aliases. `learn::download` is deprecated in favor of `llm::download`, with the old path still available and no removal release scheduled.
- Bundled OpenAI-compatible providers: Chutes, Featherless, Friendli, GitHub Models, Hyperbolic, Nebius Token Factory, OVHcloud AI Endpoints, Portkey, Requesty, Scaleway and Upstage; each needs only its API key.
- Bundled Perplexity Agent API (`perplexity-agent`, Responses protocol) and StepFun China (`stepfun-cn`) providers.
- OpenCode Zen and Go route each bundled model over its upstream wire (Anthropic Messages, Responses, Gemini or chat completions) instead of sending everything as chat completions.

### Changed

- Release-bound main CI builds unsigned platform archives alongside tests; tags promote the exact successful CI artifacts with commit/version/public-key checks and a safe rebuild fallback. Release caches are reusable from main, PR container builds no longer export duplicate caches, and release containers reuse the signed Linux binary instead of compiling again. Downstream failures report that binaries are already published; website token/endpoint errors remain visible with repair guidance. An optional native Intel macOS runner label can be configured without changing test coverage.
- Intel macOS main CI jobs share a lock-keyed pip wheel cache, avoiding repeated `cryptography` source builds after a successful cache save while retaining hash-verified installation. PRs, candidate packaging and tag fallback builds do not create additional pip caches.
- The `x86_64-apple-darwin` release candidate is cross-compiled on an Apple Silicon runner and smoke-tested under Rosetta 2, removing the roughly 24-minute Intel build from the release critical path. Native Intel testing in CI is unchanged.
- Dependabot groups minor and patch updates into one PR per ecosystem, so a weekly update wave no longer starts a separate CI run (each holding three macOS jobs) per dependency. Major and security updates still open individual PRs.
- A failed `bg` call that named a job (for example a `wait` on a job that did not exist yet) is no longer withheld by the retry barrier after that job actually changes: a successful `start` or `kill` of the same name, or `kill` with `all`, releases it. Failures naming other jobs, failed starts and observations do not release anything.
- Within one parent or worker batch, a failed `bg start` skips later `wait`, `output`, `input`, `close_stdin` and `resize` actions on the same job name as unexecuted prerequisites. `kill`, `list`, other jobs and a name that is already running are unaffected.
- `tool.batch` in parent and worker code cells groups consecutive read-only entries and runs each group in parallel. A serial entry (a write or an approval-gated call) no longer makes the whole batch serial; it only separates the read groups around it. Entry order, per-entry approval and result shapes are unchanged.
- The compact `bg` schema now states that `persist` must be passed on every call and excludes PTY, stdin and `ready`, and that a `ready` host needs a port and both conditions must hold. The hosted core offer stays within its byte budget.
- `read` with `paths` adds structured per-target results (`status` of `read`, `failed` or `omitted`, with counts and `complete`), ends its text with a summary line when any target was not read, and fails only when no target was read. It previously reported success even when every target failed.
- New defaults: `approval = "auto"` (no prompts; explicit deny rules in `/permissions` still win) and
  `sandbox.mode = "off"` (shell commands run unconfined). Bash, PowerShell, `eval`, the browser and
  PDF parsing therefore work out of the box on Windows. Set
  `approval = "write"` and `sandbox.mode = "dev"` to restore the previous behavior.
- Windows now has a `dev` sandbox. Shell commands (PowerShell, Git Bash and the built-in shell)
  run at Low integrity: they can write and delete only inside the project and `sandbox.extra_write`,
  can't read or write `~/.ssh`, cloud credential folders or Dial's state, and can't change `.git` in
  place. Dial sets persistent integrity labels on those folders and runs a self-test on first use,
  refusing commands if any check fails. `strict`, `allow_network = false` and domain filtering are
  refused on Windows because Low integrity cannot confine reads or network.
- Windows `dev` also covers the browser, PDF parsing and both `eval` kernels (Python and
  JavaScript, including the embedded QuickJS engine, now built on Windows). Kernels run under a
  no-child-process mitigation. The uv, pip, npm and Go caches are redirected to
  `%LOCALAPPDATA%\dial\sandbox`, so those installs work without extra `extra_write` entries.
- Durable background jobs (`bg` with `persist`) now work on Windows. The owner process is
  controlled through a loopback port that requires a random token stored in its owner-only job
  record.
- `close_stdin` on a Windows terminal (`pty`) job now sends the console end-of-input sequence
  (Ctrl+Z, Enter) instead of being refused.
- README, quickstart, comparison, security, Docker and packaging descriptions now state that the OS sandbox is optional and off by default, matching the default above.
- `CONTRIBUTING.md` asks for small, single-purpose commits, mechanical changes in their own commit, and named evidence for agent-loop default changes.
- Long paragraphs in `docs/agent-loop.md` and `docs/improvement.md` are split at sentence boundaries; no wording changed.
- Consolidated the model-facing tool catalog: `inspect` readers, `history` sessions/code-change search, `dap` adapters, `bg` watches, `evidence` research/experiments, `memory store=codebase`, and `git forge=github|gitlab`. Web fetching is `read fetch=true`; structural search is `grep ast=true`. Tool loading, skill management, investigation rewind, side questions and directory requests now use `tool_search`, `skill`, `checkpoint`, `task` and `ask`; MCP prompt/resource access shares one context tool per server. `session_search` stays its own tool because compaction recovery names it. Prompts, discovery, shell-recovery guidance, outside-workspace refusals and the CI-polling hint use the successors; with questions disabled (`ask.enabled = false`, print runs) `ask` stays out of the first-request offer and its directory action loads through `tool_search`. Each call retains its original validation, bounds and approval owner; member names remain configuration and permission identities. Historical calls project without replay. See [tools.md](docs/tools.md#tool-roster-safety-and-context-sources).
- Work-state and recovery presentation now prioritizes unfinished obligations and verification gaps over optional review; no-edit checks remain visible, Attention opens the selected blocked step, and recorded references no longer use passing-check styling. Retry guidance preserves committed edits and scopes continuation to unfinished operations, never the whole turn.
- Steering preserves every message in a batched redirect, in order. Composer acknowledgments distinguish controller receipt from recording the current instruction; neither claims provider receipt, cancellation or model compliance.
- Shared footer fitting preserves the exit hint ahead of long status text. Process output, recovery panels and the side pane use the shared fitter; extension confirmations advertise confirmation/cancellation rather than browse actions.
- Setup, Providers and Models distinguish configuration, availability metadata, text diagnostics and synthetic tool compatibility. Unknown/cached state is neutral; changed endpoints invalidate stale metadata success.

### Fixed

- Read-only model-knowledge mapping uses its five-second cap when the general worker timeout is unlimited, rather than accidentally imposing a one-second deadline on Python startup. Explicit shorter limits remain enforced.
- Local servers that buffer tool-call arguments (such as LM Studio) no longer trip the 30-second `request_recovery` silence watchdog while the model writes a large tool call. While a call is open with no streamed arguments, the limit is extended to a bounded 600 seconds.
- On Windows, marked-process cleanup retries reading a live process's environment instead of failing when the process replaces its environment block mid-read, as a starting process may.
- Windows edits no longer fail checkpoint creation with OS error 24 ("command length is incorrect"). Native rename/link buffers now include the minimum structure size for short names such as checkpoint blob `0`; this was unrelated to patch or shell-command length.
- On Windows, attaching to a live `dial run` capture no longer fails with OS error 33 ("another process has locked a portion of the file"). Readers identify the running wrapper from an unlocked companion file instead of the held slot lock, which Windows locks block from being read.
- `dial weights try` and the `model_weights` `try` operation with a direction now find the saved direction. Before, they passed its name to the worker, which refused it.
- Windows builds of `dial` compile again: the telemetry re-export was gated to Unix.
- JavaScript `eval` on Windows no longer builds a POSIX shell line with an fd-3 redirect and a
  macOS sandbox path; Node or the embedded engine is launched directly.
- `dial weights` operations that hook decoder layers (`analyze`, `investigate`, `trace`,
  `activations`, steering) work on Gemma 4 models. Their layers return `(h, shared_kv, offset)`
  instead of a bare array, which failed with "unsupported transformer output".
- Model diagnostics no longer mistake ports containing `401`, `403` or `404` for HTTP status codes when explaining a refused endpoint.
- A zero-exit compound command whose output contains data rows starting with an `error:` field (for example `error:interrupted|30` from a query) no longer gets the "earlier output reports a failure" notice. Model-visible tool text changes only for such rows; the effect on model outcomes is unmeasured.
- `grep` and `glob` with several `;`-separated scopes no longer fail when one scope does not exist. The existing scopes are searched and each missing one is named in a `[scope not searched]` row with its "Did you mean" suggestions. A call whose scopes are all missing still fails. In local transcripts this was 17 of 24 failed `grep` calls; the effect on model outcomes is unmeasured.
- `grep` on an `artifact://` or `ssh://` text now honours `context` (up to 10 lines) in the same `path-line-text` row format as a file search, instead of refusing the call.
- `bg` `start` with `lifetime` but without `persist=true` now starts the session job and appends a note that the lifetime is ignored, instead of failing with "lifetime requires explicit persist=true". The job runs until it exits, is killed or the session ends, as any session job does. In local transcripts the refusal was 10 of 19 failed `bg` calls, each followed by waits on a job that never started. Other actions still refuse a `lifetime` without `persist=true`.
- Maintenance: removed an unused direct SHA-1 dependency and unreferenced screenshots/GIF recipe; fixed ignore rules that hid new benchmark sources, added regression coverage, and refreshed entrypoint and Windows containment guidance. No model-outcome change is claimed.
- Release preparation now repairs Unreleased comparison and missing version-reference links without rewriting historical commit links; packaging checks reject reference drift, and malformed or duplicate references refuse preparation before source writes.
- Computer run parameters and examples now distinguish executable `code` from invoked `fn` source and document the run scope. Calling an element helper such as `click()` on the array returned by `find()`/`children()` now fails with the fix (select one element) instead of `input.click is not a function`, and `win.bounds()` explains that window bounds is a property. Nothing is sent in either case; approval, read-only and retry guards are unchanged.
- A failed browser operation no longer dumps other tabs' unrelated history (for example a stale dev server's HMR errors and requests blocked between operations) into its error; it reports the cause from this operation, the acted-on tab's recent events and a count of quiet tabs.
- Starting a background job with `bg` now releases retry barriers on failed calls with no file dependency, so a browse or request refused before the server listened can be retried once it is up. Failures tied to files, access grants or other named jobs keep their barriers.
- A retry-barrier refusal is reported as a correctable repeat (`retry_barrier`) instead of a permission boundary that said not to retry, and it quotes at most 600 characters of the original error rather than repeating the whole diagnostic.
- `grep` searches a pattern that is not valid Rust regex syntax (for example `foo(`) as literal text and says so, instead of failing. Explicit `literal: true` and valid regexes are unchanged; oversized regexes still fail.
- `session_search` argument errors name the unknown argument and the accepted ones, and a missing query points to `query:""` for raw history.
- Hashline edits no longer refuse lines the model already saw after a file changes elsewhere. When a read recorded a new version (for example after another session's edit), only the newly displayed rows counted, so an edit to an unchanged, earlier-read line asked for a reread. Unchanged witnessed lines now carry into the new version; changed and inserted lines, truncated rows and notebook raw revisions still require a read. In local sessions this was 4 of 42 unread-line refusals; the other 38 targeted lines never displayed or since changed.
- OpenCode Go requests send the `x-opencode-session` header it requires; they were refused with `MissingSessionID` before.
- A built-in provider's alternate key variables (for example `GITHUB_TOKEN` for GitHub Models, `SCW_SECRET_KEY` for Scaleway, `CMD_API_KEY` for Command Code) are read when the primary one is unset; only the first name was ever read before.
- Ollama Cloud reads Ollama's documented `OLLAMA_API_KEY`, keeping `OLLAMA_CLOUD_API_KEY` as an alternate.
- Providers keeps a rejected endpoint's own error (for example "Invalid endpoint URL") instead of reporting "Endpoint changed since the last metadata scan".
- Turn reports stay quiet when the only news is current, passing checks; blocked obligations no longer repeat "(blocked)"; the compact summary no longer lists "outstanding obligations" alongside the open-task count.
- Peer receipts keep an observed "Collected" state after the recipient ends; "Receipt unavailable" is shown neutrally rather than as a warning.
- The Jobs output footer uses the ASCII separator under the ASCII glyph preset.
- A failed check no longer stops blocking completion just because the model edited something or ran another check afterwards when `verification.automatic_checks` is off (the default), since nothing would rerun it. It now blocks until it is rerun and passes. Registering a weaker acceptance helper under a new name no longer discharges it, and the refusal names the failing checks.

## [0.3.3] - 2026-11-09

- Updated vulnerable dependencies flagged by Dependabot. `zip` 9.0.4 → 9.0.5 fixes a critical archive-header parsing flaw that could lead to arbitrary file overwrite. In the MLX worker environment (`python/uv.lock`): Pillow 12.3.0 → 13.0.0, aiohttp 3.14.3 → 3.14.5, filelock 4.0.8 → 4.2.10 and certifi 2026.7.22 → 2026.10.23, which fix image-decoder memory-safety bugs, HTTP parsing issues, lock-file races and a compromised CA root.
- Windows: replacing or deleting Dial's private files (sessions, settings, state) no longer fails with "access is denied" or "being used by another process" while another process, such as a second Dial window or a reader, has the file open. Renames and deletes now use POSIX semantics on NTFS/ReFS, and fall back to the old calls on filesystems without them. A sharing violation from a brief scan by antivirus, indexing or sync tools is retried for about 0.3 s before it is reported (`docs/windows.md`).
- Windows: `write` and `edit` no longer fail with `opening workspace ...: The process cannot access the file because it is being used by another process. (os error 32)` when the workspace folder is the current directory of a shell or other program. Dial no longer asks for delete access on directories it writes into; it never deleted those directories through that handle.
- `write` and `edit` accept an absolute path that names the workspace by a different spelling of its root, such as `C:\Users\...` against Dial's `\\?\C:\Users\...` root on Windows or a symlinked parent on macOS/Linux. Before, these failed with `native mutation must declare canonical workspace targets`.
- The `/watch` pane's **Peers** tab is now **Chats**: a text-message style conversation per peer,
  labelled by model, with grouped bubbles, ages, read receipts and an inline composer, plus a
  **This session** thread that prompts this session's own model. Peer messages wake idle, finished,
  blocked, failed and interrupted sessions and start a session with no task yet, with eight
  wake-ups per user turn at least 5 seconds apart; a message typed in the pane refills the budget
  ([terminal integration](docs/terminal-integration.md),
  [session coordination](docs/session-coordination.md)).
- Claude models newer than the bundled catalog no longer need a `models.json` update before
  thinking works. Dial reads the thinking mode and effort levels Anthropic's model listing declares
  (`capabilities.thinking`, `capabilities.effort`), saves them with the discovered models, and uses
  them for default thinking, `/effort` and the status line when the bundle has no record
  ([provider catalog](docs/provider-catalog.md)).
- The default status line now shows the thinking level at every terminal width, and shows
  `think auto` while `/effort auto` judges effort per turn
  ([terminal composer](docs/terminal-composer.md)).
- New opt-in `shell.undo_snapshot` (off by default): Dial copies the project's source files before
  a turn's first shell command that may change files, and files `bash` then changes, creates or
  deletes are restored by `/undo` and `/rollback` like tool edits. Ignored files, dependency and
  build directories, credential-like files and effects outside the project are not covered;
  projects over 20,000 source files or 512 MiB are not copied. The effect on model behaviour is
  unmeasured ([shell](docs/shell.md#undo-for-shell-changes)).
- `tool_search` no longer returns an empty `search_matches` when no tool matches most of a broad
  query (for example a list of synonyms). It now lists up to five closest partial matches, not
  loaded, beside the catalog page, so a model can find and `tool_load` the capability it asked
  about. Automatic routing keeps the strict threshold. The `computer` readiness note now says that
  only `locate` needs a grounding model ([tools](docs/tools.md#tool-roster-safety-and-context-sources)).
- A `computer` `run` whose `code` is function source (for example `async ({ desktop }) => …`) now
  fails with a message to pass it as `fn` or write a function body. Before, nothing ran and the
  result was the function's source text, which models misread as a broken tool.
- On Windows, Dial now turns on virtual terminal processing before drawing its interface. Before,
  the classic console window (`powershell.exe`, `cmd.exe`) printed raw codes such as `←[2K` in place
  of the interface. A console that cannot enable it ("Use legacy console") now gets a message to
  use Windows Terminal ([Windows](docs/windows.md#terminal-and-administrator-shells)).
- Local MLX vision models such as Gemma 4 now reuse their prompt cache between turns. The vision
  runner kept one exact snapshot within 1 GiB. That snapshot ended in the chat template's generation
  prompt, which the next turn renders differently, so it never matched and every request
  re-read the whole prompt. It now keeps four checkpoints within a quarter of physical memory. On
  Gemma 4 26B-A4B with a 36–50k-token agent conversation, time to first token fell from 25–40 s to
  3–4.5 s, with about 93% of prompt tokens cached ([transport](docs/llm-transport.md)).
- Clarify that Windows releases need no Azure account or paid code-signing certificate. Installers
  retain signed-checksum verification; unsigned executables can still receive Windows publisher
  and reputation warnings ([Windows installation](docs/windows.md#publisher-signatures-and-download-warnings)).
- Windows: when Smart App Control or another application control policy stops the downloaded
  `dial.exe` from starting, the PowerShell installer now says so and names Smart App Control when
  it is on, instead of reporting an empty "version check failed". Nothing is installed. Use WSL2 on
  machines with Smart App Control on ([Smart App Control](docs/windows.md#smart-app-control)).
- Repeated acceptance-helper failures keep fresh execution/status evidence but use a short notice
  when their bounded diagnostics are unchanged; changed failures and failures after a pass still
  print the diagnostic ([verification](docs/requirement-verification.md#model-registered-helper-diagnostics)).
  Python and release-policy test targets now fail early with the selected interpreter and a
  pinned-environment setup command when their required imports are unavailable
  ([source checks](docs/release-and-install.md#build-from-source)).
- Semantic memory starts Ollama for a local `embedding` role when it is not running, instead of
  falling back to keyword search. Dial windows share one `ollama serve` through a lock and leases,
  never start a second one, and stop it when the last Dial process exits; a server you started
  is never stopped. `/setup embeddings` now starts its server through the same owner. Turn it off
  with `memory.semantic.embedding_autostart = false`
  ([embeddings](docs/model-embeddings.md#starting-ollama-automatically)).
- Python edit diagnostics now catch literal newlines inside short quoted strings, a blind spot
  in the linked syntax grammar, while allowing triple quotes, escaped line continuations and
  multiline f-string expressions. Retry barriers retain bounded multiline compiler diagnostics
  instead of only their first line. Shell checks with explicit `check_paths` stay withheld after
  unrelated file changes and become eligible after their declared source changes
  ([agent loop](docs/agent-loop.md)).
- A model that keeps repeating one identical tool call is stopped sooner and sees the real
  error. Duplicate-call references now quote the last executed result instead of nesting earlier
  references or retry-barrier refusals, and repeating the call again after a reference ends the
  turn as blocked instead of running on to the 16-attempt recovery limit. A refused shell retry
  whose error points at the command line (`No module named …`, `command not found`) names the
  command to correct. Refused calls no longer inflate the report's "Outside /undo" shell count
  ([agent loop](docs/agent-loop.md)).
- One `evidence` tool replaces `evidence_search`, `workbench`, `investigate`, `reality`,
  `timeline` and `perception`, cutting six schemas from the catalog. Their operations are now `evidence` actions
  with the same bounds: `search`, `audit`/`lineage`/`correct`, `diff`/`interpret`/`plan`/`result`,
  `check`/`assess`, `timeline` and `budget_open`/`budget_status`/`budget_step`/`budget_close`.
  Saved `integrations` and `harness.tools` entries, `--tools`
  names and resumed sessions that used the old tools move to `evidence` automatically
  ([tools](docs/tools.md), [evidence investigations](docs/evidence-investigation.md)).
- `working_state` is now part of `todo`: the `state_view`, `state_update` and `state_patch` ops
  take the former `view`, `update` and `patch` fields in `state`, with the same revision checks,
  deliverable confirmations and compaction carry. One planning tool replaces two in the default
  offer, and `task` still fits the hosted core budget. Saved `harness.tools` lists, `--tools working_state` and resumed sessions that used the old tool move to `todo` automatically
  ([tools](docs/tools.md), [agent loop](docs/agent-loop.md)).
- Specialist commands are grouped under `dial dev` (`benchmark`, `edit-bench`, `improve`,
  `steering`, `weights`, `laya`, `policy`, `reliability`, `rules`, `anonymize`, `gc`), so
  `dial --help` lists everyday commands. The old top-level spellings still work and are hidden
  from help ([everyday](docs/everyday.md#command-line)).
- First launch names local inference servers that are already running (Ollama, LM Studio,
  llama.cpp and others) and highlights **Local model**, so a machine with a local server needs no
  API key to get started. When none is running on Apple Silicon, it suggests the largest MLX coding
  model (7B and up) that fits your memory instead. Nothing is selected or downloaded without your
  confirmation ([setup](docs/setup.md)).
- The Unix installer warns about bubblewrap only when it is missing, prints the install command for
  your package manager and shows the WSL interop note only on WSL. The documentation no longer says
  `bash` needs `sandbox.mode = "off"` on Linux; that applies to Windows only
  ([release and install](docs/release-and-install.md)).
- The install docs now give the Homebrew tap command, and `packaging/` holds submission-ready
  definitions for the AUR (`dial-bin`) and homebrew-core ([packaging](packaging/README.md)).
- Releases now update the AUR `dial-bin` metadata along with the Homebrew formula, re-verify the
  signed `SHA256SUMS` first, and merge the packaging pull request automatically, so the tap no
  longer lags behind a release ([release and install](docs/release-and-install.md)).
- New [Quickstart](docs/quickstart.md) page; the docs index starts with a "Start here" section.

## [0.3.2] - 2026-11-09

- Safer interaction with the agent. Approval and question prompts ignore answer keys for a moment
  after they appear, saving a project-wide grant asks for confirmation, and Ctrl+C at a prompt
  denies and stops the turn (Esc or `n` only deny). Keys typed just before a prompt are no longer
  replayed after the turn. The busy chooser picks with digits instead of plain letters, Ctrl+C with
  a draft clears it before stopping, the first Ctrl+C in a panel opened mid-turn only closes it,
  and Esc cancels a question. Approvals lead with the action; batch approvals list one line per
  change; plan approval reads "Review plan" and renders the plan as markdown
  ([composer](docs/composer.md), [shortcuts](docs/terminal-shortcuts.md)).
- Keys are consistent across panels: the command palette defaults to Alt+K/F1 so Ctrl+P/Ctrl+N
  browse history and move list selections everywhere; the session picker pins with Ctrl+B and the
  headers editor adds rows with Ctrl+O; pickers, dialogs and panel text fields follow remapped
  keys; every panel has F1/`?` key help; the newline hint shows Ctrl+J when Shift+Enter cannot be
  sent; the shortcuts panel records a chord after Tab and names `config.toml [keys]` as the save
  location.
- Transcript states are accurate: denied and stopped tool calls render muted instead of failed,
  progress follows each call, spinners animate on every card, failures show their last output
  lines, shell cards keep one shape with a live timer, and task cards settle when the call returns.
  Resumed sessions no longer show harness messages as user text, and pasted indentation is kept.
- Workers that end needing input or blocked are shown as finished and needing attention (and can
  be continued), stay pinned until opened, show their result in the hub, and are named "worker"
  throughout. The status line keeps one layout while busy, names what the model is doing, and keeps
  workers and inbox on narrow terminals; extra rows share a height budget at small sizes; the
  update notice unpins after five minutes. Panels share one selection, tab, footer and scroll style,
  and durations, counts and costs use one format ([subagents](docs/subagents.md),
  [terminal](docs/terminal-interface.md)).
- Peer send receipts clarify that queued messages were accepted into the recipient's inbox, not
  acknowledged or guaranteed to wake an idle session. Automatic terminal wake-up remains conditional
  on recipient settings and current eligibility; the receipt does not establish either.
- A failing check no longer ends the turn with `Specialist schemas are loaded only by tool_load`
  under the default compact tool offer. Diagnostic capability routing now leaves the stable offer
  unchanged instead of failing; specialists still load through `tool_load`.
- A compound shell command that exits zero after an earlier step printed a recognised failure (for
  example `step 2>&1; ls` where `step` was `not found`) now names that failure in a one-line note;
  the exit status is unchanged ([shell](docs/shell.md)).
- Tools accept more of the call shapes models actually send. Top-level `const`/`let`/`class` in a
  JavaScript eval cell can be redefined by a later or retried cell, and under Node a cell
  variable can shadow a builtin module name such as `fs` ([execution](docs/execution-and-web.md)).
  An object or array field sent as a JSON string is decoded, `verify` treats `targets: []` as
  omitted, `glob` accepts an absolute pattern under the workspace root, and a file reference
  copied with its `#TAG` names the same file ([tools](docs/tools.md)).
- Failure guidance is more specific: a missing program names a known substitute or package
  ([shell](docs/shell.md)); in unattended runs an outside-workspace refusal says that
  `request_directory` cannot be approved ([directory access](docs/directory-access.md)); and a
  Python eval that cannot start says when JavaScript eval is available.
- Fewer surprises while Dial works. After a busy Ctrl+C clears a draft, the hint offers `Ctrl+-` to
  restore it; a panel opened during a turn says on its blank bottom row that Dial is still working
  and that Ctrl+C closes the panel. Saving a project-wide grant states what it covers, the project
  root it applies to, that it lasts until revoked, and that non-matching calls still ask. Worker
  notices quote the first line of a worker's question or blocker, and the worker view header says
  how to continue it. A tool running for 10 seconds shows its elapsed time in the status line, and a
  model request that succeeds after provider retries adds one **Recovered** line
  ([shortcuts](docs/terminal-shortcuts.md), [tools](docs/tools.md), [turns](docs/terminal-turns.md),
  [composer](docs/terminal-composer.md)).
- Workers a `task` call left running in the background announce their finish, failure or question
  again, and stay in the pinned worker block. Before, such a worker could end with only an inbox
  count, because its task card had stopped updating when the call returned.
- Security: the bundled SQLite is updated to 3.54.1 (`rusqlite` 0.41), fixing RUSTSEC-2026-0459,
  where a crafted database and `-wal` file pair could return stale process memory.

## [0.3.1] - 2026-11-06

- Sessions compacted with Anthropic native compaction no longer fail every later request with
  "invalid stored Anthropic native compaction messages": the replay check now accepts the plain
  string content that the retained wire tail stores for text turns. Affected sessions resume
  without re-compacting.
- The setup model and coding/tool compatibility checks honor their single-attempt limit again, so
  an unreachable endpoint reports "Endpoint unavailable" promptly instead of retrying until the
  20-second diagnostic budget expires and reporting a timeout.
- DAP discovery now explicitly advertises existing runtime probes through non-stopping logpoints;
  tool documentation includes setup, output collection, cleanup and adapter/side-effect limits.
  This reuses the debugger session rather than introducing a separate probe execution pipeline.
- Standalone-artifact verification guidance points to one explicit format/constraint acceptance
  helper instead of empty verification calls or unrelated test searches. No-applicable-check
  receipts explicitly say nothing ran and do not claim a pass; required checks remain unchanged.
- `read` continuations after a byte-budget cut keep the requested bounds and later ranges
  (`f:10-16,960-973`, not `f:10-`), and raw reads continue as raw (`f:raw:30-`). Streamed reads
  no longer mark a CRLF line of exactly the line cap as truncated or split a multibyte character.
- `grep`/`glob` scoped inside an added root apply that root's parent `.gitignore` rules, and
  honor `.git/info/exclude` (lowest precedence) like the AST walker already did.
- `edit` refuses a `PUT @name` authored before the same call's `CUT … @name` instead of pasting
  the register's value from an earlier call.
- On Linux and macOS, local edits replace an existing file with an atomic exchange, so a crash
  mid-commit leaves the old or new file in place rather than neither. Filesystems without the
  exchange primitive keep the previous capture-then-install path.
- Settings relationships are owned by configuration and consumed by UI/application saves and
  reviewed resets. Named domain groups replace numeric registry offsets while preserving the
  existing order, metadata and defaults.
- Native invocation receipts distinguish callbacks even when provider IDs are empty. Mutation
  accounting no longer depends on verification JSON; completed callback writes are accounted
  before verification and are not counted again by their containing cell. Successful eval reset
  repairs retry dependencies only for that namespace; uncertain effects still stop continuation.
- Desktop request admission is bounded to 32 queued operations and rejects overload without
  blocking. Caller waits observe cancellation; explicit close has one two-second budget, while
  Drop cancels and detaches without waiting for an uncooperative native operation.
- Session pins reuse the owner-private atomic publisher, retaining their JSON format and locks.
  Failed publication preserves the prior file; unsafe link targets and metadata over 8 MiB are
  refused. Obsolete ratatui/lru advisory exceptions have been removed.
- Eval's core description is shorter and distinguishes embedded JavaScript from Node. Enabled
  interactive questions take priority in the initial tool offer, so optional execution schemas
  do not silently crowd out the human-input channel. Print-mode questions remain disabled.
- Portable eval: shared `dial` helpers for exact text/JSON/byte I/O, admitted commands and batches,
  retained recovery snapshots and source freshness. Binary writes use native no-overwrite staging.
  Batch receipts preserve native execution facts; fallback requires explicit proof no entry ran.
  Actual named check callbacks replace assertion-keyword credit. Scoped shell checks release
  rewrite pressure only for their named files. Runtime guidance favors small known-answer cases,
  persistent computation and preserving damaged sources before recovery.
- Native Anthropic `--effort` is independent of `--thinking`; secret-free `inference_controls`
  journal events report effective request controls for benchmark audits. These changes have not
  yet established a live-model performance improvement.
- The session prompt lists which helper languages the shell `PATH` provides (Python, Node, Perl,
  Ruby, a C compiler, Go, rustc, Java), whether or not `eval` is offered, so helpers are not
  written in a language the image lacks. The base policy asks to inspect or copy damaged inputs as
  raw bytes before opening them with a tool that may rewrite them, and to report lost data as
  missing instead of reconstructing it. Automatic `python AST` checks are skipped when no Python
  interpreter resolves for a file without a project runner, instead of failing with "command not
  found" against a leftover helper.

### Added

- JavaScript `eval` cells run on an embedded QuickJS engine when no operator-installed Node 22+ resolves (`eval.node` unset or missing). The engine ships inside the `dial` binary behind the default-on `embedded-js` feature and runs as a hidden re-exec under the same fork-fence and fd-3 protocol as the Node driver, so containers with only a shell and a C compiler can run JavaScript cells. Node still takes precedence when it resolves. The embedded engine is ECMAScript only (BigInt included): no `require`, `process`, `module` or other Node APIs, and file access goes through `tool.read`/`tool.write`, commands through `tool.bash`. Asynchronous cell completion values are recovered by rewriting a trailing expression statement, a heuristic that can differ from Node's REPL. Slim builds (`--no-default-features`) and non-unix platforms do not include the embedded engine.

### Changed

- Tool cards label `eval` calls `Eval` instead of `Run`, so code cells are no longer confused with
  `bash` commands.
- Fewer bookkeeping and re-check requests: `todo` is described as optional for short tasks and its
  updates ride with the next real call; on hosted and full-tier local routes an accepted `completed`
  answer now closes every pending or in-progress execution step (previously only the in-progress
  one), so no closing `todo done` round is needed. The prompt asks for one-line notes between tool
  calls and reuse of passing evidence until something changes; `bash` asks for scripts that will be
  rerun to be saved to a file once.
- `verify` accepts absolute paths inside the workspace (for example `/app/test_x.py` with root
  `/app`). Paths outside it and non-test files get errors that say which case applies.
- `eval` cells stay in the foreground when `shell.auto_background_secs` is 0 (the default), as
  `bash` commands do. Previously a zero threshold moved every cell that had not answered at once
  to a background job, so even `1 + 1` cost extra `bg` rounds.
- `eval` joins the stable core tool offer after `verify` whenever containment is available and a
  cell runtime resolves (including the embedded JavaScript engine), so hosted runs, unattended
  print runs included, can run code without a `tool_load` round. Local routes admit it only while
  it fits their 12 KiB core budget; the lean local eight-tool cap leaves it loadable.
- Cache-stable tool surfaces: on first-party Anthropic Messages for models that document tool
  search, Dial sends every eligible tool with non-core tools marked `defer_loading`, and `tool_load`
  / `tool_search` with `load` return `tool_reference` blocks instead of changing `tools`, so loading a
  specialist no longer invalidates the cached tools, system prompt and history. A refusal falls back
  to the previous form for that endpoint and model. On OpenAI Responses at api.openai.com, the
  planning gate, single-call narrowing and plan/goal state narrow with `tool_choice: allowed_tools`.
  Other routes, subagents and hermetic runs send the same tools as before.
- Native compaction runs automatically on first-party Anthropic routes whose model documents
  on-demand compaction when `compaction.native_models` is empty (any entry stays authoritative;
  `remote_enabled = false` turns it off). Blocking compaction, background speculation and the
  `/compact` preview choose it the same way, with Soft as the fallback. Soft summaries, like Handoff,
  first try the live request prefix plus one appended instruction so caching routes read the
  conversation from cache; on Anthropic the live-prefix summary keeps the live `tool_choice`. After
  compaction the current text of files edited this turn is re-attached (8 files, 12 KiB each, 32 KiB
  total, at most about 5% of the window).
- Preserved-thinking models (Fable 5.1, Mythos 5.1, Opus 5.5, Sonnet 5.5, Haiku 5.5): history
  projection no longer rewrites sent turns (pressure pruning, `supersede_reads`, `drop_useless`,
  notice placeholders), client-side compaction re-inserts retained turns without their thinking
  blocks, and request notes (mode notice, task context, guidance, background, hook and monitor
  notices) are recorded when a reply arrives and re-sent unchanged at the same place on later
  requests; identical restatements are not sent again. Subagents apply the same history policy.
  The catalog records `native-compaction` and `preserved-thinking` facts.
- Batching: MCP tools whose server declares `readOnlyHint` (and not `destructiveHint`) are scheduled
  as effect-free external reads; `efficiency.batch_result_percent` (default 30, 0 off) sets the
  per-reply result budget, which workers now apply too; Python `eval` cells gain `tool.batch([...])`,
  and worker cells run read-only batches together; while a call waits for an approval prompt, later
  hook-free reads it cannot affect start early and are held until it settles (denied calls never
  run). Fixed: concurrent `web_fetch`/`web_search` calls could clear a Stop meant for a sibling.
- Research checkpoint: one threshold set for the foreground loop and workers; the forced tool-free
  checkpoint stays at 24 rounds on lean local routes, elsewhere an advisory note appears after 60.
  Research, tool-contract, application-watch and peer-wake notices use the `<dial-notice>` envelope;
  the commit workflow's prompts are calmer; skill hints name `skill` only when it is offered;
  unfinished-work detection recognises more first-person phrasings.
- Turn optimizer (experimental): the typed message is sent verbatim as the authoritative request with
  the accepted draft attached as a labeled interpretation; short or already structured messages are
  not drafted; Mermaid diagrams are opt-in via `experimental.turn_drafter_diagrams`.
- New `goal.progress_file` setting (empty by default): in goal mode Dial mirrors the objective,
  budget, todos and working state to the named workspace file after each goal turn, through
  workspace confinement and checkpoints.
- Benchmarks: the `enable-compact_tools` variant is now `ablate-compact_tools`, since the compact
  tool offer ships on.
- Agent execution reports missing eval interpreters before code generation and during tool
  discovery. Custom foreground shell acceptance commands can declare `check: true`; repeated
  unverified edits trigger an earlier checkpoint that withholds further large whole-file writes
  while preserving focused repairs. New algorithms are guided toward minimal known-answer checks.
- Native Anthropic tool inputs use fine-grained streaming, with stable tool definitions on
  nonstreaming replays. No live benchmark improvement is claimed by these controller changes.
- Prompt caching (Anthropic): `system` is sent as one block per prompt band with the breakpoint
  after the stable band; plan mode, the external-thinking instruction and still-connecting MCP
  servers move from the system prompt to a transient request-tail notice; native compaction
  requests carry cache breakpoints; one-hour retention applies to the tool and system breakpoints
  only; cache-warm replays use the documented `max_tokens: 0` form with the live thinking settings.
  No cache-hit improvement has been measured yet.
- Claude requests follow per-model catalog facts: `--thinking off` uses each model's documented
  control, sampling parameters are not sent to models that removed them, first-party requests ask
  for summarized thinking where it is omitted by default, and keep-alives during an open thinking
  block no longer trip the idle timeout. A provider `refusal` ends the turn with its category.
- OpenAI: unprofiled reasoning-model chat requests send `max_completion_tokens`; Responses API-key
  requests to api.openai.com send `prompt_cache_key` by default. Responses with
  `x-should-retry: false` are not resent. Catalog: Haiku 4.5 no longer lists effort levels it
  rejects; Haiku 5.5 and Fable 5 have documented 1M windows.
- Tools: hosted routes get a 24 KiB core budget that includes `bg`, `task`, `message` and `ask` (lean
  and local routes keep 12 KiB; unattended runs without a human input channel still omit `ask`). A command that becomes a background job loads `bg` for the next request
  in every tool mode. `tool_search` accepts `load: true` and `select:a,b` and returns compact
  parameter summaries. Core and multi-action tools keep short parameter descriptions; hosted routes
  keep the full grep/glob/bash descriptions. Notebook rules moved from the `edit` description to
  `.ipynb` reads and failed notebook edits. Specialist descriptions say when to use each tool;
  `bg` and `lsp` gain examples.
- MCP: colliding tool names get a stable hash suffix instead of `_2`; PNG image results reach
  vision models; duplicate `structuredContent` is dropped; input schemas are capped at 16 KiB and
  results at the 48 KiB agent limit.
- Batching: `web_fetch`/`web_search` are effect-free external reads (approved one at a time, then run
  together); each reply shares a result budget of about 30% of the free window, clipping the largest
  artifact-backed results first; `eval` JavaScript cells gain `tool.batch([...])`; streamed early reads
  use read reuse (parent and workers), survive `todo`/`working_state` bookkeeping, drop only
  conflicting results and are cancelled when discarded; in one-call mode a leading read runs and later
  calls are skipped; parent and worker waves share one admission and honour profile overrides; ordinary
  dotfile and `@scope` paths no longer serialize scheduling.
- Completion: check failures not introduced by the turn are accepted with disclosed gaps instead of
  ending `Incomplete`, and a check's first run before the first edit is kept as its baseline even with
  `automatic_checks` off. On hosted and full-tier local routes, open todo steps no longer refuse an
  accepted answer (the single in-progress step is closed, others are listed), and the keyword-based
  investigation nudge, capability-search reminder and forced research checkpoint apply only on lean
  local routes; the capability reminder also requires a first-person denial.
- Subagents get default step limits (scout 30, planner 30, reviewer 40, test-runner 60, worker 80,
  seance 20; `max_steps = 0` is still unlimited). Coach review honours `min_changed_files`. The default
  `compaction.keep_recent_tokens` scales to 10% of large windows.
- Prompting: the base policy is short bullets with reasons, adds git safety, no-extra-scope,
  `path:line` citation, brief progress text and parallel-read rules, and drops the `[INFERENCE]`
  marker; project instruction files (AGENTS.md, CLAUDE.md) are followed for work in the repository,
  below user and operator direction; harness notices share one `<dial-notice kind="…">` envelope
  without attempt counters, capitalized commands or repeated permission disclaimers; a failed edit
  gets one cause-specific line; tool-naming sentences appear only when the tool is offered; recalled
  context comes before the user's text; the `finish` description is rewritten. Effects on model
  outcomes are unmeasured.
- Completion now reconciles plain replies and `finish` against controller obligations and evidence,
  with one shared investigation/check nudge and no repeated-answer acceptance or automatic todo
  closure. Default completion self-review is removed; explicit coach/advisor review remains.
- Ordinary hosted/local requests use a stable core under 12 KiB of schemas. Specialists and MCP
  tools require explicit loading; the cached system policy does not enumerate the offer. Base
  rules now prioritize investigation, coherent action and scoped checks. Slow check repeats are
  flagged, captured pipeline diagnostics are retained, and provider retries have a 60-second
  elapsed allowance after failure (`retry.max_elapsed_secs`, 0 disables it).
- Exact teaching snapshots are opt-in and deduplicate schema arrays across the session. Runtime persistence
  uses boundary snapshots plus incremental recovery frames, empty state patches emit no record,
  and idle memory starts workers only for due work. Failed embeddings report keyword fallback once.
- Substantive task roles no longer implicitly fall back to the small model; read-only auditors can
  attach exact private snapshots of selected session and worker records without directory grants. Added deterministic lifecycle regressions, behavior counters
  and a live benchmark slice; live performance/quality improvement remains unmeasured.
- Per-call write overhead is lower: native edits, checkpoint records, session journals and
  tool-output artifacts use plain `fsync` (macOS no longer issues `F_FULLFSYNC`), and checkpoint snapshot, manifest and
  revision flushes run in the background, drained before the next turn and before `/undo` or
  `/rollback`. Restores refuse truncated snapshots by recorded length or digest. In a fake-model
  release benchmark, a turn of 8 small writes dropped from 340 ms to 103 ms (`docs/tools.md`).
  Worker transcripts and other private records also use plain `fsync`. `dial run` publishes its
  capture at most every 25 ms (base64, unflushed) instead of rewriting a JSON number array with
  two flushes on every output read; older captures still read (`docs/application-monitoring.md`).
- Resource scheduling and read-prefix streaming are enabled by default. Independent native
  calls now include multi-path reads, scoped searches and bounded AST applies; parent progress
  bookkeeping can join groups, and inline verification can close a group after source epochs
  settle. Workers share the resource planner, overlapping preparation, live effect authorization
  and early-read observer. Git inspections join read groups. Extensions can declare trusted
  bounded resources without granting permission. Both dispatch settings remain individually
  disableable; batch approvals remain opt-in. Stop and steer apply between groups.
  Efficiency reports include group sizes, barriers, timing and early-read reuse, with separate
  worker totals. `replay_scheduling` compares recorded call ordering without executing effects;
  these structural opportunities do not predict end-to-end speedup (`docs/async-execution.md`).
- The `check` tool is now `verify`, and `edit`/`write` replace `check: true` with an optional
  `verify: [...]` list (up to 16 test files, `file::test` names or configured check names). Dial
  picks the runner (pytest, unittest, cargo, go, jest/vitest), runs the entries once after the
  last successful mutation of a response, and reports `Verify: Passed N, Failed M` with trimmed
  failure traces on the shared evidence ledger. The tool's `names`/`failed_only` become `targets`
  (including `failed`). A plain Python script runs on exit status only and is labelled weaker
  evidence. Sessions recorded with the old `check` tool or option are not resumable.
- Answer delivery is separate from work completion: `finish` outcome `answered` preserves
  outstanding work. Plain replies with blocked steps or unmet durable deliverables keep their
  report text and use a separate post-turn outstanding-work notice, not a rejected-candidate
  wrapper. Todo `kind=follow_up` records optional future work
  without starting it automatically or making it a completion prerequisite; existing/default
  todos remain steps. Shared full/compact prompts distinguish these from required durable
  deliverables and keep optional or unapproved live checks out of delivery prerequisites.
  Explicit completed claims still enforce blockers and configured/user gates. Live-model effects
  remain unmeasured ([agent loop](docs/agent-loop.md#answer-delivery-and-work-completion)).
- An `eval` cell that moves to the background now returns a normal launch receipt naming its
  `bg` job, like a backgrounded `bash` command. It no longer reports uncertain effects, which
  stopped the turn and refused further calls even though the job was still managed by `bg`.
- `eval` works on macOS with the workspace sandbox on (the default `dev` mode). It used to apply
  its process-fork fence as a second `sandbox-exec` profile inside the workspace one, which
  Seatbelt refuses, so every launch failed with `sandbox_apply: Operation not permitted`. The
  fence is now a rule in the workspace profile itself.
- A fresh `eval` interpreter must answer a no-op request before the cell counts as started, so
  a launch that never ran code is an ordinary "eval interpreter did not start" error instead of
  an uncertain-effects stop.
- Built-in system prompts now set an explicit order of work: frame the outcome, acceptance and unknowns; gather with one planned batch of the most precise offered tools; then decide, act, verify and report. "Evidence suffices" is defined: each project claim (exists, missing, works) rests on a lookup or is marked [INFERENCE], so advice no longer reports features as missing without searching for them. Overlapping wording was removed to pay for it: compact/lean policy is 6,490 bytes (was 6,486), one-call 6,450 (was 6,423), full 9,926 (was 9,957). Effect on model outcomes is unmeasured; see [agent loop](docs/agent-loop.md#efficient-tool-use).
- Everyday UX adds explicit busy-send preferences with visible delivery behavior, separately approved
  tool-compatibility diagnostics, retained Stop outcomes and reviewed saved-input previews. Offline
  journey checks and live-service acceptance remain separate (`docs/ux-journeys.md`).
- Model download guidance distinguishes closing Models from explicitly cancelling session-owned
  downloads, and downloading weights from preparing or assigning a role (`docs/model-downloads.md`).
- Unsent drafts and queued requests have private, bounded, project/session-bound recovery with
  explicit Restore/Discard. Restored queues stay held until explicitly released; recovery never
  executes input (`docs/terminal-composer.md`).
- Changed-file review opens the latest changed turn directly, retains selection/review marks,
  and supports continuous next/previous previews with writer and overlap context while keeping
  stale-content checks and explicit revert consent (`docs/terminal-turns.md`).
- Full-text session search offers selectable bounded matching-message previews, normal conversation
  opening and return to the origin without rewinding history (`docs/terminal-sessions.md`).
- Attachment drafts show a canonical included/truncated/skipped preflight, with inspection/removal
  and explicit acknowledgement of material problems before sending (`docs/terminal-composer.md`).
- Context reports separate last-sent estimates from prospective queued/draft input, usable budget,
  response reserve and compaction triggers. Manual compaction previews method/fallback and history
  boundaries before explicit confirmation (`docs/terminal-composer.md`).
- `/model backups` guides ordered fallback configuration, scope, trigger and return policy using
  cached choices, with effective-chain and data/cost review before saving (`docs/model-routing.md`).
- Automatic language-server installation now finds rustup components such as rust-analyzer through
  `rustup which`, so an installed or newly added component works with Homebrew's rustup, whose
  toolchain bin directory is not on `PATH`. Previously the install reported "installed but no
  program was found".
- Host-side `git` `status` and `diff` no longer refuse repositories with filter drivers configured
  (for example a global git-lfs install). The drivers are disabled for that read, never run, and
  the output names them. Text-conversion drivers are still refused (`docs/extensibility.md`).
- An `edit` section header whose tag is malformed (not four hex characters) now gets the same
  answer as an empty tag: the error quotes the current `[path#TAG]` header when the file is
  unchanged since its latest read. The edit is still never applied with a guessed tag.
- Peer `send` to a session that has ended names the recipient and says to list live peers again.
- A model request ended by a user interrupt is now recorded in stats as `error:interrupted`
  instead of `error:fatal`, so `error:fatal` counts only real provider or request failures.
- `dial gc` has two opt-in sweeps that delete history: `--subagents` removes worker transcript
  directories and `--orphaned-projects` removes other projects' Dial state whose project directory
  no longer exists, each only when nothing in it changed for `--prune-after-days` (default 30).
  Like every sweep they only report until `--apply`; the default selection is unchanged.
- Network outages are retried instead of failing the turn: DNS lookup failures, "can't assign
  requested address" (common after sleep/wake or a network switch), unreachable networks and a
  bare `terminated` stream error are now transient. Stats rows for failed requests also record a
  content-free `failure` kind (`http_400`, `transport_connection`, `stream_error`, ...).
- `grep` searches a retained `artifact://<hash>` output directly (line numbers from the artifact's
  start) instead of failing with "no such file". When one of several `;`-separated scopes is
  missing, the error names that scope and says to keep the others, and "Did you mean" now also
  suggests a sibling whose name contains or is contained in the missing one
  (`tool_dispatch.rs` → `dispatch.rs`).
- The system prompt's "Loadable tools" list no longer names tools that cannot run here: a tool
  whose readiness reports a missing prerequisite or unsupported host is omitted (for example
  `image_gen` when no image route resolves, or `computer` in a build without a desktop backend).
  `tool_search` still finds it and shows the reason.
- Resuming a session no longer fails with "tool task history needs a revision projector" when the
  `task` tool changed between turns. The `verify` action, the `contract` field and the
  config-dependent `work_packet` and `model_profile` fields are now recognized as additive. The
  `task` contract identity also no longer includes the list of configured profile names, so adding
  or renaming a profile mid-session keeps history resumable. History recorded under the old
  identity format is still accepted.
- Long-running turns now distinguish parked background work from model inference, show observed
  wait duration and provider retry attempt/countdown, and explain that ending a wait or interrupting
  the agent does not cancel background jobs (`docs/terminal-turns.md`).
- The busy composer offers four selectable intents: automatic task update, explicit redirect,
  after-turn follow-up and independent work, retaining the existing routes and shortcuts
  (`docs/composer.md`).
- Completion footers surface recorded changes, check freshness/verdicts, outstanding obligations,
  non-checkpointed effects and next actions without replaying work (`docs/terminal-turns.md`).
- Approval prompts preview the policy-owned reusable matcher and session/project lifetime before
  consent; commands without a safe reusable scope offer one-time approval only
  (`docs/terminal-turns.md`).
- First launch explicitly offers hosted-provider or local-model setup. Doctor leads with core model
  readiness and separates saved configuration, cached catalog reachability and an opt-in, bounded
  text-response test, with network/cost disclosure (`docs/setup.md`).
- The README is now a short landing page: install, what Dial does, basic usage and doc links.
  Build-identity details moved to `docs/release-and-install.md`, known limits to `docs/README.md`,
  and the add-a-tool note to `CONTRIBUTING.md`.

## [0.3.0] - 2026-11-05

### Changed

- LM Studio metadata prefers the native v1 model API with bounded legacy fallback and loaded-instance
  context/capability matching. Exact-model profiles can opt into typed OpenRouter routing/privacy/price
  preferences or managed Gemini explicit prefix caching. Explicit Gemini cache storage is billed and
  off by default; provider-side agents/tools remain disabled (`docs/llm-transport.md`,
  `docs/provider-catalog.md`).
- Osaurus model discovery now uses bounded `/api/show` metadata enrichment for declared tools,
  vision, reasoning, purpose and context. Inference keeps Dial's tool/approval loop, with regression
  coverage for streamed tool calls, stable request prefixes and cancellation; optional live checks
  are documented in `docs/provider-catalog.md`.
- Native Anthropic tool calls that take longer than the 60 s idle limit to generate are no longer cut
  off and replayed identically: Anthropic may buffer a large call's arguments and send only `ping`
  keep-alives, which now reset the idle clock while a tool call is open (for at most 10 minutes
  after real progress). A retried attempt's streamed text is closed as interrupted instead of being
  continued by the next attempt. Docs now state the actual 60 s default (`docs/llm-transport.md`).
- Built-in full and compact prompts now ask the agent to check once after all edits settle, not
  after each edit, and to fix every reported error before rerunning (`docs/agent-loop.md`).
- Automatic backgrounding is off by default: `[shell] auto_background_secs` now defaults to `0`, so
  foreground `bash` and `eval` calls return their result when they finish or reach `timeout`
  instead of costing an adoption notice plus `bg wait` rounds. Set a positive value to opt back in
  (`docs/tools.md`, `docs/execution-and-web.md`).
- Overwriting a 40+ line file with `write` while keeping at least half of its lines now adds a
  rewrite advisory recommending `edit`; the `write` descriptions reserve it for new or almost
  entirely changed files.
- The hashline `edit` description and `input` parameter show one call carrying several operations
  and several file sections, and ask for every planned change in one call.
- `grep` preview excerpts now count as read like `glob`/`find` previews, so rereading rows they
  showed returns a pointer; the `read` description asks for `grep`/`:outline` and targeted ranges
  instead of paging through large files.
- A command that moves to the background loads `bg` for the next request when it is loadable but
  not offered, and the adoption notice says `bg wait` instead of asking for `tool_load`. A clean
  non-service exit before a `bg wait` `until` condition is reported as finished, not as a failed
  wait (`docs/tools.md`).
- `eval` is offered automatically only when containment is available and at least one
  operator-installed runtime (`eval.node`, `kernel.python`) resolves; when only one does, its
  description names the missing language.
- Foreground `bash` results name entries the command created directly in its working directory,
  so scratch build outputs left in a deliverable directory are visible (`docs/tools.md`).
- `inference_latency` reports `generation_stall_ms`, the silent-stream part of generation time
  (`docs/configuration.md`).
- A fully covered repeat `read` is answered with a reuse pointer only when the pointer is smaller
  than the rows it replaces; tiny ranges are read normally instead of costing more context.
- The serial-lookup nudge now fires after three single-lookup rounds instead of five, repeats
  every three rounds while the alternation continues instead of once per streak, ignores a
  `todo`/`working_state` call beside the lone lookup, and tells the model to read every relevant
  search hit and the next searches in the same response (`docs/agent-loop.md`).
- Explicit native text reads reuse still-visible, complete source ranges after full SHA-256
  revalidation. Covered selections return evidence links; partial overlaps read only missing
  ranges and retain structured coverage receipts. Changed sources, incomplete coverage,
  unsupported representations and hooked calls preserve normal execution and authorization.
- Built-in full and compact prompts now explicitly encourage task-appropriate tools, batching
  independent reads and searches, and reusing results instead of repeating discovery. Dependent
  operations and one-call restrictions remain sequential (`docs/agent-loop.md`).
- The top-level `message` tool now also reaches other Dial sessions in this checkout: a 32-hex
  peer id is sent like `peers` `send` instead of being refused, and `message` without `to` lists
  live peers beside workers. Worker ids and labels resolve first, `all` stays within the session,
  workers still cannot address peers, and `peers` keeps list/claim/clear. The schema change is
  description-only, so recorded sessions resume unchanged.
- The `/watch` pane's Peers tab now refreshes during a turn from the turn's registry handle.
  Before, a pane opened while the agent was working showed "No other Dial sessions" until the
  turn ended, even with peers present.
- Python `eval` tool-call results now tolerate an optional `await` without failing after a
  successful write. Callbacks remain synchronous and authorization is unchanged; awaiting a
  completed result returns the same dictionary without dispatching the tool again
  (`docs/execution-and-web.md`).
- Tool fixes from hands-on testing:
  - `check` no longer reports a check as both `passed` and `stale` in one receipt: registered
    reproductions now run before the other selected checks, so their shell effects precede those
    observations.
  - `check` `names` accepts the short name a reproduction was registered with (`bug` as well as
    `repro: bug`). Unknown names are still refused.
  - Anchored reads and `find` excerpts clip an oversized first line instead of reporting
    "no lines in that range". If even a clipped row cannot fit, the result names the line and
    the budget.
  - `git` `log`, `reflog`, `show` and `branches` run in repositories with filter drivers such as
    git-lfs. These commands only read objects, so filters cannot run. `status`, `diff` and
    `blame` still refuse configured filters, and textconv configuration is still refused for every
    host-side read (`docs/extensibility.md`).
  - `edit` with `check: true` keeps the anchored result for the model instead of repeating the
    change as a diff. Appended check text and mutation advice now update the projection digest.
  - `ast_search` signature-style patterns written without a body, such as
    `fn $NAME($$$ARGS) -> Result<$T>`, now also match definitions: a pattern that becomes a
    function, method or declaration when ` { $$$ }` is appended also searches that completed form.
    Matches are de-duplicated and the limit still applies. Rewrites never use the completed form,
    so `ast_edit` cannot drop an unwritten body. `$$$` captures now show the original source span
    instead of comma-joined fragments, so macro arguments keep their punctuation.
  - `todo` says when archiving older closed tasks renumbers the list (`Archived 1 oldest closed task(s) … remaining tasks are renumbered`), instead of silently shifting indices.
  - `git` filter refusals name the active configuration keys (never their commands) and point to
    the object-only reads that still work.
  - `glob` with `preview` no longer labels blank separator lines as the workspace root (`@fN()`).
  - `tool_search` and `tool_load` report `already_offered` for tools already in the current offer
    instead of `loaded_next_request`; read-only `*` listings report `offered`
    (`docs/agent-loop.md`).
  - JavaScript `eval` explains failures caused by the cell namespace itself: a missing `process`
    or `require` names the `await import('node:…')` replacement, and redeclaring a top-level
    binding explains that declarations persist across cells.
  - `edit` diff previews omit the final-newline note when a file is emptied, deleted or created.
  - `lsp` `hover` that returns nothing while the server reports indexing progress says the server
    is still indexing instead of "no hover information".

- Generated-data guidance makes the existing foreground `eval` workflow explicit: carry computed
  values into serialization and an approved write, validate the saved artifact in the same cell,
  and return a short summary instead of transcribing results or displaying them again. Initial
  inspections favor bounded samples; source/config checks and access controls remain unchanged
  (`docs/execution-and-web.md`). The efficiency suite covers generated CSV/JSON outputs alongside
  existing source-edit holdouts; live performance remains workload-dependent.
- Generated CSV/JSON transformations now use the same intent-based routing in interactive and
  print runs, rather than excluding `data` from all unattended work. Explicit analysis, inspection,
  workbook and large-data requests still route the specialist. The producing `eval` example reads
  original input files, preserves their bytes and serializes computed values without transcription.
  Default completion self-review names concrete evidence gaps, reuses current declared coverage,
  and avoids a completion-only model request for unassessed coverage alone. Explicit coach review
  and existing verification/permission gates are unchanged (`docs/agent-loop.md`,
  `docs/requirement-verification.md`).
- `codebase_memory`, `experience` and `edit_preview` are no longer offered on every request; they stay in the catalog and load on demand with `tool_load`. The ambient "Saved codebase understanding" brief is now off by default (`codebase.ambient_context = true` opts back in) (`docs/tools.md`, `docs/agent-loop.md`).

### Added

- `image_gen` and `/image gif <prompt>` write animated GIFs with OpenAI GPT Image 2.6
  (`gpt-image-2.6-flare`/`-sunburst`) when the output ends in `.gif`, with optional `frame_count`
  and `frame_duration_ms`, on the OpenAI Images API and the Responses hosted tool. Both 2.6 models
  are recognized as Images API models (`docs/image-generation.md`).
- Opt-in tool bundles avoid intermediate observation requests: `grep(preview=true)` returns
  bounded editable enclosing-source excerpts; `write(check=true)` shares foreground focused
  verification with `edit`; browser navigation/input actions accept an `observe` bundle for
  snapshots, screenshots and new error events; `web_search(fetch_top=1..3)` fetches leading
  result pages through existing URL guards. Defaults and approval boundaries stay unchanged;
  follow-up failures retain the original successful action (`docs/tools.md`).
- `edit` accepts optional `check: true` to run foreground focused checks after a successful edit without another model request. Checks retain their approvals and verification evidence; failures are reported separately and never undo or misclassify the applied edit (`docs/tools.md`).
- `find` automatically expands literal `name` methods and string-array constants into bounded,
  directory-diverse contract references, helping expose string-based tool-name consumers across
  layers in one call. References remain lexical candidates, not confirmed ownership or exhaustive
  impact analysis (`docs/tools.md`).
- `bg start` accepts structured tool calls alongside shell commands for explicitly opted-in finite
  read operations. Nested calls retain schema/rule/approval checks; results preserve structured
  data and failures, with bounded artifact delivery and cooperative cancellation. Initial support
  covers data, web fetch/search and non-PDF document operations; unsupported hooks/controllers and
  shell-only options fail closed (`docs/background-services.md`).
- The in-context completion self-review reminder now waits for the first round that produces an
  artifact: a checkpointed edit, or a workspace file modified during the turn after an opaque shell
  command (bounded modification-time scan, so script-written files count too). It previously fired after read-only exploration whose shell pipeline
  counted as an uncheckpointed effect, which triggered an extra review cycle.
  Up to three small produced files (4 KiB total) now ride
  along with the reminder so reconciling them needs no reread, and it asks for a brief final reply.
  Effect-only turns keep the completion fallback (`docs/requirement-verification.md`).
- Offered tool schemas are bare: every parameter keeps its name, type, enum and required status,
  but Dial-owned tools no longer send per-parameter explanations (core tools about 19.6 KB to
  11.6 KB per request). A call whose arguments do not fit gets that tool's full parameter help in
  the error. Core tool descriptions are shorter (`name: purpose`, then only rules the schema cannot
  express). Contract identities ignore descriptions, so recorded sessions still resume.
- Subagents get the same bare schemas and the same full parameter help on argument errors as the
  main agent. Simpler parameter names: `grep` `fixed_string` → `literal` and `max_results` →
  `limit`, `find` `grep_keywords` → `keywords`; the `bash` `async` alias of `background` is
  removed. Sessions recorded with the old names resume (their calls are projected onto the new
  names), and calls that still use an old name are mapped onto the new one.
- The split memory tools (`recall`, `retain`, `memory_update`, `forget`, `memory_history`,
  `memory_import`, and the backend-specific `reflect`/`learn`) are merged into one `memory` tool
  with a required `action` (`recall`, `retain`, `update`, `forget`, `history`, `import`, `reflect`,
  `learn`, depending on the backend), for both provenance and the selectable memory backends. The
  split names are removed. Configured tool selections that name them are migrated to `memory`, and
  recorded sessions that called them resume (each call is projected onto `memory` with its
  action). Sessions recorded with the earlier monolithic `memory` tool are refused on resume. Print
  runs defer `memory`; it stays loadable with `tool_load` (`docs/tools.md`,
  `docs/memory-and-learning.md`, `docs/rpc-and-acp.md`).
- `artifact_read` is merged into `read`: `read` on an `artifact://H` path returns retained lines
  (`:50-60`, `:50+20`, `:50-`, `:7`; default from line 1), `:info` lifecycle records,
  `:annotations` human feedback or `:bytes=O+N` exact base64 bytes. The separate tool is removed,
  so every request carries one fewer schema. Configured tool selections that name `artifact_read`
  drop it, and recorded sessions that called it resume (each call is projected onto the
  equivalent `read` path selector). Reading an `artifact://` path is never pruned from context or
  counted as a duplicate observation (`docs/tools.md`).
- Print runs (`dial -p`, `dial review`) also defer `bg`, `finish`, `check` and `git`; each stays
  loadable with `tool_load`. In native Harbor print runs (94 requests) the model never called any
  of them: `bash` backgrounds long commands itself, a plain answer ends the turn, and the
  completion gate still runs its checks (`docs/agent-loop.md`).
- A successful `write` now reports the line count with its byte count and on-disk SHA-256, and
  says that rereading the file adds nothing (it confirms the write, not that the content is
  correct). Benchmark print runs spent a whole request reading back a file they had just written.
- Print runs no longer pay for tools a request did not ask for. "check the result" (and other
  ordinary words such as find, finish and memory) routes a tool only when it is named as a tool, so
  the `check` deferral holds. `evidence`/`evidence_search` route only for citation intent, not with
  every format tool. Generated tabular transformations favor `eval`, while actual analysis still
  routes `data` in print runs as well as interactive runs. A matched
  workflow benchmark spent requests on `data profile`/`aggregate` before the same `eval`, and on
  `evidence capture` for a plain CSV (`docs/agent-loop.md`).
- `check` with a new `repro` after a change also runs the remaining applicable checks, instead of
  reporting them as lacking a pass and prompting a second plain `check` call.
- The generated-data rule and the `eval` description now say to write the file in the same cell
  that computes it and print only a summary. Benchmark runs printed counts in one cell, then
  retyped them into a second cell that wrote the file. The `eval` description also asks for a
  minimal cell (no banner comments or duplicate asserts) and says its asserts already cover the
  saved bytes and unchanged inputs, so later calls need not re-hash or reread them. The completion
  self-review asks for a few plain closing lines instead of a per-requirement checklist or table.
  Benchmark runs spent about 800-1200 extra output tokens (9-14 s) on these.
- Tests are no longer mandatory. The completion gate discloses edits that have no passing check
  instead of sending a "run the relevant check now" reminder. Only a failure the gate observes
  itself earns one reminder. A successful `eval` cell that asserts its results counts as a passing
  check. The in-context self-review is skipped when a passing check already covers the delivery,
  and it ignores `.tmp` scratch files such as cargo lease files. The system prompt's Prove step no
  longer asks for a rerun once a passing check covers the final edit. The turn report says
  `no recorded checks` / `Checks: none recorded` instead of `no checks` / `none run`.
- Request-efficient guidance combines related inspections and artifact computation/serialization/
  checking, and stops after requirements and owning checks pass without ceremonial rereads or
  version probes. Duplicate-shell feedback now asks for recorded outcomes and a concrete reason
  to rerun, rather than asserting a check is still current from command identity alone.
- Shell pace feedback compares whole commands and execution locations, not shared pipeline heads
  or separators. Different output projections no longer receive false duplicate-work advice;
  filtered output is not represented as recoverable complete producer output.
- Python `eval` tool shorthands accept an argument dictionary as well as existing keyword calls,
  using the same validated controller dispatch. Generated-data guidance gives synchronous Python
  and awaited JavaScript write-callback examples to avoid model-transcribed output handoffs.
- Source/config tool preferences no longer compete with the generated-data single-run rule.
  Foreground shell previews keep 4 KiB each of head and tail, with bounded middle diagnostics
  and explicit omissions; complete artifact capture is unchanged.
- Normal nonminimal offers include supported `eval` only after preparing its mandatory containment
  gate; cached preparation failure also removes retained automatic offers. Passive readiness does
  not spawn a probe. Explicit loads retain control operations; execution still fails closed.
  Repository sessions offer `git` up front. Explicit harness/model selections, small-context
  modes and authorization remain in force.
- Python checks that exit zero while reporting an unawaited coroutine no longer receive passing
  verification or repair credit, including diagnostics retained in clipped-output artifacts.
  Compact testing guidance covers queued work, awaited cancellation cleanup, final file sets and
  the expected caller/environment rather than test-only overrides. Generated-data guidance combines
  computation, writing and assertions without relaxing source-edit boundaries.
- System Bash failures for known Python, pip and Node names can report an executable alternative
  from that command's actual PATH/cwd, using builtin lookup without running the alternative.
  Operator handlers/traps are preserved. Embedded/PowerShell backends are unchanged; Bash 3's
  conservative fallback can omit hints for conditional or complex commands. Compatibility is
  not established by availability; recovery guidance reuses supplied evidence instead of probing again.
- Successful non-check shell work resumes the phase before Recovery. A stale Recovery label no
  longer counts as another failed tool round; actual failures still drive escalation.
- Repeatable `--read-only-dir DIR` grants native read/search access outside the workspace for
  the current launch only. It does not grant writes, persist writable session roots, widen shell
  permissions or bypass private storage and symlink boundaries; filesystem roots are refused.
- Linux x86_64/aarch64 `eval` uses a probed kernel seccomp fence for Python and JavaScript,
  including explicit filesystem-sandbox opt-out. Process creation and process-group/session
  escape are denied while checked runtime threads remain usable. Bubblewrap/proxy setup retains
  its own trusted startup; the final interpreter receives the mandatory fence. Installation
  failures refuse execution, with no uncontained fallback. macOS and Windows contracts remain.
- `find` uses its existing source-preview budget for the top hit plus already discovered
  conventional test/configuration candidates before additional ranked hits. Fresh screened
  excerpts retain their ordinary edit-witness rules; lexical references do not prove ownership.
- Focused `check` receipts now combine selected results with revision-scoped outstanding
  applicable checks, including no-execution calls. Bounded summaries disclose stale, failed and
  unobserved checks without rerunning unselected work or treating an empty scope as verification.
- Shell results flag a command that only prints the model's own notes (comments, literal
  `echo`/`printf`, a `cat <<EOF` heredoc to stdout) with a one-line hint to keep reasoning in
  the reply instead of spending a tool round trip on it.
- Local benchmark workspaces now live under `benchmarks/`, outside Cargo's disposable
  `target/` tree; private artifacts remain excluded from Git and Docker build contexts.
- Harbor pilot reports now attach offline per-request/tool diagnostics, source identities,
  stage timings, official verifier cases and explicit trace-coverage/reconciliation gaps.
  Raw prompts, arguments and output bodies remain in private logs; derived metadata is not
  an anonymized public export. Historical and comparison batches remain separate.
- Reconcile Harbor diagnostics with Dial's final execution ledger, including automatic focused
  checks absent from model-message journals, without double-counting or inventing output bodies.
- Harbor summaries now expose task/agent outcomes, input-checksum compatibility, job/retry layers,
  inference/storage/projection counters and explicit per-measurement coverage, with a readable
  Markdown companion. Per-trial trace reconciliation prevents pooled counts hiding missing latency.
- **Osaurus** is discovered as the `osaurus` provider at `http://127.0.0.1:1337/v1`, its
  OpenAI-compatible API (`OSAURUS_BASE_URL` overrides it). Its models appear in Models next to
  LM Studio, Ollama and llama.cpp.
- A local server that rejects Dial's constrained tool-call retry (its `oneOf` schema over the
  offered tools) no longer ends the turn with "inference failed". The retry is dropped for the
  rest of the turn and an ordinary request is sent instead.
- An OpenAI-compatible local server (Osaurus, MLX servers) is no longer asked llama.cpp's
  `/props`, Ollama's `/api/ps` and LM Studio's `/api/v0/models` before every request. A native
  route that answers 404 is remembered for five minutes per server.
- Osaurus models now get their real context window (from Osaurus's `/api/show`, e.g. 262K for
  Gemma 4) instead of Dial's 32K default. Before, an ordinary turn crossed the 32K budget and
  Dial kept compacting the conversation through the local model, which looked like endless
  "generating" with no answer.
- Picking a model in Models applies it immediately; the confirmation screen after selection is
  gone. Clearing a role assignment still asks for confirmation.
- Built-in tool descriptions are shorter (default tool schemas about 34.9 KB → 31.0 KB; `task`,
  `bg`, `working_state`, `todo`, `grep`, `glob`, `bash`, `find` and `finish`). Parameter shapes and
  contract identities are unchanged.
- A failed shell command whose cause lies outside the checkout (missing headers, packages) can be
  rerun after a successful state-changing shell command such as a package install. Previously the
  failed-operation retry barrier refused it because the checkout tree had not changed. Barriers on
  known missing files and access refusals are unchanged.
- The system prompt now says a successful write/edit result is current (no confirming reread), and
  that a package install failing on missing archives should refresh the index and retry rather
  than force-install or skip dependencies.
- A shell command that fails with "command not found" for an ordinary program now gets a short
  hint to check all alternatives in one `command -v` call, instead of probing one at a time.
- The built-in system prompt is plainer and shorter (full policy about 15.3 KB → 12.6 KB,
  compact about 9.0 KB → 8.3 KB). It drops the RFC 2119 preamble and blanket MUST wording,
  reserving NEVER for hard safety and honesty limits. Each rule now appears once, batching and
  todo pairing state their reason, and lines that suppressed progress narration are gone. Testing,
  reporting, monitoring and delegation sections are rewritten. A new rule says which guidance wins
  a conflict (user, then operator, then project guidance such as AGENTS.md and skills, none
  widening permissions). The data, document and media rule is included only when such a tool is
  offered. Approval, sandbox, trust and verification-honesty contracts are unchanged.

### Reliability corrections

- Context-overflow fallback no longer expands an already compact deferred-tool inventory into
  longer capability previews. It retains exact tool names and normal local-model hints outside
  overflow, without replacing operator prompt templates or narrowing discovery.
- Runtime containment compares canonical workspace and executable paths, so symlinked
  workspace ancestors cannot disguise a workspace-planted eval interpreter. Search scope
  checks stop at authorized read roots: OS aliases above a root no longer cause false
  refusals, while symlink scopes and escapes remain blocked.
- Shell results no longer repeat the launch receipt line, and omit the `[complete output: …]`
  link when the whole output is already inline; launch facts and the artifact stay in the
  structured execution record. A clean first failure (known effects, no committed paths,
  complete capture, correct-then-retry) gets a one-line recovery note instead of the full
  state block; repeats and uncertain cases keep it. Final reports are asked to stay terse.
- `apt-get`/`apt` install, update, upgrade and remove output is filtered like other package
  installs: per-package fetch/unpack/setup progress is dropped, while the install summary and
  every diagnostic line stay and the complete output remains in the artifact. A `2>&1` stream
  merge no longer stops a compound command from selecting its output filter.
- Shell hints are quieter: the `| head`/`| tail` trim hint no longer fires for selections of
  five lines or fewer (`gcc --version | head -1`), and `read`/`grep`/`glob` hints are withheld
  when the command names an absolute path outside the workspace, where those tools would refuse.
- Keep generated Python syntax checks from writing standard-library bytecode during cold imports,
  preventing self-induced runtime-freshness failures without executing the checked source or
  weakening identity checks. Report unavailable verification evidence as unverified, with the
  input-capture stage/cause rather than a code-failure label.
- Preserve requested targets and acceptance conditions through diagnostic workarounds, and
  keep routine completion reports concise without hiding checks, blockers or coverage gaps.
- Reconcile requested artifact layouts and derived values before completion, including small
  changes lacking observed declared requirement coverage. Reuse the permitted coach, or one
  instruction-bounded in-context self-review without remote disclosure; neither certifies correctness.
  Piggyback its compact reminder on an already-needed request after an effectful tool round,
  preserving the completion fallback without routinely adding a review-only inference.
- Distinguish hand-authored source edits from generated artifacts in full and compact tool guidance:
  permitted generators may compute and serialize requested outputs directly, without transcription
  or any expansion of path access, approvals or source-edit authority.
- Avoid reissuing a still-visible sole user request after each tool round, while preserving
  correction/steering precedence and request restoration after compaction. Expire stale
  duplicate-shell recovery feedback when its Git source-tree identity changes, without
  relaxing permissions, verification requirements or unchanged-source retry barriers.
- Cut per-request overhead seen in Harbor pilots: a first ordinary shell exit gets a one-line
  recovery note instead of the full recovery block (repeats, uncertain effects, commits and
  partial capture keep it), the retry-barrier note is shorter, and incidental task wording
  ("each row should report", "source from Debian packages") no longer offers `document`,
  `evidence`, `evidence_search` or `dep_source` schemas. A rerun after a possibly writing
  command (`apt-get update && apt-get install …`), or a new loop sharing only `done`, is no
  longer called "already ran". Lean workflow guidance now asks to regenerate stale outputs,
  check delivered artifacts against every requirement and prefer platform package tooling.
- Local model assistance (`assistance.enabled`) now defaults off: the syntax guard, related-test
  selection and learned-experience recall stay inactive unless it is turned on in
  `/improve settings` or config (`docs/memory-and-learning.md`). Lean local profiles are unchanged.
- Exclude durable undo/checkpoint links from canonical inference and training messages while
  retaining them in session storage. Accepted request snapshots can be harvested without
  weakening strict message validation or losing earlier conversation context.
- Enforce benchmark RPC case deadlines before dispatch and before accepting queued replies;
  preserve operation/request-ID diagnostics without exposing request parameters.
- Point review-revert recovery to `/undo files`, keeping bare `/undo` conversation-rewind
  safety checks intact. Exercise refusal and file-only recovery in the real-terminal fixture.
- Clear inline terminal rows without a display-wide erase, preventing tmux's default
  `scroll-on-clear` behavior from copying a live streaming viewport into scrollback twice.
- Align delegation integration fixtures with the existing planner-agent-to-coach model routing.
- Select the actual binary target for related Rust tests when library and binary roots share
  a source directory. Parse top-level external module declarations, exclude path-remapped
  declarations from conventional ownership, and report unowned modules as coverage gaps.
- Interpolate missing-witness recovery paths and retain refreshed-read retry guidance in
  targeted edit refusals without weakening witness validation.

### Bounded duplicate-read output

- Use the same compact, size-checked pointer for identical reads and covered source ranges.
  Compare model-visible sizes after file-handle projection and omit redundant file labels on pointers.
  Keep tiny successful read results inline instead of expanding them into duplicate coaching;
  preserve raw evidence, freshness checks, duplicate accounting and retry barriers.

### Release preparation

- Separate metadata preparation from explicit CI-gated tagging; preparation no longer builds,
  stages, commits or publishes. Add `make release-check` to report cheap metadata, packaging,
  shell and tooling failures together before compilation. Gate CI builds and release signing
  readiness early, retain exact-commit publication checks, and preserve failed release build caches.
- Remove accidental source backup copies, exclude patch/editor recovery files from Git and
  container build contexts, and replace temporary release-preparation status notes with durable
  platform, verification and maintainer guidance.
- Ignore non-directory matches when expanding Cargo workspace members in the no-build release
  gate, while still refusing matched crate directories with missing or invalid manifests.
- Compile Unix-only weights-test helpers only where their owning tests run, keeping Windows
  Clippy's warnings-as-errors gate intact without suppressions or dropping portable tests.
- Reduce push/PR Linux feature compilation from 32 combinations to eight representative
  selections, sharing the same compile job with weekly and manually triggered exhaustive
  coverage. Limit feature-job concurrency while preserving all other platform/release gates.
- Scope Windows contract filters to their owning crates and preserve their build cache after
  failures. Stage the already-built Unix CI executable for smoke checks instead of rebuilding
  it with `cargo install`; keep artifact and recovery checks intact.
- Check migrated-record privacy with native owner-only permissions on Windows and Unix. Fix
  real-terminal fixtures to use the visible session-tree command and the configured interrupt,
  retaining draft, branch-history, file-safety and partial-write cancellation assertions.

### Shorter turn reports and final answers

- The end-of-turn report is shorter: its collapsed line names the check state (`checks passed`,
  `checks failed`, `checks stale`, `checks unverified`) instead of `checks current`, and the expanded
  view omits empty sections and drops the fixed undo/resume/timing boilerplate.
- The system prompt's delivery rules are shorter and ask for a few-line final answer (outcome,
  checks, gaps) without chronology, headings or a restated plan, reducing per-request prompt tokens.
- Test and build commands (`cargo test`/`clippy`/`check`, `make test-*`, `pytest`, `jest`/`vitest`,
  `go test`, `tsc`, `npm run build`, …) render as a compact **Test**/**Build** card: pass/fail/ignored
  or error/warning counts in the header, then only the failing tests or the first errors with their
  locations. A clean pass is one row; the expand key shows the full log. Unrecognized or unattributed
  failures keep the ordinary output card.
- A fully passing test run (`cargo test`/`nextest`, `pytest`, `jest`/`vitest`, `go test`) with no
  warning or other diagnostic now reaches the model as one `test result: ok. N passed; 0 failed; …`
  line instead of its filtered log, saving context tokens; the complete output stays in its artifact.
  Runs with a failure, warning or error keep the existing line filter and failure digest.
- A failing test run's digest now names each failing test with its panic or assertion detail
  (`cargo test`/`nextest`, `pytest`, `go test`, `jest`/`vitest`), so the model rarely needs to read
  the output artifact. The digest is skipped only when every line is already visible near the top.
- Edit results no longer repeat the changed lines as a second diff preview when the numbered excerpt
  was only row-truncated, and the "removed lines" report is skipped for whole-block rewrites.
- The saved codebase brief is capped to six rows, and common words no longer match unrelated topics.
- Search and glob footers are shorter: a complete walk prints `walk complete` plus only the
  non-default flags, and the `[page:]` line appears only when there is a next page. The `| head`
  hint and the auto-background notice are shorter.
- `bash` with an explicit `timeout` longer than `[shell] auto_background_secs` now stays in the
  foreground until that timeout, so the result returns in the same call instead of needing a
  `bg wait`; a command still running then moves to `bg` rather than being killed.
- The latest-request reminder is no longer re-sent at every tool boundary while that request is
  still visible in history; it returns after compaction removes it. Steering keeps its reminder.
- The prompt asks the model to start large files with a `:outline` read.
- Removed two noisy notices: the `Background` note when a job starts or a foreground command is
  moved to the background (the launching card already shows it), and the one-time Claude
  subscription compatibility notice.

### Bounded discovery and evidence reuse

- Prefer one conventionally named test in opt-in glob previews without increasing the existing
  three-file, forty-line or 6 KiB limits, changing sorted path pages, or adding prompt/schema text.
- Reuse still-visible complete source rows from successful edits and discovery previews when a
  fresh read returns the same snapshot and range. Keep raw evidence, freshness checks, missing-line
  recovery and verification gates intact; compact range pointers only when smaller than the source.

### Centralized configuration and session controls

- Regroup Settings by purpose with horizontal category tabs and a stable scope/search header,
  explicit F4 Appearance preview instead of expanding samples while browsing, named scope, effective-source
  explanations, goal synonyms, Changed-only filtering and confirmed exact bulk override removal.
  Preserve canonical validation, stale-review checks, credential masking and embedding-pair review.
- Add safe named setup capture and an outcome-oriented local-model checklist using existing
  explicitly reviewed installers, model selection and provider tests. Show known prerequisite
  readiness beside memory/voice controls without inventing running-service or hardware health.
- Separate active versus selected model tuning and review assignment effects, including actual
  project clears. Record main and worker model-route reasons without reconstructing historical
  decisions from current defaults. Add typed masked collection creation/editing with Advanced TOML
  retained, and a Memory landing page with direct role-picker detours and retained return navigation.
- Add a rebindable F10 session-control doorway and compact composer controls; distinguish active
  facts from saved defaults awaiting adoption. Group Context/history settings with recorded limits.
- Retain linked-panel navigation while refreshing configuration values, keep downloads owned by
  the session rather than a browser view, and expose existing worker inspection/recovery owners
  through Activity. Add optional grouped action/settings/session/help palette search.
- Make role Headers and reasoning/inheritance discoverable in details, retain permanent named
  scope in Models/Providers/tuning, and offer per-notice preference destinations without marking
  notifications read. Retain typed historical download failure evidence for Attention inspection.
- Add read-only modal Attention inspection without answering the pending approval/question;
  pause timed question deadlines during inspection. Let small-terminal Appearance switch between
  its retained editor and a scrollable, unsaved representative preview.
- Track the forty-item scope and remaining acceptance evidence in
  [the control-surface ledger](docs/control-surface-acceptance.md); sample rendering and local
  tests do not certify live services or complete interactive-terminal behavior.

### Model role consolidation

- Remove separate planner, grounding and image-embedding role rows without removing their features.
  Plan mode and planner agents use coach/main or their explicit launch routes; vision tools retain
  explicit models in `vision.grounding` and `vision.image_embedding`, including setup support.
- Consolidate judge into `decision` for typed judgments through chat models or Laya. Store Laya
  checkpoints in `laya.checkpoint`, separately from the selected decision backend. Migrate former
  role assignments, references and fallback-chain keys, preserving explicit destination settings.

### Harness effectiveness and recovery

- Make fault witnessing opt-in and limit it to explicitly declared behavioral commands, not
  automatically discovered related suites. Permit one attempt per user turn with a 60-second
  command cap, remove per-suite notices, and keep comparisons diagnostic: passing without the
  edits neither invalidates normal verification nor demands more tests. Normal verification,
  registered fail-then-pass reproductions and edit bisection retain their existing behavior.
- Cross-agent reports add failure-inclusive time/tokens per verified success, nearest-rank p95
  latency, and explicit installed/controlled setup declarations. Unknown usage stays unknown;
  configuration notes do not certify matched setups or establish a live-model quality win.
- Add opt-in private cross-agent session traces (`--capture-traces`) with bounded isolated-home
  lookup, per-turn availability and separate export timing, retaining native calls/results for
  diagnosing repeated interactions without changing independent outcome scores.
- Target verification guidance at the changed entry point instead of unrelated suites, while
  retaining broader checks for affected interfaces, uncertainty, requests and required gates.
- Clarify that unchanged rereads succeeded and can reuse visible source; distinguish passing
  post-fix checks from missing pre-fix reproduction without changing evidence credit or gates.
- Recommend opt-in source previews only for code inspection when `glob` is offered, and compress
  equivalent policy prose to meet the unchanged 9,000-byte compact-prompt budget.
- Remove the duplicate callable-tool name inventory from efficiency-mode built-in environment
  metadata; retain all schemas, deferred discovery, operator-owned prompts and verification gates.
- Attribute request-prefix serialization/hash preparation in microseconds through the existing
  request journal and operation ledger, without caching away hook-driven history changes.
- Release repeated directory-read recovery feedback when the existing visible listing changes,
  including nested additions/removals, without treating directory hashes as edit witnesses.
- Show worker settings revisions and queued/applied/failed receipts in the inspector, keeping
  requested models separate from the active model.
- Identify extension/tool/command registration errors with SDK version and ownership context;
  keep rejected registrations atomic and permit corrected same-name installation.

### Discovery source previews

- Add opt-in `glob` source previews (`preview=true`) using the existing confined, secret-screened
  navigation reader. Returned rows can support edits without a separate read; ordinary path listings,
  pagination and verification requirements are unchanged. Historical tool contracts remain compatible.

### Highlights

- **Everyday workflow:** a simpler command surface, model/settings discovery, recent sessions,
  compact turn reports and clearer steer-versus-queue choices. Existing command aliases remain available.
- **Safer recovery:** tighter credential bindings, session-switch permission boundaries, durable undo
  and explicit uncertainty when remote writes or worker integration cannot be confirmed.
- **More dependable execution:** bounded streaming, discovery and background processing; verification
  failures remain visible rather than becoming successful completion claims.
- **Local model tools:** optional inspection and evaluation-gated weight editing, with user-controlled
  promotion. These capabilities do not establish a general model-quality improvement.
- **Cleaner source distribution:** remove obsolete reports, clarify documentation and benchmark
  entry points, and keep local state out of release inputs.

The detailed changes below retain compatibility notes, measurement limitations and technical context.
Historical release sections remain unchanged.

### Repository hygiene

- Remove historical audit/review reports and generated benchmark output from the release source
  scaffold. Keep benchmark fixtures, runtime assets, release tooling and unfinished plans;
  exclude disposable reports, experiments and local tooling from Git or Docker build contexts.
  Release readiness remains subject to the checklist in `docs/release-and-install.md`.
- Point the root README at the grouped documentation index and add examples/benchmark navigation
  without moving consumed fixtures. Share packaging, installer and build-check Make targets between
  CI and preflight; `make preflight-worktree` checks uncommitted work without creating a commit.
- Pin portable CI tooling transitively with a generated hashed lock and pin nixpkgs to an immutable
  commit. Native Nix locking/builds, hosted protection configuration and release signing remain
  explicit acceptance gaps; no new live-model quality or performance improvement is claimed.

### Audit hardening: credentials, sessions and request fidelity

- Bind stored MCP OAuth grants to the exact effective resource URL; require sign-in again for
  missing or changed bindings. MCP-discovered credential endpoints and refresh URLs require
  HTTPS except genuine loopback HTTP (`docs/extensibility.md`).
- Gate implicit ACP session activation before teardown and prepare incoming session directory,
  checkpoint and Cargo bindings before publishing it. Outgoing directory and sensitive grants
  do not carry over (`docs/directory-access.md`, `docs/rpc-and-acp.md`).
- Preserve configured endpoints and URL templates for cross-provider fallback/promotion; apply
  role thinking even when an auxiliary request reuses the main backend (`docs/model-routing.md`).
- Protect Cargo cache adoption/pruning with session leases and held native/cross-target profile
  locks; conservatively rescan scheduled watches after structural directory events
  (`docs/shell.md`, `docs/extensibility.md`).
- Preserve incomplete/refused native batch output and reasons instead of reporting success;
  reject new paid batches whose conservative output envelope exceeds bounded collection capacity
  before upload. Legacy saved jobs remain readable (`docs/provider-batches.md`).

### Simpler terminal UX

- Commands: `/new`, `/sessions`, `/undo`, `/review` and `/help` absorb overlapping commands; `/clear`,
  `/resume`, `/palette`, `/commands`, `/tree`, `/branch`, `/rollback` and `/review-file` still work but
  are hidden from menus. New subactions: `/help commands`, `/undo files`, `/review files`,
  `/sessions this|branch|label|fork`; `Ctrl+T` in `/sessions` opens the current session tree.
- Bare `/review` offers AI review or keep/revert files; bare `/btw` opens a side-thread picker;
  `/todo` has Plan and Progress tabs.
- The busy chooser offers **Steer** or **After this turn**; `r` hard-redirects, `w` (or `/worker <message>`)
  starts an independent worker.
- Keys: work-panel tab defaults to `Ctrl+X` (`Alt+W`, `F12` kept); `/models` filter, sort and header
  editor move to `Shift+F2`/`Shift+F3`/`Shift+F8`; hints show one primary shortcut; Esc closes, Ctrl+C
  stops (Esc no longer cancels compute waits); Enter runs a slash suggestion only after you navigate to it;
  `Alt+S`/`F11` expands the adaptive status line.
- Home shows recent sessions inline and a dismissible first-run tour; turn reports are one compact line
  with a next-step hint (`Ctrl+O` expands); new [Everyday Dial](docs/everyday.md) guide.
- Plain approval labels (Ask first, Edit freely, Full auto, Read-only; config values unchanged), settings
  grouped under Common/Model/Safety/Appearance/Keys/Advanced, a plan card at 60–89 columns, and a single
  progress row.
- One shared command registry holds descriptions, aliases, categories and turn scheduling. `/help <command>` shows the matching `dial …` CLI command, and commands that need Git or a session stay
  listed but dimmed with the reason.
- Settings show where each value comes from (default, global, project, environment, CLI);
  `/set <key> [value] [--project]` shows or saves a validated value. Shortcut overrides live in
  `config.toml [keys]`, with `keybindings.toml` kept as a per-binding fallback.
- `/accounts` lists every saved login without credentials; small auth, state and cache records are
  copied lazily into `auth/`, `state/` and `cache/`, keeping the originals as fallback.
- Panels share `?` key help; `/inbox` collects session notifications with unread status; `/doctor`
  lists diagnostics and reviews a fix before applying it.
- New hubs `/mode`, `/dirs`, `/collab`, `/learn`, `/share`; tabbed `/git` (Status/Diff/Commit/Log)
  and `/activity` (Workers/Processes/Compute/Schedule/Queue); `/extensions` gains Tool groups and
  Hooks tabs; bare `/stats` opens Usage/cost, Tokens, Sessions and Tools tabs. Older spellings
  still run ([Commands and help](docs/terminal-commands.md#hubs-and-panels)).
- Docs have a three-tier [index](docs/README.md) and focused terminal topic pages; `/help <topic>`
  points to them.

### Discovery efficiency and request diagnostics

- Record each foreground request's batching/one-call policy and reasons in workflow events and
  session request-policy history; `/reliability` exposes the active constraint.
- Reuse empty-search memory to offer one policy-aware declaration-read correction after distinct
  unsuccessful probes against one file. Intentional absence checks remain valid; ambiguous shell
  scripts are not guessed. Remove policy-blind batching advice from shell trimming hints.
- Add a tuple-registry discovery regression evaluation with independent documentation, settings
  and keybinding evidence, batch and one-call scenarios, and offline trace/round-trip grading.
  See `docs/agent-loop.md`; live-model performance improvement requires a separate measurement.

### Recovery, permission scope and source fidelity

- Strict worker contracts retain controller-owned integration uncertainty instead of allowing
  retries after incomplete rollback. Nonisolated advisory contracts are rejected before durable
  intent, and dependency authority is revalidated inside promotion before a candidate can land
  (`docs/subagents.md`).
- `/undo` selects durable conversation-linked checkpoints, including read-only turns, instead of
  counting file-changing turns. Partial restoration reports warnings and keeps the conversation;
  durable restoration progress permits an inspected retry. Branch gates run before restoration.
  Standalone `/rollback` keeps its file-changing-turn semantics (`docs/tools.md`).
- ACP editor writes distinguish definite pre-delivery refusal from unconfirmed completion,
  retain request identity and unknown effects, and require acknowledgement followed by a fresh
  read before retrying an uncertain write on the same connection (`docs/rpc-and-acp.md`).
- Browser clipboard access uses a disposable, script-free controller context with only the
  requested permission, never grants clipboard access to the page, and revokes/closes the context
  on exit. SSH writes use an exclusively created private sibling staging directory rather than a
  predictable symlink-following temporary file (`docs/execution-and-web.md`, `docs/ssh.md`).
- Alternate Markdown reports the actual final resource URL and its relationship to the original
  page. Optional HTML discovery shares a deadline, request and aggregate download budget, with
  bounded deduplicated candidates (`docs/execution-and-web.md`).

### Bounded execution and discovery

- Model streaming uses a byte-bounded delivery queue with backpressure, discards cancelled
  payloads, and releases blocked producers before joining; terminal replies remain separately owned.
- Model discovery coalesces superseded refreshes, bounds optional Ollama capability enrichment,
  follows bounded Gemini/Anthropic pagination without caching partial listings, and shares immutable
  parsed-cache snapshots for targeted metadata lookups (`docs/provider-catalog.md`).
- MCP lifecycle notifications coalesce in bounded storage; stale catalogs can retry validation
  with cancellation and cooldown while old definitions remain refused. Startup and refresh share
  bounded tool listing, and supporting streamable-HTTP servers receive bounded SSE replay cursors
  on reconnect (`docs/extensibility.md`).
- Failure in either parallel split-summary fold cancels only its sibling inference and joins both
  folds, retaining user-stop and fallback behavior (`docs/agent-loop.md`).
- In-process shell results distinguish stopped, abandoned and uncertain descendant cleanup;
  discovery shares a deadline/output budget. Readiness observes new output with explicit loss and
  observation-limit diagnostics while preserving bounded contiguous regex input (`docs/shell.md`,
  `docs/execution-and-web.md`).
- Configuration rejects malformed hook overlays and validates standalone global settings before
  saves/previews. Grep reuses anchored traversal prefixes and reports the actual continuation cap;
  directory attachments bound discovery and report errors/interruption (`docs/configuration.md`,
  `docs/tools.md`).
- Scheduler launch failures retain pending triggers with capped retry backoff; filesystem events
  use bounded coalescing with conservative overflow rescans, and content fingerprints detect
  same-size edits with restored timestamps (`docs/extensibility.md`).
- Failed stream-journal copies settle the writer and clean up their own destination, including
  snapshot refusal; cleanup failure preserves both diagnostics and uncertainty.

### Session recovery and search

- Session moves settle copied journals and transfer-ledger state with the workspace switch, and
  report uncertain publication or cleanup without claiming rollback.
- Workspace-root header replacement syncs the parent directory on Unix and retains the replacement
  writer and roots when a post-rename durability acknowledgement fails.
- Interactive history search runs index maintenance and SQLite waits on a background worker,
  coalesces pending queries, and discards superseded or previous-session/workspace results.
- The full-text search index detects in-place journal rewrites, including changed prefixes before
  appended content, and rebuilds affected messages transactionally (`docs/terminal-interface.md`).
  No measured search-latency improvement or power-loss test result is claimed.

### Request execution and fidelity

- Immediate credential rotation, OAuth refresh and reasoning-parameter recovery now honor the
  same per-error-class attempt budget as provider retries, so rotation cannot bypass a ready
  fallback's short retry limit. Ordinary no-fallback retry limits are unchanged.
- The experimental turn optimizer rejects drafts that omit explicit verbatim code/quoted spans,
  path-like tokens, references or numeric tokens before review or main inference. Rejection
  retains fail-closed delivery; semantic equivalence and negation still require human review.
  No live-model quality improvement is claimed (`docs/agent-loop.md`).
- Named tool-concurrency policy preserves existing valid worker/read limits (1..=64) and the
  dependency-wave ceiling (32), without new settings or wider mutation concurrency.
- Request-prefix tracking reuses request-local serialization capacity and stores fixed-size
  hashes, without retaining message text or caching potentially stale projected fingerprints.
  A matched offline 4.7 MB debug-build microbenchmark showed no meaningful latency improvement
  (median approximately 82 ms before and after); provider latency and model outcomes are unmeasured.

### Added

- Opt-in named task contracts persist bounded workflow intent and dependency bindings, require
  current controller-observed acceptance before successful completion, and recover without
  replaying workers or trusting saved verdicts (`docs/subagents.md`). Ordinary tasks are unchanged.
- A compact work panel above the composer on terminals 90 or more columns wide: one rounded card,
  at most 100 columns wide and as tall as its content, with the plan's steps and the `plan`,
  `evidence` and `approvals` tabs (`Ctrl+F`; `Alt+W` and `F12` remain aliases; `app.work.tab`).
  The launch input is a rounded box, the default status line leads with a colored approval dot
  (`● ask`), in-progress steps use the warning color, and active tabs are drawn as filled pills
  (`docs/terminal-interface.md`).
- Delegated results distinguish candidate completion from controller acceptance in synchronous and
  live task metadata. Built-in handoffs ask for observable criteria, configured checks when
  available and explicit uncovered requirements (`docs/subagents.md`).
- `/todo progress` exposes persisted deliverable claims alongside current linked-check status,
  acceptance, unverified references and worker outcomes. Existing input witnesses are revalidated
  when opened idle; busy views report unavailable rather than stale-as-current evidence
  (`docs/terminal-interface.md`).
- Explicit improvement cycles retain bounded, deduplicated recurring-failure lesson proposals with
  trajectory references, displayed in `/improve status` for review. Proposals never automatically
  activate rules or write project instructions, and require no extra inference (`docs/improvement.md`).
- Per-role thinking levels: `model_roles.<role>.thinking` (`off`, `minimal`..`max`) applies to
  every request of that role, including subagents. Set it with `/effort <role> <level>` and clear
  it with `/effort <role> default` (`docs/model-routing.md`).
- The stats ledger records each request's time to first streamed output (`first_output_ms`) and
  requested reasoning effort (`effort`) (`docs/llm-transport.md`).
- The stats ledger's `requests.changed_part` names the request section (`system`, `tools`,
  `messages`, ...) where a `prompt_changed` request first differed from the previous one, so
  prompt-cache breaks can be attributed (`docs/llm-transport.md`).
- Read-only weight and activation inspection for Dial-owned local MLX models (`docs/improvement.md`).
  `dial weights map|stats|activations|trace` and `/weights` report per-layer parameter counts,
  weight norms, activation contrast for matched response pairs, and answer-loss sensitivity to
  skipping each layer or removing each attention head. `/weights open` serves a 127.0.0.1
  dashboard with heatmaps and a head grid, and `/improve` gains a Weights tab. The approval-gated
  `model_weights` agent tool (off unless listed in `integrations`) runs the same operations. Model
  files are never written; GGUF and hosted models are refused.
- `model_weights` `edit` accepts `method = "scale"` (`dial weights edit --changes FILE`): the model
  names exact tensors, factors and optional rows or columns, so it can edit weights directly
  instead of through a measured direction. The copy, evaluation gate and user-only promotion are
  unchanged.
- Weight edits are easier to get right. `attribute` ranks attention heads and MLP neurons by estimated
  support for given answers (optionally against `wanted` answers), `try` scores an edit in memory at
  several strengths with neutral-answer drift and writes no files, scale changes can name a layer's
  `heads` or `neurons`, selectors are validated against tensor shapes, worker contract errors reach
  the caller instead of being withheld, quantized edits whose requantization error exceeds half the edit
  are refused unless `allow_noisy`, and `status` lists earlier edits with their parameters.
- `/weights improve GOAL` (or a plain request, with `model_weights` enabled) has the model run the
  whole weight-edit loop for a goal in your words; approvals and user-only promotion are unchanged.
  It edits the current model's weights but can be driven by another model: a picker over the
  configured chat models, or `/weights improve --with MODEL GOAL`, for that request only.
  `attribute` gained `focus: repeats`, `neutral` answers (components generally important rank low),
  per-component `agreement`, neuron promote/suppress tokens and head induction attention.
- `dial weights analyze` probes the local model with built-in text and records what its parts do:
  layer importance, attention-head roles (induction, previous-token, attention sink) and the
  busiest MLP neurons with the tokens they promote. `dial weights improve GOAL` starts a session
  with the goal and the weight-editing playbook and enables `model_weights` for it; the playbook now
  runs `analyze` first. Approvals and user-only promotion are unchanged.
- `dial weights`, `/weights` and `model_weights` no longer fail with "improvement stopped by operator"
  when background improvement was stopped for the model: that switch pauses automatic work, not
  weight inspection you ask for.
- `[weights] model` names the local MLX model that weight inspection and edits act on, so a hosted
  frontier main model can drive `model_weights` edits to a different local model. Promotion and
  revert then change that setting, not the main model.
- Evaluation-gated weight edits for Dial-owned local MLX models (`docs/improvement.md`), following
  the "Sparks of Weight-Space Programming" reasoning-loop fix. `dial weights experiment` sets a
  forward-pass budget, which `generate` (token-limit hits, repetition and response checks) and
  `direction` (per-layer unwanted-vs-wanted MLP direction) are charged against. `edit` writes a new
  hard-linked model copy with that direction projected out of chosen layers' `down_proj` columns,
  reporting requantization error on quantized models. `evaluate` compares base and edit on
  held-out cases the experiment never saw (sign test), and `promote`/`revert` switch the
  project's model only to a copy that passed. `/weights` and the `model_weights` tool gain the
  same operations; the tool cannot promote or revert.
- `dial weights` grew into a fuller workflow (`docs/improvement.md`). Qwen3.5/3.6 hybrid
  mixture-of-experts models are supported: `analyze` classifies gated full-attention heads and
  reports expert routing and linear-attention output, `attribute` ranks routed and shared experts,
  and scale changes may select `experts` or `shared_expert`. Every run is kept with a `run_id`
  (`history`, `show`, `compare` of two `analyze` runs, `prune`) and linked from its experiment.
  Evaluations keep per-case rows per edit and refuse edits that raise loss on general probe text by
  more than 5%. New edits: steering bundles folded into weights (`edit --bundle`) and `combine` of
  2–4 edits. `cases --session` builds cases from a past session, `next` suggests the next step,
  `improve` accepts presets (`loops`, `concise`, `rambling`, `format`), and the dashboard shows
  edits, evaluations, dose curves, rankings, head grid, routing, experiments and recent runs.

### Fixed

- Weights jobs explicitly release their project lock when the operation ends, including error
  returns, so a descriptor inherited during concurrent process spawning cannot leave a completed
  job appearing active. Live jobs and ledger changes remain mutually exclusive (`docs/improvement.md`).
- Skill tool cards show the bundled reference-file path as well as the skill name, distinguishing
  chapter reads from repeated core-skill loads (`docs/terminal-interface.md`).
- Local subagents now share the parent's generation-silence watchdog and bounded same-request
  recovery, rather than waiting without it. Remote stalls are handled only by transport retries,
  avoiding a competing watchdog that could cancel recovery (`docs/llm-transport.md`, `docs/subagents.md`).
- `check` rejects an empty named selection instead of reporting verification success and a
  matched pass prediction when no checks ran. Explicit reproduction registration still runs
  its initial attempt (`docs/agent-loop.md`).
- Automatic verification repair stops early when the same confirmed diagnosis recurs without
  changed declared inputs; no-op/reverted edits cannot reset that bound when complete input
  contracts are available. Undeclared checks retain an effect-revision fallback. Failed checks
  and infrastructure blockers remain visible (`docs/agent-loop.md`).
- Streaming answers reuse cached markdown rows when validating stable text for scrollback, avoiding
  repeated full-prefix parsing while retaining exact timestamp and styled-row checks
  (`docs/tui-rendering.md`).
- Rejected `check` selections no longer register or replace reproductions and erase their prior
  failure evidence. `repro` with `failed_only` is refused before registration, with instructions
  to register/run first and rerun afterwards (`docs/agent-loop.md`).
- Anthropic prompt-cache misses after a new user turn: tools routed in by an earlier request of
  the session stay offered, so the tool list in the cached prefix no longer shrinks and rewrites
  the cache when the next message matches different tools.
- The terminal stays responsive while the main agent waits on subagents, side questions or
  background work: those waits now hand the UI a heartbeat every 80 ms instead of every 250 ms.
- `dial weights analyze` no longer fails with "subprocess failed (exit status: 1)" on models whose
  forward pass reads attention attributes, such as mlx-vlm Qwen3.5/3.6: the attention recorder now
  forwards attribute reads to the module it wraps.
- Tools that automatic routing offers for one turn stay offered on later turns (bounded, oldest
  dropped first), so the system prompt and tool array no longer change between turns and a
  provider's prompt cache, history included, is no longer invalidated by a routed turn
  (`docs/agent-loop.md`).
- Compaction no longer fails with an error when there is history but nothing can shrink it:
  manual and RPC compaction report an unchanged result, summaries are not requested for under 512
  tokens of replaceable history, Snapcompact is skipped for models without image-token pricing
  (it was billed at one token per pixel, inflating a few short turns to about 185k tokens), and a
  failed automatic attempt is not rerun at the start of every new turn. The `continued-session`
  efficiency benchmark now has enough earlier history for its forced compaction to shrink.
- Background job output no longer splits a multi-byte character across two reads.
- A background job that fails shows a digest of its first error lines when its earliest output
  has scrolled out of the capped read (`docs/shell.md`).
- Child workers get the same repeated-call and call-cycle redirect as the main loop, and the
  `repeated_calls` workflow metric now also counts unchanged re-reads and loop-guard short circuits.

### Changed

- Shorten shared full/compact prompt policy while preserving tool, trust, approval and verification
  contracts. The owning rendered fixture measures policy bytes **12,805 → 9,528** (full) and
  **8,535 → 6,245** (compact); lean/one-call and total message-text sizes are documented in
  [agent-loop.md](docs/agent-loop.md). These are byte measurements, not live-model outcomes:
  effects on correctness, requests, tokens and elapsed time remain unmeasured.
- Artifact generators may serialize and verify their delivered output in the same invocation,
  avoiding redundant check/readback calls without bypassing configured verification or approvals.
- The Git tool exposes bounded, read-only HEAD reflog inspection so lost-work recovery can
  identify recent abandoned commits without guessing from unrelated dangling history.
- The shell output minimizer also filters outputs longer than the inline head-and-tail view, using
  the complete copy in the output artifact, and recognises `cd DIR && <command>` sequences,
  `pip`/`uv` installs and `jest`/`vitest` runs (`docs/shell.md`).
- A new session takes over the most recently used Cargo target directory idle for 30 minutes, so
  its first build is incremental, and directories unused for seven days are deleted in the
  background; directories locked by a running Cargo build are left alone (`docs/shell.md`).
- The single-task `acceptance_checks` description of the `task` tool no longer repeats the batch
  description, trimming every request's tool schemas.
- Unhinted provider retry backoff doubles up to 60 seconds per attempt instead of up to
  `retry.max_delay_secs`; server hints and quota waits keep the configured bound
  (`docs/llm-transport.md`).

## [0.2.11] - 2026-11-03

### Security

- Refuse unquoted shell expansion in inspection exemptions, native writes into Git metadata,
  and host Git reads with executable filters or text-conversion drivers. Git history inspection
  cannot invoke repository-configured signature verifiers. Remote SSH wrappers no longer depend
  on the login shell's path-quoting grammar.
- Authenticate collaboration hosts and writable guest actions without transmitting the write
  token. Protocol 1004 requires newly generated links and updated clients (`docs/collab.md`).
- Restrict text-recovered tool calls to offered tools on local/private endpoints and require
  one-shot human approval throughout parent and worker execution. Saved grants, speculative
  reads and batch shortcuts cannot authorize recovered calls (`docs/llm-transport.md`).
- Allowlist inherited child environments, redact secret debug output, zeroize tokens, and
  warn about the account-policy risk of Anthropic subscription client identity. Existing
  subscription sign-in remains available without an additional opt-in.
- The release signing job also removes its private-key file in an `if: always()` step, so the
  key is shredded even when the signing step is killed before its exit trap runs. The publish
  job checks every artifact against `SHA256SUMS` and the signature against the public key before
  creating the release (`docs/release-and-install.md`).

### Fixed

- Local image generation no longer times out before slow diffusion models finish: `image.timeout_secs` now defaults to 900 (was 180; MLX-Serve's MOSS-Image takes about five minutes per 1024x1024 image, and Dial hung up first, so the server cancelled the job). A timeout error now names the limit and the setting to raise, and a transport timeout caused by that limit is reported as such instead of a bare transport error.
- `scripts/release.sh` and the release workflow's CI gate list every failed job of the latest `CI` run (with links) when they refuse to release, instead of only reporting that no successful run exists.
- Windows native edits no longer fail Git-metadata protection on `\\?\C:\…` paths (the macOS profile's backslash refusal now applies only where a quoted sandbox profile is generated), the collaboration relay treats a peer that drops its socket (broken pipe or reset) as a normal disconnect rather than a relay error, and CI compiles the Wayland/PipeWire feature combinations on Ubuntu 24.04, whose PipeWire headers match `libspa` 0.9.
- Closing the terminal Dial runs in (a killed tmux server, a closed SSH session) no longer leaves Dial spinning at full CPU: the input reader treats a hung-up terminal as closed and exits instead of retrying its end-of-file forever.
- Ctrl+O and Ctrl+L on a long, tool-heavy session no longer end it with "terminal frame exceeds the byte limit": replayed scrollback is painted in bounded slices across frames. Leaving the terminal writes its mode resets (bracketed paste, keyboard protocol, cursor, autowrap) as a separate frame that is always attempted, so a refused scrollback write can no longer leave the shell in those modes.
- `auto` worker isolation falls back to the next backend when one passes its probe but fails to set up (an unprivileged or containerized kernel overlay mount without `fuse-overlayfs`), instead of failing every isolated task; the setup error is shown as that backend's skip reason. The worktree backend now gets the dependency copy, so workers there can run tests that need `node_modules`, virtual environments or `vendor`.
- A worker's private git snapshot excludes every build-output and dependency directory the copy backends exclude (`target`, `build`, `dist`, `.cache`, `__pycache__`, …); overlay isolation previously added a project's whole `target/` (tens of gigabytes) to a temp-dir repository for every isolated worker.
- Background workers stopped because their owner went away (quitting, or a settings change that rebuilds the agent) are recorded as `interrupted`, so `--restore` resumes them; only an explicit cancel records `cancelled`.
- One-shot notes (background job finished, monitor deliveries, hook context, the 80% wrap-up notice) are no longer lost when a reply is discarded after it arrives: a reply that never reaches history (truncation raise, rejected edit preview, repair, guidance regeneration) leaves its notes queued for the retry.
- A model that keeps answering in text while an investigation checkpoint is open gets two "call rewind" reminders, then the turn stops as incomplete; previously the reminder repeated without limit (each one a paid request, with the default unlimited step budget).
- Goal mode counts batched and streamed-reuse tool calls as activity; a continuation turn made of parallel reads is no longer treated as stalled.
- The prewalk and plan-yolo model handoffs install the new model through the shared route installer (authentication config, context cap, cache identity, role caches) and resize the turn's output budget, so a handoff to a smaller model no longer keeps the planner's context window and compaction thresholds.
- The patch engine no longer edits the first of several identical blocks when the hunk meant another: exact and whitespace-tolerant passes report how many places match, so a hunk's line number selects the right occurrence and a context-stripped fallback that matches more than one place is refused instead of applied.
- Patch re-indentation keeps a line the model deliberately re-indented (a dedent, or wrapping lines in a new block) instead of snapping it back to the file's previous indentation when the hunk was matched with different whitespace.
- A shell command that reaches the automatic background threshold keeps running in the foreground under its own timeout when no background owner can take it (`bg` not enabled, or all eight slots in use); previously the refused hand-off stopped the command and discarded its output.
- Captured shell output never splits a multi-byte character at the head/tail cut (box-drawing `tree` output no longer shows replacement characters when nothing was omitted).
- A line ending in `\r\r\n` keeps its own carriage return when an edit changes a different line.
- `grep` and `glob` scoped to a subdirectory honour the `.gitignore` files of its parent directories (build output such as `dist/` no longer consumes the page budget), while an explicitly requested ignored directory is still searched.
- A wide `grep` page no longer evicts the edit witnesses of files the model read or edited: new search-only witnesses enter at the old end of the store, and superseded snapshots are trimmed before whole files are evicted.
- A session whose last append was torn by a crash or full disk no longer reports corruption on every later resume: the writer removes the unloaded partial line when it claims the journal, instead of sealing it into a malformed interior line with the next append. A complete final entry that only lost its newline is kept.
- Checkpoint review diffs are bounded to 500 ms of edit-script search (a coarser but correct diff past that), and compare-before-restore checks the review token without rebuilding the diff while holding the checkpoint lock.
- Recheck session-writer identity after locking, retain locks through removal, version SQLite
  schemas transactionally, and preserve process-group ownership when waiting for child exit.
- Load Git-overlay status/diffs off the input thread, reject stale replies and unsafe hunk
  fallbacks, and route Unix termination signals through normal terminal cleanup without
  erasing scrollback. Bound relay admission and report actor panics to RPC clients.
- Honour bounded provider retry hints with exponential backoff/jitter; handle CR-only SSE
  framing and checked configuration deadlines. Clarify Linux test prerequisites before running
  the Rust suite, while continuing independent test binaries after failures.
- A refreshed OAuth token, a rotated pooled API key, an account or model switch no longer breaks Responses, Codex WebSocket and native-compaction sessions with "start a clean chat": native items owned by another account, endpoint, credential or model are never replayed, and those turns are sent in portable form instead. Gemini tool history from another model, route or credential is replayed as plain text rather than refused, without inventing function-call signatures.
- Anthropic signed blocks (thinking, server tool results) are recorded with the host that produced them (`dial_provider_origin`) and replay only there; a turn from another Anthropic-protocol provider (z.ai, MiniMax, Vercel, Cloudflare) is sent as portable text and tool calls. Claude subscription tokens are re-read on every retry attempt, so a retry that outlives the token no longer fails with an authentication error.
- A streamed Responses `context_length_exceeded` failure is classified as a context overflow (compaction) instead of a transient failure retried with the same prompt; `usage_not_included` and `usage_limit_reached` are quota exhaustion. The Anthropic "input length and `max_tokens` exceed context limit" refusal is recognized as an overflow.
- Chat-completions finish reasons are normalized: `max_tokens`, `model_length`, `model_context_window_exceeded` and `max_output_tokens` mean `length`, and `error`/`network_error` are incomplete streams, so truncated or aborted replies are no longer accepted as complete answers. A tool call cut off by the output limit on Gemini, Responses or Ollama is dropped and reported as `length` (raising the budget) instead of failing the turn.
- Idle cache warming stops once the combined cost of its replays would exceed the single cache miss they prevent (previously each replay was judged alone, so long idle windows cost more than the miss).
- A tool-call delta whose index is reused by a different call id starts a new call instead of concatenating two calls.
- The steering runtime probe no longer routes loopback requests through an environment proxy.
- Oversized images are resized once and reused on later requests (bounded cache) instead of being decoded, Lanczos-resized and re-encoded on every request; the saved model catalog is parsed once per file version; and request fingerprinting reuses the built request body instead of re-parsing the serialized request.
- A running tool's live output no longer grows its runtime body without bound: the body keeps the first 1 MiB (prefix-stable, so RPC byte deltas stay valid) and marks the cut once. A single runtime update too large for the stream journal's replay row limit is now published in a bounded form instead of latching the journal, which previously stopped all session persistence until restart; copying a journal refuses rather than silently dropping such a node.
- Stream-journal reclamation no longer rescans and rewrites the whole stream on every flush once retained live baselines exceed 4 MiB; it waits for another 4 MiB of growth, as after a deferred attempt.
- Editing one workspace crate no longer recompiles unrelated crates beneath it: `dial-tools` and `dial-agent` read the executable's build identity registered at startup (`dial_core::build_identity`) instead of linking `dial-build-info`, whose revision/dirty/time values change on every source edit. Touching a `dial-ui` file rebuilt in 27 s before and 11 s after on a 4-core dev build.

### Changed

- A streaming `/btw` side answer is saved (and shown) at most every 500 ms or 8 KiB after its first text, instead of rewriting and fsyncing the side-thread file on every refresh tick of the UI thread; only text the private store accepted is ever displayed. The periodic 30 s project rescan no longer hands an unchanged listing to the composer (which restarted a scan of up to 32 MB of source and repeated the "File completion is partial" notice), and the vocabulary scan is skipped when word completion is off. RPC republishes its query projection for runtime-only (worker) changes at most every 500 ms instead of copying the whole execution tree on every idle tick.
- Streaming markdown keeps its incremental cache for replies containing `[` or `<` (links, generics, comparisons, inline HTML) by cutting only at the parser's own top-level block boundaries; previously any such character made every later frame re-render the whole remaining reply. A 20 KB reply with one `` `Vec<T>` `` early rendered in 96 ms instead of 2.57 s across its deltas (debug build). The task card no longer re-renders every frame while a worker runs (live elapsed time is compared at the one-second resolution it is shown in).
- Request preparation validates the tool offer without rebuilding every tool's contract identity (previously about 12% of CPU in a tool-heavy local turn), checks for Snapcompact layers and user-supplied image references without copying the whole session history, compiles each cleanse parser pattern once, and keeps only the newest 256 truncated-artifact URIs (written only when one is added) instead of re-journaling an ever-growing list.
- `find` reuses its parsed-source evidence across calls on repositories larger than its cache: entries are indexed by path, the cache holds up to 4096 files (within the existing 32 MiB bound), and eviction never displaces an entry the current retrieval already used, so repeated sweeps hit instead of re-tokenizing every file. Fuzzy edit matching skips windows whose length-based upper bound cannot affect the result and normalizes each file line once instead of once per window. Idle background-job readers back off from 10 ms to 100 ms polling.
- Isolate release signing behind a protected environment, require exact-SHA push-to-main CI,
  publish curated version-specific changelog notes, and broaden platform lint/feature coverage.
  Container digest signing uses pinned Cosign with GitHub OIDC. Repository-owner protection
  settings and release verification limits are documented in `docs/release-and-install.md`.
- Replace direct `fs2` locking with standard file locks, consolidate filesystem/HTTP/OAuth
  and UTF-8 boundary owners, extract orchestration phases, and enforce documented unsafe
  invariants through the workspace Clippy lint.
- `verification.review.enabled` is now unset by default: completion review runs when a `coach`
  model role is assigned and its route passes the escalation privacy gate (local, or
  `escalation.allow_remote`). Explicit `true`/`false` keep their meaning; `strict_requirements`
  stays off (`docs/requirement-verification.md`).
- Dependency updates: ratatui 0.30 (on crossterm 0.29, so one crossterm version is built),
  quick-xml 0.42 (document XML is read as UTF-8 text; DTD refusal and entity rules unchanged),
  ast-grep 0.51, fontdue 0.9.5, unicode-normalization 0.1.26, and the release workflow's
  checkout v7, upload-artifact v7, download-artifact v8 (digest mismatches now fail), and
  Docker build-push v7 / login v4 actions.
- CI's Linux feature-powerset jobs share one Rust cache per runner image instead of one per
  combination (32 entries, ~6.5 GB of the 10 GB quota), so the macOS test caches are no longer
  evicted and the macos-15-intel job stops rebuilding every dependency from scratch. The Intel
  job now runs format, build and the full test suite only; installed-binary smoke, terminal
  lifecycle, slim build and runtime-overhead steps run on macos-15 and Ubuntu.

### Added

- GPT-, Claude-, Gemini- and DeepSeek-inspired reasoning workflow presets, adapted from public
  guidance/research. Existing strategies and the unchanged default remain available; presets do
  not select models or change provider thinking/effort controls (`docs/agent-loop.md`).
- Advisory edit-churn note: six committed edits to one file without a passing check prompt the
  model to verify or re-plan. It never stops the turn (`docs/agent-loop.md`).
- `/contract <task>` starts a turn that records goal, constraints and checkable "done when"
  deliverables in `working_state` first, and stops with a recorded `blocked` state when stuck. It
  reuses the existing completion gates (`docs/agent-loop.md`).

## [0.2.10] - 2026-11-01

### Added

- Experimental **Reasoning strategy** settings offer eight selectable prompt-guidance presets plus an unchanged default. Built-in main-agent prompts and new/resumed workers share the selected approach; custom main prompt replacements/templates opt out. This does not edit private chain of thought, change thinking controls, or relax role, approval, budget or verification boundaries. Outcome and token-cost effects are unmeasured (`docs/agent-loop.md`).
- `bash` accepts opt-in `pty: true`, launching through the existing managed terminal runner and returning a `bg` job handle for input, output, waiting, resizing and termination. Ordinary calls remain pipe-based. PTY mode rejects explicit `timeout` and named shell sessions, retains approvals and confinement, honors `--no-pty`, and never retries a pipe command automatically (`docs/shell.md`).
- Opt-in Snapcompact colored overlays preserve each compaction as a distinct 50%-opacity layer at the same coordinates. The existing `session_search` tool recovers preserved layer sources and generates clean text/image views; only the two latest successful views stay expanded in request projections. Existing compaction defaults are unchanged. Blended pixels are not an exact recovery channel; readability, model-recall and token-saving gains are unmeasured (`docs/agent-loop.md`).
- **Docker support.** The image now declares `DIAL_HOME` and a state volume, includes Git, creates `/workspace` and the state directory for the `dial` user, and uses BuildKit cache mounts. New `docker-compose.yml` and `docs/docker.md` cover `docker run`/Compose recipes (workspace mount, state volume, API-key passthrough, TTY), and the sandbox options Bubblewrap needs in a container (`seccomp=unconfined`, `systempaths=unconfined`). CI builds the image, runs `--version`/`--help` from it and validates the compose file.
- **Docker Model Runner ("Docker AI")** is discovered as the `docker-model-runner` provider at `http://127.0.0.1:12434/engines/v1` (`DOCKER_MODEL_RUNNER_BASE_URL` overrides it; containers use `http://model-runner.docker.internal/engines/v1`). `*.docker.internal` hosts (`host.docker.internal`, `model-runner.docker.internal`) now count as local hosts: plain `http` is accepted and requests bypass the proxy and are treated as local inference.
- **Requested run targets.** When the latest user request starts with a run verb (`run`, `launch`, `start`, `execute` or `play`, after filler such as "please" or "can you") and names an existing workspace path, completion is refused until a `bash` or `bg` run that names that path was observed to stay running, reach readiness or exit zero with no later edit, opaque shell command or modifying extension call after its launch. Both plain replies and `finish` are covered. Passing checks on another program, plain inspections such as `ls` or `cat`, and an unobserved `bg start` do not count. A refusal after a failed run without a terminal states the exit status and launch facts, and notes when a `bg` launch with `pty: true` is available but was not tried. `completion_evidence.requested_targets` records the runs. This is process evidence only; behavior is reported as `not_assessed`. `bg start` results now carry structured `job` data (`name`, `pid`, `terminal`), including when readiness fails. Disable with `verification.target_evidence = false`. Request matching is lexical and deliberately narrow. Scripted offline regressions replay both observed failures; live-model effects are unmeasured (`docs/requirement-verification.md`).
- **Tool discovery for local models.** A call rejected for an argument its tool does not declare now loads the unoffered catalog tool that declares it (at most three, never an unloaded one) for the next request and names it in the refusal; constrained repair is skipped for that call. A final answer that says a capability is unavailable, given before any `tool_search`/`tool_load` in the instruction, is sent back once with a request to search the catalog. Lean and one-call prompts list each native loadable tool with a one-line description (bounded), keeping MCP tools, placeholder families and overflow on the `Names:` line. Running `bg` through `bash` ("no job control") now gets the existing tool-not-shell guidance, and the `bash` description and automatic-background notice say to load `bg` when it is not offered. The denial check is lexical; live-model effects are unmeasured (`docs/agent-loop.md`).

### Changed

- Named embedded-shell sessions save only exported changes from the inherited host environment, preventing large CI environments from exhausting the bounded state exchange. The 128-variable and 256 KiB limits and protected-variable filtering remain in force (`docs/shell.md`).
- Recovery guidance for local-model mistakes. Calls refused for their own arguments (a missing required argument, an unknown tool) are classified `call_contract` and say to fix the arguments and retry, instead of the boundary's "do not retry or bypass"; the result status is unchanged. Replace-mode misses lead with the line where `old_string`'s first line occurs; identical `old_string`/`new_string` absent from the file is refused before searching as code from an earlier refused edit; an `old_string` covering most of a 40+ line file points to `write`. Syntax refusals say nothing from the edit landed, name the identifiers it would have added, and suggest smaller edits or `write` for large changes. `todo` accepts `done: true` and `task: N`, its unknown-key correction keeps the given number, and a `done` after a refused `edit`/`write` in the same turn carries a note. A local route that replaces an explicit `[edit] mode` shows a one-time notice with the `assistance.local.edit_mode = "inherit"` switch; precedence is unchanged. Live-model effects are unmeasured (`docs/tools.md`, `docs/agent-loop.md`).
- Runtime failure recovery distinguishes unknown check causes from affirmative code failures; native edit retries use typed current-source/range witnesses; bounded capability-aware advice preserves producer data; tool-loading receipts report effective state and search readiness breaks relevance ties only; failed mutation prerequisites withhold dependent unstarted actions while retaining diagnostics/disjoint work; and configured precommit syntax blocking covers native edits, whole-file writes and AST apply (including preview tokens). Recovery suggestions never execute or authorize actions. Unsupported grammars and explicit syntax overrides retain their meaning. Built-in full guidance drops the duplicate whole-file pre-read instruction now enforced by native witnesses; tool descriptions and edit preference remain. Live-model reliability and prompt-cost effects are unmeasured (`docs/agent-loop.md`, `docs/requirement-verification.md`, `docs/tools.md`).
- Hidden text-embedded tool calls now keep the live generation counter and silence timer advancing while their syntax streams. Raw tool markup stays hidden and is not treated as a validated or executable call; engine-reported counts still take precedence over estimates (`docs/terminal-interface.md`).
- Identical full-file writes now use the shared no-change refusal instead of committing and reporting another overwrite. Real replacements retain read-witness and transaction safeguards. Per-model Edit style shows its inherited grammar and explains that inheritance follows Dial's policy rather than adaptive benchmarking (`docs/tools.md`).
- Built-in full and compact guidance now distinguishes routine tool-log narration from brief user-facing findings, decisions, changed plans and blockers. This is prompt guidance, not a guarantee that a model emits prose or reasoning on every reply (`docs/terminal-interface.md`).
- MLX vision requests now translate the existing template thinking option and local thinking hints to the server's top-level `enable_thinking` field, using checkpoint vision metadata rather than model-name guesses. Explicit reasoning controls and server defaults remain authoritative; text MLX requests retain their existing wire format. This fixes request mapping, not a guarantee of reasoning or prose on every reply (`docs/llm-transport.md`).
- Standalone `todo` updates no longer receive advice to batch another call when the active request permits only one call, including the small local tier and reliability recovery. Todo remains optional, and tool eligibility and permissions are unchanged. This fixes contradictory guidance; live-model feature-use effects are unmeasured (`docs/agent-loop.md`).
- Runtime recovery is controller-enforced without growing corrective prompts: PTY starts include bounded initial screen/process observation; failed file-operation retries track their own source prerequisites; conservative native `already_applied` edits are observational and side-effect-free; requested-run evidence retains launch-time source identity and becomes stale after external changes; rejected completed candidates end honestly with their unmet prerequisite; and parent/worker non-progress shares a finite policy before final publication. Existing approvals, confinement, explicit readiness, configured escalation and cost limits remain. Process observations are not behavioral verification; live-model effects are unmeasured (`docs/shell.md`, `docs/background-services.md`, `docs/tools.md`, `docs/agent-loop.md`, `docs/requirement-verification.md`).
- Shell launch context now has a typed controller-owned representation shared by foreground, named-session and managed shell routes, including job observations. Parent and worker recovery distinguish terminal/input requirements from capability absence and provide eligible launch/control or deferred-tool guidance without replaying commands or overriding policy. Auto-background adoption no longer counts as observed running solely from its launch receipt. Generic terminal and stdin recovery benchmarks verify the original probe and input receipts; real-model outcome improvement requires measurement (`docs/shell.md`, `docs/agent-loop.md`).
- Subagents spend less time and context on coordination. Handoff briefs reference, instead of repeating, user messages equal to the current request or session goal; resumed workers no longer receive another copy of the saved codebase context; and the per-delivery "Coordination update" note is replaced by one line in the child system prompt. Delegation and test-runner guidance now starts test-runners after their inputs settle and collects with `wait` instead of readiness holds, steering and status polling, and workers carry out scoped changes without stopping to ask for confirmation (`docs/subagents.md`).
- Recovery now accounts for productive work once per assistant round rather than treating every successful bookkeeping call as progress. Isolated workers preflight whole patches and roll back guarded installations on failure; optional configured acceptance checks bind promotion to stable declared inputs, independently of worker completion claims. Native rendered-image receipts bind delivered pixels to exact targets, tool discovery exposes conservative prerequisite metadata, and operator-mapped deliverable contracts require current observations. Superseded per-call resets, partial-conflict promotion and tool-name visual credit are removed. These safeguards grant no permissions and do not establish semantic correctness or measured live-model improvement (`docs/agent-loop.md`, `docs/subagents.md`, `docs/requirement-verification.md`, `docs/tools.md`).
- Runtime task control preserves declared deliverables across notes-only updates and requires explicit human confirmation to remove, cancel or redefine them. Completion evidence and advisor review reconcile claims with current linked checks without certifying unverified references. Controller-observed capability gaps can offer eligible specialists; a tool-search miss returns a bounded catalog page directly, replacing the empty-search recovery prompt. Failed file-operation retries retain path-local prerequisites instead of being released by unrelated edits. Permission, unknown-effect and verification boundaries remain; live-model completion/recovery improvements are unmeasured (`docs/agent-loop.md`, `docs/tools.md`).
- Native shell results report launch context separately from exit status, including zero-exit application diagnostics. Structured data and a short factual note describe that launch's stdin, captured output and lack of an allocated terminal; permissions and process status are unchanged. Live-model outcome effects are unmeasured (`docs/shell.md`).
- Print runs (`dial -p`, `dial review`) defer `task`/`message`, `working_state`, `codebase_memory`, `todo` and `find` to the loadable list, and drop the delegation and project-map prompt sections that depend on them. `task.prefer_subagents=true` keeps `task` offered. In a Terminal-Bench pilot, print runs never called `find` (`grep`/`glob` cover it), and `todo` updates took 17 calls, often a whole request each. In the offline default-offer test, tool schemas shrink from 32,180 to 19,246 bytes. Outcome and latency effects are not measured (`docs/agent-loop.md`, `docs/rpc-and-acp.md`).
- Automatic tool routing no longer adds specialist schemas from incidental words in a request. Code spans and identifiers (`$request_method`, `server.py`) no longer count as intent. "Your task is to" no longer offers `task`. A web server to build no longer offers `web_search`, a custom error page plus "verify" no longer offers `browser`, and keeping a service running no longer offers `monitor`. On the Terminal-Bench nginx task, the routed offer shrinks from 48.0 KB to 24.9 KB of schemas, which every request of the run carries. This is an offline measurement; live token savings are not yet measured (`docs/agent-loop.md`).
- Print runs now say when a running `bg` job will be killed as the run exits. When the turn would end, or on the first `finish`, the model is told once which explicitly started session jobs are still running. It is pointed to `bg persist=true` for a service the task still needs, or told to stop the job, and told not to report it as still running. In a Terminal-Bench pilot, servers started with `bg` (kv-store-grpc, pypi-server) were gone by the time the verifier ran. Offline regression only; the outcome effect is pending the Harbor rerun (`docs/rpc-and-acp.md`).
- Local-host agent requests now inherit the serving API's generation defaults by omitting unset temperature and output controls. Explicit Dial overrides, including a temperature explicitly set to the former 0.2 default, remain authoritative. Automatic Ollama context no longer sends `num_ctx` or silently applies a memory estimate; reported loaded capacity is used for planning. Residency extensions, llama.cpp cache overrides and repetition penalties now default off, with existing opt-ins preserved. Request-body regressions are offline; live-host behavior and outcome effects are unmeasured (`docs/agent-loop.md`, `docs/provider-catalog.md`, `docs/llm-transport.md`).
- The status bar (`temp … · out …`) and the `/policy` local request settings now show the local server's own value for a generation setting Dial leaves to it, such as `temp 0.6 (provider) · out unlimited (provider)`. Values come from llama.cpp `/props` `default_generation_settings` and Ollama `/api/show` Modelfile `parameters` (temperature, top-p, top-k, min-p, output allowance), read once per session. Previously the output allowance showed Dial's internal planning budget although no limit was sent, and an omitted temperature showed `unset`. LM Studio reports no sampling defaults, so its omitted fields read `provider`. Requests are unchanged. Offline parser and rendering tests only; live servers unmeasured (`docs/llm-transport.md`).
- Non-hermetic parent requests now repeat bounded runtime-recorded latest-user context at the request tail for ordinary correction turns as well as live steering, without promoting drafts, peer or monitor text into user intent. Explicit-target discovery guidance explains scoped inspection of ignored directories rather than substituting similarly named fixtures. Search exclusions and permissions are unchanged. Focused offline regressions cover context delivery and scoped discovery; live-model outcome effects are unmeasured (`docs/agent-loop.md`, `docs/tools.md`).
- Native write preflight and controller edit/write binding preserve typed path-access refusals, including relative and symlink escapes and protected storage. Recovery respects the permission boundary instead of treating a refusal as an edit-contract failure; malformed paths remain ordinary errors. Sandbox enforcement is unchanged (`docs/tools.md`).
- Local recovery applies a reached escalation step at the next model-request boundary within the same turn, refreshing the prompt, offer and edit grammar together while preserving pins and budgets. Unrelated peer lifecycle chatter no longer regenerates automatic roster notes; direct messages remain delivered. Recipe checks and isolated candidate verification now share structured focused-check verdicts instead of trusting printed exit markers. The local benchmark suite adds an offline movement/harness-repair regression, including skipped-test rejection. Live-model outcome, cost and latency effects are unmeasured (`docs/agent-loop.md`, `docs/session-coordination.md`, `docs/requirement-verification.md`, `docs/benchmarks.md`).
- Goal continuations and critical carry now preserve runtime-recorded original user-message provenance without promoting harness prompts into user intent. Optional working-state deliverables connect outcomes and evidence references to completion blockers, while goal boundaries flag unchanged recorded progress without a new stop rule. The drafter remains opt-in; references and model statuses are not verification certificates. This correctness change has no measured live-model outcome, cost or latency improvement (`docs/agent-loop.md`, `docs/tools.md`).
- Approval and question prompts that arrive during full-screen menu navigation now temporarily
  yield the alternate screen and restore the same menu afterward, instead of painting inline
  output over the menu (`docs/terminal-interface.md`).
- Full and compact parent prompts now share testing-decision guidance: reuse sufficient existing coverage, add tests only for specific uncovered risks, and broaden focused runs only for affected interfaces, unresolved risk, explicit requests or required gates. Worker/test-runner guidance follows the same rule; check enforcement is unchanged. Test-authoring time and live-model effects are unmeasured; no outcome improvement is claimed (`docs/agent-loop.md`).
- Automatic source-tool routing distinguishes output target phrases from inputs to inspect (for example, analyzing text logs and writing `summary.csv`, including comma-separated instructions). Real source inputs and explicit tool requests remain eligible; commas inside filenames are preserved. This correctness fix reduces irrelevant schema offers; live-model token, latency and success effects are unmeasured (`docs/agent-loop.md`).
- Compaction now uses offline model-aware counting for explicitly recognized OpenAI IDs, full-coverage bounded fragments instead of single-message truncation, opportunistic live-prefix tool-disabled Handoff with portable fallback, and conditional cloud-only split-summary concurrency through existing provider slots. Recoverable pruning stays opt-in and batches actual net savings after artifact-pointer costs. Exact critical carry, final projected-request checks and non-destructive failures remain. Live-provider cost, latency, cache-hit and recall effects are unmeasured (`docs/agent-loop.md`).
- Snapcompact auto presets now follow the reading model across gateways: Claude uses 11px tracking, Gemini/GPT/Kimi use 22px leading, and GLM uses 8on16. Opus 4.7+/Fable/Mythos and Gemini receive larger frames; size/host-edge and image-detail overrides are exposed in settings. Modern GPT OpenAI routes request original detail. Exact-source recovery, conservative billing and no-truncation fit checks remain; equal recall or token efficiency has not been benchmarked (`docs/agent-loop.md`).
- Long-history housekeeping now uses incremental worker-activity projections, shared token/wire accounting, dirty-node runtime flushing and candidate-scoped ambient source validation. Content hashes and scope coverage remain authoritative for remembered findings; no stat-only freshness cache is introduced. The offline runtime baseline adds deterministic long-history workloads without claiming model-quality gains or a measured end-to-end speedup (`docs/benchmarks.md`, `docs/subagents.md`, `ARCHITECTURE.md`).
- `tool_search` can enumerate eligible tools in bounded pages without activating them, giving models a general fallback when a capability search misses (`docs/agent-loop.md`).
- Plan mode can discover read-only computer actions without permitting desktop input (`docs/agent-loop.md`).
- Local-model recovery guidance warns against depending on an edit that failed, empty glob results explain literal whitespace, and explicit visual-inspection requests enter the existing visual-evidence tracker (`docs/tools.md`, `docs/agent-loop.md`).
- Local escalation retains an edit-failure streak across one intervening successful round, so a recovery read does not hide a repeated edit failure; two successful rounds clear the streak (`docs/agent-loop.md`).
- Recorded model speed is labelled end-to-end in model details and stats because request time includes prompt processing. Edit witness errors give a targeted-read recovery hint (`docs/terminal-interface.md`, `docs/tools.md`).
- Child worker model requests now announce when they wait for a provider concurrency slot, including local servers (`docs/subagents.md`).
- Research checkpoints now retain their concrete finding and next action as unverified follow-through guidance instead of inviting another broad survey. Internal checkpoint JSON is journaled separately from assistant answers and is not streamed or replayed as an answer. Advisory retrieval guidance favors scoped missing evidence; local request-setting labels distinguish Dial's intent from unconfirmed backend behavior (`docs/agent-loop.md`).
- Focused local-model guidance moves from a supported target to a concrete hypothesis, a discriminating check and reversible implementation, while preserving advisory answers and focused clarification when scope or correctness is ambiguous (`docs/agent-loop.md`).
- Foreground turns and child workers now share one reply triage (`agent/run/reply_triage.rs`) for output-limit recovery (reasoning gate, raised limit, continuation, stop) and unusable tool calls, and one request-tail assembly step (`run::guidance::assemble`). Workers therefore merge their plain harness notes into one message per request like the parent, classify form failures after inline-edit recovery (a recovered inline edit is no longer counted as a form failure), and send the parent's fuller correction for a dropped tool call with invalid JSON. No outcome change is claimed; the effect on model outcomes is unmeasured (`docs/agent-loop.md`).
- Training captures record the conversation in the message layout actually sent on the route, for example one merged system message on loopback Chat Completions endpoints, instead of the canonical multi-system layout (`docs/improvement.md`).
- Contributor rule: changes to model-facing wording or tuning thresholds state before/after benchmark evidence or that no outcome change is claimed (`CONTRIBUTING.md`, PR template).
- Local-model resilience: oMLX's "prefill memory guard rejected this prompt" error is now classified as context overflow, so the turn compacts and retries (up to the existing overflow limit) instead of ending as a fatal error (`docs/llm-transport.md`). Research checkpoints accept a valid checkpoint JSON that arrives beside requested tool calls (the calls are still discarded, never run) or inside one ```json fence; a tool-only reply gets a correction naming the tools and showing the expected shape. The three-attempt limit is unchanged; the effect on local-model outcomes is unmeasured (`docs/agent-loop.md`).
- Skill, memory, capability discovery and peer-list lookups now count toward the read-only research window alongside source reads; bookkeeping does not reset it. The window itself is unchanged: synthesis is requested after 12 observation-bearing rounds and the tool-free checkpoint is enforced after 24. Read-only work can still resume after evidence-linked synthesis, without edits or manufactured todos (`docs/agent-loop.md`).
- A `read` refused by workspace confinement can be retried unchanged after an approved directory grant makes its target accessible; unrelated failure barriers and access protections remain in force (`docs/agent-loop.md`).
- Completion guidance respects a user's requested final-response format when work is complete and no blocker, unverified check or safety-relevant gap needs disclosure, rather than always asking for a multi-sentence report (`docs/agent-loop.md`).
- Benchmark integrity: machine runs no longer inject suite grader commands into the isolated child configuration or context. Strict-contract variants now report unavailable unless an explicit, valid agent-visible verification contract is supplied, rather than passing on suite-derived obligations. Non-strict agents no longer receive suite-derived verification commands; independent grading is unchanged. The recorded `case_requirement_mapping` is now `none_grader_independent_v2` (`src/cmd/benchmark/mod.rs`, `docs/benchmarks.md`).
- Local-model research routing now offers the eligible web-search/fetch pair even in lean/minimal
  profiles, ahead of incidental MCP matches. Discovery results include explicit load status and
  next action; empty searches and tool names mistakenly invoked as shell programs get actionable
  guidance without changing tool permissions or releasing the unchanged-retry barrier
  (`docs/agent-loop.md`).
- Measured local interfaces bind fixture evidence to context-window and sampling settings and use
  one snapshot for each turn's prompt, contract and diagnostics. Opt-in measured native-tool failures
  seed the minimal offer at any window without overriding edit pins. Reliability reports separate
  configured policy, server facts, saved measurements and session selection (`docs/agent-loop.md`).
- Added five opt-in local task benchmarks for cited comparison, deferred discovery, empty-discovery
  recovery, read/edit/test repair and denial-stop. Independent outcome checks and integration-path
  traces stay separate; offline mutation tests reject weakened visible tests and swapped citations.
  Local-only and explicitly remote hosted-reference profiles are separate templates
  (`examples/benchmarks/local-tasks.toml`, `docs/benchmarks.md`).
- Local OpenAI-compatible chat-completions endpoints, including LM Studio, now use the same single-system-prefix message adaptation as Dial-launched local models. Later and transient instructions stay at their original conversation boundary as user messages, fixing strict-template errors such as `System message must be at the beginning` without rewriting saved history. Hosted routes and other API protocols are unchanged (`docs/llm-transport.md`).
- **Independent worker** now starts its worker immediately, even while the model is streaming a reply or tools are running, instead of at the next step boundary. The running reply and tools are untouched; a worker that cannot start still queues the message as a follow-up.
- The terminal tab no longer changes color (iTerm2 OSC 6 is gone). A colored circle now ends the title instead: orange while working, red when an approval or question waits or a turn failed, green when a turn finished, none when idle; it works in any terminal that shows titles and is omitted with ASCII glyphs or `ui.terminal_integration = false`. Keeping the circle at the end fixes it disappearing when iTerm2 truncates an unselected tab's title from the left. The title also names the session: `dial · <project> · <session title>` (its `/rename` name, else its first message), updated after each turn, rename, resume, new session and fork. Dock attention is unchanged.
- The launch screen keeps moving after the start-up sweep when `ui.motion` allows: the knob's needle breathes slowly across the next tick mark and a glint of light crosses the knob and wordmark every twelve seconds, at 8 frames a second until the first message (`welcome::Home::ambient`, `fx::AMBIENT`). The default activity spinner is now a two-dot comet circling a braille cell like the needle. Nothing moves with `ui.motion = false`, `NO_COLOR`, ASCII glyphs or without truecolor, and the ASCII spinner is unchanged.
- `/settings` now follows a fixed layout table (`LAYOUT` in `crates/dial-llm/src/config/schema.rs`): tabs run Appearance, Interaction, Model, Tools, Memory, Improvement, Voice, Experimental, and sections inside each tab lead with the most-used ones. A test requires every setting to sit in a listed section. The section list marks sections where you have overridden settings with a `● n` count. Configuration keys and saved files are unchanged (`docs/configuration.md#settings-layout`).
- `ui.notify_errors` now defaults to `true`, so a failed, blocked or incomplete turn notifies like a finished one when `ui.notify` is on. Set `notify_errors = false` to restore the old behavior; explicit values are preserved (`docs/configuration.md#default-baseline`).
- Added `web.timeout_secs` (default 30, range 1..600) for `web_fetch` and `web_search`, plus `/settings` rows for it, `web.search_provider` and `web.jina_reader` under Tools → Web.
- Turn efficiency reports now attribute request phases, prefix churn, decoded reply/argument bytes, recovery attempts and requests before the first observed workspace change. Inclusive backend timings measure verification input capture/reuse, source hashing and edit preflight; process-local storage counters expose sync, runtime-flush and control-publication costs without skipping acknowledgements or equal-state journal events. These measurements do not establish a live-model speedup (`docs/agent-loop.md`).
- Cross-agent benchmark reports now retain nested turn-efficiency diagnostics, executable identity, seeded balanced trial order and immediate-exit stderr pointers; Dial uses a fresh home per trial and concurrent runs are labelled unsuitable for latency comparison (`docs/benchmarks.md`).
- Added adversarial ledger reliability fixtures with independent acceptance commands and mutation tests that reject partial fixes even when visible tests pass (`examples/benchmarks/reliability.toml`).
- Added an opt-in local SWE-bench Verified Dial/omp adapter with frozen task/image identities, shared CLI execution and Docker test access, standard patch predictions and official grading. Missing grading evidence remains unavailable; installed omp configuration and ARM emulation are explicit comparison limitations (`docs/benchmarks.md`).
- Added a macOS loopback-only, serial three-way overhead comparison for frozen Dial baseline/candidate binaries and omp, with scripted tool outcomes, independent file checks, fresh homes, egress self-tests and retained request-byte accounting. Synthetic usage is explicitly not a token, cost or cache-hit measurement (`examples/benchmarks/offline_compare.py`, `docs/benchmarks.md`).
- The skill hint no longer asks for a standalone `skill` call: it says to load a matching skill in the same response as the first reads (`crates/dial-storage/src/storage/skills.rs`). `check` refuses a top-level `command` with the exact `repro` contract instead of an unexplained error. A `repro` that is not an object, such as a JSON-encoded string that does not parse, now gets a shape error that names the JSON problem, not a misleading `repro.name` error (`crates/dial-agent/src/agent/verify/check_tool.rs`).
- `experimental.repro_first` steers a debugging task toward a failing reproduction only when the request explicitly asks for verification (a word starting with "verif", such as "verify" or "verification"). A plain fix request ("Fix the bug in calc.add") no longer gets the reproduce-first note after its first source edit, so the model decides how much reproduction the fix needs. That note prompted extra repro registrations and requests on routine fixes (`crates/dial-agent/src/agent/verify/repro_first.rs`, `crates/dial-agent/src/learn/task_policy.rs`, `docs/agent-loop.md`).
- `make preflight` (`scripts/preflight.sh`) runs CI's checks on a clean snapshot of a commit: fmt, clippy for the host and Linux, cargo-deny, musl and Windows compile checks via `zig`, the slim build, every contract and Python suite, the workspace tests in the system temp directory, and the smoke and real-terminal suites. Passing trees are cached. `make hooks` installs a pre-push hook that runs it; `scripts/release.sh` runs its quick compile/lint gate (`docs/release-and-install.md`).
- The Rust test suite runs under `cargo-nextest` in CI and `make preflight`, so test binaries run in parallel instead of one after another. Three tests that spent minutes waiting now finish in under a second: a reconnect test that waited out the 300 s production retry backoff, and benchmark-contract tests that re-hashed the ~260 MB test binary for every contract (the executable digest is now computed once per process, and `sha2` is optimized in dev/CI builds).
- Opening the interactive shell and loading configuration are faster: settings and resource watchers are registered in one batch (on macOS each separate registration restarted the FSEvents stream, about a second per shell), and resolving a local MLX model's context window inspects only that model instead of checking every shard of every downloaded model (`crates/dial-app/src/app/resources.rs`, `crates/dial-llm/src/llm/catalog.rs`). The `dial-app` tests that build a shell drop from about 430 to 90 test-seconds. Loopback image-generation fixtures stop when the test finishes rather than idling for seconds, and two timing tests no longer fail under a parallel nextest run.
- The first model request no longer waits for configured MCP servers to finish connecting. Startup connects them in the background; servers still connecting join at the first request of a later turn, and `tool_search`, `mcp_servers` or loading an unregistered tool wait for them. Exiting before they connect cancels the connection instead of waiting out its startup budget. With three `npx` servers and one remote server configured, this blocked every `dial -p` run for about 1.5–2 s before its first request. At exit, every MCP server now shuts down at the same time. Before, each stdio process stop and remote session deletion waited for the previous one, which added about 0.2–0.4 s after the final result (`crates/dial-tools/src/tools/integrations/mcp/mod.rs`, `crates/dial-tools/src/tools/integrations/ext.rs`, `docs/extensibility.md`).
- Every request in an efficiency-enabled session is smaller. The compact policy is one locate → change → prove → test → report loop and keeps every safety contract. It leaves tool mechanics to the tool descriptions and to the harness refusals that already enforce them, and restores the test-design, project-map and LSP rules when those tools are offered. It is about 7 KB, down from about 14 KB for the full policy (a byte-budget test guards it). Built-in loadable tools are listed by name when `tool_search` can describe them. The system prompt names `side_request` and `task` only when they are offered, and no longer repeats the mechanics of `tool_search`, `working_state`, `artifact_read` and `task`. The `task`, `bg`, `grep`, `find`, `todo`, `bash`, `glob` and `read` schema descriptions are shorter. Parameter shapes and contract hashes are unchanged, so recorded sessions still resume (`crates/dial-agent/src/agent/prompts/system.rs`, `crates/dial-agent/src/agent/window/prompt.rs`, `crates/dial-agent/src/agent/base/lifecycle.rs`, `docs/agent-loop.md`).
- Model requests to the same remote host reuse a warm connection. Each request previously opened a new TCP and TLS connection, about 0.1 s per model round. A connection is shared only after its reply was read to the end, and each borrowing request gets its own cancellation and silence limits. Loopback/LAN hosts, proxied connections and agents with a caller-supplied resolver never share (`crates/dial-llm/src/llm/cancel/reuse.rs`, `crates/dial-llm/src/llm/stream.rs`, `docs/llm-transport.md`).
- The skill hint suggests a skill the request does not name only when at least three distinctive description words match, not two. Words of coding work in general ("verify", "behavior", "wrong", "test", "change" and similar) never count, since nearly every request contains them. A bug report like "Checkout applies the wrong discount … verify its public behavior" previously shared exactly three such words with the debugging skill, and every trial of that benchmark case loaded the skill before reading any code. A skill named in the request still matches by name (`crates/dial-storage/src/storage/skills.rs`).
- The `repro_first = "advise"` note, which follows a debugging fix already applied, asks for a focused check of the reported behavior, such as one asserting command. It no longer asks to show the bug reproduces, which after the fix only led to new regression tests or a `check` repro written after the fact. `gate` still asks for a reproduction before the edit (`crates/dial-agent/src/agent/verify/repro_first.rs`, `docs/agent-loop.md`).
- `check` refuses to register a `repro` that passes before any change in the turn: it does not reproduce the bug, so the final gate does not rerun it. The result asks the model to fix the command's exit logic (for example an inverted assertion) and register it again (`crates/dial-agent/src/agent/verify/check_tool.rs`).
- The batching rule now also covers independent edits and asks for no narration of routine tool calls (`crates/dial-agent/src/agent/prompts/system.rs`).
- The cross-agent benchmark runs Dial with its default configuration: an isolated `DIAL_HOME` under the run directory, sharing only subscription sign-in through `DIAL_SUBSCRIPTION_AUTH_HOME` (`examples/benchmarks/cross-agent.toml`, `docs/benchmarks.md`).
- A turn that edited Python files ends about 4 s sooner (measured with three edited files against a local scripted model: 5.2 s → about 0.7 s between the final answer and exit). The automatic AST check reuses results by snapshotting the installed interpreter's standard library (about 8,500 entries). That snapshot ran around fifteen times per turn end: before and after every check, and in every input revalidation. Each run took 0.6–0.75 s, because every entry was re-resolved through two `realpath` calls and an `lstat` per path component. Now the parents of a directory's members are checked once, the installed runtime is not re-resolved inside its own policy-free workspace, runtime files get one metadata observation, and one revalidation pass shares a single runtime observation. A check's own before and after captures stay independent. Path resolution also skips canonicalizing for sensitive-root matching when no sensitive root is granted (`crates/dial-agent/src/agent/verify/inputs.rs`, `crates/dial-agent/src/agent/verify/inputs/automatic.rs`, `crates/dial-agent/src/agent/verify/checks.rs`, `crates/dial-tools/src/tools/mod.rs`, `docs/agent-loop.md`).
- A resumed session (`dial -p -c`) again counts files read with a multi-file `read` (`paths`) in an earlier turn as read. Resume rebuilt read witnesses only from single-path reads, so the first edit of such a file in a follow-up turn was refused with "no read of this file is recorded", and the identical retry after a re-read was withheld by the retry barrier. In the corrected-requirement benchmark case this cost two failed edits and a whole-file rewrite per trial (`crates/dial-tools/src/tools/edit/hashline.rs`).
- Docker Model Runner tool requests no longer fail with `Failed to initialize samplers: failed to parse grammar` when a nested tool parameter has a large string or array bound. Only the outbound generation schema omits length bounds above 1024; Dial still validates returned arguments against the original tool contract (`docs/docker.md`).
- "page" alone no longer marks a request as visual work: it also means pagination ("keep the page size at 25"), so with an ordinary verb such as "change" it appended "Visual inspection was not completed" to answers on Python-only tasks. It now needs an appearance word such as "layout", "looks" or "spacing" (`crates/dial-agent/src/agent/verify/visual.rs`).
- The failed-operation retry barrier no longer withholds an `edit` or `write` after its target file has been read successfully. The read supplies the witnesses the failed call lacked, so the identical call may be sent once more; if it fails again the barrier re-arms. Before, the model had to change the arguments or rewrite the whole file after an edit refused for a missing read (`crates/dial-agent/src/agent/run/engine.rs`).
- Workflow and failure guidance distinguish confirmed unrelated pre-existing failures from regressions in untouched code; a changed caller can still cause a check to fail. The compact report step asks for a brief outcome, checks and gaps without requiring headings for small changes (`crates/dial-agent/src/agent/prompts/system.rs`, `crates/dial-agent/src/agent/prompts/recovery.rs`).
- `find` can include bounded, secret-screened source excerpts for top code hits using the ordinary editable snapshot reader. Complete returned rows carry edit witnesses, including after session resume if the file is unchanged; ranked snippets and related summaries do not. The workflow also describes issuing an already-known edit and focused verification in one ordered tool batch, without executing the check in parallel with the edit (`docs/tools.md`).
- Lexical `find` now rejects files that cannot match the query before building a syntax index, without caching query-dependent misses or relaxing fresh reads, hashes and scope checks. Related evidence stops parsing reference candidates after its quota is full while continuing to look for requested types and configuration references. A single `find.grep_keywords` string is normalized to one literal keyword before validation, avoiding a repair round for that observed pilot error; other tools and array parameters remain strict. Focused tests demonstrate reduced syntax work, not a measured SWE-bench latency improvement (`docs/tools.md`).
- Prompt-cache warming follows the active model route instead of replaying through the initial provider/configuration after a switch or fallback. Queued stop events take precedence over due paid replays, queue overflow stops warming safely, and an outstanding run guard cannot keep a dropped warmer alive. Local startup health and embedding warm-up requests now observe cancellation, including with an unlimited startup timeout (`docs/llm-transport.md`).
- WebSocket TCP sockets, including proxy tunnels, now use the same TCP keepalive settings as HTTP sockets. Expired Codex sockets are closed outside the shared session-cache lock so their network writes cannot block unrelated sessions from accessing that cache (`docs/llm-transport.md`).
- The `/peers` panel now refreshes itself about every two seconds while open, so sessions that start or end in the checkout show up without pressing `r`. The selected peer stays selected, the panel holds still while a message is being typed, and an unavailable registry leaves the last board in place (`docs/session-coordination.md`).

### Added

- `dial benchmark --ablate-assistance` gains `ablate-structured_tools` (bash-only tool roster) and `enable-shake_before_summary` (elide before summarizing) rows, and machine profiles accept `assistance.bash_only` and `efficiency.compaction_method_order`, so the harness-design findings in arXiv 2609.20804 can be measured per model and context window. No defaults change (`docs/benchmarks.md`).
- Foreground turns suspend inference at a tool-free yield or `finish completed` while owned background jobs, live workers or side questions are pending. Completion/messages, user input and stop boundaries resume the existing lifecycle without model polling; explicit services, approvals and verification requirements are unchanged. Worker and side-question waits reuse the platform wake channel (`docs/agent-loop.md#event-driven-continuation`).
- Peer messages are delivered when delivery is safe instead of at a turn boundary. A turn suspended on background jobs, live workers or side questions now resumes as soon as fresh peer mail arrives (the awaited work keeps running), and messages sent from the side pane during a turn go straight to the peer's inbox instead of waiting for the turn to end (`docs/session-coordination.md`).
- The parent now monitors the subagents it started. A running worker's status carries `running_secs`, `idle_secs` and `health` (`active`, `slow` or `stalled`), derived from a new `updated_ms` stamp that worker progress and tool starts write. A worker silent for `task.stall_secs` (default 300, the remote idle timeout; 0 disables) is flagged `stalled` once with a background notice, and a `task` `wait` stops early for it without cancelling anything; a worker still progressing after three times that run time is `slow` (`docs/subagents.md`).
- `task` actions that do not spawn (`status`, `wait`, `cancel`, `peek`, `close`) no longer build the child tool harness, and the worker evidence audit counts cited file lines by streaming instead of reading whole files.
- Tool failures derive typed effect/retry recovery state from controller-owned execution facts and render the retry requirement in model-visible diagnostics, preserving committed work and permission boundaries.
- `/image settings` for MLX-Serve models has a **Layer weights** row (`image.models.<key>.cond_weights`): per-tapped-text-encoder-layer conditioning weights, comma or space separated, with any count (3 for FLUX.2, 12 for Krea) sent as `cond_weights`; the server validates the count for the model.
- In the `/watch` side pane's **Peers** tab, `Enter` opens the chat history between this session and the selected peer: messages sent and received since the session started, with mail still queued for the agent marked unread. `m` replies from the chat (`docs/terminal-interface.md`).
- Opt-in **Allow layer weight edits** under Image generation settings (`image.allow_weight_edits`) and the approved `image_weights` tool: inspect checkpoint tensor names and scale exact floating-point tensors into a separate safetensors file, preserving source, metadata and unselected bytes. Source-hash validation, finite-value checks, ordinary path authorization and no-overwrite publication apply; no implicit quantized-bit edits or MLX-Serve reload (`docs/image-generation.md`).
- Stream rules can defer instead of interrupt: `interruptMode` (`always`, `prose-only`, `tool-only`, `never`) chooses which matches stop the inference; other matches keep the reply and remind the next request. Judged `question` rules ask the judge role about each completed reply (`portable_rules.judge`, default `auto` = only with an assigned judge role) and never interrupt. `portable_rules.repeat_after_turns` lets a fired rule fire again. Every firing shows a notice (`docs/stream-rules.md`).
- `dial rules list` shows loaded rules and refused rule files; `dial rules test` reports which stream rules a sample text, reasoning or tool call fires, without a model (`docs/stream-rules.md`).
- `examples/benchmarks/cross_agent.py` runs benchmark suites through several agent CLIs (Dial and oh-my-pi `omp` in `cross-agent.toml`) with the same fixtures, prompts, model, thinking level and independent checks. It reports pass rates, wall time, tokens and tool calls side by side, excludes Dial-only checks from every score, keeps each turn's raw output beside the report, and accepts per-agent environment overrides such as an isolated `DIAL_HOME` (`docs/benchmarks.md`).

### Removed

- Runtime plugins and Python extensions are gone: the `dial plugin` CLI, `/plugins`, the Plugins tab and plugin entries in `/extensions` marketplaces, `--ext-flag`, plugin tools, commands, panels, UI slots and observer events, the bundled `dial_extensions` SDK and its examples. Saved `[extensions]` settings are dropped on load. Installed plugin directories under `~/.dial/plugins` are no longer read and can be deleted. Lifecycle hooks, MCP servers, `[tools.*]` custom tools, skills and the Rust embedding SDK (`extensions::ExtensionHost`) are unchanged (`docs/extensibility.md`).

### Changed

- `/omfg` is renamed `/rule`. It still drafts a stream rule from a complaint and saves it after review (`docs/stream-rules.md`).
- With `verification.automatic_checks` off, the completion gate now runs the applicable focused checks itself when a final answer arrives with unverified edits, using the `check` tool's approval and freshness path. A pass accepts the answer without a reminder round; a failure keeps the single reminder and includes the observed output. Readonly approval, deny rules, deadlines and cost caps still prevent the run (`docs/agent-loop.md`).
- Efficiency-enabled sessions use shorter built-in engineering/workflow guidance and a bounded, searchable deferred MCP index instead of repeating the full MCP tool inventory on every request. Callable tools, approvals, visual verification and operator-owned prompts remain unchanged (`docs/agent-loop.md`).
- Print mode (`dial -p`) no longer offers the `ask` tool. It has no human input channel, so every question was refused anyway; the schema no longer rides on each request. Interactive, RPC and ACP sessions are unchanged.
- When `write` refuses to overwrite an existing file that was not read, a file of up to 200 lines and 16 KiB is now shown in full in the refusal and counts as read. The next `edit` against that tag can replace it without a separate `read` round. Nothing is written by the refused call, and larger files keep the plain refusal.
- MCP server instructions are included only when the request offers a tool from that server. Deferred or disallowed servers no longer add unrelated setup suggestions and instruction text to every prompt; tool discovery and loading restore the relevant instructions without changing permissions (`docs/tools.md`).
- The default tool offer no longer carries `lsp`, `git`, `mcp_servers`, `session_search`, `peers` or `side_request` schemas on every request. They stay listed as loadable tools, `tool_load` enables them for the rest of the session, and task routing offers `lsp`, `git`, `mcp_servers` and `session_search` directly when the request names their work. `working_state` and `codebase_memory` stay offered. Pinned `[harness] tools` lists, hermetic runs and worker selections are unchanged. The `bg` and `task` descriptions are shorter, and the duplicated MCP routing paragraph is gone from the system prompt. In the default-offer test fixture, the serialized schemas shrink from about 49 KB to 37 KB (`docs/agent-loop.md`).
- Print mode (`dial -p`) starts connecting configured MCP servers before the session and agent are built, the same background pass interactive startup already uses, so a slow server no longer delays the first model request. Tool availability is unchanged: the registry still waits for each server's result before offering its tools.
- The skill rule asks the model to load a matching skill in the same response as its first reads, not as a separate round.
- Releases are gated before tagging, not after: `scripts/release.sh` refuses unless `HEAD` matches `origin/main` with a successful CI run, and runs the new `make preflight` (CI's test-job gate locally, using the system temp directory and the real-terminal smoke scripts). CI also checks both musl release targets on every push, keeps its build cache after a failing run (macOS runs had been rebuilding everything from scratch), and saves caches only from `main`; the release no longer repeats CI's Windows contract job (`docs/release-and-install.md`).

### Fixed

- Request-tail task-context and advisory-note markers (`dial_task_context`, `dial_guidance`) are now stripped like other harness bookkeeping before Chat Completions requests and training capture. Previously they reached the provider and made harvested training samples fail validation as malformed (`skipped_invalid`). An offline integration regression covers the harvest path (`docs/improvement.md`).
- Bounded subprocesses that are cancelled, time out or exit now signal their process group a second time after the leader exits, while its PID is still reserved. On macOS a descendant forked during the first `killpg` could miss it and hold the output pipes open, so a cancelled command was intermittently reported with incomplete output after a 300 ms drain wait. The test-suite flake was reproduced outside Dial (about 7% of kills under load) and was not seen with the second signal.
- On Linux, sandboxed background jobs (`bg start` and `bash` with `pty: true`) are no longer killed as soon as the tool call that started them returns. bubblewrap's `--die-with-parent` uses a parent-death signal that fires when the forking _thread_ exits, and tool calls run on short-lived threads, so a job's first `bg input` found it `killed by signal 9`. Children are now forked by one launcher thread that lives as long as Dial, so the signal still fires when Dial itself exits. The `terminal-launch-recovery` smoke case caught this on Linux CI; a Linux unit regression covers a child spawned from an exited thread.
- OpenAI-compatible zero-output usage reports no longer falsely mark local prompt processing as generation and arm the 30-second silence watchdog. Positive output counts still mark generation, and real stalls remain recoverable. A deterministic parser regression covers zero, positive and missing output counts; live-host reproduction is unmeasured (`docs/llm-transport.md`).
- Tool reliability and usage statistics (`docs/plans/tool-reliability-and-stats.md`):
  - Test and unloaded-config runs no longer write rows into the real `~/.dial/stats.sqlite3`. Stats are keyed by the project directory under `projects/` and skipped when no project is loaded. Worker sessions are recorded in a new `worker_sessions` table so reports can separate them, and the session index syncs when a session ends. Subscription-billed requests (ChatGPT, Claude subscription, subscription OAuth) are recorded as such, and `dial stats` and `/models` show `subscription` for them instead of `unpriced` or `-`. Older rows are unchanged (`docs/share-stats-telemetry.md`).
  - `check` runs commands in the foreground, so a check that outlasts `shell.auto_background_secs` reports pass or fail instead of an error. `codebase_memory` at its 128-topic cap names stale topics to forget, and workers are only told to `recall`.
  - `edit` hashline errors name the corrected operation for empty `PUT` bodies or sections, and an empty tag quotes the latest read. `message` to a finished worker returns a non-error "finished" receipt, and unknown recipients list the live roster. `grep` accepts `limit` as `max_results`. Peer scopes accept a leading `./` and a trailing `/`.
  - `lsp` finds `rust-analyzer` through `rustup which` (no auto-install) and resolves pyenv shims to the active version or skips them. Its not-found error lists the directories it searched. `dep_source` may read Cargo registry/git checkouts and the Go module cache under Strict sandboxing; denied paths still win (`docs/tools.md`).
  - `bg` port readiness for unsandboxed jobs probes loopback listeners the job owns without network permission. `web_fetch` refusals for localhost point to `browser` or `curl`, and reading a session transcript path points to `session_search`.
  - `bash` puts a short digest of the first error lines and `file:line` locations before the output of failed cargo, pytest, go test and package-install runs whose first error sits deep in the output. Silent exit 1 from grep/rg, `git grep`, `git diff --quiet`, diff, test and similar commands now states its conventional meaning. The error status is unchanged.
  - `browser` tab errors list the open tabs and say that tabs do not survive a browser restart.
  - A direct call to an eligible tool that was not offered loads it and is validated against its schema in the same round. A valid call runs through the normal approval and sandbox path; an invalid one is refused with the schema (`docs/tools.md`).
  - Not changed: the macOS `__eh_frame section too large` linker warning on debug builds. `-Wl,-no_compact_unwind` silences it but made a test program abort on panic, and debug-info settings do not shrink the 21.6 MB unwind table below the 16 MB limit, so no setting was adopted. Compaction was measured over 712 compactions and left unchanged.
  - Effects on live-model error rates have not been re-measured yet.

- Local tool-call recovery is broader. DeepSeek (`<｜tool▁call▁begin｜>` with a JSON fence) and Kimi K2 (`<|tool_call_begin|>functions.NAME:IDX<|tool_call_argument_begin|>`) calls are read from plain text, with their section markers removed, and are hidden from streamed output. A call that closes a reply's reasoning when there is no answer text is lifted on local endpoints only. Text-call detection (`looks_like_text_call`) now accepts any spacing, code fences and every dialect the parser knows, sharing the parser's opener list, so such replies reach the constrained retry or the nudge instead of ending the turn. Tool names with `default_api.`/`tools.` prefixes, a `:N` index, or a case/`-` difference from exactly one offered tool resolve to it. A llama.cpp server reporting a chat template without native tool support starts at the minimal tool set instead of waiting for failures (not saved to `local-profile.json`) (`crates/dial-llm/src/llm/text_tool_calls.rs`, `crates/dial-agent/src/agent/base/helpers.rs`, `crates/dial-agent/src/agent/run/tool_compat.rs`, `crates/dial-agent/src/agent/model/local_profile.rs`, `docs/tools.md`, `docs/agent-loop.md`, `docs/benchmarks.md`).
- vLLM and SGLang servers on loopback or private hosts are recognised from their `/v1/models` list (`owned_by`): their `max_model_len` is the planned context window, they receive the thinking switch and repetition/presence penalties, and they use the `json_schema` constrained retry. Pythonic tool calls (`[read(path="a")]`) are lifted on local endpoints when the whole reply is a list of calls to offered tools. Replies whose tool calls Dial had to read out of text are counted per model, and two of them in a session produce one notice naming the server's tool-parser option. Ollama and LM Studio models that report no native tool support start at the minimal tool set, like the llama.cpp case. All of this is from the servers' documented formats and mocked responses; it has not been run against live vLLM, SGLang, Ollama, LM Studio or llama.cpp servers (`crates/dial-llm/src/llm/catalog.rs`, `local_hints.rs`, `local_server.rs`, `text_tool_calls/pythonic.rs`, `crates/dial-agent/src/agent/model/local_profile.rs`, `docs/agent-loop.md`, `docs/tools.md`, `docs/benchmarks.md`).
- GLM-4.5 and later tool calls are now read from plain text when the local server does not parse them. `<tool_call>NAME<arg_key>K</arg_key><arg_value>V</arg_value></tool_call>` used to become a malformed call with an empty name, so the model was told its call was unreadable; it now becomes a structured call (values are raw text, objects and arrays parsed, as for Qwen3-Coder). A block cut off inside a pair stays malformed and is never executed (`crates/dial-llm/src/llm/text_tool_calls.rs`, `docs/tools.md`).
- The test suite no longer hangs. A test whose model request failed unexpectedly slept through up to ten 5-minute automatic retry waits (`agent::tests::local_prefill_silence_is_not_cancelled_by_the_generation_watchdog` stalled for over 30 minutes). Test builds now default to a 20 ms interval; tests of the interval set it explicitly (`crates/dial-llm/src/llm/provider.rs`). The failure behind it was real: with an unlimited request timeout, draining the end of a finished reply could wait forever, because the reply's terminal deadline was applied only to reads that ureq labels as response phases. The deadline now bounds every read, and a later grace window can only shorten it (`crates/dial-llm/src/llm/cancel.rs`). Two timing-sensitive tests no longer fail under a loaded parallel run: the stalled-WebSocket fixture waited 5 s for the client's close, and the RPC lifecycle tests allowed 5 s to start a `dial` process.
- A tool call that sends a list of strings as the list's JSON text without its brackets (Claude sent `find` `"grep_keywords": "calc\", \"add"` for `["calc", "add"]`) is decoded into the list instead of failing validation. This happened in 2 of 4 `find` errors in a cross-agent benchmark run. Only text that decodes into two or more strings is converted; any other string for a list stays a type error and is never split or guessed (`crates/dial-agent/src/agent/run/tool_compat.rs`).
- A provider that answers before it has read the whole request, then closes the connection (a rate limit, an oversized or rejected body), no longer surfaces as `io: Broken pipe (os error 32)` after about 0.1 s. Dial now stops sending, reads the early answer, and reports the real status and `retry-after` hint, so rate limits wait as long as the server asks instead of retrying blind. On macOS, the bytes the server sent before resetting the connection are read even though the reset socket refuses timeout options (EINVAL). A close with no answer remains a retryable connection error (`crates/dial-llm/src/llm/cancel.rs`, `crates/dial-llm/src/llm/cancel/tcp.rs`).
- A connection-level failure before any response (connection refused or reset, broken pipe, DNS or connect timeout) is retried once after 2 seconds on a fresh connection instead of after the ordinary 5-minute wait; later attempts keep the configured interval and server `retry-after` hints still win. The first retry notice no longer promises "growing waits" and names `/retry` (`docs/llm-transport.md`).
- Devin reuses its `GetUserJwt` session across requests until shortly before the user JWT expires, instead of authenticating before every turn; an authentication failure discards it. Cursor sends a request's appends and 5-second heartbeats over one reused connection instead of a new connection each (`docs/llm-transport.md`).
- Codex and GitLab Duo Agent WebSockets now honour `ALL_PROXY`/`HTTPS_PROXY`/`HTTP_PROXY` and `NO_PROXY` through an HTTP CONNECT tunnel, as HTTP requests already did; previously they always connected directly (`docs/llm-transport.md`).
- Prompt-cache warming replays make one attempt bounded to 120 seconds; a failing replay no longer runs the full provider retry schedule with no time limit in the background.
- Compaction preparation now reserves for regenerated evidence notes, exact session state and provider-token calibration before requesting a summary. Portable summaries choose complete retained groups by the available budget rather than a fixed window fraction, and reject an impossible newest group without spending a summary request. Final live-request validation and continuation policy remain authoritative (`docs/agent-loop.md`).
- Anthropic context sizing now also consults bundled model metadata when discovery has not supplied a capacity. Known models such as Sonnet 4.6 no longer fall back to a 32k window and trigger premature compaction. Explicit user caps and custom-endpoint limits are preserved (`docs/provider-catalog.md`).
- Switching providers with `--provider` no longer carries the previous route's URL, protocol, credential environment variable, headers or account pin into the new provider. Explicit `--endpoint` overrides and same-provider custom routes remain supported, including across settings reloads (`docs/configuration.md`).
- A round that ends with an accepted `finish` no longer sends an extra advisor live-review or automatic-escalation request, whose advice had no later request to reach. A completed outcome still gets the completion review (`docs/improvement.md`).
- Image generation no longer rejects valid provider results just because their format differs from the output extension. Dial converts PNG/JPEG/WebP locally when needed, including saving MLX-Serve results as JPEG/WebP; matching formats keep their original bytes. Approval, bounded decoding and no-overwrite guarantees remain unchanged (`docs/image-generation.md`).
- A live worker's `message` to `parent` is no longer held back by the parent's own `task` wait: the wait now stops early, keeping every worker running, and the message reaches the parent's next request. While idle with workers running, the terminal shows such messages within about a quarter second instead of up to two seconds. Messages to a parent still never start a turn on their own (`docs/subagents.md`).
- Hosted OpenAI and Anthropic requests are no longer cancelled with "Silent inference detected" while the model reasons silently before its first or next streamed event. For remote routes, the `[request_recovery] silence_secs` watchdog now waits at least as long as the transport's stall limit (`remote_model_idle_timeout_secs`, default 300 s), which already retries genuine stalls. It does not fire at all when that limit is `0`. Local routes keep the configured limit. Responses output-item lifecycle events now also count as watchdog activity (`docs/tools.md`).
- Hardening: the sandbox network proxy closes a tunnel 30 s after its upstream side ends instead of waiting indefinitely for an idle client, backs off on failed `accept` instead of spinning, caps Linux bridge connections like the proxy listeners, and treats 6to4 (`2002::/16`) addresses by their embedded IPv4 endpoint so private or loopback targets cannot be reached through them. WebSocket proxy tunnels split their connect budget across resolved addresses, so a blackholed first address no longer consumes it, and a refused tunnel reports the proxy's status line. Pythonic tool calls with a repeated dictionary key are refused like repeated keyword arguments. ACP client file requests refuse a non-UTF-8 path instead of panicking. A failed `--output-schema` correction turn in print mode still emits the final result event (`crates/dial-tools/src/tools/exec/sandbox/netproxy/`, `crates/dial-llm/src/llm/ws_proxy.rs`, `crates/dial-llm/src/llm/text_tool_calls/pythonic.rs`, `crates/dial-app/src/rpc/client_fs.rs`, `crates/dial-app/src/app/mod.rs`).

## [0.2.9] - 2026-10-29

### Added

- Opt-in idle session preparation: local one-token prefix warming, explicitly approved language-server source preparation and offline locked Cargo checks. All activity defaults off; no hosted fallback, model download or final-verification credit (`docs/session-preparation.md`).
- Explicit native paid OpenAI/Anthropic provider batches with private restart-safe submit/status/results/cancel records and review-only archive summary snapshots. No scheduler, subscription-token routing, automatic submission or application of generated text (`docs/provider-batches.md`).
- Explicit finite-lifetime restart-surviving Unix pipe jobs, owned by a private helper instead of the calling session. Ordinary background jobs remain session-owned; reconnect never replays commands, installs services or grants additional permissions (`docs/background-services.md`).
- Opt-in bounded parallel isolated candidate generation/evaluation through `solve.concurrency` (default 1), and byte-validated single-file native read/grep preparation under the existing disabled speculation flag (`docs/async-candidates-and-reads.md`).
- Opt-in finite exact batch approvals, conservative dependency scheduling for disjoint native operations, and controller-owned background focused checks with freshness barriers. No saved permissions or experimental settings are enabled automatically (`docs/async-execution.md`).
- First-class trusted Python extensions: bundled SDK for Python 3.11+ commands, hooks, panels, autocomplete, custom tools and protocol-2 actions; `dial plugin new`/`check` authoring commands; explicit install/update prepares a per-extension virtual environment and declared dependencies. Python must already be installed. Model-callable plugin tools retain approvals, versioned contracts and session ownership; state is explicit and Python plugins are not sandboxed (`docs/python-extensions.md`).
- Expanded Python extension API: controller-mediated tools, owned tasks, bounded active-model requests and selected conversation context; session workers with polled subscriptions and progress; revisioned declarative workspace views; typed user/workspace settings, credentials, shortcuts, public presets, scoped profiles and approval workflows. Added temporary `dial plugin dev` reload previews, compatibility/dependency-lock checks, diagnostics and three dependency-free example packages. Explicit trust and all existing approvals still apply (`docs/python-extensions.md`).
- Explicit cross-model session teaching: retain bounded successful request/target observations from local or hosted model A, switch to local model B and run `/improve session` (or name a target selector). Approved source examples keep their identities, use the existing curation and sealed evaluation gates, and never count as B's measured live performance. No automatic training or activation (`docs/improvement.md`).
- Experimental evidence foundation: immutable artifact-backed citations, parent attribution, optional original-source snapshots and freshness checks, explicit coverage and uncertain clock alignment. The `evidence` tool captures/reopens/compares/refines retained data; media reads and approved monitor matches emit citations. Session export/relocation and GC follow bounded manifest dependencies without granting access or verification credit (`docs/evidence.md`).
- Source investigation tools: document structure and content/layout revision observations, timestamped whisper.cpp file audio with retained clips, reproducible CSV/JSON/XLSX calculations and linked charts, attributed comparison findings and hypothesis/experiment records, and the `/evidence` terminal workbench. Bounded video frame investigations require `experimental.video_analysis = true` (off by default because image-token cost varies). All outputs retain existing evidence trust and authorization boundaries (`docs/evidence-investigation.md`).
- Extended source investigations: region-cited image/diagram annotations and coordinate OCR, explicit scanned-PDF pages, clock-aware event timelines, row-linked distribution/trend/correlation charts, expectation-versus-observation checks, persistent research notebooks, channel-preserving audio signal measurements, and human-approved live inspection budgets. Video remains opt-in; measurements, interpretations and verification remain distinct (`docs/evidence-investigation.md`).
- Agent guidance now asks models to inspect schema, units and coverage before conclusions and to make targeted rechecks for ambiguous audio, OCR and conflicting revisions; guidance is not proof of compliance or accuracy. Document inspection exposes workbook sheets and unevaluated formulas; citation-scoped `evidence_search` combines local lexical retrieval with optional configured-model reranking while preserving source locations and limitations (`docs/evidence-investigation.md`).
- Structured data now supports attributed dictionaries and identifier checks, explicit whole-source selection, nested JSON Pointer/JSONL rows, bounded relational joins, dimension-checked unit conversions, strict date/offset parsing and exact decimal-string sums. Added reproducible adversarial interpretation fixtures and offline grader tests; these are not a measured live-model accuracy claim.
- Experimental system investigations: bounded local runtime trace/CPU profile analysis, redacted HAR/API conversation observations with OpenAPI response-status comparisons, and read-only SQLite schema, query and query-plan inspection. Sources and results retain evidence identities; no live capture, remote database access, application execution or causality/verification credit (`docs/system-investigation.md`).
- Approved application monitoring: expiring one-shot watches on Dial-owned background output or existing workspace log files can wake an idle terminal agent to diagnose and repair within the current task and permissions. Every start/rearm requires explicit approval; no external process takeover or automatic restart (`docs/application-monitoring.md`).
- Foreground application monitoring on Unix: `dial run --name web -- pnpm start` preserves interactive PTY input, resize and Ctrl-C while capturing bounded private output for explicitly approved, future-only `monitor` watches in another session of the same project. Watches never own or stop the app; restart, capture loss and wrapper death disarm observation. Windows currently refuses the wrapper (`docs/application-monitoring.md`).
- Images picker discovery for direct OpenAI, xAI and MLX-Serve image models, plus native Gemini, explicit Vertex/Imagen, Black Forest Labs, ComfyUI workflows, fal queues and Replicate predictions. Per-model provider inputs and workflows are editable in image settings; generation stays approval-gated with bounded polling, no submission retries and credential-free output downloads (`docs/image-generation.md`).
- Automatic OpenAI image routing now defaults to `gpt-image-1.5` instead of `gpt-image-1`; explicitly selected models remain unchanged. Catalog discovery does not establish account access or a successful generation.
- Collaborative hashline edits coordinate writers before reading current text, preserving explicit anchor checks during races. Atomic batch conflicts return fresh local context across files and mappings for unchanged anchors; preserved read witnesses and range-selective change notices reduce unnecessary rereads without granting unseen-source access (`docs/tools.md`).
- Compact model-only file handles are issued automatically for native file/search result paths and expanded before normal policy checks; user tool views retain actual paths, and session resume preserves handle identities. Successful complete Cargo/Rust test output omits recognized progress while preserving diagnostics/counts and a full-evidence link. Exact redundant read-only results share cache-aware context filtering without deleting history (`docs/tools.md`).
- The interactive terminal checks for newer Dial releases in the background at most once a day, caches the answer and offers `/update` when an executable update plan is available. Strict/network-off sandboxes skip the check, and print/protocol modes show no notice. `dial update` and `/update` can install verified release binaries, run Homebrew/Cargo updates, or fast-forward and rebuild an available source checkout with `make update`; dirty tracked source files are refused and an already-current version skips reinstalling. Cargo uses the Git install route, not crates.io, and `/update VERSION` passes `--version`. Nix and unsigned builds whose original checkout is unavailable retain manual instructions rather than attempting an unverifiable binary update (`docs/release-and-install.md`).
- `/watch` now opens the live side pane automatically in tmux, Zellij, WezTerm and kitty (with socket remote control) as well as iTerm2. When no supported terminal is detected, or the split fails, it prints the exact `dial … watch SESSION_ID` command to run in another terminal. GNU screen is detected and refused with a reason (`docs/terminal-interface.md`).
- The `/watch` side pane is now a tabbed dashboard for session activity and ongoing work: **Feed** (edits, advisories, reviews, turn outcomes, screenshots), **Plan**, **Jobs** (`bg` processes and slash-command jobs such as `/update`, with output), **Workers**, **Threads** (`/btw`) and **Peers**. From the pane you can stop a job, cancel a worker or a streaming side answer (each confirmed with `y`) and message a peer; approvals stay in the main window. While it is attached, slash-command output and the pinned worker block move to the pane, and the conversation keeps one-line status. `--once` and redirected output still print the feed. The feed's turn entries now read `completed`/`failed` instead of internal names (`docs/terminal-interface.md`).
- New `art-to-ui` example skill (`dial skills import ./examples/skills/art-to-ui`): generate art with `/image` or `image_gen`, then build and screenshot-check the page around it (`docs/image-generation.md`).
- The `task` tool accepts an optional `isolation_backend` (`auto`, `clone`, `overlay`, `worktree`, `copy`, `projfs`) per task or batch item. It overrides `[isolation] backend` for that worker only and implies `isolation: "copy"`. A backend that can't run here refuses the whole call before any worker starts, never falling back. Sessions recorded before the property still resume (`docs/subagents.md`).
- New `cost` status-line segment, for example `$0.0412 turn · $1.20 session`. It updates live during a turn, settles to the exact per-turn ledger figure at the end, and stays hidden when the cost is unknown or zero (local and subscription models). It is on in the default, `nerd`, `ascii`, `compact` and `full` presets (`docs/terminal-interface.md`).
- Bare `/peers` now opens a peers panel. It shows this session and every live peer with phase, summary, claims (overlaps marked ⚠) and unread mail. `Enter`/`m` messages the selected peer, `r` refreshes and `c` clears your claims. `/peers list` prints the old text listing, and the other subcommands are unchanged (`docs/session-coordination.md`).
- `/undo N` undoes the last N turns and restores their file changes; bare `/undo` still undoes one. `/rollback 0` is now refused up front (`docs/tools.md`).
- The browser tool installs bun when it needs to and finds none (`DIAL_BUN`, then Dial's own install, then `PATH`), after approval, using the existing `bun` setup recipe. If you refuse, the error names `/setup bun yes` (`docs/execution-and-web.md`).
- The palette's "Manage ongoing work" goal now includes `/watch`.

### Fixed

- Speech input now defaults to press-to-talk with silence-ended recording and automatic normal-turn submission, rather than interpreting a tap as a short held recording and leaving every transcript unsent. Voice settings expose hold-to-talk, review-before-send and spoken replies; speech during active work queues after the turn, and starting capture stops reply playback (`docs/voice.md`).
- Microphone capture now stops before segment recognition begins, so slow transcription cannot delay release/deadline handling. Queued audio remains available within the configured recording cap, and cancellation still discards the transcript (`docs/voice.md`).
- Ordinary automatic provider retries now wait five minutes (bounded by `retry.max_delay_secs`) while preserving server minimum-delay hints, attempt limits and failover. During a turn, `/retry` skips a pending retry wait immediately, including a server-requested delay, without cancelling the turn or queueing input; its idle failed-turn retry behavior is unchanged (`docs/llm-transport.md`, `docs/composer.md`).
- Question dialogs now submit Other/custom input on Enter instead of returning to the choices; multi-question dialogs advance to the next question, while notes still save without submitting (`docs/terminal-interface.md`).
- Model settings now page by the visible list height, and section navigation reaches local setting suggestions before wrapping back to the first section (`docs/terminal-interface.md`).
- Removing a `/queue` picker row now takes a second `Delete`/`x` press on the same row, and the first press names the item; any other key cancels, and `Backspace` only edits the search instead of removing the selected message (`docs/terminal-interface.md`).
- In model downloads, `Backspace` with a result selected now edits the query and returns focus to it rather than doing nothing. Saving a provider API key without a base URL now explains why instead of silently ignoring Enter. Extensions panel errors from the controller show as a failed job, and a later neutral notice clears that failure.
- Reduced built-in lean prompt overhead to preserve response headroom on small context windows. Default manual compaction of an already-safe history within the configured keep-recent budget is now a no-op instead of attempting summaries that cannot reduce it (`docs/agent-loop.md`).
- Fixed dictation discarding queued microphone audio when recording stops, and distinguished missing/short recordings from undetected speech and empty transcription results. The disabled-input notice now names the actual Voice → Dictation setting (`docs/voice.md`).
- Updated CI and release workflows to SHA-pinned Node.js 24–based `actions/checkout` v5 and `actions/setup-python` v6, removing their Node.js 20 deprecation warnings.
- After a stream-journal append fails (for example because the disk is full), the next turn retries the writer instead of retaining the old error forever. Recovery preserves committed frames, discards only the failed append's partial row and refuses removed or replaced journals; it does not replay tools or recover unpublished output (`docs/terminal-interface.md`).
- Voice settings now ask before installing a missing local backend, prepare its runtime and required model, and select it only after successful setup. Cancellation or failure preserves the previous backend (`docs/voice.md`).
- Silent-inference recovery now defaults to 30 seconds instead of 120. Anthropic lifecycle and signed-thinking activity reaches the agent watchdog, so that hidden activity renews the silence timer instead of producing a false stall; keepalives and usage-only updates still cannot hide a stall. Explicit configured silence limits remain unchanged (`docs/tools.md`).
- Automatic language-server provisioning now uses normal npm global, uv tool, Go, rustup and Homebrew destinations rather than redirecting new servers into Dial storage. Approved first use detects existing package-manager bins outside `PATH`; custom and existing local installations remain unchanged (`docs/setup.md`).
- Ingestion paths now expand compact handles before format detection and share authorized bounded source capture, including added workspace roots. Rich document workers consume captured bytes and extraction caches detect same-size rewrites even with restored timestamps. Legacy HEIC/video/PDF-image reads require explicit converter authorization; PDF rendering applies pixel and output bounds during conversion (`docs/tools.md`).
- On macOS, Option+V starts/stops dictation even when the terminal sends `√` instead of an Alt key event. The fallback follows the active voice binding; bracketed paste remains literal (`docs/voice.md`).
- Every Option/Alt application shortcut now has a default that needs no Option key, since macOS terminals type symbols for Option+letter: `Ctrl+Q` queues a follow-up, `Ctrl+L` repaints, and `F2` model selector, `F3` roles, `F4` providers, `F5` show/hide tools, `F6` worker hub, `F7` latest worker, `F8` next favorite, `F9` dictation. Editor redo adds `Ctrl+6`. A key you bind to an editing or list action is no longer shadowed by an application default in the composer (`docs/terminal-interface.md`).
- Windows: `Ctrl+G` falls back to Windows PowerShell when PowerShell 7 (`pwsh`) is not installed. `Alt+V` attaches clipboard images, because Windows Terminal handles `Ctrl+V` itself and drops image-only clipboards. Dictation moves to `F9`. `Ctrl+Q` replaces `Alt+Enter`, which Windows Terminal uses for fullscreen. The HTTP header editor saves with `Ctrl+S` as well as `F10`, which GNOME Terminal takes for its menu (`docs/terminal-interface.md`).
- `/models` → **Images** now lists the direct Gemini API's image models (`gemini-3-pro-image`, `gemini-3.1-flash-image`, `gemini-3.1-flash-lite-image`, `nano-banana-pro-preview`, `gemini-nano-banana-2.1` and the `-preview` ids), not only `gemini-2.5-flash-image`; they generate through the native Gemini transport with your Gemini key. A saved model catalog from an earlier version picks them up when loaded, without a manual rescan (`docs/image-generation.md`).
- Command results on the launch screen are visible: the first command that prints something (for example `/add-dir`) restores the normal conversation instead of leaving its answer in scrollback behind the full-height home. Text that starts with `/` but is not a command, such as a pasted path `/Users/me/notes.md`, is now sent as a message instead of failing with "unknown command"; paths no longer open the command menu or get completed into a command on `Enter` (`docs/terminal-interface.md`).
- Test-writing guidance now favors compact, risk-driven suites: extend existing coverage, group equivalent cases, test distinct behavior and important boundaries, and isolate deterministic test state. Main/lean prompts, implementation/tester roles and the test-runner skill discourage redundant one-off cases, brittle prose/source assertions and test-count quotas without removing useful coverage (`docs/subagents.md`).
- Context filtering consolidates exact successful read-only duplicates under pressure without waiting for a large pruning batch. Short observations and repeated harness notices no longer expand into larger placeholders; full artifacts, failures, mutations and the newest result remain intact (`docs/agent-loop.md`).
- Images rendered by `visual`, `video`, `evidence` and derived-media `read` (SVG, HEIC, PDF pages) now reach vision models in normal parent and worker turns. One shared capture rule replaces the tool-name list that only covered `browser` and `computer`; the tool's description text is kept as the result, and a failed attachment no longer discards it (`docs/tools.md`).
- `monitor` watches on a busy `bg` job no longer disarm with a spurious "output overrun" after more than 32 KiB arrives between idle polls. Output is scanned forward from the cursor; only bytes the bounded ring really discarded count as loss (`docs/application-monitoring.md`).
- Under context pressure, old large results from the bounded read-only investigation tools (`data`, `database`, `document`, `network_inspect`, `runtime_inspect`, `timeline`, `evidence_search`, `audio`, `visual`, `video`) are replaced by artifact pointers like `read` and `grep` results. Tools that also record state keep their results verbatim (`docs/agent-loop.md`).
- The file-handle registry is journaled to the session only when it changes, instead of after every tool result.
- Tool routing no longer loads `investigate`, `research`, `monitor`, `timeline`, `reality`, `perception`, `video` or `workbench` schemas just because the request uses those everyday words; name them in backticks or with "tool". `monitor` routes for real runtime intent ("check the app logs for errors") and no longer for coding tasks that mention a server or watch mode.
- Complete retained background pipe output and completion notifications now reuse shell minimization on success or failure. Recognized Cargo progress and passing Rust test noise are removed without losing diagnostics, failures, totals or raw artifacts; partial/delta and terminal output stay unfiltered (`docs/agent-loop.md`).
- Automatic codebase and persistent-note context abstain on conversational follow-ups and incidental overlap, without narrowing explicit recall. Side-request polls return delivery references instead of duplicating canonical answer messages; reporting guidance discourages repeated completion reports (`docs/agent-loop.md`).
- Automatic context relevance is now enforced for parent/child codebase context even with efficiency disabled, and for semantic/Hindsight automatic recall using the current human subject rather than prior assistant or synthetic worker reports. Changing bundles no longer repeat unchanged revision-sensitive note/source records; explicit recall keeps its broader scope (`docs/memory-and-learning.md`).
- Model-facing coordination and output avoid redundant noise: delivered successful worker/pool reports keep recovery pointers instead of repeating narratives, automatic peer rosters are bounded and overlap-prioritized, homogeneous Cargo-check sequences share conservative filtering, and retained successful hashline edits omit equivalent diff duplication. Handoffs bound recent file inventories; historical read-only diagnostics condense only after an exact retry with explicit success/effects metadata. Raw evidence, failures, warnings, approvals and verification distinctions remain available (`docs/agent-loop.md`, `docs/subagents.md`, `docs/session-coordination.md`).
- Large Git status inventories return exact counts and bounded path samples with full artifact recovery; status accepts the existing path filter. Skills support authored compact entrypoints with bundled references and reject partial instruction bodies rather than silently truncating policy (`docs/agent-loop.md`).
- Automatic image generation no longer silently hides `image_gen` from Opus and other chat models when no image role or automatic service is available. Calls report missing provider setup instead; explicit image-route errors, automatic opt-out, credentials and approval requirements remain unchanged (`docs/image-generation.md`).
- `/models` → **Images**, the image role picker and `Ctrl+A` now offer ChatGPT plan models even though their catalog omits the hosted image tool, so a ChatGPT subscription can generate images while main uses another provider. Generation still uses the approval-gated Responses hosted tool on the official endpoint, account access is verified only by the request, and an explicit `disabled` image-generation declaration still refuses the model (`docs/image-generation.md`).
- `/image edit SRC PROMPT` now writes `<source stem>-<prompt slug>.<ext>` next to the source, for example `kite-add-a-sun.png`, instead of a generic name in the project root (`docs/tools.md`).
- Plain-language questions about local runtime captures, HAR files and SQLite snapshots now offer eligible system-investigation tools without requiring tool names or inspection jargon. Coding/conceptual questions, tool allowlists and schema budgets retain their existing boundaries (`docs/system-investigation.md`).
- `/models` capabilities now match what requests assume. Anthropic's `capabilities` object (image input, thinking) and Gemini's `thinking` flag are read. Ollama's `/api/show` list sets tools, vision and reasoning. Hosted rows with no live capability fields (OpenAI, Anthropic, Gemini) fall back to the same bundled record the runtime uses, instead of showing unknown. A chat model that declares no tool calls is flagged in the detail line, because Dial's tools cannot run on it (`docs/provider-catalog.md`).

## [0.2.8] - 2026-10-28

### Fixed

- Terminal lifecycle checks wait for pasted input to render before submitting and use per-scenario model-discovery gates, avoiding lost Enter presses and premature discovery timeouts on busy runners.

## [0.2.7] - 2026-10-28

### Fixed

- Local-server shutdown tests distinguish exited Linux zombies from running processes, avoiding false failures while still checking that the failed server and its helper stop before retry.

## [0.2.6] - 2026-10-28

### Fixed

- Terminal lifecycle smoke checks wait for Dial's side-answer cancellation acknowledgement before inspecting the saved exchange, avoiding a race between provider disconnection and persistence.

## [0.2.5] - 2026-10-28

### Fixed

- Ordinary and detached Unix subprocesses now share the process-group spawn lock, preventing concurrent core spawns from inheriting unrelated output pipe writers on macOS and delaying cancellation EOF.

## [0.2.4] - 2026-10-28

### Fixed

- Desktop-disabled builds no longer compile unused native-only helpers; shared pointer coordinate mapping preserves gesture options without dead-code warnings.
- Linux atomic no-replace moves invoke the kernel syscall directly, avoiding a missing `renameat2` libc wrapper when linking musl release binaries while preserving no-clobber behavior.
- Fresh peer messages can wake completed replies as well as incomplete turns, so idle conversations can receive follow-ups. Wake-ups remain bounded, task-scoped and disabled for blocked, failed, interrupted or human-input-waiting turns (`docs/session-coordination.md`).
- Chat messages show UTC timestamps in live and resumed terminal transcripts. Turn footers display measured token speed when available (`docs/terminal-interface.md`).
- Release artifact validation checks the ELF identification bytes correctly for Linux x86-64 and arm64, with regression coverage for incorrect formats and architectures.

## [0.2.3] - 2026-10-28

### Added

- Project peers can guide the next step of an existing task and wake an incomplete task in an open terminal. Wake-ups are deduplicated, limited to three per user turn with a 30-second cooldown, and disabled with `coordination.auto_wake = false`; completed, blocked, failed, cancelled and human-input-waiting tasks stay asleep (`docs/session-coordination.md`).
- Inference latency reports now separate response wait, loading, prompt processing, generation, provider backoff and cancellation; local scheduling benchmarks measure batching and background overlap without paid model calls (`docs/configuration.md`).
- `/image generate <prompt>` runs `image_gen` directly with the typed prompt, under the usual approval, writing a new image file named from the prompt in the workspace root (`docs/tools.md`).
- `/image settings` sets per-model image generation settings, much like `/model settings` does for chat models. Every image API takes a default size. MLX-Serve adds steps, seed and LoRAs, chosen from `~/.mlx-serve/models/loras` with scales; OpenAI adds quality, background and moderation. Settings are saved under `[image.models.<key>]` and apply to every `image_gen` call for that model. The panel shows only the rows the model's image API accepts (`docs/configuration.md`).
- `image_gen` can edit an existing workspace image through the optional `image` argument, and `/image edit <file> <prompt>` runs one edit directly. MLX-Serve receives the source on its generations route, with the new **Edit strength** setting from `/image settings`. OpenAI Images (gpt-image models and dall-e-2) gets a multipart `images/edits` upload, and the Responses image tool gets the source as an input image. xAI, inline chat-image output and dall-e-3 refuse an edit before any request is sent. The source file is only read, and the result is written to a new file (`docs/tools.md`).
- Two new model roles, both with curated MLX defaults that one command downloads and assigns (`docs/model-vision.md`):
  - **`grounding`** finds a described UI element in a screenshot. It powers the `computer` tool's `target.locate(description)`, which returns screenshot pixels and never clicks, and the browser's `action=locate`, which returns viewport CSS pixels for `click_at`. Set it up with `/setup grounding`: UI-Venus-1.5-2B by default, or UI-TARS-1.5-7B.
  - **`image_embedding`** embeds text and images in one vector space. It powers the new read-only `image_search` tool (modes `text`, `similar` and `score`) and adds a prompt-similarity line to `image_gen` results. Set it up with `/setup image-embeddings`, which installs Qwen3-VL-Embedding-2B.

  Both roles also run on any OpenAI-compatible endpoint. A finished setup reloads the session, so the role applies without a restart.

- Settings rows that name something Dial can list now offer it instead of a typing field: model rows list discovered and downloaded models, and offer missing suggested local models as a confirmed background download that saves the setting only on success; provider and profile rows list configured names; program and folder paths open a file browser; known-value lists open a checklist; tables and arrays open a per-entry editor. `Ctrl-E` still types any value (`docs/terminal-interface.md`).
- Sessions in one checkout share build and test results. A check command (`cargo test`, `npm run build`, …) that another session already ran on an identical tree (same HEAD and uncommitted content) returns that result once instead of compiling again. If the other session's run is still going, this session joins it and is notified when it finishes. Shared results are labelled and never count as this session's own verification (`docs/session-coordination.md`).

### Changed

- Provider retry backoff is distinguished from the initial response wait. Experimental streaming dispatch recognizes explicit Anthropic, Bedrock and Responses tool-call completion, so normal-mode last/single reads can overlap the rest of the response without guessing from partial JSON (`docs/agent-loop.md`).
- `diagram` fences render plain ASCII line art (`->`, `|`, `v`, `+--+`) with box-drawing lines, arrowheads and rounded corners on a filled panel while keeping the source in ASCII. The advisory rule reaches the lean local prompt too and suggests unboxed diagrams for branching, looping or layered structure; a linear flow stays one sentence. No model-independent token-savings percentage is established (`docs/terminal-interface.md`).

### Fixed

- Release checks now accept the intentionally read-only `code_history` and `dep_source` tools for read-only subagents; coordination code and tests match the pinned Rust formatter.
- Linux installer detection respects the active libc even when musl development loaders are also installed. Cross-platform release checks compile Unix-only fixtures only on supported hosts and keep platform-specific Clippy clean.
- Idle cache warming now tracks accepted text-only/final requests as well as tool-call requests, and honors effective five-minute versus one-hour retention and provider refusal fallback (`docs/llm-transport.md`).
- `task wait`, `side_request wait`, `bg wait` and a foreground `bash` command not yet moved to the background now stop as soon as the user queues a message, so the message is handled promptly instead of after a long wait. Nothing is cancelled: the awaited work keeps running (`docs/agent-loop.md`).
- A shell command that repeats only a `cd`, `export` or `NAME=value` prefix of an earlier command (`cd crates/x && git status` after `cd crates/x && ls`) is no longer reported as an unchanged rerun.
- `message` sent to a project peer id, or as a broadcast with no live workers, now says to use `peers` (action=send) for other Dial sessions.
- An `edit` refused because its anchor lines had not been read shows those lines and says to re-issue it; the identical re-issue is no longer withheld by the failed-operation retry barrier.
- A failed shell command is no longer withheld by the retry barrier once the checkout has changed since it failed (different HEAD or uncommitted content), so a build broken by another session's file can be rerun after that session fixes it.
- Clipped build output keeps compiler errors and their locations ahead of warning locations, so 25 `--> file:line` lines under warnings no longer use the diagnostic budget before the `error[...]` line.
- Slash-command Tab/Right completion no longer wraps extension suggestions or their arguments in shell quotes, which broke slash-command dispatch. Quotes and backslashes supplied by the suggestion are preserved (`docs/extensibility.md`).
- Fixed a stdio MCP race where a fast server reply could arrive before local write completion was recorded, causing successful startup or tool calls to tear down a healthy connection. Cancellation and deadline teardown of genuinely blocked writes remain bounded.
- LM Studio vision models (native type `vlm`) are now marked vision-capable in `/models` and accept image input; text-only `llm` models are marked as such. Models LM Studio reports as trained for tool use are marked tool-capable; the rest stay unknown, since LM Studio still prompts tools to them.
- OpenRouter's Auto Router (`openrouter/auto`, `openrouter/auto-beta`) is no longer treated as an image-generation model. Its catalog row lists the output modalities of its whole routing pool, but image requests to it fail with HTTP 404 ("No endpoints found that support the requested output modalities"); assigning it to the image role now reports that it declares no image-generation capability before any request is sent.

## [0.2.2] - 2026-10-27

### Added

- Streamed `/btw` conversations run independently of the main turn, retain private history and interrupted prefixes, and can become full sibling conversations without changing the main branch (`docs/terminal-interface.md`).
- Focused worker transcripts now keep independent editable drafts and support worker-local `/model` and `/thinking` changes at request boundaries (`docs/subagents.md`).
- Managed worker pools support bounded `create`, `push`, `wait`, `peek` and `close` workflows with compatible backend/conversation reuse (`docs/subagents.md`).
- `--restore` reattaches safely resumable interrupted workers after opening their parent conversation, without resubmitting its main prompt (`docs/subagents.md`).
- Extension commands can open bounded declarative panels and receive typed submission, cancellation or unsupported outcomes; command-only plugins need no event subscription (`docs/extensibility.md`).
- Optional grapheme-safe streaming reveal (`ui.smooth_reveal`) and observed input/refresh/paint stall reports in `/debug performance` (`docs/tui-rendering.md`).
- `diagram` fences (` ```diagram Optional title `) render as framed, titled panels with tinted connectors on the code background; the agent is prompted to prefer them over prose for structure and flow, and `codebase_memory` findings keep them (`docs/terminal-interface.md`).
- The transcript tells activity kinds apart. Shell, code, edit and web calls with output are framed cards with facts on the bottom edge. Consecutive reads and searches fold into one `Read (N)` / `Search (N)` tree. Sent `message`/`peers` notes render as quoted `✉ IRC` lines with receipt chips. The workers card totals done, running and failed workers (`docs/tui-rendering.md`).
- `image_gen` is offered automatically when an image endpoint has a key (`image.auto`, default on): an OpenAI or xAI session provider generates with its own image model, otherwise `[image]` applies. The generated file is attached to the result so vision models can check and revise it, and image-creation requests offer the tool without a discovery round (`docs/tools.md`).
- Hardened `image_gen` with redacted availability diagnostics, explicit image-credential precedence, destination preflight before generation, bounded image decoding and portable regression tests; approval and no-overwrite guarantees remain unchanged.
- Image generation prefers the selected model when exact-model metadata declares image output, including account-scoped ChatGPT Responses hosted image generation, compatible inline-image chat completions and explicit Images API profiles. Dedicated image overrides, approval, bounded decoding and non-overwriting publication are preserved (`docs/configuration.md`).
- An `image` model role follows main when unassigned; the model picker adds Images and image-model downloads, with native MLX-Serve discovery and generation for downloaded image models (`docs/model-downloads.md`, `docs/model-routing.md`).
- Image generation is shared across chat models: automatic routing reuses configured image profiles and keyed provider defaults, and missing ChatGPT catalog metadata no longer hides its approval-gated hosted-image attempt. Explicit image overrides, disabled capabilities, account restrictions and no billing retries remain enforced (`docs/configuration.md`).
- The main agent can ask asynchronous, tool-free `side_request` questions over immutable conversation snapshots, with bounded concurrency, cancellation, automatic result delivery and completion tracking (`docs/subagents.md`).
- Long bash timeouts no longer postpone the configured automatic-background threshold, allowing independent work to continue; `shell.auto_background_secs = 0` still disables automatic handoff (`docs/shell.md`).
- Agent shell commands use a stable per-session Cargo target directory under workspace scratch space to avoid cross-session build locks, preserving explicit target-directory overrides (`docs/shell.md`).
- Independent per-provider authentication selection in `/providers`: explicitly use API-key or sign-in/subscription credentials while keeping both saved. Explicit routes never fall back to the other billing method; API-key removal no longer signs out Claude. Existing configurations retain legacy automatic selection until a method is chosen (`docs/provider-catalog.md`).
- `read` handles large images (downscaled, sources up to 64 MiB), SVG rasterization (`:img`), HEIC (macOS), video metadata, preview grids and frames, PDF page renders, `?q=` vision questions, http(s) URLs through the web fetch gate, and 7z/xz/bz2/zst/ISO/CAB/RAR archives with decode and size guards (`docs/tools.md`).
- `eval` runs JavaScript or Python (`language`), accepts `title`, and moves long cells to `bg` jobs; named `bash` sessions can background with their session state kept. Recorded `kernel` calls resume as Python `eval` (`docs/execution-and-web.md`).
- `dial session pack`/`unpack` and `/pack` produce verified portable session archives with side history, worker transcripts and artifacts; a moved-away source forks a sibling. Exports and `/dump` include worker transcripts; `/share` falls back to a gist and trims to fit (`docs/terminal-interface.md`).
- `/seance` and the `seance` subagent consult a recorded session or worker transcript read-only (`docs/subagents.md`).
- `/context` shows the last request's estimated token breakdown by category; `/debug memory` shows backend, recall-cache and last-recall details; the stats dashboard serves live, per-model, per-tool and request-trace views (`docs/terminal-interface.md`, `docs/memory-and-learning.md`).
- Print mode accepts `--image` (including `--image -` for stdin); RPC adds model/thinking control, session stats, command listing, export, host-provided tools and URI schemes, and OAuth sign-in (`docs/rpc-and-acp.md`).
- Plugin protocol 2: approval-gated actions, status/header/footer/title slots, composer autocomplete, declarative entry renderers and typed observed events including images on input and MCP notifications (`docs/extensibility.md`).
- Context discovery reads `AGENTS.local.md`, `GEMINI.md`, OpenCode instructions, Copilot instruction files and directories, legacy `.windsurfrules`, linked-worktree primary checkouts and `context_files.extra`; instruction files may `@import` files within their allowed roots (`docs/configuration.md`).
- Clipboard image paste works on macOS without extra tools (including Finder-copied files), Windows/WSL, Wayland and X11, without blocking the UI (`docs/terminal-interface.md`).
- MCP servers that announce changed tools, prompts or resources are refreshed live between model requests; `/mcp prompt <server> <name> [key=value…]` renders a server prompt into the composer in the background (`docs/extensibility.md`).
- Browser: pointer/keyboard actions, element queries, richer `wait`, screenshot options, PDF, screencast recording, CPU profiles, metrics and Web Vitals, cookies, storage, emulation and devices, clipboard, saved state, request log, glob routes, HAR export, init scripts and a WebMCP bridge. Request logs and HAR redact sensitive query values (`docs/execution-and-web.md`).
- `lsp` `action="request"` sends a raw LSP method with capability checks, refusal of lifecycle/mutating methods and approval (`docs/tools.md`).
- `web_search` accepts `domains` and `exclude_domains`, adds TinyFish, DeepSeek, Kimi, Synthetic, Ollama and keyless `public` providers, and adds explicitly selected grounded providers (OpenAI, Anthropic, Gemini, OpenRouter, Codex) that answer with the sources their native search cited (`docs/tools.md`).
- New tools: `report_tool_issue` (local redacted tool-malfunction report draft), `glab_mr` (GitLab merge requests via `glab`) and `ida` (IDA Pro analysis via idalib when installed) (`docs/tools.md`).
- Prompt-cache warming (`[cache] warm`, default off), spend warnings (`budget.warn_turn_cost_usd`, `budget.warn_session_cost_usd`) and `retry.fallback_revert` (`docs/configuration.md`).
- Providers: GitLab Duo Agent Platform (`gitlab-duo-agent`), SambaNova, Inception (with per-model effort wire values), TypeSafe System One as a `judge` backend, and several stored OAuth accounts per provider with rotation on rate limits, managed in `/providers` or with `dial auth accounts <provider> [list|select|remove]` (`docs/provider-catalog.md`).
- Release archives for Linux arm64, musl (x86_64/arm64) and Windows arm64; the installer verifies signatures with OpenSSL 3, Python `cryptography` or `ssh-keygen` and refuses unverified installs unless explicitly overridden (`docs/release-and-install.md`).

### Changed

- Terminal reads and bounded output run independently of rendering; adaptive repaint pacing, budgeted scrollback retirement and released render caches keep backlogs from forcing full-history work (`docs/tui-rendering.md`).
- `/tree` previews native transcript/tool evidence and supports turn, parent and sibling navigation while preserving an existing draft; moving the conversation does not roll back files (`docs/terminal-interface.md`).
- Questions and approvals quarantine pre-dialog input; model questions can keep the main draft editable without treating its Enter key as an answer (`docs/terminal-interface.md`).
- Messages typed while a turn runs steer it by default without a model call; `[message_routing] route = "classify"` restores the routing judge (`docs/configuration.md`).
- Anthropic-compatible providers that refuse `cache_control` fields are retried once without the refused field and remembered per endpoint and model (`docs/llm-transport.md`).
- The `kernel` tool is merged into `eval`; saved `kernel` integration entries become `eval`, and sessions recorded with `kernel`, or with the earlier `eval`, `browser`, `lsp`, `find` and `web_search` schemas, still resume (`docs/execution-and-web.md`).
- `make lint` and CI deny every Clippy warning, not only the correctness and suspicious groups.
- Consolidated shared write, reporting and role-boundary guidance across full and lean prompts, preserving rendered policy text. Documented the existing capability-, configuration- and evidence-based adjustments; no model-family prompt forks, routing changes or live-model performance claims (`docs/agent-loop.md`).
- Prompt assembly now composes lean workflow steps explicitly and uses named presentation inputs. Separate behavior changes give request-level one-call contracts precedence over batching/todo pairing, align verification with selected delegation and check ownership, deduplicate custom-template notes individually at complete-line boundaries, and show the small-tier worked example only in local one-call mode with the capabilities it demonstrates (`docs/agent-loop.md`). Escalation policy is unchanged; model-quality and performance effects have not been evaluated.
- Two check-before-change aids are now on by default: `experimental.fault_witness` (after a behavioral focused check passes on a turn with edits, it is rerun once in an isolated copy with the turn's edits reverted, to show whether the check exercises the change) and `experimental.repro_first = "advise"` (on a debugging task, the first non-test source edit before any reproduction failed gets one advisory note). The fault witness costs one extra check run per evidence revision, often a cold build; the keyword task classifier can misfire on `repro_first`, which only advises. No live-model benchmark was run before this change. Opt out with `fault_witness = false` or `repro_first = "off"` under `[experimental]` (`docs/agent-loop.md`).
- Prompt data framing is stricter. A project instruction file containing `</context>` can no longer end its `<context>` wrapper early, and context paths and MCP server names are attribute-escaped the same way as `@file` blocks. MCP servers that send blank instructions no longer add an empty block. Single-line previews (`truncate_chars`) now fold `\r` and `\r\n` as well as `\n`.

### Fixed

- Replace the abandoned 7z decoder with maintained `sevenz-rust2`, removing the vulnerable dependency while retaining read-only archive admission and expansion limits.
- Release CI installs the signature-test dependency before running installer contracts. Named shell sessions retain published state after ordinary nonzero background exits, and histories recorded before the optional `bash.session` property remain resumable.
- Parallel tool results and timings now appear as each call finishes, remain correlated by call ID, and retain original-order provider conversation settlement (`docs/agent-loop.md`).
- Resuming a session open elsewhere creates an independent sibling instead of taking over its live writer; restored workers retain their assignment and current-instance controls (`docs/subagents.md`).
- Side history follows session move/archive/delete operations, with collision refusal and source-preserving failure cleanup (`docs/terminal-interface.md`).
- Automatic runtime-update reports stay in quiet chrome rather than the conversation; `/setup updates` retains access to their details (`docs/tui-rendering.md`).
- Parent and worker turns now refuse an unchanged failed tool call after its first error, rather than waiting for repeated failures. Normalized identities survive compaction, todo updates and continuation; corrected arguments, diagnostic calls and retries after a successful novel source mutation remain available. Background warning text in successful results does not trigger the guard (`docs/agent-loop.md`).
- Settings and prompt-history lock contention now returns a bounded, retryable error instead of blocking command dispatch indefinitely. Settings-driven agent rebuilds (including `/drafter`) keep the composer active during MCP reconnection; queued Enter/shortcut input no longer drops into a synchronous startup wait (`docs/configuration.md`).
- Avoid repeated exact ambient provenance/codebase blocks while retaining cacheable history; defer unrelated web schemas with local task-intent routing; and skip auto-thinking judgments until a request profile supports selectable effort, retaining one judgment across fallbacks and repair rounds. Automatic-compaction defaults and opt-in advisor/drafter behavior are unchanged. No release-wide live token-savings percentage is established (`docs/agent-loop.md`).
- Computer AX role queries no longer confuse tabs with tables or tab groups, and trees expose non-press action hints. Native menu selection accepts explicit foreground recovery while retaining exact-key-window safeguards; unavailable-window diagnostics and multi-window keyboard/AX recovery guidance now distinguish macOS limits from closed windows (`docs/tools.md`).
- Browser navigation accommodates large unbundled module graphs with a count- and byte-bounded burst request queue instead of dropping requests above 16 concurrent jobs, a total admission ceiling, longer deadline-bounded navigation settlement and retained blocked-request causes. Completed non-navigation actions keep their short settlement budget; the active-job limit and exact-endpoint network safeguards remain unchanged (`docs/execution-and-web.md`).
- `web_fetch` preserves the download-size cutoff warning even when the displayed text is also truncated.
- `ast_search` and `ast_edit` report errors for explicitly selected files they cannot scan, and distinguish unreadable files from content and size skips in tree coverage (`docs/tools.md`).
- MCP discovery now gives lean prompts bounded capability hints, uses dependency names from complete Cargo and Python project manifest reads, recognizes distinctive inspection capabilities without a server name, and allows one bounded follow-up after discovery. Eligibility, approval and schema-byte limits remain unchanged (`docs/agent-loop.md`).
- Lean and minimal local profiles now automatically offer relevant MCP capabilities within a smaller schema budget; the context-overflow fallback still drops automatic additions (`docs/agent-loop.md`).
- LSP refactoring snapshots no longer fail an entire request on unrelated unreadable or common dependency/build trees; unobserved targets remain refused. Ordered same-position language-server insertions are accepted. Benchmark comparisons now report an inconclusive result and exit 3 when the baseline has no checked successes (`docs/tools.md`, `docs/benchmarks.md`).
- Anthropic model discovery now follows inference's authentication selection only at the canonical endpoint (subscription-first in legacy automatic mode): custom endpoints retain their API keys, disabled providers stay disabled, and unreadable or unrefreshable selected subscription credentials report an authentication failure instead of silently probing with an API key. Backend construction also rejects unreadable selected Claude subscription state rather than switching to API-key billing. OpenAI API keys and ChatGPT subscriptions remain separate routes (`docs/provider-catalog.md`).
- With `--system-prompt-template`, the rendered template now leads the system messages and `APPEND_SYSTEM.md` text comes last; before, the template was sorted behind the project-context and append messages. Harness blocks the template already renders (project context files, the append text, operator guidance, admitted notes, memory, skills, soul) are no longer sent a second time; notes and memory it does not render follow as separate messages, as with built-in guidance, so a memory change no longer alters the template message. Delegated workers still inherit `AGENTS.md` when the template renders it inline.
- MCP server instructions that would overflow the 8,000-byte budget now skip only that server; later servers whose instructions still fit are kept instead of all being dropped.

## [0.2.1] - 2026-10-26

### Added

- Automatically prevent idle system sleep during active agent turns and delegated workers, releasing each request when its work ends. Uses native macOS/Windows power requests and a Linux logind idle inhibitor without changing saved settings or inhibiting screen locking; unavailable protection is reported rather than failing the turn (`docs/agent-loop.md`).
- Graphify is a curated MCP server in `/extensions` and `mcp_servers`: `graphify` runs the local `graphify-mcp` stdio server from the `graphifyy[mcp]` PyPI package through `uvx`, in the project root, so it serves that project's `graphify-out/graph.json` with no account or key (`docs/extensibility.md`). Curated servers can now run in the project root instead of receiving it as an argument, and PyPI installs that differ only in extras (`graphifyy[mcp]` and `graphifyy==<version>`) fold into one catalog row.
- A relative `[mcp.<name>] cwd` now resolves against the project root instead of Dial's process directory, so a user-level entry with `cwd = "."` runs in whichever project Dial opened, including under `-C`.
- `/graphify [tree|html|callflow]` opens the project's Graphify knowledge graph in the browser. It runs Graphify's own tree, interactive-graph or call-flow exporter on `graphify-out/graph.json` (or `$GRAPHIFY_OUT`) through `uvx` as a background job, and names the build command when no graph exists (`docs/tools.md`).

### Fixed

- Read-only subagents (`scout`, `planner`, `reviewer` and read-only custom agents) are told their limits before their first call instead of discovering them through a refused call: the system prompt marks them read-only and, when `bash` is offered, lists the inspection commands that run without approval and says to use `cwd` instead of `cd`. A refused call now repeats that rule (`docs/subagents.md`).
- The ambient codebase brief no longer pulls in test, benchmark and fixture sources, files that match a long task prompt by a single outline word, or files that match only by a near-universal path word (`crates`, the project name, `mod.rs`/`tests.rs` file names). Such sources need to be named or, for tests and benchmarks, asked for (`docs/tools.md`).
- Core-loop reliability: deadlines, cost caps, overflow and compaction failures, guidance-regeneration limits and uncertain-effect refusals now stop a turn with a report instead of failing it; one turn state spans repair and stop-hook rounds; one-shot notes survive discarded requests; a no-reply watchdog and a shared no-progress ledger bound recovery; the last step of a finite budget asks for a report without tools; interrupts keep finished parallel results; timed-out checks count as failed; unverified edits get one reminder then a disclosure when automatic checks are off; ready fallbacks take over after two attempts instead of every retry; a primary that cannot be rebuilt keeps the fallback (`docs/agent-loop.md`).
- Installing a remote MCP server that requires an OAuth sign-in (HTTP 401 with a `WWW-Authenticate: Bearer` challenge, for example Graphify) no longer fails with "health check failed, nothing saved" and a `/mcp login` hint that could not work without a config entry. `/extensions` (install, import and Smithery) and the agent's `mcp_servers install` now save the `[mcp.<name>]` entry and direct the user to `/mcp login <name>`; the agent tool reports `needs_sign_in`. Other failures, including a 401 without an OAuth challenge, a 403 or refused static credentials, still save nothing.
- Cancelling a request now interrupts a large request body on Windows too, without resending or skipping bytes. Request bodies are sent in bounded non-blocking chunks with a readiness wait between them instead of a socket send timeout, because Windows accepts a send of any size while its buffer has room and leaves the socket state indeterminate when a send timeout expires.
- Listing desktop displays on macOS no longer fails with "native desktop worker panicked" when AppKit reports no localized name for a screen (headless or virtual displays); the display keeps its model-number name.
- Closing Dial or reloading MCP servers no longer hangs on macOS when several stdio servers started together. Process-group spawns are serialized, because std on macOS sets close-on-exec on new pipes only after creating them, so a server started concurrently could inherit another server's stderr pipe and keep it from ever closing.
- Homebrew update checks match the installed keg through the same canonical paths as the ownership check, so a Cellar reached through a symlink is no longer reported as "active binary does not match an installed formula keg".
- Cross-platform CI: tool tests create workspaces under the canonical temp directory (macOS `/var` is a symlink), the budget-expiry worker test bounds the stop after the budget is spent rather than Python start-up, and the real-terminal smoke expects the current queued-message row, uses `/help text` now that bare `/help` opens the command palette, sends Esc as soon as the pending-switch note renders, and stamps its fixture home so the daily runtime update check (Homebrew queries) does not run beside the session under test.

## [0.2.0] - 2026-10-25

### Added

- Bounded retrieval work: parallel grep reserves read budgets before dispatch, reuses matched source snapshots, and rebuilds capped-page coverage without rerunning content search. Codebase context reuses its current bounded freshness snapshot instead of hashing selected sources twice; missing observations remain unchecked. Added resource-budget, paging, stale-witness and freshness regressions.
- Completed retrieval and contract follow-up: bounded pre-sort directory admission shared by legacy/index and paged walkers with distinct ignore policies; reproducible offline search and graph-ranking experiments; typed observational policy reasons across foreground, workers, TUI and RPC; schema-backed client contract examples and portable review/pack skills with roundtrip tests. Graph experiments did not justify changing lexical defaults.
- Retrieval timing reports distinguish first-use workspaces from warm runs. Genuine OS-cold-cache latency remains unmeasured pending an operator-controlled cold-cache environment.
- Always-on verification aids: completion evidence lists `caller_obligations` (unvisited files that mention a declaration whose header this turn changed; blocking only under `verification.strict_requirements`), empty `grep`/`glob` results name earlier overlapping empty searches from the same unchanged workspace, and worker handoffs carry an `evidence_audit` that downgrades a `met` acceptance item whose every cited reference is missing.
- Experimental settings (all off by default, Settings → Experimental): `fault_witness` and `edit_bisection_runs` rerun focused checks in isolated copies with turn changes reverted (evidence only); `repro_first` (`advise`/`gate`) asks for a failing reproduction before the first source edit of a debugging task; `outcome_gradient_rounds` notes when checked rounds stop reducing failures; `check_predictions` adds `check` `expect` and reports mismatches; `streaming_dispatch` starts parallel-safe reads while the reply streams. `dial benchmark` gains one-change rows for each.
- Turn-drafter review offers **Accept all draft messages** to accept the current, queued and future drafts without further draft-review prompts until Dial exits. Consent is session-only; tool approvals and other confirmations are unchanged.
- Owned MCP request dispatch and settlement: bounded admission, cancellation-aware transport/authentication, an initialized-delivery barrier and absolute request lifetimes. Integration inventory now separates connection, notification health and catalog freshness; stale tool definitions lose read-only exemptions and fail closed.
- Shared controller facts distinguish background observation from child success, and captured/retained/presented output completeness with byte accounting. Bounded artifact loss and model-facing clipping remain explicit rather than claiming complete output. Existing local SQLite statistics and optional OTLP record sanitized lifecycle/integrity facts with bounded telemetry ingress and loss counters.
- Interactive turn-drafter review: proposed prompts are visible before **Accept and send** or **Cancel**, including steering. `/drafter [on|off|status]` controls the project preference; off sends original messages directly. Drafter guidance now preserves action requests as executable instructions without turning questions into edit requests.
- Complete settings management coverage: 60 additional schema-backed routes expose missing scalar options and structured collections through validated TOML editors. Search descendant configuration paths, manage the selected global/project layer without copying inherited credentials, and explicitly reveal masked sensitive editors. Coverage regressions guard all configurable fields while excluding runtime-only state and retired compatibility input.
- Standardized procedural skills with versioned examples and an authoring/utility guide; corrected unsupported test-runner instructions. Skill bodies retain their full 64 KiB allowance with separately bounded metadata and UTF-8-safe truncation. Package updates validate persisted sources, preserve local repository identities across projects and repair missing or modified stored content.
- Later automatic compaction for planning windows larger than 65536 tokens: apply summaries at the reserve boundary (normally 85% of the window), instead of 80% of usable space (normally 68%). Background preparation still starts early; small-window defaults, explicit overrides and response-headroom checks are unchanged. With the default 262144-token history ceiling, large models now trigger near 223k instead of 178k.
- iTerm2-aware terminal signals and a live side pane: `/watch` opens a targeted iTerm2 split
  (or prints a portable `dial watch SESSION_ID` command), with edit previews, LSP advisories,
  verified screenshots, turn outcomes and review results. Attached viewers keep screenshots out
  of the main conversation; unavailable viewers retain inline previews. Feeds use private,
  session-scoped storage and sanitize terminal text.
- Selective delegation by default: coupled implementation, regression tests and focused diagnosis stay in the main loop, with workers available for independent parallel work, fresh-context review and context isolation. Settings → Tools → Subagents → Prefer subagents (`task.prefer_subagents = true`) restores specialist-first guidance and prefers asynchronous tester-owned verification. Permissions, worker limits and completion gates are unchanged.
- Same-checkout session coordination: `/peers` and the `peers` tool list live Dial sessions, exchange bounded messages and declare advisory relative-path claims without model calls. Private presence metadata is cleaned up using OS liveness; coordination is disabled in hermetic runs and can be disabled with `coordination.enabled = false`. Declared complete verification inputs are revalidated before evidence is reused after concurrent changes.
- Research-progress checkpoints in foreground and worker loops: varied successful lookups trigger synthesis after 24 observation rounds without a committed change or task resolution. Read-only research can continue after a cited finding; tools requested during synthesis never execute, and repeated invalid checkpoints end incomplete rather than loop indefinitely.
- Experimental turn optimizer (`experimental.turn_optimizer`): when enabled, a `turn_drafter` role appears in /roles and rewrites every user message and steering message into a structured prompt with optional Mermaid diagrams before the main model sees it. The main model receives only the draft; the typed text stays in the session for the transcript, resume and memory. A failed, truncated or empty draft fails the turn instead of sending the original.
- Bash output minimizer (`shell.minimize_output`, default on): output from single simple `cargo`, `git`, `npm`/`pnpm`/`yarn install`, `pytest` and `go test` commands drops progress and boilerplate lines, and ANSI/progress redraws are reduced for every command. Error, warning and failure lines are never dropped, the exit code is untouched, and the complete output stays in the command's artifact.
- Git guard (`shell.git_guard = "workers" | "always" | "off"`, default `workers`): `bash` and `bg start` refuse commands that discard uncommitted work (`git reset --hard`, `stash`, `checkout -- <path>`/`checkout .`, working-tree `restore`, `clean -f`, `switch --discard-changes`) in delegated workers that share the parent's checkout.
- Provider-bound secret masking (`[secrets]`, off by default): credential-shaped tokens, secret-named environment values and `secrets.values` are replaced with keyed `$$SECRET_…$$` placeholders in requests to remote providers and restored in replies and tool-call arguments before anything else sees them. Local models are not masked. Credential patterns now live in `dial_core::credentials`, shared with session redaction.
- Provider resilience: `retry.fallback_on` (`any`, `usage-limit`, `except-usage-limit`); `provider/*` wildcard and role keys in `retry.fallback_chains`; delegated workers use their role's fallback chain after their configured routes; a 400 rejecting the reasoning parameter is retried once without it and remembered per endpoint; `providers.<id>.api_key_envs` rotates rate-limited keys.
- Hooks: new `context`, `assistant_message`, `after_provider_response`, `session_before_branch` and `session_before_switch` events (aliases `before_branch`, `before_switch`, `message_end`, `provider_response`). A hook's `additional_context` is delivered once to the next request as a transient note. Request-tail harness notes are normalized, content-free notes are dropped and recent duplicates suppressed; safety and failure notes are never suppressed.
- Context promotion (`[compaction.promotion]`, off by default): before compacting, or after a context-overflow rejection, the session switches to a configured larger-window model when one qualifies. The fallback-chain selector resolver is shared.
- Summarized whole-file reads: a hashline `read` of an oversized source file elides long function bodies as `⋮ lines A-B elided` rows instead of truncating; elided lines are not edit witnesses. `grep` probes large file sets on up to 8 threads with byte-identical pages. `ast_edit` dry runs return an `apply_token` that applies exactly the previewed rewrite, refused if any file changed.
- Hashline stale-anchor recovery refuses a remap that would move an edit into a different enclosing construct or that better matches the authored line numbers.
- RPC/ACP `ready` frames announce `supported_protocol_versions`, `methods`, `capabilities` and `limits`; `docs/rpc-schema.json` is the request/event schema, checked against the code by tests. The `message` tool returns per-recipient receipts (`queued` or `refused` with a reason).
- Session journals carry `schema_version` (legacy journals load unchanged; newer versions are refused). `/label <text>` labels the latest entry, `/tree` navigates this session's branches, and the former fork browser is `/tree forks`.
- Per-file copy-on-write clones use `clonefile` (macOS) and `FICLONE` (Linux) with a byte-copy fallback; `platform::fs::copy_counts()` reports which ran.
- `dial edit-bench`: a seeded, model-free benchmark of the edit grammars (hashline, replace, apply_patch, patch, sloppy, ast_edit) over a committed corpus, reporting exact/refused/wrong outcomes and payload size; exits 1 on any wrong result.
- Contributor and release tooling: `AGENTS.md`, `CONTRIBUTING.md`, `SECURITY.md`, a PR template, `.config/nextest.toml` with `make test-nextest`, `scripts/release.sh`, SHA-pinned CI actions, a docs-only `paths-ignore` for CI, and a `[workspace.lints]` ratchet (`dbg_macro`, `todo`, `unimplemented`, `rc_mutex` denied) inherited by every crate.

### Fixed

- Automatic Python verification executes fresh checks when the installed runtime cannot provide a supported input snapshot; explicit input contracts and stale-snapshot checks remain enforced.
- Isolated scripted integration projects from enclosing repository instructions when `TMPDIR` is inside a checkout. Aligned compaction and unlimited-step fixtures with current defaults and synthesis contracts, and stripped `dial_execution` bookkeeping from canonical model/training messages without relaxing unknown-field validation.
- Core-loop correctness and responsiveness: subset verification retains unrelated failed-check obligations; semantic check classification uses complete retained bytes rather than clipped output. Rejected plain finals receive bounded corrective feedback. Worker coordination cancels obsolete inference during admission/streaming, automatic post-edit hints run outside edit settlement, and live-steering receipt waits service aborts and newer input without losing ordered journal entries.
- Interactive responsiveness and navigation: `/hotkeys` and `/help` open the same panels during turns; provider tests return to the live provider list; saved display preferences apply on closing a busy panel. Compute/model preparation preserves contextual Escape dismissal and supports provider, tool, reasoning, repaint and dictation shortcuts. Screen reset no longer waits for inference, malformed worker commands report usage immediately, and palette mouse actions reject borders and undrawn rows.
- Integration and execution audit: MCP listings hide endpoint credentials and command arguments; temporary checks retain the configured OAuth identity and can test disabled servers without enabling them. Extension-browser remove/toggle actions update the owning settings layer. `/processes` displays scrollable pipe output without consuming tool output, keeps non-PTY/exited views read-only, and `bg wait` surfaces capture failures.
- GGUF startup errors identify the selected server executable and explain how to recover from unsupported llama.cpp architectures. Copilot unsupported-model errors name the selected model and account-policy/plan recovery steps while preserving the original HTTP error and retry classification.
- Installed external runtimes/tools are checked for updates in the background daily, with `/setup updates` for an immediate check and reviewed `/setup update <id> yes` for explicit installation approval; checks never silently upgrade system packages, models or project dependencies.
- Silent-request retries retain request-specific model profiles, local hints and reasoning controls instead of reverting to defaults. Stalled Codex WebSocket requests select HTTP streaming on recovery, including when the agent watchdog fires before the transport timeout; user cancellation remains distinct and completed tools are not replayed.
- The decision role now offers its installed/assigned Laya checkpoint in the model picker (F2 retains custom checkpoint entry). Laya selections no longer enter the chat-weight downloader, which rejected the judge's `decision` service alias as a model path.
- Busy `/models` subcommands now share the idle model panels and defer saved-model adoption safely until turn completion. Live-command scheduling is centralized in `command_registry::during_turn` for dispatch, help and palette descriptions.
- Automatic busy-message routing uses the configured judge (including Laya), bounds classification to three seconds including retries, and falls back to steering on unavailable capacity or failed classification rather than indefinitely delaying the turn.
- `/models` now names downloaded GGUF models `gguf/…` instead of `mlx/…`, and the detail line says which runtime serves each local model ("GGUF, served by llama.cpp" or "MLX, served by Dial's MLX server"). When `llama-server` is missing, the GGUF entry's source says so; Dial still offers to install it before the first turn. The route id in configuration stays `mlx`, so existing selections and sessions are unaffected.
- Added agent-initiated `request_directory` Yes/No approvals, with a separate native-file-only sensitive storage grant. Normal directory access supports file tools and sandboxed commands; sensitive grants exclude credentials and are not restored on resume.
- Recover from dangling action transitions and present-tense promises in foreground and worker replies instead of accepting them as finished work; repeated non-progress still ends incomplete after the existing bounded retries.
- Machine ranking recalculates throughput from verified outcomes and wall time instead of trusting cached report rates; offline comparison and reliability analysis reject malformed transport-usage records with validation errors.
- Bound completed edit-preview recovery even with unlimited productive work; continuation budgets now charge consumed steps rather than refunded request attempts.
- Reset current-turn change and verification evidence before fallible admission, preventing rejected prompts from republishing the preceding turn's provenance.
- Worker workspace-lock waits observe cancellation; partial batch launch failures preserve started-worker results, and worker persistence errors are visible separately from candidate answers.
- Benchmark recommendations require outcome-verified successes, report comparisons enforce recorded fixture-source identity, and zero-token transport failures remain visible in offline reliability analysis.

### Changed

- Terminal UX pass. `dial --help` groups options into task sections (running a prompt, sessions, model, permissions, context, work modes, extensions, protocols), lists everyday commands first and ends with examples and exit codes; subcommand help shows its own options before the grouped global flags. A lone near-miss of a subcommand (`dial sesions`) now exits with a did-you-mean error instead of starting a model turn; `dial -- <word>` and `-p` still send the word. `dial sessions` on a terminal prints a table with a header, relative activity, fitted titles, `~/`-relative projects (`--all`) and the commands that act on an id; piped output is unchanged. `dial doctor` marks ✓ installed and · missing capabilities with the `dial doctor --fix <id>` command (the TUI list keeps `/setup <id>`), a preview ends with the exact `--yes` command, and an unknown id points back to the list. Unmatched or ambiguous `-r`/session ids name the matches and the next command. In the TUI, the steer/queue strip above the composer is indented with a stage glyph, bold label and the quoted message; pinned sessions lead the resume picker as soon as it opens; and work-plan rows show a step's reason or finding before its phase.

## [0.1.22] - 2026-10-23

### Fixed

- Updated Tokio from 1.53.2 to 1.53.3 and stabilized cancellation, artifact-relocation and background-heartbeat regression fixtures without changing their behavioral contracts.

## [0.1.21] - 2026-10-23

### Fixed

- Secret-named environment values containing spaces or newlines are redacted as complete literal values; whitespace-only values remain excluded. Updated ctutils from 0.4.3 to 0.4.4.

## [0.1.20] - 2026-10-23

### Fixed

- Delegation avoids duplicate automatic parent-goal text while preserving explicit assignments and constraints; resumed workers retain developer-role operator instructions. Built-in guidance emphasizes evidence reuse, compact handoffs and shared-check ownership without changing permissions.
- Reliability audit: reject checkpoint restores whose recorded path now resolves elsewhere; bound MCP progress retention; preserve cancellation in automatic-thinking judgments and foreground compute admission; deliver subprocess stdin EOF before waiting for exit on Windows.
- Model transports reject incomplete Devin streams, cap expanded Connect gzip responses, refresh endpoint credentials between retries, and keep Codex WebSocket streaming cancellation and idle limits active inside frame reads.
- Collaboration transport sequence numbers are separate from transcript entry indices (protocol 1003; older peers must upgrade). RPC/ACP reject unsupported agent launch modes rather than silently ignoring them, and process accepted input before EOF cleanup.
- Desktop requests retain their admission-time cancellation generation, and explicit control release waits for acknowledgement. Repeated nonproductive output truncation now stops in both foreground and delegated runs even with an unlimited step budget.
- LSP startup cancellation covers initialization and configuration writes; uncertain command settlement propagates as unknown effects. Owned server descendants are terminated even if the leader has already exited.
- Session relocation imports referenced project-local text artifacts and their metadata before retiring the source journal. Missing required artifacts abort the move without removing the source; root-qualified image references retain their existing store identity.
- CLI tool allowlists recognize configured operator tools and validate dynamic extension/MCP names against the registered session tools rather than rejecting them as unknown built-ins.
- Browser collaboration viewers reconnect after transient host drops while preserving authenticated termination and replay checks. Relay tokens and extension configuration are published through owner-private storage primitives before any secret bytes are written.
- Explicit desktop window IDs use targeted backend lookup instead of a capped enumeration; window snapshot diagnostics report listing limits. Idle Eval cancellation no longer claims that it discarded a namespace.
- Local installation verification errors roll back activated binaries. The Windows test contract selects update tests from the binary target and rejects filters that execute no tests. MCP client regressions follow the separate-test-file architecture rule.
- Computer function runs preserve async execution after final-expression rewriting, fixing `await is not defined` for `computer.run(fn, {args})`. Direct-call and function-run arguments preserve JSON object keys, including nested `__proto__` keys, without changing object prototypes.
- Desktop computer runs now serialize through native cleanup and await retirement before returning, preventing late cleanup from cancelling subsequent calls. Cancellation reports its recorded source and whether native mutation dispatch started. Direct calls render returned values without duplicating Eval output; worker scripts get a helpful `desktop`/`computer` context hint, and window-resolution errors include snapshot diagnostics.
- A connection lost while a gzip-compressed model response was being decoded (`gzip decompression failed: Peer disconnected`) is retried like any other dropped stream instead of failing the turn or the subagent. Corrupt compressed data still fails. Applies to chat streams, Ollama and Bedrock (`stream::disconnect_kind`).
- Subagents running in an isolated copy are no longer offered `codebase_memory`, `code_history` or the memory tools (`recall`, `retain`, `forget`, `memory_update`, `memory_history`, `memory_import`). They are bound to the parent project's folder, so every call from a copy failed. Tools declare this with `Tool::serves_root`.
- Interrupting a `bg wait` no longer ends the turn with "Stopped: `bg` ended with uncertain effects". A wait only watches a job that keeps running, so it reports no effects.
- A fallback-class provider failure (rate limit, quota, auth, transient) with no fallback model to switch to now ends the turn like every other provider failure: it is recorded and carries the same recovery guidance.
- MCP servers that send a request (for example `ping` or sampling) on an open tool-call stream get their answer immediately instead of the call stalling until the stream closes. A failure to store the full MCP result now keeps the result and notes the storage error.
- `glob` patterns with many `**` segments no longer take exponential time on paths that do not match.
- `notebook` edits count as workspace changes: they advance the turn's mutation tracking like `edit`, and are serialized with other document commits to the same file.
- Worktree creation that carries uncommitted changes keeps untracked symlinks as symlinks and writes its temporary patch to an exclusive, unpredictable file.
- Clipboard reads and writes in `computer` give up after 10 seconds instead of hanging on a stalled helper. When a helper is installed but fails (for example `xclip` without a display), that error is reported instead of a later "not installed" one.
- Cancelling or timing out a skill-package `git` command also stops its transport helpers (`git-remote-https`, `ssh`).
- Moving a stream journal never replaces an existing destination file. Moving a session syncs the new directory entry before the old session is deleted.
- Provider errors: per-minute token throttles without a status code back off instead of compacting history, Cloudflare origin errors (520–524) and 408/409/425 are retried as transient, and custom-header redaction keeps typed stream errors retryable.
- The stats dashboard answers only `localhost`/`127.0.0.1` Host headers on its port and stops writes to stalled clients after 5 seconds.
- Text clipping and wrapping never exceed very narrow cell widths. The subagent viewer replays long transcripts in bounded chunks instead of reading the whole file per poll.
- Failures to save input history, the investigation ledger or a tool-denial journal entry are reported instead of silently dropped.
- `dial update --version v` is rejected as an invalid tag instead of failing later with a 404.
- Notebook edits on Unix no longer overwrite a notebook that another writer replaced just before the commit; the original is restored if publishing fails.
- The built-in shell no longer leaves `.tmp/dial-shell-*.sh` scripts behind when a command fails to start (Unix).
- GitHub `pr_diff` caching is bounded to 64 entries. A diff served after a failed refresh is labelled with its age and the failure, a cancelled refresh reports the cancellation instead of an old diff, and argument combinations `pr_diff` rejects are no longer answered from the cache.
- jj file paths containing quotes, backslashes, control or non-ASCII characters are passed as valid jj string literals.
- MCP resource and prompt listings fetched while the server announced a change are no longer cached as current.
- Large `@file` autocomplete no longer piles up stale ranking threads while typing. A crashed git or learning status probe is reported instead of hidden.
- `dial sessions export|rename|share` resolve an id prefix without listing every session. `dial update` bounds the new binary's `--version` output and stops its process group after 20 seconds.
- Build info reports a dirty tree when untracked source files exist.
- A skill import started right after another one finished waits up to 2 seconds for the import lock instead of failing with "another skill import is running".
- A slow or stalled browser sign-in callback can no longer keep sign-in waiting past cancel or timeout (5 second total read deadline).
- A corrupt Anthropic credential file shows an error in `/usage` instead of reading as signed out.
- Devin and Cursor model streams that go silent after their first frame now fail as a retryable stall after the idle limit instead of waiting indefinitely, and a long, steadily streaming reply is no longer cut off by the first-event limit.

### Changed

- Isolated-worker startup uses metadata-only preflight before hashing the worker baseline. Worker text journals store bounded-tail deltas, collaboration/RPC history projections consume incremental messages, semantic recall streams exact top-k ranking with bounded memory, and scheduler watch sets share filesystem traversal.
- Bounded worker-tail journal deltas use schema version 2; current readers retain version-1 compatibility, while older binaries refuse the newer frames instead of silently reconstructing incorrect text. Materialized checkpoints remain version 1.
- A failed turn saves its cause and error class in the turn summary (`turn_summary.error`, `turn_summary.error_class`), so the failure can still be diagnosed from the session after the transcript is gone. The turn report names the class, for example `Outcome: failed (rate limited)`.
- `solve` checks without `timeout_secs` now stop after 300 seconds instead of running unbounded (`0` still means unlimited).
- Background `/tan` jobs are interrupted when their registry is dropped, and the dispatch notice no longer promises that the job reports back to the session.

## [0.1.19] - 2026-10-22

### Added

- End-of-turn **Turn report**: a turn that edited files, was interrupted or failed ends with outcome, changed files, recorded checks (and whether they are current), open tasks, what `/undo` can revert, and shell or extension calls that cannot be undone. Built from the saved `turn_summary` control state; plain answers show nothing.
- Live advisor: with `--advisor` or `/advisor on`, the coach reviews each tool-using round and returns `none|aside|concern|blocker`. An unresolved blocker is re-raised once at completion and noted in the final reply. `/advisor completion` keeps the completion-only behaviour.
- Web search providers: keyed Firecrawl, Parallel, Z.AI and xAI (used by `auto` only when a key is set) and keyless Startpage, Mojeek and Ecosia scrapers. Scrapers report bot walls and unrecognised layouts as errors, never as empty results. `auto` now falls back from DuckDuckGo to Startpage, Mojeek, then Ecosia. Sessions recorded with the earlier `provider` list still resume. Endpoints and selectors are tested against fixtures only, not live services.
- `shell.backend = "inprocess"` runs foreground `bash` commands with the built-in shell inside the Dial process, without spawning a shell host. It is refused, running nothing, unless `sandbox.mode = "off"`. Limits: a builtin-only loop that never yields cannot be interrupted (the thread is abandoned and reported), stopping external commands is by process group on Unix only, and background jobs and named sessions still use the child-process embedded shell.
- `/setup llama-cpp` installs llama.cpp's `llama-server` (Homebrew where available, otherwise a pinned, checksum-verified release archive) into Dial's own `tools/llama-cpp` folder, which is found before `PATH`. Picking a GGUF model with no `llama-server` offers this install instead of failing.
- Dependency-aware verification reuse: within a turn, a passing check can be reused (`ran: false`) instead of rerun when its inputs are provably unchanged and no shell or extension effect occurred since. It is automatic for the built-in isolated Python AST check on recognised Unix CPython installs. Configured commands opt in with `[verification.inputs."name"]` (`paths`, `environment`). Snapshots are bounded (4,096 entries, 64 MiB, 250 ms), and anything unsupported or over a limit runs the check. `check` with `names` and reproductions always run.

### Changed

- `/review` splits the diff into chunks of at most 20,000 bytes, runs them as one reviewer batch (concurrent for remote endpoints), merges and dedupes findings, and prints a P0–P3 report with a verdict (`do not ship`, `inconclusive`, `ship with fixes`, `ship`) followed by machine-readable JSON. The output format changed: it is no longer a bare JSON array.
- Skill guidance now requests `skill` only on substantial multi-step work, so small or single-file edits no longer get a skill nudge (`SKILL_RULE`, `skills::catalog_block`). This changes model guidance, not a guarantee of fewer calls or better task success.
- The model settings overlay labels its runtime field "Local runtime" (it covers llama.cpp as well as MLX), and the Intel Mac/Linux setup message says GGUF models run on llama.cpp without the Python MLX runtime.

## [0.1.18] - 2026-10-22

### Fixed

- Windows: the first session after picking a model no longer exits with `error claiming new session writer ... access is denied (os error 5)`. Session journals open with read access so they can be locked, and the writer lock now covers one sentinel byte past the data instead of the whole file, so live sessions stay readable to listing, previews and header rewrites (`platform::fs::try_lock_journal`).
- Responses `error`/`response.failed` events with an unrecognized code (`unclassified_failure`) are retried within the bounded transient budget instead of ending the turn. Unrecognized `response.incomplete` stays final.

### Added

- Benchmarks: `compaction` suite, `--share-auth` to reuse the subscription sign-in without copying tokens, and resumable progress for interrupted runs.
- Agent status counts and usage rows in the metrics display, with token usage captured from Responses streams.

### Changed

- Automatic project understanding is on by default (`codebase.ambient_context = false` opts out): each user message gets a bounded, task-relevant brief of fresh saved findings and source outlines, with source links, stale findings named but never summarized, and no extra model request. A persisted `ambient_context = false` stays off.
- `find` rows state their attribution (`via=lexical`, `via=exact-text`, `via=model-rerank`) and behavior mode appends a bounded related-evidence bundle (owner, type definitions, call-sites, config references; syntax vs lexical provenance, never edit witnesses). New optional `related` argument (`related=false` restores hit rows only).
- Busy-message controls now offer explicit Steer now, after-turn queueing and Independent worker routing with receipt/application feedback. Steering cancels stale inference without pretending already-running tool effects were rolled back.
- Checkpoint review groups files by task/worker attribution, previews bounded combined diffs, and permits file/group revert with overlap warnings and per-write content checks. Partial rollback preserves detected intervening edits and retains recovery checkpoints; group revert is not a filesystem transaction.
- `/setup presets` reviews Local only, Local with approved hosted assistance and Hosted settings bundles, with project/global scope, explicit existing model choices, helper-role routing and pre-save override validation. No automatic downloads or provider probes.
- Tool and provider failures include consolidated recovery guidance, distinguishing known effects, uncertain effects, retained output and the next safe action.
- CI cancels superseded runs on the same pull request; benchmark command checks allow 120s.

## [0.1.17] - 2026-10-21

### Fixed

- Release validation handles inherited session-lease timing in the steering promotion regression. The adjacent tagged source changes otherwise consist of version metadata; the features previously grouped here shipped in 0.1.14–0.1.16.

## [0.1.16] - 2026-10-21

### Fixed

- Updated TLS certificate verification and bundled roots to `rustls-webpki` 0.103.16 and `webpki-roots` 1.0.10. Native Windows keepalive tests use the getters available on that platform.

## [0.1.15] - 2026-10-21

### Added

- Task-driven tool routing selects bounded native and MCP specialists from the request and dependency manifests already read, without requiring server names. Successful MCP discovery exposes relevant same-server consumers. Small MCP servers are no longer loaded wholesale; automatic additions share a six-tool/24 KiB budget and explicit unloads stay suppressed for the turn. Tool search also indexes parameter help and enum choices.
- Verification causality: unchanged bounded nonbehavioral baseline failures remain disclosed without unrelated automatic repair; explicit runner metadata recognizes missing prerequisites conservatively. Rust compilation targets owning packages, including non-default workspace members, and broadens for shared manifest/lock changes.
- Revision-checked `working_state` patches and addressable unverified claims; compaction carries exact designated critical state outside summaries. Worker handoffs pack priority fields and expose separate acceptance/blocker envelopes without changing custom-schema JSON results.
- Opt-in strict declared-requirement settlement and selective bounded independent coach review, using existing approvals and evidence. Neither reviewer claims nor model-recorded state become verification proof.
- Browser runtime provisioning can be disabled with `browser.allow_install = false` for cache-only execution and isolated integration evaluations.
- The `browser` tool's `back`, `forward`, `reload` and `events` actions run in Dial's own Chromium driver. Previously they worked only inside an external Tern pane. `events` returns the tab's console, network, dialog, download and navigation events in `seq` order; pass `after` set to the returned `last_seq` to get only newer events. `evidence` also includes the tab's navigation history.
- `check` tool: runs the focused checks the completion gate would select for the current changes and records results in the same evidence ledger, so the agent and the gate agree on what passes. Offered by default and on the small/lean local tiers when verification is enabled.
- Loadable `revert_edit` tool: restores one file to before Dial's last change this turn (or the turn start), refusing files changed outside Dial's journal; the revert is itself checkpointed.
- Loadable read-only `dep_source` tool: reads and searches a dependency's source at the version the workspace locked or installed (cargo, npm, python venv, go) without fetching or running anything.
- `read path:outline` lists a file's declarations with line ranges (not an edit witness).
- File tools add a `Did you mean:` line with up to five existing paths when a workspace path does not exist.
- After an edit, a running language server's new error diagnostics for that file are appended as an advisory (at most 1.5 s, 8 lines; no wait without a live server).
- Small local tier: prompt ends with a compact worked example in the active edit grammar (its check step uses `check` when offered), and calls are one per response unless the model's saved reliability record passed the batch check.
- `/model settings` suggests enabling coach escalation (choose the coach in `/roles`) for local models with many failing rounds and no coach role.
- llama-server: a notice names `--jinja --chat-template-file` when `/props` shows the chat template lacks native tool support.
- Read-only subagents (scouts, reviewers, planners) may use `dep_source`; its results count as observations for pacing advice and context pruning.
- Benchmarks: `reliability.py` reports unbiased per-task and mean `pass_at_k` and `pass_hat_k` (τ-bench pass^k) curves for k = 1..repetitions.
- `grep` `output = "files"` lists matching files with match counts (paged by file) and `output = "count"` gives totals; capped line pages point to them. Sessions recorded before this addition still resume.
- MLX: schema-constrained tool calls cover Qwen3-Coder's XML format (`<function=…><parameter=…>`): declared names and keys, required keys, string enums, and typed values checked as each parameter closes.
- `check` `repro: {name, command}` registers a turn-scoped bug reproduction (at most 4), approved like `bash`; it earns behavioral credit only after it was seen failing before a change and passes at the final edits.
- Dial-launched llama-server: when the installed build supports `--kv-unified`, `--kv-unified-per-slot` and `--no-cache-idle-slots`, it starts two slots over one shared pool (the full fitted window plus a side reserve, only if that fits memory), so side requests and workers no longer evict the main conversation's cache or halve its window. Older builds keep one slot.

### Changed

- Small and lean local tiers: `edit` refuses a change that would add parser errors to a Rust, Python, TypeScript/TSX, JavaScript or Go file and writes nothing; reads stay valid for a corrected retry, and `allow_syntax_errors: true` overrides. The full tier keeps the advisory.
- First tool failures get a one-line recovery instruction; the full recovery contract is attached when the same tool fails the same way again (always for uncertain effects). Each request carries at most one advisory harness note, chosen by priority.
- Local escalation steps take effect at the next user turn, so the prompt and tool offer stay stable within a turn; the reached step is still saved per model immediately.
- The system prompt only mentions `skill`, saved project maps and the LSP when those tools are offered.
- Codebase-memory sections and findings whose sources are all gone are shown compactly, without source or dependency path lists.

### Removed

- The Tern integration. Tern is not part of Dial. Removed: its browser-pane backend (`TERN_PANE_SOCKET`/`TERN_PANE`, `DIAL_BROWSER_TERN`), the `browser.tern` setting, the Tern-only `fork` browser action and the `tern` terminal id for notifications. Saved configuration that still sets `browser.tern` is migrated on load.

### Fixed

- Windows startup resolves the user directory from `USERPROFILE` when `HOME` is missing; model discovery uses the same fallback. First-run setup follows panel navigation and connection tests instead of treating them as cancellation, and local-server setup explains rescanning and preserves real connection errors.
- Remote model requests whose connection died while the model was silent (sleep/wake, a Wi-Fi or VPN switch, an expired NAT mapping) no longer wait out the full 300 s idle limit before retrying: TCP keepalive probes detect the dead path within about a minute. A real header timeout now reads "no response before the silence limit" instead of "timeout: receive response", and retry notices say how long the failed attempt ran.
- A llama-server started without `--jinja` that rejects `tools` is now a fatal error naming the fix, instead of being retried as transient.
- `codebase_memory refresh` drops index entries for deleted files even when a scan stops at a limit.
- Dial-launched llama-server passes each option and its value as separate arguments; current llama.cpp rejects the `--host=127.0.0.1` form, so the launch failed.

## [0.1.14] - 2026-10-20

### Added

- Live local-model request settings in the status bar (`inference` in custom layouts), with deduplicated Model settings notices when controls change and full details in `/policy`. Server-controlled values are explicitly unknown rather than guessed.
- Busy messages default to agent-selected routing: changes of approach steer the current task, while clearly independent requests start isolated background workers. Explicit after-turn queueing remains available.
- Local lean assistance now defaults on for local routes regardless of context size; `"auto"` retains the small-context heuristic and `false` opts out. Hosted routes and hermetic runs are unchanged.
- Model settings expose chat-template arguments and MLX server draft-model/KV-cache controls as individual rows, plus Ollama keep-alive settings.

### Changed

- Active-turn settings commands save immediately and defer agent adoption until turn completion; background command reports can arrive while the turn runs.

### Fixed

- Changing models on the welcome screen updates its model label and the status bar together as soon as the new configuration is adopted, without resetting recent-session navigation.
- Local models that ship `do_sample: false` now request greedy decoding (temperature zero) instead of falling back to the harness temperature. Explicit sampling overrides retain precedence.
- Local thinking now defaults to `assistance.local.thinking = "model"`, preserving model/server settings instead of automatically switching thinking by request phase. Phase-based switching remains an explicit opt-in.
- First tool failures receive diagnose-first recovery guidance, including uncertain effects, without granting permission to replay them. Edit guidance reuses current returned evidence and asks only for missing source.
- Hashline edits preflight all unread operation ranges together before staging; only complete current rows shown in the refusal become read witnesses.

## [0.1.13] - 2026-10-19

### Added

- New conversations open on a centered launch screen: a braille knob and wordmark (the needle turns into place at start-up when `ui.motion` allows) above a compact input card. One line beneath shows the model, current directory and Git branch; setup and unsafe-mode warnings appear only when relevant. `Down` reveals suggested requests or recent sessions, and small windows shed artwork before warnings and selected actions.

### Changed

- Configured MCP servers connect in the background while the start screen draws, and typing stays live until they are ready, so slow servers no longer hold up the first frame.
- Session listings are cached per project (`session-index.json`, keyed by each journal's size and modification time), so the start screen and `/resume` parse only journals that changed. The index is refreshed in the background at start-up, and resume-picker previews load off the UI thread.
- The `band` composer is a tinted card whose accent edge follows the input state, with the status line and key hints beneath it. The Dial dark theme uses a quieter selection background.
- Picker rows drop a description that only repeats their label; the detail pane still shows it in full. Idle palettes no longer show a `ready` title note.

## [0.1.12] - 2026-10-19

### Fixed

- The lean-tool fallback integration test derives its context limit from the actual full request instead of assuming a platform-specific prompt size, retaining coverage on Linux and macOS.

## [0.1.11] - 2026-10-19

### Added

- Memory-model selection and richer model browsing: a dedicated Memory group and download shelf assign small instruction models to `memory`; model lists add filtering/sorting and recorded speed, price and usage details.
- Goal-first action palette, explicit busy-message send intent and a read-only `/todo` work-plan inspector. Empty Enter with queued work defaults to keeping the current turn running rather than stopping it.
- Structured completion evidence and opt-in requirement contracts distinguish execution outcome from open obligations, current/stale checks and required rendered pixels. Operator-declared checks and visual evidence do not establish complete request correctness (`docs/requirement-verification.md`).

### Changed

- Automatic improvement guard suites require statistical non-regression evidence; infrastructure exclusions stay distinct from model failures, and unknown measurement costs cannot pass cost/latency admission. Live monitoring records matched-prompt signals instead of rolling back automatically. Default-sized generated guards may be insufficient to establish the default tolerance; these gates do not guarantee improved models (`docs/improvement.md`).
- Terminal panels gain type-to-filter choices, visible selected rows in short layouts, clearer empty/search states and resize-gated confirmation when approval details cannot fit.

### Fixed

- Release container builds receive the tagged source revision explicitly, so excluding Git metadata from the Docker context no longer causes release compilation to fail. Containers also embed the release's trusted update public key.
- The terminal lifecycle regression follows the interactive work-plan inspector, including paging through long blocked-step details and returning to the plan.
- Focused Rust verification derives owning packages and registered targets from manifests, selects target/module checks and discloses coverage gaps; zero-test runs remain unverified (`docs/rust-focused-tests.md`).

## [0.1.10] - 2026-10-19

### Added

- The MCP browser and `mcp_servers search` also list npm packages tagged `mcp` that declare a command, and GitHub repositories, next to the official registry, Smithery and the curated list. Sources are read concurrently, and a server listed by several sources shows once with every badge. npm servers install as `npx -y <package>@<version>`. A GitHub repository installs only when its root `package.json` or `pyproject.toml` names an npm or PyPI package that names the same repository as its source and has one clear command; otherwise the row links the repository for manual setup. Every install still asks for approval and must start and list its tools before it is saved.
- The start screen is live: it sits above the input until your first message, with the model, project and mode beside your recent sessions (or starter ideas on a first visit). Down from an empty input selects a row and Enter resumes that session or loads that starter; Esc returns to the input. After the first message it folds into one summary line in scrollback. Terminals under 24 rows get a compact single-column version. The wordmark gets one 0.7 s brand-colour sweep at start-up.
- `ui.motion` (Settings → Display → Motion, on by default) controls the start-up sweep and the short reveal when a full-screen panel opens. Motion is also off under `NO_COLOR`, with ASCII glyphs and without truecolor.
- Code change history: every turn that changes project files records each file's diff with the git branch and the prompt that produced it, in private per-project storage and without model calls. The loadable `code_history` tool and `/code-history [words] [path:<p>] [branch:<b>] | show <id> | clear` search these versions across sessions. On by default; turn off with `codebase.history = false` or `/settings` → Project understanding → Code change history.

### Changed

- Completed the Rust workspace layout: command handlers, platform backends, provider compaction, configuration schemas and embedded tool drivers live with their owning modules. Architecture checks guard module definitions and workspace layering; CI now runs the embedded driver protocol contracts.
- Fewer model round trips on long commands. A `bash` call with a `timeout` longer than `shell.auto_background_secs` (15 s by default) now waits in the foreground up to that timeout, so a long build or test returns its result in one call; if it is still running then, it moves to `bg` instead of being killed. A `bg wait` that sees a job exit now returns its unread output, so a separate `bg output` call is no longer needed. The system prompt tells the agent to give long checks a `timeout`, and to launch subagents with `task action=start` when it has its own work to continue.
- The slash menu opens upward from the input, so the input stays put, and shows 12 rows by default (`ui.autocomplete_items`). Typed alone, `/` lists everyday commands grouped as Models, Settings, Sessions, Context, Changes, Tasks and Tools, each group named once at the right; typing still ranks fuzzy matches across every command.
- Your messages in the transcript sit on a faint full-width tint behind the accent bar (the Dial themes now define `userBg`), and each run of tool calls hangs off one thin rail in the first column, so prose, your turns and the agent's work read as separate blocks.
- Panel footers use the same words everywhere: Esc is `close` at a panel's top level, `back` inside a nested view, `cancel` for an edit or question and `clear search` while a search or filter is typed, and the Esc hint changes with what the next Esc will do (Extensions, the subagent hub). Tab strips share one style (accent, bold, underlined) in every panel, and ←/→ also switches the subagent hub's tabs. The Compute panel no longer says `back` where Esc closes it, and keys follow your keymap instead of a hard-coded `Esc`.
- `/extensions` is described as the MCP server, plugin and skill browser it opens; `/status` still prints the configuration.

### Fixed

- Windows shell status painting imports its application type on every supported platform.
- Windows private storage recognizes the current token's default owner on elevated processes and installs private ACLs through an identity-checked handle without changing append-only access.
- macOS builds retain compact unwind information so caught panics and panic-contract tests unwind correctly instead of aborting.
- Document writers recognize Windows lock contention and wait for the existing writer; concurrent subprocess tests allow bounded time for inherited lock descriptors to close.
- The cmux client reads buffered replies after a Unix-socket peer closes on macOS instead of failing while updating the disconnected socket's timeout.
- JavaScript eval preserves falsy asynchronous rejection reasons on Node 22 and keeps the REPL usable after a failed cell.
- Browser tests keep orphan-process bookkeeping inside temporary state directories instead of recreating runtime folders in the checkout.
- The GitHub-release-only root package is explicitly non-publishable, matching its workspace members and satisfying the dependency policy for local path dependencies.

## [0.1.9] - 2026-10-16

### Added

- The `lsp` tool installs a missing language server the first time a file needs it, then continues the request. It looks on `PATH` and in Dial's own `~/.dial/tools/*/bin` and `node_modules/.bin` first, asks for the same approval as a server start, installs through npm, uv, `go install`, `rustup component add` or Homebrew (never sudo), and installs Node.js or uv first when the server needs them. A server you configured under `[lsp.<name>]` is never replaced. Install failures are appended to the original "no language server" error.
- Install recipes for the bash, yaml, html, css, json, eslint, svelte, vue, astro, php (intelephense), docker, prisma, vim, graphql, tailwind, emmet and biome language servers (npm), pylsp, basedpyright, ruff and ty (uv), and marksman, texlab, jdtls, elixir-ls, gleam, helm-ls and nixd (Homebrew). rust-analyzer now installs with rustup and gopls with `go install`, each falling back to Homebrew.
- `/models` download has an Embeddings shelf that searches Hugging Face for GGUF embedding models. A downloaded GGUF whose architecture is an embedder (bert, nomic-bert, jina-bert-v2, modern-bert and similar) is classified as an embedding model so it can be assigned to the `embedding` role.
- `/setup memory` lists each memory backend with its prerequisite and status, and enables the one you pick. `/memory help` lists the commands of the selected backend, and `/memory` with the backend off explains how to choose one.
- `dial doctor` and `/setup list` end with a Memory section: the selected backend with what it still needs, and every backend's readiness with the `dial config set memory.backend <id>` command that selects it. Headless setups no longer need the TUI to see why memory is inactive.
- Semantic memory offers `memory_update` and `forget` tools, accepts `scope: "global"` on `retain`, and addresses user-wide facts as `user:<n>` in `/memory forget|update|history`. `/memory clear user` clears the user-wide bank.
- Assigning the `embedding` role or finishing `/setup embeddings` offers to switch to semantic memory.
- `dial -p` runs one bounded memory maintenance pass before exiting.

### Changed

- Automatic memory recall runs on every user message for the semantic and Hindsight backends and attaches only facts not already shown. Compaction recalls from the selected backend.
- Semantic auto-retain pauses while the `memory` role is unassigned instead of using the main model. The Roles view shows the memory role as required (local, sharpshooter) or optional (semantic) rather than "follows main".
- Settings → Semantic memory → Embedding model assigns the `embedding` role instead of writing half of an advanced override, and `validate` rejects a half-filled `embedding_base_url` / `embedding_model` pair. `/memory clear` on semantic memory clears only the project bank.
- The embedding role picker also lists models whose kind the server does not declare, labelled "unclassified".
- The system prompt now says when to use the memory tools the selected backend offers (`recall` for past decisions and preferences the repository does not show, `retain` for durable facts), for the root agent and for subagents that have them. Before, only auto-learn had guidance, so the default backend's tools were used rarely.
- The `zip` dependency moves to 9.x because every 4.x release was yanked; ZIP members whose names are not valid UTF-8 are now rejected in documents, archives and runtime downloads instead of being lossily decoded.

### Fixed

- Memory recall no longer discards keyword results when the embedding service is slower than the recall deadline.
- Hindsight writes queued by earlier sessions or history generations are now sent; sharpshooter envelopes and observations from turns finished while maintenance was busy are no longer stranded.
- The memory-paused notice reappears after settings change the backend, with consistent next steps.
- Memory tools remain available to lean/local models, and `learn`, `reflect` and the auto-learn guidance reach the root agent.
- Semantic memory: consolidation no longer merges facts whose numbers differ ("limit is 1 rps" vs "limit is 2 rps"), which discarded the correction and kept the stale value. `/memory clear` also drops turns queued for extraction instead of re-extracting them into the cleared bank. An extraction reply wrapped in one Markdown code fence is accepted.
- Semantic memory failed with "database is locked" when a second dial session, or a background thread, opened the store while another connection had it open: each open switched the file from WAL to rollback-journal mode and back, and that switch cannot wait for other connections. The store now stays in WAL mode.
- Background compaction on ChatGPT plans no longer injects an unsupported output-token limit into the summary model profile. Other providers retain the summary budget, and explicitly configured unsupported overrides still report validation errors.
- The `browser` tool failed with "Chromium is not installed" when `browser.playwright_module` pointed at a Playwright whose own Chromium revision was never downloaded, even though other Chromium builds were installed. It now falls back to the newest complete Playwright build (dial's private runtime, `PLAYWRIGHT_BROWSERS_PATH`, or Playwright's per-user cache such as `~/Library/Caches/ms-playwright`) and then to an installed Chrome, Chromium or Edge. The built-in runtime also uses this fallback when its Chromium download fails, for example offline. When no browser is found, the error gives the exact `node …/cli.js install chromium` command for the configured Playwright.
- Scouts and other read-only subagents no longer get the `retain` and `learn` tools.
- Windows: private-file verification accepts files owned by `BUILTIN\Administrators`, which an elevated token creates; the DACL still grants only the current user.
- Requested synchronization access when opening Windows files and directories for deletion, fixing native deletion failures.

## [0.1.8] - 2026-10-15

### Added

- `/model defaults` and the model-settings shortcut open shared local/cloud context defaults in global scope.
- Multi-turn benchmark journeys cover forced compaction and corrected requirements.

### Changed

- Kept `message` available whenever `task` is offered, avoiding schema changes as workers start and stop.
- Stateless read-only shell calls can join parallel observation groups; named sessions and background calls remain serial barriers.
- Enter dispatches the slash command exactly as typed; Tab/Right accepts completion suggestions. Queued-message editing preserves routing and order, and Enter on an empty draft can stop the current turn and send the oldest queued message.
- Approvals preserve full tool descriptions while transcript summaries remain bounded.

### Fixed

- A smaller provider-accepted summary budget applies to remaining compaction windows after an overflow, avoiding repeated oversized sibling requests.
- Repeated-failure stops include the last concrete tool error, and automatic focused checks disclose changed file types they did not cover.

## [0.1.7] - 2026-10-15

### Fixed

- Limited sandbox toolchain-cache setup to non-Windows platforms, fixing Windows compilation.

## [0.1.6] - 2026-10-15

### Fixed

- Updated the hashline integration regression to verify that an unseen-line refusal supplies read evidence for a direct retry.

## [0.1.5] - 2026-10-15

### Added

- The stats ledger records each request's transport and cache-invalidation fingerprint (`transport`, `invalidation`, `common_prompt_bytes`, `prompt_bytes` in `requests`), so a prompt-cache miss can be attributed to a prompt change or to the provider.
- **Teach this model** (`/settings` → Model → Learning, `improve.teach`): an opt-in switch that lets a local model (MLX, Ollama, LM Studio) learn from your coding sessions. Turns are recorded, and the latest version admitted by the evaluation gate serves the session, LoRA adapter included. Turns are approved without typing scores: committing a turn's exact changes, Alt+Up, or passing behavioral checks counts as good; Alt+Down or `/undo` as bad. Hosted models are never recorded.
- Checkpoints record and restore journaled file changes under `/add-dir` workspace roots as well as the primary project, refusing restores into detached or redirected roots.

### Changed

- Release binaries use thin LTO instead of fat LTO with one codegen unit. Release builds start when the tag is pushed and run alongside CI; publishing still waits for CI on the tagged commit. CI builds and tests use the `ci` profile without debug information.
- On models with very large context windows, the history used for compaction and pruning is now capped at 262,144 tokens by default (`efficiency.history_token_cap`; 0 restores the full window). On a 1M-token window, automatic compaction now starts at about 178k tokens instead of 680k. Windows of 262k tokens or less are unaffected.
- The bash interceptor (`[bash_interceptor]`) is now wired into the agent's `bash` tool and on by default in a new `hint` mode. A command that only duplicates a dedicated tool (`cat`, `sed -n 'A,Bp'`, `grep`/`rg`, `find -name`, `sed -i`, `echo >`, `nohup`, dev servers) still runs, and its result gains one line naming `read`, `grep`, `glob`, `edit`, `write` or `bg`. Batched compound commands are left alone, because one batched call saves model round trips. `gh run view|list` and `gh pr checks` results that still show an unfinished run get a hint to wait once (`github` op `run_watch`, or `gh run watch` with `bg` `wait`) instead of polling. `mode = "block"` keeps the old refusal behavior. Before this change the setting was accepted but never applied.
- Interceptor rules: `cat >file` and `cat <<EOF >file` count as writes, not reads; `tail -f` points to `bg`, not `read`; `find` with `-exec`, `-delete`, time, size or permission predicates is no longer flagged; `perl` counts as an in-place edit only when `-i` is one of its leading switches; and the service, background and watch rules name `bg`.
- Session pickers prioritize pinned sessions and recent activity, hide unpinned empty sessions by default, support word-order-independent search and show prompt/answer previews.
- Private Dial storage remains excluded from native tools and sandboxed commands even when it sits within a workspace such as the home directory; starting a workspace inside private storage is refused. Sandbox `off` remains an explicit isolation opt-out.

### Fixed

- GPT background compaction requests now send an empty tools array instead of null, avoiding HTTP 400 errors from endpoints that require an array.
- Resuming or reopening a session could fail with "already open for writing" right after its writer closed, because a tool process being started at the same moment briefly holds a copy of the session file's lock. Reopening now waits up to two seconds for such a lock before refusing. This also removes intermittent failures in the session and resume tests.
- Fewer avoidable tool failures and bookkeeping rounds. `codebase_memory remember` normalizes cited paths (`./`, `path:12-40`, absolute paths in the root) and re-indexes changed sources inline instead of refusing, and names the path when it still cannot. Sandboxed dev commands get writable uv/pip/npm/Go/XDG caches under dial's cache directory. Generic recovery advice is no longer attached to mechanical errors. A response that sends only `todo` updates gets a once-per-turn nudge to do the work in the same response.
- An edit that touched lines no read had shown failed with "read them first", which cost a read call plus a retry. The error now shows those lines and counts them as read, so the same edit can be re-issued directly. Nothing is written until then, and lines whose snapshot is stale still need a fresh read.
- ChatGPT/Codex sessions lost nearly all prompt caching after an idle gap (a background wait, a long tool, a pause before the next message). The reused websocket had been dropped by the server, its first write failed, and the session was moved to SSE for the rest of the process. SSE requests carried no session affinity headers, so they reached arbitrary servers. Idle sockets are now replaced before use, a dead reused socket is reconnected and the request replayed instead of switching to SSE, and SSE requests send `session_id`/`conversation_id`.
- `/outcome` and `/undo` feedback had nowhere to go in coding sessions, and `/improve` told you to use them anyway; both now record when Teach this model is on and say how to turn it on otherwise.
- `/add-dir` expands `~` and attached directories participate in native file access.

## [0.1.4] - 2026-10-15

### Added

- Native Cursor provider: `/providers` sign-in, model catalog, usage report and streaming chat with tool-call handoff over Cursor's Connect/protobuf agent protocol, with no Node or Bun runtime. Cursor's protocol is private, so this path is verified against local fake servers only.
- `semantic` memory backend: per-project and user-level SQLite banks with keyword (FTS5) recall out of the box, hybrid keyword + embedding recall when the `embedding` model role is assigned (Alt+M lists only embedding-capable models for it), automatic fact extraction after substantive turns with the `memory` role (`memory.semantic.auto_retain`), periodic duplicate consolidation (`consolidate_interval_minutes`), a token budget, and `/memory rebuild|history|update|forget`. Saved settings that selected the earlier sidecar memory backend migrate to `semantic`.
- Skill packages: `/skills install|update|remove|installed|search` and `dial skills …` install skills from Git URLs (`url@ref#path`) or user-configured registries (`skills.registries`), with a lock file recording the resolved commit and integrity, a Skills tab in `/extensions`, and precedence project > user > packages > other tools' skill folders. Install scripts never run.
- Browser relay: `dial browser-relay install|serve|status` and a bundled Dial Chrome extension let the `browser` tool drive your logged-in Chrome tabs over a token-authenticated loopback relay, with no remote-debugging flag (`browser.relay`, `browser.allow_attach`, `DIAL_BROWSER_RELAY`).
- Built-in shell: `shell.backend = auto | system | embedded | powershell`. `auto` uses a system bash (Git for Windows bash on Windows), otherwise a built-in bash-compatible shell with common coreutils. The built-in shell can be compiled out with the `embedded-shell` feature.
- Isolation backends for workers (`isolation.backend`): `auto` picks overlayfs (kernel, then fuse-overlayfs) on Linux, `clonefile` on macOS and ProjFS on Windows, then a git worktree, then a copy, and says in the status line which one ran and why. Overlay hides secret files with pre-created whiteouts; dependency directories stay visible and are never merged back. ProjFS is compile-checked only.
- `message` tool: the parent and live workers exchange short messages (`to`: a worker id or label, `parent`, or `all`), delivered at the recipient's next step with bounded mailboxes. The Workers panel shows recent traffic; replaces the `task` action `message`.
- Word completion in the composer: a dim ghost finishes the word you are typing from your past prompts and this project's identifiers and file names; Tab or Right accepts (`ui.word_completion`). Prompts that look like secrets are never learned.
- `judge` model role (falls back to `small`, then main) for cheap typed decisions, with a 30-day local answer cache. `thinking = "auto"` (`--thinking auto`, `/effort auto`, Settings) judges each user turn's reasoning effort once; judge calls appear in session usage. The judge can be the Laya decision engine (Alt+M → Roles → judge → “laya/decision checkpoint”). It uses the decision role's checkpoint through Laya's typed `choice` API.
- `read` opens `.epub` books in reading order, with `[chapter N: title]` markers and a `:chapter=N` selector.
- Benchmark reports record each failed case's redacted reason (`evidence.agent_error_detail`) and flag runs in which no case reached the model (`invalid_run`); such runs exit non-zero, cannot serve as baselines and are never recommended by machine ranking.
- Directory reads list directories first, then files, by name, and name ignored/generated directories without expanding them; complete `glob`/`grep` walks report a one-line coverage footer.
- `memory_update` and `ast_search` are loadable on demand instead of offered on every request.
- Interface pass: brand gradient tokens (`brand.start`, `brand.mid`, `brand.end`; themes without them derive one from their palette); a welcome banner with a gradient wordmark, a readiness card (model, project and branch, approval and sandbox) and numbered starters; a working shimmer and pulsing spinner; outcome marks and timing on every turn's closing rule (`ui.show_turn_stats` now defaults on); reasoning shown by default; rounded frames and `◆ Title` panel titles everywhere; `/help` and the action palette share ten command categories, with Maintenance and Learning folded until `/help all`.
- Workers panel and live worker card: a roles line that groups roles following the main model, a running/total count, and one row per worker with its task, steps and elapsed time. The transcript view shows a name and model rule and marks successes and failures; internal IDs and raw tool-argument JSON are gone, and a worker with no current tool reads "thinking".
- Command results read as finished panels: background commands (`/usage`, `/images`, `/update`, `/setup` installs and others) fill one panel in place instead of printing "Started" and each line separately; `/setup` groups installed and missing capabilities in aligned columns; `/computer` and `/session` print labeled rows; `/debug` separates what runs from what Dial lacks; `/policy` and `/experience` say on and off instead of true and false.
- Bare commands explain themselves: `/search` and `/outcome` show usage with an example, `/todo` explains when tasks appear, `/effort` says how to rescan reasoning levels, and bare `/wt` lists worktrees (creating one, which moves the session, now needs `/wt create`).
- `/plan-yolo` with no `small` role hands execution to the main model and says so; naming a role with no model now says how to assign one.
- Clarifying questions open as a framed panel with radio marks; the question card shows the question and the chosen answer instead of JSON. `ask` is offered directly when enabled.
- Approval prompts, the session picker and the question dialog use the shared panel title and `›` pointer; the plan card lines up with other tool cards.
- Providers list the ones you can use first; providers you have not set up and local servers that are not running read as neutral states instead of warnings and errors.
- A failing model request explains itself once per turn instead of adding a notice for every retry attempt.
- `/context`, `/approval` and `/permissions` say what the value means and how to change it; settings rows show a source badge only when a value is overridden; Workers and Processes titles count in words.
- The light Dial theme's rules and frames reach 3:1 contrast against white.
- In-session commands for features that were command-line only: `/advisor`, `/external-thinking` and `/plan-yolo` toggle the `--advisor`, `--external-thinking` and `--plan-yolo[-into]` modes for the running process; `/gc`, `/anonymize`, `/images`, `/update`, `/benchmark` and `/schedule run` run the matching `dial` subcommand as a cancellable background job with its output in the transcript; `/schedule list|add|remove|log` edits the project's schedules; `/relay start|stop|status` runs a local collaboration relay (stopped when dial exits); `/hooks` lists configured lifecycle hooks.
- `--approval-mode write` maps to the `write` approval tier instead of being rejected.
- Background shell jobs: `bash` accepts `background: true`, and a command still running after `[shell] auto_background_secs` (default now 15; `0` disables) moves to a background job on its own. Completions reach the model as a transient message in its next request. A turn that would end while `bash`-started jobs still run waits for them (up to 30 minutes) instead of ending early. `bg` is always offered with `bash`.
- Worker hub (Alt+A, `/agents`, double-Left): a split roster and inspector, with the inspector behind Tab on terminals under 96 columns. Each roster row shows status, name, parent, unread messages, role/model, task and metrics (cost, time, requests, tools, tokens, context, last activity). The order stays stable while the hub is open, there is a flat or by-parent tree view (`t`) and a fuzzy filter (`/`). The inspector shows task, current tool and retry, usage, lineage, outputs and isolation, and recent activity. An Activity tab (`2`) lists responses, tool calls, errors, messages and lifecycle events across workers, with a kind filter (`f`), scope (`s`), follow (Space) and search. You can message a running worker, resume a finished one directly with a prompt (`m`), and cancel with `x` pressed twice; the mouse selects, opens and scrolls. Enter opens a full-screen live transcript of the worker, drawn with the main view's tool cards and reasoning blocks (Ctrl+O expands them), with scrolling, follow-at-bottom and a message/continue box. Alt+Shift+A opens the most recently active worker and cycles on repeat. A pinned Workers block above the composer (`ui.pinned_workers`, `ui.worker_live_preview`) and a `2/3 workers · $0.14` status segment show live workers, and a short notice says when one finishes while the hub is closed. Each child's conversation, usage and outputs persist under the session's state directory. `ui.worker_shards` migrates to `ui.pinned_workers`.
- Local sampling configuration and a model settings UI (`dadb48b`).
- Settings handling enhancements and a question dialog (`ae940c4`).
- Notebook and editing functionality with detailed tool descriptions (`066b6a3`).
- `dial benchmark --ablate-assistance`: runs `raw`, `dial` and per-feature ablations on one suite and prints correctness, tool-error, malformed-call, token and wall-time deltas; `[[configurations]].assistance` overrides in machine profiles.
- Constrained tool-call repair for LM Studio (`response_format` json_schema) and Ollama (`format`): one schema-constrained retry after a malformed local tool call (`assistance.constrained_repair`, `capabilities.structured_output`).
- MLX tool-call grammar covers the gemma4, function_gemma, glm47 and mistral tool formats in addition to JSON `<tool_call>` templates.
- Opt-in learning from other models' verified work into local LoRA data (`training.learn_from`, `learn_from_all_verified`, `learn_from_max_percent`).
- `[local_runtime]` MLX speculative decoding (`draft_model`, `num_draft_tokens`) and KV-cache quantization (`kv_bits`, `kv_group_size`, `quantized_kv_start`), per model profile and per benchmark configuration.
- Automatic escalation to the `coach` role (formerly `stronger`) after repeated failed rounds, under the escalate tool's approval decision (`escalation.auto_after_failed_rounds`, `max_auto_per_turn`).
- `dial models recommend`: RAM-aware fit and context estimates for downloaded MLX models.
- Portable adapter and steering packs: `dial improve export|import|evaluate`, `dial steering export|import|promote`; imports never activate without local evaluation.
- Harder gate-only task families and adaptive primary-suite tiers so strong baselines are not at the ceiling.
- `assistance.tool_grammar` and `assistance.repair_hints` toggles.
- Passing behavioral checks on a clean turn (every behavioral check in the turn passed after the last edit) record a `checks:behavioral` outcome of 100, so such turns count as verified live turns; `/outcome` and `/undo` replace it.
- `/improve` reports the verified live turn count and names the gate blocking the next background cycle (pause, background off, cloud `max_daily_usd = 0`, cooldown, turn count, resources).
- Protocol live voice sessions: `live_start`, `live_mute`, `live_stop` and `live_listen` over the RPC control channel (not ACP). While a session is active, `send` text gets its instructions and finished answers are read aloud; speech failures arrive as `live_error`. Documented in `docs/voice.md`.
- MCP legacy HTTP+SSE transport (`transport = "sse"`): the event stream opens before `initialize`, announces the POST endpoint (same origin only), and carries every reply; a lost stream reconnects like other transports.
- MCP server `instructions` are added to the system prompt, each truncated to 2,000 characters (8,000 in total) and labeled as untrusted third-party text.
- `decision` is the Laya checkpoint: assign it in Alt+M → Roles (local path or HF repo id) or with `dial laya install --checkpoint`; the managed Laya service restarts when the checkpoint changes. A legacy chat-model `decision` role migrates to `memory`, and sharpshooter decision memory uses the `memory` role.
- Alt+M → Roles shows each role's effective model and its source (assigned, falls back to main, Laya checkpoint, or not set), with a line on what uses it. Background calls note which role ran.
- Reviewer subagents and review workflows use the `tester` role; the `planner` subagent and plan mode use `planner`; `security-reviewer` is no longer a role mapping, since no such subagent exists.
- Embedding models are detected from checkpoint metadata (sentence-transformers files, `architectures`, `model_type`), not from names. Causal and conditional-generation models are never offered as embedding models.
- The `codebase.architecture_model` default that follows the main model is shown as "architecture setting" in Alt+M → Roles, not "Assigned".

### Changed

- README.md is a short index; its detailed sections moved into `docs/` (new: `benchmarks.md`, `configuration.md`, `improvement.md`, `terminal-interface.md`, `tools.md`). `src/agent/mod.rs` is split into focused submodules with no behavior change.
- Built-in and extension tool calls run on a helper thread while the UI keeps painting and taking input, so a slow `grep`, LSP query, web fetch or MCP call no longer freezes typing and scrolling. The agent itself still runs on the UI thread; moving it is separate work.
- The default roster drops `forget`, `memory_history`, `memory_import`, `experience` and `edit_preview` from every request; they stay in the catalog and load on demand like the other specialists.
- First run opens provider setup (sign in or add an API key for a hosted model) before the local model list; Esc switches to the local list.
- Long error chains in the transcript are shortened to what failed, the immediate reason and the root cause ("A: B … root"); short messages are untouched.
- New default approval mode `write`: workspace edits, file writes and non-destructive shell commands run without a prompt; recursive deletes, history-rewriting git, privilege escalation, piping downloads into a shell, and tools that leave the workspace (network, browser, MCP) still ask. `ask` keeps the old behavior; Shift+Tab cycles write → auto → readonly → ask. The approval prompt gained "Always allow in this project", which saves the rule to the project's `permissions.toml`.
- Progress guards no longer end the turn on first trigger. A repeated observation, a tool failing in a row or a stalled todo now resumes the model with a continue notice up to `reliability.auto_continue_rounds` times (default 2) before the "Recovery needs direction" prompt appears.
- Recovery hints are appended to a tool error only once the same tool has failed twice in a row; the first error stands on its own.
- Internal bookkeeping no longer lands in the transcript: memory and repair lookups that are unavailable, compaction scheduling, architecture maintenance, tool-recovery capture, version switches and the per-turn "Project experience is unavailable" line are diagnostics now (`/policy` and `/experience` still show them).
- Reasoning text is shown by default (`ui.show_thinking`); Ctrl-T style toggle unchanged.
- Settings under the Improvement tab and the Laya, Project understanding, Adaptive policy and Decision memory sections are hidden behind "Show advanced"; the harness commands (`/reliability`, `/policy`, `/steering`, `/experience`, `/understanding`, `/laya`, `/improve`, `/outcome`, `/autoresearch`, `/compute`) list after the coding commands.
- The welcome screen points to `/providers` for a hosted model first; `/setup` is named as the local MLX installer.
- The default tool offer is the core roster plus essential integrations when configured (`find`, `lsp`, `bg`, `git`, `web_fetch`, `web_search`, `ast_search`). Other catalog tools are listed with a one-line description and loaded with `tool_load` instead of sending every schema each request. `assistance.compact_tools=true` retains bounded discovery for small local models.
- Tool results are shown whole up to the per-model limit, now 48 KiB (was 24 KiB, with successful inspections cut to 8 KiB and `efficiency.tool_preview_bytes` 4096 on top). `read` and `grep` pages grew to 48 KiB. `efficiency.tool_preview_bytes` defaults to 0 (no extra cap).
- The system prompt uses short MUST/NEVER rules about engineering, tools, workflow, verification and delivery, removing the separate harness-mechanics paragraph.
- Per-turn ambient context is opt-in: `codebase.ambient_context` (saved architecture notes and outlines, default off; `codebase_memory` remains callable), `assistance.repair_hints` (verified repair patterns and matching past repairs, default off) and `efficiency.task_packet` (the transient task evidence packet, default off). Laya advice was already opt-in.
- Harness-initiated verification is opt-in: `verification.automatic_checks` (default off) controls the behavioral baseline before edits, focused checks at `finish` and after the turn, and the automatic repair rounds. `verification.enabled` still records checks the model runs and gates `finish` on failed, unrepaired checks; the prompt requires a smoke run before yielding.
- History stays byte-stable until compaction: `compaction.supersede_reads` and `compaction.drop_useless` default to off, so older tool results are not rewritten under context pressure.
- `reliability.measured_interfaces` defaults to off: one-call-at-a-time mode and the per-request contract restatement only apply when turned on for a model that cannot batch calls.
- `codebase.synthesize_architecture` defaults to off; `/understanding build` runs it on demand, so a completed turn returns without a local summarization call.
- Claude requests think by default: a profile that leaves `thinking` unset gets the catalog's documented mode for that exact model (adaptive, or a budget of half the output allowance between 1,024 and 16,000 tokens) on the Anthropic API and Bedrock; temperature and top_p are then omitted. `thinking = false` keeps it off.
- `bash` runs in the project root by default; use `cwd` for subdirectories instead of prefixing `cd <root> &&`.
- Repeated `read` of an unchanged range returns a short pointer to the earlier result while that result is still shown in full, instead of the same text again or a withheld error. `read` takes `paths` to read up to 16 targets in one call.
- Prompt tool-use guidance asks the model to batch independent reads, searches and checks into one response.
- `todo` accepts the shapes models send: `op` is inferred from `tasks` (set on an empty plan, append otherwise); `findings` is an alias for `finding`; unknown keys fail with a corrected call; `start` without an index starts the first pending task, and `done`/`drop` without one target the single open task when unambiguous.
- Hashline target errors include a concrete example (`PUT 12.=12:` plus `+` rows).
- Finish refusal for open todos names the exact `todo` calls to batch before `finish`; finish is refused while `bash` background jobs run.
- Syntax advisories no longer parse `.zsh`/zsh rc files with the Bash grammar; zsh is reported unsupported, so it cannot produce false parser errors.
- `[improve] background` defaults to `true`, matching the documentation. Cloud spend stays off until `max_daily_usd > 0`.
- `[budget]` documentation: `0` (the default) or unset disables the cap.
- `dial config list/get` show legacy model-role and memory keys in their migrated form, matching what the loader uses.
- Post-turn focused verification now records its checks as run, so a turn whose checks pass after the last edit is no longer reported as edited but unchecked.
- Token-efficiency work (`fe17c89`).
- Guards and prompts updated (`c339c09`, `f6a7ac1`, `64ced40`).
- Documentation describes verification, recovery, favorites, and runtime controls (`01a1d0f`).
- Role assignments distinguish chat helpers (`main`, `small`, `judge`, `coach`, `tester`, `planner`, `memory`) from the Laya `decision` checkpoint and the `embedding` model. `judge` falls back to `small`, then main; an unset `decision` uses an installed Laya checkpoint, if available, not a chat-model fallback. Embeddings have no chat fallback, and model-calling memory requires its own explicit assignment. Legacy role keys migrate on load; `stronger` becomes `coach`, `--smol` sets `small` and `--slow` sets `coach`.
- Model-calling memory (`local` or `sharpshooter`) requires an explicit model role. Missing assignments now leave memory inactive with a setup error instead of preventing startup, so Alt+M → Roles remains reachable. Restart after assigning the roles to activate memory; no backend or chat-model fallback is silently selected.
- Codex WebSocket write disconnections (including broken pipes on cached sockets) now follow incomplete-stream recovery: the failed attempt is discarded and subsequent retries use SSE, without executing partial tool calls or replaying inline after callbacks.
- Delegation is on by default: `task` and `skill` are offered without a complexity gate (explicit profile allowlists still win) and survive tool compaction. The system prompt is rebuilt when the offered tools or policy change.
- `task` calls take a shared batch `context` and per-item `task`, `solution_space`, and optional `skills`; the `prompt` field is removed. Each child receives its role prompt, the parent goal, open todos, bounded working state, the shared context, its assignment and preloaded skill bodies.
- A user message that shares words with a skill's name or description gets a one-line `skill` hint; reviewers can load skills.
- Subagent results report each child's model role and model.
- No investigation planning gate: after a fixed number of unplanned reads/searches (4–10), the next request no longer withholds every tool except `todo`/`finish`. The opt-in `reasoning_guard.require_plan` gate is unchanged.
- No end-of-turn review round: finishing after edits or non-allowlisted shell commands (`cargo test`, builds) no longer forces another model request with the diff or `git status/diff` instructions, and `finish` is no longer bounced for a pending review. Changed files are listed for the user when the turn ends; configured focused verification still gates `finish`.
- The visual-inspection reminder no longer forces a round; a missing inspection is still disclosed in the final answer.
- The post-edit Laya evidence review that blocked the end of each editing turn is removed; Laya still suggests a retrieval scope before each prompt.
- The per-request `[Current executable tool contract]` message is sent only in single-call mode or after a tool-contract failure; the offered schemas carry the contract otherwise.
- Harness notes added to one request (todo/recovery reminders, background notices, loop redirects, contract guidance) are merged into a single message.

### Removed

- Implementations that ran on another harness's packages or services were replaced by Dial's own (see Added): the Cursor runtime bridge, the sidecar memory backend with its `memory_edit` tool and local embedding server, the hosted skill registry, and the external browser relay. Detection of an externally shared Laya service and that harness's skill roots are gone. Wire and on-disk identity is Dial's own: the ChatGPT/Codex `originator`, the Z.AI key name, LSP `hostInfo`, security fingerprints (`dial-security/v1`), ratchet state (`.dial/ratchet`), X11 MPX device names, kernel prelude globals, portal state, and `DIAL_*` environment overrides (`DIAL_BROWSER_TERN`, `DIAL_BROWSER_CMUX`, `DIAL_COMMIT_*`, `DIAL_GEMINI_CLI_VERSION`, `DIAL_ANTIGRAVITY_*`). Existing security findings get new fingerprints, and saved ratchet state under the old directory is not read.
- Unreachable code: the automatic reliability check (`reliability.auto_check`) and its background worker, the write-only subagent store (`agents.sqlite3`), the composer's unused Vim layer, the unused syntax-highlighted diff renderer (dropping the `syntect` and `two-face` dependencies), the sshfs helpers, MCP manual reconnect, plugin auto-update, and other dead functions, fields and re-exports. Saved configuration that still contains removed keys is migrated on load.
- Duplicated hex encoders were consolidated into one; MIT attribution for adapted code now lives in `THIRD_PARTY_NOTICES`, which release archives, the Docker image and the Homebrew formula ship instead of two separate license copies.

### Fixed

- Windows install is one PowerShell command: `scripts/install.ps1` runs from `irm … | iex`, and from `gh release download … | Out-String | iex` while the repository is private. It works in Windows PowerShell 5.1 and PowerShell 7 with no OpenSSL, verifies the signed `SHA256SUMS` with a built-in Ed25519 check, adds Dial to the PATH of the user and the current session, and runs the x64 build on ARM64 under emulation. Releases now publish `install.ps1` with the signing key embedded. The installer is tested on Windows in CI and against the real archive at release time. The Windows `bash` tool description now says commands run in bash (Git for Windows or the built-in shell) unless `shell.backend = "powershell"`.
- `install.sh` works on stock macOS: when the `openssl` on PATH is LibreSSL (no Ed25519 `pkeyutl -rawin`), it uses a Homebrew OpenSSL 3 and otherwise says to `brew install openssl@3`. Its unsupported-platform message points native Windows users to `install.ps1`. The Windows installer CI job no longer fails as an invalid workflow (`shell` cannot read the matrix; it is set through `defaults.run`).
- File walks and the codebase index skip nested linked git worktrees, so a worktree checked out inside the project is no longer indexed as project source; saved understanding that cites a deleted file is now stale (`source_status: "missing"`) instead of "unchecked".
- Background PTY output retries temporary nonblocking-read unavailability instead of failing capture and terminating the job.
- Clearing the `decision` model role in project scope preserves its inheritance marker instead of migrating it to `memory` and leaving the original assignment active. Role-clear feedback reports when an assignment in another scope is still effective.
- Roles that fall back to the main model explicitly show `unassigned`, so clearing an assignment remains visible even when the fallback uses the same model.
- Ordinary coding output stays quiet, external settings refreshes preserve launch model controls, and terminal changed-file summaries appear once in the review footer. `--thinking off` works without manual profile setup on Anthropic and OpenRouter.
- Remote model streams (Anthropic, ChatGPT, OpenAI-compatible hosts) now default to a 300 s limit on both the first-event wait and silence between events (`remote_model_idle_timeout_secs`; previously unlimited, so a stalled stream hung with no output). A stall fails as a transient error and retries under `retry.max_attempts`. Local model servers on localhost or the LAN stay unlimited, and `0` opts out. Non-streaming remote calls are capped at the same limit.
- ChatGPT/Codex requests always send `prompt_cache_key` for the session when one exists, unless the profile sets `prompt_cache = false`. Previously the key was gated on the profile's `capabilities.prompt_cache` flag, so subscription requests never sent it. The API-key OpenAI path is unchanged.
- Runtime recovery, project verification, and model favorites (`48a2aa1`).
- Gate evaluation retries transient infrastructure failures (429/5xx, timeouts, model load) and excludes persistent ones symmetrically, reporting the category instead of aborting the whole evaluation.
- Feedback proposals tolerate non-JSON replies from local models (lenient parse, one stricter retry, configured `feedback` role).
- Manual compaction with nothing to cut is a successful no-op (`compacted: false`, "nothing to compact yet") instead of an error; automatic overflow compaction still fails when the request cannot fit.
- A single oversized turn picks the harder cut before the first summary pass, so summarization no longer exhausts its step budget.
- LM Studio models backed by an on-disk MLX checkpoint report how to switch to the `mlx` provider for training.
- Documentation and validation no longer claim Dial-owned MLX lacks constrained tool decoding.
- Agent loop: compaction retries keep the tool list; a failed verification repair round no longer leaves the backend unusable; custom checks without extensions run for shell-only edits; `finish` is refused when live-task state cannot be read; the `stop` hook's block verdict now continues the turn (bounded); `/session move` rebinds checkpoints to the new project; fallback models are tried in order when one cannot be built.
- Telemetry and the stats ledger are now recorded (requests, failures, tools, turns) and flushed on exit; `foreign_sources` is honoured.
- Providers: 429 rate-limit bodies no longer trigger compaction; Gemini/Cloud Code `RESOURCE_EXHAUSTED` throttles with a retry delay are retried; account rotation on the final attempt no longer panics; Anthropic no-argument tool calls are no longer treated as malformed; stateless Cursor replay, GitLab Duo token errors, Anthropic OAuth callback on macOS, GCE metadata ADC and `CLOUDSDK_CONFIG` fixed.
- Tools: MCP servers without tools connect; MCP DELETE carries the OAuth token; short-lived MCP tokens are used; background PTY jobs report the rendered screen and `/bg` opens the jobs panel; large plugin responses no longer stall; LSP renames route to matching servers with annotations; git output parsing keeps stderr out of data and handles quoted paths; idle `cancel` no longer poisons the next kernel/eval cell; new files get umask permissions; edit engines handle `--`/`++` body lines, overlapping matches and diff context prefixes.
- Storage and CLI: `dial -c`, `share` and `anonymize` pick the newest session even with pins; huge retention/gc values no longer wrap; torn training-data lines no longer block harvest; schedule state is written atomically; `/setup providers`, LSP dependency settings and workspace command help work; the git panel works from repository subdirectories and stages CRLF hunks byte-exactly.
- UI: Alt+] (next favorite model) works; Ctrl/Alt chords match with Caps Lock; worker-thread panics no longer tear down the terminal; streamed text is replaced correctly when the final text differs.
- Setup and distribution: Hindsight no longer reports ready just because Docker is installed; cancelled or timed-out setup steps stop their whole process group (npm/uv/brew children); `dial update` accepts release archives over ureq's 10 MB body cap and bounds its network requests with timeouts; the release smoke checks, the Homebrew formula checksum updater (each archive now updates its own digest) and both installer version checks match the version token of `dial --version`.
- Sessions: `dial -c` skips empty sessions; `/new`, `/clear`, `/resume`, `/fork`, `/delete` and `/move` reset plan mode, stop `/loop`, use the live project and model, and swap per-session modes, `/switch` selection and cost; `/delete` and `/move` no longer leave partial state; torn session tails no longer block move/fork/import; the picker and RPC prefix lookups no longer parse every session.
- Approvals: bash permission rules match through absolute paths, `env`/assignments, wrappers, `sh -c` bodies and git global options; "always allow" never stores a grant broader than the approved command; `/memory clear` requires approval; `post_tool_use` no longer fires for denied calls.
- Providers and transports: unknown stream events/deltas no longer abort replies; in-stream rate-limit and overload errors retry; Anthropic `end_turn` maps to `stop` and tool errors are sent as errors; `max_output_tokens` truncation returns the partial answer; streamed bodies use the 64 MiB stream cap. Codex unsupported upgrades and interrupted WebSocket streams can select SSE recovery without executing partial calls. OAuth-only providers (Copilot, Cursor, GitLab Duo, Gemini CLI, Antigravity, xAI) are listed and selectable after sign-in; ChatGPT sign-in works off macOS and keeps rotated refresh tokens.
- Tools: legacy MCP `sse` transport works and server instructions reach the prompt; installed plugins actually run; `session_start`/`session_end` hooks no longer fire on settings rebuilds; LSP `start_on_write`, diagnostics for unopened files and format-on-write work; LSP file renames are checkpointed; mixed-line-ending files keep untouched lines' endings; web pages in legacy and UTF-16 charsets decode correctly; browser `aria`/`audit`/`trace_*` actions and attach-only mode work; `/bg` jobs keep output printed before adoption; `dial commit --dry-run` leaves the index unchanged and `[git] bypass_hooks` applies to `/git` and `dial commit`.
- Other: `[compaction] supersede_reads`/`drop_useless` take effect; `ui.history_limit` applies live; `dial config set` validates values; scheduled watches fire across `dial schedule run --once`; `dial -p` no longer spawns background workers or blocks on `ask`; the collab web viewer joins rooms; live voice RPC methods work and stopping speech is not an error.
- Strict tool schemas: optional arguments sent as `null` are treated as absent by every tool (finish, ask, task, todo, edit, kernel/eval, gh, artifact_read and others); `working_state` updates are validated.
- Turn lifecycle: Blocked and Incomplete turns list the files they changed; `session_end` reports the real session on quit and fires on session swaps; session-scoped "always allow" grants, trajectories and plan state no longer leak into the next session, and an approved plan survives a settings rebuild; Ctrl-C at an idle prompt no longer cancels the next prompt; Ctrl-Z suspends the TUI; collab guest aborts interrupt a running turn.
- Cancellation: Esc stops `wait` on subagents, `@diff` expansion, `/cleanse` checks, `/loop` conditions (which now run off the UI thread), MCP reconnects and gate retry backoffs.
- Processes and blocking: hung git/gh/sshfs/terminal helpers, plugins, MCP servers and readers that leave grandchildren holding pipes are bounded and reaped; `/collab start`, Smithery search/install/login and the live adapter monitor run as background jobs; killing background jobs no longer stalls the UI.
- Persistence: child transcripts are private (0600); rule, changelog, runtime, ratchet and image-blob writes are atomic; `dial commit --dry-run` restores the index atomically and reports a failed restore; session pins are locked across processes.
- Other: `[tools.<name>] parameters` reach the model and the program; `shell.bash_timeout_secs = 0` means no deadline; a failing focused check skipped by an interrupt stays a repair obligation; harness candidates on an adapter-bearing version pass integrity checks; `git.bypass_hooks` no longer disables signing for user-initiated commits; per-project settings may define hooks and extensions again (they live outside the repository).

## [0.1.3] - 2026-10-07

Historical source-version milestone: no matching local release tag is available. The date and changes below follow source history, not a verified published archive.

### Fixed

- Native calibration respects the opt-out; solve verification fails closed (`38171cb`).

## [0.1.2] - 2026-10-07

Historical source-version milestone: no matching local release tag is available. The date and changes below follow source history, not a verified published archive.

### Added

- Windows installer and release packaging with native runtime checks (`647f3dc`).
- Native operating-system boundaries ported for Windows (`55eceaf`).

### Changed

- Windows ACLs applied through the existing security handles (`b88d6e3`).

### Fixed

- Native Windows paths, file-lock contention, and test contracts (`48a60f4`, `6919f63`, `61ab408`).
- Native descendant PIDs and deterministic CI fixtures (`4471249`).

## [0.1.1] - 2026-10-07

Historical source-version milestone: no matching local release tag is available. The date and changes below follow source history, not a verified published archive.

### Fixed

- Intel Homebrew command lookup (`4afa9af`).
- Reset sockets recognized in the cancellation closure test (`d94df84`).
- Release installer filename corrected in the usage example (`f01f616`).

## [0.1.0] - 2026-10-07

Historical source-version milestone: no matching local release tag is available. This groups initial development through October 7, including October 5 commits; it is not evidence of a published archive.

### Added

- Steering, adaptive scheduling, git and syntax tools, and compute controls (`198734a`).
- LICENSE, CI, and ARCHITECTURE.md (`e2dd00f`).
- Mac and Windows-WSL installation and release builds (`5c0d9c4`).
- Authenticated installation from private releases (`a267515`).

### Changed

- Live steering prioritized and repeated agent work guarded (`ac4fb95`).
- Clippy autofixes applied (`21c514c`).

[Unreleased]: https://github.com/KiidxAtlas/dial/compare/v0.4.16...HEAD
[0.3.4]: https://github.com/KiidxAtlas/dial/tree/v0.3.4
[0.3.3]: https://github.com/KiidxAtlas/dial/tree/v0.3.3
[0.3.2]: https://github.com/KiidxAtlas/dial/tree/v0.3.2
[0.3.1]: https://github.com/KiidxAtlas/dial/tree/v0.3.1
[0.3.0]: https://github.com/KiidxAtlas/dial/tree/v0.3.0
[0.2.11]: https://github.com/KiidxAtlas/dial/tree/v0.2.11
[0.2.10]: https://github.com/KiidxAtlas/dial/tree/v0.2.10
[0.2.9]: https://github.com/KiidxAtlas/dial/tree/v0.2.9
[0.2.8]: https://github.com/KiidxAtlas/dial/tree/v0.2.8
[0.2.7]: https://github.com/KiidxAtlas/dial/tree/v0.2.7
[0.2.6]: https://github.com/KiidxAtlas/dial/tree/v0.2.6
[0.2.5]: https://github.com/KiidxAtlas/dial/tree/v0.2.5
[0.2.4]: https://github.com/KiidxAtlas/dial/tree/v0.2.4
[0.2.3]: https://github.com/KiidxAtlas/dial/tree/v0.2.3
[0.2.2]: https://github.com/KiidxAtlas/dial/tree/v0.2.2
[0.2.1]: https://github.com/KiidxAtlas/dial/tree/v0.2.1
[0.2.0]: https://github.com/KiidxAtlas/dial/tree/v0.2.0
[0.1.22]: https://github.com/KiidxAtlas/dial/tree/v0.1.22
[0.1.21]: https://github.com/KiidxAtlas/dial/tree/v0.1.21
[0.1.20]: https://github.com/KiidxAtlas/dial/tree/v0.1.20
[0.1.19]: https://github.com/KiidxAtlas/dial/tree/v0.1.19
[0.1.18]: https://github.com/KiidxAtlas/dial/tree/v0.1.18
[0.1.17]: https://github.com/KiidxAtlas/dial/tree/v0.1.17
[0.1.16]: https://github.com/KiidxAtlas/dial/tree/v0.1.16
[0.1.15]: https://github.com/KiidxAtlas/dial/tree/v0.1.15
[0.1.14]: https://github.com/KiidxAtlas/dial/tree/v0.1.14
[0.1.13]: https://github.com/KiidxAtlas/dial/tree/v0.1.13
[0.1.12]: https://github.com/KiidxAtlas/dial/tree/v0.1.12
[0.1.11]: https://github.com/KiidxAtlas/dial/tree/v0.1.11
[0.1.10]: https://github.com/KiidxAtlas/dial/tree/v0.1.10
[0.1.9]: https://github.com/KiidxAtlas/dial/tree/v0.1.9
[0.1.8]: https://github.com/KiidxAtlas/dial/tree/v0.1.8
[0.1.7]: https://github.com/KiidxAtlas/dial/tree/v0.1.7
[0.1.6]: https://github.com/KiidxAtlas/dial/tree/v0.1.6
[0.1.5]: https://github.com/KiidxAtlas/dial/tree/v0.1.5
[0.1.4]: https://github.com/KiidxAtlas/dial/tree/v0.1.4
[0.1.3]: https://github.com/KiidxAtlas/dial/commit/38171cb
[0.1.2]: https://github.com/KiidxAtlas/dial/commit/647f3dc
[0.1.1]: https://github.com/KiidxAtlas/dial/commit/4afa9af
[0.1.0]: https://github.com/KiidxAtlas/dial/commit/198734a
[0.3.5]: https://github.com/KiidxAtlas/dial/tree/v0.3.5
[0.3.6]: https://github.com/KiidxAtlas/dial/tree/v0.3.6
[0.3.7]: https://github.com/KiidxAtlas/dial/tree/v0.3.7
[0.3.8]: https://github.com/KiidxAtlas/dial/tree/v0.3.8
[0.3.9]: https://github.com/KiidxAtlas/dial/tree/v0.3.9
[0.3.10]: https://github.com/KiidxAtlas/dial/tree/v0.3.10
[0.3.11]: https://github.com/KiidxAtlas/dial/tree/v0.3.11
[0.3.12]: https://github.com/KiidxAtlas/dial/tree/v0.3.12
[0.3.13]: https://github.com/KiidxAtlas/dial/tree/v0.3.13
[0.3.14]: https://github.com/KiidxAtlas/dial/tree/v0.3.14
[0.3.15]: https://github.com/KiidxAtlas/dial/tree/v0.3.15
[0.3.17]: https://github.com/KiidxAtlas/dial/tree/v0.3.17
[0.3.16]: https://github.com/KiidxAtlas/dial/tree/v0.3.16
[0.3.18]: https://github.com/KiidxAtlas/dial/tree/v0.3.18
[0.3.19]: https://github.com/KiidxAtlas/dial/tree/v0.3.19
[0.4.0]: https://github.com/KiidxAtlas/dial/tree/v0.4.0
[0.4.1]: https://github.com/KiidxAtlas/dial/tree/v0.4.1
[0.4.2]: https://github.com/KiidxAtlas/dial/tree/v0.4.2
[0.4.3]: https://github.com/KiidxAtlas/dial/tree/v0.4.3
[0.4.4]: https://github.com/KiidxAtlas/dial/tree/v0.4.4
[0.4.5]: https://github.com/KiidxAtlas/dial/tree/v0.4.5
[0.4.6]: https://github.com/KiidxAtlas/dial/tree/v0.4.6
[0.4.7]: https://github.com/KiidxAtlas/dial/tree/v0.4.7
[0.4.8]: https://github.com/KiidxAtlas/dial/tree/v0.4.8
[0.4.9]: https://github.com/KiidxAtlas/dial/tree/v0.4.9
[0.4.10]: https://github.com/KiidxAtlas/dial/tree/v0.4.10
[0.4.11]: https://github.com/KiidxAtlas/dial/tree/v0.4.11
[0.4.12]: https://github.com/KiidxAtlas/dial/tree/v0.4.12
[0.4.13]: https://github.com/KiidxAtlas/dial/tree/v0.4.13
[0.4.14]: https://github.com/KiidxAtlas/dial/tree/v0.4.14
[0.4.15]: https://github.com/KiidxAtlas/dial/tree/v0.4.15
[0.4.16]: https://github.com/KiidxAtlas/dial/tree/v0.4.16
