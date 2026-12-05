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
