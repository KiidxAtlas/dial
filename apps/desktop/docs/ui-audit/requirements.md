# UI Audit Info · requirement register

2026-12-20 · local working tree. Numbers are stable references within this snapshot of 186 requirements. These are **not** completion counters or changes to the external tracker. Principles are standards; examples are partial unless a specific assertion is stated. Missing evidence stays open.

Use [coverage](coverage.md) for pass owners, priorities, exit criteria and benchmark results, [visual review](visual-review.md) for judgments and [refresh instructions](README.md) for the generated indexes. Script names refer to [Desktop scripts](../../scripts/); search `.tmp/ui-audit/tests.md` for the named behavior and read its assertions.

## Program

| Ref | Requirement | Evidence, limit or next check |
| --- | --- | --- |
| 1 | Audit approach: systematic product-quality program | Use coverage.md as the evidence register, not the count of passes. |
| 2 | Persistent audit register | review.md joins each ID to its primary pass. Applicability still needs individual adjudication. |
| 3 | Source-derived multi-direction discovery | ui-audit-a11y (2026-12-20): 60 scenes (core states, palette, shortcuts, model picker, routines, 10 inspector tabs, 36 Settings pages). Chromium maps all 3,829 rendered widgets to classified Vue files, none unnamed. WebKit: 3,819, none unnamed. Source → rendered: 64/133 control-declaring files drew controls in these scenes; the other 69 are listed in a11y-chromium.json for review. Commands and settings are not runtime-reconciled; per-control state remains open. |
| 4 | Automated inventory guard | uiAudit.test rejects inventory drift and missing pass rows. |
| 5 | Shared visual hierarchy and rules | See coverage.md, Standard for every pass, and visual-review.md. |
| 6 | Test for every UI element | Check the element’s visible purpose, shortest action, refusal and exit. Not complete per control. |
| 7 | Audit states, not components | Use the families below against each candidate, not a generic component smoke test. |
| 8 | Realistic visual scenario library | Preview states plus browser scripts below; missing composites stay open. |
| 9 | Coverage matrix without pointless tests | Finite, boundary, pair and risk examples below. No global cross-product claim. |
| 10 | Lifecycle audit of temporary elements | ui-audit-lifecycle: 54 openers in 60 scenes per engine; 35 menus, popovers and dialogs close on Escape with focus returned, 19 inline. A surrounding modal (`dialog:modal` or `aria-modal`) must stay open. Pass 28 samples resize frames; transient-controls covers event races. Toasts and timers are covered by those event tests, not the sweep. |
| 11 | Actual visual design reviews | visual-review.md: whole views, details, and 14 criteria scored for 7 core scenes in light and dark. No native compositions. |
| 12 | Complete user journeys | Journey fragments below are not proof of connected completion. |
| 13 | Independent verification layers | Keep source, browser, visual and live results separate as below. |
| 14 | Work in controlled batches | P0 first, then common paths and extended products; repeat cross-cutting checks after each fix. |
| 15 | Measure coverage honestly | Measurements below separate actual counts from unknown denominators. |
| 16 | Prevent problems from returning | Inventory checks run in test:logic; browser regressions in test:ui. Visual review remains manual. |
| 17 | Execution order: 30 passes in milestones | See milestones below; do not close out of order based on a green suite. |

## Design principles

| Ref | Requirement | Evidence, limit or next check |
| --- | --- | --- |
| 18 | Conversation first | The user's request and the answer are the primary content. |
| 19 | Show outcomes before machinery | Explain what happened before exposing logs or raw operations. |
| 20 | Progressive disclosure | Keep depth available without making every detail permanently visible. |
| 21 | One primary home | Avoid presenting the same information prominently in several places. |
| 22 | Actions on their objects | Put relevant actions next to the thing they affect. |
| 23 | Stable spatial memory | Don't move important controls unnecessarily. |
| 24 | Preserve the user's place | Protect drafts, selection, focus and reading position. |
| 25 | Honest state | Never imply success, verification or permission that doesn't exist. |
| 26 | Calm by default | Avoid unnecessary movement, color, borders, messages and interruptions. |
| 27 | Visible when consequential | Errors, unresolved decisions, privacy and cancellation remain accessible. |
| 28 | Consistent interactions | The same kind of action should behave the same way everywhere. |
| 29 | Simple but capable | Simplify the interface without reducing its useful capabilities. |

## Discovery

| Ref | Requirement | Evidence, limit or next check |
| --- | --- | --- |
| 30 | Component inventory | 154 Vue files classified; parent reachability not exhaustive. |
| 31 | Template analysis | 3,617 template sites with branch and action cues, not individual rendered instances. |
| 32 | Data model analysis | Selected unions including Entry, ToolActivity and TranscriptOutcome; not every IPC payload. |
| 33 | State analysis | Read conditions alongside preview patches; no exhaustive runtime state graph. |
| 34 | Action inventory | 102 command IDs or families and 18 menu owners; review shortcuts and injected commands separately. |
| 35 | Navigation analysis | Settings and inspector walks below; three HTML roots classified, not every path exercised. |
| 36 | Rendering analysis | Teleport, iframe, v-html and dynamic component boundaries gated; arbitrary payloads not enumerated. |
| 37 | Event analysis | 26 event and 24 listen keys; repetitions and ordering need scenario evidence. |
| 38 | Settings analysis | 36 navigation IDs and nine device preference keys; engine flags not exhaustively compared. |
| 39 | Native integration analysis | 12 native files by pattern plus eight dialog owners. No OS call-graph guarantee. |
| 40 | Existing test inventory | tests.md locates declarations and direct assertions; indirect helpers and eight non-Node files need review. |
| 41 | Rendered exploration | visual-review.md and workspace snapshots; full reverse mapping to source still open. |

## State families

| Ref | Requirement | Evidence, limit or next check |
| --- | --- | --- |
| 42 | State: Initial | First use: transient-controls, project and engine choices reachable. |
| 43 | State: Empty | audit-journeys: no matching file → escape → prompt. |
| 44 | State: Loading | audit-stress: hold image reads through chat switches. |
| 45 | State: Active | transcript-reading: selection during streaming. |
| 46 | State: Populated | Visual idle: answer, code and receipts together. |
| 47 | State: Dense | audit-scale: 3,000 chats and 500 file rows in separate cases. |
| 48 | State: Interactive | transient-controls: hover and keyboard focus suspend timeout. |
| 49 | State: Expanded | tool-evidence: inspect raw outcomes in Activity. |
| 50 | State: Disabled | settings-navigation: engine-only destinations absent or project notice visible as applicable. |
| 51 | State: Pending | composer-approvals: decision replacement while focused. |
| 52 | State: Successful | audit-journeys: second save succeeds with edited contents. |
| 53 | State: Partial | recordedTurns: stale evidence versus current comparisons; mixed live results open. |
| 54 | State: Failed | audit-stress: missing image error with long path. |
| 55 | State: Interrupted | reconnect: late refusal after outage; process death open. |
| 56 | State: Stale | audit-stress: A→B→A success and refusal after newer image. |
| 57 | State: Historical | recordedTurns: retained turn selected independently of Git. |
| 58 | State: Recovery | audit-journeys: refused write retains file and chat drafts through file switch. |
| 59 | State: Exit | audit-stress: Escape restores source link focus. |

## Combination strategies

| Ref | Requirement | Evidence, limit or next check |
| --- | --- | --- |
| 60 | A. Exhaustive coverage for finite domains | tool-evidence: all 16 activities, 16 outcomes and four states represented, not every tuple. |
| 61 | B. Boundary testing | Decision width 747/748/749; inspector overlay 799/800. |
| 62 | C. Pairwise and targeted combination testing | inspector: four lower panels × nine other panels. ui-audit-combos (2026-12-20): 13 all-pairs rows over scene (4) × size 100%/200%/narrow × theme × motion × connection × pointer/keyboard. Each row checks no horizontal overflow, target controls in view and unobscured, that keyboard focus changes the outline or shadow of the control or its wrapper (focus style applied; contrast is checked separately by ui-audit-visual for selected surfaces), and no looping animation under reduced motion except `spin`. Passes 13/13 per engine. 200% means a 640×400 CSS viewport, not native webview zoom. Higher-order interactions are not covered. ui-audit-zoom (2026-12-20): all 59 shared scenes at 640×400, 2,069 controls per engine, each focused and scrolled to, then checked inside the viewport and its clipping ancestors and hit at its visible centre; 61/61 in both engines. Known answers: a covering sheet, the old card height, the old starter layout and the old drawer focus each fail. |
| 63 | D. Full combinations for high-risk interactions | composer-approvals: eight cases simulate a stale button click, then vary keyboard/pointer denial and verify its workspace, session and replacement engine. Not exhaustive. Native consent, revocation and real data loss still open. |

## Design review examples

| Ref | Requirement | Evidence, limit or next check |
| --- | --- | --- |
| 64 | Clarity | Question states the decision and both destinations. |
| 65 | Hierarchy | Idle answer leads, except where the green receipt competes. |
| 66 | Density | Workspace truncates model details to keep chat visible. |
| 67 | Rhythm | Repeated result rows scan evenly in idle. |
| 68 | Alignment | Choice text shares its left edge in question. |
| 69 | Balance | Empty starters offset the busy sidebar. |
| 70 | Readability | Focus-dark loses the first value at the left fade. |
| 71 | Discoverability | Settings search offers a second route to nested pages. |
| 72 | Predictability | Allow all predicts count but not full scope. |
| 73 | Continuity | Compare prompt position across the focus pair. |
| 74 | Restraint | Offline groups recovery without repeating the full warning. |
| 75 | Cohesion | Files tree and Settings use matching indents and dividers. |
| 76 | Usefulness | Copy error gives a fallback independent of retry. |
| 77 | Confidence | Long command alone cannot identify the checkout. |

## Transcript scenarios

| Ref | Requirement | Evidence, limit or next check |
| --- | --- | --- |
| 78 | Simple conversation | audit-availability: two short questions, two replies, exactly two sends. |
| 79 | Real coding session | Idle + audit-journeys edit/save; not a live investigation. |
| 80 | Large implementation | inspector long paths and audit-scale 500 changes separately; incremental plan open. |
| 81 | Debugging session | tool-evidence failed run, matching retry and preserved receipt. |
| 82 | Failed implementation | ui-regressions failed turn and recordedTurns unavailable history. audit-journeys (2026-12-20): a turn that wrote a file and then failed keeps the edit in the transcript and Changes; Retry succeeds, the file is listed once and both writes stay in history. Preview fixture only. |
| 83 | Research session | audit-journeys: citation destination and editable follow-up; no live retrieval. |
| 84 | Rich educational response | audit-journeys: prose, RFC link, table and interactive request diagram at 400px. |
| 85 | Interactive response | answer-cards two calculators; invalid input stays local. Demo isolation separate. |
| 86 | Media-heavy conversation | transcript-media and ui-regressions playback; native codecs open. |
| 87 | Long-running operation | workspace-ui updates and reconnect; no long-lived job. |
| 88 | Multi-agent session | Workers and sender labels; conflicting simultaneous reports open. |
| 89 | Voice conversation | ui-regressions correction and playback; hardware blocked. |
| 90 | Approval-heavy session | Visual approvals plus composer-approvals scope switching and replacement. |
| 91 | Historical session | recordedTurns selected checkpoint and comparison; native file loss open. |
| 92 | Very long conversation | transcript-bench 10,000 messages, search and mount count. |
| 93 | Interrupted session | reconnect and discarded reply checks; actual termination blocked. |

## Application scenarios

| Ref | Requirement | Evidence, limit or next check |
| --- | --- | --- |
| 94 | Brand-new installation | First-use preview only. Installer blocked. |
| 95 | No project selected | settings-navigation welcome, engine-only destinations hidden. |
| 96 | Project with no conversations | audit-availability clears history, checks the empty sidebar, sends and follows up. Persistence open. |
| 97 | Project with thousands of conversations | audit-scale palette searches chat 2999 and cancels without losing draft. |
| 98 | Large repository | audit-scale 500 modified paths; deep tree and huge search results open. |
| 99 | Multiple open files | audit-journeys switches two files and restores unsaved edit. |
| 100 | Active terminal and browser | inspector Terminal + Browser docked; no real processes. |
| 101 | Several docked workspace arrangements | inspector all 36 directed pairs with resize, close, reopen and undock. |
| 102 | Unconfigured provider | Providers setup with no subscription accounts; no real configuration. |
| 103 | Offline provider | audit-availability: injected provider error, discarded text, no engine reconnect action, explicit single Retry. Live outage open. |
| 104 | Local model loading | audit-availability: polite loading label, hidden thinking level and restored selection without sending. Actual cold start and abort open. |
| 105 | Missing dependencies | MCP failed check and retry; actual missing runtime open. |
| 106 | Restricted permissions | composer-approvals and confirmation-dialog refusal; OS restrictions blocked. |
| 107 | Companion enabled | companion-routines widget and draft protection. |
| 108 | Companion unavailable | audit-availability: failed launch preserves ordinary draft and session, explicit retry opens a separate chat. Disabled configuration open. |
| 109 | Numerous Identities and Types | audit-density 80 of each; from focused last row, tab to unobscured menu button, open and dismiss. Not traversal of the entire list. |
| 110 | Background routines running | Routine activity count, not live scheduler execution. |
| 111 | Updates available | audit-availability: review runtime destination and command, cancel, verify no apply call and keep the draft. No installation. |
| 112 | Engine disconnected | Visual offline and reconnect countdown and late events. |
| 113 | Restart with existing activity | Blocked: restart with active work, unsent text and approvals. |

## Stress scenarios

| Ref | Requirement | Evidence, limit or next check |
| --- | --- | --- |
| 114 | Extremely long filenames | audit-stress 204-character image path in a 320px window. |
| 115 | Hundreds of changed files | audit-scale 500 staged candidates, final unchecked control actionable without staging. |
| 116 | Large tool outputs | workspace-bench 5,500-line tool fixture; not sustained output. |
| 117 | Very long messages | transcript-reading long prompts and audit-stress repeated mixed prose. |
| 118 | Missing thumbnails | audit-stress: missing compact preview exposes file and error, adjacent image opens and decodes. transcript-media checks empty and corrupt replies. |
| 119 | Invalid rich answer data | answer-cards unavailable diagrams retain source. |
| 120 | Slow images | audit-stress delayed reads through three chat changes. |
| 121 | Mixed-language conversations | audit-stress mixed Arabic, Chinese, accented Latin and emoji; not a full RTL audit. |
| 122 | Large numbers of alerts | audit-density 100 notifications retain Undo and the two newest neutral messages. |
| 123 | Repeated rapid interactions | audit-stress A→B→A reopen; old viewer detached. |
| 124 | Delayed and out-of-order responses | audit-stress newest image survives late failure and older success. |
| 125 | User navigation while a request is pending | reconnect switch before retry returns, no draft replay. |

## Journeys

| Ref | Requirement | Evidence, limit or next check |
| --- | --- | --- |
| 126 | Journey 1 — First-time user | audit-journeys (2026-12-20): Welcome → open a recent project → Finish setup → Choose a model (search, Enter; one `set_model`) → setup retires → two-message chat, two sends. Provider sign-in and engine install open. |
| 127 | Journey 2 — Everyday coding | audit-journeys edit, refusal, switch, save; and (2026-12-20) approve a batch → recorded edit and passed check → turn summary → **Review changes** opens the inspector, no resend. Real Git/shell open. |
| 128 | Journey 3 — Complex debugging | tool-evidence matching rerun; audit-journeys (2026-12-20): unit fails, lint fails, unit passes on rerun → turn still reports a failure; the next turn's lint pass reads "1 check: 1 passed" and the earlier turn keeps its failure. |
| 129 | Journey 4 — Research | audit-journeys: ask, verify link target, select diagram node, edit suggested question and send. No source navigation or live answer. |
| 130 | Journey 5 — Long-running work | audit-journeys (2026-12-20): leave a chat waiting on a question, switch away (Needs you · 1, draft kept per chat), return, answer two steps, one `answer_question` with the explicit pick. OS notifications open. |
| 131 | Journey 6 — Reviewing history | audit-journeys (2026-12-20): ⌘F/Ctrl+F finds turn 27 of 30, Escape closes Find, match stays within 2px. This found and fixed a 81px jump (Timeline `closeFind`). recordedTurns comparison still separate. |
| 132 | Journey 7 — Recovery | audit-journeys (2026-12-20): engine outage → Reconnect keeps draft unsent → send → provider failure with discarded partial → Retry → answer; one prompt row, calls `send_prompt`, `retry_turn`. A second journey covers a partial file write before the failure, through Retry. |
| 133 | Journey 8 — Multitasking | inspector preserves drafts; audit-journeys (2026-12-20): browser at localhost:3000 and a running shell, switch chats both ways → each chat keeps its draft, address kept, shell opened once and never closed. Native browser surface open. |
| 134 | Journey 9 — Voice and Companion | Capture and delegated work separate. Blocked on microphone and revocation. |
| 135 | Journey 10 — Personalization and automation | audit-journeys (2026-12-20): new weekday routine → consent dialog → saved card (View disabled before any run) → View on the briefing routine opens its scheduled-run chat. Identity and Type steps still separate; no real scheduler run. |
| 136 | Journey 11 — Extended daily use | Blocked: 12 benchmark switches are not prolonged daily use. |
| 137 | Journey 12 — Keyboard-only use | audit-journeys keyboard file reference through one multiline send; advanced workflows open. |

## Verification layers

| Ref | Requirement | Evidence, limit or next check |
| --- | --- | --- |
| 138 | Source review | Inventory plus manual review of high-risk owners; not every conditional. |
| 139 | Logic tests | npm run test:logic; no display or native credit. |
| 140 | Component scenarios | Synthetic preview patches exercise real Vue components, not native hosts. |
| 141 | Browser interaction tests | node scripts/run-tests.mjs ui; WebKit exclusions in run-tests.mjs. |
| 142 | Visual inspection | visual-review.md: eleven compositions in two browsers, full and detail. |
| 143 | Transition capture | Pass 28 samples geometry and focus; not video of every lifecycle. |
| 144 | Integration tests | Preview IPC interception proves frontend requests, not native effects. |
| 145 | Accessibility checks | Keyboard, AX snapshots and selected outline contrast. ui-audit-a11y checks accessible names and ownership in 60 scenes per engine. ui-audit-states (2026-12-20) activates each of 280 distinct stateful controls (toggles, radios, sections, native selects, menu radios, the palette combobox) in those scenes once per engine, 60 of them reached by first opening another control: 272 change their announced state or value, 1 is the only choice in its group, the "Manage models…" action menu opens Settings, 3 Screen replay switches open a confirmation first, and 3 are expected static with the reason recorded (Voice mode needs a microphone, "Your image…" a native file chooser, and the palette's results list is always shown). It found and fixed a model favorite star that reverted until the next model scan. Speech blocked. |
| 146 | Performance benchmarks | coverage.md measurements: separate benchmarks, no sustained budget. |
| 147 | Native verification | Blocked. Native macOS: the only Dial window is your installed app in active use (voice session), running the installed build, not this checkout; a second dev build shares the `dev.dial.desktop` identifier and so its app data. One read-only native screenshot taken. Windows and Linux hosts unavailable. |
| 148 | Real-world use | Blocked on authorized, sanitized prolonged workflows. |

## Milestones

| Ref | Requirement | Evidence, limit or next check |
| --- | --- | --- |
| 149 | Milestone 0 — Foundation | Foundation in place; gaps in runtime inventory and indirect assertions. |
| 150 | Milestone 1 — Trust and safety | 01–05: blocked on real permissions, destructive recovery and verification provenance. |
| 151 | Milestone 2 — Transcript | 06–16: sampled; composite transcript and lifecycle gaps above. |
| 152 | Milestone 3 — Input and shell | 17–22: partial; installer and real input methods outstanding. |
| 153 | Milestone 4 — Workspace | 23: panel combinations exercised, real shell and guest still open. |
| 154 | Milestone 5 — Settings | 24: all destinations walked, save/reload/error paths per setting open. |
| 155 | Milestone 6 — Extended products | 25–26: hardware, live scheduling and retained versions open. |
| 156 | Milestone 7 — Product-wide cohesion | 27–30: compare native focus, zoom and sustained performance. |
| 157 | Milestone 8 — Independent final audit | Reinventory after fixes and repeat from visible entry points independently. Not signed off. |

## Measurements, not targets

| Ref | Requirement | Evidence, limit or next check |
| --- | --- | --- |
| 158 | Discovered components classified | 154/154 Vue paths classified within scanner scope. |
| 159 | Registered pages classified | 36/36 Settings entries classified, including two hubs. |
| 160 | Defined transcript variants covered | Six Entry discriminants discovered. Rendered variant denominator not reconciled. |
| 161 | Finite activity and outcome categories covered | 16/16 activities and 16/16 outcomes in tool-evidence; not every combination. |
| 162 | Applicable state families assessed | state-families.md: 18 families × 7 surfaces = 126 cells; 114 with evidence, 12 N/A with reason, 0 gaps. Preview runs, plus settingsFeedback logic tests in two cells. |
| 163 | Critical permission and data-loss paths verified | Unknown; synthetic safety checks cannot close native paths. |
| 164 | Required visual scenarios inspected | 11 scenes per engine inspected. Not 11 of 48: scene and scenario units differ. |
| 165 | Required interaction scenarios executed | Journey fragments recorded, no full journey sign-off. |
| 166 | Critical findings unresolved | Unknown; unresolved risks are not a zero count. |
| 167 | High-priority findings unresolved | Unknown; classify findings after reproduction, not from pass priority. |
| 168 | Unexplained skipped checks | Three WebKit exclusions are explicit. No repository-wide skip count. |
| 169 | Unclassified newly discovered surfaces | Zero unmatched declarations within guarded domains; other runtime mechanisms unknown. |
| 170 | Native-platform checks outstanding | Three platforms pending; no native completion. |
| 171 | Live-service checks outstanding | Provider, real Git, shell and scheduler outstanding. |
| 172 | Hardware-dependent checks outstanding | Microphone, screen capture, board and assistive technology outstanding. |
| 173 | Accepted design trade-offs | Compact title still truncates; retain the explicit decision label and Stop. |
| 174 | Known lower-priority issues | Project names now shorten in the middle and a focused table drops its edge fade (CHANGELOG, Unreleased). Controls revealed by opening another control are now in the state check (60 per engine). Fixed: permission decisions offered while offline; the Identity lock stating an unloaded value; a sideways-scrolling Settings page list in WebKit; at 200% zoom, a three-request card leaving a 30px conversation, starter chips under the tips line, and keyboard focus landing behind the floating inspector. Open: whether a request waiting when the engine ended can be answered after reconnecting (a new engine starts). |
| 175 | Performance regressions | Search and rich-render deltas in coverage.md need repetitions before attribution. |
| 176 | Unreliable or intermittent tests | Narrow navigation measured 604 then 620px once. Startup now waits for fonts and paint before the same equality check. 2026-12-20: 0 failures in 15 runs per engine and 0 in 24 runs with 8 concurrent. Root cause not established; not reproduced since. |

## Foundation deliverables

| Ref | Requirement | Evidence, limit or next check |
| --- | --- | --- |
| 177 | Exhaustive source-derived inventory of user-facing Desktop surfaces | inventory.json plus review.md; runtime and CSS-only cases incomplete. |
| 178 | Classification of all existing components, including dynamically rendered and native UI | surfaces.json and uiAudit.test; native pattern matching is heuristic. |
| 179 | Map of every existing test to the behavior it actually verifies | tests.md indexes assertions and waits; verify indirect helpers and non-Node tests manually. |
| 180 | Explicit list of missing tests and rendered scenarios | Open cases above and per-pass required checks in coverage.md. |
| 181 | Shared design and interaction standard | Principles above and coverage.md Standard for every pass. |
| 182 | Persistent coverage and findings register | coverage.md, baseline.md and visual-review.md; log new evidence by pass and case. |
| 183 | Reproducible fixture library for realistic states | Preview backend, visual suite and audit-* scripts; missing composites above. |
| 184 | Automated checks for inventory omissions | uiAudit.test: drift, duplicate, alias and pass membership checks. |
| 185 | Baseline screenshots and performance measurements | baseline.md and coverage.md; regenerate local PNGs, do not assume byte stability. |
| 186 | Prioritized implementation backlog with concrete completion criteria | coverage.md priority and exit rules; resolve P0 issues before lower-risk polish. |
