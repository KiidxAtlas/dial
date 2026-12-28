use super::*;

fn fake_bin(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, "#!/bin/sh\necho 1.3.14\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn env_find_returns_only_executables_on_the_search_path() {
    let dir = tempfile::tempdir().unwrap();
    fake_bin(dir.path(), "tool-a");
    std::fs::write(dir.path().join("tool-b"), "data").unwrap();
    let env = Env {
        path: vec![dir.path().to_path_buf()],
        user_dir: dir.path().to_path_buf(),
    };
    assert_eq!(env.find("tool-a"), Some(dir.path().join("tool-a")));
    assert_eq!(
        env.find("tool-b"),
        None,
        "a non-executable file is not a program"
    );
    assert_eq!(env.find("missing"), None);
    assert_eq!(env.find(""), None);
}

#[test]
fn registry_ids_are_unique_and_requirements_resolve() {
    let mut ids = std::collections::BTreeSet::new();
    for recipe in RECIPES {
        assert!(ids.insert(recipe.id), "duplicate id {}", recipe.id);
        for required in recipe.requires {
            assert!(
                recipe_exists(required),
                "{} requires missing {required}",
                recipe.id
            );
        }
        assert!(!recipe.methods.is_empty(), "{} has no method", recipe.id);
    }
}

fn recipe_exists(id: &str) -> bool {
    recipe(id).is_some()
}

#[test]
fn install_dir_lives_under_user_dir() {
    let dir = install_dir(Path::new("/home/x/.dial"), "bun");
    assert_eq!(dir, Path::new("/home/x/.dial/tools/bun"));
}

#[test]
fn locate_prefers_path_then_dial_install() {
    let tmp = tempfile::tempdir().unwrap();
    let user = tmp.path().join("user");
    let path_dir = tmp.path().join("path");
    let program = if cfg!(windows) { "bun.exe" } else { "bun" };
    fake_bin(&path_dir, program);
    let env = Env {
        path: vec![path_dir.clone()],
        user_dir: user.clone(),
    };
    let bun = recipe("bun").unwrap();
    // Windows fixtures are not PE images. Test platform-specific artifact selection
    // separately from the Unix subprocess version tests.
    let from_path = || {
        candidates(bun, &env)
            .next()
            .unwrap()
            .canonicalize()
            .unwrap()
    };
    assert_eq!(from_path(), path_dir.join(program).canonicalize().unwrap());

    let private = install_dir(&user, "bun");
    fake_bin(&private.join("node_modules/.bin"), "bun");
    if cfg!(windows) {
        // A leftover POSIX shim alone must not shadow a working Bun on PATH.
        assert!(installed(bun, &env).is_none());
        assert_eq!(from_path(), path_dir.join(program).canonicalize().unwrap());
        fake_bin(&private.join("node_modules/bun/bin"), "bun.exe");
        assert_eq!(
            candidates(bun, &env)
                .next()
                .unwrap()
                .canonicalize()
                .unwrap(),
            path_dir.join(program).canonicalize().unwrap()
        );
        let no_path = Env {
            path: Vec::new(),
            user_dir: user.clone(),
        };
        assert_eq!(
            candidates(bun, &no_path).next(),
            Some(private.join("node_modules/bun/bin/bun.exe"))
        );
    } else {
        assert_eq!(
            locate(bun, &env).unwrap().canonicalize().unwrap(),
            path_dir.join(program).canonicalize().unwrap()
        );
        let no_path = Env {
            path: Vec::new(),
            user_dir: user,
        };
        assert_eq!(
            locate(bun, &no_path),
            Some(private.join("node_modules/.bin/bun"))
        );
    }
}

#[test]
fn report_marks_missing_and_manual_hint() {
    let tmp = tempfile::tempdir().unwrap();
    let env = Env {
        path: Vec::new(),
        user_dir: tmp.path().join("user"),
    };
    let rows = report(&env);
    let hindsight = rows.iter().find(|row| row.id == "hindsight").unwrap();
    assert_eq!(hindsight.status, Status::Missing);
    assert!(hindsight.detail.contains("Docker"));
    assert!(rows.iter().all(|row| row.status != Status::Ready));
}

#[test]
fn settings_map_to_config_keys() {
    let path = Path::new("/x/bun");
    assert!(settings_for("bun", path).is_empty());
    assert_eq!(
        settings_for("gopls", path),
        vec![("lsp.gopls.program".into(), "/x/bun".into())]
    );
    assert_eq!(
        settings_for("node", path),
        vec![("eval.node".into(), "/x/bun".into())]
    );
    // Pinned launcher downloads are not on PATH under the built-in command, so their location
    // is saved under the built-in server name.
    assert_eq!(
        settings_for("jdtls", path),
        vec![("lsp.jdtls.program".into(), "/x/bun".into())]
    );
    assert_eq!(
        settings_for("elixir-ls", path),
        vec![("lsp.elixirls.program".into(), "/x/bun".into())]
    );
}

#[test]
fn every_local_engine_recipe_is_registered() {
    use crate::llm::local_runtime::LocalEngine;
    for engine in [
        LocalEngine::Mlx,
        LocalEngine::MlxServe,
        LocalEngine::VllmMlx,
        LocalEngine::MuseInference,
        LocalEngine::LlamaCpp,
        LocalEngine::Atomic,
        LocalEngine::IkLlama,
        LocalEngine::MistralRs,
        LocalEngine::Vllm,
        LocalEngine::Sglang,
        LocalEngine::Exl3,
    ] {
        let id = engine.recipe_id().expect("concrete engine has a recipe id");
        assert!(
            recipe(id).is_some(),
            "recipe `{id}` for {engine:?} must exist in RECIPES"
        );
    }
}

#[test]
fn explicit_runtime_paths_never_trigger_managed_substitution() {
    assert_eq!(runtime_recipe_for("npx.cmd"), Some("node"));
    for path in ["./node", "missing/uv", "/custom/bun", "../bin/npx.cmd"] {
        assert_eq!(runtime_recipe_for(path), None);
        assert!(managed_program(Path::new("."), path).is_none());
    }
}

#[cfg(unix)]
#[test]
fn node_probe_skips_project_aliases_and_uses_a_compatible_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    let alias = tmp.path().join("alias");
    let system = tmp.path().join("host");
    let home = tmp.path().join("dial");
    fake_bin(&project, "node");
    let marker = project.join("ran");
    std::fs::write(
        project.join("node"),
        format!("#!/bin/sh\n: > '{}'\necho v22.0.0\n", marker.display()),
    )
    .unwrap();
    std::fs::create_dir(&alias).unwrap();
    std::os::unix::fs::symlink(project.join("node"), alias.join("node")).unwrap();
    fake_bin(&system, "node");
    let env = Env {
        user_dir: home.clone(),
        path: vec![project.clone(), alias, system.clone()],
    }
    .outside_workspace(&project);
    let recipe = recipe("node").unwrap();
    assert!(!is_ready(recipe, &env));
    assert!(!marker.exists());
    std::fs::write(system.join("node"), "#!/bin/sh\necho v22.0.0\n").unwrap();
    assert_eq!(locate(recipe, &env), Some(system.join("node")));
    let managed = install_dir(&home, "node").join(prebuilt::NODE.binary);
    fake_bin(managed.parent().unwrap(), "node");
    assert_eq!(locate(recipe, &env), Some(system.join("node")));
    std::fs::write(&managed, "#!/bin/sh\necho v24.0.0\n").unwrap();
    // A compatible system node stays preferred over a managed copy.
    assert_eq!(locate(recipe, &env), Some(system.join("node")));
    // An incompatible system node falls back to the compatible managed copy.
    std::fs::write(system.join("node"), "#!/bin/sh\necho v18.0.0\n").unwrap();
    assert_eq!(locate(recipe, &env), Some(managed));
}

#[cfg(unix)]
#[test]
fn hub_recipe_skips_bootstrap_only_for_compatible_interpreters() {
    let tmp = tempfile::tempdir().unwrap();
    let env = plan::tests::fake_tools(tmp.path(), &["python3"]);
    let python = env.path[0].join("python3");
    let recipe = recipe(crate::llm::download::HUB_HELPER).unwrap();
    assert!(!is_ready(recipe, &env));
    std::fs::write(
        &python,
        "#!/bin/sh\n[ \"$1\" = -I ] && [ \"$HF_HUB_OFFLINE\" = 1 ] && echo hub-ready\n",
    )
    .unwrap();
    assert_eq!(locate(recipe, &env), Some(python.clone()));
    assert!(plan::setup_blocker(recipe, &env).is_none());
    let cancel = std::sync::atomic::AtomicBool::new(false);
    assert_eq!(
        run::install_with_requirements(recipe.id, &env, &cancel, &mut |_| panic!(
            "unexpected installer"
        ))
        .unwrap(),
        python
    );
    assert!(!env.user_dir.exists());
}

#[cfg(unix)]
#[test]
fn horizon_kv_detects_package_inside_mlx_venv() {
    let tmp = tempfile::tempdir().unwrap();
    let user = tmp.path().join("user");
    let venv = crate::config::paths::python_dir(&user).join(".venv");
    fake_bin(&venv.join("bin"), "python");
    let env = Env {
        path: Vec::new(),
        user_dir: user.clone(),
    };
    let hkv = recipe("horizon-kv").unwrap();
    // Having only the MLX venv python is not enough: horizonkv must be installed inside it.
    assert!(!is_ready(hkv, &env));

    let pkg = venv.join("lib/python3.12/site-packages/horizonkv");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(pkg.join("__init__.py"), "def attach(*a, **kw): pass\n").unwrap();
    assert_eq!(locate(hkv, &env), Some(venv.join("bin/python")));
    assert!(is_ready(hkv, &env));

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        let missing_env = plan::tests::fake_tools(tmp.path(), &["uv"]);
        let blocker = plan::setup_blocker(hkv, &missing_env).unwrap();
        assert!(blocker.contains("git"), "expected git blocker: {blocker}");

        let ready_env = plan::tests::fake_tools(tmp.path(), &["uv", "git"]);
        assert!(plan::setup_blocker(hkv, &ready_env).is_none());
        let preview = run::preview_text("horizon-kv", &ready_env);
        assert!(preview.contains("Method: uv pip install"));
        assert!(preview.contains("/setup horizon-kv yes"));
    }
}
