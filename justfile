set shell := ["bash", "-euo", "pipefail", "-c"]

# List available tasks.
default:
    @just --list

# Check the entire Rust workspace (CLI, Desktop, engine crates, xtask).
check:
    cargo check --workspace

# Pillar 1: Unified logic, contracts, frontend, SDK & Python tests.
test-logic *args:
    cargo xtask test-logic {{args}}

# Pillar 2: Native cross-platform behavior verification (CLI + Desktop).
test-behavior *args:
    cargo xtask test-behavior {{args}}

# Pillar 3: Build & cross-compile verification (Linux, Windows, macOS).
test-builds *args:
    cargo xtask test-builds {{args}}

# Generate TypeScript protocol, command, and Desktop IPC bindings from Rust.
codegen:
    cargo xtask codegen

# Verify generated TypeScript protocol, command, and Desktop IPC bindings are up to date.
codegen-check:
    cargo xtask codegen --check

# Validate cross-platform capability compatibility matrix.
compatibility:
    cargo xtask compatibility

# Run immutable-snapshot tool audit ledger + strict release gate.
tool-audit:
    cargo xtask tool-audit --strict

# Run architecture boundary, layering, layout, and empty-dir guards.
check-arch:
    cargo xtask check-arch

# Verify signing keys and installer scripts match infra/release/keys.json.
release-sync:
    cargo xtask release-sync --check

# Start Dial Desktop in development mode.
dev-desktop:
    pnpm --filter dial-desktop dev

# Preview or apply local build cleanup (`just clean --apply`).
clean *args:
    cargo xtask clean {{args}}

# Run the full 3-pillar pre-release verification suite (or `just preflight --quick`).
preflight *args:
    cargo xtask preflight {{args}}
