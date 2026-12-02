use super::*;

#[test]
fn code_context_returns_bounded_revision_citations_without_a_model() {
    let (dir, ws) = crate::tools::testkit::workspace();
    for name in ["a.rs", "b.rs"] {
        fs::write(
            dir.path().join(name),
            "// first line\nfn reconnect_network() {}\n",
        )
        .unwrap();
    }
    let config = Config::default();
    let tool = tools(&config).remove(0);
    let ctx = ToolContext {
        workspace: &ws,
        config: &config,
        mutation_authorizer: None,
        confirm: None,
    };
    let args = json!({"query":"reconnect network", "mode":"code_context", "limit":1});
    assert!(!tool.needs_approval(&args));
    assert!(semantic_request(&ws, &args).unwrap().is_none());
    let output = tool.call(&ctx, &args);
    assert!(!output.is_error, "{}", output.text);
    let data = output.data.unwrap();
    assert_eq!(data["find"]["mode"], "code_context");
    assert_eq!(data["find"]["complete"], false);
    let rows = data["find"]["shown"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["start"], 2);
    assert_eq!(rows[0]["end"], 2);
    let path = rows[0]["path"].as_str().unwrap();
    let sha = rows[0]["source_sha256"].as_str().unwrap();
    assert!(output.text.contains(&format!("{path}:2-2")));
    assert!(!output.text.contains(&format!("source_sha256={sha}")));
    assert!(output.text.contains(&format!("[Source raw SHA256:{sha}]")));
    assert!(output.text.contains("2:fn reconnect_network() {}"));
    let mut invalid = args;
    invalid["ranking"] = json!("semantic");
    assert!(semantic_request(&ws, &invalid).is_err());
    assert!(tool.call(&ctx, &invalid).is_error);
}

#[test]
fn lexical_find_metadata_separates_complete_absence_from_capped_rows() {
    let (dir, ws) = crate::tools::testkit::workspace();
    fs::write(dir.path().join("a.rs"), "fn reconnect_network() {}\n").unwrap();
    fs::write(dir.path().join("b.rs"), "fn reconnect_network_again() {}\n").unwrap();

    let absent = find_result(&ws, &json!({"query":"zzz_absent_token"})).unwrap();
    assert!(
        absent.text.contains("No matching evidence."),
        "{}",
        absent.text
    );
    assert_eq!(absent.data["find"]["capped"], false, "{}", absent.data);
    assert_eq!(absent.data["find"]["shown"], json!([]), "{}", absent.data);
    assert_eq!(absent.data["find"]["complete"], true, "{}", absent.data);

    // A binary file is skipped, not searched: an empty result is then partial, not absent.
    fs::write(dir.path().join("blob.bin"), b"\0\0\x01reconnect\0").unwrap();
    let skipped = find_result(&ws, &json!({"query":"zzz_absent_token"})).unwrap();
    assert_eq!(skipped.data["find"]["complete"], false, "{}", skipped.data);
    fs::remove_file(dir.path().join("blob.bin")).unwrap();

    let capped = find_result(&ws, &json!({"query":"reconnect network", "limit":1})).unwrap();
    assert_eq!(capped.data["find"]["capped"], true, "{}", capped.data);
    assert_eq!(capped.data["find"]["complete"], false, "{}", capped.data);
    let shown = capped.data["find"]["shown"].as_array().unwrap();
    assert_eq!(shown.len(), 1, "{}", capped.data);
    // Structured revisions name the same rows the model reads, never a different digest. Rows keep
    // the digest out of their visible text; the excerpt header shows it for the same revision.
    let sha = shown[0]["source_sha256"].as_str().unwrap();
    assert!(
        capped.text.contains(&format!("[Source raw SHA256:{sha}]")),
        "{}",
        capped.text
    );

    let full = find_result(&ws, &json!({"query":"reconnect network", "limit":10})).unwrap();
    assert_eq!(full.data["find"]["capped"], false, "{}", full.data);
    assert_eq!(
        full.data["find"]["shown"].as_array().unwrap().len(),
        2,
        "{}",
        full.data
    );
    assert_eq!(full.data["find"]["complete"], true, "{}", full.data);
}

#[test]
fn broad_lexical_find_keeps_file_rows_and_prints_source_within_budget() {
    let (dir, ws) = crate::tools::testkit::workspace();
    for i in 0..65 {
        fs::write(
            dir.path().join(format!("worker_{i:02}.rs")),
            format!("// restore journal {}\n", "context ".repeat(42)),
        )
        .unwrap();
    }
    let args = json!({"query":"restore journal", "limit":65, "related":false});
    let found = find_result(&ws, &args).unwrap();
    let (_, excerpts) = found
        .text
        .split_once(SOURCE_SECTION)
        .expect("numbered source");
    assert!(excerpts.contains("[worker_00.rs#"));
    assert!(excerpts.contains("1:// restore journal "));
    assert!(found.text.len() <= MAX_OUTPUT);
    let shown = found.data["find"]["shown"].as_array().unwrap();
    assert!(shown.len() >= 45, "only {} result rows", shown.len());
    for (i, row) in shown.iter().enumerate() {
        let path = format!("worker_{i:02}.rs");
        assert_eq!(row["path"], path);
        assert!(found.text.contains(&format!("\n{path}:1-1 score=")));
    }
    // Rows without per-row digests are small enough that all 65 may fit; any omission is capped.
    let all = shown.len() == 65;
    assert_eq!(found.data["find"]["capped"], !all);
    assert_eq!(found.data["find"]["complete"], all);
}

#[test]
fn lexical_find_saves_excerpt_space_for_later_files() {
    let (dir, ws) = crate::tools::testkit::workspace();
    for i in 0..65 {
        let mut source = format!("fn restore_journal_{i:02}() {{\n");
        source.push_str(&format!("    // {}\n", "context ".repeat(60)).repeat(12));
        source.push_str("}\n");
        fs::write(dir.path().join(format!("worker_{i:02}.rs")), source).unwrap();
    }
    let args = json!({"query":"restore journal", "limit":65, "related":false});
    let found = find_result(&ws, &args).unwrap();
    for path in ["worker_00.rs", "worker_01.rs", "worker_02.rs"] {
        assert!(
            found.text.contains(&format!("[{path}#")),
            "missing excerpt for {path}"
        );
    }
    assert!(found.text.contains("1:fn restore_journal_02() {\n"));
    assert!(found.text.len() <= MAX_OUTPUT);
    let resumed = Workspace::new(dir.path()).unwrap();
    crate::tools::edit::hashline::rehydrate(&resumed, [("find", &args, found.text.as_str())]);
    let source = fs::read_to_string(dir.path().join("worker_02.rs")).unwrap();
    let tag = crate::tools::edit::hashline::tag_of(&source);
    let unseen = format!("[worker_02.rs#{tag}]\nPUT 13.=13:\n+    // unseen\n");
    assert!(crate::tools::edit::hashline::edit(&resumed, &unseen).is_err());
    let shown = format!("[worker_02.rs#{tag}]\nPUT 1.=1:\n+fn restore_journal() {{\n");
    crate::tools::edit::hashline::edit(&resumed, &shown).unwrap();
}

#[test]
fn lexical_top_excerpt_continues_past_short_ranked_span() {
    let (dir, ws) = crate::tools::testkit::workspace();
    fs::write(
        dir.path().join("primary.rs"),
        "fn restore() {\n    open_journal();\n    replay_records();\n}\n",
    )
    .unwrap();
    fs::write(dir.path().join("secondary.rs"), "fn fallback() {}\n").unwrap();
    let hits = [("primary.rs", 1, 2, ""), ("secondary.rs", 1, 1, "")];
    let (text, files) =
        render_source_section(&ws, &hits, SOURCE_BYTES, true, false, |_, start, end| {
            (start, end)
        });
    assert_eq!(files, 2);
    assert!(text.contains("3:    replay_records();\n"));
    assert!(text.contains("1:fn fallback() {}\n"));
    assert!(text.len() <= SOURCE_BYTES);
    let sequential = source_section(&ws, &hits, SOURCE_BYTES);
    assert!(!sequential.contains("3:    replay_records();\n"));
}

#[test]
fn lexical_find_uses_spare_bytes_for_a_fourth_editable_excerpt() {
    let (dir, ws) = crate::tools::testkit::workspace();
    for name in ["a.py", "b.py", "c.py", "d.py"] {
        fs::write(
            dir.path().join(name),
            format!("def compute_total():\n{}", "    value = 1\n".repeat(44)),
        )
        .unwrap();
    }
    let args = json!({"query":"compute_total"});
    let found = find_result(&ws, &args).unwrap();
    let explicit = find_result(&ws, &json!({"query":"compute_total", "related":false})).unwrap();
    assert_eq!(
        found.text.split_once(SOURCE_SECTION).map(|(_, rows)| rows),
        explicit
            .text
            .split_once(SOURCE_SECTION)
            .map(|(_, rows)| rows),
    );
    assert_eq!(found.data, explicit.data);
    let paths = source_targets(&ws, &args, &found.text);
    assert_eq!(paths, ["a.py", "b.py", "c.py", "d.py"], "{}", found.text);
    assert_eq!(source_paths(&ws, &found.text), ["a.py", "b.py", "c.py"]);
    assert!(found.text.len() <= MAX_OUTPUT);

    let resumed = Workspace::new(dir.path()).unwrap();
    crate::tools::edit::hashline::rehydrate(&resumed, [("find", &args, found.text.as_str())]);
    let source = fs::read_to_string(dir.path().join("d.py")).unwrap();
    let tag = crate::tools::edit::hashline::tag_of(&source);
    let unseen = format!("[d.py#{tag}]\nPUT 41.=41:\n+    value = 2\n");
    let refused = crate::tools::edit::hashline::edit(&resumed, &unseen).unwrap_err();
    assert!(refused.contains("have not been shown"), "{refused}");
    let shown = format!("[d.py#{tag}]\nPUT 2.=2:\n+    value = 2\n");
    crate::tools::edit::hashline::edit(&resumed, &shown).unwrap();
    assert!(
        fs::read_to_string(dir.path().join("d.py"))
            .unwrap()
            .starts_with("def compute_total():\n    value = 2\n")
    );
}

#[test]
fn spare_vue_find_excerpt_preserves_screening_and_restores_only_returned_rows() {
    let (dir, ws) = crate::tools::testkit::workspace();
    let ws = ws.with_edit_mode(crate::config::types::EditMode::Hashline);
    let path = "Messages.vue";
    let source = format!(
        "<script setup>\nconst sendGreeting = () => 'hi'\n{}</script>\n",
        "// note\n".repeat(44)
    );
    fs::write(dir.path().join(path), &source).unwrap();
    let args = json!({"query":"sendGreeting"});
    let result = find(&ws, &args).unwrap();
    assert_eq!(source_targets(&ws, &args, &result), [path], "{result}");
    assert!(source_paths(&ws, &result).is_empty());
    let exact = json!({"query":"sendGreeting", "mode":"exact"});
    assert!(source_targets(&ws, &exact, &find(&ws, &exact).unwrap()).is_empty());
    let resumed = Workspace::new(dir.path()).unwrap();
    crate::tools::edit::hashline::rehydrate(&resumed, [("find", &args, result.as_str())]);
    let tag = crate::tools::edit::hashline::tag_of(&source);
    let error = crate::tools::edit::hashline::edit(
        &resumed,
        &format!("[{path}#{tag}]\nPUT 44.=44:\n+// unseen\n"),
    )
    .unwrap_err();
    assert!(error.contains("have not been shown"), "{error}");
    crate::tools::edit::hashline::edit(
        &resumed,
        &format!("[{path}#{tag}]\nPUT 2.=2:\n+const sendGreeting = () => 'hello'\n"),
    )
    .unwrap();
    assert!(
        fs::read_to_string(dir.path().join(path))
            .unwrap()
            .contains("=> 'hello'")
    );
    fs::write(
        dir.path().join(path),
        format!("{source}// key = 'sk-abcdefghijklmnopqrstuvwxyz123456'\n"),
    )
    .unwrap();
    let screened = find(&ws, &args).unwrap();
    assert!(
        source_targets(&ws, &args, &screened).is_empty(),
        "{screened}"
    );
}

#[test]
fn behavior_terms_fold_common_word_forms() {
    assert_eq!(stem("persisted"), stem("persists"));
    assert_eq!(stem("persisting"), stem("persist"));
    assert_eq!(stem("stopped"), "stop");
    assert_eq!(stem("queries"), "query");
    assert_eq!(stem("class"), "class");
    assert_eq!(stem("v2s"), "v2s");
    let (dir, ws) = crate::tools::testkit::workspace();
    fs::write(
        dir.path().join("store.rs"),
        "fn save() {\n    persist_chat_binding();\n}\n",
    )
    .unwrap();
    let out = find(&ws, &json!({"query":"persisted chats", "related":false})).unwrap();
    assert!(out.contains("store.rs:"), "{out}");
}

#[test]
fn behavior_ranks_source_above_prose_and_tests_unless_asked() {
    let (dir, ws) = crate::tools::testkit::workspace();
    let line = "reconnect the network session after timeout\n";
    fs::write(dir.path().join("CHANGELOG.md"), line.repeat(3)).unwrap();
    fs::write(
        dir.path().join("net_tests.rs"),
        format!("// {line}").repeat(3),
    )
    .unwrap();
    fs::write(dir.path().join("net.rs"), format!("// {line}")).unwrap();
    let first = |query: &str| {
        let found = find_result(&ws, &json!({"query":query, "related":false})).unwrap();
        found.data["find"]["shown"][0]["path"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(first("reconnect network session"), "net.rs");
    assert_eq!(first("reconnect network session changelog"), "CHANGELOG.md");
    assert_eq!(first("reconnect network session tests"), "net_tests.rs");
}

#[test]
fn behavior_rows_show_numbered_matching_lines_and_merge_neighbors() {
    let (dir, ws) = crate::tools::testkit::workspace();
    let mut source = String::from("// preamble one\n// preamble two\n// preamble three\n");
    source.push_str("fn unrelated() {}\n".repeat(4).as_str());
    source.push_str("fn rotate_journal_segment() {}\n");
    source.push_str("fn other() {}\n".repeat(40).as_str());
    fs::write(dir.path().join("journal.rs"), &source).unwrap();
    let found = find_result(
        &ws,
        &json!({"query":"rotate journal segment", "related":false}),
    )
    .unwrap();
    let rows: Vec<_> = found
        .text
        .lines()
        .filter(|l| l.starts_with("journal.rs:"))
        .collect();
    assert!(!rows.is_empty(), "{}", found.text);
    assert!(
        rows[0].contains("8:fn rotate_journal_segment() {}"),
        "{}",
        found.text
    );
    assert!(!rows[0].contains("preamble"), "{}", found.text);
    // Overlapping/adjacent windows around line 8 merge into one row.
    assert_eq!(rows.len(), 1, "{}", found.text);
}
