use super::*;
use crate::runtime::execution::Effects;
use crate::tools::{ToolOutput, WriteObserver, execute};
use std::fs;
use std::sync::{Mutex, atomic::AtomicBool};

#[derive(Default)]
struct Observed(Mutex<Vec<PathBuf>>);
impl WriteObserver for Observed {
    fn before_write(&self, path: &Path) -> anyhow::Result<()> {
        self.0.lock().unwrap().push(path.to_owned());
        Ok(())
    }
}

fn workspace(text: &str) -> (tempfile::TempDir, Workspace, PathBuf, Arc<Observed>) {
    let (dir, ws) = crate::tools::testkit::workspace();
    let observed = Arc::new(Observed::default());
    let ws = ws
        .with_edit_mode(EditMode::Replace)
        .with_observer(observed.clone());
    let path = ws.root().join("a.txt");
    fs::write(&path, text).unwrap();
    (dir, ws, path, observed)
}

#[test]
fn only_streaming_preview_accepts_an_unfinished_patch_and_neither_writes() {
    use crate::tools::{preview_edit, preview_edit_streaming};

    let (_dir, ws, path, observed) = workspace("before\n");
    let read = execute(&ws, "read", &json!({"path":"a.txt"}), 20);
    assert!(!read.is_error, "{}", read.text);
    let input = "*** Begin Patch\n*** Update File: a.txt\n@@\n-before\n+after\n";
    let partial = json!({"input": input});
    assert!(preview_edit(&ws, &partial).is_error);
    let streamed = preview_edit_streaming(&ws, &partial);
    assert!(!streamed.is_error, "{}", streamed.text);

    let complete = json!({"input": format!("{input}*** End Patch\n")});
    let strict = preview_edit(&ws, &complete);
    assert!(!strict.is_error, "{}", strict.text);
    let streamed = preview_edit_streaming(&ws, &complete);
    assert!(!streamed.is_error, "{}", streamed.text);
    assert_eq!(streamed.text, strict.text);
    assert_eq!(fs::read_to_string(path).unwrap(), "before\n");
    assert!(observed.0.lock().unwrap().is_empty());
}

fn replace(ws: &Workspace, old: &str, new: &str) -> ToolOutput {
    execute(
        ws,
        "edit",
        &json!({"path":"a.txt", "old_string":old, "new_string":new}),
        20,
    )
}

fn assert_observational(output: &ToolOutput, outcome: &str) {
    assert_eq!(
        output.data.as_ref().unwrap()["edit"]["outcome"],
        outcome,
        "{}",
        output.text
    );
    assert_eq!(output.execution.effects, Effects::None, "{}", output.text);
    assert!(output.execution.changed_paths.is_empty(), "{}", output.text);
}

#[test]
fn whole_write_refuses_identical_bytes_without_committing_but_allows_changed_overwrites() {
    for mode in [EditMode::Replace, EditMode::Hashline] {
        for before in ["before_value\n", "before_value\r\n", ""] {
            let (_dir, ws, path, observed) = workspace(before);
            let ws = ws.with_edit_mode(mode);
            ws.store().record_all(&path, &hashline::normalize(before));
            let modified = fs::metadata(&path).unwrap().modified().unwrap();
            let write = |content: &str| {
                crate::tools::exec::execution::run(&AtomicBool::new(false), || {
                    execute(
                        &ws,
                        "write",
                        &json!({"path":"a.txt", "content":content}),
                        20,
                    )
                })
            };
            let unchanged = write(before);
            assert!(unchanged.is_error, "mode={mode:?}: {}", unchanged.text);
            assert!(
                unchanged.text.contains("would not change"),
                "{}",
                unchanged.text
            );
            assert!(unchanged.execution.changed_paths.is_empty());
            assert!(observed.0.lock().unwrap().is_empty());
            assert_eq!(fs::read_to_string(&path).unwrap(), before);
            assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);

            let changed = write("desired_value\n");
            assert!(!changed.is_error, "mode={mode:?}: {}", changed.text);
            assert!(changed.text.contains("overwrote"), "{}", changed.text);
            assert_eq!(observed.0.lock().unwrap().len(), 1);
            assert_eq!(
                changed.execution.changed_paths.as_slice(),
                std::slice::from_ref(&path)
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), "desired_value\n");
        }
    }
}

#[test]
fn witnessed_exact_retry_and_identity_are_stable_observations_not_commits() {
    let (_dir, ws, path, observed) = workspace("before_value\n");
    ws.store().record_all(&path, "before_value\n");
    let first = replace(&ws, "before_value", "desired_value");
    assert!(!first.is_error, "{}", first.text);
    assert_eq!(first.data.as_ref().unwrap()["edit"]["outcome"], "applied");
    assert_eq!(observed.0.lock().unwrap().len(), 1);
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    for old in [
        "before_value",
        "desired_value",
        "before_value",
        "desired_value",
    ] {
        let output = replace(&ws, old, "desired_value");
        assert!(!output.is_error, "{}", output.text);
        assert_observational(&output, "already_applied");
    }
    assert_eq!(observed.0.lock().unwrap().len(), 1);
    assert_eq!(fs::read_to_string(&path).unwrap(), "desired_value\n");
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
}

#[test]
fn desired_text_without_unique_current_and_prior_witnesses_is_not_retry_proof() {
    let cases = [
        ("desired\n", None, false, "desired", "desired"),
        ("desired\n", Some("previous\n"), false, "desired", "desired"),
        ("desired desired\n", None, true, "desired", "desired"),
        ("desired\n", None, true, "missing", "desired"),
        (
            "desired\nother_changed\n",
            Some("old\nother\n"),
            true,
            "old",
            "desired",
        ),
        ("\n", Some("old\n"), true, "old", ""),
    ];
    for (current, prior, read_current, old, new) in cases {
        let (_dir, ws, path, observed) = workspace(current);
        if let Some(prior) = prior {
            ws.store().record_all(&path, prior);
        }
        if read_current {
            ws.store().record_all(&path, current);
        }
        let output = replace(&ws, old, new);
        assert!(output.is_error, "old={old:?} new={new:?}: {}", output.text);
        assert_eq!(output.execution.effects, Effects::None);
        assert!(output.execution.changed_paths.is_empty());
        assert!(observed.0.lock().unwrap().is_empty());
        assert_eq!(fs::read_to_string(&path).unwrap(), current);
    }
}

#[test]
fn satisfied_preparation_rechecks_bytes_and_cancellation_before_reporting_success() {
    let (_dir, ws, path, observed) = workspace("desired\n");
    ws.store().record_all(&path, "desired\n");
    let args = json!({"path":"a.txt", "old_string":"desired", "new_string":"desired"});
    let prepared = prepare(&ws, &args).unwrap();
    fs::write(&path, "external\n").unwrap();
    let error = finish_prepared(&ws, prepared, true, &Execution::default()).unwrap_err();
    assert!(matches!(error, PrepareError::SourceChanged(_)));
    let output = prepare_error_output(error).unwrap();
    assert!(output.is_error);
    assert_observational(&output, "source_changed");
    assert_eq!(fs::read_to_string(&path).unwrap(), "external\n");

    ws.store().record_all(&path, "external\n");
    let prepared = prepare(
        &ws,
        &json!({"path":"a.txt", "old_string":"external", "new_string":"external"}),
    )
    .unwrap();
    let cancelled = AtomicBool::new(true);
    let execution = Execution {
        cancel: Some(&cancelled),
        ..Default::default()
    };
    assert!(finish_prepared(&ws, prepared, true, &execution).is_err());
    assert!(observed.0.lock().unwrap().is_empty());
}

#[test]
fn denied_authorization_leaves_the_edited_file_and_observers_untouched() {
    let (_dir, ws, path, observed) = workspace("desired\n");
    ws.store().record_all(&path, "desired\n");
    let prepared = prepare(
        &ws,
        &json!({"path":"a.txt", "old_string":"desired", "new_string":"changed"}),
    )
    .unwrap();
    let deny = |_: &[PathBuf]| Err("denied".to_owned());
    let execution = Execution {
        authorize: Some(&deny),
        ..Default::default()
    };
    assert!(finish_prepared(&ws, prepared, true, &execution).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "desired\n");
    assert!(observed.0.lock().unwrap().is_empty());
}

fn observed_revision(ws: &Workspace, selector: &str) -> Value {
    let read = execute(ws, "read", &json!({"path":selector}), 20);
    assert!(!read.is_error, "{}", read.text);
    let sha = read.data.unwrap()["read_coverage"]["source_sha256"].clone();
    assert_eq!(sha.as_str().unwrap().len(), 64);
    sha
}

fn exact_all_args(sha: Value, old: &str, new: &str) -> Value {
    json!({"path":"a.txt", "old_string":old, "new_string":new,
           "replace_all":true, "expected_sha256":sha})
}

#[test]
fn exact_find_all_requires_each_witness_and_preserves_unmatched_bytes() {
    let before = "\u{feff}start old\r\nuntouched\r\nold old\r\n";
    let (_dir, ws, path, observed) = workspace(before);
    // Alternate Replace arguments are admitted even when the offered editor is Hashline.
    let ws = ws.with_edit_mode(EditMode::Hashline);
    let args = exact_all_args(observed_revision(&ws, "a.txt:1-1"), "old", "new");
    crate::tools::surface::catalog::validate_tool_arguments(
        "edit",
        &schema(EditMode::Hashline),
        &args,
    )
    .unwrap();
    let out = execute(&ws, "edit", &args, 20);
    assert!(out.is_error, "{}", out.text);
    assert!(
        out.text.contains("lines 3-3 were not displayed"),
        "{}",
        out.text
    );
    assert!(out.execution.changed_paths.is_empty());
    assert!(observed.0.lock().unwrap().is_empty());
    assert_eq!(fs::read_to_string(&path).unwrap(), before);

    observed_revision(&ws, "a.txt:3-3");
    let out = execute(&ws, "edit", &args, 20);
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(out.data.unwrap()["edit"]["outcome"], "applied");
    assert_eq!(out.execution.changed_paths, std::slice::from_ref(&path));
    assert_eq!(*observed.0.lock().unwrap(), std::slice::from_ref(&path));
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "\u{feff}start new\r\nuntouched\r\nnew new\r\n"
    );
}

#[test]
fn exact_find_all_rejects_stale_or_fuzzy_only_baselines() {
    for (before, current, old, outcome) in [
        (
            "start old\noriginal\nend old\n",
            "start old\nchanged\nend old\n",
            "old",
            "source_changed",
        ),
        (
            "start old\r\nend old\r\n",
            "start old\nend old\n",
            "old",
            "source_changed",
        ),
        (
            "    first\n    second\n",
            "    first\n    second\n",
            "  first\n  second",
            "target_not_found",
        ),
    ] {
        let (_dir, ws, path, observed) = workspace(before);
        let mut settings = ws.edit_settings.clone();
        settings.fuzzy_match = true;
        let ws = ws.with_edit_settings(settings);
        let args = exact_all_args(observed_revision(&ws, "a.txt"), old, "updated");
        if current != before {
            fs::write(&path, current).unwrap();
            // Refreshing the row witnesses cannot make the caller's old revision current.
            observed_revision(&ws, "a.txt");
        }
        let out = execute(&ws, "edit", &args, 20);
        assert!(out.is_error, "{}", out.text);
        assert_observational(&out, outcome);
        assert!(observed.0.lock().unwrap().is_empty());
        assert_eq!(fs::read_to_string(path).unwrap(), current);
    }
}

#[test]
fn exact_find_all_never_rebases_after_preparation() {
    let (_dir, ws, path, observed) = workspace("start old\nkept\nend old\n");
    let args = exact_all_args(observed_revision(&ws, "a.txt"), "old", "new");
    let prepared = prepare(&ws, &args).unwrap();
    let external = "start old\nexternally changed\nend old\n";
    fs::write(&path, external).unwrap();
    let error = finish_prepared(&ws, prepared, true, &Execution::default()).unwrap_err();
    assert!(
        error.to_string().contains("changed before commit"),
        "{error}"
    );
    assert!(observed.0.lock().unwrap().is_empty());
    assert_eq!(fs::read_to_string(path).unwrap(), external);
}

#[test]
fn missing_target_has_a_machine_readable_failure_without_crediting_new_text() {
    let (_dir, ws, path, _) = workspace("desired\n");
    ws.store().record_all(&path, "desired\n");
    let output = replace(&ws, "absent", "desired");
    assert!(output.is_error, "{}", output.text);
    assert_observational(&output, "target_not_found");
}

#[test]
fn notebook_identity_requires_the_raw_metadata_revision() {
    let (dir, ws) = crate::tools::testkit::workspace();
    let ws = ws.with_edit_mode(EditMode::Replace);
    let path = ws.root().join("a.ipynb");
    let mut notebook = json!({"nbformat":4,"nbformat_minor":5,"metadata":{},"cells":[{"id":"stable-code-cell","cell_type":"code","metadata":{},"source":["value = 1\n"],"outputs":[],"execution_count":null}]});
    fs::write(&path, notebook.to_string()).unwrap();
    let read = execute(&ws, "read", &json!({"path":"a.ipynb"}), 20);
    assert!(!read.is_error, "{}", read.text);
    let args = json!({"path":"a.ipynb", "old_string":"value = 1", "new_string":"value = 1"});
    let output = execute(&ws, "edit", &args, 20);
    assert!(!output.is_error, "{}", output.text);
    assert_observational(&output, "already_applied");
    notebook["metadata"] = json!({"external":true});
    let external = notebook.to_string();
    fs::write(&path, &external).unwrap();
    let refused = execute(&ws, "edit", &args, 20);
    assert!(refused.is_error, "{}", refused.text);
    assert_eq!(
        fs::read_to_string(dir.path().join("a.ipynb")).unwrap(),
        external
    );
}

#[test]
fn notebook_edits_keep_lone_carriage_returns_in_the_edited_cell() {
    let (_dir, ws) = crate::tools::testkit::workspace();
    let ws = ws.with_edit_mode(EditMode::Replace);
    let path = ws.root().join("a.ipynb");
    let notebook = json!({"nbformat":4,"nbformat_minor":5,"metadata":{},"cells":[{"id":"cell","cell_type":"code","metadata":{},"source":["print('a\rb')\n","value = 1\n"],"outputs":[],"execution_count":null}]});
    fs::write(&path, notebook.to_string()).unwrap();
    let read = execute(&ws, "read", &json!({"path":"a.ipynb"}), 20);
    assert!(!read.is_error, "{}", read.text);
    let output = execute(
        &ws,
        "edit",
        &json!({"path":"a.ipynb", "old_string":"value = 1", "new_string":"value = 2"}),
        20,
    );
    assert!(!output.is_error, "{}", output.text);
    let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        saved["cells"][0]["source"],
        json!(["print('a\rb')\n", "value = 2\n"])
    );
}

#[test]
fn replace_all_unchanged_fuzzy_matches_still_require_witnesses() {
    use super::super::edit_native::{
        error::EditError,
        fuzzy::{ReplaceOutcome, ReplaceScope, replace_text},
    };
    for (current, old, new) in [
        ("same\n", "same", "same"),
        (
            "    first\n    second\n",
            "  first\n  second",
            "    first\n    second",
        ),
    ] {
        let calls = std::cell::Cell::new(0);
        let refuse = |_: &[(usize, usize)]| {
            calls.set(calls.get() + 1);
            Err(EditError::apply("no source witness"))
        };
        assert!(replace_text(current, old, new, true, ReplaceScope::All, None, &refuse).is_err());
        assert!(calls.get() > 0);
        let result = replace_text(
            current,
            old,
            new,
            true,
            ReplaceScope::All,
            None,
            &|_| Ok(()),
        )
        .unwrap();
        assert!(matches!(result, ReplaceOutcome::NoChange), "{result:?}");
    }
}

#[test]
fn replace_all_authorizes_every_literal_match_in_one_call() {
    use super::super::edit_native::fuzzy::{ReplaceOutcome, ReplaceScope, replace_text};
    let text = "x = 1\n".repeat(4096);
    let calls = std::cell::RefCell::new(Vec::new());
    let outcome = replace_text(&text, "x", "y", true, ReplaceScope::All, None, &|spans| {
        calls.borrow_mut().push(spans.len());
        Ok(())
    });
    assert!(matches!(outcome, Ok(ReplaceOutcome::Replaced(result)) if result.count == 4096));
    assert_eq!(*calls.borrow(), [4096]);
    let over = format!("{text}x");
    assert!(replace_text(&over, "x", "y", true, ReplaceScope::All, None, &|_| Ok(())).is_err());
}

#[test]
fn line_index_reports_the_lines_a_span_touches() {
    let index = LineIndex::new("ab\ncd\n\né");
    for (span, lines) in [
        ((0, 2), (1, 1)),
        ((0, 3), (1, 1)),
        ((0, 4), (1, 2)),
        ((3, 3), (2, 2)),
        ((3, 7), (2, 3)),
        ((7, 8), (4, 4)),
        ((7, 9), (4, 4)),
        ((50, 60), (4, 4)),
    ] {
        assert_eq!(index.lines(span.0, span.1), lines, "{span:?}");
    }
    assert_eq!(LineIndex::new("").lines(0, 0), (1, 1));
}

#[test]
fn replacing_text_keeps_lone_and_doubled_carriage_returns_in_untouched_lines() {
    for (before, expected) in [
        ("progress\rdone\nold\n", "progress\rdone\nnew\n"),
        ("x\r\r\nold\r\n", "x\r\r\nnew\r\n"),
    ] {
        let (_dir, ws, path, _observed) = workspace(before);
        ws.store().record_all(&path, &hashline::normalize(before));
        let output = replace(&ws, "old", "new");
        assert!(!output.is_error, "{before:?}: {}", output.text);
        assert_eq!(fs::read_to_string(&path).unwrap(), expected, "{before:?}");
    }
}

#[test]
fn hashline_exact_noop_skips_in_mixed_batches_while_stale_and_non_exact_refuse() {
    let (_dir, ws, path, observed) = workspace("desired\n");
    let ws = ws.with_edit_mode(EditMode::Hashline);
    let tag = ws.store().record_all(&path, "desired\n");
    let args = json!({"input":format!("[a.txt#{tag}]\nPUT 1.=1:\n+desired\n")});
    for _ in 0..4 {
        let output = execute(&ws, "edit", &args, 20);
        assert!(!output.is_error, "{}", output.text);
        assert_observational(&output, "already_applied");
    }
    let other = ws.root().join("b.txt");
    fs::write(&other, "before\n").unwrap();
    let other_tag = ws.store().record_all(&other, "before\n");
    // Multi-file all-exact witnessed no-op returns already_applied without writing.
    let all_noop = execute(
        &ws,
        "edit",
        &json!({"input":format!("[a.txt#{tag}]\nPUT 1.=1:\n+desired\n[b.txt#{other_tag}]\nPUT 1.=1:\n+before\n")}),
        20,
    );
    assert!(!all_noop.is_error, "{}", all_noop.text);
    assert_observational(&all_noop, "already_applied");
    assert!(observed.0.lock().unwrap().is_empty());

    // Mixed exact witnessed no-op + real change skips the no-op and commits the change.
    let mixed = execute(
        &ws,
        "edit",
        &json!({"input":format!("[a.txt#{tag}]\nPUT 1.=1:\n+desired\n[b.txt#{other_tag}]\nPUT 1.=1:\n+after\n")}),
        20,
    );
    assert!(!mixed.is_error, "{}", mixed.text);
    assert!(
        mixed
            .text
            .contains("unchanged (already matched desired state; nothing written)"),
        "{}",
        mixed.text
    );
    assert_eq!(
        mixed.execution.changed_paths.as_slice(),
        std::slice::from_ref(&other)
    );
    assert_eq!(
        observed.0.lock().unwrap().as_slice(),
        std::slice::from_ref(&other)
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "desired\n");
    assert_eq!(fs::read_to_string(&other).unwrap(), "after\n");

    // Stale no-op mixed batch still refuses atomically.
    let after_tag = ws.store().record_all(&other, "after\n");
    observed.0.lock().unwrap().clear();
    fs::write(&path, "external\n").unwrap();
    let stale = execute(
        &ws,
        "edit",
        &json!({"input":format!("[a.txt#{tag}]\nPUT 1.=1:\n+desired\n[b.txt#{after_tag}]\nPUT 1.=1:\n+never\n")}),
        20,
    );
    assert!(stale.is_error, "{}", stale.text);
    assert_eq!(fs::read_to_string(&path).unwrap(), "external\n");
    assert_eq!(fs::read_to_string(&other).unwrap(), "after\n");
    assert!(observed.0.lock().unwrap().is_empty());

    // Non-exact (stale/remapped or insert/delete mismatch / enforce_seen off) no-op mixed batch
    // also refuses atomically.
    let mut unseen_ws = ws.clone();
    unseen_ws.edit_settings.enforce_seen_lines = false;
    let ext_tag = unseen_ws.store().record_all(&path, "external\n");
    let no_enforce = execute(
        &unseen_ws,
        "edit",
        &json!({"input":format!("[a.txt#{ext_tag}]\nPUT 1.=1:\n+external\n[b.txt#{after_tag}]\nPUT 1.=1:\n+never\n")}),
        20,
    );
    assert!(no_enforce.is_error, "{}", no_enforce.text);
    assert_eq!(fs::read_to_string(&other).unwrap(), "after\n");
    assert!(observed.0.lock().unwrap().is_empty());
}

#[test]
fn parse_repair_that_reverts_the_request_is_not_already_applied() {
    let (_dir, mut ws, _, observed) = workspace("");
    ws.edit_settings.auto_repair.enabled = true;
    ws.edit_settings.auto_repair.coach = true;
    let path = ws.root().join("a.rs");
    let original = "fn main() {}\n";
    fs::write(&path, original).unwrap();
    ws.store().record_all(&path, original);
    let repair = |_: &EditRepairRequest| Ok(original.to_owned());
    let execution = Execution {
        repair: Some(&repair),
        syntax: crate::tools::edit::syntax::SyntaxGate::Block,
        ..Default::default()
    };
    let args = json!({"path":"a.rs", "old_string":"fn main() {}", "new_string":"fn main( {"});
    let prepared = prepare(&ws, &args).unwrap();
    let error = finish_prepared(&ws, prepared, true, &execution).unwrap_err();
    assert!(matches!(&error, PrepareError::Refused(_)), "{error}");
    assert!(
        error.to_string().contains("no change after parse repair"),
        "{error}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    assert!(observed.0.lock().unwrap().is_empty());
}

#[test]
fn optional_check_is_boolean_and_valid_in_every_edit_grammar() {
    for mode in [
        EditMode::Hashline,
        EditMode::Replace,
        EditMode::Patch,
        EditMode::ApplyPatch,
    ] {
        for verify in [json!([]), json!(["tests/test_a.py::test_b"]), Value::Null] {
            assert!(
                validate_shape(mode, &json!({"verify":verify})).is_ok(),
                "{mode:?}"
            );
        }
        for verify in [
            json!("yes"),
            json!(true),
            json!({}),
            json!([1]),
            json!([" "]),
            json!(vec!["t.py"; 17]),
        ] {
            assert!(
                validate_shape(mode, &json!({"verify":verify})).is_err(),
                "{mode:?}"
            );
        }
    }
}

#[test]
fn hashline_default_accepts_every_edit_method_without_extra_tools() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path())
        .unwrap()
        .with_edit_mode(EditMode::Hashline);
    let path = dir.path().join("sample.txt");
    fs::write(&path, "alpha\nbeta\ngamma\n").unwrap();
    let read = execute(&ws, "read", &json!({"path":"sample.txt"}), 20);
    assert!(
        !read.is_error,
        "fixture read must witness the canonical edit path"
    );

    let offered_schema = schema(EditMode::Hashline);

    // 1. Replace payload works while Hashline is default.
    let replace_args = json!({
        "path": "sample.txt",
        "old_string": "beta",
        "new_string": "BETA"
    });
    assert_eq!(
        effective_mode(EditMode::Hashline, &replace_args),
        EditMode::Replace
    );
    assert!(
        crate::tools::surface::catalog::validate_tool_arguments(
            "edit",
            &offered_schema,
            &replace_args
        )
        .is_ok()
    );
    let out = edit_output(&ws, &replace_args).unwrap();
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(fs::read_to_string(&path).unwrap(), "alpha\nBETA\ngamma\n");

    // 2. ApplyPatch payload works while Hashline is default.
    let apply_args = json!({
        "input": "*** Begin Patch\n*** Update File: sample.txt\n@@\n alpha\n-BETA\n+BETA2\n gamma\n*** End Patch\n"
    });
    assert_eq!(
        effective_mode(EditMode::Hashline, &apply_args),
        EditMode::ApplyPatch
    );
    assert!(
        crate::tools::surface::catalog::validate_tool_arguments(
            "edit",
            &offered_schema,
            &apply_args
        )
        .is_ok()
    );
    let out = edit_output(&ws, &apply_args).unwrap();
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(fs::read_to_string(&path).unwrap(), "alpha\nBETA2\ngamma\n");

    // 3. Patch payload works while Hashline is default.
    let patch_args = json!({
        "path": "sample.txt",
        "edits": [{"op": "update", "diff": "@@\n alpha\n-BETA2\n+BETA3\n gamma\n"}]
    });
    assert_eq!(
        effective_mode(EditMode::Hashline, &patch_args),
        EditMode::Patch
    );
    assert!(
        crate::tools::surface::catalog::validate_tool_arguments(
            "edit",
            &offered_schema,
            &patch_args
        )
        .is_ok()
    );
    let out = edit_output(&ws, &patch_args).unwrap();
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(fs::read_to_string(&path).unwrap(), "alpha\nBETA3\ngamma\n");

    // 4. Hashline remains default and works directly.
    let tag = hashline::tag_of("alpha\nBETA3\ngamma\n");
    let hashline_args = json!({
        "input": format!("[sample.txt#{tag}]\nPUT 2.=2:\n+BETA5")
    });
    assert_eq!(
        effective_mode(EditMode::Hashline, &hashline_args),
        EditMode::Hashline
    );
    let out = edit_output(&ws, &hashline_args).unwrap();
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(fs::read_to_string(&path).unwrap(), "alpha\nBETA5\ngamma\n");

    // 6. Mixed invalid payloads remain rejected.
    let mixed = json!({"input": "foo", "old_string": "a", "new_string": "b"});
    assert!(
        crate::tools::surface::catalog::validate_tool_arguments("edit", &offered_schema, &mixed)
            .is_err()
    );
}

#[test]
fn edit_accepts_fenced_hashline_and_bare_unified_diff() {
    let (_dir, ws, path, _) = workspace("alpha\nbeta\ngamma\n");
    let read_out = execute(&ws, "read", &json!({"path": "a.txt"}), 20);
    let header = read_out.text.lines().next().unwrap();

    let fenced_hashline = json!({
        "input": format!("```patch\n{header}\nPUT 2-2:\n+BETA\n```")
    });
    assert_eq!(
        effective_mode(EditMode::Hashline, &fenced_hashline),
        EditMode::Hashline
    );
    let out = edit_output(&ws, &fenced_hashline).unwrap();
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(fs::read_to_string(&path).unwrap(), "alpha\nBETA\ngamma\n");

    let bare_unified = json!({
        "input": "--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n alpha\n-BETA\n+BETA2\n gamma\n"
    });
    assert_eq!(
        effective_mode(EditMode::Hashline, &bare_unified),
        EditMode::ApplyPatch
    );
    let out = edit_output(&ws, &bare_unified).unwrap();
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(fs::read_to_string(&path).unwrap(), "alpha\nBETA2\ngamma\n");
}

#[test]
fn preferred_edit_style_still_allows_a_witnessed_hashline_edit() {
    for mode in [EditMode::Replace, EditMode::Patch, EditMode::ApplyPatch] {
        let (_dir, ws, path, _) = workspace("first\nsecond\n");
        let ws = ws.with_edit_mode(mode);
        let read = execute(&ws, "read", &json!({"path":"a.txt:2"}), 20);
        let header = read.text.lines().next().unwrap();
        assert!(
            header.starts_with("[a.txt#") && header.ends_with(']'),
            "{mode:?}: {}",
            read.text
        );
        for (line, should_fail) in [(1, true), (2, false)] {
            let args = json!({"input":format!("{header}\nPUT {line}.={line}:\n+changed")});
            crate::tools::surface::catalog::validate_tool_arguments("edit", &schema(mode), &args)
                .unwrap();
            let out = execute(&ws, "edit", &args, 20);
            assert_eq!(out.is_error, should_fail, "{mode:?}: {}", out.text);
        }
        assert_eq!(fs::read_to_string(path).unwrap(), "first\nchanged\n");
    }
}

#[test]
fn accepted_argument_names_are_exactly_the_fields_each_method_admits() {
    let mut accepted = accepted_argument_names();
    accepted.sort_unstable();
    assert_eq!(
        accepted,
        [
            "acceptance",
            "allow_syntax_errors",
            "edits",
            "expected_sha256",
            "input",
            "new_string",
            "old_string",
            "path",
            "replace_all",
            "verify",
        ]
    );
    for mode in [
        EditMode::Hashline,
        EditMode::Replace,
        EditMode::Patch,
        EditMode::ApplyPatch,
    ] {
        for name in mode_argument_names(mode) {
            assert!(accepted.contains(name), "{name} missing for {mode:?}");
        }
    }
}

#[test]
fn deterministic_fuzzy_tiers_match_whitespace_and_line_number_prefixes() {
    use super::super::edit_native::fuzzy::{FindMatchOptions, find_match};

    let content = "fn main() {\n    let   value = 1;\n    println!(\"{value}\");\n}\n";
    let opts = FindMatchOptions {
        allow_fuzzy: true,
        ..FindMatchOptions::default()
    };
    let cases = [
        ("trailing whitespace", "    let   value = 1;   "),
        ("indentation flexible", "let   value = 1;"),
        ("collapsed internal whitespace", "let value = 1;"),
        (
            "stripped line-number prefixes",
            "2:    let   value = 1;\n3:    println!(\"{value}\");",
        ),
    ];
    for (label, target) in cases {
        let outcome = find_match(content, target, &opts);
        let hit = outcome
            .matched
            .unwrap_or_else(|| panic!("{label} should match"));
        assert_eq!(hit.start_line, 2, "{label}: unexpected line");
    }
}

#[test]
fn replace_and_replace_all_auto_show_unseen_rows_for_current_snapshot_retry() {
    let content = "keep\nold_val = 1\nmiddle\nold_val = 1\ntail\n";
    let (_dir, ws, path, observed) = workspace(content);
    // Partially read only line 1 so the snapshot matches current disk bytes.
    ws.store().record(&path, content, &[(1, 1)]);

    // replace_all reveals both unseen matches together in one refusal and records them as seen.
    let args = json!({"path":"a.txt", "old_string":"old_val = 1", "new_string":"new_val = 2", "replace_all":true});
    let first = execute(&ws, "edit", &args, 20);
    assert!(first.is_error, "{}", first.text);
    assert!(first.text.contains("2:old_val = 1"), "{}", first.text);
    assert!(first.text.contains("4:old_val = 1"), "{}", first.text);
    assert!(observed.0.lock().unwrap().is_empty());
    assert_eq!(fs::read_to_string(&path).unwrap(), content);

    // Retry succeeds immediately without an extra read call.
    let second = execute(&ws, "edit", &args, 20);
    assert!(!second.is_error, "{}", second.text);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "keep\nnew_val = 2\nmiddle\nnew_val = 2\ntail\n"
    );

    // Unread file is still refused without auto-showing its contents.
    let unseen = ws.root().join("secret.txt");
    fs::write(&unseen, "top\nneedle\n").unwrap();
    let refused = execute(
        &ws,
        "edit",
        &json!({"path":"secret.txt", "old_string":"needle", "new_string":"changed"}),
        20,
    );
    assert!(refused.is_error, "{}", refused.text);
    assert!(
        refused.text.contains("no current source/read witness"),
        "{}",
        refused.text
    );
    assert!(!refused.text.contains("2:needle"), "{}", refused.text);
}

/// An exact replacement answers with its position; anything Dial adjusted is still shown.
#[test]
fn exact_replacements_do_not_repeat_the_text_to_the_model() {
    let source = "fn a() {\n    one();\n    two();\n}\n";
    for (old, new, echoed) in [
        ("    one();\n    two();", "    three();\n    four();", false),
        // Matched only after indentation recovery, so the saved text is not the text sent.
        ("one();\ntwo();", "three();\nfour();", true),
    ] {
        let root = tempfile::tempdir().unwrap();
        let ws = Workspace::new(root.path()).unwrap();
        let path = ws.root().join("a.txt");
        std::fs::write(&path, source).unwrap();
        ws.store().record_all(&path, source);
        let output = edit_output(
            &ws,
            &json!({"path":"a.txt","old_string":old,"new_string":new}),
        )
        .unwrap();
        assert!(!output.is_error, "{}", output.text);
        let saved = std::fs::read_to_string(&path).unwrap();
        assert_eq!(saved, "fn a() {\n    three();\n    four();\n}\n");
        let message = crate::tools::surface::outcome::message_for("edit", "call", &output);
        let model = message["content"].as_str().unwrap();
        assert!(output.text.contains("+    three();\n"), "{}", output.text);
        assert_eq!(model.contains("three();"), echoed, "{model}");
        assert!(model.contains("change preview (+2 -2 lines)"), "{model}");
        assert!(model.contains("@@ -1,4 +1,4 @@"), "{model}");
        assert!(model.contains(&format!("[a.txt#{}]", hashline::tag_of(&saved))));
        assert_eq!(output.data.as_ref().unwrap()["line_counts"][0]["added"], 2);
    }
}
