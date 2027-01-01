<div align="center">

# dial

### An open-source coding agent you can teach.

Fix bugs with local or hosted models, inspect the test results and undo individual edits.
On Apple silicon, [train a supported local MLX model](docs/improvement.md#teach-this-model) on approved examples.
Training is optional. Dial checks the candidate on held-out tasks before it can go live.

[![CI](https://github.com/KiidxAtlas/dial/actions/workflows/ci.yml/badge.svg)](https://github.com/KiidxAtlas/dial/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/KiidxAtlas/dial?sort=semver)](https://github.com/KiidxAtlas/dial/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Discord](https://img.shields.io/badge/Discord-join%20the%20community-5865F2?logo=discord&logoColor=white)](https://discord.gg/HQGzquqX8G)
[![Buy me a coffee](https://img.shields.io/badge/Buy%20me%20a%20coffee-support-FFDD00?logo=buymeacoffee&logoColor=black)](https://buymeacoffee.com/kiidxatlas)

[Install](#install) · [Quickstart](docs/quickstart.md) · [Docs](docs/README.md) · [Dial Desktop](#dial-desktop) · [Discord](https://discord.gg/HQGzquqX8G) · [Contributing](#contributing)

<br>

<a href="launch/dial-demo.mp4"><img src="launch/dial-demo.png" alt="Local Python discount fix: three checks pass, including zero and full discounts. Watch the 21-second recording." width="860"></a>

<sub><a href="launch/demo.md">How we recorded it</a> · Inkling 2 Mini suggested the fix through Dial. We reviewed the code and ran the checks in a scripted shell.</sub>

</div>

```sh
curl -fsSL https://dial.rootatlas.dev/install | sh
cd your-project && dial
```

On first launch Dial asks which model to use. Then you tell it what you want.

## Why Dial

| What you get | How it works |
| --- | --- |
| **🧪 Evidence, not "done"** | After making changes, Dial runs the relevant tests and shows you the commands and results before it reports the work as finished. A failing test can be registered as a reproduction that must fail before the fix and pass after it. |
| **↩️ Review before undoing** | `/review files` lets you inspect checkpointed edits and keep or revert individual files. `/undo files` restores a checkpoint without rewinding the conversation, even after a restart. |
| **🛡️ Optional OS sandbox** | Commands run unconfined by default. With `sandbox.mode = "dev"` or `"strict"` on macOS and Linux/WSL2, shell commands run inside the OS sandbox (`sandbox-exec` or bubblewrap), with optional per-domain network rules. On Windows, `dev` runs commands, PowerShell included, at Low integrity so they can write only the project, and `strict` runs them in an AppContainer ([details](docs/windows.md#security)). If the sandbox is missing, commands are refused rather than run unprotected. A git guard stops subagents from running `reset --hard`, `clean -f` and similar commands that would throw away your uncommitted work. |
| **🧠 Any model, including fully local** | MLX on Apple Silicon, GGUF through llama.cpp, LM Studio, Ollama, any OpenAI-compatible endpoint, a hosted API key, or your Claude or ChatGPT/Codex subscription. If a local server is already running, first launch finds it and needs no API key. |
| **🎓 Teach your local model** | On Apple Silicon, Dial can optionally train LoRA adapters from your own sessions. A candidate is kept only if it passes held-out checks ([improvement](docs/improvement.md)). |
| **✋ Interruptible** | Send a message while it works: <kbd>Enter</kbd> steers the current task, and <kbd>Alt+Enter</kbd> queues the message for the next turn. |

## A closer look

<details>
<summary>When passing tests aren’t enough</summary>

<img src="docs/images/readme/hero.png" alt="Three tests pass, but Dial flags the results as stale." width="860">

In this separate run with a scripted model and real tests, Dial couldn’t confirm the checks covered the final files. Use <code>/evidence</code> to see why.
</details>

<table>
<tr>
<td width="50%" valign="top">
<img src="docs/images/readme/review.png" alt="Review file shows the checkpoint diff for src/slug.py, a warning that recorded checks may be stale, and options to keep or revert the edit.">
<p><b>Review, keep or revert.</b> <code>/review files</code> shows each changed file against its checkpoint, with the checks that ran. Keep it or revert it, one file at a time.</p>
</td>
<td width="50%" valign="top">
<img src="docs/images/readme/steer.png" alt="While Dial is still working, a new message is typed below its latest edit; the hint line offers Enter to send the note now and Ctrl+Q to send it after the turn">
<p><b>Steer or queue while it works.</b> Type while a turn runs. <kbd>Enter</kbd> sends a note to the current task, and <kbd>Alt+Enter</kbd> queues the message for the next turn.</p>
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="docs/images/readme/approval.png" alt="An Allow bash? prompt in Ask first mode, showing the exact command the verification wants to run, what undo can and cannot restore, and Allow once or Deny">
<p><b>You decide what runs.</b> In <code>ask</code> mode every command that isn't a read-only inspection waits for you, and the prompt says exactly what will run and what <code>/undo</code> can restore.</p>
</td>
<td width="50%" valign="top">
<img src="docs/images/readme/home.png" alt="Dial's terminal home screen shows the prompt, model, project, branch, approval mode and first steps.">
<p><b>A terminal home.</b> The model, project and branch are always visible. Press <code>F1</code> to search actions, <code>F2</code> to switch models, or <code>/</code> for commands.</p>
</td>
</tr>
</table>

## Dial Desktop

<div align="center">
<img src="docs/images/readme/desktop.png" alt="Dial Desktop collage: an empty new session over the ASCII Koi Pond background, the model picker with local and hosted models, and a color-coded Git diff in the Changes panel" width="860">
<br>
<sub>Koi Pond, model selection, and change review in Dial Desktop.</sub>
</div>

<br>

On macOS and graphical Linux the installer also sets up the
[Dial Desktop](https://dial.rootatlas.dev/desktop) app. It's the same agent in a native
window, with your chats side by side, approvals inline, and changes you can review before keeping them.

## Install

| Platform                              | Command                                                                              |
| ------------------------------------- | ------------------------------------------------------------------------------------ |
| macOS 13+, Linux (x86-64/arm64), WSL2 | `curl -fsSL https://dial.rootatlas.dev/install \| sh`                                |
| Windows (PowerShell)                  | `irm https://github.com/KiidxAtlas/dial/releases/latest/download/install.ps1 \| iex` |

`dial.rootatlas.dev/install` serves the website's installer. It installs the `dial` CLI by running
the release's own `install.sh`, and on macOS and graphical Linux it also installs
[Dial Desktop](https://dial.rootatlas.dev/desktop). For the CLI alone (a server, a
container, an SSH host), add `--cli`:

```sh
curl -fsSL https://dial.rootatlas.dev/install | sh -s -- --cli
```

On WSL2, musl Linux and Linux without a graphical session, the installer leaves Dial Desktop out
automatically. The Windows command above is the release's `install.ps1`, which installs the CLI only.

<details>
<summary><b>Requirements, other install methods and updates</b></summary>

<br>

You don't need Rust or bash: the installer is plain `sh` and checks release signatures with the
`ssh-keygen` already on your machine. Homebrew, Nix, Docker and source builds are also supported.
To update, run `dial update`. On Linux the optional sandbox needs `bubblewrap`.

Step-by-step commands for your platform are at
[dial.rootatlas.dev/install](https://dial.rootatlas.dev/install?cli). For all options and
requirements, see [docs/release-and-install.md](docs/release-and-install.md).

</details>

## Use it

```sh
dial                                  # open the terminal UI
dial "fix the failing test"           # start with a task
dial -p -y "summarize this repo"      # one-shot, prints the answer (for scripts)
dial -c                               # continue your last session
```

Inside Dial:

| Key or command          | What it does                 |
| ----------------------- | ---------------------------- |
| `/providers`, `/models` | Sign in and pick a model     |
| `/settings`             | Configure everything         |
| `Alt-K` or `F1`         | Search actions and commands  |
| `/review files`         | Review, keep or undo changes |
| `/help`                 | Commands and shortcuts       |

**Approval modes.** Use `/approval` to choose `ask`, `write`, `readonly`, `auto` (Full auto), or
`yolo`. Unlike Full auto, YOLO can execute tool calls recovered from model text without asking. An
interactive first run starts in `write`; `-p` and protocol runs default to `auto`. See
[configuration](docs/configuration.md).

**One writer per session.** The terminal runs its own engine. Dial Desktop launches its own engine,
and editors and scripts can launch one over [RPC or ACP](docs/rpc-and-acp.md). Close the session in
its current client before resuming it in another; the saved conversation has one writer at a time.

> [!TIP]
> Small local models (under about 7B parameters) often produce broken tool calls. If results are
> poor, try a larger model.

## Run from a checkout

From the repository root, `make cli` builds and runs the terminal UI; `make gui` launches
Desktop with the engine built from the same checkout. Neither replaces an installed copy.
See [Windows setup](docs/windows.md#run-an-unreleased-checkout) or the
[Desktop development prerequisites](apps/desktop/README.md#setup).

## Learn more

| Guide | What's inside |
| --- | --- |
| 🚀 [Quickstart](docs/quickstart.md) | Install to a reviewed, undoable fix in five minutes |
| 🧭 [Everyday Dial](docs/everyday.md) | Start, steer, review, undo and resume |
| ⚙️ [Configuration](docs/configuration.md) · [Choosing a model](docs/provider-catalog.md) | Settings, providers and models |
| 🧰 [Tools](docs/tools.md) · [Subagents](docs/subagents.md) · [MCP, hooks and skills](docs/extensibility.md) | What the agent can do, and how to extend it |
| 🔌 [Editor integration (RPC/ACP)](docs/rpc-and-acp.md) | Drive Dial from your editor or scripts |
| 📚 [All documentation](docs/README.md) | Everything else |

## Sponsor

<div align="center">
<table>
<tr>
<td align="center" width="860">
<br>

![Exa logo](https://exa.imgix.net/site/brand/exa-mark-email.png)

Sponsored by **Exa**, the search engine for AI. [Try Exa Search →](<https://exa.ai/?utm_source=github&utm_medium=readme&utm_campaign=oss_builder_grant&utm_content=oss_7f089d2aedc3e55e6cde05e93cbc747f>)

<sub>**Use it in Dial:** open **Settings → Web search** and add your Exa key, or run `dial auth key set`. By default, web search then tries Exa first.</sub>

</td>
</tr>
</table>
</div>

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and [ARCHITECTURE.md](ARCHITECTURE.md).

Questions, bug reports and things you built with Dial are welcome on the
[Dial Discord](https://discord.gg/HQGzquqX8G): chat in general, report problems in errors-and-issues,
share projects in showcase and follow releases in change-logs.

If Dial saves you time, you can [buy me a coffee](https://buymeacoffee.com/kiidxatlas).

MIT licensed; see [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES).

<!--
README screenshots (docs/images/readme/): the terminal images are the real `dial` 0.4.14 TUI,
recorded in a PTY against a scripted OpenAI-compatible endpoint in a throwaway project and replayed
byte-for-byte into xterm.js; some are cropped to whole terminal rows. desktop.png combines the
Koi Pond painter and three captures of the real Desktop frontend from `npm run preview:ui`:
the empty session, the model picker, and the Changes panel with a sample diff.
-->
