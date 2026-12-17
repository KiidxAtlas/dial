use super::*;

#[test]
fn shared_contracts_fail_closed_on_missing_nested_or_duplicate_filters() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("linux-cli.txt");
    let shared = dir.path().join("shared-cli.txt");
    fs::write(&root, "shared cli\ntest-lib local a::\n").unwrap();
    assert!(parse_contract(&root).is_err());
    for invalid in [
        "",
        "shared cli",
        "shared unix",
        "test-lib local a::",
        "test-bin pkg",
    ] {
        fs::write(&shared, invalid).unwrap();
        assert!(parse_contract(&root).is_err(), "{invalid:?}");
    }
    fs::write(&shared, "test-lib other a::\nskip a::slow # fixture").unwrap();
    let manifest = parse_contract(&root).unwrap();
    assert_eq!(manifest.entries.len(), 2);
    assert_eq!(manifest.entries[0].target, TargetKind::Lib("other".into()));
    assert_eq!(manifest.entries[1].target, TargetKind::Lib("local".into()));
    assert_eq!(manifest.skips[0].reason, "fixture");
}

const LIST: &str =
    "a::one: test\na::two: test\na::ignored: test\na::skip: test\nb::one: test\nother: test\n";
const RUN: &str = "ok a::one\nok a::two\nok b::one\nignored: fixture needs network a::ignored\n";

#[test]
fn overlapping_filters_select_the_same_names_once_and_keep_skips() {
    let skips = [ContractSkip {
        test_path: "::skip".into(),
        reason: "fixture".into(),
    }];
    assert_eq!(
        validate_batch(LIST, RUN, &["a::", "::one"], &skips).unwrap(),
        3
    );
    assert!(validate_batch(LIST, RUN, &["a::", "::one", "stale"], &skips).is_err());
    assert!(validate_batch(LIST, RUN, &["a::", "::one", "ignored"], &skips).is_err());
    assert!(validate_batch(LIST, RUN, &["a::", "::one", "skip"], &skips).is_err());
}

#[test]
fn equal_totals_cannot_hide_a_missing_or_unexpected_test() {
    let wrong = RUN.replace("a::two", "other");
    assert!(
        validate_batch(
            &LIST.replace("a::skip: test\n", ""),
            &wrong,
            &["a::", "::one"],
            &[]
        )
        .is_err()
    );
}

#[test]
fn native_contract_driver_runs_the_real_libtest_harness() {
    // A tiny isolated crate exercises Cargo's real target selection and libtest arguments
    // without rebuilding Dial or competing for the outer test suite's Cargo lock.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='0.0.0'\nedition='2024'\n[workspace]\n",
    )
    .unwrap();
    fs::write(
        root.join("src/lib.rs"),
        "#[test] fn shared() {}\n#[test] fn only_lib() {}",
    )
    .unwrap();
    fs::write(
        root.join("src/main.rs"),
        "fn main() {}\n#[test] fn shared() {}",
    )
    .unwrap();
    run_cmd(
        Command::new(cargo_bin())
            .current_dir(root)
            .args(["generate-lockfile", "--offline"]),
        "fixture lockfile",
    )
    .unwrap();
    let path = root.join("contract.txt");
    let filters =
        "test-lib fixture shared\ntest-lib fixture only_lib\ntest-bin fixture fixture shared\n";
    fs::write(&path, filters).unwrap();
    execute_contract(root, "fixture", &path, "dev", None, false).unwrap();
    fs::write(&path, format!("{filters}skip only_lib\n")).unwrap();
    let skipped = execute_contract(root, "fixture", &path, "dev", None, false);
    assert!(format!("{:#}", skipped.unwrap_err()).contains("matched 0 executed tests"));
    fs::write(
        &path,
        format!("{filters}test-bin fixture fixture only_lib\n"),
    )
    .unwrap();
    let missing = execute_contract(root, "fixture", &path, "dev", None, false);
    assert!(format!("{:#}", missing.unwrap_err()).contains("matched 0 executed tests"));
}
