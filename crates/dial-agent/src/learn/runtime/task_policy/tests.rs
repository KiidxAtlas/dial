use super::*;
#[test]
fn malformed_edit_range_gets_syntax_repair_not_another_read() {
    let hint = recovery_hint(
        "edit",
        "line 2: range end: expected a line number, got \"\"",
    )
    .unwrap();
    assert!(hint.contains("PUT N.=N:"));
    assert!(hint.contains("PUT >N:"));
    assert!(hint.contains("not the file"));
    assert!(!hint.contains("refresh the exact edit region"));
    assert!(
        recovery_hint("edit", "stale tag")
            .unwrap()
            .contains("refresh the exact edit region")
    );
    assert!(
        recovery_hint("read", "no such file")
            .unwrap()
            .contains("verify the path")
    );
}

#[test]
fn recovery_guidance_distinguishes_selector_environment_and_permissions() {
    assert!(
        recovery_hint("read", "Invalid line selector")
            .unwrap()
            .contains("numeric line selector")
    );
    assert!(
        recovery_hint("bash", "No module named pytest")
            .unwrap()
            .contains("environment/runner")
    );
    assert!(
        recovery_hint("bash", "permission denied")
            .unwrap()
            .contains("do not bypass")
    );
    assert!(
        recovery_hint("bash", "timed out")
            .unwrap()
            .contains("Do not start duplicate")
    );
    assert!(
        !recovery_hint("bash", "AssertionError: answer incorrect")
            .unwrap()
            .contains("environment/runner")
    );
}

#[test]
fn mechanical_precondition_errors_get_no_debugging_checkpoint() {
    for (tool, error) in [
        (
            "edit",
            "the last `PUT ...:` operation needs at least one `+` row",
        ),
        (
            "edit",
            "line 4: a `PUT ...:` operation needs at least one `+` row (a blank line is a lone `+`)",
        ),
        (
            "edit",
            "empty patch: expected at least one [PATH#TAG] section",
        ),
        (
            "codebase_memory",
            "supporting source `src/a.rs` changed; refresh and inspect it before saving this finding",
        ),
        (
            "todo",
            "Step not closed: the last focused checks failed. Repair the failure before closing.",
        ),
        (
            "todo",
            "reason is 1400 chars; the limit is 1000. Shorten it",
        ),
        (
            "grep",
            "invalid tool call: unknown or unavailable tool: grep",
        ),
        (
            "read",
            "invalid tool call: tool arguments were not a valid JSON object",
        ),
        ("browser", "invalid artifact identifier"),
    ] {
        assert_eq!(recovery_hint(tool, error), None, "{tool}: {error}");
    }
}

#[test]
fn hypothesis_checkpoint_is_kept_for_failed_runs() {
    for (tool, error) in [
        ("bash", "error: test failed, to rerun pass `--test agent`"),
        ("bg", "process exited with status 101"),
        ("eval", "AssertionError: expected 3, got 4"),
    ] {
        assert!(
            recovery_hint(tool, error)
                .is_some_and(|hint| hint.contains("what the failure disproves")),
            "{tool}: {error}"
        );
    }
    assert!(
        recovery_hint("read", "path \"/etc/x\" is outside the workspace")
            .unwrap()
            .contains("boundary")
    );
}

#[test]
fn lightweight_policy_is_conservative_for_complex_and_debugging_work() {
    assert!(Policy::for_prompt("Read src/router.rs").lightweight);
    assert!(!Policy::for_prompt("debug a crash").lightweight);
    assert!(!Policy::for_prompt("migrate across multiple modules").lightweight);
    assert!(!Policy::for_prompt(&"detail ".repeat(100)).lightweight);
}

#[test]
fn only_an_explicit_verify_word_is_a_verification_request() {
    for prompt in [
        "Fix amount_due and verify its public behavior.",
        "Fix the bug. Verified behavior matters.",
        "fix it; include verification",
    ] {
        assert!(
            Policy::for_prompt(prompt).verification_requested,
            "{prompt}"
        );
    }
    for prompt in [
        "Fix the arithmetic bug in calc.add; check the result.",
        "Fix the failing test",
        "the claim is unverifiable",
    ] {
        assert!(
            !Policy::for_prompt(prompt).verification_requested,
            "{prompt}"
        );
    }
}

#[test]
fn typed_diagnostic_ignores_error_wording_changes() {
    use crate::runtime::execution::{Diagnostic, DiagnosticCode};
    let misleading_prose =
        "permission denied timeout not found syntax error no module named pytest";
    let cases = [
        (DiagnosticCode::PermissionDenied, Some("do not bypass")),
        (DiagnosticCode::AuthRequired, Some("do not bypass")),
        (DiagnosticCode::Timeout, Some("Do not start duplicate")),
        (
            DiagnosticCode::EnvironmentUnavailable,
            Some("environment/runner"),
        ),
        (DiagnosticCode::NotFound, Some("verify the path")),
        (DiagnosticCode::SyntaxError, Some("exact syntax diagnostic")),
        (DiagnosticCode::Cancelled, Some("does not imply rollback")),
        (
            DiagnosticCode::UnknownEffect,
            Some("does not imply rollback"),
        ),
        (DiagnosticCode::RateLimited, Some("transient contention")),
        (DiagnosticCode::Retryable, Some("transient contention")),
        (DiagnosticCode::Busy, Some("transient contention")),
        (DiagnosticCode::Conflict, Some("conflicting state")),
        (DiagnosticCode::ContextOverflow, Some("narrow the request")),
        (DiagnosticCode::InvalidInput, None),
    ];
    for (code, expected_substring) in cases {
        let diag_a = Diagnostic::new(code, "completely arbitrary message alpha");
        let diag_b = Diagnostic::new(code, misleading_prose);
        let hint_a = recovery_hint_for("bash", Some(&diag_a), misleading_prose);
        let hint_b = recovery_hint_for("bash", Some(&diag_b), "unrelated wording beta");
        assert_eq!(hint_a, hint_b, "{code:?} depended on prose");
        match expected_substring {
            Some(needle) => assert!(
                hint_a.is_some_and(|hint| hint.contains(needle)),
                "{code:?}: expected `{needle}` in {hint_a:?}"
            ),
            None => assert_eq!(hint_a, None, "{code:?}"),
        }
    }
    assert_eq!(
        recovery_hint_for(
            "todo",
            Some(&Diagnostic::new(DiagnosticCode::Timeout, "x")),
            "x"
        ),
        None
    );
}

#[test]
fn diagnosis_only_requests_ask_why_without_asking_for_a_repair() {
    for (label, expected, prompts) in [
        (
            "asks why",
            true,
            &[
                "Run tests/smoke.sh and tell me why it fails",
                "Diagnose the failing build",
                "Explain the cause of this crash",
            ][..],
        ),
        (
            "asks for a repair or no diagnosis",
            false,
            &[
                "Run tests/smoke.sh and fix why it fails",
                "Why does this fail? Make it pass.",
                "Run the build",
                "Add a flag",
            ],
        ),
        (
            "negated repair words",
            true,
            &[
                "Don't fix it, just tell me why it fails",
                "Do not change anything; explain why the build fails",
                "Without changing the code, explain why the test fails",
                "Run the suite, stop editing, and diagnose the failure",
                "Investigate why it fails and do not make any changes",
            ],
        ),
        (
            "repair and edit nouns name the subject",
            true,
            &[
                "Explain why the fix for the parser fails",
                "Explain the update to the parser that breaks in CI",
                "Investigate why the make target fails",
                "Explain why the build fails after you change the config",
                "Give me a diagnosis, not a fix",
                "Explain why `fix --test` fails",
                "Explain why `make` fails, but do not touch the code",
            ],
        ),
        (
            "repair in request position",
            false,
            &[
                "Don't just explain it, fix it",
                "Tell me why the test fails, and make it pass",
                "Explain why it fails; do not explain anything, change the parser",
                "Explain why it fails and fix it",
                "Explain why it fails. Make it pass.",
                "Explain why it fails and add a regression test",
                "Explain why it fails, then rename the helper",
            ],
        ),
    ] {
        for prompt in prompts {
            assert_eq!(diagnosis_only(prompt), expected, "{label}: {prompt}");
        }
    }
}

#[test]
fn kind_follows_requested_outcome_not_subject_nouns() {
    for (prompt, kind) in [
        ("Make the change to the parser", Kind::Editing),
        ("Add a flag", Kind::Editing),
        (
            "Don't change anything, explain why the build fails",
            Kind::Investigation,
        ),
        ("Explain the fix for the parser", Kind::Investigation),
        ("Read the change log and summarise", Kind::Investigation),
        ("Don't fix the bug", Kind::Debugging),
        ("Fixing the crash now", Kind::Debugging),
        ("Don't edit anything", Kind::General),
        ("prefixing values", Kind::General),
    ] {
        assert_eq!(Kind::classify(prompt), kind, "{prompt}");
    }
}

#[test]
fn questions_about_the_assistants_replies_are_conversation_not_investigation() {
    for (expected, prompts) in [
        (
            true,
            &[
                "why did you say Responded to user's greeting and offered to help",
                "why are you speaking this way",
                "why didnt you list it",
                "Why didn't you just answer?",
                "why are you not answering me",
            ][..],
        ),
        (
            false,
            &[
                "why did you change the parser",
                "why does the parser say EOF",
                "why do you think the build is slow",
                "why did you say that? explain the parser",
                "why did you say that, and why does the build fail",
                "why did you say it was done? fix it",
                "why did you say there is no bug",
                "hello",
            ],
        ),
    ] {
        for prompt in prompts {
            assert_eq!(about_conversation(prompt), expected, "{prompt}");
        }
    }
}
