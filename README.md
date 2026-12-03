<div align="center">

# dial

**A coding agent that checkpoints file edits, shows evidence before it says "done", and can confine
commands to an OS sandbox. It works with your own models or anyone else's.**

[![CI](https://github.com/KiidxAtlas/dial/actions/workflows/ci.yml/badge.svg)](https://github.com/KiidxAtlas/dial/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/KiidxAtlas/dial?sort=semver)](https://github.com/KiidxAtlas/dial/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

<img src="docs/images/home.png" alt="Dial's home screen: the dial wordmark, a centered composer asking what are we building, and the active model, project and branch" width="640">

</div>

```sh
curl -fsSL https://dial.rootatlas.dev/install | sh
cd your-project && dial
```

On first launch Dial asks which model to use. Then you tell it what you want.

## What makes it different

- **Optional OS sandbox.** Commands run unconfined by default. With `sandbox.mode = "dev"` or
  `"strict"` on macOS and Linux/WSL2, shell commands run inside the OS sandbox
  (`sandbox-exec` or bubblewrap), with optional per-domain network rules. On Windows, `dev`
  runs commands, PowerShell included, at Low integrity so they can write only the project, and
  `strict` runs them in an AppContainer ([details](docs/windows.md#security)). If the
  sandbox is missing, commands are refused rather than run unprotected. A git guard stops subagents from running
  `reset --hard`, `clean -f` and similar commands that would throw away your uncommitted work.
- **Review before undoing.** `/review files` lets you inspect checkpointed edits and keep or revert
  individual files. `/undo files` restores a checkpoint without rewinding the conversation, even after a restart.
- **Evidence, not "done".** After making changes, Dial runs the relevant tests and shows you the
  commands and results before it reports the work as finished.
- **Any model, including fully local.** MLX on Apple Silicon, GGUF through llama.cpp, LM Studio,
  Ollama, any OpenAI-compatible endpoint, a hosted API key, or your Claude or ChatGPT/Codex
  subscription. If a local server is already running, first launch finds it and needs no API key.
- **Teach your local model.** On Apple Silicon, Dial can optionally train LoRA adapters from your
  own sessions. A candidate is kept only if it passes held-out checks
  ([improvement](docs/improvement.md)).
- **Interruptible.** You can send a message while it works and choose whether to steer the current
  task or queue the message for later.

<table>
<tr>
<td width="50%"><img src="docs/images/work-evidence.png" alt="A turn showing the user's request, a cargo test run with 18 passed, and the agent's verified answer"><br><sub>Test results in the transcript</sub></td>
<td width="50%"><img src="docs/images/steering.png" alt="While Dial is working, a picker asks whether a new message should steer the task or be queued for after the turn"><br><sub>Steer or queue while it works</sub></td>
</tr>
</table>

## Install

| Platform                              | Command                                                                                     |
| ------------------------------------- | ------------------------------------------------------------------------------------------- |
| macOS 13+, Linux (x86-64/arm64), WSL2 | `curl -fsSL https://dial.rootatlas.dev/install \| sh`                                       |
| Windows (PowerShell)                  | `irm https://github.com/KiidxAtlas/dial/releases/latest/download/install.ps1 \| iex`        |

`dial.rootatlas.dev/install` serves the website's installer. It installs the `dial` CLI by running
the release's own `install.sh`, and on macOS and graphical Linux it also installs the
[Dial Desktop](https://github.com/KiidxAtlas/dial-desktop) app. For the CLI alone (a server, a
container, an SSH host), add `--cli`:

```sh
curl -fsSL https://dial.rootatlas.dev/install | sh -s -- --cli
```

On WSL2, musl Linux and Linux without a graphical session it leaves Dial Desktop out by itself.
The Windows command above is the release's `install.ps1`, which installs the CLI only.

You don't need Rust or bash: the installer is plain `sh` and checks release signatures with the
`ssh-keygen` already on your machine. Homebrew, Nix, Docker and source
builds are also supported. To update, run `dial update`. On Linux the optional sandbox needs `bubblewrap`.
Step-by-step commands for your platform are at [dial.rootatlas.dev/install](https://dial.rootatlas.dev/install?cli).
For all options and requirements, see [docs/release-and-install.md](docs/release-and-install.md).

## Use it

```sh
dial                                  # open the terminal UI
dial "fix the failing test"           # start with a task
dial -p -y "summarize this repo"      # one-shot, prints the answer (for scripts)
dial -c                               # continue your last session
```

The terminal runs its own engine. Dial Desktop launches its own engine, and editors and scripts
can launch one over [RPC or ACP](docs/rpc-and-acp.md). Close the session in its current client before
resuming it in another; the saved conversation has one writer at a time.

Inside Dial:

| Key or command          | What it does                 |
| ----------------------- | ---------------------------- |
| `/providers`, `/models` | Sign in and pick a model     |
| `/settings`             | Configure everything         |
| `Alt-K` or `F1`         | Search actions and commands  |
| `/review files`         | Review, keep or undo changes |
| `/help`                 | Commands and shortcuts       |

Use `/approval` to choose `ask`, `write`, `readonly`, `auto` (Full auto), or `yolo`. Unlike Full auto, YOLO can execute tool calls recovered from model text without asking. An interactive first run starts in `write`; `-p` and protocol runs default to `auto`. See [configuration](docs/configuration.md).

## Learn more

- [Quickstart](docs/quickstart.md): install to a reviewed, undoable fix in five minutes
- [Everyday Dial](docs/everyday.md): start, steer, review, undo and resume
- [Configuration](docs/configuration.md) and [choosing a model](docs/provider-catalog.md)
- [Tools](docs/tools.md), [subagents](docs/subagents.md), and [MCP, hooks and skills](docs/extensibility.md)
- [Editor integration (RPC/ACP)](docs/rpc-and-acp.md)
- [All documentation](docs/README.md)

Small local models (under about 7B parameters) often produce broken tool calls. If results are
poor, try a larger model.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and [ARCHITECTURE.md](ARCHITECTURE.md).

MIT licensed; see [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES).
