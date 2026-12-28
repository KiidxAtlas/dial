use super::super::{Transcript, TranscriptCtx, TurnOutcome, TurnStats};
use super::*;
use crate::llm::model_config::UiConfig;
use crate::ui::testkit::plain;
use crate::ui::theme::{Glyphs, Theme};

fn stats(outcome: Option<TurnOutcome>) -> TurnStats {
    TurnStats {
        clock: String::new(),
        elapsed_secs: 12.5,
        prompt_tokens: Some(18_000),
        output_tokens: Some(900),
        tokens_per_second: Some(42.0),
        inference_timing: Default::default(),
        outcome,
    }
}

fn ctx<'a>(theme: &'a Theme, ui: &'a UiConfig) -> TranscriptCtx<'a> {
    TranscriptCtx {
        theme,
        ui,
        tick: 0,
        tools_expanded: false,
        expand_key: "Ctrl+O",
    }
}

fn presentation(tone: Tone, target: &str) -> Presentation {
    Presentation {
        tone,
        target: target.into(),
        ..Presentation::default()
    }
}

#[test]
fn calls_are_counted_by_kind_and_edited_files_listed_once() {
    let mut recap = Recap::default();
    recap.note(
        "read",
        ToolState::Completed,
        &presentation(Tone::Tools, "a.rs"),
    );
    recap.note(
        "edit",
        ToolState::Completed,
        &presentation(Tone::Edit, "src/a.rs"),
    );
    recap.note(
        "edit",
        ToolState::Completed,
        &presentation(Tone::Edit, "src/a.rs"),
    );
    recap.note(
        "write",
        ToolState::Failed,
        &presentation(Tone::Edit, "src/b.rs"),
    );
    recap.note(
        "bash",
        ToolState::Completed,
        &presentation(Tone::Shell, "ls"),
    );
    recap.note(
        "web",
        ToolState::Completed,
        &presentation(Tone::Connect, "x"),
    );
    recap.note("task", ToolState::Completed, &presentation(Tone::Tools, ""));
    recap.note(
        "mcp__docs__search",
        ToolState::Completed,
        &presentation(Tone::Connect, "q"),
    );
    assert_eq!(
        recap,
        Recap {
            calls: 8,
            lookups: 1,
            commands: 1,
            edits: 3,
            web: 1,
            services: 1,
            workers: 1,
            failed: 1,
            files: vec!["src/a.rs".into()],
            ..Recap::default()
        }
    );
}

fn settled(name: &str, tone: Tone, target: &str, input: &str, output: &str, ok: bool) -> Tool {
    Tool {
        id: name.into(),
        name: name.into(),
        summary: String::new(),
        presentation: presentation(tone, target),
        input: input.into(),
        state: if ok {
            ToolState::Completed
        } else {
            ToolState::Failed
        },
        output: output.into(),
        progress: None,
        elapsed: Some(0.5),
        todo: None,
        agents: Vec::new(),
        outcome: None,
    }
}

#[test]
fn edits_add_their_line_counts_and_the_last_check_names_the_verdict() {
    let theme = Theme::dark();
    let ui = UiConfig::default();
    let mut recap = Recap::default();
    let edits = [
        ("src/a.rs", "change preview (+3 -1 lines)"),
        ("src/a.rs", "change preview (+2 -0 lines)"),
        ("src/b.rs", "updated"),
    ];
    for (path, output) in edits {
        let t = settled("edit", Tone::Edit, path, "{}", output, true);
        recap.note(&t.name, t.state, &t.presentation);
        recap.note_result(&t);
    }
    let test = |output: &str, ok: bool| {
        settled(
            "bash",
            Tone::Shell,
            "cargo test",
            r#"{"command":"cargo test"}"#,
            output,
            ok,
        )
    };
    for t in [
        test("test result: FAILED. 1 passed; 1 failed; 0 ignored", false),
        test("test result: ok. 9 passed; 0 failed; 0 ignored", true),
    ] {
        recap.note(&t.name, t.state, &t.presentation);
        recap.note_result(&t);
    }
    assert_eq!(recap.lines.get("src/a.rs"), Some(&(5, 1)));
    assert_eq!(recap.lines.get("src/b.rs"), None);
    let check = recap.check.clone().expect("verdict");
    assert!(check.ok && check.summary == "9 passed", "{check:?}");

    let rows = card(&stats(None), &recap, 60, &ctx(&theme, &ui)).unwrap();
    let lines = plain(&rows);
    let all = lines.join("\n");
    assert!(all.contains("tests 9 passed"), "{all}");
    let a = lines.iter().find(|l| l.contains("src/a.rs")).unwrap();
    assert!(a.contains("+5") && a.trim_end().ends_with('1'), "{a}");
    let b = lines.iter().find(|l| l.contains("src/b.rs")).unwrap();
    assert!(!b.contains('+'), "{b}");
    for line in &lines {
        assert!(text::width(line) <= 60, "{line:?}");
    }
}

#[test]
fn a_turn_with_work_closes_with_a_recap_card() {
    let theme = Theme::dark();
    let ui = UiConfig::default();
    let mut recap = Recap::default();
    recap.note(
        "edit",
        ToolState::Completed,
        &presentation(Tone::Edit, "src/lib.rs"),
    );
    recap.note(
        "bash",
        ToolState::Failed,
        &presentation(Tone::Shell, "cargo test"),
    );
    let outcome = TurnOutcome {
        status: "completed".into(),
        changed_files: 1,
        handoff: vec!["Checks: cargo test failed".into()],
        ..TurnOutcome::default()
    };
    let rows = card(&stats(Some(outcome)), &recap, 80, &ctx(&theme, &ui)).expect("card");
    let lines = plain(&rows);
    for line in &lines {
        assert!(text::width(line) <= 80, "{line:?}");
    }
    let all = lines.join("\n");
    let rail = theme.sym(Sym::BoxV);
    assert!(lines[1..].iter().all(|l| l.starts_with(rail)), "{all}");
    assert!(lines[0].contains("1 file changed"), "{all}");
    // A breakdown is shown, so the bare total is not repeated.
    assert!(!all.contains("2 calls") && all.contains("1 edit") && all.contains("1 failed"));
    assert!(
        all.contains("Changed") && all.contains("src/lib.rs"),
        "{all}"
    );
    assert!(
        all.contains("Handoff") && all.contains("cargo test failed"),
        "{all}"
    );
    // Follow-ups are named by word under their Alt+digit chords, not as slash commands.
    assert!(
        all.contains(&format!("{} review", action_chord(0).unwrap().display()))
            && all.contains(&format!("{} undo", action_chord(1).unwrap().display())),
        "{all}"
    );
    assert!(
        lines[0].contains("12.5s") || lines[0].contains("12"),
        "{all}"
    );
    assert!(
        lines[0].contains("18k in") || lines[0].contains("in"),
        "{all}"
    );
    // The rail takes the accent card border, like edit cards.
    assert_eq!(rows[1].spans[0].style.fg, theme.fg(Tok::BorderAccent).fg);
}

#[test]
fn compact_receipt_uses_recorded_paths_and_only_matching_current_verdict_counts() {
    use super::super::TurnReceipt;
    let theme = Theme::dark();
    let ui = UiConfig::default();
    let context = ctx(&theme, &ui);
    let cmd = "cargo test -p api";
    let mut recap = Recap::default();
    let check = settled(
        "bash",
        Tone::Shell,
        cmd,
        r#"{"command":"cargo test -p api"}"#,
        "test result: ok. 9 passed; 0 failed; 0 ignored",
        true,
    );
    recap.note(&check.name, check.state, &check.presentation);
    recap.note_result(&check);
    // The tool's display target need not be a path (batch edit); only the recorder knows.
    recap.files.push("batch edit".into());
    let mut outcome = TurnOutcome {
        status: "completed".into(),
        changed_files: 2,
        receipt: Some(TurnReceipt {
            paths: vec!["src/api.rs".into(), "tests/api.rs".into()],
            check: ReceiptCheck::Passed,
            check_label: "1 check passed".into(),
            check_target: Some(cmd.into()),
        }),
        handoff: vec![
            "Changed: src/api.rs, tests/api.rs".into(),
            "Checks: current · passed — api passed".into(),
            "Evidence: /evidence check api".into(),
        ],
        ..TurnOutcome::default()
    };
    let display = |outcome: &TurnOutcome, width, context: &TranscriptCtx| {
        let stats = stats(Some(outcome.clone()));
        let rows = card(&stats, &recap, width, context)
            .unwrap_or_else(|| super::super::stats_rows(&stats, &recap, width, context));
        assert!(
            rows.iter()
                .all(|row| text::line_width(row) <= width as usize)
        );
        plain(&rows).join("\n")
    };
    for width in [36, 40, 80] {
        let compact = display(&outcome, width, &context);
        assert_eq!(compact.matches("src/api.rs").count(), 1, "{compact}");
        assert_eq!(compact.matches("tests/api.rs").count(), 1, "{compact}");
        assert!(
            !compact.contains("batch edit") && !compact.contains("Evidence:"),
            "{compact}"
        );
        assert!(
            compact.contains(cmd) && compact.contains("9 passed"),
            "{compact}"
        );
    }
    let expanded = display(
        &outcome,
        80,
        &TranscriptCtx {
            tools_expanded: true,
            ..context
        },
    );
    assert!(
        expanded.contains("Evidence: /evidence check api") && expanded.contains("current · passed"),
        "{expanded}"
    );
    assert_eq!(expanded.matches("src/api.rs").count(), 1, "{expanded}");

    for (state, label, target) in [
        (ReceiptCheck::Stale, "stale", cmd),
        (ReceiptCheck::Failed, "1 check failed (stale)", cmd),
        (
            ReceiptCheck::Unverified,
            "unverified (freshness unknown)",
            cmd,
        ),
        (
            ReceiptCheck::Passed,
            "1 check passed",
            "cargo test -p different",
        ),
    ] {
        let receipt = outcome.receipt.as_mut().unwrap();
        receipt.check = state;
        receipt.check_label = label.into();
        receipt.check_target = Some(target.into());
        let compact = display(&outcome, 80, &context);
        assert!(
            compact.contains(label) && compact.contains(target),
            "{compact}"
        );
        assert!(
            !compact.contains("9 passed"),
            "do not mix mismatched verdicts: {compact}"
        );
    }

    // An unregistered shell test is a historical observation, not current verification.
    recap.note(
        "edit",
        ToolState::Completed,
        &presentation(Tone::Edit, "src/api.rs"),
    );
    outcome.status = "interrupted".into();
    let receipt = outcome.receipt.as_mut().unwrap();
    receipt.check = ReceiptCheck::Unverified;
    receipt.check_label = "unverified (no recorded checks)".into();
    receipt.check_target = None;
    let compact = plain(&card(&stats(Some(outcome)), &recap, 80, &context).unwrap()).join("\n");
    for fact in [
        "interrupted",
        "unverified",
        "Last run",
        "tests 9 passed (stale)",
        cmd,
    ] {
        assert!(compact.contains(fact), "missing {fact}: {compact}");
    }
}

#[test]
fn failed_turns_take_the_error_outline_and_plain_answers_keep_one_line() {
    let theme = Theme::dark();
    let ui = UiConfig::default();
    let mut recap = Recap::default();
    recap.note(
        "read",
        ToolState::Completed,
        &presentation(Tone::Tools, "a"),
    );
    let failed = TurnOutcome {
        status: "failed".into(),
        ..TurnOutcome::default()
    };
    let rows = card(&stats(Some(failed)), &recap, 60, &ctx(&theme, &ui)).unwrap();
    assert_eq!(rows[0].spans[0].style.fg, theme.fg(Tok::Error).fg);
    assert!(card(&stats(None), &Recap::default(), 80, &ctx(&theme, &ui)).is_none());
    assert!(card(&stats(None), &recap, 39, &ctx(&theme, &ui)).is_none());
}

#[test]
fn routine_lookup_answers_keep_one_line_but_review_and_failure_keep_the_card() {
    let theme = Theme::dark();
    let ui = UiConfig::default();
    let mut context = ctx(&theme, &ui);
    let mut recap = Recap {
        lookups: 2,
        ..did_work()
    };
    let answer = stats(outcome("answered", 0, 0));
    assert!(card(&answer, &recap, 80, &context).is_none());
    let lines = plain(&super::super::stats_rows(&answer, &recap, 80, &context));
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("answered · 2 lookups"), "{lines:?}");
    context.tools_expanded = true;
    assert!(card(&answer, &recap, 80, &context).is_some());
    context.tools_expanded = false;
    let review = stats(outcome("completed", 1, 0));
    assert!(card(&review, &recap, 80, &context).is_some());
    recap.failed = 1;
    assert!(card(&answer, &recap, 80, &context).is_some());
}

#[test]
fn the_transcript_gathers_the_turns_calls_into_its_closing_card() {
    let theme = Theme::dark();
    let ui = UiConfig::default();
    let mut t = Transcript::new();
    t.push_user("first");
    t.tool_start("0", "bash", "old turn", "");
    t.tool_end("0", "ok", false, 0.1);
    t.push_user("second");
    t.tool_start("1", "bash", "echo hi", r#"{"command":"echo hi"}"#);
    t.tool_end("1", "hi", false, 0.2);
    t.tool_start("2", "read", "src/main.rs", r#"{"path":"src/main.rs"}"#);
    t.tool_end("2", "fn main() {}", false, 0.1);
    t.turn_stats(stats(None));
    t.finish_turn();
    let text = plain(&t.all_rows(80, &ctx(&theme, &ui))).join("\n");
    assert!(
        text.contains("1 command") && text.contains("1 lookup") && !text.contains("2 command"),
        "only this turn's calls count: {text}"
    );
    for w in 1..=100u16 {
        for row in t.all_rows(w, &ctx(&theme, &ui)) {
            assert!(text::line_width(&row) <= w as usize);
        }
    }
    let ascii = Theme::dark().with_glyphs(Glyphs::Ascii);
    for row in plain(&t.all_rows(80, &ctx(&ascii, &ui))) {
        assert!(row.is_ascii(), "{row:?}");
    }
}

#[test]
fn many_changed_files_are_bounded() {
    let theme = Theme::dark();
    let ui = UiConfig::default();
    let mut recap = Recap::default();
    for i in 0..10 {
        recap.note(
            "edit",
            ToolState::Completed,
            &presentation(Tone::Edit, &format!("src/file_{i}.rs")),
        );
    }
    let text = plain(&card(&stats(None), &recap, 60, &ctx(&theme, &ui)).unwrap()).join("\n");
    assert!(text.contains("src/file_5.rs") && !text.contains("src/file_6.rs"));
    assert!(text.contains("+4 more"), "{text}");
}

fn outcome(status: &str, changed: usize, open: usize) -> Option<TurnOutcome> {
    Some(TurnOutcome {
        status: status.into(),
        changed_files: changed,
        open_tasks: open,
        ..TurnOutcome::default()
    })
}

fn did_work() -> Recap {
    Recap {
        calls: 2,
        ..Recap::default()
    }
}

#[test]
fn follow_ups_lead_with_recovery_for_how_the_turn_ended() {
    let labels = |o| -> Vec<&str> {
        actions(&stats(o), &did_work())
            .iter()
            .map(|a| a.label)
            .collect()
    };
    assert_eq!(labels(outcome("failed", 2, 0)), ["retry", "review", "undo"]);
    assert_eq!(labels(outcome("blocked", 0, 1)), ["plan"]);
    assert_eq!(
        labels(outcome("needs_input", 1, 2)),
        ["plan", "review", "undo"]
    );
    assert_eq!(labels(outcome("completed", 1, 0)), ["review", "undo"]);
    assert!(labels(outcome("completed", 0, 0)).is_empty());
    // A plain answer has no recap card, so nothing to offer.
    assert!(actions(&stats(outcome("failed", 1, 0)), &Recap::default()).is_empty());
    // Every follow-up except a check rerun runs a slash command.
    for a in actions(&stats(outcome("failed", 1, 1)), &did_work()) {
        assert!(
            matches!(a.run, RecapRun::Command(c) if c.starts_with('/')),
            "{a:?}"
        );
    }
}

#[test]
fn the_card_numbers_its_follow_ups_with_the_platform_shortcuts() {
    let theme = Theme::builtin("dial-dark").unwrap();
    let ui = UiConfig::default();
    let rows = plain(
        &card(
            &stats(outcome("failed", 1, 0)),
            &did_work(),
            80,
            &ctx(&theme, &ui),
        )
        .unwrap(),
    );
    let next = rows.iter().find(|r| r.contains("next")).expect("next row");
    let first = action_chord(0).unwrap().display();
    let second = action_chord(1).unwrap().display();
    assert!(next.contains(&format!("{first} retry")), "{rows:#?}");
    assert!(next.contains(&format!("{second} review")), "{rows:#?}");
    assert!(action_chord(8).is_some() && action_chord(9).is_none());
}

#[test]
fn recap_keeps_each_shortcut_with_its_action_in_split_terminals() {
    let theme = Theme::dark();
    let ui = UiConfig::default();
    let context = ctx(&theme, &ui);
    let stats = stats(outcome("failed", 1, 0));
    let recap = Recap {
        answer_steps: 3,
        ..did_work()
    };
    for width in 24..=120 {
        let rows = card(&stats, &recap, width, &context)
            .unwrap_or_else(|| super::super::stats_rows(&stats, &recap, width, &context));
        let rendered = plain(&rows).join("\n");
        if width >= 32 {
            assert!(
                !rendered.contains(theme.sym(Sym::Ellipsis)),
                "{width}: {rendered}"
            );
        }
        assert!(
            rows.iter()
                .all(|row| text::line_width(row) <= usize::from(width))
        );
        for (i, label) in ["retry", "review", "undo", "plan steps"].iter().enumerate() {
            let pair = format!("{} {label}", action_chord(i).unwrap().display());
            assert_eq!(rendered.matches(&pair).count(), 1, "{pair}: {rendered}");
        }
    }
}

#[test]
fn alt_digit_resolves_only_against_the_latest_turn() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let alt = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT);
    let mut t = Transcript::new();
    t.push_user("fix it");
    t.tool_start("1", "write", "src/a.rs", r#"{"path":"src/a.rs"}"#);
    t.tool_end("1", "ok", false, 0.1);
    t.completion(TurnOutcome {
        status: "failed".into(),
        changed_files: 1,
        ..TurnOutcome::default()
    });
    t.turn_stats(stats(None));
    let run = |c| t.recap_action_for(&alt(c)).map(|a| a.run);
    assert_eq!(run('1'), Some(RecapRun::Command("/retry")));
    assert_eq!(run('3'), Some(RecapRun::Command("/undo")));
    assert_eq!(run('4'), None);
    let first = KeyEvent::new(KeyCode::F(1), KeyModifiers::SHIFT);
    assert_eq!(t.recap_action_for(&first).map(|a| a.run), run('1'));
    for kind in [
        crossterm::event::KeyEventKind::Repeat,
        crossterm::event::KeyEventKind::Release,
    ] {
        assert_eq!(t.recap_action_for(&KeyEvent { kind, ..first }), None);
    }
    // A plain digit is text, never an action.
    assert_eq!(
        t.recap_action_for(&KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE)),
        None
    );
    let us = crate::ui::keys::Keymap::defaults().with_us_layout(true);
    let glyph = KeyEvent::new(KeyCode::Char('¡'), KeyModifiers::NONE);
    assert_eq!(
        t.recap_action_with_keys(&glyph, &us).map(|a| a.run),
        if cfg!(target_os = "macos") {
            run('1')
        } else {
            None
        }
    );
    let mut other = us.with_us_layout(false);
    assert_eq!(t.recap_action_with_keys(&glyph, &other), None);
    other
        .rebind(crate::ui::keys::Action::Settings, &["Shift+F1"])
        .unwrap();
    assert_eq!(t.recap_action_with_keys(&first, &other), None);
    // The next message starts a new turn: the old recap no longer answers.
    t.push_user("thanks");
    assert!(t.recap_actions().is_empty());
}

#[test]
fn a_failed_check_is_offered_first_as_a_reviewable_shell_line() {
    let mut t = Transcript::new();
    t.push_user("fix it");
    t.tool_start(
        "1",
        "bash",
        "cargo test",
        r#"{"command":"cargo test -p dial-ui"}"#,
    );
    t.tool_end(
        "1",
        "test a ... FAILED\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored\n[exit code: 101]",
        true,
        0.4,
    );
    t.turn_stats(stats(outcome("failed", 0, 0)));
    let actions = t.recap_actions();
    assert_eq!(actions[0].label, "rerun check");
    assert_eq!(
        actions[0].run,
        RecapRun::Draft("!cargo test -p dial-ui".into())
    );
    assert_eq!(actions[1].run, RecapRun::Command("/retry"));
    // A passing check offers no rerun.
    let mut ok = Transcript::new();
    ok.push_user("check");
    ok.tool_start("1", "bash", "cargo test", r#"{"command":"cargo test"}"#);
    ok.tool_end(
        "1",
        "test result: ok. 3 passed; 0 failed; 0 ignored",
        false,
        0.4,
    );
    ok.turn_stats(stats(None));
    assert!(ok.recap_actions().iter().all(|a| a.label != "rerun check"));
}

#[test]
fn an_answer_with_numbered_steps_offers_to_plan_them() {
    assert_eq!(
        numbered_steps("Do this:\n1. read\n2) edit\n  3. test\n```\n4. not a step\n```\n2026. no"),
        3
    );
    let mut t = Transcript::new();
    t.push_user("how do I fix it?");
    t.tool_start("1", "read", "src/a.rs", r#"{"path":"src/a.rs"}"#);
    t.tool_end("1", "fn a() {}", false, 0.1);
    t.assistant_delta("1. Update the parser\n2. Add a test\n3. Run the suite\n");
    t.turn_stats(stats(outcome("answered", 0, 0)));
    let actions = t.recap_actions();
    let plan = actions
        .iter()
        .find(|a| a.label == "plan steps")
        .expect("offered");
    assert!(matches!(&plan.run, RecapRun::Draft(text) if text.contains("numbered steps")));
    // Two steps are not a plan.
    let mut short = Transcript::new();
    short.push_user("quick?");
    short.tool_start("1", "read", "a", r#"{"path":"a"}"#);
    short.tool_end("1", "x", false, 0.1);
    short.assistant_delta("1. one\n2. two\n");
    short.turn_stats(stats(None));
    assert!(
        short
            .recap_actions()
            .iter()
            .all(|a| a.label != "plan steps")
    );
}

#[test]
fn successful_turn_stays_in_place_and_details_reopen_with_the_bound_key() {
    let theme = Theme::dark();
    let ui = UiConfig::default();
    let mut context = ctx(&theme, &ui);
    let mut t = Transcript::new();
    t.push_user("Read this");
    t.notice("Omni", "Strategy: focused");
    t.notice("Notice", "Active runtime limits: model=example.");
    t.notice("Notice", "Workspace VCS: main, 2 changed");
    t.notice("Background", "Workspace VCS: worker checkout");
    t.notice("Background", "build failed");
    t.notice("Notice", "mcp `demo`: connected but offers no tools");
    t.notice(
        "Notice",
        "6 other Dial session(s) active in this checkout. /peers lists scopes and messaging ids.",
    );
    t.notice("Notice", "mcp `demo`: failed to connect");
    t.tool_start("r", "read", "sample.py", r#"{"path":"sample.py"}"#);
    t.tool_end("r", "contents", false, 0.1);
    t.assistant_delta("The answer");
    t.turn_stats(stats(Some(TurnOutcome {
        status: "completed".into(),
        handoff: vec!["Main model attempts: 1 remote".into()],
        disclosure: super::super::Disclosure::Routine,
        ..TurnOutcome::default()
    })));
    t.finish_turn();
    let compact = plain(&t.all_rows(80, &context));
    let answer = compact
        .iter()
        .position(|line| line.contains("The answer"))
        .unwrap();
    let footer: Vec<_> = compact[answer + 1..]
        .iter()
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert_eq!(footer.len(), 1, "{compact:?}");
    assert!(footer[0].contains("1 action") && footer[0].contains("Ctrl+O details"));
    assert!(compact.join(" ").contains("failed to connect"));
    assert!(compact.join(" ").contains("build failed"));
    context.tools_expanded = true;
    let expanded = plain(&t.all_rows(80, &context)).join(" ");
    for detail in [
        "Strategy:",
        "Active runtime limits:",
        "Workspace VCS: main",
        "worker checkout",
        "offers no tools",
        "other Dial session(s)",
        "Main model attempts:",
    ] {
        assert!(
            expanded.contains(detail) && !compact.join(" ").contains(detail),
            "{detail}"
        );
    }
    context.tools_expanded = false;
    context.expand_key = "Alt+O";
    assert!(
        plain(&t.all_rows(80, &context))
            .join(" ")
            .contains("Alt+O details")
    );
    context.expand_key = "";
    assert!(
        plain(&t.all_rows(80, &context))
            .join(" ")
            .contains("Main model attempts:")
    );
}

#[test]
fn summary_preserves_verification_and_undo_boundaries() {
    let theme = Theme::dark();
    let ui = UiConfig::default();
    let context = ctx(&theme, &ui);
    let recap = did_work();
    let mut result = outcome("completed", 1, 0).unwrap();
    result.disclosure = super::super::Disclosure::OutsideUndo;
    result
        .handoff
        .push("Outside /undo: 1 shell command may have changed files".into());
    for check in [
        ReceiptCheck::Passed,
        ReceiptCheck::Unverified,
        ReceiptCheck::Failed,
        ReceiptCheck::Stale,
    ] {
        result.receipt = Some(super::super::TurnReceipt {
            paths: vec!["sample.py".into()],
            check,
            check_label: "1 check passed".into(),
            check_target: None,
        });
        let turn = stats(Some(result.clone()));
        let rows = summary(&turn, &recap, 90, &context);
        if matches!(check, ReceiptCheck::Failed | ReceiptCheck::Stale) {
            assert!(rows.is_none());
        } else {
            let lines = plain(&rows.unwrap());
            assert_eq!(lines.len(), 1);
            assert!(lines[0].contains("outside /undo") && lines[0].contains("1 file changed"));
            assert_eq!(
                lines[0].contains("unverified"),
                check == ReceiptCheck::Unverified
            );
            assert_eq!(
                lines[0].contains("1 check passed"),
                check == ReceiptCheck::Passed
            );
            assert!(summary(&turn, &recap, 16, &context).is_none());
        }
    }
    result.receipt = None;
    result.disclosure = super::super::Disclosure::Attention;
    result.handoff.push("Effects: unknown".into());
    assert!(summary(&stats(Some(result)), &recap, 90, &context).is_none());
}
