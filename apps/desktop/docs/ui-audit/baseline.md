# Milestone 0 · 2026-12-20

`ac83428f` plus local Desktop changes, macOS arm64, Node 26.15, development preview. This is a point-in-time sample, not a clean release build. All [passes](coverage.md) remain open.

## Discovery

`npm run audit:ui` reconciled 436 IDs: 154 Vue files, three HTML entries, eight frontend dialog owners, eleven native candidates, 125 state/navigation values, 102 command IDs or families, 24 event names and nine preference keys. The 3,576 template sites overlap those IDs. The test index found 655 declaration sites (206 expression titles) and flagged eight files outside the Node runner. None of these counts measure behavior.

## Observations and priority queue

Capture IDs below are the PNG stems from [the guide](README.md); each was captured in Chromium and WebKit. Review sampled WebKit for question and approvals, Chromium for idle and the remaining layouts. Default 1280×800, light, reduced motion unless noted.

| Pass / status | Evidence and judgment | Next check |
| --- | --- | --- |
| 01 / finding A | `question` 360×540: the bottom fade crosses “upstream” while the suggested “origin” is fully legible. The alternative looks disabled even though the card scrolls. Next, Skip all and Stop remain visible. | Prioritize before refining secondary pages. Inspect `QuestionCard.vue` and scroll fade with keyboard, wheel, touch and zoom. Keep action reachability while making the second choice clearly available. This is not evidence of a broken selection handler. |
| 01, 20 / partial | `approvals` 800×600: batch and single decisions are separated, Stop still visible. `long` 960×660 and `session-dark` keep the command beside consent even with a busy header. Resize trial preserved Deny focus across 747/748/749 in both engines. | Verify command scope and identity for truncated targets, pending worker changes and late reconnect. Trial clicks check actionability without granting permission. |
| 02, 03 / open | Cancellation and checkpoint targeting have fixture checks. No native deletion, actual capture or revocation evidence. | Follow the register for default cancel, partial restore, real privacy indicator lifetime and permission denial before treating these as safe. |
| 04 / finding B | `idle`: “File changes unknown”, “Receipts only · 1 check: 1 passed” and “Turn results · Unavailable” sit in adjacent rows. Their scopes are hard to distinguish at a glance. | Compare expanded and collapsed evidence for missing, historical and current snapshots. Make the unavailable object clear without implying current verification. No incorrect check result established. |
| 05 / partial | `offline`: recovery banner keeps Copy error and Reconnect together above history; inactive composer remains in place. | Test a late reconnect after switching away with a draft. |
| 22–24 / partial | `empty` centers prompt before starters. `workspace` gives Files a separate pane and preserves the conversation. `settings` separates Overview scope and controls from navigation. | Review other tabs, conditional pages, minimum widths, keyboard return and closing transitions; these captures show only one landing state each. |

## Checks run

`npm run test:logic`: 553 passed. `npm run audit:visual`: nine captures per engine; the added docking-boundary case passed separately with `node --test --test-name-pattern='docking boundary' scripts/ui-audit-visual.mjs`. The four focused suites below passed 13 cases per engine. Run after fixture generation; repeat with `DIAL_UI_BROWSER=webkit`.

```sh
node --test --test-concurrency=1 scripts/question-card.test.mjs scripts/composer-approvals.test.mjs scripts/recordedTurns.test.mjs scripts/transient-controls.test.mjs
node scripts/transcript-bench.mjs
```

| Transcript benchmark (single run) | Chromium | WebKit |
| --- | ---: | ---: |
| History: initial / search, ms (40 mounted rows) | 31.5 / 147.1 | 36 / 156 |
| Streaming: p95 / worst, ms (180 frames) | 16.7 / 16.8 | 18 / 18 |
| Receipts: expand 500 calls, ms | 48.9 | 49 |
| Rich: render, ms | 23.9 | 51 |
| Switching: node growth over 12 samples | 0 | 0 |
| Checkpoint: open, ms | 33 | 50 |
| Decisions: evidence / approval, ms | 33.3 / 33.4 | 33 / 32 |

Both runs reported zero scroll drift and rich overflow, preserved selection and retained prompt focus. These samples are not budgets or proof of sustained performance. Full UI suite, independent end-to-end review, native macOS/Windows/Linux, assistive technology, real sessions, providers, devices, Git and shell side effects remain unverified.
