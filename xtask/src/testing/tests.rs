use super::*;

const LIST: &str =
    "a::one: test\na::two: test\na::ignored: test\na::skip: test\nb::one: test\nother: test\n";
const RUN: &str = "test a::one ... ok\ntest a::two - should panic ... ok\ntest b::one ... ok\ntest a::ignored ... ignored, fixture\ntest result: ok. 3 passed; 0 failed; 1 ignored;";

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
    let wrong = RUN.replace("a::two - should panic", "other");
    assert!(validate_batch(LIST, &wrong, &["a::", "::one"], &[]).is_err());
}

#[test]
fn native_contract_driver_runs_the_real_libtest_harness() {
    // Exercise Cargo's real multi-filter/skip arguments and output on each host, without
    // recursing into xtask or relying on a simulated Cargo executable.
    let root = crate::workspace_root().unwrap();
    let path = std::env::temp_dir().join(format!("dial-xtask-contract-{}.txt", std::process::id()));
    let filters = "test-lib dial-daemon tests::session_hub_enforces_single_writer_and_clean_handoff\ntest-lib dial-daemon tests::lockfile_round_trips_and_detects_upgrade_mismatch\n";
    fs::write(&path, filters).unwrap();
    let valid = execute_contract(&root, "fixture", &path, "dev", None, false);
    fs::write(
        &path,
        format!("{filters}skip tests::lockfile_round_trips\n"),
    )
    .unwrap();
    let skipped = execute_contract(&root, "fixture", &path, "dev", None, false);
    fs::remove_file(path).unwrap();
    valid.unwrap();
    assert!(format!("{:#}", skipped.unwrap_err()).contains("matched 0 executed tests"));
}
