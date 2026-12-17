use super::*;
use crate::llm::model_config::UiConfig;
use crate::ui::theme::Sym;
use crate::ui::theme::{Glyphs, Theme};
use ratatui::text::Line;

fn ctx_with(expanded: bool, f: impl FnOnce(&TranscriptCtx)) {
    let theme = Theme::builtin("dial-dark")
        .unwrap()
        .with_glyphs(Glyphs::Ascii);
    let ui = UiConfig::default();
    f(&TranscriptCtx {
        theme: &theme,
        ui: &ui,
        tick: 0,
        tools_expanded: expanded,
        expand_key: "ctrl+o",
    });
}

fn rendered(rows: &[Line<'_>]) -> Vec<String> {
    rows.iter()
        .map(|r| r.spans.iter().map(|s| s.content.as_ref()).collect())
        .collect()
}

fn run(command: &str, output: &str, failed: bool) -> Tool {
    Tool {
        id: "call".into(),
        name: "bash".into(),
        summary: String::new(),
        presentation: Default::default(),
        input: serde_json::json!({ "command": command }).to_string(),
        state: if failed {
            ToolState::Failed
        } else {
            ToolState::Completed
        },
        output: output.into(),
        progress: None,
        elapsed: Some(12.4),
        todo: None,
        agents: Vec::new(),
        outcome: None,
    }
}

const PASSING: &str = "   Compiling dial-ui v0.3.0\n    Finished `test` profile [unoptimized] target(s) in 9.1s\n     Running unittests src/lib.rs\n\nrunning 3 tests\ntest a ... ok\ntest b ... ok\ntest c ... ignored\n\ntest result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s\n\n[exit code: 0]";

#[test]
fn commands_are_classified_as_tests_builds_or_neither() {
    for (command, expected) in [
        ("cargo test -q -p dial-ui", Some(Kind::Test)),
        ("make test-module MOD=llm::retry", Some(Kind::Test)),
        ("python -m pytest tests/", Some(Kind::Test)),
        ("npx vitest run", Some(Kind::Test)),
        ("cd backend && cargo test", Some(Kind::Test)),
        ("cargo nextest run", Some(Kind::Test)),
        (
            "cargo clippy --all-targets -- -D warnings",
            Some(Kind::Build),
        ),
        ("npm run build", Some(Kind::Build)),
        ("./node_modules/.bin/tsc --noEmit", Some(Kind::Build)),
        ("git status", None),
        ("ls tests", None),
    ] {
        assert_eq!(kind(command), expected, "{command}");
    }
}

#[test]
fn live_test_status_requires_a_direct_runner_not_a_mention_or_a_plan() {
    for command in [
        "echo cargo test",
        "rg pytest",
        "cargo test --no-run",
        "python -m pytest --collect-only",
        "false && cargo test",
        "cargo nextest list",
    ] {
        assert!(!is_test_command(command), "{command}");
    }
    for command in [
        "cargo test -p api",
        "python -m pytest tests/",
        "npx vitest run",
    ] {
        assert!(is_test_command(command), "{command}");
    }
}

#[test]
fn a_passing_test_run_is_one_row_with_its_counts() {
    ctx_with(false, |ctx| {
        let rows = rendered(&check_card(&run("cargo test", PASSING, false), 90, ctx).unwrap());
        assert_eq!(rows.len(), 1, "{rows:?}");
        let head = &rows[0];
        assert!(
            head.contains("Test") && head.contains("cargo test"),
            "{head}"
        );
        assert!(
            head.contains("2 passed") && head.contains("1 ignored"),
            "{head}"
        );
        assert!(!head.contains("failed"), "{head}");
    });
}

#[test]
fn failing_tests_are_a_red_card_and_the_log_stays_behind_expand() {
    let output = "running 3 tests\ntest ok_one ... ok\ntest ui::a ... FAILED\ntest ui::b ... FAILED\n\nfailures:\n---- ui::a stdout ----\npanicked\n\ntest result: FAILED. 1 passed; 2 failed; 0 ignored\n\n[exit code: 101]";
    let t = run("cargo test", output, true);
    ctx_with(false, |ctx| {
        let card = check_card(&t, 90, ctx).unwrap();
        let rows = rendered(&card);
        assert!(rows.iter().all(|r| text::width(r) == 90), "{rows:?}");
        assert!(
            rows[0].starts_with(ctx.theme.sym(Sym::BoxTl))
                && rows[0].contains("Test")
                && rows[0].contains("cargo test"),
            "{rows:?}"
        );
        assert!(
            rows[1].contains("ui::a") && rows[2].contains("ui::b"),
            "{rows:?}"
        );
        let foot = rows.last().unwrap();
        assert!(
            foot.contains("1 passed") && foot.contains("2 failed"),
            "{foot}"
        );
        assert!(foot.contains("ctrl+o expands"), "{foot}");
        assert!(!rows.iter().any(|r| r.contains("panicked")), "{rows:?}");
        assert_eq!(card[0].spans[0].style.fg, ctx.theme.fg(Tok::Error).fg);

        // Too narrow for a frame: the same content as indented rows under the header.
        let rows = rendered(&check_card(&t, CARD_MIN - 1, ctx).unwrap());
        assert!(rows[0].contains("Test"), "{rows:?}");
        assert!(rows[1].contains("ui::a"), "{rows:?}");
        assert!(rows.last().unwrap().contains("more lines"), "{rows:?}");
    });
    ctx_with(true, |ctx| assert!(check_card(&t, 90, ctx).is_none()));
}

#[test]
fn build_errors_show_their_location_and_warnings_are_counted() {
    let output = "    Checking dial-ui v0.3.0\nwarning: unused variable: `x`\n --> src/a.rs:3:9\nerror[E0425]: cannot find value `y` in this scope\n --> src/b.rs:7:5\n  |\nerror: could not compile `dial-ui` (lib) due to 1 previous error\n[exit code: 101]";
    ctx_with(false, |ctx| {
        let rows = rendered(&check_card(&run("cargo check", output, true), 90, ctx).unwrap());
        assert!(rows[0].contains("Build"), "{rows:?}");
        let foot = rows.last().unwrap();
        assert!(
            foot.contains("1 error") && foot.contains("1 warning"),
            "{rows:?}"
        );
        assert!(rows[1].contains("error[E0425]"), "{rows:?}");
        assert!(rows[2].contains("src/b.rs:7:5"), "{rows:?}");
        assert!(
            !rows.iter().any(|r| r.contains("could not compile")),
            "{rows:?}"
        );
    });
}

const PYTEST_MIXED: &str = "============================= test session starts ==============================\ncollected 3 items\n\ntest_x.py .FE                                                            [100%]\n\n==================================== ERRORS ====================================\n_________________________ ERROR at setup of test_b _____________________________\nE       fixture 'db' not found\n------------------------------ Captured log setup ------------------------------\nERROR    root:conftest.py:5 connection refused\n=================================== FAILURES ===================================\n=========================== short test summary info ============================\nFAILED test_x.py::test_a - assert 1 == 2\nERROR test_x.py::test_b - fixture 'db' not found\n================ 1 failed, 1 passed, 1 error in 0.03s =================\n[exit code: 1]";

#[test]
fn pytest_errors_are_counted_and_listed_apart_from_failures() {
    let report = parse(PYTEST_MIXED);
    assert_eq!(
        (report.passed, report.failed, report.errored),
        (1, 1, 1),
        "{report:?}"
    );
    assert_eq!(report.failing, vec!["test_x.py::test_a".to_owned()]);
    // Captured log lines (`ERROR    root:…`) are not erroring tests.
    assert_eq!(report.erroring, vec!["test_x.py::test_b".to_owned()]);

    let t = run("python -m pytest", PYTEST_MIXED, true);
    ctx_with(false, |ctx| {
        let rows = rendered(&check_card(&t, 90, ctx).unwrap());
        let foot = rows.last().unwrap();
        assert!(
            foot.contains("1 passed") && foot.contains("1 failed") && foot.contains("1 error"),
            "{rows:?}"
        );
        let a = rows.iter().position(|r| r.contains("test_x.py::test_a"));
        let b = rows.iter().position(|r| r.contains("test_x.py::test_b"));
        let (Some(a), Some(b)) = (a, b) else {
            panic!("both tests listed: {rows:?}");
        };
        assert!(!rows[a].contains("error"), "{rows:?}");
        assert!(rows[b].contains("error"), "{rows:?}");
        assert!(
            rows.iter().any(|r| r.contains("fixture 'db' not found")),
            "{rows:?}"
        );
    });
    assert_eq!(
        verdict(&t).map(|v| (v.ok, v.summary)),
        Some((false, "1 failed, 1 error".to_owned()))
    );

    // Only errors (a collection error): still a recognized red card, not a raw log.
    let only = "ERROR tests/test_y.py - ImportError: No module named 'y'\n!!!!!!!!!!!!!!!!!!!! Interrupted: 1 error during collection !!!!!!!!!!!!!!!!!!!!\n=============================== 1 error in 0.05s ===============================\n[exit code: 2]";
    let t = run("pytest", only, true);
    ctx_with(false, |ctx| {
        let rows = rendered(&check_card(&t, 90, ctx).unwrap());
        assert!(
            rows.iter().any(|r| r.contains("tests/test_y.py")),
            "{rows:?}"
        );
        assert!(!rows.last().unwrap().contains("failed"), "{rows:?}");
    });
    assert_eq!(
        verdict(&t).map(|v| (v.ok, v.summary)),
        Some((false, "1 error".to_owned()))
    );
}

#[test]
fn a_verdict_sums_up_settled_checks_only() {
    let failing = "test result: FAILED. 1 passed; 2 failed; 0 ignored\n[exit code: 101]";
    assert_eq!(
        verdict(&run("cargo test", PASSING, false)),
        Some(Verdict {
            command: "cargo test".into(),
            ok: true,
            what: "tests",
            summary: "2 passed".into()
        })
    );
    assert_eq!(
        verdict(&run("cargo test", failing, true)),
        Some(Verdict {
            command: "cargo test".into(),
            ok: false,
            what: "tests",
            summary: "2 failed".into()
        })
    );
    let clean = "    Finished `dev` profile target(s) in 3.2s\n[exit code: 0]";
    assert_eq!(
        verdict(&run("cargo clippy", clean, false)).map(|v| (v.ok, v.what, v.summary)),
        Some((true, "build", "clean".to_owned()))
    );
    let moved = "command is running as background job bg1 (after 15s): cargo test";
    assert_eq!(verdict(&run("cargo test", moved, false)), None);
    assert_eq!(verdict(&run("git status", PASSING, false)), None);
}

#[test]
fn a_clean_build_is_one_row() {
    let output =
        "    Checking dial-ui v0.3.0\n    Finished `dev` profile target(s) in 3.2s\n[exit code: 0]";
    ctx_with(false, |ctx| {
        let rows = rendered(&check_card(&run("cargo clippy", output, false), 80, ctx).unwrap());
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].contains("clean"), "{rows:?}");
    });
}

#[test]
fn unrecognized_output_and_unattributed_failures_keep_the_ordinary_card() {
    ctx_with(false, |ctx| {
        let moved = "command is running as background job bg1 (after 15s): cargo test";
        assert!(check_card(&run("cargo test", moved, false), 80, ctx).is_none());
        let crashed = "Segmentation fault\n[exit code: 139]";
        assert!(check_card(&run("cargo test", crashed, true), 80, ctx).is_none());
        assert!(check_card(&run("git status", PASSING, false), 80, ctx).is_none());
    });
}

#[test]
fn rows_never_exceed_the_width() {
    ctx_with(false, |ctx| {
        for w in [1, 8, 20, 40, 120] {
            let rows = check_card(
                &run("cargo test --workspace --all-targets", PASSING, false),
                w,
                ctx,
            )
            .unwrap();
            assert!(rows.iter().all(|r| text::line_width(r) <= w), "{w}");
        }
    });
}

#[test]
fn failing_tests_show_why_and_where_under_their_names() {
    let output = "running 2 tests\ntest ui::a ... FAILED\ntest ui::b ... FAILED\n\nfailures:\n---- ui::a stdout ----\n\nthread 'ui::a' (77) panicked at src/a.rs:12:5:\nassertion `left == right` failed\n  left: 1\n right: 2\nnote: run with `RUST_BACKTRACE=1`\n\ntest result: FAILED. 0 passed; 2 failed; 0 ignored\n[exit code: 101]";
    ctx_with(false, |ctx| {
        let rows = rendered(&check_card(&run("cargo test", output, true), 100, ctx).unwrap());
        let at = rows
            .iter()
            .position(|r| r.contains("x ui::a"))
            .expect("test row");
        assert!(
            rows[at + 1].contains("assertion `left == right` failed - src/a.rs:12:5"),
            "{rows:?}"
        );
        // A test whose output names no reason keeps only its name.
        assert!(rows[at + 2].contains("ui::b"), "{rows:?}");
    });
    assert_eq!(
        failure_reason(
            "FAILED tests/t.py::test_x - AssertionError: 1 != 2",
            "test_x"
        ),
        Some(("AssertionError: 1 != 2".to_owned(), None))
    );
}

fn verify(preview: &str, facts: &[&str], output: &str, failed: bool) -> Tool {
    let mut t = run("", output, failed);
    t.name = "verify".into();
    t.input = "{}".into();
    t.presentation.target = "selected checks".into();
    t.presentation.preview = Some(preview.into());
    t.presentation.facts = facts.iter().map(|f| (*f).to_owned()).collect();
    t
}

const VERIFY_FAILED: &str = "Verify: Passed 1, Failed 1\npassed: lint\n  $ make lint\ncode_failed: cargo check\n  $ cargo check\nerror[E0026]: variant `Bench` does not have a field named `auth`\n   --> src/args/tests.rs:326:57\nerror: could not compile `dial` due to 1 previous error\nRepair confirmed code failures, then rerun with targets [\"failed\"].";

#[test]
fn verify_that_passes_is_one_row_with_its_counts() {
    ctx_with(false, |ctx| {
        let t = verify(
            "passed · lint\npassed, reused · repro: calc",
            &["2 passed"],
            "Verify: Passed 2, Failed 0",
            false,
        );
        let rows = rendered(&verify_card(&t, 80, ctx).unwrap());
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].contains("Verify") && rows[0].contains("selected checks"));
        assert!(
            rows[0].contains("2 passed") && !rows[0].contains("failed"),
            "{rows:?}"
        );
    });
}

#[test]
fn verify_that_fails_lists_each_open_check_with_its_first_error() {
    ctx_with(false, |ctx| {
        let t = verify(
            "passed · lint\nfailed · cargo check",
            &["1 passed", "1 failed"],
            VERIFY_FAILED,
            true,
        );
        for w in [1, 20, 31, 32, 60, 100] {
            let rows = verify_card(&t, w, ctx).unwrap();
            assert!(rows.iter().all(|r| text::line_width(r) <= w), "{w}");
        }
        let rows = rendered(&verify_card(&t, 100, ctx).unwrap()).join("\n");
        assert!(
            rows.contains("cargo check") && rows.contains("failed"),
            "{rows}"
        );
        assert!(
            rows.contains("error[E0026]") && rows.contains("src/args/tests.rs:326:57"),
            "{rows}"
        );
        assert!(
            !rows.contains("lint"),
            "passing checks stay in the counts: {rows}"
        );
        assert!(
            rows.contains("1 passed") && rows.contains("1 failed"),
            "{rows}"
        );
    });
}

#[test]
fn verify_environment_results_are_not_drawn_as_code_failures() {
    ctx_with(false, |ctx| {
        let t = verify(
            "timed out · cargo test",
            &["0 passed"],
            "Verify: Passed 0, Failed 0\ntimed_out: cargo test\n  $ cargo test",
            false,
        );
        let rows = verify_card(&t, 80, ctx).unwrap();
        let theme = ctx.theme;
        let styles: Vec<_> = rows
            .iter()
            .flat_map(|r| r.spans.iter().map(|s| s.style))
            .collect();
        assert!(!styles.contains(&theme.fg(Tok::Error)), "{rows:?}");
        assert!(rendered(&rows).join("\n").contains("timed out"));
    });
}

#[test]
fn verify_without_check_rows_or_expanded_keeps_the_ordinary_card() {
    ctx_with(false, |ctx| {
        let mut t = verify("", &[], "unknown check name", true);
        t.presentation.preview = None;
        assert!(verify_card(&t, 80, ctx).is_none());
    });
    ctx_with(true, |ctx| {
        let t = verify("failed · x", &["1 failed"], VERIFY_FAILED, true);
        assert!(verify_card(&t, 80, ctx).is_none());
    });
}

#[test]
fn verify_sections_ignore_compiler_error_lines() {
    assert_eq!(
        verify_section("code_failed: cargo check"),
        Some("cargo check")
    );
    assert_eq!(verify_section("error: could not compile `dial`"), None);
    assert_eq!(
        verify_reason(VERIFY_FAILED, "cargo check").as_deref(),
        Some(
            "error[E0026]: variant `Bench` does not have a field named `auth` · src/args/tests.rs:326:57"
        )
    );
    assert_eq!(verify_reason(VERIFY_FAILED, "lint"), None);
    let tests = "code_failed: cargo test -p parser\n  $ cargo test -p parser\ntest parser::tests::ok ... ok\ntest parser::tests::trailing_comma ... FAILED\n\nfailures:\n\n---- parser::tests::trailing_comma stdout ----\nthread 'parser::tests::trailing_comma' panicked at src/parser.rs:88:9:\ntrailing comma dropped\n\nfailures:\n    parser::tests::trailing_comma\n\ntest result: FAILED. 1 passed; 1 failed";
    assert_eq!(
        verify_reason(tests, "cargo test -p parser").as_deref(),
        Some("parser::tests::trailing_comma: trailing comma dropped · src/parser.rs:88:9")
    );
}
