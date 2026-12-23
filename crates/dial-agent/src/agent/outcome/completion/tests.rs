use super::*;
use crate::agent::workflow::todo::TodoList;
use crate::runtime::tool_output::ToolOutput;

#[test]
fn missing_permission_reminder_is_interactive_and_bounded() {
    struct Interactive;
    impl crate::agent::Ui for Interactive {
        fn interactive_input(&self) -> bool {
            true
        }
    }
    crate::agent::run::tool_exposure::default_offer_tests::with_agent("", |agent| {
        let reason = "I don’t have permission to publish the report.";
        assert!(
            agent
                .permission_reminder(reason, &crate::agent::NullUi)
                .is_none()
        );
        for text in [
            "I need permission to publish. The user declined.",
            "I need permission to publish. May I?",
            "Blocked: permission denied by policy.",
            "I need permission to publish from a read-only session.",
        ] {
            assert!(
                agent.permission_reminder(text, &Interactive).is_none(),
                "{text}"
            );
        }
        assert!(agent.permission_reminder(reason, &Interactive).is_some());
        assert!(agent.permission_reminder(reason, &Interactive).is_none());
    });
}

#[test]
fn type_review_defers_delivery_once_even_after_generic_output_examination() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    with_agent("[compaction]\nenabled=false", |agent| {
        let call = crate::llm::ToolCall {
            name: "mcp__dial_desktop__types_create".into(),
            id: "save".into(),
            arguments: json!({"blueprint":{"name":"Leads"}}),
            malformed_arguments: false,
        };
        agent
            .step_checks
            .visual
            .type_result(&call, "Created", &Value::Null);
        agent.step_checks.inspection = Some((
            agent.step_checks.revision(),
            crate::agent::verify::checks::Inspection::SavedOutput,
        ));
        let mut decide = |outcome| {
            agent.completion_decision(outcome, ReplyChannel::Explicit, &mut crate::agent::NullUi)
        };
        assert!(
            matches!(decide(TurnOutcome::Completed), Decision::Continue(note) if note.contains("types_screenshot"))
        );
        assert!(matches!(
            decide(TurnOutcome::Answered),
            Decision::Incomplete(_)
        ));
        assert!(matches!(
            decide(TurnOutcome::Blocked),
            Decision::Accept(TurnOutcome::Blocked)
        ));
    });
}

#[test]
fn unattended_edits_prompt_once_then_disclose_a_missing_check() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    for checked in [false, true] {
        with_agent("[compaction]\nenabled=false", |agent| {
            agent.modes.launch.unattended = true;
            let decide = |agent: &mut crate::agent::Agent<'_>, outcome| {
                agent.completion_decision(
                    outcome,
                    ReplyChannel::Explicit,
                    &mut crate::agent::NullUi,
                )
            };
            assert!(matches!(
                decide(agent, TurnOutcome::Answered),
                Decision::Accept(_)
            ));
            agent.step_checks.mutations = 1;
            assert!(matches!(
                decide(agent, TurnOutcome::Blocked),
                Decision::Accept(_)
            ));
            let Decision::Continue(note) = decide(agent, TurnOutcome::Completed) else {
                panic!("unchecked delivery skipped review");
            };
            assert!(note.contains("independently"), "{note}");
            if checked {
                agent.step_checks.shell_check_passed = Some(agent.step_checks.revision());
            }
            let result = decide(agent, TurnOutcome::Completed);
            if checked {
                assert!(matches!(result, Decision::Accept(TurnOutcome::Completed)));
                let evidence = agent.completion_evidence(TurnOutcome::Completed);
                assert_eq!(evidence["verification_coverage"], "observed_checks_passed");
                assert_eq!(evidence["checks"]["current_shell_pass"], true);
                agent.step_checks.mutations += 1;
                let evidence = agent.completion_evidence(TurnOutcome::Incomplete);
                assert_eq!(evidence["checks"]["current_shell_pass"], false);
                assert!(matches!(
                    decide(agent, TurnOutcome::Answered),
                    Decision::Accept(TurnOutcome::Answered)
                ));
                assert_eq!(agent.disclosed_gaps().len(), 1);
            } else {
                assert!(matches!(result, Decision::Accept(TurnOutcome::Completed)));
                assert!(agent.unrun_verification_note().contains(NO_FINAL_CHECK));
                let evidence = agent.completion_evidence(TurnOutcome::Completed);
                assert_eq!(evidence["verification_coverage"], "not_observed");
                agent.step_checks.inspection = Some((
                    agent.step_checks.revision(),
                    crate::agent::verify::checks::Inspection::SavedOutput,
                ));
                assert!(matches!(
                    decide(agent, TurnOutcome::Completed),
                    Decision::Accept(_)
                ));
                assert!(!agent.disclosed_gaps().is_empty());
                assert!(agent.unrun_verification_note().is_empty());
            }
        });
    }
}

#[test]
fn a_failed_latest_check_still_withholds_unattended_completion() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    with_agent("[compaction]\nenabled=false", |agent| {
        agent.modes.launch.unattended = true;
        agent.step_checks.mutations = 1;
        let decide = |agent: &mut crate::agent::Agent<'_>| {
            agent.completion_decision(
                TurnOutcome::Completed,
                ReplyChannel::Explicit,
                &mut crate::agent::NullUi,
            )
        };
        assert!(matches!(decide(agent), Decision::Continue(_)));
        let run = |agent: &mut crate::agent::Agent<'_>, passed| {
            let revision = agent.step_checks.revision();
            agent
                .step_checks
                .shell_check_runs
                .push(("./check.sh".into(), passed, revision));
        };
        run(agent, false);
        // Neither inspecting the result nor editing after the failure answers it.
        agent.step_checks.inspection = Some((
            agent.step_checks.revision(),
            crate::agent::verify::checks::Inspection::SavedOutput,
        ));
        assert!(matches!(decide(agent), Decision::Incomplete(_)));
        agent.step_checks.mutations += 1;
        assert!(matches!(decide(agent), Decision::Incomplete(_)));
        assert!(agent.disclosed_gaps().is_empty());
        // A later pass resolves the failure even when a further edit makes that pass stale.
        run(agent, true);
        agent.step_checks.mutations += 1;
        assert!(matches!(decide(agent), Decision::Accept(_)));
        assert_eq!(agent.disclosed_gaps().len(), 1);
    });
}

#[test]
fn answered_is_a_delivery_outcome_not_a_completion_or_input_claim() {
    let finish =
        Finish::parse(&json!({"outcome":"answered","summary":"Here is the explanation."})).unwrap();
    assert_eq!(finish.outcome, TurnOutcome::Answered);
    assert_eq!(finish.text, "Here is the explanation.");
    assert!(finish.question.is_none());
    assert!(finish.options.is_empty());
    assert!(Finish::parse(&json!({"outcome":"answered","summary":" "})).is_err());
    let report = crate::agent::TurnReport {
        text: finish.text,
        outcome: finish.outcome,
        steps: 1,
        interrupted: false,
        trajectory: None,
    };
    assert!(report.halts_automation());
}

#[test]
fn outstanding_notice_is_bounded_and_does_not_promote_follow_ups_to_requirements() {
    let mut todo = todo();
    assert!(!todo.call(&json!({"op":"append","tasks":[{"content":"Optional live check","kind":"follow_up"}]})).is_error);
    assert!(
        !todo
            .call(&json!({"op":"block","index":2,"reason":"x".repeat(4000)}))
            .is_error
    );
    let notice = Obligations::collect(&todo, &json!({}))
        .outstanding_notice()
        .unwrap();
    assert!(
        notice.contains("1 execution step(s), 0 required deliverable(s), 1 optional follow-up(s)"),
        "{notice}"
    );
    assert!(!notice.contains("Optional live check"));
    assert!(!Obligations::collect(&todo, &json!({})).has_external_blocker());
    assert!(
        Obligations::collect(&TodoList::new(), &json!({}))
            .outstanding_notice()
            .is_none()
    );
}
#[test]
fn coherent_runtime_plain_reports_preserve_declared_terminal_outcomes() {
    for (text, phase) in [
        ("Blocked: credentials are missing.", TurnOutcome::Blocked),
        (
            "Incomplete: verification still needs a live host.",
            TurnOutcome::Incomplete,
        ),
        (
            "Failed: the requested check returned errors.",
            TurnOutcome::Failed,
        ),
        (
            "Needs input: choose a destination.",
            TurnOutcome::NeedsInput,
        ),
    ] {
        assert_eq!(declared_outcome(text), Some(phase));
    }
    assert_eq!(
        declared_outcome("The parser rejects the string 'Blocked:'."),
        None
    );
    assert_eq!(declared_outcome("`Failed: example`"), None);
    assert_eq!(declared_outcome("Finished the requested fix."), None);
}

#[test]
fn finish_parsing_validates_shape_and_leaves_completion_to_the_controller() {
    assert!(
        Finish::parse(&json!({"outcome":"completed","summary":"I will run the tests next."}))
            .is_ok()
    );
    assert!(Finish::parse(&json!({"outcome":"completed","summary":"The tests passed and the parser fix is complete."})).is_ok());
}

fn todo() -> TodoList {
    let mut todo = TodoList::default();
    assert!(
        !todo
            .call(&json!({"op":"set","tasks":[{"content":"write code"}]}))
            .is_error
    );
    todo
}

#[test]
fn blocked_finish_needs_a_queue_known_effects_and_progress_to_continue() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    with_agent("[compaction]\nenabled=false", |agent| {
        let blocked = |agent: &mut crate::agent::Agent<'_>| {
            agent.completion_decision(
                TurnOutcome::Blocked,
                ReplyChannel::Explicit,
                &mut crate::agent::NullUi,
            )
        };
        agent.todo = todo();
        assert!(matches!(
            blocked(agent),
            Decision::Accept(TurnOutcome::Blocked)
        ));
        assert!(
            !agent
                .todo
                .call(&json!({"op":"append","tasks":[{"content":"review docs","depends_on":[]}]}))
                .is_error
        );
        agent.step_checks.effects.effects_unknown = true;
        assert!(matches!(
            blocked(agent),
            Decision::Accept(TurnOutcome::Blocked)
        ));
        agent.step_checks.effects.effects_unknown = false;
        assert!(matches!(blocked(agent), Decision::Continue(_)));
        assert!(matches!(blocked(agent), Decision::Incomplete(_)));
    });
}

#[test]
fn optional_progress_does_not_force_bookkeeping_rounds() {
    assert!(!Obligations::collect(&todo(), &json!({})).has_external_blocker());
}

#[test]
fn only_executed_runtime_checks_count_and_a_caught_failure_remains_visible() {
    use crate::runtime::execution::ObservationKind;
    let mut checks = crate::agent::verify::eval_checks::History::default();
    let args = json!({"code":"..."});
    let prose = ToolOutput::ok("assert(true); checks: passed".into());
    assert_eq!(checks.observe(&args, &prose), (0, 0));
    let output = ToolOutput::structured(json!({"checks":[{"name":"tiny round trip","passed":true},
        {"name":"saved output","passed":false},{"name":"not an outcome"}]}))
    .with_observation(ObservationKind::Wait, true);
    assert_eq!(checks.observe(&args, &output), (1, 1));
}

#[test]
fn stopping_with_only_blocked_tasks_reports_the_blockers() {
    let mut todo = todo();
    assert!(
        !todo
            .call(&json!({"op":"block","reason":"needs the staging password"}))
            .is_error
    );
    assert!(Obligations::collect(&todo, &json!({})).has_external_blocker());
    let reason = Obligations::collect(&todo, &json!({}))
        .completion_blocker()
        .unwrap();
    assert!(
        reason.contains("write code: needs the staging password"),
        "{reason}"
    );
}

#[test]
fn explicit_clarification_is_not_a_rhetorical_question() {
    assert!(awaiting_input(
        "I found two export targets.\n\nCould you clarify which target to use?"
    ));
    assert!(awaiting_input("Can you provide the missing input file?"));
    assert!(!awaiting_input(
        "Why did this loop? Because the check never changed."
    ));
    assert!(!awaiting_input("The regression now passes. What changed?"));
    assert!(!awaiting_input(
        "Could you clarify the target?\n\nI'll proceed with the default."
    ));
    assert!(!awaiting_input("```\ncan you clarify?\n```"));
}
#[test]
fn plain_questions_for_the_user_are_classified_and_rhetorical_questions_are_not() {
    for (text, asks) in [
        ("Which branch should I use?", true),
        (
            "I found two targets.\n\nShould I proceed with the first?",
            true,
        ),
        ("Do you want the docs updated too?", true),
        ("Do you prefer tabs or spaces?", true),
        ("Why did you create that task?", false),
        ("The regression now passes. What changed?", false),
        ("Which is why it failed?", false),
        (
            "Which branch should I use?\n\nI'll proceed with main.",
            false,
        ),
        ("```\nwhich branch should I use?\n```", false),
    ] {
        assert_eq!(awaiting_input(text), asks, "{text}");
    }
}

#[test]
fn finish_shows_identical_summary_and_reason_only_once() {
    for (outcome, label, reason) in [
        ("needs_input", "Needs input", "Which output directory?"),
        ("blocked", "Blocked", "The input file is missing."),
    ] {
        let render = |summary: &str| {
            Finish::parse(&json!({"outcome":outcome,"summary":summary,"reason":reason})).unwrap()
        };
        let repeated = render(&format!(" {reason} "));
        assert_eq!(repeated.text, format!("{label}: {reason}"));
        assert_eq!(repeated.question.as_deref(), Some(reason));
        assert_eq!(
            render("No file was written.").text,
            format!("{label}: No file was written.\n\n{reason}")
        );
    }
}

#[test]
fn needs_input_parses_optional_bounded_choices() {
    let finish = Finish::parse(&json!({
        "outcome":"needs_input",
        "summary":"Choose a destination",
        "reason":"Where should the file go?",
        "options":["Project root", "Temporary directory"]
    }))
    .unwrap();
    assert_eq!(finish.summary, "Choose a destination");
    assert_eq!(
        finish.question.as_deref(),
        Some("Where should the file go?")
    );
    assert_eq!(
        finish.options,
        vec!["Project root".to_owned(), "Temporary directory".to_owned()]
    );

    let typed_only = Finish::parse(&json!({
        "outcome":"needs_input",
        "summary":"Choose a destination",
        "reason":"Where should the file go?"
    }))
    .unwrap();
    assert!(typed_only.options.is_empty());

    let max_options = (0..8).map(|n| format!("Choice {n}")).collect::<Vec<_>>();
    let max_choices = Finish::parse(&json!({
        "outcome":"needs_input",
        "summary":"Choose a destination",
        "reason":"Where should the file go?",
        "options":max_options
    }))
    .unwrap();
    assert_eq!(max_choices.options.len(), 8);

    let too_many_options = (0..9).map(|n| format!("Choice {n}")).collect::<Vec<_>>();
    assert!(
        Finish::parse(&json!({
            "outcome":"needs_input",
            "summary":"Choose a destination",
            "reason":"Where should the file go?",
            "options":too_many_options
        }))
        .is_err()
    );

    assert!(
        Finish::parse(&json!({
            "outcome":"needs_input",
            "summary":"Choose a destination",
            "reason":"Where should the file go?",
            "options":[]
        }))
        .is_err()
    );
    assert!(
        Finish::parse(&json!({
            "outcome":"blocked",
            "summary":"Need a decision",
            "reason":"Which option?",
            "options":["Project root"]
        }))
        .is_err()
    );
}

#[test]
fn finish_schema_uses_a_provider_compatible_object_root() {
    let tool = schema();
    let parameters = &tool["function"]["parameters"];
    assert_eq!(parameters["type"], "object");
    for keyword in ["oneOf", "allOf", "anyOf"] {
        assert!(parameters.get(keyword).is_none(), "unsupported {keyword}");
    }
    assert_eq!(parameters["required"], json!(["outcome", "summary"]));
}

#[test]
fn explicit_outcomes_require_concrete_nonempty_details() {
    for outcome in ["blocked", "needs_input"] {
        assert!(Finish::parse(&json!({"outcome":outcome,"summary":"Need help"})).is_err());
        assert!(
            Finish::parse(&json!({"outcome":outcome,"summary":"Need help","reason":" "})).is_err()
        );
        assert!(
            Finish::parse(
                &json!({"outcome":outcome,"summary":"Need help","reason":"Which output directory?"})
            )
            .is_ok()
        );
    }
    assert!(Finish::parse(&json!({"outcome":"completed","summary":" "})).is_err());
    assert!(Finish::parse(&json!({"outcome":"completed","summary":"Done"})).is_ok());
    assert!(
        Finish::parse(&json!({
            "outcome":"completed","summary":"Done","options":["Choice"]
        }))
        .is_err()
    );
    assert!(Finish::parse(&json!({"outcome":"unknown","summary":"Done"})).is_err());
}

#[test]
fn a_rejected_report_states_the_status_first_and_drops_model_directed_recovery_text() {
    let reason = "Cannot complete: focused checks failed and have not passed since. After repairing the cause, start with the retained checks below; additional failures may remain.\nRecovery call: verify {\"targets\":[\"cargo check: crates/dial-tools\"]}\nBlocking checks: cargo check: crates/dial-tools. A check registered under another name does not discharge them. Do not replace a valid check with a weaker one; report a blocker if it cannot be rerun.\nEarlier completion reminder: Current edits have no passing applicable check: cargo check: crates/dial-tools.\ncargo check: crates/dial-tools failed:\nCommand: cargo check --offline --all-targets\nerror[E0433]: cannot find type `DataType` in this scope\n --> crates/dial-tools/src/tools/fs/documents/columnar/tests.rs:8:26\n  |\n8 |         Field::new(\"id\", DataType::Int64, false),\n  |                          ^^^^^^^^ use of undeclared type `DataType`\nerror: could not compile `dial-tools` (lib test) due to 2 previous errors\n[exit code: 101]\n";
    let report = rejected_report(
        "Rewrote the read description.",
        reason,
        TurnOutcome::Incomplete,
    );
    assert_eq!(
        report,
        "Incomplete: focused checks failed and have not passed since. \
Blocking checks: cargo check: crates/dial-tools. First error: error[E0433]: cannot find type \
`DataType` in this scope (crates/dial-tools/src/tools/fs/documents/columnar/tests.rs:8:26)\n\n\
Rewrote the read description."
    );
    let blocked = rejected_report(
        " Need the key. ",
        "Completion cannot follow a failed or refused call in the same batch.",
        TurnOutcome::Blocked,
    );
    assert_eq!(
        blocked,
        "Blocked: Completion cannot follow a failed or refused call in the same batch.\n\nNeed the key."
    );
    let long = rejected_report("x", &"word ".repeat(400), TurnOutcome::Incomplete);
    assert!(long.chars().count() < 700 && long.contains('…'), "{long}");
}

#[test]
fn a_rejected_report_states_its_status_first_and_keeps_the_answer_verbatim() {
    let answer = "Task complete. All tests passed.\n> Final state verified.";
    for (outcome, label) in [
        (TurnOutcome::Incomplete, "Incomplete: "),
        (TurnOutcome::Blocked, "Blocked: "),
    ] {
        let report = rejected_report(answer, "the test runner is missing", outcome);
        assert!(report.starts_with(label), "{report}");
        assert!(report.ends_with(&format!("\n\n{answer}")), "{report}");
    }
}

#[test]
fn explicit_finish_outcomes_do_not_depend_on_summary_wording() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    with_agent("[compaction]\nenabled=false", |agent| {
        for outcome in [
            TurnOutcome::Completed,
            TurnOutcome::Answered,
            TurnOutcome::Blocked,
            TurnOutcome::NeedsInput,
        ] {
            let decision = agent.completion_decision(
                outcome,
                ReplyChannel::Explicit,
                &mut crate::agent::NullUi,
            );
            assert!(
                matches!(decision, Decision::Accept(accepted) if accepted == outcome),
                "expected explicit {outcome:?} to be accepted directly"
            );
        }
    });
}

#[test]
fn comparison_wording_does_not_spend_the_recovery_for_actual_open_work() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    with_agent("[compaction]\nenabled=false", |agent| {
        let mut control = agent.session.control_state();
        control["current_instruction"] = json!("Compare the two versions");
        agent.session.set_control_state(control).unwrap();
        let finish =
            Finish::parse(&json!({"outcome":"answered","summary":"I compared them."})).unwrap();
        let decide = |agent: &mut crate::agent::Agent<'_>| {
            agent.completion_decision(
                finish.outcome,
                ReplyChannel::Explicit,
                &mut crate::agent::NullUi,
            )
        };
        assert!(matches!(
            decide(agent),
            Decision::Accept(TurnOutcome::Answered)
        ));
        agent.todo = todo();
        assert!(matches!(decide(agent), Decision::Continue(_)));
        assert!(matches!(decide(agent), Decision::Incomplete(_)));
    });
}

#[test]
fn unattended_completion_after_a_stopped_shell_job_is_deferred_once() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    with_agent("[compaction]\nenabled=false", |agent| {
        let decide = |agent: &mut crate::agent::Agent<'_>| {
            agent.completion_decision(
                TurnOutcome::Completed,
                ReplyChannel::Explicit,
                &mut crate::agent::NullUi,
            )
        };
        // An attended session keeps the conversation: nothing is deferred.
        agent.step_checks.stopped_shell_job = Some("python3 -m http.server 8080 &".into());
        assert!(matches!(decide(agent), Decision::Accept(_)));
        agent.modes.launch.unattended = true;
        agent.step_checks.stopped_shell_job = Some("python3 -m http.server 8080 &".into());
        match decide(agent) {
            Decision::Continue(reason) => assert!(
                reason.contains("http.server") && reason.contains("persist=true"),
                "{reason}"
            ),
            _ => panic!("expected one deferral"),
        }
        // Said once: finishing again is accepted.
        assert!(matches!(decide(agent), Decision::Accept(_)));
    });
}

#[test]
fn unattended_completion_on_a_check_that_never_read_the_named_input_is_deferred_once() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    let shape = "python3 -c \"import csv; assert len(list(csv.reader(open('summary.csv')))) == 4\"";
    let recount = "test \"$(grep -c '\\[ERROR\\]' logs/day.log)\" = \"$(sed -n 2p summary.csv)\"";
    let prepared = |agent: &mut crate::agent::Agent<'_>, check: &str| {
        let root = agent.workspace.root().to_path_buf();
        std::fs::create_dir_all(root.join("logs")).unwrap();
        std::fs::write(
            root.join("logs/day.log"),
            "2025-08-12 [WARNING] Next attempt will ERROR\n",
        )
        .unwrap();
        agent
            .session
            .set_control_state(json!({
                "current_instruction": "Count each severity in ./logs and write summary.csv."
            }))
            .unwrap();
        agent.modes.launch.unattended = true;
        agent.capture_requested_inputs();
        agent.modes.launch.unattended = false;
        agent.step_checks.effects.uncheckpointed_shell_commands = 2;
        let revision = agent.step_checks.revision();
        agent.step_checks.shell_check_passed = Some(revision);
        agent
            .step_checks
            .shell_check_runs
            .push((check.to_owned(), true, revision));
    };
    let decide = |agent: &mut crate::agent::Agent<'_>| {
        agent.completion_decision(
            TurnOutcome::Completed,
            ReplyChannel::Explicit,
            &mut crate::agent::NullUi,
        )
    };
    with_agent("[compaction]\nenabled=false", |agent| {
        agent.modes.launch.unattended = true;
        agent.step_checks.effects.uncheckpointed_shell_commands = 1;
        assert!(matches!(decide(agent), Decision::Accept(_)));
    });
    with_agent("[compaction]\nenabled=false", |agent| {
        prepared(agent, shape);
        agent.modes.launch.unattended = true;
        agent.step_checks.shell_check_runs.clear();
        agent.step_checks.shell_check_passed = None;
        let Decision::Continue(reason) = decide(agent) else {
            panic!("expected an unread input reminder");
        };
        assert!(reason.contains("[word]"), "{reason}");
        assert!(!reason.contains("Next attempt"));
        assert!(matches!(decide(agent), Decision::Accept(_)));
        assert!(agent.unrun_verification_note().contains(NO_FINAL_CHECK));
    });
    with_agent("[compaction]\nenabled=false", |agent| {
        prepared(agent, shape);
        // Attended runs keep the user as the judge.
        assert!(matches!(decide(agent), Decision::Accept(_)));
        agent.modes.launch.unattended = true;
        match decide(agent) {
            Decision::Continue(reason) => assert!(
                reason.contains("never reads `./logs`") && reason.contains("raw records"),
                "{reason}"
            ),
            _ => panic!("expected one deferral"),
        }
        // Dial cannot tell an unread input from a read it did not recognize, so it says so.
        assert!(matches!(decide(agent), Decision::Accept(_)));
        assert!(agent.unrun_verification_note().contains(UNREAD_INPUT));
        agent
            .step_checks
            .visited_paths
            .insert("logs/day.log".into());
        assert!(matches!(decide(agent), Decision::Accept(_)));
    });
    // A check that reads the input is the evidence the deferral asks for.
    with_agent("[compaction]\nenabled=false", |agent| {
        prepared(agent, recount);
        agent.modes.launch.unattended = true;
        assert!(matches!(decide(agent), Decision::Accept(_)));
    });
    // An earlier check that read the input does not cover a later revision of the deliverable.
    with_agent("[compaction]\nenabled=false", |agent| {
        prepared(agent, recount);
        agent.modes.launch.unattended = true;
        agent.step_checks.effects.uncheckpointed_shell_commands += 1;
        let revision = agent.step_checks.revision();
        agent.step_checks.shell_check_passed = Some(revision);
        agent
            .step_checks
            .shell_check_runs
            .push((shape.to_owned(), true, revision));
        assert!(matches!(decide(agent), Decision::Continue(_)));
    });
}

/// Eval writes bypass checkpoints like opaque shell commands do. Neither reading the input nor
/// displaying the result may skip the one request to compare them.
#[test]
fn a_derived_result_gets_one_request_to_compare_it_with_its_source() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_review_disabled;
    use crate::agent::verify::checks::Inspection;
    let decide = |agent: &mut crate::agent::Agent<'_>| {
        agent.completion_decision(
            TurnOutcome::Completed,
            ReplyChannel::Explicit,
            &mut crate::agent::NullUi,
        )
    };
    for (extension, inspection, compared) in [
        (true, Inspection::InputOnly, false),
        (false, Inspection::InputOnly, false),
        (true, Inspection::SavedOutput, false),
        (false, Inspection::SavedOutput, false),
        (true, Inspection::InputOnly, true),
    ] {
        with_review_disabled("", |agent| {
            let root = agent.workspace.root().to_path_buf();
            std::fs::create_dir(root.join("records")).unwrap();
            std::fs::write(root.join("records/part.csv"), "state,note\nopen,closed\n").unwrap();
            agent.modes.launch.unattended = true;
            agent
                .session
                .set_control_state(json!({
                    "current_instruction": "Count closed items from ./records into totals.csv."
                }))
                .unwrap();
            agent.capture_requested_inputs();
            std::fs::write(root.join("totals.csv"), "1\n").unwrap();
            if extension {
                agent.step_checks.effects.uncheckpointed_extension_calls = 1;
            } else {
                agent.step_checks.effects.uncheckpointed_shell_commands = 1;
            }
            assert_eq!(agent.evidence_files(), ["totals.csv"]);
            let revision = agent.step_checks.revision();
            agent.step_checks.inspected_inputs.insert("records".into());
            agent.step_checks.inspection = Some((revision, inspection));
            agent.step_checks.once.unattended_check_hint_sent = true;
            if compared {
                let check =
                    r#"test "$(grep -c '^closed,' records/part.csv)" = "$(cat totals.csv)""#;
                agent.step_checks.shell_check_passed = Some(revision);
                agent
                    .step_checks
                    .shell_check_runs
                    .push((check.into(), true, revision));
                assert!(matches!(decide(agent), Decision::Accept(_)));
                return;
            }
            let Decision::Continue(note) = decide(agent) else {
                panic!("expected one request to compare the result");
            };
            for expected in ["near miss", "totals.csv", "records"] {
                assert!(note.contains(expected), "{note}");
            }
            // Asked once; after that the default policy accepts and discloses the gap.
            assert!(matches!(decide(agent), Decision::Accept(_)));
            assert!(agent.step_checks.accepted_evidence_gap.is_some());
        });
    }
}

/// Editing the named file itself derives nothing, so inspecting it still settles the reminder.
#[test]
fn an_edited_input_is_not_its_own_source() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_review_disabled;
    with_review_disabled("", |agent| {
        std::fs::write(agent.workspace.root().join("data.csv"), "a\n").unwrap();
        agent.modes.launch.unattended = true;
        agent
            .session
            .set_control_state(json!({"current_instruction": "Sort data.csv in place."}))
            .unwrap();
        agent.capture_requested_inputs();
        agent.step_checks.effects.uncheckpointed_extension_calls = 1;
        assert!(agent.derived_result_inputs().is_empty());
    });
}
