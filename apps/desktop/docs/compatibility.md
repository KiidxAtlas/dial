# Dial compatibility matrix

[`compatibility-matrix.json`](compatibility-matrix.json) is the checklist of shipped Desktop and CLI targets and the user-facing scenarios to qualify on them. `pr`, `native`, and `release` describe the intended test lane, **not** a claim that the scenario is automated, required by branch protection, or passing. Existing CI remains in place. The new validation is a matrix inventory check, not an end-to-end suite.

From the repository root:

```sh
node --test apps/desktop/scripts/compatibility.test.mjs
node apps/desktop/scripts/compatibility.mjs
```

The report expands every applicable scenario × declared target and checks the CLI targets against the root release build workflow. The Desktop packaging workflow is not in this checkout. To validate Desktop targets as well, pass `--desktop-workflow /path/to/desktop/release.yml`; otherwise Desktop release targets are unchecked. The expanded entries are a checklist, not test results. Keep a run record for native and release checks: scenario ID, exact commit/artifact, result (`pass`, `fail`, `not run`, or `unsupported` after checking refusal), observed OS build, architecture, and relevant backend (e.g. Wayland/X11 or WebView version). Emulation, cross-compilation, mocks and preview UI are not native evidence. A skipped or unavailable supported case stays `not run`. In particular, the CLI Intel release build currently uses Rosetta for smoke, not a native Intel test run.

| Lane | How to execute it |
| --- | --- |
| PR | Existing native CI plus deterministic test fixtures and a short shared set of end-to-end scenarios as they are implemented. Use the real runtime where it matters, not a live model provider. |
| Native | Interactive clean sessions or disposable VMs. Include oldest supported OS versions once defined, architecture, real grants/revocation, default and alternative supported display/browser/process backends, and cold setup. |
| Release | Run the exact packages for all listed targets, including CLI on Alpine for musl. Do clean install/first launch and prior-release upgrade on separate snapshots. |

## What existing checks cover (and what they do not)

- The root [CI workflow](../../../.github/workflows/ci.yml) runs Desktop frontend and Rust logic tests and selects native behavior tests per OS. `turnReview`, `undoReport`, `watchCommand`, `integrations`, and `browserPreview` tests cover helper behavior, not a real edit-and-undo, monitor wake, permission prompt, or screen capture. Native Git revert checks do not prove Engine checkpoint undo.
- `pnpm --dir apps/desktop run test:ui` renders Desktop Vue journeys in Chromium. They cover settings, session actions, questions, companion behavior and checkpoint review, including invalidation after worker replacement. The browser preview mocks Tauri IPC and does not exercise native WebViews or the real Engine.
- `apps/desktop/scripts/browser-panel-smoke.py` exercises the real Browser panel via its stdio MCP bridge. It checks navigation, input, per-tab state, and refusal for the wrong workspace and after exit. macOS and Windows must return a PNG; Linux must explicitly refuse capture without returning image data. A Linux run under Xvfb covers X11, not Wayland. This test uses the Desktop preview shell with a real WebView and bridge; it does not establish generic MCP server compatibility or installed-app behavior.
- The opt-in `engine_lifecycle` tests use the real Desktop Rust worker and a loopback provider to check denial and approval, interruption, one-writer ownership, checkpoint review, conflict refusal, and exact CRLF restoration without rewinding chat. A separate test kills the Engine mid-turn, checks the unknown outcome, resumes persisted history, and requires the first inference after recovery to be the explicit follow-up. These tests do not drive the native review UI, test OS consent, or install the package. Run with `DIAL_TEST_ENGINE=/absolute/path/to/dial cargo test --locked -p dial-desktop --test engine_lifecycle -- --ignored`.
- The opt-in [private chat startup and reopen check](sessions.md#opening-a-session) uses the
  Desktop backend, a real Engine, and a scripted local provider. It sends to two distinct chats,
  stops the workers, and reopens the first chat by exact session ID. It does not launch a WebView
  or exercise a packaged install.
- **Shared edit, review and selective restore (`permissions-dial`, `edit-review-undo`).** The root `CI` workflow's `Behavior` matrix schedules this journey on Linux, macOS and Windows. The CLI OS contracts select `interactive_edit_review_restore` through `terminal_lifecycle` (Unix PTY) or `terminal_windows` (ConPTY). Desktop runs the `review_smoke` example with the built frontend, native WebView, and Cargo-built Engine; Linux uses Xvfb (X11).
  Both journeys check that denial leaves a Unicode-named file untouched, Allow once writes the expected bytes, and the visible checkpoint diff leads to a single-file restore that recovers exact CRLF bytes without rewinding the chat. The Desktop journey accepts the actual in-app confirmation. It also shrinks the window to its minimum size at 150% zoom and checks that the prompt, answer, approval and Stop stay reachable. Neither journey qualifies whole-turn undo, native OS consent, packaged builds, or live providers. Use each OS job's result as evidence for its actual runner, not for every shipped target.
- On macOS, `review_smoke` also checks the Companion's native panel class, Spaces flags, and nonactivating focus configuration when it opens. This does not exercise the swipe animation, a click-to-type interaction, dragging, or full-screen compositing; check those on a Mac with multiple Spaces.
- The Engine runs Linux sandbox probes, focused macOS and Windows native test contracts, and release artifact smoke tests. Its loopback HTTP/SSE tests check credential refusal, notification-stream recovery, and expired-session recovery without replaying the failed call. A real stdio child-process test checks automatic reconnect and catalog refresh before another call. These fixtures do not qualify live services or the installed Desktop/Engine pair. Follow the Engine’s OS docs for differences such as ConPTY EOF, Linux capture portal limits, and Windows sandbox modes.
- Highest-priority remaining end-to-end checks: OS permission denial/revocation, native Desktop session recovery, one-shot monitor wake in Desktop (declare the intended surface in the inventory before adding the test), and packaged install/upgrade on every shipped target. No minimum OS version, distro beyond the CI baseline, or full graphics/VM support is inferred from the shipped architecture list.

When adding a platform-facing feature, add its success case, denial/failure case and any backend-specific limitation here. Prefer focused tests for filesystem edge cases (junctions, symlinks, case, locks, Unicode), time/race cases (expiry, restart, stale replies), and unsupported capabilities. Use the GUI only where the behavior depends on the GUI or the real OS session.

## Reproduce the shared journey

From the repository root, on a native host:

```sh
cargo test --locked -p dial --test integration interactive_edit_review_restore
cargo build --locked -p dial --bin dial
pnpm --dir apps/desktop run build:web
cargo run --locked -p dial-desktop --features review-smoke --example review_smoke -- /absolute/path/to/debug/dial
```

The Engine path comes from Cargo's `target_directory` (`cargo metadata --format-version 1 --no-deps`); add `.exe` on Windows. Use a graphical session or run the Desktop command under `xvfb-run -a` on Linux. The frontend needs the workspace's frozen pnpm install first.
