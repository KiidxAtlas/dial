use super::*;
use crate::tools::testkit;

#[test]
fn automatic_input_capture_preserves_small_sources_and_excludes_credentials() {
    let (dir, ws) = testkit::workspace();
    let private = tempfile::tempdir().unwrap();
    let ws = ws.with_artifacts(
        crate::storage::artifact::ArtifactStore::new(&private.path().join("artifacts")).unwrap(),
    );
    let checkpoints = crate::storage::checkpoint::Checkpoints::new(
        private.path().join("checkpoints"),
        dir.path().to_owned(),
    )
    .unwrap();
    let turn = checkpoints
        .begin_conversation_turn("recover", "test")
        .unwrap();
    for name in [
        "main.db",
        "main.db-wal",
        ".env",
        "credentials.json",
        "private.key",
    ] {
        std::fs::write(dir.path().join(name), [0, 255, 42]).unwrap();
    }
    let result =
        preserve_inputs_with_budget(&ws, &checkpoints, turn, std::time::Duration::from_secs(5));
    let files = result["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{result}");
    assert!(
        files
            .iter()
            .all(|file| file["path"].as_str().unwrap().starts_with("main.db"))
    );
    std::fs::remove_file(dir.path().join("main.db-wal")).unwrap();
    let original = files
        .iter()
        .find(|file| file["path"] == "main.db-wal")
        .unwrap();
    let retained = read(&ws, &json!({"path":original["artifact"],"format":"base64"})).unwrap();
    assert_eq!(retained.data.unwrap()["content"], "AP8q");
    assert!(checkpoints.changed_files(turn).is_empty());
}

#[test]
fn scratch_alias_is_stable_before_and_after_shell_setup() {
    let (_dir, ws) = testkit::workspace();
    let scratch = ws.root().join(crate::workspace_copy::SCRATCH_DIR);
    assert!(!scratch.exists());
    for path in ["$TMPDIR/input.bin", "${TMPDIR}/input.bin"] {
        assert_eq!(ws.resolve(path).unwrap(), scratch.join("input.bin"));
    }
    assert!(!scratch.exists());
    std::fs::create_dir(&scratch).unwrap();
    std::fs::write(scratch.join("input.bin"), [0, 255]).unwrap();
    for path in ["$TMPDIR/input.bin", "${TMPDIR}/input.bin", ".tmp/input.bin"] {
        let result = read(&ws, &json!({"path":path,"format":"base64"})).unwrap();
        assert_eq!(result.data.unwrap()["content"], "AP8=");
    }
    assert!(ws.resolve_read("$TMPDIR/../../outside").is_err());
}

#[test]
fn exact_reads_keep_binary_and_crlf_bytes_out_of_the_summary() {
    let (dir, ws) = testkit::workspace();
    let bytes = b"a\r\n\0\xff";
    std::fs::write(dir.path().join("input.dat"), bytes).unwrap();
    let output = read(&ws, &json!({"path":"input.dat","format":"base64"})).unwrap();
    let data = output.data.unwrap();
    assert_eq!(
        STANDARD.decode(data["content"].as_str().unwrap()).unwrap(),
        bytes
    );
    assert_eq!(data["bytes"], bytes.len());
    assert!(
        !output.text.contains("content"),
        "data must stay outside the summary"
    );
    assert!(read(&ws, &json!({"path":"input.dat","format":"text"})).is_err());
    std::fs::write(dir.path().join("text.txt"), "a\r\nb\n").unwrap();
    assert_eq!(
        read(&ws, &json!({"path":"text.txt","format":"text"}))
            .unwrap()
            .data
            .unwrap()["content"],
        "a\r\nb\n"
    );
}

#[test]
fn text_errors_use_only_file_header_evidence_and_never_report_payloads() {
    let (dir, ws) = testkit::workspace();
    for (prefix, signature) in [
        (&b"\x1f\x8b"[..], "gzip"),
        (b"\xff\xfeA\0", "UTF-16LE"),
        (b"\xff\xfe\0\0", "UTF-32LE BOM or UTF-16LE"),
        (b"SQLite format 3\0\xff", "SQLite database"),
    ] {
        let bytes = [prefix, b"private-data\n", prefix].concat();
        std::fs::write(dir.path().join("sample"), &bytes).unwrap();
        for offset in [None, Some(1), Some(2)] {
            let args = json!({"path":"sample", "format":"text", "offset":offset});
            let error = read(&ws, &args).unwrap_err();
            assert_eq!(error.contains(signature), offset != Some(2), "{error}");
            assert!(error.contains("format=base64") && !error.contains("private-data"));
        }
        assert_eq!(std::fs::read(dir.path().join("sample")).unwrap(), bytes);
    }
}

#[test]
fn data_reads_enforce_size_scope_and_representation() {
    let (dir, ws) = testkit::workspace();
    std::fs::write(dir.path().join("big"), vec![0; MAX_BYTES + 1]).unwrap();
    for args in [
        json!({"path":"big","format":"base64","offset":1}),
        json!({"path":"big","format":"text","offset":1,"retain":true}),
        json!({"path":"big","format":"text","offset":0}),
        json!({"path":"../outside","format":"text","offset":1}),
        json!({"path":"big","format":"json"}),
    ] {
        assert!(read(&ws, &args).is_err(), "{args}");
    }
    let whole = read(&ws, &json!({"path":"big","format":"text"})).unwrap_err();
    assert!(whole.contains("offset/limit"), "{whole}");
    let binary = read(&ws, &json!({"path":"big","format":"base64"})).unwrap_err();
    assert!(binary.contains(":bytes=") && !binary.contains("offset/limit"));
    for path in ["../outside", "missing"] {
        let error = read(&ws, &json!({"path":path,"format":"text"})).unwrap_err();
        assert!(!error.contains("offset/limit") && !error.contains(":bytes="));
    }
}

#[test]
fn line_pages_cover_files_beyond_the_exact_read_limit() {
    let (dir, ws) = testkit::workspace();
    let line = format!("{}\r\n", "x".repeat(1023));
    let lines = 1500;
    std::fs::write(dir.path().join("big.jsonl"), line.repeat(lines)).unwrap();
    let page = |offset: u64, limit: Option<u64>| {
        let mut args = json!({"path":"big.jsonl","format":"text","offset":offset});
        if let Some(limit) = limit {
            args["limit"] = json!(limit);
        }
        read(&ws, &args).unwrap().data.unwrap()
    };
    let (mut offset, mut seen, mut joined) = (1, 0, String::new());
    loop {
        let data = page(offset, None);
        let content = data["content"].as_str().unwrap();
        assert!(content.len() <= MAX_BYTES);
        seen += data["lines"].as_u64().unwrap();
        joined.push_str(content);
        match data["next_offset"].as_u64() {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(seen, lines as u64);
    assert_eq!(joined, line.repeat(lines));
    let two = page(1499, Some(5));
    assert_eq!(
        (two["lines"].as_u64(), two["next_offset"].is_null()),
        (Some(2), true)
    );
    let one = page(2, Some(1));
    assert_eq!(
        (one["content"].as_str(), one["next_offset"].as_u64()),
        (Some(line.as_str()), Some(3))
    );
    let past = page(5000, None);
    assert_eq!(
        (past["lines"].as_u64(), past["content"].as_str()),
        (Some(0), Some(""))
    );
}

#[test]
fn binary_publication_is_lossless_exclusive_and_cancelled_before_commit() {
    let (dir, ws) = testkit::workspace();
    let config = crate::config::types::Config::default();
    let authorize = testkit::authorize_in_workspace(&ws, "write");
    let ctx = ToolContext {
        workspace: &ws,
        config: &config,
        mutation_authorizer: Some(&authorize),
        confirm: None,
    };
    let args =
        json!({"path":"output.bin","content":STANDARD.encode([0,255,13,10]),"encoding":"base64"});
    assert!(write(&ctx, &args, &AtomicBool::new(true)).is_err());
    assert!(!dir.path().join("output.bin").exists());
    let output = write(&ctx, &args, &AtomicBool::new(false)).unwrap();
    assert_eq!(output.execution.changed_paths.len(), 1);
    assert_eq!(
        std::fs::read(dir.path().join("output.bin")).unwrap(),
        [0, 255, 13, 10]
    );
    assert!(
        write(&ctx, &args, &AtomicBool::new(false)).is_err(),
        "existing bytes must survive"
    );
    assert_eq!(
        std::fs::read(dir.path().join("output.bin")).unwrap(),
        [0, 255, 13, 10]
    );
    let denied = ToolContext {
        mutation_authorizer: None,
        ..ctx
    };
    assert!(
        write(
            &denied,
            &json!({"path":"denied.bin","content":"AA=="}),
            &AtomicBool::new(false)
        )
        .is_err()
    );
    assert!(!dir.path().join("denied.bin").exists());
}

#[test]
fn retained_sources_survive_removal_of_the_original() {
    let (dir, ws) = testkit::workspace();
    let ws = ws.with_artifacts(
        crate::storage::artifact::ArtifactStore::new(&dir.path().join("artifacts")).unwrap(),
    );
    std::fs::write(dir.path().join("damaged-wal"), [0, 255, 42]).unwrap();
    let output = read(
        &ws,
        &json!({"path":"damaged-wal","format":"base64","retain":true}),
    )
    .unwrap();
    let reference = output.data.unwrap()["artifact"]
        .as_str()
        .unwrap()
        .to_owned();
    std::fs::remove_file(dir.path().join("damaged-wal")).unwrap();
    assert!(reference.starts_with("artifact://"), "{reference}");
    // The normal artifact byte reader remains the authority for reopening retained bytes.
    let result = crate::tools::read_tool_streaming(
        &ws,
        &json!({"path":format!("{reference}:bytes=0+3")}),
        &AtomicBool::new(false),
        4096,
    );
    assert!(!result.is_error, "{}", result.text);
    assert!(result.text.contains("AP8q"), "{}", result.text);
}

#[test]
fn artifact_tail_reads_retained_lines_through_the_public_read_route() {
    let (dir, ws) = testkit::workspace();
    let store =
        crate::storage::artifact::ArtifactStore::new(&dir.path().join("artifacts")).unwrap();
    let uri = store.retain("first\nmiddle\nlast\n").unwrap();
    let ws = ws.with_artifacts(store);
    let args = json!({"path":format!("{uri}:-2")});
    let output = crate::tools::read_tool_streaming(&ws, &args, &AtomicBool::new(false), 4096);
    assert!(!output.is_error, "{}", output.text);
    assert!(
        output.text.ends_with("2:middle\n3:last\n"),
        "{}",
        output.text
    );
    assert!(!output.text.contains("first"));
    let mut args = args;
    args["limit"] = json!(1);
    let output = crate::tools::read_tool_streaming(&ws, &args, &AtomicBool::new(false), 4096);
    assert!(
        output.is_error && output.text.contains("not both"),
        "{}",
        output.text
    );
}

#[test]
fn artifact_byte_reads_return_whole_inputs_and_page_losslessly_within_the_budget() {
    let (dir, ws) = testkit::workspace();
    let ws = ws.with_artifacts(
        crate::storage::artifact::ArtifactStore::new(&dir.path().join("artifacts")).unwrap(),
    );
    // The size of a real retained WAL that a fixed 16 KiB page could not return in one read.
    let bytes: Vec<u8> = (0..16_512u32).map(|n| (n * 7 % 256) as u8).collect();
    let uri = ws.artifacts().unwrap().retain_exact_bytes(&bytes).unwrap();
    let page = |selector: String, budget| {
        let result = crate::tools::read_tool_streaming(
            &ws,
            &json!({ "path": selector }),
            &AtomicBool::new(false),
            budget,
        );
        assert!(!result.is_error, "{}", result.text);
        assert!(result.text.len() <= budget, "{}", result.text.len());
        let value: Value = serde_json::from_str(&result.text).unwrap();
        let data = STANDARD.decode(value["data"].as_str().unwrap()).unwrap();
        (data, value["next_offset"].as_u64().unwrap())
    };
    let (whole, next) = page(format!("{uri}:bytes=0"), 48 * 1024);
    assert_eq!((whole.as_slice(), next), (bytes.as_slice(), 16_512));
    let mut rebuilt = Vec::new();
    while (rebuilt.len() as u64) < 16_512 {
        let (data, next) = page(format!("{uri}:bytes={}+20000", rebuilt.len()), 4096);
        assert!(!data.is_empty() && data.len() < 4096);
        rebuilt.extend(data);
        assert_eq!(next, rebuilt.len() as u64);
    }
    assert_eq!(rebuilt, bytes);
}

#[test]
fn binary_artifact_sources_use_raw_bytes_and_stay_create_only() {
    let (dir, ws) = testkit::workspace();
    let ws = ws.with_artifacts(
        crate::storage::artifact::ArtifactStore::new(&dir.path().join("artifacts")).unwrap(),
    );
    let bytes = [0, 255, 13, 10];
    let uri = ws.artifacts().unwrap().retain_exact_bytes(&bytes).unwrap();
    let hash = uri.strip_prefix("artifact://").unwrap();
    let config = crate::config::types::Config::default();
    let authorize = testkit::authorize_in_workspace(&ws, "write");
    let ctx = ToolContext {
        workspace: &ws,
        config: &config,
        mutation_authorizer: Some(&authorize),
        confirm: None,
    };
    let args = json!({"path":"binary","encoding":"base64","source":{"artifact":uri,"sha256":hash}});
    let result = write(&ctx, &args, &AtomicBool::new(false)).unwrap();
    assert_eq!(std::fs::read(dir.path().join("binary")).unwrap(), bytes);
    assert_eq!(result.data.unwrap()["files"][0]["outcome"], "created");
    assert!(write(&ctx, &args, &AtomicBool::new(false)).is_err());
    let mut args = args;
    args["path"] = json!("no-retry");
    args["idempotent"] = json!(true);
    assert!(write(&ctx, &args, &AtomicBool::new(false)).is_err());
    assert!(!dir.path().join("no-retry").exists());
}

#[test]
fn ranged_scanning_stops_at_budget_and_skips_without_collecting() {
    use std::io::{BufReader, Read};
    // A virtual oversized line; the reader must stop before consuming its remainder.
    let input = std::io::repeat(b'x').take(4 * MAX_BYTES as u64);
    let mut reader = BufReader::with_capacity(8192, input);
    let mut output = Vec::new();
    let mut scan_left = MAX_SCAN_BYTES;
    assert!(!scan_line(&mut reader, Some(&mut output), MAX_BYTES, &mut scan_left).unwrap());
    assert!(output.len() <= MAX_BYTES);
    assert!(reader.get_ref().limit() >= 3 * MAX_BYTES as u64 - 8192);

    let mut reader =
        BufReader::with_capacity(17, std::io::Cursor::new(b"skipped long line\r\nkept\r\n"));
    assert!(scan_line(&mut reader, None, 0, &mut scan_left).unwrap());
    output.clear();
    assert!(scan_line(&mut reader, Some(&mut output), MAX_BYTES, &mut scan_left).unwrap());
    assert_eq!(output, b"kept\r\n");
}

#[test]
fn line_pages_defer_oversized_lines_and_skip_them_losslessly() {
    let (dir, ws) = testkit::workspace();
    let text = format!("first\r\n{}\r\nlast", "x".repeat(MAX_BYTES + 1));
    std::fs::write(dir.path().join("lines"), text).unwrap();
    let page = |offset| {
        read(
            &ws,
            &json!({"path":"lines","format":"text","offset":offset}),
        )
    };
    let first = page(1).unwrap().data.unwrap();
    assert_eq!(first["content"], "first\r\n");
    assert_eq!(first["next_offset"], 2);
    let error = page(2).unwrap_err();
    assert!(error.contains("line 2 alone exceeds"));
    assert!(error.contains(":bytes=7+512"), "{error}");
    let last = page(3).unwrap().data.unwrap();
    assert_eq!(last["content"], "last");
    assert!(last["next_offset"].is_null());
}

#[test]
fn ranged_offset_refuses_an_excessive_skipped_prefix() {
    let (dir, ws) = testkit::workspace();
    // Sparse, newline-free input is cheap to create and exceeds the scan ceiling without
    // allocating a matching buffer or relying on a slow device or a timing assertion.
    let file = std::fs::File::create(dir.path().join("huge-prefix")).unwrap();
    file.set_len(64 * 1024 * 1024 + 1).unwrap();
    let error = read(
        &ws,
        &json!({"path":"huge-prefix","format":"text","offset":2}),
    )
    .unwrap_err();
    assert!(error.contains("64 MiB scan budget"), "{error}");
}

#[test]
fn ranged_scan_budget_is_shared_across_skipped_lines() {
    let mut reader = std::io::Cursor::new(b"a\r\nb\r\nlast");
    let mut scan_left = 5;
    assert!(scan_line(&mut reader, None, 0, &mut scan_left).unwrap());
    let error = scan_line(&mut reader, None, 0, &mut scan_left).unwrap_err();
    assert!(error.to_string().contains("scan budget"), "{error}");
    assert_eq!(reader.position(), 3);
}
