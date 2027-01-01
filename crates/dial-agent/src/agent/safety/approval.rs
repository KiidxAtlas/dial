//! Shared approval policy for the main conversation and delegated tools.
mod shell;
mod worker;
pub(in crate::agent) use worker::{
    CallProvenance, WorkerPolicy, authorize_recovered_call, authorize_worker_call,
};

use crate::agent::{Decision, Ui, workers::subagents};
pub use crate::tools::exec::shell::ShellPolicy;
use crate::units::human_bytes;
use crate::{config::types::Approval, llm::ToolCall, tools::integrations::ext::Registry};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

const READ_ONLY: &[&str] = &[
    "read",
    "glob",
    "grep",
    "skill",
    "session_search",
    crate::agent::run::public_tools::memory::SEARCH_OWNER,
];

/// One plain argv of literal shell words. Unsupported syntax asks, never guesses.
/// The shared lexer owns quoting and escaping; this consumer rejects every operator
/// and expansion (including unquoted globs and tilde).
pub(in crate::agent) fn shell_words(command: &str) -> Option<Vec<String>> {
    let words: Option<Vec<_>> = shell::scan(command)?
        .into_iter()
        .map(|token| match token.kind {
            shell::Kind::Word {
                value,
                literal: true,
            } => Some(value),
            _ => None,
        })
        .collect();
    words.filter(|words| !words.is_empty())
}

/// Failure comparison only, never authorization. Preserve the argument and
/// command boundaries of plain `&&` chains. Decline expansions, assignments,
/// redirects, substitutions, comments and quoted command names.
pub(in crate::agent) fn literal_chain(command: &str) -> Option<Vec<Vec<String>>> {
    if !command.contains("&&") || command.contains(['#', '!', '\\', '$', '`', '=', '\n', '\r']) {
        return None;
    }
    let parts = shell::segments(command, |op| op == shell::Operator::And)?;
    if parts.len() < 2 {
        return None;
    }
    parts
        .into_iter()
        .map(|part| {
            let words = shell_words(part)?;
            let name = words.first()?;
            (part.split_ascii_whitespace().next()? == name && !name.is_empty()).then_some(words)
        })
        .collect()
}

/// Split at unquoted pipe operators (`|` and `|&`); `||` is not a pipe.
fn pipe_stages(command: &str) -> Option<Vec<&str>> {
    shell::segments(command, |op| {
        matches!(op, shell::Operator::Pipe | shell::Operator::PipeBoth)
    })
}

/// Programs that fetch remote content; their output is downloaded code when piped onward.
const DOWNLOADERS: &[&str] = &["curl", "wget", "fetch", "aria2c", "http", "https"];

/// True when a pipe feeds fetched bytes into a shell or interpreter: `curl x | sh`, `wget -qO- x|/bin/bash`,
/// `curl x |& sudo -E env python3 -`. Stages are parsed structurally, so a `|` inside quotes is only text.
/// A stage that cannot be parsed is judged by its words: a fetch word upstream, or any unknown sink downstream
/// of a fetch, counts as a match.
pub(in crate::agent) fn download_to_interpreter(command: &str) -> bool {
    let Some(stages) = pipe_stages(command) else {
        return false;
    };
    let mut fetched = false;
    for stage in &stages {
        let argvs = shell_argvs(stage).0;
        if fetched
            && (argvs.is_empty()
                || argvs
                    .iter()
                    .any(|argv| CODE_RUNNERS.contains(&program_name(argv))))
        {
            return true;
        }
        fetched |= if argvs.is_empty() {
            stage
                .split(|c: char| c.is_whitespace() || "$()`'\"".contains(c))
                .any(|word| DOWNLOADERS.contains(&word.rsplit('/').next().unwrap_or(word)))
        } else {
            argvs
                .iter()
                .any(|argv| DOWNLOADERS.contains(&program_name(argv)))
        };
    }
    false
}

fn program_name(argv: &[String]) -> &str {
    argv[0].rsplit('/').next().unwrap_or(&argv[0])
}

/// Programs that run other programs or code. A reusable grant on them would authorize any payload.
const CODE_RUNNERS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "python",
    "python3",
    "node",
    "perl",
    "ruby",
    "php",
    "lua",
    "osascript",
    "deno",
    "bun",
    "awk",
    "sed",
];
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "fish"];
/// Wrappers run their operands as a program. Every operand position is checked, not just the first.
const WRAPPERS: &[&str] = &[
    "env",
    "command",
    "exec",
    "builtin",
    "nohup",
    "nice",
    "time",
    "stdbuf",
    "xargs",
    "sudo",
    "doas",
    "timeout",
    "caffeinate",
];

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// Every argv a bash command can run, outermost first: wrappers, `sh -c` bodies and git global options are
/// resolved, so `/bin/rm`, `env rm`, `FOO=1 rm` and `git -C dir push` all expose their real program.
/// `complete` is false when some part cannot be parsed; deny rules then match and allow rules never do.
fn shell_argvs(command: &str) -> (Vec<Vec<String>>, bool) {
    let mut argvs = Vec::new();
    let complete =
        shell_words(command).is_some_and(|words| collect_argvs(&words, &mut argvs, 0, true));
    (argvs, complete)
}

/// Normalizes a user-typed bash prefix the way the matcher sees commands: `/bin/rm` becomes `rm` and
/// `git -C dir push` becomes `git push`. Only a single complete argv can serve as a prefix; wrappers,
/// shell bodies and compound commands would expand to several argvs and are rejected.
pub fn bash_prefix(words: &[String]) -> Result<Vec<String>, String> {
    if words.is_empty() {
        return Err("bash permissions require a command prefix".into());
    }
    let command = words.join(" ");
    // Destructive forms never become reusable: `git push origin main` cannot be a prefix that later covers `git push --force`.
    if destructive_bash(&command) {
        return Err(
            "destructive commands cannot be stored as reusable rules; they ask each time".into(),
        );
    }
    let (argvs, complete) = shell_argvs(&command);
    match argvs.as_slice() {
        [argv] if complete => Ok(argv.clone()),
        _ if !complete => Err("command prefix cannot be parsed; simplify the quoting or syntax".into()),
        _ => Err("command prefix must name a single program; wrappers, shell bodies and compound commands cannot be stored".into()),
    }
}

fn collect_argvs(
    words: &[String],
    out: &mut Vec<Vec<String>>,
    depth: usize,
    scan_wrappers: bool,
) -> bool {
    if depth > 8 {
        return false;
    }
    let mut i = 0;
    while i < words.len() && is_assignment(&words[i]) {
        i += 1;
    }
    let Some(first) = words.get(i) else {
        return true;
    };
    let rest = &words[i + 1..];
    if first.contains(char::is_whitespace) {
        // `env -S 'rm -f x'` splits one operand into several words.
        let Some(mut inner) = shell_words(first) else {
            return false;
        };
        inner.extend(rest.iter().cloned());
        return collect_argvs(&inner, out, depth + 1, scan_wrappers);
    }
    let name = std::path::Path::new(first)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(first);
    if name == "git" {
        // Global options (`-C dir`, `-c k=v`, `--no-pager`) sit between `git` and the subcommand.
        let mut j = 0;
        while j < rest.len() && rest[j].starts_with('-') {
            j += if matches!(
                rest[j].as_str(),
                "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace"
            ) {
                2
            } else {
                1
            };
        }
        out.push(
            std::iter::once("git".to_string())
                .chain(rest.get(j..).unwrap_or(&[]).iter().cloned())
                .collect(),
        );
        return true;
    }
    out.push(
        std::iter::once(name.to_string())
            .chain(rest.iter().cloned())
            .collect(),
    );
    if SHELLS.contains(&name) {
        // Any dash-option containing `c` (`-c`, `-lc`, `-o pipefail -c`) takes the next word as the body.
        if let Some(j) = rest
            .iter()
            .position(|w| w.starts_with('-') && !w.starts_with("--") && w.contains('c'))
        {
            let Some(body) = rest.get(j + 1).and_then(|b| shell_words(b)) else {
                return false;
            };
            return collect_argvs(&body, out, depth + 1, true);
        }
        return true;
    }
    if scan_wrappers && WRAPPERS.contains(&name) {
        // Wrapper options, assignments and durations are not parsed: every operand position is checked as a
        // possible program. Nested wrappers are covered because each of their operands is also a position here.
        let mut complete = true;
        for k in 0..rest.len() {
            complete &= collect_argvs(&rest[k..], out, depth + 1, false);
        }
        return complete;
    }
    if name == "find" {
        // `-exec`/`-execdir`/`-ok`/`-okdir` run their operands as a program until `;` or `+`; expose each one
        // so `find -exec rm -rf {} +` is judged like `rm -rf` and `find -exec wc -c {} +` like `wc -c`.
        let mut k = 0;
        while k < rest.len() {
            if matches!(rest[k].as_str(), "-exec" | "-execdir" | "-ok" | "-okdir") {
                let start = k + 1;
                // `+` ends the payload only right after `{}`; elsewhere it is an ordinary operand.
                let Some(len) = rest[start..].iter().enumerate().position(|(n, w)| {
                    w == ";" || (w == "+" && n > 0 && rest[start + n - 1] == "{}")
                }) else {
                    return false;
                };
                if len == 0 || !collect_argvs(&rest[start..start + len], out, depth + 1, true) {
                    return false;
                }
                k = start + len;
            }
            k += 1;
        }
    }
    true
}

/// Programs `safe_bash` accepts, as told to agents that cannot ask for approval (read-only
/// children). Commands outside this list need approval; `tests` keeps the list in step.
pub(in crate::agent) const SAFE_BASH_PROGRAMS: &[&str] = &[
    "ls", "pwd", "cat", "head", "tail", "wc", "stat", "file", "tree", "which", "echo", "printf",
    "uname", "date", "grep", "find", "sed",
];

/// The shell policy a read-only agent works under: what `bash` runs without approval.
pub(in crate::agent) fn safe_bash_rule() -> String {
    format!(
        "`bash` runs only one plain inspection command per call ({}; `find` without -exec, -ok or -delete; `sed` only as `sed -n 'Np'`). No `cd`, `&&`, `;`, pipes, redirection, `$` expansion, unquoted globs or `~`, or variable assignments: set the `cwd` argument instead of `cd`, and prefer read, grep and glob.",
        SAFE_BASH_PROGRAMS.join(", ")
    )
}

/// These are inspection commands, not build/test/package-script exemptions. Those execute code.
pub fn safe_bash(command: &str) -> bool {
    let Some(words) = shell_words(command) else {
        return false;
    };
    let args = &words[1..];
    match words[0].as_str() {
        "ls" | "pwd" | "cat" | "head" | "tail" | "wc" | "stat" | "which" | "echo" | "printf" => {
            true
        }
        "uname" => args
            .iter()
            .all(|a| matches!(a.as_str(), "-a" | "-m" | "-n" | "-p" | "-r" | "-s" | "-v")),
        "date" => args.iter().all(|a| {
            matches!(a.as_str(), "-u" | "-R" | "-I" | "--utc" | "--rfc-email") || a.starts_with('+')
        }),
        "file" => args.iter().all(|a| {
            !a.starts_with('-')
                || matches!(
                    a.as_str(),
                    "--" | "-b"
                        | "-i"
                        | "-I"
                        | "-L"
                        | "-h"
                        | "--brief"
                        | "--mime"
                        | "--mime-type"
                        | "--mime-encoding"
                        | "--dereference"
                        | "--no-dereference"
                )
        }),
        "tree" => args.iter().all(|a| {
            !a.starts_with('-')
                || matches!(a.as_str(), "--" | "-a" | "-d" | "-f" | "-L" | "--dirsfirst")
        }),
        "grep" => true,
        "find" => !args.iter().any(|a| {
            matches!(
                a.as_str(),
                "-exec" | "-execdir" | "-ok" | "-okdir" | "-delete"
            ) || a.starts_with("-fprint")
                || a == "-fls"
        }),
        "sed" => {
            args.len() >= 2
                && args[0] == "-n"
                && args[1].ends_with('p')
                && args[1][..args[1].len() - 1]
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == ',' || c == '$')
                && !args[2..].iter().any(|a| a.starts_with('-'))
        }
        "git" => {
            args == [
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.pager=cat",
                "--no-pager",
                "status",
                "--short",
                "--untracked-files=all",
            ] || args.get(..9).is_some_and(|prefix| {
                prefix
                    == [
                        "-c",
                        "core.fsmonitor=false",
                        "-c",
                        "core.pager=cat",
                        "--no-pager",
                        "diff",
                        "--no-color",
                        "--no-ext-diff",
                        "--no-textconv",
                    ]
            }) && {
                let flags = &args[9..];
                flags.is_empty()
                    || flags == ["--staged"]
                    || flags == ["--stat"]
                    || flags == ["--staged", "--stat"]
                    || flags == ["--stat", "--staged"]
            }
        }
        "rustc" | "cargo" | "go" | "python" | "python3" | "node" => args == ["--version"],
        _ => false,
    }
}

/// Effect tracking only: a batch of the exact safe Git inspection forms does not
/// introduce new workspace effects. Approval still uses safe_bash and rejects batches.
pub(in crate::agent) fn safe_review_batch(command: &str) -> bool {
    // Review batches permit newlines around `;` and `&&`, but not missing commands.
    // Keep that grammar separate from both plain argv approval and inspection batches.
    shell::segments(command, |op| {
        matches!(op, shell::Operator::And | shell::Operator::Semicolon)
    })
    .is_some_and(|parts| {
        parts.iter().all(|part| {
            shell::segments(part.trim(), |op| op == shell::Operator::Newline).is_some_and(|lines| {
                lines.iter().all(|line| {
                    shell_words(line).is_some_and(|words| words[0] == "git") && safe_bash(line)
                })
            })
        })
    })
}

/// Effect tracking only: a `;`, `&&` or newline batch whose every segment is a pipeline of read-only
/// stages ([`read_only_stage`]) runs only inspections. The shared lexer supplies quote-aware
/// boundaries; malformed input is unsafe. Blank lines run nothing, but an empty command around `;`
/// or `&&` stays unsafe. Approval never uses this batch exemption.
pub(in crate::agent) fn read_only_inspection_batch(command: &str) -> bool {
    let read_only_line = |line: &str| {
        top_level_segments(line).is_some_and(|segments| {
            segments.iter().all(|segment| {
                pipe_stages(segment)
                    .is_some_and(|stages| stages.iter().all(|stage| read_only_stage(stage)))
            })
        })
    };
    shell::segments(command, |op| op == shell::Operator::Newline).is_some_and(|lines| {
        let mut commands = lines
            .into_iter()
            .filter(|line| !line.trim().is_empty())
            .peekable();
        commands.peek().is_some() && commands.all(read_only_line)
    })
}

/// Effect tracking only: one pipeline stage that reads or filters text and writes no file. Plain
/// inspections, history reads, the common line filters, and `find` whose `-exec` payloads are
/// themselves read-only. Only a trailing literal stderr discard is exempt on Unix.
fn read_only_stage(stage: &str) -> bool {
    // Keep redirects out of the approval grammar. The remaining stage must still parse
    // as a complete inspection, so other redirects, expansions and writes fail closed.
    #[cfg(unix)]
    let stage = stage
        .trim_end()
        .strip_suffix("/dev/null")
        .and_then(|prefix| prefix.trim_end_matches([' ', '\t']).strip_suffix("2>"))
        .and_then(|prefix| prefix.strip_suffix([' ', '\t']))
        .filter(|command| !command.ends_with('\\'))
        .unwrap_or(stage);
    if safe_bash(stage) || history_inspection(stage) {
        return true;
    }
    let Some(words) = shell_words(stage) else {
        return false;
    };
    let args = &words[1..];
    let short_flag =
        |a: &String, c: char| a.starts_with('-') && !a.starts_with("--") && a.contains(c);
    match words[0].as_str() {
        "sort" => !args
            .iter()
            .any(|a| short_flag(a, 'o') || a.starts_with("--output")),
        "cut" | "tr" | "nl" | "rev" | "tac" | "column" => true,
        // Report on files or the filesystem without changing them.
        "df" | "du" | "diff" | "cmp" | "jq" | "realpath" | "readlink" | "basename" | "dirname"
        | "shasum" | "sha256sum" | "md5sum" | "md5" | "whoami" => true,
        "openssl" => openssl_inspection(args),
        // `--pre` runs a program on every searched file.
        "rg" => !args.iter().any(|a| a.starts_with("--pre")),
        // A second operand is uniq's output file.
        "uniq" => args.iter().filter(|a| !a.starts_with('-')).count() <= 1,
        "find" => {
            let mut payloads = Vec::new();
            !args.iter().any(|a| {
                matches!(a.as_str(), "-delete" | "-ok" | "-okdir" | "-fls")
                    || a.starts_with("-fprint")
            }) && collect_argvs(&words, &mut payloads, 0, false)
                && payloads.iter().skip(1).all(|argv| {
                    matches!(
                        argv[0].as_str(),
                        "wc" | "cat" | "head" | "tail" | "stat" | "file" | "grep" | "ls" | "echo"
                    )
                })
        }
        _ => false,
    }
}

/// Effect tracking only: `openssl x509` or `rsa` printing facts about a file. `-noout` is required
/// and every option is listed, so `-out`, `-writerand`, engines and signing stay opaque.
fn openssl_inspection(args: &[String]) -> bool {
    let Some((command, options)) = args.split_first() else {
        return false;
    };
    let flags: &[&str] = match command.as_str() {
        "version" => return options.is_empty(),
        "x509" => &[
            "-noout",
            "-text",
            "-subject",
            "-issuer",
            "-dates",
            "-startdate",
            "-enddate",
            "-fingerprint",
            "-sha1",
            "-sha256",
            "-serial",
            "-modulus",
            "-pubkey",
        ],
        "rsa" => &["-noout", "-text", "-check", "-modulus", "-pubin"],
        _ => return false,
    };
    let mut options = options.iter();
    let mut noout = false;
    while let Some(option) = options.next() {
        match option.as_str() {
            "-in" => {
                if options.next().is_none() {
                    return false;
                }
            }
            flag if flags.contains(&flag) => noout |= flag == "-noout",
            _ => return false,
        }
    }
    noout
}

/// Effect tracking only: `git log`, `show`, `rev-parse`, `ls-files`, `blame`, `shortlog`,
/// `describe`, `status`, `diff`, `grep`, `rev-list`, `cat-file`, `ls-tree` or `merge-base` read
/// history, the index and the work tree without writing the work tree. Options that write a file
/// (`--output`), run an external diff or open a pager on matches are excluded, as are leading
/// `git` options such as `-c`. Approval keeps the exact `safe_bash` forms.
fn history_inspection(command: &str) -> bool {
    let Some(words) = shell_words(command) else {
        return false;
    };
    words[0] == "git"
        && words.get(1).is_some_and(|sub| {
            matches!(
                sub.as_str(),
                "log"
                    | "show"
                    | "rev-parse"
                    | "ls-files"
                    | "blame"
                    | "shortlog"
                    | "describe"
                    | "status"
                    | "diff"
                    | "grep"
                    | "rev-list"
                    | "cat-file"
                    | "ls-tree"
                    | "merge-base"
            )
        })
        && !words[2..].iter().any(|w| {
            w.starts_with("--output")
                || w == "--ext-diff"
                || w.starts_with("--exec")
                || w == "-O"
                || w.starts_with("--open-files-in-pager")
                || (words[1] == "grep" && w.starts_with("-O"))
        })
}

/// Split at unquoted `;`, `&&` and newlines; malformed quoting or escapes fail closed.
pub(in crate::agent) fn top_level_segments(command: &str) -> Option<Vec<&str>> {
    shell::segments(command, |op| {
        matches!(
            op,
            shell::Operator::Semicolon | shell::Operator::And | shell::Operator::Newline
        )
    })
}

/// The program filtering the last pipeline of a command (`… | grep x`), when it is a line
/// filter whose exit status 1 means only "no line matched". Advice only.
pub(in crate::agent) fn final_pipe_filter(command: &str) -> Option<&'static str> {
    let last = *top_level_segments(command)?.last()?;
    let stages = pipe_stages(last)?;
    if stages.len() < 2 {
        return None;
    }
    let first = shell::scan(stages.last()?)?
        .into_iter()
        .find_map(|token| match token.kind {
            shell::Kind::Word { value, .. } => Some(value),
            shell::Kind::Operator(_) => None,
        })?;
    let program = first.rsplit('/').next()?;
    ["grep", "egrep", "fgrep", "rg", "ag"]
        .into_iter()
        .find(|filter| *filter == program)
}

/// Whether a command starts an asynchronous job with a bare `&` (not `&&`, `2>&1` or `&>`).
/// Here-document bodies are data, not commands, so an `&` inside one does not count.
pub(in crate::agent) fn starts_async_job(command: &str) -> bool {
    !matches!(async_jobs(command), AsyncJobs::None)
}

pub(in crate::agent) fn leaves_async_job(command: &str) -> bool {
    matches!(async_jobs(command), AsyncJobs::Outstanding)
}

enum AsyncJobs {
    None,
    Joined,
    Outstanding,
}

/// A bare `wait` joins preceding jobs in its shell only. In particular, a fanout
/// inside `$(... & ...; wait)` cannot join a service started by the parent.
fn async_jobs(command: &str) -> AsyncJobs {
    let command = without_heredoc_bodies(command);
    let Some(tokens) = shell::scan(&command) else {
        return AsyncJobs::None;
    };
    let text = |token: &shell::Token| &command[token.span.clone()];
    let mut parents = Vec::new();
    let mut pending = false;
    let mut started = false;
    for (index, token) in tokens.iter().enumerate() {
        let previous = index.checked_sub(1).map(|i| text(&tokens[i]));
        let next = tokens.get(index + 1).map(text);
        match text(token) {
            "(" => parents.push(std::mem::take(&mut pending)),
            ")" if pending => return AsyncJobs::Outstanding,
            ")" => pending = parents.pop().unwrap_or_default(),
            "&" if index > 0 && !matches!(previous, Some(">" | "<")) && next != Some(">") => {
                pending = true;
                started = true;
            }
            "wait"
                if matches!(previous, Some("&" | ";" | "\n"))
                    && matches!(next, None | Some(";" | "\n" | ")")) =>
            {
                pending = false;
            }
            _ => {}
        }
    }
    if pending || parents.contains(&true) {
        AsyncJobs::Outstanding
    } else if started {
        AsyncJobs::Joined
    } else {
        AsyncJobs::None
    }
}

/// `command` with each here-document body (the lines after a `<<WORD` up to the line holding
/// only `WORD`) removed. A body without its terminator runs to the end, as in the shell.
fn without_heredoc_bodies(command: &str) -> String {
    let mut kept = String::new();
    let mut pending: Vec<String> = Vec::new();
    for line in command.split_inclusive('\n') {
        if let Some(delimiter) = pending.first() {
            let body = line.trim_end_matches(['\n', '\r']);
            if body.trim_start_matches('\t') == delimiter {
                pending.remove(0);
            }
            continue;
        }
        kept.push_str(line);
        let mut rest = line;
        while let Some(at) = rest.find("<<") {
            let after = &rest[at + 2..];
            // `<<<` is a here-string; its operand is on this line.
            if after.starts_with('<') {
                rest = after.trim_start_matches('<');
                continue;
            }
            let word = after
                .trim_start_matches('-')
                .trim_start()
                .split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | ')'))
                .next()
                .unwrap_or_default()
                .replace(['\'', '"', '\\'], "");
            if !word.is_empty() {
                pending.push(word);
            }
            rest = after;
        }
    }
    kept
}

/// True when a bash command may change the workspace without a checkpoint: it is neither one plain
/// inspection, nor a git review batch, nor a batch of plain inspections. Effect tracking only.
pub(in crate::agent) fn opaque_shell_effect(command: &str) -> bool {
    !safe_bash(command) && !safe_review_batch(command) && !read_only_inspection_batch(command)
}

pub fn is_read_only(ext: &Registry, name: &str, args: &Value) -> bool {
    is_read_only_for_shell(ext, name, args, ext.shell_policy())
}

pub(in crate::agent) fn is_read_only_for_shell(
    ext: &Registry,
    name: &str,
    args: &Value,
    shell: ShellPolicy,
) -> bool {
    let (owner, own) = crate::tools::surface::facade::owner_view(name, args);
    let (name, args) = (owner.as_str(), &own);
    match name {
        "experience" => args["action"] != "run",
        "edit_preview" => args["check"] != "type",
        "read" => {
            // `paths` reads every target through the same single-file path, so each one decides.
            let mut targets = Vec::new();
            collect_declared_paths(args, &mut targets);
            !targets.iter().any(|path| {
                crate::tools::integrations::ssh::url::is_ssh_url(path)
                    || crate::tools::integrations::host_uri::is_foreign_target(path)
                    || crate::tools::net::web::is_url(path)
                    || crate::tools::media_read_needs_approval(path)
                    || crate::tools::fs::documents::needs_approval(
                        &serde_json::json!({ "path": path }),
                    )
            })
        }
        "grep"
            if args["path"]
                .as_str()
                .is_some_and(crate::tools::integrations::ssh::url::is_ssh_url) =>
        {
            false
        }
        // A terminal may enable pagers, prompts and interactive actions even for an inspection.
        // Like bg start, it must not inherit the pipe-only safe-command approval exemption.
        "bash" => {
            shell == ShellPolicy::Bash
                && matches!(
                    args.get("pty"),
                    None | Some(Value::Null | Value::Bool(false))
                )
                && args["command"].as_str().is_some_and(safe_bash)
        }
        "task" => !subagents::launches_worker(args),
        "side_request" => true,
        "context_notes" => crate::agent::window::context_notes::readonly(name, args),
        "new_context" => false,
        "checkpoint" | "rewind" => true,
        "ask" | "finish" | "goal" | "tool_search" | "tool_load" => true,
        // Durable working state is private session bookkeeping; planning ops are not read-only.
        "todo" => crate::agent::workflow::todo::state_call(args).is_some(),
        // Each selected command passes the automatic-check gate itself (`run_focused_check`).
        "verify" => true,
        // Project coordination changes only bounded advisory metadata, never workspace authority.
        "peers" => true,
        // Provenance registers `memory` as an extension tool and decides for itself below.
        "memory" if !ext.contains(name) => match args["action"].as_str().unwrap_or("") {
            "recall" | "reflect" => true,
            "retain" => !args["items"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item["scope"] == "global")),
            "learn" => args.get("skill").is_none() && args["scope"] != "global",
            _ => false,
        },
        n if READ_ONLY.contains(&n) => true,
        _ => ext.get(name).is_some_and(|tool| !tool.needs_approval(args)),
    }
}

pub fn needs_approval(ext: &Registry, call: &ToolCall) -> bool {
    needs_approval_for_shell(ext, call, ext.shell_policy())
}

pub(in crate::agent) fn needs_approval_for_shell(
    ext: &Registry,
    call: &ToolCall,
    shell: ShellPolicy,
) -> bool {
    // Todo is private planning state, not an external effect, but is not parallelizable.
    call.name != "todo" && !is_read_only_for_shell(ext, &call.name, &call.arguments, shell)
}

/// Stateful reads (background output cursors, memory, todo) remain serial barriers.
pub fn parallel_read(ext: &Registry, name: &str, args: &Value) -> bool {
    // Read-only shell commands join parallel groups unless they name a stateful or managed form:
    // a retained `session` (cwd and exports), terminal or background job is a serial barrier.
    if name == "bash" {
        let flag_off = |key| matches!(args.get(key), None | Some(Value::Null | Value::Bool(false)));
        return flag_off("background")
            && flag_off("pty")
            && args["session"].is_null()
            && is_read_only(ext, name, args);
    }
    // Explicit user attachments are resolved against the conversation by the serial controller.
    if name == "read" {
        let mut targets = Vec::new();
        collect_declared_paths(args, &mut targets);
        if targets.iter().any(|p| {
            (Path::new(p).is_absolute() || p.starts_with("~/"))
                && crate::llm::images::is_image(Path::new(p))
        }) {
            return false;
        }
    }
    let shared = ext.get(name).map_or_else(
        || matches!(name, "read" | "glob" | "grep" | "ast_search"),
        |tool| {
            tool.concurrency(args) == crate::tools::integrations::ext::Concurrency::Shared
                && !tool.supports_tool_dispatch()
                && !tool.needs_approval(args)
        },
    );
    shared && is_read_only(ext, name, args)
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Allow,
    Ask,
    Deny,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PermissionRule {
    pub effect: Effect,
    pub tool: String,
    #[serde(default)]
    pub command_prefix: Vec<String>,
    /// Glob patterns over project-relative paths (`src/**`, `*.pem`; a pattern without `/` matches
    /// at any depth). Applies to file operations, AST edits, Git, notebooks and LSP targets;
    /// never to `bash`, `grep` or `glob`. Empty means every path.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
}

/// Tools whose target files a path rule can judge.
const PATH_TOOLS: &[&str] = &[
    "read",
    "write",
    "edit",
    "ast_edit",
    "git",
    "notebook",
    "lsp",
    "browser",
    "revert_edit",
];

/// Lexically normalise `input` against `root`: no `.`/`..` components, relative when inside the project.
fn project_relative(root: &Path, input: &str) -> String {
    let joined = if Path::new(input).is_absolute() {
        PathBuf::from(input)
    } else {
        root.join(input)
    };
    let mut clean = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::ParentDir => {
                clean.pop();
            }
            Component::CurDir => {}
            other => clean.push(other),
        }
    }
    clean
        .strip_prefix(root)
        .unwrap_or(&clean)
        .to_string_lossy()
        .into_owned()
}

/// Paths a call targets, or `None` when the tool is not governed by path rules. An empty list means
/// the target could not be determined.
fn call_paths(call: &ToolCall, root: &Path) -> Option<Vec<String>> {
    let mut own = call.clone();
    (own.name, own.arguments) =
        crate::tools::surface::facade::owner_view(&call.name, &call.arguments);
    let call = &own;
    if !PATH_TOOLS.contains(&call.name.as_str()) {
        return None;
    }
    let args = &call.arguments;
    if matches!(call.name.as_str(), "edit" | "write") {
        let paths = if call.name == "write" {
            crate::tools::declared_write_targets(args)
        } else {
            crate::tools::declared_edit_targets(args)
        };
        let Ok(paths) = paths else {
            return Some(Vec::new());
        };
        let mut found = Vec::new();
        for path in paths {
            if !record_target(root, &path, &mut found) {
                return Some(Vec::new());
            }
        }
        found.sort();
        found.dedup();
        return Some(found);
    }
    let mut found: Vec<String> = Vec::new();
    let mut declared = Vec::new();
    collect_declared_paths(args, &mut declared);
    for text in declared {
        // `conflict://PATH` reads PATH itself, so path rules judge the file it names.
        let text = if call.name == "read" {
            text.strip_prefix("conflict://").unwrap_or(text)
        } else {
            text
        };
        let literal = if Path::new(text).is_absolute() {
            PathBuf::from(text)
        } else {
            root.join(text)
        };
        if call.name == "git" && (literal.is_dir() || text.contains(['*', '?', '[', ':'])) {
            // Git pathspecs/directories can expand beyond the declared string. A narrow
            // permission cannot prove their targets; deny conservatively, never grant.
            return Some(Vec::new());
        }
        let target = if call.name == "read" && !literal.is_file() {
            text.split([':', '?']).next().unwrap_or(text)
        } else {
            text
        };
        if !record_target(root, target, &mut found) {
            return Some(Vec::new());
        }
    }
    found.sort();
    found.dedup();
    Some(found)
}
/// Match both the declared name and its physical alias, including a new file below
/// an existing symlinked parent. Literal filenames retain selector precedence.
fn record_target(root: &Path, input: &str, out: &mut Vec<String>) -> bool {
    if input.len() > 4096 {
        return false;
    }
    out.push(project_relative(root, input));
    let joined = if Path::new(input).is_absolute() {
        PathBuf::from(input)
    } else {
        root.join(input)
    };
    if joined.as_os_str().len() > 4096 {
        return false;
    }
    for ancestor in joined.ancestors() {
        if let Ok(mut physical) = fs::canonicalize(ancestor) {
            if let Ok(suffix) = joined.strip_prefix(ancestor) {
                physical.push(suffix);
            }
            let Some(name) = physical.to_str() else {
                return false;
            };
            out.push(project_relative(root, name));
            break;
        }
    }
    true
}

fn collect_declared_paths<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::Array(items) => items
            .iter()
            .for_each(|value| collect_declared_paths(value, out)),
        Value::Object(map) => {
            for (key, value) in map {
                if matches!(
                    key.as_str(),
                    "path" | "file" | "from" | "to" | "dest" | "destination"
                ) {
                    if let Some(path) = value.as_str() {
                        out.push(path);
                    }
                } else if matches!(key.as_str(), "paths" | "files") {
                    out.extend(
                        value
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str),
                    );
                } else if value.is_array() || value.is_object() {
                    collect_declared_paths(value, out);
                }
            }
        }
        _ => {}
    }
}

fn glob_set(patterns: &[String]) -> Result<globset::GlobSet> {
    let mut builder = globset::GlobSetBuilder::new();
    for pattern in patterns {
        let anchored = pattern.trim_start_matches("./");
        let pattern = if anchored.contains('/') {
            anchored.to_owned()
        } else {
            format!("**/{anchored}")
        };
        // macOS volumes are case-insensitive by default: `.ENV` is `.env`.
        builder.add(
            globset::GlobBuilder::new(&pattern)
                .literal_separator(true)
                .case_insensitive(cfg!(target_os = "macos"))
                .build()
                .with_context(|| format!("invalid path pattern {pattern:?}"))?,
        );
    }
    Ok(builder.build()?)
}

impl PermissionRule {
    /// Scope of a saved rule in words, for listing grants: effect, tool, command prefix or path globs.
    pub fn scope(&self) -> String {
        let effect = match self.effect {
            Effect::Allow => "allow",
            Effect::Ask => "ask",
            Effect::Deny => "deny",
        };
        let mut text = format!("{effect} {}", self.tool);
        if !self.command_prefix.is_empty() {
            text += &format!(" `{}`", self.command_prefix.join(" "));
        }
        if !self.paths.is_empty() {
            text += &format!(" on {}", self.paths.join(", "));
        }
        if self.command_prefix.is_empty() && self.paths.is_empty() {
            text += " (every call)";
        }
        text
    }
    pub fn validate(&self) -> Result<()> {
        if let Some(prefix) = self
            .tool
            .strip_prefix("mcp__")
            .and_then(|s| s.strip_suffix('*'))
        {
            ensure!(
                self.effect == Effect::Deny
                    && !prefix.is_empty()
                    && prefix
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
                "MCP prefix rules require deny and a non-empty tool name prefix"
            );
        }
        ensure!(!self.tool.is_empty(), "permission tool must not be empty");
        ensure!(
            self.tool != "bash" || !self.command_prefix.is_empty(),
            "bash permissions require a command prefix"
        );
        ensure!(
            self.tool == "bash" || self.command_prefix.is_empty(),
            "command prefixes apply only to bash"
        );
        ensure!(
            self.paths.is_empty() || PATH_TOOLS.contains(&self.tool.as_str()),
            "path patterns apply only to {}",
            PATH_TOOLS.join(", ")
        );
        ensure!(
            self.paths.len() <= 32
                && self
                    .paths
                    .iter()
                    .all(|p| !p.trim().is_empty() && p.len() <= 256),
            "path patterns must be 1..256 bytes, at most 32"
        );
        glob_set(&self.paths)?;
        Ok(())
    }

    pub(in crate::agent) fn matches(&self, call: &ToolCall, root: &Path) -> bool {
        // A connector restriction follows the allocated tool namespace, including tools
        // discovered after the rule was added. Never generalize an allow or ask rule.
        if self.effect == Effect::Deny
            && self.tool.starts_with("mcp__")
            && let Some(prefix) = self.tool.strip_suffix('*')
            && call.name.starts_with(prefix)
        {
            return true;
        }
        // A consolidated call is judged as the member it reaches: rules saved for the member keep
        // applying, and an allow rule for the successor never widens to its members. Deny rules for
        // the successor still cover every member.
        let owner = crate::tools::surface::facade::owner_view(&call.name, &call.arguments).0;
        let applies = self.tool == owner
            || (self.effect == Effect::Deny
                && (self.tool == call.name
                    || (matches!(self.tool.as_str(), "read" | "memory")
                        && crate::agent::run::public_tools::public_action(
                            &call.name,
                            &call.arguments,
                        )
                        .is_some_and(|(public, _)| self.tool == public))));
        if !applies {
            return false;
        }
        if !self.paths.is_empty() {
            let (Some(targets), Ok(set)) = (call_paths(call, root), glob_set(&self.paths)) else {
                return self.effect == Effect::Deny;
            };
            // An unreadable target is judged conservatively: it matches deny rules, never allow rules.
            if targets.is_empty() {
                return self.effect == Effect::Deny;
            }
            // A call touching several files is allowed only if every file is covered, denied/asked if any is.
            return match self.effect {
                Effect::Deny | Effect::Ask => targets.iter().any(|t| set.is_match(t)),
                Effect::Allow => targets.iter().all(|t| set.is_match(t)),
            };
        }
        if call.name != "bash" {
            return true;
        }
        if self.command_prefix.is_empty() {
            return false;
        }
        let command = call.arguments["command"].as_str().unwrap_or_default();
        let (argvs, complete) = shell_argvs(command);
        match self.effect {
            // Deny/Ask: any executed argv, or any part that cannot be parsed, is a match.
            Effect::Deny | Effect::Ask => {
                !complete || argvs.iter().any(|a| a.starts_with(&self.command_prefix))
            }
            // Allow: only when every executed argv is covered and nothing is hidden.
            Effect::Allow => {
                complete
                    && !argvs.is_empty()
                    && argvs.iter().all(|a| a.starts_with(&self.command_prefix))
                    // A reusable prefix never covers a destructive form of the same program.
                    && !destructive_bash(command)
            }
        }
    }
}
/// The permission state a native mutation is authorized against.
pub(crate) struct MutationPolicy<'a> {
    pub(crate) rules: &'a [PermissionRule],
    pub(crate) root: &'a Path,
    pub(crate) extra_roots: &'a [PathBuf],
    pub(crate) read_only: bool,
}

/// Project-relative paths targeted by `call` for path-scoped policy evaluation.
pub(crate) fn call_project_paths(call: &ToolCall, root: &Path) -> Vec<String> {
    call_paths(call, root).unwrap_or_default()
}

/// Returns the first `Effect::Ask` rule scope matching `call`, if any.
pub(crate) fn asked_by_rule(
    rules: &[PermissionRule],
    call: &ToolCall,
    root: &Path,
) -> Option<String> {
    rules
        .iter()
        .find(|r| r.effect == Effect::Ask && r.matches(call, root))
        .map(PermissionRule::scope)
}

/// Checks computed native mutation paths against `[contract]` deny rules.
pub(crate) fn authorize_contract_mutation_paths(
    contract: &crate::config::types::RepoContractConfig,
    paths: &[PathBuf],
    root: &Path,
) -> std::result::Result<(), String> {
    if !contract.is_active() || paths.is_empty() {
        return Ok(());
    }
    let targets: Vec<String> = paths
        .iter()
        .map(|path| project_relative(root, &path.to_string_lossy()))
        .collect();
    if let Some((crate::config::types::ContractApproval::Deny, rules)) =
        crate::agent::safety::contract::effective_approval(contract, &targets)
    {
        return Err(format!(
            "native mutation denied by repo contract rule(s): {}",
            rules.join(", ")
        ));
    }
    Ok(())
}

/// One-shot mandatory human approval prompt for repo contract `ask` rules (applies even in `auto`/`yolo`).
pub(crate) fn authorize_mandatory_ask(
    approval: Approval,
    call: &ToolCall,
    summary: &str,
    reason: &str,
    ui: &mut dyn Ui,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<bool, Denial> {
    if cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire)) {
        explain(ui, call, PolicyReason::Cancelled);
        return Err(Denial::User);
    }
    if approval == Approval::Readonly {
        explain(ui, call, PolicyReason::ReadOnly);
        return Err(Denial::ReadOnly);
    }
    explain(ui, call, PolicyReason::PromptRequired);
    let prompt = format!("{summary}\n{reason} This approval is one-shot and not reusable.");
    let mut grant = approval_grant(call, ShellPolicy::Opaque);
    grant.preview.project = None;
    let decision = ui.approve_call_with_preview(
        &call.id,
        &crate::tools::surface::facade::owner_view(&call.name, &call.arguments).0,
        &prompt,
        &grant.preview,
        cancel,
    );
    if cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire)) {
        explain(ui, call, PolicyReason::Cancelled);
        return Err(Denial::User);
    }
    explain(
        ui,
        call,
        if decision == Decision::Deny {
            PolicyReason::OperatorDeny
        } else {
            PolicyReason::OperatorAllow
        },
    );
    if decision == Decision::Deny {
        Err(Denial::User)
    } else {
        Ok(false)
    }
}

/// Checks native targets after the server has computed them but before any effects.
/// The original operation was already approved; this gate cannot widen its grant.
pub(crate) fn authorize_mutation_paths(
    policy: MutationPolicy<'_>,
    original: &ToolCall,
    requested_name: &str,
    paths: &[PathBuf],
    unbounded_effects: bool,
) -> std::result::Result<(), String> {
    let MutationPolicy {
        rules,
        root,
        extra_roots,
        read_only,
    } = policy;
    if requested_name != original.name {
        return Err("native mutation authority does not match the executing tool".into());
    }
    if read_only {
        return Err("native mutation denied by read-only execution policy".into());
    }
    let relevant = |rule: &PermissionRule| {
        rule.tool == requested_name || crate::tools::surface::families::is_file_edit(&rule.tool)
    };
    if unbounded_effects {
        if rules
            .iter()
            .any(|rule| relevant(rule) && (!rule.paths.is_empty() || rule.effect == Effect::Deny))
        {
            return Err(
                "unbounded native effects cannot honor the active path permission policy".into(),
            );
        }
        return Ok(());
    }
    if paths.is_empty()
        || paths.iter().any(|path| {
            !path.is_absolute()
                || !(path.starts_with(root)
                    || extra_roots.iter().any(|extra| path.starts_with(extra)))
                || path
                    .components()
                    .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
        })
    {
        return Err("native mutation must declare canonical workspace targets".into());
    }
    let targets: Vec<String> = paths
        .iter()
        .map(|path| project_relative(root, &path.to_string_lossy()))
        .collect();
    for rule in rules
        .iter()
        .filter(|rule| relevant(rule) && rule.effect == Effect::Deny)
    {
        if rule.paths.is_empty() {
            return Err(format!(
                "native mutation denied by {} permission",
                rule.tool
            ));
        }
        let set = glob_set(&rule.paths)
            .map_err(|error| format!("invalid native path permission: {error:#}"))?;
        if targets.iter().any(|target| set.is_match(target)) {
            return Err(format!(
                "native mutation target denied by {} path permission",
                rule.tool
            ));
        }
    }
    let scoped_grant = rules.iter().any(|rule| {
        rule.tool == requested_name
            && rule.effect == Effect::Allow
            && !rule.paths.is_empty()
            && rule.matches(original, root)
    });
    if scoped_grant {
        let covered = rules
            .iter()
            .filter(|rule| rule.tool == requested_name && rule.effect == Effect::Allow)
            .any(|rule| {
                rule.paths.is_empty()
                    || glob_set(&rule.paths)
                        .is_ok_and(|set| targets.iter().all(|target| set.is_match(target)))
            });
        if !covered {
            return Err("computed native mutation targets exceed the approved path grant".into());
        }
    }
    Ok(())
}

/// Source bytes read to prepare an approved `edit`/`write`. This is read-deny policy over the
/// computed targets only: it grants no mutation, ignores read-only mutation policy, and is
/// reachable only from the owner that is already executing the guarded edit.
pub(crate) fn authorize_source_read_paths(
    rules: &[PermissionRule],
    root: &Path,
    extra_roots: &[PathBuf],
    original: &ToolCall,
    requested_name: &str,
    paths: &[PathBuf],
    unbounded_effects: bool,
) -> std::result::Result<(), String> {
    if requested_name != "read" || !matches!(original.name.as_str(), "edit" | "write") {
        return Err("native source read authority does not match the executing tool".into());
    }
    // Same containment as `authorize_mutation_paths`: the primary root or an explicitly added root.
    if unbounded_effects
        || paths.is_empty()
        || paths.iter().any(|path| {
            !path.is_absolute()
                || !(path.starts_with(root)
                    || extra_roots.iter().any(|extra| path.starts_with(extra)))
                || path
                    .components()
                    .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
        })
    {
        return Err("native source read must declare canonical workspace targets".into());
    }
    for path in paths {
        let call = ToolCall {
            id: String::new(),
            name: "read".into(),
            arguments: serde_json::json!({"path": path.to_string_lossy()}),
            malformed_arguments: false,
        };
        if denied_by_rule(rules, &call, root) {
            return Err("native source read denied by read permission".into());
        }
    }
    Ok(())
}

pub(crate) fn authorize_managed_memory_paths(
    rules: &[PermissionRule],
    layout: &crate::config::paths::Layout,
    read_only: bool,
    original: &ToolCall,
    paths: &[PathBuf],
) -> std::result::Result<(), String> {
    let root = crate::storage::memory_backend::managed_root(layout);
    let directory = crate::storage::memory_backend::managed_directory(layout);
    if !paths
        .iter()
        .all(|path| path == &root || path.starts_with(&directory))
    {
        return Err(
            "managed memory mutation must stay in the owning project's private namespace".into(),
        );
    }
    authorize_mutation_paths(
        MutationPolicy {
            rules,
            root: &root,
            extra_roots: &[],
            read_only,
        },
        original,
        &original.name,
        paths,
        false,
    )
}

#[derive(Default, Serialize, Deserialize)]
struct Permissions {
    #[serde(default)]
    rules: Vec<PermissionRule>,
}

pub fn load(path: &Path) -> Result<Vec<PermissionRule>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).context("reading project permissions"),
    };
    let permissions: Permissions = toml::from_str(&text).context("parsing project permissions")?;
    for rule in &permissions.rules {
        rule.validate()?;
    }
    Ok(permissions.rules)
}

pub fn save(path: &Path, rules: &[PermissionRule]) -> Result<()> {
    for rule in rules {
        rule.validate()?;
    }
    let parent = path.parent().context("permissions path has no parent")?;
    fs::create_dir_all(parent)?;
    let text = toml::to_string(&Permissions {
        rules: rules.to_vec(),
    })?;
    crate::platform::atomic::write_synced_entry(path, text.as_bytes())?;
    Ok(())
}

/// Read-modify-write of the saved rules under an exclusive advisory lock on `<file>.lock`, so
/// concurrent Dial sessions cannot lose each other's edits. Readers take no lock: `save` replaces
/// the file atomically, so `load` always sees a complete file.
pub fn update(path: &Path, edit: impl FnOnce(&mut Vec<PermissionRule>)) -> Result<()> {
    try_update(path, |rules| {
        edit(rules);
        true
    })
    .map(|_| ())
}

/// As `update`, but the edit can decline under the lock without replacing the file.
pub(crate) fn try_update(
    path: &Path,
    edit: impl FnOnce(&mut Vec<PermissionRule>) -> bool,
) -> Result<bool> {
    let parent = path.parent().context("permissions path has no parent")?;
    fs::create_dir_all(parent)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_extension("toml.lock"))
        .context("opening project permissions lock")?;
    lock.lock().context("locking project permissions")?;
    let mut rules = load(path)?;
    if !edit(&mut rules) {
        return Ok(false);
    }
    save(path, &rules)?;
    Ok(true)
}

/// Observational provenance, never an authorization token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyReason {
    DenyRule,
    ReadOnly,
    PlanMode,
    Cancelled,
    AutomaticMode,
    AllowRule,
    WorkspaceWrite,
    SafeCall,
    GeneratedCheck,
    PromptRequired,
    OperatorAllow,
    OperatorDeny,
    HookVeto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyExplanation {
    pub reason: PolicyReason,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_scope: Option<String>,
}

impl std::fmt::Display for PolicyExplanation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self.reason {
            PolicyReason::DenyRule => "denied by an explicit permission rule",
            PolicyReason::ReadOnly => "denied by read-only mode",
            PolicyReason::PlanMode => "denied by plan mode",
            PolicyReason::Cancelled => "denied because the request was cancelled",
            PolicyReason::AutomaticMode => "allowed by automatic approval mode",
            PolicyReason::AllowRule => "allowed by a saved permission rule",
            PolicyReason::WorkspaceWrite => "allowed by workspace-write policy",
            PolicyReason::SafeCall => "allowed without approval by safe-call policy",
            PolicyReason::GeneratedCheck => "allowed as a harness-generated verification check",
            PolicyReason::PromptRequired => "operator approval required",
            PolicyReason::OperatorAllow => "allowed by the operator response",
            PolicyReason::OperatorDeny => "denied by the operator response",
            PolicyReason::HookVeto => "denied by a pre-tool hook",
        };
        write!(f, "Policy: {text}")?;
        if let Some(scope) = &self.rule_scope {
            write!(f, " ({scope})")?;
        }
        Ok(())
    }
}

pub(crate) fn explain(ui: &mut dyn Ui, call: &ToolCall, reason: PolicyReason) {
    ui.policy_explanation(
        &call.id,
        &call.name,
        &PolicyExplanation {
            reason,
            rule_scope: None,
        },
    );
}

pub(crate) fn explain_rule(
    ui: &mut dyn Ui,
    call: &ToolCall,
    root: &Path,
    rules: &[PermissionRule],
    effect: Effect,
) {
    let rule_scope = rules
        .iter()
        .find(|r| r.effect == effect && r.matches(call, root))
        .map(PermissionRule::scope);
    let reason = if effect == Effect::Deny {
        PolicyReason::DenyRule
    } else {
        PolicyReason::AllowRule
    };
    ui.policy_explanation(
        &call.id,
        &call.name,
        &PolicyExplanation { reason, rule_scope },
    );
}
#[derive(Debug)]
pub enum Denial {
    ReadOnly,
    User,
    Rule,
}

impl std::fmt::Display for Denial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for Denial {}

impl Denial {
    /// Model-facing text for the tool result. Never shown as a user notice: the user sees the
    /// policy explanation (or made the decision themselves).
    pub fn message(&self) -> &'static str {
        match self {
            Self::ReadOnly => {
                "denied: read-only mode; this tool changes things. Tell the user what you would do instead."
            }
            Self::User => {
                "denied by the user. Do not retry the same action; ask what they would prefer."
            }
            Self::Rule => {
                "denied by a permission rule; deny rules override allow rules and approval mode."
            }
        }
    }

    /// [`message`](Self::message), naming plan mode when that is what made the session read-only.
    pub fn message_in(&self, plan_mode: bool) -> &'static str {
        match self {
            Self::ReadOnly if plan_mode => {
                "denied: plan mode is read-only until the user approves a plan; this tool changes things. Keep investigating, then submit the plan with exit_plan."
            }
            _ => self.message(),
        }
    }
}

/// One compact line per call for a multi-call approval: the tool, its target and a size
/// summary, never the raw arguments (a whole file's contents would bury the list).
pub fn batch_call_line(call: &ToolCall) -> String {
    let args = &call.arguments;
    let text = |key: &str| args[key].as_str().unwrap_or("");
    let line = match call.name.as_str() {
        "write" if args["files"].is_array() => {
            let paths = crate::tools::declared_write_targets(args).unwrap_or_default();
            format!("write {} files · {}", paths.len(), paths.join(", "))
        }
        "write" if args["source"].is_object() => {
            format!("write {} · exact artifact source", text("path"))
        }
        "write" => {
            let content = text("content");
            format!(
                "write {} · {} lines, {}",
                text("path"),
                content.lines().count(),
                human_bytes(content.len() as u64)
            )
        }
        "edit" => {
            let input = text("input");
            let mut paths: Vec<&str> = input
                .lines()
                .filter_map(|line| line.trim().strip_prefix('[')?.strip_suffix(']'))
                .map(|header| header.split('#').next().unwrap_or(header))
                .collect();
            paths.dedup();
            let target = if paths.is_empty() {
                text("path").to_owned()
            } else {
                paths.join(", ")
            };
            let rows = input.lines().filter(|line| line.starts_with('+')).count();
            format!("edit {target} · {rows} new lines")
        }
        _ if !text("path").is_empty() => format!("{} {}", call.name, text("path")),
        _ => {
            let described = crate::agent::describe(call);
            let mut chars = described.chars();
            let mut shown: String = chars.by_ref().take(160).collect();
            if chars.next().is_some() {
                shown.push('…');
            }
            format!("{} {shown}", call.name)
        }
    };
    crate::storage::redact::redact_text(&line)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// Non-Bash scripts are opaque to argv rules. Like an unparsed Bash command, they
// never satisfy an allow, and conservatively match restrictions for this tool.
fn matching_shell_rule<'a>(
    rules: &'a [PermissionRule],
    call: &ToolCall,
    root: &Path,
    shell: ShellPolicy,
    effect: Effect,
) -> Option<&'a PermissionRule> {
    rules.iter().find(|rule| {
        rule.effect == effect
            && if call.name == "bash" && shell == ShellPolicy::Opaque {
                rule.tool == "bash" && effect != Effect::Allow
            } else {
                rule.matches(call, root)
            }
    })
}

fn explain_matching_rule(ui: &mut dyn Ui, call: &ToolCall, rule: &PermissionRule) {
    ui.policy_explanation(
        &call.id,
        &call.name,
        &PolicyExplanation {
            reason: PolicyReason::DenyRule,
            rule_scope: Some(rule.scope()),
        },
    );
}

/// A `monitor` start, called directly or through its successor (`bg` action `watch`).
fn starts_watch(call: &ToolCall) -> bool {
    let (owner, own) = crate::tools::surface::facade::owner_view(&call.name, &call.arguments);
    owner == "monitor" && own["action"] == "start"
}

pub fn denied_by_rule(rules: &[PermissionRule], call: &ToolCall, root: &Path) -> bool {
    rules
        .iter()
        .any(|r| r.effect == Effect::Deny && r.matches(call, root))
}

/// A preview is an internal read, never a permission grant. Skip it when editing
/// would need a prompt or any source/destination alias has a current read denial.
pub(crate) fn edit_preview_allowed(
    approval: Approval,
    rules: &[PermissionRule],
    root: &Path,
    call: &ToolCall,
    paths: &[PathBuf],
) -> bool {
    if paths.is_empty()
        || denied_by_rule(rules, call, root)
        || approval == Approval::Readonly
        || (approval == Approval::Ask
            && !rules
                .iter()
                .any(|rule| rule.effect == Effect::Allow && rule.matches(call, root)))
    {
        return false;
    }
    let mut read = ToolCall {
        id: String::new(),
        name: "read".into(),
        arguments: serde_json::json!({"path":""}),
        malformed_arguments: false,
    };
    for path in paths {
        let Some(path) = path.to_str() else {
            return false;
        };
        read.arguments["path"] = Value::String(path.into());
        if denied_by_rule(rules, &read, root) {
            return false;
        }
    }
    true
}

/// Shell commands the `write` tier still asks about: anything that destroys data outside the
/// edit it was asked for, rewrites history, escalates privileges, runs downloaded code or changes
/// system-wide installed software. The sandbox already confines writes to the project; this is the
/// second line.
pub fn destructive_bash(command: &str) -> bool {
    // Fetched bytes reaching a shell or interpreter run code nobody reviewed, whatever else the command does.
    if download_to_interpreter(command) {
        return true;
    }
    let (argvs, complete) = shell_argvs(command);
    if !complete || argvs.is_empty() {
        return true;
    }
    argvs.iter().any(|argv| {
        let program = argv[0].rsplit('/').next().unwrap_or(&argv[0]);
        let args = &argv[1..];
        let has_flag = |letters: &[char]| {
            args.iter().any(|a| {
                a.starts_with('-')
                    && !a.starts_with("--")
                    && a[1..].chars().any(|c| letters.contains(&c))
            })
        };
        match program {
            "sudo" | "su" | "doas" | "dd" | "shutdown" | "reboot" | "halt" | "mkfs" | "fdisk"
            | "diskutil" | "launchctl" | "systemctl" | "crontab" | "truncate" | "shred" => true,
            "rm" => {
                has_flag(&['r', 'R', 'f'])
                    || args.iter().any(|a| a == "--recursive" || a == "--force")
            }
            "chmod" | "chown" | "chgrp" => has_flag(&['R']),
            "kill" | "killall" | "pkill" => true,
            // System package managers: anything but read-only queries changes installed software.
            "brew" | "port" | "apt" | "apt-get" | "dnf" | "yum" | "zypper" | "apk" | "snap"
            | "mas" => args.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "install"
                        | "reinstall"
                        | "upgrade"
                        | "update"
                        | "uninstall"
                        | "remove"
                        | "rm"
                        | "purge"
                        | "autoremove"
                        | "tap"
                        | "untap"
                        | "link"
                        | "unlink"
                        | "cleanup"
                        | "selfupdate"
                )
            }),
            "pacman" => args.iter().any(|a| {
                a.starts_with('-')
                    && !a.starts_with("--")
                    && a[1..].starts_with(['S', 'R', 'U'])
                    && !a[1..].contains(['s', 'i', 'l', 'p'])
            }),
            // Global installs land outside the project; local ones are ordinary project work.
            "npm" | "pnpm" | "yarn" | "bun" => args
                .iter()
                .any(|a| a == "-g" || a == "--global" || a == "global"),
            "cargo" | "gem" | "pipx" | "go" => args
                .first()
                .is_some_and(|a| matches!(a.as_str(), "install" | "uninstall" | "upgrade")),
            "git" => {
                args.iter().any(|a| {
                    matches!(
                        a.as_str(),
                        "push"
                            | "reset"
                            | "clean"
                            | "rebase"
                            | "filter-branch"
                            | "gc"
                            | "prune"
                            | "reflog"
                    ) || a == "--hard"
                        || a == "--force"
                        || a == "-f"
                        || a == "-D"
                        || a == "--delete"
                }) || args
                    .windows(2)
                    .any(|w| w[0] == "checkout" && (w[1] == "--" || w[1] == "."))
            }
            // `-exec` payloads were exposed as their own argvs by `shell_argvs` and are judged there.
            "find" => args.iter().any(|a| a == "-delete"),
            "curl" | "wget" => args
                .iter()
                .any(|a| a == "-o" || a == "-O" || a.starts_with("--output")),
            _ => false,
        }
    }) || argvs
        .iter()
        .any(|argv| CODE_RUNNERS.contains(&argv[0].as_str()) && argv.iter().any(|a| a == "-c"))
}

/// What the `write` tier runs without a prompt: the workspace editing tools, delegation, and
/// shell commands that are not [`destructive_bash`]. Extension tools that declared they need
/// approval (network, browser, MCP) are outside the workspace and still ask.
fn workspace_write(call: &ToolCall, shell: ShellPolicy) -> bool {
    match call.name.as_str() {
        "write" | "edit" | "ast_edit" | "revert_edit" | "task" | "todo" | "finish" => true,
        "bash" => {
            shell == ShellPolicy::Bash
                && call.arguments["command"]
                    .as_str()
                    .is_some_and(|command| !destructive_bash(command))
        }
        _ => false,
    }
}

/// Policy-derived descriptions shown before consent. Text is masked for display only;
/// this metadata is never accepted back as authority to create a permission rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalPreview {
    pub once: String,
    pub session: Option<String>,
    pub project: Option<String>,
    pub unavailable_reason: Option<String>,
    /// Whether `/undo` can take this call back, stated before consent.
    pub undo: String,
}

impl ApprovalPreview {
    /// Keep the text fallback for clients that do not render structured scopes.
    pub fn format_summary(&self, summary: &str) -> String {
        let mut summary = format!("{summary}\nOnce: {}", self.once);
        if !self.undo.is_empty() {
            summary.push_str(&format!("\nUndo: {}", self.undo));
        }
        if let Some(scope) = &self.session {
            summary.push_str(&format!("\nSession: {scope}"));
        }
        if let Some(scope) = &self.project {
            summary.push_str(&format!("\nProject: {scope}"));
        }
        if let Some(reason) = &self.unavailable_reason {
            summary.push_str(&format!("\nReusable approval unavailable: {reason}"));
        }
        summary
    }
}

/// What `/undo` covers for this call. Checkpoints hold file edits made through the editing tools;
/// this function cannot see `shell.undo_snapshot`, so shell coverage is stated conditionally. The
/// command's risk is stated once, by [`bash_prompt_reason`], not repeated here.
fn undo_coverage(call: &ToolCall) -> String {
    let (tool, args) = crate::tools::surface::facade::owner_view(&call.name, &call.arguments);
    match tool.as_str() {
        name if crate::tools::surface::families::changes_named_files(name, &args) => {
            "Checkpointed: /undo restores the previous file contents.".into()
        }
        "bash" => "/undo restores shell changes only when shell.undo_snapshot is on, and never outside the project.".into(),
        _ => "No checkpoint: /undo does not revert anything this call changes.".into(),
    }
}

/// Whether the classifier could read every program in `command`. Pipes, `;`, `&&`, redirection and
/// `$` expansion are not parsed; such commands ask rather than guess, which is not the same as
/// being destructive.
fn bash_parsed(command: &str) -> bool {
    let (argvs, complete) = shell_argvs(command);
    complete && !argvs.is_empty() && !download_to_interpreter(command)
}

/// The one sentence an approval prompt gives for why a shell command asks.
fn bash_prompt_reason(command: &str, approval: Approval) -> &'static str {
    if !bash_parsed(command) {
        "Compound command (pipes, `;`, `&&`, redirection or `$` expansion): these always ask."
    } else if destructive_bash(command) {
        "Destructive or privileged command."
    } else if approval == Approval::Write {
        "Not auto-approved in this mode."
    } else {
        "Ask first: every shell command that is not a read-only inspection asks."
    }
}

struct ApprovalGrant {
    rule: Option<PermissionRule>,
    preview: ApprovalPreview,
}

/// Derive the proposed matcher once, then use that same rule after consent.
fn approval_grant(call: &ToolCall, shell: ShellPolicy) -> ApprovalGrant {
    let candidate = (|| -> Result<PermissionRule, &'static str> {
        if matches!(
            call.name.as_str(),
            "request_directory" | "request_sensitive_directory"
        ) {
            return Err(
                "Directory access changes require one-time approval for the exact requested scope.",
            );
        }
        let command_prefix = if call.name == "bash" {
            if shell == ShellPolicy::Opaque {
                return Err(
                    "The configured shell can run non-Bash syntax; only one-time approval is available.",
                );
            }
            let command = call.arguments["command"]
                .as_str()
                .ok_or("No reusable matcher is available for this command shape.")?;
            if destructive_bash(command) {
                return Err(if bash_parsed(command) {
                    "Destructive or privileged commands ask every time."
                } else {
                    "Compound commands, expansions and redirections ask every time."
                });
            }
            let words = shell_words(command).ok_or(
                "Compound commands, expansions and redirections cannot create reusable permissions.",
            )?;
            if words.first().is_none_or(|word| is_assignment(word))
                || words.get(1).is_some_and(|word| word.starts_with('-'))
            {
                return Err(
                    "Assignments and flag-first commands cannot create reusable permissions.",
                );
            }
            let (argvs, complete) = shell_argvs(command);
            let [argv] = argvs.as_slice() else {
                return Err("Wrappers and compound commands cannot create reusable permissions.");
            };
            if !complete
                || CODE_RUNNERS.contains(&argv[0].as_str())
                || WRAPPERS.contains(&argv[0].as_str())
                || argv.get(1).is_some_and(|word| word.starts_with('-'))
            {
                return Err(
                    "Code runners, wrappers and unsupported command shapes require one-time approval.",
                );
            }
            argv.iter().take(2).cloned().collect()
        } else {
            Vec::new()
        };
        Ok(PermissionRule {
            effect: Effect::Allow,
            // A consolidated call's grant names the member it reached, never the whole successor.
            tool: crate::tools::surface::facade::owner_view(&call.name, &call.arguments).0,
            command_prefix,
            paths: Vec::new(),
        })
    })();
    let (rule, matcher, unavailable_reason) = match candidate {
        Ok(rule) => {
            let matcher = if rule.command_prefix.is_empty() {
                format!("Every {} call, with any arguments and paths.", rule.tool)
            } else {
                format!(
                    "{} normalized argv starts with {:?}; remaining arguments may vary. Destructive forms remain excluded.",
                    rule.tool, rule.command_prefix
                )
            };
            let matcher = crate::storage::redact::redact_text(&matcher).into_owned();
            (Some(rule), Some(matcher), None)
        }
        Err(reason) => (None, None, Some(reason.to_owned())),
    };
    ApprovalGrant {
        rule,
        preview: ApprovalPreview {
            once: "Only this exact tool call, once; no reusable permission is created.".into(),
            session: matcher.as_ref().map(|text| format!("{text} Lifetime: rest of this session only; not saved.")),
            project: matcher.map(|text| format!("{text} Lifetime: saved for this project, including future sessions, until revoked.")),
            unavailable_reason,
            undo: undo_coverage(call),
        },
    }
}

/// `Ok(true)` when the user chose "Always allow in this project" and the caller should save the rules.
pub fn authorize(
    approval: Approval,
    rules: &mut Vec<PermissionRule>,
    scope: (&Path, ShellPolicy),
    call: &ToolCall,
    summary: &str,
    ui: &mut dyn Ui,
) -> Result<bool, Denial> {
    authorize_inner(approval, rules, scope, call, summary, ui, (None, true))
}

pub(crate) fn authorize_with_cancel(
    approval: Approval,
    rules: &mut Vec<PermissionRule>,
    scope: (&Path, ShellPolicy),
    call: &ToolCall,
    summary: &str,
    ui: &mut dyn Ui,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<bool, Denial> {
    authorize_inner(
        approval,
        rules,
        scope,
        call,
        summary,
        ui,
        (Some(cancel), true),
    )
}
/// Recheck policy using a finite exact-call choice instead of asking again. This never
/// creates a permission rule; callers must consume the matching call identity once.
pub(in crate::agent) fn authorize_once(
    approval: Approval,
    rules: &mut Vec<PermissionRule>,
    scope: (&Path, ShellPolicy),
    call: &ToolCall,
    ui: &mut dyn Ui,
    cancel: &std::sync::atomic::AtomicBool,
    allowed: bool,
) -> Result<bool, Denial> {
    if !allowed {
        explain(ui, call, PolicyReason::OperatorDeny);
        return Err(Denial::User);
    }
    // Batch grants are prepared only for native edits; never inherit a prepared allow
    // for an opaque shell, even if another caller made such a ticket.
    if call.name == "bash" && scope.1 == ShellPolicy::Opaque {
        return authorize_with_cancel(
            approval,
            rules,
            scope,
            call,
            &crate::agent::describe(call),
            ui,
            cancel,
        );
    }
    struct Once<'a>(&'a mut dyn Ui);
    impl Ui for Once<'_> {
        fn approve_call(
            &mut self,
            _: &str,
            _: &str,
            _: &str,
            _: Option<&std::sync::atomic::AtomicBool>,
        ) -> Decision {
            Decision::Allow
        }
        fn policy_explanation(&mut self, id: &str, tool: &str, explanation: &PolicyExplanation) {
            self.0.policy_explanation(id, tool, explanation);
        }
        fn notice(&mut self, message: &str) {
            self.0.notice(message);
        }
    }
    authorize_with_cancel(
        approval,
        rules,
        scope,
        call,
        &crate::agent::describe(call),
        &mut Once(ui),
        cancel,
    )
}

/// A harness-run verification command: its check name and the exact shell text.
pub(in crate::agent) struct AutomaticCheck<'a> {
    pub name: &'a str,
    pub command: &'a str,
    /// Configured commands follow normal shell policy. Generated checks have a separate trust
    /// boundary only for known Bash-compatible backends.
    pub configured: bool,
}

/// Gate for harness-run verification, which no model request approves. Explicit deny rules always hold.
/// A configured command takes the same path as an agent shell command: Readonly refuses it, Ask prompts unless a
/// grant covers it, and Write can auto-approve commands it knows how to classify. Generated checks
/// can skip prompts only for a Bash-compatible backend; Readonly still refuses them. `Ok(true)` means a project-wide grant should be saved.
pub(in crate::agent) fn authorize_automatic_check(
    approval: Approval,
    rules: &mut Vec<PermissionRule>,
    scope: (&Path, ShellPolicy),
    check: &AutomaticCheck<'_>,
    ui: &mut dyn Ui,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<bool, Denial> {
    let call = ToolCall {
        id: format!("focused-check:{}", check.name),
        name: "bash".into(),
        arguments: serde_json::json!({ "command": check.command }),
        malformed_arguments: false,
    };
    let (root, shell) = scope;
    if !check.configured && shell == ShellPolicy::Bash {
        if denied_by_rule(rules, &call, root) {
            explain_rule(ui, &call, root, rules, Effect::Deny);
            return Err(Denial::Rule);
        }
        return if approval == Approval::Readonly {
            explain(ui, &call, PolicyReason::ReadOnly);
            Err(Denial::ReadOnly)
        } else {
            explain(ui, &call, PolicyReason::GeneratedCheck);
            Ok(false)
        };
    }
    let summary = format!("Verification {} runs: {}", check.name, check.command);
    authorize_inner(approval, rules, scope, &call, &summary, ui, (cancel, true))
}

/// Structured outcome of a check that did not run. `Blocked` is what verification's classifier reads as
/// `CheckStatus::PermissionDenied`, so a denial never reads as a failing test.
pub(in crate::agent) fn denied_check_output(
    name: &str,
    denial: &Denial,
) -> crate::runtime::tool_output::ToolOutput {
    crate::runtime::tool_output::ToolOutput::err(format!(
        "automatic check {name} not run: {}",
        denial.message()
    ))
    .with_status(crate::tools::ToolStatus::Blocked)
}

fn authorize_inner(
    approval: Approval,
    rules: &mut Vec<PermissionRule>,
    scope: (&Path, ShellPolicy),
    call: &ToolCall,
    summary: &str,
    ui: &mut dyn Ui,
    (cancel, can_persist): (Option<&std::sync::atomic::AtomicBool>, bool),
) -> Result<bool, Denial> {
    if cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire)) {
        explain(ui, call, PolicyReason::Cancelled);
        return Err(Denial::User);
    }
    let (root, shell) = scope;
    if let Some(rule) = matching_shell_rule(rules, call, root, shell, Effect::Deny) {
        explain_matching_rule(ui, call, rule);
        return Err(Denial::Rule);
    }
    if let Some(rule) = matching_shell_rule(rules, call, root, shell, Effect::Ask) {
        let scope = rule.scope();
        return authorize_mandatory_ask(
            approval,
            call,
            summary,
            &format!("Permission rule `{scope}` requires interactive approval."),
            ui,
            cancel,
        );
    }
    // Only Full auto arms a watch without either consent or a saved monitor rule.
    let watch = starts_watch(call);
    let approval = match approval {
        Approval::Yolo | Approval::Write if watch => Approval::Ask,
        mode => mode,
    };
    match approval {
        Approval::Readonly => {
            explain(ui, call, PolicyReason::ReadOnly);
            Err(Denial::ReadOnly)
        }
        Approval::Auto | Approval::Yolo => {
            explain(ui, call, PolicyReason::AutomaticMode);
            Ok(false)
        }
        Approval::Ask | Approval::Write
            if matching_shell_rule(rules, call, root, shell, Effect::Allow).is_some() =>
        {
            explain_rule(ui, call, root, rules, Effect::Allow);
            Ok(false)
        }
        Approval::Write if workspace_write(call, shell) => {
            explain(ui, call, PolicyReason::WorkspaceWrite);
            Ok(false)
        }
        Approval::Ask | Approval::Write => {
            let summary = match call.arguments["command"].as_str() {
                _ if watch => format!(
                    "{summary}\nMatching output or job failures may wake Dial within the current task and existing permissions. GitHub watches poll the specified repository and commit until stopped or expired. No process control or GitHub writes are granted."
                ),
                _ if call.name == "bash" && shell == ShellPolicy::Opaque => {
                    format!(
                        "{summary}\nThe configured shell can run non-Bash syntax; the Bash classifier cannot assess this call."
                    )
                }
                Some(command) if call.name == "bash" => {
                    format!("{summary}\n{}", bash_prompt_reason(command, approval))
                }
                _ => summary.to_owned(),
            };
            explain(ui, call, PolicyReason::PromptRequired);
            // The prompt itself says approval is required; the summary stays the action alone.
            let mut grant = approval_grant(call, shell);
            if !can_persist {
                grant.preview.project = None;
            }
            let decision = ui.approve_call_with_preview(
                &call.id,
                &crate::tools::surface::facade::owner_view(&call.name, &call.arguments).0,
                &summary,
                &grant.preview,
                cancel,
            );
            if cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire)) {
                explain(ui, call, PolicyReason::Cancelled);
                return Err(Denial::User);
            }
            explain(
                ui,
                call,
                if decision == Decision::Deny {
                    PolicyReason::OperatorDeny
                } else {
                    PolicyReason::OperatorAllow
                },
            );
            match decision {
                Decision::Allow => Ok(false),
                Decision::AllowAlways | Decision::AllowProject => {
                    let persist = can_persist && decision == Decision::AllowProject;
                    let Some(rule) = grant.rule else {
                        ui.notice("Not saved as a reusable rule: this call supports one-time approval only.");
                        return Ok(false);
                    };
                    ui.notice(&crate::storage::redact::redact_text(&format!(
                        "Reusable permission: {}",
                        rule.scope()
                    )));
                    rules.push(rule);
                    Ok(persist)
                }
                Decision::Deny => Err(Denial::User),
            }
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod ast_registration_tests;
#[cfg(test)]
mod parallel_bash_tests;

#[cfg(test)]
mod risk_tests;

#[cfg(test)]
mod preview_tests;
