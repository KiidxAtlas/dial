mod codegen;
mod compatibility;
mod release_sync;
mod testing;
mod tool_audit;

use anyhow::{Context, Result, bail};
use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn workspace_root() -> Result<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .context("xtask manifest must live directly under the workspace root")
}

fn run(cmd: &mut Command, label: &str) -> Result<()> {
    let status = cmd
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .with_context(|| format!("failed to spawn {label}"))?;
    if !status.success() {
        bail!("{label} failed with status {status}");
    }
    Ok(())
}

fn cargo_bin() -> String {
    env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned())
}

fn cmd_check_arch(root: &Path) -> Result<()> {
    let mut cmd = Command::new(cargo_bin());
    cmd.current_dir(root).args([
        "test",
        "-p",
        "dial",
        "--test",
        "integration",
        "architecture::",
    ]);
    run(&mut cmd, "cargo test architecture::")
}

fn cmd_clean(root: &Path, args: &[String]) -> Result<()> {
    let script = root.join("scripts/clean-builds.py");
    let mut cmd = Command::new("python3");
    cmd.current_dir(root).arg(&script).args(args);
    run(&mut cmd, "clean-builds.py")
}

fn cmd_preflight(root: &Path, args: &[String]) -> Result<()> {
    if args == ["--quick"] {
        testing::run_logic(root, &["--only".into(), "contracts".into()])?;
        cmd_check_arch(root)?;
        let mut cmd = Command::new(cargo_bin());
        cmd.current_dir(root).args(["check", "--workspace"]);
        return run(&mut cmd, "cargo check --workspace");
    }
    let mut cmd = Command::new(testing::detect_python());
    cmd.current_dir(root)
        .arg("scripts/preflight.py")
        .arg(env::current_exe()?)
        .args(args);
    run(&mut cmd, "preflight")
}

fn print_usage() {
    eprintln!(
        "Usage: cargo xtask <command> [args]\n\n\
         Test Pillars:\n  \
         test-logic [--only contracts|rust|web|python] [--profile dev|ci] [--no-clippy] [--ci]\n                         Pillar 1: unified logic, contracts, frontend, SDK & Python suite\n  \
         test-behavior [--surface cli|desktop|all] [--os linux|macos|windows] [--profile dev|ci] [--with-installer] [--print]\n                         Pillar 2: cross-platform CLI & Desktop behavior verification\n  \
         test-builds [--mode native|cross|all] [--profile dev|ci|release] [--strict]\n                         Pillar 3: Linux, Windows & macOS build/cross-compile verification\n\n\
         Contracts & Maintenance:\n  \
         codegen [--check]      Generate or verify TS protocol, command, and Desktop IPC bindings\n  \
         compatibility          Validate infra/compatibility/matrix.json against PlatformCapabilities\n  \
         tool-audit [--strict]  Generate/verify immutable-snapshot tool audit ledger\n  \
         check-arch             Run Rust architecture boundary & hygiene tests\n  \
         release-sync [--check] Verify/sync release keys across Tauri and installers\n  \
         clean [--apply]        Preview or apply local build cleanup\n  \
         preflight [--quick|--fresh|--affected]    Local checks with resumable stage receipts"
    );
}

fn main() -> Result<()> {
    let root = workspace_root()?;
    let args: Vec<String> = env::args().skip(1).collect();
    let Some((cmd, rest)) = args.split_first() else {
        print_usage();
        bail!("missing xtask subcommand");
    };
    match cmd.as_str() {
        "test-logic" => testing::run_logic(&root, rest),
        "test-behavior" => testing::run_behavior(&root, rest),
        "test-builds" => testing::run_builds(&root, rest),
        "codegen" => {
            let check_only = rest.iter().any(|arg| arg == "--check");
            codegen::run(&root, check_only)
        }
        "compatibility" => compatibility::run(&root),
        "tool-audit" => {
            let strict = rest.iter().any(|arg| arg == "--strict");
            let ledger = rest
                .windows(2)
                .find(|w| w[0] == "--ledger")
                .map(|w| PathBuf::from(&w[1]));
            tool_audit::run(&root, strict, ledger.as_deref())
        }
        "check-arch" => cmd_check_arch(&root),
        "release-sync" => {
            let check_only = rest.iter().any(|arg| arg == "--check") || rest.is_empty();
            release_sync::run(&root, check_only)
        }
        "clean" => cmd_clean(&root, rest),
        "preflight" => cmd_preflight(&root, rest),
        "-h" | "--help" | "help" => {
            print_usage();
            Ok(())
        }
        other => {
            print_usage();
            bail!("unknown xtask subcommand `{other}`");
        }
    }
}
