//! The check lane: test and build commands (`cargo test`, `pytest`, `cargo clippy`, `tsc`, …).
//!
//! ```text
//! ✓  Test    cargo test -p dial-ui                       412 passed · 12.4s
//! ╭─ ✗ Test · cargo test -p dial-ui ──────────────────────────────────────╮
//! │ ✗ ui::notice::tests::turn_report_is_compact                           │
//! │ ✗ ui::tool_cards::tests::wraps                                        │
//! ╰─ 410 passed · 2 failed · 12.4s · 380 more lines (ctrl+o expands) ─────╯
//! ```
//!
//! A run reads as its result, not its log. A clean pass is one row with its counts. A run that
//! needs attention (failing tests, errors with where they are) is a red card, amber when it only
//! warns, with the counts and the hidden log on its bottom edge; narrow terminals keep the same
//! content as indented rows. The expand key shows the ordinary card with the complete output.
use super::{
    Fact, GUTTER, Rows, Tool, ToolState, VERB_W, fit_facts, frame, gutter_span, hidden_hint,
    phase_glyph,
};
use crate::ui::{
    text,
    theme::{Sym, Tok},
    transcript::{TranscriptCtx, fitted},
};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

/// Failing tests or errors listed before the rest are counted.
const LISTED: usize = 5;
/// Narrowest width that frames a run needing attention; below it the rows stay unframed.
const CARD_MIN: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Test,
    Build,
}

/// Recognize a direct test invocation, not a command that quotes, prints or searches for one.
/// Ambiguous shell programs stay ordinary work; this does not establish that a test passed.
pub fn is_test_command(command: &str) -> bool {
    let command = command.trim();
    if command.contains(['\n', ';', '|', '&', '`', '$']) {
        return false;
    }
    let mut words = command.split_ascii_whitespace();
    let Some(program) = words.next() else {
        return false;
    };
    if words.clone().any(|arg| {
        matches!(
            arg,
            "--no-run" | "--collect-only" | "--co" | "--list" | "--help" | "-h" | "--version"
        )
    }) {
        return false;
    }
    test_runner(program, words)
}

fn test_runner<'a>(program: &str, mut words: impl Iterator<Item = &'a str>) -> bool {
    let program = program.rsplit('/').next().unwrap_or(program);
    let sub = words.next();
    match program {
        "pytest" | "jest" | "vitest" | "ctest" => true,
        "cargo" => sub == Some("test") || (sub == Some("nextest") && words.next() == Some("run")),
        "go" | "bun" | "deno" | "swift" | "dotnet" | "mvn" | "gradle" => sub == Some("test"),
        "npm" | "yarn" | "pnpm" => {
            sub == Some("test") || (sub == Some("run") && words.next() == Some("test"))
        }
        "make" => sub.is_some_and(|target| target == "test" || target.starts_with("test-")),
        "python" | "python3" => {
            sub == Some("-m") && matches!(words.next(), Some("pytest" | "unittest"))
        }
        "npx" => matches!(sub, Some("jest" | "vitest")),
        _ => false,
    }
}

/// A settled card has runner output to corroborate command words, so also recognizes runners
/// inside compound commands (e.g. `cd backend && cargo test`).
pub(super) fn kind(command: &str) -> Option<Kind> {
    let mut parts = command.split_ascii_whitespace();
    while let Some(program) = parts.next() {
        if test_runner(program, parts.clone()) {
            return Some(Kind::Test);
        }
    }
    let words: Vec<&str> = command.split_whitespace().collect();
    let has = |pair: [&str; 2]| words.windows(2).any(|w| w == pair);
    let any = |names: &[&str]| {
        words
            .iter()
            .any(|w| names.contains(&w.rsplit('/').next().unwrap_or(w)))
    };
    let cargo_build = ["build", "check", "clippy"]
        .iter()
        .any(|sub| has(["cargo", sub]));
    let script_build = ["npm", "yarn", "pnpm"]
        .iter()
        .any(|tool| has([tool, "build"]) || words.windows(3).any(|w| w == [*tool, "run", "build"]));
    if cargo_build || script_build || has(["go", "build"]) || any(&["tsc", "make", "ninja"]) {
        return Some(Kind::Build);
    }
    None
}

/// What a finished run reported.
#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Report {
    pub passed: u64,
    pub failed: u64,
    pub ignored: u64,
    /// Whether a runner summary line (`test result:`, pytest's footer, `Tests:`) was seen.
    pub summarized: bool,
    pub failing: Vec<String>,
    /// Tests that errored rather than failed (pytest's `N errors`: setup, teardown or collection).
    pub errored: u64,
    /// Names of erroring tests, from pytest's `ERROR <test> - <reason>` summary lines.
    pub erroring: Vec<String>,
    /// Each error line with the location line that follows it, when there is one.
    pub errors: Vec<(String, Option<String>)>,
    pub warnings: u64,
    /// Whether a build reported finishing (`Finished`, `Compiled`).
    pub finished: bool,
}

fn summary_line(line: &str) -> bool {
    line.starts_with("test result:")
        || line.starts_with("Tests:")
        || (line.starts_with('=')
            && line.contains(" in ")
            && (line.contains(" passed") || line.contains(" failed") || line.contains(" error")))
}

/// Adds `<n> passed|failed|ignored|skipped` counts from one summary line.
fn add_counts(report: &mut Report, line: &str) {
    let tokens: Vec<&str> = line
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '='))
        .filter(|t| !t.is_empty())
        .collect();
    for pair in tokens.windows(2) {
        let Ok(n) = pair[0].parse::<u64>() else {
            continue;
        };
        let word = pair[1].trim_end_matches(['.', ':']);
        match word {
            "passed" => report.passed += n,
            "failed" => report.failed += n,
            "ignored" | "skipped" => report.ignored += n,
            "error" | "errors" => report.errored += n,
            _ => {}
        }
    }
}

fn is_error(line: &str) -> bool {
    let lead = line.starts_with("error:") || line.starts_with("error[");
    (lead && !line.starts_with("error: could not compile") && !line.starts_with("error: aborting"))
        || line.contains(": error TS")
}

/// The test a pytest `ERROR <test>[ - <reason>]` summary line names. Captured log lines
/// (`ERROR    root:…`) and usage errors (`ERROR: …`) name no test.
fn erroring_test(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("ERROR ")?;
    let name = rest.split(" - ").next()?.trim_end();
    (!rest.starts_with(char::is_whitespace) && (name.contains("::") || name.ends_with(".py")))
        .then_some(name)
}

pub(super) fn parse(output: &str) -> Report {
    let mut report = Report {
        failing: crate::agent::run::outcome_gradient::failing_tests(output)
            .into_iter()
            .collect(),
        ..Report::default()
    };
    let lines: Vec<&str> = output.lines().map(str::trim).collect();
    for (i, line) in lines.iter().enumerate() {
        if summary_line(line) {
            report.summarized = true;
            add_counts(&mut report, line);
        } else if let Some(name) = erroring_test(line) {
            if !report.erroring.iter().any(|known| known == name) {
                report.erroring.push(name.to_owned());
            }
        } else if is_error(line) {
            let location = lines[i + 1..]
                .iter()
                .take(3)
                .find(|next| next.starts_with("--> "))
                .map(|next| next.trim_start_matches("--> ").to_owned());
            report.errors.push((line.to_string(), location));
        } else if line.starts_with("warning:") && !line.contains(" generated ") {
            report.warnings += 1;
        } else if line.starts_with("Finished ") || line.starts_with("Compiled ") {
            report.finished = true;
        }
    }
    report.failed = report.failed.max(report.failing.len() as u64);
    report.errored = report.errored.max(report.erroring.len() as u64);
    report
}

/// The command text of a `bash` call, one line.
fn command(t: &Tool) -> Option<String> {
    let args: serde_json::Value = serde_json::from_str(&t.input).ok()?;
    args["command"].as_str().map(text::one_line)
}

/// Failing tests that also show their failure line under the name.
const REASONS: usize = 3;

/// Why `test` failed, and where when the runner said so: the panic message and location of a Rust
/// test, or the reason pytest prints after its `FAILED <test> - ` summary.
fn failure_reason(output: &str, test: &str) -> Option<(String, Option<String>)> {
    let lines: Vec<&str> = output.lines().map(str::trim).collect();
    let quoted = format!("'{test}'");
    for (i, line) in lines.iter().enumerate() {
        if line.starts_with("thread ")
            && line.contains(&quoted)
            && let Some((_, at)) = line.split_once(" panicked at ")
        {
            let location = Some(at.trim_end_matches(':').trim().to_owned())
                .filter(|location| !location.is_empty());
            let message = lines[i + 1..]
                .iter()
                .take(3)
                .find(|next| !next.is_empty() && !next.starts_with("note:"))
                .map(|next| text::one_line(next));
            return match (message, location) {
                (Some(message), location) => Some((message, location)),
                (None, Some(location)) => Some((location, None)),
                (None, None) => None,
            };
        }
        if let Some(rest) = line
            .strip_prefix("FAILED ")
            .or_else(|| line.strip_prefix("ERROR "))
            && let Some((name, reason)) = rest.split_once(" - ")
            && (name == test || name.ends_with(&format!("::{test}")))
        {
            return Some((text::one_line(reason), None));
        }
    }
    None
}

/// A settled test or build run reduced to its verdict, as the turn recap shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Verdict {
    /// The observed command, used to associate output counts with the right recorded check.
    pub command: String,
    pub ok: bool,
    /// `tests` or `build`.
    pub what: &'static str,
    /// `18 passed`, `2 failed`, `3 errors`, `clean`.
    pub summary: String,
}

/// The verdict of a settled test or build command, or `None` for any other call and for output
/// that names no result (a job moved to the background).
pub(in crate::ui) fn verdict(t: &Tool) -> Option<Verdict> {
    if t.name != "bash" || !matches!(t.state, ToolState::Completed | ToolState::Failed) {
        return None;
    }
    let command = command(t)?;
    let kind = kind(&command)?;
    let report = parse(&t.output);
    let failed = t.state == ToolState::Failed;
    let mut tests = Vec::new();
    if report.failed > 0 {
        tests.push(format!("{} failed", report.failed));
    }
    if report.errored > 0 {
        tests.push(text::counted(report.errored, "error"));
    }
    let summary = if !tests.is_empty() {
        tests.join(", ")
    } else if !report.errors.is_empty() {
        text::counted(report.errors.len(), "error")
    } else if failed {
        "failed".to_owned()
    } else if report.summarized {
        format!("{} passed", report.passed)
    } else if kind == Kind::Build && report.finished {
        "clean".to_owned()
    } else {
        return None;
    };
    Some(Verdict {
        command,
        ok: !failed && report.failed == 0 && report.errored == 0 && report.errors.is_empty(),
        what: match kind {
            Kind::Test => "tests",
            Kind::Build => "build",
        },
        summary,
    })
}

/// The check card for a settled test or build command, or `None` for anything else, a running
/// call, an expanded view, or output this card cannot summarize faithfully.
pub(super) fn check_card(t: &Tool, w: usize, ctx: &TranscriptCtx) -> Option<Rows> {
    if ctx.tools_expanded
        || t.name != "bash"
        || !matches!(t.state, ToolState::Completed | ToolState::Failed)
    {
        return None;
    }
    let command = command(t)?;
    let kind = kind(&command)?;
    let report = parse(&t.output);
    let failed = t.state == ToolState::Failed;
    // Nothing recognizable (for example a job moved to the background): keep the raw card.
    let recognized = report.summarized
        || !report.errors.is_empty()
        || !report.failing.is_empty()
        || !report.erroring.is_empty()
        || (kind == Kind::Build && report.finished && !failed);
    // A failure we cannot attribute must keep its log visible.
    let attributed =
        !report.failing.is_empty() || !report.erroring.is_empty() || !report.errors.is_empty();
    if !recognized || (failed && !attributed) {
        return None;
    }

    let theme = ctx.theme;
    let mut facts = Vec::new();
    let keep = |text: String| Fact { text, drop: 0 };
    if report.summarized {
        facts.push(keep(format!("{} passed", report.passed)));
    }
    if report.failed > 0 {
        facts.push(keep(format!("{} failed", report.failed)));
    }
    if report.ignored > 0 {
        facts.push(Fact {
            text: format!("{} ignored", report.ignored),
            drop: 1,
        });
    }
    // Erroring tests and compiler errors share one count; failures keep their own.
    let errors = report.errored + report.errors.len() as u64;
    if errors > 0 {
        facts.push(keep(text::counted(errors, "error")));
    }
    if report.warnings > 0 {
        facts.push(keep(text::counted(report.warnings, "warning")));
    }
    if facts.is_empty() {
        facts.push(keep("clean".to_owned()));
    }
    if let Some(secs) = t.elapsed.filter(|s| *s >= 0.05) {
        facts.push(Fact {
            text: text::duration_label_precise(secs),
            drop: 2,
        });
    }

    let (glyph, glyph_style) = if failed {
        phase_glyph(ToolState::Failed, ctx)
    } else if report.warnings > 0 {
        (theme.sym(Sym::Warn).to_owned(), theme.fg(Tok::Warning))
    } else {
        (theme.sym(Sym::Check).to_owned(), theme.fg(Tok::Success))
    };
    let verb = match kind {
        Kind::Test => "Test",
        Kind::Build => "Build",
    };
    let verb_style = theme
        .fg(if failed { Tok::Error } else { Tok::ToolTitle })
        .add_modifier(Modifier::BOLD);
    let facts_style = theme.fg(if failed { Tok::Error } else { Tok::Dim });
    let sep = theme.dot_sep();

    // Only what needs attention: failing tests, then erroring tests marked as errors, else the
    // first errors with their locations.
    let cross = theme.sym(Sym::Cross2);
    let mut attention: Vec<(String, Tok)> = Vec::new();
    let mut count = 0;
    let tests: Vec<(&String, bool)> = report
        .failing
        .iter()
        .map(|name| (name, false))
        .chain(report.erroring.iter().map(|name| (name, true)))
        .collect();
    if !tests.is_empty() {
        for (i, (name, errored)) in tests.iter().take(LISTED).enumerate() {
            let label = if *errored {
                format!("{cross} {name}{sep}error")
            } else {
                format!("{cross} {name}")
            };
            attention.push((label, Tok::Error));
            // Why it failed and where, for the first few: what you need before the full log.
            if i < REASONS
                && let Some((reason, location)) = failure_reason(&t.output, name)
            {
                let reason = match location {
                    Some(location) => format!("{reason}{sep}{location}"),
                    None => reason,
                };
                attention.push((format!("  {reason}"), Tok::Muted));
            }
        }
        count = tests.len();
    } else {
        for (error, location) in report.errors.iter().take(LISTED) {
            attention.push((text::one_line(error), Tok::Error));
            if let Some(location) = location {
                attention.push((format!("  {location}"), Tok::Dim));
            }
        }
        count = count.max(report.errors.len());
    }
    if count > LISTED {
        attention.push((format!("+{} more", count - LISTED), Tok::Dim));
    }
    let log_lines = super::split_trailer(&t.output).lines().count();

    let head = AttentionHead {
        glyph: (glyph, glyph_style),
        failed,
        verb: (verb, verb_style),
        command: &command,
        facts: (facts, facts_style),
    };
    Some(if !attention.is_empty() && w >= CARD_MIN {
        attention_card(&head, attention, log_lines, w, ctx)
    } else {
        compact_rows(head, attention, log_lines, w, ctx)
    })
}

/// The summary row (mark, verb, command, counts) with any attention lines indented under it and
/// the hidden log hint after them: a clean pass, or a run needing attention on a narrow terminal.
fn compact_rows(
    head: AttentionHead<'_>,
    attention: Vec<(String, Tok)>,
    log_lines: usize,
    w: usize,
    ctx: &TranscriptCtx,
) -> Rows {
    let theme = ctx.theme;
    let sep = theme.dot_sep();
    let (glyph, glyph_style) = head.glyph;
    let (verb, verb_style) = head.verb;
    let (facts, facts_style) = head.facts;
    let lead = gutter_span(glyph, glyph_style);
    let lead_w: usize = text::spans_width(&lead);
    let want = text::width(head.command).min(super::TARGET_MIN);
    let (facts_text, room) = fit_facts(facts, w, lead_w + VERB_W + 1, want, &sep);
    let mut row = lead;
    row.push(Span::styled(format!("{verb:<VERB_W$}"), verb_style));
    row.push(Span::raw(" "));
    row.push(Span::styled(
        text::ellipsize(head.command, room.max(1), theme.ascii()),
        theme.fg(Tok::Muted),
    ));
    if !facts_text.is_empty() {
        let used: usize = text::spans_width(&row);
        let right_w = text::width(&facts_text);
        row.push(Span::raw(
            " ".repeat(w.saturating_sub(used + right_w).max(1)),
        ));
        row.push(Span::styled(facts_text, facts_style));
    }
    let mut rows = vec![fitted(row, w, theme)];
    let indent = " ".repeat(GUTTER);
    let room = w.saturating_sub(GUTTER).max(1);
    for (line, tok) in &attention {
        rows.push(fitted(
            vec![
                Span::raw(indent.clone()),
                Span::styled(text::ellipsize(line, room, theme.ascii()), theme.fg(*tok)),
            ],
            w,
            theme,
        ));
    }
    if rows.len() > 1 && log_lines > 0 {
        rows.push(fitted(
            vec![
                Span::raw(indent),
                hidden_hint(log_lines, ctx.expand_key, theme),
            ],
            w,
            theme,
        ));
    }
    rows
}

/// `CheckStatus` names as `verify` writes them at the head of each check's section.
const VERIFY_STATUSES: &[&str] = &[
    "passed",
    "code_failed",
    "failed_unknown_cause",
    "environment_unavailable",
    "permission_denied",
    "cancelled",
    "timed_out",
    "unverified",
];

/// The check a `verify` section line opens (`code_failed: cargo check`), if it opens one.
fn verify_section(line: &str) -> Option<&str> {
    let (status, name) = line.split_once(": ")?;
    VERIFY_STATUSES.contains(&status).then_some(name)
}

/// Whether a check's status word reports a failed run: `failed`, `failed, cause unknown`, or a
/// lane's `code failed`. The other words (passed, unavailable, denied, timed out, cancelled,
/// unverified) never contain `failed`, so lanes and cards classify a check the same way.
pub(in crate::ui) fn is_failure_word(status: &str) -> bool {
    status.contains("failed")
}

/// The first thing to fix in one check's section of a `verify` result: a failing test with its
/// reason, else the first error with its location.
fn verify_reason(output: &str, name: &str) -> Option<String> {
    let lines: Vec<&str> = output.lines().collect();
    let start = lines.iter().position(|l| verify_section(l) == Some(name))?;
    let end = lines[start + 1..]
        .iter()
        .position(|l| verify_section(l).is_some())
        .map_or(lines.len(), |i| start + 1 + i);
    let block = lines[start + 1..end].join("\n");
    let report = parse(&block);
    let first = report
        .failing
        .first()
        .map(|test| (test, ""))
        .or_else(|| report.erroring.first().map(|test| (test, " (error)")));
    if let Some((test, word)) = first {
        return Some(match failure_reason(&block, test) {
            Some((reason, Some(location))) => format!("{test}{word}: {reason} · {location}"),
            Some((reason, None)) => format!("{test}{word}: {reason}"),
            None => format!("{test}{word}"),
        });
    }
    let (error, location) = report.errors.first()?;
    Some(match location {
        Some(location) => format!("{} · {location}", text::one_line(error)),
        None => text::one_line(error),
    })
}

/// The verify card: every check passed reads as one row with its counts; otherwise a card lists
/// the checks that did not pass with the first thing to fix in each. Code failures are red;
/// environment, permission and timeout results are amber, since they are not code defects.
/// Built from the engine's `status · name` rows, so a call without them keeps the ordinary card.
pub(super) fn verify_card(t: &Tool, w: usize, ctx: &TranscriptCtx) -> Option<Rows> {
    if ctx.tools_expanded
        || t.name != "verify"
        || !matches!(t.state, ToolState::Completed | ToolState::Failed)
    {
        return None;
    }
    let checks: Vec<(&str, &str)> = t
        .presentation
        .preview
        .as_deref()?
        .lines()
        .filter_map(|line| line.split_once(" · "))
        .collect();
    if checks.is_empty() {
        return None;
    }
    let theme = ctx.theme;
    let passed = |status: &str| status == "passed" || status.starts_with("passed,");
    let open: Vec<&(&str, &str)> = checks.iter().filter(|(s, _)| !passed(s)).collect();
    let code_failure = open.iter().any(|(s, _)| is_failure_word(s));
    let mut facts: Vec<Fact> = t
        .presentation
        .facts
        .iter()
        .map(|text| Fact {
            text: text.clone(),
            drop: 0,
        })
        .collect();
    if let Some(secs) = t.elapsed.filter(|s| *s >= 0.05) {
        facts.push(Fact {
            text: text::duration_label_precise(secs),
            drop: 2,
        });
    }
    let (glyph, glyph_style, tok) = if open.is_empty() {
        (
            theme.sym(Sym::Check).to_owned(),
            theme.fg(Tok::Success),
            Tok::Dim,
        )
    } else if code_failure {
        let (glyph, style) = phase_glyph(ToolState::Failed, ctx);
        (glyph, style, Tok::Error)
    } else {
        (
            theme.sym(Sym::Warn).to_owned(),
            theme.fg(Tok::Warning),
            Tok::Warning,
        )
    };
    let verb_style = theme
        .fg(if code_failure {
            Tok::Error
        } else {
            Tok::ToolTitle
        })
        .add_modifier(Modifier::BOLD);
    let cross = theme.sym(Sym::Cross2);
    let mut attention: Vec<(String, Tok)> = Vec::new();
    for (i, (status, name)) in open.iter().take(LISTED).enumerate() {
        let mark = if is_failure_word(status) {
            cross
        } else {
            theme.sym(Sym::Warn)
        };
        let line_tok = if is_failure_word(status) {
            Tok::Error
        } else {
            Tok::Warning
        };
        attention.push((
            format!("{mark} {name} {} {status}", theme.sym(Sym::Dot)),
            line_tok,
        ));
        if i < REASONS
            && let Some(reason) = verify_reason(&t.output, name)
        {
            attention.push((format!("  {reason}"), Tok::Muted));
        }
    }
    if open.len() > LISTED {
        attention.push((format!("+{} more", open.len() - LISTED), Tok::Dim));
    }
    let log_lines = if open.is_empty() {
        0
    } else {
        super::split_trailer(&t.output).lines().count()
    };
    let target = text::one_line(&t.presentation.target);
    let head = AttentionHead {
        glyph: (glyph, glyph_style),
        failed: code_failure,
        verb: ("Verify", verb_style),
        command: &target,
        facts: (facts, theme.fg(tok)),
    };
    Some(if !attention.is_empty() && w >= CARD_MIN {
        attention_card(&head, attention, log_lines, w, ctx)
    } else {
        compact_rows(head, attention, log_lines, w, ctx)
    })
}

/// What a check's header carries: its mark, verb, command and counts with their styles.
struct AttentionHead<'a> {
    glyph: (String, Style),
    failed: bool,
    verb: (&'static str, Style),
    command: &'a str,
    facts: (Vec<Fact>, Style),
}

/// A run that needs attention as a framed card: the mark, verb and command on the top edge, the
/// failing tests or errors inside, and the counts with the hidden log on the bottom edge. The
/// outline is red for a failure and amber when the run only warns.
fn attention_card(
    head: &AttentionHead<'_>,
    attention: Vec<(String, Tok)>,
    log_lines: usize,
    w: usize,
    ctx: &TranscriptCtx,
) -> Rows {
    let theme = ctx.theme;
    let dot = theme.dot_sep();
    let (glyph, glyph_style) = &head.glyph;
    let (verb, verb_style) = head.verb;
    let border = if head.failed {
        Tok::Error
    } else {
        Tok::Warning
    };
    let mut card = frame::Frame::new(
        vec![
            Span::styled(glyph.clone(), *glyph_style),
            Span::raw(" "),
            Span::styled(verb, verb_style),
            Span::styled(dot.clone(), theme.fg(Tok::Dim)),
            Span::styled(text::one_line(head.command), theme.fg(Tok::Muted)),
        ],
        theme.fg(border),
    );
    let inner = w.saturating_sub(frame::CHROME_W).max(1);
    card.sections.push((
        None,
        attention
            .into_iter()
            .map(|(line, tok)| {
                Line::from(Span::styled(
                    text::ellipsize(&line, inner, theme.ascii()),
                    theme.fg(tok),
                ))
            })
            .collect(),
    ));
    let (facts, facts_style) = &head.facts;
    let text = facts
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join(&dot);
    card.foot = vec![Span::styled(text, *facts_style)];
    if log_lines > 0 {
        card.foot.push(Span::styled(dot, theme.fg(Tok::Dim)));
        card.foot
            .push(hidden_hint(log_lines, ctx.expand_key, theme));
    }
    card.rows(theme, w)
}

#[cfg(test)]
mod tests;
