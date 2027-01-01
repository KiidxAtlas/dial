# Release and installation

## Release-readiness checklist

- Review and commit intended changes before running `make preflight` in a clean checkout.
  It checks the current files, including uncommitted work. Use another worktree rather than
  discarding unrelated edits. Review version-specific release notes before tagging.
- Before shipping the Desktop feedback prompt, verify that `dial-web` serves `POST /api/feedback`
  with `DIAL_FEEDBACK_DISCORD_WEBHOOK` set only on the server for a staff-only channel.
  Send a labeled test from **Settings → Updates → Send feedback…** in a native build and
  confirm the message appears there. The browser preview simulates success. Never put the
  webhook in `DIAL_FEEDBACK_URL`; that override is for testing a replacement API endpoint.
- Keep the source scaffold separate from local state. `apps/`, `crates/`, `packages/`, `runtimes/`
  and `assets/` contain implementation and bundled resources; `tests/` and `examples/` contain
  regression coverage and runnable examples; `scripts/`, `.github/` and `Formula/` own release
  and check tooling. The root manifests, lockfile, licenses and platform packaging are required.
- Benchmark reports and `scratch/` experiments are disposable local output, not release inputs.
  Git and Docker exclusions keep them out of new source changes and container build contexts.
  A local cleanup must preserve installed environments, build caches, private Dial state,
  unfinished plans and unrelated work unless their removal is separately approved.
- Confirm required main/tag protections, signing-environment reviewers and secret scoping in
  GitHub. Local workflow files cannot establish repository settings or successful publication.
- Run applicable native-platform and optional integration tiers explicitly. Host tests and
  cross-compilation do not verify Linux confinement, Windows runtime behavior, native desktop
  capture/input, live providers, remote SSH or collaboration interoperability.
- Verify the published archive signatures and container digest signature/provenance/SBOM.
  Hosted signing/publication and bit-for-bit reproducibility require independent acceptance;
  standalone archives do not yet have equivalent provenance/SBOM attestations. CI Python tools
  use the transitive, hashed `scripts/requirements-ci.lock`. The Nix input is pinned to an immutable
  revision, but still needs a genuine resolver-generated `flake.lock` and native Nix acceptance.

### Native terminal and saved-journal qualification

Use the exact candidate for each supported release OS, with `DIAL_CANDIDATE_BIN` set to the
absolute executable path and `DIAL_CANDIDATE_SHA256` to its verified lowercase executable SHA-256
(not the archive hash). Run the applicable command from the engine checkout on a matching native
runner and require one executed, passing test per command:

| Platform | Command |
| --- | --- |
| Linux and macOS | `cargo test --locked --test integration terminal_lifecycle::exact_candidate_terminal_approval -- --ignored --exact --nocapture` |
| Windows x64 and Arm64 (ConPTY) | `cargo test --locked --test integration terminal_windows::candidate_private_interactive_conpty -- --ignored --exact --nocapture` |

The fixtures use disposable state and a scripted loopback provider. They check denial without a
file write; the ConPTY test also checks typed input, streaming and reopening without replay. Record
the executable digest, native OS/build, architecture and result. A source-built CI pass or
cross-check is not exact-candidate evidence, and these tests do not qualify native Desktop or
package installation.

For saved-journal rollback on each release OS, also set `DIAL_ROLLBACK_BIN` and
`DIAL_ROLLBACK_SHA256` to the signature-verified prior executable and its lowercase executable
SHA-256. Run each exact ignored fixture and require one passing test:

```sh
cargo test --locked --test integration cli_print::release_rollback::legacy_binary_continues_candidate_journal_and_candidate_recovers_original_receipt -- --ignored --exact --nocapture
cargo test --locked --test integration cli_print::release_rollback::prior_binary_refuses_future_journal_without_repair_or_fallback -- --ignored --exact
```

The first fixture refuses identical executable bytes, verifies the executable pair before and
after recovery, and checks continuation and receipt recovery after an idle shutdown. The second
checks that the prior CLI refuses a future-schema journal without truncating even a torn tail,
creating another journal, or sending a prompt. Both use disposable state; neither tests package
installation or downgrade.

### Combined engine and Desktop releases

Push only `vX.Y.Z` for a coordinated release. After publishing the engine, the workflow
checks `apps/desktop/package.json` at that commit. A different version means engine-only.
For matching versions, `apps/desktop/packaging/engine/VERSION` must pin `vX.Y.Z`. The job
creates `desktop-vX.Y.Z` at the same commit and dispatches **Desktop Release** on that tag.
Check that separate run for signing and publication; dispatch alone does not publish the app.
The CLI remains GitHub’s latest release.

For Desktop alone, push `desktop-vX.Y.Z` as before. Automation never replaces an existing
tag. If dispatch fails after tag creation, verify the tag points to the intended commit and
no Desktop run or published release exists, then run
`gh workflow run desktop-release.yml --ref desktop-vX.Y.Z -f tag=vX.Y.Z`.

### Windows publisher signing

CI candidates remain unsigned. On release tags one job in the protected `windows-signing`
environment signs and verifies both Windows architectures before their ZIPs enter the manifest.
Restrict that GitHub environment to `v*` and `desktop-v*` tags and configure required reviewers. On the Entra
release app add a GitHub federated credential for this repository and that environment;
assign **Artifact Signing Certificate Profile Signer** on `rootatlas` / `dial-desktop`.
Set environment variables `AZURE_CLIENT_ID`, `AZURE_TENANT_ID`, `AZURE_SUBSCRIPTION_ID`,
`AZURE_SIGNING_ENDPOINT` (the signing account's regional HTTPS endpoint) and
`AZURE_SIGNING_PUBLISHER` (the exact certificate common name). No client secret is needed.

### Bundled execution runtime and installed-feature gate

Release binaries embed target-specific Node and CPython runtimes alongside the shell and utilities.
The executable remains the installation/update unit. Default `eval.node`, `browser.node`, and the
computer worker prefer bundled Node. Python Eval uses bundled CPython when no project environment or
explicit interpreter override is selected. The stdlib is included, not third-party project packages,
Chromium or other toolchains. Eval's launcher note identifies this stdlib-only Python so the
agent can use the project's Python in the shell for dependencies.
Node is extracted to Dial’s private cache and verified on reuse.
CPython is extracted to a fresh private directory held for the interpreter’s lifetime. A broken
payload is an error, not a reason to silently switch interpreters.

When no `python3` resolves on the `bash` PATH, Dial puts the bundled CPython (stdlib only) after
every PATH entry for `bash` and `bg` commands, as `python3` and `python`, and the prompt's shell
language line names it. A project or system Python always wins; builds without the bundled
runtime are unchanged.

`runtimes/node/manifest.json` pins Node's version, target archive and SHA-256. Release builds
run `scripts/prepare-node.py --target <triple> --output <directory>` and set
`DIAL_BUNDLED_NODE_DIR` to that directory before Cargo runs. Archive bytes are verified before
extracting only the executable and its license. Source builds without this input keep the
existing host-Node/embedded-JavaScript fallback; builds do not download a runtime implicitly.
To refresh the pin, review upstream checksum inputs and license, update every target together,
then rerun payload tests and native installed-artifact checks. ARM64 musl uses the explicitly
pinned Node unofficial-builds artifact; other targets use nodejs.org artifacts. Musl Node needs
the system `libstdc++` and `libgcc` packages, which the Alpine release gate installs explicitly.

`runtimes/python/manifest.json` pins each CPython archive. Run `scripts/prepare-python.py --target
<triple> --output <directory>` (optionally `--archive <local-file>` for an offline build), then set
`DIAL_BUNDLED_PYTHON_DIR` to the prepared directory for Cargo. Preparation checks the upstream
checksum; Cargo checks the target, size and uncompressed SHA-256 before embedding the payload.
`dial __installed-smoke --require-bundled-python` runs a Python Eval cell that reads a saved regex,
compares Python's exact positive and negative results, and checks the interpreter version. For an
offline Harbor checkout build, prefetch the pinned archive to `target/python-archives/<triple>.tar.gz`;
the checkout build wrapper verifies it before Cargo runs. The task image needs no shell Python.
Cross-compilation alone does not prove that the installed interpreter runs.

The internal `dial __installed-smoke --require-bundled-node` probe verifies the runtime version,
starts the real computer worker, exchanges ping/pong messages and requires a bounded close
acknowledgement. It needs no model, network, desktop permissions or desktop input. Release
artifact checks run it with an empty PATH, poisoned Node injection variables and fresh Dial
state, then repeat against the same cache. Musl probes run in Alpine, not against a glibc host.
Passing this gate proves worker loading and transport, not actual desktop capture/input,
browser downloads or live-provider behavior. Native-platform execution is still required;
cross-compilation and workflow definitions alone do not establish a successful release.

### Known platform limits

Portable Unix process-group signalling remains best-effort against PID reuse. General storage
retention policy and native accessibility/terminal compatibility require separate owner checks;
historical report pass counts do not establish current release readiness.

### Dependency reproducibility

`scripts/requirements-ci.txt` owns direct portable test dependencies. CI installs the generated
`scripts/requirements-ci.lock` with `pip --require-hashes`; use that lock to prepare local Python.
Regenerate intentionally with:

```sh
uv pip compile scripts/requirements-ci.txt --python-version 3.12 --generate-hashes --universal --output-file scripts/requirements-ci.lock
```

Review the lock diff and run the Python, installer and benchmark contracts after updates.
This lock covers CI tooling, not the optional MLX worker (`runtimes/python/pyproject.toml`) or
operator-installed extensions. Their separate environments must not be called fully reproducible.

`flake.nix` pins nixpkgs to an immutable commit rather than a moving branch. On a Nix-enabled host,
run `nix flake lock`, review and stage `flake.lock`, then run `nix flake check` and `nix build`.
Do not fabricate a NAR hash or treat source inspection as native Nix acceptance.

### Hosted settings acceptance

A repository owner must configure and verify `main` and release-tag protections, repository
rulesets, and reviewer/deployment-branch restrictions for the `release-signing` environment
before publication. Missing required protections are release blockers; workflow files alone
cannot establish the current hosted settings. See [Release signing inputs](#release-signing-inputs).

## Install a release

The supported release installer is the asset `install.sh` on macOS and Linux.
`dial.rootatlas.dev/install` gives terminal clients (curl, wget) the website's own installer script,
not that asset. The website's script downloads the latest release's `install.sh` and runs it, so the
CLI is installed and verified exactly as described below. Unless told otherwise it then installs
the [Dial Desktop](https://dial.rootatlas.dev/desktop) app as well:

```sh
# The CLI, plus Dial Desktop on macOS and graphical Linux:
curl -fsSL https://dial.rootatlas.dev/install | sh
# The CLI only (servers, containers, SSH hosts):
curl -fsSL https://dial.rootatlas.dev/install | sh -s -- --cli
# The release asset itself, which installs the CLI only:
curl -fsSL https://github.com/KiidxAtlas/dial/releases/latest/download/install.sh | sh
```

The website's script leaves Dial Desktop out by itself on WSL2, on musl Linux and on Linux without
a graphical session (`DISPLAY`, `WAYLAND_DISPLAY`, `XDG_CURRENT_DESKTOP` and `DESKTOP_SESSION` all
unset); `--cli` or `DIAL_CLI_ONLY=1` leaves it out everywhere. A version argument and the
environment variables described below (`DIAL_INSTALL_DIR`, `DIAL_NO_MODIFY_PATH` and the rest) are
passed on to the release's `install.sh`. On Windows, `irm https://dial.rootatlas.dev/install | iex`
is likewise the website's script and installs the CLI and Dial Desktop; the release's `install.ps1`
installs the CLI only.

`install.sh` is POSIX `sh` (dash, busybox ash, bash and zsh all run it); bash is not required.

Published targets are `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-gnu`, `aarch64-unknown-linux-musl`, `x86_64-pc-windows-msvc`, and `aarch64-pc-windows-msvc`. The Windows archives are `dial-<tag>-<target>.zip` containing `dial.exe`; install with the release's `install.ps1` in Windows PowerShell 5.1 or PowerShell 7 (one-line commands in [windows.md](windows.md)).

On Linux, target selection prefers the active libc reported by `ldd`; installing musl development
tools on a glibc host does not switch that host to the musl build. Loader presence is a fallback
only when `ldd` is unavailable.

The published installers (`install.sh` and `install.ps1`) embed the release's Ed25519 public key,
select the host target, and check the archive digest against `SHA256SUMS` before extraction.
Both verify the signed manifest. `install.sh` tries OpenSSH `ssh-keygen` 8.1+ first
(`DIAL_SSH_KEYGEN`; it ships with macOS and most Linux distributions, so usually nothing extra is
needed), then OpenSSL 3 (on `PATH`, Homebrew's `openssl@3`, or `DIAL_OPENSSL`), then Python with
`cryptography` (`DIAL_PYTHON`). OpenSSL and Python also cover older releases published without
`SHA256SUMS.sshsig`. If none can verify, it refuses installation unless
`DIAL_ALLOW_UNSIGNED_INSTALL=1` explicitly opts into checksum-only verification.
`install.sh` installs into `~/.local/bin` (override with `DIAL_INSTALL_DIR`), validates the binary
version before and after activation, and restores the previous executable if activation fails.
When the directory is not on `PATH`, it appends one `export PATH=…` line (`fish_add_path` for fish)
to the login shell's profile (`~/.zshrc`, `~/.bash_profile` on macOS bash, `~/.bashrc` on Linux bash,
otherwise `~/.profile`), once; `DIAL_NO_MODIFY_PATH=1` prints the line instead. For a pinned
version, pass a tag such as `v0.2.2`: `curl -fsSL https://dial.rootatlas.dev/install | sh -s -- v0.2.2`. Release archives include
`LICENSE`, `THIRD_PARTY_NOTICES`, and the Silver/Unscii font notices.

Only in Dial Desktop 0.4.9, **What’s new** appears above an idle conversation. Choose a highlight
to open its settings, or dismiss the overview for this version on this device. Revisit it in
**Settings → Updates**. Opening a highlight does not enable capture or download a model.

`dial update` (or `/update` inside the interactive terminal, followed by `/restart`) updates Dial the way it was installed. For installer copies it checks the GitHub latest release (or `dial update --version 0.1.1`, `/update 0.1.1`). If you already run that release it says so and stops; an explicit `--version` can reinstall or downgrade. The updater verifies the signed manifest and asset digest, stages the candidate on the install filesystem, and checks its `--version` before activation. It holds `.dial-update.lock` until the installed executable passes a second `--version` check or recovery finishes.

**Settings → Updates** separates the Desktop app, engine and managed runtimes. For a combined
update, resolve any engine failure before retrying; Desktop won't proceed to restart on that failure.
The app and `dial update` show bytes as they arrive, plus a percentage when the total is known.
100% means that transfer is complete, not that verification, installation or restart succeeded.
Package managers can report only the current step; check the active engine with `dial --version`.

On Unix, the updater saves a digest-verified rollback copy, renames the candidate over the active executable, and syncs the directory. On Windows, it requests a filesystem replacement with a backup rather than scheduling a PowerShell swap after exit. If Windows denies replacement because a file is in use, close programs holding the executable or backup and retry. On either platform, a failed post-install check triggers rollback. If restoration also fails, the error names the backup for manual recovery.

`dial update --check` only reports: whether a newer release exists, and how `dial update` would install it. It changes nothing. `dial update --check --json` prints one JSON object for frontends (Dial Desktop runs it to offer engine updates):

```json
{"current":"0.3.10","latest":"0.3.11","update_available":true,"installation":"installer","method":"release","can_update":true,"update_command":"dial update","error":null}
```

`installation` is `installer`, `homebrew`, `cargo`, `nix` or `pacman`; `method` is `release`, `package_manager`, `checkout` or `manual`. When `can_update` is false, `update_command` says what to do instead. If GitHub cannot be reached, `latest` is `null`, `update_available` is false, `error` says why, and the command still exits 0 so the reply always parses. Fields are only ever added. `--check` cannot be combined with `--version`.

Other installations are updated by their owners, which `dial update` runs for you:

- **Homebrew** runs `brew upgrade dial` (`--version` is refused; the formula pins the version), then checks the linked binary's `--version`: an unchanged version is an error when GitHub has a newer release, and otherwise it reports Dial is up to date.
- **Cargo** runs `cargo install --locked --git https://github.com/KiidxAtlas/dial dial`, because Dial is not published on crates.io; `--version` adds `--tag v<version>`. It also checks the installed binary's `--version` after the command finishes; with `--version`, that must be the version you asked for.
- **Source builds** carry no release verification key. If the checkout the binary was built from still exists, `dial update` refuses when tracked files have uncommitted changes, runs `git pull --ff-only` there (so a diverged branch is never merged), and then runs `make update`, which rebuilds and reinstalls with its usual backups. If the build already matches the checkout's commit and was clean, it stops without rebuilding. `--version` is refused; check out a tag and run `make update` instead. This applies to a source build in `~/.cargo/bin` too, since `make update` refreshes that copy. Without the checkout, `dial update` refuses before downloading anything and points to the signed release installer.
  On Windows a running checkout build cannot safely replace itself. `dial update` leaves the checkout untouched. Close Dial, then run `git pull --ff-only && make update` in the checkout from a POSIX shell with GNU Make and Python 3 (for example Git Bash). The development installer uses `dial.exe` for every managed copy.
- **Nix** is not changed; update the dial flake input and rebuild.
- **Arch Linux**: when pacman owns `/usr/bin/dial`, Dial does not replace it, even for a signed build. Update `dial-bin` with your AUR helper or rebuild and install the updated PKGBUILD with `makepkg -si`. A manual copy that pacman reports as unowned is still treated as an installer copy. If the ownership query fails unexpectedly, fix pacman before attempting a self-update.

### Update notices

The interactive terminal checks the GitHub latest release in the background, at most once a day, and shows a muted line above the composer when a newer version exists, for example ``Dial 0.2.7 is available (you have 0.2.6) · run `/update` ``. The line stays pinned for five minutes per release; after that the release is remembered as seen and the notice remains only in `/inbox`. It names `/update` for every installation that command can update (installer, Homebrew, Cargo and source builds with their checkout); externally managed Nix and pacman installs, and source builds whose checkout is gone, get the manual instruction instead. The last answer is cached in `dial-release-check` in Dial's user directory, so the notice shows at once on later launches, including offline ones. Failed checks are silent and wait for the next day. No check runs in strict sandbox mode or with `sandbox.allow_network = false`, and print, JSON, RPC and ACP modes never show the notice. Nothing is installed automatically.

### Which build am I running?

`dial --version` shows the compiled revision and whether the sources differed from it at build
time. `dial --build-info` prints JSON with the target, profile, build time and executable path.
Neither reads configuration or contacts a model. Builds without Git metadata report `unknown`;
release and archive builders can set `DIAL_BUILD_REVISION` and `SOURCE_DATE_EPOCH` explicitly.

## Release signing inputs

The workflow intentionally fails closed until repository signing inputs are configured. Set:

- `DIAL_RELEASE_SIGNING_KEY` as a secret scoped to the **`release-signing` environment**, containing an OpenSSL-readable Ed25519 private key in PEM format. Never commit or print it.
- `DIAL_RELEASE_PUBLIC_KEY` as a GitHub Actions variable containing the matching raw 32-byte Ed25519 public key, base64 encoded. Release binaries embed this value at compile time.
- `DIAL_RELEASE_PUBLIC_KEY_PEM` as a GitHub Actions variable containing the matching public key in PEM format. The published installer embeds it; the signing job derives and compares the raw key to the signing key before signing.

Configure required reviewers and restrict deployment tags on `release-signing` in GitHub's
repository settings. The workflow's `environment:` declaration does **not** establish these
protections by itself. Protect `main` and release tags, require reviewed pull requests and CI,
and keep signing secrets unavailable to other jobs. Repository-owner configuration is required.

The isolated read-only signing job signs the exact `SHA256SUMS` bytes with Ed25519 and
publishes the base64-encoded detached signature as `SHA256SUMS.sig`, plus an OpenSSH-format
`SHA256SUMS.sshsig`. Its temporary private-key file is owner-only and shredded on exit, and
again by an `if: always()` step that runs even when the signing step was killed before its exit
trap. A separate least-privilege publishing job, which never receives the key, checks every
artifact against `SHA256SUMS` and the signature against `DIAL_RELEASE_PUBLIC_KEY_PEM` before it
publishes them. Missing or mismatched values fail the release; no example or generated signing
key is trusted by production code.

Tags must be ancestors of `main`, with a completed successful **push-to-main** CI run for
the exact tagged SHA; pull-request CI does not authorize publication. Preparation runs concurrently;
`release-publish.yml` serializes publication, package metadata and container updates together.
An older stable tag may publish versioned artifacts but cannot move GitHub, Homebrew or
container `latest` backwards. Container builds request BuildKit provenance and an SBOM,
then sign and verify the immutable image digest with pinned Cosign using GitHub OIDC.
The installer action is commit-pinned and verifies its pinned Cosign binary's checksum.
These workflow steps have not established a successful hosted signing run locally and do not
provide provenance/SBOM for the standalone release archives.

To verify a published container, resolve its digest and use the exact release tag identity
(replace `vX.Y.Z` and `sha256:…`):

```sh
cosign verify --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  --certificate-identity 'https://github.com/KiidxAtlas/dial/.github/workflows/release-publish.yml@refs/tags/vX.Y.Z' \
  'ghcr.io/kiidxatlas/dial@sha256:…'
```

This identity names the reusable publishing workflow (`job_workflow_ref` in the OIDC token),
not its caller. Releases from before the publication-workflow split used `release.yml` instead;
select the exact workflow in the tagged source rather than accepting an identity wildcard.

An attestation or signature is not proof that the image is safe. Verify the expected repository,
workflow, tag and digest; do not accept an arbitrary GitHub-issued certificate identity.

For local use of the source-tree installers, provide the trusted public PEM before invoking them: `install.sh` reads `DIAL_RELEASE_PUBLIC_KEY`, and `scripts/install.ps1` reads `DIAL_RELEASE_PUBLIC_KEY_PEM`. Each refuses to proceed without it.

## Library crates on crates.io

Four standalone libraries live under `crates/` and are versioned separately from Dial (each starts at `0.1.0`): `dial-json-repair`, `dial-redact`, `dial-tool-calls` and `dial-hashline`. They depend on no engine crate; Dial consumes them through `path` workspace dependencies that also carry a `version`, so the published and in-tree code are the same files.

Before publishing, commit the tree (do not use `--allow-dirty` for a real upload) and check every package together, which resolves `dial-tool-calls` against the local `dial-json-repair`:

```sh
cargo publish --dry-run -p dial-json-repair -p dial-redact -p dial-tool-calls -p dial-hashline
```

Then publish with a crates.io token (`cargo login`). `dial-json-repair` must go before `dial-tool-calls`; the other two have no order:

```sh
cargo publish -p dial-json-repair -p dial-redact -p dial-tool-calls -p dial-hashline
```

A published version cannot be replaced, only yanked. For a later release, bump the crate's `version` and the matching `version` in the root `[workspace.dependencies]` entry in the same change.

## Other distribution channels

The Homebrew formula is in `Formula/dial.rb`. Install it from this repository's tap:

```sh
brew tap kiidxatlas/dial https://github.com/KiidxAtlas/dial
brew install dial
```

For Desktop and the CLI together on macOS, use `brew install --cask dial-desktop` after tapping the repository. Desktop releases update independently: publish the cask version and both archive checksums to the tap before users run `brew update && brew upgrade --cask dial-desktop`. The CLI formula is upgraded with `brew upgrade dial`.

After a release is published, the release workflow verifies the signed `SHA256SUMS`, regenerates `Formula/dial.rb` and the AUR `dial-bin` metadata with `scripts/update-formula.py`, and opens a `release-packaging/<tag>` pull request. With the optional `RELEASE_PACKAGING_TOKEN` repository secret (a fine-grained personal access token or GitHub App token with **Contents** and **Pull requests** write access to this repository), CI starts normally and the release job requests GitHub auto-merge. The repository must have **Allow auto-merge** enabled. GitHub merges only when `main`'s required checks and other branch rules are satisfied; the release job links to the PR without waiting for CI. Without the secret, the job opens the PR and reports the manual steps: approve the waiting CI run, then merge once the checks pass. If the checks fail, the PR stays open; the published binaries are unaffected.

When the optional `DISCORD_RELEASE_WEBHOOK` repository secret holds a Discord webhook URL (created under the server's #change-logs channel › Edit Channel › Integrations › Webhooks), each newest stable release is also announced there with its CHANGELOG notes, trimmed to Discord's embed limit with a link to the full release page. A missing webhook or a Discord error only skips the announcement with a warning; it never fails the release. To announce a release that is already published (one from before the webhook existed, or whose post failed), run the **Announce release on Discord** workflow from the Actions tab with its tag, or `gh workflow run announce-release.yml -f tag=v0.4.12`; it refuses drafts and pre-releases. `scripts/announce-release.py <tag> --dry-run` prints the message without sending it.

Submission-ready definitions for the AUR (`dial-bin`) and homebrew-core are in [`infra/packaging/`](../infra/packaging/README.md). The Nix flake is `flake.nix`; the Docker image is built from `Dockerfile` and published to `ghcr.io/kiidxatlas/dial` on releases. Pin versions or image digests for reproducible deployment. The container runs interactively or one-shot; mount the project directory and persistent Dial state explicitly. [`docs/docker.md`](docker.md) has the `docker run` and Compose recipes, the sandbox options Bubblewrap needs, and Docker Model Runner setup.

To build the container locally, pass the source revision explicitly because `.dockerignore`
excludes Git metadata:

```sh
docker build --build-arg DIAL_BUILD_REVISION="$(git rev-parse HEAD)" \
  --build-arg SOURCE_DATE_EPOCH="$(git show -s --format=%ct HEAD)" -t dial .
```

The release workflow does not compile Dial again for the image. It verifies the signed manifest
and Linux x86-64 GNU archive, stages only its binary and notices with `scripts/stage-container.py`,
and assembles `Dockerfile.release` for `linux/amd64`. The binary retains the candidate's exact
source identity and embedded update key. The source-building `Dockerfile` remains available for
local development and CI. Published images are smoke-tested, then signed by immutable digest.

### Release speed and measurement

Main CI builds all eight unsigned archives in parallel with its tests while the version is still
untagged. A tag promotes those exact-commit archives after CI succeeds; absent, expired or
public-key-mismatched candidates trigger a full rebuild. The tag gate reports which path it chose.
The optional rebuild may be skipped without skipping publication after successful signing.
Only publication and downstream `latest` updates share the release queue, so a slow candidate
build no longer holds up another tag's validation or preparation. Signing protections, archive
checks, native tests and version ordering remain required. Portable Unix installer tests run in
main CI rather than once for each of the six Unix candidate targets; each archive still gets its
own format/runtime smoke checks, and Windows retains its archive-backed installer checks.

Full CI runs web/Python, lint/contracts, native behavior, cross checks and Rust compilation
in parallel. **Compile Rust tests** builds one locked workspace Nextest archive with Cargo's
`ci` profile and runs doctests once. Two Linux jobs extract the same archive and execute
complementary hash partitions with Nextest's `ci` profile. They upload `junit.xml` as
`test-timings-<partition>-<attempt>` even on test failures. The archive expires after one
day: rerun all jobs if it expires. Compare compile, upload, download and test times, not
only test execution. The archive is local to the workflow run, never release evidence.
Native CI groups library targets by surface in one Cargo build and validates the selected
tests per package. The CLI and integration targets retain separate Cargo invocations. The
inspected macOS CI run `42935891367` spent 646 seconds in Nextest; its settings tiny-terminal grid
test took 86 seconds. Those historical measurements are not a promised speedup or current
acceptance. Locally, `make test-nextest TEST_PROFILE=ci NEXTEST_PROFILE=ci` produces the same JUnit
report under `target/nextest/ci/` (or the selected `CARGO_TARGET_DIR`); add
`NEXTEST_PARTITION=hash:1/2 NEXTEST_DOCTESTS=0` to reproduce one partition.

Profiling the unchanged 961-size settings grid found repeated linear scans of the original
settings declarations. Original locations are now indexed once, and the normal settings view
does not compute learning-only membership. Three local runs on the same Apple Silicon host
reduced the grid's median from 7.65 to 2.21 seconds (3.46×); all dimensions and modes remain
covered. Other activity on this shared host was not independently ruled out; these are indicative
local test timings, not an isolated benchmark or a measured reduction in hosted CI duration.

Optional repository variables `DIAL_MACOS_RUNNER`, `DIAL_WINDOWS_RUNNER` and `DIAL_LINUX_RUNNER`
select faster GitHub-hosted runner labels for push jobs. Linux applies to lint, archive,
test shards, Linux behavior, cross checks and the source image. Leave unset for the defaults.
Use compatible images and architectures: Apple Silicon `macos-15`, x86-64 `windows-2025` or
x86-64 `ubuntu-22.04` with the same workspace paths for compiled tests. PRs use default labels.
Provisioning/billing and access to larger runners require repository-owner configuration; these
variables do not provision runners. Larger runners are billed even for public repositories;
confirm account eligibility and a budget before selecting one. Do not point them at persistent
self-hosted machines
without a separately reviewed isolation and cleanup policy. Compare queue time separately from
job execution time, and do not assume that consolidating parallel targets on one cross-builder
will reduce wall-clock time. Intel macOS already cross-compiles on Apple Silicon with Rosetta
smoke coverage; cross-compilation does not replace native Linux/Windows runtime tests.

The manual **Release optimization benchmark** workflow compares cold, full-featured thin-LTO
and no-LTO builds on native macOS ARM and Linux x86-64 runners. It never signs or publishes.
It records build seconds, binary bytes, binary SHA-256, compiler/source identity, seven warmed
`--help` startup samples and their median, plus Cargo HTML timings, then runs artifact/recovery
smoke tests. It deliberately restores no build cache. Repeat the workflow before drawing timing
conclusions; startup measurements are not representative of all agent workloads.

A single native Apple Silicon/macOS cold-build comparison with Rust 1.99.0 and a dirty snapshot
of `99ad369` measured 132.4 seconds with thin LTO and 136.4 seconds without it. Both binaries
passed artifact and recovery smoke checks; their sizes were 147.7 MB and 145.3 MB respectively.
Another session reported overlapping benchmark processes during both builds, so these are
shared-host observations, not an isolated LTO comparison. The approximately 3% difference
does not establish an improvement from disabling LTO on a cold build.

Cold builds are not what release candidate jobs pay: they restore a full-match dependency cache
and rebuild only the workspace crates, which took 11 to 17 minutes per target in CI with thin LTO.
Measured that way (dependencies warm, every workspace crate invalidated, Rust 1.99.0, `44047903`,
Apple Silicon shared with other sessions), the rebuild took 150 seconds with thin LTO and 105
seconds without it; binaries were 176.6 MB and 174.9 MB, and warmed `--version`/`--help` timings
did not differ beyond run-to-run noise. Raising codegen units to 64 was slower (175 seconds) and
larger (182.0 MB). The shipping profile therefore uses `lto = false` (crate-local thin LTO only),
keeping opt-level 3, 16 codegen units and stripping.

For a local measurement on a native host (set the matching target triple):

```sh
python3 scripts/benchmark-release.py --target aarch64-apple-darwin --lto thin --output target/benchmark-thin.json
python3 scripts/benchmark-release.py --target aarch64-apple-darwin --lto off --output target/benchmark-off.json
```

Each variant has a separate target directory. Use a new `--target-dir` for each cold measurement;
reusing it measures a cached build. Do not clear someone else's caches or benchmark during other
builds. Local preflight can reuse successful stages; its result does not replace
the exact-commit hosted main-CI publication gate.

## Build from source

Install the pinned Rust toolchain from `rust-toolchain.toml` and run `cargo build --release --locked -p dial` for shipping optimization. `make build` and `make update` default to the optimized `local` profile (incremental compilation, no LTO); pass `PROFILE=release` for shipping-equivalent builds (opt-level 3, no cross-crate LTO). `make update` rebuilds from the checkout, backs up existing binaries, and retains only the three newest backups at each managed location. `make check`, `make test-lib`, and `make test-module MOD=module::path` provide narrower development checks; `make test` retains the full Rust suite. CI builds and tests with the `ci` profile (unoptimized, no debug info) and caches Rust dependencies separately for test, lint, and release jobs. Main CI builds unsigned candidates alongside tests; the tag workflow requires a completed successful push-to-main CI run for the exact tagged commit before fallback builds, signing or publication. Python tests run under pytest in CI; optional model/runtime dependencies are separate from the Rust executable.

For a focused check, use `make test-module CRATE=dial-llm MOD=llm::provider`. Crates below the embedded shell skip building the CLI host. For one-off checks in a fresh target directory, add `TEST_PROFILE=ci` to avoid incremental caches and debug symbols. Stick with the default profile for repeated edits: switching profiles in an existing cache builds a second set of artifacts.

`make test-python` and `make test-release-policy` check the selected `PYTHON` interpreter before
starting their suites. Missing or broken `pytest`/`cryptography` imports fail with the interpreter
path and setup command, rather than a partial run or an optional-dependency skip. To use the
pinned portable test environment without modifying system Python:

```sh
uv run --no-project --python 3.12 --with-requirements scripts/requirements-ci.lock \
  make test-python test-release-policy
```

An existing prepared environment can be selected with `make PYTHON=/path/to/python ...`.
The test targets never install packages automatically; add `--offline` to `uv run` when its
interpreter and pinned dependencies are already cached. Optional MLX/model checks remain
separate and report their unavailable prerequisites.

Unix subprocess creation shares one pipe/fork guard for ordinary, detached and process-group
children. This prevents concurrent core spawns from retaining unrelated output-pipe writers on
macOS, where close-on-exec pipe creation is not atomic. Cancellation still kills the owned process
group and bounds output draining; output is marked incomplete if EOF cannot be observed.

## Platform installation details

Release targets are **macOS 13+ on Apple Silicon (arm64) or Intel (x86-64)**, **Linux x86-64
and arm64 (glibc or musl; Ubuntu 22.04 or newer)**, and **native Windows x86-64 and arm64**
(`dial-<tag>-<target>.zip`, installed with the release's `install.ps1` in PowerShell). Linux builds
also run under WSL2 on the matching architecture. No Rust compiler or source checkout is needed
for prebuilt releases. Download the archive for your platform
and the release's `SHA256SUMS` and `SHA256SUMS.sig` files from
[GitHub Releases](https://github.com/KiidxAtlas/dial/releases).

For the terminal installer (add `-s -- --cli` after `sh` to leave out the Dial Desktop app; see
[Install a release](#install-a-release)):

```sh
curl -fsSL https://dial.rootatlas.dev/install | sh
dial
```

When GitHub CLI is installed and signed in, the installer downloads through it; otherwise it uses
plain HTTPS. Complete the platform prerequisites below before installing.

The installer verifies the Ed25519 signature on `SHA256SUMS` against the embedded release public key, using OpenSSH `ssh-keygen`, OpenSSL 3, or Python `cryptography`, then verifies the archive's SHA-256. It refuses to proceed without verification unless `DIAL_ALLOW_UNSIGNED_INSTALL=1` explicitly requests checksum-only installation. `install.ps1` verifies the signed manifest with its embedded key too.
Run `sh install.sh v0.1.1` (or `… | sh -s -- v0.1.1`) to select a specific release. On Windows, run the release's `install.ps1` in PowerShell for the native `dial.exe` (commands in [windows.md](windows.md)), or run the Linux commands in your WSL2 Ubuntu terminal; the PowerShell command in the WSL2 section below installs WSL2 first.

### macOS (Apple Silicon or Intel)

In the download directory (replace `v0.1.1` with the release you downloaded):

```sh
version=v0.1.1
# Apple Silicon: aarch64-apple-darwin; Intel: x86_64-apple-darwin
target=aarch64-apple-darwin
grep "  dial-$version-$target.tar.gz$" SHA256SUMS | shasum -a 256 -c -   # after verifying SHA256SUMS.sig as scripts/install.sh does
tar -xzf "dial-$version-$target.tar.gz"
mkdir -p "$HOME/.local/bin"
install -m 755 "dial-$version-$target/dial" "$HOME/.local/bin/dial"
export PATH="$HOME/.local/bin:$PATH"
dial --version
```

Stop if checksum verification fails. Add `export PATH="$HOME/.local/bin:$PATH"`
to your shell configuration (usually `~/.zshrc`) to keep Dial on your PATH.
To update, repeat with a newer release and restart any running Dial sessions.
The macOS executable is not Apple Developer ID code-signed or notarized; the signed Ed25519
manifest authenticates archive digests separately. If macOS blocks execution, review your
system's security prompt rather than disabling Gatekeeper globally.

Hosted providers need an account/API key configured through first-run setup, but
do not need Python. Local MLX inference is **macOS/Apple Silicon only** and
additionally requires `uv`, network access for runtime/model downloads, and sufficient memory for the selected model. The
Python worker is embedded in the binary; no repository checkout is needed.

### Windows through WSL2 / Linux x86-64

On Windows, install **WSL2 with Ubuntu 22.04 or newer**, using PowerShell as
administrator if it is not already installed:

```powershell
wsl --install -d Ubuntu-22.04
```

Restart if prompted and create your normal Ubuntu user. For confinement, disable
Windows executable interop in this Ubuntu distribution: edit `/etc/wsl.conf` with
`sudoedit`, preserving existing settings, and add or update:

```ini
[interop]
enabled=false
appendWindowsPath=false
```

Then run `wsl --shutdown` from PowerShell and reopen Ubuntu. This affects that
distribution's ability to launch Windows executables, not Windows itself. Dial
refuses sandboxed commands while Windows interop remains enabled, rather than
letting a Windows process escape Linux confinement.

In Ubuntu (or native Linux), install the sandbox and certificates:

```sh
sudo apt-get update
sudo apt-get install -y bubblewrap ca-certificates
```

Download the Linux archive and checksum into a Linux directory, then:

```sh
version=v0.1.1
grep "  dial-$version-x86_64-unknown-linux-gnu.tar.gz$" SHA256SUMS | sha256sum -c -   # after verifying SHA256SUMS.sig as scripts/install.sh does
tar -xzf "dial-$version-x86_64-unknown-linux-gnu.tar.gz"
mkdir -p "$HOME/.local/bin"
install -m 755 "dial-$version-x86_64-unknown-linux-gnu/dial" "$HOME/.local/bin/dial"
export PATH="$HOME/.local/bin:$PATH"
dial --version
```

Stop if checksum verification fails. Add the PATH export to `~/.bashrc`. Keep your
checkout and Dial's home/state on the Linux filesystem (for example `~/code`),
not the Windows-mounted drive, and run Dial as your normal user, never with sudo.
Choose a hosted provider in first-run setup or `/providers`; local MLX is unavailable on Intel Macs and Linux/WSL2.
An OpenAI-compatible server running elsewhere can also be configured as an endpoint.

Linux/WSL2 commands require working unprivileged user namespaces. Dial runs a real
filesystem and network enforcement probe; missing or blocked bubblewrap disables
command execution with an error, never an unsandboxed fallback. Linux Dev mode is
deliberately stricter than macOS Dev mode: only the system runtime, workspace and
explicit `sandbox.extra_write` directories are visible. Host home directories,
IPC sockets and Windows drives are not exposed wholesale. Secret/denied paths
overlapping any exposed tree are refused; keep secrets outside allowed trees.
Toolchains must be installed in system paths or inside the project/explicit allowed
directories. Do not allow your entire home directory just to expose a toolchain.

### Build from source and development builds

With Rust and a C toolchain installed (Xcode Command Line Tools on macOS;
`build-essential` on Ubuntu), clone this repository and run:

```sh
make update
cd ~/code/my-project
dial                                  # native terminal UI; first run opens model/provider setup
dial "fix the failing test in src/lib.rs"   # interactive, opening with a message
dial -p -y "summarize this repo"      # one-shot; prints the answer (use -y or --approval auto for tools that change things)
dial -c                               # continue the latest session   (-r <id-prefix> to pick one)
```

To rebuild after changing this checkout, run `make update` here (or `make -C /path/to/dial update`).
This runs `cargo build -p dial --bin dial --profile local --locked`: an incremental build at lower optimization than the shipping profile. Dependencies stay optimized at level 2; Dial itself uses level 1 and more parallel codegen to reduce rebuild time. Published releases and `cargo install` use the release profile. It copies the binary to `bin/dial` in this checkout (git-ignored), and installs it over the `dial` your PATH resolves to (or `~/.local/bin/dial` if none), also refreshing `~/.cargo/bin/dial` when present. Previous copies are kept as `dial.bak-<stamp>` (three most recent). Use `make update PROFILE=release` for shipping-equivalent optimization.
`cargo install --path . --locked` remains available when you specifically want a release build
installed into Cargo's bin directory instead. `command -v dial` shows which copy your terminal
will run, and `make help` lists the other build and check targets. Restart any running dial
session afterward. See `ARCHITECTURE.md` for the module layout.

For a faster development loop, use `make check` for compilation checks,
`make test-lib` for library unit tests, or `make test-module MOD=llm::provider`
for a single module (a module path is required; add `CRATE=dial-llm` to build only that
crate's test binary instead of every crate's). `make test-integration` runs the
process/API fixtures; `make test` still runs the full Rust suite. Tests use the
usual dev profile, so these commands share its build cache. `make build` uses the
optimized `local` profile; its first build creates a separate cache in
`target/local`, with subsequent edits benefiting from incremental compilation.

`make test-module CRATE=…` skips the CLI host build for libraries outside the
`dial-tools` dependency chain, such as `dial-hashline`. Workspace and shell-capable
test targets build a matching `dial` executable and set `DIAL_EMBEDDED_SHELL_HOST`
for the test process, because the default embedded shell re-executes Dial, not the Rust test
harness. Keep that override when invoking Cargo tests directly; use a freshly built host with
the same features. CI workspace nextest shards use the executable Cargo builds for CLI
integration tests instead of compiling a separate host first. Native contract runs still
build the standalone host explicitly.
This does not install or replace your running Dial binary.

For a failure on one platform, dispatch only that platform on a **pushed** branch.
Use `linux`, `macos`, or `windows` for native behavior, or `windows-review-smoke`
for just the Windows Desktop review/restore check:

```sh
gh workflow run ci.yml --ref BRANCH -f scope=macos
gh workflow run ci.yml --ref BRANCH -f scope=windows-review-smoke
```

These dispatches skip unrelated jobs and have a separate result. They cannot satisfy
required PR checks or release admission. Use a new dispatch after pushing a fix;
rerunning a failed job tests the original commit. On the same commit, use **Re-run
failed jobs** rather than dispatching the full suite.

PRs from `release/*` always require Linux, macOS and Windows native behavior before
merge, even for changes that would otherwise take a lightweight route. Changes to CI
routing or the native review smoke test also select all three platforms. Other full-route
PRs run Linux and list macOS and Windows as skipped in the **CI result** summary, not
as passing jobs. Use `full-ci` before the next push to include all platforms. Within a
platform job, a failed CLI check does not hide Desktop failures if setup succeeded.

Only changes to the root `README.md` or regular PNG files directly under `docs/images/readme/`
can take the README route. That route checks local references and decodes screenshots; it skips
builds, native tests, and push-triggered CodeQL. It applies to PRs and main pushes where GitHub's
previous tip matches the checked-out commit's first parent (including merge and squash commits).
Top-level Markdown pages in `docs/` (except the Rust-tested `benchmarks.md`) can also take
a documentation route, alone or with README changes. The link check covers these pages.
Neither lightweight documentation route qualifies for release. Scheduled and manual CodeQL still run.

PRs changing only Desktop CSS under `apps/desktop/src` run web checks; Python-only edits to
SDK modules, tests or examples run Python and the Rust plugin SDK integration tests. Both
keep compatibility and README checks. Main keeps full CI and CodeQL for those code changes.
The Docker router skips these non-image inputs. Other mixed changes, Rust edits, unknown
inputs, batched or forced pushes and uncertain comparisons keep full CI. Apply `full-ci`
before the next PR push to force the complete suite, including native and Docker checks.

On other pushes to `main`, CI looks for a successful run of this workflow on the merged PR's
test merge commit. It verifies both parents and the exact Git tree, then reuses the README,
logic, Linux behavior, and cross-build checks. It also reuses macOS or Windows behavior only
if that platform's test steps ran and passed; otherwise it runs them on `main`. The **CI result**
summary links to the reused run. Missing or expired evidence, a different tree or base, a forced
push, or a change to the workflow falls back to running checks. Same-repository PRs qualify;
fork PRs and ambiguous matches keep the full main checks. CodeQL runs independently.
An exact-commit main CI result with verified reused coverage still qualifies for release; this
does not make PR build artifacts eligible for release signing.

On `main`, CI runs rather than reuses pre-merge checks when Rust manifests, lockfiles, Cargo
configuration, or the Rust toolchain change. This refreshes the shared Rust caches; PRs only
restore them. To refresh stale caches on demand, run `gh workflow run ci.yml --ref main -f scope=full`.
Manual runs cannot cancel push CI and do not substitute for release-required push evidence.
If a PR needed a partial retry, `main` may rerun its checks; use **Re-run all jobs** for a
complete attempt that can be reused. Rust cache steps report exact matches in job summaries;
a non-exact match may still restore a fallback. Lint and archive use distinct caches, and
the test shards extract compiled binaries instead of restoring Cargo dependency caches.

The source container workflow checks the actual Git diff, including source edits that leave the
lockfile unchanged. Compose-only changes validate the default configuration and sandbox override
without building the image. The release image is still checked by its own workflow.

For branch protection, first confirm that **CI result** reports on both a README-only and a full
PR. Then require **CI result** from GitHub Actions in the main ruleset instead of the individual
logic, cross-build, and behavior jobs. Keep the PR and up-to-date requirements. Do not require
**Focused smoke result**. The result summary says which checks ran; an unexpected skip fails it.

After the first full run on the pushed workflow, compare it to the baseline from the
same repository: `python3 scripts/ci-timings.py 47490899878 NEW_RUN_ID`. Compare
time until the first failure, wall time and total (unweighted) runner minutes
separately. A faster wall time alone doesn't mean the run used fewer runner minutes.

### Faster builds and optional integrations

```sh
make update                         # all capabilities, faster local compilation
make update SLIM=1                  # omit optional integrations
make update SLIM=1 FEATURES=aws      # slim, but keep the AWS credential chain / SigV4
make build SLIM=1 FEATURES=desktop   # slim, but keep native desktop control
make check SLIM=1                   # typecheck the same feature selection
```

Default builds retain voice, embedded shell, embedded JavaScript, the heavy `read` decoders
(`data-formats`: Parquet/Arrow, RAR, executables and object files), native desktop control and
AWS support. Slim builds omit these optional integrations, retaining the external shell, browser,
coding tools, the other document readers and non-AWS model providers. Without `data-formats`
(parquet and arrow alone are roughly 120 MB of build output) a slim build compiles noticeably
less and keeps a smaller cache. Bedrock bearer-token authentication remains
available; AWS credential-chain/SigV4 authentication requires `FEATURES=aws`. Native
desktop operations require `FEATURES=desktop`; the `voice`, `embedded-shell`, `embedded-js` and
`data-formats` features can also be restored individually. Use a quoted, comma-separated list for several,
for example `FEATURES='aws,desktop'`. Missing optional capabilities report an explicit
error rather than silently succeeding. Select the same flags on subsequent updates.
The slim CLI does not require Tokio. Cargo adds it for `aws`, `embedded-shell` or the Linux
`desktop` backend. To inspect the slim dependency graph independently of workspace tests, run
`cargo tree --locked -p dial --no-default-features -e normal,build`.
On macOS the slim CLI selects only the AppKit and Foundation features needed for
clipboard images and file URLs. Enabling desktop capture brings in broader bindings via `xcap`.
The embedded shell uses the local Brush patches described in `vendor/brush-core/DIAL.md`
and `vendor/brush-parser/DIAL.md`; snapshot tests are not production dependencies.
Native-only desktop helpers are compiled only with a supported desktop backend (or
their unit tests), so slim builds do not produce unused-native-code warnings.

`make build TIMINGS=1` (or `make update TIMINGS=1`) also writes Cargo's timing report to
`target/cargo-timings/cargo-timing.html`; it is off by default so routine builds do not
accumulate reports. Keep `target` between builds: the first build
of a profile or feature selection compiles its dependencies, and switching toolchains
or features can invalidate cached work. `CARGO_TARGET_DIR=/path/to/cache make update`
uses that persistent cache for both compilation and installation; its timing report
is under that directory instead. No clean step or toolchain update is part of `make update`.

Reducing build storage and rebuild time:

- `make clean` removes build output from this checkout: `target/` (or `CARGO_TARGET_DIR`), the
  per-session `.tmp/cargo-target/<session>` directories and preflight's `.tmp/preflight/target`.
  Existing Cargo build and artifact locks (including the default release benchmark cache) and
  live Dial session leases cause the directory to be skipped and reported. Avoid starting new
  builds during cleanup. Sources, Git worktrees, installed binaries outside build output, and
  `~/.cargo/registry` are not removed. Copy any reports you want to retain out of `target/` first.
  `make clean DRY_RUN=1` lists paths and sizes without creating lease files. The next build after
  a clean recompiles every dependency.
- Each build profile keeps its own full dependency cache. `make test` uses `dev` and `make build`
  uses `local`, so a typical checkout holds two. `make test-rust TEST_PROFILE=ci` reuses CI's
  smaller profile (no debug info, no incremental cache) at the cost of panic line numbers and
  incremental test rebuilds.
- Commands Dial runs build into a per-session `.tmp/cargo-target/<session>` directory (see
  [shell](shell.md#per-session-cargo-build-output)), so concurrent sessions each hold a copy of
  compiled dependencies. If you rarely run sessions in parallel, start Dial with an explicit
  `CARGO_TARGET_DIR` to share one cache; alternatively install a compiler cache such as
  [sccache](https://github.com/mozilla/sccache) and set `RUSTC_WRAPPER=sccache` so separate
  target directories and worktrees reuse compiled dependencies.
- Cargo's download cache (`~/.cargo/registry`) grows with every dependency version ever
  fetched; a tool such as `cargo cache --autoclean` (from the `cargo-cache` crate) trims it.

For a compile-only, unoptimized development binary, use `make build PROFILE=dev`.

For local MLX you can also prepare the runtime and model explicitly:
`dial setup -m mlx-community/Qwen2.5-7B-Instruct-4bit` (requires `uv`).
Discovery itself does not download weights. Selecting an uncached local model and submitting a
prompt resolves its weights; a missing default MLX runtime gets an installation confirmation.

### Publishing a release (maintainers)

Release preparation, verification and publication are separate:

```sh
scripts/release.sh 0.3.0          # metadata only; no build, stage, commit or tag
make release-check              # aggregate cheap source/tooling errors; no compilation
# Review, then commit and push main separately, only when authorized.
# Run the applicable expensive checks and wait for successful push-to-main CI.
scripts/release.sh 0.3.0 --tag    # explicit annotated tag of the already-tested commit
# Push only when publication is authorized:
git push origin v0.3.0
```

Preparation accepts a dirty checkout, sets the inherited workspace version, rolls nonempty
Unreleased notes into the dated version section, and refreshes only workspace lock entries
with offline Cargo resolution. It also repairs the Unreleased comparison and missing release
reference links, preserving historical commit links. Duplicate or malformed references are refused
before source edits. Repeating preparation, even at the current version, repairs link drift
without rolling the notes twice. `make test-packaging` and `make release-check` detect reference drift.
Preparation never compiles or silently downloads dependencies. An offline resolution failure leaves
the metadata edits available for inspection and retry; it does not certify a prepared tree.

`make release-check RELEASE_TAG=v0.3.0` checks stable tag/version agreement, inherited member
versions, local lock entries, exact nonempty release notes, packaging consistency, both release
shell scripts and required local commands/Python imports. It reports independent blockers in
one pass. It does not validate Cargo's complete dependency graph or Rust types and is not a
replacement for compilation, Clippy, native tests, artifact smoke checks or hosted acceptance.
Use Python 3.12 with the pinned check dependencies, for example:

```sh
uv run --no-project --python 3.12 --with-requirements scripts/requirements-ci.lock make release-check
```

`--tag` requires clean `main`, matching `origin/main`, passing no-build checks and completed
successful CI for that exact source: either the **push-to-main CI run for the commit** or the CI
run of the **merged pull request whose tested and built tree is identical** (see below), checked
with `gh`. It does not bump, commit, compile or push main. `--tag --push` additionally pushes the
tag; bare `--push` and the old `--no-check` bypass are refused. The workflow independently repeats
admission.

CI's shared no-build readiness/format job gates every compiling matrix and the container build.
While the workspace version has no tag, CI also calls `release-build.yml` to compile unsigned
candidates for all eight release targets **in parallel with the test/lint jobs**, on main pushes
and on pull requests from this repository (version-bump PRs in practice). A pull request records
candidates only when the merge with main that CI tests has the same tree as the PR head that is
built; a PR that is behind main gets none. Main skips the rebuild when a merged PR's CI already
recorded candidates for the same tree. Candidate jobs validate public keys, package and smoke-test
every archive, and record the built commit, its source tree, the version and the embedded public
key. They receive no private signing key or protected environment access. All candidate jobs must
succeed for that CI run to pass; this uses more concurrent runner capacity on release-bound
pushes, so queue time still depends on the account's concurrency allowance.

The tag workflow first looks for a pull request from this repository, merged into main with a
merge commit (its head is an ancestor of the tag), whose head has the tagged commit's tree and whose
newest successful CI run recorded candidates for that tree and tag. When found, it reuses that run's
tests and archives and does not wait for main CI;
this is what makes "merge the release PR, then tag" fast. Otherwise it requires successful
push-to-main CI for the exact SHA, as before, and promotes that run's candidates. Fork pull
requests, other trees, incomplete or expired sets and identities with a changed public key cannot
be promoted; those cases rebuild every platform with the same shared workflow. Released binaries
built on a pull request report its head commit in `dial --version`; that commit is in main's
history and has the tagged tree. Authentication/API errors fail visibly rather than silently
bypassing admission. Public keys are checked before builds. Only the final manifest job requests
the `release-signing` environment: it rechecks the candidate identity and validates the private
key before signing. A bad private key thus fails at signing, not at build admission. This approval
is separate from `windows-signing`; build jobs never receive either credential. The number of
review prompts depends on the hosted environment protection rules.

Release in one path: either push the prepared commit to main and tag it after main CI passes, or
open a release PR, merge it once its checks pass, and tag the merge commit right away. Doing both
repeats CI on the same tree.

Candidate Rust caches are saved from main, including after failure, so later main commits can
restore them; tag-scoped fallback builds restore main caches without creating isolated tag caches.
PR container builds restore the main layer cache but do not export competing PR cache entries.
The release container no longer needs a Rust compilation cache. Cache availability and speedups
are not guaranteed; Docker cache mounts are not themselves persisted by the layer-cache exporter.

Release candidate jobs also cache pip downloads and locally built wheels, keyed by Python and
`scripts/requirements-ci.lock`, so the Intel macOS packaging job can reuse its source-built
`cryptography` wheel. Installation still requires the locked hashes. Only main enables this
cache; PRs and tag fallback builds do not, avoiding extra branch-scoped cache entries. A cold or
evicted cache still builds normally.

The `x86_64-apple-darwin` candidate is cross-compiled on an Apple Silicon `macos-15` runner
instead of the Intel runner, whose release build took about 24 minutes and set the candidate
critical path. Its packaged binary is format-checked and smoke-tested under Rosetta 2, which the
job installs if missing.

#### Runner capacity and downstream failures

Intel macOS is still built, smoke-tested and published, but CI no longer runs the test suite on
Intel hardware: that job took 30 to 60 minutes and held every release behind it. Intel-specific
regressions that the Rosetta smoke test does not exercise can therefore reach a release.
Provisioning a paid runner or increasing the repository cache quota requires an owner decision.
Do not send untrusted PRs to a persistent privileged self-hosted runner.

The publish job writes the binary release URL to its summary before downstream jobs start. If
package metadata or container publication fails, rerun only the failed jobs with
`gh run rerun <release-run-id> --failed`; do not retag, rebuild or republish successful binaries.
Those jobs retain visible failures. The release workflow does not refresh dial.rootatlas.dev;
the site picks up a new release when its cached copy of GitHub's latest release expires.

#### Checking a commit locally before pushing

`make preflight` checks the working directory, not a separate snapshot of a pushed ref.
Use `DIAL_PYTHON` to select Python 3.11+ with the CI dependencies. The runner checks Python
imports and both Cargo locks before expensive compilation. Contracts must pass first. Rust,
web and Python logic then run concurrently, followed by CLI behavior, Desktop behavior and
native builds in order. After a failure, rerun the same command to retry unfinished or failed
stages. Native builds and the CLI artifact check always run on a full pass.

Successful stages leave local digests under `dial-preflight` in the worktree's Git directory.
Keys include tracked and nonignored untracked file contents, tool versions, Python package
versions and selected environment variables. Shared or unknown changes invalidate all stages;
isolated Python and Desktop test edits invalidate their respective suites. Concurrent runs
in the same worktree are refused. A failed stage doesn't stop the later ones, except `contracts`.
Editing during a run (for example to fix a reported failure) doesn't stop it either, but a stage
whose inputs changed earns no receipt and the run fails at the end, so rerun it.

- `make preflight-fresh` ignores prior successes. Use it after changing system dependencies,
  ignored files or environment settings not captured by the keys, or to investigate flakes.
  It does not clear compiler caches or replace hosted CI.
- `make check-affected` selects development checks for changes relative to `HEAD`, including
  staged and untracked files. Use `BASE=origin/main` to include committed differences.
  For example, Rust source edits generally select contracts and Rust tests, not behavior
  or native builds. This shortcut is not a release gate.
- `make preflight-quick` runs contracts, architecture tests and a workspace check without receipts.

`make hooks` enables the quick check by default for branch pushes. Set `DIAL_PREFLIGHT=full`
for the local full checks or `DIAL_PREFLIGHT=skip` to skip the hook for one push.

CI runs on main pushes and pull requests. Release candidates are built only on main while the
workspace version is untagged; documentation-only updates after a tag do not rebuild candidates.

`.github/workflows/release.yml` does not re-run the test suite. It requires a successful `CI` run
(formatting, clippy, the full Rust suite including Linux sandbox probes, and terminal smoke tests)
for the exact tagged commit, waiting while that run is in progress; without one it fails. Push
the release-prepared commit to main and let CI and its parallel candidate builds pass before
tagging. The tag workflow reuses those archives, or rebuilds through the identical shared workflow
if candidates are unavailable. Every extracted archive is smoke-tested outside the checkout.
after **all** platform builds (macOS arm64 and Intel, Linux x86-64 and arm64 in glibc and musl, Windows x86-64 and arm64) pass,
does it create a GitHub release with the archives, bundled MIT license and README, a
combined `SHA256SUMS` with its `SHA256SUMS.sig` and `SHA256SUMS.sshsig` signatures, and curated notes
from the tag's exact version section in `CHANGELOG.md` (missing, duplicate or empty sections refuse publication).
The container job pins Cosign installer v4.1.2 and Cosign v3.0.6; its OIDC signing and verification still
require a successful hosted run. CI runs the full portable test suite once, on Ubuntu, and a
focused macOS contract (`scripts/macos-contract.txt`) on macOS: the modules with macOS-specific
code (Seatbelt sandbox, APFS clones, power assertions, launchd schedules, pasteboard, keychain,
desktop capture, browser discovery, self-update) plus sandboxed isolation, shell-session and
terminal-lifecycle integration tests. Repeating the portable suite on macOS took about 11 of the
job's 20 minutes in CI run `42935891367`. Locally, its 28 filters ran 3,196 tests in about 7
minutes, including compilation, on Apple Silicon. Add a filter with any new macOS-specific code;
`make preflight` on a macOS host still runs the full suite before pushing. Ubuntu builds the
`dial` library and its unit-test build one after the other: each peaks near 5 GB in rustc. The native Windows Rust contract (`scripts/windows-contract.txt`, which lists its skipped tests with reasons) runs in CI's `windows-rust` job, so the CI requirement above covers it; the release does not repeat it. The Windows release jobs (x86-64 and ARM64) build `dial.exe`, smoke-test the packaged archive (`--version`, `--help`), verify the binary format for the target, and run `scripts/test-install.ps1` under Windows PowerShell 5.1 and PowerShell 7, as does the CI `installer-windows` job. The publish job builds `install.ps1` with the release key embedded and publishes it with `SHA256SUMS`, `SHA256SUMS.sig`, and `SHA256SUMS.sshsig`.

The Windows contract selects each library's owning package rather than compiling every
workspace test harness for each filter. Before running filters, the runner compiles all selected
test targets with one `cargo test --no-run` per distinct target selection, so independent
packages build in parallel, then runs each filter's prebuilt test binary directly (with its
`--skip` list, from the package directory). A per-filter `cargo test` would resolve features for
a different package set and recompile shared crates; compiling took about 14.5 of the Windows
job's 15 minutes in CI run `43124043407`. Workspace-wide filters, or a failed prebuild, fall back
to `cargo test`. Its migrated-record privacy assertion checks native
owner-only permissions (Unix mode bits or Windows ACLs), not synthetic Windows POSIX bits.
The Unix CI smoke tier stages the executable already produced by the workspace build into
`target/installed/bin`, then runs the same artifact and recovery checks; it does not invoke
`cargo install` and compile another copy. Real-terminal surface fixtures use the visible
`/sessions this` palette route and Ctrl+C to interrupt a running turn; Escape dismisses UI first
and stops a running turn only once nothing is left to close.

CI caches compiled dependencies per job with `Swatinem/rust-cache`. Caches are saved only from
`main`, and also after a failing run, so one red test does not force the next run on that OS to
rebuild from scratch. The repository's default 10 GB cache quota evicts the least recently used
entries first, so the Linux feature jobs share one cache per runner image, saved only by the
largest combination on that image. Ubuntu 22.04 Clippy restores that same dependency cache,
without becoming a competing writer; macOS/Windows lint caches keep their separate keys.
Per-combination caches previously crowded out the macOS test caches. Sharing compatible
check artifacts reduces duplication but does not guarantee cache residency; inspect cache hits
and repository usage before increasing the quota or deleting useful build artifacts.

Push and pull-request CI compile three Linux feature selections: minimal (no optional
features), the default feature set, and all features. `.github/workflows/linux-features.yml`
owns the shared compile job and runs the exhaustive 32-combination powerset weekly (Monday
04:23 UTC). Maintainers can also dispatch **Linux feature coverage** manually, with exhaustive
coverage enabled by default; run that tier before a release when a change touches feature
gating. Per-push coverage does not prove that each optional feature compiles alone or with
every other; a gating mistake can surface only in the weekly run. PipeWire selections use
Ubuntu 24.04; other selections use Ubuntu 22.04.

CI runs format, build and the full test suite on `macos-15` and Ubuntu. The installed-binary
smoke tests, real-terminal lifecycle scripts, slim build check and runtime overhead recording
run on Ubuntu only; `make preflight` runs the smoke and real-terminal suites on a developer's
macOS host. Release candidates cross-compile the `x86_64-apple-darwin` archive on `macos-15` and
smoke-test it under Rosetta 2.

The musl compile checks run on pull requests and on pushes that do not build release
candidates; a main push that builds candidates compiles both musl targets there instead. The
source container image (`.github/workflows/docker.yml`) builds only when the Dockerfiles,
compose files, `Cargo.lock`, the toolchain pin or that workflow change. Source changes that break
only the container build are caught by the release workflow, which builds and smoke-tests the
published image.

The workflow preserves repository visibility. Dial is MIT licensed; see `LICENSE` for
permission to use, modify, and redistribute it.
