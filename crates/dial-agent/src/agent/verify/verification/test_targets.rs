//! `verify` targets: files or single tests the model names, mapped to the owning project's runner,
//! and the passed/failed counts a runner reports.
//!
//! An entry is `path` or `path::selector`. The selector is a pytest node (`test_div`,
//! `TestCalc::test_div`), a unittest `Class::method`, a Rust or Go test filter, or a jest/vitest
//! test name. Commands are built by the harness; the path and selector are shell-quoted model input.
use super::{
    FocusedCheck, RustSelection, cargo_check, go_test_command, javascript_test_command,
    javascript_test_runner, normalize, owning_package, owning_target, pytest_configured,
    python_owner, rust_selection, scoped_python, shell_quote,
};
use std::path::{Component, Path, PathBuf};

const MAX_ENTRY_BYTES: usize = 4096;
const JAVASCRIPT_EXTENSIONS: [&str; 8] = ["js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts"];
/// Every target check is named `verify: <entry>`; the controller generated its command.
const NAME_PREFIX: &str = "verify: ";
/// Marks a plain script whose exit status is its only evidence.
const EXIT_ONLY_SUFFIX: &str = " (exit status only)";
/// Bounds on finding the tests of a directory target. Passing either refuses the target: running
/// the part that was found would be credited as the whole directory.
const MAX_DIR_WALK_DIRS: usize = 4096;
/// `node --test` takes every file as an argument; Windows limits a command line to 32 KiB.
const MAX_DIR_TEST_ARGUMENT_BYTES: usize = 24 * 1024;
/// Project-level verification checks selectable as `<kind>` or `<dir>:<kind>`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProjectCheck {
    Clippy,
    Fmt,
    Lint,
    Typecheck,
    Check,
    Build,
    Test,
}

impl ProjectCheck {
    fn parse(token: &str) -> Option<Self> {
        match token {
            "clippy" => Some(Self::Clippy),
            "fmt" => Some(Self::Fmt),
            "lint" => Some(Self::Lint),
            "typecheck" => Some(Self::Typecheck),
            "check" => Some(Self::Check),
            "build" => Some(Self::Build),
            "test" => Some(Self::Test),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Clippy => "clippy",
            Self::Fmt => "fmt",
            Self::Lint => "lint",
            Self::Typecheck => "typecheck",
            Self::Check => "check",
            Self::Build => "build",
            Self::Test => "test",
        }
    }

    fn is_behavioral(self) -> bool {
        matches!(self, Self::Test)
    }
}

/// Parse `<kind>` or `<dir>:<kind>` (single colon, never `::`).
fn parse_project_check(entry: &str) -> Option<(Option<&str>, ProjectCheck)> {
    if let Some(kind) = ProjectCheck::parse(entry) {
        return Some((None, kind));
    }
    let (dir, kind_str) = entry.rsplit_once(':')?;
    if dir.is_empty() || dir.ends_with(':') {
        return None;
    }
    let kind = ProjectCheck::parse(kind_str.trim())?;
    Some((Some(dir.trim()), kind))
}

/// Test totals reported by a runner's summary lines.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TestCounts {
    pub passed: u64,
    pub failed: u64,
}

/// A test runner selected for a `verify` entry: behavioral evidence like a configured test.
/// Static project checks (`clippy`, `fmt`, `lint`, `typecheck`, `check`, `build`) are not behavioral.
pub fn behavioral_target(name: &str) -> bool {
    let Some(entry) = name.strip_prefix(NAME_PREFIX) else {
        return false;
    };
    if entry.ends_with(EXIT_ONLY_SUFFIX) {
        return false;
    }
    let base = entry.split_once("::").map_or(entry, |(prefix, _)| prefix);
    parse_project_check(base).is_none_or(|(_, kind)| kind.is_behavioral())
}

/// A plain script run for its exit status: untrusted model code outside any test runner, so it
/// takes the approval path of a `bash` call rather than the generated-check boundary.
pub fn exit_status_target(name: &str) -> bool {
    name.starts_with(NAME_PREFIX) && name.ends_with(EXIT_ONLY_SUFFIX)
}

/// The focused check that runs one `verify` entry, or why it cannot run.
pub fn target_check(
    root: &Path,
    python: &Path,
    override_argv: &[String],
    entry: &str,
) -> Result<FocusedCheck, String> {
    let entry = entry.trim();
    if entry.is_empty() || entry.len() > MAX_ENTRY_BYTES || entry.chars().any(char::is_control) {
        return Err(format!(
            "`{entry}` is not a verify target; name a test file/directory, `path::test`, or project check (`clippy`/`fmt`/`lint`/`typecheck`/`build`/`check`/`test` or `dir:kind`)"
        ));
    }
    // A focused package label can outlive the selection that displayed it (for
    // example, a later Cargo.lock edit broadens the gate to the workspace).
    if let Some(dir) = entry.strip_prefix("cargo check:") {
        let dir = workspace_relative(root, Path::new(dir.trim()))?;
        let manifest = dir.join("Cargo.toml");
        if !root
            .join(&manifest)
            .canonicalize()
            .ok()
            .zip(root.canonicalize().ok())
            .is_some_and(|(path, root)| path.starts_with(root) && path.is_file())
        {
            return Err(format!(
                "`{entry}` needs a Cargo.toml inside this workspace; inspect verify with plan: true for current checks"
            ));
        }
        return Ok(super::cargo_manifest_check(&manifest));
    }
    let (path_text, selector) = match entry.split_once("::") {
        Some((path, selector)) => (path.trim(), Some(selector.trim())),
        None => (entry, None),
    };
    if path_text.is_empty() {
        return Err(format!(
            "`{entry}` is not a verify target; name a test file in the workspace, optionally `path::test`"
        ));
    }
    if selector.is_some_and(|selector| {
        selector.is_empty()
            || !selector
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | ':' | '.' | '-' | ' '))
    }) {
        return Err(format!(
            "`{entry}`: the test selector after `::` must be a test, class or module name"
        ));
    }
    if let Some((dir_opt, kind)) = parse_project_check(path_text)
        && !root.join(path_text).is_file()
    {
        return project_check(root, python, override_argv, entry, dir_opt, kind, selector);
    }
    let path = workspace_relative(root, Path::new(path_text))?;
    let path = path.as_path();
    let joined = root.join(path);
    if joined.is_dir() {
        return directory_check(root, python, override_argv, entry, path, selector);
    }
    if !joined.is_file() {
        return Err(format!(
            "`{path_text}` does not exist; write the test first or name an existing file or directory"
        ));
    }
    let check = |command: String| FocusedCheck {
        name: format!("{NAME_PREFIX}{entry}"),
        command,
        timeout_secs: 0,
    };
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    match extension {
        "py" => {
            python_check(root, python, override_argv, path, selector).map(|(command, exit_only)| {
                FocusedCheck {
                    name: if exit_only {
                        format!("{NAME_PREFIX}{entry}{EXIT_ONLY_SUFFIX}")
                    } else {
                        format!("{NAME_PREFIX}{entry}")
                    },
                    command,
                    timeout_secs: 0,
                }
            })
        }
        "rs" => rust_check(root, path, selector).map(|rust| FocusedCheck {
            name: format!("{NAME_PREFIX}{entry}"),
            ..rust
        }),
        "go" => {
            let (_, mut command) = go_test_command(root, path)
                .ok_or_else(|| format!("no owning Go module was found for `{path_text}`"))?;
            if let Some(selector) = selector {
                command.push_str(&format!(" -run {}", shell_quote(&format!("^{selector}$"))));
            }
            Ok(check(command))
        }
        _ if JAVASCRIPT_EXTENSIONS.contains(&extension) => {
            javascript_check(root, path, selector).map(check)
        }
        _ => Err(format!(
            "no test runner is known for `{path_text}`; verify runs test files (Python, Rust, Go, JavaScript/TypeScript), so check other outputs with bash"
        )),
    }
}

/// `path` relative to the workspace `root`. Absolute paths are accepted when they lie under the
/// root as given or as canonicalized (e.g. `/app/x.py` with root `/app`); `..` never is.
fn workspace_relative(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let relative = if path.is_absolute() {
        let canonical = root.canonicalize().ok();
        let stripped = path
            .strip_prefix(root)
            .ok()
            .or_else(|| path.strip_prefix(canonical.as_deref()?).ok());
        let Some(stripped) = stripped else {
            return Err(format!(
                "`{}` is outside the workspace `{}`; verify only runs tests inside it",
                path.display(),
                root.display()
            ));
        };
        stripped.to_path_buf()
    } else {
        path.to_path_buf()
    };
    if relative
        .components()
        .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err(format!(
            "`{}` must stay inside the workspace without `..`",
            path.display()
        ));
    }
    if relative.as_os_str().is_empty() {
        return Err(format!(
            "`{}` names the workspace, not a test file",
            path.display()
        ));
    }
    Ok(relative)
}

/// The Python command for `path` and whether it is a plain script judged by exit status alone.
fn python_check(
    root: &Path,
    python: &Path,
    override_argv: &[String],
    path: &Path,
    selector: Option<&str>,
) -> Result<(String, bool), String> {
    let owner = python_owner(root, path);
    let joined = root.join(path);
    let relative = joined.strip_prefix(&owner).unwrap_or(path);
    let interpreter = scoped_python(root, &owner, python, override_argv);
    if pytest_configured(&owner) {
        let mut node = relative.to_string_lossy().into_owned();
        if let Some(selector) = selector {
            node.push_str("::");
            node.push_str(selector);
        }
        return Ok((
            format!("{interpreter} -m pytest -q {}", shell_quote(&node)),
            false,
        ));
    }
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("");
    let test_file = stem.starts_with("test_")
        || stem.ends_with("_test")
        || path
            .components()
            .any(|part| matches!(part.as_os_str().to_str(), Some("tests" | "test")));
    if !test_file && selector.is_none() {
        return Ok((
            format!("{interpreter} {}", shell_quote(&relative.to_string_lossy())),
            true,
        ));
    }
    let mut module: Vec<String> = relative
        .with_extension("")
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    if let Some(selector) = selector {
        module.extend(selector.split("::").map(str::to_owned));
    }
    let identifier = |part: &String| {
        part.chars().next().is_some_and(|c| !c.is_ascii_digit())
            && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    if !module.iter().all(identifier) {
        return Err(format!(
            "`{}` is not importable as a unittest module; configure pytest or rename it",
            path.display()
        ));
    }
    Ok((
        format!(
            "{interpreter} -m unittest {}",
            shell_quote(&module.join("."))
        ),
        false,
    ))
}

fn rust_check(root: &Path, path: &Path, selector: Option<&str>) -> Result<FocusedCheck, String> {
    let mut packages = Default::default();
    let Some(selector) = selector else {
        return match rust_selection(root, path, &mut packages) {
            RustSelection::Check { check, .. } => Ok(check),
            RustSelection::Gap(reason) => Err(format!("`{}`: {reason}", path.display())),
            RustSelection::Static => Err(format!(
                "`{}` has no Rust tests to run; name a test file or `path::test`",
                path.display()
            )),
        };
    };
    let file = normalize(path);
    let package = owning_package(root, &file, &mut packages)
        .map_err(|reason| format!("`{}`: {reason}", path.display()))?;
    let target = package
        .targets
        .iter()
        .find(|target| target.root == file)
        .or_else(|| owning_target(root, package, &file).map(|(target, _)| target))
        .ok_or_else(|| {
            format!(
                "`{}` is not inside any registered target's source tree",
                path.display()
            )
        })?;
    Ok(cargo_check(package, target, Some(selector.to_owned())))
}

fn javascript_check(root: &Path, path: &Path, selector: Option<&str>) -> Result<String, String> {
    // Walk up from the file's directory to `root` so monorepo / multi-repo subprojects find
    // their own package.json and local jest/vitest binary.
    if let Some((owner, runner)) = nearest_javascript_runner(root, path) {
        let rel = root
            .join(path)
            .strip_prefix(&owner)
            .unwrap_or(path)
            .to_path_buf();
        let mut command = javascript_test_command(&owner, &rel, &runner)
            .map(|check| check.command)
            .ok_or_else(|| format!("no test file was found for `{}`", path.display()))?;
        if let Some(selector) = selector {
            command.push_str(&format!(" -t {}", shell_quote(selector)));
        }
        return Ok(in_dir(root, &owner, &command));
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if matches!(ext, "js" | "mjs" | "cjs" | "ts" | "mts" | "cts") {
        return Ok(node_test_command(
            &shell_quote(&path.to_string_lossy()),
            selector,
        ));
    }
    Err(format!(
        "no installed jest or vitest `test` script covers `{}`; use `shell` action=run instead",
        path.display()
    ))
}

/// Node reads options only before the first file; a later one becomes an argument of the test
/// script. [`super::unmatched_node_filter`] recognizes the filtered form.
fn node_test_command(quoted_files: &str, selector: Option<&str>) -> String {
    match selector {
        Some(selector) => format!(
            "{}{} {quoted_files}",
            super::NODE_FILTERED,
            shell_quote(selector)
        ),
        None => format!("node --test {quoted_files}"),
    }
}

/// Prefix `command` with `cd <rel> &&` when `dir` is a subdirectory of `root`.
fn in_dir(root: &Path, dir: &Path, command: &str) -> String {
    match dir.strip_prefix(root) {
        Ok(rel) if !rel.as_os_str().is_empty() => {
            format!("cd {} && {command}", shell_quote(&rel.to_string_lossy()))
        }
        _ => command.to_owned(),
    }
}

/// Nearest owning directory between `path` and `root` that has an installed jest/vitest runner.
fn nearest_javascript_runner(
    root: &Path,
    path: &Path,
) -> Option<(PathBuf, (&'static str, String))> {
    let full = root.join(path);
    let mut dir = if full.is_dir() {
        full.as_path()
    } else {
        full.parent()?
    };
    loop {
        if let Some(runner) = javascript_test_runner(dir) {
            return Some((dir.to_path_buf(), runner));
        }
        if dir == root {
            return None;
        }
        dir = dir.parent()?;
    }
}

/// Run a test directory (`dial-web/tests`, `crates/dial-tools`, `tests/`, etc.).
fn directory_check(
    root: &Path,
    python: &Path,
    override_argv: &[String],
    entry: &str,
    path: &Path,
    selector: Option<&str>,
) -> Result<FocusedCheck, String> {
    let dir = root.join(path);
    let check = |command: String| FocusedCheck {
        name: format!("{NAME_PREFIX}{entry}"),
        command,
        timeout_secs: 0,
    };
    if dir.join("Cargo.toml").is_file() {
        let mut cmd = "cargo test --offline".to_owned();
        if let Some(selector) = selector {
            cmd.push(' ');
            cmd.push_str(&shell_quote(selector));
        }
        return Ok(check(in_dir(root, &dir, &cmd)));
    }
    let tests = collect_dir_tests(root, path)?;
    let languages: Vec<&str> = [
        ("Go", !tests.go.is_empty()),
        ("JavaScript/TypeScript", !tests.js.is_empty()),
        ("Python", !tests.py.is_empty()),
    ]
    .into_iter()
    .filter_map(|(language, found)| found.then_some(language))
    .collect();
    if languages.len() > 1 {
        return Err(format!(
            "directory `{}` holds {} tests, which need separate runners; name each suite's directory or files as its own target",
            path.display(),
            languages.join(" and ")
        ));
    }
    if !tests.go.is_empty() {
        let (_, mut cmd) = go_test_command(root, &path.join("_"))
            .ok_or_else(|| format!("no owning Go module was found for `{}`", path.display()))?;
        // The generated command ends in the directory's own package, quoted. Cover the packages
        // below it too.
        if tests.go.iter().any(|file| file.parent() != Some(path)) {
            if !cmd.ends_with('\'') {
                return Err(format!(
                    "`{}` cannot be named as a Go package tree",
                    path.display()
                ));
            }
            cmd.insert_str(cmd.len() - 1, "/...");
        }
        if let Some(selector) = selector {
            cmd.push_str(&format!(" -run {}", shell_quote(&format!("^{selector}$"))));
        }
        return Ok(check(cmd));
    }
    if !tests.js.is_empty() {
        if let Some((owner, (runner, invocation))) = nearest_javascript_runner(root, path) {
            let rel = dir.strip_prefix(&owner).unwrap_or(path);
            let mut cmd = match runner {
                "jest" => format!(
                    "{invocation} --runInBand {}",
                    shell_quote(&rel.to_string_lossy())
                ),
                _ => format!("{invocation} run {}", shell_quote(&rel.to_string_lossy())),
            };
            if let Some(selector) = selector {
                cmd.push_str(&format!(" -t {}", shell_quote(selector)));
            }
            return Ok(check(in_dir(root, &owner, &cmd)));
        }
        if let Some(jsx) = tests.js.iter().find(|file| {
            matches!(
                file.extension().and_then(|e| e.to_str()),
                Some("jsx" | "tsx")
            )
        }) {
            return Err(format!(
                "no installed jest or vitest `test` script covers `{}`, and `node --test` cannot run `{}`; name the other test files, or install the project's runner",
                path.display(),
                jsx.display()
            ));
        }
        let files = tests
            .js
            .iter()
            .map(|file| shell_quote(&file.to_string_lossy()))
            .collect::<Vec<_>>()
            .join(" ");
        if files.len() > MAX_DIR_TEST_ARGUMENT_BYTES {
            return Err(format!(
                "directory `{}` holds {} test files, too many for one `node --test` command; name its subdirectories as separate targets",
                path.display(),
                tests.js.len()
            ));
        }
        return Ok(check(node_test_command(&files, selector)));
    }
    if !tests.py.is_empty() {
        let owner = python_owner(root, path);
        let rel = dir.strip_prefix(&owner).unwrap_or(path);
        let interpreter = scoped_python(root, &owner, python, override_argv);
        if pytest_configured(&owner) {
            let mut cmd = format!(
                "{interpreter} -m pytest -q {}",
                shell_quote(&rel.to_string_lossy())
            );
            if let Some(selector) = selector {
                cmd.push_str(&format!(" -k {}", shell_quote(selector)));
            }
            return Ok(check(cmd));
        }
        if let Some(missed) = tests
            .py
            .iter()
            .find(|file| !unittest_discovers(root, path, file))
        {
            return Err(format!(
                "`unittest discover` would skip `{}` in `{}` (it needs a `test*.py` name and an `__init__.py` in every folder below the target); name that file as its own target",
                missed.display(),
                path.display()
            ));
        }
        let mut cmd = format!(
            "{interpreter} -m unittest discover -s {}",
            shell_quote(&rel.to_string_lossy())
        );
        if let Some(selector) = selector {
            cmd.push_str(&format!(" -k {}", shell_quote(selector)));
        }
        return Ok(check(cmd));
    }
    Err(format!(
        "no test suite was detected in directory `{}`; name a test file or project check (`{}:test`)",
        path.display(),
        path.display()
    ))
}

/// Whether `python -m unittest discover -s <dir>` loads `file`, found somewhere below `dir`.
fn unittest_discovers(root: &Path, dir: &Path, file: &Path) -> bool {
    file.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("test"))
        && file
            .ancestors()
            .skip(1)
            .take_while(|parent| *parent != dir)
            .all(|parent| root.join(parent).join("__init__.py").is_file())
}

/// Test files below a directory target, as sorted workspace-relative paths.
#[derive(Default)]
struct DirTests {
    go: Vec<PathBuf>,
    js: Vec<PathBuf>,
    py: Vec<PathBuf>,
}

/// Every test file below `path`, or why the list would be incomplete. Dependency and build
/// folders hold no project tests and are skipped.
fn collect_dir_tests(root: &Path, path: &Path) -> Result<DirTests, String> {
    let incomplete = |reason: String| {
        format!(
            "cannot list every test in directory `{}` ({reason}); name a narrower directory or test files",
            path.display()
        )
    };
    let mut tests = DirTests::default();
    let mut pending = vec![path.to_path_buf()];
    // Symlinked folders are followed, so guard against cycles.
    let mut visited = std::collections::HashSet::new();
    while let Some(dir) = pending.pop() {
        let unreadable = |error: std::io::Error| incomplete(format!("{}: {error}", dir.display()));
        let full = root.join(&dir);
        if !visited.insert(full.canonicalize().map_err(unreadable)?) {
            continue;
        }
        if visited.len() > MAX_DIR_WALK_DIRS {
            return Err(incomplete(format!("over {MAX_DIR_WALK_DIRS} folders")));
        }
        for item in std::fs::read_dir(&full).map_err(unreadable)? {
            let name = item.map_err(unreadable)?.file_name();
            let relative = dir.join(&name);
            let name = name.to_string_lossy();
            let Ok(kind) = std::fs::metadata(root.join(&relative)) else {
                // A dangling link is not a test.
                continue;
            };
            if kind.is_dir() {
                if !matches!(
                    name.as_ref(),
                    ".git"
                        | "node_modules"
                        | "target"
                        | ".venv"
                        | "venv"
                        | "dist"
                        | "build"
                        | "__pycache__"
                        | ".tmp"
                ) {
                    pending.push(relative);
                }
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let extension = relative.extension().and_then(|e| e.to_str()).unwrap_or("");
            if name.ends_with("_test.go") {
                tests.go.push(relative);
            } else if extension == "py" && (name.starts_with("test_") || name.ends_with("_test.py"))
            {
                tests.py.push(relative);
            } else if JAVASCRIPT_EXTENSIONS.contains(&extension)
                && (name.contains(".test.") || name.contains(".spec."))
            {
                tests.js.push(relative);
            }
        }
    }
    for files in [&mut tests.go, &mut tests.js, &mut tests.py] {
        files.sort();
    }
    Ok(tests)
}

/// Project-level check (`clippy`, `fmt`, `lint`, `typecheck`, `check`, `build`, `test`) at `dir_opt`.
fn project_check(
    root: &Path,
    python: &Path,
    override_argv: &[String],
    entry: &str,
    dir_opt: Option<&str>,
    kind: ProjectCheck,
    selector: Option<&str>,
) -> Result<FocusedCheck, String> {
    if selector.is_some() && kind != ProjectCheck::Test {
        return Err(format!(
            "`{entry}`: `::selector` is only supported on `test` project checks"
        ));
    }
    let dir = match dir_opt {
        None | Some(".") => root.to_path_buf(),
        Some(raw) => {
            let rel = workspace_relative(root, Path::new(raw))?;
            let full = root.join(rel);
            if !full.is_dir() {
                return Err(format!("`{raw}` is not an existing workspace directory"));
            }
            full
        }
    };
    let command = detect_project_command(root, &dir, python, override_argv, kind, selector)?;
    Ok(FocusedCheck {
        name: format!("{NAME_PREFIX}{entry}"),
        command: in_dir(root, &dir, &command),
        timeout_secs: 0,
    })
}

/// Checks the project's own manifests offer at its root, as `(name, command)` pairs ready to save.
/// `cargo check` is left out because it already runs automatically after Rust edits, and formatters
/// because a project's format script may rewrite files.
pub fn suggested_checks(
    root: &Path,
    python: &Path,
    override_argv: &[String],
) -> Vec<(&'static str, String)> {
    [
        ProjectCheck::Test,
        ProjectCheck::Lint,
        ProjectCheck::Typecheck,
    ]
    .into_iter()
    .filter_map(|kind| {
        let command = detect_project_command(root, root, python, override_argv, kind, None).ok()?;
        let guessed = command.starts_with("cargo check")
            // The unittest fallback is chosen for any Python project, with or without tests.
            || (command.ends_with(" -m unittest discover")
                && !["tests", "test"].iter().any(|dir| root.join(dir).is_dir()));
        (!guessed).then_some((kind.label(), command))
    })
    .collect()
}

fn detect_project_command(
    root: &Path,
    dir: &Path,
    python: &Path,
    override_argv: &[String],
    kind: ProjectCheck,
    selector: Option<&str>,
) -> Result<String, String> {
    let has_cargo = dir.join("Cargo.toml").is_file();
    let has_pkg = dir.join("package.json").is_file();
    let has_go = dir.join("go.mod").is_file();
    let has_py = dir.join("pyproject.toml").is_file()
        || dir.join("pytest.ini").is_file()
        || dir.join("setup.cfg").is_file()
        || dir.join("pyrightconfig.json").is_file()
        || dir.join("mypy.ini").is_file()
        || dir.join("ruff.toml").is_file();

    if kind == ProjectCheck::Clippy {
        if has_cargo {
            return Ok("cargo clippy --offline --all-targets -- -D warnings".to_owned());
        }
        return Err(format!(
            "no Cargo.toml in `{}` for `clippy`",
            dir.strip_prefix(root).unwrap_or(dir).display()
        ));
    }

    if has_pkg && let Some(mut cmd) = node_project_command(dir, kind) {
        if kind == ProjectCheck::Test
            && let Some(sel) = selector
        {
            cmd.push_str(&format!(" -- -t {}", shell_quote(sel)));
        }
        return Ok(cmd);
    }
    if has_cargo {
        let mut cmd = match kind {
            ProjectCheck::Clippy | ProjectCheck::Lint => {
                "cargo clippy --offline --all-targets -- -D warnings"
            }
            ProjectCheck::Fmt => "cargo fmt --all -- --check",
            ProjectCheck::Check | ProjectCheck::Typecheck => "cargo check --offline --all-targets",
            ProjectCheck::Build => "cargo build --offline --all-targets",
            ProjectCheck::Test => "cargo test --offline",
        }
        .to_owned();
        if kind == ProjectCheck::Test
            && let Some(sel) = selector
        {
            cmd.push(' ');
            cmd.push_str(&shell_quote(sel));
        }
        return Ok(cmd);
    }
    if has_go {
        let cmd = match kind {
            ProjectCheck::Test => {
                let mut base = "go test ./...".to_owned();
                if let Some(sel) = selector {
                    base.push_str(&format!(" -run {}", shell_quote(&format!("^{sel}$"))));
                }
                Some(base)
            }
            ProjectCheck::Build | ProjectCheck::Check | ProjectCheck::Typecheck => {
                Some("go build ./...".to_owned())
            }
            ProjectCheck::Lint => Some("go vet ./...".to_owned()),
            ProjectCheck::Fmt => Some("test -z \"$(gofmt -l .)\"".to_owned()),
            ProjectCheck::Clippy => None,
        };
        if let Some(cmd) = cmd {
            return Ok(cmd);
        }
    }
    if has_py {
        let interpreter = scoped_python(root, dir, python, override_argv);
        let pyproject = std::fs::metadata(dir.join("pyproject.toml"))
            .ok()
            .filter(|m| m.len() <= 256 * 1024)
            .and_then(|_| std::fs::read_to_string(dir.join("pyproject.toml")).ok())
            .unwrap_or_default();
        let has_ruff = dir.join("ruff.toml").is_file() || pyproject.contains("ruff");
        match kind {
            ProjectCheck::Test => {
                if pytest_configured(dir) {
                    let mut cmd = format!("{interpreter} -m pytest -q");
                    if let Some(sel) = selector {
                        cmd.push_str(&format!(" -k {}", shell_quote(sel)));
                    }
                    return Ok(cmd);
                }
                return Ok(format!("{interpreter} -m unittest discover"));
            }
            ProjectCheck::Lint if has_ruff => {
                return Ok("ruff check .".to_owned());
            }
            ProjectCheck::Fmt if has_ruff => {
                return Ok("ruff format --check .".to_owned());
            }
            ProjectCheck::Fmt if pyproject.contains("black") => {
                return Ok(format!("{interpreter} -m black --check ."));
            }
            ProjectCheck::Typecheck if dir.join("pyrightconfig.json").is_file() => {
                return Ok("pyright".to_owned());
            }
            ProjectCheck::Typecheck if dir.join("mypy.ini").is_file() => {
                return Ok(format!("{interpreter} -m mypy ."));
            }
            ProjectCheck::Typecheck if pyproject.contains("pyright") => {
                return Ok("pyright".to_owned());
            }
            ProjectCheck::Typecheck if pyproject.contains("mypy") => {
                return Ok(format!("{interpreter} -m mypy ."));
            }
            _ => {}
        }
    }
    Err(format!(
        "no `{}` check was detected in `{}` (checked package.json, Cargo.toml, go.mod, Python config)",
        kind.label(),
        dir.strip_prefix(root)
            .ok()
            .filter(|p| !p.as_os_str().is_empty())
            .map_or_else(|| ".".to_owned(), |p| p.display().to_string()),
    ))
}
fn node_project_command(dir: &Path, kind: ProjectCheck) -> Option<String> {
    let path = dir.join("package.json");
    if std::fs::metadata(&path).ok()?.len() > 1024 * 1024 {
        return None;
    }
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
    let scripts = json.get("scripts").and_then(serde_json::Value::as_object);
    let pm = if dir.join("pnpm-lock.yaml").is_file() {
        "pnpm"
    } else if dir.join("yarn.lock").is_file() {
        "yarn"
    } else if dir.join("bun.lock").is_file() || dir.join("bun.lockb").is_file() {
        "bun"
    } else {
        "npm"
    };
    let run_script = |candidates: &[&str]| -> Option<String> {
        let scripts = scripts?;
        candidates.iter().find_map(|name| {
            scripts
                .get(*name)
                .and_then(serde_json::Value::as_str)
                // `npm init` writes a `test` script that only prints this and fails.
                .filter(|s| !s.trim().is_empty() && !s.contains("no test specified"))
                .map(|_| {
                    if *name == "test" {
                        format!("{pm} test")
                    } else {
                        format!("{pm} run {name}")
                    }
                })
        })
    };
    match kind {
        ProjectCheck::Lint => run_script(&["lint", "lint:check"]).or_else(|| {
            let bin = dir.join("node_modules/.bin/eslint");
            bin.exists()
                .then(|| "./node_modules/.bin/eslint .".to_owned())
        }),
        ProjectCheck::Typecheck | ProjectCheck::Check => {
            run_script(&["typecheck", "type-check", "check"]).or_else(|| {
                let bin = dir.join("node_modules/.bin/tsc");
                bin.exists()
                    .then(|| "./node_modules/.bin/tsc --noEmit".to_owned())
            })
        }
        ProjectCheck::Fmt => run_script(&["fmt:check", "format:check", "fmt", "format"]),
        ProjectCheck::Build => run_script(&["build"]),
        ProjectCheck::Test => run_script(&["test"]),
        ProjectCheck::Clippy => None,
    }
}

/// Totals from cargo, pytest, unittest, jest and vitest summary lines; `None` without any.
pub fn test_counts(output: &str) -> Option<TestCounts> {
    let mut totals: Option<TestCounts> = None;
    let mut add = |passed: u64, failed: u64| {
        let total = totals.get_or_insert_default();
        total.passed += passed;
        total.failed += failed;
    };
    let mut unittest_ran = None;
    for line in output.lines() {
        let line = line.trim().trim_matches('=').trim();
        if let Some(rest) = line.strip_prefix("test result: ") {
            add(labelled(rest, "passed"), labelled(rest, "failed"));
        } else if let Some(rest) = line.strip_prefix("Ran ") {
            unittest_ran = rest
                .split_whitespace()
                .next()
                .and_then(|count| count.parse::<u64>().ok());
        } else if let Some(ran) = unittest_ran
            && (line == "OK" || line.starts_with("OK (") || line.starts_with("FAILED ("))
        {
            unittest_ran = None;
            let failed = assigned(line, "failures") + assigned(line, "errors");
            let skipped = assigned(line, "skipped") + assigned(line, "expected failures");
            add(ran.saturating_sub(failed + skipped), failed);
        } else if let Some(rest) = line
            .strip_prefix("Tests:")
            .or_else(|| line.strip_prefix("Tests "))
        {
            add(labelled(rest, "passed"), labelled(rest, "failed"));
        } else if pytest_summary(line) {
            let errors = labelled(line, "error") + labelled(line, "errors");
            add(labelled(line, "passed"), labelled(line, "failed") + errors);
        } else if let Some(rest) = line.strip_prefix("ℹ ").or_else(|| line.strip_prefix("# ")) {
            if let Some(count) = rest
                .strip_prefix("pass ")
                .and_then(|n| n.trim().parse::<u64>().ok())
            {
                add(count, 0);
            } else if let Some(count) = rest
                .strip_prefix("fail ")
                .and_then(|n| n.trim().parse::<u64>().ok())
            {
                add(0, count);
            }
        }
    }
    totals
}

/// pytest's closing line: `1 failed, 4 passed in 0.05s`, with or without `=` rules.
fn pytest_summary(line: &str) -> bool {
    let Some((counts, duration)) = line.rsplit_once(" in ") else {
        return false;
    };
    duration.starts_with(|c: char| c.is_ascii_digit())
        && ["passed", "failed", "error", "errors"]
            .iter()
            .any(|label| labelled(counts, label) > 0)
}

/// Sum of every `N label` pair in `text`.
fn labelled(text: &str, label: &str) -> u64 {
    let tokens: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '|' | '(' | ')'))
        .filter(|token| !token.is_empty())
        .collect();
    tokens
        .windows(2)
        .filter(|pair| pair[1].trim_end_matches('.') == label)
        .filter_map(|pair| pair[0].parse::<u64>().ok())
        .sum()
}

/// The value of `label=N` in unittest's `FAILED (failures=1, errors=2)`.
fn assigned(text: &str, label: &str) -> u64 {
    text.match_indices(&format!("{label}="))
        .filter_map(|(index, matched)| {
            let digits: String = text[index + matched.len()..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse::<u64>().ok()
        })
        .sum()
}

#[cfg(test)]
mod tests;
