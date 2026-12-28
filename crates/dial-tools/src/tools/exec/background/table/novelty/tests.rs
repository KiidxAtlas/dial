use super::*;

#[test]
fn only_output_that_says_something_new_counts() {
    let long = "x".repeat(MAX_LINE + 1) + "\n";
    let cases: [(&str, [&str; 2], bool); 9] = [
        ("same line", ["waiting\n", "waiting\n"], false),
        ("counter", ["retry 9 (9s)\n", "retry 10 (10s)\n"], false),
        ("redrawn", ["\rwait 1s\r", "wait 2s\r"], false),
        ("blank", ["a\n", "\n\n"], false),
        ("different text", ["building a\n", "building b\n"], true),
        ("percent", ["fetch 40%\n", "fetch 41%\n"], true),
        ("fraction", ["step 3/20\n", "step 4/20\n"], true),
        ("dots", [".", "."], true),
        ("long line", [&long, &long], true),
    ];
    for (label, [first, second], expected) in cases {
        let mut novelty = Novelty::default();
        novelty.push(first.as_bytes());
        assert_eq!(novelty.push(second.as_bytes()), expected, "{label}");
    }
}

#[test]
fn a_repeated_line_split_across_reads_is_recognized_and_a_long_cycle_is_not() {
    let mut novelty = Novelty::default();
    assert!(novelty.push(b"poll\npo"));
    assert!(!novelty.push(b"ll\n"));
    let name = |n: usize| format!("{}\n", "a".repeat(n + 1));
    for n in (0..=REMEMBERED).chain(0..=REMEMBERED) {
        assert!(novelty.push(name(n).as_bytes()), "{n}");
    }
}
