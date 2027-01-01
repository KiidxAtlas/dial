//! Lossless-for-diagnostics filtering of recognized successful command chatter.
use crate::llm::ToolCall;
use crate::runtime::execution::{Completeness, Effects, ToolStatus};
use crate::runtime::tool_output::ToolOutput;
use std::sync::LazyLock;

/// Smaller outputs are already cheap; avoid adding an evidence header to them.
const MIN_COMMAND_BYTES: usize = 4096;

/// Recognized unscoped Cargo checks. This is a cost observation, never verification credit.
pub(in crate::agent) fn broad_check(command: &str) -> bool {
    crate::tools::exec::bash_interceptor::pipeline_heads(command)
        .iter()
        .any(|(head, _)| {
            let words = crate::runtime::arguments::split_words(head);
            words
                .first()
                .is_some_and(|word| word.rsplit('/').next() == Some("cargo"))
                && words.get(1).is_some_and(|word| {
                    matches!(word.as_str(), "build" | "check" | "test" | "clippy")
                })
                && (words.iter().any(|word| word == "--workspace")
                    || !words.iter().any(|word| {
                        word == "-p"
                            || word == "--package"
                            || word.starts_with("--package=")
                            || word.starts_with("--manifest-path")
                    }))
        })
}

/// Whether `command` runs every test of a package, workspace or project: Cargo, pytest or Go
/// without a test name, file or target. Advice only; an unrecognized command is not broad.
pub(in crate::agent) fn whole_test_run(command: &str) -> bool {
    crate::tools::exec::bash_interceptor::pipeline_heads(command)
        .iter()
        .any(|(head, _)| {
            let words = crate::runtime::arguments::split_words(head);
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            // Launchers such as `VAR=1 cargo test` and `host.py -- cargo test`.
            let start = words
                .iter()
                .position(|word| !word.contains('='))
                .unwrap_or(words.len());
            whole_run(&words[start..])
                || words
                    .iter()
                    .position(|word| *word == "--")
                    .is_some_and(|at| whole_run(&words[at + 1..]))
        })
}

fn whole_run(words: &[&str]) -> bool {
    let Some((program, args)) = words.split_first() else {
        return false;
    };
    match (program.rsplit('/').next().unwrap_or(program), args) {
        ("cargo", ["test" | "t", args @ ..] | ["nextest", "run", args @ ..]) => {
            !names_cargo_tests(args)
        }
        ("pytest", args) => !names_pytest_tests(args),
        ("python" | "python3", ["-m", "pytest", args @ ..]) => !names_pytest_tests(args),
        ("go", ["test", args @ ..]) => {
            args.contains(&"./...") && !args.iter().any(|arg| arg.starts_with("-run"))
        }
        _ => false,
    }
}

fn names_cargo_tests(args: &[&str]) -> bool {
    const TAKES_VALUE: &[&str] = &[
        "-p",
        "--package",
        "--exclude",
        "-F",
        "--features",
        "--manifest-path",
        "--profile",
        "--cargo-profile",
        "--target",
        "--target-dir",
        "-j",
        "--jobs",
        "--color",
        "--message-format",
        "--config",
        "-Z",
        "--test-threads",
        "--skip",
        "--format",
    ];
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if TAKES_VALUE.contains(arg) {
            args.next();
        } else if !arg.starts_with('-') && !arg.contains(['>', '<'])
            || matches!(
                *arg,
                "--no-run" | "--help" | "--doc" | "--list" | "--ignored" | "-E"
            )
            || ["--test", "--bin", "--example", "--bench"]
                .iter()
                .any(|flag| {
                    arg.strip_prefix(flag)
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
                })
        {
            return true;
        }
    }
    false
}

fn names_pytest_tests(args: &[&str]) -> bool {
    args.iter().any(|arg| {
        !arg.starts_with('-')
            || matches!(
                *arg,
                "-k" | "-m" | "--lf" | "--last-failed" | "--co" | "--version"
            )
    })
}

/// Only controller facts authorize shortening a command result. A producer's bounded view is
/// still eligible for preview when capture and retention succeeded, but not for noise filtering.
pub(in crate::agent) fn successful_command(output: &ToolOutput) -> bool {
    !output.is_error
        && ToolStatus::from_output(output) == ToolStatus::Ok
        && output.execution.effects != Effects::Unknown
        && output.execution.process.as_ref().is_some_and(|process| {
            process.started
                && process.exit_code == Some(0)
                && process.signal.is_none()
                && !process.timed_out
                && !process.cancelled
                && process.output_complete
        })
        && output.execution.output.as_ref().is_none_or(|integrity| {
            integrity.capture == Completeness::Complete
                && integrity.retention != Completeness::Partial
        })
}

/// Remove only recognized progress, never infer success from printed prose.
/// `artifact` must identify the caller-retained complete result. Partial presentations cannot be
/// filtered here because this helper has no artifact store with which to recover missing lines.
pub(in crate::agent) fn compact_command(
    call: &ToolCall,
    output: &ToolOutput,
    artifact: Option<&str>,
) -> Option<String> {
    let artifact = artifact.filter(|uri| !uri.trim().is_empty())?;
    if !matches!(call.name.as_str(), "bash" | "bg")
        || output.text.len() <= MIN_COMMAND_BYTES
        || !successful_command(output)
        || output
            .execution
            .output
            .as_ref()
            .is_some_and(|integrity| integrity.presentation != Completeness::Complete)
    {
        return None;
    }

    // Match only ordinary Cargo/rust-test lines, not arbitrary successful command output.
    static NOISE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"^(?: {3,}(?:Compiling|Checking) [A-Za-z0-9_-]+ v[^\s]+(?: \([^\r\n]*\))?",
            r"| {3,}Finished `[^`]+` profile [^\r\n]* target\(s\) in [0-9.]+[smh]",
            r"|test [A-Za-z0-9_:]+ \.\.\. ok)$"
        ))
        .expect("constant command noise regex")
    });
    static DIAGNOSTIC: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(?:warning|error|panic|failed|failure)\b|^\s*(?:-->|\|)")
            .expect("constant diagnostic regex")
    });
    // ANSI-bearing lines remain byte-for-byte intact: terminal controls can splice diagnostics
    // into apparently routine lines, so do not strip escapes just to broaden recognition.
    let mut preserved = String::new();
    let mut removed = 0;
    let mut diagnostic = false;
    for line in output.text.split_inclusive('\n') {
        let plain = line.trim_end_matches(['\r', '\n']);
        diagnostic |= DIAGNOSTIC.is_match(plain);
        if !diagnostic && NOISE.is_match(plain) {
            removed += 1;
        } else {
            preserved.push_str(line);
        }
    }
    if removed == 0 {
        return None;
    }
    let compact = format!(
        "[Command exited 0; omitted {removed} recognized progress/test-success lines]\n{preserved}\n[Complete tool evidence: {artifact}; retrieve with read]"
    );
    (compact.len() < output.text.len()).then_some(compact)
}

#[cfg(test)]
mod tests;
