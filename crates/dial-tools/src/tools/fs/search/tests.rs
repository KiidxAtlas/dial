use super::*;
use crate::tools::testkit::*;
use serde_json::json;
#[cfg(unix)]
use std::os::unix::fs::symlink;
fn body(text: &str) -> String {
    let body = text.split("[coverage:").next().unwrap_or(text);
    let filtered: Vec<_> = body
        .lines()
        .filter(|line| {
            let Some((path, tag)) = line
                .strip_prefix('[')
                .and_then(|line| line.strip_suffix(']'))
                .and_then(|line| line.rsplit_once('#'))
            else {
                return true;
            };
            path.is_empty() || tag.len() != 4 || !tag.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        .collect();
    let mut result = filtered.join("\n");
    if body.ends_with('\n') {
        result.push('\n');
    }
    result
}

#[test]
fn nested_linked_worktrees_are_skipped_but_submodules_are_not() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("main.rs"), "needle\n").unwrap();
    let copy = dir.path().join(".claude/worktrees/feature");
    fs::create_dir_all(&copy).unwrap();
    fs::write(copy.join(".git"), "gitdir: /repo/.git/worktrees/feature\n").unwrap();
    fs::write(copy.join("main.rs"), "needle\n").unwrap();
    let module = dir.path().join("vendor/lib");
    fs::create_dir_all(&module).unwrap();
    fs::write(module.join(".git"), "gitdir: ../../.git/modules/lib\n").unwrap();
    fs::write(module.join("lib.rs"), "needle\n").unwrap();

    let glob = run(&ws, "glob", json!({"pattern": "**/*.rs"})).text;
    assert_eq!(body(&glob), "main.rs\nvendor/lib/lib.rs\n", "{glob}");
    let grep = grep(&ws, json!({"pattern": "needle"}));
    assert!(!grep.contains(".claude/worktrees"), "{grep}");
    assert!(grep.contains("vendor/lib/lib.rs"), "{grep}");
}

#[test]
fn complete_and_capped_searches_distinguish_coverage_and_continuation() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("a.txt"), "needle\n").unwrap();
    let text = grep(&ws, json!({"pattern": "needle"}));
    let footer = text.split("[coverage:").nth(1).unwrap();
    assert!(footer.contains("walk complete"), "{text}");
    assert!(!footer.contains("directory_entry_limit"), "{text}");
    assert!(!text.contains("[page:"), "{text}");
    assert!(!footer.contains("order"), "{text}");
    for i in 0..3 {
        fs::write(dir.path().join(format!("m{i}.txt")), "needle\n").unwrap();
    }
    let capped = grep(&ws, json!({"pattern": "needle", "limit": 1}));
    let footer = capped.split("[coverage:").nth(1).unwrap();
    assert!(footer.contains("results=1"), "{capped}");
    assert!(footer.contains("truncated=true"), "{capped}");
    assert_eq!(page(&capped)["next_cursor"], "0:0:m0.txt");
}
#[cfg(unix)]
#[test]
fn glob_and_grep_do_not_follow_symlinks() {
    let (dir, ws) = workspace();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("leak.txt"), "needle outside\n").unwrap();
    symlink(outside.path(), dir.path().join("linkdir")).unwrap();
    symlink(
        outside.path().join("leak.txt"),
        dir.path().join("linkfile.txt"),
    )
    .unwrap();
    fs::write(dir.path().join("real.txt"), "needle inside\n").unwrap();

    let glob = run(&ws, "glob", json!({"pattern": "**/*.txt"}));
    assert_eq!(body(&glob.text).trim(), "real.txt");
    let grep = run(&ws, "grep", json!({"pattern": "needle"}));
    assert!(grep.text.contains("real.txt:1:needle inside"));
    assert!(!grep.text.contains("outside"));
    let direct = run(&ws, "grep", json!({"pattern": "needle", "path": "linkdir"}));
    assert!(direct.is_error);
}

#[test]
fn absolute_search_patterns_bind_to_the_named_readable_root_and_scope() {
    let (_dir, ws) = workspace();
    let extra = tempfile::tempdir().unwrap();
    let extra = extra.path().canonicalize().unwrap();
    let ws = ws
        .with_read_only_roots(std::slice::from_ref(&extra))
        .unwrap();
    for root in [ws.root(), &extra] {
        fs::create_dir(root.join("nested")).unwrap();
        for path in ["match.py", "nested/match.py"] {
            fs::write(root.join(path), "def needle():\n    pass\n").unwrap();
        }
    }
    let outside = tempfile::tempdir().unwrap();
    for tool in ["glob", "grep"] {
        let args = |pattern: &Path| match tool {
            "glob" => json!({"pattern":pattern}),
            _ => json!({"glob":pattern, "pattern":"needle"}),
        };
        for root in [ws.root(), extra.as_path()] {
            let target = root.join("match.py");
            let mut query = args(&target);
            if tool == "grep" {
                query["context"] = json!(0);
            }
            let expected = ws.rel(&target);
            let results = |args: &Value| {
                let out = run(&ws, tool, args.clone());
                assert!(!out.is_error, "{tool}: {}", out.text);
                body(&out.text)
            };
            let row = if tool == "glob" {
                expected
            } else {
                format!("{expected}:1:def needle():")
            };
            assert_eq!(results(&query).trim(), row);
            query["path"] = json!(format!("{};{}", ws.root().display(), extra.display()));
            assert_eq!(results(&query).trim(), row);
            query["path"] = json!(root.join("nested"));
            assert_eq!(results(&query).trim(), "no matches");
            let traversal = format!(
                "{}{sep}nested{sep}..{sep}*.py",
                root.display(),
                sep = std::path::MAIN_SEPARATOR
            );
            assert!(run(&ws, tool, args(Path::new(&traversal))).is_error);
            let metadata = root.join(".git");
            fs::create_dir_all(&metadata).unwrap();
            query["path"] = json!(metadata);
            assert!(run(&ws, tool, query).is_error);
        }
        assert!(run(&ws, tool, args(&outside.path().join("*.py"))).is_error);
    }
}

#[test]
fn glob_ignore_case_matches_prefix_classes_and_exclusions_without_changing_paths() {
    let (dir, ws) = workspace();
    fs::create_dir(dir.path().join("Src")).unwrap();
    for name in ["Ab.Rs", "Bb.Rs", "Cb.Rs"] {
        fs::write(dir.path().join("Src").join(name), "").unwrap();
    }
    let mut args = json!({"pattern":"src/[a-b]?.{rs,md};!bb.rs"});
    let exact = run(&ws, "glob", args.clone());
    assert!(exact.text.starts_with("no matches"), "{}", exact.text);
    args["ignore_case"] = json!(true);
    let folded = run(&ws, "glob", args);
    assert_eq!(body(&folded.text), "Src/Ab.Rs\n");
}

#[test]
fn glob_patterns_sort_and_cap() {
    let (dir, ws) = workspace();
    for path in [
        "src/b.rs",
        "src/a.rs",
        "src/deep/c.rs",
        "README.md",
        "docs/x.md",
        ".git/config.rs",
        ".tmp/t.rs",
    ] {
        let full = dir.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, "").unwrap();
    }
    let text = |p: &str| {
        let result = run(&ws, "glob", json!({"pattern": p})).text;
        let rows = body(&result);
        if rows == "no matches\n" {
            "no matches".to_string()
        } else {
            rows.to_string()
        }
    };
    assert_eq!(text("src/*.rs"), "src/a.rs\nsrc/b.rs\n");
    assert_eq!(text("src/**/*.rs"), "src/a.rs\nsrc/b.rs\nsrc/deep/c.rs\n");
    assert_eq!(text("*.rs"), "src/a.rs\nsrc/b.rs\nsrc/deep/c.rs\n");
    assert_eq!(
        text("*.{md,rs}"),
        "README.md\ndocs/x.md\nsrc/a.rs\nsrc/b.rs\nsrc/deep/c.rs\n"
    );
    assert_eq!(text("src/[ab].rs"), "src/a.rs\nsrc/b.rs\n");
    assert_eq!(text("src/?.rs"), "src/a.rs\nsrc/b.rs\n");
    assert_eq!(text("docs/"), "docs/x.md\n");
    assert_eq!(text("nothing*"), "no matches");
    assert!(run(&ws, "glob", json!({"pattern": "../*"})).is_error);
    assert!(run(&ws, "glob", json!({"pattern": "/etc/*"})).is_error);
    // An absolute pattern under the workspace root is the same root-relative pattern.
    let root = ws.root().to_string_lossy().into_owned();
    assert_eq!(text(&format!("{root}/src/*.rs")), "src/a.rs\nsrc/b.rs\n");
    assert!(run(&ws, "glob", json!({"pattern": format!("{root}x/*")})).is_error);
    let refused = run(&ws, "grep", json!({"pattern": "x", "path": ".git"}));
    assert!(refused.is_error);
    assert!(
        refused.text.contains("\".git\"") && refused.text.contains("`read`"),
        "{}",
        refused.text
    );
    for i in 0..(MAX_LIST + 20) {
        fs::write(dir.path().join(format!("many_{i:04}.dat")), "").unwrap();
    }
    let many = run(&ws, "glob", json!({"pattern": "many_*.dat"})).text;
    assert_eq!(body(&many).lines().count(), MAX_LIST);
    let footer = many
        .lines()
        .find_map(|line| {
            line.strip_prefix("[page: ")
                .and_then(|s| s.strip_suffix(']'))
        })
        .unwrap();
    let page: Value = serde_json::from_str(footer).unwrap();
    assert_eq!(page["next_cursor"], json!("0:0:many_0500.dat"));
}

fn grep(ws: &Workspace, args: serde_json::Value) -> String {
    run(ws, "grep", args).text
}

fn numbered_file(dir: &tempfile::TempDir, name: &str, lines: usize) {
    let body: String = (1..=lines).map(|i| format!("l{i}\n")).collect();
    fs::write(dir.path().join(name), body).unwrap();
}

#[test]
fn grep_searches_a_retained_artifact_body_and_refuses_selectors() {
    let (_dir, ws) = workspace();
    let state = tempfile::tempdir().unwrap();
    let ws = ws.with_artifacts(crate::storage::artifact::ArtifactStore::new(state.path()).unwrap());
    let uri = ws
        .artifacts()
        .unwrap()
        .retain("compiling a\nwarning: unused x\nfinished\nwarning: unused y\n")
        .unwrap();
    let found = grep(
        &ws,
        json!({"pattern": "^warning", "path": uri, "context": 0}),
    );
    assert!(
        found.contains(&format!("{uri}:2:warning: unused x"))
            && found.contains(&format!("{uri}:4:warning: unused y"))
            && !found.contains("compiling"),
        "{found}"
    );
    let selected = grep(&ws, json!({"pattern": "x", "path": format!("{uri}:1+2")}));
    assert!(selected.contains("without a selector"), "{selected}");
    let context = grep(&ws, json!({"pattern": "x", "path": uri, "context": 1}));
    assert_eq!(
        context,
        format!("{uri}-1-compiling a\n{uri}:2:warning: unused x\n{uri}-3-finished\n")
    );
}

#[test]
fn artifact_context_rows_never_repeat_and_separate_distant_groups() {
    let (_dir, ws) = workspace();
    let state = tempfile::tempdir().unwrap();
    let ws = ws.with_artifacts(crate::storage::artifact::ArtifactStore::new(state.path()).unwrap());
    let uri = ws
        .artifacts()
        .unwrap()
        .retain("hit a\nhit b\nc\nd\ne\nf\nhit g\n")
        .unwrap();
    let out = grep(&ws, json!({"pattern": "^hit", "path": uri, "context": 1}));
    assert_eq!(
        out,
        format!("{uri}:1:hit a\n{uri}:2:hit b\n{uri}-3-c\n--\n{uri}-6-f\n{uri}:7:hit g\n")
    );
    let paged = grep(
        &ws,
        json!({"pattern": "^hit", "path": uri, "context": 1, "cursor": "1", "limit": 1}),
    );
    assert_eq!(
        paged,
        format!(
            "{uri}-1-hit a\n{uri}:2:hit b\n{uri}-3-c\n[results capped; continue with cursor=\"2\"]\n"
        )
    );
}

#[test]
fn a_missing_scope_among_several_is_skipped_and_named_with_suggestions() {
    let (dir, ws) = workspace();
    fs::create_dir_all(dir.path().join("src/agent")).unwrap();
    fs::write(dir.path().join("src/agent/dispatch.rs"), "fn tool() {}\n").unwrap();
    fs::write(dir.path().join("src/agent/turn.rs"), "fn turn() {}\n").unwrap();
    let out = run(
        &ws,
        "grep",
        json!({"pattern": "fn", "path": "src/agent/dispatch.rs;src/agent/tool_dispatch.rs"}),
    );
    assert!(!out.is_error, "{}", out.text);
    assert!(
        out.text.contains("src/agent/dispatch.rs:1:fn tool() {}")
            && out
                .text
                .contains("[scope not searched] searching \"src/agent/tool_dispatch.rs\"")
            && out.text.contains("Did you mean"),
        "{}",
        out.text
    );
    let listed = run(
        &ws,
        "glob",
        json!({"pattern": "*.rs", "path": "src/agent;src/missing"}),
    );
    assert!(!listed.is_error, "{}", listed.text);
    assert!(
        listed.text.contains("src/agent/turn.rs")
            && listed
                .text
                .contains("[scope not searched] searching \"src/missing\""),
        "{}",
        listed.text
    );
    // With no scope left there is nothing to answer from, so the call still fails.
    for path in ["src/agent/tool_dispatch.rs", "src/nope;src/agent/gone.rs"] {
        let none = run(&ws, "grep", json!({"pattern": "fn", "path": path}));
        assert!(none.is_error, "{}", none.text);
        assert!(!none.text.contains("[scope not searched]"), "{}", none.text);
    }
}

#[test]
fn grep_fixed_string_treats_metacharacters_literally() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("a.txt"), "Hello World\nfn a(x) {}\nax\n").unwrap();
    let literal = grep(&ws, json!({"pattern": "a(x)", "literal": true}));
    assert!(
        literal.contains("a.txt:2:fn a(x) {}") && !literal.contains("a.txt:3:"),
        "{literal}"
    );
    assert!(grep(&ws, json!({"pattern": ".*", "literal": true})).starts_with("no matches\n"));
    let folded = grep(
        &ws,
        json!({"pattern": "HELLO", "literal": true, "ignore_case": true}),
    );
    assert!(body(&folded).starts_with("a.txt:1:Hello World"), "{folded}");
}

#[test]
fn grep_without_matches_in_a_partly_scanned_file_reports_unknown_absence() {
    let (dir, ws) = workspace();
    let mut big = vec![b'x'; MAX_GREP_FILE as usize];
    big.extend_from_slice(b"\nneedle\n");
    fs::write(dir.path().join("big.log"), big).unwrap();
    for output in ["lines", "count"] {
        let text = grep(&ws, json!({"pattern": "needle", "output": output}));
        assert!(
            text.starts_with("no matches in the scanned bytes;"),
            "{text}"
        );
        assert!(text.contains("partial_files=1"), "{text}");
        assert!(text.contains("coverage incomplete"), "{text}");
    }
    fs::write(dir.path().join("small.txt"), "hay\n").unwrap();
    let scoped = grep(&ws, json!({"pattern": "needle", "path": "small.txt"}));
    assert!(scoped.starts_with("no matches\n"), "{scoped}");
}

#[test]
fn grep_is_a_case_sensitive_regex_by_default() {
    let (dir, ws) = workspace();
    fs::write(
        dir.path().join("a.rs"),
        "fn alpha(x: u8) {}\nlet fn_ptr = 1;\nHELLO\nhello\n",
    )
    .unwrap();
    let calls = grep(&ws, json!({"pattern": r"^fn \w+\("}));
    assert!(
        calls.contains("a.rs:1:fn alpha(x: u8)") && !calls.contains("a.rs:2:"),
        "{calls}"
    );
    let alternation = grep(&ws, json!({"pattern": "alpha|fn_ptr"}));
    assert!(
        alternation.contains("a.rs:1:") && alternation.contains("a.rs:2:"),
        "{alternation}"
    );
    // `a(x)` is a group here: it matches `ax`, not the literal text.
    assert!(grep(&ws, json!({"pattern": "a(l)pha"})).contains("a.rs:1:"));
    assert!(grep(&ws, json!({"pattern": "a(x)"})).starts_with("no matches\n"));
    let sensitive = grep(&ws, json!({"pattern": "hello"}));
    assert!(
        sensitive.contains("a.rs:4:hello") && !sensitive.contains("a.rs:3:"),
        "{sensitive}"
    );
    let folded = grep(&ws, json!({"pattern": "^hello$", "ignore_case": true}));
    assert!(
        folded.contains("a.rs:3:HELLO") && folded.contains("a.rs:4:hello"),
        "{folded}"
    );
}

#[test]
fn grep_searches_invalid_regex_as_literal_text_and_says_so() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("a.txt"), "x(\nfoo[0]\n").unwrap();
    for (pattern, row) in [("x(", "a.txt:1:x("), ("foo[0", "a.txt:2:foo[0]")] {
        let found = run(&ws, "grep", json!({"pattern": pattern}));
        assert!(!found.is_error, "{}", found.text);
        assert!(
            found
                .text
                .starts_with("[pattern is not valid Rust regex syntax")
                && found.text.contains("searched as literal text")
                && found.text.contains(row),
            "{}",
            found.text
        );
    }
    // An explicit literal search has no notice; a valid regex is never reinterpreted.
    let literal = grep(&ws, json!({"pattern": "x(", "literal": true}));
    assert!(literal.contains("a.txt:1:x(") && !literal.contains("not valid"));
    assert!(grep(&ws, json!({"pattern": "x\\("})).contains("a.txt:1:x("));
    // Size-limit failures are not syntax errors and still fail.
    let huge = run(&ws, "grep", json!({"pattern": "((a{100}){100}){100}"}));
    assert!(huge.is_error, "{}", huge.text);
    assert!(run(&ws, "grep", json!({"pattern": ""})).is_error);
    assert!(run(&ws, "grep", json!({"pattern": "x", "limit": 0})).is_error);
}

#[test]
fn grep_filters_by_glob_and_skips_binary_files() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("a.txt"), "Hello World\n").unwrap();
    fs::write(dir.path().join("b.md"), "hello again\n").unwrap();
    fs::write(dir.path().join("bin.dat"), b"hello\0").unwrap();
    let all = grep(&ws, json!({"pattern": "hello"}));
    assert!(
        all.contains("[b.md#")
            && all.contains("b.md:1:hello again")
            && !all.contains("a.txt")
            && all.contains("binary_files=1"),
        "{all}"
    );
    let only_txt = grep(&ws, json!({"pattern": "(?i)hello", "glob": "*.txt"}));
    assert!(
        only_txt.contains("[a.txt#")
            && only_txt.contains("a.txt:1:Hello World")
            && !only_txt.contains("b.md"),
        "{only_txt}"
    );
    let single = grep(&ws, json!({"pattern": "again", "path": "b.md"}));
    assert!(single.contains("b.md:1:hello again"));
}

#[test]
fn oversized_limit_and_context_are_lowered_visibly() {
    let (dir, ws) = workspace();
    numbered_file(&dir, "f.txt", 10);
    let out = grep(
        &ws,
        json!({"pattern": "l5$", "context": 50, "limit": 100_000}),
    );
    assert!(
        out.contains("[context=50 is above the maximum 10; used 10]"),
        "{out}"
    );
    assert!(out.contains("[limit=100000 is above the maximum"), "{out}");
    let within = grep(&ws, json!({"pattern": "l5$", "context": 2}));
    assert!(!within.contains("above the maximum"), "{within}");
}

#[test]
fn grep_context_lines_merge_and_separate_groups() {
    let (dir, ws) = workspace();
    numbered_file(&dir, "f.txt", 10);
    let one = grep(&ws, json!({"pattern": "l5$", "context": 1}));
    assert_eq!(body(&one), "f.txt-4-l4\nf.txt:5:l5\nf.txt-6-l6\n");
    // Distant matches are split by `--`; overlapping windows merge.
    let apart = grep(&ws, json!({"pattern": "l[27]$", "context": 1}));
    assert_eq!(
        body(&apart),
        "f.txt-1-l1\nf.txt:2:l2\nf.txt-3-l3\n--\nf.txt-6-l6\nf.txt:7:l7\nf.txt-8-l8\n"
    );
    let merged = grep(&ws, json!({"pattern": "l[24]$", "context": 1}));
    assert_eq!(
        body(&merged),
        "f.txt-1-l1\nf.txt:2:l2\nf.txt-3-l3\nf.txt:4:l4\nf.txt-5-l5\n"
    );
    // Windows are clipped at both ends of the file.
    assert_eq!(
        body(&grep(&ws, json!({"pattern": "l1$", "context": 2}))),
        "f.txt:1:l1\nf.txt-2-l2\nf.txt-3-l3\n"
    );
    assert_eq!(
        body(&grep(&ws, json!({"pattern": "l10$", "context": 2}))),
        "f.txt-8-l8\nf.txt-9-l9\nf.txt:10:l10\n"
    );
    // context=0 means plain match rows with no separators.
    assert_eq!(
        body(&grep(&ws, json!({"pattern": "l[27]$", "context": 0}))),
        "f.txt:2:l2\nf.txt:7:l7\n"
    );
    // Omitted context on a small result shows two lines around each match and says so.
    let auto = grep(&ws, json!({"pattern": "l[27]$"}));
    assert!(
        body(&auto).starts_with("f.txt-1-l1\nf.txt:2:l2\n"),
        "{auto}"
    );
    assert!(auto.contains("pass context=0 for bare lines"), "{auto}");
}

#[test]
fn grep_context_separates_files_and_counts_only_matches() {
    let (dir, ws) = workspace();
    numbered_file(&dir, "a.txt", 3);
    numbered_file(&dir, "b.txt", 3);
    let two = grep(&ws, json!({"pattern": "l2$", "context": 1}));
    assert_eq!(
        body(&two),
        "a.txt-1-l1\na.txt:2:l2\na.txt-3-l3\n--\nb.txt-1-l1\nb.txt:2:l2\nb.txt-3-l3\n"
    );
    // max_results limits matches, not the context rows around them.
    let one = grep(&ws, json!({"pattern": "l2$", "context": 1, "limit": 1}));
    assert!(
        body(&one).starts_with("a.txt-1-l1\na.txt:2:l2\na.txt-3-l3\n"),
        "{one}"
    );
    assert!(
        !body(&one).contains("b.txt")
            && one.contains("results=1")
            && one.contains("\"next_cursor\":\""),
        "{one}"
    );
}

#[test]
fn grep_caps_matches_and_bounds_each_line() {
    let (dir, ws) = workspace();
    let many: String = (0..1000).map(|_| "hit\n").collect();
    fs::write(dir.path().join("many.log"), many).unwrap();
    // Without max_results, one file contributes at most GREP_PER_FILE matches to the page; the
    // rest of it is named in the footer, and the walk goes on to later files.
    let capped = grep(&ws, json!({"pattern": "hit", "path": "many.log"}));
    assert_eq!(capped.matches("many.log:").count(), GREP_PER_FILE);
    assert!(
        capped.contains(&format!(
            "per_file_cap={GREP_PER_FILE} reached in: many.log"
        )),
        "{capped}"
    );
    assert!(!capped.contains("[page:"), "{capped}");
    let five = grep(
        &ws,
        json!({"pattern": "hit", "path": "many.log", "limit": 5}),
    );
    assert_eq!(five.matches("many.log:").count(), 5);
    // An explicit max_results lifts the per-file cap; an oversized one is clamped, not refused.
    let raised = grep(
        &ws,
        json!({"pattern": "hit", "path": "many.log", "limit": 5000}),
    );
    assert_eq!(
        raised.matches("many.log:").count(),
        MAX_GREP_MATCHES,
        "an oversized max_results is clamped, not refused"
    );
    fs::write(
        dir.path().join("long.txt"),
        format!("needle{}\n", "z".repeat(5000)),
    )
    .unwrap();
    let long = grep(&ws, json!({"pattern": "needle", "path": "long.txt"}));
    assert!(
        body(&long).len() < 400 && long.contains("…[truncated]"),
        "{}",
        long.len()
    );
}

#[test]
fn walks_honor_gitignore_and_skip_dependency_dirs() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join(".gitignore"), "/vendored/\n*.log\n").unwrap();
    for path in [
        "src/a.rs",
        "vendored/lib.rs",
        "src/debug.log",
        "web/node_modules/x.js",
        ".venv/lib/y.py",
        "src/.hidden.rs",
    ] {
        let full = dir.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, "needle\n").unwrap();
    }
    let listed = glob_tool(&ws, &json!({"pattern": "**/*"})).unwrap();
    let names: Vec<&str> = listed.lines().collect();
    assert!(
        names.contains(&"src/a.rs") && names.contains(&"src/.hidden.rs"),
        "{names:?}"
    );
    assert!(
        !names.iter().any(|n| n.contains("vendored")
            || n.ends_with(".log")
            || n.contains("node_modules")
            || n.contains(".venv")),
        "{names:?}"
    );
    let found = grep_tool(&ws, &json!({"pattern": "needle"})).unwrap();
    assert!(
        found.contains("src/a.rs")
            && !found.contains("vendored")
            && !found.contains("node_modules")
            && !found.contains(".venv"),
        "{found}"
    );
    let explicit = grep_tool(&ws, &json!({"pattern": "needle", "path": "vendored"})).unwrap();
    assert!(
        explicit.contains("vendored/lib.rs"),
        "an explicit path inside an ignored directory is still searched: {explicit}"
    );
}

#[test]
fn a_match_far_into_a_long_line_is_shown_not_cut_off() {
    let (dir, ws) = workspace();
    let line = format!("{}NEEDLE_HERE{}\n", "x".repeat(1000), "y".repeat(1000));
    fs::write(dir.path().join("min.js"), line).unwrap();
    let out = grep_tool(&ws, &json!({"pattern": "NEEDLE_HERE"})).unwrap();
    assert!(
        out.contains("NEEDLE_HERE") && out.contains("bytes skipped"),
        "{out}"
    );
    assert!(body(&out).len() < 600, "{}", body(&out).len());
    // A match near the start keeps the plain prefix.
    fs::write(
        dir.path().join("short.js"),
        format!("NEEDLE_HERE{}\n", "z".repeat(1000)),
    )
    .unwrap();
    let near = grep_tool(&ws, &json!({"pattern": "NEEDLE_HERE", "path": "short.js"})).unwrap();
    assert!(
        near.contains("short.js:1:NEEDLE_HERE") && !body(&near).contains("skipped"),
        "{near}"
    );
}

#[test]
fn single_file_spare_space_shows_an_editable_match_without_another_read() {
    let (dir, ws) = workspace();
    let path = dir.path().join("guide.md");
    let line = format!("{}needle{}", "x".repeat(400), "é".repeat(80));
    let huge = format!("needle{}", "z".repeat(MAX_GREP_OUTPUT));
    let source = format!("{huge}\n{line}\n");
    fs::write(&path, &source).unwrap();
    let broad = grep_tool(&ws, &json!({"pattern":"needle"})).unwrap();
    assert!(!broad.contains(&line));
    let args = json!({"pattern":"needle","path":"guide.md"});
    let out = grep_tool(&ws, &args).unwrap();
    assert!(out.contains(&format!("guide.md:2:{line}\n")), "{out}");
    assert!(!out.contains(&huge));
    assert!(out.len() <= MAX_GREP_OUTPUT);
    let tag = crate::tools::edit::hashline::tag_of(&source);
    let patch = |n| format!("[guide.md#{tag}]\nPUT {n}.={n}:\n+updated");
    assert!(crate::tools::edit::hashline::edit(&ws, &patch(1)).is_err());
    crate::tools::edit::hashline::edit(&ws, &patch(2)).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!("{huge}\nupdated\n")
    );
    fs::write(&path, &source).unwrap();
    grep_tool(&ws, &args).unwrap();
    fs::write(&path, "externally changed\n").unwrap();
    assert!(crate::tools::edit::hashline::edit(&ws, &patch(2)).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "externally changed\n");
}

#[test]
fn single_file_upgrade_keeps_dense_page_cursor_and_budget() {
    let (dir, ws) = workspace();
    let line = format!("needle{}", "x".repeat(4000));
    fs::write(dir.path().join("rows.md"), format!("{line}\n").repeat(180)).unwrap();
    let mut args = json!({"pattern":"needle", "limit":200});
    let broad = grep_tool(&ws, &args).unwrap();
    args["path"] = json!("rows.md");
    let scoped = grep_tool(&ws, &args).unwrap();
    let cursor = page(&scoped)["next_cursor"].clone();
    assert!(cursor.is_string());
    assert_eq!(cursor, page(&broad)["next_cursor"]);
    assert_eq!(body(&scoped), body(&broad));
    assert!(scoped.len() <= MAX_GREP_OUTPUT);
    args["cursor"] = cursor;
    let tail = grep_tool(&ws, &args).unwrap();
    assert!(tail.contains(&line));
    assert_eq!(
        body(&scoped).lines().count() + body(&tail).lines().count(),
        180
    );
}

#[test]
fn grep_footer_names_the_files_a_capped_page_left_out() {
    let (dir, ws) = workspace();
    // A file past its per-file cap does not end the page: later files still appear on it.
    fs::write(dir.path().join("a_many.txt"), "hit\n".repeat(30)).unwrap();
    for i in 0..25 {
        fs::write(dir.path().join(format!("f{i:02}.txt")), "hit\n").unwrap();
    }
    let capped = grep(&ws, json!({"pattern": "hit"}));
    assert!(capped.contains("f24.txt:1:hit"), "{capped}");
    assert!(
        capped.contains(&format!(
            "per_file_cap={GREP_PER_FILE} reached in: a_many.txt"
        )),
        "{capped}"
    );
    assert!(!capped.contains("page_capped_by"), "{capped}");
    let whole = grep(
        &ws,
        json!({"pattern": "hit", "path": "a_many.txt", "limit": 5}),
    );
    assert!(whole.contains("page_capped_by=match limit of 5"), "{whole}");
    let small = grep(&ws, json!({"pattern": "NOPE_NEVER"}));
    assert!(!small.contains("page_capped_by"), "{small}");
}

#[test]
fn capped_glob_keeps_deterministic_depth_first_paths() {
    let (dir, ws) = workspace();
    fs::create_dir(dir.path().join("a")).unwrap();
    let mut names = vec!["a.rs".to_string()];
    fs::write(dir.path().join("a.rs"), "").unwrap();
    for index in 0..MAX_LIST + 3 {
        let name = format!("a/{index:04}.rs");
        fs::write(dir.path().join(&name), "").unwrap();
        names.push(name);
    }
    names.sort_by(|a, b| Path::new(a).cmp(Path::new(b)));
    let expected = format!("{}\n", names[..MAX_LIST].join("\n"));
    for _ in 0..3 {
        assert_eq!(
            body(&glob_tool(&ws, &json!({"pattern": "**/*.rs"})).unwrap()),
            expected
        );
    }
}

#[cfg(unix)]
#[test]
fn anchored_globs_preserve_ignore_and_symlink_boundaries() {
    let (dir, ws) = workspace();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("mod.rs"), "needle\n").unwrap();
    symlink(outside.path(), dir.path().join("link")).unwrap();
    fs::write(dir.path().join(".gitignore"), "/ignored/\n").unwrap();
    for path in [
        "src/deep/mod.rs",
        "docs/mod.rs",
        "ignored/mod.rs",
        "target/mod.rs",
    ] {
        let file = dir.path().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "needle\n").unwrap();
    }
    for prefix in ["ignored", "target", "link"] {
        assert_eq!(
            body(&glob_tool(&ws, &json!({"pattern": format!("{prefix}/**/*.rs")})).unwrap()),
            "no matches\n"
        );
        assert_eq!(
            body(&grep(
                &ws,
                json!({"pattern": "needle", "glob": format!("{prefix}/**/*.rs")})
            )),
            "no matches\n"
        );
    }
    assert_eq!(
        body(&glob_tool(&ws, &json!({"pattern": "src/**/mod.rs"})).unwrap()),
        "src/deep/mod.rs\n"
    );
    assert_eq!(
        body(&glob_tool(&ws, &json!({"pattern": "{src,docs}/**/mod.rs"})).unwrap()),
        "docs/mod.rs\nsrc/deep/mod.rs\n"
    );
    assert_eq!(
        body(&grep(
            &ws,
            json!({"pattern": "needle", "glob": "src/**/mod.rs"})
        )),
        "src/deep/mod.rs:1:needle\n"
    );
}

#[test]
fn anchored_glob_no_match_hints_at_the_named_directory_without_naming_hidden_files() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join(".gitignore"), "private work/\n").unwrap();
    for path in ["private work/report.md", "docs/report.md"] {
        let file = dir.path().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "x\n").unwrap();
    }
    // Successful matches never carry the hint, even when an ignored file also matches.
    let found = run(&ws, "glob", json!({"pattern": "**/report.md"})).text;
    assert_eq!(body(&found), "docs/report.md\n", "{found}");
    assert!(!found.contains("ignored_hint="), "{found}");
    // The anchored root glob stays excluded; the hint says the target may be ignored and names
    // the directory to inspect, without disclosing the hidden descendant.
    let root = run(&ws, "glob", json!({"pattern": "private work/**/*.md"})).text;
    assert_eq!(body(&root), "no matches\n", "{root}");
    assert!(
        root.contains("ignored_hint=") && root.contains("may be excluded"),
        "{root}"
    );
    assert!(
        root.contains("private work") && root.contains("path="),
        "{root}"
    );
    assert!(!root.contains("report.md"), "{root}");
    // An explicit scope inside the ignored directory finds the intended file.
    let scoped = run(
        &ws,
        "glob",
        json!({"pattern": "*.md", "path": "private work"}),
    )
    .text;
    assert_eq!(body(&scoped), "private work/report.md\n", "{scoped}");
    assert!(!scoped.contains("ignored_hint="), "{scoped}");
    // gitignore=false includes the directory directly, so no hint is needed.
    let included = run(
        &ws,
        "glob",
        json!({"pattern": "private work/**/*.md", "gitignore": false}),
    )
    .text;
    assert_eq!(body(&included), "private work/report.md\n", "{included}");
    assert!(!included.contains("ignored_hint="), "{included}");
}

#[test]
fn glob_ignored_hint_is_limited_to_anchored_unpaged_gitignored_no_match() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join(".gitignore"), "private work/\n").unwrap();
    fs::create_dir_all(dir.path().join("private work")).unwrap();
    fs::write(dir.path().join("private work/report.md"), "x\n").unwrap();
    // Each boundary has no matches; only the anchored, unpaged, gitignore=true case is hinted.
    let cases = [
        (json!({"pattern": "**/report.md"}), false),
        (json!({"pattern": "**/absent.md"}), false),
        (
            json!({"pattern": "private work/**/absent.md", "cursor": "1"}),
            false,
        ),
        (
            json!({"pattern": "private work/**/absent.md", "gitignore": false}),
            false,
        ),
        (json!({"pattern": "private work/**/absent.md"}), true),
    ];
    for (args, hinted) in cases {
        let text = run(&ws, "glob", args.clone()).text;
        assert_eq!(text.contains("ignored_hint="), hinted, "{args}: {text}");
        assert!(!text.contains("report.md"), "{args}: {text}");
    }
}

#[test]
fn grep_binary_probe_boundary_and_reused_buffer() {
    let (dir, ws) = workspace();
    let mut binary = vec![b'x'; 1024 * 1024];
    binary[8191] = 0;
    fs::write(dir.path().join("a.bin"), binary).unwrap();
    let mut text = vec![b'x'; 8192];
    text.extend_from_slice(b"\0\nneedle\n");
    fs::write(dir.path().join("b.txt"), text).unwrap();
    fs::write(dir.path().join("c.txt"), "needle\n").unwrap();
    let result = grep(&ws, json!({"pattern": "needle", "context": 0}));
    assert_eq!(
        body(&result).replace(GREP_WITNESS_WARNING, ""),
        "b.txt:2:needle\nc.txt:1:needle\n"
    );
    // b.txt carries a NUL past the 8 KiB probe, so it is scanned as text but cannot be
    // witnessed by the edit transaction (which rejects binary); the warning must say so.
    assert!(result.contains(GREP_WITNESS_WARNING), "{result}");
    assert!(result.contains("binary_files=1"));
}

#[test]
fn grep_cap_preserves_deterministic_depth_first_order() {
    let (dir, ws) = workspace();
    fs::create_dir(dir.path().join("a")).unwrap();
    fs::write(dir.path().join("a/z.rs"), "hit first\nhit second\n").unwrap();
    fs::write(dir.path().join("a.rs"), "hit later\n").unwrap();
    let expected = "a/z.rs:1:hit first\n";
    for _ in 0..3 {
        assert_eq!(
            body(&grep(&ws, json!({"pattern": "hit", "limit": 1}))),
            expected
        );
    }
}

/// The page footer; a page without a continuation omits it, which reads as a null cursor.
fn page(text: &str) -> Value {
    text.lines()
        .find_map(|line| line.strip_prefix("[page: ")?.strip_suffix(']'))
        .map_or_else(
            || json!({"next_cursor": null}),
            |line| serde_json::from_str(line).unwrap(),
        )
}

#[test]
fn grep_files_and_count_modes_summarize_without_edit_evidence() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("a.txt"), "hit\nmiss\nhit\n").unwrap();
    fs::write(dir.path().join("b.txt"), "hit\n").unwrap();
    fs::write(dir.path().join("c.txt"), "none\n").unwrap();
    let files = grep(&ws, json!({"pattern": "hit", "output": "files"}));
    assert_eq!(
        body(&files),
        "a.txt (2 matches)\nb.txt (1 match)\n",
        "{files}"
    );
    assert!(files.contains("[coverage: files=2; matches=3;"), "{files}");
    assert!(
        !files.contains('#'),
        "summary pages carry no edit tags: {files}"
    );
    let count = grep(&ws, json!({"pattern": "hit", "output": "count"}));
    assert_eq!(body(&count), "3 matches in 2 files\n", "{count}");
    let multiline = grep(&ws, json!({"pattern": "hit\\nmiss", "output": "count"}));
    assert_eq!(body(&multiline), "1 match in 1 file\n", "{multiline}");
    let none = grep(&ws, json!({"pattern": "NOPE", "output": "files"}));
    assert_eq!(body(&none), "no matches\n");
    assert_eq!(page(&none)["next_cursor"], Value::Null);
    assert!(run(&ws, "grep", json!({"pattern": "hit", "output": "rows"})).is_error);
    assert!(
        run(
            &ws,
            "grep",
            json!({"pattern": "hit", "output": "files", "cursor": "1:0:a.txt"})
        )
        .is_error
    );
}

#[test]
fn grep_files_mode_pages_over_files_with_cursor_and_skip() {
    let (dir, ws) = workspace();
    for i in 0..5 {
        fs::write(dir.path().join(format!("f{i}.txt")), "hit\nhit\n").unwrap();
    }
    fs::write(dir.path().join(".gitignore"), "ignored/\n").unwrap();
    fs::create_dir(dir.path().join("ignored")).unwrap();
    fs::write(dir.path().join("ignored/x.txt"), "hit\n").unwrap();
    let first = grep(
        &ws,
        json!({"pattern": "hit", "output": "files", "limit": 2}),
    );
    assert_eq!(
        body(&first),
        "f0.txt (2 matches)\nf1.txt (2 matches)\n",
        "{first}"
    );
    assert!(first.contains("page_capped_by=file limit of 2"), "{first}");
    let next = page(&first);
    assert_eq!(next["next_cursor"], json!("0:0:f2.txt"));
    let second = grep(
        &ws,
        json!({"pattern": "hit", "output": "files", "limit": 2,
            "cursor": next["next_cursor"]}),
    );
    assert_eq!(
        body(&second),
        "f2.txt (2 matches)\nf3.txt (2 matches)\n",
        "{second}"
    );
    let skipped = grep(
        &ws,
        json!({"pattern": "hit", "output": "files", "cursor": "4"}),
    );
    assert_eq!(body(&skipped), "f4.txt (2 matches)\n", "{skipped}");
    let all = grep(&ws, json!({"pattern": "hit", "output": "count"}));
    assert_eq!(body(&all), "10 matches in 5 files\n", "{all}");
}

#[test]
fn capped_lines_pages_suggest_files_mode_and_default_output_is_unchanged() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("a.txt"), "hit\n").unwrap();
    fs::write(dir.path().join("b.txt"), "hit\n").unwrap();
    let plain = grep(&ws, json!({"pattern": "hit", "context": 0}));
    let explicit = grep(
        &ws,
        json!({"pattern": "hit", "output": "lines", "context": 0}),
    );
    assert_eq!(plain, explicit);
    assert_eq!(body(&plain), "a.txt:1:hit\nb.txt:1:hit\n");
    assert!(!plain.contains("output=\"files\""), "{plain}");
    let capped = grep(&ws, json!({"pattern": "hit", "limit": 1}));
    assert!(
        capped.contains("; output=\"files\" lists matching files with match counts"),
        "{capped}"
    );
    fs::write(dir.path().join("many.txt"), "hit\n".repeat(30)).unwrap();
    let per_file = grep(&ws, json!({"pattern": "hit"}));
    assert!(per_file.contains("per_file_cap="), "{per_file}");
    assert!(per_file.contains("output=\"files\""), "{per_file}");
}

#[test]
fn many_double_star_segments_match_in_bounded_time() {
    let (_dir, ws) = workspace();
    let glob = Glob::new(&ws, "**/*/**/*/**/*/**/*/**/*/**/*/**/x").unwrap();
    let deep = vec!["d"; 60].join("/") + "/y";
    let started = std::time::Instant::now();
    assert!(!glob.matches(&deep));
    assert!(glob.matches(&(vec!["d"; 60].join("/") + "/x")));
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
    // Semantics: `**` takes zero or more whole segments, `*` exactly one.
    let glob = Glob::new(&ws, "src/**/*.rs").unwrap();
    assert!(glob.matches("src/a.rs") && glob.matches("src/a/b/c.rs"));
    assert!(!glob.matches("src") && !glob.matches("lib/a.rs"));
    let glob = Glob::new(&ws, "a/*/b").unwrap();
    assert!(glob.matches("a/x/b") && !glob.matches("a/b") && !glob.matches("a/x/y/b"));
}

/// A tree of many small files, a few of them binary or unreadable-by-policy, with repeated hits.
fn many_files(dir: &tempfile::TempDir) {
    for d in 0..6 {
        let sub = dir.path().join(format!("d{d:02}"));
        fs::create_dir_all(sub.join("nested")).unwrap();
        for f in 0..20 {
            let body: String = (0..30)
                .map(|l| {
                    if (l + f + d) % 7 == 0 {
                        format!("needle {d}-{f}-{l}\n")
                    } else {
                        format!("filler {l}\n")
                    }
                })
                .collect();
            fs::write(sub.join(format!("f{f:02}.txt")), &body).unwrap();
            fs::write(sub.join("nested").join(format!("g{f:02}.txt")), &body).unwrap();
        }
        fs::write(sub.join("blob.bin"), b"needle\0\x01").unwrap();
    }
}

#[test]
fn parallel_and_serial_grep_pages_are_byte_identical() {
    let (dir, ws) = workspace();
    many_files(&dir);
    let cases = [
        json!({"pattern": "needle"}),
        json!({"pattern": "needle", "context": 2}),
        json!({"pattern": "needle [0-3]-1", "limit": 7}),
        json!({"pattern": "needle", "output": "files"}),
        json!({"pattern": "needle", "output": "count"}),
        json!({"pattern": "needle", "output": "files", "limit": 5, "cursor": "3"}),
        json!({"pattern": "needle\\n", "multiline": true, "limit": 40}),
        json!({"pattern": "absent-token"}),
        json!({"pattern": "needle", "glob": "**/g*.txt", "cursor": "11"}),
        json!({"pattern": "needle", "limit": 1}),
    ];
    for args in cases {
        let serial = grep_with_workers(&ws, &args, 1);
        let parallel = grep_with_workers(&ws, &args, 4);
        assert_eq!(parallel, serial, "{args}");
    }
}

#[test]
fn parallel_grep_cursors_resume_exactly_like_serial_ones() {
    let (dir, ws) = workspace();
    many_files(&dir);
    let mut args = json!({"pattern": "needle", "limit": 25});
    let mut collected = Vec::new();
    for _ in 0..40 {
        let serial = grep_with_workers(&ws, &args, 1).unwrap();
        assert_eq!(grep_with_workers(&ws, &args, 4).unwrap(), serial);
        collected.push(body(&serial).to_owned());
        let footer = page(&serial);
        if footer["next_cursor"].is_null() {
            break;
        }
        args["cursor"] = footer["next_cursor"].clone();
    }
    let total = grep_with_workers(&ws, &json!({"pattern": "needle", "limit": 1000}), 4).unwrap();
    let paged: usize = collected.iter().map(|page| page.lines().count()).sum();
    assert_eq!(
        paged,
        body(&total).lines().count(),
        "paging loses or repeats rows"
    );
}

fn search_state(mode: OutputMode, max_matches: usize) -> GrepState {
    GrepState {
        single_scope: None,
        upgrade: None,
        matcher: build_matcher("needle", false, false, false).unwrap(),
        multiline: false,
        invert: false,
        context: 0,
        max_matches,
        out: String::new(),
        matches: 0,
        skip: 0,
        resume: None,
        next: None,
        scanned: 0,
        unreadable: 0,
        oversized: 0,
        binary: 0,
        bytes: 0,
        read_bytes: 0,
        context_capped: 0,
        line_starts: Vec::new(),
        files: Vec::new(),
        file_matches: HashMap::new(),
        matched_files: HashSet::new(),
        page_matches: Vec::new(),
        row_ends: Vec::new(),
        blocked_row: false,
        cap: None,
        per_file: usize::MAX,
        capped_files: Vec::new(),
        mode,
        summary_files: 0,
        summary_rows: Vec::new(),
        preview: false,
        focus_line: None,
    }
}

fn run_batch(state: &mut GrepState, ws: &Workspace, paths: &mut Vec<PathBuf>, workers: usize) {
    with_prober(
        ws,
        workers,
        state.matcher.clone(),
        state.multiline,
        state.invert,
        state.mode,
        |prepare| {
            let _ = state.search_batch(ws, paths, &mut Vec::new(), prepare);
        },
    );
}

#[test]
fn anchored_grep_prunes_unrelated_subtrees_on_complete_and_capped_pages() {
    let (dir, ws) = workspace();
    // Exceed the depth bound with only a few dozen directories, not a huge entry matrix.
    let unrelated = dir.path().join("aaa").join("d/".repeat(41));
    fs::create_dir_all(&unrelated).unwrap();
    fs::write(unrelated.join("other.rs"), "needle\n").unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    for name in ["a.rs", "b.rs"] {
        fs::write(dir.path().join("src").join(name), "needle\n").unwrap();
    }
    for max in [1, 10] {
        let mut args = json!({"pattern": "needle", "glob": "src/**/*.rs", "limit": max});
        let serial = grep_with_workers(&ws, &args, 1).unwrap();
        assert!(!serial.contains("depth-capped directory"), "{serial}");
        assert_eq!(grep_with_workers(&ws, &args, 4).unwrap(), serial);
        if max == 1 {
            assert_eq!(body(&serial), "src/a.rs:1:needle\n");
            args["cursor"] = page(&serial)["next_cursor"].clone();
            let resumed = grep_with_workers(&ws, &args, 1).unwrap();
            assert_eq!(body(&resumed), "src/b.rs:1:needle\n");
            assert_eq!(grep_with_workers(&ws, &args, 4).unwrap(), resumed);
        } else {
            assert!(serial.contains("walk complete"), "{serial}");
        }
    }
}

#[test]
fn grep_footer_reports_the_continuation_budget_cause_in_every_mode() {
    let (dir, ws) = workspace();
    let path = dir.path().join("next.txt");
    for mode in [OutputMode::Lines, OutputMode::Files, OutputMode::Count] {
        for (bytes, cap, expected) in [
            (MAX_GREP_BYTES, None, "byte limit of 64 MiB"),
            (0, None, "walk limit"),
            (0, Some("match limit of 1"), "match limit of 1"),
            (
                0,
                Some("output size limit of 48 KiB"),
                "output size limit of 48 KiB",
            ),
        ] {
            let mut state = search_state(mode, 1);
            state.bytes = bytes;
            state.cap = cap.map(str::to_string);
            let next = Some((path.clone(), 0));
            let text = if mode == OutputMode::Lines {
                state
                    .finish(&ws, next, "", false)
                    .map(|page| page.publish(&ws, "").0)
            } else {
                state.finish_summary(&ws, next, "", false)
            }
            .unwrap();
            assert!(
                text.contains(&format!("page_capped_by={expected};")),
                "{text}"
            );
            assert_eq!(page(&text)["next_cursor"], json!("0:0:next.txt"));
        }
    }
}

#[test]
fn parallel_search_reserves_actual_reads_before_dispatch() {
    let (dir, ws) = workspace();
    // Reusing one large source avoids a 256 MiB on-disk fixture. Each batch
    // entry still performs a real file read, just as distinct paths would.
    let path = dir.path().join("large.txt");
    fs::write(&path, vec![b'x'; MAX_GREP_FILE as usize]).unwrap();
    for mode in [OutputMode::Lines, OutputMode::Files, OutputMode::Count] {
        let mut state = search_state(mode, 1000);
        let mut paths = vec![path.clone(); PARALLEL_BATCH];
        run_batch(&mut state, &ws, &mut paths, 8);
        assert_eq!(state.read_bytes, MAX_GREP_BYTES);
        assert_eq!(state.bytes, MAX_GREP_BYTES);
        assert_eq!(state.scanned as u64, MAX_GREP_BYTES / MAX_GREP_FILE);
        assert_eq!(state.next, Some((path.clone(), 0)));
    }
}

#[test]
fn early_page_stop_reads_only_one_bounded_microbatch() {
    let (dir, ws) = workspace();
    let mut paths = Vec::new();
    for index in 0..PARALLEL_BATCH {
        let path = dir.path().join(format!("{index:02}.txt"));
        fs::write(&path, "needle\n").unwrap();
        paths.push(path);
    }
    for mode in [OutputMode::Lines, OutputMode::Files] {
        let mut state = search_state(mode, 1);
        run_batch(&mut state, &ws, &mut paths.clone(), 8);
        assert_eq!(state.read_bytes, PREFETCH_FILES as u64 * 7);
        assert_eq!(state.bytes, 14);
        assert_eq!(state.next, Some((paths[1].clone(), 0)));
    }
}

#[test]
fn prefetched_rows_use_observed_bytes_but_stale_witnesses_are_refused() {
    let (dir, ws) = workspace();
    let path = dir.path().join("source.txt");
    fs::write(&path, "needle original\n").unwrap();
    let mut state = search_state(OutputMode::Lines, 10);
    let probed = probe(&ws, &path, &state.matcher, false, false, OutputMode::Lines);
    fs::write(&path, "replacement\n").unwrap();
    state.search_file(&ws, &path, &mut Vec::new(), Some(probed));
    assert_eq!(state.read_bytes, 0, "rendering must not reopen a probe");
    let (output, _) = state.finish(&ws, None, "", true).unwrap().publish(&ws, "");
    assert!(output.contains("needle original"), "{output}");
    assert!(output.contains(GREP_WITNESS_WARNING), "{output}");
}

#[test]
fn residual_batch_stops_preserve_serial_walk_coverage() {
    for files in [1, 7, PARALLEL_BATCH] {
        let (dir, ws) = workspace();
        for index in 0..files {
            fs::write(
                dir.path().join(format!("{index:02}.txt")),
                "needle\nneedle\n",
            )
            .unwrap();
        }
        // These entries are past the stopping file, but discovery can visit them
        // before the residual batch is searched. They must not affect coverage.
        fs::create_dir(dir.path().join("zzz")).unwrap();
        fs::write(dir.path().join("zzz/.gitignore"), "*\n").unwrap();
        fs::write(dir.path().join("zzz/ignored.txt"), "needle\n").unwrap();
        let args = json!({"pattern":"needle", "limit":files * 2 - 1});
        assert_eq!(
            grep_with_workers(&ws, &args, 4),
            grep_with_workers(&ws, &args, 1)
        );
        let args = json!({"pattern":"needle", "path":"00.txt", "limit":1});
        assert_eq!(
            grep_with_workers(&ws, &args, 4),
            grep_with_workers(&ws, &args, 1)
        );
    }
}

#[test]
fn parallel_page_coverage_stops_in_the_scope_that_filled_the_page() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("first.txt"), "needle\n").unwrap();
    let stop_scope = dir.path().join("second");
    fs::create_dir(&stop_scope).unwrap();
    fs::write(stop_scope.join("a.txt"), "needle\n").unwrap();
    fs::create_dir_all(stop_scope.join("z/").join("deep/".repeat(41))).unwrap();
    fs::write(dir.path().join("third.txt"), "needle\n").unwrap();
    for output in ["lines", "files"] {
        let args = json!({
            "path": "first.txt;second;third.txt", "pattern": "needle", "limit": 1,
            "output": output,
        });
        let serial = grep_with_workers(&ws, &args, 1).unwrap();
        assert_eq!(page(&serial)["next_cursor"], json!("0:0:second/a.txt"));
        assert_eq!(grep_with_workers(&ws, &args, 4).unwrap(), serial);
    }
}

/// Opt-in offline measurement; correctness is checked before any timing is reported.
#[test]
#[ignore = "offline retrieval measurement; run with --ignored --nocapture --test-threads=1"]
fn retrieval_measurement_matrix() {
    use std::time::Instant;
    const SAMPLES: usize = 20;
    for (case, size, max_matches, resumed) in [
        ("small", 256, 1000, false),
        ("large", 1024 * 1024, 1000, false),
        ("match-heavy", 4096, 1000, false),
        ("early-stop", 256, 1, false),
        ("resumed", 256, 7, true),
    ] {
        let source = if case == "match-heavy" {
            "needle\n".repeat(size / 7)
        } else {
            format!("needle\n{}\n", "x".repeat(size - 8))
        };
        let make_fixture = || {
            let (dir, ws) = workspace();
            let paths: Vec<_> = (0..32)
                .map(|n| {
                    let path = dir.path().join(format!("{n:03}.txt"));
                    fs::write(&path, &source).unwrap();
                    path
                })
                .collect();
            (dir, ws, paths)
        };
        let (_dir, ws, paths) = make_fixture();
        let mut args = json!({"pattern":"needle", "limit":max_matches});
        if resumed {
            let first = grep_with_workers(&ws, &args, 1).unwrap();
            let footer = page(&first);
            args["cursor"] = footer["next_cursor"].clone();
        }
        let expected = grep_with_workers(&ws, &args, 1).unwrap();
        assert_eq!(expected, grep_with_workers(&ws, &args, 4).unwrap());
        for workers in [1, 4] {
            // Isolate the content kernel's real counters from directory/witness I/O.
            let mut state = search_state(OutputMode::Lines, max_matches);
            let start = if resumed { 7 } else { 0 };
            run_batch(&mut state, &ws, &mut paths[start..].to_vec(), workers);
            assert_eq!(state.read_bytes % source.len() as u64, 0);
            let reads = state.read_bytes / source.len() as u64;
            assert!(state.read_bytes <= MAX_GREP_BYTES);
            for cache in ["fresh-workspace", "warm"] {
                let mut samples = Vec::new();
                for _ in 0..SAMPLES {
                    // Fresh path/invocation, NOT an OS cache purge: writes can warm page cache.
                    let fresh = (cache == "fresh-workspace").then(make_fixture);
                    let target = fresh.as_ref().map_or(&ws, |(_, ws, _)| ws);
                    let started = Instant::now();
                    let observed = grep_with_workers(target, &args, workers).unwrap();
                    samples.push(started.elapsed().as_secs_f64() * 1000.0);
                    assert_eq!(expected, observed);
                }
                samples.sort_by(f64::total_cmp);
                println!(
                    "RETRIEVAL_MEASUREMENT {}",
                    json!({
                        "case":case, "workers":workers, "cache":cache, "samples":SAMPLES,
                        "p50_ms":samples[SAMPLES / 2 - 1], "p95_ms":samples[SAMPLES * 95 / 100 - 1],
                        "content_reads":reads, "content_bytes":state.read_bytes,
                        "peak_content_buffer_bound_bytes":source.len() * if workers == 1 { 1 } else { PREFETCH_FILES },
                        "identical_results":true
                    })
                );
            }
        }
    }
}

#[test]
fn glob_no_match_with_spaces_says_whitespace_is_literal() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("game.rs"), "x\n").unwrap();
    fs::write(dir.path().join("my game.rs"), "x\n").unwrap();
    // Whitespace is literal and never separates patterns, including inside braces, so these
    // empty results carry the hint.
    for pattern in ["*snake* *game*", "{*snake*, *game*}", "my  game.rs"] {
        let text = run(&ws, "glob", json!({"pattern": pattern})).text;
        assert!(
            text.contains("pattern_hint=whitespace is literal"),
            "{pattern}: {text}"
        );
        assert!(!text.contains("spaces included"), "{text}");
    }
    // Brace alternatives without whitespace match and get no hint; a literal filename with a
    // space is found without one.
    let braces = run(&ws, "glob", json!({"pattern": "{*snake*,game.rs}"})).text;
    assert_eq!(body(&braces), "game.rs\n", "{braces}");
    assert!(!braces.contains("pattern_hint="), "{braces}");
    let spaced = run(&ws, "glob", json!({"pattern": "my game.rs"})).text;
    assert_eq!(body(&spaced), "my game.rs\n", "{spaced}");
    assert!(!spaced.contains("pattern_hint="), "{spaced}");
}

#[test]
fn a_search_scoped_to_a_subdirectory_honours_its_ancestors_ignore_rules() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join(".gitignore"), "dist/\n").unwrap();
    fs::create_dir_all(dir.path().join("packages")).unwrap();
    fs::write(dir.path().join("packages/.gitignore"), "*.gen.js\n").unwrap();
    for path in [
        "packages/web/src/app.js",
        "packages/web/dist/app.js",
        "packages/web/src/api.gen.js",
    ] {
        let full = dir.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, "needle\n").unwrap();
    }
    let found = grep(&ws, json!({"pattern": "needle", "path": "packages/web"}));
    assert!(found.contains("src/app.js"), "{found}");
    assert!(
        !found.contains("dist/app.js"),
        "root rule applies below the scope: {found}"
    );
    assert!(
        !found.contains("api.gen.js"),
        "intermediate rule applies too: {found}"
    );
    // An ignored directory requested explicitly is still searched.
    let explicit = grep(
        &ws,
        json!({"pattern": "needle", "path": "packages/web/dist"}),
    );
    assert!(explicit.contains("app.js"), "{explicit}");
}

#[test]
fn glob_preview_is_opt_in_and_only_returned_rows_are_editable_after_resume() {
    let (dir, ws) = workspace();
    let ws = ws.with_edit_mode(crate::tools::EditMode::Hashline);
    let source = format!("def total():\n{}", "    value = 1\n".repeat(44));
    fs::write(dir.path().join("calc.py"), &source).unwrap();
    let plain = glob_tool(&ws, &json!({"pattern":"*.py"})).unwrap();
    assert_eq!(
        plain,
        glob_tool(&ws, &json!({"pattern":"*.py", "preview":false})).unwrap()
    );
    assert!(!plain.contains("1:def total()"), "{plain}");
    let args = json!({"pattern":"*.py", "preview":true});
    let shown = glob_tool(&ws, &args).unwrap();
    assert!(shown.contains("40:    value = 1"), "{shown}");
    assert!(!shown.contains("41:    value = 1"), "{shown}");
    let tag = crate::tools::edit::hashline::tag_of(&source);
    let resumed = Workspace::new(dir.path()).unwrap();
    crate::tools::edit::hashline::rehydrate(&resumed, [("glob", &args, shown.as_str())]);
    let unseen = format!("[calc.py#{tag}]\nPUT 41.=41:\n+    value = 2\n");
    assert!(crate::tools::edit::hashline::edit(&resumed, &unseen).is_err());
    let edit = format!("[calc.py#{tag}]\nPUT 2.=2:\n+    value = 2\n");
    crate::tools::edit::hashline::edit(&resumed, &edit).unwrap();
    assert!(
        fs::read_to_string(dir.path().join("calc.py"))
            .unwrap()
            .starts_with("def total():\n    value = 2\n")
    );
    let stale = Workspace::new(dir.path()).unwrap();
    crate::tools::edit::hashline::rehydrate(&stale, [("glob", &args, shown.as_str())]);
    assert!(crate::tools::edit::hashline::edit(&stale, &edit).is_err());
}

#[test]
fn glob_preview_preserves_pagination_and_does_not_witness_unlisted_files() {
    let (dir, ws) = workspace();
    let ws = ws.with_edit_mode(crate::tools::EditMode::Hashline);
    for name in ["a.py", "b.py", "c.py", "d.py"] {
        fs::write(dir.path().join(name), "value = 1\n").unwrap();
    }
    let first = glob_tool(&ws, &json!({"pattern":"*.py", "preview":true, "limit":1})).unwrap();
    assert_eq!(
        glob_source_targets(&ws, &json!({"pattern":"*.py", "preview":true}), &first),
        vec!["a.py"]
    );
    let continuation = page(&first);
    let args =
        json!({"pattern":"*.py", "preview":true, "limit":1, "cursor":continuation["next_cursor"]});
    let next = glob_tool(&ws, &args).unwrap();
    assert_eq!(glob_source_targets(&ws, &args, &next), vec!["b.py"]);
    let tag = crate::tools::edit::hashline::tag_of("value = 1\n");
    let unseen = format!("[c.py#{tag}]\nPUT 1.=1:\n+value = 2\n");
    assert!(crate::tools::edit::hashline::edit(&ws, &unseen).is_err());
    let all = glob_tool(&ws, &json!({"pattern":"*.py", "preview":true})).unwrap();
    assert!(all.len() <= MAX_GREP_OUTPUT);
    assert_eq!(
        glob_source_targets(&ws, &json!({"pattern":"*.py", "preview":true}), &all),
        vec!["a.py", "b.py", "c.py"]
    );
    assert!(glob_source_targets(&ws, &json!({"pattern":"z*.py", "preview":true}), &all).is_empty());
    assert!(glob_source_targets(&ws, &json!({"pattern":"*.py"}), &all).is_empty());
}

#[test]
fn glob_preview_screens_secrets_and_skips_non_code_and_protected_files() {
    let (dir, ws) = workspace();
    let ws = ws
        .with_edit_mode(crate::tools::EditMode::Hashline)
        .with_protected_paths(&[dir.path().join("private")]);
    fs::create_dir(dir.path().join("private")).unwrap();
    for (path, source) in [
        ("secret.py", "key = 'sk-abcdefghijklmnopqrstuvwxyz123456'\n"),
        ("notes.txt", "noncode-marker\n"),
        ("private/hidden.py", "private_marker = 1\n"),
        ("safe.py", "safe_marker = 1\n"),
    ] {
        fs::write(dir.path().join(path), source).unwrap();
    }
    let args = json!({"pattern":"*", "preview":true});
    let text = glob_tool(&ws, &args).unwrap();
    assert!(!text.contains("abcdefghijklmnopqrstuvwxyz"), "{text}");
    assert!(!text.contains("noncode-marker"), "{text}");
    assert!(!text.contains("private_marker"), "{text}");
    assert_eq!(glob_source_targets(&ws, &args, &text), vec!["safe.py"]);
    let source = fs::read_to_string(dir.path().join("secret.py")).unwrap();
    let tag = crate::tools::edit::hashline::tag_of(&source);
    assert!(
        crate::tools::edit::hashline::edit(
            &ws,
            &format!("[secret.py#{tag}]\nPUT 1.=1:\n+value = 2\n")
        )
        .is_err()
    );
}

#[test]
fn glob_preview_restoration_honors_multiple_scopes() {
    let (dir, ws) = workspace();
    for folder in ["a", "b", "c"] {
        fs::create_dir(dir.path().join(folder)).unwrap();
        fs::write(dir.path().join(folder).join("calc.py"), "value = 1\n").unwrap();
    }
    let args = json!({"pattern":"*.py", "path":"a;b", "preview":true});
    let text = glob_tool(&ws, &args).unwrap();
    assert_eq!(
        glob_source_targets(&ws, &args, &text),
        vec!["a/calc.py", "b/calc.py"]
    );
    assert_eq!(
        glob_source_targets(
            &ws,
            &json!({"pattern":"*.py", "path":"a", "preview":true}),
            &text
        ),
        vec!["a/calc.py"]
    );
    #[cfg(unix)]
    {
        let replaced = dir.path().join("a/calc.py");
        fs::remove_file(&replaced).unwrap();
        symlink(dir.path().join("b/calc.py"), replaced).unwrap();
        assert_eq!(glob_source_targets(&ws, &args, &text), vec!["b/calc.py"]);
    }
}

#[test]
fn broad_glob_preview_includes_a_test_without_growing_its_budget_or_path_page() {
    let (dir, ws) = workspace();
    let ws = ws.with_edit_mode(crate::tools::EditMode::Hashline);
    for name in [
        "billing.py",
        "check_environment.py",
        "checkout.py",
        "test_billing.py",
    ] {
        fs::write(dir.path().join(name), "value = 1\n").unwrap();
    }
    let plain = glob_tool(&ws, &json!({"pattern":"*.py"})).unwrap();
    let args = json!({"pattern":"*.py", "preview":true});
    let text = glob_tool(&ws, &args).unwrap();
    assert!(
        text.starts_with(&plain),
        "the sorted page and coverage must not change: {text}"
    );
    assert_eq!(
        glob_source_targets(&ws, &args, &text),
        vec!["test_billing.py", "billing.py", "check_environment.py"]
    );
    assert!(text.len() - plain.len() <= 6 * 1024);
    let first = glob_tool(&ws, &json!({"pattern":"*.py", "preview":true, "limit":1})).unwrap();
    assert_eq!(glob_source_targets(&ws, &args, &first), vec!["billing.py"]);
}

#[test]
fn glob_test_preference_stays_inside_the_first_sixteen_returned_paths() {
    let (dir, ws) = workspace();
    for index in 0..16 {
        fs::write(dir.path().join(format!("a{index:02}.py")), "value = 1\n").unwrap();
    }
    fs::write(dir.path().join("test_last.py"), "test_marker = 1\n").unwrap();
    let args = json!({"pattern":"*.py", "preview":true});
    let text = glob_tool(&ws, &args).unwrap();
    assert_eq!(
        glob_source_targets(&ws, &args, &text),
        vec!["a00.py", "a01.py", "a02.py"]
    );
    assert!(!text.contains("test_marker"));
}

#[test]
fn glob_preview_recognizes_common_test_names_but_not_incidental_substrings() {
    for (name, preferred) in [
        ("test_invoice.py", true),
        ("invoice_test.go", true),
        ("invoice.test.ts", true),
        ("InvoiceTest.java", true),
        ("tests/invoice.rs", true),
        ("spec/invoice.rb", true),
        ("contest.py", false),
    ] {
        let (dir, ws) = workspace();
        for source in ["a.py", "b.py", "c.py", name] {
            let path = dir.path().join(source);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "value = 1\n").unwrap();
        }
        let args = json!({"pattern":"*", "preview":true});
        let text = glob_tool(&ws, &args).unwrap();
        let targets = glob_source_targets(&ws, &args, &text);
        assert_eq!(targets.len(), 3, "{name}: {text}");
        assert_eq!(
            targets.contains(&name.to_owned()),
            preferred,
            "{name}: {text}"
        );
    }
}

#[test]
fn grep_automatically_witnesses_one_enclosing_declaration() {
    let (dir, ws) = workspace();
    let ws = ws.with_edit_mode(crate::tools::EditMode::Hashline);
    let source = "unrelated = 0\n\ndef calc():\n    a = 1\n    b = 2\n    c = 3\n    return needle(a, b, c)\n";
    let path = dir.path().join("calc.py");
    fs::write(&path, source).unwrap();
    let args = json!({"pattern":"needle", "literal":true});
    let shown = grep(&ws, args.clone());
    let old_page = grep(
        &ws,
        json!({"pattern":"needle", "literal":true, "preview":false}),
    );
    assert!(shown.starts_with(&old_page), "{shown}");
    assert!(shown.contains("\n3:def calc():\n"), "{shown}");
    assert!(!shown.contains("unrelated"), "{shown}");
    assert_eq!(grep_source_targets(&ws, &args, &shown), vec!["calc.py"]);

    let tag = crate::tools::edit::hashline::tag_of(source);
    let edit = format!("[calc.py#{tag}]\nPUT 3.=3:\n+def updated():\n");
    let resumed = Workspace::new(dir.path()).unwrap();
    crate::tools::edit::hashline::rehydrate(&resumed, [("grep", &args, shown.as_str())]);
    crate::tools::edit::hashline::edit(&resumed, &edit).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        source.replace("calc()", "updated()")
    );

    let stale = Workspace::new(dir.path()).unwrap();
    crate::tools::edit::hashline::rehydrate(&stale, [("grep", &args, shown.as_str())]);
    assert!(crate::tools::edit::hashline::edit(&stale, &edit).is_err());
}

#[test]
fn grep_numbered_excerpt_is_small_and_requires_an_unambiguous_default_result() {
    let (dir, ws) = workspace();
    let path = dir.path().join("calc.py");
    let source = format!(
        "def calc():\n{}    return needle()\n",
        "    n = 1\n".repeat(44)
    );
    fs::write(&path, &source).unwrap();
    let args = json!({"pattern":"needle"});
    let shown = grep(&ws, args.clone());
    assert!(shown.contains("\n43:    n = 1\n"), "{shown}");
    assert!(shown.contains("\n46:    return needle()\n"), "{shown}");
    assert!(!shown.contains("\n42:    n = 1"), "{shown}");

    fs::write(dir.path().join("single.py"), "x = 1\n").unwrap();
    for options in [
        json!({"preview":false}),
        json!({"context":0}),
        json!({"cursor":"0"}),
        json!({"multiline":true}),
        json!({"output":"files"}),
        json!({"output":"count"}),
        json!({"pattern":"$", "path":"single.py"}),
    ] {
        let mut call = args.clone();
        call.as_object_mut()
            .unwrap()
            .extend(options.as_object().unwrap().clone());
        let out = grep(&ws, call);
        assert!(!out.contains("Source excerpts"), "{out}");
    }

    fs::write(&path, format!("{source}\nneedle()\n")).unwrap();
    let multi = grep(&ws, args.clone());
    assert!(multi.contains("results=2"), "{multi}");
    // Two nearby matches in one file share one merged excerpt.
    assert!(multi.contains("Source excerpts"), "{multi}");
    assert!(multi.contains("\n48:needle()\n"), "{multi}");
    assert_eq!(grep_source_targets(&ws, &args, &multi), vec!["calc.py"]);
    // Four matching files exceed the small-page excerpt limit.
    for name in ["b.py", "c.py", "d.py"] {
        fs::write(dir.path().join(name), "def f():\n    return needle()\n").unwrap();
    }
    let wide = grep(&ws, args.clone());
    assert!(!wide.contains("Source excerpts"), "{wide}");
    fs::remove_file(dir.path().join("d.py")).unwrap();
    let few = grep(&ws, args.clone());
    assert!(few.contains("Source excerpts"), "{few}");
    assert!(few.contains("\n2:    return needle()\n"), "{few}");
    for name in ["b.py", "c.py"] {
        fs::remove_file(dir.path().join(name)).unwrap();
    }
    let capped = grep(&ws, json!({"pattern":"needle", "limit":1}));
    assert!(page(&capped)["next_cursor"].is_string(), "{capped}");
    assert!(!capped.contains("Source excerpts"), "{capped}");

    fs::write(
        &path,
        format!("key = 'sk-abcdefghijklmnopqrstuvwxyz123456'\n{source}"),
    )
    .unwrap();
    let screened = grep(&ws, args);
    assert!(!screened.contains("Source excerpts"), "{screened}");
    assert!(
        !screened.contains("abcdefghijklmnopqrstuvwxyz"),
        "{screened}"
    );
}

#[test]
fn grep_focus_witnesses_only_the_selected_match_neighborhood_and_keeps_the_page() {
    let (dir, ws) = workspace();
    let path = dir.path().join("calc.py");
    let source = "def first():\n    return needle(1)\n\ndef selected():\n    value = 7\n    return needle(value)\n";
    fs::write(&path, source).unwrap();
    let mut args = json!({"pattern":"needle", "path":"calc.py", "context":0});
    let plain = grep(&ws, args.clone());
    args["focus_line"] = json!(6);
    let shown = grep(&ws, args.clone());
    let excerpt = shown.strip_prefix(&plain).unwrap();
    assert!(excerpt.contains("\n4:def selected():\n"), "{excerpt}");
    assert!(
        excerpt.contains("\n6:    return needle(value)\n"),
        "{excerpt}"
    );
    assert!(!excerpt.contains("def first"), "{excerpt}");

    let tag = crate::tools::edit::hashline::tag_of(source);
    for resumed in [false, true] {
        fs::write(&path, source).unwrap();
        let ws = Workspace::new(dir.path()).unwrap();
        if resumed {
            crate::tools::edit::hashline::rehydrate(&ws, [("grep", &args, shown.as_str())]);
        } else {
            grep(&ws, args.clone());
        }
        let unseen = format!("[calc.py#{tag}]\nPUT 1.=1:\n+def not_seen():\n");
        assert!(crate::tools::edit::hashline::edit(&ws, &unseen).is_err());
        let shown = format!("[calc.py#{tag}]\nPUT 5.=5:\n+    value = 8\n");
        crate::tools::edit::hashline::edit(&ws, &shown).unwrap();
    }

    let stale = Workspace::new(dir.path()).unwrap();
    crate::tools::edit::hashline::rehydrate(&stale, [("grep", &args, shown.as_str())]);
    let edit = format!("[calc.py#{tag}]\nPUT 4.=4:\n+def stale():\n");
    assert!(crate::tools::edit::hashline::edit(&stale, &edit).is_err());
}

#[test]
fn grep_focus_never_uses_context_only_filtered_or_paged_away_matches() {
    let (dir, ws) = workspace();
    fs::write(
        dir.path().join("calc.py"),
        "def first():\n    return needle(1)\n\ndef second():\n    return needle(2)\n",
    )
    .unwrap();
    let base = json!({"pattern":"needle", "path":"calc.py", "context":1});
    for options in [
        json!({"focus_line":1}),
        json!({"focus_line":2, "glob":"*.go"}),
        json!({"focus_line":5, "limit":1}),
        json!({"focus_line":2, "cursor":"1"}),
    ] {
        let mut args = base.clone();
        args.as_object_mut()
            .unwrap()
            .extend(options.as_object().unwrap().clone());
        let shown = grep(&ws, args.clone());
        args.as_object_mut().unwrap().remove("focus_line");
        let plain = grep(&ws, args);
        let receipt = shown.strip_prefix(&plain).unwrap();
        assert!(receipt.starts_with("[grep focus:"), "{shown}");
        assert!(!shown.contains("Source excerpts"), "{shown}");
    }
    let shown = grep(
        &ws,
        json!({"pattern":"needle", "path":"calc.py", "limit":1, "cursor":"1", "focus_line":5}),
    );
    assert!(shown.contains("\n4:def second():\n"), "{shown}");
}

#[test]
fn grep_focus_prioritizes_the_selected_row_and_screens_the_matched_revision() {
    let (dir, ws) = workspace();
    let path = dir.path().join("calc.py");
    let source = format!(
        "def first():\n    {}\n    return needle()\n",
        "#".repeat(2500)
    );
    let args = json!({"pattern":"needle", "path":"calc.py", "context":0, "focus_line":3});
    fs::write(&path, &source).unwrap();
    let shown = grep(&ws, args.clone());
    assert!(shown.contains("\n3:    return needle()\n"), "{shown}");
    assert!(shown.len() <= MAX_GREP_OUTPUT);

    fs::write(
        &path,
        format!("{source}key = 'sk-abcdefghijklmnopqrstuvwxyz123456'\n"),
    )
    .unwrap();
    let screened = grep(&ws, args);
    assert!(!screened.contains("Source excerpts"), "{screened}");
    assert!(!screened.contains("abcdefghijklmnopqrstuvwxyz"));

    let mut state = search_state(OutputMode::Lines, 10);
    state.focus_line = Some(3);
    let mut bytes = source.into_bytes();
    state.absorb(
        &ws,
        &path,
        false,
        Read::Text(bytes.len() as u64),
        None,
        &mut bytes,
    );
    fs::write(&path, "def changed():\n    pass\n    return needle()\n").unwrap();
    let (mut stale, focused) = state
        .finish(&ws, None, "walk complete", true)
        .unwrap()
        .publish(&ws, "");
    preview::append_focused(&ws, focused.as_ref(), 3, &mut stale);
    assert!(stale.contains("[grep focus:"), "{stale}");
    assert!(!stale.contains("Source excerpts"), "{stale}");
}

#[test]
fn grep_focus_refuses_ambiguous_paths_and_incompatible_modes() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("calc.py"), "needle()\n").unwrap();
    for options in [
        json!({"focus_line":0}),
        json!({"path":"."}),
        json!({"path":"calc.py;missing.py"}),
        json!({"path":"artifact://unused"}),
        json!({"output":"files"}),
        json!({"invert":true}),
        json!({"multiline":true}),
        json!({"preview":true}),
    ] {
        let mut args = json!({"pattern":"needle", "path":"calc.py", "focus_line":1});
        args.as_object_mut()
            .unwrap()
            .extend(options.as_object().unwrap().clone());
        assert!(grep_tool(&ws, &args).is_err(), "{args}");
    }
}

#[test]
fn grep_preview_encloses_retained_matches_and_restores_only_fresh_visible_rows() {
    let (dir, ws) = workspace();
    let ws = ws.with_edit_mode(crate::tools::EditMode::Hashline);
    let source = format!(
        "def unrelated():\n    return 0\n\ndef needle():\n{}",
        "    value = 1\n".repeat(44)
    );
    fs::write(dir.path().join("calc.py"), &source).unwrap();
    let plain = grep(&ws, json!({"pattern":"needle", "context":0}));
    assert_eq!(
        plain,
        grep(
            &ws,
            json!({"pattern":"needle", "preview":false, "context":0})
        )
    );
    let args = json!({"pattern":"needle", "preview":true, "context":0});
    let shown = grep(&ws, args.clone());
    assert!(shown.starts_with(&plain), "{shown}");
    assert!(shown.contains("4:def needle()"), "{shown}");
    assert!(shown.contains("43:    value = 1"), "{shown}");
    assert!(!shown.contains("44:    value = 1"), "{shown}");
    assert!(!shown.contains("1:def unrelated"), "{shown}");
    let tag = crate::tools::edit::hashline::tag_of(&source);
    let resumed = Workspace::new(dir.path()).unwrap();
    crate::tools::edit::hashline::rehydrate(&resumed, [("grep", &args, shown.as_str())]);
    let unseen = format!("[calc.py#{tag}]\nPUT 44.=44:\n+    value = 9\n");
    assert!(crate::tools::edit::hashline::edit(&resumed, &unseen).is_err());
    let edit = format!("[calc.py#{tag}]\nPUT 5.=5:\n+    value = 2\n");
    crate::tools::edit::hashline::edit(&resumed, &edit).unwrap();
    let stale = Workspace::new(dir.path()).unwrap();
    crate::tools::edit::hashline::rehydrate(&stale, [("grep", &args, shown.as_str())]);
    assert!(crate::tools::edit::hashline::edit(&stale, &edit).is_err());
}

#[test]
fn grep_preview_screens_source_and_reports_unavailable_modes() {
    let (dir, ws) = workspace();
    fs::create_dir(dir.path().join("private")).unwrap();
    let ws = ws
        .with_edit_mode(crate::tools::EditMode::Hashline)
        .with_protected_paths(&[dir.path().join("private")]);
    for (path, source) in [
        (
            "a.py",
            "def needle():\n    key = 'sk-abcdefghijklmnopqrstuvwxyz123456'\n",
        ),
        ("b.txt", "needle\nnoncode-marker\n"),
        ("c.py", "def needle():\n    safe = 1\n"),
        (
            "private/hidden.py",
            "def needle():\n    private_marker = 1\n",
        ),
    ] {
        fs::write(dir.path().join(path), source).unwrap();
    }
    let args = json!({"pattern":"needle", "preview":true, "context":0});
    let shown = grep(&ws, args.clone());
    assert!(!shown.contains("abcdefghijklmnopqrstuvwxyz"), "{shown}");
    assert!(!shown.contains("noncode-marker"), "{shown}");
    assert!(!shown.contains("private_marker"), "{shown}");
    assert_eq!(grep_source_targets(&ws, &args, &shown), vec!["c.py"]);
    let secret = fs::read_to_string(dir.path().join("a.py")).unwrap();
    let tag = crate::tools::edit::hashline::tag_of(&secret);
    assert!(
        crate::tools::edit::hashline::edit(
            &ws,
            &format!("[a.py#{tag}]\nPUT 2.=2:\n+    safe = 2\n")
        )
        .is_err()
    );
    for mode in ["files", "count"] {
        let summary = grep(
            &ws,
            json!({"pattern":"needle", "preview":true, "output":mode}),
        );
        assert!(summary.contains("grep preview: unavailable"), "{summary}");
        assert!(grep_source_targets(&ws, &args, &summary).is_empty());
    }
    assert!(grep_tool(&ws, &json!({"pattern":"needle", "preview":"yes"})).is_err());
}

#[test]
fn grep_preview_bounds_files_and_preserves_continuation() {
    let (dir, ws) = workspace();
    for index in 0..18 {
        fs::write(
            dir.path().join(format!("a{index:02}.py")),
            "def needle():\n    value = 1\n",
        )
        .unwrap();
    }
    let args = json!({"pattern":"needle", "preview":true, "limit":1});
    let first = grep(&ws, args.clone());
    assert_eq!(grep_source_targets(&ws, &args, &first), vec!["a00.py"]);
    let next = grep(
        &ws,
        json!({"pattern":"needle", "preview":true, "limit":1,
        "cursor":page(&first)["next_cursor"]}),
    );
    assert_eq!(grep_source_targets(&ws, &args, &next), vec!["a01.py"]);
    let all = grep(&ws, json!({"pattern":"needle", "preview":true}));
    assert_eq!(
        grep_source_targets(&ws, &args, &all),
        vec!["a00.py", "a01.py", "a02.py"]
    );
    assert!(all.len() <= MAX_GREP_OUTPUT);
    assert!(
        grep_source_targets(
            &ws,
            &json!({"pattern":"needle", "preview":true, "path":"a17.py"}),
            &all
        )
        .is_empty()
    );
}

#[test]
fn grep_preview_reports_budget_omissions_and_refuses_changed_locations() {
    let (dir, ws) = workspace();
    let source = format!(
        "def needle():\n{}",
        format!("    needle = '{}'\n", "x".repeat(260)).repeat(220)
    );
    fs::write(dir.path().join("calc.py"), &source).unwrap();
    let args = json!({"pattern":"needle", "preview":true, "limit":1000});
    let shown = grep(&ws, args.clone());
    assert!(shown.len() <= MAX_GREP_OUTPUT, "{} bytes", shown.len());
    assert!(
        shown.contains("budget-limited declarations may be omitted"),
        "{shown}"
    );
    assert!(!page(&shown)["next_cursor"].is_null(), "{shown}");
    let next = grep(
        &ws,
        json!({"pattern":"needle", "preview":true, "limit":1000,
        "cursor":page(&shown)["next_cursor"]}),
    );
    assert!(next.contains("calc.py:"), "{next}");
    let mut state = search_state(OutputMode::Lines, 1000);
    state.preview = true;
    let mut bytes = source.as_bytes().to_vec();
    state.absorb(
        &ws,
        &dir.path().join("calc.py"),
        false,
        Read::Text(bytes.len() as u64),
        None,
        &mut bytes,
    );
    fs::write(dir.path().join("calc.py"), "def changed():\n    return 1\n").unwrap();
    let (stale, _) = state
        .finish(&ws, None, "walk complete", true)
        .unwrap()
        .publish(&ws, "");
    assert!(
        grep_source_targets(&ws, &args, &stale).is_empty(),
        "{stale}"
    );
    assert!(!stale.contains("1:def changed"), "{stale}");
}

#[test]
fn grep_and_glob_change_nothing_and_skip_protected_paths() {
    let (dir, ws) = workspace();
    let private = dir.path().join("private");
    fs::create_dir(&private).unwrap();
    fs::write(private.join("hidden.rs"), "needle_private\n").unwrap();
    fs::write(dir.path().join("open.rs"), "needle_open\n").unwrap();
    let ws = ws.with_protected_paths(std::slice::from_ref(&private));
    let open = dir.path().join("open.rs");
    let modified = fs::metadata(&open).unwrap().modified().unwrap();
    let found = run(&ws, "grep", json!({"pattern":"needle"}));
    assert!(found.text.contains("needle_open"), "{}", found.text);
    assert!(!found.text.contains("needle_private"), "{}", found.text);
    assert_eq!(
        found.execution.effects,
        crate::runtime::execution::Effects::Known
    );
    assert!(found.execution.changed_paths.is_empty());
    let globbed = run(&ws, "glob", json!({"pattern":"**/*.rs"}));
    assert!(globbed.text.contains("open.rs"), "{}", globbed.text);
    assert!(!globbed.text.contains("hidden.rs"), "{}", globbed.text);
    assert_eq!(
        globbed.execution.effects,
        crate::runtime::execution::Effects::Known
    );
    assert_eq!(fs::read_to_string(&open).unwrap(), "needle_open\n");
    assert_eq!(fs::metadata(&open).unwrap().modified().unwrap(), modified);
}

#[test]
fn grep_supports_exclusion_globs_word_and_invert() {
    let (dir, ws) = workspace();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::create_dir_all(dir.path().join("tests")).unwrap();
    fs::write(
        dir.path().join("src/lib.rs"),
        "let foo = 1;\nlet foobar = 2;\nlet bar = 3;\n",
    )
    .unwrap();
    fs::write(dir.path().join("tests/it.rs"), "let foo = 99;\n").unwrap();

    // Exclude tests via `!` in glob
    let excl = run(
        &ws,
        "grep",
        json!({"pattern":"foo","glob":"*.rs;!tests/**"}),
    );
    assert!(!excl.is_error, "{}", excl.text);
    assert!(excl.text.contains("src/lib.rs"), "{}", excl.text);
    assert!(!excl.text.contains("tests/it.rs"), "{}", excl.text);

    // Standalone exclusion glob (`!tests/**`)
    let excl_only = run(&ws, "grep", json!({"pattern":"foo","glob":"!tests/**"}));
    assert!(!excl_only.is_error, "{}", excl_only.text);
    assert!(excl_only.text.contains("src/lib.rs") && !excl_only.text.contains("tests/it.rs"));

    // Whole-word matching skips `foobar`
    let word = run(
        &ws,
        "grep",
        json!({"pattern":"foo","path":"src/lib.rs","word":true,"context":0}),
    );
    assert!(!word.is_error, "{}", word.text);
    assert!(word.text.contains("let foo = 1;"), "{}", word.text);
    assert!(!word.text.contains("foobar"), "{}", word.text);

    // Invert matching returns only non-matching lines
    let inv = run(
        &ws,
        "grep",
        json!({"pattern":"foo","path":"src/lib.rs","invert":true}),
    );
    assert!(!inv.is_error, "{}", inv.text);
    assert!(inv.text.contains("let bar = 3;"), "{}", inv.text);
    assert!(!inv.text.contains("foo"), "{}", inv.text);

    // Invert + multiline is rejected
    assert!(
        run(
            &ws,
            "grep",
            json!({"pattern":"foo","invert":true,"multiline":true})
        )
        .is_error
    );
}

#[test]
fn glob_supports_type_filter_and_mtime_sort() {
    let (dir, ws) = workspace();
    fs::create_dir_all(dir.path().join("alpha/sub")).unwrap();
    fs::create_dir_all(dir.path().join("beta")).unwrap();
    let older = dir.path().join("a_old.txt");
    let newer = dir.path().join("z_new.txt");
    fs::write(&older, "old\n").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(25));
    fs::write(&newer, "new\n").unwrap();

    let dirs = run(&ws, "glob", json!({"pattern":"**","type":"dir"}));
    assert!(!dirs.is_error, "{}", dirs.text);
    assert!(
        dirs.text.contains("alpha/") && dirs.text.contains("beta/"),
        "{}",
        dirs.text
    );
    assert!(!dirs.text.contains("a_old.txt"), "{}", dirs.text);

    let by_mtime = run(&ws, "glob", json!({"pattern":"*.txt","sort":"mtime"}));
    assert!(!by_mtime.is_error, "{}", by_mtime.text);
    let new_pos = by_mtime.text.find("z_new.txt").expect("z_new.txt");
    let old_pos = by_mtime.text.find("a_old.txt").expect("a_old.txt");
    assert!(
        new_pos < old_pos,
        "expected newest first:\n{}",
        by_mtime.text
    );
}

#[test]
fn glob_mtime_pages_report_one_cursor_and_only_unspent_skip() {
    let (dir, ws) = workspace();
    for (name, seconds) in [("a", 10), ("b", 30), ("c", 20), ("d", 30), ("e", 20)] {
        fs::File::create(dir.path().join(format!("{name}.txt")))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
            .unwrap();
    }
    let query = |cursor: Value| {
        let result = run(
            &ws,
            "glob",
            json!({"pattern":"*.txt", "sort":"mtime", "limit":2, "cursor":cursor}),
        );
        assert!(!result.is_error, "{}", result.text);
        result.text
    };
    let mut cursor = Value::Null;
    for (rows, next) in [
        ("b.txt\nd.txt\n", json!("2")),
        ("c.txt\ne.txt\n", json!("4")),
        ("a.txt\n", Value::Null),
    ] {
        let text = query(cursor);
        assert_eq!(body(&text), rows, "{text}");
        let expected = if next.is_null() { 0 } else { 1 };
        assert_eq!(
            text.lines()
                .filter(|line| line.starts_with("[page: "))
                .count(),
            expected,
            "{text}"
        );
        let footer = page(&text);
        assert_eq!(footer["next_cursor"], next, "{text}");
        assert!(footer.get("unused_skip").is_none(), "{text}");
        cursor = footer["next_cursor"].clone();
    }

    for (skip, unused) in [(5, 0), (7, 2), (u64::MAX, u64::MAX - 5)] {
        let text = query(json!(skip.to_string()));
        assert_eq!(body(&text), "no matches\n", "{text}");
        let expected = if unused == 0 {
            json!({"next_cursor": null})
        } else {
            json!({"next_cursor": null, "unused_skip": unused})
        };
        assert_eq!(page(&text), expected, "{text}");
    }
}

#[test]
fn glob_mtime_incomplete_walk_does_not_publish_a_global_cursor() {
    let (dir, ws) = workspace();
    for name in ["a.txt", "b.txt"] {
        fs::write(dir.path().join(name), "").unwrap();
    }
    let deep = (0..=super::super::walk::MAX_WALK_DEPTH)
        .fold(dir.path().to_path_buf(), |path, _| path.join("nested"));
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("newest.txt"), "").unwrap();
    for cursor in [Value::Null, json!("99")] {
        let result = run(
            &ws,
            "glob",
            json!({"pattern":"*.txt", "sort":"mtime", "limit":1, "cursor":cursor}),
        );
        assert!(!result.is_error, "{}", result.text);
        assert!(result.text.contains("truncated=true"), "{}", result.text);
        assert!(
            result.text.contains("partial mtime ranking"),
            "{}",
            result.text
        );
        assert!(!result.text.contains("[page: "), "{}", result.text);
    }
}

#[test]
fn glob_supports_semicolon_positive_lists_and_spaced_exclusions() {
    let (dir, ws) = workspace();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::create_dir_all(dir.path().join("tests")).unwrap();
    fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();
    fs::write(dir.path().join("tests/skip.rs"), "fn skip() {}\n").unwrap();
    fs::write(dir.path().join("notes.txt"), "ignore\n").unwrap();

    let multi = run(&ws, "glob", json!({"pattern":"*.rs;*.toml"}));
    assert!(!multi.is_error, "{}", multi.text);
    assert!(multi.text.contains("src/main.rs"), "{}", multi.text);
    assert!(multi.text.contains("Cargo.toml"), "{}", multi.text);
    assert!(!multi.text.contains("notes.txt"), "{}", multi.text);

    let spaced_excl = run(&ws, "glob", json!({"pattern":"*.rs; !tests/**"}));
    assert!(!spaced_excl.is_error, "{}", spaced_excl.text);
    assert!(
        spaced_excl.text.contains("src/main.rs"),
        "{}",
        spaced_excl.text
    );
    assert!(
        !spaced_excl.text.contains("tests/skip.rs"),
        "{}",
        spaced_excl.text
    );

    let inner_space_excl = run(&ws, "glob", json!({"pattern":"*.rs; ! tests/**"}));
    assert!(!inner_space_excl.is_error, "{}", inner_space_excl.text);
    assert!(inner_space_excl.text.contains("src/main.rs"));
    assert!(!inner_space_excl.text.contains("tests/skip.rs"));

    let leading_space_excl = run(&ws, "glob", json!({"pattern":" !tests/**"}));
    assert!(!leading_space_excl.is_error, "{}", leading_space_excl.text);
    assert!(leading_space_excl.text.contains("src/main.rs"));
    assert!(!leading_space_excl.text.contains("tests/skip.rs"));
}

#[test]
fn grep_auto_context_does_not_replay_skipped_matches_on_numeric_cursor() {
    let (dir, ws) = workspace();
    fs::write(
        dir.path().join("sample.txt"),
        "alpha\nneedle_one\nbeta\ngamma\nneedle_two\ndelta\n",
    )
    .unwrap();
    let res = run(&ws, "grep", json!({"pattern": "needle_", "cursor": "1"}));
    assert!(!res.is_error, "{}", res.text);
    assert!(res.text.contains("needle_two"), "{}", res.text);
    assert!(
        !res.text.contains("needle_one"),
        "numeric cursor skip must not be replayed by auto-context: {}",
        res.text
    );
}

#[test]
fn grep_unique_file_returns_enclosing_declaration_with_edit_witness() {
    let (dir, ws) = workspace();
    let mut body = String::from("fn calculate_backoff(attempt: u32) -> u64 {\n");
    for i in 1..=10 {
        body.push_str(&format!("    let step_{i} = attempt as u64 + {i};\n"));
    }
    body.push_str("    let needle_backoff = step_10 * 2;\n");
    for i in 11..=20 {
        body.push_str(&format!("    let step_{i} = step_10 + {i};\n"));
    }
    body.push_str("    needle_backoff + step_20\n}\n");
    fs::write(dir.path().join("retry.rs"), &body).unwrap();

    let shown = grep(&ws, json!({"pattern": "needle_backoff"}));
    assert!(
        shown.contains("1:fn calculate_backoff(attempt: u32) -> u64 {"),
        "unique-file grep should enclose a 24-line declaration: {shown}"
    );
    assert!(
        shown.contains("23:    needle_backoff + step_20"),
        "unique-file grep should include the closing body of the declaration: {shown}"
    );
    let tag = crate::tools::edit::hashline::tag_of(&body);
    let edited = crate::tools::edit::hashline::edit(
        &ws,
        &format!("[retry.rs#{tag}]\nPUT 23.=23:\n+    step_20.min(30_000)\n"),
    );
    assert!(
        edited.is_ok(),
        "enclosing declaration excerpt must carry valid edit authority: {edited:?}"
    );

    // Multi-file matches keep the tighter window rather than expanding every file's declaration.
    fs::write(dir.path().join("retry_alt.rs"), &body).unwrap();
    let multi = grep(&ws, json!({"pattern": "needle_backoff"}));
    assert!(
        !multi.contains("1:fn calculate_backoff(attempt: u32) -> u64 {"),
        "multi-file grep should stay on the tighter window: {multi}"
    );
}

#[test]
fn a_discarded_page_grants_no_edit_witnesses() {
    let (dir, ws) = workspace();
    let path = dir.path().join("source.txt");
    fs::write(&path, "needle\nother\n").unwrap();
    let path = ws.resolve("source.txt").unwrap();
    let page = || {
        let mut state = search_state(OutputMode::Lines, 10);
        state.search_file(&ws, &path, &mut Vec::new(), None);
        state.finish(&ws, None, "", true).unwrap()
    };
    let seen = || ws.store().witness_flags(&path, "needle\nother\n");
    drop(page());
    assert_eq!(seen(), [false, false]);
    page().publish(&ws, "");
    assert_eq!(seen(), [true, false]);
}

#[test]
fn matched_text_resembling_a_footer_still_gets_context() {
    let (dir, ws) = workspace();
    fs::write(
        dir.path().join("a.txt"),
        "before\nset next_cursor= output size limit\nafter\n",
    )
    .unwrap();
    let found = grep_with_workers(&ws, &json!({"pattern":"next_cursor="}), 1).unwrap();
    assert!(
        found.contains("before") && found.contains("after"),
        "{found}"
    );
}

#[test]
fn paths_pages_list_every_directory_once_and_end() {
    let (dir, ws) = workspace();
    for path in ["a/b/c", "a/d", "e"] {
        fs::create_dir_all(dir.path().join(path)).unwrap();
    }
    fs::write(dir.path().join("a/b/c/f.txt"), "").unwrap();
    for kind in ["dir", "all"] {
        let args = json!({"pattern":"**","type":kind});
        let rows = |text: &str| -> Vec<String> {
            let rows = text.lines().filter(|line| !line.starts_with('['));
            rows.map(str::to_owned).collect()
        };
        let whole = rows(&glob_tool(&ws, &args).unwrap());
        for limit in 1..=whole.len() {
            let mut args = args.clone();
            args["limit"] = json!(limit);
            let mut paged = Vec::new();
            for _ in 0..=whole.len() {
                let text = glob_tool(&ws, &args).unwrap();
                paged.extend(rows(&text));
                args["cursor"] = page(&text)["next_cursor"].clone();
                if args["cursor"].is_null() {
                    break;
                }
            }
            assert!(args["cursor"].is_null(), "{kind}/{limit}: {paged:?}");
            assert_eq!(paged, whole, "{kind}/{limit}");
        }
    }
}

#[test]
fn one_resource_searches_honor_every_output_mode() {
    let (_dir, ws) = workspace();
    let matcher = build_matcher("hit", false, false, false).unwrap();
    let text = "a\nhit 1\nb\nc\nd\ne\nf\nhit 2\n";
    let page = |skip, max| TextPage {
        path: "artifact://x",
        matcher: &matcher,
        invert: false,
        skip,
        max,
    };
    let count = page(0, 1).summary(&ws, text, OutputMode::Count).unwrap();
    assert!(count.starts_with("2 matches in 1 file\n"), "{count}");
    let files = page(0, 1).summary(&ws, text, OutputMode::Files).unwrap();
    assert!(files.starts_with("artifact://x (2 matches)\n"), "{files}");
    let none = page(0, 1).summary(&ws, "", OutputMode::Count).unwrap();
    assert!(none.starts_with("no matches\n"), "{none}");
    assert!(page(1, 1).summary(&ws, text, OutputMode::Count).is_err());
    let auto = page(0, 9).lines(text, None);
    assert!(auto.contains("artifact://x-1-a\n") && auto.contains("[context="));
    let bare = "artifact://x:2:hit 1\nartifact://x:8:hit 2\n";
    assert_eq!(page(0, 9).lines(text, Some(0)), bare);
    let first = page(0, 1).lines(text, None);
    assert!(first.contains("cursor=\"1\"") && !first.contains("[context="));
}
