use super::*;

#[test]
fn plan_updates_do_not_invite_a_separate_closing_request() {
    let mut list = TodoList::default();
    let output = list.call(&json!({"op":"set","tasks":[{"content":"Build result"}]}));
    assert!(!output.is_error, "{}", output.text);
    assert!(
        !output.text.contains("After work, close"),
        "{}",
        output.text
    );
    assert!(
        output.data.is_some(),
        "structured plan state must remain available"
    );
}

#[test]
fn late_findings_are_atomic_append_only_and_survive_restore() {
    let mut list = TodoList::new();
    let mut check = |args| {
        let output = list.call(&args);
        assert!(!output.is_error, "{}", output.text);
        output
    };
    check(json!({"op":"set","tasks":[{"content":"Inspect"}]}));
    let prior = check(json!({"op":"done","finding":"Original","evidence":["shipping.py:3"]}));
    let original = prior.data.unwrap()["tasks"][0].clone();
    let record = json!({"op":"record_finding","index":1,"finding":"Pickup needs the base quote",
        "evidence":["pickup.py:4"],"tasks":[{"content":"Preserve base-only pickup"}]});
    check(record.clone());
    check(record.clone());
    let snapshot = list.snapshot();
    assert_eq!(snapshot.as_array().unwrap().len(), 2);
    let mut parent = snapshot[0].clone();
    assert_eq!(
        parent
            .as_object_mut()
            .unwrap()
            .remove("late_findings")
            .unwrap(),
        json!([
            {"finding":"Pickup needs the base quote","evidence":["pickup.py:4"],"follow_up":"Preserve base-only pickup","follow_up_id":snapshot[1]["id"]}
        ])
    );
    assert_eq!(parent, original);
    assert_eq!(snapshot[1]["status"], "in_progress");
    assert!(
        list.render()
            .contains("Late finding: Pickup needs the base quote")
    );
    assert!(list.focus().unwrap().contains("pickup.py:4"));
    let mut resumed = TodoList::new();
    resumed.restore(&snapshot).unwrap();
    assert_eq!(resumed.snapshot(), snapshot);
    let mut invalid = record.clone();
    invalid["index"] = json!(2);
    assert!(resumed.call(&invalid).is_error);
    invalid = record.clone();
    invalid["tasks"][0]["status"] = json!("completed");
    assert!(resumed.call(&invalid).is_error);
    invalid = record;
    invalid.as_object_mut().unwrap().remove("evidence");
    assert!(resumed.call(&invalid).is_error);
    assert_eq!(resumed.snapshot(), snapshot);
}

#[test]
fn replanning_keeps_completed_records_and_the_exact_linked_step() {
    let mut list = TodoList::new();
    let mut apply = |args| {
        let out = list.call(&args);
        assert!(!out.is_error, "{}", out.text);
        out.data.unwrap()["tasks"].clone()
    };
    apply(json!({"op":"set","tasks":[{"content":"Inspect"},{"content":"Update pickup"}]}));
    let closed = apply(json!({"op":"done","finding":"Original","evidence":["shipping.py:3"]}));
    let record = json!({"op":"record_finding","index":1,"finding":"Late dependency",
        "evidence":["pickup.py:4"],"tasks":[{"content":"Update pickup"}]});
    let recorded = apply(record.clone());
    let id = recorded[0]["late_findings"][0]["follow_up_id"].clone();
    assert!(
        id.is_string(),
        "the link needs an identity, not just a title"
    );
    assert_eq!(recorded[2]["id"], id);
    assert_ne!(recorded[1]["id"], id);

    let replanned =
        apply(json!({"op":"set","tasks":[{"content":"Update pickup"},{"content":"Verify"}]}));
    assert_eq!(replanned[0], recorded[0]);
    assert_eq!(replanned[0]["finding"], closed[0]["finding"]);
    assert_eq!(replanned[0]["evidence"], closed[0]["evidence"]);
    assert_eq!(replanned[1]["id"], id);
    assert_eq!(replanned[1]["status"], "in_progress");
    assert_ne!(replanned[2]["id"], id);
    assert!(list.render().contains("→ 2. Update pickup"));

    let mut resumed = TodoList::new();
    resumed.restore(&replanned).unwrap();
    let retry = resumed.call(&record);
    assert!(!retry.is_error, "{}", retry.text);
    assert_eq!(resumed.snapshot(), replanned);

    let mut dangling = replanned.clone();
    dangling[1].as_object_mut().unwrap().remove("id");
    assert!(resumed.restore(&dangling).is_err());
    let mut duplicate = replanned.clone();
    duplicate[2]["id"] = id;
    assert!(resumed.restore(&duplicate).is_err());
    assert_eq!(resumed.snapshot(), replanned);

    // Old snapshots have no link to validate, and a retry must not guess or create a second step.
    let mut legacy = dangling;
    legacy[0]["late_findings"][0]
        .as_object_mut()
        .unwrap()
        .remove("follow_up_id");
    resumed.restore(&legacy).unwrap();
    assert!(!resumed.call(&record).is_error);
    assert_eq!(resumed.snapshot(), legacy);
    assert!(!resumed.call(&json!({"op":"set","tasks":[]})).is_error);
    assert!(resumed.is_empty());
}

#[test]
fn replanning_keeps_an_open_linked_step_after_its_parent_is_pruned() {
    let mut list = TodoList::new();
    set(
        &mut list,
        json!([{"content":"Inspect","status":"completed"}]),
    );
    let out = list.call(
        &json!({"op":"record_finding","index":1,"finding":"Late dependency",
        "evidence":["pickup.py:4"],"tasks":[{"content":"Update pickup"}]}),
    );
    assert!(!out.is_error, "{}", out.text);
    let id = list.snapshot()[1]["id"].clone();
    for n in 0..KEEP_CLOSED {
        let out = list.call(&json!({"op":"append","tasks":[{"content":format!("Resolved {n}"),"status":"completed"}]}));
        assert!(!out.is_error, "{}", out.text);
    }
    let out = set(&mut list, json!([{"content":"Verify"}]));
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(list.tasks()[0].content, "Update pickup");
    assert_eq!(list.snapshot()[0]["id"], id);
    assert_eq!(list.tasks()[0].status, Status::InProgress);
}

#[test]
fn pruning_and_replanning_cannot_satisfy_an_abandoned_linked_prerequisite() {
    let mut list = TodoList::new();
    set(
        &mut list,
        json!([
            {"content":"Inspect","status":"completed"},
            {"content":"Quote","status":"abandoned"}
        ]),
    );
    let out = list.call(
        &json!({"op":"record_finding","index":1,"finding":"Need quote",
        "evidence":["pickup.py:4"],"tasks":[{"content":"Update pickup","depends_on":[2]}]}),
    );
    assert!(!out.is_error, "{}", out.text);
    let out = set(
        &mut list,
        json!([
            {"content":"A","status":"completed"},
            {"content":"B","status":"completed"},
            {"content":"C","status":"completed"},
            {"content":"Review"}
        ]),
    );
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(list.tasks()[0].content, "Quote");
    assert_eq!(list.tasks()[1].depends_on, Some(vec![1]));
    assert_eq!(list.tasks()[1].status, Status::Pending);
    assert!(list.runnable_steps().is_empty());
    assert!(!list.call(&json!({"op":"done","index":1})).is_error);
    assert_eq!(list.runnable_steps(), ["2. Update pickup"]);
}

#[test]
fn todo_history_without_record_finding_still_projects() {
    use crate::tools::surface::contracts::{identities, project_history};
    let registry = crate::tools::integrations::ext::Registry::new();
    let current = schema();
    let mut old = current.clone();
    old["function"]["parameters"]["properties"]["tasks"]["items"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("depends_on");
    let before_dependencies = old.clone();
    old["function"]["parameters"]["properties"]["op"]["enum"]
        .as_array_mut()
        .unwrap()
        .retain(|op| op != "record_finding");
    for old in [before_dependencies, old] {
        let identity = identities(&[old], &registry)["todo"].clone();
        let history = vec![
            json!({"role":"assistant","tool_calls":[{"id":"c","type":"function","function":{"name":"todo","arguments":"{\"op\":\"view\"}"}}],"dial_tool_contracts":{"c":identity}}),
            json!({"role":"tool","tool_call_id":"c","content":"No tasks."}),
        ];
        assert!(
            project_history(&history, std::slice::from_ref(&current), &registry)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn follow_ups_require_explicit_start_and_survive_legacy_snapshot_migration() {
    let mut list = TodoList::new();
    assert!(
        !set(
            &mut list,
            json!([
                {"content":"Implement"},
                {"content":"Live diagnostic", "kind":"follow_up"},
                {"content":"Report locally"}
            ])
        )
        .is_error
    );
    assert_eq!(list.tasks()[0].kind, Kind::Step);
    let focus = list.focus().unwrap();
    assert!(focus.contains("Next: 3. Report locally"), "{focus}");
    assert!(!focus.contains("Live diagnostic"), "{focus}");
    assert!(!list.call(&json!({"op":"done"})).is_error);
    assert_eq!(
        statuses(&list),
        [Status::Completed, Status::Pending, Status::InProgress]
    );
    assert!(!list.call(&json!({"op":"done"})).is_error);
    assert_eq!(
        statuses(&list),
        [Status::Completed, Status::Pending, Status::Completed]
    );
    let before_start = list.snapshot();
    assert!(
        list.call(&json!({"op":"start"})).is_error,
        "optional work needs an explicit index"
    );
    assert_eq!(list.snapshot(), before_start);
    assert!(!list.call(&json!({"op":"start","index":2})).is_error);
    assert_eq!(
        list.tasks()[1].status,
        Status::InProgress,
        "a generic final cannot silently close a follow-up"
    );
    assert!(
        !list
            .call(&json!({"op":"block","reason":"Separate approval needed"}))
            .is_error
    );
    assert_eq!(list.tasks()[1].kind, Kind::FollowUp);
    assert_eq!(list.tasks()[1].status, Status::Blocked);
    let mut restored = TodoList::new();
    restored.restore(&list.snapshot()).unwrap();
    assert_eq!(restored, list);
    restored
        .restore(&json!([{"content":"Legacy blocker", "status":"blocked", "note":"Missing input"}]))
        .unwrap();
    assert_eq!(restored.tasks()[0].kind, Kind::Step);
    assert_eq!(restored.tasks()[0].status, Status::Blocked);
    let before = restored.snapshot();
    assert!(
        restored
            .call(&json!({"op":"append","tasks":[{"content":"Bad kind", "kind":"required"}]}))
            .is_error
    );
    assert_eq!(restored.snapshot(), before);
}

#[test]
fn coherent_runtime_investigations_use_the_same_simple_completion() {
    let mut list = TodoList::new();
    set(
        &mut list,
        json!([{"content":"Inspect","investigation":true},{"content":"Edit"}]),
    );
    assert_eq!(list.completion_hint(), Some(json!({"op":"done"})));
    assert!(!list.call(&json!({"op":"done"})).is_error);
    assert_eq!(list.tasks()[0].status, Status::Completed);
    assert!(list.tasks()[0].finding.is_none());
    assert_eq!(list.tasks()[1].status, Status::InProgress);
    let mut resumed = TodoList::new();
    resumed.restore(&list.snapshot()).unwrap();
    assert_eq!(resumed, list);
    assert!(
        !list
            .call(&json!({"op":"block","reason":"Missing fixture"}))
            .is_error
    );
    assert_eq!(list.tasks()[1].status, Status::Blocked);
}

#[test]
fn detailed_findings_close_tasks_and_survive_resume_without_truncation() {
    for answer in ["x".repeat(633), "界".repeat(4_000)] {
        let mut list = TodoList::new();
        assert!(
            !set(
                &mut list,
                json!([
                    {"content":"Trace the failure", "investigation":true},
                    {"content":"Implement the correction"}
                ])
            )
            .is_error
        );
        let output =
            list.call(&json!({"op":"done","finding":answer,"evidence":["src/parser.rs:24"]}));
        assert!(!output.is_error, "{}", output.text);
        assert_eq!(list.tasks()[0].finding.as_deref(), Some(answer.as_str()));
        assert_eq!(list.tasks()[1].status, Status::InProgress);
        let mut resumed = TodoList::new();
        resumed.restore(&list.snapshot()).unwrap();
        assert_eq!(resumed, list);
        assert!(resumed.focus().unwrap().contains(&answer));
        assert!(!resumed.call(&json!({"op":"start","index":1})).is_error);
        let before = resumed.snapshot();
        assert!(resumed.call(&json!({"op":"done","finding":"x".repeat(4_001),"evidence":["src/parser.rs:24"]})).is_error);
        assert_eq!(resumed.snapshot(), before);
    }
}

#[test]
fn optional_investigation_findings_are_validated_and_preserved() {
    let mut list = TodoList::new();
    assert!(
        !set(
            &mut list,
            json!([
                {"content":"Where is the limit enforced?", "investigation":true},
                {"content":"Change the limit and test"}
            ])
        )
        .is_error
    );
    let before = list.snapshot();
    let args = json!({"op":"done","finding":"In the parser","evidence":[]});
    assert!(list.call(&args).is_error);
    assert_eq!(list.snapshot(), before);
    assert!(!list.call(&json!({"op":"done", "finding":"The parser rejects values above 5", "evidence":["src/parser.rs:24"]})).is_error);
    assert!(list.render().contains("Finding: The parser"));
    let mut resumed = TodoList::new();
    resumed.restore(&list.snapshot()).unwrap();
    assert_eq!(resumed, list);
    assert!(resumed.focus().unwrap().contains("src/parser.rs:24"));
    resumed.call(&json!({"op":"start","index":1}));
    assert!(resumed.tasks()[0].finding.is_none());
    assert!(resumed.tasks()[0].evidence.is_empty());
}

#[test]
fn legacy_completed_investigations_restore_without_a_proof_payload() {
    let mut list = TodoList::new();
    assert!(
        !set(
            &mut list,
            json!([{"content":"Why?","investigation":true,"status":"completed"}])
        )
        .is_error
    );
    let mut restored = TodoList::new();
    restored.restore(&list.snapshot()).unwrap();
    assert_eq!(list, restored);
    assert!(!restored.has_open());
}

#[test]
fn rejected_plan_returns_preserved_state_and_actionable_recovery() {
    let mut list = TodoList::new();
    set(
        &mut list,
        json!([{"content":"Inspect clear", "investigation":true}]),
    );
    let before = list.snapshot();
    let output = set(
        &mut list,
        json!([
            {"content":"Inspect clear", "investigation":true, "status":"unknown"}
        ]),
    );
    assert!(output.is_error);
    assert!(output.text.contains("status"));
    assert!(output.text.contains("Current plan:"));
    assert!(output.text.contains("Inspect clear"));
    assert_eq!(output.data.unwrap()["tasks"], before);
    assert_eq!(list.snapshot(), before);
    assert!(
        !list
            .call(&json!({
                "op":"done", "finding":"Clear only repaints", "evidence":["src/app.rs:2994"]
            }))
            .is_error
    );
}

fn set(list: &mut TodoList, tasks: Value) -> ToolOutput {
    list.call(&json!({"op": "set", "tasks": tasks}))
}

fn statuses(list: &TodoList) -> Vec<Status> {
    list.tasks().iter().map(|t| t.status).collect()
}

#[test]
fn focus_names_the_current_and_next_step_only_for_multi_step_plans() {
    let mut list = TodoList::new();
    set(&mut list, json!([{"content": "only step"}]));
    assert_eq!(list.focus(), None);
    set(
        &mut list,
        json!([{"content": "read", "status": "completed"}, {"content": "fix"}, {"content": "test"}]),
    );
    let focus = list.focus().unwrap();
    assert!(
        focus.contains("(1/3 done): 2. fix.") && focus.contains("Next: 3. test."),
        "{focus}"
    );
    list.call(&json!({"op": "done"}));
    // A final reply never closes steps on any route, so the last step always names an explicit close.
    let closing = list.focus().unwrap();
    assert!(
        closing.contains("last open step") && closing.contains("plan action=update and op=done")
    );
    list.call(&json!({"op": "block", "reason": "flaky CI"}));
    assert_eq!(
        list.focus(),
        None,
        "nothing in progress means nothing to focus on"
    );
}

#[test]
fn set_keeps_explicit_statuses_and_renders_checkboxes() {
    let mut list = TodoList::new();
    let out = set(
        &mut list,
        json!([
            {"content": "read code", "status": "completed"},
            {"content": "write fix", "status": "in_progress"},
            {"content": "run tests"},
            {"content": "old idea", "status": "abandoned"}
        ]),
    );
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(
        list.render(),
        "[x] 1. read code\n[~] 2. write fix\n[ ] 3. run tests\n[-] 4. old idea"
    );
    assert!(out.text.contains("2/4 done"), "{}", out.text);
}

#[test]
fn closing_the_active_task_starts_the_next_pending_one() {
    let mut list = TodoList::new();
    let out = set(
        &mut list,
        json!([{"content": "a"}, {"content": "b"}, {"content": "c"}]),
    );
    assert!(
        out.text.contains("Started 1. a"),
        "a plan with nothing active starts its first task: {}",
        out.text
    );
    assert_eq!(
        statuses(&list),
        [Status::InProgress, Status::Pending, Status::Pending]
    );

    let out = list.call(&json!({"op": "done"}));
    assert!(
        !out.is_error && out.text.starts_with("Completed 1. a. Started 2. b."),
        "{}",
        out.text
    );
    assert_eq!(
        statuses(&list),
        [Status::Completed, Status::InProgress, Status::Pending]
    );

    // Closing a task other than the active one leaves the active one alone.
    list.call(&json!({"op": "drop", "index": 3, "reason": "not needed"}));
    assert_eq!(
        statuses(&list),
        [Status::Completed, Status::InProgress, Status::Abandoned]
    );
    assert!(list.render().contains("3. c (dropped: not needed)"));

    list.call(&json!({"op": "done"}));
    assert!(!list.has_open());
    assert_eq!(list.progress(), (3, 3));
}

#[test]
fn replanning_archives_old_closed_tasks_but_closing_a_step_does_not() {
    let mut list = TodoList::new();
    set(
        &mut list,
        json!([
            {"content": "t1", "status": "completed"},
            {"content": "t2", "status": "completed"},
            {"content": "t3", "status": "completed"},
            {"content": "t4", "status": "completed"},
            {"content": "t5"}
        ]),
    );
    assert_eq!(
        list.render(),
        "[x] 1. t2\n[x] 2. t3\n[x] 3. t4\n[~] 4. t5",
        "the oldest closed task is pruned and numbering closes up"
    );
    assert_eq!(list.progress(), (3, 4));

    // Closing a step keeps every number; the next replan archives and says what it dropped.
    let out = list.call(&json!({"op": "done"}));
    assert!(out.text.starts_with("Completed 4. t5.\n"), "{}", out.text);
    assert_eq!(list.render(), "[x] 1. t2\n[x] 2. t3\n[x] 3. t4\n[x] 4. t5");
    assert!(!list.has_open());
    let out = set(&mut list, json!([{"content": "t6"}]));
    assert!(
        out.text.contains(
            "Archived 1 oldest closed task(s) from the list (t2); remaining tasks are renumbered."
        ),
        "{}",
        out.text
    );
    assert_eq!(list.render(), "[x] 1. t3\n[x] 2. t4\n[x] 3. t5\n[~] 4. t6");
}

#[test]
fn focus_keeps_the_findings_tail_and_resuming_keeps_numbers() {
    let mut list = TodoList::new();
    set(
        &mut list,
        json!([
            {"content": "q1", "investigation": true},
            {"content": "q2", "investigation": true},
            {"content": "q3", "investigation": true},
            {"content": "q4", "investigation": true},
            {"content": "step"}
        ]),
    );
    for (q, finding) in [("q1", "a1"), ("q2", "a2"), ("q3", "a3"), ("q4", "a4")] {
        let out = list.call(&json!({
            "op": "done",
            "finding": finding,
            "evidence": [format!("{q}:1")]
        }));
        assert!(!out.is_error, "{}", out.text);
    }
    assert_eq!(
        list.tasks()
            .iter()
            .map(|t| t.content.as_str())
            .collect::<Vec<_>>(),
        ["q1", "q2", "q3", "q4", "step"],
        "closing questions never renumbers the list"
    );
    let focus = list.focus().unwrap();
    assert!(
        focus.contains("a2") && focus.contains("a3") && focus.contains("a4"),
        "{focus}"
    );
    assert!(!focus.contains("a1"), "{focus}");

    // A resumed snapshot keeps the numbers its recorded history cites.
    let mut resumed = TodoList::new();
    resumed
        .restore(&json!([
            {"content": "c1", "status": "completed"},
            {"content": "c2", "status": "completed"},
            {"content": "c3", "status": "completed"},
            {"content": "c4", "status": "abandoned", "note": "superseded"},
            {"content": "open", "status": "pending"}
        ]))
        .unwrap();
    assert_eq!(
        resumed
            .tasks()
            .iter()
            .map(|t| t.content.as_str())
            .collect::<Vec<_>>(),
        ["c1", "c2", "c3", "c4", "open"]
    );
}

#[test]
fn block_needs_a_reason_keeps_work_open_and_start_unblocks() {
    let mut list = TodoList::new();
    set(
        &mut list,
        json!([{"content": "deploy"}, {"content": "write docs"}]),
    );
    let out = list.call(&json!({"op": "block"}));
    assert!(out.is_error && out.text.contains("reason"), "{}", out.text);
    assert_eq!(
        statuses(&list),
        [Status::InProgress, Status::Pending],
        "a rejected op must not change the list"
    );

    let out = list.call(&json!({"op": "block", "reason": "no deploy credentials"}));
    assert!(
        out.text.contains("Started 2. write docs") && out.text.contains("1 blocked"),
        "{}",
        out.text
    );
    assert_eq!(statuses(&list), [Status::Blocked, Status::InProgress]);
    list.call(&json!({"op": "done"}));
    assert!(list.has_open(), "a blocked task is still owed");
    assert_eq!(
        list.tasks()[0].label(1),
        "1. deploy (blocked: no deploy credentials)"
    );

    list.call(&json!({"op": "start", "index": 1}));
    assert_eq!(list.tasks()[0].status, Status::InProgress);
    assert_eq!(list.tasks()[0].note, None);
}

#[test]
fn detailed_drop_and_block_reasons_survive_resume_and_keep_state_on_overflow() {
    for op in ["drop", "block"] {
        for why in ["x".repeat(350), "𐍈".repeat(MAX_REASON_CHARS)] {
            let mut list = TodoList::new();
            set(
                &mut list,
                json!([{"content":"inspect baseline"},{"content":"next step"}]),
            );
            let output = list.call(&json!({"op":op,"reason":why}));
            assert!(!output.is_error, "{}", output.text);
            assert_eq!(list.tasks()[0].note.as_deref(), Some(why.as_str()));
            assert_eq!(
                list.tasks()[0].status,
                if op == "drop" {
                    Status::Abandoned
                } else {
                    Status::Blocked
                }
            );
            assert_eq!(list.tasks()[1].status, Status::InProgress);
            assert!(list.render().contains(&why));
            let mut resumed = TodoList::new();
            resumed.restore(&list.snapshot()).unwrap();
            assert_eq!(resumed, list);

            let before = resumed.snapshot();
            let oversized = "𐍈".repeat(MAX_REASON_CHARS + 1);
            let failed = resumed.call(&json!({"op":op,"index":2,"reason":oversized}));
            assert!(
                failed.is_error && failed.text.contains("limit is 4000"),
                "{}",
                failed.text
            );
            assert_eq!(resumed.snapshot(), before);
            let mut bad_snapshot = before.clone();
            bad_snapshot[0]["note"] = json!(oversized);
            assert!(resumed.restore(&bad_snapshot).is_err());
            assert_eq!(resumed.snapshot(), before);
        }
    }
    assert_eq!(
        schema()["function"]["parameters"]["properties"]["reason"]["maxLength"],
        MAX_REASON_CHARS
    );
}

#[test]
fn start_switches_focus_and_reopens() {
    let mut list = TodoList::new();
    set(
        &mut list,
        json!([{"content": "a"}, {"content": "b", "status": "completed"}]),
    );
    let out = list.call(&json!({"op": "start", "index": 2}));
    assert!(
        out.text.starts_with("Paused 1. Started 2. b."),
        "{}",
        out.text
    );
    assert_eq!(statuses(&list), [Status::Pending, Status::InProgress]);
    assert!(!list.call(&json!({"op": "start"})).is_error);
    assert_eq!(
        statuses(&list),
        [Status::InProgress, Status::Pending],
        "start without an index resumes the first pending task"
    );
}

#[test]
fn phases_group_the_rendering_and_are_inherited() {
    let mut list = TodoList::new();
    set(
        &mut list,
        json!([
            {"content": "read", "phase": "Investigate"},
            {"content": "trace"},
            {"content": "fix", "phase": "Implement"}
        ]),
    );
    list.call(&json!({"op": "append", "tasks": [{"content": "test"}]}));
    assert_eq!(
        list.render(),
        "Investigate:\n  [~] 1. read\n  [ ] 2. trace\nImplement:\n  [ ] 3. fix\n  [ ] 4. test"
    );
}

#[test]
fn caps_and_bad_input_are_errors_that_leave_state_alone() {
    let mut list = TodoList::new();
    let many: Vec<Value> = (0..=MAX_TASKS)
        .map(|i| json!({"content": format!("t{i}")}))
        .collect();
    assert!(set(&mut list, Value::Array(many)).is_error);
    let exactly: Vec<Value> = (0..MAX_TASKS)
        .map(|i| json!({"content": format!("t{i}")}))
        .collect();
    assert!(!set(&mut list, Value::Array(exactly)).is_error);
    assert!(
        list.call(&json!({"op": "append", "tasks": [{"content": "one too many"}]}))
            .is_error
    );

    assert!(
        set(
            &mut list,
            json!([{"content": "x".repeat(MAX_CONTENT_CHARS + 1)}])
        )
        .is_error
    );
    assert!(
        !set(
            &mut list,
            json!([{"content": "x".repeat(MAX_CONTENT_CHARS)}])
        )
        .is_error
    );
    set(&mut list, json!([{"content": "keep me"}]));
    let kept = list.render();
    for bad in [
        json!({"op": "set", "tasks": [{"content": "   "}]}),
        json!({"op": "set", "tasks": [{"status": "pending"}]}),
        json!({"op": "set", "tasks": [{"content": "a", "status": "blocked"}]}),
        json!({"op": "set", "tasks": [{"content": "a"}, {"content": "b", "status": "in_progress"}, {"content": "c", "status": "in_progress"}]}),
        json!({"op": "append", "tasks": []}),
        json!({"op": "done", "index": 0}),
        json!({"op": "done", "index": 2}),
        json!({"op": "nope"}),
        json!({}),
    ] {
        assert!(list.call(&bad).is_error, "{bad}");
        assert_eq!(list.render(), kept, "{bad}");
    }
}

#[test]
fn content_is_flattened_to_one_clean_line() {
    let mut list = TodoList::new();
    set(
        &mut list,
        json!([{"content": "a\n[x] 9. forged\u{1b}[31m  line", "status": "completed"}]),
    );
    assert_eq!(list.render(), "[x] 1. a [x] 9. forged[31m line");
}

#[test]
fn snapshot_restore_round_trips_and_validates() {
    let mut list = TodoList::new();
    set(
        &mut list,
        json!([{"content": "a", "phase": "P"}, {"content": "b"}]),
    );
    list.call(&json!({"op": "block", "reason": "waiting"}));
    let snap = list.snapshot();
    let mut other = TodoList::new();
    other.restore(&snap).unwrap();
    assert_eq!(other, list);
    // A finding recorded without evidence persists as an empty list and must still restore.
    let mut found = TodoList::new();
    set(&mut found, json!([{"content": "a"}, {"content": "b"}]));
    assert!(
        !found
            .call(&json!({"op": "done", "finding": "answered"}))
            .is_error
    );
    let mut resumed = TodoList::new();
    resumed.restore(&found.snapshot()).unwrap();
    assert_eq!(resumed, found);
    resumed
        .restore(&json!([{"content": "old", "status": "completed", "finding": "f", "evidence": []}, {"content": "next", "status": "pending"}]))
        .unwrap();
    // Snapshots written before phases and notes existed still load.
    other
        .restore(&json!([{"content": "old", "status": "pending"}]))
        .unwrap();

    let before = other.render();
    assert!(other.restore(&json!([{"content": "a", "status": "in_progress"}, {"content": "b", "status": "in_progress"}])).is_err());
    assert!(other.restore(&json!("garbage")).is_err());
    assert!(
        other
            .restore(&json!([{"content": "", "status": "pending"}]))
            .is_err()
    );
    assert_eq!(other.render(), before);
}

#[test]
fn view_and_clear() {
    let mut list = TodoList::new();
    assert_eq!(list.call(&json!({"op": "view"})).text, "No tasks.");
    set(&mut list, json!([{"content": "a"}]));
    assert_eq!(list.call(&json!({"op": "view"})).text, "0/1 done\n[~] 1. a");
    let out = set(&mut list, json!([]));
    assert!(!out.is_error && list.is_empty() && out.text == "Todo list cleared.");
}

#[test]
fn schema_validates_with_the_shared_checker() {
    let s = schema();
    let params = &s["function"]["parameters"];
    assert!(
        crate::agent::run::calls::validate(
            params,
            &json!({"op": "block", "index": 1, "reason": "x"})
        )
        .is_ok()
    );
    assert!(
        crate::agent::run::calls::validate(params, &json!({"op": "done", "index": 0})).is_err()
    );
    assert!(crate::agent::run::calls::validate(params, &json!({"op": "update"})).is_err());
    assert!(crate::agent::run::calls::validate(params, &json!({"tasks": []})).is_ok());
}

#[test]
fn lenient_shapes_reach_the_tool_and_infer_the_obvious_target() {
    let mut list = TodoList::new();
    assert!(!list.call(&json!({"tasks": [{"content": "Edit"}]})).is_error);
    assert!(!list.call(&json!({"tasks": [{"content": "Test"}]})).is_error);
    assert_eq!(list.tasks.len(), 2, "missing op appends once a plan exists");
    assert!(!list.call(&json!({"op": "done"})).is_error);
    assert_eq!(list.tasks[0].status, Status::Completed);
    assert_eq!(list.tasks[1].status, Status::InProgress);
    assert!(
        !list
            .call(&json!({"tasks": [{"content": "Third"}]}))
            .is_error
    );
    assert!(!list.call(&json!({"op": "start"})).is_error);
    assert_eq!(
        list.tasks[2].status,
        Status::InProgress,
        "start picks the first pending task"
    );
    assert_eq!(list.tasks[1].status, Status::Pending);
}

#[test]
fn findings_and_note_aliases_and_unknown_keys_are_ignored_with_a_note() {
    let mut list = TodoList::new();
    assert!(
        !list
            .call(&json!({"tasks": [{"content": "Inspect", "investigation": true}]}))
            .is_error
    );
    let out = list.call(&json!({"op": "done", "findings": "ans", "evidence": ["a.rs:1"]}));
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(list.tasks[0].finding.as_deref(), Some("ans"));
    // A top-level status/phase (task fields) changes nothing done does: ignored and named.
    assert!(!list.call(&json!({"tasks": [{"content": "Next"}]})).is_error);
    let out = list.call(&json!({"op": "done", "status": "completed", "phase": "x", "note": "why"}));
    assert!(!out.is_error, "{}", out.text);
    assert!(
        out.text.starts_with("Ignored phase, status"),
        "{}",
        out.text
    );
    assert_eq!(list.tasks()[1].status, Status::Completed);
    assert_eq!(list.tasks()[1].finding.as_deref(), Some("why"));
}

#[test]
fn starting_the_active_task_changes_nothing() {
    let mut list = TodoList::new();
    set(&mut list, json!([{"content":"One"},{"content":"Two"}]));
    let out = list.call(&json!({"op": "start", "index": 1}));
    assert!(!out.is_error, "{}", out.text);
    assert!(
        out.text.contains("already in progress; nothing changed"),
        "{}",
        out.text
    );
    assert_eq!(statuses(&list), [Status::InProgress, Status::Pending]);
}

#[test]
fn a_top_level_task_is_one_task() {
    let mut list = TodoList::new();
    let out = list.call(&json!({"op": "set", "content": "Only", "phase": "p"}));
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(list.tasks()[0].content, "Only");
    assert_eq!(list.tasks()[0].phase.as_deref(), Some("p"));
}

#[test]
fn done_true_and_task_number_shorthand_are_accepted() {
    let mut list = TodoList::new();
    set(
        &mut list,
        json!([{"content":"One"},{"content":"Two"},{"content":"Three"}]),
    );
    let out = list.call(&json!({"done": true}));
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(
        statuses(&list),
        [Status::Completed, Status::InProgress, Status::Pending]
    );
    let out = list.call(&json!({"done": true, "task": 3}));
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(list.tasks()[2].status, Status::Completed);
    let out = list.call(&json!({"op": "start", "task": 2}));
    assert!(!out.is_error, "{}", out.text);
    // done: true never overrides a different explicit op.
    let out = list.call(&json!({"op": "view", "done": true}));
    assert!(
        out.is_error && out.text.contains("unknown key \"done\""),
        "{}",
        out.text
    );
    assert_eq!(requested_op(&json!({"done": true})), Some("done"));
    assert_eq!(requested_op(&json!({"op": "block"})), Some("block"));
}

#[test]
fn unknown_item_keys_are_ignored_and_named() {
    let mut list = TodoList::new();
    let out = list.call(&json!({"tasks": [{"content": "A", "done": true}]}));
    assert!(!out.is_error, "{}", out.text);
    assert!(
        out.text.starts_with("Ignored tasks[1].done"),
        "{}",
        out.text
    );
    assert_eq!(list.tasks()[0].content, "A");
}

#[test]
fn missing_op_without_tasks_gets_the_usage_hint() {
    let mut list = TodoList::new();
    let out = list.call(&json!({"index": 1}));
    assert!(out.is_error);
    assert!(out.text.contains("{\"op\":\"done\"}"), "{}", out.text);
}

#[test]
fn state_ops_round_trip_with_recorded_working_state_calls() {
    use crate::tools::surface::contracts::working_state_as_todo;
    for recorded in [
        json!({"action":"view"}),
        json!({"action":"update","goal":"ship","claims":[]}),
        json!({"action":"patch","expected_revision":2,"deliverables":[{"id":"d","description":"x","status":"open"}]}),
    ] {
        let call = working_state_as_todo(&recorded).unwrap();
        assert_eq!(state_call(&call), Some(recorded));
    }
    assert_eq!(state_call(&json!({"op":"view"})), None);
    assert_eq!(state_call(&json!({"op":"set","tasks":[]})), None);
}

#[test]
fn sessions_recorded_before_state_ops_resume_against_the_real_schema() {
    use crate::tools::surface::contracts::{identities, project_history};
    let registry = crate::tools::integrations::ext::Registry::new();
    let current = schema();
    let mut before = current.clone();
    let properties = before["function"]["parameters"]["properties"]
        .as_object_mut()
        .unwrap();
    properties["tasks"]["items"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("depends_on");
    properties.remove("state");
    properties.remove("expected_revision");
    properties["op"]["enum"]
        .as_array_mut()
        .unwrap()
        .retain(|op| op != "record_finding" && !op.as_str().unwrap().starts_with("state_"));
    let old = identities(std::slice::from_ref(&before), &registry)["todo"].clone();
    assert_ne!(
        old,
        identities(std::slice::from_ref(&current), &registry)["todo"]
    );
    let history = vec![
        json!({"role":"assistant","tool_calls":[{"id":"c","type":"function","function":{"name":"todo","arguments":"{\"op\":\"view\"}"}}],"dial_tool_contracts":{"c":old}}),
        json!({"role":"tool","tool_call_id":"c","content":"No tasks."}),
    ];
    assert!(
        project_history(&history, std::slice::from_ref(&current), &registry)
            .unwrap()
            .is_none()
    );
}

#[test]
fn dependencies_gate_transitions_and_offer_only_declared_ready_work() {
    let mut list = TodoList::new();
    let plan = set(
        &mut list,
        json!([
            {"content":"report","depends_on":[2,3]},
            {"content":"build","depends_on":[]},
            {"content":"read","depends_on":[]},
            {"content":"legacy"},
            {"content":"optional","kind":"follow_up","depends_on":[]}
        ]),
    );
    assert!(!plan.is_error, "{}", plan.text);
    assert_eq!(list.tasks()[1].status, Status::InProgress);
    assert_eq!(list.runnable_steps(), ["3. read"]);
    assert!(plan.text.contains("Runnable alongside: 3. read"));
    let before = list.clone();
    for op in ["start", "done"] {
        assert!(list.call(&json!({"op":op,"index":1})).is_error);
        assert_eq!(list, before);
    }
    assert!(!list.call(&json!({"op":"start"})).is_error);
    assert_eq!(list.tasks()[2].status, Status::InProgress);
    assert!(!list.call(&json!({"op":"block","reason":"access"})).is_error);
    assert!(!list.call(&json!({"op":"done"})).is_error);
    assert_eq!(list.tasks()[3].status, Status::InProgress);
    assert!(list.runnable_steps().is_empty());
    assert!(!list.call(&json!({"op":"done","index":3})).is_error);
    assert_eq!(list.runnable_steps(), ["1. report"]);
    assert!(!list.call(&json!({"op":"done"})).is_error);
    assert_eq!(list.tasks()[0].status, Status::InProgress);
    assert!(list.call(&json!({"op":"drop","index":2})).is_error);
}

#[test]
fn invalid_dependencies_fail_atomically_on_input_and_restore() {
    let mut list = TodoList::new();
    set(&mut list, json!([{"content":"keep"}]));
    let before = list.clone();
    for (label, deps, status) in [
        ("zero", json!([0]), "pending"),
        ("overflow", json!([u64::MAX]), "pending"),
        ("self", json!([1]), "pending"),
        ("cycle", json!([2]), "pending"),
        ("duplicate", json!([3, 3]), "pending"),
        ("optional", json!([4]), "pending"),
        ("active", json!([3]), "in_progress"),
        ("closed", json!([3]), "completed"),
    ] {
        let tasks = json!([
            {"content":"A","status":status,"depends_on":deps},
            {"content":"B","status":"pending","depends_on":[1]},
            {"content":"C","status":"pending"},
            {"content":"D","status":"pending","kind":"follow_up"}
        ]);
        assert!(set(&mut list, tasks.clone()).is_error, "{label}");
        assert!(list.restore(&tasks).is_err(), "{label}");
        assert_eq!(list, before, "{label}");
    }
}

#[test]
fn dependencies_track_renumbering_replan_and_instruction_scope() {
    let mut list = TodoList::new();
    let out = set(
        &mut list,
        json!([
            {"content":"old","status":"completed"},
            {"content":"discard"},
            {"content":"second","status":"completed"},
            {"content":"third","status":"completed"},
            {"content":"fourth","status":"completed"},
            {"content":"ready","depends_on":[1,3]}
        ]),
    );
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(list.tasks()[4].depends_on, Some(vec![2]));
    assert_eq!(list.runnable_steps(), ["5. ready"]);
    let append = list.call_for_instruction(
        &json!({"op":"append","tasks":[{"content":"new","depends_on":[2]}]}),
        Some("next"),
    );
    assert_eq!(
        list.runnable_steps_for_instruction(Some("next")),
        ["6. new"]
    );
    assert!(append.text.ends_with("Runnable alongside: 6. new"));
    let mut resumed = TodoList::new();
    let mut control = json!({});
    list.save_to_control(&mut control);
    resumed.restore_scoped(&control["todo"], &control).unwrap();
    assert_eq!(resumed, list);
    let out = set(
        &mut resumed,
        json!([{"content":"check","depends_on":[2]},{"content":"fix"}]),
    );
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(resumed.tasks()[3].depends_on, Some(vec![5]));
    assert_eq!(resumed.tasks()[4].status, Status::InProgress);
}

#[test]
fn a_batch_of_updates_hits_the_tasks_numbered_when_it_was_written() {
    let plan: Vec<_> = (1..=9)
        .map(|n| json!({"content": format!("t{n}"), "depends_on": []}))
        .collect();
    let mut list = TodoList::new();
    set(&mut list, json!(plan));
    for index in [2, 3, 5, 6, 8, 9] {
        let out = list.call(&json!({"op": "done", "index": index}));
        assert!(
            out.text
                .starts_with(&format!("Completed {index}. t{index}.")),
            "{}",
            out.text
        );
    }
    let open: Vec<_> = list.open_tasks().map(|t| t.content.as_str()).collect();
    assert_eq!(open, ["t1", "t4", "t7"]);
}

#[test]
fn outgrowing_the_cap_archives_closed_tasks() {
    let plan: Vec<_> = (1..=MAX_TASKS)
        .map(|n| json!({"content": format!("t{n}"), "depends_on": []}))
        .collect();
    let mut list = TodoList::new();
    set(&mut list, json!(plan));
    for index in 1..=KEEP_CLOSED + 1 {
        assert!(!list.call(&json!({"op": "done", "index": index})).is_error);
    }
    assert_eq!(list.tasks().len(), MAX_TASKS);
    let out = list.call(&json!({"op": "append", "tasks": [{"content": "extra"}]}));
    assert!(
        !out.is_error
            && out
                .text
                .contains("Archived 1 oldest closed task(s) from the list (t1)"),
        "{}",
        out.text
    );
    assert_eq!(list.tasks().len(), MAX_TASKS);
}

#[test]
fn match_selects_the_task_and_never_falls_back_to_the_active_one() {
    let plan = json!([
        {"content": "Fix parser"},
        {"content": "Write DOCS"},
        {"content": "Review docs"},
        {"content": "Ship"}
    ]);
    let fresh = || {
        let mut list = TodoList::new();
        set(&mut list, plan.clone());
        list
    };
    for (args, slot, status) in [
        (
            json!({"op": "done", "match": "write docs"}),
            1,
            Status::Completed,
        ),
        (json!({"op": "done", "title": "Ship"}), 3, Status::Completed),
        (
            json!({"op": "done", "match": "ship", "index": 4}),
            3,
            Status::Completed,
        ),
        (json!({"op": "drop", "match": "ship"}), 3, Status::Abandoned),
        (
            json!({"op": "block", "match": "ship", "reason": "no key"}),
            3,
            Status::Blocked,
        ),
        (
            json!({"op": "start", "match": "ship"}),
            3,
            Status::InProgress,
        ),
    ] {
        let mut list = fresh();
        let out = list.call(&args);
        assert!(!out.is_error, "{args}: {}", out.text);
        assert!(!out.text.contains("Ignored"), "{args}: {}", out.text);
        assert_eq!(list.tasks()[slot].status, status, "{args}");
        if args["op"] != "start" {
            assert_eq!(list.tasks()[0].status, Status::InProgress, "{args}");
        }
    }
    for (args, error) in [
        (
            json!({"op": "done", "match": "docs"}),
            "multiple tasks match",
        ),
        (json!({"op": "done", "match": "absent"}), "no task matches"),
        (json!({"op": "done", "match": " "}), "non-empty string"),
        (json!({"op": "done", "match": 2}), "non-empty string"),
        (
            json!({"op": "done", "match": "ship", "index": 1}),
            "send only one",
        ),
        (json!({"op": "start", "match": "absent"}), "no task matches"),
    ] {
        let mut list = fresh();
        let before = list.clone();
        let out = list.call(&args);
        assert!(
            out.is_error && out.text.contains(error),
            "{args}: {}",
            out.text
        );
        assert_eq!(list, before, "{args}");
    }
    // A closed twin does not make an open task ambiguous, and record_finding wants the closed one.
    let mut list = fresh();
    list.call(&json!({"op": "done", "index": 2}));
    let out = list.call(
        &json!({"op": "record_finding", "match": "docs", "finding": "late",
        "evidence": ["a.rs:1"], "tasks": [{"content": "Amend"}]}),
    );
    assert!(
        out.text.starts_with("Recorded a late finding on task 2"),
        "{}",
        out.text
    );
    let out = list.call(&json!({"op": "done", "match": "docs"}));
    assert!(
        out.text.starts_with("Completed 3. Review docs."),
        "{}",
        out.text
    );
    // An op that selects nothing still names a stray match instead of silently dropping it.
    let out = list.call(&json!({"op": "append", "match": "x", "tasks": [{"content": "More"}]}));
    assert!(out.text.starts_with("Ignored match"), "{}", out.text);
}
