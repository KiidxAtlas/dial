use super::*;

fn gguf(path: &Path) {
    fs::write(path, b"GGUF\x03\0\0\0rest").unwrap();
}

#[test]
fn inkling_dspark_requires_a_companion_and_a_known_short_window() {
    let root = tempfile::tempdir().unwrap();
    let model = root.path().join("Inkling-2-Mini-AD-Q4_K.gguf");
    let draft = root.path().join(INKLING_DRAFT);
    gguf(&model);
    assert_eq!(inkling_dspark(&model, Some(4096)), None);
    gguf(&draft);
    assert_eq!(inkling_dspark(&model, Some(4096)), Some(draft));
    for window in [Some(4097), Some(128_000), None] {
        assert_eq!(inkling_dspark(&model, window), None);
    }
    assert_eq!(
        inkling_dspark(&root.path().join("other.gguf"), Some(4096)),
        None
    );
}

#[test]
fn server_search_honors_overrides_and_rejects_workspace_binaries() {
    const EXPECTED: &str = "DIAL_TEST_EXPECTED_SERVER";
    if let Some(expected) = std::env::var_os(EXPECTED) {
        // Windows names are case-insensitive and `PATHEXT` usually spells suffixes as `.EXE`,
        // so the resolved file may differ in case from the name the test created.
        let fold = |path: Option<PathBuf>| {
            path.map(|path| {
                let text = path.to_string_lossy().into_owned();
                if cfg!(windows) {
                    text.to_lowercase()
                } else {
                    text
                }
            })
        };
        assert_eq!(
            fold(llama_server()),
            fold((!expected.is_empty()).then(|| PathBuf::from(expected)))
        );
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let system = temp.path().join("system");
    let managed = crate::config::paths::tools_dir(temp.path()).join("llama-cpp");
    let name = format!("llama-server{}", std::env::consts::EXE_SUFFIX);
    let executable = |dir: &Path| {
        fs::create_dir_all(dir).unwrap();
        let path = dir.join(&name);
        fs::write(&path, []).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        path
    };
    executable(&workspace);
    let installed = executable(&system);
    let check = |explicit: &Path, expected: &Path| {
        let module = module_path!().split_once("::").unwrap().1;
        let test =
            format!("{module}::server_search_honors_overrides_and_rejects_workspace_binaries");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test])
            .current_dir(&workspace)
            .env("DIAL_HOME", temp.path())
            .env("PATH", std::env::join_paths([&workspace, &system]).unwrap())
            .env("DIAL_LLAMA_SERVER", explicit)
            .env(EXPECTED, expected)
            .status()
            .unwrap();
        assert!(
            status.success(),
            "override: {explicit:?}, expected: {expected:?}"
        );
    };
    let empty = Path::new("");
    check(empty, &installed);
    let managed_bin = executable(&managed);
    check(empty, &installed);
    assert_eq!(
        server_in("llama-cpp", "llama-server", temp.path(), &[]),
        Some(managed_bin)
    );
    check(&installed, &installed);
    check(&temp.path().join("missing"), empty);
}

#[test]
fn package_fallbacks_are_native_to_the_target() {
    let dirs = platform_fs::system_program_dirs();
    assert!(dirs.iter().all(|dir| dir.is_absolute()));
    if cfg!(target_os = "macos") {
        assert!(dirs.contains(&PathBuf::from("/opt/homebrew/bin")));
    }
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        assert!(dirs.contains(&PathBuf::from("/usr/local/bin")));
    }
}

#[test]
fn detects_each_format_from_layout() {
    let root = tempfile::tempdir().unwrap();
    let mlx = root.path().join("mlx");
    fs::create_dir(&mlx).unwrap();
    fs::write(mlx.join("config.json"), "{}").unwrap();
    fs::write(mlx.join("model.safetensors"), b"x").unwrap();
    assert_eq!(detect(&mlx), Some(LocalFormat::Mlx));

    let exl3 = root.path().join("exl3");
    fs::create_dir(&exl3).unwrap();
    fs::write(
        exl3.join("config.json"),
        r#"{"model_type":"llama","quantization_config":{"quant_method":"exl3","bits":4.0}}"#,
    )
    .unwrap();
    fs::write(exl3.join("model.safetensors"), b"x").unwrap();
    assert_eq!(detect(&exl3), Some(LocalFormat::Exl3));

    let splash = root.path().join("splash");
    for dir in ["target", "tokenizer"] {
        fs::create_dir_all(splash.join(dir)).unwrap();
    }
    fs::write(splash.join("manifest.json"), "{}").unwrap();
    assert_eq!(detect(&splash), Some(LocalFormat::Splash));

    let folder = root.path().join("gguf");
    fs::create_dir(&folder).unwrap();
    gguf(&folder.join("model-Q4_K_M.gguf"));
    assert_eq!(detect(&folder), Some(LocalFormat::Gguf));
    assert_eq!(
        detect(&folder.join("model-Q4_K_M.gguf")),
        Some(LocalFormat::Gguf)
    );
    assert_eq!(detect(&root.path().join("missing")), None);
}

#[test]
fn gguf_selection_skips_projectors_and_starts_at_the_first_shard() {
    let root = tempfile::tempdir().unwrap();
    gguf(&root.path().join("mmproj-model-f16.gguf"));
    gguf(&root.path().join("m-00002-of-00002.gguf"));
    gguf(&root.path().join("m-00001-of-00002.gguf"));
    assert_eq!(
        gguf_file(root.path()).unwrap().file_name().unwrap(),
        "m-00001-of-00002.gguf"
    );
}

#[test]
fn incomplete_split_models_are_not_usable_cached_weights() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("m-00001-of-00002.gguf");
    let second = root.path().join("m-00002-of-00002.gguf");
    gguf(&first);
    assert_eq!(gguf_file(&first), None);
    assert_eq!(gguf_file(root.path()), None);
    fs::write(&second, b"partial").unwrap();
    assert_eq!(gguf_file(root.path()), None);
    gguf(&second);
    assert_eq!(gguf_file(&second), Some(first.clone()));
    assert_eq!(gguf_file(root.path()), Some(first));
}

#[test]
fn multiple_cached_quantizations_require_an_explicit_file() {
    let root = tempfile::tempdir().unwrap();
    let selected = root.path().join("m-Q4.gguf");
    gguf(&selected);
    gguf(&root.path().join("m-Q8.gguf"));
    assert_eq!(gguf_file(root.path()), None);
    assert_eq!(gguf_file(&selected), Some(selected));
    gguf(&root.path().join("mmproj-f16.gguf"));
    assert_eq!(gguf_file(&root.path().join("mmproj-f16.gguf")), None);
}

#[test]
fn a_gguf_extension_without_the_magic_is_not_a_model() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("notes.gguf"), b"not a model").unwrap();
    assert_eq!(detect(root.path()), None);
}
