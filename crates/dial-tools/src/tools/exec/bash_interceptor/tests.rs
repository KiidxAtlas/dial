use crate::config::tools::bash_interceptor::BashInterceptorConfig;
use crate::config::tools::bash_interceptor::InterceptMode;
use crate::config::tools::bash_interceptor::Rule;
use crate::config::tools::bash_interceptor::default_rules;
use crate::config::tools::bash_interceptor::rule;

use super::*;

#[test]
fn acceptance_status_masking_gets_a_hint_without_changing_the_process_verdict() {
    assert!(exit_masking_hint("cmp -s input output && echo OK || echo FAIL").is_some());
    assert!(exit_masking_hint("test -f fixed || printf missing").is_some());
    assert!(exit_masking_hint("cmp -s input output").is_none());
    assert!(exit_masking_hint("echo 'this text contains || only'").is_none());
    assert!(exit_masking_hint("test -f fixed || exit 1").is_none());
}

#[test]
fn trailing_printer_requires_a_fail_fast_assertion_on_the_captured_status() {
    for (command, warns) in [
        (
            r#"set -euo pipefail; rc=0; cmp a b || rc=$?; test "$rc" = 1; echo ok"#,
            false,
        ),
        (
            "set -euo pipefail; cd /app; export FLAG=1\npython3 script.py\nrc=0; check data >/dev/null || rc=$?\ntest \"$rc\" = 1; echo ok",
            false,
        ),
        (
            "set -e; set +e; rc=0; false || rc=$?; test $rc = 1; echo ok",
            true,
        ),
        ("set -e; rc=0; false || rc=$?; test $rc = 1 | echo ok", true),
        (
            "set -e\nstatus=0\nfalse || status=$?\ntest $status -eq 1\nprintf ok",
            false,
        ),
        ("rc=0; false || rc=$?; test $rc = 1; echo ok", true),
        ("set -e; rc=0; false || rc=$?; echo ok", true),
        (
            "set -e; rc=0; false || rc=$?; test $other = 1; echo ok",
            true,
        ),
        (
            "set -e; rc=0; false || rc=$?; test $rc = 1 || echo ok",
            true,
        ),
        (
            "set -e; rc=0; false || rc=$?; set +e; test $rc = 1; echo ok",
            true,
        ),
    ] {
        assert_eq!(exit_masking_hint(command).is_some(), warns, "{command}");
    }
}

const TOOLS: &[&str] = &["read", "grep", "glob", "edit", "write", "bash", "bg"];

fn on() -> BashInterceptorConfig {
    BashInterceptorConfig {
        enabled: true,
        mode: InterceptMode::Block,
        patterns: None,
    }
}

fn hint_mode() -> BashInterceptorConfig {
    BashInterceptorConfig::default()
}

fn blocked(config: &BashInterceptorConfig, command: &str) -> Option<String> {
    match check(config, TOOLS, command)? {
        Verdict::Block(message) => Some(message),
        Verdict::Hint(line) => panic!("expected a block, got {line}"),
    }
}

/// Tool of the default rule whose hint `command` gets.
fn hinted_tool(command: &str) -> Option<String> {
    let Verdict::Hint(line) = check(&hint_mode(), TOOLS, command)? else {
        panic!("expected a hint for {command}");
    };
    default_rules()
        .into_iter()
        .find(|r| line == format!("[hint] {}", r.message))
        .map(|r| r.tool)
}

#[test]
fn file_tool_hints_are_withheld_for_paths_outside_the_workspace() {
    let inside = |path: &str| path.starts_with("/app");
    let hint = |c: &str| check_in(&hint_mode(), TOOLS, c, &inside);
    for c in [
        "cat /etc/apt/sources.list.d/debian.sources",
        "grep -n main /usr/include/stdio.h",
        "find /usr -name 'python*' -type f",
        "cat /app/a.txt /etc/hosts",
    ] {
        assert_eq!(hint(c), None, "{c}");
    }
    for c in ["cat /app/summary.csv", "cat notes.txt", "grep -rn todo src"] {
        assert!(matches!(hint(c), Some(Verdict::Hint(_))), "{c}");
    }
    let block = check_in(&on(), TOOLS, "cat /etc/hosts", &inside);
    assert!(matches!(block, Some(Verdict::Block(_))));
}

/// Tool of the default rule that blocked `command`, exactly matched by message.
fn blocked_tool_with(
    config: &BashInterceptorConfig,
    tools: &[&str],
    command: &str,
) -> Option<String> {
    let Verdict::Block(message) = check(config, tools, command)? else {
        panic!("expected a block for {command}");
    };
    default_rules()
        .into_iter()
        .find(|r| message == format!("Blocked: {}\n\nOriginal command: {command}", r.message))
        .map(|r| r.tool)
}

fn blocked_tool(command: &str) -> Option<String> {
    blocked_tool_with(&on(), TOOLS, command)
}

fn segments(command: &str) -> Vec<(String, bool)> {
    extract_flat_shell_command_segments(command)
        .into_iter()
        .map(|s| (s.text, s.piped_stdin))
        .collect()
}

#[test]
fn default_rules_all_compile_and_match_count() {
    let rules = default_rules();
    assert_eq!(rules.len(), 26);
    for r in &rules {
        assert!(
            compile_rule(r).is_some(),
            "rule failed to compile: {}",
            r.pattern
        );
        // A hint is `[hint] ` plus this message, and must stay on one line.
        assert!(!r.message.contains('\n'), "{}", r.message);
    }
}

#[test]
fn disabled_config_returns_none() {
    for mode in [InterceptMode::Hint, InterceptMode::Block] {
        let off = BashInterceptorConfig {
            enabled: false,
            mode,
            patterns: None,
        };
        assert_eq!(check(&off, TOOLS, "cat x"), None);
        assert_eq!(
            ci_poll_hint(&off, TOOLS, "gh run view 1", "run: in_progress"),
            None
        );
    }
}

#[test]
fn default_is_enabled_hint_mode() {
    let config = BashInterceptorConfig::default();
    assert!(config.enabled);
    assert_eq!(config.mode, InterceptMode::Hint);
    let parsed: BashInterceptorConfig = serde_json::from_str("{}").unwrap();
    assert_eq!(parsed, config);
    let block: BashInterceptorConfig = serde_json::from_str(r#"{"mode":"block"}"#).unwrap();
    assert_eq!(block.mode, InterceptMode::Block);
    assert!(serde_json::from_str::<BashInterceptorConfig>(r#"{"mode":"warn"}"#).is_err());
}

#[test]
fn read_rule() {
    for c in [
        "cat notes.txt",
        "  head -n 5 a.rs",
        "tail -n 5 log",
        "less README",
        "more x",
    ] {
        assert_eq!(blocked_tool(c).as_deref(), Some("read"), "{c}");
    }
    for c in ["catalog x", "cat", "echo cat x", "bat x"] {
        assert_eq!(blocked_tool(c), None, "{c}");
    }
    // Writing through `cat` is not a read.
    assert_eq!(blocked_tool("cat > notes.md"), None);
    assert_eq!(blocked_tool("cat >> notes.md"), None);
}

/// Read-like sqlite3 opens and hex dumps point at `read`; writes and `-readonly` opens do not.
#[test]
fn database_and_hex_viewers_are_read() {
    for c in [
        "sqlite3 main.db",
        "sqlite3 main.db .tables",
        "sqlite3 main.db '.schema items'",
        "sqlite3 -header main.db \"SELECT * FROM items\"",
        "sqlite3 main.db 'pragma journal_mode'",
        "xxd main.db-wal",
        "hexdump -C data.bin",
        "od -An -tx1 data.bin",
    ] {
        assert_eq!(hinted_tool(c).as_deref(), Some("read"), "{c}");
    }
    for c in [
        "sqlite3 -readonly main.db 'SELECT 1'",
        "sqlite3 main.db 'INSERT INTO t VALUES (1)'",
        "sqlite3 main.db 'PRAGMA wal_checkpoint' && cp main.db out.db",
        "sqlite3 --version",
        "xxd -r dump.hex out.bin",
        "odd x",
    ] {
        assert_eq!(check(&hint_mode(), TOOLS, c), None, "{c}");
    }
}

#[test]
fn sed_line_range_print_is_read() {
    for c in [
        "sed -n 10,20p src/main.rs",
        "sed -n '1,40p' README.md",
        "sed -n \"5p\" a.txt",
    ] {
        assert_eq!(blocked_tool(c).as_deref(), Some("read"), "{c}");
    }
    for c in [
        "sed -n '/fn main/,/^}/p' src/main.rs",
        "sed -n 1,5p",
        "sed -n '1,40p' a.rs b.rs",
        "sed 's/a/b/' f",
    ] {
        assert_eq!(blocked_tool(c), None, "{c}");
    }
}

#[test]
fn grep_rule() {
    for c in [
        "grep -r foo .",
        "rg foo",
        "ripgrep foo",
        "ag foo",
        "ack foo",
    ] {
        assert_eq!(blocked_tool(c).as_deref(), Some("grep"), "{c}");
    }
    for c in ["rgb foo", "egrep x"] {
        assert_eq!(blocked_tool(c), None, "{c}");
    }
}

#[test]
fn glob_rule() {
    for c in [
        "find . -name '*.rs'",
        "fd --type f foo",
        "locate -iname x",
        "find . -maxdepth 1 -type f",
        "find . -glob '*.md'",
    ] {
        assert_eq!(blocked_tool(c).as_deref(), Some("glob"), "{c}");
    }
    for c in [
        "find . -print",
        "fdisk -l",
        "findstr x",
        "find . -name '*.pyc' -delete",
        "find src -name '*.rs' -exec wc -l {} +",
        "find . -type f -mtime -1",
        "find . -type f -newer Cargo.lock",
        "find . -name '*.log' -size +1M",
        "find . -type f -print0",
    ] {
        assert_eq!(blocked_tool(c), None, "{c}");
    }
}

#[test]
fn sed_perl_awk_rules() {
    for c in ["sed -i 's/a/b/' f", "sed --in-place=.bak s/a/b/ f"] {
        assert_eq!(blocked_tool(c).as_deref(), Some("edit"), "{c}");
    }
    for c in ["sed 's/a/b/' f", "sed -n '/x/p' f"] {
        assert_eq!(blocked_tool(c), None, "{c}");
    }
    for c in [
        "perl -pi -e 's/a/b/' f",
        "perl -i -pe 's/a/b/' f",
        "perl -ni -e x f",
    ] {
        assert_eq!(blocked_tool(c).as_deref(), Some("edit"), "{c}");
    }
    for c in ["perl -i.bak -pe 's/a/b/' f", "perl -w -i -pe x f"] {
        assert_eq!(blocked_tool(c).as_deref(), Some("edit"), "{c}");
    }
    for c in [
        "perl -e 'print 1'",
        "perl script.pl",
        "perl -ne 'print if /x-id/' f",
        "perl -pe 's/-i//' f",
        "perl -I lib t/run.pl",
    ] {
        assert_eq!(blocked_tool(c), None, "{c}");
    }
    assert_eq!(
        blocked_tool("awk -i inplace '{print}' f").as_deref(),
        Some("edit")
    );
    for c in ["awk '{print}' f", "awk -F: '{print $1}' f"] {
        assert_eq!(blocked_tool(c), None, "{c}");
    }
}

#[test]
fn redirect_rule_positive() {
    for c in [
        "echo hi > out.txt",
        "echo hi >> notes",
        "printf 'x' > file.txt",
        "echo hi >| out",
        "echo hi > $HOME/x",
        "echo hi > ~/x",
        "echo hi > /dev/null; echo hi > out.txt",
    ] {
        assert_eq!(blocked_tool(c).as_deref(), Some("write"), "{c}");
    }
    // A heredoc into a file is a write, not a read.
    assert_eq!(
        blocked_tool("cat << 'EOF' > notes.md").as_deref(),
        Some("write")
    );
}

#[test]
fn redirect_rule_negative_and_dev_null_exemption() {
    for c in [
        "echo \"a -> b\"",
        "echo hi > /dev/null",
        "echo hi 2>/dev/null",
        "echo hi > \"/dev/null\"",
        "echo hi > /dev/stderr",
        "echo hi >/dev/tty",
        "echo x >&2",
        "echo hi > /dev/null && echo bye",
        "echo a && b",
        // JS `\w` is ASCII-only without the `u` flag, so a non-ASCII target is not a redirect.
        "echo hi > é.txt",
        "echo hi > ébc",
    ] {
        assert_eq!(blocked_tool(c), None, "{c}");
    }
}

#[test]
fn nohup_and_background_rule() {
    for c in ["nohup node server.js", "node server.js &", "sleep 100 &"] {
        assert_eq!(blocked_tool(c).as_deref(), Some("bg"), "{c}");
    }
    for c in ["make && test", "echo a && b"] {
        assert_eq!(blocked_tool(c), None, "{c}");
    }
}

#[test]
fn service_rule() {
    for c in [
        "npm run dev",
        "bun dev",
        "pnpm start",
        "yarn dev --port 3000",
        "vite",
        "vite --port 3000",
        "next dev",
        "nodemon server.js",
        "lldb ./a.out",
        "gdb ./a.out",
        "docker compose up",
        "docker compose up --build",
    ] {
        assert_eq!(blocked_tool(c).as_deref(), Some("bg"), "{c}");
    }
    for c in [
        "docker compose up -d",
        "docker compose up --detach",
        "npm install",
        "npm run build",
    ] {
        assert_eq!(blocked_tool(c), None, "{c}");
    }
}

#[test]
fn tail_follow_is_a_service_not_a_read() {
    for c in ["tail -f app.log", "tail -F app.log"] {
        assert_eq!(blocked_tool(c).as_deref(), Some("bg"), "{c}");
    }
    assert_eq!(blocked_tool("tail -n 5 app.log").as_deref(), Some("read"));
    assert_eq!(blocked_tool_with(&on(), &["read"], "tail -f app.log"), None);
}

#[test]
fn watch_rule() {
    for c in [
        "cargo watch -x check -w src",
        "vitest --watch",
        "jest --watch",
        "tsc -w",
        "npm run build --watch",
        "npm run build\n--watch",
        "pytest --watch",
    ] {
        assert_eq!(blocked_tool(c).as_deref(), Some("bg"), "{c}");
    }
    for c in [
        "cargo watch -x test",
        "tsc --noEmit",
        "echo --watch",
        "pytest -q",
        // JS `.` does not match `\r`, so `(?:.|\n)*` cannot span it.
        "npm run build\r--watch",
    ] {
        assert_eq!(blocked_tool(c), None, "{c}");
    }
}

#[test]
fn pipe_stdin_segments_are_exempt() {
    assert_eq!(blocked_tool("printf x | cat"), None);
    assert_eq!(blocked_tool("echo data | grep foo"), None);
    assert_eq!(blocked_tool("ls | grep foo"), None);
    // The first stage of a pipeline is still a standalone command.
    assert_eq!(blocked_tool("cat file | wc -l").as_deref(), Some("read"));
}

#[test]
fn leading_assignments_are_stripped_for_matching() {
    assert_eq!(
        blocked_tool("FOO=1 BAR=\"x y\" grep foo file").as_deref(),
        Some("grep")
    );
    assert_eq!(blocked_tool("A=1 cat x | wc -l").as_deref(), Some("read"));
    assert_eq!(blocked_tool("FOO=1 ls"), None);
    assert_eq!(blocked_tool("FOO=1"), None);
}

#[test]
fn tool_availability_gates_rules() {
    assert_eq!(check(&on(), &["grep"], "cat x"), None);
    assert!(check(&on(), &["read"], "cat x").is_some());
    assert_eq!(check(&on(), &["bash"], "npm run dev"), None);
    assert_eq!(check(&hint_mode(), &["bash"], "grep -rn foo src"), None);
}

#[test]
fn custom_patterns_override_defaults() {
    let config = BashInterceptorConfig {
        enabled: true,
        patterns: Some(vec![rule(r"^\s*rm\s+", "bash", "no rm")]),
        ..on()
    };
    assert_eq!(
        blocked(&config, "rm -rf x").as_deref(),
        Some("Blocked: no rm\n\nOriginal command: rm -rf x")
    );
    assert_eq!(check(&config, TOOLS, "cat x"), None);
    let hinting = BashInterceptorConfig {
        mode: InterceptMode::Hint,
        ..config
    };
    assert_eq!(
        check(&hinting, TOOLS, "rm -rf x"),
        Some(Verdict::Hint("[hint] no rm".into()))
    );

    let empty = BashInterceptorConfig {
        patterns: Some(Vec::new()),
        ..on()
    };
    assert_eq!(check(&empty, TOOLS, "cat x"), None);
}

#[test]
fn invalid_regex_and_flags_are_skipped() {
    let config = BashInterceptorConfig {
        patterns: Some(vec![
            rule("(", "bash", "bad regex"),
            Rule {
                flags: Some("q".into()),
                ..rule("^x", "bash", "bad flag")
            },
            Rule {
                flags: Some("gg".into()),
                ..rule("^x", "bash", "dup flag")
            },
            Rule {
                flags: Some("i".into()),
                ..rule("^cat", "read", "ci")
            },
        ]),
        ..on()
    };
    assert_eq!(
        blocked(&config, "CAT x").as_deref(),
        Some("Blocked: ci\n\nOriginal command: CAT x")
    );
}

#[test]
fn sticky_and_multiline_flags() {
    let sticky = BashInterceptorConfig {
        patterns: Some(vec![Rule {
            flags: Some("y".into()),
            ..rule("cat", "read", "sticky")
        }]),
        ..on()
    };
    assert!(check(&sticky, TOOLS, "cat x").is_some());
    assert!(check(&sticky, TOOLS, "x cat").is_none());

    let multi = BashInterceptorConfig {
        patterns: Some(vec![Rule {
            flags: Some("m".into()),
            ..rule("^cat", "read", "multi")
        }]),
        ..on()
    };
    // Candidates are split on `\n`, so this also works via the whole command.
    assert!(check(&multi, TOOLS, "ls\ncat x").is_some());
}

#[test]
fn config_and_rule_serde_are_camel_case_and_strict() {
    let rule: Rule =
        serde_json::from_str(r#"{"pattern":"^x","flags":"i","tool":"read","message":"m"}"#)
            .unwrap();
    assert_eq!(rule.flags.as_deref(), Some("i"));
    assert!(
        serde_json::from_str::<Rule>(r#"{"pattern":"^x","tool":"read","message":"m","bogus":1}"#)
            .is_err()
    );

    let config: BashInterceptorConfig = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
    assert!(config.enabled);
    assert_eq!(config.patterns, None);
    assert!(
        serde_json::from_str::<BashInterceptorConfig>(r#"{"enabled":true,"extra":1}"#).is_err()
    );
}

#[test]
fn hint_mode_hints_a_lone_duplicate() {
    for (c, tool) in [
        ("grep -rn \"fn check\" src", "grep"),
        ("rg -n foo src", "grep"),
        ("cat Cargo.toml", "read"),
        ("sed -n 120,185p src/tools/execution.rs", "read"),
        ("find . -name '*.rs' -type f", "glob"),
        ("sed -i '' 's/a/b/' src/lib.rs", "edit"),
        ("npm run dev", "bg"),
        ("node server.js &", "bg"),
        // A leading `cd DIR` and output trimming do not change what the command is.
        ("cd crates/core && grep -rn foo src", "grep"),
        ("grep -n \"QListWidget\" src/ui/settings.py | head", "grep"),
        ("cat log.txt | tail -n 40", "read"),
        ("RUST_LOG=debug cat x", "read"),
    ] {
        assert_eq!(hinted_tool(c).as_deref(), Some(tool), "{c}");
    }
}

#[test]
fn hint_mode_leaves_batched_and_scripted_commands_alone() {
    // Commands taken from session transcripts: piping into another program is shell work a
    // tool cannot do, and a batch with a non-lookup segment is mixed shell work too.
    for c in [
        "grep -ohE \"page\\.[a-z_]+\" tests/test_shipping_ui.py | sort | uniq -c | sort -rn",
        "cat file | wc -l",
        "find . -name '*.rs' | xargs wc -l",
        "sed -i '' 's/a/b/' .tmp/audit.py && .venv/bin/python .tmp/audit.py",
        "cat > .tmp/set.py <<'EOF'\nprint(1)\nEOF",
        "tail -f app.log | grep ERROR",
        "grep -q foo f && echo yes",
        "cd src && ls",
        "ls -la",
        "cargo test --lib bash_interceptor",
        "git grep -n foo",
    ] {
        assert_eq!(check(&hint_mode(), TOOLS, c), None, "{c}");
    }
    // Block mode still inspects every standalone segment.
    assert!(matches!(
        check(&on(), TOOLS, "cargo build; grep -rn foo src"),
        Some(Verdict::Block(_))
    ));
}

#[test]
fn hint_mode_hints_a_batch_of_covered_lookups() {
    // Batches taken from session transcripts whose every segment `read`/`grep`/`glob` covers.
    // A leading `cd`, bare `echo` separators and a leading `NAME=value` do not change that.
    for c in [
        "sed -n 30,60p src/ui/overlay/settings.rs; sed -n 285,345p src/ui/overlay/settings.rs",
        "grep -n \"set_title_fields\" src/ui/main_page.py; grep -n \"def title_fields\" src/ui/settings.py",
        "grep '^version' pyproject.toml && grep '__version__' src/simple_stipple/__init__.py",
        "cd crates/core && cat a.rs; grep -n foo b.rs",
        "echo '== a =='; cat a.toml\necho '== b =='; head -5 b.toml",
        "RUST_LOG=debug cat x; find . -name '*.rs' -type f",
    ] {
        assert_eq!(
            check(&hint_mode(), TOOLS, c),
            Some(Verdict::Hint(LOOKUP_BATCH_HINT.to_owned())),
            "{c}"
        );
    }
    // A lone duplicate keeps its own rule's hint, and block mode never gets the batch line.
    assert_eq!(
        check(&hint_mode(), TOOLS, "cat a.rs"),
        Some(Verdict::Hint(
            "[hint] Use `read` action=file instead of cat/head/tail. It provides better context and handles binary files.".to_owned()
        ))
    );
    assert_eq!(
        check(&hint_mode(), TOOLS, "cd crates/core && grep -rn foo src").map(|v| match v {
            Verdict::Hint(line) => line,
            Verdict::Block(_) => panic!("hint mode must not block"),
        }),
        Some("[hint] Use `search` action=text instead of grep/rg. It respects .gitignore and provides structured output.".to_owned())
    );
    let message = blocked(&on(), "cat a.rs; grep -n foo b.rs").expect("block mode");
    assert!(!message.contains(LOOKUP_BATCH_HINT), "{message}");
}

#[test]
fn lookup_batch_stays_untouched_when_any_segment_is_not_a_covered_lookup() {
    for c in [
        "grep -n foo a.rs; npm test",
        "cat a.rs; sed -i 's/a/b/' b.rs",
        "cat a.rs; cargo test",
        "cat a.rs; grep -n foo b.rs | wc -l",
        "cat a.rs > out.txt; cat b.rs",
        "cat a.rs; cat b.rs 2>&1 >/dev/null; ls",
        "cat a.rs; echo done > status.txt",
        "cat a.rs; cat b.rs; echo $(date)",
    ] {
        assert_eq!(check(&hint_mode(), TOOLS, c), None, "{c}");
    }
    // A segment whose covering tool is not offered is uncovered: no `grep` here, no batch.
    for tools in [&["read", "bash"][..], &["grep", "glob", "bash"][..]] {
        assert_eq!(
            check(&hint_mode(), tools, "cat a.rs; grep -n foo b.rs"),
            None,
            "{tools:?}"
        );
    }
    assert_eq!(
        check(
            &hint_mode(),
            &["read", "grep", "bash"],
            "cat a.rs; grep -n foo b.rs"
        ),
        Some(Verdict::Hint(LOOKUP_BATCH_HINT.to_owned()))
    );
}

#[test]
fn lookup_batch_withheld_for_paths_outside_the_workspace() {
    let inside = |path: &str| path.starts_with("/app");
    let hint = |c: &str| check_in(&hint_mode(), TOOLS, c, &inside);
    for c in [
        "cat a.rs; grep -n main /usr/include/stdio.h",
        "cat /app/a.txt; cat /etc/hosts",
    ] {
        assert_eq!(hint(c), None, "{c}");
    }
    assert_eq!(
        hint("cat /app/a.txt; sed -n 1,5p /app/b.txt"),
        Some(Verdict::Hint(LOOKUP_BATCH_HINT.to_owned()))
    );
}

#[test]
fn trim_hint_flags_a_head_tail_over_a_plain_command_even_in_a_batch() {
    let config = hint_mode();
    for c in [
        "cargo clippy --all-targets 2>&1 | tail -30",
        "cat package.json | head -50; ls",
        "ls; make lint 2>&1 | tail -15; cargo fmt --check 2>&1 | head -20",
        "make 2>&1 | tail",
        "dpkg -l | grep gcc | head -n 20",
        "./run.sh | head -c 400",
    ] {
        let line = trim_hint(&config, c).unwrap_or_else(|| panic!("expected a hint: {c}"));
        assert!(
            line.starts_with("[hint] ") && !line.contains('\n'),
            "{line}"
        );
    }
}

#[test]
fn trim_hint_leaves_selection_followed_streams_and_untrimmed_commands_alone() {
    let config = hint_mode();
    for c in [
        "grep -oh 'page[a-z_]*' f | sort | uniq -c | sort -rn | head -5",
        "ls | wc -l",
        "head -5 file; ls",
        "cargo build 2>&1",
        "tail -f app.log",
        "tail -f app.log | grep ERROR",
        "echo $(date) | head",
        "gcc --version | head -1",
        "pmars -b -r 50 -f a.red b.red | tail -n 1",
        "make install 2>&1 | tail -n5",
        "apt-get install -y gcc 2>&1 | tail --lines=3",
    ] {
        assert_eq!(trim_hint(&config, c), None, "{c}");
    }
    let off = BashInterceptorConfig {
        enabled: false,
        ..hint_mode()
    };
    assert_eq!(trim_hint(&off, "make 2>&1 | tail -5"), None);
}

#[test]
fn notes_hint_flags_only_commands_that_print_the_models_own_text() {
    let config = hint_mode();
    for c in [
        "# plan: build the C side first\n# then the python wrapper",
        "echo \"Step 1: compile\"\necho 'Step 2: test'",
        "cat << 'EOF'\nAnalysis: the fib must work in both\nEOF",
    ] {
        let line = notes_hint(&config, c).unwrap_or_else(|| panic!("expected a hint: {c}"));
        assert!(
            line.starts_with("[hint] ") && !line.contains('\n'),
            "{line}"
        );
    }
    for c in [
        "echo $PATH",
        "echo hi > out.txt",
        "echo hi; make",
        "cat <<EOF > main.c\nint main(){}\nEOF",
        "cat <<EOF | python3\nprint(1)\nEOF",
        "printf '%s' \"$(date)\"",
        "# build\nmake",
        "python3 -c 'print(1)'",
        "echo `id`",
    ] {
        assert_eq!(notes_hint(&config, c), None, "{c}");
    }
    let off = BashInterceptorConfig {
        enabled: false,
        ..hint_mode()
    };
    assert_eq!(notes_hint(&off, "# just notes"), None);
}

#[test]
fn ci_poll_hint_fires_on_unfinished_status_or_sleep_loop() {
    let config = hint_mode();
    let view = "gh run view 38768263506 -R KiidxAtlas/dial --json status,conclusion,jobs --jq '\"run: \\(.status) \\(.conclusion)\"'";
    let running = "run: in_progress \nBuild and package Windows release: in_progress \n";
    let hint = ci_poll_hint(&config, TOOLS, view, running).expect("in_progress view");
    assert!(
        hint.contains("gh run watch") && hint.contains("`jobs` action=wait"),
        "{hint}"
    );
    assert!(!hint.contains('\n'));
    assert!(
        ci_poll_hint(&config, &["github"], view, running)
            .is_some_and(|hint| hint.contains("run_watch"))
    );
    // Folded under an offered `git`, the hint names the route the model can actually call.
    let folded = ci_poll_hint(&config, &["git", "github"], view, running).expect("folded github");
    assert!(
        folded.contains("`git` with action=github and operation=run_watch"),
        "{folded}"
    );
    assert!(
        ci_poll_hint(&config, &["github"], view, running)
            .is_some_and(|hint| hint.contains("`git` with action=github and operation=run_watch"))
    );
    assert!(
        ci_poll_hint(&config, &[], view, running)
            .is_some_and(|hint| hint.contains("gh run watch") && !hint.contains("`jobs`"))
    );
    for hint in [
        hint.as_str(),
        &ci_poll_hint(&config, &[], view, running).unwrap(),
    ] {
        assert!(
            !hint.contains("/dev/null") && hint.contains("--log-failed"),
            "{hint}"
        );
    }
    let structured =
        ci_poll_hint(&config, &["bg", "monitor"], view, running).expect("monitor hint");
    assert!(
        structured.contains("action=watch with github_repo and head_sha"),
        "{structured}"
    );
    for (command, output) in [
        (
            "gh run list -L 3",
            "in_progress\t\tfix ci\tci\tmain\tpush\t1\t39s\n",
        ),
        ("gh pr checks 12", "build\tpending\t0\thttps://x\n"),
        (
            "gh run list -L 3 --json status",
            "[{\"status\":\"queued\"}]",
        ),
        (
            "for i in $(seq 1 19); do s=$(gh run view 1 --json status --jq .status); [ \"$s\" = completed ] && break; sleep 15; done",
            "command is running as background job bg20 (after 15s)",
        ),
    ] {
        assert!(
            ci_poll_hint(&config, TOOLS, command, output).is_some(),
            "{command}"
        );
    }
}

#[test]
fn ci_poll_hint_ignores_finished_runs_logs_and_watches() {
    let config = hint_mode();
    for (command, output) in [
        ("gh run view 1 --json status", "run: completed success\n"),
        ("gh run view 1 --log-failed", "step in_progress marker\n"),
        (
            "gh run watch 1 --exit-status > /dev/null; gh run view 1",
            "command is running as background job bg3",
        ),
        ("gh pr view 12", "state: OPEN pending review\n"),
        (
            "sleep 10; id=$(gh run list --limit 1 --json databaseId -q '.[0].databaseId'); gh run watch $id --exit-status",
            "command is running as background job bg5",
        ),
        ("cargo test", "test in_progress ... ok\n"),
    ] {
        assert_eq!(
            ci_poll_hint(&config, TOOLS, command, output),
            None,
            "{command}"
        );
    }
}

#[test]
fn flat_segments_split_outside_quotes_comments_and_redirections() {
    let cases: [(&str, &[(&str, bool)]); 5] = [
        (
            "a; b | c && d",
            &[("a", false), ("b", false), ("c", true), ("d", false)],
        ),
        (
            "echo \"a;b\" && c",
            &[("echo \"a;b\"", false), ("c", false)],
        ),
        ("a 2>&1 | cat", &[("a 2>&1", false), ("cat", true)]),
        ("a |& b", &[("a", false), ("b", true)]),
        ("a # note\nb", &[("a", false), ("b", false)]),
    ];
    for (command, expected) in cases {
        let expected: Vec<(String, bool)> = expected
            .iter()
            .map(|(text, piped)| ((*text).to_owned(), *piped))
            .collect();
        assert_eq!(segments(command), expected, "{command}");
    }
}

#[test]
fn flat_segments_decline_unscannable_syntax() {
    assert!(segments("cat <<EOF").is_empty());
    assert!(segments("echo $(ls)").is_empty());
    assert!(segments("echo `ls`").is_empty());
    assert!(segments("(cd x; ls)").is_empty());
    assert!(segments("echo 'x").is_empty());
    assert!(segments("echo \\").is_empty());
}

#[test]
fn leading_assignment_stripping() {
    assert_eq!(
        without_leading_environment_assignments("FOO=\"a b\" cmd arg").as_deref(),
        Some("cmd arg")
    );
    assert_eq!(without_leading_environment_assignments("FOO=\"a"), None);
    assert_eq!(without_leading_environment_assignments("FOO=1"), None);
    assert_eq!(without_leading_environment_assignments("ls -la"), None);
}

#[test]
fn broadened_rules_cover_git_host_web_archives_and_verify() {
    let full_tools = &[
        "read", "grep", "glob", "edit", "write", "bash", "bg", "git", "verify",
    ];
    for (cmd, expected_tool) in [
        ("git status", "git"),
        ("git -C dial-engine diff --stat", "git"),
        ("git --no-pager log -n 5", "git"),
        ("git stash list", "git"),
        ("git tag --list", "git"),
        ("git remote -v", "git"),
        ("git rev-parse HEAD", "git"),
        ("gh pr view 42", "git"),
        ("ps aux", "read"),
        ("lsof -i :3000", "read"),
        ("curl -s https://example.com/docs", "read"),
        ("tar -tf archive.tar.gz", "read"),
        ("unzip -l bundle.zip", "read"),
        ("tree src", "glob"),
        ("wc -l src/lib.rs", "read"),
        ("file target/debug/app", "read"),
        ("strings bin/tool", "read"),
        ("pytest tests/test_a.py", "verify"),
        ("cargo clippy --all-targets -- -D warnings", "verify"),
        ("cargo fmt --all -- --check", "verify"),
        ("cargo test -p dial-tools", "verify"),
        ("go test ./...", "verify"),
        ("ruff check .", "verify"),
        ("pyright", "verify"),
        ("node --test src/a.test.mjs", "verify"),
    ] {
        let verdict = check(&hint_mode(), full_tools, cmd);
        let Some(Verdict::Hint(line)) = verdict else {
            panic!("expected hint for `{cmd}`, got {verdict:?}");
        };
        let matched_tool = default_rules()
            .into_iter()
            .find(|r| line == format!("[hint] {}", r.message))
            .map(|r| r.tool);
        assert_eq!(
            matched_tool.as_deref(),
            Some(expected_tool),
            "{cmd}: {line}"
        );
    }
    // Watch-mode test commands still route to `bg`, not `verify`.
    let watch = check(&hint_mode(), full_tools, "pytest --watch");
    assert!(
        matches!(watch, Some(Verdict::Hint(ref s)) if s.contains("Use `jobs` action=start")),
        "{watch:?}"
    );
    // Mutating git, curl POST/downloads/localhost, and `git grep` stay untouched.
    for untouched in [
        "git commit -m hi",
        "git grep -n foo",
        "curl -X POST https://api.example.com/v1 -d '{}'",
        "curl -o out.bin https://example.com/file.bin",
        "curl https://example.com > page.html",
        "curl http://localhost:3000/health",
    ] {
        assert_eq!(
            check(&hint_mode(), full_tools, untouched),
            None,
            "{untouched}"
        );
    }
}

#[test]
fn loadable_tools_get_discovery_hints_without_blocking() {
    let offered = &["read", "grep", "glob", "bash"];
    let loadable = &["git", "verify"];
    let hint = check_in_with_loadable(&hint_mode(), offered, loadable, "git status", &|_| true);
    let Some(Verdict::Hint(line)) = hint else {
        panic!("expected discovery hint, got {hint:?}");
    };
    assert!(
        line.contains("`tools` action=load") && line.contains("names:[\"git\"]"),
        "{line}"
    );
    // Block mode must never block for an unloaded tool.
    assert_eq!(
        check_in_with_loadable(&on(), offered, loadable, "git status", &|_| true),
        None
    );
}

#[test]
fn lookup_batch_covers_compound_git_and_loadable_lookups() {
    let full_tools = &["read", "grep", "glob", "git", "bash"];
    let hint = check(
        &hint_mode(),
        full_tools,
        "cd dial-engine && git status && git diff --stat",
    );
    let Some(Verdict::Hint(line)) = hint else {
        panic!("expected git batch hint, got {hint:?}");
    };
    assert!(
        line.contains("parallel tool calls") && line.contains("`git`"),
        "{line}"
    );

    let deferred = check_in_with_loadable(
        &hint_mode(),
        &["read", "grep", "glob", "bash"],
        &["git"],
        "git status && cat Cargo.toml",
        &|_| true,
    );
    let Some(Verdict::Hint(line)) = deferred else {
        panic!("expected deferred batch hint, got {deferred:?}");
    };
    assert!(
        line.contains("`tools` action=load") && line.contains("\"git\""),
        "{line}"
    );
}

#[test]
fn hint_mode_sees_through_cut_trims_and_separator_echoes() {
    for (command, expected_tool) in [
        (
            "cd apps/desktop; sed -n 220,300p src/components/ToolRun.vue | cut -c1-120",
            "read",
        ),
        (
            "cd apps/desktop; sed -n 55,100p src/toolFolds.ts; echo ---STRUCT",
            "read",
        ),
        (
            "grep -n progress src/view.rs | cut --characters=1-100",
            "grep",
        ),
    ] {
        assert_eq!(
            hinted_tool(command).as_deref(),
            Some(expected_tool),
            "{command}"
        );
    }
    // `cut -d` / `cut -f` transforms columns rather than merely truncating width.
    assert_eq!(hinted_tool("cat data.csv | cut -d, -f1"), None);
}

#[test]
fn repeated_offered_lookup_hints_escalate_to_block() {
    let offered = &["read", "grep", "glob", "bash"];
    let loadable = &["git"];

    for (prior, expect_block) in [
        (0, false),
        (LOOKUP_HINT_ESCALATION_THRESHOLD - 1, false),
        (LOOKUP_HINT_ESCALATION_THRESHOLD, true),
    ] {
        let single = check_with_escalation(
            &hint_mode(),
            offered,
            loadable,
            "grep -rn progress src",
            &|_| true,
            prior,
        );
        assert!(single.is_offered_lookup, "prior={prior}");
        assert_eq!(
            matches!(single.verdict, Some(Verdict::Block(_))),
            expect_block,
            "single prior={prior}: {:?}",
            single.verdict
        );

        let batch = check_with_escalation(
            &hint_mode(),
            offered,
            loadable,
            "sed -n 1,20p a.rs; grep -n foo b.rs",
            &|_| true,
            prior,
        );
        assert!(batch.is_offered_lookup, "batch prior={prior}");
        assert_eq!(
            matches!(batch.verdict, Some(Verdict::Block(_))),
            expect_block,
            "batch prior={prior}: {:?}",
            batch.verdict
        );
    }

    // Loadable-only tools never escalate to Block.
    let deferred = check_with_escalation(
        &hint_mode(),
        offered,
        loadable,
        "git status",
        &|_| true,
        LOOKUP_HINT_ESCALATION_THRESHOLD + 5,
    );
    assert!(!deferred.is_offered_lookup);
    assert!(matches!(deferred.verdict, Some(Verdict::Hint(_))));
}
