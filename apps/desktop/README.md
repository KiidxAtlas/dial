# Dial Desktop

A native desktop interface for [Dial](https://github.com/KiidxAtlas/dial), built with
[Tauri 2](https://tauri.app) and [Vue 3](https://vuejs.org).

Dial Desktop starts private `dial rpc` child processes and talks to them over stdio through
[`dial-client`](https://github.com/KiidxAtlas/dial/tree/main/crates/dial-client), Dial's Rust client
for the versioned RPC protocol. It never links engine crates. The Terminal panel is separate:
it runs shells and CLI tasks in PTYs.

What changed in each release: [CHANGELOG](CHANGELOG.md). More documentation:
[sessions and the sidebar](docs/sessions.md), [Identities](docs/identities.md), [browser panel and agent tools](docs/browser-agent.md),
[App runtime packaging](docs/app-runtime-packaging.md),
[local inference on Windows](docs/windows-local-inference-smoke.md), and
[cross-platform compatibility matrix](docs/compatibility.md).

## Setup

Install Rust via rustup (the repository pins the version), Node.js 24 LTS, the pnpm version
pinned in the root `package.json`, and the [Tauri prerequisites](https://tauri.app/start/prerequisites/)
for your OS. On Windows, follow the [native checkout setup](../../docs/windows.md#run-an-unreleased-checkout).

From the repository root, `make gui` builds the checkout engine, installs locked JS dependencies
and launches Desktop with that engine. It opens the checkout as the workspace without replacing
your installed app or engine. For manual development commands below, run `pnpm install --frozen-lockfile`
from the repository root first, then `cd apps/desktop`.

**Computer use:** In a connected project, open **Settings → Computer & Chrome → Computer use**.
The switch updates the project’s integrations if it has its own list; otherwise it updates
the global preference. Desktop reloads the session after saving (after the current turn if
one is running). Enabling the tool does not grant OS permissions or approve input actions.
On macOS, a missing Screen Recording or Accessibility permission is listed there with the reason
Dial needs it and a button that opens the matching System Settings pane.

**Companion on macOS:** The widget stays put when you swipe between Spaces, floats over full-screen
apps, and is skipped by Command–` window cycling. Drag its top handle to move it; reopening keeps
that position when it still fits on the project display. The composer accepts input without raising
Dial's main window. Use **Open Companion chat in Dial** for the full conversation. The native
material follows Reduce Transparency, and folding respects Reduce Motion.

**Project memory:** Open **Settings → Memory** in a connected project to inspect remembered facts
and saved project understanding. Architecture and findings cite source paths and show whether the
saved observations are fresh, stale, or unchecked; freshness does not verify their conclusions.
Inspecting the saved report does not run a model or rebuild the source index.

## Run

During development (Vite hot reload for the UI, Rust rebuilt on change). Arguments for the app go
after `-- -- --`:

```sh
pnpm run dev -- -- -- ~/code/my-project                # use the configured engine
pnpm run dev -- -- -- --dial /path/to/dial ~/code/app   # a specific engine build
pnpm run dev -- -- -- ~/code/app -- --model local       # extra `dial rpc` flags after `--`
pnpm run dev -- -- -- --preview                         # design preview, no engine needed
pnpm run dev -- -- -- --preview=empty                   # the empty-session state
pnpm run dev -- -- -- --preview=question                # the session waiting on a question
```

Under `pnpm run dev` the app runs from `src-tauri/`, so pass the workspace explicitly.

For layout work there is also a browser preview: `npm run preview:ui` writes the design-preview
fixtures as JSON and serves the real UI with a stand-in backend at
`http://localhost:1420/` (or `/dev/ui-preview.html`). Ordinary browsers and the Browser panel
show fixture data, not the live session; the native app window still connects to the engine.
With Vite already running, `npm run preview:ui -- --fixtures` prepares the data without starting
another server. The preview takes `?state=demo|session|idle|approvals|long|offline|empty|question`,
`&theme=light|dark`, and `&check`, which outlines anything running past the edge of its pane
(`__uiCheck()` in the console returns the same list). It uses port 1420, so stop `npm run dev` first.

`?state=demo` (or the app's `--preview=demo`) is the catalog chat for targeted transcript changes:
every kind of row, tool outcome, check result, notice (including decision-model `Omni` lines),
end-of-turn review, diagram and interactive card. In the browser every disclosure starts open
(`&expand=0` keeps the normal folding), and `&prompts` adds the approval and question docks, which
cover much of the transcript. `&settled` drops the running turn to show what appears only once
idle, such as the move proposal and Regenerate. It is built in `src-tauri/src/preview/demo.rs`; add an example there
with each new kind of row, then rerun `npm run preview:ui -- --fixtures`.

`npm run test:ui` includes headless workspace scenarios against those fixtures. To isolate them
after generating fixtures, run `node --test scripts/workspace-ui.test.mjs`. Use `DIAL_UI_BROWSER=webkit`
for WebKit instead of Chromium. The scenarios save screenshots, layout rectangles and accessibility
snapshots under `.tmp/workspace-ui/<browser>/` and check keyboard actions and panel placement.

`npm run bench:ui` measures composer input and command palette opening over 1,000 fixture messages,
plus session switching, side panel opening, large command highlights, editor typing and worker updates in a fresh preview.
It discards a warm-up and writes 30 samples, median, p95 and maximum in milliseconds to `benchmark.json`
in that directory. The clock runs from input or a fixture update to the frame after the expected DOM state appears,
not from physical input to display. Compare runs on the same hardware and browser; this measures
the development web UI, not native startup or inference. A run fails if an action’s p95 exceeds its budget: 50 ms for
typing, 100 ms for the rest (`BUDGET_MS` in `workspace-ui.test.mjs`). Set `DIAL_UI_P95_MS` to use
one limit for every action instead. Linux CI runs this and the selected-contrast check in Chromium with a
looser 250 ms limit, because shared runners are slower; it catches large regressions, not small ones.

The native review smoke (`src-tauri/examples/review_smoke.rs`) times launch, from starting the app to a
usable message box, and fails above 1 second. `DIAL_LAUNCH_MS` changes the limit; CI allows 10 seconds.
It reports setup, webview creation through page load, and the remaining wait for a visible, editable
prompt separately. The limit applies to the full elapsed time, not to each stage.

`src/styleTokens.test.mjs` fails when a component adds a raw colour or font size instead of a token
from `styles.css`; `dev/audit/raw-styles.json` lists what is left and may only shrink.
It does the same for buttons, selects and checkboxes that skip the shared styles, listed in
`dev/audit/one-off-controls.json`.
`scripts/selected-contrast.test.mjs` checks that text on selected controls reaches 4.5:1 in every
colour theme, light and dark.

`npm run bench:transcript` exercises a 10,000-message history, streaming and selection, tool
receipts, search, rich answers, session switching, checkpoint navigation and approval focus in
the isolated UI preview. Set `DIAL_UI_BROWSER=webkit` to compare with Chromium on the same host.

For the [Desktop UI audit](docs/ui-audit/README.md), run `npm run audit:ui` to reconcile
the source inventory and index tests, then `npm run audit:visual` for fixture screenshots.

Release build and install (maintainer umbrella workspace only, not the repository root):

```sh
make gui
```

On macOS, `make gui` builds `Dial.app`, signs it, fails if `codesign` cannot verify it, and then
replaces `/Applications/Dial.app` (`APP_DIR=…` installs elsewhere). Quit and reopen Dial to use the
new build. To keep macOS permissions across local rebuilds, set up a login-keychain signing
identity once. From the `dial/` repository root, run:

```sh
/usr/bin/swift -suppress-warnings apps/desktop/scripts/setup-local-signing.swift
```

The script reuses `Dial Local Signing` if it already exists, otherwise it creates a self-signed
certificate and a private key in your login keychain. It sets trust for code signing only.
macOS may ask for your password to change trust or to unlock the keychain; enter it in the macOS
dialog, not in the terminal. Keep the same certificate and key: replacing them changes the
app's signing identity. Switching from ad-hoc signing can require granting permissions one last time.

`make gui` uses `Dial Local Signing` by default. Set `DIAL_LOCAL_SIGNING_IDENTITY` to use another
trusted identity (exact name or certificate fingerprint), or to `-` to request ad-hoc signing.
Explicit `APPLE_SIGNING_IDENTITY` or `APPLE_CERTIFICATE` and `APPLE_CERTIFICATE_PASSWORD` still take
precedence. If no valid local identity is found, the build warns and falls back to ad-hoc signing;
macOS may ask for permissions again after each rebuild. Self-signed and ad-hoc builds are not notarized.
Open the installed `.app`, not the bare executable, before granting permissions in
**System Settings → Privacy & Security**. This umbrella target is separate from the checkout's
`make gui`, which launches the development app directly without building an installer.

`DIAL_BIN` also selects the engine binary.
On macOS and Linux, automatic engine discovery skips files without an execute bit. Desktop stores private state only under an absolute per-user directory; empty or relative `XDG_CONFIG_HOME` (Linux) and `APPDATA` (Windows) fall back to the home directory, never the workspace.

In the model picker, open the settings (gear) of a downloaded chat model and choose an engine under **Runs with**, then click the model to load it. Dial remembers the choice for that model. MLX checkpoints keep MLX; GGUF options depend on the architecture in the file header. On Apple Silicon, for example, Qwen2 GGUF offers llama.cpp and Atomic Engine, while Inkling 2 GGUF offers only Atomic. **Automatic** restores format-based routing where supported. When no loader is known for this platform, the menu is hidden. The first Atomic selection offers to build the pinned Metal runtime privately (requires CMake and macOS developer tools). Dial starts and stops the server itself.

On Apple Silicon, the Model Library suggests **Inkling 2 Mini IQ2_M** for Atomic (about 9.17 GB including the DSpark draft). Intel Macs, Windows and Linux default to GGUF search and omit Apple-Silicon-only suggestions. Manual Hub browsing and cache management remain available on every platform.

Shortcuts: <kbd>Enter</kbd> sends, <kbd>Shift</kbd>+<kbd>Enter</kbd> adds a line,
<kbd>Esc</kbd> stops a running turn (an open menu closes first; Esc in the terminal or another
text field stays there), <kbd>⌘/Ctrl</kbd>+<kbd>N</kbd> starts a session,
<kbd>⌘/Ctrl</kbd>+<kbd>,</kbd> opens settings. On macOS the app's shortcuts use ⌘ only, so Ctrl
keys keep working in text fields and the terminal (except <kbd>Ctrl</kbd>+<kbd>`</kbd> and
<kbd>Ctrl</kbd>+<kbd>Tab</kbd>). The sidebar, the side panel and its tab are remembered across restarts.
In a window too narrow for the sidebar, the side panel and the conversation together, the sidebar
steps aside while the side panel is open; showing it again (<kbd>⌘/Ctrl</kbd>+<kbd>B</kbd>) closes the side panel.
Below 748 CSS pixels, the sidebar opens over the chat instead of squeezing it. Escape closes
the drawer first. Widening the window restores your previous sidebar preference.

Unfiled sessions waiting for a reply appear under **Needs you** in the sidebar, and running ones under **Working**.
Filed sessions keep their status indicator inside their folder. To browse local chat models that Dial already
detects on disk, open the composer’s model picker and choose **Local**. A model’s settings (gear) show
its source, folder and size under **Files**. Use **Get models…** to download a library model, or reload the list
after adding one outside Desktop. You can also confirm removal of an unused model from a supported store.

Desktop scans connected providers when it connects and about every five minutes while a project is open. Returning to Desktop or opening the model picker also checks for updates if the last scan was at least a minute ago. Sign-ins saved by the CLI are picked up from the same Dial home; you don’t need to run `/models` or change your current model.

If Desktop cannot load its initial state, **Reconnect** retries the UI connection without
resending a prompt. **Copy error** copies the diagnostic for troubleshooting.

Open **Settings › Providers** to sign in to a subscription or save a provider API key. Complete browser authorization if prompted; enter keys and codes in the Settings form, not in chat. Desktop refreshes the model picker after setup without switching your active model. If the engine is missing or too old to offer provider setup, install or update it in **Settings › Updates**.

After you sign in or save a key with a project open, **Use …** switches the chat to your default model, or to the provider’s only ready model; with several, **Choose a model** opens the picker filtered to that provider. After **Use this account**, **Reconnect now** moves the open chat to that account, waiting for a running turn to end. Other open chats keep the old account until they reconnect.

**Settings › Models & providers** lists connected providers first; **Manage** opens one provider’s controls. Below them is one searchable list of every other provider, each with only the ways it can be connected: **Sign in**, **Add key** or both. **Other ways to connect** holds local servers, custom endpoints and CLIs. **Look for servers** checks for Ollama and LM Studio at their usual addresses (or the ones set in the environment) and offers the models of a running one; neither needs a custom endpoint.

**Settings › Local models** recommends the largest suggested model that fits this computer’s memory. **Download & use** downloads it, installs its engine if needed (Dial asks first) and switches the open chat to it, even if you close Settings meanwhile. If you have moved to another chat, Dial leaves both chats’ models alone.

**Antigravity CLI** appears under **Other ways to connect**. Install Google’s `agy` CLI and run `agy` in a terminal to sign in; Dial does not manage that account. **Check CLI** checks whether the engine can list the CLI’s models and refreshes the model picker on success. This is separate from the removed Google Antigravity sign-in provider.

Choose **Remove key** to forget that endpoint’s saved API key on this computer across all projects. This does not sign you out of a subscription, change environment variables, or revoke the key at its issuer. Engines that can save keys but cannot remove them still offer **Add key** and **Replace key**. Desktop checks the engine’s `can_remove` capability rather than its version and never reads its credential store directly.

**Custom endpoints** (Settings › Providers) add an OpenAI-compatible or self-hosted server — Ollama, LM Studio, vLLM, OpenRouter or a company proxy — as `providers.<id>` for every project: an id (lowercase letters, digits and dashes, not an existing provider), a name, the base URL and the protocol (`chat-completions`, `responses`, `anthropic`, `gemini` or `ollama`). After you save a new remote endpoint, Dial asks for its API key and stores it on this computer; local servers are not asked. If you already keep the key in an environment variable, name it under **Advanced** (`api_key_env`) instead. Plain `http://` works for local and private-network hosts; other hosts need **Allow plain HTTP** (`allow_insecure`). You can add, edit, test and remove endpoints without opening a project; an older engine asks you to open one or update. **Test connection**, beside each signed-in account, saved key and custom endpoint, refreshes that provider (`list_models` with `provider` and `refresh: true`) and shows the result inline. Engines that report `checked.provider_status` show its state (connected with a model count, needs a key, could not connect, turned off); older engines show the number of models the provider listed, or "No models found". A successful test also refreshes the model picker.

## Updates

The app and the Dial engine update separately, and nothing installs until the user asks
(**Settings › Updates**, the banner under the top bar, or **Check for updates** in the palette).

- **The app** uses the Tauri updater: it polls
  `https://dial.rootatlas.dev/desktop-update/latest.json` and installs
  only bundles signed with the key in `src-tauri/tauri.release.conf.json` (`plugins.updater.pubkey`).
  Builds without that config (development, local `npm run build`) do not update themselves. On Linux only
  the AppImage self-updates; the `.deb` updates through its package manager.
  Before installing, Desktop waits for active sessions, asks before closing terminals, and
  asks you to stop App panel connections, background schedules, model downloads and host setup
  yourself rather than interrupting them.
- **The engine** is not bundled. Desktop checks the selected `dial` and uses its own updater
  for signed releases, Homebrew, Cargo or source checkouts. If the engine is missing, cannot run, or a
  newer release is available for an externally managed install, choose **Install Desktop copy**
  in Settings. This runs Dial's signed release installer in a separate Desktop folder without
  replacing the original engine. Desktop prefers that copy on future launches unless you set
  `--dial` or `DIAL_BIN`. The Desktop copy stays off your PATH unless you accept the offer to add a
  `dial` command after the install, or add it later in Settings → Health & setup.
  Running sessions can reconnect when idle to use the new engine.
- **CLI only**: people who do not want the app install the engine alone with the same one-line
  installer from <https://dial.rootatlas.dev/install?cli>.

## Releasing

Release the CLI's pinned Engine tag in `KiidxAtlas/dial` first (or keep `packaging/engine/VERSION`
pinned to an existing engine release for a Desktop-only update), then push `desktop-vX.Y.Z`
matching `package.json`, `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, and `Cargo.lock`.
`.github/workflows/desktop-release.yml` builds and signs all platform bundles, then publishes
the draft and its `latest.json` in `KiidxAtlas/dial`. Desktop tags never replace GitHub's
global latest (the CLI feed). The website chooses the highest stable, published Desktop version.

Keep the historical updater bridge public for copies installed before the move. New installs
and updates use the website’s `/desktop-update` feed, which reads only published `desktop-v*`
releases in the monorepo.

The release uses the engine version pinned in `packaging/engine/VERSION`. On each platform,
the build verifies the signature and checksum, then starts that exact sidecar in an isolated
project using Desktop's pinned RPC client. Missing protocol or Settings/model capabilities
stop the build before bundling. Older and custom engines still negotiate capabilities at runtime.

Before tagging, smoke-test the candidate from the app icon in a clean OS account, with no
`dial` or `hf` on PATH. Open a project, install the engine, connect a test provider or download
a local model, and send a prompt with a screenshot. Edit and resend that prompt; confirm the
image is still attached. Create and remove a read-only schedule. Using a signed update fixture,
interrupt a download, retry in Settings, and verify a running turn finishes before restart.
No step should require opening a shell or copying a command.

One-time repository setup:

| Kind | Name | Value |
| --- | --- | --- |
| Config | `plugins.updater.pubkey` in `src-tauri/tauri.release.conf.json` | public key from `npx tauri signer generate -w ~/.tauri/dial-desktop.key` (committed; it is public) |
| Secret | `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | that private key and its password |
| Secrets | `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | Developer ID Application certificate (base64 `.p12`) and notarization login; without them the macOS app is only ad-hoc signed and users must approve its first launch (right-click › Open, or System Settings › Privacy & Security) |
| Variable / secret | `DIAL_WEB_REFRESH_URL` / `DIAL_WEB_REFRESH_TOKEN` | `https://dial.rootatlas.dev/release/refresh` and the site's `NUXT_RELEASE_REFRESH_TOKEN` (optional) |

Keep the private key safe: losing it means installed apps can never verify another update.

Windows release signing uses Azure Artifact Signing (`rootatlas`, Public Trust profile
`dial-desktop`), independently of the Tauri updater key. Create a GitHub environment named
`windows-signing`, restrict deployments to release tags (`v*`), and configure reviewers.
In Entra ID, add a GitHub federated credential on the release app registration for this repo's
`windows-signing` environment; assign the app **Artifact Signing Certificate Profile Signer**
on the profile. Set environment variables `AZURE_CLIENT_ID`, `AZURE_TENANT_ID`,
`AZURE_SUBSCRIPTION_ID`, `AZURE_SIGNING_ENDPOINT` (the account's regional HTTPS endpoint),
and `AZURE_SIGNING_PUBLISHER` (the exact certificate common name). No client secret or PFX
is needed. The Tauri signing hook verifies the publisher and timestamp before packaging
continues. Local builds without the release config do not contact Azure.

## What it does today

- **Sessions sidebar**: the project's session history with search. Outside chat folders, sessions that
  need you come first, then working ones, pinned ones and the rest by age. A working or waiting row says so under its title.
  Click any session to open it, even while another one is working: the busy session keeps running
  in its own `dial rpc` process in the background (one engine per running session, as the protocol
  asks), and clicking it again brings it back. A pulsing dot marks running sessions, an amber dot
  one that waits for an approval or answer; you are told when a background session finishes. Hover
  an idle session and click × to move it to **Recently Deleted**. Choose **Undo** in the toast or
  select sessions and choose **Restore** in that project’s sidebar, even after restarting Desktop.
  Use **Select all** to manage the whole list. The list is local to this computer; only **Delete permanently** removes the selected transcripts, after confirmation. Moving
  the open session starts a fresh one. <kbd>⌘/Ctrl</kbd>-click picks several sessions and <kbd>Shift</kbd>-click a
  range; then delete them together from the bar above the list or with <kbd>Delete</kbd>
  (several at once can be undone the same way; <kbd>Esc</kbd> clears the
  pick, <kbd>⌘/Ctrl</kbd>+<kbd>A</kbd> picks every listed session). Filtering drops hidden rows from the pick.
  Right-click in the Sessions list and choose **New chat folder…**, or use the sidebar button. Drag chats onto a folder header or use **Move to chat folder…** from a chat's menu. Working and waiting chats can be filed without interrupting them. Removing a folder keeps the chats. Folder organization is local to Desktop on this computer.
  Use **Move to another project…** on an idle chat to choose a destination folder. Dial moves the chat history, not your working files. You can also ask Dial to move a chat; review and confirm the proposed destination before it moves.
  Type in the sidebar to filter session titles. Press <kbd>Enter</kbd> or choose **Search all messages**
  to search saved conversations in the project; the **Messages** chip returns to titles.
  **Show more matches** expands the results up to 1,000. Pick a hit to open its conversation:
  Desktop jumps to a unique matching message, lets you step through identical messages, or shows
  the saved snippet if there’s no exact match in the displayed history.
  The project button shows the installed Dial Desktop version beside its chevron.
  Opening another project switches this window to it. The previous project's sessions and terminals stay open; pick it from Recent to return. **Reconnect**
  resumes the foreground conversation without restarting other session engines or terminals.
  Closing or quitting a project window asks first if it has active sessions (including background ones),
  open terminals, App panel connections, a running scheduler, a model download or App host setup.
  The warning lists work in that window, not work in other project windows.
  On window close, **Run in Background** keeps the same Desktop process and permissions active
  when offered. Return via the Dock on macOS or restore the minimized window elsewhere. Pending
  decisions still require you. Ordinary Quit stops the chat; reopening a saved chat does not
  restart its commands.
  On macOS and Linux, start Desktop with `DIAL_DESKTOP_SESSION_DAEMON=1` to run the primary
  chat in a separate process. **Detach and Quit** is offered for one eligible active chat
  with no other work requiring confirmation. Consent applies only to that session and turn.
  The engine retains its permissions for up to
  24 hours after disconnection (including a crash). Reopen the same project with the same
  engine, launch options and Dial home to reconnect. Only one window can control it. Desktop
  tools are unavailable while detached; review outstanding decisions and check results before
  retrying interrupted actions. This does not survive reboot.
  Desktop remembers layout, dock, project-relative file and cited lines for up to 30 recent
  project/chat pairs on this device. At startup it also tries to restore your reading position
  if the request still matches. Selecting a chat explicitly takes you to its latest message.
  A newly restored Terminal opens on agent command history, not a replayed shell. Historical
  previews do not automatically navigate. In Browser, **Save open tabs for this chat…** lets
  you review addresses; **Reopen saved tabs** asks again before loading them. Editor drafts
  are saved separately in local app storage by project and file, not encrypted separately.
  Drafts follow files when you rename their folder in Desktop. Edits are checkpointed in
  batches, so a crash can lose the latest keystrokes. If the file changed, recovered text
  stays read-only. Desktop does not write the draft to your project until you save it.
  On macOS and Linux, **Persistent shell** starts or reconnects to one shell per project.
  It survives quitting Desktop and retains up to 256 KiB of plain-text scrollback in memory.
  Reconnecting does not replay terminal escape sequences. Close its tab
  and confirm, or type `exit`, to end it. Windows keeps ordinary window-owned shells.
- **Types**: things you keep, each turned by Dial into its own small web app (a cookbook for
  recipes, a reading tracker, a collection). Click **Save** under a reply or describe a **New type**.
  Dial builds a searchable collection with add, edit and remove controls from the fields alone.
  Trackers add completion and progress; cookbooks add ingredient checklists and numbered steps.
  For custom experiences like a live weather app or game, Dial can still write `app.html`.
  Both run in the same sandboxed `dialtype:` frame with the `window.dial` runtime, which gives the
  page Dial's current colours and fonts as `--dial-*` CSS variables. See
  `src-tauri/src/types/guide.md` for examples and custom HTML bindings.
- **Session actions**: right-click a session, use its `…` button, or click the title in the top
  bar to rename (also double-click or <kbd>F2</kbd>), pin to the top, duplicate (a forked copy),
  copy the conversation as Markdown, export it to a Markdown file in the project, undo the last
  turn (its file changes are restored after a confirmation), or delete. Several picked sessions
  can be pinned or deleted together from the same menu.
  Renaming a chat from the sidebar opens it and loads its conversation before saving the new name.
  In a menu prompt such as **Set a goal**, Tab and Shift+Tab cycle through enabled controls.
  Escape cancels and returns focus to the trigger.
- **Welcome**: without a project, Dial checks its engine and then leads to opening a folder. **Try a
  sample project** creates a small project with one failing test in `~/dial-sample`; it reuses an
  earlier sample and never overwrites another folder.
- **Menu bar** (macOS): File, Edit, View, Window and Help list the common palette actions with
  their shortcuts. An open dialog keeps the window until you close it.
- **Menu bar icon** (macOS) and **notification area icon** (Windows): open Dial, start a chat, open
  Settings or quit. Several project windows share one icon. Linux has no icon.
- **`dial://` links**: `dial://open?path=/full/path` opens a project folder and
  `dial://prompt?text=Fix%20the%20tests` adds text to your message. Dial shows the folder or text and
  asks first, and a link never sends a message. Network folders and text with hidden characters are
  refused. On Windows and Linux each link opens a new Dial window. Links work in installed copies
  only; on Linux, use the install script so the link type is registered.
- **Command palette** (<kbd>⌘/Ctrl</kbd>+<kbd>K</kbd>): every action above plus switching
  sessions, the model, the theme, zoom and panels, by typing. <kbd>⌘/Ctrl</kbd>+<kbd>/</kbd> lists
  every keyboard shortcut. <kbd>⌘/Ctrl</kbd>+<kbd>B</kbd> hides the sidebar,
  <kbd>⌥⌘I</kbd> toggles the side panel, <kbd>⇧⌘B</kbd> the browser, <kbd>⇧⌘E</kbd> the files,
  <kbd>Ctrl</kbd>+<kbd>`</kbd> the terminal, <kbd>⌘+</kbd>/<kbd>⌘−</kbd>/<kbd>⌘0</kbd> zoom.
  Search for a **Task recipe** by name (for example, **Review my changes** or **Fix a failing
  test**) to add an editable prompt to the current draft. A new session offers them under the
  prompt box, ordered for the project (reviewing uncommitted changes first when there are some),
  next to **Continue** for the latest session. They preserve existing draft content and attachments and never send on their own.
- **File attachments:** paste copied files into the composer, drop them onto the chat, or use **Attach files**. A prompt can carry up to 10 files, 64 MiB each, including PDFs and files without an extension. On send, documents are copied into a new `.dial-attachments-*` directory in the open project. It contains its own Git ignore rule. Dial can read these copies with its normal tools; what it can extract depends on the file format and installed readers. Keep the directory for follow-ups or delete it when it is no longer needed.
- **Appearance** (Settings → Appearance): light, dark or the system's theme, and the zoom level.
  Saved on this computer. A pane over background artwork keeps the dark palette so text stays
  readable on the art.
- **Settings** (button at the bottom of the sidebar, or <kbd>⌘/Ctrl</kbd>+<kbd>,</kbd>): every
  engine setting from Dial's own settings reference (`settings_schema`), grouped in its tabs and
  sections, with search, a "changed" filter, the default beside each value and a per-setting reset.
  Each setting gets a fitting control: switch, menu, number (with bounds and "Auto"), text with
  suggestions, or a structured editor for lists and nested groups. Add and remove fields, choose a value type, then Save or Cancel without editing JSON. Save to every project or to this one (the
  Home's quick settings use the same choice); a value saved for the project overrides the
  everywhere value. A change is written with `set_setting` and applied to the running session
  (`apply_settings`) at once, or when the running turn ends. Each row briefly says **Saved**,
  **Applies after this turn** or **Restart needed**, and a failed save names the setting. Settings
  marked "Restart" take effect once the engine restarts: a banner offers **Restart engine now**
  (during a turn it waits for the turn to end; click again to cancel). The changed list has **Reset all shown**, which asks first.
  Credentials are never shown here; their rows link to **Settings › Providers**. **Web search**
  shows which services searches use and saves their keys.
  The engine's **Memory** and **Connections** settings are on the **Memory** and **Hooks & SSH**
  pages; **Learning** and experimental settings are under **Advanced**.
  Screen, sound and microphone recording are on **Privacy**. A search result opens its exact row. **Home** shows
  whether a model, connectors, skills and web search are set up, with a button for each, then what
  needs a look (an update, a stopped engine), the quick settings, versions and changed settings.
  The menu puts setup first and keeps expert pages in a folded **Advanced** group.
  With an engine whose `get_settings` reports each value's `scope`, rows carry a **This project**
  or **Everywhere** badge for the layer that saved them, and a project value says "Overridden by
  this project" while the page saves Everywhere. Resets then remove the value from the layer that
  set it, the Home's quick settings keep editing a project value in the project, the
  "changed" count's tooltip splits project and everywhere changes, and a **this project** filter
  lists only project values. Older engines omit `scope`: no badges or project filter, and saves
  and resets use the chosen scope as before.
  In **Advanced → Storage & processes → Import & export**, export saved engine settings as JSON, optionally including
  this project’s values. Import previews changes before you choose **Everywhere** or **This project**
  and apply them. Credential fields and redacted values are filtered; review the file before sharing it.
  The file names connected accounts, without credentials, so import can list the ones to connect again.
  Import also marks program paths that do not exist on this computer.
- **Companion** (Settings → Companion, with a project open): set the conversation and work model
  roles, adjust talk-over and live voice instructions, or open the project's Companion Memory tab.
  Unassigned Companion models use the main model. See [model routing](../../docs/model-routing.md#companion-conversation-and-workers)
  and [live voice](../../docs/voice.md#live-voice).
- **Sidebar sections**: use **Show … in sidebar** under **Settings → Companion**, **Types**, or
  **Identities** to show or hide each section independently. Your choices apply to every project
  on this computer and don’t disable features or change saved data.
- **Types model**: in **Settings → Types**, choose the model for new Type chats on this computer.
  Select **Main model (fallback)** to use the normal chat default. This doesn’t change existing
  Type chats or ordinary chats.
- **Shell environment** (Settings → Health & setup, macOS and Linux): Desktop reads PATH and API keys
  from your shell profile when it opens. After editing the profile, choose **Reload**. The current
  chat's engine restarts, after its turn if one is running; other open chats keep the old values until
  they restart. Dial lists the names that changed, never their values. Variables Desktop was started
  with keep their values, and ones you removed from the profile stay until you reopen Desktop. On
  Windows, reopen Desktop after changing environment variables.
- **Updates and diagnostics** (Settings → Updates): the engine binary in use and how it was
  chosen (`--dial`, `DIAL_BIN`, the Desktop copy, PATH or a usual install folder), plus startup
  problems that would otherwise only reach a terminal (the login shell's environment could not be
  imported, the agent's browser tools are off), with **Copy diagnostics** for bug reports. With a
  project open it adds the engine's redacted report (`/debug report`); home folder names are hidden.
  **Runtime updates** checks the local runtimes and tools the engine installed. **Update** or
  **Update all** first shows the engine's exact plan (commands and destination); nothing is
  installed until you choose **Confirm and update**, once for the plans shown. Leaving Settings
  does not stop the updates. If you change conversations or the engine becomes busy or disconnects,
  an install already sent can finish and the rest pause. Return to that conversation and choose
  **Resume updates** when the engine is connected and idle. Dial rechecks the remaining plans;
  changed plans (or plans rechecked after an engine restart) need fresh confirmation. The page shows
  what completed and offers **Restart engine** to use the new versions.
  An engine that predates runtime updates asks you to update the engine first.
- **Routines** (Settings → Routines, or `/schedule`): prompts that run at set times, on a timer or
  when files change, in one list. Desktop runs `dial schedule run` for the open project as a background process, without
  a terminal: the page has one switch for all routines, one for each, **Show log** (the last 200 lines)
  and, while routines are on, when each is next due. It restarts with backoff (2s doubling to
  2 min) if the scheduler exits, gives up after six quick exits in a row, and stops when the
  project closes or the app quits. Turning routines on also
  starts them whenever the project opens; saving the first one asks once. The engine allows one
  scheduler per project, so a scheduler already running elsewhere (a Terminal tab, another window
  or a shell) is shown as such and not duplicated. **Open in Terminal instead** keeps the old
  Terminal-tab runner, which ends with its tab.
- **Local models** (Settings, or **Get models…** in the model picker): the Language models tab lists the models in your Hugging Face cache (honoring `HF_HUB_CACHE` and `HF_HOME`). **Browse Hugging Face** lists MLX or GGUF models, most downloaded first; search by name, switch the format, or sort by trending, likes or last update. **Download** gets the whole MLX model, or for GGUF the largest single-file quantization that fits your RAM comfortably (the smallest when none does); open **Quants** or **Files** to choose another file. Downloads ask for confirmation. If the Hugging Face helper is missing, Desktop asks before installing it and a private Python runtime in app data, then resumes the selected download. Rows say **Downloaded** when the files are already in your cache. Downloading a language model does not change your session model.
  Cached files and platform-filtered suggestions come from local data. The Language models tab also searches Hugging Face as soon as it opens, then looks up the size of each result. Without a connection or the helper it shows the search error and **Set up model downloads**. A size that could not be loaded says so on its row and is looked up again by the next search, or when you open **Files**. **Choose an on-device model for this session…** opens the composer’s on-device filter without changing your selection.
  Use an absolute path when overriding the cache. Desktop and the engine skip relative overrides (their working directories differ) and use the first absolute location from `HF_HUB_CACHE`, the legacy `HUGGINGFACE_HUB_CACHE`, `HF_HOME/hub`, or the normal user cache.
  **Image, Embedding, and Decision models** show choices that are ready or can be checked on a discovered route. Selecting a model runs any required check before assignment; a check may start a local runtime or use provider credits. Models requiring manual configuration are not offered here. **Roles & presets** still shows role diagnostics. Changing a role doesn't change your conversation model.
  **Download & use** can start a suggested model download while a chat is working. For image checkpoints, Dial waits until that chat is idle before setting up stable-diffusion.cpp, checking the generator, and assigning it. Dial asks separately before installing the runtime, and automatic installation depends on the platform. If you leave the view before setup finishes, the download stays in your cache; choose **Set up & use cached model** to continue. For suggested Ollama embedders, Dial starts or installs local Ollama if needed, downloads the model, and saves the global embedding default for code search and semantic memory. Running chats aren't interrupted; project overrides still take precedence. **Refresh** rescans configured providers.
  A missing cache is normal on first use. If Desktop cannot open the configured cache, it shows an error and **Retry cache scan** rather than reporting that nothing is downloaded.
  If a managed model fails to load, the composer keeps the engine’s diagnostic with **Retry load** and **Choose another model**. Retrying targets that session and file; it does not resend a prompt.
  During a download, the library shows the progress the helper reports: bytes received or processed, a percentage, or files ready. Before the first measurement it shows a waiting message rather than estimating progress from elapsed time.
  Under **Downloaded**, **Remove file** removes one listed GGUF from one revision. Other files,
  revisions and shared blobs stay in place, so it may not free disk space. **Delete entire repo**
  removes all locally cached files and revisions for that repository. Both actions ask first.
  Selecting a downloaded chat model in the composer starts loading it with a compatible Dial engine. During a turn, a new selection waits until the turn ends. The chat shows loading, prompt processing and generation when the engine reports them; engines without eager loading keep their first-prompt behavior. For Windows GGUF runtime prerequisites and a cold-start check, see [local inference on Windows](docs/windows-local-inference-smoke.md).
- **Backgrounds** (Settings → Appearance): no artwork is shown by default. Choose still or
  animated artwork, or your own image. Over a background the composer and cards turn to frosted glass.
  Choose whether it shows behind every session or only a new one (the default), how much a conversation
  dims it, and whether animated ones move. In a conversation, a soft column in the page colour sits
  behind the text, so the artwork stays clearest at the sides.
  They hold still when the system asks to reduce motion. Saved on this computer, for every project.
  Dial Live is the website's faceplate in your theme, and it follows the session: the tuning band
  slides to what Dial is doing (thinking, reading, editing, running, browsing, answering, or waiting
  for you), the trace at the bottom changes with it and crackles when a call starts, a pulse runs
  along it when a turn finishes, and the needle turns red when a turn fails. The plate shows the
  turn's time and calls. With motion off it shows the current station without moving.
  Flowline Library draws a full wall of books in colored curves. A page turns, and two stacks
  reshape into a vase and a clock before settling back into books.
  Orbital Earth labels real spacecraft using representative orbital heights and inclinations from the
  [ILRS mission catalog](https://ilrs.gsfc.nasa.gov/missions/satellite_missions/index.html); positions are illustrative, not live.
- **Conversation**: prompts, streamed answers with Markdown and syntax-highlighted code blocks
  (with copy buttons), collapsible reasoning, and compact tool-call rows. When the model provides
  reasoning text, it stays visible through tool calls and the final answer. Turn off **Show reasoning**
  in Settings to fold it to one line, or click a **Thought** heading to fold just that entry. The calls between two
  answers fold into one summary line, together with the coordination messages and status lines
  that arrive among them; open the line to list them (⌥-click opens or closes every line). Alerts
  and context dividers always stay in view. Expand a row to see its
  arguments, live output, result and changed files. Images an `image_gen` call writes always show
  inline under its row, including in resumed sessions; click one to show it in its folder. Text is
  selectable; links open in the browser, and links to project files open in the Files panel.
  Images an answer cannot load (remote addresses, unsupported formats) show as a link or label.
  Replies can mix headings, bullet lists, comparison tables, images, and diagrams. Choose **Explain
  with a diagram** in a new chat and add a topic, or ask for a flowchart in a `mermaid` code block.
  While Dial draws a diagram, its code stays hidden. Click the diagram to enlarge it or expand
  its source to copy the text. If the preview fails, the source opens automatically.
  Mermaid `xychart-beta` blocks render as bar and line charts in the same colours.
  Three more Mermaid formats include **View data** for a keyboard-accessible table:
  `timeline` (one `period : event` per line, no sections), `mindmap` (one root with
  space-indented plain labels, up to six levels below it), and `pie` (up to eight
  unique `"label" : value` lines, nonnegative numbers with a positive total).
  Keep timelines and maps to 40 entries. Unsupported input can be read as source.
  For schedules (`gantt`), branches (`gitGraph`), two-axis comparisons (`quadrantChart`),
  weighted flows (`sankey-beta`) and nested sizes (`treemap-beta`), Desktop loads Mermaid
  on demand. Use plain diagram syntax (up to 150 lines, no directives, links or markup).
  Choose **Make it interactive** for an inline card. A `dial-app` code block holds JSON with a
  `title`, an optional `kind`, and optional `followUps` (`[{"label":"Go deeper","ask":"…"}]`).
  Text fields are Markdown, so cards can include code, tables, and diagrams. Kinds:
  - `surface`: `version: 1`, `layout: "stack"` (default) or `"grid"`, and `blocks` with one to six
    titled cards. Each block specifies `kind`: `screens`, `guide`, `compare`, `calculator`, `explore`,
    or `markdown` with `text`. For example, `{"kind":"surface","version":1,"title":"Plan","blocks":[{"kind":"markdown","title":"Scope","text":"Local changes only"}]}`.
    Nested surfaces, HTML demos inside a surface, invalid blocks and unknown versions fall back
    to source for the entire surface. Follow-ups populate a draft, not a sent message.
  - `screens` (the default): branching screens, each with a unique `id`, `text`, and `choices` that
    open another screen (`{"label":"Try again","to":"start"}`) or offer a prompt (`{"label":"…","ask":"…"}`).
  - `guide`: `steps` with a `title`, `text`, and optional `checklist`. Checkmarks are local to that
    card in that conversation, not shared between identical lists in other projects or answers.
  - `compare`: two to eight `tabs`, each with a `label` and `text`.
  - `calculator`: `inputs` (`slider`, `number`, `select`, or `toggle`, each with an `id`) and `outputs`
    with a `formula` such as `round(params * bits / 8, 1)`. Formulas are plain arithmetic with
    comparisons, `a ? b : c`, and functions like `min`, `max`, `round`, and `sqrt`; an output with an
    `id` can be used by later outputs.
  - `explore`: a Mermaid `diagram` plus `nodes` keyed by node id, each with `text` and an optional
    `ask`; click a node to read about it. Flowchart and state diagram nodes and flowchart subgraphs
    are clickable; give each one an entry.

  Cards are declarative: nothing in them runs as code, and a prompt button only adds text to the
  prompt box. It never sends. You don't have to ask for them: each engine the app starts is told
  (with `--append-system-prompt`) to add a diagram or card when one explains better than prose.
  Local models on the lean profile get a short diagram-only version instead.
  That guidance is about 450 tokens per request (about 150 with diagrams alone), cached by providers with the rest of the
  system prompt. Settings → Appearance → In answers turns either kind off: the model is no longer
  asked for them, existing blocks show as plain code, and their starter prompts are hidden. The
  change restarts an idle session into itself; a running turn finishes first. Engines older than
  the flag start without the guidance, so cards and diagrams then appear only when asked for.
  Tab to a message’s actions or point at it to reveal them. The last prompt’s and answer’s
  actions stay visible. **Quote prompt** appends the text to your draft without sending it.
  The last prompt also
  offers undo, and edit (undo, then restore the draft). Editing the most recent local submission
  restores its attachments when Desktop can identify the original row. For replayed image turns,
  Desktop warns before a text-only edit so you can cancel without losing the turn. Earlier prompts
  offer **Edit from here**: the conversation before that prompt is copied into a new session (the
  original and the working files stay as they are) with the prompt in its box to change and send.
  The latest completed answer offers **Regenerate**, which undoes that turn (files included, after a
  confirmation) and sends the same prompt again. If its images are no longer available, use **Edit**
  to reattach them. If the resend isn’t confirmed, check the transcript before sending the restored
  draft. Discarded attempts can still be inspected and copied, but never offer Regenerate or
  carry the final answer’s statistics. A failed turn offers Retry, and every error has **Copy error**.
  Tool runs distinguish tool errors, command failures, and check results without opening the logs.
  A confirmed pass on an exact rerun is shown in the transcript; expand the run to see the original
  attempts and their output.
  Scrolling up or selecting text pauses automatic following. Use the jump button to follow live
  output again. Returning to a
  session restores where you were reading. In long conversations, the app can skip drawing older
  offscreen entries until they approach the view.
  If the engine stops or fails to start, a banner above the conversation shows why, with
  **Reconnect** and **Copy error** (the sidebar footer only shows a short status). When the engine
  of a connected session stops unexpectedly, the banner counts down and reconnects once on its own
  after 3 seconds (**Cancel** stops it); it does not for a missing or incompatible engine, and the
  app still refuses while work would be lost, saying why.
  Screen readers hear when a turn starts, waits for an approval or answer, and finishes, through a
  polite live region; streamed text is not read out.
  Use the search button or <kbd>⌘/Ctrl</kbd>+<kbd>F</kbd> to find text in the open conversation,
  including reasoning and tool input or output. <kbd>Enter</kbd> and <kbd>Shift</kbd>+<kbd>Enter</kbd>
  step through individual occurrences, even within the same message.
  Click the context meter by the send button (a small bar with the share of the window in use) to view context usage, set the current model’s token limit, or change the local-model default for this project. The local default is also in **Settings → Home → Local model context window**, where you can save it for every project instead. Choose **Auto** to follow the model or server capacity. To summarize history without changing the limit, choose **Compact conversation** or type `/compact`.
  In **Settings → Home → Default reasoning level**, choose a level for new sessions or restore the inherited default. The choices come from the saved default model, even if this chat uses a different one. The composer’s reasoning controls still change only this session.
- **Composer**: unsent text, images and your choice of whether to process attached audio or video
  are saved locally per project and session across restarts. Answers to pending questions are
  separate: they stay in memory only for recent chats, not across restarts.
  Enter clears the composer immediately and shows “Sending…” while it waits. If Dial rejects a submission or disconnects before confirming it, the draft remains
  available and is never resent automatically. Check the transcript before retrying an unconfirmed
  send. While Dial works, Enter adds text as a note to the running turn; if the draft includes
  files, Enter queues it instead. <kbd>↑</kbd> in an empty box recalls the last prompt.
  **Queue for next turn** (⌘/Ctrl+Enter) saves a follow-up without interrupting the current turn.
  The sidebar marks sessions with saved follow-ups **Queued**. You can remove an item or move it
  into an empty composer to edit it. Queues stay with their project and session; switching away,
  restarting Desktop, stopping a turn or a failed turn pauses automatic sending. Check the
  transcript after an interrupted send. **Send now** adds a text-only item to the running turn; if the turn cannot take it, it stays queued.
  **Send next** sends one item from the paused queue;
  **Resume queue** lets Desktop send the rest automatically as turns finish.
  Open **Session modes** from the model picker or with `/mode` to change options such as
  **Read-only tools** and **Offer skills**; permission settings stay beside the picker.
  Type `@` and part of a filename to insert its project-relative path. Use ↑/↓ to select a match
  and Tab or Enter to insert it. Slash commands include `/model`, `/think`, `/mode`, `/fork`,
  `/retry`, `/new`, `/clear`, `/compact`, `/undo`, `/open`, and the task recipes (e.g. `/fix-test`).
  Choose a task recipe from the slash menu or command palette even while Dial is working. It puts
  editable text in the draft without sending it, queuing it, or adding a note to the running turn.
  Use `/review files` to open Changes or inspect a recorded turn and path. `/undo files` explains
  how to restore files without rewinding the conversation. Use `/goal guided <idea>` to shape
  an ongoing goal in chat or `/goal contract <task>` to agree on deliverables and verification.
- **Approvals**: allow once, always, for the project, or deny, right above the composer.
  Press <kbd>Enter</kbd> with **Allow once** focused to approve a single request. Holding the
  key does not authorize successive requests. <kbd>⌘⌫</kbd>
  (<kbd>Ctrl</kbd>+<kbd>Backspace</kbd> on Windows and Linux) denies it unless you are typing in a
  field. With several requests waiting, **Allow all N once** allows each of them once.
  With a Type open, a chip by the model picker shows **Sending to** that Type when its own
  conversation is not the one on screen.
- **Questions**: when the agent asks (`ask`), its questions appear above the composer with their
  options (single or multiple choice, the suggested one preselected) and a free-text answer.
  Use the arrow keys to move between single-choice options.
  Answer or skip from the app; the engine is started as an interactive client for this.
- **In-app notifications**: hover or focus a notification to pause its timer, even if the same
  message arrives again. Scroll a long message to read the rest.
  The command and file palettes, keyboard shortcuts and confirmations pause notifications
  until dismissed. Switching chats or projects closes open menus and palettes.
- **Desktop notifications**: opt in under Settings → Notifications to receive alerts while Dial is in the
  background. Choose **Approval requests**, **Questions** and **Finished turns** separately.
  Click an alert to return to its session while Dial is running.
  Alerts do not show prompts, session names, or project names. macOS uses the installed
  app bundle; Linux needs a notification daemon with action support for click-through.
  While they are off, Desktop offers them once: after a turn has run for a minute, or when you
  return to a request that arrived while the window was in the background.
- **Images**: paste a screenshot, drop a PNG, JPEG, GIF or WebP, or pick it with **Attach files**. Dial sends the image shown in the draft to a vision-capable model; you don’t need to provide a path or ask it to open a file. If the selected model is text-only, choose a vision-capable model or remove the image before sending. On macOS, the attach menu also offers native clipboard image paste and can convert TIFF screenshots to PNG. Relative Markdown image links in replies preview supported images inside the open project.
  In the image viewer, choose **Actual size** to inspect the original pixels, **Fit image** to see
  the whole image again, or **Save image as…** to save a copy. Escape returns to the chat.
- **Companion**: turn on **Companion** in the project header and drag the handle to move its floating window. Send a message without switching the active chat; completed replies expand in the widget. The **Companion chat** row under Sessions opens the same saved conversation for this project, even after restarting Desktop. Placement and always-on-top behavior can vary by compositor, and the widget may not appear over exclusive full-screen or protected windows. Turning Companion off, switching projects, or closing Dial dismisses the widget without clearing the chat.
  Click the model chip to open the same searchable model list as the chat composer, with provider and **On-device** filters. A model picked here applies only to the Companion conversation.
  On macOS, **Attach a screenshot** offers a region, a window, or the main display. Dial only requests screen access after you choose a mode; the screenshot stays in the draft until you send it, remove it, or dismiss the companion. **Voice mode** is hands-free: click the mic once to start and again to stop. The orange mic stays on between turns. With **Speak replies** off, answers appear silently in the widget; with it on, Dial reads them using its configured voice runtime and then listens again. Dictation must be enabled in **Settings → Voice**, with a working recognition backend and microphone permission. Opening Companion greets you without starting the microphone or making a model request. Computer use is configured separately under **Settings → Integrations** and remains subject to action approvals.
  With an updated engine, Companion carries forward decisions and work from its saved conversation and can use the configured project memory backend. Type a reply to a single answerable question, or choose **Answer in Dial** for a question that needs the full form.
  At the top of **Companion chat**, open **Memory**, **Research**, or **Working on**. Select the same pill again or press <kbd>Esc</kbd> to close it; arrow keys move between pills. Each panel is a list with one row per item: its title, a one-line detail, a state chip, and how long ago it changed (hover the time for the full date). Long titles are shortened; hover them to read the whole text.
  - **Memory**: proposals waiting for you appear first, then notes, open leads, and recent history. Search everything or filter notes by kind; add, edit, or forget a note. Dismiss a lead or queue it as read-only research. Accept or decline a proposal in chat; normal tool approvals still apply.
  - **Research**: enter a topic (or leave it blank for a project and memory review), remove queued work, stop a running task, or pause new background work. Open a finished report in place, delete it, or use **Add to draft** to append it without sending it.
    If the engine refuses or fails a research turn, open its failed report for the reason.
  - **Working on**: the pill counts the sessions in **Needs you** and **Running & queued**, not finished or interrupted sessions. Sessions waiting on your approval or answer appear first and highlight the count; **Recent** lists the latest finished, failed, or interrupted sessions by goal, with older ones behind **Show older**. Open a session to respond, stop active work, or remove a finished entry without deleting its conversation.
    Companion can queue up to four independent jobs in one handoff. If a handoff is invalid (for example, it mixes research and delegated jobs), chat explains why no work was queued. If it exceeds the limit, chat says how many extra jobs were skipped.
    When a delegation finishes, fails, is cancelled, or goes 3 minutes without activity, Companion gives a brief status update in its saved chat. Any engine message from the job's session or any write to its session journal counts as activity, and a job reported idle that becomes active again returns to running. Each update and each row of the board's **Working on** list carries facts the app measured for that job: how long ago it was last active, its current step or tool when known, and its journal's line count. Companion is asked to report only these facts and to say “unknown” for any that are missing. It waits until the current Companion turn and its tools finish, combines changes that are waiting together, and skips changes already reported. Time spent waiting for approval or an answer does not count toward a stall. With live voice and **Speak replies** on, the update is read aloud only if the microphone is free; otherwise it stays in chat. Older engines show the status without starting another turn.
    If a handoff can't be saved, or Companion sees neither a first-turn acknowledgment nor work from the delegated session within about 10 seconds, it reports that the job never started. It does not resend the prompt automatically.
    A delegated session can still start work if its optional title could not be saved.
  The compact widget still has **Research project or topic** and the five latest **Research results**; open the full Companion chat for the management panels.
- **Side panel** (drag its left edge to resize; the width is remembered per kind of panel):
  - **Plan** and **Changes** are always visible as tabs. **Files**, **Terminal** and **Browser** are icons beside them. **More panels** has **Work**, **Peers**, **App** and **Boards**. **Work** shows what Dial is doing in this chat, as **Activity** or **Workers**.
  - **Dock** keeps Files, Browser, Workers or Terminal below the selected panel. Select the
    docked panel to give it the full height. **Undock** returns to one panel. Docking another
    replaces the lower panel, not the work behind it.
  - **Work → Activity → Outcome** shows the last recorded turn status and verification counts, separately from the in-progress indicator for the current turn. A completed turn can have no recorded checks.
  - **Work → Activity → Session behavior** shows the longest visible reasoning span (updated live) and cumulative rates for read imbalance, unchanged repeats, and estimated wandering. Expand **Observed details** for totals and recent examples. Use the sliders to set this chat’s automatic review thresholds (a change made during a turn applies when it ends); **Off** disables that signal. During a turn, **Nudge** sends that category’s guidance through steering without waiting for its threshold. Automatic reviews use recent calls or the current reasoning span, not the lifetime scores. An eligible reasoning-only inference can restart once per turn with a transient review, without discarding completed work. Routes that require exact replay of signed thinking still show the chart but do not receive the automatic note.
  - **Boards** (More panels → Boards, or search for **Open Boards**): every serial device on this computer, listed by name with Dial’s best guess at what it is (Arduino, ESP32, RP2040, Flipper Zero, common USB-to-UART bridges and debug probes), its maker, USB ID, serial number and port, plus a hint on how to talk to it. Plugged-in boards stay listed at the top. Each is one line: click it to switch to it. The selected one says what it is doing and has one button for the next useful step (**Connect**, **Upload**, **Fix this crash**, or **Disconnect**) and a **…** menu with the rest. The panel selects the only board, the one you chose last, or one you just plugged in, but never switches away from a board that is still plugged in. Choosing a board brings its usual baud rate and line ending. The rest belongs to three tabs: **Board**, **Console** and **Code**. **Board** opens first with a drawing of the board, then its project or latest output. With no board plugged in, **Look up a board** shows any board’s pins. If Dial cannot tell which board it is, click one of the likely ones, choose another, or use **Ask Dial to identify it**; **Board type** in the **…** menu overrides the guess and is remembered per device. A name that comes from firmware rather than hardware is marked as such: a Tiny 2040 running Pico firmware calls itself a Pico, so the panel offers both. The type comes from the USB details, or from the chip an ESP32 boot log names once connected. Pins stay up while a board is unplugged for wiring. The drawing shows each pin’s functions beside it, in the board’s real order for 26 boards: common ESP32, S2, S3, C3, C6 and H2 boards, ESP32-CAM, NodeMCU, D1 mini, Seeed XIAO, Raspberry Pi Pico, Pimoroni Tiny 2040, Arduino Uno, Nano, Nano ESP32 and Mega 2560 (without its double row), STM32 Blue Pill and Black Pill, and the Flipper Zero header. Other boards are listed by name; when only the chip is known, the panel offers the drawn boards that carry it. Pins are coloured by power, ground, free, use-with-care and taken-by-the-board. Clicking a pin lists what it can do and its catches (strapping, flash, USB and input-only pins), and on a Flipper reads or sets it from the console. **Show** switches the drawing to the wiring for an LED, a button, an analog sensor, I²C and UART, or for one of 39 parts (OLED, LCD, colour and e-paper displays, sensors, controls, motors, sound, storage and radios) drawn beside the board and wired to its own pins. It lists only parts the board has pins for, and marks a resistor divider or level shifter where a signal’s voltage differs. Dial cannot detect what is connected, and modules differ in pin order, so match the printed names. There is **Try it** where the console can do it, and **Ask Dial to write it** with the wiring included. Non-USB ports (Bluetooth, built-in) are listed after USB devices. **Connect** opens the port: the latest readings or lines appear under the drawing, and the **Console** tab has the live two-way console and the baud rate. Click the console and type, and every key goes to the device, so REPLs and firmware shells work as in a terminal. In the **…** menu, **Reset board** pulses the reset lines, **Signal lines** sets DTR and RTS or sends a break, and other items show output as hex, line times or what you send. The line under the console sends text with a chosen line ending or raw hex bytes. Repeated numeric `name=value` readings are charted live above the console with their latest value, and **Ask Dial** quotes the selection or the latest output. Changing the baud rate or **Port settings** (in the **…** menu: data bits, parity, stop bits, flow control) reopens the console, and a device that is unplugged or re-enumerates gets its console back when it returns. Opening a port can reset some boards. Known boards add one-click commands above the console (for example the Flipper’s `device_info` or a Pico’s Ctrl-C). Under **Capture and compare output** in the **Console** tab, without connecting, **Capture 5 seconds** listens for up to five seconds or 8 KiB without sending anything, and **Send** sends one line first. **Pin as baseline**, reproduce a problem, then capture again on the same port and baud rate to compare the first differing text line and overlay up to three shared numeric signals by sample number, not elapsed time. Baselines stay in memory. **Add comparison to chat draft** includes both logs for review before sending. A capture writes to the device only when you choose **Send**. The **Code** tab is a small editor for the firmware project in the open folder: Dial recognises PlatformIO, Arduino, ESP-IDF, Zephyr, embedded Rust and MicroPython/CircuitPython projects, lists their source files, and gives you **Build** and **Upload to board** (the project's usual commands, which you can change under *Build and upload commands*; `{port}` becomes the selected device's port, and an upload closes the console, reopens it afterwards and returns you to its output unless you have unsaved edits). Python files get **Run on board** and **Save to board**, which use the board's own prompt and need no tools installed. Builds and uploads need the project's toolchain (for example PlatformIO Core or arduino-cli) installed and on your login shell's PATH. Dial has the same abilities as `board_*` tools (list, connect, read, send, reset, run, put, get, inspect, pins, wire, build, flash, job), acting through this panel's console; the panel says what Dial is doing while it works. A failed build or run offers **Ask Dial to fix this**.
    **When something looks wrong,** the console says so: nothing received after five seconds (with **Reset board** and **Send Enter**), output that looks like the wrong baud rate (with other rates to try), an ESP chip waiting in flashing mode, or a brownout reset. These are hints from the output, not a diagnosis of the circuit. **Find** searches the console and **Copy console output** in the **…** menu copies the selection or all recent output. If a port will not open because another program may have it, the error says what to close.
    **Freeze text** holds a snapshot of recent console text for reading while the live terminal continues receiving data. **Resume live** returns to the terminal. In **Code**, expand **Set up Arduino** or **Set up ESP-IDF** for the detected project’s installation guide, shell checks and board selection steps. Dial doesn’t install these tools automatically.
    **Crashes:** when the console shows an ESP-IDF or Zephyr panic, a Rust panic or a Python traceback, a card says what went wrong and links to the lines in your project. Addresses are looked up in the firmware built in the open folder (PlatformIO, ESP-IDF, Zephyr or embedded Rust). If the panic prints the firmware's hash, only a matching build is used; without a hash the lines come from the newest build and are marked as unconfirmed. **Ask Dial to fix it** drafts a prompt with those places.
    **What do you want to make?** Describe a project and choose **Plan it with Dial**, or **Give me ideas**. Dial drafts a chat request for you to review and send: parts first, then wiring to connect, then firmware it writes, uploads and checks. Without a board, it asks Dial to recommend one.

    **A project in the chat:** Dial's wiring appears in the chat as a card that shows one wire at a time on a drawing of the board (or a labelled pin, where pin positions vary between makers). The last button tells Dial the parts are connected and to carry on; during a turn the message is queued. An upload gets a card with its result, and while a console is open the newest one charts readings printed as `name=value` and shows any crash with a button to fix it. Earlier cards fold to one line, and the cards return when you reopen the chat.

    **The Boards panel** opens on the same project at **Wire**, **Upload** or **Running**, and does not open by itself. The project sits under the board drawing in the **Board** tab, which shows the wire being placed; the console and code are one click away. A strip keeps the steps Dial took this turn, including uploads that were not verified.

    **A board wired through another:** a board without USB, such as the ESP32-CAM, is programmed through one that has it. Under **Show → Wire another board to it**, choose the second board to see both side by side with the power, ground and crossed serial wires between them, and the jumper needed only while uploading. The link is remembered for that device and listed under it. **Ask Dial to program…** drafts a request with that wiring. The first board must run a program that passes serial through; Dial draws the wiring but does not detect or test it. While a board is linked, **Upload** moves to the **…** menu and names its target, because it would replace that program.

    **Upload and verify:** `board_flash` accepts `expect`, text that only working firmware prints. Dial uploads, restarts the board, watches the console and reports VERIFIED, NOT VERIFIED or the crash with its source lines.
    **Wiring from Dial:** `board_pins` gives Dial the same pin facts the panel draws, and `board_wire` draws proposed connections in the chat and lights them up in the **Board** tab. Pins the board needs for itself are refused; boot-mode pins, 5 V parts on 3.3 V boards, shared pins and a missing ground are flagged. It checks the pin choices, not the finished circuit. `board_inspect` reports a MicroPython or CircuitPython board's firmware, memory and files, and can scan I²C to see which addresses answer. The pin facts live in `src/boardProfiles.ts`; run `node scripts/board-pins.mjs` after changing them.
    The model picker also covers Mega 2560, Leonardo, Micro, Yún, Nano Every, Uno R4 Minima and WiFi; Adafruit QT Py M0 and RP2040, Feather RP2040 and nRF52840 Express, and Circuit Playground Express. Their guides show the labelled pins for a potentiometer and an I²C sensor. A maker-only Arduino, Adafruit or RP-series USB ID offers candidates instead of selecting a pinout.
    **Phones & other USB devices → Scan USB** takes a read-only snapshot of USB descriptors, including devices without serial ports. It shows reported product names, USB IDs and recognizable families or functions (Apple mobile, Android, imaging, video, audio, storage, printers, input devices and hubs). A shared ID does not identify a precise handset model. These rows do not offer a console or access phone contents. The `board_list` tool includes the snapshot only when `include_usb` is true.
    A scan also reports each device’s bus location and advertised USB functions, including composite devices. **Scan USB again** compares with the last successful scan in this panel; a change describes the USB connection, not proof of a particular device’s identity. **Read Android battery** runs a separate, fixed ADB query against the only USB Android target on the local ADB server. It requires installed Android SDK Platform-Tools and phone authorization. It shows charge, USB power, voltage and temperature when reported; it does not install software, read logs or expose a general phone shell.
    Search the scan by name, USB ID, location, link speed or interface. **Connection details** shows the host-reported link tier (not a throughput benchmark) and interface number with hexadecimal class/subclass/protocol. **Add to chat draft** shares just the selected row for review. The optional **Apple USB diagnostic** uses `idevice_id` and `ideviceinfo` from libimobiledevice on Dial’s PATH to read the hardware model identifier and OS version from exactly one USB-connected device; Dial does not initiate pairing or include the device’s unique ID in the report.
  - **Work → Workers** shows the current session’s delegated tasks; **Peers** shows other live sessions in the same checkout and their path claims. Select a recipient in either panel to inspect it and send a message without switching conversations. **Queued** means accepted by the inbox, not read. `/watch` opens **Activity**, with jobs and recent tool calls. Completed plan and worker updates are folded by default. Reveal them there or open a specific call from the conversation.
    A running worker shows an animated **Working…** label in the list and its detail view. Other workers show the same status words and colours as the terminal. With reduced motion enabled, **Working…** is static.
    The default roster puts workers needing attention first, then workers with results. Pending approvals are counted for the chat, not attributed to an individual worker. Peer claims are advisory, not locks: coordinate before editing overlapping paths.
    Filter by status or search the roster, then open a worker for progress and timing details.
    Preparing a check-in only drafts a message; review the recipient and send it yourself.
    Peers come from the engine’s live peer board, not saved chat history. This requires an engine that advertises `peer_coordination`; older engines can still show workers. When developing with an unreleased engine, pass its binary with `--dial` as shown above.
    Incoming coordination messages appear as collapsed **Message received from …** rows, folded into the surrounding tool-call line when they arrive during work (“… received 2 messages”). Expand a row to read the text, or use conversation search to find it. While a session is idle, unread peer mail is visible in **Peers**; the transcript row appears when the engine collects that mail. Older engines may provide only an arrival notice or the first line.
  - **App**: Dial defaults to a private Windows guest on Windows and a private Linux guest on Linux. The [packaged QEMU runtime](docs/app-runtime-packaging.md) tries Windows Hypervisor Platform (WHPX) or Linux KVM first; it still needs an imported guest disk. On Apple Silicon, [prepare and import a virtual Mac](packaging/macos-guest/prepare/README.md) to use the native macOS default. You can still explicitly select a different guest, including an existing QEMU disk with no OS label. Dial never downloads an OS or runs the project on the host as a fallback.
    Agent-started guests have no project files. To run a project, select **Share a read-only snapshot of committed HEAD** before starting. With a committed [`.dial/app.json` recipe](packaging/guest/README.md), open the project disc inside the guest and run `python3 -I DIAL-LAUNCH.py .` (Windows: `py -3 -I DIAL-LAUNCH.py .`). The guest needs its own toolchain and dependencies. Hiding the pane leaves it running; **Stop** discards run-local guest changes. The ordinary Terminal is unchanged.
    In the top-right **VM** mode, choose an existing registered VirtualBox or VMware machine instead. Connecting to it uses its real disk and configured devices, not a disposable copy. You can hand the guest console to the agent, take control back by interacting, and **Disconnect** without powering the machine off. See [provider prerequisites](docs/app-runtime-packaging.md#registered-virtual-machines).
  - **Changes**: files Dial edited in this session, with their Git status and +/− line counts; files that no longer
    differ from the last commit (committed or reverted since) are listed last as “no changes”. Open a file to inspect its current Git diff,
    which may include unrelated edits and is not a per-turn patch. Expand the review view, step
    through files, or use **Ask Dial** beside a hunk to add it to the draft. Both sides’ line numbers
    are shown. You can also copy the diff or open it in Files. **Review with AI** asks before
    reviewing uncommitted Git changes. Outside Git, it drafts a request listing the edited files.
    **Revert** discards every uncommitted change to the file (yours too) after a confirmation:
    tracked files return to `HEAD`, new files are deleted. **Revert hunk** undoes just one hunk in
    the working tree after a confirmation; a hunk that no longer matches the file is refused.
    Nested repositories report their own status and diffs, including when the project folder isn't a Git repository. Child-repository edits made outside the session appear separately. To stage, revert or commit there, open the child repository as the project: when the project is not a repository, **Changes** lists its nested repositories to open. In the terminal, `/git` uses the only nested repository, or lists them; choose one with `/git repo <folder>`.
    The Expand/Shrink choice is remembered per project. Each listed file from the project's own repository has a checkbox that
    stages or unstages it (a dash means partly staged), the header shows the current branch, and
    **Commit…** (⌘/Ctrl+Enter in the commit message) lists every staged path, including files
    staged outside this session. Check the list, then choose **Commit staged**. If the staged changes or
    branch changed, review again. As in the terminal, Git strips comment lines from the message
    and runs repository hooks unless `git.bypass_hooks` is set. Files staged outside the project folder must be unstaged or committed
    from a terminal.
    Expanded tool rows link to their files’ diffs, and failed calls can add their error to the draft.
  - **Files**: the project tree (folders first, `.git` and Git-ignored entries hidden unless you
    choose to show them, changed files marked with their Git status) with a filter. Picking a file opens a viewer with
    syntax highlighting beside the tree (× closes it again); drag the divider to resize the tree. Right-click to mention a file in the prompt, copy its path,
    open it in its default app, show its changes, or show it in
    the system file browser. Reads stay inside the project (symlinks that leave it are refused)
    and stop at 512 KB; binary files are not shown.
    Links such as `src/app.ts#L12-L18` open the cited range without the tree. **Back** returns to the
    previous panel or file in this session; **Browse files** shows the tree instead. Reported edits
    refresh the affected folder and open file, including repeated edits to the same path.
    **Aa** beside the filter searches file contents instead of names (case-insensitive, literal;
    `git grep` over tracked and non-ignored files, or a bounded walk outside Git that skips build
    folders and reads up to 512 KB per file); picking a `path:line` result opens the file at that
    line. Open folders are remembered per project.
  - **Terminal**: your own login shells in the project folder (a real terminal, xterm.js over a
    PTY), kept running while you switch panels. **Keep the terminal below the other panels** docks
    it under whichever panel is open (remembered); **+** opens another shell tab and closing a tab
    asks first. Find in the output with <kbd>⌘F</kbd> (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F</kbd>
    elsewhere); links open in the browser and project paths in Files. Send the selection or screen to the prompt. The
    "Dial's commands" view lists the commands the agent ran with their output, each with **Copy command** and
    **Run in my shell**, which types it at the current shell's prompt without pressing Enter. Font size and
    scrollback are in Settings › Appearance › Terminal and apply to open terminals at once.
    With several shells, each tab has its own close button; <kbd>Delete</kbd> on a focused tab closes it too.
  - **Browser**: a real web view in the panel with tabs, address bar, back, forward and reload.
    Open, switch and close tabs from the tab bar; each keeps its page while another is shown. Bare
    hosts get `https://`, `localhost` gets `http://`, anything else is searched. The send button
    hands the page to Dial: ask it to check the page, or add the address, selected text, page text
    or console errors to the prompt. Pages get no access to the app's commands (the capability
    covers only the `main` web view) and cannot open windows. Local links in the conversation open
    here; ⌘-click opens them in the system browser. See [browser-agent.md](docs/browser-agent.md).
  - **Live previews**: local server announcements such as `Local: http://localhost:5173/` offer a
    preview in the Browser panel without switching panels. To open new previews automatically,
    opt in from the Browser panel or command palette. Session history never opens previews.
  - **The agent's browser**: You and Dial share the active tab. Switching tabs changes where the next page action runs. Dial can drive the Browser panel itself through MCP tools
    (`mcp__dial_desktop__browser_open`, `_snapshot`, `_click`, `_type`, `_read`, `_screenshot`
    and more): open your dev server, click through it, read console errors and look at it. The
    app registers the `mcp.dial_desktop` setting at start (this binary with `--browser-mcp`); set
    its `enabled = false` to turn it off. See `docs/browser-agent.md`.
- **Interactive Types**: describe what each button should do. Custom apps can calculate, navigate, save records and use compatible HTTPS APIs. For example, “Mark ready” can update a record immediately, while “Research leads” can propose a message to the Type chat. Review it and choose **Send to Dial** or **Cancel**. Sending is not completion. Apps cannot read chat replies through this interface. See the [app guide](src-tauri/src/types/guide.md).
- **Save to Type** preserves answer text and image references (not image files) privately before extraction. **Sources** shows the original for this workspace, its chat and digest, and headings and links not found literally in current items. It cannot verify paraphrases or recover earlier truncated saves.
- **Templates** starts a blank Type with Growth plan, Metrics, Research, Roadmap or Cookbook. Choose **Paste JSON** to preview the layout and fields of a shared template before applying it. **Share template** copies only the built-in layout and field schema, never custom apps. Review labels before sharing. **History** restores a previous design, items and state after confirmation, keeping current chat links. History is bounded and local, not a backup.
- **Custom actions** work without a template. A Type can stream a reviewed prompt’s answer from the default model, cancel generation, open a supported sign-in page in Dial’s Browser, request publication through the Type chat or propose a project routine. Remote models receive prompts over the network. Check the Type chat for results or failures before retrying a public post. Review the tools, prompt and time in Routines before saving.
- **Refresh…** requests one update from an HTTPS page in the Type chat. It does not grant access or schedule future runs. Use **Insights** to compare dated measurements with matching titles, kinds and units.
- **The agent's Type tools**: `types_guide`, `types_create`, `types_update` (or `htmlFile`),
  `types_edit` (exact find/replace), `types_source`, `types_open`, `types_screenshot` (a PNG of the
  app plus console and layout diagnostics), `types_run` (inspect, click or fill by CSS selector; no JavaScript evaluation), `types_items`/`_add_item`/`_update_item`/`_remove_item` and
  `types_state`. Follow `offset` and `byteOffset` continuations for large items. See [Type inspection](docs/browser-agent.md#type-inspection).
- **Reliability**: lost events trigger one `recovery_snapshot` reload once the turn is idle. A
  dropped engine is shown as stopped, and tool calls it left running are marked as having
  unknown outcomes, never as succeeded.

- **Command highlights**: expand a finished command to filter recognized test summaries, failures,
  compiler diagnostics and search hits. Open a reported project location or draft a question
  about a result. **Raw output** shows the original receipt. Highlights are bounded excerpts,
  not new verification; unsupported formats keep the plain output.
- **Turn summary**: a finished turn with reported file changes or explicit checks ends with a card showing file and line counts, check outcomes, **Review changes**, and (for the last turn) **Undo turn**. Click the summary to open the turn's work timeline, where calls sent in the same request stay joined, along with recorded file details. **Compare current working tree** opens today's Git diff separately.
  Click a file pill in the turn’s recorded changes to open its checkpoint diff in the Changes sidebar, even if Git doesn’t track the file.
- **Quick-open** (⌘/Ctrl+P): search project paths without expanding folders; Enter opens the selected file in Files.
- **Open project in new window…** in the palette starts an independent Desktop process without stopping the original project's engines or terminals.
- **Fork before a prompt**: hover a user message in an idle live session and choose the fork action. Desktop verifies the selected occurrence against the saved history and branches only the copy, even when prompts repeat. Files are not rewound.

Question answers can carry images: attach one with the image button beside the free-text answer, or paste it there.

Not yet: agent screenshots of the Browser panel on Linux (macOS and Windows are supported), and Type screenshots outside macOS.

## Layout

| Path | Owns |
| --- | --- |
| `src-tauri/src/engine.rs` | Worker thread that owns the `dial_client::Client`; commands in, updates out |
| `src-tauri/src/model.rs` | Pure app state: connection, `dial_client::Conversation`, sessions, toasts, follow-up requests |
| `src-tauri/src/view.rs` | The serializable `Snapshot` the UI renders; every display decision that needs engine knowledge |
| `src-tauri/src/tabs.rs` | One engine per running session: routes opening a session, closes idle background engines |
| `src-tauri/src/app/session_host.rs` | Selects projects, retains their workers off screen, and applies window-wide session guards |
| `src-tauri/src/settings.rs` | The settings page: the engine's settings reference joined with saved values into typed controls |
| `src-tauri/src/app.rs` | Tauri setup: window, pump thread (`snapshot`, `models`, `settings` and `toast` events), UI commands |
| `src-tauri/src/browser.rs` | The Browser panel's child web view: address normalizing, navigation guard, page inspection script, `browser` events |
| `src-tauri/src/agent_browser.rs` | The agent's browser tools: page scripts, the token-guarded loopback port, the `mcp.dial_desktop` registration, screenshots |
| `src-tauri/src/browser_mcp.rs` | `--browser-mcp`: the stdio MCP server the engine runs, forwarding calls to the app |
| `src-tauri/src/files.rs` | Project files for the Files and Changes panels: listing, reading, `git diff`, all confined to the project |
| `src-tauri/src/terminal.rs` | PTYs for Terminal panel shells and CLI tasks; output streams over Tauri IPC |
| `src-tauri/src/preview.rs` | Built-in session fed through the real `Conversation` reducer, for design work |
| `src-tauri/src/attachments.rs` | Image previews, native clipboard files and workspace copies for document attachments |
| `src-tauri/src/cli.rs`, `time.rs` | Command-line options; session timestamps and relative labels |
| `src/bridge.ts` | The only UI code that talks to Rust (`invoke`, events, toasts) |
| `src/types.ts` | TypeScript mirror of `view.rs` and `settings.rs` |
| `src/picking.ts` | Picking several sidebar sessions (⌘/Ctrl-click, Shift-click ranges) |
| `src/sessionActions.ts` | What can be done to a session (rename, pin, duplicate, export, undo, delete) and its menu items |
| `src/commands.ts` | The command palette's actions and filter, and the shortcut list |
| `src/appearance.ts` | Theme (light, dark, system) and zoom, saved on this computer |
| `src/workspace.ts` | Side panel widths, live-preview detection, handing files and pages to the prompt |
| `src/backgrounds.ts` | Background artwork painters (still and animated), the saved preference, the user's image |
| `src/markdown.ts` | markdown-it rendering and Shiki highlighting (JavaScript regex engine, no WebAssembly) |
| `src/attachments.ts` | The draft's file attachments (picker, paste, drop) |
| `src/components/` | `Sidebar`, `TopBar`, `Timeline` (+ `TurnSummary`), `ToolRow`, `Composer` (+ approvals, attachments, `ContextMeter`), `QuestionCard`, `Inspector` (+ `workspace/BrowserPane`, `FilesPane`, `DiffPane`, `TerminalPane`), `Settings` (+ `SettingRow`, `AppearanceSettings`, `BackgroundSettings`), `ContextMenu`, `Palette`, `Shortcuts`, `EmptyState` (+ `EmptyStarters`), `Toasts` |
| `src/styles.css` | Design tokens (palette, spacing, radii, type) and shared styles |

The data flow is one-way: engine updates are folded into the `Model` on the Rust side, turned into a
`Snapshot` (coalesced to about one per frame while text streams), and rendered by Vue. Only what
changed since the last published snapshot is sent: changed fields and the changed end of the
transcript (`view::Published`); the UI applies it, and reloads the whole snapshot if it ever
misses one. While an answer streams, its unfinished last code block is highlighted once it is done.
The UI keeps only its own state (draft, filter, expanded rows, inspector tab) and sends requests back
through Tauri commands.

The Changes panel and timeline queue Git refreshes instead of overlapping reads within each panel.
The engine unloads its managed local model servers after two idle minutes when no prompt or child
work is active. The chat stays open; the next request reloads the model.

Local nextest runs default to six test threads; use `NEXTEST_TEST_THREADS` to override that without
changing Cargo's separate compilation job limit. CI's nextest profile still uses all available CPUs.

Rust unit tests live next to each module in `<module>/tests.rs`:

```sh
cargo test --manifest-path src-tauri/Cargo.toml
npm run typecheck
```

## Design system

The default theme, Graphite, is neutral grey with one amber accent for what needs you or is working
now. Every screen uses the same buttons, tabs, tags, dialog headers and notices; the
[design standard](docs/design-standard.md) says which part to use for each job.

Colours, spacing, radii and text sizes are CSS custom properties in `src/styles.css`, with a dark
and a light set; code highlighting carries both palettes. Icons are inline SVG, so they look the
same with any font. On macOS the window uses an overlay title bar; the top bar, sidebar header and
inspector header are drag regions.

## Developing against a local Dial

Desktop uses `crates/dial-client` from this workspace. When Desktop needs a capability the
protocol lacks, implement it in the engine owner, add a `docs/rpc-schema.json` entry and parity
classification, and update the Desktop caller in the same checkout.
