# CLI style guide

For contributors changing what `dial <command>` prints. The shared code is
`crates/dial-app/src/cli/out.rs`; use it instead of formatting by hand.

## Where output goes

- The result goes to stdout. Hints, progress, warnings and errors go to stderr.
- A command that only reads accepts `--json`. Print it with `out::json`. Adding a key is fine; renaming
  or removing one breaks scripts. List the top-level keys in [Scripting](scripting.md).
- When stdout is not a terminal, print no colour and keep every table column.

## Words

- Start with the result. Say what happened, not what the code did.
- Use sentence case, short sentences and the same name for a thing in the shell and in chat.
- An error says what failed, then what to do next. Name the command or flag to use.
- Ask with `out::confirm`, so every question ends in `[y/N]` and `--yes` answers it.
- When a session is missing, use `session_ref::resolve_or_pick`: a terminal offers a list, a script gets an error.
- `apps/cli/src/fix.rs` offers the command that fixes a missing model, key or sign-in. It asks only in a terminal.
- An empty list says that it is empty and how to add the first item.
- Do not print internal names, debug values or raw JSON as prose.

## Verbs

| Verb | Use |
| --- | --- |
| `list` | Show many. It is also what the bare command does. |
| `show` | Show one in detail. |
| `add`, `remove` | Change a list that the user keeps. `remove` accepts `--dry-run`. |
| `delete` | Destroy stored data. It accepts `--dry-run`, asks first, and `--yes` skips the question. |
| `status` | Show the current state without changing it. |

Keep an old name as a hidden alias when renaming.

## Layout

- Use `out::table` for lists. It drops optional columns and shortens text on a narrow terminal.
- Use `out::prose` for sentences and `label: value` lines, and `out::hint` for the next step.
- Output fits 60 columns. Links and paths that are too long stay whole so they can be copied.
- Use `out::page` for output longer than a screen.

## Colour and symbols

Colour comes from a `Role`, never from a literal escape code. It repeats what the words say, so output
means the same without it. Do not use emoji.

## Checks

- `tests/integration/cli_output.rs` runs commands in a terminal at 60, 80 and 120 columns with and
  without colour, checks the JSON keys, and limits start-up time.
- `apps/cli/src/args/tests.rs` requires `--json` on commands that only read.
- `apps/cli/src/help/tests.rs` checks help and examples.
