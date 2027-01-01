use super::*;

#[test]
fn successful_edit_model_projection_keeps_fresh_anchors_and_raw_diff() {
    let dir = tempfile::tempdir().unwrap();
    // Key the read record by the workspace's canonical root (macOS tempdirs sit behind /var).
    let ws = Workspace::new(dir.path()).unwrap();
    let path = ws.root().join("a.txt");
    fs::write(&path, "one\ntwo\nthree\n").unwrap();
    let tag = ws.store().record_all(&path, "one\ntwo\nthree\n");
    let output = edit_output_with(
        &ws,
        &format!("[a.txt#{tag}]\nPUT 2.=2:\n+TWO\n"),
        true,
        &super::super::editing::Execution::default(),
    )
    .unwrap();
    let history = crate::tools::surface::outcome::message_for("edit", "call", &output);
    let model = history["content"].as_str().unwrap();
    assert!(output.text.contains("change preview"));
    assert!(output.text.contains("-two\n+TWO"));
    assert!(!model.contains("change preview"), "{model}");
    assert!(model.contains("2:TWO\n"), "{model}");
    let fresh = tag_of("one\nTWO\nthree\n");
    assert!(model.contains(&format!("[a.txt#{fresh}]")), "{model}");
    // Clients get the file's totals as data; the model does not.
    let counts = &output.data.as_ref().unwrap()["line_counts"];
    assert_eq!(
        counts,
        &serde_json::json!([{"path": path.to_string_lossy(), "added": 1, "removed": 1}])
    );
    assert!(!model.contains("line_counts"), "{model}");
    // The retained anchor is immediately usable without a redundant read.
    edit(&ws, &format!("[a.txt#{fresh}]\nPUT 2.=2:\n+again\n")).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), "one\nagain\nthree\n");
}

#[test]
fn changed_header_is_visible_in_raw_and_model_edit_results() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap().with_syntax_guard(true);
    let path = ws.root().join("sample.rs");
    let before = "fn value(n: u32) -> u64 {\n    42\n}\n";
    fs::write(&path, before).unwrap();
    let tag = ws.store().record_all(&path, before);
    let result = edit_output_with(
        &ws,
        &format!("[sample.rs#{tag}]\nPUT 1.=1:\n+fn value(n: u64) -> u64 {{\n"),
        true,
        &super::super::editing::Execution::default(),
    )
    .unwrap();
    let projected = crate::tools::surface::outcome::message_for("edit", "call", &result);
    for text in [&result.text, projected["content"].as_str().unwrap()] {
        assert!(
            text.contains("Declaration header changed: value (callers not checked)"),
            "{text}"
        );
    }
}

#[test]
fn incomplete_numbered_previews_keep_only_distinct_diff_evidence() {
    for (replacement, diff_for_model) in [
        ("x".repeat(PREVIEW_LINE_CAP + 1), true),
        ("x\n".repeat(PREVIEW_MAX_ROWS + 1), false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::new(dir.path()).unwrap();
        let path = ws.root().join("a.txt");
        fs::write(&path, "old\n").unwrap();
        let tag = ws.store().record_all(&path, "old\n");
        let body = replacement
            .lines()
            .map(|line| format!("+{line}\n"))
            .collect::<String>();
        let output = edit_output_with(
            &ws,
            &format!("[a.txt#{tag}]\nPUT 1.=1:\n{body}"),
            true,
            &super::super::editing::Execution::default(),
        )
        .unwrap();
        let history = crate::tools::surface::outcome::message_for("edit", "call", &output);
        let model = history["content"].as_str().unwrap();
        assert!(output.text.contains("change preview"));
        // A cut line keeps the diff; a long block names its range instead of repeating the
        // change as a diff.
        assert_eq!(model.contains("change preview"), diff_for_model, "{model}");
        if !diff_for_model {
            let gap = format!("… lines 2-{PREVIEW_MAX_ROWS} are as you sent them");
            assert!(model.contains(&gap), "{model}");
        }
    }
}

#[test]
fn anchor_aliases_preserve_read_before_edit_checks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    fs::write(&path, "a\nb\nc\n").unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let path = ws.resolve("a.txt").unwrap();
    let tag = ws.store().record(&path, "a\nb\nc\n", &[(1, 1)]);
    for target in ["2", "2,3"] {
        let patch = format!("[a.txt#{tag}]\nPUT {target}:\n+x\n");
        assert!(
            edit(&ws, &patch)
                .unwrap_err()
                .contains("have not been shown")
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "a\nb\nc\n");
    }
    ws.store().record_all(&path, "a\nb\nc\n");
    edit(&ws, &format!("[a.txt#{tag}]\nPUT 2,3:\n+x\n")).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "a\nx\n");
}

#[test]
fn unseen_anchor_error_shows_the_lines_so_the_retry_needs_no_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    fs::write(&path, "one\ntwo\nthree\nfour\n").unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let path = ws.resolve("a.txt").unwrap();
    let tag = ws
        .store()
        .record(&path, "one\ntwo\nthree\nfour\n", &[(1, 1)]);
    let patch = format!("[a.txt#{tag}]\nPUT 2.=3:\n+TWO\n+THREE\n");
    let capture = crate::runtime::execution::Capture::begin();
    let error = edit(&ws, &patch).unwrap_err();
    let retry = capture.finish(false).native_edit_retry.unwrap();
    assert!(native_edit_retry_ready(&ws, &retry));
    assert_eq!(retry.requirements[0].ranges, vec![(2, 3)]);
    assert!(error.contains("have not been shown"), "{error}");
    assert!(error.contains("2:two\n3:three\n"), "{error}");
    assert!(!error.contains("4:four"), "{error}");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "one\ntwo\nthree\nfour\n"
    );
    edit(&ws, &patch).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "one\nTWO\nTHREE\nfour\n"
    );
}

#[test]
fn retry_witnesses_pin_notebook_raw_revision_even_when_source_matches() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let path = ws.resolve("a.ipynb").unwrap();
    let mut notebook = serde_json::json!({
        "nbformat":4,"nbformat_minor":5,"metadata":{},
        "cells":[{"id":"cell-one","cell_type":"code","metadata":{},"source":["x = 1\n"],
            "execution_count":null,"outputs":[]}]
    });
    let raw = notebook.to_string();
    fs::write(&path, &raw).unwrap();
    let source = super::super::edit_source::Source::load(&path, Some(&raw)).unwrap();
    let capture = crate::runtime::execution::Capture::begin();
    assert!(source.check_ranges(&ws, &path, &[(1, 1)]).is_err());
    let retry = capture.finish(false).native_edit_retry.unwrap();
    assert!(!native_edit_retry_ready(&ws, &retry));
    let read = || crate::tools::execute(&ws, "read", &serde_json::json!({"path":"a.ipynb"}), 20);
    assert!(!read().is_error);
    assert!(native_edit_retry_ready(&ws, &retry));
    notebook["metadata"] = serde_json::json!({"changed":true});
    let raw = notebook.to_string();
    fs::write(&path, &raw).unwrap();
    let current = super::super::edit_source::Source::load(&path, Some(&raw)).unwrap();
    assert_eq!(source.text, current.text);
    let err = edit(&ws, "[a.ipynb#343]\nPUT 1.=1:\n+x").unwrap_err();
    assert!(err.contains("file has changed"), "{err}");
    assert_eq!(fs::read_to_string(&path).unwrap(), raw);
    assert!(!native_edit_retry_ready(&ws, &retry));
    assert!(!read().is_error);
    assert!(!native_edit_retry_ready(&ws, &retry));
}

#[test]
fn missing_snapshots_retain_every_files_required_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    for name in ["a.txt", "b.txt"] {
        fs::write(dir.path().join(name), "one\ntwo\n").unwrap();
    }
    let tag = tag_of("one\ntwo\n");
    let patch = format!("[a.txt#{tag}]\nPUT 1.=1:\n+ONE\n[b.txt#{tag}]\nPUT 1.=1:\n+ONE\n");
    let capture = crate::runtime::execution::Capture::begin();
    let error = edit(&ws, &patch).unwrap_err();
    assert!(error.contains("no read of this file"), "{error}");
    for selector in ["a.txt:1-1", "b.txt:1-1"] {
        assert!(error.contains(selector), "{error}");
    }
    let retry = capture.finish(false).native_edit_retry.unwrap();
    assert_eq!(retry.requirements.len(), 2);
    assert!(!native_edit_retry_ready(&ws, &retry));
    for (path, ready) in [
        ("a.txt:1-1", false),
        ("b.txt:2-2", false),
        ("b.txt:1-1", true),
    ] {
        let read = crate::tools::execute(&ws, "read", &serde_json::json!({"path":path}), 20);
        assert!(!read.is_error, "{}", read.text);
        assert_eq!(native_edit_retry_ready(&ws, &retry), ready, "{path}");
    }
}

#[test]
fn unread_ranges_across_operations_and_files_are_revealed_in_one_retry() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let a = ws.resolve("a.txt").unwrap();
    let b = ws.resolve("b.txt").unwrap();
    let original = "one\ntwo\nthree\nfour\nfive\nsix\n";
    fs::write(&a, original).unwrap();
    fs::write(&b, "other\n").unwrap();
    let tag = ws.store().record(&a, original, &[(1, 1), (3, 3)]);
    let btag = ws.store().record(&b, "other\n", &[]);
    // Reverse anchor order, multiple gaps in one range, and a register whose CUT is unread.
    let patch = format!(
        "[a.txt#{tag}]\nCUT 6.=6 @saved\nPUT 2.=4:\n+replacement\nPUT >1 @saved\n[b.txt#{btag}]\nPUT 1.=1:\n+OTHER\n"
    );
    let capture = crate::runtime::execution::Capture::begin();
    let error = edit(&ws, &patch).unwrap_err();
    let retry = capture.finish(false).native_edit_retry.unwrap();
    assert_eq!(retry.requirements.len(), 2);
    assert!(native_edit_retry_ready(&ws, &retry));
    for row in ["2:two\n", "4:four\n", "6:six\n", "1:other\n"] {
        assert!(error.contains(row), "{error}");
    }
    assert!(!error.contains("5:five"), "{error}");
    assert_eq!(fs::read_to_string(&a).unwrap(), original);
    assert_eq!(fs::read_to_string(&b).unwrap(), "other\n");
    edit(&ws, &patch).unwrap();
    assert_eq!(
        fs::read_to_string(&a).unwrap(),
        "one\nsix\nreplacement\nfive\n"
    );
    assert_eq!(fs::read_to_string(&b).unwrap(), "OTHER\n");
}

#[test]
fn put_from_a_register_cut_later_in_the_same_call_is_refused_not_stale() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let a = ws.resolve("a.txt").unwrap();
    let b = ws.resolve("b.txt").unwrap();
    let c = ws.resolve("c.txt").unwrap();
    fs::write(&a, "one\ntwo\nthree\n").unwrap();
    fs::write(&b, "b\n").unwrap();
    fs::write(&c, "stale\nc\n").unwrap();
    // Fill @x in an earlier call so a stale value exists to be pasted by mistake.
    let ctag = ws.store().record_all(&c, "stale\nc\n");
    edit(&ws, &format!("[c.txt#{ctag}]\nCUT 1.=1 @x\n")).unwrap();
    let original_a = fs::read_to_string(&a).unwrap();
    let tag = ws.store().record_all(&a, &original_a);
    let btag = ws.store().record_all(&b, "b\n");
    let error = edit(
        &ws,
        &format!("[b.txt#{btag}]\nPUT >1 @x\n[a.txt#{tag}]\nCUT 3.=3 @x\n"),
    )
    .unwrap_err();
    assert!(error.contains("put the CUT section first"), "{error}");
    assert_eq!(fs::read_to_string(&a).unwrap(), original_a);
    assert_eq!(fs::read_to_string(&b).unwrap(), "b\n");
    // Authored in CUT-then-PUT order, the same move succeeds.
    edit(
        &ws,
        &format!("[a.txt#{tag}]\nCUT 3.=3 @x\n[b.txt#{btag}]\nPUT >1 @x\n"),
    )
    .unwrap();
    assert_eq!(fs::read_to_string(&b).unwrap(), "b\nthree\n");
}

#[test]
fn invalid_anchors_remain_visible_alongside_unread_previews() {
    for invalid_first in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::new(dir.path()).unwrap();
        let path = ws.resolve("a.txt").unwrap();
        let original = "one\ntwo\nthree\n";
        fs::write(&path, original).unwrap();
        let tag = ws.store().record(&path, original, &[(1, 1)]);
        let invalid = "PUT 99.=99:\n+invalid\n";
        let unread = "PUT 2.=2:\n+TWO\n";
        let operations = if invalid_first {
            format!("{invalid}{unread}")
        } else {
            format!("{unread}{invalid}")
        };
        let patch = format!("[a.txt#{tag}]\n{operations}");
        let capture = crate::runtime::execution::Capture::begin();
        let error = edit(&ws, &patch).unwrap_err();
        assert!(capture.finish(false).native_edit_retry.is_none());
        assert!(
            error.contains("line 99 is beyond the end of the file (3 lines)"),
            "{error}"
        );
        let invalid_line = if invalid_first { 2 } else { 4 };
        assert!(
            error.contains(&format!("line {invalid_line}: a.txt#{tag}")),
            "{error}"
        );
        assert!(error.contains("have not been shown by a read"), "{error}");
        assert!(error.contains("2:two\n"), "{error}");
        assert!(!error.contains("3:three"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        assert_eq!(
            ws.store().witness_flags(&path, original),
            vec![true, true, false]
        );
        // Previewing the unread line does not make an unchanged retry valid.
        let retry = edit(&ws, &patch).unwrap_err();
        assert!(
            retry.contains("line 99 is beyond the end of the file"),
            "{retry}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }
}

#[test]
fn unread_preview_targets_only_omitted_and_clipped_lines() {
    let omitted_start = MISMATCH_MAX_ROWS + 1;
    let last = MISMATCH_MAX_ROWS + 2;
    for (clipped, selector) in [
        (false, format!("{omitted_start}-{last}")),
        (true, format!("2-2,{omitted_start}-{last}")),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::new(dir.path()).unwrap();
        let path = ws.resolve("a.txt").unwrap();
        let original = (1..=last + 1)
            .map(|n| {
                if clipped && n == 2 {
                    format!("{}\n", "x".repeat(PREVIEW_LINE_CAP + 1))
                } else {
                    format!("row {n}\n")
                }
            })
            .collect::<String>();
        fs::write(&path, &original).unwrap();
        let tag = ws.store().record(&path, &original, &[]);
        let patch = format!("[a.txt#{tag}]\nPUT 1.={last}:\n+replacement\n");
        let capture = crate::runtime::execution::Capture::begin();
        let error = edit(&ws, &patch).unwrap_err();
        let retry = capture.finish(false).native_edit_retry.unwrap();
        assert!(!native_edit_retry_ready(&ws, &retry));
        assert!(error.contains("preview truncated"), "{error}");
        let flags = ws.store().witness_flags(&path, &original);
        assert_eq!(flags[1], !clipped);
        assert!(
            flags[..MISMATCH_MAX_ROWS]
                .iter()
                .enumerate()
                .all(|(i, seen)| *seen || (clipped && i == 1))
        );
        assert!(flags[MISMATCH_MAX_ROWS..].iter().all(|seen| !*seen));
        assert_eq!(fs::read_to_string(&path).unwrap(), original);

        let target = error
            .split_once("read the remaining affected ranges: `")
            .and_then(|(_, rest)| rest.split_once('`'))
            .map(|(target, _)| target)
            .unwrap_or_else(|| panic!("no targeted read in {error}"));
        assert_eq!(target, format!("a.txt:{selector}"));
        let read = crate::tools::execute(&ws, "read", &serde_json::json!({"path":target}), 20);
        assert!(!read.is_error, "{}", read.text);
        assert!(native_edit_retry_ready(&ws, &retry));
        assert!(!ws.store().witness_flags(&path, &original)[last]);
        edit(&ws, &patch).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("replacement\nrow {}\n", last + 1)
        );
    }
}

#[test]
fn stale_unread_anchors_do_not_witness_current_lines() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let path = ws.resolve("a.txt").unwrap();
    fs::write(&path, "one\ntwo\nthree\n").unwrap();
    let tag = ws.store().record(&path, "one\ntwo\nthree\n", &[(1, 1)]);
    fs::write(&path, "one\nTWO\nTHREE\n").unwrap();
    let patch = format!("[a.txt#{tag}]\nPUT 2.=2:\n+x\nPUT 3.=3:\n+y\n");
    let capture = crate::runtime::execution::Capture::begin();
    let error = edit(&ws, &patch).unwrap_err();
    let fresh = tag_of("one\nTWO\nTHREE\n");
    assert!(error.contains(&format!("[a.txt#{fresh}]")), "{error}");
    assert!(error.contains("`a.txt:1-3`"), "{error}");
    assert!(capture.finish(false).native_edit_retry.is_none());
    assert_eq!(
        ws.store().witness_flags(&path, "one\nTWO\nTHREE\n"),
        vec![false; 3]
    );
    assert!(edit(&ws, &patch).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "one\nTWO\nTHREE\n");
}

#[test]
fn unknown_snapshot_does_not_hide_other_files_unread_anchors() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let a = ws.resolve("a.txt").unwrap();
    let b = ws.resolve("b.txt").unwrap();
    let text = "one\ntwo\n";
    fs::write(&a, text).unwrap();
    fs::write(&b, text).unwrap();
    let tag = ws.store().record(&b, text, &[(1, 1)]);
    let stale = if tag == "0000" { "FFFF" } else { "0000" };
    let patch = format!("[a.txt#{stale}]\nCUT 1.=1\n[b.txt#{tag}]\nPUT 2.=2:\n+updated\n");
    let capture = crate::runtime::execution::Capture::begin();
    let error = edit(&ws, &patch).unwrap_err();
    assert!(capture.finish(false).native_edit_retry.is_none());
    assert!(error.contains("unknown snapshot tag"), "{error}");
    assert!(error.contains("2:two\n"), "{error}");
    assert_eq!(fs::read_to_string(&a).unwrap(), text);
    assert_eq!(fs::read_to_string(&b).unwrap(), text);
    assert_eq!(ws.store().witness_flags(&a, text), vec![false; 2]);
    assert_eq!(ws.store().witness_flags(&b, text), vec![true; 2]);
}

#[test]
fn stale_unread_hints_group_nearby_windows_and_clamp_to_the_new_end() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let path = ws.resolve("a.txt").unwrap();
    let old = "a\n".repeat(500);
    let current = "b\n".repeat(250);
    fs::write(&path, &current).unwrap();
    let tag = ws.store().record(&path, &old, &[]);
    let patch = format!("[a.txt#{tag}]\nCUT 500.=500\nCUT 5.=5\nCUT 10.=10\n");
    let error = edit(&ws, &patch).unwrap_err();
    assert!(error.contains("`a.txt:1-30,230-250`"), "{error}");
    assert_eq!(fs::read_to_string(&path).unwrap(), current);
}

#[test]
fn stale_remove_names_the_fresh_tag_and_the_range_to_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    fs::write(&path, "a\nb\nc\n").unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let path = ws.resolve("a.txt").unwrap();
    let tag = ws.store().record(&path, "a\nb\nc\n", &[(1, 3)]);
    fs::write(&path, "a\nB\nc\n").unwrap();
    let error = edit(&ws, &format!("[a.txt#{tag}]\nREM\n")).unwrap_err();
    let fresh = tag_of("a\nB\nc\n");
    assert!(error.contains(&format!("[a.txt#{fresh}]")), "{error}");
    assert!(error.contains("`a.txt:1-3`"), "{error}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "a\nB\nc\n");
}

#[test]
fn malformed_tag_recovers_only_from_the_latest_unchanged_snapshot() {
    for bad_tag in ["", "auto", "343"] {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::new(dir.path()).unwrap();
        let path = ws.root().join("a.txt");
        let text = "one\ntwo\nthree\n";
        fs::write(&path, text).unwrap();
        let handle = ws.file_handle("a.txt").unwrap();
        let patch = format!("[{handle}#{bad_tag}]\nPUT 2.=2:\n  TWO\n  more\n");
        let unread = edit(&ws, &patch).unwrap_err();
        assert!(
            unread.contains("no read of this file is recorded"),
            "{unread}"
        );
        ws.store().record(&path, text, &[(2, 2)]);
        let changed = "new\none\ntwo\nthree\n";
        fs::write(&path, changed).unwrap();
        let stale = edit(&ws, &patch).unwrap_err();
        assert!(stale.contains("file has changed"), "{stale}");
        assert_eq!(fs::read_to_string(&path).unwrap(), changed);
        fs::write(&path, text).unwrap();
        let result = edit(&ws, &patch).unwrap();
        assert!(result.contains("repaired malformed header"), "{result}");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "one\n  TWO\n  more\nthree\n"
        );
    }
}

#[test]
fn malformed_tag_requires_witnesses_even_with_seen_checks_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = Workspace::new(dir.path()).unwrap();
    ws.edit_settings.enforce_seen_lines = false;
    let path = ws.root().join("a.txt");
    let text = "one\ntwo\nthree\n";
    fs::write(&path, text).unwrap();
    let tag = ws.store().record(&path, text, &[(1, 1)]);
    let patch = format!("[a.txt#{tag}]\nPUT 1.=1:\n+ONE\n[a.txt#343]\nPUT 2.=3:\n+X\n");
    let err = edit(&ws, &patch).unwrap_err();
    assert!(err.contains("2-3") && err.contains(&tag), "{err}");
    assert_eq!(fs::read_to_string(path).unwrap(), text);
}

#[test]
fn malformed_tag_rejects_a_short_hash_collision_and_file_operations() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let path = ws.root().join("a.txt");
    let (older, latest) = ("one\n95\n", "one\n321\n");
    assert_eq!(tag_of(older), tag_of(latest));
    ws.store().record_all(&path, older);
    ws.store().record_all(&path, latest);
    fs::write(&path, older).unwrap();
    let err = edit(&ws, "[a.txt#343]\nCUT 1.=1").unwrap_err();
    assert!(err.contains("file has changed"), "{err}");
    assert_eq!(fs::read_to_string(&path).unwrap(), older);
    fs::write(&path, latest).unwrap();
    for op in ["REM", "MV b.txt"] {
        let err = edit(&ws, &format!("[a.txt#343]\n{op}")).unwrap_err();
        assert!(err.contains("explicit snapshot tag"), "{err}");
        assert_eq!(fs::read_to_string(&path).unwrap(), latest);
        assert!(!ws.root().join("b.txt").exists());
    }
}

#[test]
fn store_bounds_snapshots_and_unions_seen() {
    let mut store = EditStore::default();
    let path = Path::new("/w/a.txt");
    let tag = store.record(path, "a\nb\nc\n", &[(1, 1)]);
    assert_eq!(store.record(path, "a\nb\nc\n", &[(3, 3)]), tag);
    assert_eq!(
        store.snapshot(path, &tag).unwrap().seen.0,
        vec![(1, 1), (3, 3)]
    );
    for i in 0..SNAPSHOTS_PER_FILE + 3 {
        store.record(path, &format!("v{i}\n"), &[]);
    }
    assert_eq!(store.files[path].len(), SNAPSHOTS_PER_FILE);
    assert!(
        store.snapshot(path, &tag).is_none(),
        "oldest snapshot evicted"
    );
    for i in 0..MAX_FILES + 5 {
        store.record(Path::new(&format!("/w/f{i}")), "x\n", &[]);
    }
    assert_eq!(store.files.len(), MAX_FILES);
    store.forget(Path::new("/w/f70"));
    assert!(!store.files.contains_key(Path::new("/w/f70")));
}

#[test]
fn new_versions_keep_witnesses_only_for_unchanged_lines() {
    let mut store = EditStore::default();
    let path = Path::new("/w/a.txt");
    store.record(path, "a\nb\nc\nd\n", &[(1, 3)]);
    // Another writer inserts a first line and changes `b`; only `d` is displayed afterwards.
    let after = "new\na\nB\nc\nd\n";
    store.record(path, after, &[(5, 5)]);
    assert_eq!(
        store.witness_flags(path, after),
        vec![false, true, false, true, true]
    );
    // A rewrite too different to map carries nothing.
    let rewrite = "x\ny\nz\n";
    store.record(path, rewrite, &[]);
    assert_eq!(store.witness_flags(path, rewrite), vec![false; 3]);
    // Notebook projections stay pinned to their raw revision.
    let notebook = Path::new("/w/a.ipynb");
    store.record_version(notebook, "x = 1\n", Some([1; 32]), &[(1, 1)]);
    store.record_version(notebook, "x = 1\ny = 2\n", Some([2; 32]), &[]);
    assert_eq!(
        store.witness_flags_version(notebook, "x = 1\ny = 2\n", Some([2; 32])),
        vec![false, false]
    );
}

#[test]
fn returning_to_a_retained_version_keeps_intervening_unchanged_witnesses() {
    let mut store = EditStore::default();
    let path = Path::new("/w/a.txt");
    let original = "one\ntwo\nthree\nfour\n";
    let changed = "one\ntwo\nthree\nFOUR\n";
    store.record(path, original, &[(1, 1)]);
    store.record(path, changed, &[(2, 2), (4, 4)]);
    // Another writer restores the original version; only line 3 is reread.
    store.record(path, original, &[(3, 3)]);
    assert_eq!(
        store.witness_flags(path, original),
        vec![true, true, true, false],
        "unchanged line 2 was displayed; changed line 4 was not"
    );
}

#[test]
fn edit_after_another_writer_keeps_lines_seen_before_the_change() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let path = ws.resolve("a.txt").unwrap();
    fs::write(&path, "one\ntwo\nthree\nfour\n").unwrap();
    ws.store()
        .record(&path, "one\ntwo\nthree\nfour\n", &[(1, 4)]);
    // Another session changes line 4; the model reads only that line of the new version.
    let changed = "one\ntwo\nthree\nFOUR\n";
    fs::write(&path, changed).unwrap();
    let tag = ws.store().record(&path, changed, &[(4, 4)]);
    edit(&ws, &format!("[a.txt#{tag}]\nPUT 2.=2:\n+TWO\n")).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "one\nTWO\nthree\nFOUR\n"
    );
    // A line changed by the other writer and never displayed still needs a read.
    fs::write(&path, "one\nTWO\nTHREE\nFOUR\n").unwrap();
    let tag = ws.store().record(&path, "one\nTWO\nTHREE\nFOUR\n", &[]);
    let error = edit(&ws, &format!("[a.txt#{tag}]\nPUT 3.=3:\n+3\n")).unwrap_err();
    assert!(error.contains("have not been shown by a read"), "{error}");
}

#[test]
fn resume_rehydrates_witnesses_from_a_multi_path_read() {
    // Benchmark follow-up turns run in a new process: a `paths` read from the previous turn must
    // still count as read, or the first edit is refused with "no read of this file is recorded".
    let dir = tempfile::tempdir().unwrap();
    let first = Workspace::new(dir.path()).unwrap();
    fs::create_dir(dir.path().join("pkg")).unwrap();
    fs::write(dir.path().join("a.py"), "x = 1\ny = 2\n").unwrap();
    fs::write(dir.path().join("b.py"), "def f():\n    return 1\n").unwrap();
    // `widen: false` keeps `b.py:1-1` exact; by default it would widen to the whole `def f`.
    let args = serde_json::json!({"paths": ["pkg", "a.py", "b.py:1-1"], "widen": false});
    let read = crate::tools::execute(&first, "read", &args, 20);
    assert!(!read.is_error, "{}", read.text);
    let tag_a = tag_of("x = 1\ny = 2\n");
    let tag_b = tag_of("def f():\n    return 1\n");

    let resumed = Workspace::new(dir.path()).unwrap();
    let refused = edit(&resumed, &format!("[a.py#{tag_a}]\nPUT 2.=2:\n+y = 3\n")).unwrap_err();
    assert!(
        refused.contains("no read of this file is recorded")
            && refused.contains("a.py:START-END")
            && refused.contains("fresh [path#TAG] header"),
        "{refused}"
    );
    rehydrate(&resumed, [("read", &args, read.text.as_str())]);
    edit(&resumed, &format!("[a.py#{tag_a}]\nPUT 2.=2:\n+y = 3\n")).unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("a.py")).unwrap(),
        "x = 1\ny = 3\n"
    );
    // Only the rows that read returned are witnesses: line 2 of b.py was never shown.
    let unseen = edit(
        &resumed,
        &format!("[b.py#{tag_b}]\nPUT 2.=2:\n+    return 2\n"),
    )
    .unwrap_err();
    assert!(unseen.contains("have not been shown"), "{unseen}");
    assert_eq!(
        fs::read_to_string(dir.path().join("b.py")).unwrap(),
        "def f():\n    return 1\n"
    );
}

#[test]
fn check_version_ranges_names_the_unseen_span_and_the_targeted_retry() {
    let mut store = EditStore::default();
    let path = Path::new("/w/a.txt");
    let lf = "one\ntwo\nthree\n";
    store.record(path, lf, &[(1, 1)]);
    store
        .check_version_ranges(path, lf, None, &[(1, 1)])
        .unwrap();
    let err = store
        .check_version_ranges(path, lf, None, &[(1, 3)])
        .unwrap_err();
    assert!(
        err.contains("/w/a.txt lines 2-3 were not displayed in full"),
        "{err}"
    );
    assert!(err.contains("read `/w/a.txt:2-3` first"), "{err}");
    assert!(
        err.contains("for a hashline edit, retry with the fresh [path#TAG] header"),
        "{err}"
    );
    assert!(
        err.contains("otherwise retry the edit after the refreshed read"),
        "{err}"
    );
    let lf = "one\ntwo\nthree\nfour\nfive\nsix\n";
    store.record(path, lf, &[(1, 1), (3, 3)]);
    let err = store
        .check_version_ranges(path, lf, None, &[(6, 6), (1, 4), (2, 4)])
        .unwrap_err();
    assert!(err.contains("read `/w/a.txt:2-2,4-4,6-6` first"), "{err}");
}

#[test]
fn check_version_ranges_without_a_matching_witness_asks_for_a_targeted_read() {
    let mut store = EditStore::default();
    let path = Path::new("/w/a.txt");
    let lf = "one\ntwo\n";
    store.record(path, lf, &[(1, 2)]);
    // Different text, and the same text under a different revision, both lack a witness.
    for (text, revision) in [("other\n", None), (lf, Some([7u8; 32]))] {
        let err = store
            .check_version_ranges(path, text, revision, &[(1, 1)])
            .unwrap_err();
        assert!(
            err.contains("/w/a.txt has no current source/read witness"),
            "{err}"
        );
        assert!(!err.contains("memory pressure"), "{err}");
        assert!(
            err.contains("targeted read such as `/w/a.txt:1-1`"),
            "{err}"
        );
        assert!(
            err.contains("for a hashline edit, retry with the fresh [path#TAG] header"),
            "{err}"
        );
        assert!(
            err.contains("otherwise retry the edit after the refreshed read"),
            "{err}"
        );
    }
    let unknown = Path::new("/w/never.txt");
    let err = store
        .check_version_ranges(unknown, lf, None, &[(1, 1)])
        .unwrap_err();
    assert!(
        err.contains("/w/never.txt has no current source/read witness"),
        "{err}"
    );
}

#[test]
fn unread_and_stale_headers_direct_a_targeted_read_and_fresh_header() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    fs::write(dir.path().join("a.py"), "x = 1\ny = 2\n").unwrap();
    fs::write(dir.path().join("b.py"), "p\n").unwrap();
    // Never read: the header matches the current file, so the no-read branch fires.
    let unread = edit(
        &ws,
        &format!("[a.py#{}]\nPUT 2.=2:\n+y = 3\n", tag_of("x = 1\ny = 2\n")),
    )
    .unwrap_err();
    assert!(
        unread.contains("no read of this file is recorded"),
        "{unread}"
    );
    assert!(unread.contains("a.py:START-END"), "{unread}");
    assert!(unread.contains("fresh [path#TAG] header"), "{unread}");
    // Read b.py, then send a header for other content: the header is stale.
    let args = serde_json::json!({"paths": ["b.py"]});
    let read = crate::tools::execute(&ws, "read", &args, 20);
    assert!(!read.is_error, "{}", read.text);
    let stale = edit(
        &ws,
        &format!("[b.py#{}]\nPUT 1.=1:\n+q\n", tag_of("other\n")),
    )
    .unwrap_err();
    assert!(stale.contains("unknown snapshot tag"), "{stale}");
    assert!(stale.contains("b.py:START-END"), "{stale}");
    assert!(stale.contains("fresh [path#TAG] header"), "{stale}");
    assert_eq!(fs::read_to_string(dir.path().join("b.py")).unwrap(), "p\n");
}

#[test]
fn a_wide_search_page_cannot_evict_the_files_the_model_read() {
    let mut store = EditStore::default();
    let read = std::path::PathBuf::from("/w/read.rs");
    store.record_all(&read, "fn read() {}\n");
    // One grep page touching more files than the store holds.
    for index in 0..MAX_FILES + 50 {
        store.record_search(
            &std::path::PathBuf::from(format!("/w/hit{index}.rs")),
            "needle\n",
            &[(1, 1)],
        );
    }
    assert!(store.files.contains_key(&read), "the read witness survives");
    // Even a store full of read witnesses keeps them all when a search hit arrives.
    let mut full = EditStore::default();
    for index in 0..MAX_FILES {
        full.record_all(
            &std::path::PathBuf::from(format!("/w/read{index}.rs")),
            "x\n",
        );
    }
    full.record_search(
        &std::path::PathBuf::from("/w/hit.rs"),
        "needle\n",
        &[(1, 1)],
    );
    assert!(
        full.files
            .contains_key(&std::path::PathBuf::from("/w/read0.rs"))
    );
    assert!(store.lru.len() <= MAX_FILES);
    // Searching a file the model already read refreshes it like any other observation.
    store.record_search(&read, "fn read() {}\n", &[(1, 1)]);
    assert_eq!(store.lru.last(), Some(&read));
}

#[test]
fn an_oversized_first_line_is_clipped_instead_of_reported_as_an_empty_range() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let long = "x".repeat(3000);
    let text = format!("a\n{long}\nb\nc\n");
    std::fs::write(dir.path().join("f.rs"), &text).unwrap();
    let budget = 628; // 500 bytes for rows, plus metadata
    let out = read_navigation(&ws, "f.rs", 2, 3, budget).unwrap();
    assert!(!out.contains("no lines in that range"), "{out}");
    assert!(out.contains("\n2:xxx"), "{out}");
    assert!(out.contains("…[line truncated]"), "{out}");
    assert!(out.contains("continue with `f.rs:3-`"), "{out}");
    // A clipped row is not an edit witness.
    let abs = ws.resolve("f.rs").unwrap();
    assert!(!ws.store().witness_flags(&abs, &text)[1]);
    // With no room for even a clipped row, the result says why rather than "empty range".
    let tiny = read_navigation(&ws, "f.rs", 2, 3, 138).unwrap();
    assert!(
        tiny.contains("line 2 does not fit the remaining output budget"),
        "{tiny}"
    );
}

#[test]
fn excerpt_boundary_read_targets_only_unseen_neighbors_without_witnessing_them() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let path = ws.root().join("a.txt");
    let source = "one\ntwo\nthree\nfour\nfive\n";
    fs::write(&path, source).unwrap();
    let read = |path| crate::tools::execute(&ws, "read", &serde_json::json!({"path":path}), 20);
    let excerpt = read("a.txt:2-3");
    assert!(excerpt.text.contains("`a.txt:1-1,4-4`"), "{}", excerpt.text);
    let seen = |n| super::super::editing::seen_guard(&ws, &path, source, &[(n, n)]).is_ok();
    assert!(!seen(1) && seen(2) && seen(3) && !seen(4));
    let next = read("a.txt:4-4");
    assert!(next.text.contains("`a.txt:5-5`"), "{}", next.text);
    assert!(!seen(1) && seen(4) && !seen(5));
    assert!(!read("a.txt:1-1,4-4").is_error);
    assert!(seen(1) && seen(4) && !seen(5));
}

#[test]
fn a_budget_cut_inside_a_span_reports_the_rows_already_shown() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let text: String = (0..10).map(|_| format!("{}\n", "x".repeat(40))).collect();
    std::fs::write(dir.path().join("f.rs"), &text).unwrap();
    // Room for three 43-byte rows ("N:" + 40 chars + newline), not a fourth.
    let budget = 278; // 150 bytes for rows, plus metadata
    let out = read(&ws, "f.rs", &Selector::default(), 1, 10, budget).unwrap();
    assert!(out.contains("\n3:"), "{out}");
    assert!(!out.contains("\n4:"), "{out}");
    assert!(
        out.contains(
            "[output truncated at the byte budget after line 3 of 10; continue with `f.rs:4-`]"
        ),
        "{out}"
    );
    assert!(!out.contains("does not fit"), "{out}");
}

#[test]
fn insertion_gap_is_witnessed_by_either_side_of_it() {
    // (operation, seen ranges, expected result). The gap is witnessed by its anchor line or by
    // the line across it; replacements keep the strict rule (see the refusal test below).
    let original = "one\ntwo\nthree\nfour\n";
    let cases = [
        ("PUT >2:\n+X\n", vec![(3, 3)], "one\ntwo\nX\nthree\nfour\n"),
        ("PUT <3:\n+X\n", vec![(2, 2)], "one\ntwo\nX\nthree\nfour\n"),
        ("PUT >2:\n+X\n", vec![(2, 2)], "one\ntwo\nX\nthree\nfour\n"),
        ("PUT <1:\n+X\n", vec![(1, 1)], "X\none\ntwo\nthree\nfour\n"),
        ("PUT >4:\n+X\n", vec![(4, 4)], "one\ntwo\nthree\nfour\nX\n"),
    ];
    for (operation, seen, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, original).unwrap();
        let ws = Workspace::new(dir.path()).unwrap();
        let path = ws.resolve("a.txt").unwrap();
        let tag = ws.store().record(&path, original, &seen);
        edit(&ws, &format!("[a.txt#{tag}]\n{operation}")).unwrap_or_else(|e| {
            panic!("{operation:?} with seen {seen:?} should be witnessed: {e}")
        });
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            expected,
            "{operation:?}"
        );
    }
}

#[test]
fn insertion_gap_with_no_shown_side_is_still_refused() {
    let original = "one\ntwo\nthree\nfour\n";
    // Gap between 2 and 3 with lines 2 and 3 both unshown. The refusal names the anchor line.
    let cases = [("PUT >2:\n+X\n", "2:two"), ("PUT <3:\n+X\n", "3:three")];
    for (operation, shown) in cases {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, original).unwrap();
        let ws = Workspace::new(dir.path()).unwrap();
        let path = ws.resolve("a.txt").unwrap();
        let tag = ws.store().record(&path, original, &[(1, 1), (4, 4)]);
        let error = edit(&ws, &format!("[a.txt#{tag}]\n{operation}")).expect_err(operation);
        assert!(
            error.contains("have not been shown"),
            "{operation:?}: {error}"
        );
        assert!(error.contains(shown), "{operation:?}: {error}");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            original,
            "{operation:?}"
        );
    }
}

#[test]
fn replacement_of_a_partly_shown_range_is_still_refused() {
    let original = "one\ntwo\nthree\nfour\n";
    // Line 2 is shown, line 3 is not: each replacement touches an unshown line. A refusal reveals
    // the unshown rows and counts them as read, so every operation gets a fresh snapshot.
    for operation in ["PUT 2.=3:\n+X\n", "CUT 2.=3\n"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, original).unwrap();
        let ws = Workspace::new(dir.path()).unwrap();
        let path = ws.resolve("a.txt").unwrap();
        let tag = ws.store().record(&path, original, &[(2, 2)]);
        let error = edit(&ws, &format!("[a.txt#{tag}]\n{operation}")).expect_err(operation);
        assert!(
            error.contains("have not been shown"),
            "{operation:?}: {error}"
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            original,
            "{operation:?}"
        );
    }
}

#[test]
fn hashline_accepts_dash_and_dot_ranges_and_tagless_headers_and_fences_and_missing_colon() {
    // 1. Dash, `..`, and `..=` ranges match `.=` ranges.
    for target in ["2-4", "2..4", "2..=4"] {
        assert_eq!(
            parse_anchor(target).unwrap(),
            Anchor::Range(2, 4),
            "{target}"
        );
    }

    // 2. Tagless `[path]` header recovers from unchanged snapshot with witnessed lines.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.js");
    let original = "/**\n * doc\n */\nconst arr = [\n  1,\n];\n";
    fs::write(&path, original).unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    read(&ws, "sample.js", &Selector::default(), 1, 50, 64 * 1024).unwrap();

    // 3. Fenced patch + missing `:` + unprefixed body with indented `*`, `-`, and `[a, b]`.
    let patch = concat!(
        "```diff\n",
        "[sample.js]\n",
        "PUT 1-6\n",
        "/**\n",
        " * updated doc\n",
        " */\n",
        "const [a, b] = [\n",
        "  -1,\n",
        "];\n",
        "```\n",
    );
    let out = edit(&ws, patch).unwrap();
    assert!(out.contains("repaired malformed header"), "{out}");
    assert!(out.contains("inferred missing `:`"), "{out}");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "/**\n * updated doc\n */\nconst [a, b] = [\n  -1,\n];\n"
    );

    // 4. Tagless header still refuses unread or changed files.
    fs::write(&path, "changed externally\n").unwrap();
    let err = edit(&ws, "[sample.js]\nPUT 1.=1:\n+x\n").unwrap_err();
    assert!(err.contains("file has changed"), "{err}");
}

#[test]
fn plus_prefixed_live_section_header_is_refused_instead_of_written_as_source() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let a = ws.resolve("a.txt").unwrap();
    let b = ws.resolve("b.txt").unwrap();
    fs::write(&a, "one\ntwo\n").unwrap();
    fs::write(&b, "other\n").unwrap();
    let tag = ws.store().record(&a, "one\ntwo\n", &[(1, 2)]);
    let btag = ws.store().record(&b, "other\n", &[(1, 1)]);
    let unchanged = || {
        assert_eq!(fs::read_to_string(&a).unwrap(), "one\ntwo\n");
        assert_eq!(fs::read_to_string(&b).unwrap(), "other\n");
    };

    // A second section whose header and operations all carry `+` would become rows of a.txt.
    let prefixed = format!("[a.txt#{tag}]\nPUT >2:\n+three\n+[b.txt#{btag}]\n+PUT 1.=1:\n+OTHER\n");
    let error = edit(&ws, &prefixed).unwrap_err();
    assert!(error.contains("line 4:"), "{error}");
    assert!(error.contains(&format!("[b.txt#{btag}]")), "{error}");
    assert!(error.contains("without the `+`"), "{error}");
    unchanged();

    // Only the header carries `+`: its operations would otherwise apply to a.txt at b.txt's lines.
    let header_only =
        format!("[a.txt#{tag}]\nPUT >2:\n+three\n+[b.txt#{btag}]\nPUT 1.=1:\n+OTHER\n");
    let error = edit(&ws, &header_only).unwrap_err();
    assert!(error.contains("line 4:"), "{error}");
    unchanged();

    // Text about the patch format stays writable: no snapshot of that file and tag was read,
    // or the live header is followed by ordinary content rather than an operation.
    let documented = format!(
        "[a.txt#{tag}]\nPUT >2:\n+[src/main.rs#3FA9]\n+PUT 4.=4:\n+[b.txt#{btag}]\n+names b.txt\n"
    );
    edit(&ws, &documented).unwrap();
    assert_eq!(
        fs::read_to_string(&a).unwrap(),
        format!("one\ntwo\n[src/main.rs#3FA9]\nPUT 4.=4:\n[b.txt#{btag}]\nnames b.txt\n")
    );
    assert_eq!(fs::read_to_string(&b).unwrap(), "other\n");
}

/// The middle of a block the model just sent is named, not repeated, and stays editable in this
/// session and after the session is resumed from its history.
#[test]
fn a_sent_block_is_named_by_range_and_stays_editable() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let path = ws.root().join("a.txt");
    fs::write(&path, "one\ntwo\nthree\nfour\n").unwrap();
    let tag = ws.store().record_all(&path, "one\ntwo\nthree\nfour\n");
    let input = format!("[a.txt#{tag}]\nPUT 2.=2:\n+A\n+B\n+C\n+D\n+E\n");
    let output = edit_output_with(
        &ws,
        &input,
        true,
        &super::super::editing::Execution::default(),
    )
    .unwrap();
    let history = crate::tools::surface::outcome::message_for("edit", "call", &output);
    let model = history["content"].as_str().unwrap();
    assert!(
        model.contains("1:one\n2:A\n… lines 3-5 are as you sent them\n6:E\n7:three\n8:four\n"),
        "{model}"
    );
    assert!(!model.contains("change preview"), "{model}");
    assert!(output.text.contains("+C\n"), "clients keep the diff");

    let after = "one\nA\nB\nC\nD\nE\nthree\nfour\n";
    let fresh = tag_of(after);
    let change = format!("[a.txt#{fresh}]\nPUT 4.=4:\n+again\n");
    let args = serde_json::json!({"input": input});

    let resumed = Workspace::new(dir.path()).unwrap();
    rehydrate(&resumed, [("edit", &args, output.text.as_str())]);
    edit(&resumed, &change).unwrap();
    let edited = after.replace("C\n", "again\n");
    assert_eq!(fs::read_to_string(&path).unwrap(), edited);

    // A gap proves nothing for another revision, or when it does not continue the shown rows.
    fs::write(&path, after).unwrap();
    for forged in [
        output
            .text
            .replace("Source raw SHA256:", "Source raw SHA256:0"),
        output.text.replace("2:A\n", ""),
    ] {
        let resumed = Workspace::new(dir.path()).unwrap();
        rehydrate(&resumed, [("edit", &args, forged.as_str())]);
        assert!(edit(&resumed, &change).is_err(), "{forged}");
        assert_eq!(fs::read_to_string(&path).unwrap(), after);
    }
    edit(&ws, &change).unwrap();
}

/// Rows whose text may differ from what was sent are shown in full.
#[test]
fn a_corrected_block_is_shown_in_full() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let path = ws.root().join("a.txt");
    fs::write(&path, "one\ntwo\n").unwrap();
    let tag = ws.store().record_all(&path, "one\ntwo\n");
    let text = edit(
        &ws,
        &format!("[a.txt#{tag}]\nPUT 2.=2:\n+A\nB\n+C\n+D\n+E\n"),
    )
    .unwrap();
    assert!(text.contains("had no `+` prefix"), "{text}");
    assert!(text.contains("3:B\n4:C\n5:D\n"), "{text}");
    assert!(!text.contains("as you sent them"), "{text}");
}
