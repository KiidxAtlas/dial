use crate::{codegen, compatibility, release_sync, tool_audit};
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum TargetKind {
    Lib(String),
    Bin(String, String),
    Integration(String, String),
}

#[derive(Debug, Clone)]
struct ContractEntry {
    target: TargetKind,
    filter: String,
}

#[derive(Debug, Clone)]
struct ContractSkip {
    test_path: String,
    reason: String,
}

#[derive(Debug, Clone)]
struct ContractManifest {
    entries: Vec<ContractEntry>,
    skips: Vec<ContractSkip>,
}

fn cargo_bin() -> String {
    env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned())
}

fn node_bin() -> String {
    env::var("NODE").unwrap_or_else(|_| "node".to_owned())
}

pub(crate) fn detect_python() -> String {
    if let Ok(explicit) = env::var("DIAL_PYTHON")
        && !explicit.trim().is_empty()
    {
        return explicit;
    }
    let candidates: &[&str] = if cfg!(windows) {
        &["python", "python3"]
    } else {
        &[
            "/opt/homebrew/bin/python3",
            "python3",
            "python3.13",
            "python3.12",
        ]
    };
    for cand in candidates {
        let out = Command::new(cand)
            .args([
                "-c",
                "import sys; raise SystemExit(0 if sys.version_info >= (3, 11) else 1)",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if out {
            return (*cand).to_owned();
        }
    }
    if cfg!(windows) {
        "python".to_owned()
    } else {
        "python3".to_owned()
    }
}

fn has_command(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn run_cmd(cmd: &mut Command, label: &str) -> Result<()> {
    eprintln!("==> {label}");
    let start = Instant::now();
    let status = cmd
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status();
    eprintln!("<== {label}: {:.2}s", start.elapsed().as_secs_f64());
    let status = status.with_context(|| format!("failed to spawn {label}"))?;
    if !status.success() {
        bail!("{label} failed with status {status}");
    }
    Ok(())
}

fn flag_value<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|w| w[0] == name)
        .map(|w| w[1].as_str())
}

fn has_flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn profile_dir(profile: &str) -> &str {
    match profile {
        "dev" => "debug",
        other => other,
    }
}

fn target_dir(root: &Path) -> PathBuf {
    env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .map(|p| if p.is_absolute() { p } else { root.join(p) })
        .unwrap_or_else(|| root.join("target"))
}

fn dial_binary_path(root: &Path, profile: &str) -> PathBuf {
    let exe = if cfg!(windows) { "dial.exe" } else { "dial" };
    target_dir(root).join(profile_dir(profile)).join(exe)
}

fn ensure_embedded_host(root: &Path, profile: &str) -> Result<PathBuf> {
    let mut build = Command::new(cargo_bin());
    build.current_dir(root).args([
        "build",
        "--locked",
        "--profile",
        profile,
        "-p",
        "dial",
        "--bin",
        "dial",
    ]);
    run_cmd(&mut build, &format!("build dial embedded host ({profile})"))?;
    let bin = dial_binary_path(root, profile);
    if !bin.is_file() {
        bail!("expected built dial host binary at {}", bin.display());
    }
    launch_host_once(&bin)?;
    Ok(bin)
}

/// macOS takes seconds to start a newly linked executable for the first time. Spend that here, not
/// inside the short deadlines of whichever tests happen to launch the host first.
fn launch_host_once(host: &Path) -> Result<()> {
    let mut version = Command::new(host);
    version.arg("--version");
    run_cmd(&mut version, "launch dial embedded host")
}

fn collect_files_with_suffix(dir: &Path, suffix: &str) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.is_file()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(suffix))
        {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn vue_tsc_bin(desktop: &Path) -> PathBuf {
    let bin = if cfg!(windows) {
        "vue-tsc.cmd"
    } else {
        "vue-tsc"
    };
    desktop.join("node_modules").join(".bin").join(bin)
}

fn vite_bin(desktop: &Path) -> PathBuf {
    let bin = if cfg!(windows) { "vite.cmd" } else { "vite" };
    desktop.join("node_modules").join(".bin").join(bin)
}

fn run_desktop_web_build(desktop: &Path) -> Result<()> {
    let vue_tsc = vue_tsc_bin(desktop);
    if vue_tsc.is_file() {
        let mut cmd = Command::new(&vue_tsc);
        cmd.current_dir(desktop).arg("--noEmit");
        run_cmd(&mut cmd, "desktop vue-tsc --noEmit")?;
    } else {
        let mut cmd = Command::new("pnpm");
        cmd.current_dir(desktop)
            .args(["exec", "vue-tsc", "--noEmit"]);
        run_cmd(&mut cmd, "desktop pnpm exec vue-tsc --noEmit")?;
    }
    let vite = vite_bin(desktop);
    if vite.is_file() {
        let mut cmd = Command::new(&vite);
        cmd.current_dir(desktop).arg("build");
        run_cmd(&mut cmd, "desktop vite build")?;
    } else {
        let mut cmd = Command::new("pnpm");
        cmd.current_dir(desktop).args(["exec", "vite", "build"]);
        run_cmd(&mut cmd, "desktop pnpm exec vite build")?;
    }
    Ok(())
}

/// Pillar 1: Unified OS-agnostic logic, contracts, frontend, SDK, and Python test suite.
pub fn run_logic(root: &Path, args: &[String]) -> Result<()> {
    let only = flag_value(args, "--only");
    if has_flag(args, "--only") && !matches!(only, Some("contracts" | "rust" | "web" | "python")) {
        bail!("--only requires contracts, rust, web or python");
    }
    let profile = flag_value(args, "--profile").unwrap_or("dev");
    let no_clippy = has_flag(args, "--no-clippy");
    let no_fmt = has_flag(args, "--no-fmt");
    let ci_mode = has_flag(args, "--ci");
    // CI splits nextest across runners (`--partition hash:1/2`). Doctests run only in the
    // first partition, so a split neither repeats nor skips them.
    let partition = flag_value(args, "--partition");
    let doctests = match partition {
        None => true,
        Some(value) => {
            let (_, shard) = value
                .split_once(':')
                .with_context(|| format!("--partition {value}: expected hash:N/M"))?;
            let (index, total) = shard
                .split_once('/')
                .with_context(|| format!("--partition {value}: expected hash:N/M"))?;
            let (index, total) = (index.parse::<u32>()?, total.parse::<u32>()?);
            if index == 0 || index > total {
                bail!("--partition {value}: shard must be between 1 and {total}");
            }
            index == 1
        }
    };

    let run_section = |name: &str| only.is_none() || only == Some(name);

    if run_section("contracts") {
        release_sync::run(root, true)?;
        compatibility::run(root)?;
        codegen::run(root, true)?;
        tool_audit::run(root, true, None)?;
        if !no_fmt {
            let mut fmt = Command::new(cargo_bin());
            fmt.current_dir(root).args(["fmt", "--check"]);
            run_cmd(&mut fmt, "cargo fmt --check")?;
        }
        if !no_clippy {
            let mut clippy = Command::new(cargo_bin());
            clippy.current_dir(root).args([
                "clippy",
                "--locked",
                "--workspace",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ]);
            run_cmd(&mut clippy, "cargo clippy --workspace --all-targets")?;
        }
    }

    if run_section("rust") {
        // Locally this fails fast on layering mistakes. In CI the nextest run below includes the
        // same `architecture::` tests, and the extra `-p dial` build cost about four minutes.
        let nextest_available = has_command(&cargo_bin(), &["nextest", "--version"]);
        if !(ci_mode && nextest_available) {
            let mut arch = Command::new(cargo_bin());
            arch.current_dir(root).args([
                "test",
                "--locked",
                "--profile",
                profile,
                "-p",
                "dial",
                "--test",
                "integration",
                "architecture::",
            ]);
            run_cmd(&mut arch, "architecture boundary & layout guard")?;
        }

        // Workspace nextest builds the dial binary for the CLI integration target
        // (CARGO_BIN_EXE_dial) before launching any tests. A separate -p dial build
        // first compiles a second dependency graph with different unified features.
        let host = if ci_mode && nextest_available {
            dial_binary_path(root, profile)
        } else {
            ensure_embedded_host(root, profile)?
        };
        if nextest_available {
            // The workspace build can relink the host, so finish it before launching the host.
            let mut build = Command::new(cargo_bin());
            build.current_dir(root).args([
                "nextest",
                "run",
                "--locked",
                "--workspace",
                "--no-run",
                "--cargo-profile",
                profile,
            ]);
            run_cmd(&mut build, "build workspace tests")?;
            launch_host_once(&host)?;
            let mut nextest = Command::new(cargo_bin());
            nextest
                .current_dir(root)
                .env("DIAL_EMBEDDED_SHELL_HOST", &host)
                .args([
                    "nextest",
                    "run",
                    "--locked",
                    "--workspace",
                    "--no-fail-fast",
                    "--cargo-profile",
                    profile,
                ]);
            if ci_mode {
                nextest.args(["--profile", "ci"]);
            }
            if let Some(partition) = partition {
                nextest.args(["--partition", partition]);
            }
            run_cmd(&mut nextest, "cargo nextest run --workspace")?;
            if doctests {
                let mut doctests = Command::new(cargo_bin());
                doctests
                    .current_dir(root)
                    .env("DIAL_EMBEDDED_SHELL_HOST", &host)
                    .args([
                        "test",
                        "--locked",
                        "--workspace",
                        "--doc",
                        "--profile",
                        profile,
                    ]);
                run_cmd(&mut doctests, "cargo test --workspace --doc")?;
            } else {
                println!("doctests: run by partition 1");
            }
        } else if partition.is_some() {
            bail!("--partition needs cargo-nextest");
        } else {
            let mut tests = Command::new(cargo_bin());
            tests
                .current_dir(root)
                .env("DIAL_EMBEDDED_SHELL_HOST", &host)
                .args([
                    "test",
                    "--locked",
                    "--workspace",
                    "--no-fail-fast",
                    "--profile",
                    profile,
                ]);
            run_cmd(&mut tests, "cargo test --workspace")?;
        }
    }

    if run_section("web") {
        let desktop = root.join("apps/desktop");
        run_desktop_web_build(&desktop)?;

        let mut node_desktop = Command::new(node_bin());
        node_desktop
            .current_dir(&desktop)
            .args(["scripts/run-tests.mjs", "logic"]);
        run_cmd(&mut node_desktop, "desktop frontend & runtime tests")?;

        let mut viewers = Command::new(node_bin());
        viewers.current_dir(root).args([
            "--test",
            "packages/viewers/src/**/*.test.cjs",
            "crates/dial-computer/src/**/*.test.mjs",
            "crates/dial-tools/src/**/*.test.cjs",
        ]);
        run_cmd(&mut viewers, "viewers & embedded driver contracts")?;

        let mut npm_wrapper = Command::new(node_bin());
        npm_wrapper
            .current_dir(root.join("infra/packaging/npm"))
            .args(["--test", "test/**/*.test.mjs"]);
        run_cmd(&mut npm_wrapper, "npm wrapper contract tests")?;
    }

    if run_section("python") {
        let python = detect_python();
        let py_dir = Path::new(&python).parent().map(Path::to_path_buf);
        let python_cmd = || {
            let mut cmd = Command::new(&python);
            cmd.current_dir(root)
                .env("HF_HUB_OFFLINE", "1")
                .env("TRANSFORMERS_OFFLINE", "1");
            if let Some(dir) = &py_dir {
                let current = env::var_os("PATH").unwrap_or_default();
                let mut paths = vec![dir.clone()];
                paths.extend(env::split_paths(&current));
                if let Ok(joined) = env::join_paths(paths) {
                    cmd.env("PATH", joined);
                }
            }
            cmd
        };

        // Keep discovery scoped: the GGUF conversion suite needs a separate ML environment.
        for suite in [
            "packages/sdk-python/tests",
            "apps/desktop/packaging/guest",
            "examples/benchmarks",
        ] {
            run_cmd(
                python_cmd().args(["-m", "unittest", "discover", "-s", suite]),
                suite,
            )?;
        }

        // Dotted and hyphenated filenames aren't importable by unittest discovery.
        run_cmd(
            python_cmd()
                .current_dir(root.join("apps/desktop"))
                .arg("packaging/engine/fetch.test.py"),
            "desktop engine fetch tests",
        )?;
        run_cmd(
            python_cmd().arg("scripts/check-packaging.py"),
            "scripts/check-packaging.py",
        )?;
        for dir in ["scripts", "apps/desktop/scripts"] {
            for path in collect_files_with_suffix(&root.join(dir), ".py")? {
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                // The docs CI job provides Pillow and markdown-it-py for README checks.
                if name.starts_with("test-") && name != "test-check-readme.py" {
                    run_cmd(python_cmd().arg(&path), &format!("{dir}/{name}"))?;
                }
            }
        }

        let has_pytest = has_command(&python, &["-m", "pytest", "--version"]);
        if has_pytest {
            run_cmd(
                python_cmd().args(["-m", "pytest", "-rs", "runtimes/python"]),
                "runtimes/python offline pytest suite",
            )?;
        } else if ci_mode {
            bail!("pytest is required in --ci mode for runtimes/python/test_*.py");
        } else {
            eprintln!("note: pytest not found for `{python}`; using unittest discovery");
            run_cmd(
                python_cmd().args(["-m", "unittest", "discover", "-s", "runtimes/python"]),
                "runtimes/python offline unittest suite",
            )?;
        }
    }

    Ok(())
}

fn parse_contract(path: &Path) -> Result<ContractManifest> {
    let mut manifest = ContractManifest {
        entries: Vec::new(),
        skips: Vec::new(),
    };
    append_contract(path, &mut manifest, true)?;
    let mut seen = BTreeSet::new();
    for entry in &manifest.entries {
        if !seen.insert((&entry.target, &entry.filter)) {
            bail!(
                "{}: repeated filter {:?} {}",
                path.display(),
                entry.target,
                entry.filter
            );
        }
    }
    Ok(manifest)
}

fn append_contract(path: &Path, manifest: &mut ContractManifest, allow_shared: bool) -> Result<()> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("failed to read behavior contract {}", path.display()))?;
    let start = manifest.entries.len();
    for (idx, raw) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (kind, rest) = line
            .split_once(' ')
            .with_context(|| format!("{}:{line_no}: expected `<kind> <args>`", path.display()))?;
        let (body, reason) = match rest.split_once(" # ") {
            Some((b, r)) => (b.trim(), r.trim()),
            None => (rest.trim(), ""),
        };
        let words: Vec<_> = body.split_whitespace().collect();
        let (target, filter) = match (kind, words.as_slice()) {
            ("shared", [name])
                if allow_shared && matches!(*name, "cli" | "desktop" | "unix" | "mcp") =>
            {
                append_contract(
                    &path.with_file_name(format!("shared-{name}.txt")),
                    manifest,
                    false,
                )?;
                continue;
            }
            ("test-lib", [pkg, filter]) => (TargetKind::Lib((*pkg).into()), *filter),
            ("test-bin", [pkg, bin, filter]) => {
                (TargetKind::Bin((*pkg).into(), (*bin).into()), *filter)
            }
            ("test-integration", [pkg, target, filter]) => (
                TargetKind::Integration((*pkg).into(), (*target).into()),
                *filter,
            ),
            ("skip", [test]) => {
                manifest.skips.push(ContractSkip {
                    test_path: (*test).into(),
                    reason: reason.into(),
                });
                continue;
            }
            _ => bail!(
                "{}:{line_no}: invalid contract directive `{line}`",
                path.display()
            ),
        };
        manifest.entries.push(ContractEntry {
            target,
            filter: filter.into(),
        });
    }
    if manifest.entries.len() == start {
        bail!("{} contains no test entries", path.display());
    }
    Ok(())
}

fn target_args(target: &TargetKind) -> Vec<String> {
    match target {
        TargetKind::Lib(pkg) => vec!["-p".into(), pkg.clone(), "--lib".into()],
        TargetKind::Bin(pkg, bin) => {
            vec!["-p".into(), pkg.clone(), "--bin".into(), bin.clone()]
        }
        TargetKind::Integration(pkg, test) => {
            vec!["-p".into(), pkg.clone(), "--test".into(), test.clone()]
        }
    }
}

// Keep Cargo in charge of cwd, DLL paths and package environment even for grouped builds.
// libtest ORs positional filters and subtracts each --skip. Overlapping entries therefore
// run once; validate every original filter *within its own test binary*, not just a total.
fn validate_batch(
    list: &str,
    log: &str,
    filters: &[&str],
    skips: &[ContractSkip],
) -> Result<usize> {
    // Independently apply each old substring filter to the unfiltered native inventory.
    let expected: BTreeSet<_> = list
        .lines()
        .filter_map(|line| line.strip_suffix(": test"))
        .filter(|name| {
            filters.iter().any(|f| name.contains(f))
                && !skips.iter().any(|skip| name.contains(&skip.test_path))
        })
        .collect();
    let mut passed = BTreeSet::new();
    let mut observed = BTreeSet::new();
    for line in log.lines() {
        let name = if let Some(name) = line.strip_prefix("ok ") {
            passed.insert(name);
            name
        } else if let Some(name) = line.strip_prefix("ignored ") {
            name
        } else if let Some(reason_and_name) = line.strip_prefix("ignored: ") {
            reason_and_name
                .rsplit_once(' ')
                .context("missing ignored test name")?
                .1
        } else {
            bail!("unrecognized libtest record: {line}");
        };
        if !observed.insert(name) {
            bail!("duplicate libtest record: {name}");
        }
    }
    if observed != expected {
        bail!(
            "libtest selection differs from contract: missing {:?}, unexpected {:?}",
            expected.difference(&observed).collect::<Vec<_>>(),
            observed.difference(&expected).collect::<Vec<_>>()
        );
    }
    for filter in filters {
        if !passed.iter().any(|name| name.contains(filter)) {
            bail!("filter `{filter}` matched 0 executed tests (stale filter or all ignored)");
        }
    }
    Ok(passed.len())
}

fn run_batch(
    mut cmd: Command,
    label: &str,
    target: &TargetKind,
    filters: &[&str],
    skips: &[ContractSkip],
    host_bin: Option<&Path>,
) -> Result<usize> {
    eprintln!("    {target:?}: {} filters", filters.len());
    cmd.args(["--format=pretty", "--color=never"]);
    let mut inventory = Command::new(cmd.get_program());
    if let Some(dir) = cmd.get_current_dir() {
        inventory.current_dir(dir);
    }
    let list = inventory.args(cmd.get_args()).arg("--list").output()?;
    if !list.status.success() {
        bail!(
            "[{label}] listing {target:?}: {}",
            String::from_utf8_lossy(&list.stderr)
        );
    }
    // Child-process fixtures can print their own harness output to our stdout. The
    // pinned libtest's result file belongs only to the outer harness.
    let temp = tempfile::tempdir()?;
    let log = temp.path().join("tests.log");
    cmd.arg("--logfile").arg(&log).args(filters);
    for skip in skips {
        cmd.args(["--skip", &skip.test_path]);
    }
    if let Some(host) = host_bin {
        cmd.env("DIAL_EMBEDDED_SHELL_HOST", host);
    }
    let output = cmd
        .output()
        .with_context(|| format!("running {label} {target:?}"))?;
    if !output.status.success() {
        eprint!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        bail!("[{label}] {target:?} failed with {}", output.status);
    }
    let passed = validate_batch(
        &String::from_utf8_lossy(&list.stdout),
        &fs::read_to_string(&log).context("reading libtest result file")?,
        filters,
        skips,
    )
    .with_context(|| format!("[{label}] {target:?}"))?;
    eprintln!("    ok ({passed} passed): {target:?}");
    Ok(passed)
}

// Cargo's target runner receives one executable per package, in its native test
// environment. Dispatch by package, not filenames (lib names can be overridden).
fn run_contract_lib(path: &Path, receipts: &Path, binary: &Path) -> Result<()> {
    let pkg = env::var("CARGO_PKG_NAME")?;
    let manifest = parse_contract(path)?;
    let target = TargetKind::Lib(pkg.clone());
    let filters: Vec<_> = manifest
        .entries
        .iter()
        .filter(|e| e.target == target)
        .map(|e| e.filter.as_str())
        .collect();
    if filters.is_empty() {
        bail!("unexpected contract library {pkg}");
    }
    let passed = run_batch(
        Command::new(binary),
        "behavior",
        &target,
        &filters,
        &manifest.skips,
        None,
    )?;
    fs::write(receipts.join(pkg), passed.to_string())?;
    Ok(())
}

fn run_contract_libs(
    root: &Path,
    path: &Path,
    packages: &[&str],
    host_bin: Option<&Path>,
) -> Result<usize> {
    let receipts = tempfile::tempdir()?;
    // An array keeps spaces and Windows path separators intact in Cargo's TOML.
    let runner = serde_json::to_string(&[
        env::current_exe()?,
        PathBuf::from("test-behavior"),
        PathBuf::from("--lib-runner"),
        path.to_owned(),
        receipts.path().to_owned(),
    ])?;
    let mut cmd = Command::new(cargo_bin());
    cmd.current_dir(root)
        .args(["test", "--locked", "--profile", "ci", "--lib", "--config"])
        .arg(format!(r#"target."cfg(all())".runner={runner}"#));
    for pkg in packages {
        cmd.args(["-p", pkg]);
    }
    if let Some(host) = host_bin {
        cmd.env("DIAL_EMBEDDED_SHELL_HOST", host);
    }
    run_cmd(&mut cmd, "native behavior libraries")?;
    // A successful Cargo exit alone doesn't prove every runner was invoked.
    packages
        .iter()
        .map(|pkg| {
            let result = fs::read_to_string(receipts.path().join(pkg))
                .with_context(|| format!("missing behavior result for {pkg}"))?;
            Ok(result.parse::<usize>()?)
        })
        .sum()
}

fn execute_contract(
    root: &Path,
    label: &str,
    path: &Path,
    profile: &str,
    host_bin: Option<&Path>,
    print_only: bool,
) -> Result<()> {
    let manifest = parse_contract(path)?;
    eprintln!(
        "==> behavior contract [{label}] ({} filters, {} tracked skips) from {}",
        manifest.entries.len(),
        manifest.skips.len(),
        path.display()
    );
    for skip in &manifest.skips {
        eprintln!("    skip: {} ({})", skip.test_path, skip.reason);
    }
    if print_only {
        for entry in &manifest.entries {
            eprintln!("    {:?} :: {}", entry.target, entry.filter);
        }
        return Ok(());
    }

    let mut batches: BTreeMap<&TargetKind, Vec<&str>> = BTreeMap::new();
    for entry in &manifest.entries {
        batches
            .entry(&entry.target)
            .or_default()
            .push(&entry.filter);
    }
    let mut total_passed = 0;
    // Only unify library features for the native CI profile. Keep the CLI
    // binary/integration graph separate and local target runners untouched.
    if profile == "ci" {
        let packages: Vec<_> = batches
            .keys()
            .filter_map(|target| match target {
                TargetKind::Lib(pkg) => Some(pkg.as_str()),
                _ => None,
            })
            .collect();
        if packages.len() > 1 {
            total_passed += run_contract_libs(root, path, &packages, host_bin)?;
            batches.retain(|target, _| !matches!(target, TargetKind::Lib(_)));
        }
    }
    for (target, filters) in batches {
        let mut cmd = Command::new(cargo_bin());
        cmd.current_dir(root)
            .args(["test", "--locked", "--profile", profile])
            .args(target_args(target))
            .arg("--");
        total_passed += run_batch(cmd, label, target, &filters, &manifest.skips, host_bin)?;
    }
    eprintln!("behavior contract [{label}]: {total_passed} tests passed");
    Ok(())
}

/// Pillar 2: Native cross-platform behavior verification for CLI and Desktop.
pub fn run_behavior(root: &Path, args: &[String]) -> Result<()> {
    if args.first().is_some_and(|mode| mode == "--lib-runner") {
        let [_, path, receipts, binary] = args else {
            bail!("expected a contract, results directory and one library test executable");
        };
        return run_contract_lib(Path::new(path), Path::new(receipts), Path::new(binary));
    }
    let surface = flag_value(args, "--surface").unwrap_or("all");
    let os = flag_value(args, "--os").unwrap_or(env::consts::OS);
    let profile = flag_value(args, "--profile").unwrap_or("dev");
    let with_installer = has_flag(args, "--with-installer");
    let print_only = has_flag(args, "--print");

    if !matches!(os, "linux" | "macos" | "windows") {
        bail!("unsupported --os `{os}` (expected linux, macos, or windows)");
    }
    if !matches!(surface, "cli" | "desktop" | "all") {
        bail!("unsupported --surface `{surface}` (expected cli, desktop, or all)");
    }

    let contracts = root.join("tests/contracts");
    if surface == "cli" || surface == "all" {
        let host = if print_only {
            None
        } else {
            Some(ensure_embedded_host(root, profile)?)
        };
        execute_contract(
            root,
            &format!("{os}-cli"),
            &contracts.join(format!("{os}-cli.txt")),
            profile,
            host.as_deref(),
            print_only,
        )?;
        if with_installer && !print_only {
            if os == "windows" {
                let mut ps = Command::new("pwsh");
                ps.current_dir(root).arg("./scripts/test-install.ps1");
                run_cmd(&mut ps, "Windows installer behavior tests (install.ps1)")?;
            } else {
                let mut sh = Command::new("bash");
                sh.current_dir(root).arg("scripts/test-install.sh");
                run_cmd(&mut sh, "Unix installer behavior tests (install.sh)")?;
            }
        }
    }

    if surface == "desktop" || surface == "all" {
        execute_contract(
            root,
            &format!("{os}-desktop"),
            &contracts.join(format!("{os}-desktop.txt")),
            profile,
            None,
            print_only,
        )?;
        if !print_only {
            let desktop = root.join("apps/desktop");
            let mut ipc = Command::new(node_bin());
            ipc.current_dir(&desktop).args([
                "--test",
                "src/boundaries.test.mjs",
                "src/contractSync.test.mjs",
                "src/appearance.test.mjs",
            ]);
            run_cmd(
                &mut ipc,
                "desktop IPC, boundary & appearance behavior checks",
            )?;
            // Host-runnable parts of the virtual Mac; the script targets Apple silicon only.
            if os == "macos" && cfg!(all(target_os = "macos", target_arch = "aarch64")) {
                let mut guest = Command::new("sh");
                guest
                    .current_dir(&desktop)
                    .arg("packaging/macos-guest/tests/run.sh");
                run_cmd(&mut guest, "macOS guest host, companion and bridge tests")?;
            }
        }
    }

    Ok(())
}

/// Pillar 3: Build & cross-compile verification across Linux, Windows, and macOS targets.
pub fn run_builds(root: &Path, args: &[String]) -> Result<()> {
    let mode = flag_value(args, "--mode").unwrap_or("native");
    let profile = flag_value(args, "--profile").unwrap_or("ci");
    let strict = has_flag(args, "--strict");

    if !matches!(mode, "native" | "cross" | "all") {
        bail!("unsupported --mode `{mode}` (expected native, cross, or all)");
    }
    let os = flag_value(args, "--os");
    if let Some(os) = os {
        if !matches!(os, "linux" | "windows" | "macos") {
            bail!("unsupported --os `{os}` (expected linux, windows, or macos)");
        }
        if mode != "cross" {
            bail!("--os is only supported with --mode cross");
        }
    }

    if mode == "native" || mode == "all" {
        let mut cli = Command::new(cargo_bin());
        cli.current_dir(root).args([
            "build",
            "--locked",
            "--profile",
            profile,
            "-p",
            "dial",
            "--bin",
            "dial",
        ]);
        run_cmd(&mut cli, &format!("build CLI ({profile})"))?;

        let mut slim = Command::new(cargo_bin());
        slim.current_dir(root).args([
            "check",
            "--locked",
            "--profile",
            profile,
            "--no-default-features",
            "-p",
            "dial",
            "--bin",
            "dial",
        ]);
        run_cmd(&mut slim, &format!("check slim CLI ({profile})"))?;

        let mut smoke = Command::new(cargo_bin());
        smoke.current_dir(root).args([
            "check",
            "--locked",
            "--manifest-path",
            "tests/client-smoke/Cargo.toml",
        ]);
        run_cmd(&mut smoke, "check standalone dial-client consumer")?;

        let mut desktop_rust = Command::new(cargo_bin());
        desktop_rust.current_dir(root).args([
            "build",
            "--locked",
            "--profile",
            profile,
            "-p",
            "dial-desktop",
        ]);
        run_cmd(
            &mut desktop_rust,
            &format!("build Desktop Rust ({profile})"),
        )?;

        run_desktop_web_build(&root.join("apps/desktop"))?;

        let bin = dial_binary_path(root, profile);
        let python = detect_python();
        let mut artifact = Command::new(&python);
        artifact
            .current_dir(root)
            .args(["scripts/check-artifact.py", "--dial"])
            .arg(&bin);
        run_cmd(&mut artifact, "verify built CLI artifact contract")?;
    }

    if mode == "cross" || mode == "all" {
        let installed = Command::new("rustup")
            .args(["target", "list", "--installed"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        let have_zig = has_command("zig", &["version"]);
        let zig_cc = root.join("scripts/zig-cc");

        let targets: &[(&str, &str, Option<&str>)] = &[
            (
                "linux",
                "x86_64-unknown-linux-gnu",
                Some("x86_64-linux-gnu"),
            ),
            (
                "linux",
                "x86_64-unknown-linux-musl",
                Some("x86_64-linux-musl"),
            ),
            (
                "linux",
                "aarch64-unknown-linux-musl",
                Some("aarch64-linux-musl"),
            ),
            ("windows", "x86_64-pc-windows-msvc", None),
            ("macos", "aarch64-apple-darwin", None),
        ];

        for (target_os, target, zig_target) in targets {
            if os.is_some_and(|os| os != *target_os) {
                continue;
            }
            if !installed.lines().any(|line| line.trim() == *target) {
                let msg = format!(
                    "cross target `{target}` not installed (install with `rustup target add {target}`)"
                );
                if strict {
                    bail!("{msg}");
                }
                eprintln!("skip: {msg}");
                continue;
            }
            let mut cmd = Command::new(cargo_bin());
            cmd.current_dir(root).args([
                "check",
                "--locked",
                "--profile",
                profile,
                "-p",
                "dial",
                "--target",
                target,
            ]);
            if let Some(zt) = zig_target
                && have_zig
                && zig_cc.is_file()
            {
                let env_key = format!("CC_{}", target.replace('-', "_"));
                cmd.env(env_key, format!("{} {zt}", zig_cc.display()));
            }
            run_cmd(&mut cmd, &format!("cross-check CLI for {target}"))?;
        }

        if matches!(os, None | Some("linux")) {
            let mut slim = Command::new(cargo_bin());
            slim.current_dir(root).args([
                "check",
                "--locked",
                "--profile",
                profile,
                "--no-default-features",
                "-p",
                "dial",
                "--bin",
                "dial",
            ]);
            run_cmd(&mut slim, &format!("check slim CLI ({profile})"))?;
        }
    }

    Ok(())
}
