use super::*;
use serde_json::json;
use std::fs;
#[cfg(unix)]
use std::time::Instant;

fn env(root: &Path) -> Env {
    Env {
        path: vec![root.join("bin")],
        user_dir: root.join("user"),
    }
}

fn executable(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn response(value: serde_json::Value) -> Query {
    Query {
        code: 0,
        stdout: value.to_string(),
        stderr: String::new(),
    }
}

fn private_bun(env: &Env, version: &str) -> PathBuf {
    let dir = install_dir(&env.user_dir, "bun");
    let path = dir.join(recipe("bun").unwrap().artifact);
    executable(&path, "#!/bin/sh\nexit 99\n");
    let manifest = dir.join("node_modules/bun/package.json");
    fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    fs::write(manifest, json!({"version": version}).to_string()).unwrap();
    path
}

#[test]
fn numeric_versions_and_llama_build_namespaces_never_authorize_a_downgrade() {
    for (id, current, latest, expected) in [
        ("bun", "1.9.0", "1.10.0", Some(Cmp::Less)),
        ("node", "v22.0", "22.0.0", Some(Cmp::Equal)),
        ("bun", "2.0.0", "1.10.0", Some(Cmp::Greater)),
        ("bun", "1.3.0-dev", "1.3.0", None),
        ("bun", "unknown", "1.3.0", None),
        (
            "llama-cpp",
            "version: 11669 (abc)",
            "b11868",
            Some(Cmp::Less),
        ),
        ("llama-cpp", "b12000", "b11868", Some(Cmp::Greater)),
        (
            "llama-cpp",
            "0.7.0-dev (build 11868, commit 78a8ae14b)",
            "b11869",
            Some(Cmp::Less),
        ),
        (
            "llama-cpp",
            "0.7.0-dev (build 11868, commit 78a8ae14b)",
            "b11867",
            Some(Cmp::Greater),
        ),
        ("llama-cpp", "v0.7.0", "b11868", None),
        ("llama-cpp", "b11868", "v0.7.0", None),
    ] {
        assert_eq!(
            compare_versions(id, current, latest),
            expected,
            "{id}: {current} vs {latest}"
        );
    }
}

#[test]
fn private_npm_checks_are_read_only_and_updates_are_pinned_to_the_same_prefix() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    let path = private_bun(&env, "1.3.0");
    executable(&env.path[0].join("npm"), "#!/bin/sh\nexit 99\n");
    let manifest = install_dir(&env.user_dir, "bun").join("node_modules/bun/package.json");
    let before = fs::read(&manifest).unwrap();
    let mut seen = Vec::new();
    let candidate = inspect(recipe("bun").unwrap(), &path, &env, &mut |step| {
        seen.push(step.clone());
        Ok(response(json!("1.4.0")))
    })
    .unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].args,
        [
            "view",
            "bun",
            "dist-tags.latest",
            "--json",
            "--fetch-retries=0",
            "--fetch-timeout=10000"
        ]
    );
    assert_eq!(fs::read(&manifest).unwrap(), before);
    assert_eq!(candidate.row.status, Status::Available);
    let plan = candidate.plan.unwrap();
    assert_eq!(plan.destination, install_dir(&env.user_dir, "bun"));
    assert!(plan.fetch.is_none());
    assert_eq!(plan.steps.len(), 1);
    let args = &plan.steps[0].args;
    assert_eq!(args[0], "install");
    assert!(
        args.windows(2)
            .any(|pair| pair == ["--prefix", plan.destination.to_str().unwrap()])
    );
    assert!(args.iter().any(|arg| arg == "--ignore-scripts"));
    assert!(args.iter().any(|arg| arg == "bun@1.4.0"));
    assert!(!args.iter().any(|arg| arg == "-g" || arg == "--global"));
}

#[test]
fn newer_and_unknown_private_package_versions_do_not_get_an_update_plan() {
    for (current, expected) in [("9.0.0", Status::Current), ("dev-build", Status::Manual)] {
        let root = tempfile::tempdir().unwrap();
        let env = env(root.path());
        let path = private_bun(&env, current);
        executable(&env.path[0].join("npm"), "#!/bin/sh\nexit 99\n");
        let candidate = inspect(recipe("bun").unwrap(), &path, &env, &mut |_| {
            Ok(response(json!("1.4.0")))
        })
        .unwrap();
        assert_eq!(candidate.row.status, expected);
        assert!(candidate.plan.is_none());
    }
}

#[test]
fn path_tool_is_not_replaced_by_a_dial_private_install() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    let path = env.path[0].join("bun");
    executable(&path, "#!/bin/sh\nexit 99\n");
    let candidate = inspect(recipe("bun").unwrap(), &path, &env, &mut |_| {
        unreachable!("unowned binary queried")
    })
    .unwrap();
    assert_eq!(candidate.row.status, Status::Manual);
    assert!(candidate.plan.is_none());
    assert!(!env.user_dir.exists());
}

#[test]
fn brew_upgrade_requires_the_active_binary_to_belong_to_the_installed_keg() {
    for owned in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let env = env(root.path());
        executable(&env.path[0].join("brew"), "#!/bin/sh\nexit 99\n");
        executable(&env.path[0].join("curl"), "#!/bin/sh\nexit 99\n");
        let cellar = root.path().join("Cellar/llama.cpp");
        fs::create_dir_all(&cellar).unwrap();
        let path = if owned {
            cellar.join("0.6.0/bin/llama-server")
        } else {
            env.path[0].join("llama-server")
        };
        executable(&path, "#!/bin/sh\nexit 99\n");
        let mut seen = Vec::new();
        let candidate = inspect(recipe("llama-cpp").unwrap(), &path, &env, &mut |step| {
            seen.push(step.clone());
            if step.args[0] == "info" {
                Ok(response(json!({"formulae": [{"installed": [{"version": "0.6.0"}], "versions": {"stable": "0.7.0"}}]})))
            } else if step.args[0] == "--cellar" {
                assert_eq!(step.args, ["--cellar", "llama.cpp"]);
                Ok(Query { code: 0, stdout: cellar.display().to_string(), stderr: String::new() })
            } else {
                assert_eq!(step.program, env.path[0].join("curl").to_string_lossy());
                assert!(step.args.iter().any(|arg| arg.starts_with("https://formulae.brew.sh/")));
                Ok(response(json!({"versions": {"stable": "0.7.0"}})))
            }
        }).unwrap();
        assert_eq!(seen[0].args, ["info", "--json=v2", "llama.cpp"]);
        for step in seen {
            assert!(
                step.env
                    .contains(&("HOMEBREW_NO_AUTO_UPDATE".into(), "1".into()))
            );
        }
        assert_eq!(
            candidate.row.status,
            if owned {
                Status::Available
            } else {
                Status::Manual
            }
        );
        assert_eq!(candidate.plan.is_some(), owned);
        if let Some(plan) = candidate.plan {
            assert_eq!(plan.steps[0].args, ["upgrade", "llama.cpp"]);
        }
    }
}

#[test]
fn newer_direct_llama_build_is_retained_without_using_an_older_pinned_archive() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    let path = install_dir(&env.user_dir, "llama-cpp").join("llama-server");
    executable(&path, "#!/bin/sh\nexit 99\n");
    executable(&env.path[0].join("curl"), "#!/bin/sh\nexit 99\n");
    let candidate = inspect(recipe("llama-cpp").unwrap(), &path, &env, &mut |step| {
        if step.program == path.to_string_lossy() {
            assert_eq!(step.args, ["--version"]);
            Ok(Query {
                code: 0,
                stdout: "0.7.0-dev (build 999999, commit 78a8ae14b)\n".into(),
                stderr: String::new(),
            })
        } else {
            assert!(step.args.iter().any(
                |arg| arg == "https://api.github.com/repos/ggml-org/llama.cpp/releases/latest"
            ));
            assert!(!step.args.iter().any(|arg| arg == "-o" || arg == "--output"));
            Ok(response(
                json!({"draft": false, "prerelease": false, "tag_name": "b11868"}),
            ))
        }
    })
    .unwrap();
    assert_eq!(candidate.row.status, Status::Current);
    assert!(candidate.plan.is_none());
}

#[test]
fn query_failures_and_bad_metadata_are_not_treated_as_current() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    let path = private_bun(&env, "1.3.0");
    executable(&env.path[0].join("npm"), "#!/bin/sh\nexit 99\n");
    for query in [
        Query {
            code: 1,
            stdout: String::new(),
            stderr: "registry offline".into(),
        },
        Query {
            code: 0,
            stdout: "not json".into(),
            stderr: String::new(),
        },
    ] {
        let mut query = Some(query);
        assert!(
            inspect(recipe("bun").unwrap(), &path, &env, &mut |_| Ok(query
                .take()
                .unwrap()))
            .is_err()
        );
    }
}

#[test]
fn empty_checks_and_unreviewed_updates_do_not_create_installations() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    let cancel = AtomicBool::new(false);
    let report = check(&env, &cancel).unwrap();
    assert!(
        report.rows.iter().all(|row| row.id == BROWSER_RUNTIME),
        "{report:?}"
    );
    let error = update("bun", &env, &cancel, &mut |_| {
        panic!("unreviewed install started")
    })
    .unwrap_err();
    assert!(error.to_string().contains("review"), "{error:#}");
    assert_eq!(
        error.downcast_ref(),
        Some(&Refusal::NotReviewed("bun".into()))
    );
    // An id with no recipe is reported as unknown by review and confirmation alike.
    for error in [
        review("no-such-tool", &env).unwrap_err(),
        update("no-such-tool", &env, &cancel, &mut |_| {
            panic!("unknown tool install started")
        })
        .unwrap_err(),
    ] {
        assert_eq!(error.downcast_ref(), Some(&Refusal::UnknownTool));
        assert_eq!(error.to_string(), "unknown external tool recipe");
    }
    assert!(!env.user_dir.exists());
    assert!(check(&env, &AtomicBool::new(true)).is_err());
}

#[cfg(unix)]
#[test]
fn real_read_only_query_timeout_and_cancellation_are_bounded() {
    let step = Step {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "sleep 30".into()],
        env: vec![],
    };
    let before = Instant::now();
    let error =
        query_with_timeout(&step, &AtomicBool::new(false), Duration::from_millis(100)).unwrap_err();
    assert!(error.to_string().contains("timed out"), "{error:#}");
    assert!(before.elapsed() < Duration::from_secs(3));
    let cancel = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            cancel.store(true, Ordering::Release);
        });
        let before = Instant::now();
        let error = query_with_timeout(&step, &cancel, Duration::from_secs(5)).unwrap_err();
        assert!(error.to_string().contains("cancelled"), "{error:#}");
        assert!(before.elapsed() < Duration::from_secs(3));
    });
}

#[test]
fn mlx_checks_use_embedded_compatibility_pins_and_retain_newer_packages() {
    let manifest: toml::Value = toml::from_str(PYPROJECT).unwrap();
    let mut compatible = serde_json::Map::new();
    for dep in manifest["project"]["dependencies"].as_array().unwrap() {
        if let Some((name, version)) = dep.as_str().unwrap().split_once("==") {
            compatible.insert(name.split('[').next().unwrap().into(), json!(version));
        }
    }
    compatible.insert("rich".into(), json!("14.1.0"));
    for (version, old_lock, uv_status, status) in [
        (None, false, 0, Status::Current),
        (None, false, 1, Status::Available),
        (None, true, 0, Status::Available),
        (Some("0.32.0"), true, 0, Status::Available),
        (Some("999.0.0"), true, 0, Status::Manual),
        (Some("0.32.3.dev1"), true, 0, Status::Manual),
    ] {
        let root = tempfile::tempdir().unwrap();
        let env = env(root.path());
        let path = env.user_dir.join("python/.venv/bin/python");
        executable(&path, "#!/bin/sh\nexit 99\n");
        fs::write(
            env.user_dir.join("python/.venv/pyvenv.cfg"),
            "home = /test/python\n",
        )
        .unwrap();
        executable(&env.path[0].join("uv"), "#!/bin/sh\nexit 99\n");
        let private_manifest = env.user_dir.join("python/pyproject.toml");
        fs::write(&private_manifest, PYPROJECT).unwrap();
        let lock = private_manifest.with_file_name("uv.lock");
        let before = if old_lock { b"old".as_slice() } else { UV_LOCK };
        fs::write(&lock, before).unwrap();
        let mut packages = compatible.clone();
        if let Some(version) = version {
            packages.insert("mlx-lm".into(), json!(version));
        }
        let candidate = inspect(recipe("mlx-runtime").unwrap(), &path, &env, &mut |step| {
            if step.program == env.path[0].join("uv").to_string_lossy() {
                assert!(step.args.ends_with(&["--offline".into(), "--check".into()]));
                return Ok(Query {
                    code: uv_status,
                    stdout: String::new(),
                    stderr: String::new(),
                });
            }
            assert_eq!(step.program, path.to_string_lossy());
            assert_eq!(&step.args[..3], ["-I", "-B", "-c"]);
            assert!(step.args[3].contains("importlib.metadata"));
            Ok(response(json!(packages)))
        })
        .unwrap();
        assert_eq!(candidate.row.status, status);
        assert_eq!(fs::read(&lock).unwrap(), before);
        assert_eq!(fs::read_to_string(&private_manifest).unwrap(), PYPROJECT);
        assert_eq!(candidate.plan.is_some(), status == Status::Available);
        if let Some(plan) = candidate.plan {
            assert_eq!(plan.destination, env.user_dir.join("python"));
            assert_eq!(
                plan.steps[0].args,
                [
                    "sync",
                    "--project",
                    plan.destination.to_str().unwrap(),
                    "--no-dev",
                    "--locked"
                ]
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn private_package_manifest_cannot_escape_into_an_external_installation() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    let path = private_bun(&env, "1.3.0");
    executable(&env.path[0].join("npm"), "#!/bin/sh\nexit 99\n");
    let manifest = install_dir(&env.user_dir, "bun").join("node_modules/bun/package.json");
    let external = root.path().join("external-package.json");
    fs::write(&external, json!({"version": "1.0.0"}).to_string()).unwrap();
    fs::remove_file(&manifest).unwrap();
    symlink(&external, &manifest).unwrap();
    let error = inspect(recipe("bun").unwrap(), &path, &env, &mut |_| {
        unreachable!("escaped package queried")
    })
    .unwrap_err();
    assert!(error.to_string().contains("escapes"), "{error:#}");
}

#[test]
fn applying_the_mlx_update_keeps_other_reviewed_plans_valid() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    let bun = private_bun(&env, "1.3.0");
    executable(&env.path[0].join("npm"), "#!/bin/sh\nexit 99\n");
    let python = crate::config::paths::python_dir(&env.user_dir);
    fs::create_dir_all(&python).unwrap();
    fs::write(python.join("pyproject.toml"), "outdated manifest").unwrap();
    let mlx = recipe("mlx-runtime").unwrap();
    let review = || {
        inspect(recipe("bun").unwrap(), &bun, &env, &mut |_| {
            Ok(response(json!("1.4.0")))
        })
        .unwrap()
    };

    // Both runtimes are reviewed first, then the MLX update is applied: it rewrites the manifest.
    let reviewed_bun = review();
    let reviewed_mlx = stamp(mlx, &bun, &env).unwrap();
    write_runtime_manifest(&python).unwrap();

    assert_eq!(
        fs::read_to_string(python.join("pyproject.toml")).unwrap(),
        PYPROJECT
    );
    assert_eq!(
        review(),
        reviewed_bun,
        "the other plan is still the reviewed one"
    );
    // The MLX plan itself stays bound to the manifest it was planned from.
    assert_ne!(stamp(mlx, &bun, &env).unwrap(), reviewed_mlx);
}

#[cfg(unix)]
#[test]
fn failed_new_preview_revokes_an_older_review_before_explicit_update() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    private_bun(&env, "1.3.0");
    let npm = env.path[0].join("npm");
    executable(&npm, "#!/bin/sh\nprintf '\"1.4.0\"'\n");
    let text = preview("bun", &env).unwrap();
    assert!(text.contains("bun@1.4.0"), "{text}");
    executable(
        &npm,
        "#!/bin/sh\nprintf 'registry unavailable' >&2\nexit 1\n",
    );
    assert!(preview("bun", &env).is_err());
    let error = update("bun", &env, &AtomicBool::new(false), &mut |_| {
        panic!("stale review used")
    })
    .unwrap_err();
    assert!(error.to_string().contains("review"), "{error:#}");
}

#[cfg(unix)]
#[test]
fn a_plan_that_changed_since_review_is_a_typed_refusal_and_runs_nothing() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    private_bun(&env, "1.3.0");
    let npm = env.path[0].join("npm");
    executable(&npm, "#!/bin/sh\nprintf '\"1.4.0\"'\n");
    let (_, receipt) = review("bun", &env).unwrap();
    // The registry publishes another version between the review and the confirmation.
    executable(&npm, "#!/bin/sh\nprintf '\"1.5.0\"'\n");
    let error = update_reviewed(
        "bun",
        &env,
        receipt.as_deref(),
        &AtomicBool::new(false),
        &mut |_| panic!("changed plan was run"),
    )
    .unwrap_err();
    assert_eq!(
        error.downcast_ref(),
        Some(&Refusal::PlanChanged("bun".into()))
    );
    assert_eq!(
        error.to_string(),
        "installation or available update changed; review /setup update bun again before confirming"
    );
}

#[test]
fn brew_alias_queries_the_canonical_core_formula_name() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    executable(&env.path[0].join("brew"), "#!/bin/sh\nexit 99\n");
    executable(&env.path[0].join("curl"), "#!/bin/sh\nexit 99\n");
    let cellar = root.path().join("Cellar/whisper.cpp");
    let path = cellar.join("1.0.0/bin/whisper-cli");
    executable(&path, "#!/bin/sh\nexit 99\n");
    let mut queried_api = false;
    let candidate = inspect(recipe("whisper-cpp").unwrap(), &path, &env, &mut |step| {
        if step.args[0] == "info" {
            assert_eq!(step.args, ["info", "--json=v2", "whisper-cpp"]);
            Ok(response(json!({"formulae": [{"name": "whisper.cpp", "oldnames": ["whisper-cpp"], "tap": "homebrew/core", "installed": [{"version": "1.0.0"}], "versions": {"stable": "1.0.0"}}]})))
        } else if step.args[0] == "--cellar" {
            Ok(Query { code: 0, stdout: cellar.display().to_string(), stderr: String::new() })
        } else {
            assert!(step.args.iter().any(|arg| arg == "https://formulae.brew.sh/api/formula/whisper.cpp.json"), "{:?}", step.args);
            assert!(!step.args.iter().any(|arg| arg.ends_with("/whisper-cpp.json")));
            queried_api = true;
            Ok(response(json!({"versions": {"stable": "1.0.0"}})))
        }
    }).unwrap();
    assert!(queried_api);
    assert_eq!(candidate.row.status, Status::Current);
    assert!(candidate.plan.is_none());
}

#[test]
fn brew_installed_revision_suffix_matches_the_full_keg_and_compares_revisions() {
    for (revision, expected) in [(1, Status::Current), (2, Status::Available)] {
        let root = tempfile::tempdir().unwrap();
        let env = env(root.path());
        executable(&env.path[0].join("brew"), "#!/bin/sh\nexit 99\n");
        executable(&env.path[0].join("curl"), "#!/bin/sh\nexit 99\n");
        let cellar = root.path().join("Cellar/node");
        let path = cellar.join("26.12.1_1/bin/node");
        executable(&path, "#!/bin/sh\nexit 99\n");
        let candidate = inspect(recipe("node").unwrap(), &path, &env, &mut |step| {
            if step.args[0] == "info" {
                Ok(response(json!({"formulae": [{"name": "node", "tap": "homebrew/core", "installed": [{"version": "26.12.1_1"}], "revision": revision, "versions": {"stable": "26.12.1"}}]})))
            } else if step.args[0] == "--cellar" {
                Ok(Query { code: 0, stdout: cellar.display().to_string(), stderr: String::new() })
            } else {
                Ok(response(json!({"versions": {"stable": "26.12.1"}, "revision": revision})))
            }
        }).unwrap();
        assert_eq!(candidate.row.status, expected, "{}", candidate.row.detail);
        assert_eq!(candidate.plan.is_some(), expected == Status::Available);
        if let Some(plan) = candidate.plan {
            assert_eq!(plan.expected, path);
            assert_eq!(plan.steps[0].args, ["upgrade", "node"]);
        }
    }
}

#[test]
fn brew_third_party_tap_requires_the_keg_receipt_without_querying_the_core_api() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    executable(&env.path[0].join("brew"), "#!/bin/sh\nexit 99\n");
    executable(&env.path[0].join("curl"), "#!/bin/sh\nexit 99\n");
    let cellar = root.path().join("Cellar/llama.cpp");
    let path = cellar.join("0.6.0/bin/llama-server");
    executable(&path, "#!/bin/sh\nexit 99\n");
    for has_receipt in [false, true] {
        if has_receipt {
            fs::write(
                cellar.join("0.6.0/INSTALL_RECEIPT.json"),
                json!({"source": {"tap": "third-party/tools"}}).to_string(),
            )
            .unwrap();
        }
        let mut queries = 0;
        let candidate = inspect(recipe("llama-cpp").unwrap(), &path, &env, &mut |step| {
        queries += 1;
        if step.args[0] == "info" {
            Ok(response(json!({"formulae": [{"name": "llama.cpp", "tap": "third-party/tools", "installed": [{"version": "0.6.0"}], "versions": {"stable": "0.7.0"}}]})))
        } else {
            assert_eq!(step.args, ["--cellar", "llama.cpp"], "third-party tap must not query official API");
            Ok(Query { code: 0, stdout: cellar.display().to_string(), stderr: String::new() })
        }
    }).unwrap();
        assert_eq!(queries, 2);
        if has_receipt {
            assert_eq!(candidate.row.status, Status::Available);
            let plan = candidate.plan.unwrap();
            assert_eq!(plan.steps[0].args, ["update"]);
            assert_eq!(
                plan.steps[1].args,
                ["upgrade", "third-party/tools/llama.cpp"]
            );
        } else {
            assert_eq!(candidate.row.status, Status::Manual);
            assert!(candidate.plan.is_none());
        }
    }
}

#[test]
fn mismatched_receipts_never_consume_the_reviewed_candidate() {
    let root = tempfile::tempdir().unwrap();
    let key = (root.path().join("user"), "bun".to_owned());
    let candidate = Candidate {
        row: Row {
            id: "bun".into(),
            status: Status::Available,
            detail: "1.3.0 → 1.4.0".into(),
        },
        plan: None,
        archive: None,
        browser: None,
        stamp: "stamp".into(),
    };
    reviewed()
        .lock()
        .unwrap()
        .insert(key.clone(), ("token".into(), candidate.clone()));
    for stale in ["", "stale", "TOKEN"] {
        let error = take_reviewed(&key, "bun", Some(stale)).unwrap_err();
        assert_eq!(error.downcast_ref(), Some(&Refusal::StaleReceipt));
        assert_eq!(
            error.to_string(),
            "update review expired; review the update again"
        );
        assert!(reviewed().lock().unwrap().contains_key(&key));
    }
    let (token, taken) = take_reviewed(&key, "bun", Some("token")).unwrap();
    assert_eq!((token.as_str(), taken), ("token", candidate));
    let error = take_reviewed(&key, "bun", Some("token")).unwrap_err();
    assert_eq!(
        error.downcast_ref(),
        Some(&Refusal::NotReviewed("bun".into()))
    );
    assert_eq!(
        error.to_string(),
        "review /setup update bun first, then explicitly confirm with yes"
    );
}

#[test]
fn a_receipt_less_confirmation_consumes_the_reviewed_candidate_once() {
    let root = tempfile::tempdir().unwrap();
    let key = (root.path().join("user"), "uv".to_owned());
    let candidate = Candidate {
        row: Row {
            id: "uv".into(),
            status: Status::Available,
            detail: String::new(),
        },
        plan: None,
        archive: None,
        browser: None,
        stamp: String::new(),
    };
    reviewed()
        .lock()
        .unwrap()
        .insert(key.clone(), ("token".into(), candidate.clone()));
    assert_eq!(take_reviewed(&key, "uv", None).unwrap().1, candidate);
    assert!(take_reviewed(&key, "uv", None).is_err());
}

#[cfg(unix)]
fn confirm_fake(id: &str, env: &Env, owner_args: &str, marker: &Path) {
    let (description, receipt) = review(id, env).unwrap();
    let receipt = receipt.unwrap_or_else(|| panic!("no receipt: {description}"));
    assert!(description.contains(owner_args), "{description}");
    assert!(!marker.exists(), "review must not run the updater");
    let result = update_reviewed(
        id,
        env,
        Some(&receipt),
        &AtomicBool::new(false),
        &mut |_| {},
    );
    assert!(result.is_ok(), "{result:?}");
    assert!(
        marker.is_file(),
        "the confirmed manager command did not run"
    );
}

#[cfg(unix)]
#[test]
fn npm_global_update_is_bound_to_the_resolved_package_entrypoint() {
    let root = tempfile::tempdir().unwrap();
    let mut env = env(root.path());
    let prefix = root.path().join("npm-prefix");
    let packages = prefix.join("lib/node_modules");
    let package = packages.join("pyright");
    let entry = package.join("langserver.js");
    let bin = prefix.join("bin");
    let manifest = package.join("package.json");
    let marker = root.path().join("applied");
    fs::create_dir_all(&bin).unwrap();
    executable(&entry, "#!/bin/sh\necho 1.0.0\n");
    let package_json = |version| json!({"name": "pyright", "version": version, "bin": {"pyright-langserver": "langserver.js"}});
    fs::write(&manifest, package_json("1.0.0").to_string()).unwrap();
    let active = bin.join("pyright-langserver");
    std::os::unix::fs::symlink(&entry, &active).unwrap();
    env.path.insert(0, bin);
    executable(
        &env.path[1].join("npm"),
        &format!(
            r#"#!/bin/sh
case "$1" in
prefix) echo '{}' ;;
root) echo '{}' ;;
view) echo '"1.1.0"' ;;
install) [ "$3" = '{}' ] && [ "$7" = '--global' ] && [ "$8" = 'pyright@1.1.0' ] || exit 9
         echo '{}' > '{}'; : > '{}' ;;
*) exit 10 ;;
esac
"#,
            prefix.display(),
            packages.display(),
            prefix.display(),
            package_json("1.1.0"),
            manifest.display(),
            marker.display()
        ),
    );
    confirm_fake("pyright-langserver", &env, "pyright@1.1.0", &marker);
    fs::remove_file(&active).unwrap();
    executable(&active, "#!/bin/sh\nexit 2\n");
    let (description, receipt) = review("pyright-langserver", &env).unwrap();
    assert!(
        receipt.is_none() && description.contains("no verified owner"),
        "{description}"
    );
}

#[cfg(unix)]
#[test]
fn uv_updates_the_receipted_tool_in_its_own_private_or_user_environment() {
    for private in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let env = env(root.path());
        let base = if private {
            install_dir(&env.user_dir, "piper")
        } else {
            root.path().join("global")
        };
        let tools = base.join("uv");
        let venv = tools.join("piper-tts");
        let entry = venv.join("bin/piper");
        let active = if private {
            base.join("bin/piper")
        } else {
            env.path[0].join("piper")
        };
        let marker = root.path().join("applied");
        executable(&entry, "#!/bin/sh\nexit 0\n");
        executable(&venv.join("bin/python"), "#!/bin/sh\nexit 99\n");
        fs::create_dir_all(active.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&entry, &active).unwrap();
        fs::write(venv.join("pyvenv.cfg"), "test").unwrap();
        fs::write(
            venv.join("uv-receipt.toml"),
            format!(
                "[[tool.entrypoints]]\ninstall-path = {:?}\n",
                active.to_str().unwrap()
            ),
        )
        .unwrap();
        let setup = if private {
            format!("[ \"$UV_TOOL_DIR\" = '{}' ] || exit 8", tools.display())
        } else {
            ":".into()
        };
        executable(
            &env.path[0].join("uv"),
            &format!(
                r#"#!/bin/sh
case "$1 $2" in
"tool dir") :; {setup}; echo '{}';;
"pip show") [ "$4" = '{}' ] || exit 7
           if [ -f '{}' ]; then echo 'Version: 2.0.0'; else echo 'Version: 1.0.0'; fi ;;
"tool upgrade") :; {setup}; [ "$3" = 'piper-tts==2.0.0' ] || exit 6; : > '{}' ;;
*) exit 5;;
esac
"#,
                tools.display(),
                venv.join("bin/python").display(),
                marker.display(),
                marker.display()
            ),
        );
        fake_pypi(&env);
        confirm_fake("piper", &env, "piper-tts==2.0.0", &marker);
    }
}

#[cfg(unix)]
fn fake_pypi(env: &Env) {
    executable(
        &env.path[0].join("curl"),
        r#"#!/bin/sh
echo '{"info":{"version":"2.0.0"}, "urls":[{"packagetype":"bdist_wheel", "yanked":false}]}'
"#,
    );
}

#[cfg(unix)]
#[test]
fn pipx_updates_only_its_own_application() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    let entry = root.path().join("pipx/venvs/piper-tts/bin/piper");
    let marker = root.path().join("applied");
    executable(&entry, "#!/bin/sh\nexit 0\n");
    fs::create_dir_all(&env.path[0]).unwrap();
    std::os::unix::fs::symlink(&entry, env.path[0].join("piper")).unwrap();
    let report = |version| {
        json!({"venvs": {"piper-tts": {"metadata": {"main_package": {
            "package": "piper-tts", "package_or_url": "piper-tts", "package_version": version,
            "app_paths": [{"__Path__": entry}],
        }}}}})
    };
    executable(
        &env.path[0].join("pipx"),
        &format!(
            r#"#!/bin/sh
case "$1" in
list) if [ -f '{}' ]; then echo '{}'; else echo '{}'; fi ;;
upgrade) [ "$2" = piper-tts ] || exit 6; : > '{}' ;;
*) exit 5 ;;
esac
"#,
            marker.display(),
            report("2.0.0"),
            report("1.0.0"),
            marker.display()
        ),
    );
    fake_pypi(&env);
    confirm_fake("piper", &env, "[\"upgrade\", \"piper-tts\"", &marker);
}

#[cfg(unix)]
#[test]
fn go_update_targets_the_same_configured_gobin_with_the_reviewed_version() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    let bin = &env.path[0];
    let active = bin.join("gopls");
    let marker = root.path().join("applied");
    executable(&active, "#!/bin/sh\n[ \"$1\" = version ]\n");
    executable(
        &bin.join("go"),
        &format!(
            r#"#!/bin/sh
case "$1" in
version) [ "$3" = '{}' ] || exit 2
         printf 'tool\n\tpath\tgolang.org/x/tools/gopls\n';
         if [ -f '{}' ]; then v=v1.1.0; else v=v1.0.0; fi
         printf '\tmod\tgolang.org/x/tools/gopls\t%s\th1:fake\n' "$v" ;;
env) echo '{}' ;;
list) [ "$4" = 'golang.org/x/tools/gopls@latest' ] || exit 3; echo '{{"Path":"golang.org/x/tools/gopls","Version":"v1.1.0"}}' ;;
install) [ "$2" = 'golang.org/x/tools/gopls@v1.1.0' ] && [ "$GOBIN" = '{}' ] || exit 4; : > '{}' ;;
*) exit 5 ;;
esac
"#,
            active.display(),
            marker.display(),
            json!({"GOBIN": bin}),
            bin.display(),
            marker.display()
        ),
    );
    confirm_fake("gopls", &env, "golang.org/x/tools/gopls@v1.1.0", &marker);
}

#[cfg(unix)]
#[test]
fn rustup_updates_the_owning_rolling_toolchain_not_rustup_or_other_channels() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    let bin = &env.path[0];
    let marker = root.path().join("applied");
    let target = root.path().join("toolchains/stable-test/bin/rust-analyzer");
    executable(&target, "#!/bin/sh\nexit 0\n");
    executable(
        &bin.join("rustup"),
        &format!(
            r#"#!/bin/sh
case "$1" in
show) echo 'stable-test (default)' ;;
which) [ "$3" = stable-test ] && [ "$4" = rust-analyzer ] || exit 7; echo '{}' ;;
check) if [ -f '{}' ]; then echo 'stable-test - Up to date : 1.9.0 (new)'; else echo 'stable-test - Update available : 1.8.0 (old) -> 1.9.0 (new)'; fi ;;
update) [ "$2" = --no-self-update ] && [ "$3" = stable-test ] || exit 6; : > '{}' ;;
--version) echo 'rust-analyzer 1.9.0' ;;
*) exit 5 ;;
esac
"#,
            target.display(),
            marker.display(),
            marker.display()
        ),
    );
    fs::hard_link(bin.join("rustup"), bin.join("rust-analyzer")).unwrap();
    confirm_fake(
        "rust-analyzer",
        &env,
        "[\"update\", \"--no-self-update\", \"stable-test\"]",
        &marker,
    );
}

#[cfg(unix)]
#[test]
fn brew_refreshes_then_rechecks_ownership_and_the_approved_upgrade() {
    use std::os::unix::fs::symlink;
    for (tap, expected_to_upgrade) in [(false, true), (true, true), (false, false)] {
        let root = tempfile::tempdir().unwrap();
        let env = env(root.path());
        let cellar = root.path().join("Cellar/node");
        let old = cellar.join("22.0.0/bin/node");
        let new = cellar.join("22.1.0/bin/node");
        executable(&old, "#!/bin/sh\necho v22.0.0\n");
        executable(&new, "#!/bin/sh\necho v22.1.0\n");
        fs::create_dir_all(&env.path[0]).unwrap();
        let exposed = env.path[0].join("node");
        symlink(&old, &exposed).unwrap();
        let tap_name = if tap {
            "third-party/tools"
        } else {
            "homebrew/core"
        };
        for version in ["22.0.0", "22.1.0"] {
            fs::write(
                cellar.join(version).join("INSTALL_RECEIPT.json"),
                json!({"source": {"tap": tap_name}}).to_string(),
            )
            .unwrap();
        }
        let marker = root.path().join("upgraded");
        let refreshed = root.path().join("refreshed");
        let target = if tap {
            "third-party/tools/node"
        } else {
            "node"
        };
        let stale = json!({"formulae": [{"tap": tap_name, "name": "node", "installed": [{"version":"22.0.0"}], "versions":{"stable":"22.0.0"}}]});
        let fresh = json!({"formulae": [{"tap": tap_name, "name": "node", "installed": [{"version":"22.0.0"}, {"version":"22.1.0"}], "versions":{"stable":"22.1.0"}}]});
        // If the refreshed formula's target differs from the reviewed live version, metadata can
        // be refreshed but no formula upgrade starts without another review.
        let live_after = if expected_to_upgrade {
            "22.1.0"
        } else {
            "22.2.0"
        };
        executable(
            &env.path[0].join("curl"),
            &format!(
                r#"#!/bin/sh
if [ -f '{}' ]; then echo '{{"versions":{{"stable":"{live_after}"}}}}'; else echo '{{"versions":{{"stable":"22.1.0"}}}}'; fi
"#,
                refreshed.display()
            ),
        );
        executable(
            &env.path[0].join("brew"),
            &format!(
                r#"#!/bin/sh
case "$1" in
info) if [ -f '{}' ]; then echo '{}'; else echo '{}'; fi ;;
--cellar) echo '{}' ;;
update) : > '{}' ;;
upgrade) [ -f '{}' ] && [ "$2" = '{target}' ] || exit 4
         /bin/ln -sf '{}' '{}'; : > '{}' ;;
*) exit 5 ;;
esac
"#,
                refreshed.display(),
                fresh,
                stale,
                cellar.display(),
                refreshed.display(),
                refreshed.display(),
                new.display(),
                exposed.display(),
                marker.display()
            ),
        );
        if expected_to_upgrade {
            confirm_fake(
                "node",
                &env,
                &format!("[\"upgrade\", \"{target}\"]"),
                &marker,
            );
        } else {
            let (detail, receipt) = review("node", &env).unwrap();
            assert!(detail.contains("[\"update\"]") && !refreshed.exists());
            let error = update_reviewed(
                "node",
                &env,
                receipt.as_deref(),
                &AtomicBool::new(false),
                &mut |_| {},
            )
            .unwrap_err();
            assert_eq!(
                error.downcast_ref(),
                Some(&Refusal::PlanChanged("node".into()))
            );
            assert!(!marker.exists());
            assert!(refreshed.exists());
        }
    }
}

#[cfg(unix)]
#[test]
fn reviewed_archive_uses_only_the_same_variant_with_a_published_digest() {
    let r = recipe("uv").unwrap();
    let prebuilt = r
        .methods
        .iter()
        .find_map(|m| {
            if let Method::Download(prebuilt) = m {
                Some(*prebuilt)
            } else {
                None
            }
        })
        .unwrap();
    let Some(asset) = super::super::prebuilt::current_platform().and_then(|p| prebuilt.asset(p))
    else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    let path = install_dir(&env.user_dir, r.id).join(prebuilt.binary);
    executable(&path, "#!/bin/sh\necho 'uv 0.0.1'\n");
    let name = asset.url.rsplit('/').next().unwrap();
    let url = format!("https://github.com/astral-sh/uv/releases/download/0.0.2/{name}");
    let digest = format!("sha256:{}", "a".repeat(64));
    for (asset_url, sha, expected) in [
        (&url[..], &digest[..], Status::Available),
        (&url[..], "", Status::Manual),
        (
            "https://example.invalid/archive.zip",
            &digest[..],
            Status::Manual,
        ),
    ] {
        executable(
            &env.path[0].join("curl"),
            &format!(
                "#!/bin/sh\necho '{}'\n",
                json!({"tag_name":"0.0.2", "draft":false, "prerelease":false, "assets":[{"name":name,"browser_download_url":asset_url,"digest":sha}]})
            ),
        );
        let (text, receipt) = review(r.id, &env).unwrap();
        assert!(text.contains(&format!("{expected:?}")), "{text}");
        assert_eq!(receipt.is_some(), expected == Status::Available);
        if receipt.is_some() {
            assert!(text.contains(&url) && text.contains(&digest[7..]));
        }
    }
}

#[cfg(unix)]
#[test]
fn staging_a_verified_archive_keeps_the_install_until_its_entrypoint_is_valid() {
    use super::super::prebuilt::{Format, stage_update};
    use std::io::Write;
    for (entry, cancel, validated) in [
        ("other", false, true),
        ("tool", true, true),
        ("tool", false, false),
        ("tool", false, true),
    ] {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("installed");
        executable(&dest.join("tool"), "old");
        let staging = tempfile::tempdir_in(root.path()).unwrap();
        let archive = staging.path().join("archive.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        zip.start_file(
            entry,
            zip::write::SimpleFileOptions::default().unix_permissions(0o755),
        )
        .unwrap();
        zip.write_all(b"new").unwrap();
        zip.finish().unwrap();
        let result = stage_update(
            &archive,
            Format::FlatZip,
            &dest,
            Path::new("tool"),
            staging,
            &AtomicBool::new(cancel),
            |_| {
                ensure!(validated, "staged version mismatch");
                Ok(())
            },
        );
        let expected = entry == "tool" && !cancel && validated;
        assert_eq!(result.is_ok(), expected, "{result:?}");
        assert_eq!(
            fs::read_to_string(dest.join("tool")).unwrap(),
            if expected { "new" } else { "old" }
        );
        assert_eq!(
            fs::read_dir(root.path()).unwrap().count(),
            1,
            "staging is removed"
        );
    }
}

#[cfg(unix)]
#[test]
fn pip_updates_only_a_console_script_in_its_recorded_virtual_environment() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    let venv = root.path().canonicalize().unwrap().join("venv");
    let bin = venv.join("bin");
    let python = bin.join("python");
    let program = bin.join("piper");
    // Use a real interpreter: a shell script as a shebang interpreter is not portable.
    let status = std::process::Command::new("python3")
        .args(["-m", "venv", "--without-pip"])
        .arg(&venv)
        .status()
        .unwrap();
    assert!(status.success());
    let site = fs::read_dir(venv.join("lib"))
        .unwrap()
        .map(|entry| entry.unwrap().path().join("site-packages"))
        .find(|path| path.is_dir())
        .expect("virtual environment site-packages");
    let old = site.join("piper_tts-1.0.0.dist-info");
    let marker = root.path().join("applied");
    executable(
        &program,
        &format!(
            "#!{}\nimport sys\nassert sys.argv[1:] == ['--help']\n",
            python.display()
        ),
    );
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("INSTALLER"), "pip\n").unwrap();
    fs::write(old.join("RECORD"), "../../../bin/piper,,\n").unwrap();
    fs::create_dir_all(&env.path[0]).unwrap();
    std::os::unix::fs::symlink(&program, env.path[0].join("piper")).unwrap();
    fs::write(
        site.join("pip.py"),
        r#"import os
import sys
from pathlib import Path

venv = Path(sys.prefix)
assert sys.flags.isolated and os.environ['VIRTUAL_ENV'] == str(venv)
assert sys.argv[1:3] == ['--isolated', '--require-virtualenv']
assert 'piper-tts==2.0.0' in sys.argv[3:]
site = Path(__file__).parent
(site / 'piper_tts-1.0.0.dist-info').rename(site / 'piper_tts-2.0.0.dist-info')
(venv.parent / 'applied').touch()
"#,
    )
    .unwrap();
    fake_pypi(&env);
    confirm_fake("piper", &env, "piper-tts==2.0.0", &marker);
}

#[test]
fn ollama_reports_the_installed_client_not_the_running_server() {
    for (output, expected) in [
        ("ollama version is 0.40.26", "0.40.26"),
        (
            "Warning: could not connect to a running Ollama instance\nWarning: client version is 0.40.26",
            "0.40.26",
        ),
        (
            "ollama version is 0.39.0\nWarning: client version is 0.40.26",
            "0.40.26",
        ),
    ] {
        assert_eq!(archive_reported_version("ollama", output), expected);
    }
}
