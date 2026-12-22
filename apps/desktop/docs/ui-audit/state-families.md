# State families × surfaces · applicability matrix (2026-12-20)

Gives register ref 162 a denominator: 18 families × 7 surfaces = 126 cells. Each cell names one piece of evidence, marks the cell **N/A** with a reason, or marks it **gap**. Evidence was chosen from test titles and the systematic audits. The test bodies were not re-read for this table, so a cited title is the claim, and the file is where to check it. All evidence comes from synthetic preview fixtures in Chromium and WebKit, not native or live runs.

Systematic audits cover every applicable surface for their family:

- **Populated:** `ui-audit-a11y` renders 60 scenes and maps 3,829 widgets to their Vue owners.
- **Interactive and Expanded:** `ui-audit-states` checks 280 stateful controls per engine. Sixty of them are reached by first opening another control.
- **Exit (temporary surfaces):** `ui-audit-lifecycle` checks 54 openers per engine. The 35 that open a menu, popover or dialog all close on Escape and return focus to the opener (the conversation model picker deliberately returns focus to the prompt). A surrounding modal (`dialog:modal` or `aria-modal`, so Settings and the palette count) stays open.

Surfaces: **T** transcript, **C** composer (including approvals and questions), **S** sidebar, **I** inspector panes, **St** Settings, **O** overlays (palette, shortcuts, menus, confirmations, notices), **Co** Companion and routines.

| Family | T | C | S | I | St | O | Co |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Initial | visual `empty` | transient-controls: first use keeps engine choices reachable | settings-navigation: welcome | audit-state-families: new-project panes | settings-navigation: from welcome | audit-state-families: palette opens focused with actions listed | audit-state-families: new chat panels at zero, each explains what fills it |
| Empty | audit-availability: first conversation, no history | audit-journeys: empty file search | audit-availability: cleared history | audit-state-families: four panes say what will appear; Workers and Peers say they need a live session | ui-regressions: catalog skills ("No matching skills.") | audit-state-families: palette "Nothing matches" and Clear search | ui-regressions: Companion Memory ("No matching notes.") |
| Loading | audit-stress: held image reads | audit-availability: local model loading | audit-state-families: held message search | ui-regressions: agent's browser loads out of sight | ui-regressions: Model library downloads | N/A, opens on local state | companion-routines: failed load is not empty |
| Active | transcript-reading: selection during streaming | ui-regressions: running send alternatives | ui-regressions: Companion chat counts working sessions | audit-journeys: running shell kept across chats | N/A, no live work | N/A, overlays run no work of their own | ui-regressions: reading above live output |
| Populated | systematic (a11y) | systematic | systematic | systematic | systematic | systematic | systematic |
| Dense | transcript-bench: 10,000 messages | ui-regressions: long notes leave room for a question | audit-scale: 3,000 chats | audit-scale: 500 changed files | audit-state-families: all 36 pages at 820px, no sideways scroll | audit-density: a hundred notices | audit-state-families: 60 notes and 40 sessions at 820px, Recent capped at 5 |
| Interactive | systematic (states, combos) | systematic | systematic | systematic | systematic | systematic | systematic |
| Expanded | systematic (states) | systematic | systematic | systematic | systematic | systematic | systematic |
| Disabled | answer-cards: unavailable cards keep their source | reconnect: offline prompt | audit-state-families: offline sidebar | audit-state-families: commit actions say to stage first | settings-navigation: engine-only destinations absent | confirmation-dialog: stale clicks | audit-state-families: Routines unavailable offline |
| Pending | question-card | composer-approvals (offline: no decision sent) | audit-state-families: Needs you filter, then "No chats need you." | N/A, panes do not wait on decisions | settingsFeedback (logic): capture opt-ins wait for consent | confirmation-dialog | audit-journeys: routine consent dialog before saving |
| Successful | tool-evidence: passed receipts | reconnect: late success | N/A, no success state | audit-journeys: second save succeeds | ui-regressions: Types model preference saved | ui-regressions: compact notifications ("Changes saved") | audit-journeys: routine saved |
| Partial | recordedTurns: stale vs current | N/A | N/A | ui-regressions: mixed outcomes in Activity | N/A | N/A | N/A |
| Failed | audit-stress: missing image | audit-journeys: refused save | audit-state-families: message search failure and retry | inspector: failed reveal retry | ui-regressions: speech failure opens Voice | transient-controls: stacked errors keep actions reachable | audit-availability: failed Companion launch |
| Interrupted | reconnect: discarded reply | reconnect | audit-state-families: superseded search reply dropped | audit-state-families: abandoned file read never shown | N/A | confirmation-dialog | companion-routines: project change cancels deletion |
| Stale | audit-stress: A→B→A | reconnect: late success ignored | ui-regressions: stale row cleared | audit-state-families: Refresh replaces an open file with current contents | settingsFeedback (logic): earlier failure cannot overwrite newer success | confirmation-dialog: stale clicks | audit-state-families: open Working on panel follows board updates |
| Historical | recordedTurns: retained turn | ui-regressions: Edit and Regenerate | ui-regressions: /clear moves the chat to Recently Deleted | transcript-reading: recorded results panel | N/A, settings keep no history | ui-regressions: checkpoint shortcuts | ui-regressions: routine chats from View |
| Recovery | answer-cards: ticks restored | audit-journeys: drafts kept after refusal | companion-routines: parked sidebar keeps draft | inspector: drafts across docks | audit-availability: explicit provider retry | audit-density: Undo never evicted | companion-routines: widget draft protected |
| Exit | transcript-media: image viewer Close | systematic (lifecycle) | transient-controls: narrow navigation Escape | inspector: close, reopen, undock | systematic (lifecycle) | systematic (lifecycle) | ui-regressions: Companion tabs close with Escape |

**Count.**

| Cells | Count |
| --- | ---: |
| With evidence | 114 |
| N/A, with a reason | 12 |
| Gap | 0 |
| **Total** | **126** |

None of this replaces native, live-service or assistive-technology checks (refs 147, 170–172).

Found while filling gaps, each now covered by a test that fails on the old code:

- Before the Identity lock setting loads (offline, or during an ordinary load), the button showed the client default as fact ("Agents locked", pressed) and still said "Click to unlock" while disabled. It now reads **Agent lock**, has no pressed state, and says the setting has not loaded yet (`SidebarIdentities.vue`).
- A permission request left waiting when the engine ended or failed still offered Allow once, Deny, the scope choices and the shortcut. The decision could not reach the engine (the native model keeps the request on disconnect, `model.rs` `Disconnected`, and `submit_control` needs a live engine). Decisions are now unavailable offline, with the reason stated (`Composer.vue`; composer-approvals covers ended and failed, with and without the scope options open). Reconnecting starts a new engine (`app.rs` `reconnect`), so whether the same request can then be answered is not established; the preview restores it only because the fixture does.
- In WebKit, the Settings page list could scroll sideways by its padding once a classic scrollbar narrowed it (`Settings.vue` `.nav`).

`settingsFeedback` cells are logic tests on the settings write tracker, not browser runs.
