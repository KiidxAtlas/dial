# Desktop UI audit

Start with the [30-pass coverage and design register](coverage.md). The [baseline and findings](baseline.md) record what was actually seen, including gaps. No pass is closed by counting files.

## Refresh from `apps/desktop`

Use the normal Desktop development dependencies and installed Playwright engines. The preview runs the app frontend against synthetic Rust fixtures, not a real project or provider. No live account or stored conversation is needed.

```sh
npm run audit:ui
npm run test:logic
npm run audit:visual
DIAL_UI_BROWSER=webkit npm run audit:visual
```

`audit:visual` regenerates the fixtures, checks selected targets for viewport containment and center-point obstruction, and saves nine PNGs per engine under `.tmp/ui-audit/<browser>/`. It also checks a pending decision across 749 → 748 → 747 → 748 → 749 CSS pixels. A capture can exist even if an assertion failed: check the exit and scenario names. Review the images, not just the assertions. These are reduced-motion captures, not pixel comparisons or transition evidence. Use `npm run preview:ui` and `/dev/ui-preview.html?state=question&theme=light` for manual inspection. Don't use private history as a fixture.

### What changes fail the gate?

[Scope](../../dev/audit/surfaces.json) assigns each item one primary pass, not exclusive ownership. `src/uiAudit.test.mjs` runs the same inventory in the normal logic suite. Additions, removals, renames and duplicate classifications in tracked domains must be reconciled; review the new case and reopen related rows before editing the scope. Don't regenerate expectations from the current tree. Update the scanner when a new registry or rendering mechanism appears.

- [Inventory](../../scripts/ui-audit-inventory.mjs) compares Vue paths, root HTML, Settings IDs and selected TypeScript unions, including indexed types and entry discriminants. It checks literal `listen` and `devicePreference` keys and `commands.ts` ID properties (template families use `*`). Native coverage is a file-level heuristic for dialog imports, Rust dialogs, new webviews and selected notification/menu calls. It is not a Rust or runtime call graph.
- `.tmp/ui-audit/inventory.json` lists IDs with primary pass and, for Vue files, template sites with lines and branch/action cues. Read `vue:components/QuestionCard.vue` alongside `Entry:user` and `listen:snapshot` when tracing decisions. Sites are regenerated for inspection, **not** a frozen count or a gate on changes inside existing components. A button inside a loop may yield many controls or none.
- [Test source index](../../scripts/ui-audit-tests.mjs) writes `.tmp/ui-audit/tests.md` with source links and suite routing. Search it for the behaviors in the register and read assertions, including skips and near misses. It is not execution evidence. Generated files are local and replaced on rerun; retain sanitized findings in the register.

### Closing the gaps

1. For each pass, start from the inventory IDs and add child cases for every meaningful variant, including hidden and unavailable states. Reconcile the actual rendered controls and accessibility tree back to source in **both directions**. Explicitly inspect runtime engine commands, loaded settings, script-created menus, markdown and `v-html`, iframes, delegated events, native dialogs and platform-specific windows. Aliased helpers, CSS-only states, additional calls in a known native file and dynamic payloads can bypass static discovery.
2. Exhaust bounded decisions, variants and threshold neighbors. For larger combinations track pairs of theme, input, width, motion, connection and panel state; list uncovered pairs. Also combine high-risk conditions explicitly, e.g. a worker changes while a narrow batch approval has focus and reconnect starts. Pair coverage alone cannot prove this flow.
3. Record behavior, visual judgment, transitions, integration and blockers separately. Keep blocked cases in scope. After fixes rerun the reproducer and adjacent paths, then repeat discovery independently from visible entry points and walk complete journeys before sign-off. Never convert a source count into a percentage of verified behavior.
