use std::{fs, process::Command};

#[test]
fn logic_requires_a_known_section_instead_of_passing_without_tests() {
    for args in [vec!["--only"], vec!["--only", "rs"]] {
        let result = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .arg("test-logic")
            .args(&args)
            .output()
            .unwrap();
        assert!(!result.status.success(), "{args:?}");
        assert!(String::from_utf8_lossy(&result.stderr).contains("--only"));
    }
}

#[test]
fn cargo_runner_keeps_library_filters_and_environment_separate() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers=['first','second']\nresolver='3'\n",
    )
    .unwrap();
    for (pkg, other) in [("first", "second"), ("second", "first")] {
        let dir = root.join(pkg);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            format!("[package]\nname='{pkg}'\nversion='0.0.0'\nedition='2024'\n"),
        )
        .unwrap();
        fs::write(
            dir.join("src/lib.rs"),
            format!(
                r#"
            #[test] fn {pkg}() {{
                assert_eq!(std::env::var("CARGO_PKG_NAME").unwrap(), "{pkg}");
                assert!(std::env::current_dir().unwrap().ends_with("{pkg}"));
                assert_eq!(std::env::var("DIAL_EMBEDDED_SHELL_HOST").unwrap(), "fixture");
            }}
            #[test] fn {other}() {{ panic!() }}
            #[test] fn {pkg}_excluded() {{ panic!() }}
        "#
            ),
        )
        .unwrap();
    }
    let path = root.join("fixture contract.txt");
    fs::write(root.join("shared-cli.txt"), "test-lib first first\n").unwrap();
    fs::write(
        &path,
        "shared cli\ntest-lib second second\nskip _excluded\n",
    )
    .unwrap();
    let results = root.join("results");
    fs::create_dir(&results).unwrap();
    let runner = serde_json::to_string(&[
        env!("CARGO_BIN_EXE_xtask"),
        "test-behavior",
        "--lib-runner",
        path.to_str().unwrap(),
        results.to_str().unwrap(),
    ])
    .unwrap();
    let status = Command::new(env!("CARGO"))
        .current_dir(root)
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("DIAL_EMBEDDED_SHELL_HOST", "fixture")
        .args(["test", "--offline", "--workspace", "--lib", "--config"])
        .arg(format!(r#"target."cfg(all())".runner={runner}"#))
        .status()
        .unwrap();
    assert!(status.success());
    for pkg in ["first", "second"] {
        assert_eq!(fs::read_to_string(results.join(pkg)).unwrap(), "1");
    }
}
