# Dial polish review — 26 December 2026

The request column preserves the original observations, not necessarily current behavior. Changed means the named change is in the checkout. Verified means existing support was found in code or tests, not necessarily exercised on a device. Partial means work or verification remains. Open items have not been reconciled against their full request. Blocked items need the environment or reproduction described below.

Changed: 112 · Verified: 33 · Partial: 22 · Open: 0 · Blocked: 3


## Trust and setup

| # | Request | Status | Evidence or remaining check |
| --- | --- | --- | --- |
| 1 | **`/jobs` means the wrong thing.** It opens workers, while the RPC method `list_jobs` returns processes. `/hub` also opens workers, and `/bg` opens processes. | Changed | Command and safety wording aligned; platform execution tracked separately in 169. |
| 2 | **"YOLO" has two meanings.** `--yolo` and `--approval-mode yolo` mean auto; `--approval yolo` is a riskier mode. | Changed | Command and safety wording aligned; platform execution tracked separately in 169. |
| 3 | **The sandbox default is unclear.** The README says commands run unconfined, while `--help` calls `dev` the default. | Changed | Command and safety wording aligned; platform execution tracked separately in 169. |
| 4 | **Windows `strict` docs conflict.** The README says it uses an AppContainer; `docs/README.md` says Windows refuses it. | Changed | Command and safety wording aligned; platform execution tracked separately in 169. |
| 5 | **Unrecorded checks can look passed.** Desktop's turn summary can say "1 check: 1 passed" when no result was recorded. | Verified | turnReview.test.mjs covers unknown check results. |
| 6 | **Shell changes need a relaunch.** Desktop reads keys and PATH only at launch. | Partial | Shell reload removes obsolete imported variables from new Unix processes. Windows still requires relaunch. |
| 7 | **Setup ignores Dial's own Node and uv.** Some language-server installs still ask for system copies. | Verified | Setup dependency plans and setup tests cover private tools; see settings-setup-gaps.md. |
| 8 | **"Manual step needed" is a dead end.** Those Health rows have no button, link or copy action. | Verified | HealthSettings.vue:298–348 has batch exclusions, manual actions, executable selection and unsupported rows. |
| 9 | **11 commands are terminal-only:** `autoresearch`, `debug`, `gc`, `image`, `images`, `modelpreset`, `relay`, `security`, `setup`, `update`, `weights`. | Changed | Desktop handles bare /update, /setup, /gc, /images, /modelpreset, /relay, image generation, security scans and /debug report, dump, transcript and memory. By design, /weights, /autoresearch and /update VERSION open in Desktop's Terminal panel; /weights promote and revert are refused there because they would switch only that terminal session's model. Other /debug items describe the terminal itself. |
| 10 | **The Desktop UI audit is still open.** The passes I saw are all unchecked, and recorded results are partial and synthetic. | Partial | Inventory follows shared chat actions and Inbox. 536 IDs classified; every test file now has a named runner. The Browser panel smoke test and native sign-off remain. |
| 11 | **Installer:** clearly say what was installed, what was skipped and what to do next. | Changed | Windows CLI and Desktop-only installers explain the missing component. PowerShell execution still needs Windows. |
| 12 | **Windows installer:** it installs only the CLI; explain how to get Desktop. | Verified | scripts/install.ps1:477–479 explains CLI-only installation. PowerShell execution not verified. |
| 13 | **First model choice:** use the same order and wording in the terminal and Desktop. | Changed | Both pickers list favorites, recent, usable, needs setup, then unavailable for chat, with the reason. Terminal Recent comes from recorded requests; Desktop Recent from models chosen on that device. Setup wording says choose a model and connect a provider. |
| 14 | **Local server detection:** Desktop custom endpoints still need a typed URL. | Verified | ProviderSettings.vue:268,464,547,613 covers local discovery, secure prompts and projectless routing. No live sign-in or server test. |
| 15 | **Custom endpoints:** hide the environment variable field and open the secure key prompt after saving. | Verified | ProviderSettings.vue:268,464,547,613 covers local discovery, secure prompts and projectless routing. No live sign-in or server test. |
| 16 | **Endpoints without a project:** adding or testing one needs an open project. | Verified | ProviderSettings.vue:268,464,547,613 covers local discovery, secure prompts and projectless routing. No live sign-in or server test. |
| 17 | **`/setup`, `/doctor` and Health:** share one set of statuses, fixes and names. | Changed | deps::plan::status_label owns the capability status names for /setup, dial doctor --json, the doctor RPC and Desktop Health. Desktop derives the name only for older engines. |
| 18 | **Ollama and FFmpeg:** offer a pinned download when there is no package manager. | Partial | Without Homebrew, setup has pinned, checksum-verified downloads for FFmpeg on every supported platform and for Ollama on all but musl Linux, which has no Ollama build. The new Linux and Windows downloads have not been installed on native hosts. |
| 19 | **Existing runtimes:** add a "Choose executable" picker instead of requiring `DIAL_*_SERVER`. | Verified | HealthSettings.vue:298–348 has batch exclusions, manual actions, executable selection and unsupported rows. |
| 20 | **Terminal PATH:** offer it during the Desktop engine install. | Verified | Engine install offers the terminal command once in the Desktop preview. Unsupported shells still need manual setup. |
| 21 | **Unsupported capabilities:** say "Not available on this computer", not "run setup". | Verified | HealthSettings.vue:298–348 has batch exclusions, manual actions, executable selection and unsupported rows. |
| 22 | **Batch setup:** show how many manual items were left out. | Verified | HealthSettings.vue:298–348 has batch exclusions, manual actions, executable selection and unsupported rows. |
| 23 | **Empty states and starters:** lead to a useful first task for the current project. | Verified | EmptyStarters.vue offers resume and project-based recipes. First conversation and follow-up tested in preview. |

## Commands

| # | Request | Status | Evidence or remaining check |
| --- | --- | --- | --- |
| 24 | **`/worker`** is filed under Settings; move it to Tasks. | Changed | category_tests.rs:132–143 asserts the new categories. |
| 25 | **`/models` and `/provider`** sit under Settings, while `/model` and `/providers` sit under Models. | Changed | category_tests.rs:132–143 asserts the new categories. |
| 26 | **Other misfiled commands:** `/evidence`, `/peers`, `/label` and `/pack` are under Settings; `/changelog` is under Review. | Changed | category_tests.rs:132–143 asserts the new categories. |
| 27 | **Workers:** combine `/worker`, `/workers`, `/agents`, `/message` and `/cancel` into one clear flow. | Changed | commandRunner.ts scopes both aliases and Stop to the original engine. Open Workers leads to messaging. |
| 28 | **Usage:** define or merge `/cost`, `/usage`, `/stats`, `/context`, `/status` and `/session`. | Changed | See the command comparison in terminal-commands.md. This covers command guidance, not every client layout. |
| 29 | **Settings:** clarify `/settings`, `/set`, `/controls`, `/model-settings` and `/profile`. | Changed | See the command comparison in terminal-commands.md. This covers command guidance, not every client layout. |
| 30 | **Sharing:** group `/share`, `/export`, `/dump`, `/pack`, `/anonymize` and `/trace` by outcome. | Changed | The share sheet separates local formats and diagnostics from confirmed encrypted uploads. |
| 31 | **Branching:** explain `/fork`, `/branch`, `/tree` and `/undo` in one place. | Changed | See the command comparison in terminal-commands.md. This covers command guidance, not every client layout. |
| 32 | **Context cleanup:** present `/compact`, `/handoff`, `/shake` and `/fresh` as one choice with previews. | Changed | The context sheet compares four options and checks the current chat and idle state again on selection. |
| 33 | **Extensions:** make `/extensions`, `/marketplace`, `/skills` and `/mcp` feel like one catalog. | Changed | Desktop resolves nested Skills and MCP operations through the existing handlers under both catalog aliases. |
| 34 | **Learning:** give `/learn`, `/improve`, `/steering`, `/weights` and `/laya` one entry point. | Changed | Desktop /learn and /improve share jobs, tasks, steering and versions. Weights opens in the Terminal panel; Laya explains migration. |
| 35 | **`/laya`:** it migrates a retired feature; plan its removal. | Changed | Retirement notice and migration plan in memory-and-learning.md. |
| 36 | **Model scope:** make "this session" (`/switch`) versus "default" (`/model`) obvious. | Changed | See the command comparison in terminal-commands.md. This covers command guidance, not every client layout. |
| 37 | **During a turn:** always show whether a command runs now, waits or stops work. | Changed | Composer and suggestions use the same typed action for immediate, deferred, stop-first and separate-terminal hints. |
| 38 | **Unavailable commands:** show the reason and the next step everywhere. | Changed | Typed preflight explains unavailable actions and retains the draft for correction. |
| 39 | **CLI and slash commands:** align names, arguments and output for shared features. | Changed | Slash commands that share a CLI name link to the matching dial command. args/tests.rs fails when a shared name has no link. |

## Terminal

| # | Request | Status | Evidence or remaining check |
| --- | --- | --- | --- |
| 40 | **Home screen:** keep project, branch, model and approval mode readable at narrow widths. | Changed | Narrow welcome and watch guidance changed; focused Rust tests, not a fresh PTY matrix. |
| 41 | **Composer:** make paste, attachments, history and external editor behavior predictable. | Changed | Paste, image and history tests plus macOS tmux editor handoff, save and cancellation covered. |
| 42 | **Steer, queue or run separately:** use the same words and default as Desktop. | Changed | Terminal and Desktop both steer the current task on Enter during a turn and use Send note now and Queue for next turn. ui.busy_send=choose asks each time. An empty Enter with queued work still asks before stopping the turn. |
| 43 | **Queue:** make editing, reordering and removing easy to find. | Changed | Empty queue explains how to add work. Queue navigation tested; populated reorder not exercised in a live terminal. |
| 44 | **Transcript cards:** use one layout for running, passed, failed and unknown. | Changed | Terminal regression compares four tool families at three widths across running, completed, failed and incomplete states. |
| 45 | **Panels:** standardize Back, Escape, Enter, search and close. | Changed | Terminal panels follow remapped Cancel keys. dial-ui tests passed; no live terminal session. |
| 46 | **Shortcuts:** show conflicts and terminal limits when editing keys. | Changed | Shortcut conflicts, key limits, empty results and help wrap at 34 columns. Escape exits recording. |
| 47 | **Themes:** check contrast for every status, diff and selection. | Changed | Theme tests cover status, diff and selected text, plus text on panels, message bands and code blocks, in every built-in theme. Terminal-owned colors and user themes cannot be measured. |
| 48 | **Watch pane:** explain what it follows and when it stops. | Changed | Narrow welcome and watch guidance changed; focused Rust tests, not a fresh PTY matrix. |
| 49 | **Shell handoff:** make it clear who controls the terminal and how to return. | Changed | macOS tmux handoff exercised with vi save and error exit; the draft and input recovered. |

## Desktop

| # | Request | Status | Evidence or remaining check |
| --- | --- | --- | --- |
| 50 | **Top bar:** labels sometimes painted blank in the Browser panel; the cause is unconfirmed. | Blocked | Removed the top-bar entrance fade. Reproduction and confirmation on native WebKit remain. |
| 51 | **Sudden narrowing:** the sidebar briefly took most of the width in one WebKit capture. | Blocked | Three native macOS WebKit runs shrank the window to 640×520 and zoomed to 150% without the sidebar filling more than half of it. That samples layout, not painted frames, and does not cover dragging. The original capture was not reproduced. |
| 52 | **Sidebar:** simplify needs-you, working, pinned, folder and age ordering. | Changed | Sidebar activity filters stay reachable when busy chats are in collapsed folders. |
| 53 | **Session actions:** match the right-click menu, `…` menu, title menu and palette. | Changed | Sidebar and title share sessionItems. Palette derives available chat actions from the same source; availability and uniqueness tested. |
| 54 | **Recently Deleted:** keep Undo, Restore and permanent delete clearly separate. | Verified | Sidebar preview tested Undo, Restore, cancelling permanent deletion and confirming only the selected chat. Project-scoped reload, engine deletion and preview cleanup passed separately with disposable data, not a native app restart. |
| 55 | **Search:** make title search and message search easy to tell apart. | Changed | Keyboard jump separates title matches from message search, including short queries. |
| 56 | **Command palette:** rank common actions first and show their shortcuts. | Changed | Palette ranks available common shortcuts before recent actions. See sidebar.test.mjs. |
| 57 | **Top bar controls:** drop secondary items before the chat title or Stop. | Changed | TopBar.vue compacts secondary labels and decision badges first. Native rendering tracked separately in 50. |
| 58 | **Prompt actions:** make copy, edit, quote and fork work by keyboard. | Changed | Prompt keyboard actions include Quote. Native assistive technology not tested. |
| 59 | **Streaming answers:** avoid jumps in scroll, selection and code blocks. | Changed | Chromium preview preserved selection, focus, horizontal offset and copy across streamed code completion. In the native macOS app, streaming kept the selected text and its position. Windows and Linux WebViews not run; tracked in 169. |
| 60 | **Reasoning:** keep disclosure state and labels consistent. | Changed | An expanded thought remains visible when folded into a run. Explicit close persists and undo clears removed overrides. |
| 61 | **Tool runs:** summarize the outcome first, with raw output on demand. | Verified | Browser tests cover plain outcomes, failure and recovery, named arguments and raw evidence in chat and Activity. |
| 62 | **Turn summary:** show changes, checks and unknowns without repeating the transcript. | Changed | Turn summary shows No checks recorded without expansion; recorded checks and file changes remain inspectable. |
| 63 | **Rich cards:** give diagrams, calculators and demos matching loading and error states. | Changed | Incomplete examples show busy status, diagrams announce progress and invalid cards preserve recovery. Chromium preview covered. |
| 64 | **Images and video:** unify open, zoom, save and broken-file behavior. | Partial | Retry for broken images, GIFs and videos; keyboard viewer for workspace images. Native system dialogs untested. |
| 65 | **Errors and reconnect:** state what failed, what was kept and the best recovery. | Verified | Preview tested outage, provider failure and explicit retry without resending. The native macOS smoke run covers a refused provider request with manual retry, and reconnecting after the engine is killed, against a local scripted provider. Not run on Windows or Linux. |
| 66 | **Toasts and notifications:** remove duplicates and always open the right chat. | Partial | The native macOS smoke run opens the right chat from an emitted notification-open event, including a repeated one. Clicking a real system notification, and Windows and Linux, remain untested. |
| 67 | **Drafts:** preserve text, images and choices across every switch and restart. | Verified | Preview covered draft retention across switches. The native macOS smoke run restores unsent text, an image and a file after quitting mid-turn, then sends the file; a prompt already recorded in the chat does not return to the prompt box. Not run on Windows or Linux. |
| 68 | **What's New and updates:** separate app, engine and runtime versions. | Verified | Settings, Updates shows separate app, engine and runtime versions. The native macOS smoke run checks the app version and engine row, and that highlights written for another release stay hidden. Reload and dismissal are covered in browser tests only. What's New has no 0.4.14 content. |

## Workspace panels

| # | Request | Status | Evidence or remaining check |
| --- | --- | --- | --- |
| 69 | **Shared behavior:** use one pattern for docking, resizing, empty and loading states. | Partial | Worker approval attribution and simulated guest recovery covered. Native device and docking comparisons remain. |
| 70 | **Changes:** always label the comparison as Git or checkpoint. | Changed | Desktop workspace and activity updates; preview and unit coverage, not physical hardware verification. |
| 71 | **Files:** handle unsaved edits and outside changes clearly. | Changed | FilesPane.vue reopens draft recovery after a disk conflict. Rejected-save preview passed. |
| 72 | **Quick-open:** match file search ranking elsewhere. | Verified | Palette and Files use the shared fileTreeSearch order. |
| 73 | **Terminal:** make persistence and closing running processes explicit. | Verified | Closing a persistent shell requires confirmation. The native macOS smoke run finds the same shell process after a relaunch, then closes it. Not run on Windows or Linux. |
| 74 | **Browser:** show who is in control and which tab the agent uses. | Changed | Desktop workspace and activity updates; preview and unit coverage, not physical hardware verification. |
| 75 | **Activity:** avoid repeating Plan, Workers and the transcript. | Changed | Desktop workspace and activity updates; preview and unit coverage, not physical hardware verification. |
| 76 | **Plan:** make blocked, skipped and long steps readable. | Changed | Desktop workspace and activity updates; preview and unit coverage, not physical hardware verification. |
| 77 | **Workers:** surface pending approvals and results first. | Changed | Worker list prioritizes pending tool calls and results. Review stays in the conversation. |
| 78 | **Peers:** explain claims, overlaps and disconnected sessions. | Changed | Desktop workspace and activity updates; preview and unit coverage, not physical hardware verification. |
| 79 | **Apps and VMs:** guide missing guest, setup and lost connection states. | Partial | Simulated guest frame loss offers recovery. No live guest disconnect tested. |
| 80 | **VirtualBox, QEMU and VMware:** replace manual setup with links or guided steps. | Changed | Desktop workspace and activity updates; preview and unit coverage, not physical hardware verification. |
| 81 | **Boards:** improve device selection, unplugging and noisy consoles. | Partial | Ambiguous board selection and frozen console disconnect covered in preview. Physical reconnect remains. |
| 82 | **Arduino and ESP-IDF:** add guided install or folder selection. | Changed | Desktop workspace and activity updates; preview and unit coverage, not physical hardware verification. |

## Approvals and review

| # | Request | Status | Evidence or remaining check |
| --- | --- | --- | --- |
| 83 | **Approval modes:** use one name, color and description in every client. | Changed | Approval mode names and descriptions match the engine wording in the terminal and Desktop. Tests passed; no live session. |
| 84 | **Different defaults:** interactive starts in `write`, but print and protocol runs use `auto`; show this at launch. | Changed | Print stderr and JSON results expose effective approval. RPC ready reports approval. cli_print integration run passed (103 tests, 3 ignored). |
| 85 | **Approval prompts:** lead with the action, target and what Undo can restore. | Changed | Queued approvals expand by keyboard and pointer to show each request and Undo coverage. |
| 86 | **Saved permissions:** show where each rule came from and make removal easy. | Changed | ProjectTools.vue identifies rule and scope on removal and checks ownership. No live removal exercised. |
| 87 | **Sandbox and approvals:** explain that they are separate protections. | Verified | Settings.vue:296 distinguishes command access from approvals. |
| 88 | **Added folders:** show read or write access, scope and lifetime. | Changed | Desktop distinguishes folder lifetimes and separates AI review from staged confirmation. |
| 89 | **Privacy indicators:** treat microphone, screen, recording and computer use consistently. | Partial | Privacy indicator preview covers chat switches, sharing and stale acknowledgements. Live capture untested. |
| 90 | **Questions:** separate suggested, selected, custom and skipped answers. | Changed | QuestionCard.vue distinguishes skipped answers from sent answers. Cancellation and keyboard paths tested. |
| 91 | **Review:** distinguish AI review from checkpoint file review. | Changed | Desktop distinguishes folder lifetimes and separates AI review from staged confirmation. |
| 92 | **Keep, revert and undo:** preview the exact files and conversation changes. | Changed | Undo preview shows paths, message count and earliest prompt. Older engines only have general confirmation. |
| 93 | **Check results:** separate passed, failed, stale, reused, not run and unknown. | Changed | Terminal evidence, RPC and Desktop separate stale, reused and unknown results from passes. Tests passed; no live session. |
| 94 | **Project checks:** make detection, editing and testing a check one flow. | Verified | project-checks.test.mjs covers suggestion, addition, editing and test in Desktop. |
| 95 | **Evidence:** translate records into plain claims with source details available. | Partial | Desktop turn review, the terminal side pane, watch pane, worker inspector, learning records, video attachments, project memory, /evidence, terminal turn reports and the tool evidence view now use plain wording. /evidence compare shows the changed lines and citations instead of a JSON record. The one-line claims in all 18 source files that create saved evidence were reviewed, and the technical ones reworded. The limitation notes under each claim are still technical. |
| 96 | **Commit:** share one message, staging and hook flow across clients. | Changed | files.rs:1194 and staging_commits_and_branch verify Git message cleanup. No live repository commit. |
| 97 | **Worktrees:** RPC can list them, but changes still use the terminal workflow. | Verified | Desktop worktree create and removal have dedicated RPC routes and commandRunner tests. |
| 98 | **Security review:** define its output and bring its key actions to Desktop. | Verified | commandRunner.test.mjs checks confirmation, Stop and coverage reporting. No live scan performed. |
| 99 | **Code history:** connect search hits to the session and diff. | Verified | Code history regression follows a match to its diff and originating chat. |

## Sessions and automation

| # | Request | Status | Evidence or remaining check |
| --- | --- | --- | --- |
| 100 | **Resume:** show exactly what will continue and what stays stopped. | Changed | Interrupted work keeps drafts and requires explicit send. A native macOS restart showed the interrupted-turn review and did not replay the turn. Windows and Linux tracked in 169. |
| 101 | **One writer per session:** explain the conflict and offer a safe handoff. | Changed | The external handoff preview passed. With two real terminals on one session, the second forked a separate chat; the first chat’s file stayed unchanged and no request was replayed (session_contention_smoke.py). Desktop against a live terminal was not run. |
| 102 | **Goals:** make progress, budget, pause and completion visible. | Changed | GoalPill.vue exposes exact token counts, objective and status even when the label collapses. |
| 103 | **Plan mode:** make approval lead cleanly into implementation. | Verified | The native macOS smoke run approves a plan and follows it through to the file edit with a scripted model. Not run with a live model, or on Windows or Linux. |
| 104 | **Todos versus plans:** use one term and one display. | Verified | Terminal work panel and palette use Plan, matching Desktop PlanCard. Protocol todo events retain their wire names. |
| 105 | **Side questions:** make their context and separation from the main chat clear. | Verified | Side questions explain separation in commandRunner.ts. Both /btw paths have regression coverage. |
| 106 | **Seance:** give it a plainer label or description. | Verified | commands.rs:321 describes read-only questions about past sessions or workers. |
| 107 | **Schedules and Routines:** they are separate Settings pages; explain or merge them. | Changed | Routines combines scheduling and timers; runner status now distinguishes failure from off. |
| 108 | **Schedules:** clearly say that Dial must be running. | Changed | schedules.ts explains project lifetime and external runners; failed status probes offer Retry instead of a second launch. |
| 109 | **Loops:** show the limit, next run and Stop. | Changed | Desktop /loop follows the terminal grammar and limits; LoopStatus.vue shows state, budget, next step and Stop loop. Tested with mocked engines, not a live one. |
| 110 | **Inbox:** gather finished, failed and waiting work without duplicates. | Changed | Desktop groups waiting, failed and completed chats once per chat ID across pins and folders. Chromium verified the filter, order and Escape. Terminal coalesces repeated notices for one minute. |

## Models

| # | Request | Status | Evidence or remaining check |
| --- | --- | --- | --- |
| 111 | **Model picker:** separate ready, needs setup and unavailable models. | Changed | modelPicker.ts distinguishes unsupported routes from setup issues and inconclusive probes. |
| 112 | **Model names:** use one short name plus provider and location. | Changed | Desktop picker shows provider and location alongside short names. |
| 113 | **Providers:** standardize key, OAuth, account and sign-out flows. | Changed | ProviderSettings.vue confirms sign-out and guards overlapping account changes. Preview tested, not live credentials. |
| 114 | **Switching accounts:** add "Reconnect now". | Verified | ProviderSettings.vue:635–638 offers reconnect and model selection. Live account changes not tested. |
| 115 | **After sign-in:** offer to use a suitable model immediately. | Verified | ProviderSettings.vue:635–638 offers reconnect and model selection. Live account changes not tested. |
| 116 | **Claude billing:** always show whether subscription or API billing is active. | Partial | Auto checks current sign-in with explicit unknown fallback. This predicts routing, not actual per-request billing. |
| 117 | **Roles and presets:** explain when each role is used and its fallback. | Changed | RolesPresets.vue explains default and exception fallbacks. |
| 118 | **Thinking, fast and slow:** show support, effect and scope together. | Changed | Chat reasoning and global tiers explain scope and trade-offs. get_modes reports provider eligibility, not account entitlement. Tested unavailable controls and turning preferences off. |
| 119 | **Model library:** unify search, size, fit, download and ready states. | Partial | Library and recommended model preview paths passed. Live compatibility and installation untested. |
| 120 | **Downloads:** retain progress and cancellation everywhere. | Changed | Shared Hub transfer status survives Settings closing. Picker cancellation suppresses recommendation selection; live downloads not attempted. |
| 121 | **Local failures:** distinguish memory, context, loading and server problems. | Verified | setupState.test.mjs separates memory, context, loading and server failures. |
| 122 | **Usage and cost:** label observed, estimated and unknown values. | Changed | Desktop cost and context views distinguish observed cost, token estimates, unknown values and measured zero. No monetary estimate invented. |
| 123 | **LoRA training:** show prerequisites, evaluation result and rollback before starting. | Changed | LoraTraining.vue rechecks prerequisites after confirmation and distinguishes missing evaluation and rollback. No training run. |

## Settings

| # | Request | Status | Evidence or remaining check |
| --- | --- | --- | --- |
| 124 | **Different layouts:** the terminal has 11 purpose groups; Desktop has General, Models, Agent and System. Align the names. | Changed | Settings navigation mirrors the eleven engine purpose names, keeping single-page groups one stop. |
| 125 | **Page count:** Desktop has 36 page records; reduce overlap and rely more on search. | Changed | Usage and Health are searchable tabs under Providers and Updates. Existing deep-link records retained. |
| 126 | **Scope:** always show Everywhere versus This project. | Changed | Image, training, computer use, Chrome extension and local engine choices now say where they save, as the shared setting rows do. |
| 127 | **Changed values:** show source, default and Reset in one pattern. | Changed | Device and chat preferences use shared default and reset controls. Settings.vue:78–84 includes them in the changed-only filter. |
| 128 | **Restart needed:** add "Restart when this turn ends". | Changed | Bridge and settingsFeedback tests cover independent cancellation and automatic restart coalescing. |
| 129 | **Import and export:** list accounts that need sign-in after moving computers. | Verified | SettingsTransfer.vue:76–80,216 and transfer tests cover sign-ins and paths. |
| 130 | **Imported paths:** flag programs missing on the new computer. | Verified | SettingsTransfer.vue:76–80,216 and transfer tests cover sign-ins and paths. |
| 131 | **Experimental settings:** state the benefit, risk and support level. | Changed | Experimental rows and search explain opt-in, default-on, interactive and Apple Silicon restrictions. Narrow and keyboard regressions covered. |
| 132 | **Diagnostics:** produce one redacted report from any client. | Changed | `/debug report`, `dial doctor --report`, the diagnostic_report RPC method and Desktop's Copy diagnostics share support_report.rs. |

## Voice and personalization

| # | Request | Status | Evidence or remaining check |
| --- | --- | --- | --- |
| 133 | **Dictation:** make record, review and send work the same everywhere. | Partial | VoicePanel.vue keeps automatic submission visible during dictation. Preview only. |
| 134 | **Live voice:** clarify listening, thinking, speaking and interrupted. | Partial | Interruption and playback state tests passed. Physical audio devices not exercised. |
| 135 | **Wake word:** show which chat owns the microphone. | Changed | VoicePanel.vue names the microphone owner and hides foreground Send now for background wake drafts. |
| 136 | **Read aloud:** keep voice choice, speed and Stop close to playback. | Partial | Read-aloud controls and audio-only Stop tested. Native voice choice and speed during playback remain. |
| 137 | **Voice setup:** if Kokoro is unsupported, offer Piper directly. | Changed | HealthSettings.vue:259–267 offers Piper for a connected project. No voice model installed. |
| 138 | **Companion:** make its relationship to the main chat obvious. | Partial | Folded Companion protects a draft before switching chats. Native window handoff not exercised. |
| 139 | **Companion memory and research:** show what is saved and where results go. | Changed | Memory and research destinations covered in preview; both SQLite reopen tests passed. |
| 140 | **Identities:** separate selecting one from editing it. | Changed | Keyboard preview distinguishes editing from selecting an identity. In the native macOS app, Space selects, Tab reaches Edit Identity, Return opens it without switching, and Escape closes it. |
| 141 | **Types:** simplify create, preview, edit, history and restore. | Changed | History conflicts hide stale Restore controls and offer reload. Preview covered cancellation. Native store tests restored design, items and state, undid the restore without rebinding the chat, and rejected stale or corrupt versions in a temporary store. |
| 142 | **Type actions:** show network access, model use and failures before running. | Partial | Preview discloses network and model use, and handles connection failure without provider details. No live requests. |
| 143 | **Backgrounds and appearance:** preserve contrast and respect reduced motion. | Changed | Text over a custom image reaches 4.5:1 on white, black and checkerboard images in every palette, light and dark, for the empty and idle chat (background-contrast.test.mjs, Chromium preview). Reduced-motion previews passed. Other views and native WebKit not checked over custom images. |

## Tools and integrations

| # | Request | Status | Evidence or remaining check |
| --- | --- | --- | --- |
| 144 | **Tool names:** use the same friendly names in chat, approvals and settings. | Changed | Desktop raw tool IDs use approvalActionFor in transcript, permissions and approvals. Specific and legacy labels remain intact. |
| 145 | **Search and read:** report skipped or shortened results consistently. | Changed | Search receipts surface unreadable files, limits, excluded entries and binaries separately. Partial reads name the returned range. |
| 146 | **Edits:** make conflicts explain what changed and how to retry. | Changed | Hashline conflict tests cover changed content and reread guidance in addition to workspace conflict recovery. |
| 147 | **Shell and jobs:** unify status, output, input, timeout and Stop. | Changed | Activity shows output, sends input to the exact job and stops it. A real engine process refused input for the wrong job, accepted it for the right one and stopped it over RPC. Session jobs have no time limit, and Desktop now says so; a persistent job’s lifetime is fixed at start. The Desktop panel itself was tested with a mocked engine. |
| 148 | **Subagents:** show role, access, isolation, cost and result consistently. | Changed | Worker details show role mutation limits, pending approval tool-call ID, isolation, costs and results. Limits are not grants. |
| 149 | **Browser:** clarify Desktop Browser, standalone Chromium and extension relay. | Changed | BrowserExtensionSettings.vue explains the panel, standalone Chromium and signed-in relay. |
| 150 | **Computer use:** improve permission setup, target choice and recovery. | Partial | Computer settings explain target identification and permission recovery. No native permission or target-selection run. |
| 151 | **MCP:** put connection status, tools, sign-in and errors on one screen. | Changed | Connector test reports offered tool IDs or sign-in and connection errors in place without enabling disabled entries. |
| 152 | **MCP parity:** `/mcp` maps only to `mcp_login` in the RPC parity table; verify that every subcommand has a client route. | Changed | Desktop routes discovery and prompt review with confirmation. Changed project, chat or engine invalidates confirmation. Reload scheduling is not an apply receipt. Add and Smithery use settings forms. Live servers untested. |
| 153 | **Skills:** make install, enable, trigger and update states clear. | Changed | ProjectTools.vue distinguishes package updates from enabled /skill:name triggers and disabled skills. |
| 154 | **Hooks and rules:** add readable tests, failures and source locations. | Changed | Hook failures name the event and command; /hooks shows the defining config file. Tests passed. |
| 155 | **Memory:** show why something was recalled and make correcting it easy. | Changed | Delivered semantic recall shows rank and matching terms on matching branch, revision and content. Correction and provenance paths tested. |
| 156 | **Project understanding:** show freshness, coverage and unused-code uncertainty. | Changed | Freshness and coverage are labeled; zero citations explicitly do not establish unused code. Narrow keyboard and paging checks passed. |
| 157 | **SSH:** unify host setup, trust, connection and workspace access. | Partial | SSH scope and trust guidance improved. No real host connection tested. |
| 158 | **Collaboration:** clarify host, guest, permissions and leaving. | Changed | IntegrationsSettings.vue explains host, guest and leaving. Relay consent regression covers localhost lookalikes. |
| 159 | **Image generation:** align terminal and Desktop generation, editing and progress. | Changed | Desktop runs /image generate, gif and edit in the originating chat through generate_image, with progress and Stop. Tested against a loopback server and mocked engine, not a live generator. |
| 160 | **Language servers and debuggers:** show availability per project and one fix. | Changed | dial doctor, its RPC method and Health list a debugger per project language with one next step. Rust and Chromium preview tests passed; no debugger installed. |
| 161 | **Web search and sources:** make citations and failed fetches consistent. | Changed | Shared web output numbers sources and failed fetches, names URLs, gives retry guidance and distinguishes empty searches from unsourced answers. Tested with fixtures. |
| 162 | **Screen replay:** show recording state, retention and deletion together. | Partial | Settings.vue:332–336 explains recording, retention and clearing. Live capture/deletion not tested. |

## Consistency and release checks

| # | Request | Status | Evidence or remaining check |
| --- | --- | --- | --- |
| 163 | **Status words:** adopt one set for waiting, running, stopped, failed, done and unknown. | Changed | Desktop status labels share statusText; native messages say stopped. wording.test.mjs rejects unclassified literal synonyms, not labels built from variables. |
| 164 | **Buttons:** standardize Stop, Cancel, Close, Remove and Delete. | Changed | 86 action labels classified under one rule; wording.test.mjs rejects unclassified literal labels. |
| 165 | **Confirmations:** reserve them for risky actions; use Undo elsewhere. | Changed | All 112 Desktop prompts classified. Commit message replacement and forgetting saved tabs use Undo; the rest keep a recorded reason. |
| 166 | **Keyboard and screen readers:** test every core journey without a mouse. | Partial | Keyboard preview covered narrow navigation, approvals and search. Screen-reader journeys remain. |
| 167 | **Narrow windows and zoom:** keep the prompt, answer and Stop visible. | Changed | Native macOS WebKit at the 640×520 minimum and 150% zoom kept the prompt, answer, approval and Stop reachable (review_smoke). Chromium covers 320×360 at DPR 2. Windows and Linux WebViews not run. |
| 168 | **Performance:** test long chats, large projects and many running sessions. | Changed | Running chats page independently of recents. Preview exercised 1,000 running chats, 500 jobs, 3,000 chats, 500 files and 10,000 branch prompts. |
| 169 | **Platforms:** test the same journeys on macOS, Windows and Linux. | Blocked | Native Windows and Linux hosts not tested. |
| 170 | **Docs:** give each feature one user page, one name and matching screenshots. | Partial | The docs index separates user pages from working records. Updated command, setup, hook, search and busy-message guides. All five README terminal images show 0.4.14 sessions with a scripted provider. The Desktop collage is out of date: it says New session, Session modes and For this conversation only, where the app now says New chat, Chat modes and Model choice is for this chat only. A draft replacement exists but its appearance has not been checked. Approval mode, Turn results, Chat modes and inspector names were compared between the docs and the app; other feature names were not. |
