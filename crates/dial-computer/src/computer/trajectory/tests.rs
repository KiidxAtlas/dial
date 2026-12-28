use super::*;

fn sample_node(
    ref_id: &str,
    role: &str,
    title: Option<&str>,
    value: Option<&str>,
) -> CompactAxNode {
    CompactAxNode {
        ref_id: ref_id.to_owned(),
        role: role.to_owned(),
        title: title.map(str::to_owned),
        value: value.map(str::to_owned),
        enabled: true,
        focused: false,
        selected: None,
        bounds: None,
    }
}

#[test]
fn ax_delta_tracks_added_removed_changed_and_window_transitions() {
    let before = UiStateSnapshot {
        captured_at_ms: 100,
        window_id: Some("w1".into()),
        app: Some("Notes".into()),
        window_title: Some("Draft".into()),
        window_bounds: None,
        frame_sha256: Some("aaa".into()),
        frame_rel_path: None,
        ax_nodes: vec![
            sample_node("n1", "AXButton", Some("Save"), None),
            sample_node("n2", "AXTextField", Some("Title"), Some("Old")),
            sample_node("n3", "AXStaticText", Some("Unsaved"), None),
        ],
    };
    let after = UiStateSnapshot {
        captured_at_ms: 150,
        window_id: Some("w1".into()),
        app: Some("Notes".into()),
        window_title: Some("Draft — Saved".into()),
        window_bounds: None,
        frame_sha256: Some("bbb".into()),
        frame_rel_path: None,
        ax_nodes: vec![
            sample_node("n1", "AXButton", Some("Save"), None),
            sample_node("n2", "AXTextField", Some("Title"), Some("New")),
            sample_node("n4", "AXStaticText", Some("Saved"), None),
        ],
    };

    let delta = AxDelta::compute(&before, &after);
    assert!(delta.window_changed);
    assert!(delta.frame_changed);
    assert_eq!(delta.added.len(), 1);
    assert_eq!(delta.added[0].ref_id, "n4");
    assert_eq!(delta.removed, vec!["n3"]);
    assert_eq!(delta.changed.len(), 1);
    assert_eq!(delta.changed[0].ref_id, "n2");
    assert_eq!(delta.changed[0].field, "value");
    assert_eq!(delta.changed[0].before.as_deref(), Some("Old"));
    assert_eq!(delta.changed[0].after.as_deref(), Some("New"));
}

#[test]
fn trajectory_recorder_deduplicates_frames_and_appends_jsonl() {
    let dir = tempfile::tempdir().expect("tempdir");
    let recorder = TrajectoryRecorder::open(dir.path()).expect("open recorder");

    let png_a = b"\x89PNG-frame-a";
    let png_b = b"\x89PNG-frame-b";
    let base = TrajectoryRecord {
        schema_version: 0,
        session_id: "sess-1".into(),
        step_index: 99,
        recorded_at_ms: 0,
        latency_ms: 42,
        goal: Some("Save draft".into()),
        before: UiStateSnapshot::default(),
        action: RecordedAction {
            kind: "press".into(),
            target: Some("w1".into()),
            element_ref: Some("n1".into()),
            point: None,
            text_len: None,
            key_chord: None,
            risk: RiskClass::Reversible,
        },
        after: UiStateSnapshot::default(),
        delta: AxDelta::default(),
        outcome: ActionOutcome::Verified,
        user_interrupted: false,
        steered: false,
    };

    let first = recorder
        .record_step(base.clone(), Some(png_a), Some(png_b))
        .expect("record first");
    assert_eq!(first.schema_version, TRAJECTORY_SCHEMA_VERSION);
    assert_eq!(first.step_index, 0);
    assert!(first.delta.frame_changed);
    assert!(first.before.frame_rel_path.is_some());
    assert!(first.after.frame_rel_path.is_some());

    // Recording the same frame twice deduplicates on disk and marks frame_changed = false.
    let second = recorder
        .record_step(base, Some(png_b), Some(png_b))
        .expect("record second");
    assert_eq!(second.step_index, 1);
    assert!(!second.delta.frame_changed);
    assert_eq!(recorder.step_count(), 2);

    let frame_files: Vec<_> = std::fs::read_dir(dir.path().join("frames"))
        .expect("read frames")
        .collect();
    assert_eq!(frame_files.len(), 2);

    let lines: Vec<String> = std::fs::read_to_string(dir.path().join("trajectories.jsonl"))
        .expect("read jsonl")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(lines.len(), 2);
    let parsed: TrajectoryRecord = serde_json::from_str(&lines[0]).expect("parse line 0");
    assert_eq!(parsed.step_index, 0);
    assert_eq!(parsed.outcome, ActionOutcome::Verified);
}
