use super::*;
use serde_json::json;

fn read(id: &str, path: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: "read".into(),
        arguments: json!({ "path": path }),
        malformed_arguments: false,
    }
}

fn output(text: &str) -> ToolOutput {
    ToolOutput {
        text: text.into(),
        is_error: false,
        data: None,
        execution: Default::default(),
    }
}

#[test]
fn an_identical_reread_after_an_unrelated_edit_gets_a_pointer_without_altering_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    std::fs::write(dir.path().join("a.txt"), "alpha\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "beta\n").unwrap();
    let mut engine = Engine::default();
    let mut first = output(&"alpha body ".repeat(32));
    assert!(
        engine
            .settle(
                &workspace,
                &read("first", "a.txt"),
                &mut first,
                Default::default(),
                |_| true
            )
            .0
            .is_none()
    );
    // An edit to another file clears the observation memory; the first read stays shown.
    let mut edit = output("edited");
    edit.execution.changed_paths = vec!["b.txt".into()];
    let edit_call = ToolCall {
        id: "edit".into(),
        name: "write".into(),
        arguments: json!({ "path": "b.txt" }),
        malformed_arguments: false,
    };
    engine.settle(
        &workspace,
        &edit_call,
        &mut edit,
        Default::default(),
        |_| true,
    );
    let mut again = output(&"alpha body ".repeat(32));
    let (duplicate, _, _) = engine.settle(
        &workspace,
        &read("second", "a.txt"),
        &mut again,
        Default::default(),
        |_| true,
    );
    let pointer = duplicate.expect("an identical re-read is answered with a pointer");
    assert!(investigation::is_unchanged_read(&pointer));
    // The output keeps the real result, so its artifact and evidence describe what was returned.
    assert_eq!(again.text, "alpha body ".repeat(32));
}

#[test]
fn compaction_releases_withheld_repeats_so_the_same_read_runs_in_full() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    std::fs::write(dir.path().join("a.txt"), "alpha\n").unwrap();
    let mut engine = Engine::default();
    let mut first = output(&"alpha body ".repeat(32));
    engine.settle(
        &workspace,
        &read("first", "a.txt"),
        &mut first,
        Default::default(),
        |_| true,
    );
    let mut repeat = output(&"alpha body ".repeat(32));
    let (withheld, _, _) = engine.settle(
        &workspace,
        &read("second", "a.txt"),
        &mut repeat,
        Default::default(),
        |_| true,
    );
    assert!(withheld.is_some_and(|advice| advice.contains("Reuse")));
    assert!(
        engine
            .rejection_at(&workspace, &read("third", "a.txt"))
            .is_some()
    );

    // Compaction removed the earlier result: nothing may withhold or cite it any more.
    engine.evidence_compacted();
    assert!(
        engine
            .rejection_at(&workspace, &read("third", "a.txt"))
            .is_none()
    );
    let mut fresh = output(&"alpha body ".repeat(32));
    let (duplicate, repeat_advice, stop) = engine.settle(
        &workspace,
        &read("third", "a.txt"),
        &mut fresh,
        Default::default(),
        |_| false,
    );
    assert!(duplicate.is_none() && repeat_advice.is_none() && stop.is_none());
    assert_eq!(fresh.text, "alpha body ".repeat(32));
}

#[test]
fn repeated_reads_prefer_the_short_pointer_and_keep_recovery_enforcement() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    std::fs::write(dir.path().join("a.txt"), "alpha\n").unwrap();
    let mut engine = Engine::default();
    for (id, duplicate) in [("first", false), ("second", true)] {
        let mut result = output(&"alpha body ".repeat(32));
        let (pointer, _, _) = engine.settle(
            &workspace,
            &read(id, "a.txt"),
            &mut result,
            Default::default(),
            |_| true,
        );
        assert_eq!(
            pointer
                .as_deref()
                .is_some_and(investigation::is_unchanged_read),
            duplicate
        );
        assert_eq!(result.text, "alpha body ".repeat(32));
    }
    assert!(
        engine
            .rejection_at(&workspace, &read("third", "a.txt"))
            .is_some()
    );
}

#[test]
fn visible_edit_rows_replace_only_the_matching_fresh_read_and_preserve_raw_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let mut engine = Engine::default();
    let source = format!(
        "[a.rs#AB12]\n[Source raw SHA256:00]\n1:{}\n",
        "fresh source ".repeat(50)
    );
    let edit = ToolCall {
        id: "edit-result".into(),
        name: "edit".into(),
        arguments: json!({}),
        malformed_arguments: false,
    };
    let mut edited = output(&source);
    edited.execution.changed_paths = vec!["a.rs".into()];
    engine.settle(&workspace, &edit, &mut edited, Default::default(), |_| true);
    let mut reread = output(&source);
    let (pointer, _, _) = engine.settle(
        &workspace,
        &read("reread", "a.rs"),
        &mut reread,
        Default::default(),
        |id| id == "edit-result",
    );
    let pointer = pointer.expect("the successful fresh read reuses visible edit rows");
    assert!(investigation::is_unchanged_read(&pointer) && pointer.contains("edit-result"));
    assert!(pointer.len() < source.len());
    assert_eq!(reread.text, source);

    engine.evidence_compacted();
    let mut fresh = output(&source);
    let (pointer, _, _) = engine.settle(
        &workspace,
        &read("after-compact", "a.rs"),
        &mut fresh,
        Default::default(),
        |_| false,
    );
    assert!(pointer.is_none());
    assert_eq!(fresh.text, source);
}

#[test]
fn tiny_duplicate_reads_keep_the_source_without_resetting_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    std::fs::write(dir.path().join("a.txt"), "alpha\n").unwrap();
    let mut engine = Engine::default();
    for id in ["first", "second"] {
        let mut result = output("alpha body");
        let (replacement, _, _) = engine.settle(
            &workspace,
            &read(id, "a.txt"),
            &mut result,
            Default::default(),
            |_| true,
        );
        assert!(
            replacement.is_none(),
            "short source must not become longer coaching"
        );
        assert_eq!(result.text, "alpha body");
        let progress = engine.take_round_progress();
        assert_eq!(
            progress,
            if id == "first" {
                RoundProgress::Productive
            } else {
                RoundProgress::Stalled
            }
        );
    }
    assert!(
        engine
            .rejection_at(&workspace, &read("third", "a.txt"))
            .is_some()
    );
}

#[test]
fn pointer_projection_keeps_shorter_handle_source_without_resetting_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let mut engine = Engine::default();
    let path = format!("{}a.txt", "deep/".repeat(30));
    let source = format!("[{path}#AB12]\n1:x\n");
    let projected = crate::agent::window::file_handles::model_result(
        &workspace,
        &read("first", &path),
        &source,
    );
    assert!(projected.len() < 32);
    for id in ["first", "second"] {
        let mut result = output(&source);
        let (replacement, _, _) = engine.settle(
            &workspace,
            &read(id, &path),
            &mut result,
            Default::default(),
            |_| true,
        );
        assert!(
            replacement.is_none(),
            "pointer must not expand compact source"
        );
        assert_eq!(result.text, source);
        if id == "second" {
            assert_eq!(engine.take_round_progress(), RoundProgress::Stalled);
        } else {
            engine.take_round_progress();
        }
    }
    assert!(
        engine
            .rejection_at(&workspace, &read("third", &path))
            .is_some()
    );
}

#[test]
fn compaction_retains_read_reuse_for_visible_tail_and_drops_summarized_entries() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    std::fs::write(
        dir.path().join("old.rs"),
        (1..=30)
            .map(|n| format!("old line {n} {}\n", "x".repeat(30)))
            .collect::<String>(),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("kept.rs"),
        (1..=30)
            .map(|n| format!("kept line {n} {}\n", "y".repeat(30)))
            .collect::<String>(),
    )
    .unwrap();
    let mut engine = Engine::default();
    for (id, path) in [
        ("summarized-read", "old.rs:1-30"),
        ("retained-read", "kept.rs:1-30"),
    ] {
        let call = read(id, path);
        let mut res = crate::tools::execute(&workspace, "read", &call.arguments, 10);
        engine.settle(&workspace, &call, &mut res, Default::default(), |_| true);
    }

    // Soft compaction summarized `summarized-read` and kept `retained-read` verbatim.
    engine.evidence_compacted_retaining(|id| id == "retained-read");

    // The summarized read must run fresh and return full content.
    let reuse = engine.reusable_reads(|id| id == "retained-read");
    let mut old_calls = 0;
    let old_out = reuse.execute(&workspace, &json!({"path": "old.rs:1-20"}), |args| {
        old_calls += 1;
        crate::tools::execute(&workspace, "read", args, 10)
    });
    assert_eq!(old_calls, 1);
    assert!(old_out.text.contains("1:old line 1"));

    // The retained-tail read stays reusable without executing a native read.
    let mut kept_calls = 0;
    let kept_out = reuse.execute(&workspace, &json!({"path": "kept.rs:1-20"}), |args| {
        kept_calls += 1;
        crate::tools::execute(&workspace, "read", args, 10)
    });
    assert_eq!(kept_calls, 0);
    assert!(investigation::is_unchanged_read(&kept_out.text));
    assert!(kept_out.text.contains("retained-read"));

    // Duplicate pointer checks also respect retained vs summarized visibility.
    let mut kept_again =
        crate::tools::execute(&workspace, "read", &json!({"path": "kept.rs:1-30"}), 10);
    let (pointer, _, _) = engine.settle(
        &workspace,
        &read("kept-2", "kept.rs:1-30"),
        &mut kept_again,
        Default::default(),
        |id| id == "retained-read",
    );
    assert!(
        pointer
            .as_deref()
            .is_some_and(investigation::is_unchanged_read)
    );
}

fn bash(id: &str, command: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: "bash".into(),
        arguments: json!({ "command": command }),
        malformed_arguments: false,
    }
}

fn shell_round(engine: &mut Engine, workspace: &Workspace, round: u32) -> bool {
    let mut out = output(&format!("offset {round}: bytes {}", round * 7919));
    engine.settle(
        workspace,
        &bash(
            &format!("inspect-{round}"),
            &format!("od -A d -j {round} image.dat"),
        ),
        &mut out,
        Default::default(),
        |_| true,
    );
    let progress = engine.take_round_progress();
    matches!(
        engine.record_progress(progress),
        super::super::turn::progress::Rung::Stop(_)
    )
}

#[test]
fn read_only_shell_investigation_with_new_output_is_evidence_until_an_edit() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let mut engine = Engine::default();
    engine.set_evidence_stall_limit(4);
    // A forensic investigation run entirely in the shell learns something new every round.
    for round in 0..12 {
        assert!(
            !shell_round(&mut engine, &workspace, round),
            "round {round} of new read-only shell output was treated as a stall"
        );
    }
    // After an edit, new shell output may only be the edited program's output: it no longer
    // repays the evidence debt, so an edit-and-rerun loop still stops.
    let mut edit = output("edited");
    edit.execution.changed_paths = vec!["solve.py".into()];
    let write = ToolCall {
        id: "write".into(),
        name: "write".into(),
        arguments: json!({ "path": "solve.py" }),
        malformed_arguments: false,
    };
    engine.settle(&workspace, &write, &mut edit, Default::default(), |_| true);
    let progress = engine.take_round_progress();
    assert!(!matches!(
        engine.record_progress(progress),
        super::super::turn::progress::Rung::Stop(_)
    ));
    let stopped = (100..110).any(|round| shell_round(&mut engine, &workspace, round));
    assert!(
        stopped,
        "shell output after an edit must be grounded before it counts"
    );
}

#[test]
fn lexical_find_rounds_credit_new_evidence_without_withholding_a_paraphrased_result() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let path = dir.path().join("service.rs");
    std::fs::write(&path, "fn reconnect_network() {}\n").unwrap();
    let config = crate::config::types::Config::default();
    let find = crate::tools::code::navigation::tools(&config)
        .pop()
        .unwrap();
    let context = crate::tools::integrations::ext::ToolContext {
        workspace: &workspace,
        config: &config,
        mutation_authorizer: None,
        confirm: None,
    };
    let mut engine = Engine::default();
    let mut search = |id: &str, query: &str| {
        let call = ToolCall {
            id: id.into(),
            name: "find".into(),
            arguments: json!({"query":query,"related":false}),
            malformed_arguments: false,
        };
        let mut result = find.call(&context, &call.arguments);
        assert!(
            !result.is_error && result.text.contains("reconnect_network"),
            "{}",
            result.text
        );
        let (withheld, _, _) =
            engine.settle(&workspace, &call, &mut result, Default::default(), |_| true);
        assert!(withheld.is_none(), "{withheld:?}");
        engine.take_round_progress()
    };
    assert_eq!(
        search("first", "reconnect network"),
        RoundProgress::Productive
    );
    assert_eq!(search("again", "network reconnect"), RoundProgress::Stalled);
    std::fs::write(path, "fn reconnect_network() { retry(); }\n").unwrap();
    assert_eq!(
        search("changed", "network reconnect"),
        RoundProgress::Productive
    );
}

#[test]
fn evidence_pivot_precedes_the_shared_stop_and_never_changes_the_budget() {
    use super::super::turn::progress::{Rung, STOP_AT};
    for (limit, expected) in [(32, Some(STOP_AT / 2)), (0, None)] {
        let mut engine = Engine::default();
        engine.set_evidence_stall_limit(limit);
        for round in 1..=STOP_AT {
            let rung = engine.record_progress(RoundProgress::Stalled);
            assert_eq!(matches!(rung, Rung::Stop(_)), round == STOP_AT);
            assert_eq!(
                engine.take_convergence_notice().is_some(),
                Some(round) == expected
            );
            assert!(engine.take_convergence_notice().is_none());
            if round < STOP_AT {
                assert_eq!(engine.record_progress(RoundProgress::Neutral), Rung::Retry);
                assert!(engine.take_convergence_notice().is_none());
            }
        }
    }
}

#[test]
fn evidence_pivot_uses_the_settled_round_and_resets_after_new_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let mut engine = Engine::default();
    engine.set_evidence_stall_limit(2);
    let failure = |engine: &mut Engine, id| {
        let mut result = ToolOutput::err("bad input");
        engine.settle(
            &workspace,
            &read(id, "bad"),
            &mut result,
            Default::default(),
            |_| false,
        );
    };
    failure(&mut engine, "first");
    engine.finish_tool_round().unwrap();
    let failed = engine.take_convergence_notice().unwrap();
    failure(&mut engine, "second");
    let mut result = output(&"alpha body ".repeat(32));
    engine.settle(
        &workspace,
        &read("fresh", "a.txt"),
        &mut result,
        Default::default(),
        |_| true,
    );
    engine.finish_tool_round().unwrap();
    assert!(engine.take_convergence_notice().is_none());
    let before = result.text.clone();
    engine.settle(
        &workspace,
        &read("again", "a.txt"),
        &mut result,
        Default::default(),
        |_| true,
    );
    engine.finish_tool_round().unwrap();
    assert_eq!(result.text, before);
    assert_ne!(engine.take_convergence_notice().unwrap(), failed);
}

#[test]
fn unchanged_search_returns_only_a_notice_and_rechecks_for_new_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let mut engine = Engine::default();
    for (id, text, cursor, unchanged) in [
        ("first", "a.rs:1:unique marker", 1, false),
        ("again", "a.rs:1:unique marker", 1, true),
        ("new cursor", "a.rs:1:unique marker", 2, false),
        (
            "new row",
            "a.rs:1:unique marker\nb.rs:2:unique marker",
            2,
            false,
        ),
    ] {
        let call = ToolCall {
            id: id.into(),
            name: "grep".into(),
            arguments: json!({"pattern":"marker"}),
            malformed_arguments: false,
        };
        assert!(engine.rejection_at(&workspace, &call).is_none());
        let mut result = output(text);
        result.data = Some(json!({"next_cursor":cursor}));
        let (notice, _, _) =
            engine.settle(&workspace, &call, &mut result, Default::default(), |_| true);
        assert_eq!(notice.is_some(), unchanged, "{id}");
        if let Some(notice) = notice {
            assert!(notice.contains("first") && !notice.contains("unique marker"));
            assert_eq!(engine.take_round_progress(), RoundProgress::Stalled);
        } else {
            engine.take_round_progress();
        }
        assert_eq!(result.text, text);
    }
}

#[test]
fn matching_rows_never_hide_requested_context_or_partial_failure() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let mut engine = Engine::default();
    let source = format!("[a.rs#AB12]\n1:{}\n", "fresh source ".repeat(50));
    for (id, args, data, extra) in [
        ("original", json!({"path":"a.rs"}), None, ""),
        ("fresh", json!({"path":"a.rs", "fresh":true}), None, ""),
        (
            "context",
            json!({"path":"a.rs", "structural_context":true}),
            None,
            "",
        ),
        (
            "batch",
            json!({"paths":["a.rs","missing"]}),
            Some(json!({"complete":false})),
            "",
        ),
        (
            "supplement",
            json!({"path":"a.rs"}),
            None,
            "missing: access denied",
        ),
    ] {
        let mut call = read(id, "a.rs");
        call.arguments = args;
        let mut result = output(&format!("{source}{extra}"));
        result.data = data;
        let (notice, _, _) =
            engine.settle(&workspace, &call, &mut result, Default::default(), |_| true);
        assert!(notice.is_none(), "{id}: {notice:?}");
    }
}
