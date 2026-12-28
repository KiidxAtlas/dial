use super::*;
use crate::config::tools::dap::DapTransport;
use crate::config::tools::dap::defaults;

#[test]
fn bundled_catalogue_has_all_adapters() {
    let all = defaults();
    assert_eq!(all.len(), 14);
    for name in ORDER {
        assert!(all.contains_key(*name), "{name}");
    }
    assert!(matches!(all["dlv"].transport, DapTransport::Socket));
    assert!(matches!(all["codelldb"].transport, DapTransport::Tcp));
    assert_eq!(all["debugpy"].file_types, vec![".py"]);
}

#[cfg(unix)]
#[test]
fn selection_prefers_extension_then_marker_and_requires_installation() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("fake-py-adapter");
    std::fs::write(&bin, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut catalogue = BTreeMap::new();
    let mut py = defaults().remove("debugpy").unwrap();
    py.program = bin.clone();
    catalogue.insert("py".to_owned(), py);
    let mut missing = defaults().remove("gdb").unwrap();
    missing.program = dir.path().join("absent-gdb");
    catalogue.insert("gdb".to_owned(), missing);
    std::fs::write(dir.path().join("main.py"), "").unwrap();
    let (name, _) = select(
        &catalogue,
        None,
        Some(&dir.path().join("main.py")),
        dir.path(),
    )
    .unwrap();
    assert_eq!(name, "py");
    let err = select(
        &catalogue,
        None,
        Some(&dir.path().join("main.c")),
        dir.path(),
    )
    .unwrap_err();
    assert!(err.contains("not installed"), "{err}");
    std::fs::write(dir.path().join("pyproject.toml"), "").unwrap();
    let (name, _) = select(&catalogue, None, None, dir.path()).unwrap();
    assert_eq!(name, "py");
    assert!(select(&catalogue, Some("nope"), None, dir.path()).is_err());
}

#[test]
fn glob_root_markers_match_suffixes() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("App.sln"), "").unwrap();
    assert!(root_match(dir.path(), dir.path(), &["*.sln".to_owned()]));
    assert!(!root_match(
        dir.path(),
        dir.path(),
        &["*.csproj".to_owned()]
    ));
}

#[test]
fn installable_offers_a_missing_adapter_with_a_recipe_only() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("main.go"), "package main\n").unwrap();
    let main = dir.path().join("main.go");
    let mut catalogue = BTreeMap::new();
    let mut dlv = defaults().remove("dlv").unwrap();
    dlv.program = PathBuf::from("dial-test-absent-dlv");
    catalogue.insert("dlv".to_owned(), dlv.clone());
    // No recipe for this program name: nothing to install.
    assert_eq!(installable(&catalogue, None, Some(&main), dir.path()), None);
    // The bundled `dlv` command has a recipe; it is offered only when absent from PATH.
    dlv.program = PathBuf::from("dlv");
    catalogue.insert("dlv".to_owned(), dlv.clone());
    let offered = installable(&catalogue, None, Some(&main), dir.path());
    if which(Path::new("dlv"), dir.path()).is_none() {
        assert_eq!(offered, Some(("dlv".to_owned(), "dlv".to_owned())));
    } else {
        assert_eq!(offered, None);
    }
    // A program path (not a bare name) and a TCP address are never installed.
    dlv.program = PathBuf::from("bin/dlv");
    catalogue.insert("dlv".to_owned(), dlv.clone());
    assert_eq!(installable(&catalogue, Some("dlv"), None, dir.path()), None);
    // Nothing matches a Python file here.
    assert_eq!(
        installable(&catalogue, None, Some(&dir.path().join("x.py")), dir.path()),
        None
    );
}

#[test]
fn project_debuggers_give_one_row_and_one_fix_per_language() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut configured = defaults();
    for (name, config) in &mut configured {
        config.program = PathBuf::from(format!("dial-test-absent-{name}"));
    }
    // A Git repository alone names no language.
    std::fs::create_dir(root.join(".git")).unwrap();
    assert_eq!(project_debuggers(&configured, root), vec![]);

    std::fs::write(root.join("Cargo.toml"), "").unwrap();
    std::fs::write(root.join("composer.json"), "").unwrap();
    let rows = project_debuggers(&configured, root);
    assert_eq!(
        rows.iter()
            .map(|row| row.adapter.as_str())
            .collect::<Vec<_>>(),
        ["gdb", "php-debug-adapter"],
        "native adapters are alternatives for one language"
    );
    assert!(
        rows.iter()
            .all(|row| !row.installed && row.setup_id.is_none())
    );
    assert_eq!(
        rows[0].fix,
        "Install `dial-test-absent-gdb` or `dial-test-absent-lldb-dap` or `dial-test-absent-codelldb` and put it on PATH"
    );

    // Any installed alternative makes the language ready and is the one named.
    configured.get_mut("codelldb").unwrap().address = "127.0.0.1:1".into();
    let rows = project_debuggers(&configured, root);
    assert_eq!(rows[0].adapter, "codelldb");
    assert!(rows[0].installed && rows[0].fix.is_empty());
    assert!(!rows[1].installed);

    // The bundled Go adapter offers Dial's own setup exactly when `dlv` is missing.
    std::fs::remove_file(root.join("Cargo.toml")).unwrap();
    std::fs::remove_file(root.join("composer.json")).unwrap();
    std::fs::write(root.join("go.mod"), "").unwrap();
    let rows = project_debuggers(&BTreeMap::new(), root);
    assert_eq!(rows.len(), 1);
    let missing = which(Path::new("dlv"), root).is_none();
    assert_eq!(rows[0].installed, !missing);
    assert_eq!(rows[0].setup_id.as_deref(), missing.then_some("dlv"));
}

#[test]
fn standalone_debugpy_uses_its_recipe_launcher() {
    let tmp = tempfile::tempdir().unwrap();
    let env = crate::setup::deps::Env {
        user_dir: tmp.path().join("home"),
        path: vec![],
    };
    assert_eq!(adapter_program("debugpy-adapter", &env), None);
    let executable = crate::setup::deps::install_dir(&env.user_dir, "debugpy")
        .join(crate::setup::deps::recipe("debugpy").unwrap().artifact);
    std::fs::create_dir_all(executable.parent().unwrap()).unwrap();
    std::fs::write(&executable, "").unwrap();
    crate::platform::fs::set_mode(&executable, 0o755).unwrap();
    assert_eq!(adapter_program("debugpy-adapter", &env), Some(executable));
    assert_eq!(adapter_program("python", &env), None);
}
