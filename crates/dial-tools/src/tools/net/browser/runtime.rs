//! Private, pinned runtime for the built-in browser tool.
//!
//! Playwright, Readability and (when no Chromium is configured) a Playwright-managed
//! Chromium live in an owner-only cache directory keyed by a digest of the embedded
//! manifest. Dependencies are installed with `bun install --frozen-lockfile
//! --ignore-scripts`, so nothing is fetched into the workspace and no install scripts run.
//! Bun itself comes from `DIAL_BUN`, Dial's own install or `PATH`; when none has it, the caller
//! installs it through the `bun` setup recipe (see [`bun_source`]).

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const PACKAGE: &str = include_str!("../../../../../../runtimes/browser/package.json");
// Keep the lockfile readable by setup's minimum supported Bun (1.3.14 accepts format 1).
const LOCK: &str = include_str!("../../../../../../runtimes/browser/bun.lock");
/// Upper bound for dependency installation.
const INSTALL_CAP: Duration = Duration::from_secs(300);
/// Upper bound for the Chromium download, which is large.
const CHROMIUM_CAP: Duration = Duration::from_secs(900);
const POLL: Duration = Duration::from_millis(50);

/// Locations of the provisioned browser runtime.
#[derive(Debug, Clone)]
pub(super) struct Runtime {
    pub(super) root: PathBuf,
    /// Playwright entry (`node_modules/playwright-core/index.js`).
    pub(super) entry: PathBuf,
    /// Playwright CLI, used to install Chromium into `browsers`.
    pub(super) cli: PathBuf,
    /// Mozilla Readability source, injected into pages for `readable` extraction.
    pub(super) readability: PathBuf,
    /// `PLAYWRIGHT_BROWSERS_PATH` for the private Chromium.
    pub(super) browsers: PathBuf,
}

/// Provision (or reuse) the pinned runtime. Install and download are bounded by their
/// caps and abort promptly when `interrupt` is set. `bun` yields the Bun executable and is
/// called only when the JavaScript dependencies actually need installing.
pub(super) fn provision(
    interrupt: &AtomicBool,
    allow_install: bool,
    bun: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<Runtime, String> {
    let root = cache_root()?.join(digest_dir());
    if !allow_install {
        return cached();
    }
    provision_at(&root, interrupt, bun)
}

/// Where Bun for dependency installation comes from.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum BunSource {
    /// An executable to run: `DIAL_BUN`, then Dial's own install, then `PATH`.
    Ready(PathBuf),
    /// No Bun anywhere: install it with the `bun` setup recipe (after authorization).
    Install,
}

/// Prefer the `DIAL_BUN` override, otherwise use setup's compatible launcher.
pub(super) fn bun_source(
    override_path: Option<std::ffi::OsString>,
    env: &crate::setup::deps::Env,
) -> BunSource {
    if let Some(path) = override_path.filter(|path| !path.is_empty()) {
        return BunSource::Ready(PathBuf::from(path));
    }
    crate::setup::deps::recipe("bun")
        .and_then(|recipe| crate::setup::deps::locate(recipe, env))
        .map_or(BunSource::Install, BunSource::Ready)
}

/// The error for a missing Bun that could not be installed automatically.
pub(super) fn bun_unavailable(reason: &str) -> String {
    format!(
        "browser runtime needs Bun to install its pinned dependencies, and Bun is not installed ({reason}); run `/setup bun yes` (or `dial setup`), or set DIAL_BUN to a Bun executable"
    )
}

/// Inspect existing files only: never contact a service, require JS, install or launch Chromium.
pub(super) fn cached() -> Result<Runtime, String> {
    cached_at(&cache_root()?.join(digest_dir()))
}

fn cached_at(root: &Path) -> Result<Runtime, String> {
    let runtime = layout(root);
    if !dependencies_cached(&runtime) {
        return Err("browser prerequisite unavailable: pinned JavaScript runtime is not cached; benchmark installation is disabled".into());
    }
    Ok(runtime)
}

fn provision_at(
    root: &Path,
    interrupt: &AtomicBool,
    bun: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<Runtime, String> {
    let runtime = layout(root);
    std::fs::create_dir_all(root).map_err(|e| format!("creating private browser runtime: {e}"))?;
    crate::platform::fs::set_owner_only(root)
        .map_err(|e| format!("restricting private browser runtime permissions: {e}"))?;
    for (name, body) in [("package.json", PACKAGE), ("bun.lock", LOCK)] {
        let path = root.join(name);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(body) {
            crate::config::settings_store::write_private(&path, body.as_bytes())
                .map_err(|e| format!("writing private browser runtime: {e}"))?;
        }
        crate::platform::fs::set_owner_only(&path)
            .map_err(|e| format!("restricting private browser runtime file: {e}"))?;
    }
    if !dependencies_cached(&runtime) {
        let mut command = Command::new(bun()?);
        command
            .current_dir(root)
            .args(["install", "--frozen-lockfile", "--ignore-scripts"]);
        run_bounded(
            command,
            INSTALL_CAP,
            interrupt,
            "browser dependency installation",
        )?;
        if !dependencies_cached(&runtime) {
            return Err("browser dependency installation produced an incomplete runtime".into());
        }
    }
    Ok(runtime)
}

/// The setup/update surface may only provision the current embedded manifest. It never changes a
/// configured Playwright module, external browser or CDP target, or removes an older cached build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Update {
    pub(crate) destination: PathBuf,
    pub(crate) bun: Option<PathBuf>,
    pub(crate) node: Option<PathBuf>,
}

pub(crate) enum UpdateState {
    Current(PathBuf),
    Available(Update),
    Blocked(String),
}

pub(crate) fn update_state(env: &crate::setup::deps::Env) -> Option<UpdateState> {
    update_state_at(&cache_root().ok()?, env, std::env::var_os("DIAL_BUN"))
}

fn update_state_at(
    root: &Path,
    env: &crate::setup::deps::Env,
    bun_override: Option<std::ffi::OsString>,
) -> Option<UpdateState> {
    let versions = std::fs::read_dir(root).ok()?;
    let current = layout(&root.join(digest_dir()));
    let mut owned = false;
    let mut private_chromium = false;
    for entry in versions.flatten() {
        let path = entry.path();
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let (Ok(package), Ok(lock)) = (
            std::fs::read_to_string(path.join("package.json")),
            std::fs::read_to_string(path.join("bun.lock")),
        ) else {
            continue;
        };
        if entry.file_name() != manifest_digest(&package, &lock).as_str() {
            continue;
        }
        owned = true;
        private_chromium |= chromium_cached(&layout(&path));
    }
    if !owned {
        return None;
    }
    if !safe_update_dir(root, &current) {
        return Some(UpdateState::Blocked("the browser runtime cache or its current manifest directories resolve outside the private cache".into()));
    }
    let js_needed = !dependencies_cached(&current) || !current.cli.is_file();
    let chromium_needed = private_chromium && !chromium_cached(&current);
    if !js_needed && !chromium_needed {
        return Some(UpdateState::Current(current.root));
    }
    let bun = match js_needed.then(|| bun_source(bun_override, env)) {
        Some(BunSource::Ready(path))
            if path.is_absolute() && crate::platform::fs::is_executable(&path) =>
        {
            path.canonicalize().ok()
        }
        _ => None,
    };
    if js_needed && bun.is_none() {
        return Some(UpdateState::Blocked("Bun is required to provision the pinned JavaScript files; no trusted executable was found for the browser runtime".into()));
    }
    let node = chromium_needed
        .then(|| {
            crate::setup::deps::recipe("node")
                .and_then(|recipe| crate::setup::deps::locate(recipe, env))
                .and_then(|path| path.canonicalize().ok())
        })
        .flatten();
    if chromium_needed && node.is_none() {
        return Some(UpdateState::Blocked(
            "Node.js is required to install the pinned Chromium; no trusted executable was found"
                .into(),
        ));
    }
    Some(UpdateState::Available(Update {
        destination: current.root,
        bun,
        node,
    }))
}

impl Update {
    pub(crate) fn apply(&self, interrupt: &AtomicBool) -> Result<(), String> {
        let root = cache_root()?;
        let runtime = layout(&root.join(digest_dir()));
        if self.destination != runtime.root || !safe_update_dir(&root, &runtime) {
            return Err("browser runtime cache location changed".into());
        }
        self.apply_at(&runtime, interrupt)
    }

    fn apply_at(&self, runtime: &Runtime, interrupt: &AtomicBool) -> Result<(), String> {
        if let Some(bun) = &self.bun {
            provision_at(&runtime.root, interrupt, || Ok(bun.clone()))?;
        }
        if !dependencies_cached(runtime) || !runtime.cli.is_file() {
            return Err("pinned browser JavaScript runtime could not be verified".into());
        }
        if let Some(node) = &self.node {
            if !chromium_cached(runtime) {
                install_chromium(node, runtime, interrupt)?;
            }
            if !chromium_cached(runtime) {
                return Err(
                    "pinned Chromium did not produce a complete private cache entry".into(),
                );
            }
        }
        Ok(())
    }
}

fn safe_update_dir(root: &Path, current: &Runtime) -> bool {
    // None of the owner-controlled paths to which we write may be redirected by symlinks.
    [
        root.to_path_buf(),
        current.root.clone(),
        current.root.join("node_modules"),
        current.root.join("package.json"),
        current.root.join("bun.lock"),
        current.browsers.clone(),
    ]
    .iter()
    .all(|path| match std::fs::symlink_metadata(path) {
        Ok(meta) => !meta.file_type().is_symlink(),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    })
}

fn chromium_cached(runtime: &Runtime) -> bool {
    let manifest = runtime.cli.with_file_name("browsers.json");
    let Ok(manifest) = std::fs::read(manifest) else {
        return false;
    };
    let Ok(manifest) = serde_json::from_slice::<serde_json::Value>(&manifest) else {
        return false;
    };
    manifest["browsers"].as_array().is_some_and(|browsers| {
        browsers.iter().any(|browser| {
            browser["name"] == "chromium"
                && browser["revision"].as_str().is_some_and(|rev| {
                    !rev.is_empty()
                        && rev.bytes().all(|byte| byte.is_ascii_digit())
                        && runtime
                            .browsers
                            .join(format!("chromium-{rev}/INSTALLATION_COMPLETE"))
                            .is_file()
                })
        })
    })
}

/// Download the private Chromium if its executable is missing. `node` is the trusted Node binary.
pub(super) fn install_chromium(
    node: &Path,
    runtime: &Runtime,
    interrupt: &AtomicBool,
) -> Result<(), String> {
    let mut command = Command::new(node);
    command
        .arg(&runtime.cli)
        .args(["install", "chromium"])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        // Only a set HOME: libuv's os.homedir() prefers HOME, so an empty one hides USERPROFILE.
        .envs(std::env::var_os("HOME").map(|home| ("HOME", home)))
        .env("TMPDIR", std::env::temp_dir())
        // Windows Node ignores TMPDIR; without TEMP/TMP it falls back to %SystemRoot%\temp.
        .env("TEMP", std::env::temp_dir())
        .env("TMP", std::env::temp_dir())
        .envs(crate::tools::exec::sandbox::windows_system_env())
        // Proxy credentials and CA configuration belong only to the trusted downloader,
        // never the persistent driver, Chromium, or error output.
        .envs(download_env(|key| std::env::var_os(key)))
        .env("PLAYWRIGHT_BROWSERS_PATH", &runtime.browsers)
        .current_dir(&runtime.root);
    std::fs::create_dir_all(&runtime.browsers)
        .map_err(|e| format!("creating private Chromium directory: {e}"))?;
    crate::platform::fs::set_owner_only(&runtime.browsers)
        .map_err(|e| format!("restricting private Chromium directory: {e}"))?;
    run_bounded(command, CHROMIUM_CAP, interrupt, "Chromium download")
}

/// Cache directory: `<cache>/dial/browser-runtime/<digest>`. The digest changes with the manifest.
fn layout(root: &Path) -> Runtime {
    let package = root.join("node_modules");
    Runtime {
        root: root.to_path_buf(),
        entry: package.join("playwright-core").join("index.js"),
        cli: package.join("playwright-core").join("cli.js"),
        readability: package
            .join("@mozilla")
            .join("readability")
            .join("Readability.js"),
        browsers: root.join("browsers"),
    }
}

fn digest_dir() -> String {
    manifest_digest(PACKAGE, LOCK)
}

fn manifest_digest(package: &str, lock: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(package.as_bytes());
    hasher.update([0]);
    hasher.update(lock.as_bytes());
    crate::hex(&hasher.finalize()[..8])
}
fn dependencies_cached(runtime: &Runtime) -> bool {
    runtime.entry.is_file() && runtime.cli.is_file() && runtime.readability.is_file()
}

/// True when the private runtime and a Chromium build are already cached, so no network is needed.
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
pub(super) fn is_cached() -> bool {
    let Ok(root) = cache_root().map(|base| base.join(digest_dir())) else {
        return false;
    };
    let runtime = layout(&root);
    let has_chromium = std::fs::read_dir(&runtime.browsers).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().starts_with("chromium-"))
    });
    dependencies_cached(&runtime) && has_chromium
}

fn download_env(
    lookup: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Vec<(&'static str, std::ffi::OsString)> {
    [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
        "NODE_EXTRA_CA_CERTS",
    ]
    .into_iter()
    .filter_map(|key| lookup(key).map(|value| (key, value)))
    .collect()
}

/// Test-only availability hint for the optional network-backed end-to-end test. Never gate
/// provisioning on a direct socket probe: installers can use proxies and local caches.
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
pub(super) fn network_reachable() -> bool {
    hosts_reachable(&["registry.npmjs.org:443", "cdn.playwright.dev:443"])
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
fn hosts_reachable(hosts: &[&str]) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    hosts.iter().all(|host| {
        host.to_socket_addrs()
            .ok()
            .and_then(|mut addresses| addresses.next())
            .is_some_and(|address| {
                TcpStream::connect_timeout(&address, Duration::from_secs(3)).is_ok()
            })
    })
}

fn cache_root() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .ok_or("cannot determine private browser runtime cache directory")?;
    Ok(base.join("dial").join("browser-runtime"))
}

/// Run a provisioning command in its own process group, bounded by `cap` and `interrupt`.
fn run_bounded(
    mut command: Command,
    cap: Duration,
    interrupt: &AtomicBool,
    what: &str,
) -> Result<(), String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = crate::platform::process::spawn_group(&mut command)
        .map_err(|e| format!("starting {what} with {:?}: {e}", command.get_program()))?;
    let deadline = Instant::now() + cap;
    loop {
        if interrupt.load(Ordering::SeqCst) {
            reap(&mut child);
            return Err(format!("{what} cancelled"));
        }
        let polled = match child.try_wait() {
            Ok(status) => status,
            Err(error) => {
                reap(&mut child);
                return Err(format!("checking {what}: {error}"));
            }
        };
        if let Some(status) = polled {
            crate::platform::process::forget_group(child.id());
            return if status.success() {
                Ok(())
            } else {
                Err(format!(
                    "{what} failed (exit {status}); check network, proxy and CA settings and retry"
                ))
            };
        }
        if Instant::now() >= deadline {
            reap(&mut child);
            return Err(format!("{what} timed out"));
        }
        std::thread::sleep(POLL);
    }
}

fn reap(child: &mut Child) {
    let pid = child.id();
    let _ = crate::platform::process::kill_group(pid);
    let _ = child.wait();
    crate::platform::process::forget_group(pid);
}

#[cfg(test)]
mod tests;
