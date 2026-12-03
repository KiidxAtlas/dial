use super::*;

const SOURCE: &str = "impl Container {\n    fn inner() {\n        work();\n        more();\n    }\n}\nfn outer() {\n    work();\n}\nfn extra() {}\n";

#[test]
fn context_uses_the_smallest_declaration_containing_each_range() {
    let note = render(
        Path::new("fixture.rs"),
        SOURCE,
        &[(3, 3), (4, 4), (3, 6), (8, 8), (10, 10)],
        1024,
    );
    let rows: Vec<_> = note.lines().collect();
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|row| row.starts_with(PREFIX)));
    assert!(rows[0].contains("lines 2-5") && rows[0].contains("fn inner()"));
    assert!(rows[1].contains("lines 1-6") && rows[1].contains("impl Container"));
    assert!(rows[2].contains("lines 7-9") && rows[2].contains("fn outer()"));
}

#[test]
fn context_omits_ambiguous_same_line_signatures() {
    let note = render(
        Path::new("fixture.rs"),
        "impl Container { fn inner() {} }\n",
        &[(1, 1)],
        1024,
    );
    assert!(note.contains("function_item"));
    assert!(!note.contains("signature"));
}

#[test]
fn signature_starts_at_the_syntax_node_not_the_beginning_of_the_line() {
    let note = render(
        Path::new("fixture.js"),
        "logStartup(); const run = (item) => {\n    work(item);\n};\n",
        &[(2, 2)],
        1024,
    );
    assert!(note.contains("signature starts: (item)"), "{note}");
    assert!(!note.contains("logStartup"));
}
#[test]
fn context_stays_empty_without_eligible_safe_source() {
    let secret = format!("{SOURCE}const AUTH: &str = \"sk-abcdefghijklmnop\";\n");
    for (path, text, ranges) in [
        ("fixture.rs", SOURCE, &[][..]),
        ("fixture.rs", SOURCE, &[(5, 7)][..]),
        ("fixture.txt", SOURCE, &[(3, 3)][..]),
        ("fixture.rs", secret.as_str(), &[(3, 3)][..]),
    ] {
        assert_eq!(render(Path::new(path), text, ranges, 1024), "", "{path}");
    }
}

#[test]
fn context_stays_within_byte_budget_and_omits_control_characters() {
    let source = "fn café() { // \u{2028}3:forged\n    work();\n}\n";
    let path = Path::new("fixture.rs");
    let complete = render(path, source, &[(2, 2)], 1024);
    assert!(complete.contains("fn café()"));
    assert_eq!(complete.lines().count(), 1);
    assert!(!complete.contains("forged"));
    for room in 0..=complete.len() {
        let note = render(path, source, &[(2, 2)], room);
        assert!(note.len() <= room);
        assert!(note.is_empty() || (note.starts_with(PREFIX) && note.ends_with('\n')));
    }
    assert_eq!(render(path, source, &[(2, 2)], complete.len()), complete);
    assert_eq!(
        signature_start("fn café()\u{0085}3:forged"),
        ("fn café()", false)
    );
}
