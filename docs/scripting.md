# Scripting Dial

`dial -p "…"` answers one request and exits. Every other `dial <command>` can also be used from a
script. `dial help scripting` and `dial help exit-codes` print a short version of this page.

## Output

Results go to stdout. Hints, progress, warnings and errors go to stderr, so a pipe receives only the
result. When stdout is not a terminal, Dial prints no colour, does not open a pager, and shows every
table column at full width.

| Option | Effect |
| --- | --- |
| `--color auto\|always\|never` | Colour. `auto` also respects `NO_COLOR`. |
| `--quiet` | Leave out hints. |
| `--verbose` | Add details such as full paths. |
| `--no-pager` | Print long output directly. Otherwise a terminal uses `$PAGER`, or `less`. |

Use `--json` rather than parsing tables. Table layout can change between releases. When a command
run with `--json` fails, it still prints one JSON object, `{"error": "…"}`, and exits non-zero.

```sh
dial sessions --json
dial config get approval --json
dial models --json
dial stats --since 7d --json
dial doctor --all --json
```

These commands print one JSON object with at least these keys. New keys can appear in any release, so
ignore the ones you do not know.

| Command | Keys |
| --- | --- |
| `dial sessions` | `sessions`, `total` |
| `dial config list` | `settings` |
| `dial config get approval` | `key`, `value` |
| `dial models status` | `models`, `memory_bytes`, `stats` |
| `dial skills` | `skills` |
| `dial skills installed` | `packages` |
| `dial skills search` | `registries`, each with `skills` or an `error` |
| `dial search` | `query`, `provider`, `answer`, `note`, `results` |
| `dial schedule` | `schedules` |
| `dial auth accounts` | `providers` |
| `dial stats` | `overall`, `by_model`, `by_project`, `by_tool` |
| `dial doctor` | `capabilities`, `notes`, `debuggers` |
| `dial doctor --report` | `text` |
| `dial lsp` | `candidates`, `sessions` |
| `dial images` | `count`, `bytes`, `store` |
| `dial rules` | `enabled`, `rules`, `warnings` |

`dial ps --json` prints an array instead, with one object per process.

## Asking a question

```sh
git diff | dial -p "explain this change"
dial -p "summarize README.md" --output-format json
dial -p "list the public functions" --output-schema functions.schema.json
dial -p "write release notes" -o notes.md
```

`--output-format json` prints one JSON object with the answer in `text`, and `error` when the run
failed. `--output-schema` requires the answer to be JSON that validates against that schema.

## Approvals

Dial does not prompt when there is no terminal. Approve named tools with `--allow edit,bash`, or
every tool with `--yes`. A command that would ask for confirmation, such as `dial sessions delete`,
fails and names the flag to add. Commands that remove one named thing accept `--dry-run`:
`sessions delete`, `schedule remove`, `skills remove`, `auth logout` and `config reset`.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Done. |
| 1 | A provider, a setting or the command itself failed. |
| 2 | Wrong usage. With `-p`, also an answer that is incomplete, blocked, needs input, was interrupted or does not match `--output-schema`. |
| 3 | With `-p`, a tool needed approval and did not have it. |
