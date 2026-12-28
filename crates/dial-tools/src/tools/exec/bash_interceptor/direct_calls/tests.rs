use super::{hint, rust_regex};
use serde_json::{Value, json};

const TOOLS: &[&str] = &["read", "grep", "glob", "bash"];

/// Joins like a workspace at `/app`; `/etc` is outside it.
fn locate(directory: Option<&str>, path: &str) -> Option<String> {
    if path.starts_with("/etc") {
        return None;
    }
    Some(match directory {
        Some(directory) if path == "." => directory.to_owned(),
        Some(directory) => format!("{directory}/{path}"),
        None => path.to_owned(),
    })
}

/// Tool name and arguments of every call the hint for `command` names.
fn calls(command: &str) -> Option<Vec<(String, Value)>> {
    let line = hint(TOOLS, command, &locate)?;
    assert!(
        line.starts_with("[hint] ") && !line.contains('\n'),
        "{line}"
    );
    let mut calls = Vec::new();
    let mut rest = &line[line.find('`').unwrap()..];
    while let Some(body) = rest.strip_prefix('`') {
        let (tool, json) = body.split_once("` ").unwrap();
        let mut stream = serde_json::Deserializer::from_str(json).into_iter::<Value>();
        calls.push((tool.to_owned(), stream.next().unwrap().unwrap()));
        rest = json[stream.byte_offset()..].trim_start_matches(" and ");
    }
    assert!(rest.is_empty(), "{line}");
    Some(calls)
}

fn read(paths: &[&str]) -> (String, Value) {
    ("read".into(), json!({"action": "file", "paths": paths}))
}

fn text(args: Value) -> (String, Value) {
    search("text", args)
}

fn search(action: &str, mut args: Value) -> (String, Value) {
    args["action"] = json!(action);
    ("search".into(), args)
}

#[test]
fn lookups_become_the_calls_that_replace_them() {
    for (command, expected) in [
        ("cat a.rs", vec![read(&["a.rs"])]),
        ("cat a.rs | head -60", vec![read(&["a.rs:1-60"])]),
        ("head a.rs", vec![read(&["a.rs:1-10"])]),
        ("tail -n 30 a.rs", vec![read(&["a.rs:-30"])]),
        (
            "sed -n '5p;10,20p' a.rs",
            vec![read(&["a.rs:5-5", "a.rs:10-20"])],
        ),
        ("sed -n '40,$p' a.rs", vec![read(&["a.rs:40-"])]),
        // Reads merge into one call, whatever sits between them.
        (
            "cd crates/core && sed -n 1,9p a.rs | cut -c1-200; echo ==; grep -n foo b.rs; cat c.rs",
            vec![
                read(&["crates/core/a.rs:1-9", "crates/core/c.rs"]),
                text(json!({"pattern": "foo", "path": "crates/core/b.rs"})),
            ],
        ),
        (
            r#"grep -rn "fn a\|fn b(" src tests --include=*.rs --exclude-dir=target 2>/dev/null | cut -c1-160 | head -20"#,
            vec![text(json!({
                "pattern": r"fn a|fn b\(",
                "path": "src;tests",
                "glob": "*.rs;!**/target/**",
                "limit": 20,
            }))],
        ),
        (
            "grep -niE -A3 'a|b' x.rs",
            vec![text(
                json!({"pattern": "a|b", "path": "x.rs", "ignore_case": true, "context": 3}),
            )],
        ),
        (
            "grep -rlF 'a.b(' .",
            vec![text(
                json!({"pattern": "a.b(", "literal": true, "output": "files"}),
            )],
        ),
        (
            r"rg -n '\bfoo\(' -g '*.ts'",
            vec![text(json!({"pattern": r"\bfoo\(", "glob": "*.ts"}))],
        ),
        (
            "find src -name '*.rs' -type f | head -5",
            vec![search(
                "paths",
                json!({"pattern": "*.rs", "path": "src", "type": "file", "limit": 5}),
            )],
        ),
    ] {
        assert_eq!(calls(command), Some(expected), "{command}");
    }
}

#[test]
fn a_command_with_any_part_the_tools_cannot_reproduce_gets_no_calls() {
    for command in [
        // Other programs, and filters that change the result.
        "cat a.rs; cargo test",
        "cat a.rs; ls",
        "cat a.rs | wc -l",
        "grep -n foo a.rs | grep -v bar",
        "grep -n foo a.rs | tail -5",
        "cat a.rs b.rs | head -20",
        // Flags whose output `search` does not return.
        "grep -c foo a.rs",
        "grep -on foo a.rs",
        "grep -q foo a.rs",
        "grep -n -A95 'fn run' a.rs",
        "rg --files",
        "find . -name '*.rs' -mtime -1",
        "find . -maxdepth 2 -name x",
        // Writes, expansions, stdin and paths outside the workspace.
        "cat a.rs > b.rs",
        "grep foo>out a.rs",
        "sed -n '1,5p' $FILE",
        "grep -n \"$NAME\" a.rs",
        "cat *.rs",
        "cat ~/.zshrc",
        "cat a:1",
        "grep foo",
        "cat a.rs; cat /etc/hosts",
        "cat a.rs; cd src; cat b.rs",
        "tail -f app.log",
        "sed -n '/foo/p' a.rs",
        "echo hi",
    ] {
        assert_eq!(calls(command), None, "{command}");
    }
}

#[test]
fn calls_name_only_offered_tools_and_stay_short() {
    let command = "cat a.rs; grep -n foo b.rs";
    assert!(hint(TOOLS, command, &locate).is_some());
    for offered in [&["read", "glob"][..], &["grep", "glob"][..]] {
        assert_eq!(hint(offered, command, &locate), None, "{offered:?}");
    }
    let files: Vec<String> = (0..17).map(|n| format!("f{n}")).collect();
    let reads = calls(&format!("cat {}", files.join(" "))).unwrap();
    assert_eq!(
        reads
            .iter()
            .map(|(_, args)| args["paths"].as_array().unwrap().len())
            .collect::<Vec<_>>(),
        [16, 1]
    );
    assert_eq!(calls(&format!("cat {}", "long/".repeat(300))), None);
}

#[test]
fn grep_patterns_keep_their_meaning_as_rust_regexes() {
    // Pattern, extended syntax, lines that match, lines that do not.
    for (pattern, extended, yes, no) in [
        (r"a\|b", false, "b", "c"),
        ("a|b", false, "a|b", "a"),
        ("a|b", true, "a", "c"),
        ("f(x)", false, "f(x)", "fx"),
        (r"f\(x\)", true, "f(x)", "fx"),
        (r"\(ab\)\{2\}", false, "abab", "ab"),
        ("a{2}", true, "aa", "a{2}"),
        ("struct A {", true, "struct A {", "struct A"),
        (r"\<foo\>", false, "a foo b", "food"),
        (r"[\w]", false, r"\", "a"),
        ("[]x]", false, "]", "a"),
        ("[^[:space:]]z", false, "az", " z"),
        (r"a\.b", false, "a.b", "axb"),
        ("a+", false, "a+", "aa"),
    ] {
        let translated = rust_regex(pattern, extended).unwrap_or_else(|| panic!("{pattern}"));
        let regex = regex::Regex::new(&translated).unwrap();
        assert!(regex.is_match(yes), "{pattern} -> {translated}: {yes}");
        assert!(!regex.is_match(no), "{pattern} -> {translated}: {no}");
    }
    for pattern in [r"\(a\)\1", "*a", "[a", r"a\"] {
        assert_eq!(rust_regex(pattern, false), None, "{pattern}");
    }
}
