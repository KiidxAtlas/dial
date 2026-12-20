use super::*;

#[test]
fn classify_unifies_signals_and_ignores_unclosed_code_fences() {
    let signals = ReplySignals::classify("Incomplete: the binary did not build.");
    assert!(!signals.awaiting_input);
    assert_eq!(signals.declared, Some(TurnOutcome::Incomplete));

    let fenced = ReplySignals::classify("```md\nShould I overwrite config.toml?\n");
    assert!(
        !fenced.awaiting_input,
        "unclosed fence must not look like a user question"
    );

    let question = ReplySignals::classify("Both parsers pass.\n\nWhich branch should I keep?");
    assert!(question.awaiting_input);
    assert!(!question.unfinished_closing());
}

#[test]
fn mode_acknowledgment_requires_an_unrequested_standalone_promise() {
    let ack = "Got it! I’ll proceed in unattended mode.";
    let request = "Report the test results.";
    assert!(unrelated_mode_acknowledgment(ack, request));
    for reply in [
        "Understood.",
        "Acknowledged — operating unattended. No pending work or blockers from the previous session. Ready for the next task.",
        "Understood. I'll deliver results directly without asking for approvals or clarification.",
        "I'll stay task-focused and return results without requesting approvals or answers.",
        "I understand — I'll operate in autonomous task delivery mode, returning results directly without asking for approvals or clarification.",
        "Understood. I'll operate in autonomous task-delivery mode — no approval prompts, no questions. I'll return results or name a concrete blocker if one exists.",
    ] {
        assert!(unrelated_mode_acknowledgment(reply, request), "{reply}");
        assert!(!unrelated_mode_acknowledgment(
            &format!("{reply} Saved output.csv."),
            request
        ));
        assert!(!unrelated_mode_acknowledgment(
            reply,
            &format!("Reply exactly: {reply}")
        ));
    }
    for text in [
        "Got it! I’ll proceed in unattended mode. Both tests passed.",
        "Understood. Saved report.csv.",
        "Acknowledged — operating unattended. Tests passed.",
        "Blocked: no access. I'll operate unattended.",
        "`I'll operate unattended.`",
        r#"{"status":"I'll operate unattended."}"#,
        "OK",
        "I'll work on the report.",
    ] {
        assert!(!unrelated_mode_acknowledgment(text, request), "{text}");
    }
    for goal in [
        "",
        "Acknowledge this task.",
        "What is your operating mode?",
        "Reply exactly: I'll work without interaction.",
    ] {
        assert!(
            !unrelated_mode_acknowledgment("I'll work without interaction.", goal),
            "{goal}"
        );
    }
}
