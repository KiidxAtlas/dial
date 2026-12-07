use super::*;

#[test]
fn recognizes_common_toolchain_failures_but_not_passing_summaries() {
    for line in [
        "error[E0308]: mismatched types",
        "error: could not compile `dial` (lib) due to 1 previous error",
        "  --> src/agent/mod.rs:42:9",
        "src/main.c:3:5: error: expected ';' before '}' token",
        "app.py:12: error: Incompatible return value type",
        "thread 'tests::x' panicked at src/lib.rs:9:5:",
        "Traceback (most recent call last):",
        "ValueError: invalid literal for int() with base 10: 'x'",
        "E       assert 1 == 2",
        "FAILED tests/test_app.py::test_parse - AssertionError",
        "--- FAIL: TestParse (0.00s)",
        "test parser::handles_emoji ... FAILED",
        "  ● parser › handles emoji",
    ] {
        assert!(is_diagnostic(line), "{line}");
    }
    for line in [
        "test result: ok. 12 passed; 0 failed",
        "   Compiling dial v0.1.0",
        "warning: unused variable: `x`",
        "test a ... ok",
        "no errors found",
    ] {
        assert!(!is_diagnostic(line), "{line}");
    }
}

#[test]
fn collector_joins_split_lines_and_respects_its_budget() {
    let mut collector = Collector::new(60);
    collector.feed(b"noise\nerror[E0");
    collector.feed(b"308]: mismatched types\n  --> src/a.rs:1:1\nmore noise\n");
    collector.feed(b"error: second failure that does not fit in the remaining budget\n");
    collector.finish();
    let (kept, lines, overflow) = collector.kept();
    assert_eq!(kept, "error[E0308]: mismatched types\n  --> src/a.rs:1:1\n");
    assert_eq!((lines, overflow), (2, 1));
}

#[test]
fn warning_locations_do_not_crowd_out_the_error() {
    let mut noisy = String::new();
    for n in 0..25 {
        noisy.push_str(&format!(
            "warning: unused import: `x{n}`\n  --> crates/w/src/lib.rs:{n}:5\n   |\n"
        ));
    }
    noisy.push_str("error[E0004]: non-exhaustive patterns\n  --> crates/a/src/apply.rs:21:11\n");
    noisy.push_str("warning: unused variable\n  --> crates/w/src/lib.rs:99:1\n");
    let mut collector = Collector::new(200);
    collector.feed(noisy.as_bytes());
    collector.finish();
    let (kept, lines, overflow) = collector.kept();
    assert_eq!(
        kept,
        "error[E0004]: non-exhaustive patterns\n  --> crates/a/src/apply.rs:21:11\n"
    );
    assert_eq!((lines, overflow), (2, 0));
}

#[test]
fn first_error_location_skips_unassociated_locations() {
    let input = "--> stray.rs:9:2\nwarning: unused\n  --> warned.rs:7:2\nerror[E0004]: incomplete\n  --> src/lib.rs:21:11\nnext.c:3:2: error: other";
    assert_eq!(
        first_error_location(input),
        Some(("src/lib.rs", 21, "error[E0004]: incomplete"))
    );
    for (line, path, number) in [
        ("src/main.c:3:5: error: missing token", "src/main.c", 3),
        ("thread 'test' panicked at src/lib.rs:9:5:", "src/lib.rs", 9),
        (
            "tests/test_app.py:12: AssertionError",
            "tests/test_app.py",
            12,
        ),
        (
            r"C:\repo\src\main.c:3:5: fatal error: missing header",
            r"C:\repo\src\main.c",
            3,
        ),
    ] {
        assert_eq!(first_error_location(line), Some((path, number, line)));
    }
    assert_eq!(
        first_error_location("note.rs:2: note: unrelated\nbad.rs:0: error: invalid location"),
        None
    );
}

#[test]
fn failure_source_obeys_read_admission_and_workspace_boundaries() {
    use crate::tools::{ToolOutput, Workspace, exec::sandbox::Policy};
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let path = root.path().join("broken.rs");
    let private = root.path().join(".env");
    let external = outside.path().join("external.rs");
    for file in [&path, &private, &external] {
        std::fs::write(file, "fn example() {}\n").unwrap();
    }
    let workspace = Workspace::new(root.path()).unwrap();
    let hidden = workspace.clone().with_policy(Policy::Strict {
        deny_read: vec![path],
        extra_write: vec![],
        allow_network: false,
        serial_ports: false,
    });
    let output = |diagnostic: &str| {
        let mut output = ToolOutput::err(diagnostic);
        attach_failure_source(
            &mut output,
            failure_source_pointer(workspace.root(), diagnostic),
        );
        output
    };
    let valid = output("broken.rs:1: error: fixture");
    assert!(
        failure_source(&workspace, &valid, |_| true)
            .unwrap()
            .contains("\n1:fn example() {}\n")
    );
    assert!(failure_source(&workspace, &valid, |_| false).is_none());
    assert!(failure_source(&hidden, &valid, |_| true).is_none());
    for diagnostic in [
        ".env:1: error: fixture".to_owned(),
        "broken.rs:99: error: fixture".to_owned(),
        format!("{}:1: error: fixture", external.display()),
    ] {
        assert!(
            failure_source(&workspace, &output(&diagnostic), |_| true).is_none(),
            "{diagnostic}"
        );
    }
}
