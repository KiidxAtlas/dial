use super::*;
use crate::setup::deps::{install_dir, plan::tests::fake_tools};
use std::os::unix::fs::PermissionsExt;

/// A stand-in `npm`: creates `<prefix>/node_modules/.bin/bun`, whose `--version` prints
/// `version`. It echoes its argv so the test can check the exact command.
fn fake_npm(root: &Path, version: &str) {
    let bin = root.join("fakebin/npm");
    let script = format!(
        "#!/bin/sh\nset -eu\nprefix=\"\"\nwhile [ $# -gt 0 ]; do case \"$1\" in --prefix) prefix=\"$2\"; shift 2;; install|--no-audit|--no-fund) shift;; *) break;; esac; done\n/bin/mkdir -p \"$prefix/node_modules/.bin\"\nprintf '#!/bin/sh\\necho {version}\\n' > \"$prefix/node_modules/.bin/bun\"\n/bin/chmod +x \"$prefix/node_modules/.bin/bun\"\necho \"added 1 package: $*\"\n"
    );
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn system_runtime_reuse_skips_incompatible_candidates_and_installers() {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = fake_tools(tmp.path(), &["npm", "bun"]);
    let old = tmp.path().join("fakebin/bun");
    std::fs::write(&old, "#!/bin/sh\necho 1.2.9\n").unwrap();
    let bun = recipe("bun").unwrap();
    assert!(!is_ready(bun, &env));
    let other = tmp.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let good = other.join("bun");
    std::fs::write(&good, "#!/bin/sh\necho 1.3.14\n").unwrap();
    std::fs::set_permissions(&good, std::fs::Permissions::from_mode(0o755)).unwrap();
    env.path.push(other);
    assert_eq!(locate(bun, &env).unwrap(), good);
    assert_eq!(
        install_with_requirements("bun", &env, &AtomicBool::new(false), &mut |_| {}).unwrap(),
        good
    );
    assert!(!install_dir(&env.user_dir, "bun").exists());
    env.path.pop();
    fake_npm(tmp.path(), "1.3.14");
    let fallback = install("bun", &env, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert!(fallback.starts_with(install_dir(&env.user_dir, "bun")));
    assert_eq!(
        std::fs::read_to_string(old).unwrap(),
        "#!/bin/sh\necho 1.2.9\n"
    );
}

#[test]
fn install_runs_fake_npm_into_dial_dir_and_health_checks_bun() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["npm"]);
    fake_npm(tmp.path(), "1.3.14");
    let mut lines = Vec::new();
    let location = install("bun", &env, &AtomicBool::new(false), &mut |line| {
        lines.push(line.to_owned())
    })
    .unwrap();
    assert_eq!(
        location,
        install_dir(&env.user_dir, "bun").join("node_modules/.bin/bun")
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("$ ") && line.contains("--prefix"))
    );
    assert!(
        lines.iter().any(|line| line == "ok: Bun 1.3.14"),
        "{lines:?}"
    );
}

#[test]
fn install_rejects_bun_older_than_the_minimum() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["npm"]);
    fake_npm(tmp.path(), "1.2.9");
    let error = install("bun", &env, &AtomicBool::new(false), &mut |_| {}).unwrap_err();
    assert!(
        error.to_string().contains("older than the required 1.3.14"),
        "{error}"
    );
}

#[test]
fn language_server_install_uses_and_rediscovers_standard_manager_bins() {
    for (id, manager, query, install_args, suffix) in [
        (
            "pyright-langserver",
            "npm",
            "prefix --global",
            "install --global --no-audit --no-fund pyright",
            "bin",
        ),
        (
            "pylsp",
            "uv",
            "tool dir --bin",
            "tool install python-lsp-server",
            "",
        ),
        (
            "gopls",
            "go",
            "env GOBIN",
            "install golang.org/x/tools/gopls@latest",
            "",
        ),
        (
            "gopls",
            "go",
            "env GOPATH",
            "install golang.org/x/tools/gopls@latest",
            "bin",
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let env = fake_tools(tmp.path(), &[manager]);
        let destination = tmp.path().join("standard location");
        let bin = destination.join(suffix);
        let target = recipe(id).unwrap();
        let script = format!(
            "#!/bin/sh\nset -eu\ncase \"$*\" in\n'--version') echo '{manager} 0.13.1' ;;\n'{query}') printf '%s\\n' '{}' ;;\n'env GOBIN') printf '\\n' ;;\n'{install_args}') /bin/mkdir -p '{}'; printf '#!/bin/sh\\necho 1.0.0\\n' > '{}'; /bin/chmod +x '{}' ;;\n*) echo unexpected-arguments >&2; exit 1 ;;\nesac\n",
            destination.display(),
            bin.display(),
            bin.join(id).display(),
            bin.join(id).display()
        );
        let executable = env.path[0].join(manager);
        std::fs::write(&executable, script).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            standard_location(target, &env).unwrap(),
            None,
            "{manager}: {query}"
        );
        let location =
            install_with_requirements(id, &env, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(location, bin.join(id), "{manager}: {query}");
        assert_eq!(
            standard_location(target, &env).unwrap(),
            Some(location),
            "{manager}: {query}"
        );
        assert!(
            !env.user_dir.exists(),
            "no Dial installation directory for {id}"
        );
    }
}

#[test]
fn npm_language_server_installs_and_runs_with_only_dials_node() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &[]);
    let node = install_dir(&env.user_dir, "node").join(prebuilt::NODE.binary);
    let bin = node.parent().unwrap();
    std::fs::create_dir_all(bin).unwrap();
    // The stub node proves which runtime the launcher's `env node` line reached.
    std::fs::write(&node, "#!/bin/sh\necho v22.0.0-dial-node\n").unwrap();
    let npm = bin.join("npm");
    std::fs::write(
        &npm,
        "#!/bin/sh\nset -eu\n[ \"$1 $2\" = 'install --prefix' ]\nbin=\"$3/node_modules/.bin\"\n/bin/mkdir -p \"$bin\"\nprintf '#!/usr/bin/env node\\n' > \"$bin/pyright-langserver\"\n/bin/chmod +x \"$bin/pyright-langserver\"\n",
    )
    .unwrap();
    for path in [&node, &npm] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut lines = Vec::new();
    let location = install_with_requirements(
        "pyright-langserver",
        &env,
        &AtomicBool::new(false),
        &mut |line| lines.push(line.to_owned()),
    )
    .unwrap();
    assert_eq!(
        location,
        install_dir(&env.user_dir, "pyright-langserver")
            .join("node_modules/.bin/pyright-langserver")
    );
    assert!(
        lines.iter().any(|line| line == "ok: v22.0.0-dial-node"),
        "{lines:?}"
    );
    assert!(crate::setup::deps::private_node_path(&bin.join("npm")).is_none());
}

#[test]
fn standard_manager_discovery_rejects_relative_destination_and_query_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["uv"]);
    let uv = env.path[0].join("uv");
    for (script, message) in [
        (
            "#!/bin/sh\necho relative/bin\n",
            "non-absolute bin directory",
        ),
        (
            "#!/bin/sh\necho broken-manager >&2\nexit 1\n",
            "broken-manager",
        ),
    ] {
        std::fs::write(&uv, script).unwrap();
        let error = standard_location(recipe("pylsp").unwrap(), &env).unwrap_err();
        assert!(error.to_string().contains(message), "{error:#}");
    }
    assert!(!env.user_dir.exists());
}

#[test]
fn rustup_components_resolve_through_rustup_which() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["rustup"]);
    let toolchain_bin = tmp.path().join("toolchains/stable/bin");
    let program = toolchain_bin.join("rust-analyzer");
    let script = format!(
        "#!/bin/sh\nset -eu\ncase \"$*\" in\n'which rust-analyzer') if [ -x '{0}' ]; then printf '%s\\n' '{0}'; else echo 'not installed' >&2; exit 1; fi ;;\n'component add rust-analyzer') /bin/mkdir -p '{1}'; printf '#!/bin/sh\\necho rust-analyzer 1.0\\n' > '{0}'; /bin/chmod +x '{0}' ;;\n*) echo unexpected-arguments >&2; exit 1 ;;\nesac\n",
        program.display(),
        toolchain_bin.display()
    );
    let rustup = env.path[0].join("rustup");
    std::fs::write(&rustup, script).unwrap();
    std::fs::set_permissions(&rustup, std::fs::Permissions::from_mode(0o755)).unwrap();
    let target = recipe("rust-analyzer").unwrap();
    assert_eq!(standard_location(target, &env).unwrap(), None);
    let location =
        install_with_requirements("rust-analyzer", &env, &AtomicBool::new(false), &mut |_| {})
            .unwrap();
    assert_eq!(location, program);
    assert_eq!(standard_location(target, &env).unwrap(), Some(program));
}

#[test]
fn broken_uv_is_skipped_without_upgrading_the_system_install() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["uv", "brew"]);
    let uv = recipe("uv").unwrap();
    let system = env.path[0].join("uv");
    assert_eq!(locate(uv, &env), Some(system.clone()));
    std::fs::write(&system, "#!/bin/sh\necho unrelated\n").unwrap();
    assert!(locate(uv, &env).is_none());
    let fallback = plan(uv, &env).unwrap();
    assert!(fallback.fetch.is_some());
    std::fs::create_dir_all(fallback.expected.parent().unwrap()).unwrap();
    std::fs::write(&fallback.expected, "#!/bin/sh\necho uv 0.13.1\n").unwrap();
    crate::platform::fs::set_mode(&fallback.expected, 0o755).unwrap();
    assert_eq!(locate(uv, &env), Some(fallback.expected));
    assert_eq!(
        std::fs::read_to_string(system).unwrap(),
        "#!/bin/sh\necho unrelated\n"
    );
}
