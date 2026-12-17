# Desktop migration: paired fault detection

Two changed Desktop logic suites caught **7/8 faults in the ZIP and 7/8 in the initial active tests**. Both missed the same persistence fault. After extending the existing draft migration case, the active suites caught **8/8**, including all seven previous detections. This is a targeted comparison, not a workspace equivalence or speed estimate.

The missing case was opening an old draft **without typing**. The existing test typed during load, independently triggering a save even when migration was broken. A temporary probe omitting that edit passed on clean code and failed on the mutant: the draft still held the image inline. `queue.test.mjs` now loads an untouched draft alongside the edited one, checks the split text and image records, and verifies the exact merged text persisted before subsequent edits or mock clock advances. No production change was needed.

## Faults and observations

Each row is one independent source mutation. “Both” means an assertion failed in the ZIP and in the active tests, before and after the test addition. R = `runtimeUpdates.test.mjs`, Q = `queue.test.mjs`; numbers are TAP case ordinals within the file.

| Boundary | Change under `apps/desktop/src/` | Detection and observed failure |
| --- | --- | --- |
| Authorization | `runtimeUpdates.ts` `runApproved`: replace the plan-text inequality with `false` | Both, R6/R8: changed plan sent `apply llama` without fresh consent. |
| Authorization | Same guard: replace `(batch && batch.engine !== engine)` with `false` | Both, R8: restarted engine received `apply llama` after review alone. |
| Cancellation | `cancelRuntimeUpdate`: omit `s.batch = null` | Both, R8: resume after cancellation made five cumulative calls instead of three. |
| Cancellation | `queue.ts` `stopTurn`: omit the three pause/switch/dispatch assignments before checking `queue.stopping` | Both, Q2: refused Stop auto-sent `do not auto send`. |
| Recovery | `runtimeUpdates.ts`: omit the failed check's `s.rows = null` | Both, R11: stale `Current` row remained after failure. |
| Recovery | `queue.ts` `syncQueue`: replace `switched && queue.pausedBySwitch && !queue.recovered` with `false` | Both, Q2: returning during the same running turn left the queue paused. |
| Persistence | `drafts.ts` `attachPersistence`: omit `draft.pending?.text` from the saved text array | Both, Q5: stored `next` instead of `restore\n\nnext`. |
| Persistence | Same function: initialize `committed` using `edited` instead of `legacy || edited` | ZIP and initial active survived. Revised Q4 failed: untouched record retained inline attachments instead of `count: 1`. |

## Method and limits

- macOS arm64, Node v26.15.0, Vite 7.3.8, working tree based on `8ab46875`. ZIP SHA-256 `3f4610bf8d088dc3da3793fadbf909dcb4f74299d43abafa48a3dddc57111f43`. SHA-256 prefixes of current inputs: `runtimeUpdates.ts` `f015f690f51f`, `queue.ts` `390f04a2a49a`, `drafts.ts` `fa3b83aa8197`, R `e4fddd08478d`, Q `55860d6c50cd` → `a2773cf3c38e`.
- In a private `/tmp` directory with `TMPDIR=/tmp`, copy `apps/desktop/{src,dev,package.json}` and link installed non-hidden `node_modules` entries individually so Vite caches stay private. Run `node --test --test-reporter=tap src/runtimeUpdates.test.mjs` or `node --test --test-reporter=tap src/queue.test.mjs` there. Use a fresh process per run. Swap only that test file, first the exact repo-relative ZIP member, then the active file. Restore production sources between mutations. No fixture adaptations to archived tests.
- Clean baselines: R 12/12, Q 5/5 in each version. Ran the owning suite for each mutation, counting only relevant `ERR_ASSERTION` failures. Compared TAP case numbers and assertion messages across each initial pair; no skips or cancellations. After the test change reran Q clean (5/5) and all four Q mutants; reused unchanged R and ZIP results.
- These are hand-selected client behaviors with fake runtime calls and in-memory IndexedDB. They do not exercise engine permission enforcement, real installers, browser durability, native cancellation or crash recovery. Linux and Windows were not run.
