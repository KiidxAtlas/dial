use super::*;
use crate::setup::deps::{prebuilt, recipe};

fn manager_name(tool: &str) -> String {
    if cfg!(windows) {
        format!("{tool}.cmd")
    } else {
        tool.to_owned()
    }
}

/// Fake package managers: executable stubs on a fake `PATH` directory.
pub(crate) fn fake_tools(root: &Path, tools: &[&str]) -> Env {
    let bin = root.join("fakebin");
    std::fs::create_dir_all(&bin).unwrap();
    for tool in tools {
        let path = bin.join(manager_name(tool));
        std::fs::write(
            &path,
            if *tool == "uv" && cfg!(windows) {
                "@echo uv 0.13.1\r\n"
            } else if *tool == "uv" {
                "#!/bin/sh\necho uv 0.13.1\n"
            } else if cfg!(windows) {
                "@exit /b 0\r\n"
            } else {
                "#!/bin/sh\nexit 0\n"
            },
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    Env {
        path: vec![bin],
        user_dir: root.join("dial"),
    }
}

#[test]
fn missing_native_voice_tools_never_require_brew() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &[]);
    for id in ["espeak-ng", "whisper-cpp"] {
        let result = plan(recipe(id).unwrap(), &env);
        if cfg!(all(windows, target_arch = "x86_64"))
            || (id == "espeak-ng"
                && matches!(
                    prebuilt::current_platform(),
                    Some("linux-x64" | "win32-arm64")
                ))
            || (id == "whisper-cpp"
                && matches!(
                    prebuilt::current_platform(),
                    Some("linux-x64" | "linux-arm64" | "win32-arm64")
                )
                && !crate::setup::deps::source_build::prebuilt_blocked(recipe(id).unwrap()))
        {
            assert!(result.unwrap().fetch.is_some(), "{id}");
        } else {
            assert!(
                matches!(result, Err(Blocked::Manual(_))),
                "{id}: {result:?}"
            );
        }
    }
}

#[test]
fn launcher_releases_require_their_runtimes_before_downloading() {
    let python = if cfg!(windows) { "python" } else { "python3" };
    for (id, runtimes, binary) in [
        ("jdtls", ["java", python], prebuilt::JDTLS.binary),
        ("elixir-ls", ["elixir", "git"], prebuilt::ELIXIR_LS.binary),
    ] {
        let recipe = recipe(id).unwrap();
        for present in runtimes {
            let tmp = tempfile::tempdir().unwrap();
            let env = fake_tools(tmp.path(), &[present]);
            match missing_runtime(recipe, "1", &env, None) {
                Some(Blocked::Manual(hint)) => {
                    assert!(hint.contains("not found on PATH"), "{hint}")
                }
                other => panic!("{id} with only {present}: {other:?}"),
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let env = fake_tools(tmp.path(), &runtimes);
        assert_eq!(missing_runtime(recipe, "1", &env, None), None, "{id}");
        if prebuilt::current_platform().is_none() {
            continue;
        }
        let planned = plan(recipe, &env).unwrap();
        let dest = install_dir(&env.user_dir, id);
        assert_eq!(planned.fetch.unwrap().dest, dest);
        assert_eq!(planned.expected, dest.join(binary));
        if id == "elixir-ls" {
            let [step] = &planned.steps[..] else {
                panic!("{:?}", planned.steps)
            };
            assert_eq!(Path::new(&step.program), env.find("elixir").unwrap());
            assert_eq!(
                step.args,
                [dest.join("quiet_install.exs").display().to_string()]
            );
            assert_eq!(step.env, [("MIX_ENV".to_owned(), "prod".to_owned())]);
        } else {
            assert!(planned.steps.is_empty());
        }
    }
}

#[test]
fn java_home_satisfies_the_jdtls_java_runtime() {
    let python = if cfg!(windows) { "python" } else { "python3" };
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &[python]);
    let jdtls = recipe("jdtls").unwrap();
    assert!(missing_runtime(jdtls, "1", &env, None).is_some());
    let home = tmp.path().join("jdk");
    let java = fake_tools(&home, &["java"]).path.remove(0);
    std::fs::rename(java, home.join("bin")).unwrap();
    assert_eq!(missing_runtime(jdtls, "1", &env, Some(&home)), None);
}

#[test]
fn nixd_uses_a_pinned_nix_store_output_or_explains_its_platform_requirement() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["nix"]);
    let recipe = recipe("nixd").unwrap();
    if cfg!(windows) {
        assert!(setup_blocker(recipe, &env).unwrap().contains("WSL"));
    } else {
        let plan = plan(recipe, &env).unwrap();
        let link = plan.destination.join("result");
        assert_eq!(plan.expected, link.join("bin/nixd"));
        assert_eq!(plan.steps[0].args[4], link.display().to_string());
        assert!(plan.steps[0].args[5].ends_with("5c2068140c96b62057fd660477fe5864b1f256fc#nixd"));
        assert!(
            setup_blocker(recipe, &fake_tools(tmp.path().join("empty").as_path(), &[]))
                .unwrap()
                .contains("install Nix")
        );
    }
}

#[test]
fn bun_prefers_npm_into_dial_dir_and_never_uses_sudo() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["npm", "brew"]);
    let plan = plan(recipe("bun").unwrap(), &env).unwrap();
    assert_eq!(plan.steps.len(), 1);
    assert_eq!(
        std::fs::canonicalize(&plan.steps[0].program).unwrap(),
        env.path[0]
            .join(manager_name("npm"))
            .canonicalize()
            .unwrap()
    );
    assert!(plan.steps[0].args.contains(&"bun".to_owned()));
    assert!(plan.destination.starts_with(env.user_dir.join("tools")));
    assert!(plan.fetch.is_none());
    assert!(
        plan.steps
            .iter()
            .all(|step| !step.program.ends_with("sudo"))
    );
}

#[cfg(not(windows))]
#[test]
fn falls_back_to_brew_when_npm_is_absent() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["brew"]);
    let plan = plan(recipe("bun").unwrap(), &env).unwrap();
    assert_eq!(
        std::fs::canonicalize(&plan.steps[0].program).unwrap(),
        env.path[0]
            .join(manager_name("brew"))
            .canonicalize()
            .unwrap()
    );
    assert_eq!(plan.steps[0].args, ["install", "bun"]);
}

#[test]
fn whisper_setup_reuses_an_installed_cli_without_a_package_manager() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["whisper-cli"]);
    let whisper = recipe("whisper-cpp").unwrap();
    let plan = plan(whisper, &env).unwrap();
    assert_eq!(Some(plan.expected), locate(whisper, &env));
    assert!(plan.steps.is_empty());
    assert!(plan.fetch.is_none());
    assert!(!super::super::is_ready(whisper, &env));
}

#[test]
fn setup_blocker_distinguishes_available_and_manual_setup() {
    let tmp = tempfile::tempdir().unwrap();
    let go = recipe("gopls").unwrap();
    assert!(
        setup_blocker(go, &fake_tools(tmp.path(), &[]))
            .unwrap()
            .contains("go")
    );
    assert_eq!(setup_blocker(go, &fake_tools(tmp.path(), &["go"])), None);
}

#[test]
fn preview_accounts_for_uv_installed_first() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["brew"]);
    let debugpy = recipe("debugpy").unwrap();
    assert!(plan(debugpy, &env).is_err());
    assert_eq!(setup_blocker(debugpy, &env), None);
    let preview = super::super::run::preview_text(debugpy.id, &env);
    let prerequisite = format!(
        "Also sets up first: {}",
        super::super::run::preview_text("uv", &env)
    );
    let prereq_start = preview
        .find(&prerequisite)
        .unwrap_or_else(|| panic!("missing uv prerequisite: {preview}"));
    let install_start = preview
        .lines()
        .find(|line| line.starts_with("Runs: ") && line.ends_with(" tool install debugpy"))
        .and_then(|line| preview.find(line))
        .unwrap_or_else(|| panic!("missing debugpy install command: {preview}"));
    assert!(
        prereq_start + prerequisite.len() <= install_start,
        "{preview}"
    );
}

#[test]
fn muse_uses_pinned_private_python_and_checks_host_before_uv_bootstrap() {
    let tmp = tempfile::tempdir().unwrap();
    let muse = recipe("muse-inference").unwrap();
    let env = fake_tools(tmp.path(), &["uv"]);
    let planned = plan_methods(muse, &env).unwrap();
    assert_eq!(
        planned.expected,
        install_dir(&env.user_dir, muse.id).join("bin/muse-inference")
    );
    let step = &planned.steps[0];
    assert_eq!(step.args.last().unwrap(), "muse-inference==0.1.0rc5");
    assert!(
        step.args
            .windows(2)
            .any(|pair| pair == ["--python", "3.12"])
    );
    assert!(step.args.iter().any(|arg| arg == "--managed-python"));

    let fresh = Env {
        path: vec![],
        user_dir: env.user_dir,
    };
    if let Some(reason) = unavailable(muse, &fresh) {
        assert!(matches!(
            preview_plan(muse, &fresh),
            Err(Blocked::Unavailable(message)) if message == reason
        ));
        assert!(setup_blocker(muse, &fresh).is_some());
    } else if super::super::run::muse_host_supported() {
        assert_eq!(preview_plan(muse, &fresh).unwrap().steps[0].args, step.args);
    } else {
        assert!(matches!(
            preview_plan(muse, &fresh),
            Err(Blocked::Manual(_))
        ));
        assert!(setup_blocker(muse, &fresh).is_some());
    }
    let installed = fake_tools(tmp.path(), &[muse.program]);
    assert_eq!(setup_blocker(muse, &installed), None);
}

#[test]
fn fresh_piper_plan_bootstraps_private_uv_and_python() {
    if piper_install_blocker().is_some() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["brew"]);
    let piper = recipe("piper").unwrap();
    assert!(plan(piper, &env).is_err());
    assert_eq!(setup_blocker(piper, &env), None);
    let preview = preview_plan(piper, &env).unwrap();
    let step = &preview.steps[0];
    assert_eq!(
        Path::new(&step.program),
        install_dir(&env.user_dir, "uv").join(prebuilt::UV.binary)
    );
    assert!(
        step.args
            .windows(2)
            .any(|pair| pair == ["--python", "3.12"])
    );
    assert!(step.args.iter().any(|arg| arg == "--managed-python"));
    assert!(step.args.iter().any(|arg| arg == "--no-build"));
    assert!(
        step.env
            .iter()
            .any(|(key, path)| key == "UV_PYTHON_INSTALL_DIR"
                && Path::new(path).starts_with(&preview.destination))
    );
}

#[test]
fn uv_tools_install_under_dial_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["uv"]);
    let plan = plan(recipe("debugpy").unwrap(), &env).unwrap();
    let step = &plan.steps[0];
    assert_eq!(step.args, vec!["tool", "install", "debugpy"]);
    assert!(
        step.env
            .iter()
            .all(|(_, value)| value.starts_with(&env.user_dir.display().to_string()))
    );
}

#[test]
fn no_package_manager_is_reported_plainly() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &[]);
    // Bun can be downloaded on supported platforms, so only the package managers that
    // remain are named when nothing is on PATH.
    let blocked = plan(recipe("gopls").unwrap(), &env);
    let managers = if cfg!(target_os = "macos") {
        vec!["brew", "go"]
    } else {
        vec!["go"]
    };
    assert_eq!(blocked, Err(Blocked::NoPackageManager(managers)));
    if prebuilt::current_platform().is_some() {
        assert!(plan(recipe("bun").unwrap(), &env).is_ok());
    }
}

#[test]
fn private_bun_download_and_piper_launcher_are_discoverable() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &[]);
    let exe = std::env::consts::EXE_SUFFIX;
    for (id, rel) in [
        ("piper", format!("bin/piper{exe}")),
        ("bun", format!("bun{exe}")),
    ] {
        let recipe = recipe(id).unwrap();
        let expected = install_dir(&env.user_dir, id).join(rel);
        if id == "bun" {
            let Some(asset) = prebuilt::current_platform().and_then(|p| prebuilt::BUN.asset(p))
            else {
                continue;
            };
            let plan = plan(recipe, &env).unwrap();
            assert_eq!(plan.fetch.unwrap().asset, *asset);
            assert_eq!(plan.expected, expected);
        }
        assert!(locate(recipe, &env).is_none());
        std::fs::create_dir_all(expected.parent().unwrap()).unwrap();
        std::fs::write(&expected, b"#!/bin/sh\necho 1.3.14\n").unwrap();
        crate::platform::fs::set_mode(&expected, 0o755).unwrap();
        assert_eq!(
            super::super::candidates(recipe, &env).next(),
            Some(expected.clone())
        );
        if cfg!(unix) || id == "piper" {
            assert_eq!(locate(recipe, &env), Some(expected));
        }
    }
}

#[test]
fn go_and_rustup_recipes_plan_into_the_expected_places() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["go", "rustup"]);
    let gopls = plan(recipe("gopls").unwrap(), &env).unwrap();
    assert_eq!(gopls.steps[0].args[0], "install");
    assert!(gopls.steps[0].env.is_empty());
    assert!(gopls.expected.as_os_str().is_empty());
    assert!(!gopls.destination.starts_with(&env.user_dir));
    let ra = plan(recipe("rust-analyzer").unwrap(), &env).unwrap();
    assert_eq!(ra.steps[0].args, vec!["component", "add", "rust-analyzer"]);
    assert!(ra.expected.as_os_str().is_empty());
}

#[test]
fn manual_recipes_return_their_hint() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["npm"]);
    match plan(recipe("hindsight").unwrap(), &env) {
        Err(Blocked::Manual(hint)) => assert!(hint.contains("Docker")),
        other => panic!("expected manual hint, got {other:?}"),
    }
}

#[test]
fn node_downloads_into_dial_dir_when_no_package_manager_exists() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &[]);
    let Some(asset) = prebuilt::current_platform().and_then(|p| prebuilt::NODE.asset(p)) else {
        assert!(plan(recipe("node").unwrap(), &env).is_err());
        return;
    };
    let plan = plan(recipe("node").unwrap(), &env).unwrap();
    let fetch = plan.fetch.expect("a verified download");
    assert_eq!(fetch.dest, env.user_dir.join("tools").join("node"));
    assert!(
        fetch.asset.url.starts_with("https://nodejs.org/dist/")
            || fetch
                .asset
                .url
                .starts_with("https://unofficial-builds.nodejs.org/download/release/")
    );
    assert_eq!(fetch.asset, *asset);
    assert_eq!(plan.expected, fetch.dest.join(prebuilt::NODE.binary));
    assert!(plan.steps.is_empty());
    assert!(plan.method.contains("sha256 checked"));
}

#[test]
fn npm_recipes_use_the_npm_of_a_dial_installed_node() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &[]);
    let node = env.user_dir.join("tools/node").join(prebuilt::NODE.binary);
    let bin = node.parent().unwrap();
    let npm = bin.join(manager_name("npm"));
    std::fs::create_dir_all(bin).unwrap();
    std::fs::write(&node, b"#!/bin/sh\necho v22.0.0\n").unwrap();
    std::fs::write(&npm, b"npm fixture").unwrap();
    #[cfg(unix)]
    for path in [&node, &npm] {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let bun = plan(recipe("bun").unwrap(), &env).unwrap();
    assert_eq!(
        std::fs::canonicalize(&bun.steps[0].program).unwrap(),
        npm.canonicalize().unwrap()
    );
    let path = bun.steps[0]
        .env
        .iter()
        .find(|(key, _)| key == "PATH")
        .unwrap();
    // Compare the first PATH entry as a file, not as text: Windows may spell the same
    // directory with other separators or a short (8.3) temp-directory name.
    let first = std::env::split_paths(&path.1).next().unwrap();
    assert_eq!(first.canonicalize().unwrap(), bin.canonicalize().unwrap());
    // Language servers must not acquire an implicit prefix under Dial's downloaded Node.
    let pyright = plan(recipe("pyright-langserver").unwrap(), &env).unwrap();
    let private = install_dir(&env.user_dir, "pyright-langserver");
    assert_eq!(pyright.destination, private);
    assert!(!pyright.steps[0].args.contains(&"--global".to_owned()));
    assert!(
        pyright.steps[0]
            .args
            .contains(&private.display().to_string())
    );
}

#[test]
fn npm_language_servers_preview_dials_node_when_npm_is_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let pyright = recipe("pyright-langserver").unwrap();
    let env = fake_tools(tmp.path(), &[]);
    assert_eq!(unmet_requirements(pyright, &env), vec!["node"]);
    if prebuilt::current_platform()
        .and_then(|p| prebuilt::NODE.asset(p))
        .is_some()
    {
        assert_eq!(setup_blocker(pyright, &env), None);
        let preview = preview_plan(pyright, &env).unwrap();
        assert!(preview.destination.starts_with(&env.user_dir));
    }
    // An npm on PATH is enough, whatever its Node version.
    let env = fake_tools(tmp.path(), &["npm"]);
    assert!(unmet_requirements(pyright, &env).is_empty());
}

#[test]
fn language_servers_leave_package_manager_destinations_unchanged() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["npm", "uv"]);
    for (id, args) in [
        (
            "pyright-langserver",
            vec!["install", "--global", "--no-audit", "--no-fund", "pyright"],
        ),
        ("pylsp", vec!["tool", "install", "python-lsp-server"]),
    ] {
        let planned = plan(recipe(id).unwrap(), &env).unwrap();
        assert_eq!(planned.steps[0].args, args, "{id}");
        assert!(
            planned.steps[0].env.iter().all(|(key, _)| key == "PATH"),
            "{id}"
        );
        assert!(planned.fetch.is_none(), "{id}");
        assert!(!planned.destination.starts_with(&env.user_dir), "{id}");
        assert!(planned.expected.as_os_str().is_empty(), "{id}");
    }
}

#[test]
fn capabilities_this_computer_cannot_run_are_unavailable_not_missing() {
    let cases = [
        ("mlx-runtime", [true, false, false, false]),
        ("horizon-kv", [true, false, false, false]),
        ("mlx-whisper", [true, false, false, false]),
        ("atomic-engine", [true, false, false, false]),
        ("vllm", [false, false, true, false]),
        ("sglang", [false, false, true, false]),
        ("exl3", [false, false, true, true]),
        ("muse-inference", [true, false, true, false]),
        ("nixd", [true, true, true, false]),
        ("ffmpeg", [true; 4]),
        ("mistral-rs", [true; 4]),
    ];
    let hosts = [
        ("macos", "aarch64"),
        ("macos", "x86_64"),
        ("linux", "x86_64"),
        ("windows", "x86_64"),
    ];
    for (id, supported) in cases {
        for ((os, arch), supported) in hosts.into_iter().zip(supported) {
            let reason = unavailable_on(id, os, arch);
            assert_eq!(
                reason.is_none(),
                supported,
                "{id} on {os} {arch}: {reason:?}"
            );
        }
    }

    // On every host at least one inference server is unavailable, and both surfaces say so.
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &[]);
    let rows = super::super::report(&env);
    let row = rows
        .iter()
        .find(|row| row.status == super::super::Status::Unavailable)
        .unwrap();
    let json = capability_json(row, &env);
    assert_eq!(json["supported"], false);
    assert_eq!(json["status"], "Not available on this computer");
    assert_eq!(
        json["setupBlocker"],
        format!("Not available on this computer: {}", row.detail)
    );
    let list = super::super::run::list_text(&env, "/setup");
    assert!(!list.contains(&format!("/setup {}\n", row.id)), "{list}");
    assert!(list.contains("Not available on this computer ("), "{list}");
    let gopls = rows.iter().find(|row| row.id == "gopls").unwrap();
    assert_eq!(status_label(gopls, &env), "Manual step needed");
    // The fake tools share one folder, so this also puts `go` on `env`'s path.
    let ready = capability_json(gopls, &fake_tools(tmp.path(), &["go"]));
    assert_eq!(
        (&ready["supported"], &ready["setupBlocker"]),
        (&true.into(), &"".into())
    );
    assert_eq!(ready["status"], "Not set up");
}

#[test]
fn ffmpeg_without_a_package_manager_downloads_ffprobe_beside_it() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &[]);
    let planned = plan(recipe("ffmpeg").unwrap(), &env);
    if super::super::prebuilt::current_platform()
        .and_then(|platform| super::super::prebuilt::FFMPEG.asset(platform))
        .is_none()
    {
        assert!(matches!(planned, Err(Blocked::Manual(_))));
        return;
    }
    let fetch = planned.unwrap().fetch.unwrap();
    if cfg!(all(windows, target_arch = "aarch64")) {
        assert!(fetch.also.is_empty(), "one archive holds both programs");
        return;
    }
    assert_eq!(fetch.also.len(), 1);
    assert_eq!(fetch.also[0].dest, fetch.dest);
    assert!(fetch.also[0].asset.url.contains("/ffprobe-"));
    let preview = super::super::run::preview_text("ffmpeg", &env);
    assert!(preview.contains(fetch.asset.sha256), "{preview}");
    assert!(preview.contains(fetch.also[0].asset.sha256), "{preview}");
    assert!(preview.contains("GPL"), "{preview}");
}
