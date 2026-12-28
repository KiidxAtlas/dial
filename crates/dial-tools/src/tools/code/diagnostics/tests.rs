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
            "thread 'test' (786441523) panicked at src/lib.rs:9:5:",
            "src/lib.rs",
            9,
        ),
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

#[test]
fn failure_source_includes_enclosing_test_and_python_tracebacks_with_edit_witness() {
    use crate::tools::{ToolOutput, Workspace};
    let root = tempfile::tempdir().unwrap();
    let rust_src = "\
fn retry_backoff(attempt: u32) -> u64 {
    let base = 100u64;
    let raw = base.saturating_mul(1u64 << attempt);
    raw
}

#[test]
fn retry_exponential_overflow() {
    let actual = retry_backoff(10);
    let expected = 30_000;
    assert_eq!(actual, expected);
}
";
    let py_src = "\
def test_retry():
    expected = 30000
    actual = 60000
    assert actual == expected
";
    std::fs::write(root.path().join("retry.rs"), rust_src).unwrap();
    std::fs::write(root.path().join("test_retry.py"), py_src).unwrap();
    let workspace = Workspace::new(root.path()).unwrap();

    let rust_diag = "thread 'retry_exponential_overflow' panicked at retry.rs:11:5:\nassertion `left == right` failed\n  left: 102400\n right: 30000\n";
    let mut rust_out = ToolOutput::err(rust_diag);
    attach_failure_source(
        &mut rust_out,
        failure_source_pointer(workspace.root(), rust_diag),
    );
    let rust_excerpt = failure_source(&workspace, &rust_out, |_| true).unwrap();
    assert!(
        rust_excerpt.contains("8:fn retry_exponential_overflow() {"),
        "failure source should include enclosing test declaration: {rust_excerpt}"
    );
    assert!(
        rust_excerpt.contains("11:    assert_eq!(actual, expected);"),
        "failure source must include the failing assertion line: {rust_excerpt}"
    );
    let tag = crate::tools::edit::hashline::tag_of(rust_src);
    assert!(
        crate::tools::edit::hashline::edit(
            &workspace,
            &format!("[retry.rs#{tag}]\nPUT 10.=10:\n+    let expected = 102_400;\n")
        )
        .is_ok(),
        "failure source excerpt should grant edit authority for shown rows"
    );

    let py_diag = "Traceback (most recent call last):\n  File \"test_retry.py\", line 4, in test_retry\n    assert actual == expected\nAssertionError\n";
    assert_eq!(
        first_error_location(py_diag),
        Some(("test_retry.py", 4, "AssertionError"))
    );
    let mut py_out = ToolOutput::err(py_diag);
    attach_failure_source(
        &mut py_out,
        failure_source_pointer(workspace.root(), py_diag),
    );
    let py_excerpt = failure_source(&workspace, &py_out, |_| true).unwrap();
    assert!(
        py_excerpt.contains("1:def test_retry():")
            && py_excerpt.contains("4:    assert actual == expected"),
        "python traceback failure source should enclose the failing test: {py_excerpt}"
    );
}

#[test]
fn printed_source_is_an_editable_read_only_while_it_matches_the_output() {
    use crate::tools::{Workspace, exec::sandbox::Policy};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("a.rs");
    let text: String = (1..=2000)
        .map(|n| format!("let line_{n} = {n};\n"))
        .collect();
    std::fs::write(&path, &text).unwrap();
    let workspace = Workspace::new(root.path()).unwrap();
    let printed = "let line_3 = 3;\nlet line_4 = 4;\n";
    let lines = "sed -n 3,4p a.rs";
    let show = |ws: &Workspace, command: &str, printed: &str, budget| {
        printed_sources(ws, root.path(), command, printed, budget, |_| true)
    };

    let view = show(&workspace, lines, printed, 48_000).unwrap();
    assert!(view.starts_with("[a.rs#"), "{view}");
    assert!(
        view.contains("\n3:let line_3 = 3;\n4:let line_4 = 4;\n"),
        "{view}"
    );
    assert!(!view.contains("\n5:"), "{view}");

    // More than the shell's 16 KiB window arrives whole, without its clipped middle.
    let whole = show(&workspace, "cat a.rs", &text, 64_000).unwrap();
    assert!(whole.contains("\n1000:let line_1000 = 1000;\n"));
    assert!(whole.contains("\n2000:let line_2000 = 2000;\n"));

    assert!(show(&workspace, lines, "something else\n", 48_000).is_none());
    assert!(show(&workspace, "sed -n '5000,$p' a.rs", "", 48_000).is_none());
    assert!(printed_sources(&workspace, root.path(), lines, printed, 48_000, |_| false).is_none());
    let hidden = workspace.clone().with_policy(Policy::Strict {
        deny_read: vec![path.clone()],
        extra_write: vec![],
        allow_network: false,
        serial_ports: false,
    });
    assert!(show(&hidden, lines, printed, 48_000).is_none());

    std::fs::write(&path, text.replace("line_3 ", "changed ")).unwrap();
    assert!(show(&workspace, lines, printed, 48_000).is_none());
}

#[test]
fn failure_source_shows_the_functions_the_failing_test_names() {
    use crate::tools::{ToolOutput, Workspace};
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let test = "#[test]\nfn doubles() {\n    helper();\n    assert_eq!(double(2), 4);\n    twice();\n}\nfn helper() {}\n";
    let code = "pub fn double(n: u32) -> u32 {\n    n * 3\n}\nfn unrelated() {}\n";
    for (name, text) in [
        ("t.rs", test),
        ("code.rs", code),
        ("a.rs", "fn twice() {}\n"),
    ] {
        std::fs::write(root.join(name), text).unwrap();
    }
    std::fs::write(root.join("b.rs"), "fn twice() {}\n").unwrap();
    let workspace = Workspace::new(&root).unwrap();
    let diagnostic = "thread 'doubles' (7) panicked at t.rs:4:5:\n";
    let mut output = ToolOutput::err(diagnostic);
    attach_failure_source(&mut output, failure_source_pointer(&root, diagnostic));
    let file = |name: &str, lines: &[usize]| ChangedFile {
        path: root.join(name),
        text: std::fs::read_to_string(root.join(name)).unwrap(),
        lines: lines.iter().copied().collect(),
    };
    let changed = [
        file("code.rs", &[2]),
        file("a.rs", &[1]),
        file("b.rs", &[1]),
    ];

    let shown = failure_packet(&workspace, &output, &changed, |_| true).unwrap();
    assert!(
        shown.contains("[`double`, named in the failing code; changed this turn at 2]\n[code.rs#"),
        "{shown}"
    );
    assert!(shown.contains("\n2:    n * 3\n"), "{shown}");
    assert!(!shown.contains("unrelated"), "{shown}");
    assert!(
        shown.contains("[`helper`, named in the failing code]\n"),
        "{shown}"
    );
    // Two declarations share this name, so neither is presented as the one under test.
    assert!(!shown.contains("`twice`"), "{shown}");

    let refused = failure_packet(&workspace, &output, &changed, |path| {
        !path.ends_with("code.rs")
    })
    .unwrap();
    assert!(!refused.contains("n * 3"), "{refused}");
    let unchanged = failure_source(&workspace, &output, |_| true).unwrap();
    assert!(!unchanged.contains("changed this turn"), "{unchanged}");
}

#[test]
fn a_batch_of_printed_files_is_shown_as_reads_only_when_all_of_it_matches() {
    use crate::tools::Workspace;
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("src")).unwrap();
    let long = format!("let long = \"{}\";", "é".repeat(60));
    for (name, text) in [
        ("a.rs", format!("one\n{long}\nthree\nfour\n")),
        ("b.rs", "five\nsix".to_owned()),
        ("[id].rs", "seven\n".to_owned()),
        ("empty.rs", String::new()),
    ] {
        std::fs::write(root.path().join("src").join(name), text).unwrap();
    }
    let workspace = Workspace::new(root.path()).unwrap();
    let show = |command: &str, printed: &str, budget| {
        printed_sources(&workspace, root.path(), command, printed, budget, |_| true)
    };
    let cut: String = long.chars().take(20).collect();

    let command = "cd src && sed -n 1,2p a.rs | cut -c1-20; echo; echo == b; cat b.rs";
    let printed = format!("one\n{cut}\n\n== b\nfive\nsix");
    let view = show(command, &printed, 48_000).unwrap();
    assert!(view.starts_with("[src/a.rs#"), "{view}");
    assert!(view.contains(&format!("\n1:one\n2:{long}\n")), "{view}");
    assert!(view.contains("\n\n== b\n[src/b.rs#"), "{view}");
    assert!(view.contains("\n1:five\n2:six"), "{view}");
    // A batch that does not fit is left to the shell result instead of losing its end.
    assert!(show(command, &printed, 600).is_none());

    for (command, printed, row) in [
        ("tail -2 src/a.rs", "three\nfour\n", "\n4:four\n"),
        ("cat -n src/b.rs", "     1\tfive\n     2\tsix", "\n2:six"),
        ("cat src/b.rs src/a.rs | wc", "", ""),
        ("cat 'src/[id].rs'", "seven\n", "\n1:seven\n"),
        (
            "sed -n '1p;3,4p' src/a.rs",
            "one\nthree\nfour\n",
            "\n3:three\n",
        ),
        ("sed -n '3,4p' src/a.rs | head -1", "three\n", "\n3:three\n"),
        // `sed` prints in file order, so the second range came out first.
        ("sed -n '3p;1p' src/a.rs", "one\nthree\n", ""),
        ("cat src/a.rs || cat src/b.rs", "one\n", ""),
        ("cat src/b.rs; cat src/empty.rs", "five\nsix", ""),
        ("cat src/b.rs; cat missing.rs", "five\nsix", ""),
        ("cat src/b.rs; ls", "five\nsixsrc\n", ""),
        ("cat src/b.rs > out", "", ""),
        ("echo five", "five\n", ""),
    ] {
        let view = show(command, printed, 48_000);
        match (row, view) {
            ("", None) => {}
            (row, Some(view)) if !row.is_empty() => {
                assert!(view.contains(row), "{command}: {view}")
            }
            (_, view) => panic!("{command}: {view:?}"),
        }
    }

    // One refused file keeps the whole shell result and leaves no other file marked as read.
    let refused = Workspace::new(root.path()).unwrap();
    let batch = "cat src/a.rs; cat src/b.rs";
    let printed = format!("one\n{long}\nthree\nfour\nfive\nsix");
    let view = printed_sources(&refused, root.path(), batch, &printed, 48_000, |path| {
        !path.ends_with("b.rs")
    });
    assert_eq!(view, None);
    let selection = refused
        .native_read_selection(&serde_json::json!({"path":"src/a.rs:1-4"}))
        .unwrap();
    assert!(selection.witnessed_ranges.is_empty(), "{selection:?}");
    assert!(show(batch, &printed, 48_000).is_some());
}
