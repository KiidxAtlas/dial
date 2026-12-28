use super::*;

#[test]
fn output_tail_keeps_newest_bounded_rows_without_trailing_blanks() {
    let lines: Vec<String> = (0..300)
        .map(|i| i.to_string())
        .chain(["".into(), " ".into()])
        .collect();
    let tail = output_tail(&lines);
    assert_eq!(tail.len(), OUTPUT_LINES);
    assert_eq!(tail.last().map(String::as_str), Some("299"));
    assert_eq!(tail.first().map(String::as_str), Some("100"));

    let wide = vec!["x".repeat(10_000); 100];
    let tail = output_tail(&wide);
    assert!(tail.iter().all(|line| line.len() <= OUTPUT_LINE_BYTES + 64));
    assert!(tail.iter().map(String::len).sum::<usize>() <= OUTPUT_BYTES);
    assert!(!tail.is_empty());
    assert!(output_tail(&[]).is_empty());
}

#[test]
fn output_requires_a_unique_matching_instance_in_the_attached_snapshot() {
    let listed = JobEntry {
        name: "build".into(),
        instance: 1,
        command: "build".into(),
        status: "running".into(),
        elapsed_secs: 0,
        activity: None,
        typical_secs: None,
        process_outcome: None,
        running: true,
        stop_requested: false,
        terminal: false,
        stdin: false,
    };
    let replacement = JobEntry {
        instance: 2,
        ..listed.clone()
    };
    let other = JobEntry {
        name: "docs".into(),
        ..listed.clone()
    };
    let screen = vec!["recent output".to_owned()];
    for (case, jobs, expected) in [
        (
            "matching",
            vec![other.clone(), listed.clone()],
            Some(screen.clone()),
        ),
        ("gone", vec![], None),
        ("other name", vec![other], None),
        ("reused", vec![replacement.clone()], None),
        ("ambiguous", vec![listed.clone(), replacement], None),
    ] {
        let view = JobsView {
            jobs,
            screen: screen.clone(),
            ..Default::default()
        };
        assert_eq!(attached_screen(&listed, view), expected, "{case}");
    }
}
