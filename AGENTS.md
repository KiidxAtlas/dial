# Agent and contributor working notes

Guidance for coding agents (and humans) changing this repository. [`ARCHITECTURE.md`](ARCHITECTURE.md)
is the authority for crate layers, module ownership and invariants; read it before structural changes.

## Layout in one paragraph

One Cargo workspace. The root package `dial` holds the binary, a facade library re-exporting every
crate, and the integration tests (`tests/integration`). Crates under `crates/` are layered
`dial-protocol` → `dial-build-info` → `dial-core` → `dial-llm` → `dial-storage` → `dial-tools` →
`dial-computer` → `dial-agent` → `dial-ui` → `dial-app`; a crate may depend only on lower layers.
`dial-client` is the separate Rust client for `dial rpc` and depends only on `dial-protocol`,
not engine crates.
`tests/integration/architecture.rs` enforces the layering and module rules.

## Repository rules and checks

The architecture suite enforces crate layers, module layout and out-of-line test bodies;
workspace lints enforce the configured Rust/Clippy ratchets. Configuration attributes are a
review convention backed by owning deserialization/validation tests, not a universal attribute scan.

- Unit tests never live inline in `src/`: prefer `#[cfg(test)] mod tests;` with the body in
  the sibling `tests.rs` (`foo.rs` → `foo/tests.rs`). Named out-of-line test modules are also
  supported; the guard follows their declared paths rather than requiring the name `tests`.
- Prefer labeled cases with shared setup for one behavior. For stateful flows, assert each
  transition; for bounded inputs, exercise the full domain when cheap. Keep distinct risks
  independently runnable and preserve any names selected by `tests/contracts/`. See
  `docs/rust-focused-tests.md` for migration and verification tiers.
- A module uses either `name.rs` + `name/` or `name/mod.rs`, never both.
- Default-backed configuration structs use `#[serde(default, deny_unknown_fields)]` with a
  `Default` impl. Required records and tagged representations retain their appropriate contracts.
  User-visible settings are declared once in `crates/dial-llm/src/config/schema/` and consumed by
  the UI, CLI and validation.
- Built-in tool parameter schemas are hashed into contract identities
  (`crates/dial-tools/src/tools/surface/contracts.rs`). An optional property whose absence keeps the
  old meaning must be listed in `ADDITIVE_PROPERTIES`, or sessions recorded under the old schema
  are refused on resume.
- Dependency versions are declared once in the root `[workspace.dependencies]`.

## Checks

```sh
cargo fmt --check
cargo build --locked --workspace --all-targets
make lint                      # clippy with the CI gate
make test-module MOD=llm::resilience::retry  # fast loop for one module (searches every crate; CRATE=dial-llm builds only that crate)
make test-integration          # integration test binary
make test                      # Rust workspace
make test-logic                # contracts, Rust, web and Python
make test-behavior             # platform behavior contracts
make test-nextest              # same suite under cargo-nextest, if installed (.config/nextest.toml)
make check-affected            # development checks for local changes vs HEAD (or BASE=<ref>)
make preflight-quick           # contracts, architecture and workspace check
make preflight                 # local logic, behavior and native builds; reuse matching stages
make preflight-fresh           # ignore prior stage successes
```

`make preflight` checks current files, so use a clean checkout to validate a commit.
With `make hooks`, branch pushes run the quick check by default. See
[`docs/release-and-install.md`](docs/release-and-install.md#checking-a-commit-locally-before-pushing).

Report the commands you actually ran. Tests that need a model, a display, a device or network are
optional tiers (`make test-mlx`, `make test-smoke`); never present a skipped tier as passing.

## Working conventions

- Implement features and fixes for Windows, Linux, and macOS, not just the development host.
  Prefer portable APIs. When a capability requires a specific OS or hardware, isolate that code
  and keep Dial usable elsewhere with a supported alternative or a clear unavailable state.
  Verify affected behavior on all three platforms where possible and report any platform not tested.
- Reuse existing owners and helpers; do not add a parallel pipeline for an existing concern.
- Keep changes focused. Preserve unrelated uncommitted work in the checkout.
- Keep the engine frontend-neutral. A feature's behaviour and validation live in its engine owner,
  not in a terminal handler; the TUI calls that owner. When other clients need it, expose it through
  `dial rpc` (with a `docs/rpc-schema.json` entry and a coded refusal) rather than through terminal
  output. Event payloads keep structured fields (ids, phases, outcomes, paths) next to readable
  text. See "Frontend boundary" in `ARCHITECTURE.md`.
- Every new terminal feature also gets an RPC method in the same change. Classify each new slash
  command in `crates/dial-app/src/rpc/parity.rs`; do not add commands to `TERMINAL_BASELINE` in
  `rpc/parity/tests.rs` to get a green run (that list may only shrink).
- Update the matching `docs/*.md` page for user-visible behaviour, and add an entry under
  `## [Unreleased]` in `CHANGELOG.md`.
- Never weaken a valid check, suppress a warning, or leave stubs to get a green run.
- New opt-in integrations and new built-in tools are paused until the headline benchmark score has
  a baseline; see "New integrations and tools are paused" in `CONTRIBUTING.md`. Fix, harden or
  remove existing ones instead. Do not raise the hosted core schema budget to fit new text.
- Secrets and per-project private state live outside the workspace (`crates/dial-llm/src/config/paths.rs`);
  never commit them or print them in logs or test output.

## Desktop interaction rules

Use the shared parts in the [Desktop design standard](apps/desktop/docs/design-standard.md); don't restyle a control for one screen.

- Start with the user's task. Count steps from the visible starting point; don't require a menu to repeat a button or a selector to confirm the only valid preview.
- Put the common action on the object, in place. Make hover actions keyboard reachable, and keep advanced alternatives discoverable without duplicating permanent controls.
- Give information one primary home. Summarize progress elsewhere only when useful; preserve accessible status, errors, evidence and cancellation.
- Keep the conversation primary. Secondary controls should yield space before the prompt, answer, Stop or active privacy indicators do. Expose capabilities when relevant, including on keyboard focus.
- Translate internal events into useful actions or outcomes. Preserve raw details on demand, distinguish receipts from current verification, and retire progress when work ends.
- Design for the thousandth conversation: bound initial rendering, keep older work searchable, and use the same ordering for visible rows and shortcuts. Never infer emptiness from a title.
- Preserve selection and position within the same context. Check the project, session, turn, path and comparison source before reusing state. Never silently substitute Git for a checkpoint.
- Prefer undo for low-risk reversible actions. Never infer permission, auto-submit a write, or skip confirmation for destructive or sensitive operations. If a choice is ambiguous, ask.
- Cover the shorter path and its ambiguous or unavailable counterpart; inspect narrow layouts and keyboard focus.
