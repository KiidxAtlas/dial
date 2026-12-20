use super::*;
use crate::agent::workflow::{task_ledger::TaskLedger, todo::TodoList};
use crate::runtime::tool_output::ToolOutput;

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
fn unattended_edits_prompt_once_then_require_current_evidence() {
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
                    Decision::Incomplete(_)
                ));
            } else {
                assert!(matches!(result, Decision::Incomplete(_)));
                assert!(matches!(
                    decide(agent, TurnOutcome::Blocked),
                    Decision::Accept(_)
                ));
                agent.step_checks.inspection = Some((
                    agent.step_checks.revision(),
                    crate::agent::verify::checks::Inspection::SavedOutput,
                ));
                assert!(matches!(
                    decide(agent, TurnOutcome::Completed),
                    Decision::Accept(_)
                ));
                assert!(!agent.disclosed_gaps().is_empty());
            }
        });
    }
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
    let notice = TaskLedger::outstanding_notice(&todo, &json!({})).unwrap();
    assert!(
        notice.contains("1 execution step(s), 0 required deliverable(s), 1 optional follow-up(s)"),
        "{notice}"
    );
    assert!(!notice.contains("Optional live check"));
    assert!(todo.blocked_steps().next().is_none());
    assert!(TaskLedger::outstanding_notice(&TodoList::new(), &json!({})).is_none());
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
fn optional_progress_does_not_force_bookkeeping_rounds() {
    assert!(todo().blocked_steps().next().is_none());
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
    assert_eq!(todo.blocked_steps().count(), 1);
    let reason = TaskLedger::completion_blocker(&todo, &json!({})).unwrap();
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
fn unattended_completion_after_a_service_write_is_deferred_once() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    with_agent("[compaction]\nenabled=false", |agent| {
        let decide = |agent: &mut crate::agent::Agent<'_>| {
            agent.completion_decision(
                TurnOutcome::Completed,
                ReplyChannel::Explicit,
                &mut crate::agent::NullUi,
            )
        };
        let push = "cd /tmp/t && git push git@localhost:/git/project dev";
        agent.step_checks.service_write = Some(push.into());
        // An attended session keeps the user as the judge.
        assert!(matches!(decide(agent), Decision::Accept(_)));
        agent.modes.launch.unattended = true;
        match decide(agent) {
            Decision::Continue(reason) => assert!(
                reason.contains("git push")
                    && reason.contains("remove it")
                    && reason.contains("rerun a check with check:true"),
                "{reason}"
            ),
            _ => panic!("expected one deferral"),
        }
        // A cleanup that pushes again is not asked about a second time.
        agent.step_checks.service_write = Some(push.into());
        assert!(matches!(decide(agent), Decision::Accept(_)));
    });
}

#[test]
fn unattended_completion_on_a_self_confirming_check_is_deferred_once() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    with_agent("[compaction]\nenabled=false", |agent| {
        let decide = |agent: &mut crate::agent::Agent<'_>| {
            agent.completion_decision(
                TurnOutcome::Completed,
                ReplyChannel::Explicit,
                &mut crate::agent::NullUi,
            )
        };
        let revision = agent.step_checks.revision();
        agent.step_checks.shell_check_passed = Some(revision);
        agent.step_checks.self_confirming_check = Some((revision, vec!["55".into(), "61".into()]));
        // Attended runs keep the user as the judge.
        assert!(matches!(decide(agent), Decision::Accept(_)));
        agent.modes.launch.unattended = true;
        match decide(agent) {
            Decision::Continue(reason) => assert!(
                reason.contains("(55, 61)") && reason.contains("independent evidence"),
                "{reason}"
            ),
            _ => panic!("expected one deferral"),
        }
        assert!(matches!(decide(agent), Decision::Accept(_)));
        // Editing to a new revision and running another self-confirming check defers once more,
        // then caps at two deferrals per turn so it can never loop.
        agent.step_checks.mutations += 1;
        let next = agent.step_checks.revision();
        agent.step_checks.shell_check_passed = Some(next);
        agent.step_checks.self_confirming_check = Some((next, vec!["g2g4".into()]));
        match decide(agent) {
            Decision::Continue(reason) => assert!(reason.contains("(g2g4)"), "{reason}"),
            _ => panic!("expected deferral for new self-confirming revision"),
        }
        assert!(matches!(decide(agent), Decision::Accept(_)));
        agent.step_checks.mutations += 1;
        let third = agent.step_checks.revision();
        agent.step_checks.shell_check_passed = Some(third);
        agent.step_checks.self_confirming_check = Some((third, vec!["e2e4".into()]));
        assert!(matches!(decide(agent), Decision::Accept(_)));
    });
}
#[test]
fn unattended_completion_for_a_request_asking_for_speed_is_deferred_once() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    with_agent("[compaction]\nenabled=false", |agent| {
        let decide = |agent: &mut crate::agent::Agent<'_>| {
            agent.completion_decision(
                TurnOutcome::Completed,
                ReplyChannel::Explicit,
                &mut crate::agent::NullUi,
            )
        };
        agent
            .session
            .set_control_state(
                json!({"current_instruction": "Make the query as efficient as possible."}),
            )
            .unwrap();
        agent.step_checks.uncheckpointed_shell_commands = 2;
        agent.step_checks.shell_check_passed = Some(agent.step_checks.revision());
        // Attended runs keep the user as the judge.
        assert!(matches!(decide(agent), Decision::Accept(_)));
        agent.modes.launch.unattended = true;
        match decide(agent) {
            Decision::Continue(reason) => assert!(
                reason.contains("\"efficient\"") && reason.contains("time the delivered version"),
                "{reason}"
            ),
            _ => panic!("expected one deferral"),
        }
        assert!(matches!(decide(agent), Decision::Accept(_)));
    });
}

#[test]
fn self_confirming_check_after_the_verification_nudge_is_still_deferred_once() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    with_agent(
        "[compaction]\nenabled=false\n[verification]\ncompletion_evidence=true",
        |agent| {
            let decide = |agent: &mut crate::agent::Agent<'_>| {
                agent.completion_decision(
                    TurnOutcome::Completed,
                    ReplyChannel::Explicit,
                    &mut crate::agent::NullUi,
                )
            };
            agent.modes.launch.unattended = true;
            agent.step_checks.uncheckpointed_shell_commands = 5;
            match decide(agent) {
                Decision::Continue(reason) => assert!(
                    reason.contains(crate::agent::verify::checks::UNATTENDED_UNVERIFIED),
                    "{reason}"
                ),
                _ => panic!("expected the verification nudge"),
            }
            // The check written in answer to that nudge only restates a printed value.
            let revision = agent.step_checks.revision();
            agent.step_checks.shell_check_passed = Some(revision);
            agent.step_checks.self_confirming_check = Some((revision, vec!["79566".into()]));
            match decide(agent) {
                Decision::Continue(reason) => assert!(
                    reason.contains("(79566)") && reason.contains("independent evidence"),
                    "{reason}"
                ),
                _ => panic!("expected the self-confirming deferral after the nudge"),
            }
            assert!(matches!(decide(agent), Decision::Accept(_)));
        },
    );
}

#[test]
fn interface_and_verification_gaps_share_a_round_with_verification_first() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    let instruction = include_str!("tests/named_function_request.txt");
    with_agent(
        "[compaction]\nenabled=false\n[verification]\ncompletion_evidence=true",
        |agent| {
            let decide = |agent: &mut crate::agent::Agent<'_>| {
                agent.completion_decision(
                    TurnOutcome::Completed,
                    ReplyChannel::Explicit,
                    &mut crate::agent::NullUi,
                )
            };
            agent
                .session
                .set_control_state(json!({"current_instruction": instruction}))
                .unwrap();
            agent.step_checks.uncheckpointed_shell_commands = 5;
            // Attended runs keep the user as the judge.
            agent.step_checks.shell_check_passed = Some(agent.step_checks.revision());
            assert!(matches!(decide(agent), Decision::Accept(_)));
            // Both known gaps belong in the first deferral, with verification ahead of advice.
            agent.modes.launch.unattended = true;
            agent.step_checks.shell_check_passed = None;
            let Decision::Continue(reason) = decide(agent) else {
                panic!("expected one deferral for both gaps");
            };
            let verification = reason
                .find(crate::agent::verify::checks::UNATTENDED_UNVERIFIED)
                .unwrap();
            let interface = reason.find("`ars`, `test`").unwrap();
            assert!(verification < interface, "{reason}");
            assert!(matches!(decide(agent), Decision::Incomplete(_)));
            agent.step_checks.shell_check_passed = Some(agent.step_checks.revision());
            assert!(matches!(decide(agent), Decision::Accept(_)));
        },
    );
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
        agent.step_checks.uncheckpointed_shell_commands = 2;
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
        agent.step_checks.uncheckpointed_shell_commands = 1;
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
        assert!(matches!(decide(agent), Decision::Incomplete(_)));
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
        // Repeating an unsupported claim cannot substitute for inspecting the source.
        assert!(matches!(decide(agent), Decision::Incomplete(_)));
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
        agent.step_checks.uncheckpointed_shell_commands += 1;
        let revision = agent.step_checks.revision();
        agent.step_checks.shell_check_passed = Some(revision);
        agent
            .step_checks
            .shell_check_runs
            .push((shape.to_owned(), true, revision));
        assert!(matches!(decide(agent), Decision::Continue(_)));
    });
}

#[test]
fn completion_checks_literal_lines_against_the_request_not_the_passing_audit() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    with_agent("[compaction]\nenabled=false", |agent| {
        let file = agent.workspace.root().join("result.txt");
        std::fs::write(&file, "start\nwq\n").unwrap();
        agent
            .session
            .set_control_state(json!({
                "current_instruction": "Write ./result.txt.\nRequirements:\n      + Exit: :wq or :x"
            }))
            .unwrap();
        agent.step_checks.uncheckpointed_shell_commands = 1;
        let revision = agent.step_checks.revision();
        agent.step_checks.shell_check_passed = Some(revision);
        agent
            .step_checks
            .shell_check_runs
            .push(("grep -qx wq result.txt".into(), true, revision));
        let decide = |agent: &mut crate::agent::Agent<'_>| {
            agent.completion_decision(
                TurnOutcome::Completed,
                ReplyChannel::Explicit,
                &mut crate::agent::NullUi,
            )
        };
        let Decision::Continue(reason) = decide(agent) else {
            panic!("expected literal mismatch")
        };
        assert!(
            reason.contains("literal line") && reason.contains("line(s) 3"),
            "{reason}"
        );
        assert!(
            matches!(decide(agent), Decision::Accept(_)),
            "advice must not loop"
        );
    });
}
