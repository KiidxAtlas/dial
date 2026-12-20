use super::*;
use crate::config::types::EditMode;

#[derive(Default)]
struct Capture(Vec<(u64, String, String)>);
impl Ui for Capture {
    fn edit_preview(&mut self, index: u64, id: &str, text: &str) {
        self.0.push((index, id.into(), text.into()));
    }
}

#[test]
fn partial_proposals_only_close_text_not_paths_or_broken_escapes() {
    for (raw, key, expected) in [
        (
            r#"{"input":"[a#ABCD]\nPUT 1.=1:\n+hello"#,
            "/input",
            "[a#ABCD]\nPUT 1.=1:\n+hello",
        ),
        (
            r#"{"path":"a","edits":[{"diff":"@@\n-old\n+new"#,
            "/edits/0/diff",
            "@@\n-old\n+new",
        ),
        (
            r#"{"input":"*** Begin Patch\n*** Add File: a\n+hi"#,
            "/input",
            "*** Begin Patch\n*** Add File: a\n+hi\n*** End Patch",
        ),
    ] {
        assert_eq!(project(raw).unwrap().pointer(key).unwrap(), expected);
    }
    for raw in [
        r#"{"input":"abc\"#,
        r#"{"input":"abc\uD8"#,
        r#"{"path":"abc"#,
        r#"{"old_string":"a","new_string":"b","path":"abc"#,
        r#"{"input":"*** Begin Patch\n*** Delete File: partial"#,
        r#"{"edits":["not an entry"#,
    ] {
        assert!(project(raw).is_none(), "{raw}");
    }
}

#[test]
fn streamed_replace_is_authorized_read_only_and_retires_on_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    std::fs::write(&path, "old\n").unwrap();
    let workspace = Workspace::new(dir.path())
        .unwrap()
        .with_edit_mode(EditMode::Replace);
    let cancel = Arc::new(AtomicBool::new(false));
    let read = tools::read_tool_streaming(&workspace, &json!({"path":"a.txt"}), &cancel, 4096);
    assert!(!read.is_error, "{}", read.text);
    let sent = [json!({"type":"function","function":{"name":"edit"}})];
    let raw = r#"{"path":"a.txt","old_string":"old","new_string":"hello\n\"🌱\""#;
    let mut policy = Policy {
        workspace,
        approval: Approval::Ask,
        rules: vec![],
    };
    assert!(policy.preview(raw, "c", &sent, &cancel).is_none());
    policy.approval = Approval::Auto;
    assert!(policy.preview(raw, "c", &[], &cancel).is_none());
    let long = format!("{raw}{}newest", "🌱\\n".repeat(1500));
    let clipped = policy.preview(&long, "c", &sent, &cancel).unwrap();
    assert!(clipped.len() <= 4096 && clipped.ends_with("newest"));
    thread::scope(|scope| {
        let mut drafts = Drafts::default();
        let mut ui = Capture::default();
        drafts.append(0, "c", "edit", "", &mut ui);
        for ch in raw.chars() {
            drafts.append(0, "", "", &ch.to_string(), &mut ui);
        }
        drafts.poll(scope, &policy, &sent, &cancel, &mut ui);
        let start = Instant::now();
        while ui.0.is_empty() {
            assert!(start.elapsed() < Duration::from_secs(5), "preview missing");
            thread::yield_now();
            drafts.poll(scope, &policy, &sent, &cancel, &mut ui);
        }
        assert!(
            ui.0[0].2.contains("hello") && ui.0[0].2.contains('🌱'),
            "{:?}",
            ui.0
        );
        cancel.store(true, Ordering::SeqCst);
        drafts.clear(&mut ui);
        assert_eq!(ui.0[1], (0, "c".into(), String::new()));
        assert!(policy.preview(raw, "c", &sent, &cancel).is_none());
    });
    assert_eq!(std::fs::read_to_string(path).unwrap(), "old\n");
}

#[test]
fn bytewise_generation_coalesces_and_caps_planning_work() {
    let mut drafts = Drafts::default();
    let mut ui = Capture::default();
    let start = Instant::now();
    let mut samples = 0;
    let mut bytes = 0;
    for ms in 0..65536 {
        drafts.append(0, "c", "edit", "x", &mut ui);
        if let Some((_, raw, _)) = drafts.sample(start + Duration::from_millis(ms)) {
            samples += 1;
            bytes += raw.len();
        }
    }
    eprintln!("65536 one-byte fragments at 1 ms: {samples} snapshots, {bytes} sampled bytes");
    assert!((2..=64).contains(&samples));
    assert!(bytes < 2 * 1024 * 1024);
    assert!(drafts.sample(start + Duration::from_secs(120)).is_none());
}
