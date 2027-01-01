use super::*;
use serde_json::json;

impl InvestigationGuard {
    fn observe(&mut self, call: &ToolCall, text: &str, is_error: bool) -> Option<String> {
        self.observe_output(
            call,
            &ToolOutput {
                text: text.into(),
                is_error,
                data: None,
                execution: Default::default(),
            },
        )
    }
}

fn call(name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        id: "first-read".into(),
        name: name.into(),
        arguments: args,
        malformed_arguments: false,
    }
}

#[test]
fn unchanged_reads_redirect_but_changed_results_and_mutations_do_not() {
    let mut guard = InvestigationGuard::default();
    let read = call("read", json!({"path":"src/main.rs", "i":"inspect"}));
    assert!(guard.observe(&read, "old", false).is_none());
    let again = call("read", json!({"path":"src/main.rs", "i":"inspect again"}));
    assert!(
        guard
            .observe(&again, "old", false)
            .unwrap()
            .contains("first-read")
    );
    assert!(guard.observe(&again, "new", false).is_none());
    assert!(guard.observe(&again, "new", true).is_none());
    guard.observe_output(
        &call("edit", json!({})),
        &crate::runtime::tool_output::ToolOutput::structured(json!({}))
            .with_changes(["changed.rs".into()]),
    );
    assert!(guard.observe(&again, "new", false).is_none());
}

#[test]
fn repeated_successful_shell_checks_escalate_even_when_timeout_and_artifact_change() {
    let mut guard = InvestigationGuard::default();
    let command =
        "cd project && grep '^version' pyproject.toml && grep '__version__' src/app/__init__.py";
    for attempt in 0..5 {
        let check = call("bash", json!({"command":command, "timeout":30+attempt}));
        let text = format!(
            "version = \"0.3.31\"\n__version__ = \"0.3.31\"\n[exit code: 0]\n[complete output: artifact://{attempt}]\n"
        );
        assert_eq!(guard.observe(&check, &text, false).is_some(), attempt > 0);
        assert_eq!(guard.escalation().is_some(), attempt == 4);
    }
}

#[test]
fn a_new_execution_id_is_not_a_new_shell_observation() {
    let mut guard = InvestigationGuard::default();
    let check = call("bash", json!({"command":"cat version.txt"}));
    let mut observe = |id: &str, exit_code: i32| {
        let mut output =
            ToolOutput::structured(json!({"execution_id":id, "process":{"exit_code":exit_code}}));
        output.text = "0.3.31".into();
        guard.observe_output(&check, &output).is_some()
    };
    assert!(!observe("run:1", 0));
    assert!(observe("run:2", 0));
    assert!(!observe("run:3", 1), "other fields still count");
}

#[test]
fn shell_checks_allow_new_results_different_commands_and_verification_after_edits() {
    let mut guard = InvestigationGuard::default();
    let check = call("bash", json!({"command":"cat version.txt"}));
    let old = "0.3.31\n[exit code: 0]\n";
    assert!(guard.observe(&check, old, false).is_none());
    assert!(guard.observe(&check, old, true).is_none());
    assert!(guard.observe(&check, old, false).is_some());
    assert!(
        guard
            .observe(&check, "0.3.32\n[exit code: 0]\n", false)
            .is_none()
    );
    assert!(
        guard
            .observe(
                &call("bash", json!({"command":"cat other-version.txt"})),
                old,
                false
            )
            .is_none()
    );
    guard.observe_output(
        &call("edit", json!({"path":"version.txt"})),
        &crate::runtime::tool_output::ToolOutput::structured(json!({}))
            .with_changes(["version.txt".into()]),
    );
    assert!(guard.observe(&check, old, false).is_none());
}

#[test]
fn independent_ranges_and_recovery_are_allowed_and_storage_is_bounded() {
    let mut guard = InvestigationGuard::default();
    for line in 0..200 {
        assert!(
            guard
                .observe(
                    &call("read", json!({"path":"x", "offset":line})),
                    "same",
                    false
                )
                .is_none()
        );
    }
    assert_eq!(guard.observations.len(), 128);
    for _ in 0..3 {
        assert!(
            guard
                .observe(
                    &call(
                        "read",
                        json!({"path":format!("artifact://{}", "a".repeat(64))})
                    ),
                    "same",
                    false
                )
                .is_none()
        );
    }
}

#[test]
fn repeated_evidence_escalates_but_new_evidence_rearms() {
    let mut guard = InvestigationGuard::default();
    let read = call("read", json!({"path":"a.rs"}));
    guard.observe(&read, "original", false);
    for _ in 0..3 {
        guard.observe(&read, "original", false);
        assert!(guard.escalation().is_none());
        guard.observe(&call("todo", json!({"op":"view"})), "plan", false);
    }
    guard.observe(&read, "original", false);
    assert!(guard.escalation().is_some());
    guard.observe(&read, "changed externally", false);
    assert!(guard.escalation().is_none());
}

#[test]
fn intervening_checks_errors_and_other_reads_do_not_hide_a_loop() {
    let mut guard = InvestigationGuard::default();
    let read = call("read", json!({"path":"src/steering.rs"}));
    guard.observe(&read, "pub(crate) fn local_unsupported_reason", false);
    for attempt in 0..4 {
        guard.observe(
            &call("bash", json!({"command":"cargo check"})),
            "subagents.rs: compile error",
            true,
        );
        guard.observe(
            &call("bash", json!({"command":"git status"})),
            "unchanged",
            false,
        );
        guard.observe(
            &call("read", json!({"path":format!("other-{attempt}.rs")})),
            "other evidence",
            false,
        );
        assert!(
            guard
                .observe(&read, "pub(crate) fn local_unsupported_reason", false)
                .is_some()
        );
    }
    assert!(guard.escalation().is_some());
    assert!(guard.observe(&read, "changed externally", false).is_none());
    assert!(guard.escalation().is_none());
}

#[test]
fn equivalent_anchored_reads_share_evidence_but_new_ranges_and_snapshots_do_not() {
    let mut guard = InvestigationGuard::default();
    let original = call("read", json!({"path":"a.rs:1-2"}));
    let text = "[a.rs#AB12]\n1:one\n2:two\n[lines 1-2 of 3]\n";
    assert!(guard.observe(&original, text, false).is_none());
    for args in [
        json!({"path":"a.rs", "offset":1, "limit":2}),
        json!({"path":"a.rs:1+2"}),
        json!({"path":"./a.rs:1-2"}),
        json!({"path":"a.rs:1-2", "limit":50}),
    ] {
        assert!(guard.observe(&call("read", args), text, false).is_some());
    }
    assert!(guard.escalation().is_some());
    assert!(
        guard
            .observe(
                &call("read", json!({"path":"a.rs", "offset":1, "limit":2})),
                "[a.rs#AB12]\n1:one\n2:two\n",
                false
            )
            .is_some()
    );
    assert!(
        guard
            .observe(&original, "[a.rs#AB12]\n3:three\n[lines 3 of 3]\n", false)
            .is_none()
    );
    assert!(guard.escalation().is_none());
    assert!(
        guard
            .observe(
                &original,
                "[a.rs#CD34]\n1:changed\n2:two\n[lines 1-2 of 3]\n",
                false
            )
            .is_none()
    );
    assert!(
        guard
            .observe(
                &call("read", json!({"path":"b.rs:1-2"})),
                "[b.rs#AB12]\n1:one\n2:two\n[lines 1-2 of 3]\n",
                false
            )
            .is_none()
    );
}

#[test]
fn no_op_edits_and_todo_polling_do_not_erase_version_check_loops() {
    let mut guard = InvestigationGuard::default();
    let check = call("bash", json!({"command":"grep '^version' pyproject.toml"}));
    for attempt in 0..5 {
        assert_eq!(
            guard.observe(&check, "version = 0.3.31", false).is_some(),
            attempt > 0
        );
        guard.observe(&call("todo", json!({"op":"view"})), "unfinished", false);
        guard.observe(
            &call("edit", json!({})),
            "No changes: the edit leaves the file identical. Nothing was written.",
            false,
        );
        guard.observe(
            &call("write", json!({})),
            "change preview (+0 -0 lines)",
            false,
        );
        assert_eq!(guard.escalation().is_some(), attempt == 4);
    }
    guard.observe_output(
        &call("edit", json!({})),
        &crate::runtime::tool_output::ToolOutput::structured(json!({}))
            .with_changes(["changed.rs".into()]),
    );
    assert!(guard.escalation().is_none());
    assert!(guard.observe(&check, "version = 0.3.31", false).is_none());
}

#[test]
fn unchanged_read_gets_pointer_only_while_earlier_result_is_full() {
    let mut returned = ReturnedReads::default();
    let read = call("read", json!({"path":"src/lib.rs"}));
    let body = "1: fn a() {}\n".repeat(32);
    assert!(returned.pointer(&read, &body, false, |_| true).is_none());
    assert!(returned.pointer(&read, &body, false, |_| false).is_none());
    assert!(returned.pointer(&read, &body, false, |_| true).is_some());
    assert!(
        returned
            .pointer(&read, &"1: fn b() {}\n".repeat(32), false, |_| true)
            .is_none()
    );
}

fn rows(tag: &str, lines: std::ops::RangeInclusive<u32>) -> String {
    let mut text = format!("[src/lib.rs#{tag}]\n[Source raw SHA256:00]\n");
    for line in lines {
        text.push_str(&format!("{line}: code {line}\n"));
    }
    text
}

fn read_call(id: &str, path: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        ..call("read", json!({ "path": path }))
    }
}

#[test]
fn a_read_inside_lines_already_shown_gets_a_pointer_to_that_call() {
    let mut returned = ReturnedReads::default();
    let whole = read_call("whole", "src/lib.rs");
    assert!(
        returned
            .pointer(&whole, &rows("AAAA", 1..=100), false, |_| true)
            .is_none()
    );
    let part = read_call("part", "src/lib.rs:40-60");
    let pointer = returned
        .pointer(&part, &rows("AAAA", 40..=60), false, |_| true)
        .expect("contained read is answered by a pointer");
    assert!(is_unchanged_read(&pointer) && pointer.contains("whole"));
}

#[test]
fn a_read_is_sent_in_full_when_it_adds_lines_the_file_changed_or_the_earlier_result_is_gone() {
    let mut returned = ReturnedReads::default();
    let whole = read_call("whole", "src/lib.rs:1-100");
    returned.pointer(&whole, &rows("AAAA", 1..=100), false, |_| true);
    let send = |returned: &mut ReturnedReads, id, text: String, full: bool| {
        returned.pointer(&read_call(id, id), &text, false, |_| full)
    };
    // One line past the earlier result.
    assert!(send(&mut returned, "past", rows("AAAA", 90..=101), true).is_none());
    // Same lines but the file changed since (new tag).
    assert!(send(&mut returned, "edited", rows("BBBB", 40..=60), true).is_none());
    // The earlier result is no longer shown in full.
    assert!(send(&mut returned, "pruned", rows("AAAA", 40..=60), false).is_none());
    // A result with no source rows is never replaced.
    assert!(send(&mut returned, "raw", "plain text".into(), true).is_none());
}

#[test]
fn multi_path_reads_are_replaced_only_when_every_section_is_covered() {
    let mut returned = ReturnedReads::default();
    let first = read_call("first", "a");
    let both = format!(
        "{}[src/main.rs#CCCC]\n1: fn main() {{}}\n",
        rows("AAAA", 1..=50)
    );
    assert!(returned.pointer(&first, &both, false, |_| true).is_none());
    let again = format!(
        "{}[src/main.rs#CCCC]\n1: fn main() {{}}\n",
        rows("AAAA", 5..=9)
    );
    assert!(
        returned
            .pointer(&read_call("second", "b"), &again, false, |_| true)
            .is_some()
    );
    let extra = format!("{}[src/new.rs#DDDD]\n1: new\n", rows("AAAA", 5..=9));
    assert!(
        returned
            .pointer(&read_call("third", "c"), &extra, false, |_| true)
            .is_none()
    );
}

#[test]
fn adjacent_visible_reads_jointly_cover_a_later_range_without_hiding_gaps() {
    for (right_start, right_visible, covered) in
        [(11, true, true), (12, true, false), (11, false, false)]
    {
        let mut returned = ReturnedReads::default();
        returned.pointer(
            &read_call("left", "src/lib.rs:1-10"),
            &rows("AAAA", 1..=10),
            false,
            |_| true,
        );
        returned.pointer(
            &read_call("right", "src/lib.rs:11-20"),
            &rows("AAAA", right_start..=20),
            false,
            |_| true,
        );
        let pointer = returned.pointer(
            &read_call("combined", "src/lib.rs:5-15"),
            &rows("AAAA", 5..=15),
            false,
            |id| id == "left" || right_visible,
        );
        assert_eq!(pointer.is_some(), covered);
        if let Some(pointer) = pointer {
            assert!(pointer.contains("left") && pointer.contains("right"));
        }
    }
}

#[test]
fn visible_edit_and_discovery_rows_cover_rereads_but_not_unseen_or_stale_lines() {
    for name in ["edit", "write", "glob", "find", "grep"] {
        let mut returned = ReturnedReads::default();
        let source = ToolCall {
            id: "source-result".into(),
            ..call(name, json!({}))
        };
        let text = rows("AAAA", 5..=12);
        assert!(returned.pointer(&source, &text, false, |_| true).is_none());
        let pointer = returned.pointer(
            &read_call("again", "src/lib.rs:6-11"),
            &rows("AAAA", 6..=11),
            false,
            |_| true,
        );
        assert!(
            pointer.is_some_and(|text| text.contains("source-result")),
            "{name}"
        );
        for (tag, range, visible) in [
            ("AAAA", 4..=8, true),
            ("BBBB", 6..=7, true),
            ("AAAA", 6..=7, false),
        ] {
            assert!(
                returned
                    .pointer(
                        &read_call("fresh", "src/lib.rs"),
                        &rows(tag, range),
                        false,
                        |_| visible
                    )
                    .is_none(),
                "{name}"
            );
        }
    }
}

#[test]
fn errors_shell_output_and_truncated_rows_do_not_seed_read_reuse() {
    for (name, error, text) in [
        ("edit", true, rows("AAAA", 1..=2)),
        ("bash", false, rows("AAAA", 1..=2)),
        (
            "glob",
            false,
            "[src/lib.rs#AAAA]\n1:partial …[truncated]\n".into(),
        ),
    ] {
        let mut returned = ReturnedReads::default();
        returned.pointer(&call(name, json!({})), &text, error, |_| true);
        assert!(
            returned
                .pointer(
                    &read_call("fresh", "src/lib.rs"),
                    &rows("AAAA", 1..=1).replace("code 1", &"source".repeat(100)),
                    false,
                    |_| true
                )
                .is_none(),
            "{name}"
        );
    }
}

#[test]
fn source_reuse_pointer_is_smaller_and_does_not_replace_tiny_ranges() {
    let mut returned = ReturnedReads::default();
    returned.pointer(
        &call("edit", json!({})),
        &rows("AAAA", 1..=20),
        false,
        |_| true,
    );
    let full = rows("AAAA", 5..=15);
    let pointer = returned
        .pointer(&read_call("part", "src/lib.rs:5-15"), &full, false, |_| {
            true
        })
        .unwrap();
    assert!(pointer.len() < full.len());
    assert!(
        returned
            .pointer(
                &read_call("tiny", "src/lib.rs:1"),
                &rows("AAAA", 1..=1),
                false,
                |_| true
            )
            .is_none()
    );
}

#[test]
fn identical_reads_never_expand_tiny_or_equal_sized_results() {
    let read = read_call("first", "src/lib.rs");
    let expected = "[Unchanged read] Fresh read succeeded; same rows in still-visible tool call first. Reuse them.";
    for text in ["x".into(), rows("AAAA", 1..=1), "x".repeat(expected.len())] {
        let mut returned = ReturnedReads::default();
        for _ in 0..3 {
            assert!(returned.pointer(&read, &text, false, |_| true).is_none());
        }
    }
}

#[test]
fn identical_reads_use_the_compact_pointer_only_when_it_saves_bytes() {
    let read = read_call("first", "src/lib.rs");
    let mut returned = ReturnedReads::default();
    let text = rows("AAAA", 1..=20);
    assert!(returned.pointer(&read, &text, false, |_| true).is_none());
    let pointer = returned.pointer(&read, &text, false, |_| true).unwrap();
    assert!(pointer.len() < text.len());
    assert_eq!(
        pointer,
        "[Unchanged read] Fresh read succeeded; same rows in still-visible tool call first. Reuse them."
    );
    assert!(returned.pointer(&read, &text, false, |_| false).is_none());
}

fn native_fixture() -> (tempfile::TempDir, crate::tools::Workspace, ReturnedReads) {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("src")).unwrap();
    std::fs::write(
        root.path().join("src/lib.rs"),
        (1..=30).map(|n| format!("code {n}\n")).collect::<String>(),
    )
    .unwrap();
    let workspace = crate::tools::Workspace::new(root.path()).unwrap();
    (root, workspace, ReturnedReads::default())
}

fn remember_native(
    returned: &mut ReturnedReads,
    workspace: &crate::tools::Workspace,
    id: &str,
    path: &str,
) {
    let call = read_call(id, path);
    let output = crate::tools::execute(workspace, "read", &call.arguments, 10);
    assert!(!output.is_error, "{}", output.text);
    returned.pointer(&call, &output.text, false, |_| true);
}

#[test]
fn eval_only_covers_whole_visible_bytes_after_a_real_native_read() {
    let (root, workspace, _) = native_fixture();
    let path = "src/lib.rs";
    let content = std::fs::read_to_string(root.path().join(path)).unwrap();
    let eval = call("eval", json!({}));
    let read = read_call("second", "src/lib.rs:1-30");
    for (stdout, visible, covered) in [
        (content.clone(), true, true),
        (format!("{content}\n"), true, true),
        (content.clone(), false, false),
        ("only summary".into(), true, false),
    ] {
        let mut returned = ReturnedReads::default();
        let mut output = ToolOutput::structured(json!({"stdout":stdout}));
        output
            .execution
            .eval_reads
            .insert(path.into(), dial_core::sha256_hex(&content));
        assert!(returned.settle_output(&eval, &output, |_| true).is_none());
        assert!(returned.reusable(|_| true).is_empty());
        let native = crate::tools::execute(&workspace, "read", &read.arguments, 10);
        let pointer = returned.settle_output(&read, &native, |_| visible);
        assert_eq!(pointer.is_some(), covered, "{stdout:?} visible={visible}");
        if let Some(pointer) = pointer {
            assert!(is_unchanged_read(&pointer));
            assert!(pointer.contains(&eval.id));
            assert!(pointer.contains(native.text.lines().next().unwrap()));
        }
    }
}

#[test]
fn verified_shell_sections_reuse_only_visible_rows_of_the_same_revision() {
    let (root, workspace, mut returned) = native_fixture();
    let path = "src/lib.rs";
    let current = || std::fs::read_to_string(root.path().join(path)).unwrap();
    let shell = call("bash", json!({"command":"cat src/lib.rs"}));
    let render = || {
        crate::tools::code::diagnostics::printed_sources(
            &workspace,
            root.path(),
            "cat src/lib.rs",
            &current(),
            48_000,
            |_| true,
        )
        .unwrap()
    };
    remember_native(&mut returned, &workspace, "earlier", path);
    let text = render();
    let pointer = returned
        .printed_section(&shell, &text, |id| id == "earlier")
        .unwrap();
    assert!(pointer.contains("earlier"));
    assert!(returned.reusable(|id| id == shell.id).is_empty());
    std::fs::write(root.path().join(path), current().replace("code 2", "new 2")).unwrap();
    assert!(
        returned
            .printed_section(&shell, &render(), |_| true)
            .is_none()
    );
    assert!(!returned.reusable(|id| id == shell.id).is_empty());
}

#[test]
fn verified_shell_overlap_keeps_new_rows_without_promoting_citations() {
    let (root, workspace, mut returned) = native_fixture();
    let command = "cat src/lib.rs";
    let shell = call("bash", json!({"command":command}));
    remember_native(&mut returned, &workspace, "middle", "src/lib.rs:5-25");
    let text = crate::tools::code::diagnostics::printed_sources(
        &workspace,
        root.path(),
        command,
        &std::fs::read_to_string(root.path().join("src/lib.rs")).unwrap(),
        48_000,
        |_| true,
    )
    .unwrap();
    let view = returned
        .printed_section(&shell, &text, |id| id == "middle")
        .unwrap();
    assert!(view.contains("5-25") && view.contains("middle"));
    assert!(view.contains("4:code 4") && view.contains("26:code 26"));
    assert!(!view.contains("10:code 10"));
    assert!(view.len() + 128 < text.len());
    assert_eq!(view.lines().next(), text.lines().next());
    returned.retain_visible(|id| id == shell.id);
    let mut next = shell.clone();
    next.id = "next".into();
    let again = returned.printed_section(&next, &text, |_| true);
    assert!(again.as_deref().unwrap_or(&text).contains("10:code 10"));
}

#[test]
fn whole_reads_fold_verified_shell_rows_but_keep_new_rows_and_edit_witnesses() {
    let (root, workspace, mut returned) = native_fixture();
    let command = "sed -n 5,25p src/lib.rs";
    let shell = call("bash", json!({"command": command}));
    let printed: String = (5..=25).map(|n| format!("code {n}\n")).collect();
    let section = crate::tools::code::diagnostics::printed_sources(
        &workspace,
        root.path(),
        command,
        &printed,
        48_000,
        |_| true,
    )
    .unwrap();
    assert!(
        returned
            .printed_section(&shell, &section, |_| true)
            .is_none()
    );
    std::fs::write(root.path().join("other.txt"), "other contents\n").unwrap();
    for mut args in [
        json!({"path":"src/lib.rs"}),
        json!({"paths":["src/lib.rs", "other.txt"]}),
    ] {
        let store = crate::tools::Workspace::new(root.path()).unwrap();
        let read = |args: &serde_json::Value| crate::tools::execute(&store, "read", args, 10);
        let reuse = returned.reusable(|_| true);
        let view = reuse.execute(&store, &args, read);
        assert_eq!(
            store
                .native_read_selection(&json!({"path":"src/lib.rs:1-30"}))
                .unwrap()
                .witnessed_ranges,
            [(1, 30)]
        );
        let full = returned.reusable(|_| false).execute(&store, &args, read);
        assert!(!view.is_error && !full.is_error);
        assert!(view.text.contains("4:code 4") && view.text.contains("26:code 26"));
        assert!(
            view.text.contains("5-25") && view.text.contains(&shell.id),
            "{}",
            view.text
        );
        assert!(full.text.contains("10:code 10") && !view.text.contains("10:code 10"));
        eprintln!(
            "native bytes: full={} overlap={}",
            full.text.len(),
            view.text.len()
        );
        assert!(view.text.len() + 128 < full.text.len());
        if args["paths"].is_array() {
            assert!(view.text.contains("1:other contents"));
        }
        assert_eq!(
            view.data.unwrap()["read_reuse"]["covered"][0]["range"],
            json!([5, 25])
        );
        args["fresh"] = json!(true);
        assert_eq!(reuse.execute(&store, &args, read).text, full.text);
    }
}

#[test]
fn native_coverage_reuses_complete_ranges_and_executes_only_missing_gaps() {
    let (root, workspace, mut returned) = native_fixture();
    // Realistically sized rows: a pointer only replaces rows it is actually smaller than.
    std::fs::write(
        root.path().join("src/lib.rs"),
        (1..=30)
            .map(|n| format!("code {n} {}\n", "x".repeat(40)))
            .collect::<String>(),
    )
    .unwrap();
    remember_native(&mut returned, &workspace, "left", "src/lib.rs:1-10");
    remember_native(&mut returned, &workspace, "right", "src/lib.rs:21-30");
    let reuse = returned.reusable(|_| true);
    let mut invoked = Vec::new();
    let full = reuse.execute(&workspace, &json!({"path":"src/lib.rs:2-8"}), |_| {
        panic!("fully covered range must not execute a native read")
    });
    assert!(is_unchanged_read(&full.text));
    assert_eq!(
        full.data.as_ref().unwrap()["read_reuse"]["fully_reused"],
        true
    );
    let partial = reuse.execute(&workspace, &json!({"path":"src/lib.rs:5-25"}), |args| {
        invoked.push(args.clone());
        crate::tools::execute(&workspace, "read", args, 10)
    });
    assert!(!partial.is_error, "{}", partial.text);
    assert_eq!(invoked, [json!({"path":"src/lib.rs:11-20"})]);
    let coverage = &partial.data.as_ref().unwrap()["read_reuse"];
    assert_eq!(coverage["executed_ranges"], json!([[11, 20]]));
    assert_eq!(
        coverage["covered"],
        json!([
            {"range":[5,10],"call_id":"left"}, {"range":[21,25],"call_id":"right"}
        ])
    );
    assert_eq!(
        partial.data.as_ref().unwrap()["read_coverage"]["shown_ranges"],
        json!([[11, 20]])
    );
    assert!(partial.text.contains("11:code 11") && !partial.text.contains("5:code 5"));
}

#[test]
fn native_coverage_reads_tiny_rows_instead_of_a_larger_pointer() {
    let (_root, workspace, mut returned) = native_fixture();
    remember_native(&mut returned, &workspace, "left", "src/lib.rs:1-10");
    let reuse = returned.reusable(|_| true);
    let mut invoked = Vec::new();
    let output = reuse.execute(&workspace, &json!({"path":"src/lib.rs:2-3"}), |args| {
        invoked.push(args.clone());
        crate::tools::execute(&workspace, "read", args, 10)
    });
    assert_eq!(invoked, [json!({"path":"src/lib.rs:2-3"})]);
    assert!(output.text.contains("2:code 2"), "{}", output.text);
    assert!(!is_unchanged_read(&output.text));
}

#[test]
fn native_coverage_invalidates_on_edits_missing_context_and_unsupported_representations() {
    let (root, workspace, mut returned) = native_fixture();
    remember_native(&mut returned, &workspace, "original", "src/lib.rs:1-30");
    let args = json!({"path":"src/lib.rs:1-10"});
    let mut calls = 0;
    returned
        .reusable(|_| false)
        .execute(&workspace, &args, |effective| {
            calls += 1;
            assert_eq!(effective, &args);
            crate::tools::execute(&workspace, "read", effective, 10)
        });
    assert_eq!(calls, 1, "pruned evidence must execute again");
    let reuse = returned.reusable(|_| true);
    for args in [
        json!({"path":"src/lib.rs:raw:1-10"}),
        json!({"paths":["src/lib.rs:raw:1-10"]}),
        json!({"path":"src/lib.rs:outline"}),
    ] {
        let mut calls = 0;
        reuse.execute(&workspace, &args, |effective| {
            calls += 1;
            assert_eq!(effective, &args);
            crate::runtime::tool_output::ToolOutput::ok("normal representation".into())
        });
        assert_eq!(calls, 1);
    }
    std::fs::write(root.path().join("src/lib.rs"), "changed\n").unwrap();
    let output = reuse.execute(&workspace, &args, |effective| {
        calls += 1;
        assert_eq!(effective, &args);
        crate::tools::execute(&workspace, "read", effective, 10)
    });
    assert_eq!(calls, 2, "changed source must execute the requested read");
    assert!(output.text.contains("changed"));
    std::fs::remove_file(root.path().join("src/lib.rs")).unwrap();
    let output = reuse.execute(&workspace, &args, |effective| {
        crate::tools::execute(&workspace, "read", effective, 10)
    });
    assert!(
        output.is_error,
        "disappearance must not return stale evidence"
    );
}

#[test]
fn native_coverage_does_not_cover_clipped_rows_and_reconciles_a_racing_edit() {
    let (root, workspace, mut returned) = native_fixture();
    let call = read_call("clipped", "src/lib.rs:1-10");
    let output = crate::tools::execute(&workspace, "read", &call.arguments, 10);
    let clipped = output
        .text
        .replace("5:code 5", "5:code 5 …[line truncated]");
    returned.pointer(&call, &clipped, false, |_| true);
    let reuse = returned.reusable(|_| true);
    let mut invoked = Vec::new();
    let output = reuse.execute(&workspace, &json!({"path":"src/lib.rs:1-10"}), |args| {
        invoked.push(args.clone());
        crate::tools::execute(&workspace, "read", args, 10)
    });
    assert_eq!(invoked, [json!({"path":"src/lib.rs:5-5"})]);
    assert_eq!(
        output.data.as_ref().unwrap()["read_reuse"]["executed_ranges"],
        json!([[5, 5]])
    );
    let revision = workspace
        .native_read_selection(&json!({"path":"src/lib.rs:1-20"}))
        .unwrap()
        .revision;
    let original = json!({"path":"src/lib.rs:1-20"});
    let mut invoked = Vec::new();
    let output = reuse.execute(&workspace, &original, |args| {
        if invoked.is_empty() {
            let new_source = (1..=30)
                .map(|n| {
                    if n == 12 {
                        format!("[Source raw SHA256:{revision}]\n")
                    } else {
                        format!("new version {n}\n")
                    }
                })
                .collect::<String>();
            std::fs::write(root.path().join("src/lib.rs"), new_source).unwrap();
        }
        invoked.push(args.clone());
        crate::tools::execute(&workspace, "read", args, 10)
    });
    assert_eq!(invoked.len(), 2);
    assert_eq!(invoked[1], original);
    assert!(output.text.contains("new version"));
    let data = output.data.unwrap();
    assert!(
        data.get("read_reuse").is_none(),
        "a new version must not carry old coverage"
    );
    assert_ne!(data["read_coverage"]["source_sha256"], revision);
}

#[test]
fn read_structural_context_is_not_replaced_by_a_reuse_pointer() {
    let (root, workspace, mut returned) = native_fixture();
    let body = "    run(); // ".to_owned() + &"long comment ".repeat(30);
    std::fs::write(
        root.path().join("src/lib.rs"),
        format!("fn outer() {{\n{body}\n}}\n"),
    )
    .unwrap();
    remember_native(&mut returned, &workspace, "initial", "src/lib.rs:2-2");
    let request = json!({"path":"src/lib.rs:2-2","structural_context":true});
    let mut reads = Vec::new();
    let output = returned
        .reusable(|_| true)
        .execute(&workspace, &request, |args| {
            reads.push(args.clone());
            crate::tools::execute(&workspace, "read", args, 10)
        });
    assert_eq!(reads.as_slice(), std::slice::from_ref(&request));
    assert!(output.text.contains("signature starts: fn outer()"));
    let context_call = call("read", request);
    assert!(
        returned
            .pointer(&context_call, &output.text, false, |_| true)
            .is_none()
    );
    assert!(output.data.unwrap().get("read_reuse").is_none());
}

#[test]
fn native_coverage_does_not_promote_pointer_only_results() {
    let (_root, workspace, mut returned) = native_fixture();
    remember_native(&mut returned, &workspace, "original", "src/lib.rs:1-30");
    let call = read_call("pointer", "src/lib.rs:1-20");
    let output = crate::tools::execute(&workspace, "read", &call.arguments, 10);
    assert!(
        returned
            .pointer(&call, &output.text, false, |_| true)
            .is_some()
    );
    let mut invoked = 0;
    returned
        .reusable(|id| id != "original")
        .execute(&workspace, &call.arguments, |args| {
            invoked += 1;
            crate::tools::execute(&workspace, "read", args, 10)
        });
    assert_eq!(
        invoked, 1,
        "a pointer cannot stand in for pruned source rows"
    );
}

#[test]
fn native_coverage_refreshes_missing_edit_witnesses() {
    let (root, workspace, mut returned) = native_fixture();
    remember_native(&mut returned, &workspace, "original", "src/lib.rs:1-30");
    let fresh_store = crate::tools::Workspace::new(root.path()).unwrap();
    let args = json!({"path":"src/lib.rs:1-10"});
    let mut invoked = 0;
    returned
        .reusable(|_| true)
        .execute(&fresh_store, &args, |effective| {
            invoked += 1;
            assert_eq!(effective, &args);
            crate::tools::execute(&fresh_store, "read", effective, 10)
        });
    assert_eq!(invoked, 1, "read must restore a dropped edit witness");
}

#[cfg(unix)]
#[test]
fn native_coverage_rejects_notebook_aliases_after_resolution() {
    let (root, workspace, mut returned) = native_fixture();
    let notebook = json!({"cells":[{"id":"example-cell","cell_type":"code","metadata":{},"execution_count":null,"outputs":[],"source":(1..=20).map(|n|format!("value_{n} = {n}\n")).collect::<Vec<_>>()}],"metadata":{},"nbformat":4,"nbformat_minor":5});
    std::fs::write(root.path().join("book.ipynb"), notebook.to_string()).unwrap();
    std::os::unix::fs::symlink("book.ipynb", root.path().join("alias.txt")).unwrap();
    remember_native(&mut returned, &workspace, "first", "alias.txt:1");
    let args = json!({"path":"alias.txt:1-20"});
    let mut invoked = 0;
    returned
        .reusable(|_| true)
        .execute(&workspace, &args, |effective| {
            invoked += 1;
            assert_eq!(effective, &args);
            crate::tools::execute(&workspace, "read", effective, 10)
        });
    assert_eq!(
        invoked, 1,
        "notebook projection must not use raw-file line counts"
    );
}

#[test]
fn a_changed_file_reads_only_its_changed_lines_unless_fresh() {
    let (root, workspace, mut returned) = native_fixture();
    let before: String = (1..=30)
        .map(|n| format!("code {n} {}\n", "x".repeat(40)))
        .collect();
    std::fs::write(root.path().join("src/lib.rs"), &before).unwrap();
    remember_native(&mut returned, &workspace, "first", "src/lib.rs:1-30");
    std::fs::write(
        root.path().join("src/lib.rs"),
        before.replace("code 12 ", "changed 12 "),
    )
    .unwrap();
    let reuse = returned.reusable(|_| true);
    let mut invoked = Vec::new();
    let output = reuse.execute(&workspace, &json!({"path":"src/lib.rs:1-30"}), |args| {
        invoked.push(args.clone());
        crate::tools::execute(&workspace, "read", args, 10)
    });
    assert!(!output.is_error, "{}", output.text);
    assert_eq!(invoked, [json!({"path":"src/lib.rs:12-12"})]);
    assert!(output.text.contains("12:changed 12"), "{}", output.text);
    assert!(!output.text.contains("11:code 11"), "{}", output.text);
    assert!(output.text.contains("[Read delta]"), "{}", output.text);
    let data = &output.data.as_ref().unwrap()["read_reuse"];
    assert_eq!(data["delta"], true);
    assert_eq!(data["executed_ranges"], json!([[12, 12]]));
    // `fresh: true` resends every row.
    let fresh = json!({"path":"src/lib.rs:1-30","fresh":true});
    let mut calls = 0;
    let full = reuse.execute(&workspace, &fresh, |args| {
        calls += 1;
        crate::tools::execute(&workspace, "read", args, 10)
    });
    assert_eq!(calls, 1);
    assert!(full.text.contains("11:code 11"), "{}", full.text);
    let data = full.data.unwrap();
    assert!(data.get("read_reuse").is_none());
    assert_eq!(data["read_coverage"]["shown_ranges"], json!([[1, 30]]));
}

fn anchored(header: &str, rows: std::ops::RangeInclusive<u32>) -> String {
    let mut text = format!("[{header}]\n[Source raw SHA256:{}]\n", "a".repeat(64));
    for n in rows {
        text.push_str(&format!("{n}:line {n}\n"));
    }
    text
}

fn rust_only(path: &str) -> bool {
    path.ends_with(".rs")
}

#[test]
fn a_large_read_of_a_parseable_file_suggests_outline_or_symbol_first() {
    let read = call("read", json!({"path":"src/big.rs:1-400"}));
    let hint = large_read_hint(&read, &anchored("src/big.rs#1A2B", 1..=400), rust_only).unwrap();
    assert!(hint.starts_with("[hint] "), "{hint}");
    assert!(!hint.contains('\n'), "{hint}");
    assert!(hint.contains("400 lines of src/big.rs"), "{hint}");
    assert!(hint.contains("`src/big.rs:outline`"), "{hint}");
    // Several ranges of one section count together; the threshold is inclusive.
    let mut split = anchored("src/big.rs#1A2B", 1..=150);
    split.push_str("…\n");
    for n in 500..=649 {
        split.push_str(&format!("{n}:line\n"));
    }
    let read = call("read", json!({"path":"src/big.rs:1-150,500-649"}));
    assert!(large_read_hint(&read, &split, rust_only).is_some());
}

#[test]
fn small_reads_unparseable_files_and_declaration_reads_get_no_hint() {
    let read = call("read", json!({"path":"src/small.rs:1-299"}));
    assert!(large_read_hint(&read, &anchored("src/small.rs#1A2B", 1..=299), rust_only).is_none());
    let notes = call("read", json!({"path":"NOTES.md"}));
    assert!(large_read_hint(&notes, &anchored("NOTES.md#1A2B", 1..=900), rust_only).is_none());
    for path in ["src/big.rs:sym=run", "src/big.rs:outline=run"] {
        let read = call("read", json!({ "path": path }));
        assert!(
            large_read_hint(&read, &anchored("src/big.rs#1A2B", 1..=900), rust_only).is_none(),
            "{path}"
        );
    }
    let batch = call("read", json!({"paths":["a.rs:sym=x","src/big.rs"]}));
    assert!(large_read_hint(&batch, &anchored("src/big.rs#1A2B", 1..=900), rust_only).is_none());
}

#[test]
fn a_batch_names_the_large_file_and_a_hinted_result_still_parses_as_rows() {
    let batch = call("read", json!({"paths":["src/a.rs","src/big.rs"]}));
    let text = anchored("src/a.rs#0001", 1..=20) + &anchored("src/big.rs#0002", 1..=350);
    let hint = large_read_hint(&batch, &text, rust_only).unwrap();
    assert!(hint.contains("350 lines of src/big.rs"), "{hint}");
    let hinted = format!("{text}\n{hint}");
    assert_eq!(shown_runs(&hinted), shown_runs(&text));
}

#[test]
fn batched_paths_reads_reuse_narrow_and_delta_per_target() {
    let (root, workspace, mut returned) = native_fixture();
    let second: String = (1..=30)
        .map(|n| format!("second {n} {}\n", "y".repeat(40)))
        .collect();
    let third: String = (1..=20)
        .map(|n| format!("third {n} {}\n", "z".repeat(40)))
        .collect();
    std::fs::write(root.path().join("src/two.rs"), &second).unwrap();
    std::fs::write(root.path().join("src/three.rs"), &third).unwrap();

    remember_native(&mut returned, &workspace, "r1", "src/lib.rs:1-30");
    remember_native(&mut returned, &workspace, "r2", "src/two.rs:1-15");

    let reuse = returned.reusable(|_| true);

    // 1. All targets already covered -> pointer with zero native reads.
    let mut invoked = Vec::new();
    let all_covered = reuse.execute(
        &workspace,
        &json!({"paths": ["src/lib.rs:1-20", "src/two.rs:1-15"]}),
        |args| {
            invoked.push(args.clone());
            crate::tools::execute(&workspace, "read", args, 10)
        },
    );
    assert!(!all_covered.is_error, "{}", all_covered.text);
    assert!(
        invoked.is_empty(),
        "all-covered batch should not invoke native read"
    );
    assert!(is_unchanged_read(&all_covered.text), "{}", all_covered.text);
    assert_eq!(
        all_covered.data.as_ref().unwrap()["read_reuse"]["fully_reused"],
        true
    );

    // 2. Mixed batch: lib.rs fully covered, two.rs narrowed to 16-30, three.rs passthrough.
    let mut invoked = Vec::new();
    let mixed = reuse.execute(
        &workspace,
        &json!({"paths": ["src/lib.rs:1-20", "src/two.rs:1-30", "src/three.rs:1-10"]}),
        |args| {
            invoked.push(args.clone());
            crate::tools::execute(&workspace, "read", args, 10)
        },
    );
    assert!(!mixed.is_error, "{}", mixed.text);
    assert_eq!(
        invoked,
        [json!({"paths": ["src/two.rs:16-30", "src/three.rs:1-10"]})]
    );
    assert!(mixed.text.contains("16:second 16"), "{}", mixed.text);
    assert!(!mixed.text.contains("15:second 15"), "{}", mixed.text);
    assert!(mixed.text.contains("1:third 1"), "{}", mixed.text);
    assert!(mixed.text.contains("[Read reuse]"), "{}", mixed.text);
    assert_eq!(
        mixed.data.as_ref().unwrap()["read_reuse"]["fully_reused"],
        false
    );
    assert_eq!(mixed.data.as_ref().unwrap()["read"], 2);

    // 3. Changed file inside a batched `paths` read gets delta narrowing.
    std::fs::write(
        root.path().join("src/two.rs"),
        second.replace("second 8 ", "edited 8 "),
    )
    .unwrap();
    let mut invoked = Vec::new();
    let delta = reuse.execute(
        &workspace,
        &json!({"paths": ["src/lib.rs:1-20", "src/two.rs:1-15"]}),
        |args| {
            invoked.push(args.clone());
            crate::tools::execute(&workspace, "read", args, 10)
        },
    );
    assert!(!delta.is_error, "{}", delta.text);
    assert_eq!(invoked, [json!({"paths": ["src/two.rs:8-8"]})]);
    assert!(delta.text.contains("8:edited 8"), "{}", delta.text);
    assert!(delta.text.contains("[Read delta]"), "{}", delta.text);
    assert_eq!(delta.data.as_ref().unwrap()["read_reuse"]["delta"], true);

    // 4. `fresh: true` bypasses batch reuse completely.
    let fresh_args = json!({"paths": ["src/lib.rs:1-20", "src/two.rs:1-15"], "fresh": true});
    let mut invoked = Vec::new();
    let fresh = reuse.execute(&workspace, &fresh_args, |args| {
        invoked.push(args.clone());
        crate::tools::execute(&workspace, "read", args, 10)
    });
    assert_eq!(invoked, [fresh_args]);
    assert!(
        fresh
            .data
            .as_ref()
            .and_then(|d| d.get("read_reuse"))
            .is_none()
    );
}

#[test]
fn batched_paths_reconciles_racing_edit_on_narrowed_target() {
    let (root, workspace, mut returned) = native_fixture();
    let second: String = (1..=30).map(|n| format!("second {n}\n")).collect();
    std::fs::write(root.path().join("src/two.rs"), &second).unwrap();
    remember_native(&mut returned, &workspace, "r1", "src/lib.rs:1-10");
    remember_native(&mut returned, &workspace, "r2", "src/two.rs:1-10");

    let reuse = returned.reusable(|_| true);
    let original = json!({"paths": ["src/lib.rs:1-20", "src/two.rs:1-20"]});
    let mut invoked = Vec::new();
    let output = reuse.execute(&workspace, &original, |args| {
        if invoked.is_empty() {
            std::fs::write(
                root.path().join("src/two.rs"),
                (1..=30).map(|n| format!("raced {n}\n")).collect::<String>(),
            )
            .unwrap();
        }
        invoked.push(args.clone());
        crate::tools::execute(&workspace, "read", args, 10)
    });
    assert_eq!(invoked.len(), 2);
    assert_eq!(invoked[1], original);
    assert!(output.text.contains("raced 1"), "{}", output.text);
    assert!(
        output
            .data
            .as_ref()
            .and_then(|d| d.get("read_reuse"))
            .is_none()
    );
}

#[test]
fn find_progress_follows_shown_evidence_and_complete_scopes_not_wording() {
    let find = |query: &str, scope: &str, complete: bool, shown: serde_json::Value| {
        let data = json!({"find": {
            "mode": "lexical",
            "scope": scope,
            "complete": complete,
            "capped": !complete,
            "shown": shown,
        }});
        let call = call("find", json!({"query": query, "path": scope}));
        progress_keys(&call, "rendered rows", Some(&data))
    };
    let row = |sha: &str| json!([{"path": "src/a.rs", "start": 1, "end": 3, "source_sha256": sha}]);
    let mut seen = std::collections::BTreeSet::new();
    let mut fresh = |keys: Vec<u64>| {
        keys.into_iter()
            .fold(false, |new, key| seen.insert(key) | new)
    };
    let table = [
        (
            "first complete search shows a span",
            find("reconnect", "src", true, row("aa")),
            true,
        ),
        (
            "same span under other wording",
            find("reconnect_network", "src", true, row("aa")),
            false,
        ),
        (
            "same scope with no rows",
            find("retry", "src", true, json!([])),
            false,
        ),
        (
            "new complete scope",
            find("retry", "tests", true, json!([])),
            true,
        ),
        (
            "changed source revision of the same span",
            find("reconnect", "src", true, row("bb")),
            true,
        ),
        (
            "capped rows already seen",
            find("reconnect", "src", false, row("bb")),
            false,
        ),
        (
            "capped new scope with no rows",
            find("retry", "newscope", false, json!([])),
            false,
        ),
    ];
    for (case, keys, expected) in table {
        assert_eq!(fresh(keys), expected, "{case}");
    }
    // Capped empty results expose neither a row nor a complete scope: they are not progress,
    // whatever their wording, and a capped result never claims its scope.
    for query in ["missing", "other wording"] {
        assert!(
            find(query, "newscope", false, json!([])).is_empty(),
            "{query}"
        );
    }
    // Other tools keep their whole-call identity even when they carry the same data.
    let grep = call("grep", json!({"pattern": "reconnect", "path": "src"}));
    assert_eq!(
        progress_keys(
            &grep,
            "rendered rows",
            Some(&json!({"find": {"complete": true, "shown": [], "scope": "src"}}))
        ),
        vec![observation_key(&grep, "rendered rows")]
    );
}

#[test]
fn same_short_tag_does_not_hide_a_different_revision_or_path() {
    let mut returned = ReturnedReads::default();
    let text = anchored("a.rs#AB12", 1..=50);
    returned.pointer(&read_call("first", "a.rs"), &text, false, |_| true);
    for (path, changed) in [
        ("a.rs", text.replace(&"a".repeat(64), &"b".repeat(64))),
        ("b.rs", text.replace("a.rs", "b.rs")),
    ] {
        assert!(
            returned
                .pointer(&read_call("next", path), &changed, false, |_| true)
                .is_none()
        );
    }
}

#[test]
fn matching_shell_output_does_not_replace_checks_or_partial_captures() {
    let mut guard = InvestigationGuard::default();
    let mut output = ToolOutput::structured(json!({"result":"ok"}));
    for args in [
        json!({"command":"cargo test"}),
        json!({"command":"custom", "check":true}),
    ] {
        for _ in 0..2 {
            assert!(
                guard
                    .observe_output(&call("bash", args.clone()), &output)
                    .is_none()
            );
        }
    }
    output.execution.output = Some(crate::runtime::execution::OutputIntegrity {
        presentation: Completeness::Partial,
        ..Default::default()
    });
    for _ in 0..2 {
        assert!(
            guard
                .observe_output(&call("bash", json!({"command":"cat file"})), &output)
                .is_none()
        );
    }
}
