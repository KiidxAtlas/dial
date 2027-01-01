//! Read-only external-tool checks and explicitly reviewed, ownership-scoped updates.
//!
//! This deliberately does not update Dial, models, project dependencies, or arbitrary PATH tools.
//! Unknown ownership/version formats fail closed. Scheduling and approval belong to the caller.
use super::plan::{Plan, Step};
use super::{Env, Method, RECIPES, Recipe, install_dir, recipe};
use crate::setup::{PYPROJECT, UV_LOCK, write_runtime_manifest};
use crate::tools::net::browser::{RuntimeUpdate, RuntimeUpdateState, runtime_update_state};
use anyhow::{Context, Result, bail, ensure};
use std::cmp::Ordering as Cmp;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const QUERY_TIMEOUT: Duration = Duration::from_secs(15);
const CHECK_BUDGET: Duration = Duration::from_secs(120);

// Update ownership checks must not run a PATH candidate to discover its version,
// or mistake an interchangeable system Python for a managed Hub environment.
fn locate(recipe: &Recipe, env: &Env) -> Option<PathBuf> {
    super::candidates(recipe, env).next()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Current,
    Available,
    Manual,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub status: Status,
    pub detail: String,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub rows: Vec<Row>,
}
impl Report {
    pub fn text(&self) -> String {
        let mut lines =
            vec!["External runtime/tool updates (no installations performed):".to_owned()];
        for row in &self.rows {
            lines.push(format!("  {}: {:?} — {}", row.id, row.status, row.detail));
        }
        if self.rows.is_empty() {
            lines.push("  No installed registered tools found.".into());
        }
        lines.push("Review: /setup update <id>; install only after approval: /setup update <id> yes. Manual entries are not verified current.".into());
        lines.join("\n")
    }
}

/// Why a review or a confirmation was refused before any command ran. It travels inside the
/// `anyhow` error so a caller that reports coded errors (RPC `runtime_update`) can downcast it and
/// tell "review again" from a real failure. The texts are shown to users; keep them stable.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// The id names no registered recipe.
    #[error("unknown external tool recipe")]
    UnknownTool,
    /// Nothing is under review for this tool: never reviewed, already consumed, or revoked.
    #[error("review /setup update {0} first, then explicitly confirm with yes")]
    NotReviewed(String),
    /// The receipt belongs to an earlier review of this tool.
    #[error("update review expired; review the update again")]
    StaleReceipt,
    /// The installation or the available update no longer matches the reviewed plan.
    #[error(
        "installation or available update changed; review /setup update {0} again before confirming"
    )]
    PlanChanged(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Candidate {
    row: Row,
    plan: Option<Plan>,
    archive: Option<ArchiveUpdate>,
    browser: Option<RuntimeUpdate>,
    // Canonical target + metadata and manifest state: never silently switch installations.
    stamp: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct ArchiveUpdate {
    url: String,
    sha256: String,
    format: super::prebuilt::Format,
    binary: &'static str,
    version: String,
}
#[derive(Debug)]
struct Query {
    code: i32,
    stdout: String,
    stderr: String,
}
type QueryFn<'a> = dyn FnMut(&Step) -> Result<Query> + 'a;
type Reviewed = BTreeMap<(PathBuf, String), (String, Candidate)>;
static REVIEWED: OnceLock<Mutex<Reviewed>> = OnceLock::new();

fn reviewed() -> &'static Mutex<Reviewed> {
    REVIEWED.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// Check only installed recipes. Failures are per-tool and never reported as current.
/// The outer budget bounds a machine with many installed recipes; each subprocess is bounded too.
pub fn check(env: &Env, cancel: &AtomicBool) -> Result<Report> {
    check_with_progress(env, cancel, &mut |_| {})
}

/// Explicit checks can show which installed tool is being queried. Scheduled checks stay quiet.
pub fn check_with_progress(
    env: &Env,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<Report> {
    progress("Checking installed runtimes and tools for updates…");
    let started = std::time::Instant::now();
    let mut report = Report::default();
    for recipe in RECIPES {
        ensure!(!cancel.load(Ordering::Acquire), "update check cancelled");
        let Some(path) = locate(recipe, env) else {
            continue;
        };
        let result = if started.elapsed() >= CHECK_BUDGET {
            Err(anyhow::anyhow!(
                "check budget exhausted; retry /setup updates"
            ))
        } else {
            progress(&format!("Checking {}…", recipe.title));
            inspect(recipe, &path, env, &mut |step| query(step, cancel))
        };
        report.rows.push(match result {
            Ok(candidate) => candidate.row,
            Err(error) => Row {
                id: recipe.id.into(),
                status: Status::Failed,
                detail: format!("{error:#}"),
            },
        });
    }
    if let Some(browser) = browser_candidate(env) {
        report.rows.push(browser.row);
    }
    ensure!(!cancel.load(Ordering::Acquire), "update check cancelled");
    Ok(report)
}

const BROWSER_RUNTIME: &str = "browser-runtime";

fn browser_candidate(env: &Env) -> Option<Candidate> {
    let (status, detail, browser) = match runtime_update_state(env)? {
        RuntimeUpdateState::Current(root) => (Status::Current, format!("Dial's pinned browser runtime is ready at {}", root.display()), None),
        RuntimeUpdateState::Available(update) => (Status::Available, "Provision Dial's current pinned browser manifest; retain old cache entries and leave external Chromium/CDP installations alone.".into(), Some(update)),
        RuntimeUpdateState::Blocked(reason) => (Status::Manual, reason, None),
    };
    let plan = browser.as_ref().map(|update| Plan {
        id: BROWSER_RUNTIME,
        method: "pinned Playwright runtime provisioning".into(),
        destination: update.destination.clone(),
        fetch: None,
        steps: vec![],
        expected: update.destination.clone(),
    });
    let stamp = browser
        .as_ref()
        .map(|update| {
            [update.bun.as_deref(), update.node.as_deref()]
                .into_iter()
                .flatten()
                .map(file_identity)
                .collect::<Result<Vec<_>>>()
        })
        .transpose()
        .ok()?
        .unwrap_or_default()
        .join(";");
    Some(Candidate {
        row: Row {
            id: BROWSER_RUNTIME.into(),
            status,
            detail,
        },
        plan,
        stamp,
        archive: None,
        browser,
    })
}

/// Review exact commands and destination, remembering this plan only in this process.
pub fn preview(id: &str, env: &Env) -> Result<String> {
    Ok(review(id, env)?.0)
}

/// The opaque receipt binds a graphical client's confirmation to this specific review.
pub fn review(id: &str, env: &Env) -> Result<(String, Option<String>)> {
    reviewed()
        .lock()
        .map_err(|_| anyhow::anyhow!("update review lock poisoned"))?
        .remove(&(env.user_dir.clone(), id.into()));
    let candidate = if id == BROWSER_RUNTIME {
        browser_candidate(env).context("no Dial-owned browser cache was found")?
    } else {
        let recipe = recipe(id).ok_or(Refusal::UnknownTool)?;
        let path = locate(recipe, env).context("tool is not installed; use /setup instead")?;
        inspect(recipe, &path, env, &mut |step| {
            query(step, &AtomicBool::new(false))
        })?
    };
    let mut text = format!(
        "{}: {:?} — {}",
        id, candidate.row.status, candidate.row.detail
    );
    let mut receipt = None;
    if let Some(plan) = &candidate.plan {
        text.push_str(&format!("\nDestination: {}\n", plan.destination.display()));
        if id == "mlx-runtime" {
            text.push_str(&format!(
                "Rebuild the private MLX environment with rollback on failure. Write the bundled uv.lock and compatibility manifest to {}:\n{}\n",
                crate::config::paths::python_dir(&env.user_dir).display(),
                PYPROJECT
            ));
        }
        if let Some(archive) = &candidate.archive {
            text.push_str(&format!(
                "Download and verify SHA-256 {}: {}\n",
                archive.sha256, archive.url
            ));
        }
        if let Some(browser) = &candidate.browser {
            if let Some(bun) = &browser.bun {
                text.push_str(&format!(
                    "argv: {bun:?} [\"install\", \"--frozen-lockfile\", \"--ignore-scripts\"]\n"
                ));
            }
            if let Some(node) = &browser.node {
                let cli = browser
                    .destination
                    .join("node_modules/playwright-core/cli.js");
                text.push_str(&format!(
                    "argv: {node:?} [{cli:?}, \"install\", \"chromium\"]\n"
                ));
            }
        }
        for step in &plan.steps {
            // Debug quoting distinguishes spaces and shell metacharacters; these are argv, not shell.
            text.push_str(&format!(
                "argv: {:?} {:?}\nenv: {:?}\n",
                step.program, step.args, step.env
            ));
        }
        text.push_str(&format!("Only if approved: /setup update {id} yes"));
        let token = format!("{:032x}", rand::random::<u128>());
        reviewed()
            .lock()
            .map_err(|_| anyhow::anyhow!("update review lock poisoned"))?
            .insert(
                (env.user_dir.clone(), id.into()),
                (token.clone(), candidate),
            );
        receipt = Some(token);
    }
    Ok((text, receipt))
}

/// Execute only an explicitly reviewed plan, after fresh ownership/version/plan checks.
/// The caller must obtain explicit approval; this function never interprets a model's consent.
pub fn update(
    id: &str,
    env: &Env,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<String> {
    update_reviewed(id, env, None, cancel, progress)
}

pub fn update_reviewed(
    id: &str,
    env: &Env,
    receipt: Option<&str>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<String> {
    ensure!(!cancel.load(Ordering::Acquire), "update cancelled");
    if id == BROWSER_RUNTIME {
        let key = (env.user_dir.clone(), id.to_owned());
        let (_, approved) = take_reviewed(&key, id, receipt)?;
        let fresh = browser_candidate(env).ok_or_else(|| Refusal::PlanChanged(id.to_owned()))?;
        ensure!(fresh == approved, Refusal::PlanChanged(id.to_owned()));
        let browser = fresh
            .browser
            .context("no supported browser update is available")?;
        progress("Provisioning Dial's pinned browser runtime");
        browser.apply(cancel).map_err(anyhow::Error::msg)?;
        progress("Verifying the browser runtime…");
        let verified =
            browser_candidate(env).context("updated browser runtime could not be verified")?;
        ensure!(
            verified.row.status == Status::Current,
            "updated browser runtime could not be verified: {}",
            verified.row.detail
        );
        return Ok(format!("{id}: {}", verified.row.detail));
    }
    // An unknown id can have no review; say so instead of asking for one.
    let recipe = recipe(id).ok_or(Refusal::UnknownTool)?;
    let key = (env.user_dir.clone(), id.to_owned());
    let (_, approved) = take_reviewed(&key, id, receipt)?;
    let path = locate(recipe, env).context("reviewed tool is no longer installed")?;
    let fresh = inspect(recipe, &path, env, &mut |step| query(step, cancel))?;
    ensure!(fresh == approved, Refusal::PlanChanged(id.to_owned()));
    let plan = fresh.plan.context("no supported update is available")?;
    ensure!(!cancel.load(Ordering::Acquire), "update cancelled");
    let mut apply = || {
        if id == "mlx-runtime" {
            write_runtime_manifest(&crate::config::paths::python_dir(&env.user_dir))?;
        }
        if let Some(archive) = &fresh.archive {
            super::prebuilt::fetch_update(
                super::prebuilt::ArchiveSource {
                    url: &archive.url,
                    digest: &archive.sha256,
                    format: archive.format,
                },
                &plan.destination,
                Path::new(archive.binary),
                cancel,
                progress,
                |staged| {
                    let out = query(&step(staged, &["--version"], env), cancel)?;
                    ensure!(
                        out.code == 0,
                        "updated archive's version command failed: {}",
                        out.stderr
                    );
                    let installed = archive_reported_version(
                        recipe.id,
                        &format!("{}\n{}", out.stdout, out.stderr),
                    );
                    ensure!(
                        compare_versions(recipe.id, &installed, &archive.version)
                            == Some(Cmp::Equal),
                        "verified archive reports {installed}, expected {}",
                        archive.version
                    );
                    ensure!(
                        stamp(recipe, &path, env)? == fresh.stamp
                            && std::fs::symlink_metadata(&plan.destination)
                                .is_ok_and(|m| m.is_dir()),
                        Refusal::PlanChanged(id.to_owned())
                    );
                    Ok(())
                },
            )?;
        } else if brew_refresh(&plan) {
            // Refresh only after approval, then prove ownership again before touching a keg.
            super::run::run_step(&plan.steps[0], cancel, progress)?;
            progress(&format!("Rechecking Homebrew ownership for {id}…"));
            let refreshed =
                inspect_with_brew(recipe, &path, env, &mut |step| query(step, cancel), true)?;
            ensure!(
                refreshed.stamp == fresh.stamp,
                Refusal::PlanChanged(id.to_owned())
            );
            if refreshed.row.status != Status::Current {
                let next = refreshed
                    .plan
                    .context("Homebrew metadata refreshed, but no safe upgrade was found")?;
                ensure!(
                    next.destination == plan.destination
                        && next.expected == plan.expected
                        && next.steps.last() == plan.steps.last()
                        && (plan.method.contains("Homebrew tap")
                            || (!brew_refresh(&next) && refreshed.row.detail == fresh.row.detail)),
                    Refusal::PlanChanged(id.to_owned())
                );
                super::run::run_step(
                    next.steps
                        .last()
                        .context("Homebrew upgrade command missing")?,
                    cancel,
                    progress,
                )?;
            }
        } else {
            super::run::run_plan(&plan, cancel, progress)?;
        }
        // Re-query instead of claiming a package manager's successful exit means everything is current.
        progress(&format!("Verifying {id} health and installed version…"));
        let path = locate(recipe, env).context("updated tool could not be located")?;
        if plan.method == "Go module install" {
            query(&step(&path, &["version"], env), cancel)
                .and_then(successful)
                .context("update ran but tool health verification failed")?;
        } else {
            super::run::health_with_cancel(
                id,
                &path,
                (id == "whisper-cpp")
                    .then(|| super::whisper_model_path(&env.user_dir))
                    .as_deref(),
                cancel,
            )
            .context("update ran but tool health verification failed")?;
        }
        let verified = inspect_with_brew(
            recipe,
            &path,
            env,
            &mut |step| query(step, cancel),
            brew_refresh(&plan),
        )?;
        ensure!(
            verified.row.status == Status::Current,
            "update command completed, but verification is not current: {}",
            verified.row.detail
        );
        Ok(format!("{}: {}", id, verified.row.detail))
    };
    if id == "mlx-runtime" {
        crate::setup::replace_runtime(
            &crate::config::paths::python_dir(&env.user_dir),
            false,
            apply,
        )
    } else {
        apply()
    }
}

/// Takes the reviewed plan for `key` only when `receipt` (if given) is its token. The comparison
/// and the removal happen under one lock, so a mismatched or stale receipt leaves the valid
/// candidate in place for its owner instead of consuming it.
fn take_reviewed(
    key: &(PathBuf, String),
    id: &str,
    receipt: Option<&str>,
) -> Result<(String, Candidate)> {
    let mut reviewed = reviewed()
        .lock()
        .map_err(|_| anyhow::anyhow!("update review lock poisoned"))?;
    let (token, _) = reviewed
        .get(key)
        .ok_or_else(|| Refusal::NotReviewed(id.to_owned()))?;
    ensure!(
        receipt.is_none_or(|r| r == token.as_str()),
        Refusal::StaleReceipt
    );
    reviewed
        .remove(key)
        .context("update review disappeared before it was taken")
}

fn query(step: &Step, cancel: &AtomicBool) -> Result<Query> {
    query_with_timeout(step, cancel, QUERY_TIMEOUT)
}
fn query_with_timeout(step: &Step, cancel: &AtomicBool, timeout: Duration) -> Result<Query> {
    let mut command = Command::new(&step.program);
    command
        .args(&step.args)
        .envs(step.env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let mut policy = crate::runtime::process::Policy::bounded(timeout, 1024 * 1024);
    policy.may_mutate = false;
    policy.fail_on_output_limit = true;
    let out =
        crate::runtime::process::run_with_policy(command, None, policy, cancel, &mut |_, _| {})
            .map_err(anyhow::Error::msg)?;
    ensure!(!out.cancelled, "update query cancelled");
    ensure!(!out.timed_out, "update query timed out");
    ensure!(
        !out.output_limited && !out.output_incomplete && out.io_error.is_none(),
        "update query output incomplete or over limit"
    );
    Ok(Query {
        code: out.code().unwrap_or(-1),
        stdout: out.stdout_text(),
        stderr: out.stderr_text(2048),
    })
}
fn step(program: &Path, args: &[&str], env: &Env) -> Step {
    let dirs = program
        .parent()
        .into_iter()
        .map(Path::to_path_buf)
        .chain(env.path.iter().cloned());
    Step {
        program: program.display().to_string(),
        args: args.iter().map(|s| (*s).into()).collect(),
        env: vec![
            (
                "PATH".into(),
                std::env::join_paths(dirs)
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            ),
            ("HOMEBREW_NO_AUTO_UPDATE".into(), "1".into()),
            ("HOMEBREW_NO_ANALYTICS".into(), "1".into()),
            ("HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK".into(), "1".into()),
            ("HOMEBREW_NO_INSTALL_CLEANUP".into(), "1".into()),
            ("UV_NO_PROGRESS".into(), "1".into()),
        ],
    }
}
fn successful(query: Query) -> Result<String> {
    ensure!(
        query.code == 0,
        "query failed ({}): {}",
        query.code,
        query.stderr
    );
    Ok(query.stdout)
}
fn json(query: Query) -> Result<serde_json::Value> {
    serde_json::from_str(&successful(query)?).context("invalid package metadata JSON")
}
/// Canonical target, its metadata and, for the recipe planned from it, the private Python
/// manifest. Only `mlx-runtime` depends on that manifest and applying its update rewrites it, so
/// another recipe's reviewed plan must not be bound to it.
fn file_identity(path: &Path) -> Result<String> {
    let real = path.canonicalize().context("resolving installed tool")?;
    let meta = std::fs::metadata(&real)?;
    Ok(format!("{real:?}:{:?}:{:?}", meta.len(), meta.modified()?))
}

fn stamp(recipe: &Recipe, path: &Path, env: &Env) -> Result<String> {
    let identity = file_identity(path)?;
    let manifest = (recipe.id == "mlx-runtime")
        .then(|| {
            std::fs::read(crate::config::paths::python_dir(&env.user_dir).join("pyproject.toml"))
                .ok()
        })
        .flatten();
    Ok(format!("{identity}:{manifest:?}"))
}
fn candidate(
    recipe: &Recipe,
    path: &Path,
    env: &Env,
    status: Status,
    detail: String,
    plan: Option<Plan>,
) -> Result<Candidate> {
    Ok(Candidate {
        row: Row {
            id: recipe.id.into(),
            status,
            detail,
        },
        plan,
        archive: None,
        browser: None,
        stamp: stamp(recipe, path, env)?,
    })
}
fn private_target(path: &Path, dir: &Path) -> bool {
    match (path.canonicalize(), dir.canonicalize()) {
        (Ok(path), Ok(dir)) => path.starts_with(dir),
        _ => false,
    }
}
fn inspect(recipe: &Recipe, path: &Path, env: &Env, query: &mut QueryFn<'_>) -> Result<Candidate> {
    inspect_with_brew(recipe, path, env, query, false)
}

fn inspect_with_brew(
    recipe: &Recipe,
    path: &Path,
    env: &Env,
    query: &mut QueryFn<'_>,
    brew_refreshed: bool,
) -> Result<Candidate> {
    let dir = install_dir(&env.user_dir, recipe.id);
    if recipe.id == "mlx-runtime" {
        return mlx(recipe, path, env, query);
    }
    let private = private_target(path, &dir);
    if path.starts_with(&dir)
        && (!private
            || !private_target(&dir, &env.user_dir)
            || !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()))
    {
        return manual(
            recipe,
            path,
            env,
            "the Dial install path resolves outside its owned directory; refusing to replace a different installation",
        );
    }
    for method in recipe.methods {
        match *method {
            Method::Npm(packages) | Method::NpmGlobal(packages) => {
                if let Some(update) = npm_owned(recipe, path, env, packages, private, query)? {
                    return Ok(update);
                }
            }
            Method::Uv(package) | Method::UvTool(package) => {
                if let Some(update) = python_tool(recipe, path, env, package, private, query)? {
                    return Ok(update);
                }
            }
            Method::Go(package) => {
                if let Some(update) = go_tool(recipe, path, env, package, private, query)? {
                    return Ok(update);
                }
            }
            Method::Rustup(component) => {
                if let Some(update) = rustup_tool(recipe, path, env, component, query)? {
                    return Ok(update);
                }
            }
            // These launchers start a language server for any argument, so no version query is
            // safe; the pinned release changes only with Dial itself.
            Method::Download(prebuilt)
                if private
                    && !super::download_runtimes(recipe.id).is_empty()
                    && path == dir.join(prebuilt.binary) =>
            {
                return manual(
                    recipe,
                    path,
                    env,
                    format!(
                        "Dial's pinned {} {} launcher has no safe version query; run setup again after updating Dial to install a newer pinned release",
                        recipe.title, prebuilt.version
                    ),
                );
            }
            // One release holds two programs and its name is not the FFmpeg version, so it can be
            // neither compared nor replaced as a single archive.
            Method::Download(prebuilt)
                if private && recipe.id == "ffmpeg" && path == dir.join(prebuilt.binary) =>
            {
                return manual(
                    recipe,
                    path,
                    env,
                    "Dial's pinned FFmpeg and ffprobe change only with a Dial update",
                );
            }
            Method::Download(prebuilt) if private && path == dir.join(prebuilt.binary) => {
                return upstream(recipe, path, env, prebuilt, query);
            }
            _ => {}
        }
    }
    if private {
        return manual(
            recipe,
            path,
            env,
            "no package receipt or supported archive layout proves which updater owns this Dial-directory installation",
        );
    }
    // Homebrew ownership must be proven from its installed keg, not inferred from PATH or method preference.
    if let (Some(brew_program), Some(formula)) = (
        env.find("brew"),
        recipe.methods.iter().find_map(|m| {
            if let Method::Brew(f) = m {
                Some(*f)
            } else {
                None
            }
        }),
    ) {
        return brew(
            recipe,
            path,
            env,
            &brew_program,
            formula,
            query,
            brew_refreshed,
        );
    }
    candidate(
        recipe,
        path,
        env,
        Status::Manual,
        format!(
            "{} has no verified owner with a supported non-interactive updater; Dial will not replace it with a different installation.",
            path.display()
        ),
        None,
    )
}
fn brew_refresh(plan: &Plan) -> bool {
    plan.method.starts_with("Homebrew ")
        && plan
            .steps
            .first()
            .is_some_and(|step| step.args == ["update"])
}

fn manual(recipe: &Recipe, path: &Path, env: &Env, detail: impl Into<String>) -> Result<Candidate> {
    candidate(recipe, path, env, Status::Manual, detail.into(), None)
}

fn same_file(a: &Path, b: &Path) -> bool {
    let (Ok(a), Ok(b)) = (a.canonicalize(), b.canonicalize()) else {
        return false;
    };
    if a == b {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(a), Ok(b)) = (a.metadata(), b.metadata()) {
            return a.dev() == b.dev() && a.ino() == b.ino();
        }
    }
    false
}

fn probe_directory(query: &mut QueryFn<'_>, command: &Step) -> Option<PathBuf> {
    let path = PathBuf::from(successful(query(command).ok()?).ok()?.trim());
    path.is_absolute().then_some(path)
}

fn npm_owned(
    recipe: &Recipe,
    path: &Path,
    env: &Env,
    packages: &[&str],
    private: bool,
    query: &mut QueryFn<'_>,
) -> Result<Option<Candidate>> {
    let dir = install_dir(&env.user_dir, recipe.id);
    let Some(npm) = super::plan::find_npm(env) else {
        return Ok(None);
    };
    let (dir, root) = if private {
        let root = dir.join("node_modules");
        let artifact = dir.join(recipe.artifact);
        let owned = path == artifact
            || crate::platform::fs::executable_candidate(&artifact).as_deref() == Some(path);
        if !owned || !private_target(&root, &dir) {
            return Ok(None);
        }
        (dir, root)
    } else {
        let Some(prefix) = probe_directory(query, &step(&npm, &["prefix", "--global"], env)) else {
            return Ok(None);
        };
        let bin = if cfg!(windows) {
            prefix.clone()
        } else {
            prefix.join("bin")
        };
        if !same_file(path.parent().unwrap_or(path), &bin) {
            return Ok(None);
        }
        let Some(root) = probe_directory(query, &step(&npm, &["root", "--global"], env)) else {
            return Ok(None);
        };
        if !private_target(&root, &prefix) {
            return Ok(None);
        }
        (prefix, root)
    };
    let real = path.canonicalize()?;
    let mut versions = Vec::new();
    let mut owned = private;
    for package in packages {
        let package_dir = root.join(package);
        let manifest = package_dir.join("package.json");
        if !private_target(&manifest, &root) || !private_target(&manifest, &package_dir) {
            if private {
                bail!("npm package escapes private installation or has no manifest");
            }
            continue;
        }
        let installed: serde_json::Value = serde_json::from_slice(&std::fs::read(&manifest)?)?;
        if !private {
            let entry = installed["bin"][recipe.program].as_str().or_else(|| {
                (package.rsplit('/').next() == Some(recipe.program))
                    .then(|| installed["bin"].as_str())
                    .flatten()
            });
            if installed["name"] != *package
                || !entry.is_some_and(|entry| {
                    let entry = package_dir.join(entry);
                    private_target(&entry, &package_dir) && same_file(&entry, &real)
                })
            {
                continue;
            }
            owned = true;
        }
        let version = installed["version"]
            .as_str()
            .context("installed npm version missing")?
            .to_owned();
        versions.push((*package, version));
    }
    if !owned {
        return Ok(None);
    }
    npm_packages(
        recipe,
        path,
        env,
        NpmInstall {
            npm: &npm,
            dir: &dir,
            private,
        },
        versions,
        query,
    )
    .map(Some)
}

struct NpmInstall<'a> {
    npm: &'a Path,
    dir: &'a Path,
    private: bool,
}

fn npm_packages(
    recipe: &Recipe,
    path: &Path,
    env: &Env,
    NpmInstall { npm, dir, private }: NpmInstall<'_>,
    installed: Vec<(&str, String)>,
    query: &mut QueryFn<'_>,
) -> Result<Candidate> {
    let mut changes = Vec::new();
    let mut versions = Vec::new();
    for (package, current) in installed {
        let latest = json(query(&step(
            npm,
            &[
                "view",
                package,
                "dist-tags.latest",
                "--json",
                "--fetch-retries=0",
                "--fetch-timeout=10000",
            ],
            env,
        ))?)?;
        let latest = latest.as_str().context("npm latest version missing")?;
        match compare_versions(recipe.id, &current, latest) {
            Some(Cmp::Less) => {
                changes.push(format!("{package}@{latest}"));
            }
            Some(Cmp::Equal | Cmp::Greater) => {}
            None => {
                return candidate(
                    recipe,
                    path,
                    env,
                    Status::Manual,
                    format!(
                        "cannot safely compare {package} {current} with published {latest}; no downgrade attempted"
                    ),
                    None,
                );
            }
        }
        versions.push(format!("{package}: {current} → {latest}"));
    }
    let plan = if changes.is_empty() {
        None
    } else {
        let mut command = step(
            npm,
            &[
                "install",
                "--prefix",
                &dir.to_string_lossy(),
                "--no-audit",
                "--no-fund",
                "--ignore-scripts",
            ],
            env,
        );
        command
            .args
            .push(if private { "--save-exact" } else { "--global" }.into());
        command.args.extend(changes);
        Some(Plan {
            id: recipe.id,
            method: if private {
                "private npm pinned package update"
            } else {
                "npm global pinned package update"
            }
            .into(),
            destination: dir.to_path_buf(),
            fetch: None,
            steps: vec![command],
            expected: path.to_path_buf(),
        })
    };
    candidate(
        recipe,
        path,
        env,
        if plan.is_some() {
            Status::Available
        } else {
            Status::Current
        },
        versions.join("; "),
        plan,
    )
}

fn reported_query(query: &mut QueryFn<'_>, command: &Step) -> Option<String> {
    successful(query(command).ok()?).ok()
}

fn patched(mut command: Step, extra: &[(String, String)]) -> Step {
    command.env.extend_from_slice(extra);
    command
}

fn curl_json(env: &Env, url: &str, query: &mut QueryFn<'_>) -> Result<serde_json::Value> {
    let curl = env
        .find("curl")
        .context("curl required to check published metadata")?;
    json(query(&step(
        &curl,
        &[
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--proto",
            "=https",
            "--connect-timeout",
            "5",
            "--max-time",
            "10",
            "--max-filesize",
            "1048576",
            url,
        ],
        env,
    ))?)
}

fn package_update(
    recipe: &Recipe,
    path: &Path,
    env: &Env,
    owner: &str,
    (current, latest): (&str, &str),
    command: Step,
    destination: PathBuf,
) -> Result<Candidate> {
    let status = match compare_versions(recipe.id, current, latest) {
        Some(Cmp::Less) => Status::Available,
        Some(_) => Status::Current,
        None => Status::Manual,
    };
    let plan = (status == Status::Available).then(|| Plan {
        id: recipe.id,
        method: owner.into(),
        destination,
        fetch: None,
        steps: vec![command],
        expected: path.to_path_buf(),
    });
    let suffix = if status == Status::Manual {
        "; cannot order these versions safely, so no downgrade is attempted"
    } else {
        ""
    };
    candidate(
        recipe,
        path,
        env,
        status,
        format!("{owner}: installed {current}, published {latest}{suffix}"),
        plan,
    )
}

fn python_tool(
    recipe: &Recipe,
    path: &Path,
    env: &Env,
    spec: &str,
    private: bool,
    query: &mut QueryFn<'_>,
) -> Result<Option<Candidate>> {
    let (name, pin) = spec
        .split_once("==")
        .map_or((spec, None), |(name, pin)| (name, Some(pin)));
    let name = name.replace('_', "-");
    if let Some(uv) = locate(super::recipe("uv").context("missing uv recipe")?, env) {
        let dir = install_dir(&env.user_dir, recipe.id);
        let flags = if private {
            super::plan::uv_plan(recipe, &dir, spec, &uv)
                .steps
                .remove(0)
                .env
        } else {
            vec![]
        };
        let tools = probe_directory(query, &patched(step(&uv, &["tool", "dir"], env), &flags));
        if let Some(tools) = tools.filter(|tools| !private || private_target(tools, &dir)) {
            let venv = tools.join(&name);
            let interpreter = venv.join(if cfg!(windows) {
                "Scripts/python.exe"
            } else {
                "bin/python"
            });
            let receipt_path = venv.join("uv-receipt.toml");
            if private_target(&receipt_path, &tools) && private_target(&receipt_path, &venv) {
                let receipt: toml::Value =
                    toml::from_str(&std::fs::read_to_string(&receipt_path)?)?;
                let owns = receipt
                    .get("tool")
                    .and_then(|tool| tool.get("entrypoints"))
                    .and_then(toml::Value::as_array)
                    .is_some_and(|apps| {
                        apps.iter().any(|app| {
                            app.get("install-path")
                                .and_then(toml::Value::as_str)
                                .is_some_and(|p| same_file(Path::new(p), path))
                        })
                    })
                    || (private && pin.is_some() && path == interpreter);
                if owns && venv.join("pyvenv.cfg").is_file() && interpreter.is_file() {
                    let iu = interpreter.to_string_lossy();
                    let version = successful(query(&step(
                        &uv,
                        &["pip", "show", "--python", &iu, &name],
                        env,
                    ))?)?;
                    let current = version
                        .lines()
                        .find_map(|line| line.strip_prefix("Version: "))
                        .context("uv tool installed version missing")?;
                    if let Some(pin) = pin {
                        if current == pin {
                            return candidate(
                                recipe,
                                path,
                                env,
                                Status::Current,
                                format!("{name} {pin} matches Dial's compatibility pin"),
                                None,
                            )
                            .map(Some);
                        }
                        return manual(recipe, path, env, format!("{name} {current} does not match Dial's compatibility pin {pin}; an independent upgrade could break the helper" )).map(Some);
                    }
                    let value = pypi(&name, env, query)?;
                    let latest = value["info"]["version"]
                        .as_str()
                        .context("published Python package version missing")?;
                    let pinned = format!("{name}=={latest}");
                    let command = patched(
                        step(
                            &uv,
                            &[
                                "tool",
                                "upgrade",
                                &pinned,
                                "--no-build",
                                "--no-python-downloads",
                            ],
                            env,
                        ),
                        &flags,
                    );
                    return package_update(
                        recipe,
                        path,
                        env,
                        "uv tool upgrade",
                        (current, latest),
                        command,
                        venv,
                    )
                    .map(Some);
                }
            }
        }
    }
    if pin.is_some() {
        return Ok(None);
    }
    if private {
        return python_venv(recipe, path, env, &name, query);
    }
    let Some(pipx) = env.find("pipx") else {
        return python_venv(recipe, path, env, &name, query);
    };
    let Some(list) = reported_query(query, &step(&pipx, &["list", "--json"], env)) else {
        return python_venv(recipe, path, env, &name, query);
    };
    let list: serde_json::Value =
        serde_json::from_str(&list).context("invalid pipx installation metadata")?;
    let Some(venvs) = list["venvs"].as_object() else {
        return python_venv(recipe, path, env, &name, query);
    };
    for (venv_name, data) in venvs {
        let main = &data["metadata"]["main_package"];
        if main["package"] != name || main["package_or_url"] != name || venv_name != &name {
            continue;
        }
        let Some(app) = main["app_paths"].as_array().and_then(|paths| {
            paths.iter().find_map(|app| {
                let path_in_venv = Path::new(app["__Path__"].as_str()?);
                (path_in_venv.is_absolute() && same_file(path, path_in_venv))
                    .then_some(path_in_venv)
            })
        }) else {
            continue;
        };
        let current = main["package_version"]
            .as_str()
            .context("pipx installed version missing")?;
        let value = pypi(&name, env, query)?;
        let latest = value["info"]["version"]
            .as_str()
            .context("published Python package version missing")?;
        let command = step(
            &pipx,
            &["upgrade", &name, "--pip-args", "--only-binary=:all:"],
            env,
        );
        let venv = app
            .parent()
            .and_then(Path::parent)
            .context("invalid pipx entrypoint path")?;
        return package_update(
            recipe,
            path,
            env,
            "pipx upgrade",
            (current, latest),
            command,
            venv.to_path_buf(),
        )
        .map(Some);
    }
    python_venv(recipe, path, env, &name, query)
}

/// Venv installs without a tool-manager receipt need both the console script's private interpreter
/// and an installed wheel RECORD naming that exact script. Never use a bare pip or system Python.
fn python_venv(
    recipe: &Recipe,
    path: &Path,
    env: &Env,
    name: &str,
    query: &mut QueryFn<'_>,
) -> Result<Option<Candidate>> {
    if !cfg!(unix) {
        return Ok(None);
    } // Windows launchers embed rather than expose a shebang.
    use std::io::{BufRead, BufReader, Read};
    let real = path.canonicalize()?;
    let Some(bin) = real.parent().filter(|dir| dir.ends_with("bin")) else {
        return Ok(None);
    };
    let Some(venv) = bin.parent().filter(|dir| dir.join("pyvenv.cfg").is_file()) else {
        return Ok(None);
    };
    let mut script = BufReader::new(std::fs::File::open(&real)?).take(4096);
    let mut line = Vec::new();
    script.read_until(b'\n', &mut line)?;
    let Some(interpreter) = std::str::from_utf8(&line)
        .ok()
        .and_then(|s| s.trim_end().strip_prefix("#!"))
        .map(PathBuf::from)
        .filter(|p| {
            p.parent() == Some(bin)
                && p.file_name()
                    .is_some_and(|f| f.to_string_lossy().starts_with("python"))
                && crate::platform::fs::is_executable(p)
        })
    else {
        return Ok(None);
    };
    let Ok(libs) = std::fs::read_dir(venv.join("lib")) else {
        return Ok(None);
    };
    let dist_prefix = format!("{}-", name.replace('-', "_"));
    for lib in libs
        .flatten()
        .filter(|p| p.file_name().to_string_lossy().starts_with("python"))
    {
        let site = lib.path().join("site-packages");
        if !private_target(&site, venv) {
            continue;
        }
        let Ok(dists) = std::fs::read_dir(&site) else {
            continue;
        };
        for dist in dists.flatten() {
            let path = dist.path();
            let label = dist.file_name();
            let Some(current) = label
                .to_str()
                .and_then(|s| s.strip_prefix(&dist_prefix))
                .and_then(|s| s.strip_suffix(".dist-info"))
            else {
                continue;
            };
            let record = path.join("RECORD");
            if !private_target(&record, &site)
                || !private_target(&record, &path)
                || !record.metadata().is_ok_and(|m| m.len() <= 8 * 1024 * 1024)
            {
                continue;
            }
            let mut csv = csv::ReaderBuilder::new()
                .has_headers(false)
                .from_path(record)?;
            if !csv.records().flatten().any(|r| {
                r.get(0).is_some_and(|p| {
                    let recorded = Path::new(p);
                    recorded.file_name() == real.file_name()
                        && same_file(&site.join(recorded), &real)
                })
            }) {
                continue;
            }
            if path.join("direct_url.json").exists() {
                return manual(recipe, &real, env, "this virtual environment's package was installed from a direct URL, checkout or local file; its source cannot be safely switched to PyPI").map(Some);
            }
            let installer = std::fs::read_to_string(path.join("INSTALLER")).unwrap_or_default();
            let (owner, program) = match installer.trim() {
                "pip" => ("pip (existing virtual environment)", interpreter.clone()),
                "uv" => {
                    let Some(uv) = locate(super::recipe("uv").context("missing uv recipe")?, env)
                    else {
                        return manual(
                            recipe,
                            &real,
                            env,
                            "uv installed this virtual environment's wheel, but uv is unavailable",
                        )
                        .map(Some);
                    };
                    ("uv pip (existing virtual environment)", uv)
                }
                _ => {
                    return manual(
                        recipe,
                        &real,
                        env,
                        "the virtual environment has no supported wheel INSTALLER receipt",
                    )
                    .map(Some);
                }
            };
            let value = pypi(name, env, query)?;
            let latest = value["info"]["version"]
                .as_str()
                .context("published Python package version missing")?;
            let pinned = format!("{name}=={latest}");
            let mut command = if installer.trim() == "pip" {
                let mut command = step(
                    &program,
                    &[
                        "-I",
                        "-m",
                        "pip",
                        "--isolated",
                        "--require-virtualenv",
                        "--disable-pip-version-check",
                        "install",
                        "--no-input",
                        "--no-user",
                        "--prefix",
                        &venv.to_string_lossy(),
                        "--index-url",
                        "https://pypi.org/simple",
                        "--only-binary=:all:",
                        "--upgrade",
                        &pinned,
                    ],
                    env,
                );
                command
                    .env
                    .push(("PIP_CONFIG_FILE".into(), "/dev/null".into()));
                command
            } else {
                step(
                    &program,
                    &[
                        "--no-config",
                        "pip",
                        "install",
                        "--python",
                        &interpreter.to_string_lossy(),
                        "--default-index",
                        "https://pypi.org/simple",
                        "--only-binary",
                        ":all:",
                        "--upgrade",
                        &pinned,
                    ],
                    env,
                )
            };
            command
                .env
                .push(("VIRTUAL_ENV".into(), venv.to_string_lossy().into_owned()));
            return package_update(
                recipe,
                &real,
                env,
                owner,
                (current, latest),
                command,
                venv.to_path_buf(),
            )
            .map(Some);
        }
    }
    Ok(None)
}

fn pypi(name: &str, env: &Env, query: &mut QueryFn<'_>) -> Result<serde_json::Value> {
    let value = curl_json(env, &format!("https://pypi.org/pypi/{name}/json"), query)?;
    ensure!(
        value["urls"].as_array().is_some_and(|urls| urls
            .iter()
            .any(|file| { file["packagetype"] == "bdist_wheel" && file["yanked"] == false })),
        "published Python release has no non-yanked wheel; refusing a source build"
    );
    Ok(value)
}

fn go_tool(
    recipe: &Recipe,
    path: &Path,
    env: &Env,
    spec: &str,
    private: bool,
    query: &mut QueryFn<'_>,
) -> Result<Option<Candidate>> {
    let Some(go) = env.find("go") else {
        return Ok(None);
    };
    let mut flags = vec![
        ("GOWORK".into(), "off".into()),
        ("GO111MODULE".into(), "on".into()),
        ("GOTOOLCHAIN".into(), "local".into()),
    ];
    let go_step = |args: &[&str]| step(&go, args, env);
    let package = spec.split_once('@').map_or(spec, |(p, _)| p);
    let Some(build) = reported_query(query, &go_step(&["version", "-m", &path.to_string_lossy()]))
    else {
        return Ok(None);
    };
    if !build
        .lines()
        .any(|line| line.split_whitespace().eq(["path", package]))
    {
        return Ok(None);
    }
    let Some((module, current)) = build.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        if fields.next()? != "mod" {
            return None;
        }
        let module = fields.next()?;
        let version = fields.next()?;
        (module == package
            || package
                .strip_prefix(module)
                .is_some_and(|tail| tail.starts_with('/')))
        .then_some((module, version))
    }) else {
        return Ok(None);
    };
    // A local replacement or module built from source is not a registry-owned release.
    if build
        .lines()
        .any(|line| line.trim_start().starts_with("=>"))
    {
        return Ok(None);
    }
    let bin = if private {
        path.parent()
            .context("private Go binary has no containing directory")?
            .to_path_buf()
    } else {
        let Some(value) = reported_query(query, &go_step(&["env", "-json", "GOBIN", "GOPATH"]))
        else {
            return Ok(None);
        };
        let value: serde_json::Value = serde_json::from_str(&value)?;
        match value["GOBIN"].as_str().filter(|s| !s.is_empty()) {
            Some(dir) => PathBuf::from(dir),
            None => match value["GOPATH"]
                .as_str()
                .and_then(|s| std::env::split_paths(s).next())
            {
                Some(dir) => dir.join("bin"),
                None => return Ok(None),
            },
        }
    };
    if !bin.is_absolute()
        || !same_file(
            path,
            &bin.join(path.file_name().context("missing Go executable name")?),
        )
        || !path
            .canonicalize()?
            .parent()
            .is_some_and(|dir| same_file(dir, &bin))
    {
        return Ok(None);
    }
    let wanted = format!("{module}@latest");
    let published = json(query(&patched(
        go_step(&["list", "-m", "-json", &wanted]),
        &flags,
    ))?)?;
    ensure!(
        published["Path"] == module && published["Replace"].is_null(),
        "Go module lookup returned a different module"
    );
    let latest = published["Version"]
        .as_str()
        .context("published Go module version missing")?;
    let exact = format!("{package}@{latest}");
    flags.push(("GOBIN".into(), bin.to_string_lossy().into_owned()));
    let command = patched(go_step(&["install", &exact]), &flags);
    package_update(
        recipe,
        path,
        env,
        "Go module install",
        (current, latest),
        command,
        bin,
    )
    .map(Some)
}

fn rustup_tool(
    recipe: &Recipe,
    path: &Path,
    env: &Env,
    component: &str,
    query: &mut QueryFn<'_>,
) -> Result<Option<Candidate>> {
    let Some(rustup) = env.find("rustup") else {
        return Ok(None);
    };
    let rustup_step = |args: &[&str]| step(&rustup, args, env);
    let Some(active) = reported_query(query, &rustup_step(&["show", "active-toolchain"])) else {
        return Ok(None);
    };
    let Some(toolchain) = active.split_whitespace().next().filter(|s| {
        !s.starts_with('-')
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_'))
    }) else {
        return Ok(None);
    };
    let Some(target) = reported_query(
        query,
        &rustup_step(&["which", "--toolchain", toolchain, component]),
    )
    .map(|s| PathBuf::from(s.trim())) else {
        return Ok(None);
    };
    if !target.is_absolute()
        || !target.is_file()
        || !(same_file(path, &target) || same_file(path, &rustup))
    {
        return Ok(None);
    }
    // An exact/pinned toolchain is deliberately not moved to a rolling channel. A fully-qualified
    // binary on PATH would keep pointing at the same dated toolchain even if the default changed.
    if !toolchain.starts_with("stable-") || same_file(path, &target) {
        return manual(recipe, path, env, format!("Rustup owns {component} in {toolchain}, but only the rolling stable proxy can be updated without changing toolchains")).map(Some);
    }
    let status = successful(query(&rustup_step(&["check"]))?)?;
    let (_, info) = status
        .lines()
        .filter_map(|line| line.trim().split_once(" - "))
        .find(|(name, _)| *name == toolchain)
        .context("rustup check did not return the active toolchain")?;
    let (_, versions) = info
        .split_once(':')
        .context("rustup check did not report a version")?;
    let (current, latest) = versions.split_once(" -> ").unwrap_or((versions, versions));
    let version = |s: &str| s.split_whitespace().next().unwrap_or("").to_owned();
    let command = rustup_step(&["update", "--no-self-update", toolchain]);
    let bin = target
        .parent()
        .context("rustup component has no containing directory")?;
    package_update(
        recipe,
        path,
        env,
        "Rustup stable toolchain (updates all installed components)",
        (&version(current), &version(latest)),
        command,
        bin.to_path_buf(),
    )
    .map(Some)
}

fn brew(
    recipe: &Recipe,
    path: &Path,
    env: &Env,
    brew: &Path,
    formula: &str,
    query: &mut QueryFn<'_>,
    refreshed: bool,
) -> Result<Candidate> {
    let value = json(query(&step(brew, &["info", "--json=v2", formula], env))?)?;
    let info = value["formulae"]
        .as_array()
        .and_then(|v| v.first())
        .context("Homebrew formula metadata missing")?;
    let cellar = successful(query(&step(brew, &["--cellar", formula], env))?)?;
    let real = path.canonicalize()?;
    let keg_root = PathBuf::from(cellar.trim());
    let owned = keg_root.is_absolute() && private_target(&real, &keg_root);
    if !owned {
        return candidate(
            recipe,
            path,
            env,
            Status::Manual,
            format!(
                "{} is not owned by Homebrew formula {formula}; update its original installation manually",
                path.display()
            ),
            None,
        );
    }
    // `real` is canonical; `brew --cellar` may return a symlinked prefix (e.g. macOS /var -> /private/var).
    let keg_root_real = keg_root.canonicalize()?;
    let installed = info["installed"]
        .as_array()
        .context("Homebrew installed version metadata missing")?;
    let keg = installed
        .iter()
        .find(|item| {
            item["version"].as_str().is_some_and(|v| {
                let revision = item["revision"].as_u64().unwrap_or(0);
                let folder = if revision == 0
                    || v.rsplit_once('_')
                        .is_some_and(|(_, suffix)| suffix.parse::<u64>().is_ok())
                {
                    v.to_owned()
                } else {
                    format!("{v}_{revision}")
                };
                real.starts_with(keg_root_real.join(folder))
            })
        })
        .context("active binary does not match an installed formula keg")?;
    let current = keg["version"]
        .as_str()
        .context("Homebrew installed version missing")?;
    let (base_version, suffix_revision) = current
        .rsplit_once('_')
        .and_then(|(base, suffix)| suffix.parse::<u64>().ok().map(|revision| (base, revision)))
        .unwrap_or((current, 0));
    let installed_revision = keg["revision"].as_u64().unwrap_or(suffix_revision);
    let latest = info["versions"]["stable"]
        .as_str()
        .context("Homebrew stable version missing")?;
    let tap = info["tap"].as_str().filter(|tap| *tap != "homebrew/core");
    let canonical = info["name"].as_str().unwrap_or(formula);
    ensure!(
        !canonical.is_empty()
            && canonical
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@' | '+')),
        "invalid canonical Homebrew formula name"
    );
    let local_revision = info["revision"].as_u64().unwrap_or(0);
    let (live, revision) = if tap.is_none() {
        let curl = env
            .find("curl")
            .context("curl required to check live Homebrew formula metadata")?;
        let url = format!("https://formulae.brew.sh/api/formula/{canonical}.json");
        let published = json(query(&step(
            &curl,
            &[
                "--fail",
                "--silent",
                "--show-error",
                "--proto",
                "=https",
                "--connect-timeout",
                "5",
                "--max-time",
                "10",
                "--max-filesize",
                "1048576",
                &url,
            ],
            env,
        ))?)?;
        (
            published["versions"]["stable"]
                .as_str()
                .context("published Homebrew stable version missing")?
                .to_owned(),
            published["revision"].as_u64().unwrap_or(0),
        )
    } else {
        (latest.to_owned(), local_revision)
    };
    if keg["built_as_bottle"] == false
        && keg["version"].as_str().is_some_and(|v| v.contains("HEAD"))
    {
        return candidate(
            recipe,
            path,
            env,
            Status::Manual,
            "development Homebrew build; no downgrade attempted".into(),
            None,
        );
    }
    let ordering = compare_versions(recipe.id, base_version, &live);
    let upgrade = matches!(ordering, Some(Cmp::Less))
        || (ordering == Some(Cmp::Equal) && installed_revision < revision);
    let mut target = formula.to_owned();
    if let Some(tap) = tap {
        ensure!(valid_tap(tap), "invalid Homebrew tap name");
        let installed_keg = real
            .strip_prefix(&keg_root_real)?
            .components()
            .next()
            .context("Homebrew keg path missing")?;
        let receipt = std::fs::read(
            keg_root_real
                .join(installed_keg)
                .join("INSTALL_RECEIPT.json"),
        );
        let proven = receipt
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .is_some_and(|receipt| receipt["source"]["tap"] == tap);
        if !proven {
            return candidate(
                recipe,
                path,
                env,
                Status::Manual,
                format!(
                    "Homebrew keg has no installation receipt proving it belongs to tap {tap}; refusing to upgrade a different formula"
                ),
                None,
            );
        }
        target = format!("{tap}/{canonical}");
    }
    let status = match ordering {
        None => Status::Manual,
        Some(_) if upgrade || (tap.is_some() && !refreshed) => Status::Available,
        Some(_) => Status::Current,
    };
    let plan = (status == Status::Available).then(|| {
        let mut steps = Vec::new();
        if (tap.is_some() && !refreshed) || live != latest || revision != local_revision {
            steps.push(step(brew, &["update"], env));
        }
        // Show the conditional command for tap refreshes even when cached metadata has no upgrade.
        if upgrade || (tap.is_some() && !refreshed) {
            steps.push(step(brew, &["upgrade", &target], env));
        }
        Plan {
            id: recipe.id,
            method: if tap.is_some() {
                "Homebrew tap refresh and conditional upgrade"
            } else {
                "Homebrew formula upgrade (shared Homebrew installation)"
            }
            .into(),
            destination: keg_root,
            fetch: None,
            steps,
            expected: path.to_path_buf(),
        }
    });
    candidate(
        recipe,
        path,
        env,
        status,
        if let Some(tap) = tap {
            if refreshed {
                format!(
                    "Homebrew {tap}/{canonical}: installed {current} revision {installed_revision}, refreshed stable {live} revision {revision}."
                )
            } else {
                format!(
                    "Homebrew {tap}/{canonical}: installed {current} revision {installed_revision}. Refresh shared formula metadata, then upgrade only if the tap offers a verified newer stable version."
                )
            }
        } else {
            format!(
                "Homebrew {formula}: installed {current} revision {installed_revision}, published stable {live} revision {revision}. Unknown/development versions are never downgraded."
            )
        },
        plan,
    )
}

fn valid_tap(tap: &str) -> bool {
    tap.split_once('/').is_some_and(|(owner, repo)| {
        [owner, repo].into_iter().all(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        })
    })
}

/// Stable numeric versions only. Unknown/prerelease versions never authorize an install.
/// llama.cpp build numbers are a separate namespace from semantic release versions.
fn compare_versions(id: &str, installed: &str, upstream: &str) -> Option<Cmp> {
    fn build(s: &str) -> Option<u64> {
        let s = s.trim();
        if let Some((_, tail)) = s.split_once("(build ") {
            return tail
                .split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok();
        }
        let s = s
            .strip_prefix('b')
            .or_else(|| s.strip_prefix("version: "))?;
        s.split_whitespace().next()?.parse().ok()
    }
    if id == "llama-cpp" {
        if let (Some(a), Some(b)) = (build(installed), build(upstream)) {
            return Some(a.cmp(&b));
        }
        if build(installed).is_some() || build(upstream).is_some() {
            return None;
        }
    }
    if id == "sd-cpp" && (installed.starts_with("master-") || upstream.starts_with("master-")) {
        let (a, _) = sd_tag(installed.trim())?;
        let (b, _) = sd_tag(upstream.trim())?;
        return Some(a.cmp(&b));
    }
    fn numeric(s: &str) -> Option<Vec<u64>> {
        let s = s.trim().strip_prefix('v').unwrap_or(s.trim());
        if s.is_empty() || s.chars().any(|c| !c.is_ascii_digit() && c != '.') {
            return None;
        }
        let mut parts: Vec<u64> = s
            .split('.')
            .map(str::parse)
            .collect::<std::result::Result<_, _>>()
            .ok()?;
        while parts.len() < 3 {
            parts.push(0);
        }
        Some(parts)
    }
    Some(numeric(installed)?.cmp(&numeric(upstream)?))
}

fn upstream(
    recipe: &Recipe,
    path: &Path,
    env: &Env,
    prebuilt: super::prebuilt::Prebuilt,
    query: &mut QueryFn<'_>,
) -> Result<Candidate> {
    // helm_ls rejects --version; its `version` subcommand reports the build instead.
    let version_args: &[&str] = if recipe.id == "helm_ls" {
        &["version"]
    } else {
        &["--version"]
    };
    let version_query = query(&step(path, version_args, env))?;
    ensure!(
        version_query.code == 0,
        "version query failed: {}",
        version_query.stderr
    );
    let current = format!("{}\n{}", version_query.stdout, version_query.stderr);
    if recipe.id == "node" {
        return node_archive(recipe, path, env, prebuilt, current.trim(), query);
    }
    let repo = match recipe.id {
        "llama-cpp" => "ggml-org/llama.cpp",
        "sd-cpp" => "leejet/stable-diffusion.cpp",
        "mlx-serve" => "ddalcu/mlx-serve",
        "bun" => "oven-sh/bun",
        "uv" => "astral-sh/uv",
        "ollama" => "ollama/ollama",
        "lua-language-server" => "LuaLS/lua-language-server",
        "zls" => "zigtools/zls",
        "marksman" => "artempyanykh/marksman",
        "texlab" => "latex-lsp/texlab",
        "gleam" => "gleam-lang/gleam",
        "helm_ls" => "mrjosh/helm-ls",
        _ => bail!("no upstream release source mapped"),
    };
    let curl = env
        .find("curl")
        .context("curl required for read-only upstream release checks")?;
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let value = json(query(&step(
        &curl,
        &[
            "--fail",
            "--silent",
            "--show-error",
            "--proto",
            "=https",
            "--connect-timeout",
            "5",
            "--max-time",
            "10",
            "--max-filesize",
            "1048576",
            "-H",
            "Accept: application/vnd.github+json",
            &url,
        ],
        env,
    ))?)?;
    ensure!(
        value["draft"] == false && value["prerelease"] == false,
        "upstream latest is not a stable published release"
    );
    let latest = value["tag_name"].as_str().context("upstream tag missing")?;
    ensure!(release_token(latest), "invalid upstream tag");
    let stable_build = if recipe.id == "llama-cpp" && !latest.starts_with('b') {
        if let Some(asset) = value["assets"]
            .as_array()
            .and_then(|assets| assets.iter().find(|a| a["name"] == "nightly-tag.txt"))
        {
            let url = asset["browser_download_url"]
                .as_str()
                .context("nightly tag asset URL missing")?;
            ensure!(
                url.starts_with("https://github.com/ggml-org/llama.cpp/releases/download/"),
                "unexpected nightly tag asset host/path"
            );
            let digest = asset["digest"]
                .as_str()
                .and_then(|s| s.strip_prefix("sha256:"))
                .context("nightly tag asset has no upstream SHA-256")?;
            let body = successful(query(&step(
                &curl,
                &[
                    "--fail",
                    "--silent",
                    "--show-error",
                    "--location",
                    "--proto",
                    "=https",
                    "--proto-redir",
                    "=https",
                    "--connect-timeout",
                    "5",
                    "--max-time",
                    "10",
                    "--max-filesize",
                    "1024",
                    url,
                ],
                env,
            ))?)?;
            ensure!(
                dial_core::sha256_hex(body.as_bytes()) == digest,
                "nightly tag digest mismatch"
            );
            let tag = body.trim();
            ensure!(
                tag.strip_prefix('b')
                    .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())),
                "invalid nightly build tag"
            );
            Some(tag.to_owned())
        } else {
            None
        }
    } else {
        None
    };
    let installed = archive_reported_version(recipe.id, &current);
    let latest_version = if recipe.id == "bun" {
        latest.strip_prefix("bun-v").unwrap_or(latest)
    } else {
        stable_build.as_deref().unwrap_or(latest)
    };
    let relation = compare_versions(recipe.id, &installed, latest_version);
    let archive = if relation == Some(Cmp::Less) {
        matching_asset(prebuilt, repo, latest, &value).map(|mut archive| {
            archive.version = latest_version.to_owned();
            archive
        })
    } else {
        None
    };
    archive_candidate(recipe, path, env, &installed, latest_version, archive)
}

fn archive_reported_version(id: &str, current: &str) -> String {
    // llama.cpp --version prints `version: 11868 (...)`, not a semantic release version.
    if id == "llama-cpp" {
        current
            .lines()
            .find_map(|s| {
                s.trim()
                    .strip_prefix("version: ")
                    .map(|s| format!("b{}", s.split_whitespace().next().unwrap_or("")))
            })
            .unwrap_or_else(|| current.trim().to_owned())
    } else if id == "sd-cpp" {
        current
            .split_whitespace()
            .find(|s| s.starts_with("master-"))
            .unwrap_or(current.trim())
            .to_owned()
    } else if id == "ollama" {
        // With a server running, the first line is that server's version; a differing client adds
        // `Warning: client version is X`. The client is the installed program.
        current
            .lines()
            .find_map(|line| line.split_once("client version is "))
            .or_else(|| current.split_once("ollama version is "))
            .map_or(current, |(_, version)| version)
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned()
    } else if id == "helm_ls" {
        // `Helm-ls version: v0.5.5` (or `master` for unversioned builds); its commit hash and build
        // date must not be read as a version.
        current
            .lines()
            .find_map(|line| line.trim().strip_prefix("Helm-ls version:"))
            .unwrap_or(current.trim())
            .trim()
            .to_owned()
    } else {
        current
            .split_whitespace()
            .find(|s| {
                s.trim_start_matches('v')
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit())
            })
            .unwrap_or(current.trim())
            .to_owned()
    }
}

fn release_token(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

fn valid_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn matching_asset(
    prebuilt: super::prebuilt::Prebuilt,
    repo: &str,
    tag: &str,
    release: &serde_json::Value,
) -> Option<ArchiveUpdate> {
    let pinned = prebuilt.asset(super::prebuilt::current_platform()?)?;
    let pinned_name = pinned.url.rsplit('/').next()?;
    let mut name = pinned_name.replace(prebuilt.version, tag);
    if let (Some(old), Some(new)) = (sd_tag(prebuilt.version), sd_tag(tag)) {
        name = pinned_name.replace(old.1, new.1);
    }
    let url = format!("https://github.com/{repo}/releases/download/{tag}/{name}");
    let asset = release["assets"]
        .as_array()?
        .iter()
        .find(|asset| asset["name"] == name && asset["browser_download_url"] == url)?;
    let digest = asset["digest"]
        .as_str()?
        .strip_prefix("sha256:")
        .filter(|s| valid_digest(s))?;
    Some(ArchiveUpdate {
        url,
        sha256: digest.into(),
        format: pinned.format,
        binary: prebuilt.binary,
        version: tag.into(),
    })
}

fn sd_tag(s: &str) -> Option<(u64, &str)> {
    let (build, hash) = s.strip_prefix("master-")?.split_once('-')?;
    (hash.len() >= 7 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some((build.parse().ok()?, hash))
}

fn node_archive(
    recipe: &Recipe,
    path: &Path,
    env: &Env,
    prebuilt: super::prebuilt::Prebuilt,
    installed: &str,
    query: &mut QueryFn<'_>,
) -> Result<Candidate> {
    let Some(pinned) = super::prebuilt::current_platform().and_then(|p| prebuilt.asset(p)) else {
        return manual(
            recipe,
            path,
            env,
            "no Node.js release archive is known for this platform",
        );
    };
    if !pinned.url.starts_with("https://nodejs.org/dist/") {
        return manual(
            recipe,
            path,
            env,
            "this Node.js build comes from Node unofficial-builds; no verified rolling release manifest is configured for this platform",
        );
    }
    let major = prebuilt
        .version
        .split('.')
        .next()
        .context("Node.js LTS version missing")?;
    let curl = env
        .find("curl")
        .context("curl required to check the Node.js release manifest")?;
    let url = format!("https://nodejs.org/dist/latest-v{major}.x/SHASUMS256.txt");
    let sums = successful(query(&step(
        &curl,
        &[
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--proto",
            "=https",
            "--max-time",
            "10",
            "--max-filesize",
            "65536",
            &url,
        ],
        env,
    ))?)?;
    let tail = pinned
        .url
        .rsplit('/')
        .next()
        .and_then(|name| name.split_once(prebuilt.version))
        .map(|(_, tail)| tail)
        .context("invalid pinned Node.js archive name")?;
    let (version, name, sha256) = sums
        .lines()
        .find_map(|line| {
            let mut fields = line.split_whitespace();
            let sha = fields.next().filter(|s| valid_digest(s))?;
            let name = fields.next()?;
            let version = name.strip_prefix("node-v")?.strip_suffix(tail)?;
            (version.split('.').next() == Some(major)
                && compare_versions("node", version, version).is_some())
            .then_some((version, name, sha))
        })
        .context("Node.js checksum manifest does not name this platform's release archive")?;
    let archive = ArchiveUpdate {
        url: format!("https://nodejs.org/dist/v{version}/{name}"),
        sha256: sha256.into(),
        format: pinned.format,
        binary: prebuilt.binary,
        version: version.into(),
    };
    archive_candidate(recipe, path, env, installed, version, Some(archive))
}

fn archive_candidate(
    recipe: &Recipe,
    path: &Path,
    env: &Env,
    installed: &str,
    latest: &str,
    archive: Option<ArchiveUpdate>,
) -> Result<Candidate> {
    let (status, explanation) = match compare_versions(recipe.id, installed, latest) {
        Some(Cmp::Equal) => (Status::Current, "matches latest published stable"),
        Some(Cmp::Greater) => (Status::Current, "newer installation retained; no downgrade"),
        Some(Cmp::Less) if archive.is_some() => (
            Status::Available,
            "replace the Dial-owned archive with the verified matching release",
        ),
        Some(Cmp::Less) => (
            Status::Manual,
            "no matching platform/variant archive with a published SHA-256 was found",
        ),
        None => (
            Status::Manual,
            "installed and published versions cannot be ordered safely; no downgrade attempted",
        ),
    };
    let plan = (status == Status::Available).then(|| Plan {
        id: recipe.id,
        method: "verified Dial archive replacement".into(),
        destination: install_dir(&env.user_dir, recipe.id),
        fetch: None,
        steps: vec![],
        expected: path.to_path_buf(),
    });
    let mut result = candidate(
        recipe,
        path,
        env,
        status,
        format!("installed {installed}, upstream {latest}: {explanation}"),
        plan,
    )?;
    if status == Status::Available {
        result.archive = archive;
    }
    Ok(result)
}

fn mlx(recipe: &Recipe, path: &Path, env: &Env, query: &mut QueryFn<'_>) -> Result<Candidate> {
    let root = crate::config::paths::python_dir(&env.user_dir);
    // uv's venv Python is normally a symlink to its interpreter cache outside this directory.
    // Prove ownership of the venv directory, not of the shared interpreter target.
    ensure!(
        private_target(&root, &env.user_dir)
            && path
                .parent()
                .is_some_and(|parent| private_target(parent, &root))
            && root.join(".venv/pyvenv.cfg").is_file(),
        "MLX interpreter is not in Dial's private Python environment"
    );
    let manifest: toml::Value = toml::from_str(PYPROJECT)?;
    let deps = manifest["project"]["dependencies"]
        .as_array()
        .context("embedded Python dependencies missing")?;
    let mut pins = Vec::new();
    for dep in deps {
        let dep = dep.as_str().context("invalid Python dependency")?;
        if let Some((name, version)) = dep.split_once("==") {
            pins.push((name.split('[').next().unwrap_or(name), version));
        }
    }
    let script = "import importlib.metadata as m,json; print(json.dumps({p:m.version(p) for p in ['mlx-lm','mlx-vlm','rich']}))";
    let installed = json(query(&step(path, &["-I", "-B", "-c", script], env))?)?;
    let mut change = false;
    let mut versions = Vec::new();
    for (package, target) in pins {
        let current = installed[package]
            .as_str()
            .context("MLX package version missing")?;
        // A source pin has an exact development version. Only older stable releases may
        // migrate automatically; an unknown fork or newer release stays manual.
        let release = target
            .split_once(".dev")
            .map_or(target, |(release, _)| release);
        match (
            current == target,
            compare_versions(package, current, release),
        ) {
            (true, _) => {}
            (false, Some(Cmp::Less)) => change = true,
            _ => {
                return candidate(
                    recipe,
                    path,
                    env,
                    Status::Manual,
                    format!(
                        "{package} {current} is newer/development or incomparable with embedded compatibility pin {target}; no downgrade attempted"
                    ),
                    None,
                );
            }
        }
        versions.push(format!("{package} {current} (compatible pin {target})"));
    }
    let rich = installed["rich"].as_str().context("rich version missing")?;
    let rich_ok = compare_versions("rich", rich, "14.0.0").is_some_and(|o| o != Cmp::Less)
        && compare_versions("rich", rich, "15.0.0") == Some(Cmp::Less);
    if !rich_ok {
        return candidate(
            recipe,
            path,
            env,
            Status::Manual,
            format!(
                "rich {rich} outside embedded compatibility range >=14,<15; review private runtime manually"
            ),
            None,
        );
    }
    let uv = locate(super::recipe("uv").context("uv recipe missing")?, env)
        .context("uv unavailable for private runtime sync")?;
    let dir = root;
    ensure!(
        !dir.join("pyproject.toml").is_symlink() && !dir.join("uv.lock").is_symlink(),
        "MLX manifest or lockfile is a symlink; refusing to overwrite"
    );
    let mut sync = step(
        &uv,
        &[
            "sync",
            "--project",
            &dir.to_string_lossy(),
            "--no-dev",
            "--locked",
        ],
        env,
    );
    sync.env.push((
        "UV_PROJECT_ENVIRONMENT".into(),
        dir.join(".venv").display().to_string(),
    ));
    sync.env.push(("UV_NO_CONFIG".into(), "1".into()));
    if !change {
        change = std::fs::read(dir.join("pyproject.toml")).ok().as_deref()
            != Some(PYPROJECT.as_bytes())
            || std::fs::read(dir.join("uv.lock")).ok().as_deref() != Some(UV_LOCK);
    }
    if !change {
        // uv checks installed artifacts (including Git provenance and transitive packages)
        // without modifying the project or contacting a registry.
        let mut check = sync.clone();
        check.args.extend(["--offline".into(), "--check".into()]);
        let result = query(&check)?;
        match result.code {
            0 => {}
            1 => change = true,
            _ => bail!(
                "uv could not check the locked MLX environment: {}",
                result.stderr
            ),
        }
    }
    let plan = if change {
        Some(Plan {
            id: recipe.id,
            method: "private MLX embedded compatibility pins".into(),
            destination: dir.clone(),
            fetch: None,
            steps: vec![sync],
            expected: path.into(),
        })
    } else {
        None
    };
    candidate(
        recipe,
        path,
        env,
        if change {
            Status::Available
        } else {
            Status::Current
        },
        format!(
            "{}; rich {rich}. {}",
            versions.join("; "),
            if change {
                "Sync to Dial's bundled runtime lockfile available."
            } else {
                "Matches Dial's bundled runtime lockfile."
            }
        ),
        plan,
    )
}

#[cfg(test)]
mod tests;
