use super::*;

#[test]
fn coordinates_survive_every_pipe_split_without_copying_child_text() {
    let input = b"ok\r\n\x1b[31merror[E1234]: confidential\x1b[0m\nwarning: skip\ntest a ... FAILED\ntest result: FAILED. 11 passed; 1 failed; 4 ignored";
    for split in 0..=input.len() {
        let mut index = Index::default();
        index.feed(&input[..split]);
        index.feed(&input[split..]);
        let mut out = ToolOutput::ok("original".into());
        index.finish(true).attach(&mut out, false);
        let data = out.data.unwrap();
        assert_eq!(out.text, "original");
        assert!(!out.is_error);
        assert!(!data.to_string().contains("confidential"));
        assert_eq!(
            data["output_index"],
            serde_json::json!({
                "scanned_lines":5, "partial":false,
                "signals": {"compiler_error":{"count":1,"lines":[2]}, "warning":{"count":1,"lines":[3]}, "test_failure":{"count":1,"lines":[4]}, "test_summary":{"count":1,"lines":[5]}},
                "suites":[{"line":5,"passed":11,"failed":1,"ignored":4}]
            }),
            "split {split}"
        );
    }
}

#[test]
fn overlong_binary_and_interrupted_lines_do_not_invent_diagnostics() {
    let mut index = Index::default();
    index.feed(b"error: ");
    index.feed(&vec![b'x'; MAX_LINE]);
    index.feed(b"\nwarning: \0\nerror: \xff\nerror: last");
    let report = index.finish(false);
    assert!(report.partial);
    assert!(report.signals.is_empty());
    let mut index = Index::default();
    index.feed(&b"error: same\n".repeat(200));
    let report = index.finish(true);
    assert_eq!(report.signals["error"].count, 200);
    assert_eq!(report.signals["error"].lines, [1, 2, 3, 4, 5, 6]);
}

#[test]
fn project_guidance_needs_matching_command_failure_and_workspace_markers() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let mut index = Index::default();
    index.feed(b"test example ... FAILED\n");
    let report = index.finish(true);
    let mut out = ToolOutput::err("failed\n");
    report.guide(&ws, "cargo test", &mut out);
    std::fs::create_dir(dir.path().join("scripts")).unwrap();
    std::fs::write(dir.path().join("scripts/embedded-host.py"), "").unwrap();
    std::fs::write(dir.path().join("Makefile"), "").unwrap();
    report.guide(&ws, "echo cargo test", &mut out);
    report.guide(&ws, "cargo test && echo done", &mut out);
    Report::default().guide(&ws, "cargo test", &mut out);
    assert_eq!(out.text, "failed\n");
    report.guide(&ws, "cargo test --lib", &mut out);
    assert!(out.text.contains("scripts/embedded-host.py"));
}
