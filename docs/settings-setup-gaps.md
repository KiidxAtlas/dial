# Dial Desktop: manual setup steps that Kokoro's one-click install avoids

Kokoro is the baseline. In Settings › Health & setup, one button (`HealthSettings.vue:181`) downloads
a pinned runtime and model, checks the SHA-256, runs a test synthesis and selects the backend
(`crates/dial-tools/src/setup/deps/kokoro.rs:109-174`). It needs no package manager, PATH entry,
typed path, environment variable or restart. Each item below is a place where Desktop asks the
user to do more than that.

This review records the original gaps; the Homebrew entries below have been updated for the new setup routes.
Line numbers otherwise refer to the reviewed tree. "Frequency" is an estimate of how many users hit
the step, based on the default flows (sign-in, language servers, voice and local models), not on
telemetry.

Paths are relative to `dial/`. `deps/` means `crates/dial-tools/src/setup/deps/`, and `tauri/`
means `apps/desktop/src-tauri/src/`.

## Already one-click (not gaps)

- Catalog API keys and custom-endpoint keys go through a secure prompt and are saved by Dial
  (`ProviderSettings.vue:376-384`, `:399`).
- Desktop can add its terminal command, and add a PATH line for zsh, bash, fish or sh
  (`HealthSettings.vue:113-131`, `tauri/engine_cli.rs:740-780`).
- When restart-tagged settings change, a banner offers "Restart engine now" (`Settings.vue:508-517`).
- A missing engine has an "Install Desktop copy" button (`Welcome.vue:52-62`).
- Settings whose engine hint is program, file or folder use a system picker instead of a text box
  (`SettingRow.vue:262`, `settings/SPath.vue`).

## Top 10 by frequency

| # | Gap | Where | Smallest one-click fix |
|---|-----|-------|------------------------|
| 1 | API keys and PATH from the shell profile are read only once, when the app launches. After editing the profile, the user must quit and reopen Desktop. Windows imports nothing. | `tauri/launcher.rs:100-129`, `:131-132` | "Reload shell environment" in Providers and Health. It reruns the import and restarts the engine. |
| 2 | Global-npm language servers (typescript, pyright and 17 `npm_lsp!` recipes) say "needs npm on PATH", even though Dial can install Node itself. | `deps/plan.rs:102`, `deps/run.rs:255`, `deps/mod.rs:85,259,268` | Use `find_npm` (`plan.rs:145`) and make the recipes require `node`, or install them with `Method::Npm` into `tools/<id>`. |
| 3 | Some voice and language tools still need a compiler, language runtime or platform-specific prerequisite, rather than Homebrew itself. | `deps/mod.rs`, `deps/plan.rs` | Health offers a reviewed install when possible and names the actual prerequisite otherwise (see §2). |
| 4 | A custom endpoint's "API key variable" asks for an environment variable the user must `export`. Older engines can only do it that way. | `ProviderSettings.vue:424-430`, `:287` | Hide the variable field under Advanced. After "Save endpoint", open the secure "Add key" prompt automatically. |
| 5 | Custom endpoints and connection tests need an open project. | `ProviderSettings.vue:15`, `:395-396` | Run `set_setting`/`list_models` against a global (no-workspace) engine, as sign-in already does. |
| 6 | uv-tool language servers (pylsp, basedpyright, ruff, ty) need `uv` on PATH, even though Dial installs uv itself. | `deps/plan.rs:106`, `deps/run.rs:264`, `deps/mod.rs:100,377-380` | Use `find_uv` and declare `requires: &["uv"]`. `preview_plan` already chains the uv install. |
| 7 | Importing settings skips credentials, so on a new computer the user signs in to each provider again from memory. | `SettingsTransfer.vue:32`, `:46`, `:102` | Export provider ids only (no secrets). After import, show "Sign in" or "Add key" for each one. |
| 8 | Local runtimes with no download for the platform tell the user to build the server and set `DIAL_*_SERVER`, which also needs a relaunch. | `deps/mod.rs:443-445,459-461,475-477,493-495,511-513,527-529,538-540,555,571-573,589-591`; read in `crates/dial-llm/src/llm/local_format.rs:251-311` | A "Choose existing executable…" picker on the row that saves a setting. `find_server` checks that setting before the variable. |
| 9 | Ollama and FFmpeg fall back to "install from …/download" without Homebrew. Local embeddings go through Ollama, so they are blocked too. | `deps/mod.rs:228`, `:429`, `setup/embeddings.rs:44` | Pinned downloads (Ollama and static FFmpeg builds are published per platform). |
| 10 | "Manual step needed" rows show only text: no button, no link, no copy action. | `HealthSettings.vue:238-240` | Pass the hint's URL and command as fields, and render "Open page" and "Copy". Highlight "Check again" afterwards. |

## By area

### 1. Provider API keys and credentials

| Rank | File:line | What the user does today | Smallest one-click fix |
|------|-----------|--------------------------|------------------------|
| High | `tauri/launcher.rs:100-129` (macOS/Linux), `:131-132` (Windows: no import) | Adds `export FOO_API_KEY=…` to the shell profile, then quits and reopens Desktop. The import runs only at startup and only once. If `SHELL` is unset or the shell times out, it shows only a warning (`:106`, `:120`). | A "Reload shell environment" action that reruns `import_shell_env` for engine children and restarts the engine. On Windows, read the user environment from the registry. |
| High | `ProviderSettings.vue:424-427`, `:429`, `:287` | Types a variable name into "API key variable" and exports it in the shell before starting Dial. | Collapse the field under Advanced. Once saved, call `start("api-key:<id>")` automatically so the secure prompt opens. |
| Med | `ProviderSettings.vue:430`, `:383` | On older engines: "set the variable in your shell (`export MY_PROXY_API_KEY=…`) … or update the engine in Settings → Updates." | Put an inline "Update engine" button in the note, instead of plain text pointing to another page. |
| Med | `ProviderSettings.vue:15`, `:395-396`, `:182` | Opens a project folder before adding a custom endpoint or testing a connection. | Use a project-less engine for global `providers.*` writes and `list_models`. Sign-in already works without a project. |
| Med | `crates/dial-llm/src/config/schema/memory.rs:28-29`, `:408-409` (`memory.hindsight.api_key_env`); `:819-820` (`memory.semantic.embedding_api_key_env`); `schema/management.rs:395` (`image.api_key_env`) | Exports a shell variable for a remote Hindsight server, embedding service or image endpoint, then relaunches. | Reuse the secure `api-key:<id>` store, with an "Add key" button on those setting rows. |
| Med | `SettingsTransfer.vue:32`, `:46`, `:102` | After importing on a new computer, signs in or re-adds keys provider by provider. | Include provider ids that had credentials (no values) in the export. After import, list them with "Sign in" or "Add key". |
| Low | `ProviderSettings.vue:96` | After saving a key or signing in, opens the model picker and chooses a model. | A "Use <default model>" button in the success notice. |
| Low | `ProviderSettings.vue:167` | After "Use this account", reconnects running sessions by hand to switch. | A "Reconnect now" button (or reconnect when idle). |

### 2. Optional capabilities marked "Manual step needed"

`HealthSettings.vue:238` labels every row whose `setupBlocker` is non-empty "Manual step needed"
and shows no button (`:239`). The blocker text comes from `setup_blocker`
(`deps/plan.rs:394-413`): either a `Method::Manual` hint (`plan.rs:93`) or
`Blocked::NoPackageManager`, which names applicable managers rather than suggesting Homebrew on Windows.

| Rank | File:line | What the user does today | Smallest one-click fix |
|------|-----------|--------------------------|------------------------|
| High | `deps/plan.rs:102`; `deps/run.rs:254-262`; recipes `deps/mod.rs:85` (`npm_lsp!`), `:259`, `:268` | Installs Node/npm system-wide so `npm` is on PATH, then clicks "Check again". `Method::Npm` uses `find_npm`, which also finds the npm from Dial's own Node install (`plan.rs:94`, `:145-151`). `NpmGlobal` uses only `env.find("npm")`. | Call `find_npm` in the `NpmGlobal` branches too and add `requires: &["node"]`. Or switch these recipes to `Method::Npm`: their `artifact` is already `node_modules/.bin/<program>`. |
| High | `deps/plan.rs:106`; `deps/run.rs:263-266`; recipes `deps/mod.rs:100`, `:377-380` | Installs uv system-wide. `Method::Uv` uses `find_uv`, which includes Dial's uv (`plan.rs:98`, `:154`). `UvTool` does not. | Same as above: use `find_uv`, add `requires: &["uv"]`, and let `preview_plan` chain it. |
| Updated | `deps/mod.rs`, `deps/prebuilt.rs`, `deps/lsp_prebuilt.rs`, `deps/source_build.rs` | Standalone eSpeak NG and whisper.cpp have private install routes; Kokoro bundles its own pronunciation engine. The previously Brew-only language servers have platform-specific setup or prerequisite guidance. In particular, nixd needs Nix on a supported OS, not Homebrew on Windows. | Keep unavailable platform builds distinct from missing prerequisites and exercise native installs on the desktop matrix. |
| High | `deps/mod.rs:429`, `setup/embeddings.rs:44`, `:518-523` | Downloads Ollama from ollama.com (needed for local embeddings too). | A pinned Ollama download per platform, then rerun embeddings setup. |
| Med | `deps/mod.rs:226-229` | Installs FFmpeg from ffmpeg.org (needed by the `read`, `video` and `audio` tools). | A pinned static FFmpeg download. |
| Med | `deps/mod.rs:247-249` (rust-analyzer), `:277-279` (gopls), `:396-399` (dlv) | Installs rustup, Go or Homebrew first. | rust-analyzer: a pinned GitHub release download. gopls and dlv: offer a pinned Go toolchain download as a prerequisite. |
| Med | `deps/mod.rs:169-171`; `setup/memory.rs:40`, `:76-86` | Runs `ghcr.io/vectorize-io/hindsight` with Docker by hand, then types its URL into `memory.hindsight.endpoint`. | When `docker` is on PATH, a "Start Hindsight container" plan that runs the image and writes the endpoint. |
| Med | `deps/mod.rs:443-445` (llama.cpp off supported targets), `:459-461` (sd-cpp), `:475-477` (MLX-Serve), `:493-495` (vllm-mlx), `:511-513` (mistral.rs), `:555` (vLLM), `:571-573` (SGLang), `:589-591` (ExLlamaV3); variables read in `local_format.rs:251-311` | Builds or installs the server, sets `DIAL_*_SERVER` in the shell, and relaunches Desktop (see §4). | A "Choose existing executable…" picker on the row. Store the result as a setting that `find_server` reads before the variable. |
| Med | `deps/mod.rs:527-529` (ik_llama.cpp), `:538-540` (Atomic Engine) | Reads "select … in Dial Desktop's model picker" and goes to find it. | Make the button open the model picker filtered to that runtime. |
| Med | `HealthSettings.vue:238-240` | Reads free text such as a URL or a `pip`/`cargo` command and acts on it elsewhere. | Structured hint fields (URL, command), shown as "Open page" and "Copy command" buttons. |
| Low | `deps/mod.rs:180-182` with `plan.rs:395-401` | On Intel Macs, Linux and Windows the row says "run `dial setup -m`", which cannot work there. On Apple Silicon it is automatic. | Show "Not available on this computer" instead (no action needed). |
| Low | `deps/mod.rs:206` | When uv cannot be planned, Piper falls back to "pip install piper-tts". | None needed once uv always has a download. Otherwise, chain the uv install. |
| Low | `HealthSettings.vue:185`; `deps/kokoro.rs:78`, `:116` | Kokoro itself shows "no prebuilt runtime for this platform", as text only. | Point to the nearest working alternative (Piper) with its own "Review setup" button. |
| Low | `HealthSettings.vue:214` | The batch "Review N setups" button appears only when more than one item is automatic, and Manual items are excluded silently. | Show a count of the excluded items with a link to each one. |

### 3. Terminal PATH

| Rank | File:line | What the user does today | Smallest one-click fix |
|------|-----------|--------------------------|------------------------|
| Med | `Welcome.vue:55`, `:57-59` | Installs the Desktop engine, then goes to Health & setup separately to add `dial` to PATH. | An "Also add `dial` to my terminal" checkbox on "Install Desktop copy". |
| Med | `HealthSettings.vue:136` | Another `dial` comes earlier on PATH, so the user finds and removes it by hand. | "Reveal in Finder/Explorer" and "Use that engine" buttons (the second one switches in Updates). |
| Low | `HealthSettings.vue:139`; `tauri/engine_cli.rs:747-749`, `:771` | With an unknown shell (nushell, tcsh, xonsh, elvish…) or a link outside `~/.local/bin`, the user edits the shell profile by hand. | Show the exact line with a "Copy" button. Add profiles for tcsh and nushell. |
| Low | `HealthSettings.vue:125`, `:137` | Opens a new terminal for the PATH change to take effect. | An "Open terminal" button (Desktop already has a terminal pane). |

### 4. Restarts

| Rank | File:line | What the user does today | Smallest one-click fix |
|------|-----------|--------------------------|------------------------|
| High | `tauri/launcher.rs:100-129` | Quits and reopens Desktop after any shell-profile change (keys, PATH, `DIAL_*`). | The "Reload shell environment" action from §1. |
| Med | `local_format.rs:251-311` | After setting `DIAL_*_SERVER`, relaunches Desktop so the engine sees it. | The setting-backed picker from §2 removes the need for the variable. |
| Low | `Settings.vue:515`, `:733-736` | "Restart engine now" is disabled while a turn runs, so the user waits and comes back. | "Restart when this turn ends", which queues the restart. |
| Low | `ProviderSettings.vue:167` | Reconnects a session after switching accounts. | A "Reconnect now" button. |
| Low | `tauri/app_runner/host.rs:454`, `:498`, `:517` | Restarts Windows after enabling Windows Hypervisor Platform. | A "Restart Windows now" button (with confirmation). |

### 5. Typed paths and values

| Rank | File:line | What the user does today | Smallest one-click fix |
|------|-----------|--------------------------|------------------------|
| Med | `ProviderSettings.vue:417` | Types the base URL of a local server (Ollama, LM Studio, vLLM). | "Detect local servers": probe the usual localhost ports and fill in the form. |
| Med | `setup/memory.rs:79`; `HealthSettings.vue:248-249` | Types the Hindsight URL. The Health notes refer to the terminal UI ("/settings → Memory", "/setup embeddings:<name>" in `setup/embeddings.rs:135`). | Structured notes with buttons such as "Open Settings › Memory" and "Set up embeddings". |
| Med | `setup/embeddings.rs:557-559` | Sets `providers.ollama.base_url` or `OLLAMA_BASE_URL` when no Ollama endpoint resolves. | A "Use local Ollama (127.0.0.1:11434)" button. |
| Med | `SettingsTransfer.vue:44`, `:83-90`; absolute paths written by `deps/mod.rs:739-756` | (Inferred from the code, not observed.) Importing on another computer copies absolute `*_program` and `lsp.*.program` paths that may not exist there, and the user fixes each one by hand. | Mark missing executables in the import preview, with "Skip" or "Reset and install". |
| Low | `setup/voice.rs:170-174` | Hand-edits or resets `voice.*_program` when the configured executable is missing. | A "Reset to default and install" button on the error. |
| Low | `setup/embeddings.rs:627` | A project override keeps semantic embedding off, so the user edits the project setting. | A "Remove project override" button. |
| Low | `tauri/model_library.rs:160`, `:634` | Sets `HF_HUB_CACHE` when the Hugging Face cache has no absolute path. | A folder picker that saves the cache path as a setting. |

### 6. External installs outside the capability list (Desktop runtime)

| Rank | File:line | What the user does today | Smallest one-click fix |
|------|-----------|--------------------------|------------------------|
| Low | `tauri/app_runner/installed/readiness.rs:76` | Installs VirtualBox from virtualbox.org. | An "Open download page" button, or a winget or Homebrew cask plan where available. |
| Low | `tauri/app_runner/host.rs:468`, `:522` | Installs App Installer (winget) or QEMU by hand. | A "Open Microsoft Store page" button. |
| Low | `tauri/app_runner/installed/vmware/vmx.rs:113` | Turns on VNC on 127.0.0.1 in the VMware VM settings. | While the VM is off, offer to write the VNC keys to the `.vmx` file (with confirmation). |
| Low | `tauri/boards/project.rs:59`, `:66` | Installs arduino-cli, and loads ESP-IDF's `export.sh` in the login shell. | An arduino-cli recipe with a pinned download. For ESP-IDF, a "Choose ESP-IDF folder" picker that Dial sources itself. |
| Low | `tauri/model_library/runtime.rs:180` | On Windows, builds ik_llama.cpp and sets `DIAL_IK_LLAMA_SERVER`. | The same executable picker as §2. |

## Note on scope

`UpdatesSettings.vue`, `IntegrationsSettings.vue` and `ComputerUseSettings.vue` were outside the
requested file list. I opened them only where a search hit pointed there, and did not review them
for gaps.
