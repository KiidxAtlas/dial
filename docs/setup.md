# Optional dependencies and guided setup

Optional features (voice, language servers, the JavaScript and browser runtimes, embeddings) need
outside software. Dial sets it up on request, never at startup.

In Desktop, **Settings → Updates → Health & setup** checks the optional capability catalog automatically. Use
**Review setup** for a single capability or review the available setups together. Dial shows the
installer, destination and prerequisites before you confirm, then installs, saves any settings and
checks what is ready. If a step fails, later installs in the batch are skipped. Items that need a
manual prerequisite show what to do first and are counted next to the batch button, which leaves them
out. Capabilities that cannot run on this computer, such as MLX on Linux, are listed separately under
**Not available on this computer**. Recording attachments also offer to set up their missing
local tools together; you can skip setup and still send the message.

During setup, follow the current tool and phase. Where the downloader reports a size, Dial shows
bytes and, for known totals, a percentage per transfer. Other installers can show only activity.
Wait for the readiness check before using the tool. After a failure, review the plan again to retry.
**Local models** tracks the selected download separately from helper setup; use **Cancel** on
an active model download to stop it. Engine, embedding and capability setups in Desktop also have
**Cancel**. If a setup has to be stopped before it can clean up, Dial says that an installer it
started may still be running. In the App panel, **Show log** retains guest setup output
after the active meter closes.

When a browser, language server, debugger or local image tool needs a managed component,
follow setup in the running tool's progress. Browser setup checks complete Playwright caches
and installed Chrome, Chromium or Edge before downloading a browser. If setup fails, check
the reported prerequisite before retrying the tool.

## First launch and model readiness

First launch offers **Hosted provider** and **Local model** explicitly. Hosted opens the existing
Providers panel for sign-in/API keys; Local opens Models for a running endpoint or downloaded model.
Esc backs out of a panel to the path choice. Esc or **Skip for now** at the choice opens Dial without
a model: the shell, settings and commands work, and sending a prompt says to choose a model with
`/model` or connect a provider with `/providers`. The same applies when a previously configured model
cannot be loaded at startup; the failure is shown, and later setting changes do not ask again for that
session. Browsing is not permission to install software, download weights, or send an inference request.
Provider/model panels may discover endpoint metadata using their existing catalog checks.

Before asking, first launch checks for local inference servers that are already listening at their
usual addresses (LM Studio, Ollama, MLX-Serve, llama.cpp, Docker Model Runner, Osaurus; the
`*_BASE_URL` variables and `OLLAMA_HOST` override them). It names the ones it finds and highlights
**Local model**, so Enter opens Models. This is a TCP connection check only: it does not list
models, send a request or select anything, and Esc still skips without choosing. When no server is
listening on Apple Silicon, it instead suggests the largest MLX coding model in the `dial models
recommend` list (7B and up) that fits physical memory, and highlights **Local model**. That is an
estimate by RAM tier, not a measurement, and nothing downloads until you confirm in **Get models**.

Interactive **`/setup`** is the place to start: its first row, **Check that everything works**, opens
**`/doctor`**, and the rest add or sign in to something. `/doctor` checks the selected model in order:
model, provider and sign-in, a test reply, then a test of tool use. It distinguishes configuration,
cached/unknown endpoint metadata, and session-only response evidence. Open Models to
change the selection or Providers to inspect the credential source and check metadata. A configured
model or successful catalog response is **not** proof that inference works.

**Verify selected model response** is available in Doctor, the local-model checklist and Providers
(it always tests the current chat selection, not merely the highlighted provider). It first shows a
default-Cancel confirmation: one tiny prompt, no tools or conversation history, up to 32 output tokens
and a 20-second diagnostic budget. Hosted requests use the network and may incur provider charges;
local requests may load weights/use compute. Only explicit confirmation sends the request. The normal
interrupt key cancels a running check; no request is queued during another turn. Failure, cancellation
or an empty response never count as verified. A nonempty response verifies text inference only, not
tool support or quality. Evidence is in-memory for this session and exact configuration; changing the
model, endpoint or configuration makes old evidence unknown. Provider errors are reduced to actionable
categories rather than exposing raw server bodies, endpoint credentials or authentication headers.
HTTP status hints match whole numeric codes, not digit substrings in local endpoint ports;
a refused connection on port `40123`, for example, is an endpoint failure, not an authentication failure.

Managed-local checks reuse Dial's existing compute owner. After confirmation, idle resident models
are released before the diagnostic acquires the existing compute lock exclusively. Active child
agents, another session/worker holding compute, or disabled compute locking cause a refusal rather
than a competing model load. Wait for the owner to finish, then explicitly retry from Doctor.
This path has isolated endpoint tests; it is not a claim that every installed local runtime was tested.

**Check coding/tool compatibility** is a separate opt-in action in Doctor, the local-model checklist
and Providers. Its default-Cancel review discloses up to two requests, 128 output tokens each and a
20-second overall budget, with the same hosted charges/local compute warning. It sends only synthetic
messages and an echo schema: no conversation history, project files or real tool execution. Outcomes
distinguish text-only replies, invalid invocations, structured versus text-parsed invocations, and
whether the model consumed a synthetic result and returned its receipt. An invocation without a
successful continuation is not a verified roundtrip. Evidence is session-only and bound to the exact
configuration, separate from the existing text-response test. Interrupt cancels; busy sessions do not
queue requests. Passing this small protocol check is not a coding-quality or universal tool guarantee.

## Where setup happens

- **Settings** (`/settings`): a row whose program is missing shows a muted `○ available` line with
  `Ctrl+L installs <name>` under it. Those lines are information, not errors. Press Ctrl+L once to
  see the exact plan (the commands and where they install), then Ctrl+L again to run it in the
  background. Save errors stay red.
- **`/setup`**: opens a searchable guide in the terminal. Choose a capability, **Connect a model
  provider**, or **Set up semantic memory embeddings**. Capability rows show installed/missing
  status; the embedding picker shows each model's download size, dimensions and description.
  Selecting a capability or model only reviews its full existing setup plan. The plan appears
  in the transcript and in a scrollable confirmation (Page Up / Page Down for long plans).
  **Cancel** is selected by default; choose **Install and save settings** explicitly to start
  the background job. Esc, Ctrl+C, or Cancel before installation changes nothing. Browsing
  never downloads software or models. Provider selection opens the existing Providers panel.
- **Text and direct commands**: `/setup list` lists installed, missing and unavailable capabilities as text.
  `/doctor` checks the selected model; **Add an optional capability** there returns to `/setup`.
  `/setup <id>` still only previews; `/setup <id> yes` explicitly runs it.
  `/setup <id> use <path>` checks and saves a local model server you already have
  (see [Reusing installed tools](#reusing-installed-tools)).
  `/setup embeddings` still prints the model catalog; `/setup embeddings:<model>` previews,
  and `/setup embeddings:<model> yes` pulls and assigns that model. Custom Ollama model names
  remain supported through these direct commands. `/setup grounding` and
  `/setup image-embeddings` list the curated vision models; `/setup <id>:<repo>` previews and
  `/setup grounding yes` / `/setup image-embeddings yes` download the default MLX checkpoint
  and assign its role (see [model-vision.md](model-vision.md)). `/setup providers` opens
  Providers directly.
- **Shell**: `dial doctor` lists what is installed (✓ with its path) and counts what is not;
  `dial doctor --all` lists every missing capability with its `dial doctor --fix <id>` command. Both are followed by a Memory section (the selected backend, what it
  still needs, and each backend's readiness). Select a backend without the TUI with
  `dial config set memory.backend <off|provenance|semantic|local|sharpshooter|hindsight>`.
  `dial doctor --fix <id>` previews and ends with the exact `--yes` command that runs it.
  `Ctrl-C` cancels a running setup; press it again to quit at once.
  `dial doctor --fix <id> --use <path>` checks and saves a local model server you already have, and
  `--use-default` forgets it.

## Reusing installed tools

Run `dial doctor --all --json` to see which executable a recipe found. A working Dial
installation can still take precedence. Otherwise setup looks for an executable on absolute
`PATH` entries, including Windows executable suffixes. Graphical launches also check common
system directories, including `/opt/homebrew/bin` and `/usr/local/bin` on macOS. Don't put
project-local tools on the host search path. Use an explicit program setting for a custom
launcher. Fix or unset a broken local-server override rather than installing another copy.

`dial doctor` and Desktop's **Health & setup** also list the debuggers for the languages found in
this project. Each one is ready or shows one next step. `--json` returns them as `debuggers`.

To use your own build of a local model server (llama.cpp, stable-diffusion.cpp, vLLM and similar),
run `/setup <id> use <full path>`, for example `/setup llama-cpp use /opt/llama/llama-server`. Dial
runs the program to check that it answers, then saves the choice for every project; servers started
afterwards use it, with no restart. `/setup <id> use default` forgets it. If the chosen program later
stops working, setup reports it instead of switching to another copy. The server's `DIAL_*` variable
still takes precedence. RPC clients call `use_executable`.

Setup checks Node.js 22+ and Bun 1.3.14+ before counting them as ready. The model downloader
can reuse Python with the pinned `huggingface_hub==2.4.0` imports in isolated mode; Desktop's
model library separately checks that `hf download` supports `--revision`. If a compatible
tool is missing, review `dial doctor --fix <id>` before approving setup. Discovery doesn't
upgrade the copy you installed. For most server recipes discovery checks the executable,
not whether a particular model can start on your hardware.

An installed program does not replace model data (for example the Whisper checkpoint),
the private MLX environment, pinned Playwright packages, verified execution bundles, or
Kokoro and Hey Dial's native libraries and models.

### Discovery inventory

| Area | What Dial looks for |
| --- | --- |
| Runtime and installer commands | `node`, `npm`, `npx`, `bun`, `bunx`, `uv`, `uvx`, Python and `hf`. The installer also uses existing package managers and build tools, such as Homebrew, Go, rustup, Nix and CMake. |
| Browser | Chromium, Chrome or Edge; FFmpeg for recording. The browser automation packages themselves stay versioned separately. |
| Audio and video | FFmpeg and ffprobe, eSpeak NG, Piper, `whisper-cli` and `mlx_whisper`. Voice models, pronunciation data and the interpreter needed for MLX Whisper model preparation are separate requirements. |
| Local inference | Ollama, llama.cpp, stable-diffusion.cpp, MLX-Serve, vLLM-MLX, mistral.rs, ik_llama.cpp, Atomic, vLLM, SGLang and ExLlamaV3/TabbyAPI. These are server programs, not substitutes for the locked MLX Python worker. |
| Debuggers and integrations | Delve (`dlv`), `debugpy-adapter`, Gitea `tea`, MCP launchers and QEMU. Desktop guest boot also requires a matching architecture, disk utility and firmware; a bare QEMU command does not establish that. Hindsight is a separately configured service. |
| Language servers | Rust Analyzer, TypeScript, Pyright, gopls, LuaLS, ZLS, Bash, YAML, HTML, CSS, JSON, ESLint, Svelte, Vue, Astro, Intelephense, Docker, Prisma, Vim, GraphQL, Tailwind CSS, Emmet, Biome, pylsp, basedpyright, Ruff, ty, Marksman, TexLab, JDT LS, ElixirLS, Gleam, helm-ls and nixd. |

## What a setup may do

Each recipe tries methods in order and stops at the first one whose tool is available:

1. npm into `~/.dial/tools/<id>` for private runtimes such as Bun;
2. `uv tool install` into `~/.dial/tools/<id>` for Piper and mlx-whisper;
3. Homebrew, with no sudo (installs into Homebrew's own prefix);
4. a direct download of the project's own release archive for Node.js, Bun and uv, when none of
   the above is available.

Downloads are explicit: they appear in the plan, show progress, can be cancelled, and are refused
unless the archive's SHA-256 matches the digest pinned in `crates/dial-tools/src/setup/deps/prebuilt.rs` (Node.js
22.23.3, Bun 1.4.3, uv 0.13.1; darwin and linux, x64 and arm64). Archives unpack into a staging
directory; entries with absolute paths, `..`, hard links, or symlinks that leave the directory are
rejected. Nothing runs with sudo.

Native Windows setup skips Homebrew. On Windows x64, standalone eSpeak NG and
whisper.cpp use checksum-verified portable downloads in Dial’s tools directory.
On glibc 2.29+ Linux x64, eSpeak NG also has a portable download if Homebrew is
absent. Windows on Arm uses the same x64 eSpeak build under Windows 11 x64
emulation, and setup says so. macOS without Homebrew, Linux arm64, musl Linux and
older glibc build eSpeak NG 1.52.0 from its checksum-verified source with CMake
(on `PATH`, or a pinned PyPI CMake run through an installed uv) and the system C
and C++ compilers and a build tool. Whisper uses a pinned Linux archive on supported
glibc hosts and a CMake source build on macOS without Homebrew, musl and older glibc.
Whisper has a native Windows Arm64 download. Setup names missing prerequisites.
Kokoro uses its own bundled pronunciation data; selecting it does not require the
standalone eSpeak program.

Prerequisites for private runtimes are installed first (for example uv for mlx-whisper or Piper).

### Automatic language servers

With the `lsp` integration enabled, the first approved LSP request detects the language from
the file type and project markers, reuses an existing server, or installs a missing built-in
server with a known recipe. Startup and installation remain approval-gated; enabling the
integration does not install every server at launch. Custom server commands are never replaced.

Package-manager installs use their normal locations, not the project or Dial storage:
`npm install --global` respects npm's configured prefix, `uv tool install` respects uv's tool
directories, `go install` respects `GOBIN`/`GOPATH`, rustup uses the selected Rust toolchain,
and Homebrew uses its own prefix. Dial does not override these destinations or use sudo.
If npm is not on `PATH`, npm-based servers use the npm from Dial's own Node.js instead, setting up
Node.js first if needed, and install into Dial's tools directory.
When Homebrew isn't available, LuaLS, ZLS, Marksman, TexLab, Gleam and helm-ls can use
checksum-verified releases under Dial's tools directory on supported platforms. ZLS works
best with a matching Zig version. JDT LS and ElixirLS also need their language runtimes.
On Linux and macOS, nixd can use an existing Nix installation without changing the user's
profile; native Windows users need a Linux environment for nixd. Setup explains unsupported
targets. Existing installations remain usable and are not moved.

Local model runtime (`dial setup -m`) and Hindsight are manual: Dial shows the hint, not an install.
Ollama uses Homebrew when present. Without it, macOS, Windows and glibc Linux get a pinned,
checksum-verified download into Dial's tools directory. It is about 1.8 GB on Linux and Windows x64
because it includes GPU libraries. musl Linux points to https://ollama.com/download.

Desktop release installers include standalone `ffmpeg` and `ffprobe` for local files. Desktop
uses them after tools on your PATH, without modifying your shell. The release builds them from
checksum-pinned FFmpeg source; the source archive, LGPL license and build flags ship in the
app's `media` resources. Speech transcription still needs whisper.cpp and a model.

When a recording needs local tools, or a recent chat failure names a missing command or a
`/setup` recipe recognized by the health check, Desktop offers setup above the prompt. Review
the plan and choose **Install**, or choose **Not now** to continue without it. For manual
prerequisites, follow the displayed instructions and choose **Check again**. Setup doesn't
resend a message or retry a failed tool automatically.

Outside the bundle, FFmpeg setup uses Homebrew when present. Without it, macOS, Linux and Windows (x64 and arm64) get
pinned, checksum-verified `ffmpeg` and `ffprobe` builds in Dial's tools directory. FFmpeg publishes source
code only, so these are static GPL builds from the
[ffmpeg-static](https://github.com/eugeneware/ffmpeg-static) project, or
[BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds) for Windows on Arm, and their FFmpeg version differs by
platform. They change only with a Dial update. A copy on `PATH` is used first.

The guide does not offer installation for already-installed capabilities or for blocked/manual
recipes; it displays the existing status or prerequisite instructions instead. Embedding setup
also respects Ollama's installation prerequisites. A successful embedding setup assigns the
model to `model_roles.embedding` and enables semantic embedding when it was off; explicit
embedding URL/model overrides still take precedence. Setup jobs retain the existing progress,
cancellation and error reporting. Cancelling a job after it starts may leave software or model
data already downloaded; cancelling the review never starts a job.

## Keeping external runtimes and tools current

Interactive Dial checks installed external tools in the background at most once per day.
Checks are read-only: they do not install packages, change models, accept provider terms,
or update Dial or project lockfiles. Offline/strict-sandbox sessions skip these checks.
Failed attempts are also throttled so an offline machine does not retry on every UI tick;
the transcript shows failures rather than claiming the tool is current.

- `/setup updates` checks now, bypassing the daily throttle.
- `/setup update <id>` reviews the update commands and destination.
- `/setup update <id> yes` explicitly approves that tool's update as a background job.
- In Desktop open **Settings → Updates → Runtime updates** with an idle project engine. The page checks on open; **Check again** refreshes the list, including manual-only entries. **Update** or **Update all** shows the plan; **Confirm and update** applies the reviewed plan. Older engines must be upgraded first.
- Engine `runtime_update` `check` runs in the background in its own bounded lane: a check occupies neither the agent's busy slot nor one of the connection's read slots, so turns and other requests keep running while it probes. At most two checks per control connection run at once; a third is refused `busy` until one finishes. It still needs network access and the same sandbox gate, and closing the control connection cancels it. `review` and `apply` remain ordered on the agent. Parameters, results and error codes are in [rpc-and-acp.md](rpc-and-acp.md).
- A receipt from `review` is single-use and bound to that review. An `apply` with a missing receipt is refused `invalid_params`, and one with a mismatched receipt `conflict`, without consuming the reviewed plan, so the valid receipt can still be used; a later `apply` after a fresh review with a new receipt replaces it.

Updates never run just because a check found a newer version. Review and confirm the plan first.
Dial can update registered npm, uv, pipx, Go and Rustup tools when it can prove that the active
executable belongs to that manager's installation. A Rustup upgrade affects all installed
components of the identified rolling stable toolchain, not other toolchains or Rustup itself.
Homebrew may refresh its shared formula/tap metadata after confirmation and then checks the
active keg again before upgrading it. Global managers can affect software outside Dial.

Dial-owned release archives are replaced only when a compatible release has a published SHA-256.
The verified archive is staged and its expected executable checked before replacing the old install.
Dial never switches package managers, uses sudo, or silently downgrades to a bundled fallback.
If ownership, a compatible release, or version ordering cannot be verified, the row explains
why no automated update is available; that does not mean the runtime is up to date.

MLX setup and approved updates use the `uv.lock` bundled with Dial, not the latest packages at
startup. The repository checks `/python` weekly for updates via Dependabot. Inkling-2-Mini needs
the bundled MLX-LM revision from [PR #2086](https://github.com/ml-explore/mlx-lm/pull/2086), not the
stock MLX-VLM loader. After updating Dial, use `/setup update mlx-runtime` to review private
environment changes, then `/setup update mlx-runtime yes` to apply them. Browser runtime updates
provision the engine's pinned Playwright/Readability manifest (and pinned Chromium if Dial was
already its owner); custom Chromium/CDP installations and older cache entries are left alone.
Restart Dial after updating an active runtime so the next process uses the new version.

## Local providers that are not running

A configured local provider (Ollama, LM Studio, llama.cpp or any loopback endpoint) that refuses
the connection shows `○ not running` in muted text, not as an error. Auth failures, HTTP errors and
malformed replies stay red, because they point at a configured server that is misbehaving.
