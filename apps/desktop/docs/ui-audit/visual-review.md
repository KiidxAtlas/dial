# Desktop visual review · synthetic scenes

**Keep the decision above the prompt. Improve identification before acting.** Across both sets of images, the command, alternative choice and Stop deserve the space they get. The least reliable cues are elsewhere: which project or chat is active, what a passed check proves, and whether a narrow table still has keyboard focus at its faded edges.

This supplements the [baseline](baseline.md) and [coverage register](coverage.md). I inspected the full frame and a detail crop of each of the eleven PNGs per browser produced by [the visual suite](../../scripts/ui-audit-visual.mjs). The captures are local development previews, not a single attested build. Differences between files are observations, not necessarily engine bugs. No test result is inferred from a PNG. For a new comparison, follow the [refresh steps](README.md), running the engines separately. Use `.tmp/ui-audit/<engine>/<scene>.png`. The IDs below are SHA-256 prefixes of the reviewed files, **not** pixel-test expectations.

Follow-up full-frame review of four regenerated files: WebKit question `c554e5b04718` retains both remote descriptions, Next, Skip all and Stop at 360px; Chromium long `aed605548aca` shows the command but still shortens the checkout name. WebKit offline `c16d4be8ea66` keeps Copy error and Reconnect with the failure. Chromium workspace `8636cb337f1d` fits Files beside the transcript; a green Run still appears above unknown file changes and a recorded-results warning. These checks supplement, not replace, the original detail review.

Fixes after this review, 2026-12-20. Each was checked against before and after captures in both engines:

- The project button and the recent-project lists in the sidebar and Welcome screen now shorten in the middle. The `long` scene shows `a-really-l…-testing` instead of `a-really-long-proj…`. Assistive technology reads the full name once.
- A scroller with keyboard focus drops its overflow mask. In `focus-light`/`focus-dark`, the ring is continuous on all four sides and the partly scrolled column (`ion`, `t`) is legible. The fade returns when focus leaves, and the visual suite asserts both states.
- A command or check whose own result was not recorded now has a neutral dot, labelled "Finished, result not recorded", instead of the success green. The `workspace` scene's Run row now matches the "File changes unknown" receipt. **Open:** the turn summary still counts such legacy calls as "1 check: 1 passed" (`checksLabel`, covered by `turnReview.test.mjs`). Changing that contract needs a product decision.
- The Dial Desktop Browser panel sometimes painted the top bar's title, **Needs you** and plan chip blank. Playwright Chromium and WebKit rendered them. These elements share the `bar-in` entry animation, which starts at opacity 0. The likely cause is a throttled animation in the panel's webview, but that is unconfirmed and was not reproduced in the native app.

| Scene | Chromium | WebKit | Detail crop: x, y, width, height (px) |
| --- | --- | --- | --- |
| empty | `1125130b5a82` | `d21bd63a3740` | 515, 482, 510, 86 |
| idle | `121cdfaeda64` | `f5476eb5a070` | 390, 577, 762, 90 |
| question | `9282fcc15417` | `740c0d66b220` | 80, 0, 280, 48 |
| approvals | `33c004e38812` | `f6fce784cab7` | 282, 390, 500, 118 |
| long | `7cc714b7ad67` | `7aa8d6f416de` | 0, 600, 250, 55 |
| session-dark | `5ae0854b4206` | `bc245068304c` | 369, 546, 390, 158 |
| offline | `0393d0c1ba36` | `297f90d84a51` | 282, 54, 975, 63 |
| workspace | `8451ecb712ef` | `483dbebc0445` | 980, 0, 300, 200 |
| settings | `13bfdf4d0b28` | `43723bd9109d` | 26, 310, 224, 185 |
| focus-light | `1682237e02ae` | `33e22f5c9ab8` | 0, 78, 360, 105 |
| focus-dark | `ca0b9b80b2be` | `7db1e23fd56d` | 0, 78, 360, 105 |

Each row below makes three judgments: **reading** (clarity, hierarchy, readability), **composition** (density, rhythm, alignment, balance, restraint, cohesion), and **action** (discoverability, predictability, continuity, usefulness, confidence). Continuity means visible landmarks across stills, not motion or state retention. Confidence means what the design lets a person infer, not measured user sentiment. Default is light, 1280×800, reduced motion. Unless indicated, observations apply to both captures.

## Starting and returning

| Scene | Reading | Composition | Action and next check |
| --- | --- | --- | --- |
| `empty` | Project name leads; the smaller path confirms where work will start. The Continue label cuts off the release version. | The centered prompt, two short rows of matching outlined starters and quiet shortcut hint balance a much busier sidebar. No competing illustration. | Review names the number of changes. The familiar composer makes starting predictable, but returning to the right checklist is less certain. Preserve a distinguishing suffix and compare two similar titles. |
| `idle` | Answer and inline code read well above dense receipts. “Couldn't load recorded turn results” is clearer than the baseline's “Unavailable”, but a passed check above it can still look current. | Left-aligned results and right-aligned messages give turns a steady rhythm. Restrained rules help; the separate amber disclosure still splits the evidence. WebKit wraps the third file onto another line. | Review changes is easy to find and the bottom prompt stays familiar. Group the unavailable record with the relevant receipt and compare missing vs current evidence before relying on the green check. |
| `offline` | The failure headline beats the older tool error. The smaller address-in-use detail explains the failure but not whether a retry will help. | One wide red band keeps the reason and two aligned actions together. History keeps its spacing; dimming the pinned composer shifts weight upward without a second large warning. | Copy error and Reconnect are clear alternatives. Interrupted and unknown avoid false success. Check whether someone reading at the disabled prompt can find recovery at the top in a short window. |

## Decisions

| Scene | Reading | Composition | Action and next check |
| --- | --- | --- | --- |
| `question` · 360×540 | Both remotes and URLs read clearly, unlike baseline finding A. The check and “Suggested · preselected” distinguish the default. | Stacked choices share a left edge and even gaps. The two-line toolbar yields room for Stop. The tighter Needs you label drops its redundant dot and frees title space. | Earlier Chromium `5d66664fa760` and WebKit `30a58655d23d` showed “R…”. Both now show “Rate…” without moving the choices, Next, Skip all or Stop. Better orientation, but still test two chats starting with Rate. |
| `approvals` · 800×600 | The primary command leads. “2 more waiting” and two bold tool names explain the count, but the file path alone cannot establish edit scope. | The dense queue follows the command inset without another nested card. Short rows align left; the outlined batch action sits well apart from the solid single action on the same baseline. | Allow once, Deny and Stop keep their familiar places. “Allow all 3 once” predicts breadth, not contents. Check access to the actual write before relying on the summary. |
| `long` · 960×660 | Full push command and branch are legible; project, thread and verification text all end in ellipses. The command alone cannot identify the checkout. | Repeated truncation keeps the rail compact and the regular progress rows aligned. The spare command strip anchors the busy lower half; the header still gives Companion a full label. | Review changes and decision shortcuts remain visible above the composer. Preserve a unique project tail or reveal the full path on focus; compare two projects with identical prefixes before approving. |
| `session-dark` · dark | The white consent button draws attention before the subdued monospace command. Deny is readable; its shortcut is much fainter. | The thin gold frame ties the decision to Needs you. Even left insets and separate command and action rows tame a busy transcript; bright New chat competes from the rail. | The command, one-time scope and Stop remain in the expected order. Keep the words alongside shortcut hints. Compare shortcut visibility and command prominence under dim display conditions. |

## Secondary surfaces

| Scene | Reading | Composition | Action and next check |
| --- | --- | --- | --- |
| `workspace` | Files has a strong focus outline and a heading below it. README.md is clear; the WebKit Find files hint is noticeably paler. | The sparse tree offsets a tight three-column layout. Repeated indentation and modest dividers hold it together. The central receipt wraps neatly, but both model and effort labels lose detail. | The chat and prompt stay visible while browsing. Before selection the folder icon alone is less informative than Plan or Changes. Check discovery without the focus ring and keep the model identifiable before sending. |
| `settings` | Overview leads into Quick settings. Everywhere sits above a theme row saying “Applies to this computer”; those scopes are easy to conflate. | A quiet margin separates dense navigation from the form. Consistent row rules, right-aligned switches and matching segments help scanning, but scope resembles another value selector. | Search and changed counts offer useful routes back. Both show “Model settings”, clearer than “Settings” in earlier WebKit `3bd16c22fa4b`. Distinguish device-only rows before testing project overrides. |

## Keyboard reading · 360×540 after ArrowRight

| Scene | Reading | Composition | Action and next check |
| --- | --- | --- | --- |
| `focus-light` | Bold Duration and Count are easy to match to values. Only the tail of Region remains. The focus line is much clearer above and below than at the sides. | Two evenly spaced rows and subtle grid lines leave the small table prominent in an otherwise sparse answer. Chromium lines up with the prompt; WebKit extends farther into both margins. | The fades suggest more columns but also weaken the focus boundary. Keep the scroll cue inside an unfaded outline; compare first, middle and last positions with the prompt as a fixed landmark. |
| `focus-dark` | The light header and values stay distinct from the dark cells. The first value nearly disappears at the left fade; the horizontal focus lines carry most of the cue. | The subdued grid and roomy rows preserve the light layout's rhythm and column alignment. The isolated amber results warning below attracts more attention than the focused edges. | The same clipped edge predicts horizontal navigation, not which row the values describe. Compare focused and blurred states with multiple rows; check that the row identifier can be recovered without losing place. |

## Per-criterion scores · seven core scenes in both themes (2026-12-20)

Captured by `ui-audit-visual.mjs`, which now also writes `<scene>-dark.png` for `idle`, `question`, `approvals`, `empty`, `offline`, `settings` and `workspace` (21 captures per engine, all passing their target, overflow and obscuring checks). I viewed every dark Chromium capture, light `workspace` and dark WebKit `settings`. The light scores for the others rest on the detail review above. ✓ meets the criterion, △ meets it with a noted limit, ✗ a defect. Light and dark scored the same unless a cell says otherwise.

| Criterion | idle | question | approvals | empty | offline | settings | workspace |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Clarity | △ green-free receipts, but "Couldn't load recorded turn results" sits apart from the receipt it qualifies | ✓ decision and both destinations | ✓ command leads | ✓ project, path, prompt | ✓ failure and cause | △ "Everywhere" scope above a device-only row | ✓ |
| Hierarchy | ✓ answer leads | ✓ | △ dark: white Allow once outweighs the command | ✓ | ✓ red band first | ✓ | ✓ |
| Density | ✓ | ✓ at 360px | △ 800px queue is tight but legible | ✓ | ✓ | ✓ | △ model and effort labels shortened |
| Rhythm | ✓ even receipt rows | ✓ | ✓ | ✓ | ✓ | ✓ row rules | ✓ |
| Alignment | ✓ | ✓ shared left edge | ✓ batch action apart from single | ✓ centred stack | ✓ actions aligned | ✓ right-aligned switches | ✓ |
| Balance | ✓ | ✓ | ✓ | ✓ starters offset sidebar | ✓ | ✓ | ✓ |
| Readability | ✓ both themes | ✓ | △ dark: Deny shortcut faint | ✓ | ✓ | ✓ | ✓ |
| Discoverability | ✓ Review changes | ✓ | ✓ | ✓ ⌘K hint | ✓ | ✓ search, changed count | △ folder icon less informative before selection |
| Predictability | ✓ | ✓ | △ "Allow all 3 once" predicts count, not scope | ✓ | ✓ | ✓ | ✓ |
| Continuity | ✓ prompt fixed across scenes | ✓ | ✓ | ✓ same composer as chats | ✓ disabled composer in place | ✓ | ✓ chat stays beside Files |
| Restraint | △ amber disclosure plus amber receipt | ✓ | ✓ | ✓ | ✓ single warning | ✓ | ✓ |
| Cohesion | ✓ | ✓ | ✓ | ✓ | ✓ | ✗→✓ WebKit shortened page names at full size (fixed) | ✗→✓ Find files used the browser's Arial (fixed) |
| Usefulness | ✓ | ✓ | ✓ | ✓ Continue and Review starters | ✓ Copy error, Reconnect | ✓ | ✓ |
| Confidence | △ legacy "1 check: 1 passed" contract still open (above) | ✓ | △ path alone cannot establish edit scope | ✓ | ✓ interrupted, not success | ✓ | △ unknown file changes shown honestly |

Fixed from this pass:

- **Cohesion, Settings.** WebKit, and so any webview that draws the app's 10px scrollbar, showed short page names ("Providers", "Local", "Health") in a full-size window. A container query on the scrolling nav counted the scrollbar against the 205px threshold. It is now the equivalent viewport query (`max-width: 1022px`; the nav is `clamp(164px, 22vw, 236px)`). The new `ui-audit-visual` test "Settings page names are full at 1280px…" fails on the old CSS in WebKit and passes on the new one in both engines. Headless Chromium hides scrollbars and does not reproduce the bug.
- **Cohesion, form fields.** `input`, `select` and `textarea` now inherit the UI font family; several fields set only a size and fell back to Arial (found by `ui-audit-cohesion`).
- **Cohesion, type and corners.** Key caps in the model picker footer and empty-state tips now use the shared 5px `kbd` corner instead of 4px. Model library `small` text and the "Available … models" heading now use type-scale steps instead of the browser's `smaller` and `h3` sizes.

These stills do not establish keyboard traversal, screen-reader output, actual consent scope, contrast compliance, native rendering, zoom behavior, transition quality or task success. The resize checks in the script do not emit additional scenes. Retest the affected action as well as its appearance; keep unsampled combinations open in the register.
