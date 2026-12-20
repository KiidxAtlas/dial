//! Turns a recipe into the exact commands that will run, without sudo. Language-server plans
//! leave install destinations to their package managers; private runtime plans use Dial storage.

use super::prebuilt::Asset;
use super::{Env, Method, Recipe, install_dir, locate, recipe};
use std::path::{Path, PathBuf};

/// One command in a plan. `program` is the resolved executable path, so the confirmation shows
/// exactly what will run and the step does not depend on the caller's `PATH`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl Step {
    /// Shown to the user before anything runs.
    pub fn display(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// A verified archive download, run before any step. Nothing is fetched without the plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetch {
    pub asset: Asset,
    /// Install directory the archive is unpacked into.
    pub dest: PathBuf,
    /// More verified archives fetched the same way, such as a source build's dependencies.
    pub also: Vec<Fetch>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub id: &'static str,
    /// Human label, for example `npm into ~/.dial/tools/bun`.
    pub method: String,
    /// Where the install lands, shown in the confirmation. Relative for Homebrew.
    pub destination: PathBuf,
    /// A direct download, run before `steps`.
    pub fetch: Option<Fetch>,
    pub steps: Vec<Step>,
    /// Where the installed program is expected once the steps succeed (empty: look on `PATH`).
    pub expected: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blocked {
    /// Nothing automatic is possible; the hint tells the user what to do.
    Manual(String),
    /// Required package managers are not on `PATH`.
    NoPackageManager(Vec<&'static str>),
}

impl std::fmt::Display for Blocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Manual(hint) => write!(f, "{hint}"),
            Self::NoPackageManager(tools) => write!(
                f,
                "needs {} on PATH; install one of them first, then retry",
                tools.join(" or ")
            ),
        }
    }
}

/// Check before planning or installing prerequisites: a blocked server must not install uv.
pub(super) fn check_install(recipe: &Recipe) -> Result<(), Blocked> {
    if let Some(path) = crate::llm::local_format::server_override(recipe.id) {
        return Err(Blocked::Manual(format!(
            "Check the configured {} executable at {} or unset the override before installing.",
            recipe.title,
            path.display()
        )));
    }
    if recipe.id == "muse-inference" && !super::run::muse_host_supported() {
        return Err(Blocked::Manual(super::MUSE_INSTALL_HINT.into()));
    }
    Ok(())
}

/// Plans the first method whose package manager is available, in the recipe's order. A direct
/// download is the last resort, and only on platforms that have a pinned archive.
/// Callers check `requires` themselves, because readiness depends on other recipes.
pub fn plan(recipe: &Recipe, env: &Env) -> Result<Plan, Blocked> {
    check_install(recipe)?;
    plan_methods(recipe, env)
}

fn plan_methods(recipe: &Recipe, env: &Env) -> Result<Plan, Blocked> {
    if recipe.id == "whisper-cpp"
        && let Some(expected) = locate(recipe, env)
    {
        return Ok(Plan {
            id: recipe.id,
            method: "reuse installed whisper-cli".into(),
            destination: super::whisper_model_path(&env.user_dir)
                .parent()
                .expect("Whisper model has a parent directory")
                .to_path_buf(),
            fetch: None,
            steps: Vec::new(),
            expected,
        });
    }
    let destination = install_dir(&env.user_dir, recipe.id);
    let mut missing = Vec::new();
    for method in recipe.methods {
        match *method {
            Method::Manual(hint) => return Err(Blocked::Manual(hint.to_owned())),
            Method::Npm(packages) => match find_npm(env) {
                Some(npm) => return Ok(npm_plan(recipe, env, &destination, packages, &npm)),
                None => missing.push("npm"),
            },
            Method::Uv(package) => match find_uv(env) {
                Some(uv) => return Ok(uv_plan(recipe, &destination, package, &uv)),
                None => missing.push("uv"),
            },
            Method::NpmGlobal(packages) => match env.find("npm") {
                Some(npm) => return Ok(global_plan(recipe, packages, &npm, env)),
                None => missing.push("npm"),
            },
            Method::UvTool(package) => match find_uv(env) {
                Some(uv) => return Ok(tool_plan(recipe, package, &uv)),
                None => missing.push("uv"),
            },
            // Never upgrade an incompatible user runtime through its package manager.
            Method::Brew(_) if cfg!(windows) || env.find(recipe.program).is_some() => continue,
            Method::Brew(formula) => match env.find("brew") {
                Some(brew) => return Ok(brew_plan(recipe, formula, &brew)),
                None if cfg!(target_os = "macos") => missing.push("brew"),
                None => (),
            },
            Method::NixBuild(flake) => match env.find("nix") {
                Some(nix) => {
                    return Ok(Plan {
                        id: recipe.id,
                        method: "Nix store (private result link; no profile changes)".into(),
                        destination: destination.clone(),
                        expected: destination.join(recipe.artifact),
                        fetch: None,
                        steps: vec![Step {
                            program: program_text(&nix),
                            args: vec![
                                "--extra-experimental-features".into(),
                                "nix-command flakes".into(),
                                "build".into(),
                                "--out-link".into(),
                                program_text(&destination.join("result")),
                                flake.into(),
                            ],
                            env: Vec::new(),
                        }],
                    });
                }
                None => missing.push("nix"),
            },
            Method::Go(package) => match env.find("go") {
                Some(go) => return Ok(go_plan(recipe, package, &go)),
                None => missing.push("go"),
            },
            Method::Rustup(component) => match env.find("rustup") {
                Some(rustup) => return Ok(rustup_plan(recipe, component, &rustup)),
                None => missing.push("rustup"),
            },
            Method::Download(prebuilt) => {
                if let Some(asset) = super::prebuilt::current_platform()
                    .and_then(|platform| prebuilt.asset(platform))
                    .filter(|_| !super::source_build::prebuilt_blocked(recipe))
                {
                    if let Some(blocked) =
                        missing_runtime(recipe, prebuilt.version, env, java_home().as_deref())
                    {
                        return Err(blocked);
                    }
                    let mut planned = download_plan(recipe, &destination, prebuilt.version, asset);
                    planned
                        .steps
                        .extend(after_download(recipe, &destination, env));
                    return Ok(planned);
                }
            }
            Method::Cmake(source) if source.applies_here() => {
                // Prefer CMake on PATH; an already-installed uv can run a pinned CMake instead.
                return super::source_build::plan(recipe, source, env, &destination, find_uv(env));
            }
            Method::Cmake(_) => {}
        }
    }
    if missing.is_empty() && recipe.program.is_empty() {
        Err(Blocked::Manual(format!(
            "no prebuilt runtime for {} on this platform",
            recipe.title
        )))
    } else if missing.is_empty() {
        Err(Blocked::Manual(format!(
            "no automatic installer for {} on this system; install it for your platform and put {} on PATH, then check again",
            recipe.title, recipe.program
        )))
    } else {
        missing.sort_unstable();
        missing.dedup();
        Err(Blocked::NoPackageManager(missing))
    }
}

fn program_text(path: &Path) -> String {
    path.display().to_string()
}

/// `npm` on `PATH`, or the one that comes with a Node.js Dial installed.
pub(super) fn find_npm(env: &Env) -> Option<PathBuf> {
    env.find("npm").or_else(|| {
        let node = super::installed(recipe("node")?, env)?;
        let npm = node.parent()?.join("npm");
        crate::platform::fs::executable_candidate(&npm)
    })
}

/// `uv` on `PATH`, or the one Dial installed.
fn find_uv(env: &Env) -> Option<PathBuf> {
    locate(recipe("uv")?, env)
}

/// A `PATH` that starts with the directory of `program`, so scripts such as npm find the node
/// beside them even when that node is not on the user's `PATH`.
fn path_with(program: &Path, env: &Env) -> String {
    let dirs = program
        .parent()
        .into_iter()
        .map(Path::to_path_buf)
        .chain(env.path.iter().cloned());
    std::env::join_paths(dirs)
        .map(|joined| joined.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn npm_plan(recipe: &Recipe, env: &Env, destination: &Path, packages: &[&str], npm: &Path) -> Plan {
    let mut args = vec![
        "install".to_owned(),
        "--prefix".to_owned(),
        program_text(destination),
        "--no-audit".to_owned(),
        "--no-fund".to_owned(),
    ];
    args.extend(packages.iter().map(|package| (*package).to_owned()));
    Plan {
        id: recipe.id,
        method: format!("npm into {}", destination.display()),
        destination: destination.to_path_buf(),
        fetch: None,
        steps: vec![Step {
            program: program_text(npm),
            args,
            env: vec![("PATH".into(), path_with(npm, env))],
        }],
        expected: destination.join(recipe.artifact),
    }
}

pub(super) fn uv_plan(recipe: &Recipe, destination: &Path, package: &str, uv: &Path) -> Plan {
    let mut args = vec!["tool".into(), "install".into()];
    let mut env = vec![
        ("UV_TOOL_DIR".into(), program_text(&destination.join("uv"))),
        (
            "UV_TOOL_BIN_DIR".into(),
            program_text(&destination.join("bin")),
        ),
    ];
    if matches!(
        recipe.id,
        "piper" | "muse-inference" | crate::llm::download::HUB_HELPER
    ) {
        args.extend(
            [
                "--no-config",
                "--managed-python",
                "--python",
                "3.12",
                "--no-build",
                "--default-index",
                "https://pypi.org/simple",
            ]
            .map(String::from),
        );
        env.push((
            "UV_PYTHON_INSTALL_DIR".into(),
            program_text(&destination.join("python")),
        ));
        env.push((
            "UV_PYTHON_BIN_DIR".into(),
            program_text(&destination.join("python-bin")),
        ));
    }
    args.push(package.into());
    Plan {
        id: recipe.id,
        method: format!("uv tool into {}", destination.display()),
        destination: destination.to_path_buf(),
        fetch: None,
        steps: vec![Step {
            program: program_text(uv),
            args,
            env,
        }],
        expected: destination.join(recipe.artifact),
    }
}

fn global_plan(recipe: &Recipe, packages: &[&str], npm: &Path, env: &Env) -> Plan {
    let mut args = vec![
        "install".into(),
        "--global".into(),
        "--no-audit".into(),
        "--no-fund".into(),
    ];
    args.extend(packages.iter().map(|package| (*package).to_owned()));
    Plan {
        id: recipe.id,
        method: "npm global (configured npm prefix)".into(),
        destination: PathBuf::from("npm global prefix"),
        fetch: None,
        steps: vec![Step {
            program: program_text(npm),
            args,
            env: vec![("PATH".into(), path_with(npm, env))],
        }],
        expected: PathBuf::new(),
    }
}

fn tool_plan(recipe: &Recipe, package: &str, uv: &Path) -> Plan {
    Plan {
        id: recipe.id,
        method: "uv tool (configured uv tool directories)".into(),
        destination: PathBuf::from("uv tool directories"),
        fetch: None,
        steps: vec![Step {
            program: program_text(uv),
            args: vec!["tool".into(), "install".into(), package.into()],
            env: Vec::new(),
        }],
        expected: PathBuf::new(),
    }
}

fn brew_plan(recipe: &Recipe, formula: &str, brew: &Path) -> Plan {
    Plan {
        id: recipe.id,
        method: "Homebrew (no sudo; installs into Homebrew's prefix)".into(),
        destination: PathBuf::from("Homebrew prefix"),
        fetch: None,
        steps: vec![Step {
            program: program_text(brew),
            args: vec!["install".into(), formula.into()],
            env: Vec::new(),
        }],
        expected: PathBuf::new(),
    }
}

fn go_plan(recipe: &Recipe, package: &str, go: &Path) -> Plan {
    Plan {
        id: recipe.id,
        method: "go install (configured GOBIN or GOPATH/bin)".into(),
        destination: PathBuf::from("GOBIN or GOPATH/bin"),
        fetch: None,
        steps: vec![Step {
            program: program_text(go),
            args: vec!["install".into(), package.into()],
            env: Vec::new(),
        }],
        expected: PathBuf::new(),
    }
}

fn rustup_plan(recipe: &Recipe, component: &str, rustup: &Path) -> Plan {
    Plan {
        id: recipe.id,
        method: "rustup component (installs into the Rust toolchain, no sudo)".into(),
        destination: PathBuf::from("Rust toolchain"),
        fetch: None,
        steps: vec![Step {
            program: program_text(rustup),
            args: vec!["component".into(), "add".into(), component.into()],
            env: Vec::new(),
        }],
        expected: PathBuf::new(),
    }
}

fn download_plan(
    recipe: &Recipe,
    destination: &Path,
    version: &str,
    asset: &'static Asset,
) -> Plan {
    Plan {
        id: recipe.id,
        method: format!(
            "download {} {version} into {} (sha256 checked)",
            recipe.title,
            destination.display()
        ),
        destination: destination.to_path_buf(),
        fetch: Some(Fetch {
            asset: *asset,
            dest: destination.to_path_buf(),
            also: Vec::new(),
        }),
        steps: Vec::new(),
        expected: destination.join(download_binary(recipe)),
    }
}

/// `JAVA_HOME` when set; jdtls' launcher prefers it over `java` on `PATH`.
pub(super) fn java_home() -> Option<PathBuf> {
    std::env::var_os("JAVA_HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

/// The first runtime the pinned release of `recipe` launches through that is not on `PATH`.
/// Checked before anything is downloaded; versions are verified by the runner just before.
pub(super) fn missing_runtime(
    recipe: &Recipe,
    version: &str,
    env: &Env,
    java_home: Option<&Path>,
) -> Option<Blocked> {
    let runtime = super::download_runtimes(recipe.id)
        .iter()
        .find(|runtime| super::find_runtime(runtime, env, java_home).is_none())?;
    Some(Blocked::Manual(format!(
        "{} {version} runs on {}, which was not found on PATH: {}; then check again",
        recipe.title, runtime.title, runtime.hint
    )))
}

/// Steps after a pinned download. ElixirLS builds itself with the user's Elixir on first launch;
/// doing that during setup keeps the first editor start within the language-server timeout.
fn after_download(recipe: &Recipe, destination: &Path, env: &Env) -> Option<Step> {
    if recipe.id != "elixir-ls" {
        return None;
    }
    let elixir = env.find("elixir")?;
    Some(Step {
        program: program_text(&elixir),
        args: vec![program_text(&destination.join("quiet_install.exs"))],
        // The launchers install with MIX_ENV=prod; the same environment shares Mix's cache entry.
        env: vec![("MIX_ENV".into(), "prod".into())],
    })
}

fn download_binary(recipe: &Recipe) -> &'static str {
    recipe
        .methods
        .iter()
        .find_map(|method| match method {
            Method::Download(prebuilt) => Some(prebuilt.binary),
            _ => None,
        })
        .unwrap_or("")
}

/// Required dependencies that are not ready yet.
pub fn unmet_requirements(recipe: &Recipe, env: &Env) -> Vec<&'static str> {
    recipe
        .requires
        .iter()
        .copied()
        .filter(|id| super::recipe(id).is_none_or(|required| locate(required, env).is_none()))
        .collect()
}

/// Plan a preview for a missing tool, accounting for `uv` or `node` that the runner installs first.
/// The actual installer always resolves the executable again after the prerequisite is installed.
pub(super) fn preview_plan(recipe: &Recipe, env: &Env) -> Result<Plan, Blocked> {
    check_install(recipe)?;
    let planned = plan_methods(recipe, env);
    if planned.is_ok() {
        return planned;
    }
    let unmet = unmet_requirements(recipe, env);
    if unmet.contains(&"uv") {
        let uv_method = recipe.methods.iter().find_map(|method| match method {
            Method::Uv(package) => Some((false, *package)),
            Method::UvTool(package) => Some((true, *package)),
            _ => None,
        });
        if let Some((is_tool, package)) = uv_method {
            // Piper bootstraps a private copy of uv rather than installing through Homebrew.
            let uv_env;
            let env_for_uv = if recipe.id == "piper" {
                uv_env = Env {
                    path: Vec::new(),
                    user_dir: env.user_dir.clone(),
                };
                &uv_env
            } else {
                env
            };
            let uv = plan(super::recipe("uv").expect("registered uv"), env_for_uv)?;
            let command = if uv.expected.as_os_str().is_empty() {
                PathBuf::from("uv")
            } else {
                uv.expected
            };
            return Ok(if is_tool {
                tool_plan(recipe, package, &command)
            } else {
                uv_plan(
                    recipe,
                    &install_dir(&env.user_dir, recipe.id),
                    package,
                    &command,
                )
            });
        }
    }
    if unmet.contains(&"node") {
        let npm_method = recipe.methods.iter().find_map(|method| match method {
            Method::Npm(packages) => Some((false, *packages)),
            Method::NpmGlobal(packages) => Some((true, *packages)),
            _ => None,
        });
        if let Some((is_global, packages)) = npm_method {
            let node = plan(super::recipe("node").expect("registered node"), env)?;
            let npm_name = if cfg!(windows) { "npm.cmd" } else { "npm" };
            let command = node
                .expected
                .parent()
                .map(|dir| dir.join(npm_name))
                .unwrap_or_else(|| PathBuf::from(npm_name));
            return Ok(if is_global {
                global_plan(recipe, packages, &command, env)
            } else {
                npm_plan(
                    recipe,
                    env,
                    &install_dir(&env.user_dir, recipe.id),
                    packages,
                    &command,
                )
            });
        }
    }
    planned
}

/// A local, read-only check of whether setup can run, including declared prerequisites.
pub fn setup_blocker(recipe: &Recipe, env: &Env) -> Option<String> {
    if super::is_ready(recipe, env) {
        return None;
    }
    if let Err(blocked) = check_install(recipe) {
        return Some(blocked.to_string());
    }
    if recipe.id == "piper"
        && let Some(blocker) = piper_install_blocker()
    {
        return Some(blocker.into());
    }
    if recipe.id == "mlx-runtime" && cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        let uv = super::recipe("uv").expect("registered uv");
        return locate(uv, env)
            .is_none()
            .then(|| setup_blocker(uv, env))
            .flatten();
    }
    for id in unmet_requirements(recipe, env) {
        let Some(required) = super::recipe(id) else {
            return Some(format!("Unknown setup prerequisite: {id}"));
        };
        if let Some(blocked) = setup_blocker(required, env) {
            return Some(format!("Set up {} first: {blocked}", required.title));
        }
    }
    preview_plan(recipe, env)
        .err()
        .map(|blocked| blocked.to_string())
}

pub(in crate::setup) fn piper_install_blocker() -> Option<&'static str> {
    // Install wheels only. Piper does not publish wheels for Windows ARM64 or musl.
    (!matches!(super::prebuilt::current_platform(),
        Some("darwin-arm64" | "darwin-x64" | "linux-x64" | "linux-arm64" | "win32-x64")))
        .then_some("Dial can’t install Piper on this system. Choose another speech program or use an existing Piper installation.")
}

#[cfg(test)]
pub(crate) mod tests;
