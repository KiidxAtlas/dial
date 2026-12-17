use super::*;
use std::collections::BTreeMap;

fn lines(text: &str) -> Vec<String> {
    text.lines().map(str::to_owned).collect()
}

fn replace(lo: usize, hi: usize, body: &[&str]) -> Edit {
    Edit {
        lo,
        hi,
        insert: false,
        lines: body.iter().map(|line| (*line).to_owned()).collect(),
    }
}

const BASE: &str = "fn a() {\n    work();\n}\nfn b() {\n    work();\n}";
// A new function above moved both bodies down by three lines.
const CUR: &str = "fn z() {\n    zz();\n}\nfn a() {\n    work();\n}\nfn b() {\n    work();\n}";

#[test]
fn similarity_is_one_minus_normalized_edit_distance() {
    let cases = [
        ("", "", 1.0),
        ("abc", "abc", 1.0),
        ("abc", "abd", 2.0 / 3.0),
        ("ab", "", 0.0),
        ("kitten", "sitting", 1.0 - 3.0 / 7.0),
    ];
    for (a, b, expected) in cases {
        assert!((similarity(a, b) - expected).abs() < 1e-12, "{a:?} {b:?}");
    }
}

#[test]
fn a_shift_into_a_sibling_block_is_refused_by_indentation() {
    let (base, cur) = (lines(BASE), lines(CUR));
    let path = Path::new("a.txt");
    let cases = [
        ("same construct", (5, 8), true),
        ("into a sibling", (2, 8), false),
        ("unshifted", (5, 5), true),
    ];
    for (label, (authored, remapped), ok) in cases {
        let authored = [replace(authored, authored, &["    done();"])];
        let remapped = [replace(remapped, remapped, &["    done();"])];
        let result = check(&Heuristic, path, &base, &cur, &authored, &remapped);
        assert_eq!(result.is_ok(), ok, "{label}: {result:?}");
    }
}

#[test]
fn a_grammar_overrides_the_indentation_fallback() {
    struct Flat;
    impl Structure for Flat {
        fn enclosing(
            &self,
            _: &Path,
            _: &str,
            lines: &[usize],
        ) -> Option<BTreeMap<usize, Vec<Enclosing>>> {
            Some(lines.iter().map(|&n| (n, Vec::new())).collect())
        }
    }
    let (base, cur) = (lines(BASE), lines(CUR));
    let authored = [replace(2, 2, &["    done();"])];
    let remapped = [replace(8, 8, &["    done();"])];
    assert!(check(&Flat, Path::new("a.rs"), &base, &cur, &authored, &remapped).is_ok());
    assert!(
        check(
            &Heuristic,
            Path::new("a.rs"),
            &base,
            &cur,
            &authored,
            &remapped
        )
        .is_err()
    );
}

#[test]
fn numbers_copied_from_the_current_file_are_refused() {
    let base =
        lines("connect_to_database(config);\nrender_the_homepage(request);\nflush_all_metrics();");
    let cur = lines(
        "load_environment();\nconnect_to_database(config);\nrender_the_homepage(request);\nflush_all_metrics();",
    );
    let path = Path::new("a.txt");
    // Meant current line 2 (connect) but paired with the old tag, so it was remapped onto render.
    let copied = [replace(2, 2, &["connect_to_database(settings);"])];
    let copied_remapped = [replace(3, 3, &["connect_to_database(settings);"])];
    assert!(check(&Heuristic, path, &base, &cur, &copied, &copied_remapped).is_err());
    let honest = [replace(2, 2, &["render_the_homepage(req);"])];
    let honest_remapped = [replace(3, 3, &["render_the_homepage(req);"])];
    assert!(check(&Heuristic, path, &base, &cur, &honest, &honest_remapped).is_ok());
}
