CARGO ?= cargo
# Use PROFILE=release for shipping-equivalent optimization (opt-level 3, no cross-crate LTO).
PROFILE ?= local
# Keep builds and installation on the same persistent cache, including custom locations.
CARGO_TARGET_DIR ?= target
export CARGO_TARGET_DIR
PROFILE_DIR = $(if $(filter dev,$(PROFILE)),debug,$(PROFILE))
BUILD_DIR = $(CARGO_TARGET_DIR)/$(PROFILE_DIR)
# Native Cargo emits dial.exe on Windows, including when Make runs under Git Bash/MSYS.
DIAL_NAME = $(if $(filter Windows_NT,$(OS)),dial.exe,dial)
# Slim omits optional integrations; FEATURES can add individual capabilities back.
SLIM ?= 0
FEATURES ?=
CARGO_FEATURE_FLAGS = $(if $(filter 1,$(SLIM)),--no-default-features) $(if $(strip $(FEATURES)),--features "$(FEATURES)")
# TIMINGS=1 writes Cargo's HTML timing report (cargo-timings/) for `make build` and `make update`.
TIMINGS ?= 0
TIMINGS_FLAG = $(if $(filter 1,$(TIMINGS)),--timings)
INSTALL_DIR ?= $(shell path="$$(command -v $(DIAL_NAME) 2>/dev/null)"; if [ -n "$$path" ]; then dirname "$$path"; else printf '%s' "$(HOME)/.local/bin"; fi)
# Timestamped `dial.bak-*` copies kept per installed location by `make update` (newest first).
KEEP_BACKUPS ?= 3
# Checks never install dependencies or download models. Python tests report optional skips.
PYTHON ?= python3
NODE ?= node
PNPM ?= pnpm
TEST_PROFILE ?= dev
# Nextest's reporting profile is independent of Cargo's optimization profile.
NEXTEST_PROFILE ?= default
# CI splits the nextest suite across runners: e.g. NEXTEST_PARTITION=hash:1/2. Doctests run in the
# job that keeps NEXTEST_DOCTESTS=1, so a split never runs them twice or skips them.
NEXTEST_PARTITION ?=
NEXTEST_DOCTESTS ?= 1
DIAL ?= $(BUILD_DIR)/$(DIAL_NAME)

# Tests that run the embedded shell need a freshly built `dial` host (the test binary cannot act as
# one). HOST_RUN builds it with the same profile and features as the test command, smoke-checks it,
# and exports DIAL_EMBEDDED_SHELL_HOST for that command only; see scripts/embedded-host.py.
# Callers append `-- <cargo command>` after their feature flags.
HOST_RUN = $(PYTHON) scripts/embedded-host.py --cargo "$(CARGO)"


.DEFAULT_GOAL := help
.PHONY: cli gui
.PHONY: help update install build check test test-logic test-behavior test-builds test-lib test-integration test-module test-nextest lint test-drivers test-python test-bench-offline bench bench-headline bench-suite benchmark-local benchmark-sonnet benchmark-compare test-smoke preflight preflight-quick hooks
.PHONY: test-install test-packaging test-release-policy
.PHONY: check-affected preflight-fresh
.PHONY: release-check lint-deps clean
.PHONY: test-tool-audit audit-tools

help:
	@printf '%s\n' \
		'make update        Rebuild and replace the installed dial from this checkout (keeps KEEP_BACKUPS=3 backups)' \
		'make install       Same as update' \
		'make build         Build locally (SLIM=1 omits optional integrations; PROFILE=release for shipping; TIMINGS=1 writes a Cargo timing report)' \
		'make cli           Build and run the checkout CLI (ARGS="--version" forwards CLI arguments)' \
		'make gui           Build the checkout engine and launch Desktop in development mode' \
		'make clean         Remove build output (target/, idle session build dirs); skips dirs in use (DRY_RUN=1 lists only)' \
		'make check         Check Rust compilation' \
		'make test-logic    Pillar 1: unified logic, contracts, frontend, SDK and Python tests' \
		'make test-behavior Pillar 2: native cross-platform CLI and Desktop behavior verification' \
		'make test-builds   Pillar 3: Linux, Windows and macOS build/cross-compile verification' \
		'make check-affected   Check local changes vs HEAD (BASE=<ref> to include commits)' \
		'make preflight     Run or reuse matching local pre-release checks' \
		'make preflight-fresh  Rerun all stages without reusing receipts' \
		'make preflight-quick  Fast contracts, architecture and workspace compile gate' \
		'make test          Run the Rust workspace tests' \
		'make test-lib      Run every workspace crate'"'"'s library unit tests' \
		'make test-integration  Run the integration test binary (tests/integration)' \
		'make test-module MOD=llm::provider  Run lib tests under one module path (CRATE=dial-llm builds only that crate)' \
		'make bench         Pick a model and benchmark the installed dial (MODEL=, REPS=, SUITES=)' \
		'make lint          Run clippy with the CI lint gate' \
		'make lint-deps     Detect unused workspace dependencies (requires cargo-machete)' \
		'make test-install  Test the Unix release installer (Python cryptography required)' \
		'make test-packaging  Check distribution metadata and packaging contracts' \
		'make test-release-policy  Check publication authorization and version ordering' \
		'make release-check No-build source, packaging and release-policy checks (RELEASE_TAG=v0.3.0 optional)' \
		'make hooks         Run cargo xtask preflight automatically before every git push'

update:
	$(PYTHON) scripts/install-dev.py check --keep "$(KEEP_BACKUPS)"
	$(CARGO) build -p dial --bin dial --profile $(PROFILE) --locked $(TIMINGS_FLAG) $(CARGO_FEATURE_FLAGS)
	mkdir -p bin "$(INSTALL_DIR)"
	$(PYTHON) scripts/install-dev.py install --keep "$(KEEP_BACKUPS)" --build "$(BUILD_DIR)/$(DIAL_NAME)" --bin-target "bin/$(DIAL_NAME)" --install-dir "$(INSTALL_DIR)" --cargo-bin "$(HOME)/.cargo/bin/$(DIAL_NAME)"
	@active="$$(command -v $(DIAL_NAME) 2>/dev/null)"; \
	if [ -z "$$active" ] || ! cmp -s "$$active" "$(BUILD_DIR)/$(DIAL_NAME)"; then \
		printf 'ERROR: PATH selects %s, which differs from the installed worktree build.\n' "$$active" >&2; \
		exit 1; \
	fi
	@$(PYTHON) scripts/install-dev.py prune --keep "$(KEEP_BACKUPS)" --bin-target "bin/$(DIAL_NAME)" --install-dir "$(INSTALL_DIR)" --cargo-bin "$(HOME)/.cargo/bin/$(DIAL_NAME)"
	@printf 'Updated %s and %s\n' '$(CURDIR)/bin/$(DIAL_NAME)' '$(INSTALL_DIR)/$(DIAL_NAME)'
	@printf '%s\n' 'If your shell cached another dial path, run: hash -r (bash) or rehash (zsh).'


install: update

build:
	$(CARGO) build -p dial --bin dial --profile $(PROFILE) --locked $(TIMINGS_FLAG) $(CARGO_FEATURE_FLAGS)

cli: build
	"$(BUILD_DIR)/$(DIAL_NAME)" $(ARGS)

# Resolve the shared target directory before Tauri changes the working directory.
gui: build
	$(PNPM) install --frozen-lockfile
	@target_dir="$$(cd "$(CARGO_TARGET_DIR)" && pwd)" && cd apps/desktop && \
		CARGO_TARGET_DIR="$$target_dir" $(NODE) packaging/macos-guest/tauri.mjs dev -- --locked -- \
		--dial "$$target_dir/$(PROFILE_DIR)/$(DIAL_NAME)" "$(CURDIR)"

# Remove build output (target/, idle per-session .tmp/cargo-target dirs, preflight's cache).
# Directories used by a running Cargo build or live Dial session are skipped. DRY_RUN=1 lists only.
clean:
	$(PYTHON) scripts/clean.py --target-dir "$(CARGO_TARGET_DIR)" $(if $(filter 1,$(DRY_RUN)),--dry-run)

check:
	$(CARGO) check --locked --workspace $(CARGO_FEATURE_FLAGS)

test-logic:
	$(CARGO) xtask test-logic

test-behavior:
	$(CARGO) xtask test-behavior

test-builds:
	$(CARGO) xtask test-builds

test:
	$(HOST_RUN) --profile $(TEST_PROFILE) $(CARGO_FEATURE_FLAGS) -- $(CARGO) test --locked --workspace --no-fail-fast --profile $(TEST_PROFILE) $(CARGO_FEATURE_FLAGS)

test-lib:
	$(HOST_RUN) $(CARGO_FEATURE_FLAGS) -- $(CARGO) test --locked --workspace --lib $(CARGO_FEATURE_FLAGS)

test-integration:
	$(HOST_RUN) $(CARGO_FEATURE_FLAGS) -- $(CARGO) test --locked -p dial --test integration $(CARGO_FEATURE_FLAGS)

# Fast loop for one lib module: make test-module MOD=llm::provider (searches every workspace crate).
# Library tests without a dependency path to dial-tools cannot use its embedded shell.
# Keep the verified host for unknown or workspace-wide selections.
HOSTLESS_CRATES := dial-build-info dial-client dial-commands dial-config dial-core dial-daemon \
	dial-desktop dial-desktop-companion dial-hashline dial-json-repair dial-llm dial-local-ipc \
	dial-protocol dial-redact dial-storage dial-tool-calls
MODULE_HOST = $(if $(filter $(HOSTLESS_CRATES),$(CRATE)),,$(HOST_RUN) --profile $(TEST_PROFILE) $(CARGO_FEATURE_FLAGS) --)
test-module:
	@test -n "$(MOD)" || { printf '%s\n' 'Usage: make test-module MOD=llm::provider [CRATE=dial-llm]' >&2; exit 2; }
	$(MODULE_HOST) $(CARGO) test --locked --profile $(TEST_PROFILE) $(if $(strip $(CRATE)),-p $(CRATE),--workspace) --lib $(CARGO_FEATURE_FLAGS) $(MOD)

test-nextest:
	@command -v cargo-nextest >/dev/null 2>&1 || { printf '%s\n' 'cargo-nextest is not installed: https://nexte.st (or use make test)' >&2; exit 2; }
	$(HOST_RUN) --profile $(TEST_PROFILE) $(CARGO_FEATURE_FLAGS) -- $(CARGO) nextest run --locked --workspace --no-fail-fast --cargo-profile $(TEST_PROFILE) --profile $(NEXTEST_PROFILE) $(if $(NEXTEST_PARTITION),--partition $(NEXTEST_PARTITION)) $(CARGO_FEATURE_FLAGS)
	$(if $(filter 1,$(NEXTEST_DOCTESTS)),$(HOST_RUN) --profile $(TEST_PROFILE) $(CARGO_FEATURE_FLAGS) -- $(CARGO) test --locked --workspace --doc --profile $(TEST_PROFILE) $(CARGO_FEATURE_FLAGS),@echo 'doctests: run by another partition (NEXTEST_DOCTESTS=0)')

lint:
	$(CARGO) clippy --locked --workspace --all-targets $(CARGO_FEATURE_FLAGS) -- -D warnings

# Scope the audit to workspace manifests, not standalone benchmark/architecture fixtures.
# An absolute root manifest avoids cargo-machete 0.9.2's empty-parent path error.
lint-deps:
	$(CARGO) machete --skip-target-dir "$(CURDIR)/Cargo.toml" "$(CURDIR)/crates"

test-drivers:
	DIAL_TEST_PYTHON="$(PYTHON)" $(NODE) --test \
		'packages/viewers/src/**/*.test.cjs' \
		'crates/dial-computer/src/**/*.test.mjs' \
		'crates/dial-tools/src/**/*.test.cjs'

test-python:
	HF_HUB_OFFLINE=1 TRANSFORMERS_OFFLINE=1 $(PYTHON) -m pytest -rs runtimes/python
	$(PYTHON) -m unittest discover -s packages/sdk-python/tests

test-bench-offline:
	$(PYTHON) -m unittest discover -s examples/benchmarks -p 'test_*.py'

test-tool-audit:
	$(PYTHON) examples/benchmarks/tool_audit.py validate
	$(PYTHON) -m unittest discover -s examples/benchmarks -p 'test_tool_audit.py'

AUDIT_TIER ?= offline
AUDIT_OUT ?=
audit-tools:
	@test -n "$(AUDIT_OUT)" || { printf '%s\n' 'Set a new AUDIT_OUT under benchmarks/; existing evidence is never overwritten.' >&2; exit 2; }
	$(PYTHON) examples/benchmarks/tool_audit.py run --tier "$(AUDIT_TIER)" --out "$(AUDIT_OUT)"

# Headline task score: the fixed local-tasks suite, run against an already-loaded model. Reports
# go to a durable path under the target dir, never $TMPDIR, so an interrupted run keeps its
# progress journal. BASELINE compares against an earlier headline report (correctness first).
HEADLINE_PROFILES ?= examples/benchmarks/local-tasks-profiles.toml
HEADLINE_REPORT := $(CARGO_TARGET_DIR)/benchmarks/headline-$(shell date +%Y%m%d-%H%M%S).json
BASELINE ?=
bench-headline:
	@status=0; \
	"$(DIAL)" benchmark examples/benchmarks/local-tasks.toml --profiles "$(HEADLINE_PROFILES)" --report "$(HEADLINE_REPORT)" || status=$$?; \
	if [ -n "$(BASELINE)" ] && [ -f "$(HEADLINE_REPORT)" ]; then \
		$(PYTHON) examples/benchmarks/compare.py "$(BASELINE)" "$(HEADLINE_REPORT)" || status=1; \
	fi; \
	exit $$status

# One report across the existing suites for one build: see docs/benchmarks.md#one-command-suite-report.
# PROFILE is Cargo's build profile here, so a `PROFILE=*.toml` value is taken as the benchmark
# profile; BENCH_PROFILE is the unambiguous spelling. Harbor is opt-in (HARBOR=1, Claude quota).
DIAL_BIN ?=
BENCH_PROFILE ?= $(filter %.toml,$(PROFILE))
MODEL ?=
SUITES ?= local,efficiency,headline
HARBOR ?= 0
REPS ?=
DRY_RUN ?= 0
REQUIRE_BASELINE ?= 0
BENCH_BUDGET ?= default
bench-suite:
	DIAL_BIN="$(DIAL_BIN)" BENCH_PROFILE="$(BENCH_PROFILE)" MODEL="$(MODEL)" SUITES="$(SUITES)" \
	HARBOR="$(HARBOR)" REPS="$(REPS)" BASELINE="$(BASELINE)" HEADLINE_PROFILES="$(HEADLINE_PROFILES)" \
	REQUIRE_BASELINE="$(REQUIRE_BASELINE)" BENCH_BUDGET="$(BENCH_BUDGET)" \
	$(PYTHON) examples/benchmarks/bench_suite.py $(if $(filter 1,$(DRY_RUN)),--dry-run)

# Pick a model and benchmark the `dial` on PATH without building: see docs/benchmarks.md#make-bench.
# MODEL= skips the picker. Results go to benchmarks/results/<time>-<model>/.
bench:
	@DIAL_BIN="$(DIAL_BIN)" MODEL="$(MODEL)" SUITES="$(if $(filter file,$(origin SUITES)),,$(SUITES))" REPS="$(REPS)" \
	BASELINE="$(BASELINE)" $(PYTHON) examples/benchmarks/bench.py $(if $(filter 1,$(DRY_RUN)),--dry-run)

# Select required benchmark tiers from changed files (git diff HEAD by default).
bench-select:
	$(PYTHON) examples/benchmarks/regression_gate.py select

# Local LM Studio model vs Anthropic Sonnet on one shared profile (same suites, REPS, deadline and
# context budget): see docs/benchmarks.md#local-vs-sonnet. MODEL picks the loaded LM Studio model
# (local) or the Sonnet version/ID (sonnet, default 5.5). benchmark-sonnet spends Anthropic quota.
benchmark-local benchmark-sonnet: benchmark-%:
	DIAL_BIN="$(DIAL_BIN)" MODEL="$(MODEL)" SUITES="$(SUITES)" REPS="$(REPS)" BASELINE="$(BASELINE)" \
	$(PYTHON) examples/benchmarks/bench_suite.py --target $* $(if $(filter 1,$(DRY_RUN)),--dry-run)

# Side by side: the newest completed local and sonnet reports (LOCAL_REPORT=/SONNET_REPORT= pin dirs).
LOCAL_REPORT ?=
SONNET_REPORT ?=
benchmark-compare:
	LOCAL_REPORT="$(LOCAL_REPORT)" SONNET_REPORT="$(SONNET_REPORT)" $(PYTHON) examples/benchmarks/bench_targets.py compare

test-install:
	bash scripts/test-install.sh

test-packaging:
	$(PYTHON) scripts/test-packaging.py
	$(PYTHON) scripts/test-prepare-node.py
	$(PYTHON) scripts/test-prepare-python.py
	$(PYTHON) scripts/check-packaging.py

test-release-policy:
	$(PYTHON) scripts/test-release-policy.py

# No compilation, dependency installation, network, staging or publication. Aggregate cheap
# failures so callers see all prerequisites before deciding to run an expensive tier.
RELEASE_TAG ?=
release-check:
	@status=0; \
	$(PYTHON) scripts/release-policy.py check $(if $(RELEASE_TAG),"$(RELEASE_TAG)") || status=1; \
	$(PYTHON) scripts/check-packaging.py || status=1; \
	$(PYTHON) scripts/release-policy.py tools || status=1; \
	for script in scripts/release.sh scripts/release-candidate-run.sh; do bash -n "$$script" || status=1; done; \
	exit $$status

# Deliberately no build prerequisite: test exactly the artifact selected by DIAL.
test-smoke:
	$(PYTHON) scripts/check-artifact.py --dial "$(DIAL)"
	$(PYTHON) examples/benchmarks/profile_offer_smoke.py --dial "$(DIAL)"
	$(PYTHON) examples/benchmarks/smoke.py --dial "$(DIAL)" --suite recovery --machine-repetitions 2

preflight:
	$(CARGO) xtask preflight

preflight-fresh:
	$(CARGO) xtask preflight --fresh

check-affected:
	$(CARGO) xtask preflight --affected --base "$(or $(BASE),HEAD)"

preflight-quick:
	$(CARGO) xtask preflight --quick

hooks:
	git config core.hooksPath .githooks
	@printf '%s\n' 'pre-push now runs cargo xtask preflight; use DIAL_PREFLIGHT=quick git push for contracts+check or DIAL_PREFLIGHT=skip git push to bypass once.'
