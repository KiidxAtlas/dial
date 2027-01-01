use super::*;
use crate::tools::fs::select::MAX_READ_OUTPUT;
use crate::tools::testkit::*;
use serde_json::json;

/// Keep assertions about selectors exact, including both snapshot headers on editable text.
fn anchored(name: &str, source: &str, rows: &str) -> String {
    format!(
        "[{name}#{}]\n[Source raw SHA256:{}]\n{rows}",
        hashline::tag_of(source),
        crate::tools::edit::edit_source::revision_hex(source)
    )
}

#[test]
fn local_raw_flag_preserves_ranges_and_literal_target() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("notes.txt"), "one\ntwo\nthree\n").unwrap();
    #[cfg(unix)]
    for name in ["notes.txt:raw", "notes.txt:raw:2-3", "notes.txt:2-3:raw"] {
        fs::write(dir.path().join(name), "decoy").unwrap();
    }
    for (args, expected) in [
        (json!({"path":"notes.txt","raw":true}), "one\ntwo\nthree\n"),
        (json!({"path":"notes.txt:2-3","raw":true}), "two\nthree\n"),
        (
            json!({"path":"notes.txt","offset":3,"limit":1,"raw":true}),
            "three\n",
        ),
    ] {
        let out = run(&ws, "read", args.clone());
        assert_eq!(out.text, expected, "{args}");
        assert!(ws.native_read_selection(&args).is_none());
    }
    let normal = run(&ws, "read", json!({"path":"notes.txt", "raw":false}));
    assert_eq!(
        normal.text,
        anchored("notes.txt", "one\ntwo\nthree\n", "1:one\n2:two\n3:three\n")
    );
}

#[test]
fn local_raw_batch_preserves_targets_and_default_output() {
    let (dir, ws) = workspace();
    for name in ["a.py", "b.py", "c.py"] {
        fs::write(dir.path().join(name), format!("head\n{name}  \n")).unwrap();
        #[cfg(unix)]
        fs::write(dir.path().join(format!("{name}:raw")), "decoy").unwrap();
    }
    let mut args = json!({"action":"file", "paths":["a.py", "b.py", "c.py"]});
    let normal = run(&ws, "read", args.clone());
    assert!(!normal.is_error, "{}", normal.text);
    args["raw"] = json!(false);
    let numbered = run(&ws, "read", args.clone());
    assert_eq!(numbered.text, normal.text);
    assert_eq!(numbered.data, normal.data);

    args["raw"] = json!(true);
    args["paths"][1] = json!("b.py:2-2");
    let raw = run(&ws, "read", args);
    assert_eq!(
        raw.text,
        "[target 1]\nhead\na.py  \n\n\n[target 2]\nb.py  \n\n\n[target 3]\nhead\nc.py  \n"
    );
    assert_eq!(raw.data.unwrap()["read"], 3);

    fs::write(dir.path().join("a.py"), "line\n".repeat(1000)).unwrap();
    let bounded = run(
        &ws,
        "read",
        json!({"paths":["a.py", "b.py", "c.py"], "raw":true, "budget":1400}),
    );
    assert!(bounded.text.len() <= 1400, "{}", bounded.text);
    let data = bounded.data.unwrap();
    assert_eq!(data["read"], 1);
    assert_eq!(data["targets"][0]["coverage"]["status"], "partial");
    assert_eq!(data["omitted"], 2);
}

#[test]
fn fetch_options_do_not_retarget_local_reads_or_override_url_dispatch() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("blob.bin"), [0, 255]).unwrap();
    fs::write(dir.path().join("notes.txt"), "one\ntwo\n").unwrap();
    #[cfg(unix)]
    fs::write(dir.path().join("blob.bin:raw"), "decoy").unwrap();
    let read = |args: &serde_json::Value| {
        crate::tools::read_tool_streaming(
            &ws,
            args,
            &std::sync::atomic::AtomicBool::new(false),
            MAX_READ_OUTPUT,
        )
    };
    for args in [
        json!({"path":"blob.bin", "raw":true}),
        json!({"path":"blob.bin", "max_chars":10}),
        json!({"path":"notes.txt", "raw":true, "max_chars":10}),
        json!({"path":"notes.txt", "raw":true, "format":"text"}),
        json!({"path":"notes.txt", "raw":true, "structural_context":true}),
        json!({"path":"notes.txt:bytes=0+1", "raw":true}),
        json!({"paths":["notes.txt", "blob.bin"], "raw":true}),
        json!({"paths":["notes.txt", "sys://host"], "raw":true}),
        json!({"paths":["notes.txt", "../outside"], "raw":true}),
        json!({"paths":vec!["notes.txt"; MAX_READ_PATHS + 1], "raw":true}),
        json!({"path":"notes.txt", "raw":"true"}),
        json!({"path":"sys://host", "raw":true}),
        json!({"path":"https://example.invalid", "fetch":false, "raw":true}),
    ] {
        let out = read(&args);
        assert!(out.is_error, "{args}: {}", out.text);
        assert_eq!(
            out.data.unwrap()["error_kind"],
            "read_fetch_required",
            "{args}"
        );
    }
    let bytes = read(&json!({"path":"blob.bin", "format":"base64"}));
    assert_eq!(bytes.data.unwrap()["content"], "AP8=");

    // Without a controller, URL discovery refuses before making any network request.
    let url = read(&json!({"path":"https://example.invalid", "raw":true}));
    assert!(url.is_error);
    assert!(url.data.is_none());
}

#[test]
fn directory_listing_is_by_name_and_does_not_expand_generated_directories() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join(".gitignore"), "/build/\n").unwrap();
    fs::write(dir.path().join("b.txt"), "").unwrap();
    fs::write(dir.path().join("a.txt"), "").unwrap();
    for name in ["src", "target", "build", ".git", "node_modules"] {
        fs::create_dir_all(dir.path().join(name)).unwrap();
        fs::write(dir.path().join(name).join("inner.rs"), "").unwrap();
    }
    let worktree = dir.path().join("copy");
    fs::create_dir_all(&worktree).unwrap();
    fs::write(worktree.join(".git"), "gitdir: /r/.git/worktrees/copy\n").unwrap();
    fs::write(worktree.join("inner.rs"), "").unwrap();
    let out = run(&ws, "read", json!({"path": "."})).text;
    let listing: Vec<_> = out.lines().skip(1).collect();
    assert_eq!(
        listing,
        [
            ".git/ [ignored/generated; not expanded]",
            "build/ [ignored/generated; not expanded]",
            "copy/ [ignored/generated; not expanded]",
            "node_modules/ [ignored/generated; not expanded]",
            "src/",
            "  inner.rs",
            "target/ [ignored/generated; not expanded]",
            ".gitignore",
            "a.txt",
            "b.txt",
        ],
        "{out}"
    );
}

#[test]
fn multi_path_image_reads_report_an_attachable_receipt_per_image() {
    let (dir, ws) = workspace();
    fs::create_dir(dir.path().join("shots")).unwrap();
    for name in ["shots/a.png", "shots/b (1).jpg", "c.png", "d.WEBP"] {
        fs::write(dir.path().join(name), b"not decoded here").unwrap();
    }
    fs::write(
        dir.path().join("notes.txt"),
        "Image: c.png (9 bytes; attached to the next model request when vision is available)\n",
    )
    .unwrap();
    let args = json!({"paths": [
        "shots/a.png",
        "missing.png",
        "shots/b (1).jpg",
        "shots/a.png:1-2",
        "d.WEBP:img",
        "missing.png:img",
        "notes.txt",
    ]});
    let out = run(&ws, "read", args.clone());
    assert!(!out.is_error, "{}", out.text);
    // Failed and refused entries, and receipt-like file contents, attach nothing.
    assert_eq!(
        crate::llm::images::read_receipt_images(&args, &out.text),
        ["shots/a.png", "shots/b (1).jpg", "d.WEBP"],
        "{}",
        out.text
    );
    for target in ["c.png", "c.png:img"] {
        let single = json!({"path": target});
        let out = run(&ws, "read", single.clone());
        assert_eq!(
            crate::llm::images::read_receipt_images(&single, &out.text),
            ["c.png"]
        );
    }
    fs::create_dir(dir.path().join("folder.png")).unwrap();
    for args in [
        json!({"path": "folder.png:img"}),
        json!({"path": "c.png:img", "offset": 1}),
    ] {
        let out = run(&ws, "read", args);
        assert!(out.is_error, "{}", out.text);
    }
}

#[cfg(unix)]
#[test]
fn literal_raster_selector_file_wins_over_image_attachment() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("shot.png"), b"not decoded here").unwrap();
    fs::write(dir.path().join("shot.png:img"), "literal text\n").unwrap();
    let args = json!({"path": "shot.png:img"});
    let out = run(&ws, "read", args.clone());
    assert!(out.text.contains("literal text"), "{}", out.text);
    assert!(crate::llm::images::read_receipt_images(&args, &out.text).is_empty());
}

#[test]
fn directory_read_identity_tracks_only_the_visible_listing() {
    use sha2::{Digest, Sha256};

    let (dir, ws) = workspace();
    fs::create_dir_all(dir.path().join("src/nested/deeper/bottom")).unwrap();
    fs::create_dir_all(dir.path().join("src/target")).unwrap();
    let identity = ws
        .read_identity("src")
        .expect("directory observation identity");
    let listing = run(&ws, "read", json!({"path":"src"}));
    assert!(!listing.is_error);
    assert_eq!(
        identity,
        <[u8; 32]>::from(Sha256::digest(listing.text.as_bytes()))
    );
    assert!(ws.file_identity(&dir.path().join("src")).is_none());
    for invisible in [
        "unrelated.txt",
        "src/target/generated.rs",
        "src/nested/deeper/bottom/hidden.rs",
    ] {
        fs::write(dir.path().join(invisible), "not listed").unwrap();
        assert_eq!(ws.read_identity("src"), Some(identity), "{invisible}");
    }
    let visible = dir.path().join("src/nested/visible.rs");
    fs::write(&visible, "source").unwrap();
    assert_ne!(ws.read_identity("src"), Some(identity));
    fs::remove_file(visible).unwrap();
    assert_eq!(ws.read_identity("src"), Some(identity));
    assert!(ws.read_identity("missing").is_none());
    let outside = tempfile::tempdir().unwrap();
    assert!(ws.read_identity(outside.path().to_str().unwrap()).is_none());
}
#[test]
fn read_numbers_lines_and_pages() {
    let (dir, ws) = workspace();
    let body: String = (1..=10).map(|i| format!("line {i}\n")).collect();
    fs::write(dir.path().join("f.txt"), &body).unwrap();
    let out = run(
        &ws,
        "read",
        json!({"path": "f.txt", "offset": 3, "limit": 2}),
    );
    assert!(!out.is_error);
    assert!(out.text.contains("3:line 3\n4:line 4\n"), "{}", out.text);
    assert!(!out.text.contains("line 5\n"));
    assert!(
        out.text
            .ends_with("[lines 3-4 of 10; continue with `f.txt:5-`]\n"),
        "{}",
        out.text
    );
    let past = run(&ws, "read", json!({"path": "f.txt", "offset": 99}));
    assert!(
        past.text
            .contains("no lines in that range; file has 10 lines"),
        "{}",
        past.text
    );
    assert!(run(&ws, "read", json!({"path": "f.txt", "offset": 0})).is_error);
    fs::write(dir.path().join("empty"), "").unwrap();
    assert_eq!(
        run(&ws, "read", json!({"path": "empty"})).text,
        anchored("empty", "", "(empty file)\n")
    );
    fs::write(dir.path().join("bin"), b"abc\0def").unwrap();
    assert!(
        run(&ws, "read", json!({"path": "bin"}))
            .text
            .contains("binary")
    );
    let missing = run(&ws, "read", json!({"path": "missing"}));
    assert!(missing.is_error && missing.text.contains("no such file"));
    let listing = run(&ws, "read", json!({"path": "."}));
    assert!(listing.text.contains("f.txt") && listing.text.contains("directory"));
}

#[test]
fn read_output_is_capped_at_64_kib() {
    let (dir, ws) = workspace();
    let line = "x".repeat(1000);
    let body: String = (0..500).map(|_| format!("{line}\n")).collect();
    fs::write(dir.path().join("big.txt"), &body).unwrap();
    let out = run(&ws, "read", json!({"path": "big.txt", "limit": 10000}));
    assert!(!out.is_error);
    assert!(
        out.text.len() <= MAX_READ_OUTPUT + 100,
        "{}",
        out.text.len()
    );
    assert!(
        out.text.contains("output truncated") && out.text.contains("continue with `big.txt:"),
        "{}",
        out.text
    );
    // A single enormous line is truncated, not buffered.
    fs::write(dir.path().join("long.txt"), "y".repeat(5_000_000)).unwrap();
    let long = run(&ws, "read", json!({"path": "long.txt"}));
    assert!(long.text.len() < 4000 && long.text.contains("line truncated"));
}

#[test]
fn compact_reads_page_only_implicit_single_text_and_witness_only_displayed_rows() {
    let (dir, ws) = workspace();
    let path = dir.path().join("notes.txt");
    let source: String = (1..=600)
        .map(|n| format!("entry {n} with a few descriptive words\n"))
        .collect();
    fs::write(&path, &source).unwrap();
    fs::write(dir.path().join("blob.bin"), vec![0; 2048]).unwrap();
    let read = |enabled, compact, args: &Value, budget| {
        let mut config = crate::config::types::Config::default();
        config.efficiency.enabled = enabled;
        config.efficiency.compact_requests = compact;
        let context = crate::tools::integrations::ext::ToolContext {
            workspace: &ws,
            config: &config,
            confirm: None,
            mutation_authorizer: None,
        };
        let out = crate::tools::read_with_context(
            &context,
            args,
            &std::sync::atomic::AtomicBool::new(false),
            budget,
        );
        assert!(!out.is_error, "{args}: {}", out.text);
        out
    };
    let plain = json!({"path":"notes.txt"});
    let page = read(true, true, &plain, MAX_READ_OUTPUT);
    assert!(page.text.len() <= COMPACT_TEXT_PAGE);
    assert!(page.text.contains("continue with `notes.txt:"));
    let coverage = &page.data.as_ref().unwrap()["read_coverage"];
    assert_eq!(coverage["status"], "partial");
    let seen =
        |row| crate::tools::edit::editing::seen_guard(&ws, &path, &source, &[(row, row)]).is_ok();
    assert!(seen(1) && !seen(600));
    let continuation = &coverage["recovery"]["steps"][0]["args"];
    let next = read(true, true, continuation, MAX_READ_OUTPUT);
    assert!(next.text.contains("entry 600 ") && seen(600));
    assert!(read(true, true, &plain, 4096).text.len() <= 4096);
    for (enabled, compact) in [(true, false), (false, true)] {
        assert!(
            read(enabled, compact, &plain, MAX_READ_OUTPUT)
                .text
                .contains("entry 600 ")
        );
    }
    for args in [
        json!({"path":"notes.txt","budget":32768}),
        json!({"path":"notes.txt","offset":1}),
        json!({"path":"notes.txt","limit":600}),
        json!({"path":"notes.txt:1-600"}),
        json!({"path":"notes.txt:raw"}),
        json!({"path":"notes.txt","fresh":true}),
        json!({"path":"notes.txt","structural_context":true}),
        json!({"paths":["notes.txt","blob.bin"]}),
        json!({"path":"blob.bin"}),
    ] {
        let regular = read(true, false, &args, MAX_READ_OUTPUT);
        let compact = read(true, true, &args, MAX_READ_OUTPUT);
        assert_eq!(compact.text, regular.text, "{args}");
        assert_eq!(compact.data, regular.data, "{args}");
    }
}

#[test]
fn read_budget_bounds_the_rows_and_the_multi_path_total() {
    let (dir, ws) = workspace();
    let body: String = (1..=2000)
        .map(|n| format!("line {n} with some padding text\n"))
        .collect();
    fs::write(dir.path().join("long.txt"), &body).unwrap();
    fs::write(dir.path().join("short.txt"), "alpha\nbeta\n").unwrap();
    fs::write(dir.path().join("other.txt"), &body).unwrap();
    let budget = 4096;
    let single = read_tool_streaming(
        &ws,
        &json!({"path": "long.txt"}),
        &std::sync::atomic::AtomicBool::new(false),
        budget,
    )
    .unwrap();
    assert!(single.len() <= budget, "{}", single.len());
    assert!(single.contains("of 2000"), "{single}");
    assert!(!single.contains("line 2000 "), "{single}");
    let several = read_tool_streaming(
        &ws,
        &json!({"paths": ["short.txt", "other.txt"]}),
        &std::sync::atomic::AtomicBool::new(false),
        budget,
    )
    .unwrap();
    assert!(
        several.len() <= budget + READ_FOOTER_RESERVE,
        "{}",
        several.len()
    );
    assert!(
        several.contains("alpha") && several.contains("other.txt"),
        "{several}"
    );
}

#[test]
fn multi_path_reads_report_each_target_and_fail_only_when_nothing_was_read() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("a.txt"), "alpha\n").unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mixed = read_paths_output(
        &ws,
        &json!({"paths": ["a.txt", "missing.txt"]}),
        &cancel,
        4096,
    )
    .unwrap();
    assert!(!mixed.is_error, "partial evidence is kept: {}", mixed.text);
    assert!(mixed.text.contains("alpha"));
    assert!(
        mixed.text.ends_with("[paths: 1 read, 1 failed, 0 omitted]"),
        "{}",
        mixed.text
    );
    let data = mixed.data.unwrap();
    assert_eq!(data["targets"][0]["path"], "a.txt");
    assert_eq!(data["targets"][0]["status"], "read");
    assert_eq!(data["targets"][0]["coverage"]["status"], "complete");
    assert_eq!(data["targets"][1]["path"], "missing.txt");
    assert_eq!(data["targets"][1]["status"], "failed");
    assert_eq!(data["targets"][1]["coverage"]["status"], "unknown");
    assert_eq!(data["complete"], false);

    let failed = read_paths_output(
        &ws,
        &json!({"paths": ["gone.txt", "missing.txt"]}),
        &cancel,
        4096,
    )
    .unwrap();
    assert!(failed.is_error, "{}", failed.text);
    assert_eq!(failed.data.unwrap()["failed"], 2);

    let clean = read_paths_output(&ws, &json!({"paths": ["a.txt"]}), &cancel, 4096).unwrap();
    assert!(!clean.is_error && !clean.text.contains("[paths:"));
    assert_eq!(clean.data.unwrap()["complete"], true);
    fs::create_dir(dir.path().join("sub")).unwrap();
    let listed =
        read_paths_output(&ws, &json!({"paths": ["a.txt", "sub"]}), &cancel, 4096).unwrap();
    let data = listed.data.unwrap();
    assert_eq!(data["all_opened"], true);
    assert_eq!(
        data["complete"],
        Value::Null,
        "a listing reports no coverage"
    );

    // A budget too small for any row omits every target rather than reporting success.
    let omitted = read_paths_output(&ws, &json!({"paths": ["a.txt"]}), &cancel, 1).unwrap();
    assert!(omitted.is_error);
    assert_eq!(omitted.data.unwrap()["targets"][0]["status"], "omitted");
}

#[test]
fn multi_path_budget_is_shared_so_a_large_first_file_does_not_starve_later_targets() {
    let (dir, ws) = workspace();
    numbered_file(&dir, "big.txt", 2000);
    fs::write(dir.path().join("small.txt"), "alpha\nbeta\n").unwrap();
    let mid: String = (1..=20).map(|n| format!("mid {n}\n")).collect();
    fs::write(dir.path().join("mid.txt"), mid).unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let budget = 16 * 1024;
    let out = read_paths_output(
        &ws,
        &json!({"paths": ["big.txt", "small.txt", "mid.txt"]}),
        &cancel,
        budget,
    )
    .unwrap();
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(out.data.as_ref().unwrap()["read"], 3, "{}", out.text);
    assert!(out.text.contains("\n1:line 1\n"), "{}", out.text);
    assert!(
        out.text.contains("alpha") && out.text.contains("mid 20"),
        "{}",
        out.text
    );
    assert!(out.text.len() <= budget, "{}", out.text.len());

    // The clipped first file names the exact selector that continues it from its first unshown row.
    let next = out
        .text
        .split("continue with `big.txt:")
        .nth(1)
        .and_then(|rest| rest.split('`').next())
        .expect("big.txt continuation");
    let from: usize = next.trim_end_matches('-').parse().unwrap();
    assert!(from > 1 && from < 2000, "{next}");
    let data = out.data.as_ref().unwrap();
    assert_eq!(data["all_opened"], true);
    assert_eq!(data["complete"], false, "big.txt was cut short");
    assert_eq!(data["targets"][0]["coverage"]["status"], "partial");
    assert_eq!(
        data["targets"][0]["coverage"]["next"],
        format!("big.txt:{from}-2000")
    );
    assert_eq!(
        data["targets"][0]["coverage"]["missing_ranges"],
        json!([[from, 2000]])
    );
    assert_eq!(data["targets"][1]["coverage"]["status"], "complete");
    // Only the rows the output showed witness edits: the first row yes, the continuation row no.
    let big = dir.path().join("big.txt");
    let big_text = fs::read_to_string(&big).unwrap();
    assert!(crate::tools::edit::editing::seen_guard(&ws, &big, &big_text, &[(1, 1)]).is_ok());
    assert!(
        crate::tools::edit::editing::seen_guard(&ws, &big, &big_text, &[(from, from)]).is_err()
    );

    // The continuation selector then reads on from exactly that row.
    let rest = run(&ws, "read", json!({"path": format!("big.txt:{next}")}));
    assert!(
        rest.text.contains(&format!("\n{from}:line {from}\n")),
        "{}",
        rest.text
    );
    let mid_path = dir.path().join("mid.txt");
    let mid_text = fs::read_to_string(&mid_path).unwrap();
    assert!(
        crate::tools::edit::editing::seen_guard(&ws, &mid_path, &mid_text, &[(20, 20)]).is_ok()
    );
}

#[test]
fn multi_path_total_stays_bounded_and_clipped_or_omitted_targets_name_their_continuation() {
    let (dir, ws) = workspace();
    let names: Vec<String> = (0..16).map(|n| format!("t{n:02}.txt")).collect();
    for name in &names {
        numbered_file(&dir, name, 400);
    }
    let cancel = std::sync::atomic::AtomicBool::new(false);

    // Sixteen large files share the default output budget: each is clipped, none starves.
    let budget = MAX_READ_OUTPUT;
    let out = read_paths_output(&ws, &json!({"paths": names}), &cancel, budget).unwrap();
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(out.data.as_ref().unwrap()["read"], 16, "{}", out.text);
    assert!(out.text.len() <= budget, "{}", out.text.len());
    for name in &names {
        assert!(
            out.text.contains(&format!("continue with `{name}:")),
            "{name}: {}",
            out.text
        );
    }

    // A budget that cannot show every target reads the first, omits the rest by name, and
    // leaves the omitted rows without edit witnesses. A fresh workspace keeps the earlier
    // full-budget reads from witnessing these rows.
    let tight_budget = 2048;
    let fresh = Workspace::new(dir.path())
        .unwrap()
        .with_edit_mode(crate::tools::EditMode::Replace);
    let tight = read_paths_output(&fresh, &json!({"paths": names}), &cancel, tight_budget).unwrap();
    let data = tight.data.as_ref().unwrap();
    assert_eq!(
        (data["read"].clone(), data["omitted"].clone()),
        (json!(1), json!(15)),
        "{}",
        tight.text
    );
    assert!(
        tight.text.contains(&format!("paths={}", json!(names[1..]))),
        "{}",
        tight.text
    );
    assert!(tight.text.len() <= tight_budget, "{}", tight.text.len());
    let shown = dir.path().join(&names[0]);
    let shown_text = fs::read_to_string(&shown).unwrap();
    assert!(
        crate::tools::edit::editing::seen_guard(&fresh, &shown, &shown_text, &[(1, 1)]).is_ok()
    );
    assert!(
        crate::tools::edit::editing::seen_guard(&fresh, &shown, &shown_text, &[(400, 400)])
            .is_err()
    );
    let omitted = dir.path().join(&names[1]);
    let omitted_text = fs::read_to_string(&omitted).unwrap();
    assert!(
        crate::tools::edit::editing::seen_guard(&fresh, &omitted, &omitted_text, &[(1, 1)])
            .is_err()
    );
    // The smallest budget a read accepts shows no row, and a failing target stays one bounded line.
    let mut failing = names[..15].to_vec();
    failing.push("gone.txt".into());
    let minimal = read_paths_output(&fresh, &json!({"paths": failing}), &cancel, 1024).unwrap();
    assert!(minimal.is_error, "{}", minimal.text);
    assert_eq!(
        minimal.data.as_ref().unwrap()["omitted"],
        16,
        "{}",
        minimal.text
    );
    assert!(minimal.text.len() <= 1024, "{}", minimal.text.len());
    let error = read_paths_output(
        &fresh,
        &json!({"paths": ["gone.txt", &"x".repeat(900)]}),
        &cancel,
        48 * 1024,
    )
    .unwrap();
    assert!(
        error
            .text
            .lines()
            .all(|line| line.len() <= ERROR_LINE_CAP + 3),
        "{}",
        error.text
    );
}

#[test]
fn multi_path_demand_follows_selectors_offset_and_limit_without_reading_rows() {
    let (dir, ws) = workspace();
    numbered_file(&dir, "big.txt", 2000);
    let none = json!({});
    let whole = target_demand(&ws, &none, "big.txt");
    let ranged = target_demand(&ws, &none, "big.txt:1-3");
    assert_eq!(ranged, 3 * PATH_ROW_BOUND + PATH_ROOM_FLOOR);
    assert!(ranged < whole, "a 3-line range must not reserve the file");
    // An open-ended range and a whole file both reach `limit` lines (default 2000) and the end.
    assert_eq!(target_demand(&ws, &none, "big.txt:5-"), whole);
    assert_eq!(
        target_demand(&ws, &json!({"offset": 5, "limit": 2}), "big.txt"),
        2 * PATH_ROW_BOUND + PATH_ROOM_FLOOR
    );
    assert_eq!(
        target_demand(&ws, &json!({"limit": 2}), "big.txt:5-"),
        2 * PATH_ROW_BOUND + PATH_ROOM_FLOOR
    );
    // A closed selector is not stretched by `limit`: its 11 lines, capped at the file size.
    assert_eq!(
        target_demand(&ws, &json!({"limit": 2}), "big.txt:10-20"),
        (11 * PATH_ROW_BOUND).min(whole - PATH_ROOM_FLOOR) + PATH_ROOM_FLOOR
    );
    assert_eq!(target_demand(&ws, &none, "missing.txt"), PATH_ROOM_FLOOR);
}

#[test]
fn multi_path_handle_targets_plan_and_read_like_their_paths() {
    let (dir, ws) = workspace();
    numbered_file(&dir, "big.txt", 2000);
    fs::write(dir.path().join("small.txt"), "alpha\n").unwrap();
    let none = json!({});
    let handle = ws.file_handle("big.txt").unwrap();
    assert_eq!(
        target_demand(&ws, &none, &handle),
        target_demand(&ws, &none, "big.txt")
    );
    assert_eq!(
        target_demand(&ws, &none, &format!("{handle}:1-3")),
        target_demand(&ws, &none, "big.txt:1-3")
    );
    // The handle target shares the budget like its path: the small target after it is whole and
    // the handle's own continuation names the file by its path.
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let out = read_paths_output(
        &ws,
        &json!({"paths": [handle, "small.txt"]}),
        &cancel,
        16 * 1024,
    )
    .unwrap();
    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.contains("alpha"), "{}", out.text);
    assert!(out.text.contains("continue with `big.txt:"), "{}", out.text);
    assert_eq!(out.data.as_ref().unwrap()["read"], 2, "{}", out.text);
}

#[test]
fn multi_path_notice_stays_within_budget_when_full_target_list_would_not() {
    let (_dir, ws) = workspace();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    // Sixteen long names, none of which exist: their full JSON list is far larger than 1 KiB.
    let names: Vec<String> = (0..16)
        .map(|n| format!("{n:02}-{}.txt", "x".repeat(300)))
        .collect();
    let out = read_paths_output(&ws, &json!({"paths": names}), &cancel, 1024).unwrap();
    assert!(out.is_error, "{}", out.text);
    assert!(out.text.len() <= 1024, "{}", out.text.len());
    assert!(
        out.text.contains("[paths 1-16 of 16 omitted"),
        "{}",
        out.text
    );
    assert!(!out.text.contains("paths=["), "{}", out.text);
    // The structured list still carries every target by name, in order.
    let data = out.data.as_ref().unwrap();
    assert_eq!(data["omitted"], 16);
    assert_eq!(data["targets"][15]["path"], names[15]);
    assert!(compact_notice(15, 16).len() <= COMPACT_NOTICE_BOUND);
}

#[test]
fn multi_path_cuts_only_non_witnessing_sections_that_overrun_their_share() {
    let (dir, ws) = workspace();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    fs::write(dir.path().join("small.txt"), "alpha\n").unwrap();
    // A listing ignores the reader's room, so long names overrun a share on their own.
    fs::create_dir(dir.path().join("long")).unwrap();
    for n in 0..60 {
        let name = format!("{n:03}-{}.txt", "y".repeat(110));
        fs::write(dir.path().join("long").join(name), "").unwrap();
    }
    let outline: String = (0..800).map(|n| format!("fn decl_{n}() {{}}\n")).collect();
    fs::write(dir.path().join("outline.rs"), outline).unwrap();
    let json: String = (0..4000).map(|n| format!("{{\"n\":{n}}},")).collect();
    fs::write(dir.path().join("data.json"), format!("[{json}{{}}]")).unwrap();
    let blob: Vec<u8> = (0..40_000).map(|n| (n % 251) as u8).collect();
    fs::write(dir.path().join("blob.bin"), blob).unwrap();
    let budget = 4096;
    // Directories are the reader that overran; the others already stay within a share, and the
    // guard leaves their text whole. Every case keeps the total bound and the later target.
    for target in ["long", "outline.rs:outline", "data.json", "blob.bin"] {
        let out = read_paths_output(
            &ws,
            &json!({"paths": [target, "small.txt"]}),
            &cancel,
            budget,
        )
        .unwrap();
        assert!(out.text.len() <= budget, "{target}: {}", out.text.len());
        assert!(out.text.contains("alpha"), "{target}: {}", out.text);
        if target == "long" {
            assert!(
                out.text.contains("cut to its share of the budget"),
                "{}",
                out.text
            );
        }
    }
}

fn numbered_file(dir: &tempfile::TempDir, name: &str, lines: usize) {
    let body: String = (1..=lines).map(|i| format!("line {i}\n")).collect();
    fs::write(dir.path().join(name), body).unwrap();
}

#[test]
fn read_accepts_path_selectors_for_ranges_tail_and_multiple_ranges() {
    let (dir, ws) = workspace();
    numbered_file(&dir, "f.txt", 20);
    let source = fs::read_to_string(dir.path().join("f.txt")).unwrap();
    let expected = |rows| anchored("f.txt", &source, rows);
    let read = |path: &str| run(&ws, "read", json!({ "path": path }));
    assert_eq!(
        read("f.txt:3-4").text,
        expected("3:line 3\n4:line 4\n[lines 3-4 of 20]\n")
    );
    assert_eq!(read("f.txt:3+2").text, read("f.txt:3-4").text);
    let tail = read("f.txt:-2").text;
    assert_eq!(
        tail,
        expected("19:line 19\n20:line 20\n[lines 19-20 of 20]\n")
    );
    let multi = read("f.txt:2-3,18-").text;
    assert_eq!(
        multi,
        expected(
            "2:line 2\n3:line 3\n…\n18:line 18\n19:line 19\n20:line 20\n[lines 2-3, 18-20 of 20]\n"
        )
    );
    assert_eq!(read("f.txt:raw:19-20").text, "line 19\nline 20\n");
    assert!(read("f.txt:0").is_error);
    assert!(read("f.txt:9-3").is_error);
    assert!(
        read("f.txt:1-20")
            .text
            .ends_with("20:line 20\n[lines 1-20 of 20]\n")
    );
}

#[test]
fn read_ranges_clip_at_the_end_of_the_file() {
    let (dir, ws) = workspace();
    numbered_file(&dir, "f.txt", 5);
    let source = fs::read_to_string(dir.path().join("f.txt")).unwrap();
    let read = |path: &str| run(&ws, "read", json!({ "path": path })).text;
    assert_eq!(
        read("f.txt:4-99"),
        anchored("f.txt", &source, "4:line 4\n5:line 5\n[lines 4-5 of 5]\n")
    );
    assert!(read("f.txt:6-9").contains("no lines in that range; file has 5 lines"));
    // A range past the end is skipped; the valid one is still returned.
    assert_eq!(
        read("f.txt:2-2,50-60"),
        anchored("f.txt", &source, "2:line 2\n[lines 2 of 5]\n")
    );
    assert!(read("f.txt:-100").contains("[lines 1-5 of 5]"));
    // Open-ended ranges are bounded by `limit` and say how to continue.
    let paged = run(&ws, "read", json!({"path": "f.txt:2-", "limit": 2})).text;
    assert!(
        paged.ends_with("[lines 2-3 of 5; continue with `f.txt:4-`]\n"),
        "{paged}"
    );
    // An empty file has no lines for any selector.
    fs::write(dir.path().join("empty"), "").unwrap();
    assert_eq!(read("empty:3-5"), anchored("empty", "", "(empty file)\n"));
    assert_eq!(read("empty:-3"), read("empty:3-5"));
}

#[test]
fn capped_lines_drop_a_crlf_terminator_and_never_split_a_character() {
    let read = |input: &[u8], cap: usize| {
        let mut reader = io::BufReader::with_capacity(4, input);
        let mut buf = Vec::new();
        let result = read_line_capped(&mut reader, &mut buf, cap).unwrap();
        (String::from_utf8(buf).unwrap(), result)
    };
    // A line exactly at the cap is whole, whether LF, CRLF or CRLF split across chunks.
    assert_eq!(read(b"abcd\n", 4), ("abcd".into(), Some((false, 5))));
    assert_eq!(read(b"abcd\r\n", 4), ("abcd".into(), Some((false, 6))));
    assert_eq!(read(b"abc\r\nx", 3), ("abc".into(), Some((false, 5))));
    assert_eq!(read(b"a\r\r\n", 9), ("a\r".into(), Some((false, 4))));
    assert_eq!(read(b"abcde\r\n", 4), ("abcd".into(), Some((true, 7))));
    // A cut inside a multibyte character backs off to the character boundary.
    assert_eq!(read("aé€\n".as_bytes(), 4), ("aé".into(), Some((true, 7))));
    assert_eq!(read("aé€".as_bytes(), 5), ("aé".into(), Some((true, 6))));
    assert_eq!(read(b"", 5), (String::new(), None));
}

#[test]
fn read_without_trailing_newline_counts_the_last_line() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("f.txt"), "a\nb\nc").unwrap();
    let out = run(&ws, "read", json!({"path": "f.txt:-1"})).text;
    assert_eq!(out, anchored("f.txt", "a\nb\nc", "3:c\n[lines 3 of 3]\n"));
    let head = run(&ws, "read", json!({"path": "f.txt", "limit": 1})).text;
    assert!(
        head.ends_with("[lines 1 of 3; continue with `f.txt:2-`]\n"),
        "{head}"
    );
}

#[test]
fn read_rejects_offset_combined_with_a_selector_and_reads_odd_names_literally() {
    let (dir, ws) = workspace();
    numbered_file(&dir, "f.txt", 5);
    let both = run(&ws, "read", json!({"path": "f.txt:2-3", "offset": 2}));
    assert!(
        both.is_error && both.text.contains("not both"),
        "{}",
        both.text
    );
    fs::write(dir.path().join("weird:5"), "x\n").unwrap();
    assert_eq!(
        run(&ws, "read", json!({"path": "weird:5"})).text,
        anchored("weird:5", "x\n", "1:x\n")
    );
}

#[test]
fn whole_file_writes_report_line_counts_for_clients_without_a_model_diff() {
    let (dir, ws) = workspace();
    let counts = |out: &crate::tools::ToolOutput| {
        let entry = &out.data.as_ref().unwrap()["line_counts"][0];
        assert!(
            entry["path"].as_str().unwrap().ends_with("n.txt"),
            "{entry}"
        );
        (
            entry["added"].as_u64().unwrap(),
            entry["removed"].as_u64().unwrap(),
        )
    };
    let created = run(
        &ws,
        "write",
        json!({"path": "n.txt", "content": "a\nb\nc\n"}),
    );
    assert!(
        !created.is_error && !created.text.contains("change preview"),
        "{}",
        created.text
    );
    assert_eq!(counts(&created), (3, 0));
    let replaced = run(
        &ws,
        "write",
        json!({"path": "n.txt", "content": "a\nB\nc\nd\n"}),
    );
    assert_eq!(counts(&replaced), (2, 1));
    assert!(!replaced.text.contains("line_counts"), "{}", replaced.text);
    // Totals cover the whole change even where the preview's hunks are cut short.
    let big: String = (0..500).map(|i| format!("row {i}\n")).collect();
    fs::write(dir.path().join("n.txt"), "").unwrap();
    let _ = run(&ws, "read", json!({"path": "n.txt"}));
    assert_eq!(
        counts(&run(&ws, "write", json!({"path": "n.txt", "content": big}))),
        (500, 0)
    );
}

#[test]
fn write_creates_parents_and_enforces_limit() {
    let (dir, ws) = workspace();
    let out = run(&ws, "write", json!({"path": "a/b/c.txt", "content": "hi"}));
    assert!(!out.is_error, "{}", out.text);
    // The receipt carries size, line count and the on-disk hash, so no reread is needed.
    assert!(
        out.text.contains("created 2 supplied bytes (1 lines)")
            && out.text.contains("[Source raw SHA256:")
            && out.text.contains("SHA-256 identifies saved bytes"),
        "{}",
        out.text
    );
    let receipt = out
        .text
        .lines()
        .find(|line| line.contains("SHA-256 identifies saved bytes"))
        .unwrap();
    assert!(
        receipt.len() <= 90 && receipt.contains("does not validate values or behavior"),
        "{receipt}"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("a/b/c.txt")).unwrap(),
        "hi"
    );
    assert!(
        run(
            &ws,
            "write",
            json!({"path": "a/b/c.txt", "content": "again"})
        )
        .text
        .contains("overwrote")
    );
    let big = "z".repeat(MAX_WRITE + 1);
    let refused = run(&ws, "write", json!({"path": "big", "content": big}));
    assert!(refused.is_error && !dir.path().join("big").exists());
    let exact = "z".repeat(MAX_WRITE);
    assert!(!run(&ws, "write", json!({"path": "big", "content": exact})).is_error);
    assert!(run(&ws, "write", json!({"path": "a", "content": "x"})).is_error);
    let selector = run(
        &ws,
        "write",
        json!({"path": "literal.rs:10-20", "content": "x"}),
    );
    assert!(selector.is_error && !dir.path().join("literal.rs:10-20").exists());
}

#[test]
fn refused_unread_overwrite_shows_small_files_as_a_witness_for_the_next_edit() {
    let (dir, ws) = workspace();
    let ws = ws.with_edit_mode(crate::tools::EditMode::Hashline);
    fs::write(dir.path().join("README.md"), "# Old\n").unwrap();
    let refused = run(
        &ws,
        "write",
        json!({"path": "README.md", "content": "# New\n"}),
    );
    assert!(refused.is_error && refused.text.contains("no current source/read witness"));
    assert!(
        refused.text.contains("Nothing was written") && refused.text.contains("\n1:# Old\n"),
        "{}",
        refused.text
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("README.md")).unwrap(),
        "# Old\n"
    );
    let header = refused
        .text
        .lines()
        .find(|line| line.starts_with("[README.md#"))
        .unwrap();
    let edited = run(
        &ws,
        "edit",
        json!({"input": format!("{header}\nPUT 1.=1:\n+# New\n")}),
    );
    assert!(!edited.is_error, "{}", edited.text);
    assert_eq!(
        fs::read_to_string(dir.path().join("README.md")).unwrap(),
        "# New\n"
    );

    // A file too large to show whole keeps the plain refusal and gains no witness.
    let large: String = (0..201).map(|n| format!("line {n}\n")).collect();
    fs::write(dir.path().join("large.txt"), &large).unwrap();
    let refused = run(&ws, "write", json!({"path": "large.txt", "content": "x\n"}));
    assert!(
        refused.is_error && !refused.text.contains("Nothing was written"),
        "{}",
        refused.text
    );
    // The real current tag still has no witness, so an edit against it is refused too.
    let tag = crate::tools::edit::hashline::tag_of(&large);
    let edit = run(
        &ws,
        "edit",
        json!({"input": format!("[large.txt#{tag}]\nPUT 1.=1:\n+x\n")}),
    );
    assert!(edit.is_error, "{}", edit.text);
    assert_eq!(
        fs::read_to_string(dir.path().join("large.txt")).unwrap(),
        large
    );
}

#[test]
fn overwrite_recovery_witness_binds_the_snapshot_not_a_second_disk_read() {
    let (dir, ws) = workspace();
    let ws = ws.with_edit_mode(crate::tools::EditMode::Hashline);
    let path = dir.path().join("file.txt");
    let before = "original\n";
    let now = "new\n".repeat(201);
    fs::write(&path, &now).unwrap();
    let shown = unseen_overwrite_projection(&ws, &path, before).unwrap();
    assert!(shown.contains("\n1:original\n") && !shown.contains("\n1:new\n"));
    assert!(crate::tools::edit::editing::seen_guard(&ws, &path, before, &[(1, 1)]).is_ok());
    assert!(crate::tools::edit::editing::seen_guard(&ws, &path, &now, &[(1, 201)]).is_err());
}

#[test]
fn edit_requires_unique_match_unless_replace_all() {
    let (dir, ws) = workspace();
    let file = dir.path().join("e.txt");
    fs::write(&file, "foo bar foo\n").unwrap();
    run(&ws, "read", json!({"path":"e.txt"}));
    let ambiguous = run(
        &ws,
        "edit",
        json!({"path": "e.txt", "old_string": "foo", "new_string": "baz"}),
    );
    assert!(
        ambiguous.is_error && ambiguous.text.contains("matches 2 places"),
        "{}",
        ambiguous.text
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "foo bar foo\n");
    let missing = run(
        &ws,
        "edit",
        json!({"path": "e.txt", "old_string": "nope", "new_string": "x"}),
    );
    assert!(missing.is_error && missing.text.contains("not found"));
    let unique = run(
        &ws,
        "edit",
        json!({"path": "e.txt", "old_string": "bar", "new_string": "BAR"}),
    );
    assert!(!unique.is_error);
    assert_eq!(fs::read_to_string(&file).unwrap(), "foo BAR foo\n");
    let all = run(
        &ws,
        "edit",
        json!({"path": "e.txt", "old_string": "foo", "new_string": "baz", "replace_all": true}),
    );
    assert!(all.text.contains("2 occurrences"));
    assert_eq!(fs::read_to_string(&file).unwrap(), "baz BAR baz\n");
    assert!(
        run(
            &ws,
            "edit",
            json!({"path": "e.txt", "old_string": "", "new_string": "x"})
        )
        .is_error
    );
    assert!(
        run(
            &ws,
            "edit",
            json!({"path": "e.txt", "old_string": "baz", "new_string": "baz"})
        )
        .is_error
    );
}

fn edit_err(ws: &Workspace, path: &str, old: &str) -> String {
    let out = run(
        ws,
        "edit",
        json!({"path": path, "old_string": old, "new_string": "REPLACED"}),
    );
    assert!(out.is_error, "{}", out.text);
    out.text
}

#[test]
fn a_whitespace_only_slip_is_applied_and_reported_when_the_match_is_unique_and_uniform() {
    let (dir, ws) = workspace();
    let file = dir.path().join("a.py");
    fs::write(&file, "def f():\n    x = 1\n    return x\n").unwrap();
    run(&ws, "read", json!({"path":"a.py"}));
    // The model dropped two spaces of indentation from every line of the block.
    let out = run(
        &ws,
        "edit",
        json!({"path": "a.py", "old_string": "  x = 1\n  return x", "new_string": "  x = 2\n  return x"}),
    );
    assert!(!out.is_error, "{}", out.text);
    assert!(
        out.text.contains("only in whitespace")
            && out.text.contains("lines 2-3")
            && out.text.contains("2 spaces more"),
        "{}",
        out.text
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "def f():\n    x = 2\n    return x\n"
    );
}

#[test]
fn an_ambiguous_whitespace_slip_and_a_disabled_fuzzy_match_are_refused() {
    let (dir, ws) = workspace();
    let file = dir.path().join("a.py");
    let original = "def f():\n    x = 1\n    return x\n\ndef g():\n    x = 1\n    return x\n";
    fs::write(&file, original).unwrap();
    let err = edit_err(&ws, "a.py", "x = 1\nreturn x");
    assert!(
        err.contains("matches 2 places") && err.contains("lines 2, 6"),
        "{err}"
    );
    fs::write(&file, "def f():\n    x = 1\n    return x\n").unwrap();
    // The canonical settings now allow native normalized matching by default. Exact-only
    // operators can disable fuzzy recovery; a non-exact indentation copy must then fail.
    let mut settings = ws.edit_settings().clone();
    settings.mode = crate::tools::EditMode::Replace;
    settings.fuzzy_match = false;
    let exact = ws.clone().with_edit_settings(settings);
    let err = edit_err(&exact, "a.py", "def f():\n  x = 1\n return x");
    assert!(
        err.contains("lines 1-3") && err.contains("whitespace") && err.contains("2:    x = 1"),
        "{err}"
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "def f():\n    x = 1\n    return x\n"
    );
}

#[test]
fn a_missed_edit_that_copied_read_line_numbers_says_so() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("a.txt"), "alpha\nbeta\n").unwrap();
    let err = edit_err(&ws, "a.txt", "     1\talpha\n     2\tbeta");
    assert!(
        err.contains("line number") && err.contains("after the tab"),
        "{err}"
    );
}

#[test]
fn a_drifted_block_points_at_where_its_first_line_is() {
    let (dir, ws) = workspace();
    fs::write(
        dir.path().join("a.rs"),
        "fn a() {}\nfn target() {\n    new_body();\n}\n",
    )
    .unwrap();
    let err = edit_err(&ws, "a.rs", "fn target() {\n    old_body();\n}");
    assert!(
        err.contains("first line occurs") && err.contains("2:fn target() {"),
        "{err}"
    );
    // The exact first-line location leads; any fuzzy closest match follows it.
    let first = err.find("at line 2").expect("first-line location");
    assert!(
        err.find("Closest match")
            .is_none_or(|closest| first < closest),
        "{err}"
    );
    let gone = edit_err(&ws, "a.rs", "fn missing_entirely() {}");
    assert!(gone.contains("Not even its first line"), "{gone}");
}

#[test]
fn identical_old_and_new_text_absent_from_the_file_is_named_before_any_search() {
    let (dir, ws) = workspace();
    let file = dir.path().join("a.py");
    fs::write(&file, "WIDTH = 10\n\ndef draw(self):\n    pass\n").unwrap();
    let code = "def draw(self):\n    paint(SIDEBAR_WIDTH)";
    let out = run(
        &ws,
        "edit",
        json!({"path": "a.py", "old_string": code, "new_string": code}),
    );
    assert!(out.is_error, "{}", out.text);
    assert!(
        out.text
            .starts_with("old_string and new_string are identical")
            && out.text.contains("earlier edit")
            && out.text.contains("at line 3")
            && !out.text.contains("Closest match"),
        "{}",
        out.text
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "WIDTH = 10\n\ndef draw(self):\n    pass\n"
    );
}

#[test]
fn an_edit_whose_old_text_covers_most_of_the_file_points_to_write() {
    let (dir, ws) = workspace();
    let body: String = (0..50).map(|n| format!("value_{n} = {n}\n")).collect();
    fs::write(dir.path().join("a.py"), &body).unwrap();
    assert!(!run(&ws, "read", json!({"path": "a.py"})).is_error);
    // A whole-file old_string that matches nothing misses and names `write`.
    let stale: String = (0..50)
        .map(|n| format!("other_{n} = {}\n", n * 7 + 3))
        .collect();
    let err = edit_err(&ws, "a.py", stale.trim_end());
    assert!(
        err.contains("covers most of the file") && err.contains("`write`"),
        "{err}"
    );
    // A small miss in the same file keeps the ordinary hint.
    let small = edit_err(&ws, "a.py", "value_7 = 77");
    assert!(!small.contains("covers most of the file"), "{small}");
    // A successful whole-file edit still lands and carries the hint for next time.
    let out = run(
        &ws,
        "edit",
        json!({"path": "a.py", "old_string": body.trim_end(), "new_string": "done = 1"}),
    );
    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.contains("covers most of the file"), "{}", out.text);
    assert_eq!(
        fs::read_to_string(dir.path().join("a.py")).unwrap(),
        "done = 1\n"
    );
}

#[test]
fn an_ambiguous_edit_lists_where_the_matches_are() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("a.txt"), "x = 1\nfoo\nbar\nfoo\n").unwrap();
    let err = edit_err(&ws, "a.txt", "foo");
    assert!(
        err.contains("matches 2 places") && err.contains("lines 2, 4"),
        "{err}"
    );
}

#[test]
fn a_crlf_file_is_edited_with_lf_text_and_stays_crlf() {
    let (dir, ws) = workspace();
    let file = dir.path().join("w.txt");
    fs::write(&file, "one\r\ntwo\r\nthree\r\n").unwrap();
    run(&ws, "read", json!({"path":"w.txt"}));
    let out = run(
        &ws,
        "edit",
        json!({"path": "w.txt", "old_string": "one\ntwo", "new_string": "1\n2\n2b"}),
    );
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "1\r\n2\r\n2b\r\nthree\r\n"
    );
}

#[test]
fn rewrite_advice_flags_mostly_unchanged_overwrites_of_non_trivial_files() {
    let old: String = (0..60).map(|i| format!("line {i}\n")).collect();
    let mostly_same = old.replace("line 7\n", "changed\n");
    assert!(
        rewrite_advice(&old, &mostly_same)
            .unwrap()
            .contains("59 of 60 lines were unchanged")
    );
    let replaced: String = (0..60).map(|i| format!("new {i}\n")).collect();
    assert_eq!(rewrite_advice(&old, &replaced), None);
    // Small files are cheap to regenerate; no advice.
    assert_eq!(rewrite_advice("a\nb\n", "a\nc\n"), None);
}

#[test]
fn read_cancelled_before_it_starts_opens_nothing() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("a.txt"), "alpha\n").unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(true);
    let out = crate::tools::read_tool_streaming(&ws, &json!({"path":"a.txt"}), &cancel, 4096);
    assert!(out.is_error, "{}", out.text);
    assert!(!out.text.contains("alpha"), "{}", out.text);
    assert_eq!(
        out.execution.status,
        Some(crate::runtime::execution::ToolStatus::Aborted)
    );
    assert_eq!(
        out.execution.effects,
        crate::runtime::execution::Effects::None
    );
}

#[test]
fn failed_read_does_not_poison_a_later_read_of_the_same_path() {
    let (dir, ws) = workspace();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let args = json!({"path":"late.txt"});
    assert!(crate::tools::read_tool_streaming(&ws, &args, &cancel, 4096).is_error);
    fs::write(dir.path().join("late.txt"), "late\n").unwrap();
    let out = crate::tools::read_tool_streaming(&ws, &args, &cancel, 4096);
    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.contains("late"), "{}", out.text);
}

#[test]
fn reads_change_no_file_bytes_or_modification_time_and_report_no_effects() {
    let (dir, ws) = workspace();
    let path = dir.path().join("a.txt");
    fs::write(&path, "alpha\n").unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let out = crate::tools::read_tool_streaming(&ws, &json!({"path":"a.txt"}), &cancel, 4096);
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(
        out.execution.effects,
        crate::runtime::execution::Effects::Known
    );
    assert!(out.execution.changed_paths.is_empty());
    assert_eq!(fs::read_to_string(&path).unwrap(), "alpha\n");
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
}

#[test]
fn reads_refuse_protected_and_outside_paths_without_leaking_their_bytes() {
    let (dir, ws) = workspace();
    let private = dir.path().join("private");
    fs::create_dir(&private).unwrap();
    fs::write(private.join("key.txt"), "PROTECTED_BYTES\n").unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("o.txt");
    fs::write(&outside_file, "OUTSIDE_BYTES\n").unwrap();
    let ws = ws.with_protected_paths(std::slice::from_ref(&private));
    let cancel = std::sync::atomic::AtomicBool::new(false);
    for path in [
        "private/key.txt".to_owned(),
        "../outside_missing/x".to_owned(),
        outside_file.to_str().unwrap().to_owned(),
    ] {
        let out = crate::tools::read_tool_streaming(&ws, &json!({"path":path}), &cancel, 4096);
        assert!(out.is_error, "{path}: {}", out.text);
        assert!(
            !out.text.contains("PROTECTED_BYTES"),
            "{path}: {}",
            out.text
        );
        assert!(!out.text.contains("OUTSIDE_BYTES"), "{path}: {}", out.text);
    }
}

#[test]
fn concurrent_reads_of_one_file_return_identical_text() {
    let (dir, ws) = workspace();
    numbered_file(&dir, "shared.txt", 50);
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let args = json!({"path":"shared.txt"});
    let serial = crate::tools::read_tool_streaming(&ws, &args, &cancel, 4096).text;
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| crate::tools::read_tool_streaming(&ws, &args, &cancel, 4096).text)
            })
            .collect();
        for worker in workers {
            assert_eq!(worker.join().unwrap(), serial);
        }
    });
}

#[test]
fn directory_reads_support_offset_and_limit_pagination() {
    let (dir, ws) = workspace();
    let big = dir.path().join("many");
    fs::create_dir(&big).unwrap();
    for i in 0..65 {
        fs::write(big.join(format!("item_{i:02}.txt")), "x\n").unwrap();
    }
    let page1 = run(&ws, "read", json!({"path":"many","offset":1,"limit":10}));
    assert!(!page1.is_error, "{}", page1.text);
    assert!(page1.text.contains("entries 1-10 of 65"), "{}", page1.text);
    assert!(
        page1.text.contains("item_00.txt") && page1.text.contains("continue with offset=11"),
        "{}",
        page1.text
    );

    let page2 = run(&ws, "read", json!({"path":"many","offset":60,"limit":10}));
    assert!(!page2.is_error, "{}", page2.text);
    assert!(page2.text.contains("entries 60-65 of 65"), "{}", page2.text);
    assert!(page2.text.contains("item_64.txt"), "{}", page2.text);
    assert!(
        !page2.text.contains("continue with offset="),
        "{}",
        page2.text
    );

    let past = run(&ws, "read", json!({"path":"many","offset":99,"limit":10}));
    assert!(!past.is_error, "{}", past.text);
    assert!(past.text.contains("of 65"), "{}", past.text);
    assert!(!past.text.contains("item_"), "{}", past.text);
    assert!(
        !past.text.contains("continue with offset="),
        "{}",
        past.text
    );
}

#[test]
fn line_coverage_separates_complete_clipped_and_unshown_rows() {
    let (dir, ws) = workspace();
    let source = format!("short\n{}\nlast\nmore\n", "a".repeat(MAX_READ_LINE + 5));
    let path = dir.path().join("mixed.txt");
    fs::write(&path, &source).unwrap();
    let out = run(&ws, "read", json!({"path":"mixed.txt:1-3"}));
    assert!(
        out.text
            .contains("[Read coverage: partial; 0 requested rows not shown; 1 clipped]")
    );
    let data = out.data.unwrap();
    let coverage = &data["read_coverage"];
    assert_eq!(coverage["status"], "partial");
    assert_eq!(
        coverage["source_sha256"],
        crate::tools::edit::edit_source::revision_hex(&source)
    );
    assert_eq!(coverage["requested_ranges"], json!([[1, 3]]));
    assert_eq!(coverage["shown_ranges"], json!([[1, 1], [3, 3]]));
    assert_eq!(coverage["clipped_ranges"], json!([[2, 2]]));
    assert_eq!(coverage["missing_ranges"], json!([]));
    assert!(coverage["next"].is_null());
    assert_eq!(coverage["recovery"]["retry_unchanged"], false);
    let steps = coverage["recovery"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0]["kind"], "read_exact_line");
    assert_eq!(steps[0]["line"], 2);
    let exact = run(&ws, "read", steps[0]["args"].clone());
    assert!(!exact.is_error, "{}", exact.text);
    assert_eq!(
        exact.data.unwrap()["content"],
        format!("{}\n", "a".repeat(MAX_READ_LINE + 5))
    );
    assert!(crate::tools::edit::editing::seen_guard(&ws, &path, &source, &[(2, 2)]).is_err());

    let window = run(&ws, "read", json!({"path":"mixed.txt","limit":1}));
    let data = window.data.unwrap();
    assert_eq!(data["read_coverage"]["status"], "complete");
    assert!(data["read_coverage"].get("recovery").is_none());
    let past_end = run(&ws, "read", json!({"path":"mixed.txt:9-12"}));
    let data = past_end.data.unwrap();
    assert_eq!(data["read_coverage"]["status"], "complete");
    assert_eq!(data["read_coverage"]["requested_ranges"], json!([]));
}

#[test]
fn structural_context_is_opt_in_budgeted_and_not_an_edit_witness() {
    let (dir, ws) = workspace();
    let source = "fn compute() {\n    work();\n    finish();\n}\n";
    let path = dir.path().join("source.rs");
    fs::write(&path, source).unwrap();
    let normal = run(&ws, "read", json!({"path":"source.rs:3-3","widen":false}));
    let extra = run(
        &ws,
        "read",
        json!({"path":"source.rs:3-3","widen":false,"structural_context":true,"budget":1024}),
    );
    assert!(!normal.text.contains("[Context:"));
    assert!(extra.text.starts_with(&normal.text), "{}", extra.text);
    assert!(
        extra
            .text
            .contains("[Context: syntax; not edit witnesses] lines 1-4")
    );
    assert!(extra.text.contains("signature starts: fn compute()"));
    assert!(extra.text.len() <= 1024);
    assert_eq!(extra.data.unwrap()["read_coverage"]["context_shown"], true);
    let seen = |row| crate::tools::edit::editing::seen_guard(&ws, &path, source, &[(row, row)]);
    assert!(seen(3).is_ok());
    assert!(seen(1).is_err());
}

#[test]
fn line_ranges_widen_to_a_small_enclosing_declaration_unless_disabled() {
    let (dir, ws) = workspace();
    let source = "fn other() {}\n\nfn compute() {\n    work();\n    finish();\n}\n\nfn tail() {}\n";
    let path = dir.path().join("source.rs");
    fs::write(&path, source).unwrap();
    let widened = run(&ws, "read", json!({"path":"source.rs:4-4"}));
    assert!(
        widened.text.contains("\n3:fn compute() {\n"),
        "{}",
        widened.text
    );
    assert!(widened.text.contains("\n6:}\n"), "{}", widened.text);
    assert!(!widened.text.contains("\n1:fn other"), "{}", widened.text);
    assert!(
        widened
            .text
            .contains("Range widened to the enclosing declaration: 4-4 to 3-6")
    );
    let seen = |row| crate::tools::edit::editing::seen_guard(&ws, &path, source, &[(row, row)]);
    assert!(seen(3).is_ok() && seen(6).is_ok());

    let (dir, ws) = workspace();
    let path = dir.path().join("source.rs");
    fs::write(&path, source).unwrap();
    let exact = run(&ws, "read", json!({"path":"source.rs:4-4","widen":false}));
    assert!(!exact.text.contains("\n3:fn compute"), "{}", exact.text);
    assert!(!exact.text.contains("Range widened"));
    // A range that already covers whole declarations, and non-code files, are unchanged.
    let whole = run(&ws, "read", json!({"path":"source.rs:3-6"}));
    assert!(!whole.text.contains("Range widened"), "{}", whole.text);
    fs::write(dir.path().join("notes.txt"), source).unwrap();
    let text = run(&ws, "read", json!({"path":"notes.txt:4-4"}));
    assert!(!text.text.contains("Range widened"), "{}", text.text);
    let _ = path;
}

#[test]
fn line_coverage_reports_default_page_limits_and_preserves_disjoint_gaps() {
    let (dir, ws) = workspace();
    numbered_file(&dir, "big.txt", DEFAULT_READ_LINES + 10);
    let out = run(&ws, "read", json!({"path":"big.txt:1-"}));
    let data = out.data.unwrap();
    let coverage = &data["read_coverage"];
    assert_eq!(coverage["shown_ranges"], json!([[1, DEFAULT_READ_LINES]]));
    assert_eq!(
        coverage["missing_ranges"],
        json!([[DEFAULT_READ_LINES + 1, DEFAULT_READ_LINES + 10]])
    );

    let out = run(
        &ws,
        "read",
        json!({"path":"big.txt:1-100,200-210","budget":1024}),
    );
    let data = out.data.unwrap();
    let coverage = &data["read_coverage"];
    assert_eq!(coverage["missing_ranges"][1], json!([200, 210]));
    assert_eq!(coverage["recovery"]["retry_unchanged"], false);
    let steps = coverage["recovery"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 1);
    let step = &steps[0];
    assert_eq!(step["kind"], "continue_unseen");
    assert_eq!(step["range"], coverage["missing_ranges"][0]);
    assert_eq!(step["args"]["path"], coverage["next"]);
    let rest = run(&ws, "read", step["args"].clone());
    assert!(!rest.is_error, "{}", rest.text);
    let data = rest.data.unwrap();
    assert_eq!(
        data["read_coverage"]["shown_ranges"][0],
        coverage["missing_ranges"][0]
    );
}

#[test]
fn budgeted_raw_read_recovers_without_repeating_the_same_request() {
    let (dir, ws) = workspace();
    let row = "β".repeat(600);
    let source = format!("first\r\n{row}\r\nlast\r\n");
    let path = dir.path().join("raw.txt");
    fs::write(&path, &source).unwrap();

    let target = "raw.txt:raw:2-2";
    let initial = run(&ws, "read", json!({"path":target,"budget":1024}));
    assert!(!initial.is_error, "{}", initial.text);
    assert!(
        initial
            .text
            .contains("retry `raw.txt:raw:2-2` with budget=8192"),
        "{}",
        initial.text
    );
    assert!(
        !initial.text.contains("continue with `raw.txt:raw:2-2`"),
        "{}",
        initial.text
    );
    assert!(initial.text.len() <= 1024);
    let data = initial.data.unwrap();
    let recovery = &data["read_coverage"]["recovery"];
    assert_eq!(data["read_coverage"]["status"], "partial");
    assert_eq!(recovery["retry_unchanged"], false);
    assert_eq!(
        recovery["steps"][0],
        json!({"kind":"retry_with_budget", "range":[2,2],
               "args":{"path":target,"budget":8192}})
    );
    let recovered = run(&ws, "read", recovery["steps"][0]["args"].clone());
    assert_eq!(recovered.text.lines().next(), Some(row.as_str()));
    assert!(!recovered.text.contains("line truncated"));
    assert!(crate::tools::edit::editing::seen_guard(&ws, &path, &source, &[(2, 2)]).is_err());

    let paged = run(&ws, "read", json!({"path":"raw.txt:raw:1-3","budget":1024}));
    assert_eq!(paged.text.lines().next(), Some("first"));
    assert!(paged.text.contains("continue with `raw.txt:raw:2-3`"));
    let data = paged.data.unwrap();
    let step = &data["read_coverage"]["recovery"]["steps"][0];
    assert_eq!(
        step,
        &json!({"kind":"continue_unseen", "range":[2,3],
                            "args":{"path":"raw.txt:raw:2-3"}})
    );
    let blocked = run(
        &ws,
        "read",
        json!({"budget":1024,"path":step["args"]["path"]}),
    );
    assert!(
        blocked
            .text
            .contains("retry `raw.txt:raw:2-3` with budget=8192")
    );
    let rest = run(&ws, "read", json!({"path":"raw.txt:raw:2-3","budget":8192}));
    assert_eq!(
        rest.text.lines().collect::<Vec<_>>(),
        [row.as_str(), "last"]
    );
}

#[test]
fn raw_read_replays_exact_bytes_after_skipping_and_clipping_rows() {
    let (dir, ws) = workspace();
    let head = "é\r\n\r\n";
    let long = "x".repeat(MAX_READ_LINE + 3) + "\r\n";
    let path = dir.path().join("raw.txt");
    fs::write(&path, format!("{head}{long}skip\nlast")).unwrap();
    let handle = ws.file_handle("raw.txt").unwrap();
    let result = run(&ws, "read", json!({"path":format!("{handle}:raw:3-3,5-5")}));
    assert!(!result.is_error, "{}", result.text);
    assert!(result.text.contains("…[line truncated]\nlast\n"));
    let data = result.data.unwrap();
    let step = &data["read_coverage"]["recovery"]["steps"][0];
    assert_eq!(data["read_coverage"]["missing_ranges"], json!([]));
    assert_eq!(
        step,
        &json!({"kind":"read_exact_bytes", "line":3,
        "byte_range":[head.len(), head.len()+long.len()],
        "args":{"path":format!("{handle}:bytes={}+{}", head.len(), long.len())}})
    );
    let exact = run(&ws, "read", step["args"].clone());
    assert!(!exact.is_error, "{}", exact.text);
    assert_eq!(
        exact
            .text
            .lines()
            .filter(|line| !line.starts_with('['))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n",
        super::super::binary::hex_dump(long.as_bytes(), head.len() as u64)
    );
}

#[test]
fn batch_raw_read_exposes_lossy_row_recovery_per_target() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("raw.txt"), b"head\n\xff\r\n").unwrap();
    fs::write(dir.path().join("other.txt"), "other\n").unwrap();
    let result = run(
        &ws,
        "read",
        json!({"paths":["raw.txt:raw:2-2", "other.txt"]}),
    );
    assert!(!result.is_error, "{}", result.text);
    assert!(result.text.contains('\u{fffd}'));
    assert!(result.text.contains("Exact byte recovery"));
    let targets = &result.data.unwrap()["targets"];
    assert_eq!(targets[0]["coverage"]["status"], "partial");
    assert_eq!(targets[1]["coverage"]["status"], "complete");
    let step = &targets[0]["coverage"]["recovery"]["steps"][0];
    assert_eq!(
        step,
        &json!({"kind":"read_exact_bytes", "line":2, "byte_range":[5,8],
                "args":{"path":"raw.txt:bytes=5+3"}})
    );
    let exact = run(&ws, "read", step["args"].clone());
    assert!(!exact.is_error, "{}", exact.text);
    assert!(exact.text.contains("00000005: ff0d 0a "), "{}", exact.text);
    assert!(exact.text.contains("[bytes 5..8 of 8 shown; end of file]"));
}

#[test]
fn raw_read_recovery_preserves_disjoint_ranges_and_rejects_literal_collisions() {
    let (dir, ws) = workspace();
    let source = format!("first\n{}\nskip\nlast\n", "é".repeat(600));
    fs::write(dir.path().join("raw.txt"), &source).unwrap();
    let args = json!({"path":"raw.txt:raw:1-2,4-4","budget":1024});
    let initial = run(&ws, "read", args.clone());
    let data = initial.data.unwrap();
    assert_eq!(
        data["read_coverage"]["missing_ranges"],
        json!([[2, 2], [4, 4]])
    );
    let step = &data["read_coverage"]["recovery"]["steps"][0];
    assert_eq!(step["args"], json!({"path":"raw.txt:raw:2-2"}));
    let next = run(&ws, "read", step["args"].clone());
    assert_eq!(next.text, format!("{}\n", "é".repeat(600)));

    #[cfg(not(windows))]
    {
        fs::write(dir.path().join("raw.txt:raw:2-2"), "decoy").unwrap();
        fs::write(dir.path().join("raw.txt:raw:2-2,4-4"), "decoy").unwrap();
        let result = run(&ws, "read", args);
        assert!(!result.text.contains("continue with"));
        let data = result.data.unwrap();
        assert_eq!(
            data["read_coverage"]["recovery"]["steps"][0],
            json!({"kind":"unknown","range":[2,2],"reason":"ambiguous_target"})
        );
    }
}

#[test]
fn raising_a_small_read_budget_preserves_rows_and_witnesses() {
    let row = "é".repeat(300);
    let source = format!("{row}\n");
    for budget in [1024, 1025, 1536, 1920, 2048] {
        let (dir, ws) = workspace();
        let path = dir.path().join("small.txt");
        fs::write(&path, &source).unwrap();
        let raw = run(&ws, "read", json!({"path":"small.txt:raw","budget":budget}));
        assert!(!raw.is_error, "budget {budget}: {}", raw.text);
        assert_eq!(raw.text, source, "raw budget {budget}");

        let numbered = run(&ws, "read", json!({"path":"small.txt","budget":budget}));
        assert!(!numbered.is_error, "budget {budget}: {}", numbered.text);
        assert_eq!(
            numbered.text,
            anchored("small.txt", &source, &format!("1:{row}\n")),
            "numbered budget {budget}"
        );
        assert_eq!(
            numbered.data.unwrap()["read_coverage"]["status"],
            "complete"
        );
        crate::tools::edit::editing::seen_guard(&ws, &path, &source, &[(1, 1)]).unwrap();
    }
}

#[test]
fn line_coverage_recovers_large_raw_lines_as_exact_hex_pages() {
    let (dir, ws) = workspace();
    let long_row = format!("{}\r\n", "Z".repeat(super::super::data_io::MAX_BYTES));
    let source = format!("a\r\n{long_row}tail\r\n");
    let path = dir.path().join("long.txt");
    fs::write(&path, &source).unwrap();
    // Enough room for only a clipped line 2, leaving line 3 unseen.
    let out = run(&ws, "read", json!({"path":"long.txt:2-3","budget":1024}));
    assert!(!out.is_error, "{}", out.text);
    let data = out.data.unwrap();
    let steps = data["read_coverage"]["recovery"]["steps"]
        .as_array()
        .unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["kind"], "continue_unseen");
    assert_eq!(steps[0]["range"], json!([3, 3]));
    assert_eq!(steps[1]["kind"], "read_exact_bytes");
    assert_eq!(steps[1]["line"], 2);
    assert_eq!(steps[1]["byte_range"], json!([3, 3 + long_row.len()]));
    let exact = run(&ws, "read", steps[1]["args"].clone());
    assert!(!exact.is_error, "{}", exact.text);
    assert!(exact.text.contains("\n00000003: 5a5a"), "{}", exact.text);
    assert!(exact.text.len() <= MAX_READ_OUTPUT);
    for row in [2, 3] {
        assert!(
            crate::tools::edit::editing::seen_guard(&ws, &path, &source, &[(row, row)]).is_err()
        );
    }
}

#[cfg(unix)] // Windows filename syntax reserves `:`.
#[test]
fn line_coverage_refuses_ambiguous_continuations_for_path_and_handle() {
    let (dir, ws) = workspace();
    let name = "long.txt";
    fs::write(
        dir.path().join(name),
        format!("{}\ntail\n", "a".repeat(1500)),
    )
    .unwrap();
    fs::write(dir.path().join("long.txt:2-2"), "not the continuation\n").unwrap();
    let handle = ws.file_handle(name).unwrap();
    for path in [name, handle.as_str()] {
        let out = run(
            &ws,
            "read",
            json!({"path":format!("{path}:1-2"),"budget":1024}),
        );
        assert!(!out.is_error, "{}", out.text);
        assert!(!out.text.contains("continue with `long.txt:2-2`"));
        let data = out.data.unwrap();
        let coverage = &data["read_coverage"];
        assert!(coverage["next"].is_null());
        assert_eq!(
            coverage["recovery"]["steps"][0],
            json!({
                "kind":"unknown", "reason":"ambiguous_target", "range":[2, 2]
            })
        );
    }
}

#[test]
fn streaming_reads_skip_long_and_empty_lines_and_count_an_unterminated_last_line() {
    let (dir, ws) = workspace();
    // Above the anchored-read limit so the replace-mode numbered read also streams.
    let source = "x".repeat(hashline::MAX_FILE as usize) + "\r\n\r\ncafé\r\nomit\r\n尾";
    fs::write(dir.path().join("large.txt"), source).unwrap();
    for (path, expected) in [
        ("large.txt:raw:-3", "café\nomit\n尾\n"),
        (
            "large.txt:3-3,5-9",
            "     3\tcafé\n…\n     5\t尾\n[lines 3, 5 of 5]\n",
        ),
        (
            "large.txt:raw:6-7",
            "(no lines in that range; file has 5 lines)",
        ),
    ] {
        let out = run(&ws, "read", json!({"path": path}));
        assert!(!out.is_error, "{path}: {}", out.text);
        assert_eq!(out.text, expected, "{path}");
    }
}
