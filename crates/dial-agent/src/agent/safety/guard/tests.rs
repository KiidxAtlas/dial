use super::*;
use serde_json::json;

fn call(name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        id: "1".into(),
        name: name.into(),
        arguments: args,
        malformed_arguments: false,
    }
}

fn reply(text: &str, calls: Vec<ToolCall>) -> Reply {
    Reply {
        text: text.into(),
        tool_calls: calls,
        finish_reason: "length".into(),
        prompt_tokens: None,
        completion_tokens: None,
        ..Default::default()
    }
}

#[test]
fn equivalent_simple_shell_spellings_share_a_fingerprint() {
    let first = call(
        "bash",
        json!({"command":"cargo test --offline", "timeout":10}),
    );
    let second = call(
        "bash",
        json!({"command":"  cargo   'test'   --offline  ", "timeout":30}),
    );
    assert_eq!(normalized_arguments(&first), normalized_arguments(&second));
    assert_eq!(first.arguments["command"], "cargo test --offline");
    for command in ["echo *", "echo '$HOME'", "echo a && echo b", "echo \\*"] {
        let raw = call("bash", json!({"command":command}));
        assert_eq!(normalized_arguments(&raw)["command"], command);
    }
    let different = call("bash", json!({"command":"cargo test --offline other_test"}));
    assert_ne!(
        normalized_arguments(&first),
        normalized_arguments(&different)
    );
}

#[test]
fn paraphrased_verification_promises_get_feedback_without_a_wording_only_stop() {
    let mut guard = NarrationGuard::default();
    for (index, text) in [
        "I'll verify the result.",
        "Next I will run the check.",
        "Now I will test the change.",
    ]
    .iter()
    .enumerate()
    {
        let result = guard.observe(&reply(
            text,
            vec![call("read", json!({"path":index.to_string()}))],
        ));
        assert_eq!(result.is_some(), index == 2);
    }
    guard.progress();
    assert!(
        guard
            .observe(&reply(
                "I'll check a changed source.",
                vec![call("read", json!({"path":"new"}))]
            ))
            .is_none()
    );
}

#[test]
fn narration_recovery_recurs_until_real_progress() {
    let mut guard = NarrationGuard::default();
    let response = reply(
        "I'll verify the result.",
        vec![call("read", json!({"path":"a"}))],
    );
    for round in 1..=9 {
        assert_eq!(guard.observe(&response).is_some(), round % 3 == 0);
    }
    guard.progress();
    assert!(guard.observe(&response).is_none());
}

#[test]
fn fulfilled_inspection_and_verification_promises_do_not_trigger_repeated_promise() {
    let mut guard = NarrationGuard::default();
    for (index, text) in [
        "I'll inspect the engine module.",
        "Next I will read the guard file.",
        "Now I will search the callers.",
    ]
    .iter()
    .enumerate()
    {
        assert!(
            guard
                .observe(&reply(
                    text,
                    vec![call("read", json!({"path": format!("file-{index}.rs")}))],
                ))
                .is_none(),
            "announcing inspection while reading is not an unfulfilled promise"
        );
    }
    for text in [
        "I'll verify the change.",
        "Next I will run the test suite.",
        "Now I will check the build.",
    ] {
        assert!(
            guard
                .observe(&reply(text, vec![call("verify", json!({}))]))
                .is_none(),
            "announcing verification while invoking verify is not an unfulfilled promise"
        );
    }
    // Promising inspection while only updating todo bookkeeping still triggers after 3 rounds.
    for round in 1..=3 {
        let notice = guard.observe(&reply(
            "I'll inspect the source files next.",
            vec![call("todo", json!({"op": "view"}))],
        ));
        assert_eq!(notice.is_some(), round == 3);
    }
}

#[test]
fn cosmetic_arguments_do_not_disguise_failures_but_payloads_do() {
    let mut guard = RepeatGuard::default();
    for n in 0..FAILURE_LIMIT {
        let retry = call(
            "bash",
            json!({"command":"false", "timeout":n+1, "i":n.to_string(), "_intent":n.to_string()}),
        );
        let advice = guard.observe(&retry, true).unwrap_or_default();
        assert_eq!(advice.contains("Escalation"), n + 1 == FAILURE_LIMIT);
    }
    let original = call("write", json!({"path":"a", "content":{"i":"first"}}));
    let changed = call("write", json!({"path":"a", "content":{"i":"different"}}));
    assert_ne!(
        normalized_arguments(&original),
        normalized_arguments(&changed)
    );
    let changed = call("bash", json!({"command":"true"}));
    assert!(guard.observe(&changed, false).is_none());
}

#[test]
fn clipping_keeps_both_ends_and_reports_what_was_dropped() {
    let body: String = (0..2000).map(|i| format!("line {i}\n")).collect();
    let out = clip_middle(&body, 4000);
    assert!(
        out.starts_with("line 0\n") && out.ends_with("line 1999\n"),
        "{out}"
    );
    assert!(
        out.contains("bytes omitted from the middle")
            && out.contains(&format!("of {} bytes", body.len()))
    );
    assert!(out.len() < 4300, "{}", out.len());
    assert_eq!(clip_middle("short", 4000), "short");
    // Multi-byte text is never split mid-character.
    let wide = "é".repeat(5000);
    assert!(clip_middle(&wide, 1001).is_char_boundary(0));
}

#[test]
fn utf8_middle_clipping_rounds_the_head_down_and_tail_up() {
    let text = "🦀".repeat(10);
    for (max, head_chars, tail_chars) in [(0, 0, 0), (1, 0, 0), (5, 0, 1), (13, 1, 2)] {
        let out = clip_middle(&text, max);
        let (head, rest) = out.split_once('\n').unwrap();
        let (notice, tail) = rest.split_once('\n').unwrap();
        assert_eq!(head, "🦀".repeat(head_chars), "max {max}");
        assert_eq!(tail, "🦀".repeat(tail_chars), "max {max}");
        let omitted = text.len() - head.len() - tail.len();
        assert!(notice.contains(&format!("{omitted} of 40 bytes omitted")));
        assert_eq!(clip_evidence(&text, max), out, "max {max}");
    }
}

#[test]
fn utf8_evidence_clipping_keeps_diagnostics_and_rounds_tail_down() {
    let text = format!("{}\nerror: broken\n{}", "🦀".repeat(100), "🦀".repeat(100));
    for (max, tail_chars) in [(80, 10), (83, 11)] {
        let out = clip_evidence(&text, max);
        let (head, _) = out.split_once('\n').unwrap();
        let (_, tail) = out.rsplit_once('\n').unwrap();
        assert_eq!(head, "🦀".repeat(5), "max {max}");
        assert_eq!(tail, "🦀".repeat(tail_chars), "max {max}");
        assert!(out.contains("1 diagnostic line(s)"), "{out}");
        assert!(out.contains("\nerror: broken\n"), "{out}");
    }
}

#[test]
fn evidence_clipping_keeps_middle_diagnostics_and_stays_bounded() {
    let noise = |n: usize| {
        (0..n)
            .map(|i| format!("   Compiling crate-{i} v0.1.0\n"))
            .collect::<String>()
    };
    let log = format!(
        "{}error[E0425]: cannot find value `x`\n  --> src/main.rs:3:5\n{}error: could not compile\n",
        noise(400),
        noise(400)
    );
    let out = clip_evidence(&log, 4000);
    assert!(
        out.contains("2 diagnostic line(s)")
            && out.contains("error[E0425]: cannot find value `x`\n  --> src/main.rs:3:5\n"),
        "{out}"
    );
    assert!(
        out.ends_with("error: could not compile\n") && out.len() < 4300,
        "{}",
        out.len()
    );
    // Without diagnostics it is plain head-and-tail clipping.
    let plain = noise(800);
    assert_eq!(clip_evidence(&plain, 4000), clip_middle(&plain, 4000));
    assert_eq!(clip_evidence("short", 4000), "short");
}

#[test]
fn the_same_failing_call_is_flagged_on_its_third_repeat_only() {
    let mut guard = RepeatGuard::default();
    let same = call(
        "edit",
        json!({"path": "a", "old_string": "x", "new_string": "y"}),
    );
    assert!(guard.observe(&same, true).is_none());
    assert!(guard.observe(&same, true).is_none());
    let advice = guard.observe(&same, true).expect("third identical failure");
    assert!(advice.contains("failed 3 times") && advice.contains("same arguments"));
    assert!(guard.observe(&same, true).unwrap().contains("4 times"));
    // Other calls do not erase a failure history; success for the exact call does.
    let changed = call(
        "edit",
        json!({"path": "a", "old_string": "x2", "new_string": "y"}),
    );
    assert!(guard.observe(&changed, true).is_none());
    assert!(guard.observe(&same, true).unwrap().contains("5 times"));
    assert!(guard.observe(&same, true).unwrap().contains("6 times"));
    assert!(guard.observe(&same, false).is_none());
    assert!(guard.observe(&same, true).is_none() && guard.observe(&same, true).is_none());
}

#[test]
fn identical_failures_escalate_at_each_multiple_without_ending_the_turn() {
    let mut guard = RepeatGuard::default();
    let same = call("bash", json!({"command":"false"}));
    let texts: Vec<String> = (0..12).filter_map(|_| guard.observe(&same, true)).collect();
    // Guidance starts at the third failure; escalation comes at 4, 8 and 12 failures.
    let escalated: Vec<usize> = texts
        .iter()
        .enumerate()
        .filter(|(_, text)| text.contains("Escalation"))
        .map(|(index, _)| index)
        .collect();
    assert_eq!((texts.len(), escalated), (10, vec![1, 5, 9]));
    assert!(texts[9].contains("failed 12 times") && texts[9].contains("`bash`"));
}

#[test]
fn failed_reads_warn_immediately_and_allow_corrected_calls() {
    let mut guard = RepeatGuard::default();
    let malformed = call("read", json!({"path":"src/a.rs:25- fifty"}));
    assert!(
        guard
            .observe(&malformed, true)
            .unwrap()
            .contains("Read recovery")
    );
    // Failed reads get recovery guidance on every failure; they never escalate into a stop.
    let other = call("read", json!({"path":"src/b.rs:1-20"}));
    assert!(guard.observe(&other, false).is_none());
    assert!(
        guard
            .observe(&malformed, true)
            .unwrap()
            .contains("Read recovery")
    );
    let corrected = call("read", json!({"path":"src/a.rs:25-50"}));
    assert!(
        guard
            .observe(&corrected, true)
            .unwrap()
            .contains("Read recovery")
    );
    assert!(guard.observe(&malformed, false).is_none());
}

#[test]
fn repeated_narration_warns_periodically_despite_different_calls_and_whitespace() {
    let mut guard = NarrationGuard::default();
    let text = "I can see the current version. Let me verify the current state and check the UI header integration.";
    for n in 0..6 {
        let text = if n % 2 == 0 {
            text.to_owned()
        } else {
            text.replace(' ', "\n")
        };
        let r = reply(
            &text,
            vec![call("read", json!({"path":format!("source-{n}")}))],
        );
        assert_eq!(guard.observe(&r).is_some(), n % 3 == 2);
    }
    assert!(guard.observe(&reply(text, vec![])).is_none());
    assert!(
        guard
            .observe(&reply("Checking.", vec![call("read", json!({}))]))
            .is_none()
    );
    for n in 0..100 {
        let r = reply(
            &format!("{text} Unique explanation {n}."),
            vec![call("read", json!({}))],
        );
        assert!(guard.observe(&r).is_none());
    }
    assert_eq!(guard.seen.len(), 32);
}

#[test]
fn a_length_stop_first_asks_for_a_bigger_budget_that_fits_the_context() {
    let r = reply("", vec![]);
    assert_eq!(
        recover_from_length(4096, 32768, 2000, None, &r, 0),
        LengthAction::Retry { max_tokens: 8192 }
    );
    assert_eq!(
        recover_from_length(8192, 32768, 2000, None, &r, 0),
        LengthAction::Retry { max_tokens: 16384 }
    );
    // Never more than the window can spare after the prompt.
    assert_eq!(
        recover_from_length(8192, 32768, 20000, None, &r, 0),
        LengthAction::Retry { max_tokens: 11744 }
    );
    // Without a stated model maximum, the conservative default ceiling applies.
    assert_eq!(
        recover_from_length(20000, 65536, 100, None, &r, 0),
        LengthAction::Retry { max_tokens: 32768 }
    );
}

#[test]
fn a_stated_model_output_maximum_replaces_the_default_ceiling() {
    let r = reply("", vec![]);
    // A larger stated maximum lets one call grow past the unstated default.
    assert_eq!(
        recover_from_length(32768, 400_000, 1000, Some(128_000), &r, 0),
        LengthAction::Retry { max_tokens: 65536 }
    );
    assert_eq!(
        recover_from_length(65536, 400_000, 1000, Some(128_000), &r, 0),
        LengthAction::Retry {
            max_tokens: 128_000
        }
    );
    // A smaller stated maximum is never exceeded.
    assert_eq!(
        recover_from_length(4096, 200_000, 1000, Some(8192), &r, 0),
        LengthAction::Retry { max_tokens: 8192 }
    );
    assert!(matches!(
        recover_from_length(8192, 200_000, 1000, Some(8192), &r, 0),
        LengthAction::Nudge { .. }
    ));
}

#[test]
fn a_cut_off_call_is_told_the_limit_and_why_it_cannot_grow() {
    let cut = reply("", vec![call("write", json!({}))]);
    let message = |current, window, model_max| match recover_from_length(
        current, window, 1000, model_max, &cut, 0,
    ) {
        LengthAction::Nudge {
            partial: None,
            message,
        } => message,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        message(128_000, 400_000, Some(128_000)),
        "Your last tool call was cut off at the 128000-token output limit, the most this model allows; nothing ran."
    );
    assert!(
        message(32768, 400_000, None)
            .contains("the most Dial requests when the model states no output maximum")
    );
    assert!(
        message(8192, 8192, Some(128_000))
            .contains("the most the remaining context window leaves room for")
    );
}

#[test]
fn without_room_to_grow_the_model_is_nudged_then_escalated_never_ended() {
    let spent = recover_from_length(8192, 8192, 6000, None, &reply("", vec![]), 0);
    assert!(
        matches!(&spent, LengthAction::Nudge { partial: None, message } if message.contains("Think less") && !message.contains("Escalation")),
        "{spent:?}"
    );
    let partial = recover_from_length(8192, 8192, 6000, None, &reply("The answer is", vec![]), 0);
    assert!(
        matches!(&partial, LengthAction::Nudge { partial: Some(p), .. } if p == "The answer is"),
        "{partial:?}"
    );
    let cut_call = recover_from_length(
        8192,
        8192,
        6000,
        None,
        &reply("", vec![call("write", json!({}))]),
        1,
    );
    assert!(
        matches!(&cut_call, LengthAction::Nudge { partial: None, message }
            if message.contains("nothing ran")
                && !message.contains("edit")
                && !message.contains("parts")),
        "{cut_call:?}"
    );
    match recover_from_length(
        8192,
        8192,
        6000,
        None,
        &reply("", vec![]),
        MAX_LENGTH_NUDGES,
    ) {
        LengthAction::Nudge { message, .. } => {
            assert!(
                message.contains("Escalation")
                    && message.contains("8192 tokens")
                    && message.contains("Think less")
                    && !message.contains("parts")
            )
        }
        other => panic!("{other:?}"),
    }
}
#[test]
fn zero_step_budget_is_unlimited() {
    let mut budget = StepBudget::new(0, 0);
    for _ in 0..100 {
        assert!(budget.begin());
    }
}

#[test]
fn unusable_replies_are_refunded_a_bounded_number_of_times() {
    let mut budget = StepBudget::new(3, 2);
    assert!(
        budget.begin() && budget.refund(),
        "a cut-off reply costs nothing"
    );
    assert!(budget.begin() && budget.refund());
    assert!(
        budget.begin() && !budget.refund(),
        "only two free retries, then it counts"
    );
    assert!(
        budget.begin() && budget.begin() && !budget.begin(),
        "three real steps were all it had"
    );
    // Evaluation runs grant no refunds: their step budget is the thing being measured.
    let mut measured = StepBudget::new(2, 0);
    assert!(measured.begin() && !measured.refund() && measured.begin() && !measured.begin());
}

#[test]
fn consumed_steps_exclude_refunds_and_server_retries() {
    let mut budget = StepBudget::new(3, 1);
    assert!(budget.begin());
    assert_eq!(budget.spent(), 1);
    assert!(budget.refund());
    assert_eq!(budget.spent(), 0);
    assert!(budget.begin());
    budget.give_back();
    assert_eq!(budget.spent(), 0);
    assert!(budget.begin());
    assert!(!budget.refund());
    assert_eq!(budget.spent(), 1);
}

#[test]
fn steps_given_back_without_a_reply_are_bounded_but_replies_reset_the_bound() {
    let mut budget = StepBudget::new(0, 0);
    for _ in 0..StepBudget::MAX_STEPS_WITHOUT_REPLY {
        assert!(budget.begin());
        budget.give_back();
        assert!(!budget.stalled_without_reply());
    }
    assert!(budget.begin());
    assert!(budget.stalled_without_reply());
    assert_eq!(budget.spent(), 1, "give_back still refunds every step");
    budget.replied();
    assert!(!budget.stalled_without_reply());
    // A productive turn receives a reply in every step and is never cut off by the watchdog.
    for _ in 0..1000 {
        assert!(budget.begin());
        budget.replied();
    }
    assert!(!budget.stalled_without_reply());
}

#[test]
fn zero_step_budget_is_unlimited_but_refunds_remain_bounded() {
    let mut budget = StepBudget::new(0, 2);
    for _ in 0..100 {
        assert!(budget.begin());
    }
    assert!(budget.refund() && budget.refund() && !budget.refund());
    budget.spent = u32::MAX;
    assert!(budget.begin());
    assert_eq!(budget.spent, u32::MAX);
    assert!(budget.begin());
    let h = crate::config::types::Harness {
        max_steps: 0,
        ..Default::default()
    };
    assert_eq!(h.capped_steps(24), 24);
    assert_eq!(h.capped_steps(8), 8);
    assert_eq!(
        crate::config::types::Harness { max_steps: 2, ..h }.capped_steps(24),
        2
    );
}

#[test]
fn a_tool_that_keeps_failing_with_different_arguments_is_warned_then_escalated() {
    let mut guard = StallGuard::default();
    let edit = |n: u32| {
        call(
            "edit",
            json!({"path": "a.rs", "old_string": format!("guess {n}"), "new_string": "x"}),
        )
    };
    for n in 1..5 {
        assert!(
            matches!(guard.call(&edit(n), true), Stall::None),
            "failure {n}"
        );
    }
    let Stall::Warn(advice) = guard.call(&edit(5), true) else {
        panic!("warns at the fifth")
    };
    assert!(advice.contains("`edit`") && advice.contains("5 times in a row"));
    for n in 6..10 {
        assert!(
            matches!(guard.call(&edit(n), true), Stall::None),
            "warns once, not every time"
        );
    }
    let Stall::Warn(text) = guard.call(&edit(10), true) else {
        panic!("escalates at the tenth")
    };
    assert!(text.contains("`edit`") && text.contains("10 times") && text.contains("Escalation"));
}

#[test]
fn escalation_names_the_latest_failed_result_id() {
    let mut guard = StallGuard::default();
    let edit = |n: u32| ToolCall {
        id: format!("edit-{n}"),
        ..call(
            "edit",
            json!({"path": "a.rs", "old_string": format!("guess {n}"), "new_string": "x"}),
        )
    };
    for n in 1..10 {
        guard.call(&edit(n), true);
    }
    let Stall::Warn(text) = guard.call(&edit(10), true) else {
        panic!("escalates at the tenth")
    };
    assert!(text.contains("tool_call_id `edit-10`"), "{text}");
    assert!(!text.contains("tool_call_id `edit-9`"), "{text}");
}

#[test]
fn a_success_of_that_tool_resets_it_and_other_tools_do_not() {
    let mut guard = StallGuard::default();
    let edit = || {
        call(
            "edit",
            json!({"path": "a", "old_string": "x", "new_string": "y"}),
        )
    };
    for _ in 0..4 {
        assert!(matches!(guard.call(&edit(), true), Stall::None));
    }
    // Reading a file in between does not clear an edit streak: that is the read-guess-read-guess loop.
    assert!(matches!(
        guard.call(&call("read", json!({"path": "a"})), false),
        Stall::None
    ));
    assert!(matches!(guard.call(&edit(), true), Stall::Warn(_)));
    assert!(matches!(guard.call(&edit(), false), Stall::None));
    for _ in 0..4 {
        assert!(
            matches!(guard.call(&edit(), true), Stall::None),
            "a fresh streak"
        );
    }
}

#[test]
fn a_failing_shell_command_is_task_feedback_not_a_stalled_call() {
    let mut guard = StallGuard::default();
    for n in 0..30 {
        assert!(matches!(
            guard.call(
                &call("bash", json!({"command": format!("cargo test {n}")})),
                true
            ),
            Stall::None
        ));
    }
}

#[test]
fn rounds_where_every_call_failed_are_counted_and_any_success_clears_them() {
    let mut guard = StallGuard::default();
    for round in 1..4 {
        assert!(matches!(guard.round(true), Stall::None), "round {round}");
    }
    let Stall::Warn(advice) = guard.round(true) else {
        panic!("warns at the fourth")
    };
    assert!(advice.contains("4 rounds"));
    assert!(matches!(guard.round(false), Stall::None));
    for _ in 0..7 {
        assert!(matches!(guard.round(true), Stall::None | Stall::Warn(_)));
    }
    assert!(
        matches!(guard.round(true), Stall::Warn(_)),
        "eight in a row"
    );
}

fn ok_output() -> crate::runtime::tool_output::ToolOutput {
    crate::runtime::tool_output::ToolOutput::ok("done".into())
}

fn shell(command: &str) -> ToolCall {
    call("bash", json!({ "command": command }))
}

#[test]
fn a_rerun_of_an_unchanged_command_is_pointed_at_its_earlier_result() {
    let mut pace = PaceGuard::default();
    assert!(
        pace.call(&shell("make lint 2>&1 | tail -15"), &ok_output())
            .is_none()
    );
    // Reading files changes nothing, so the first result is still current.
    assert!(
        pace.call(&call("read", json!({"path": "Makefile"})), &ok_output())
            .is_none()
    );
    let advice = pace
        .call(&shell("make lint 2>&1 | tail -15"), &ok_output())
        .expect("unchanged rerun is flagged");
    assert!(advice.contains("make lint"), "{advice}");
}

#[test]
fn a_rerun_after_the_project_may_have_changed_is_not_flagged() {
    let mut pace = PaceGuard::default();
    pace.call(&shell("cargo clippy --all-targets"), &ok_output());
    pace.call(&call("edit", json!({})), &ok_output());
    assert!(
        pace.call(&shell("cargo clippy --all-targets"), &ok_output())
            .is_none()
    );
    pace.call(&shell("cargo fmt"), &ok_output());
    assert!(
        pace.call(&shell("cargo clippy --all-targets"), &ok_output())
            .is_none(),
        "a command that may have written files resets what counts as current"
    );
}

#[test]
fn only_complete_runs_of_scannable_commands_are_remembered() {
    let mut pace = PaceGuard::default();
    let timed_out = ok_output().with_status(crate::tools::ToolStatus::Timeout);
    pace.call(&shell("cargo test"), &timed_out);
    assert!(pace.call(&shell("cargo test"), &ok_output()).is_none());
    // Substitution cannot be scanned, so it is never matched.
    pace.call(&shell("echo $(date)"), &ok_output());
    assert!(pace.call(&shell("echo $(date)"), &ok_output()).is_none());
}

#[test]
fn repeated_directory_and_variable_prefixes_are_not_reruns() {
    let mut pace = PaceGuard::default();
    pace.call(&shell("cd crates/x && ls"), &ok_output());
    assert!(
        pace.call(&shell("cd crates/x && git status"), &ok_output())
            .is_none(),
        "a shared `cd` prefix is not a repeated command"
    );
    // The real command repeated after the same prefix is still flagged.
    assert!(
        pace.call(&shell("cd crates/x && git status"), &ok_output())
            .unwrap()
            .contains("`cd crates/x && git status`")
    );
    pace.call(&shell("export RUST_LOG=debug; ls src"), &ok_output());
    assert!(
        pace.call(&shell("export RUST_LOG=debug; ls docs"), &ok_output())
            .is_none()
    );
    pace.call(&shell("A=1 && ls lib"), &ok_output());
    assert!(pace.call(&shell("A=1 && ls bin"), &ok_output()).is_none());
    assert!(!only_sets_shell_state("cargo test"));
    assert!(!only_sets_shell_state("A=1 cargo test"));
}

#[test]
fn pace_does_not_confuse_different_pipeline_projections_or_shared_separators() {
    for (first, second) in [
        ("ls /app/logs/ | head -5", "ls /app/logs/ | wc -l"),
        ("ls /app/logs/ | head -5", "ls /app/logs/"),
        ("ls /app/logs/", "ls /app/logs/ | wc -l"),
        ("ls debian/patches; echo '---'", "ls src; echo '---'"),
        ("printf '---'; ls src", "printf '---'; ls docs"),
        ("cd src && ls", "cd docs && ls"),
        ("A=1 cargo test", "A=2 cargo test"),
    ] {
        let mut pace = PaceGuard::default();
        assert!(pace.call(&shell(first), &ok_output()).is_none());
        assert!(
            pace.call(&shell(second), &ok_output()).is_none(),
            "{second:?} is not a redundant execution of {first:?}"
        );
    }
}

#[test]
fn pace_never_suggests_reusing_output_from_incomplete_processes() {
    use crate::runtime::execution::ProcessOutcome;
    for (started, output_complete, cancelled, timed_out) in [
        (false, false, false, false),
        (true, false, false, false),
        (true, true, true, false),
        (true, true, false, true),
    ] {
        let process = ProcessOutcome {
            started,
            output_complete,
            cancelled,
            timed_out,
            exit_code: Some(0),
            signal: None,
        };
        let mut pace = PaceGuard::default();
        let mut output = ok_output();
        output.execution.process = Some(process);
        pace.call(&shell("ls src"), &output);
        assert!(pace.call(&shell("ls src"), &ok_output()).is_none());
    }
}

#[test]
fn a_repeated_state_changing_command_is_not_called_current() {
    let mut pace = PaceGuard::default();
    // Seen in a benchmark run: an install retried after `apt-get update`, and a new patch loop
    // sharing only its closing `done` with an earlier loop, were both told their earlier result
    // was still current.
    pace.call(&shell("apt-get install -y xz-utils"), &ok_output());
    assert!(
        pace.call(
            &shell("apt-get update -qq && apt-get install -y xz-utils"),
            &ok_output()
        )
        .is_none()
    );
    pace.call(&shell("for f in a b; do cat $f; done"), &ok_output());
    assert!(
        pace.call(
            &shell("for p in c d; do patch -p1 < $p; done"),
            &ok_output()
        )
        .is_none()
    );
    // A read-only rerun is still flagged.
    pace.call(&shell("ls src"), &ok_output());
    assert!(pace.call(&shell("ls src"), &ok_output()).is_some());
}

#[test]
fn a_long_run_of_single_lookups_is_told_each_streak_interval_to_batch() {
    let mut pace = PaceGuard::default();
    let lookup = [call("read", json!({"path": "a"}))];
    for round in 1..SERIAL_WARN {
        assert!(pace.round(&lookup).is_none(), "round {round}");
    }
    assert!(pace.round(&lookup).unwrap().contains("one response"));
    // The route may narrow between finishing a round and preparing its follow-up.
    assert!(pace.lookup_advice(true, false).is_none());
    let single = pace.lookup_advice(true, true).unwrap();
    assert!(single.contains(crate::agent::prompts::recovery::KNOWN_READ_TARGETS));
    assert!(!single.contains(crate::agent::prompts::recovery::KNOWN_LOOKUPS));
    // An ignored nudge repeats after another interval rather than going silent.
    for _ in 1..SERIAL_WARN {
        assert!(pace.round(&lookup).is_none());
    }
    assert!(pace.round(&lookup).is_some());
    // Bookkeeping beside a lone lookup does not make it a batch.
    let with_todo = [call("todo", json!({"op": "view"})), lookup[0].clone()];
    for _ in 1..SERIAL_WARN {
        assert!(pace.round(&with_todo).is_none());
    }
    assert!(pace.round(&with_todo).is_some());
    // A real batch or a change of kind starts the count over.
    let batch = [lookup[0].clone(), call("grep", json!({"pattern": "x"}))];
    assert!(pace.round(&batch).is_none());
    for _ in 1..SERIAL_WARN {
        assert!(pace.round(&lookup).is_none());
    }
    assert!(pace.round(&lookup).is_some());
    // Count requested evidence targets, not wrapper calls. Different slices of the
    // same file are real independent targets; repeating a selector is not batching.
    for (tool, args, expect_advice) in [
        ("read", json!({"paths":["a", "b"]}), false),
        ("read", json!({"paths":["a:1-5", "a:20-30"]}), false),
        ("read", json!({"paths":["a"]}), true),
        ("read", json!({"paths":["a", "a"]}), true),
        (
            "grep",
            json!({"path":"src; tests", "pattern":"Widget"}),
            false,
        ),
        (
            "glob",
            json!({"pattern":"*.rs", "cursor":"previous-page"}),
            false,
        ),
    ] {
        let mut pace = PaceGuard::default();
        for _ in 1..SERIAL_WARN {
            assert!(pace.round(&lookup).is_none());
        }
        let advice = pace.round(&[call(tool, args.clone())]);
        assert_eq!(advice.is_some(), expect_advice, "{tool} {args}");
        assert!(pace.round(&lookup).is_none());
    }
    let write = [call("edit", json!({}))];
    for _ in 0..SERIAL_WARN * 2 {
        assert!(pace.round(&write).is_none());
    }
}

#[test]
fn a_lone_edit_followed_again_by_a_lone_edit_or_check_is_told_to_send_them_together() {
    let edit = [call("edit", json!({"path": "a"}))];
    let check = [call("bash", json!({"command": "cargo test"}))];
    let lookup = [call("read", json!({"path": "a"}))];
    let mut pace = PaceGuard::default();
    // One fix and its check is not a habit; the second such pair is.
    for round in [&edit, &check, &edit] {
        pace.observe_round(round, true);
        assert!(pace.split_advice(false).is_none());
    }
    pace.observe_round(&check, true);
    let advice = pace.split_advice(false).unwrap();
    assert!(advice.starts_with("[2 single edits"), "{advice}");
    assert!(advice.contains(crate::agent::prompts::recovery::SPLIT_EDITS));
    // A route limited to one call cannot act on it, and it is not repeated on later requests.
    assert!(pace.split_advice(true).is_none());
    pace.observe_round(&lookup, true);
    assert!(pace.split_advice(false).is_none());
    // Consecutive lone edits count the same way; a check after a lookup does not.
    let mut pace = PaceGuard::default();
    for round in [&edit, &edit, &lookup, &check] {
        pace.observe_round(round, true);
        assert!(pace.split_advice(false).is_none());
    }
    pace.observe_round(&edit, true);
    pace.observe_round(&edit, true);
    assert!(pace.split_advice(false).is_some());
    // A failed edit's follow-on needed the failure, a batch shows the habit is not fixed, and
    // an empty round starts over.
    for reset in [&[edit[0].clone(), check[0].clone()][..], &[][..]] {
        let mut pace = PaceGuard::default();
        pace.observe_round(&edit, true);
        pace.observe_round(&check, true);
        pace.observe_round(reset, true);
        pace.observe_round(&edit, true);
        pace.observe_round(&check, true);
        assert!(pace.split_advice(false).is_none());
    }
    let mut pace = PaceGuard::default();
    pace.observe_round(&edit, true);
    pace.observe_round(&check, true);
    pace.observe_round(&edit, false);
    pace.observe_round(&edit, true);
    assert!(pace.split_advice(false).is_none());
    // Bookkeeping beside the lone call does not make it a batch.
    let mut pace = PaceGuard::default();
    let with_todo = [call("todo", json!({"op": "done"})), check[0].clone()];
    for round in [&edit[..], &check, &edit, &with_todo] {
        pace.observe_round(round, true);
    }
    assert!(pace.split_advice(false).is_some());
}

#[test]
fn consecutive_lone_shell_commands_are_advised_to_chain() {
    let build = [call("bash", json!({"command": "cargo build"}))];
    let lookup = [call("bash", json!({"command": "ls"}))];
    let read = [call("read", json!({"path": "a"}))];
    let mut pace = PaceGuard::default();
    for _ in 0..2 {
        pace.observe_round(&build, true);
        assert!(pace.shell_advice(false).is_none());
    }
    pace.observe_round(&build, true);
    let advice = pace.shell_advice(false).unwrap();
    assert!(advice.starts_with("[3 responses in a row"), "{advice}");
    assert!(advice.contains(crate::agent::prompts::recovery::SPLIT_SHELL));
    assert!(pace.shell_advice(true).is_none());
    // A batch, another tool or a read-only shell lookup ends the streak.
    for reset in [&[build[0].clone(), build[0].clone()][..], &read, &lookup] {
        let mut pace = PaceGuard::default();
        pace.observe_round(&build, true);
        pace.observe_round(&build, true);
        pace.observe_round(reset, true);
        pace.observe_round(&build, true);
        assert!(pace.shell_advice(false).is_none());
    }
}

#[test]
fn repeated_edits_to_one_file_without_a_passing_check_are_flagged_and_reset_by_one() {
    let mut guard = EditChurnGuard::default();
    let lib = vec!["src/lib.rs".to_owned()];
    for _ in 1..EDIT_CHURN_WARN {
        assert!(guard.observe(&lib, false).is_none());
    }
    // Edits to other files and calls that change nothing do not count toward `src/lib.rs`.
    assert!(guard.observe(&["src/main.rs".to_owned()], false).is_none());
    assert!(guard.observe(&[], false).is_none());
    let advice = guard.observe(&lib, false).expect("third edit is churn");
    assert!(advice.contains("`src/lib.rs` (3 edits)"), "{advice}");
    assert!(
        guard.observe(&lib, false).is_none(),
        "repeats only at multiples"
    );
    // A passing check is progress: every count starts again.
    assert!(guard.observe(&[], true).is_none());
    for _ in 1..EDIT_CHURN_WARN {
        assert!(guard.observe(&lib, false).is_none());
    }
    assert!(guard.observe(&lib, false).is_some());
}

#[test]
fn one_call_touching_a_path_twice_counts_once() {
    let mut guard = EditChurnGuard::default();
    let twice = vec!["a.rs".to_owned(), "a.rs".to_owned()];
    for _ in 1..EDIT_CHURN_WARN {
        assert!(guard.observe(&twice, false).is_none());
    }
    assert!(guard.observe(&twice, false).is_some());
}

#[test]
fn a_scoped_check_does_not_release_other_repeated_rewrites() {
    let mut guard = EditChurnGuard::default();
    for _ in 0..3 {
        guard.observe(&["encoder.c".into(), "decoder.c".into()], false);
    }
    guard.checked_paths(&["encoder.c".into()]);
    assert!(guard.rewrite_rejection("encoder.c", 10000).is_none());
    assert!(guard.rewrite_rejection("decoder.c", 10000).is_some());
}

#[test]
fn unverified_churn_withholds_large_rewrites_but_preserves_focused_repairs() {
    let mut guard = EditChurnGuard::default();
    for _ in 0..3 {
        guard.observe(&["encoder.c".into()], false);
    }
    assert!(guard.rewrite_rejection("encoder.c", 4096).is_some());
    assert!(guard.rewrite_rejection("encoder.c", 4095).is_none());
    assert!(guard.rewrite_rejection("other.c", 10000).is_none());
    guard.observe(&[], false);
    assert!(
        guard.rewrite_rejection("encoder.c", 10000).is_some(),
        "an unsuccessful check does not certify the implementation"
    );
    guard.observe(&[], true);
    assert!(guard.rewrite_rejection("encoder.c", 10000).is_none());
}

#[test]
fn repeated_failed_edits_to_one_file_add_pressure_without_withholding_writes() {
    let mut guard = EditChurnGuard::default();
    for _ in 1..EDIT_CHURN_WARN {
        guard.observe_failed("src/lib.rs");
    }
    assert!(!guard.has_pressure(), "below the warning count");
    guard.observe_failed("src/lib.rs");
    assert!(guard.has_pressure(), "a repeated failed attempt is thrash");
    assert!(
        guard.rewrite_rejection("src/lib.rs", 10000).is_none(),
        "failed attempts never withhold a write"
    );
    guard.observe(&[], true);
    assert!(
        !guard.has_pressure(),
        "a passing check releases failed attempts"
    );
}

#[test]
fn probe_churn_compares_observed_evidence_not_just_code_shape() {
    use crate::runtime::{execution::ObservationKind, tool_output::ToolOutput};
    let mut guard = ProbeGuard::default();
    let mut probe = |code: &str, stdout: &str, backend: &str, checks: serde_json::Value| {
        let call = ToolCall {
            id: "p".into(),
            name: "eval".into(),
            malformed_arguments: false,
            arguments: json!({"code":code}),
        };
        let output =
            ToolOutput::structured(json!({"backend":backend,"stdout":stdout,"checks":checks}))
                .with_observation(ObservationKind::Wait, true);
        guard.observe(&call, &output)
    };
    // A repeated ordinary successful observation is not a discrepancy.
    for _ in 0..6 {
        assert!(probe("print(total)", "42", "python", json!([])).is_none());
    }
    for (index, code) in [
        "console.log(valid(1))",
        "console.debug( valid(1) );",
        "console.log( valid(1) );",
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(
            probe(code, "false", "node", json!([])).is_some(),
            index == 2
        );
    }
    for n in 0..10 {
        assert!(probe(&format!("print({n})"), "false", "python", json!([])).is_none());
    }
    for n in 0..10 {
        assert!(probe("decode(1)", &format!("mismatch: {n}"), "python", json!([])).is_none());
    }
    for (code, backend) in [
        ("a(1)", "python"),
        ("a(1)", "quickjs"),
        ("b(1)", "quickjs"),
        ("b(2)", "quickjs"),
    ] {
        for _ in 0..2 {
            assert!(probe(code, "false", backend, json!([])).is_none());
        }
    }
    let receipt = |runtime: &str, passed: bool, sha: &str| json!([{"name":"integer precision","runtime":runtime,"passed":passed,"source":{"path":"value.json","sha256":sha.repeat(64)}}]);
    assert!(probe("b(2)", "false", "quickjs", receipt("quickjs", true, "a")).is_none());
    assert!(probe("read()", "", "python", receipt("python", false, "b")).is_none());
    assert!(
        probe("parse()", "", "node", receipt("node", true, "b"))
            .unwrap()
            .contains("runtime_conflict")
    );
    assert!(probe("read()", "", "python", receipt("python", false, "b")).is_none());
    guard.clear();
}
