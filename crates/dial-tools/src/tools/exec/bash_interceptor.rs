//! Bash intent interceptor: points shell commands that duplicate a dedicated tool at that tool.
//!
//! In the default `hint` mode the command runs and its result gains one line naming the tool.
//! A command that is nothing but the duplicate (optionally trimmed by `head`/`tail`) gets a hint
//! naming that tool; a compound command whose every segment is a lookup that `read`/`grep`/`glob`
//! covers gets one line suggesting parallel calls instead. Mixed batches pass untouched. `block`
//! mode refuses any command with a matching segment instead. When every part of a lookup
//! translates, [`direct_calls_hint`] replaces either line with the exact calls to send.
//! [`ci_poll_hint`] separately steers repeated `gh run` status checks toward one blocking wait.
//!
//! Rules are written as JavaScript `RegExp` patterns. Dial uses `fancy-regex` (lookaround
//! support, backtracking like JS). Rule patterns are JS syntax, so [`translate_pattern`]
//! rewrites the JS-only semantics that differ in Rust syntax: ASCII `\w`/`\d`, the JS
//! `\s` set, `.` excluding `\r`/`\u{2028}`/`\u{2029}`, and the `m`/`s`/`y` flags.
use crate::config::tools::bash_interceptor::BashInterceptorConfig;
use crate::config::tools::bash_interceptor::InterceptMode;
use crate::config::tools::bash_interceptor::Rule;
use crate::config::tools::bash_interceptor::default_rules;

mod direct_calls;
pub(crate) use direct_calls::{Printed, Source, Span, printed};

use std::sync::LazyLock;

use fancy_regex::Regex;

/// The interceptor's decision for one command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Do not run the command; the text is the tool error.
    Block(String),
    /// Run the command and append this line to its output.
    Hint(String),
}

/// Advisory only: a successful final printer can hide the status of an earlier command.
/// The ordinary process receipt retains the actual exit code; printed FAIL is never a verdict.
pub fn exit_masking_hint(command: &str) -> Option<&'static str> {
    if !command.contains("||") {
        return None;
    }
    let segments = extract_flat_shell_command_segments(command);
    let printer = |text: &str| matches!(text.split_whitespace().next(), Some("echo" | "printf"));
    (segments.len() > 1 && segments.last().is_some_and(|segment| printer(&segment.text))
        && segments.iter().any(|segment| !printer(&segment.text))
        && captured_status_probe(command, &segments).is_none())
        .then_some("[check warning] A trailing echo/printf after || can turn an earlier failure into exit 0. Acceptance checks must preserve a failing status; printed OK/FAIL is not a process verdict. Minimize the check helper before changing a previously passing artifact.")
}

/// The command whose status is tested, not the surrounding setup or display text.
pub fn asserted_status_probe(command: &str) -> Option<String> {
    let segments = extract_flat_shell_command_segments(command);
    captured_status_probe(command, &segments).map(str::to_owned)
}

/// Under `set -e`, a standalone failed `test` exits before the printer runs. Only
/// recognize a straight-line script with a single fallback that saves `$?`.
fn captured_status_probe<'a>(command: &str, segments: &'a [FlatSegment]) -> Option<&'a str> {
    let [setup, prefix @ .., init, probe, capture, assertion, printer] = segments else {
        return None;
    };
    if !matches!(
        setup.text.as_str(),
        "set -e" | "set -eu" | "set -eo pipefail" | "set -euo pipefail"
    ) || !matches!(
        printer.text.split_whitespace().next(),
        Some("echo" | "printf")
    ) || prefix.iter().any(|segment| {
        let program = segment
            .text
            .split_whitespace()
            .find(|word| !word.contains('='));
        !matches!(
            program,
            Some("cd" | "export" | "python" | "python3" | "node" | "ruby" | "perl")
        )
    }) || matches!(
        probe.text.split_whitespace().next(),
        Some("set" | "eval" | "source" | "." | "exit" | "exec")
    ) {
        return None;
    }
    // The flat scanner drops separators. Rule out pipelines, backgrounding and
    // other conditionals, including `test ... || echo ...`.
    let (before, after) = command.split_once("||")?;
    if before.contains(['|', '&'])
        || after.contains(['|', '&'])
        || !before.trim_end().ends_with(&probe.text)
        || !after.trim_start().starts_with(&capture.text)
    {
        return None;
    }
    let name = capture.text.strip_suffix("=$?")?;
    let words: Vec<_> = assertion.text.split_whitespace().take(5).collect();
    let ["test", value, "=" | "-eq", expected] = words.as_slice() else {
        return None;
    };
    let variable = value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(value);
    (init.text.strip_suffix("=0") == Some(name)
        && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && variable.strip_prefix('$') == Some(name)
        && expected.parse::<u8>().is_ok())
    .then_some(probe.text.as_str())
}

/// Decides what happens to `command` when a dedicated tool in `available_tools` covers it;
/// `None` runs it unchanged.
///
/// `block` checks the trimmed command, each flat segment not fed by a pipe, and that segment
/// without leading `NAME=value` assignments. `hint` checks only a command that is a single
/// duplicate: one segment, optionally after a leading `cd DIR` and before `| head`/`| tail`
/// stages; or a batch of two or more lookups that `read`/`grep`/`glob` all cover (see
/// [`check_in`]). Rules run in order; the first match wins.
pub fn check(
    config: &BashInterceptorConfig,
    available_tools: &[&str],
    command: &str,
) -> Option<Verdict> {
    check_in(config, available_tools, command, &|_| true)
}

/// Workspace-scoped file tools: they refuse paths outside the workspace roots.
const WORKSPACE_FILE_TOOLS: &[&str] = &["read", "grep", "glob"];
/// Read-only tools eligible for compound `lookup_batch` hints.
const BATCH_LOOKUP_TOOLS: &[&str] = &["read", "grep", "glob", "git"];
/// [`check`] where `in_workspace` reports whether an absolute path lies in the workspace. A hint
/// toward `read`/`grep`/`glob` is withheld when the command names an absolute path outside it:
/// following the hint would only be refused and cost a further round trip.
pub fn check_in(
    config: &BashInterceptorConfig,
    available_tools: &[&str],
    command: &str,
    in_workspace: &dyn Fn(&str) -> bool,
) -> Option<Verdict> {
    check_in_with_loadable(config, available_tools, &[], command, in_workspace)
}

/// Number of offered `read`/`grep`/`glob` hints allowed in `Hint` mode before further pure
/// lookup duplicates are blocked.
pub(super) const LOOKUP_HINT_ESCALATION_THRESHOLD: usize = 2;

/// Result of checking a bash command with optional `Hint` → `Block` escalation for repeated
/// pure workspace lookups (`read`/`grep`/`glob`) when those tools are already offered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct EscalationCheck {
    pub verdict: Option<Verdict>,
    pub is_offered_lookup: bool,
}

/// [`check_in_with_loadable`] with session-level escalation: after
/// [`LOOKUP_HINT_ESCALATION_THRESHOLD`] offered `read`/`grep`/`glob` lookup hints in `Hint` mode,
/// further pure lookup duplicates are blocked instead of re-hinted.
pub(super) fn check_with_escalation(
    config: &BashInterceptorConfig,
    available_tools: &[&str],
    loadable_tools: &[&str],
    command: &str,
    in_workspace: &dyn Fn(&str) -> bool,
    prior_lookup_hints: usize,
) -> EscalationCheck {
    if !config.enabled {
        return EscalationCheck {
            verdict: None,
            is_offered_lookup: false,
        };
    }
    let custom: Vec<Compiled>;
    let rules: &[Compiled] = match &config.patterns {
        None => DEFAULT_COMPILED.as_slice(),
        Some(patterns) => {
            custom = compile_rules(patterns);
            &custom
        }
    };
    if config.mode == InterceptMode::Hint
        && let Some(batch) = lookup_batch(rules, available_tools, loadable_tools, command)
    {
        if batch.uses_workspace_file_tool
            && absolute_operands(command).any(|path| !in_workspace(path))
        {
            return EscalationCheck {
                verdict: None,
                is_offered_lookup: false,
            };
        }
        let is_offered_lookup =
            batch.uses_workspace_file_tool && !batch.uses_git && batch.loadable.is_empty();
        let message = batch.message();
        let verdict = if is_offered_lookup && prior_lookup_hints >= LOOKUP_HINT_ESCALATION_THRESHOLD
        {
            let plain = message.strip_prefix("[hint] ").unwrap_or(&message);
            Verdict::Block(format!(
                "Blocked after repeated hints: {plain}\n\nOriginal command: {command}"
            ))
        } else {
            Verdict::Hint(message)
        };
        return EscalationCheck {
            verdict: Some(verdict),
            is_offered_lookup,
        };
    }
    let candidates = match config.mode {
        InterceptMode::Block => interception_candidates(command),
        InterceptMode::Hint => hint_candidates(command),
    };
    if candidates.is_empty() {
        return EscalationCheck {
            verdict: None,
            is_offered_lookup: false,
        };
    }
    for compiled in rules {
        let offered = available_tools.contains(&compiled.tool.as_str());
        let loadable = !offered
            && config.mode == InterceptMode::Hint
            && loadable_tools.contains(&compiled.tool.as_str());
        if !offered && !loadable {
            continue;
        }
        for candidate in &candidates {
            if compiled.matches(candidate) {
                if config.mode == InterceptMode::Hint
                    && needs_workspace_path(compiled)
                    && absolute_operands(command).any(|path| !in_workspace(path))
                {
                    return EscalationCheck {
                        verdict: None,
                        is_offered_lookup: false,
                    };
                }
                let is_offered_lookup = offered
                    && config.mode == InterceptMode::Hint
                    && WORKSPACE_FILE_TOOLS.contains(&compiled.tool.as_str());
                let verdict = match config.mode {
                    InterceptMode::Block => Verdict::Block(format!(
                        "Blocked: {}\n\nOriginal command: {command}",
                        compiled.message
                    )),
                    InterceptMode::Hint if loadable => Verdict::Hint(format!(
                        "[hint] Use `tools` action=load with names:[\"{}\"] to load the eligible capability for the next request. {}",
                        compiled.tool, compiled.message
                    )),
                    InterceptMode::Hint
                        if is_offered_lookup
                            && prior_lookup_hints >= LOOKUP_HINT_ESCALATION_THRESHOLD =>
                    {
                        Verdict::Block(format!(
                            "Blocked after repeated hints: {}\n\nOriginal command: {command}",
                            compiled.message
                        ))
                    }
                    InterceptMode::Hint => Verdict::Hint(format!("[hint] {}", compiled.message)),
                };
                return EscalationCheck {
                    verdict: Some(verdict),
                    is_offered_lookup,
                };
            }
        }
    }
    EscalationCheck {
        verdict: None,
        is_offered_lookup: false,
    }
}

/// [`check_in`] that also knows which tools are loadable via `tool_search`.
///
/// In `Hint` mode, when a command matches a rule whose tool is not yet offered but is loadable,
/// returns a hint pointing at `tool_search` to load it for the next round. `Block` mode never
/// blocks for an unloaded tool.
pub fn check_in_with_loadable(
    config: &BashInterceptorConfig,
    available_tools: &[&str],
    loadable_tools: &[&str],
    command: &str,
    in_workspace: &dyn Fn(&str) -> bool,
) -> Option<Verdict> {
    check_with_escalation(
        config,
        available_tools,
        loadable_tools,
        command,
        in_workspace,
        0,
    )
    .verdict
}

/// The exact `read`/`search` calls that replace a lookup command, for the built-in rules in hint
/// mode. Unlike [`check_in`], it sees through stages that only shorten the display (`| head`,
/// `| cut -c`). `None` when any part has no faithful equivalent; see [`direct_calls`].
pub(super) fn direct_calls_hint(
    config: &BashInterceptorConfig,
    offered: &[&str],
    command: &str,
    locate: direct_calls::Locate<'_>,
) -> Option<String> {
    if !config.enabled || config.mode != InterceptMode::Hint || config.patterns.is_some() {
        return None;
    }
    direct_calls::hint(offered, command, locate)
}

/// The hint for a batch of lookups; `read` takes several paths and parallel calls cover the rest.
const LOOKUP_BATCH_HINT: &str = "[hint] Use `read` action=file, `search` action=text and `search` action=paths for these lookups; send them as parallel tool calls in one response (`read` action=file takes paths for several files).";

struct BatchMatch {
    uses_workspace_file_tool: bool,
    uses_git: bool,
    loadable: Vec<String>,
}

impl BatchMatch {
    fn message(&self) -> String {
        if !self.uses_git && self.loadable.is_empty() {
            return LOOKUP_BATCH_HINT.to_owned();
        }
        let mut msg = "[hint] Every command here is covered by dedicated tools (`read` action=file, `search` action=text, `search` action=paths, `git`); send them as parallel tool calls in one response.".to_owned();
        if !self.loadable.is_empty() {
            let names = self
                .loadable
                .iter()
                .map(|t| format!("\"{t}\""))
                .collect::<Vec<_>>()
                .join(", ");
            msg.push_str(&format!(
                " Load eligible capabilities with `tools` action=load names:[{names}]."
            ));
        }
        msg
    }
}

/// Hint-mode batch: a compound command of two or more lookups, each covered by an offered or
/// loadable lookup tool (`read`/`grep`/`glob`/`git`). A leading `cd DIR` and bare `echo`/`printf`
/// separator lines do not count. Any piped stage, writing segment or uncovered segment makes the
/// batch mixed: no hint.
fn lookup_batch(
    rules: &[Compiled],
    available_tools: &[&str],
    loadable_tools: &[&str],
    command: &str,
) -> Option<BatchMatch> {
    let mut segments = extract_flat_shell_command_segments(command);
    if segments.len() > 1 && !segments[1].piped_stdin && is_cd(&segments[0].text) {
        segments.remove(0);
    }
    segments.retain(|segment| !is_printing_line(&segment.text));
    if segments.len() <= 1 {
        return None;
    }
    let mut uses_workspace_file_tool = false;
    let mut uses_git = false;
    let mut loadable = Vec::new();
    for segment in &segments {
        if segment.piped_stdin {
            return None;
        }
        let (tool, is_loadable, needs_ws) =
            covered_lookup(rules, available_tools, loadable_tools, &segment.text)?;
        if needs_ws {
            uses_workspace_file_tool = true;
        }
        if tool == "git" {
            uses_git = true;
        }
        if is_loadable && !loadable.iter().any(|t| t == tool) {
            loadable.push(tool.to_owned());
        }
    }
    Some(BatchMatch {
        uses_workspace_file_tool,
        uses_git,
        loadable,
    })
}

/// `echo`/`printf` of literal text with no redirection or expansion: it runs nothing.
fn is_printing_line(segment: &str) -> bool {
    matches!(segment.split_whitespace().next(), Some("echo" | "printf"))
        && !segment.contains(['>', '<', '$', '`'])
}

fn needs_workspace_path(rule: &Compiled) -> bool {
    WORKSPACE_FILE_TOOLS.contains(&rule.tool.as_str())
        && !rule.message.contains("sys://")
        && !rule.message.contains("http(s)://")
}

/// First offered or loadable lookup rule matching `segment` (`read`/`grep`/`glob`/`git`), provided
/// the segment does not write (`>`, ignoring `2>&1`).
fn covered_lookup<'a>(
    rules: &'a [Compiled],
    available_tools: &[&str],
    loadable_tools: &[&str],
    segment: &str,
) -> Option<(&'a str, bool, bool)> {
    if segment.replace(" 2>&1", "").contains('>') {
        return None;
    }
    let stripped = without_leading_environment_assignments(segment);
    for candidate in std::iter::once(segment).chain(stripped.as_deref()) {
        if let Some(rule) = rules.iter().find(|rule| {
            (available_tools.contains(&rule.tool.as_str())
                || loadable_tools.contains(&rule.tool.as_str()))
                && rule.matches(candidate)
        }) {
            let tool = rule.tool.as_str();
            if BATCH_LOOKUP_TOOLS.contains(&tool) {
                let is_loadable = !available_tools.contains(&tool);
                return Some((tool, is_loadable, needs_workspace_path(rule)));
            }
            return None;
        }
    }
    None
}

/// Words of `command` that are absolute paths, with surrounding quotes removed.
fn absolute_operands(command: &str) -> impl Iterator<Item = &str> {
    command
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')'))
        .map(|word| word.trim_matches(['\'', '"']))
        .filter(|word| word.starts_with('/') && word.len() > 1)
}

/// Stages that reduce their input; a `head`/`tail` after one selects a result (top-N), not a trim.
const REDUCERS: &[&str] = &[
    "sort", "uniq", "wc", "awk", "sed", "cut", "tr", "xargs", "jq",
];

/// One line for a command whose last pipe stage is `| head` / `| tail` over a plain command:
/// `bash` already bounds long output (keeping its start and end), so the trim only hides lines
/// that the model then reruns the command to see, which for builds and linters repeats the
/// full run. Pipelines with a reducing stage (`sort | uniq -c | head`) select and are left alone.
pub fn trim_hint(config: &BashInterceptorConfig, command: &str) -> Option<String> {
    if !config.enabled {
        return None;
    }
    let segments = extract_flat_shell_command_segments(command);
    let trims = segments.iter().enumerate().any(|(index, stage)| {
        let ends_pipeline = segments.get(index + 1).is_none_or(|next| !next.piped_stdin);
        if !(stage.piped_stdin && is_trim(&stage.text) && ends_pipeline) {
            return false;
        }
        // `head -1` / `tail -n 3` pick a line or two (a version, a result row); the hint only
        // pays off when a real block of output is cut.
        if trim_count(&stage.text) <= SELECTION_LINES {
            return false;
        }
        let start = segments[..index]
            .iter()
            .rposition(|s| !s.piped_stdin)
            .unwrap_or(0);
        !segments[start..index].iter().any(|upstream| {
            upstream
                .text
                .split_whitespace()
                .next()
                .is_some_and(|word| REDUCERS.contains(&word))
        })
    });
    trims.then(|| {
        "[hint] bash already keeps the start and end of long output; this `| head`/`| tail` only hides lines. For future foreground inspections, use `output: {head: N}` or `output: {tail: N}` to focus the view without changing the command's status.".to_owned()
    })
}

/// A failed batch containing a simple wildcard `ls` may be an optional lookup, not a reason
/// to retry the batch. Do not attribute the exit to a specific segment or infer zero matches.
pub(super) fn failed_path_lookup_hint(
    config: &BashInterceptorConfig,
    offered: &[&str],
    command: &str,
) -> Option<&'static str> {
    if !config.enabled || !offered.contains(&"glob") {
        return None;
    }
    let segments = extract_flat_shell_command_segments(command);
    segments.iter().any(|segment| {
        let mut words = segment.text.split_whitespace();
        let (Some("ls"), Some(pattern)) = (words.next(), words.next()) else {
            return false;
        };
        !segment.piped_stdin
            && !pattern.starts_with(['-', '/'])
            && pattern.contains(['*', '?'])
            && pattern.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-*?".contains(&b))
            && matches!(words.next(), None | Some("2>/dev/null"))
            && words.next().is_none()
    }).then_some("[hint] If the wildcard `ls` was only checking for optional files, use `search.paths` with `pattern` and the intended directory as `path`. No matches is a normal search result. The shell exit status above is unchanged.")
}

/// One line for a command that only prints text the model wrote itself: comment-only lines,
/// `echo`/`printf` of literal text, or a `cat <<EOF` heredoc to stdout. Such a call runs no
/// program and changes nothing, yet costs a round trip and re-sends the notes with every later
/// request. Expansion, redirection, pipes and command separators make it real shell work.
pub fn notes_hint(config: &BashInterceptorConfig, command: &str) -> Option<String> {
    if !config.enabled {
        return None;
    }
    let lines: Vec<&str> = command
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let first = lines.first()?;
    let literal = |text: &str| !text.contains(['$', '`', '>', '<', '|', ';', '&', '(', ')']);
    let printed = |line: &str| {
        line.starts_with('#')
            || ["echo", "printf"].iter().any(|word| {
                line.strip_prefix(word)
                    .is_some_and(|rest| (rest.is_empty() || rest.starts_with(' ')) && literal(rest))
            })
    };
    let heredoc = first
        .strip_prefix("cat <<")
        .map(|rest| rest.trim().trim_matches(['\'', '"']))
        .filter(|tag| !tag.is_empty() && tag.chars().all(|c| c.is_alphanumeric() || c == '_'))
        .is_some_and(|tag| lines.len() > 2 && lines.last() == Some(&tag));
    (heredoc || lines.iter().all(|line| printed(line))).then(|| {
        "[hint] This command only printed text you wrote; it ran no program and changed nothing. Keep reasoning in your reply, not in tool calls.".to_owned()
    })
}

/// The command at the head of each flat pipeline in `command`, with whether a later stage of that
/// pipeline filters its output (`| tail`, `| grep`, ...). A filtered run keeps only what the
/// filter let through, so it cannot stand in for the command's full output. `2>&1` is dropped
/// from the head so `make lint` and `make lint 2>&1 | tail` name the same command. Empty when
/// the syntax cannot be scanned flatly (substitution, heredocs, grouping).
pub fn pipeline_heads(command: &str) -> Vec<(String, bool)> {
    let segments = extract_flat_shell_command_segments(command);
    let mut heads: Vec<(String, bool)> = Vec::new();
    for segment in &segments {
        if segment.piped_stdin {
            if let Some(last) = heads.last_mut() {
                last.1 = true;
            }
        } else {
            let text = segment.text.replace(" 2>&1", "");
            heads.push((text.trim().to_owned(), false));
        }
    }
    heads
}

/// The only command of `command` when it is a single flat pipeline stage, without leading
/// `NAME=value` assignments or `2>&1`. `None` for compound commands (`a && b`, `a; b`), pipelines
/// (the stage's output is not the command's), and syntax the flat scanner declines.
pub fn sole_command(command: &str) -> Option<String> {
    let mut heads = pipeline_heads(command);
    let (head, filtered) = heads.pop().filter(|_| heads.is_empty())?;
    if filtered {
        return None;
    }
    Some(without_leading_environment_assignments(&head).unwrap_or(head))
}

/// `gh` commands that read a workflow run's or a PR's check status.
static CI_STATUS_COMMAND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bgh\s+(?:run\s+(?:view|list)|pr\s+checks)\b").expect("valid CI status regex")
});
/// A shell loop that sleeps between status checks.
static SLEEP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bsleep\s+\d").expect("valid sleep regex"));
/// Statuses GitHub reports for a run or check that has not finished.
static UNFINISHED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:in_progress|queued|pending|waiting|requested)\b")
        .expect("valid unfinished-status regex")
});

/// One line steering a CI status poll toward a single blocking wait: a `gh run view|list` or
/// `gh pr checks` whose output still shows an unfinished run, or one that sleeps before or
/// between checks without already using `gh run watch`. Each repeated poll costs a full model
/// request; a wait costs one.
pub fn ci_poll_hint(
    config: &BashInterceptorConfig,
    available_tools: &[&str],
    command: &str,
    output: &str,
) -> Option<String> {
    if !config.enabled
        || !CI_STATUS_COMMAND.is_match(command).unwrap_or(false)
        || command.contains("--log")
    {
        return None;
    }
    let sleeps = SLEEP.is_match(command).unwrap_or(false) && !command.contains("gh run watch");
    if !sleeps && !UNFINISHED.is_match(output).unwrap_or(false) {
        return None;
    }
    // `gh run watch` output stays visible: a watch redirected to /dev/null exits 1 with nothing to
    // diagnose. The `--log-failed` fallback puts the failed jobs' logs in the same result.
    const SHELL_WATCH: &str = "`gh run watch <id> --exit-status || gh run view <id> --log-failed`";
    Some(if available_tools.contains(&"github") {
        "[hint] Use `git` with action=github and operation=run_watch to follow CI instead of polling `gh run`. Dial can surface failed jobs while siblings are still running; the managed job keeps collecting the final result.".to_owned()
    } else if available_tools.contains(&"monitor") {
        format!(
            "[hint] To wait for CI, use `jobs` action=watch with github_repo and head_sha (no job or name): it reports each failed job as it fails. Or run {SHELL_WATCH} once; `jobs` action=wait blocks on it. Do not poll `gh run`."
        )
    } else if available_tools.contains(&"bg") {
        format!(
            "[hint] To wait for CI, run {SHELL_WATCH} once: it moves to the background, you are notified when it ends with the failed logs, and `jobs` action=wait blocks on it. Do not poll `gh run`."
        )
    } else {
        format!("[hint] To wait for CI, run {SHELL_WATCH} once instead of polling `gh run`.")
    })
}

struct Compiled {
    tool: String,
    message: String,
    regex: Regex,
}

impl Compiled {
    fn matches(&self, candidate: &str) -> bool {
        // A runtime failure (fancy-regex backtrack limit) cannot be evaluated; treat it as a
        // match so pathological input is not silently allowed past a rule.
        self.regex.is_match(candidate).unwrap_or(true)
    }
}

/// Compiles rules, skipping invalid patterns or flags.
fn compile_rules(rules: &[Rule]) -> Vec<Compiled> {
    rules
        .iter()
        .filter_map(|rule| {
            Some(Compiled {
                tool: rule.tool.clone(),
                message: rule.message.clone(),
                regex: compile_rule(rule)?,
            })
        })
        .collect()
}

static DEFAULT_COMPILED: LazyLock<Vec<Compiled>> =
    LazyLock::new(|| compile_rules(&default_rules()));

/// Compiles one rule with JS `RegExp` flag semantics. `None` for invalid flags or patterns.
fn compile_rule(rule: &Rule) -> Option<Regex> {
    let flags = rule.flags.as_deref().unwrap_or("");
    let mut seen = String::new();
    for flag in flags.chars() {
        if !"dgimsuvy".contains(flag) || seen.contains(flag) {
            return None;
        }
        seen.push(flag);
    }
    if seen.contains('u') && seen.contains('v') {
        return None;
    }
    let has = |flag: char| seen.contains(flag);
    let mut body = translate_pattern(&rule.pattern, has('s'), has('m'))?;
    if has('y') {
        // `test` with lastIndex reset to 0 matches only at the start of the input.
        body = format!(r"\A(?:{body})");
    }
    let mut prefix = String::new();
    if has('i') {
        prefix.push_str("(?i)");
    }
    if has('s') {
        prefix.push_str("(?s)");
    }
    Regex::new(&format!("{prefix}{body}")).ok()
}

/// JS `\s` set (ECMAScript WhiteSpace + LineTerminator), as a bracket-class body.
const SPACE_SET: &str = r"\t\n\x0B\x0C\r \x{a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}\x{feff}";
/// JS `\w` set (ASCII only without the `u` flag).
const WORD_SET: &str = "0-9A-Za-z_";
const DIGIT_SET: &str = "0-9";
/// LineTerminator characters: `.` excludes these, and `^`/`$` match next to them with `m`.
const LINE_TERMINATORS: &str = r"\n\r\x{2028}\x{2029}";
/// Characters that carry meaning in Rust/fancy-regex syntax; other escaped punctuation is a
/// literal in both dialects and is emitted bare.
const RUST_META: &str = r"\.+*?()|[]{}^$#&-~";

fn shorthand(escape: char) -> Option<(&'static str, bool)> {
    Some(match escape {
        's' => (SPACE_SET, false),
        'S' => (SPACE_SET, true),
        'w' => (WORD_SET, false),
        'W' => (WORD_SET, true),
        'd' => (DIGIT_SET, false),
        'D' => (DIGIT_SET, true),
        _ => return None,
    })
}

/// Rewrites a JS (non-`u`) pattern into fancy-regex syntax with JS semantics. `None` when the
/// pattern is malformed in a way JS would reject (trailing backslash, unterminated class).
fn translate_pattern(pattern: &str, dot_all: bool, multiline: bool) -> Option<String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::with_capacity(pattern.len() * 2);
    let mut in_class = false;
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        i += 1;
        if ch == '\\' {
            let escape = *chars.get(i)?;
            i += 1;
            if let Some((set, negated)) = shorthand(escape) {
                // Positive sets inline into an enclosing class; everything else is a nested class.
                if in_class && !negated {
                    out.push_str(set);
                } else {
                    out.push('[');
                    if negated {
                        out.push('^');
                    }
                    out.push_str(set);
                    out.push(']');
                }
            } else if escape == 'b' && in_class {
                out.push_str(r"\x08");
            } else if !in_class && (escape == 'b' || escape == 'B') {
                let w = format!("[{WORD_SET}]");
                if escape == 'b' {
                    out.push_str(&format!("(?:(?<={w})(?!{w})|(?<!{w})(?={w}))"));
                } else {
                    out.push_str(&format!("(?:(?<={w})(?={w})|(?<!{w})(?!{w}))"));
                }
            } else if matches!(escape, 'n' | 'r' | 't' | 'v' | 'f' | 'x' | 'u')
                || escape.is_ascii_digit()
            {
                out.push('\\');
                out.push(escape);
            } else if escape.is_ascii_alphabetic() {
                // JS identity escape (e.g. `\p` is a plain `p` without `u`); fancy rejects these.
                out.push(escape);
            } else if RUST_META.contains(escape) {
                out.push('\\');
                out.push(escape);
            } else {
                out.push(escape);
            }
            continue;
        }
        if in_class {
            match ch {
                ']' => {
                    in_class = false;
                    out.push(']');
                }
                '[' | '&' | '~' => {
                    out.push('\\');
                    out.push(ch);
                }
                _ => out.push(ch),
            }
            continue;
        }
        match ch {
            '[' => {
                in_class = true;
                out.push('[');
            }
            '.' if dot_all => out.push('.'),
            '.' => out.push_str(&format!("[^{LINE_TERMINATORS}]")),
            '^' if multiline => out.push_str(&format!("(?:^|(?<=[{LINE_TERMINATORS}]))")),
            '$' if multiline => out.push_str(&format!("(?:$|(?=[{LINE_TERMINATORS}]))")),
            _ => out.push(ch),
        }
    }
    if in_class {
        return None;
    }
    Some(out)
}

/// The command and each segment that does not read piped stdin, checked against the rules.
fn interception_candidates(command: &str) -> Vec<String> {
    let mut candidates = vec![command.trim().to_owned()];
    for segment in extract_flat_shell_command_segments(command) {
        // A segment reading piped stdin cannot be replaced by a path-based tool; only standalone
        // and first-stage commands are candidates.
        if segment.piped_stdin {
            continue;
        }
        candidates.push(segment.text.clone());
        if let Some(without) = without_leading_environment_assignments(&segment.text)
            && !without.is_empty()
        {
            candidates.push(without);
        }
    }
    candidates
}

/// Candidates for `hint` mode: empty unless the command is one duplicate. A leading `cd DIR`
/// segment and bare `echo`/`printf` separator lines are skipped, and trailing display-trim stages
/// (`| head`, `| tail`, `| cut -c`) are allowed, since the dedicated tools take a directory and
/// limit their own output. Anything else (a second command, a pipe into another program, syntax
/// the flat scanner declines) is deliberate shell work.
fn hint_candidates(command: &str) -> Vec<String> {
    let mut segments = extract_flat_shell_command_segments(command);
    if segments.len() > 1 && !segments[1].piped_stdin && is_cd(&segments[0].text) {
        segments.remove(0);
    }
    if !command.contains("&&") && !command.contains("||") {
        segments.retain(|segment| segment.piped_stdin || !is_printing_line(&segment.text));
    }
    let Some((head, rest)) = segments.split_first() else {
        return Vec::new();
    };
    if head.piped_stdin
        || !rest
            .iter()
            .all(|stage| stage.piped_stdin && is_display_trim(&stage.text))
    {
        return Vec::new();
    }
    let mut candidates = vec![head.text.clone()];
    if let Some(without) = without_leading_environment_assignments(&head.text) {
        candidates.push(without);
    }
    if rest.is_empty() {
        // Background syntax (`cmd &`) is consumed by the segment split; keep the whole command.
        candidates.push(command.trim().to_owned());
    }
    candidates
}

fn is_cd(segment: &str) -> bool {
    segment == "cd" || segment.starts_with("cd ") || segment.starts_with("cd\t")
}

/// `head`/`tail` stages that only trim output (not `tail -f`).
fn is_trim(stage: &str) -> bool {
    let mut words = stage.split_whitespace();
    matches!(words.next(), Some("head" | "tail"))
        && words.all(|word| !matches!(word, "-f" | "-F" | "--follow"))
}

/// Display-only pipe trims (`head`, `tail`, `cut -c`/`--characters`) that dedicated lookup tools
/// already bound.
fn is_display_trim(stage: &str) -> bool {
    if is_trim(stage) {
        return true;
    }
    let mut words = stage.split_whitespace();
    if words.next() != Some("cut") {
        return false;
    }
    words.any(|word| word.starts_with("-c") || word.starts_with("--characters"))
}

/// A trim keeping at most this many lines selects a value rather than hiding output.
const SELECTION_LINES: usize = 5;

/// Lines kept by a `head`/`tail` stage (`-n N`, `-nN`, `-N`, `--lines=N`; default 10). Byte
/// counts (`-c`) and unparsable forms count as unbounded so they keep the hint.
fn trim_count(stage: &str) -> usize {
    let words: Vec<&str> = stage.split_whitespace().skip(1).collect();
    let number = |text: &str| text.trim_start_matches('+').parse::<usize>().ok();
    for (index, word) in words.iter().enumerate() {
        let count = if *word == "-n" || *word == "--lines" {
            words.get(index + 1).and_then(|next| number(next))
        } else if let Some(rest) = word.strip_prefix("--lines=") {
            number(rest)
        } else if word.starts_with("-c") || word.starts_with("--bytes") {
            return usize::MAX;
        } else if let Some(rest) = word.strip_prefix("-n") {
            number(rest)
        } else if let Some(rest) = word.strip_prefix('-') {
            number(rest)
        } else {
            None
        };
        if let Some(count) = count {
            return count;
        }
    }
    10
}

/// One flat command segment with whether its stdin is fed by a preceding `|` / `|&`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FlatSegment {
    pub(super) text: String,
    piped_stdin: bool,
}

/// Pushes the trimmed `chars[start..end]` as a segment when non-empty. Returns whether pushed.
fn push_segment(
    segments: &mut Vec<FlatSegment>,
    chars: &[char],
    start: usize,
    end: usize,
    piped: bool,
) -> bool {
    if start >= end {
        return false;
    }
    let text: String = chars[start..end].iter().collect();
    let text = text.trim();
    if text.is_empty() {
        return false;
    }
    segments.push(FlatSegment {
        text: text.to_owned(),
        piped_stdin: piped,
    });
    true
}

/// Splits a conservative flat command on `\n`, `;`,
/// `|`, `|&`, `&`, `&&`, `||`, honouring quotes, escapes, and comments. Returns an empty list
/// whenever the syntax cannot be scanned safely (heredocs, substitution, grouping, unterminated
/// quotes); callers still check the whole command in that case.
pub(super) fn extract_flat_shell_command_segments(command: &str) -> Vec<FlatSegment> {
    let chars: Vec<char> = command.chars().collect();
    let n = chars.len();
    let mut segments = Vec::new();
    let mut segment_start = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut at_word_start = true;
    let mut current_piped = false;

    let mut i = 0usize;
    while i < n {
        let ch = chars[i];
        let next = chars.get(i + 1).copied();
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '\\' {
                if i + 1 >= n {
                    return Vec::new();
                }
                i += 2;
                continue;
            }
            if ch == '"' {
                in_double = false;
                i += 1;
                continue;
            }
            if ch == '`' || (ch == '$' && next == Some('(')) {
                return Vec::new();
            }
            i += 1;
            continue;
        }

        if ch == '\'' {
            in_single = true;
            at_word_start = false;
            i += 1;
            continue;
        }
        if ch == '"' {
            in_double = true;
            at_word_start = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            if i + 1 >= n {
                return Vec::new();
            }
            at_word_start = false;
            i += 2;
            continue;
        }
        let brace_word = (ch == '{' || ch == '}')
            && at_word_start
            && matches!(next, None | Some(' ' | '\t' | '\n' | ';'));
        if ch == '`'
            || ch == '('
            || ch == ')'
            || (ch == '$' && matches!(next, Some('(' | '{')))
            || (ch == '<' && next == Some('<'))
            || brace_word
        {
            return Vec::new();
        }
        if ch == '#' && at_word_start {
            let pushed = push_segment(&mut segments, &chars, segment_start, i, current_piped);
            let Some(newline) = chars[i + 1..]
                .iter()
                .position(|&c| c == '\n')
                .map(|p| p + i + 1)
            else {
                return segments;
            };
            i = newline + 1;
            segment_start = newline + 1;
            at_word_start = true;
            // Preserve a pending pipe through a comment-only continuation.
            if pushed {
                current_piped = false;
            }
            continue;
        }
        let is_redirect_operator = match ch {
            '|' => i > 0 && chars[i - 1] == '>',
            '&' => (i > 0 && matches!(chars[i - 1], '>' | '<')) || next == Some('>'),
            _ => false,
        };
        if matches!(ch, '\n' | ';' | '|' | '&') && !is_redirect_operator {
            let pushed = push_segment(&mut segments, &chars, segment_start, i, current_piped);
            let doubled = matches!(ch, '|' | '&') && next == Some(ch);
            let pipe_stderr = ch == '|' && next == Some('&');
            if doubled || pipe_stderr {
                i += 1;
            }
            // `|` and `|&` pipe into the next segment. Blank continuation lines preserve that
            // pending state; all other operators reset it.
            if pushed || ch != '\n' {
                current_piped = ch == '|' && !doubled;
            }
            segment_start = i + 1;
            at_word_start = true;
            i += 1;
            continue;
        }
        at_word_start = ch == ' ' || ch == '\t';
        i += 1;
    }

    if in_single || in_double {
        return Vec::new();
    }
    push_segment(&mut segments, &chars, segment_start, n, current_piped);
    segments
}

/// Flat sequential commands for output classification. Reject pipes and asynchronous jobs: their
/// interleaved output cannot be attributed to a recognized producer. `2>&1` merges streams of the
/// same command and is not a job, as in [`sole_command`].
pub(super) fn output_commands(command: &str) -> Option<Vec<String>> {
    if command.replace("&&", "").replace("2>&1", "").contains('&') {
        return None;
    }
    let segments = extract_flat_shell_command_segments(command);
    if segments.is_empty() || segments.iter().any(|segment| segment.piped_stdin) {
        return None;
    }
    Some(segments.into_iter().map(|segment| segment.text).collect())
}

/// Finds the end of a shell word, respecting quotes and escapes. `None` for incomplete syntax.
/// Returns the index of the terminating space/tab, or the length when the word runs to the end.
fn skip_shell_word(chars: &[char], start: usize) -> Option<usize> {
    let mut in_single = false;
    let mut in_double = false;
    let mut i = start;
    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '\\' {
                if i + 1 >= chars.len() {
                    return None;
                }
                i += 2;
                continue;
            }
            if ch == '"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '\\' => {
                if i + 1 >= chars.len() {
                    return None;
                }
                i += 2;
                continue;
            }
            ' ' | '\t' => return Some(i),
            _ => {}
        }
        i += 1;
    }
    if in_single || in_double {
        None
    } else {
        Some(chars.len())
    }
}

/// Removes leading `NAME=value` assignments without interpreting shell syntax.
fn without_leading_environment_assignments(command: &str) -> Option<String> {
    let chars: Vec<char> = command.chars().collect();
    let n = chars.len();
    let mut index = 0usize;
    let mut found_assignment = false;
    while index < n {
        while index < n && matches!(chars[index], ' ' | '\t') {
            index += 1;
        }
        let assignment_start = index;
        if !(index < n && (chars[index].is_ascii_alphabetic() || chars[index] == '_')) {
            break;
        }
        let mut name_end = index + 1;
        while name_end < n && (chars[name_end].is_ascii_alphanumeric() || chars[name_end] == '_') {
            name_end += 1;
        }
        if chars.get(name_end) != Some(&'=') {
            // Returns the remainder even when empty; the caller drops empty results.
            return if found_assignment {
                let rest: String = chars[assignment_start..].iter().collect();
                Some(rest.trim_start().to_owned())
            } else {
                None
            };
        }
        let word_end = skip_shell_word(&chars, name_end + 1)?;
        found_assignment = true;
        index = word_end;
        if index == n {
            return None;
        }
    }
    if !found_assignment {
        return None;
    }
    let rest: String = chars[index..].iter().collect();
    let rest = rest.trim_start();
    if rest.is_empty() {
        None
    } else {
        Some(rest.to_owned())
    }
}

#[cfg(test)]
mod tests;
