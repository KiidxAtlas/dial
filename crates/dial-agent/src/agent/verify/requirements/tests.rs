use super::*;
use crate::agent::verify::verification::CheckStatus;
use crate::config::types::{VerificationCommand, VerificationRequirement};

fn contract() -> VerificationConfig {
    let mut config = VerificationConfig::default();
    for (name, command) in [("boundary", "run-boundaries"), ("errors", "run-errors")] {
        config.commands.push(VerificationCommand {
            name: name.into(),
            command: command.into(),
            file_extensions: vec![],
            timeout_secs: 30,
        });
    }
    config.requirements.insert(
        "input-contract".into(),
        VerificationRequirement {
            checks: vec!["boundary".into(), "errors".into()],
            visual: false,
            ..Default::default()
        },
    );
    config
}

#[test]
fn requires_every_declared_check_at_the_current_revision() {
    let config = contract();
    let mut ledger = Ledger::default();
    let visual = Review::default();
    let revision = [1, 0, 0];
    ledger.observe("unrelated", "a", CheckStatus::Passed, revision, true);
    assert_eq!(snapshot(&config, &ledger, revision, &visual)["observed"], 0);
    ledger.observe("run-boundaries", "b", CheckStatus::Passed, revision, true);
    assert_eq!(snapshot(&config, &ledger, revision, &visual)["observed"], 0);
    ledger.observe("run-errors", "c", CheckStatus::Passed, revision, true);
    assert_eq!(
        snapshot(&config, &ledger, revision, &visual)["coverage"],
        "declared_requirements_observed"
    );
    assert_eq!(
        snapshot(&config, &ledger, [2, 0, 0], &visual)["observed"],
        0
    );
    for status in [
        CheckStatus::CodeFailed,
        CheckStatus::EnvironmentUnavailable,
        CheckStatus::PermissionDenied,
        CheckStatus::TimedOut,
        CheckStatus::Cancelled,
        CheckStatus::Unverified,
    ] {
        ledger.observe("run-errors", "d", status, revision, true);
        let evidence = snapshot(&config, &ledger, revision, &visual);
        assert_eq!(evidence["observed"], 0, "{status:?}");
        assert_ne!(evidence["requirements"][0]["checks"][1]["status"], "passed");
    }
}

#[test]
fn visual_requirement_needs_delivered_current_browser_pixels() {
    let mut config = contract();
    config.requirements.clear();
    config.requirements.insert(
        "appearance".into(),
        VerificationRequirement {
            checks: vec![],
            visual: true,
            ..Default::default()
        },
    );
    let ledger = Ledger::default();
    let mut visual = Review::default();
    let revision = [1, 2, 3];
    visual.captured(revision, false);
    visual.delivered();
    assert_eq!(snapshot(&config, &ledger, revision, &visual)["observed"], 0);
    visual.captured(revision, true);
    assert_eq!(snapshot(&config, &ledger, revision, &visual)["observed"], 0);
    visual.delivered();
    assert_eq!(snapshot(&config, &ledger, revision, &visual)["observed"], 1);
    assert_eq!(
        snapshot(&config, &ledger, [2, 2, 3], &visual)["observed"],
        0
    );
}

#[test]
fn absent_or_invalid_contract_never_claims_coverage() {
    let mut config = VerificationConfig::default();
    let ledger = Ledger::default();
    let visual = Review::default();
    assert_eq!(
        snapshot(&config, &ledger, [0; 3], &visual)["coverage"],
        "not_independently_assessed"
    );
    config
        .requirements
        .insert("empty".into(), VerificationRequirement::default());
    assert_eq!(
        snapshot(&config, &ledger, [0; 3], &visual)["coverage"],
        "requirements_uncovered"
    );
    config
        .requirements
        .get_mut("empty")
        .unwrap()
        .checks
        .push("unknown".into());
    assert_eq!(
        snapshot(&config, &ledger, [0; 3], &visual)["requirements"][0]["checks"][0]["status"],
        "invalid_contract"
    );
}

#[test]
fn strict_settlement_is_opt_in_and_rejects_missing_stale_and_unavailable_evidence() {
    let mut config = contract();
    let mut ledger = Ledger::default();
    let visual = Review::default();
    let revision = [1, 0, 0];
    assert!(strict_blocker(&config, &ledger, revision, &visual).is_none());
    config.strict_requirements = true;
    assert!(
        strict_blocker(&config, &ledger, revision, &visual)
            .unwrap()
            .contains("input-contract")
    );
    ledger.observe("run-boundaries", "a", CheckStatus::Passed, revision, true);
    ledger.observe(
        "run-errors",
        "b",
        CheckStatus::EnvironmentUnavailable,
        revision,
        true,
    );
    assert!(strict_blocker(&config, &ledger, revision, &visual).is_some());
    ledger.observe("run-errors", "c", CheckStatus::Passed, revision, true);
    assert!(strict_blocker(&config, &ledger, revision, &visual).is_none());
    assert!(strict_blocker(&config, &ledger, [2, 0, 0], &visual).is_some());
    config.requirements.clear();
    assert!(strict_blocker(&config, &ledger, revision, &visual).is_none());
}

#[test]
fn mapped_deliverables_require_all_contracts_but_unmapped_work_is_unassessed() {
    let mut config = contract();
    config
        .requirements
        .get_mut("input-contract")
        .unwrap()
        .deliverables = vec!["ship".into()];
    config.requirements.insert(
        "another".into(),
        VerificationRequirement {
            checks: vec!["errors".into()],
            deliverables: vec!["ship".into()],
            ..Default::default()
        },
    );
    let mut ledger = Ledger::default();
    let visual = Review::default();
    let working = json!({"deliverables":[
        {"id":"ship","status":"satisfied","evidence_refs":["real-file.rs"]},
        {"id":"explanation","status":"satisfied","evidence_refs":["answer"]}
    ]});
    let revision = [1, 0, 0];
    ledger.observe("run-boundaries", "b", CheckStatus::Passed, revision, true);
    let coverage = snapshot(&config, &ledger, revision, &visual);
    assert_eq!(
        deliverable_acceptance(&coverage, "explanation")["status"],
        "unassessed"
    );
    assert_eq!(
        deliverable_acceptance(&coverage, "ship")["requirements"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(
        deliverable_blocker(&coverage, &working)
            .unwrap()
            .contains("ship")
    );
    ledger.observe("run-errors", "c", CheckStatus::Passed, revision, true);
    let coverage = snapshot(&config, &ledger, revision, &visual);
    assert!(deliverable_blocker(&coverage, &working).is_none());
    assert_eq!(
        deliverable_acceptance(&coverage, "ship")["status"],
        "observed"
    );
    assert!(
        deliverable_blocker(&snapshot(&config, &ledger, [2, 0, 0], &visual), &working).is_some()
    );
}

#[test]
fn mapped_visual_contract_does_not_accept_an_unrelated_rendered_target() {
    use base64::Engine;
    let mut config = VerificationConfig::default();
    let target = "url:http://localhost:3000/";
    config.requirements.insert(
        "appearance".into(),
        VerificationRequirement {
            visual: true,
            visual_target: Some(target.into()),
            deliverables: vec!["ship".into()],
            ..Default::default()
        },
    );
    let bytes = base64::engine::general_purpose::STANDARD.decode(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aY4cAAAAASUVORK5CYII="
    ).unwrap();
    let images = json!([crate::llm::images::inline_attachment(&bytes).unwrap()]);
    let ledger = Ledger::default();
    let mut visual = Review::default();
    for (locator, expected) in [
        ("url:http://localhost:4000/", "needs_verification"),
        (target, "observed"),
    ] {
        let output =
            crate::runtime::tool_output::ToolOutput::ok("capture".into()).with_captures(vec![
                crate::runtime::execution::NativeCapture::new(
                    &bytes,
                    "image/png",
                    Some(locator.into()),
                ),
            ]);
        visual.capture_output(&output, [0; 3], &images);
        visual.delivered();
        assert_eq!(
            deliverable_acceptance(&snapshot(&config, &ledger, [0; 3], &visual), "ship")["status"],
            expected
        );
    }
}

#[test]
fn literal_review_respects_alternatives_position_and_original_punctuation() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    with_agent("[compaction]\nenabled=false", |agent| {
        let file = agent.workspace.root().join("out.txt");
        let request = "Write out.txt\nFirst line: `A B`\nExit: :wq or :x";
        for valid in ["A B\n:wq\n", "A B\r\n:x\r\n"] {
            std::fs::write(&file, valid).unwrap();
            assert!(request_review(&agent.workspace, request, false).is_none());
        }
        std::fs::write(&file, "wrong\nA B\n:xtra\nwq\n").unwrap();
        let reason = request_review(&agent.workspace, request, false).unwrap();
        assert!(reason.contains("2, 3"), "{reason}");
        assert!(
            request_review(&agent.workspace, "Write out.txt\n```\nExit: :x\n```", true).is_none()
        );
        assert!(
            request_review(
                &agent.workspace,
                "Write out.txt\nRequirements:\n- Sort entries",
                true
            )
            .is_some()
        );
    });
}

#[test]
fn artifact_plan_points_to_requirements_without_copying_user_data() {
    let request =
        "```\nSave fake.csv\n```\nOutput: Create `./private.ics`\nMust use UTC\nHeader: `SECRET`";
    let plan = artifact_plan(request, None).unwrap();
    assert!(plan.contains("line 4; constraint hints [5], literal rules [6]"));
    assert!(!plan.contains("private") && !plan.contains("SECRET"));
    assert!(artifact_plan("Save your pattern in ./result.txt", None).is_some());
    for request in [
        "Read private.ics",
        "Write main.rs",
        "```\nOutput: fake.csv\n```",
    ] {
        assert!(artifact_plan(request, None).is_none(), "{request}");
    }
}

#[test]
fn explicit_final_newline_reviews_the_named_output_not_the_input() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    with_agent("[compaction]\nenabled=false", |agent| {
        let workspace = &agent.workspace;
        let path = workspace.root().join("summary.csv");
        std::fs::write(workspace.root().join("input.txt"), "valid\n").unwrap();
        let request =
            "Read input.txt. Save the value to `summary.csv`, followed by a single newline.";
        for (text, mismatch) in [
            ("value", true),
            ("value\\n", true),
            ("value\n\n", true),
            ("value\r\n\r\n", true),
            ("value\n", false),
            ("value\r\n", false),
        ] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(
                request_review(workspace, request, false).is_some(),
                mismatch,
                "{text:?}"
            );
        }
        std::fs::write(&path, "value").unwrap();
        let request = "First inspect `cat input.txt`. Write the selected field to summary.csv, followed by a single newline. Use more tools if needed.";
        let reason = request_review(workspace, request, true).unwrap();
        assert!(reason.contains("exactly one newline"));
        assert!(!reason.contains("summary.csv") && !reason.contains("value"));
        for other in [
            "Read summary.csv, followed by a single newline.",
            "Write summary.csv without a trailing newline.",
            "Write summary.csv, followed by a single newline in your reply.",
            "```\nWrite summary.csv, followed by a single newline.\n```",
        ] {
            assert!(request_review(workspace, other, false).is_none(), "{other}");
        }
    });
}
