use super::*;

#[test]
fn plan_block_is_split_from_the_visible_reply() {
    let reply = "Found a good one.\n\n```collab\n{\"research\":[\"compare  pricing\",\"\"],\"leads\":[{\"title\":\"Indie Hackers\",\"why\":\"fits\",\"source\":\"https://indiehackers.com\"},{\"title\":\"x\",\"source\":\"javascript:alert(1)\"}],\"check_in\":{\"minutes\":1,\"what\":\"replies\"},\"remember\":[{\"kind\":\"weird\",\"text\":\"hates marketing\"}],\"propose\":[{\"kind\":\"post\",\"title\":\"Launch post\",\"detail\":\"Hi all,\\nwe built…\"}]}\n```\n";
    let (text, plan) = split_plan(reply);
    assert_eq!(text, "Found a good one.");
    let plan = plan.unwrap();
    assert_eq!(
        plan.research.as_deref(),
        Some(&["compare pricing".to_owned()][..])
    );
    assert_eq!(
        plan.leads[0].source.as_deref(),
        Some("https://indiehackers.com")
    );
    assert_eq!(plan.leads[1].source, None);
    assert_eq!(
        plan.check_in,
        Some(CheckIn {
            minutes: MIN_CHECK_IN_MINUTES,
            what: "replies".into()
        })
    );
    assert_eq!(plan.remember[0].kind, "project");
    assert_eq!(plan.propose[0].detail, "Hi all,\nwe built…");
    // The older shape still parses.
    let (_, old) = split_plan("x\n```collab\n{\"next\":[\"a\"],\"check_in_minutes\":30}\n```");
    let old = old.unwrap();
    assert_eq!(old.research.as_deref(), Some(&["a".to_owned()][..]));
    assert_eq!(old.check_in.unwrap().minutes, 30);
}

#[test]
fn replies_without_a_trailing_block_are_untouched() {
    for reply in [
        "plain",
        "```collab\n{}\n```\nthen more text",
        "```collab\n{\"next\":[\"a\"]}",
    ] {
        assert_eq!(split_plan(reply), (reply.to_owned(), None));
    }
    // A malformed block is still hidden; it just carries no plan.
    assert_eq!(
        split_plan("hi\n```collab\nnot json\n```"),
        ("hi".to_owned(), None)
    );
    assert_eq!(
        visible_partial("Looking now.\n```collab\n{\"res"),
        "Looking now.\n"
    );
}

#[test]
fn research_reports_remain_available_for_review_and_follow_up_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mind.sqlite");
    let mut mind = Mind::open(&path).unwrap();
    let plan = Plan {
        research: Some(vec!["a".into(), "b".into()]),
        ..Plan::default()
    };
    mind.apply(&plan, 1000).unwrap();
    let a = mind.start_task().unwrap().unwrap();
    assert_eq!(a.goal, "a");
    // Dial quit while `a` ran: it is queued again, ahead of `b`.
    drop(mind);
    let mut mind = Mind::open(&path).unwrap();
    assert_eq!(
        mind.board()
            .unwrap()
            .tasks
            .iter()
            .map(|t| t.state.as_str())
            .collect::<Vec<_>>(),
        ["queued", "queued"]
    );
    let a = mind.start_task().unwrap().unwrap();
    assert_eq!(a.goal, "a");
    mind.finish_task(a.id, Ok("Indie Hackers fits."), 1100)
        .unwrap();
    let b = mind.start_task().unwrap().unwrap();
    mind.finish_task(b.id, Err("No model available"), 1150)
        .unwrap();
    // The old delivery bit must not hide a report from the user.
    mind.db
        .execute("UPDATE tasks SET told = 1 WHERE id = ?1", [a.id])
        .unwrap();
    drop(mind);
    let mut mind = Mind::open(&path).unwrap();
    let findings = mind.board().unwrap().findings;
    assert_eq!(findings.len(), 2);
    assert!(findings[0].failed);
    assert_eq!(findings[0].result, "No model available");
    assert_eq!(findings[1].id, a.id);
    assert_eq!(findings[1].result, "Indie Hackers fits.");
    assert!(!findings[1].failed);
    for now in [1200, 1250] {
        let briefing = mind.briefing(now).unwrap();
        assert!(
            briefing
                .sections
                .iter()
                .any(|(title, body)| title.starts_with("Recent research reports")
                    && body.contains("Indie Hackers fits."))
        );
        assert_eq!(mind.board().unwrap().findings, findings);
    }
    mind.apply(
        &Plan {
            research: Some(vec!["c".into()]),
            ..Plan::default()
        },
        1250,
    )
    .unwrap();
    // Absent research keeps the queue; an empty list clears it.
    mind.apply(&Plan::default(), 1300).unwrap();
    assert_eq!(mind.board().unwrap().tasks.len(), 1);
    mind.apply(
        &Plan {
            research: Some(vec![]),
            ..Plan::default()
        },
        1300,
    )
    .unwrap();
    assert!(mind.board().unwrap().tasks.is_empty());
}

#[test]
fn notes_episodes_proposals_and_check_ins_persist() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mind.sqlite");
    let mut mind = Mind::open(&path).unwrap();
    let plan = Plan {
        remember: vec![Note {
            kind: "person".into(),
            text: "Dreads marketing".into(),
        }],
        propose: vec![Proposal {
            kind: "post".into(),
            title: "First post".into(),
            detail: "draft".into(),
        }],
        check_in: Some(CheckIn {
            minutes: 30,
            what: "replies on the post".into(),
        }),
        episode: Some("Picked Indie Hackers".into()),
        ..Plan::default()
    };
    mind.apply(&plan, 1000).unwrap();
    mind.apply(&plan, 1000).unwrap();
    mind.set_held(true).unwrap();
    drop(mind);

    let mut mind = Mind::open(&path).unwrap();
    assert!(mind.held().unwrap());
    let board = mind.board().unwrap();
    assert_eq!(
        board.proposals.len(),
        1,
        "the same open proposal is updated, not duplicated"
    );
    assert_eq!(board.notes.len(), 1);
    let note_id = board.notes[0].id;
    let briefing = mind.briefing(1000 + 3600).unwrap();
    let all = briefing
        .sections
        .iter()
        .map(|(t, b)| format!("{t}\n{b}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all.contains("Dreads marketing") && all.contains("1 h ago: Picked Indie Hackers"));
    assert!(all.contains(&format!("id {} [post] First post", board.proposals[0].id)));
    assert!(!mind.queue_due_check_in(1000).unwrap());
    assert!(mind.queue_due_check_in(1000 + 1800).unwrap());
    assert_eq!(
        mind.board().unwrap().tasks[0].goal,
        "Check back on: replies on the post"
    );
    assert!(!mind.queue_due_check_in(1000 + 1800).unwrap());

    assert!(mind.remove_note(note_id).unwrap());
    assert!(mind.board().unwrap().notes.is_empty());

    let id = board.proposals[0].id;
    assert_eq!(mind.resolve(id, true).unwrap().unwrap().title, "First post");
    assert_eq!(mind.resolve(id, true).unwrap(), None, "settled once");
    mind.apply(
        &Plan {
            resolved: vec![(id, false)],
            ..Plan::default()
        },
        2000,
    )
    .unwrap();
    assert!(mind.board().unwrap().proposals.is_empty());
}

#[test]
fn delegations_lifecycle_and_briefing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mind.sqlite");
    let mut mind = Mind::open(&path).unwrap();
    let plan = Plan {
        delegate: vec![DelegationSpec {
            goal: "Fix login race".into(),
            prompt: "Investigate and fix login race".into(),
        }],
        ..Plan::default()
    };
    mind.apply(&plan, 1000).unwrap();
    let d = mind.start_delegation().unwrap().unwrap();
    assert_eq!(d.goal, "Fix login race");
    assert_eq!(d.state, "running");
    mind.bind_delegation_session(d.id, "sess-42", 1010).unwrap();
    mind.update_delegation(d.id, "done", Some("Patched lock ordering"), 1050)
        .unwrap();
    let briefing = mind.briefing(1060).unwrap();
    assert_eq!(briefing.reported_delegations, [d.id]);
    assert!(
        briefing
            .sections
            .iter()
            .any(|(t, b)| t.contains("Delegated") && b.contains("Patched lock ordering"))
    );
    mind.mark_delegations_reported(&briefing.reported_delegations)
        .unwrap();
    assert!(mind.unreported_delegations().unwrap().is_empty());
}

#[test]
fn queue_research_and_worker_briefing_cover_topic_memory_and_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mind.sqlite");
    let mut mind = Mind::open(&path).unwrap();
    mind.apply(
        &Plan {
            remember: vec![Note {
                kind: "project".into(),
                text: "Uses Tauri v2".into(),
            }],
            leads: vec![Lead {
                title: "Audit IPC".into(),
                why: "check perms".into(),
                source: None,
            }],
            ..Plan::default()
        },
        1000,
    )
    .unwrap();

    let general = mind.queue_research(None, 1010).unwrap();
    assert_eq!(general.state, "queued");
    assert!(general.goal.contains("verify saved memory claims"));

    let focused = mind.queue_research(Some("  auth flow  "), 1020).unwrap();
    assert_eq!(focused.goal, "Research topic: auth flow");

    let first = mind.start_task().unwrap().unwrap();
    mind.finish_task(first.id, Ok("Verified Tauri v2 in Cargo.toml"), 1030)
        .unwrap();

    let briefing = mind.worker_briefing().unwrap();
    assert!(briefing.contains("Uses Tauri v2"));
    assert!(briefing.contains("[id "));
    assert!(briefing.contains("Recently completed research"));
    assert!(briefing.contains("Audit IPC"));
}

#[test]
fn open_with_legacy_fallback_migrates_legacy_db_once() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("collab.mind.sqlite");
    let modern = dir.path().join("companion.mind.sqlite");
    {
        let mut old = Mind::open(&legacy).unwrap();
        old.remember_episode("prefers pnpm", 1).unwrap();
    }
    let migrated = Mind::open_with_legacy_fallback(&modern, &legacy).unwrap();
    assert!(modern.is_file());
    assert!(!legacy.exists());
    let board = migrated.board().unwrap();
    assert!(board.notes.is_empty());
}
