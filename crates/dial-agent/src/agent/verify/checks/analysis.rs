//! Pure command, output, and obligation analysis helpers for focused verification.

use super::{chained_test_helper, direct_test_helper};

/// Whether a shell command contains a construct that makes the run fail
/// when a comparison does not hold. `console.assert` only logs, so it never qualifies.
pub(in crate::agent) fn asserts_on_mismatch(source: &str) -> bool {
    static ASSERTION: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"\bassert\b|\bthrow\b|\braise\b",
            r"|\bexit\s*\(?\s*[1-9]",
            r"|(?:^|[;&|(\n]|\bthen|\bdo|\bif|\bwhile|\buntil|!)\s*(?:diff|cmp|test|\[\[?)\s",
            r"|\bdie\b[^;\n]*\b(?:unless|if)\b|\b(?:unless|if)\b[^;\n]*\bdie\b",
            r"|\bgrep\s+(?:-[A-Za-z]*\s+)*-[A-Za-z]*[qx]",
            r"|\bjq\s+(?:-[A-Za-z]*\s+)*(?:-[A-Za-z]*e|--exit-status)",
            r"|\bcurl\b[^;\n|]*\s(?:-[A-Za-z]*f[A-Za-z]*|--fail(?:-with-body)?)\b",
        ))
        .expect("valid assertion pattern")
    });
    let source = without_displayed_text(source);
    ASSERTION
        .find_iter(&source)
        .any(|found| !(found.as_str() == "assert" && source[..found.start()].ends_with("console.")))
}

/// `source` without the arguments of `echo`/`printf`: words a command only prints (`echo
/// 'assert'`, `printf 'cargo test'`) are not executed.
pub(in crate::agent::verify) fn without_displayed_text(source: &str) -> std::borrow::Cow<'_, str> {
    static DISPLAY: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"\b(?:echo|printf)\b[^;&|\n]*").expect("valid display pattern")
    });
    DISPLAY.replace_all(source, "")
}

/// Whether a shell command runs tests: a conventional test runner, or a directly invoked test
/// helper (`python3 test_regex.py`, `./check_output.sh`). Build, lint and type-check commands
/// show the code loads, not that it behaves, and listing or collecting tests runs none.
pub(in crate::agent) fn runs_tests(command: &str) -> bool {
    const RUNNERS: &[&str] = &[
        "pytest",
        "cargo test",
        "cargo nextest",
        "npm test",
        "npm run test",
        "yarn test",
        "pnpm test",
        "pnpm run test",
        "go test",
        "make test",
        "make check",
        "mvn test",
        "gradle test",
        "unittest",
        "swift test",
        "dotnet test",
        "bun test",
        "deno test",
        "node --test",
        "rspec",
        "phpunit",
        "ctest",
        "vitest",
        "jest",
    ];
    const NOT_RUN: &[&str] = &[
        "--no-run",
        "--collect-only",
        "--co ",
        "--list",
        "--help",
        " -h ",
    ];
    let shown = without_displayed_text(command);
    let lower = shown.to_lowercase();
    !NOT_RUN
        .iter()
        .any(|flag| format!("{lower} ").contains(flag))
        && (RUNNERS.iter().any(|runner| lower.contains(runner))
            || shown.lines().any(direct_test_helper)
            || chained_test_helper(command))
}

/// Whether `source` names `path` (workspace-relative) as a whole path, alone or as the tail of an
/// absolute path; `my_summary.csv` or `summary.csv.bak` do not name `summary.csv`. A write target
/// (`> path`, `>> path`, `tee path`, `-o path`) is not named: writing a file does not examine it.
pub(in crate::agent) fn names_path(source: &str, path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-');
    source.match_indices(path).any(|(at, _)| {
        let before = source[..at].chars().next_back();
        let mut after = source[at + path.len()..].chars();
        let next = after.next();
        !before.is_some_and(|c| part(c) || c == '.')
            && match next {
                Some('.') => !after.next().is_some_and(part),
                Some(c) => !part(c),
                None => true,
            }
            && !write_target(&source[..at])
    })
}

/// Whether the token ending at the end of `prefix` is the target of a write.
fn write_target(prefix: &str) -> bool {
    let token_start = prefix
        .rfind(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '>' | '='))
        .map_or(0, |at| at + 1);
    let lead = prefix[..token_start]
        .trim_end_matches(['\'', '"'])
        .trim_end();
    lead.ends_with('>')
        || lead.ends_with("--output=")
        || lead.ends_with("--output")
        || lead.ends_with(" -o")
        || lead
            .split_whitespace()
            .next_back()
            .is_some_and(|word| word == "tee")
        || lead.ends_with("tee -a")
}

/// Exclude display-only commands and commands excluding tests that
/// failed earlier in this turn (unless named by the request). Append the reason to the result.
pub(in crate::agent) fn uncounted_pass_note(
    command: &str,
    failed_tests: &std::collections::BTreeSet<String>,
    instruction: &str,
) -> Option<String> {
    if display_only(command) {
        return Some(DISPLAY_ONLY_CHECK.to_owned());
    }
    let excluded: Vec<String> = excluded_tests(command)
        .into_iter()
        .filter(|name| {
            let last = name.rsplit("::").next().unwrap_or(name);
            !instruction.contains(last) && seen_failing(name, failed_tests)
        })
        .collect();
    (!excluded.is_empty()).then(|| {
        format!(
            "\n[Dial check] Not counted as a passing check: it excludes {} that failed this turn; include them or report the remaining failure.",
            excluded.join(", ")
        )
    })
}

const DISPLAY_ONLY_CHECK: &str = "\n[Dial check] Not counted as a passing check: displaying files does not verify their contents; use a check that fails on wrong content.";

/// Commands that only show files or text and cannot fail on wrong content.
const DISPLAY_PROGRAMS: &[&str] = &[
    "cat", "head", "tail", "ls", "wc", "stat", "file", "echo", "printf", "pwd", "du", "xxd", "od",
    "hexdump", "tree", "realpath", "readlink", "true", "less", "more", "nl",
];

/// Whether every stage of `command` is a display command (after a leading `cd DIR`), with no
/// substitution or comparison that could make it fail on content.
fn display_only(command: &str) -> bool {
    if command.contains("$(") || command.contains('`') || command.trim().is_empty() {
        return false;
    }
    let mut stages = command
        .split(['\n', ';', '|', '&'])
        .map(str::trim)
        .filter(|stage| !stage.is_empty() && !stage.starts_with('#'))
        .peekable();
    if stages.peek().is_some_and(|first| first.starts_with("cd ")) {
        stages.next();
    }
    let mut any = false;
    for stage in stages {
        let program = stage
            .split_whitespace()
            .find(|word| !word.contains('='))
            .unwrap_or_default();
        let program = program.rsplit('/').next().unwrap_or(program);
        // `2>&1` splits into a `1` stage.
        if program.chars().all(|c| c.is_ascii_digit() || c == '>') {
            continue;
        }
        if !DISPLAY_PROGRAMS.contains(&program) {
            return false;
        }
        any = true;
    }
    any
}

/// Shell words of `command`, honoring single and double quotes.
fn words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut started = false;
    for c in command.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => current.push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                started = true;
            }
            None if c.is_whitespace() => {
                if started || !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
                started = false;
            }
            None => current.push(c),
        }
    }
    if started || !current.is_empty() {
        words.push(current);
    }
    words
}

/// Tests a check command leaves out: pytest `--deselect ID` and `-k "not NAME"`, libtest
/// `--skip NAME`.
fn excluded_tests(command: &str) -> Vec<String> {
    let words = words(command);
    let mut excluded = Vec::new();
    let mut index = 0;
    while index < words.len() {
        let word = words[index].as_str();
        let (flag, inline) = match word.split_once('=') {
            Some((flag, value)) if flag.starts_with('-') => (flag, Some(value.to_owned())),
            _ => (word, None),
        };
        if matches!(flag, "--deselect" | "--skip" | "-k") {
            let value = inline.or_else(|| {
                index += 1;
                words.get(index).cloned()
            });
            if let Some(value) = value {
                if flag == "-k" {
                    let tokens: Vec<&str> = value
                        .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')'))
                        .filter(|token| !token.is_empty())
                        .collect();
                    excluded.extend(
                        tokens
                            .windows(2)
                            .filter(|pair| pair[0] == "not")
                            .map(|pair| pair[1].to_owned()),
                    );
                } else {
                    excluded.push(value);
                }
            }
        }
        index += 1;
    }
    excluded
}

/// Whether `name` (a test id, a name or a `-k` substring) matches a test that failed this turn.
fn seen_failing(name: &str, failed: &std::collections::BTreeSet<String>) -> bool {
    let last = name.rsplit("::").next().unwrap_or(name);
    failed.iter().any(|test| {
        test == name
            || test.rsplit("::").next() == Some(last)
            || (last.len() >= 4 && test.contains(last))
    })
}

/// Whether `command` contains `word` as a whole shell word or path component.
pub(in crate::agent) fn names_word(command: &str, word: &str) -> bool {
    command
        .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .any(|part| part == word)
}

/// Told once, in an unattended run, when the passing check never mentions an input the request
/// names: it tested the deliverable against this run's own reading of that input.
pub(in crate::agent) fn unread_input_reason(inputs: &[String]) -> String {
    let list = inputs
        .iter()
        .map(|input| format!("`{input}`"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "The check never reads {list} directly by name. Unless already covered, print raw records that could break each parsing or selection rule, such as a field name repeated inside quoted text, and reread the request and format notes for rules the code skips. Then compare a value recomputed from those raw records against the saved result with check:true."
    )
}

pub(in crate::agent) fn unread_input_without_check_reason(inputs: &[String]) -> String {
    let list = inputs
        .iter()
        .map(|input| format!("`{input}`"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Verify the saved result before replying. Use shell check:true if available, or a focused test. Sample raw records from {list} and assert the result matches values independently recomputed from the relevant fields. Reading alone is not a check."
    )
}

/// Appended when an aggregate zero exit cannot establish that the check passed. The note names
/// the construct that hid a failure and one fix, so the next attempt is accepted.
pub(in crate::agent) fn masked_check_note(command: &str) -> String {
    if exit_status_unreadable(command) {
        return "\n[Dial check] Dial could not parse this command, so its zero exit is not recorded as a passing check. If its output shows the check passed, no rerun is needed.".into();
    }
    let fix = masked_check_reason(command)
        .unwrap_or("run the check alone so its exit status is observable");
    format!("\n[Dial check] Not counted as a passing check: {fix}")
}

pub(in crate::agent) fn masked_check_reason(command: &str) -> Option<&'static str> {
    use super::masking::Mask;
    Some(match super::masking::masking(command)? {
        Mask::TrailingDisplay => {
            "it ends with a display command, so its zero exit is the display's. End with the check, start with `set -e`, or guard steps with `|| exit 1`."
        }
        Mask::Negated => {
            "`!` negates exit codes, so a crash counts as a pass. Only `!` before one plain `grep`, `git grep` or `test` counts. To assert absence in other output, use `if grep -q X f; then exit 1; fi` or pipe to `awk '/pattern/{exit 1}'` (not `grep -c`, which exits 1 on zero matches)."
        }
        Mask::Or => {
            "`||` can mask a failing check (`|| true`, `|| echo`). Use `|| exit 1` (or `|| { echo why; exit 1; }`) instead."
        }
        Mask::MisplacedSet => {
            "`set -e`/`set -o pipefail` applies only as its own statement that always runs, best the very first statement. Set the directory with the bash `cwd` argument instead of `cd dir && set …`."
        }
        Mask::Unchecked => {
            "an earlier check's failure does not stop the script. Start with `set -e`, join with `&&`, or add `|| exit 1`."
        }
        Mask::Background => "work started with `&` does not report its exit status.",
        Mask::Pipeline | Mask::Unparsed => {
            "the pipeline can mask failure; run the check alone or lead with `set -o pipefail;` (set directory via `cwd`)."
        }
    })
}

/// Whether Dial could not read `command`, as opposed to seeing a construct that discards a failure
/// (`|| true`, `| tail`, a check whose failure does not stop the script).
pub(in crate::agent) fn exit_status_unreadable(command: &str) -> bool {
    super::masking::masking(command) == Some(super::masking::Mask::Unparsed)
}

/// Whether a masked zero exit leaves no sign of failure: Dial could not parse the command, or its
/// checks print their failures ([`masking::failure_would_print`]) and the output shows none. It is
/// still not a pass.
///
/// [`masking::failure_would_print`]: super::masking::failure_would_print
pub(in crate::agent) fn no_sign_of_failure(command: &str, output: &str) -> bool {
    (exit_status_unreadable(command) || super::masking::failure_would_print(command))
        && !failure_in_output(output)
}

pub(in crate::agent) fn failure_in_output(output: &str) -> bool {
    use std::sync::LazyLock;
    static FAILURE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?m)Traceback \(|\b\w*(Error|Exception)\b\s*(:|$)|\berror(:|\[)|^\s*(FAILED|FAIL|not ok)\b",
            r"|\b[1-9]\d* (failed|failures?|errors?)\b|\b[Aa]ssertion failed\b|\bpanicked at\b",
            // `diff` and `cmp`.
            r"|^\d+(,\d+)?[acd]\d+|^@@ |^[<>] |^Only in |\bdiffer\b|\bEOF on\b",
            r"|No such file or directory|command not found|\bomitted\b",
        ))
        .expect("static pattern")
    });
    FAILURE.is_match(output)
}

/// The note for [`no_sign_of_failure`]: no credit, and no reason to spend another request.
pub(in crate::agent) fn ambiguous_pass_note(command: &str) -> String {
    if exit_status_unreadable(command) {
        return masked_check_note(command);
    }
    format!(
        "{} The output shows no failure, so no rerun is needed.",
        masked_check_note(command)
    )
}

/// Whether a zero exit from `command` could hide a failed check (see [`masking`]).
pub(in crate::agent) fn exit_status_masked(command: &str) -> bool {
    super::masking::masking(command).is_some()
}
