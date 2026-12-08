use super::*;
use serde_json::{Value, json};

fn call(id: usize, name: &str) -> ToolCall {
    ToolCall {
        id: format!("read-{id}"),
        name: name.into(),
        arguments: json!({"path":format!("source-{id}.rs")}),
        malformed_arguments: false,
    }
}
fn observations(research: &mut Research, rounds: u32, batch: usize) {
    let start = research.rounds;
    for round in start..start + rounds {
        for index in 0..batch {
            research.observe(
                &call(round as usize * batch + index, "read"),
                &ToolOutput::ok(format!("new evidence {round}/{index}")),
                false,
            );
        }
        research.round();
    }
}
#[test]
fn slow_observation_cue_is_advisory_on_both_routes_and_resets_on_progress() {
    for capped in [false, true] {
        let mut research = Research::default();
        let read = call(0, "read");
        let evidence = ToolOutput::ok("evidence".into());
        // Time on a failed or bookkeeping-only round is not observation time.
        research.note_reply(&[], Duration::from_secs(600));
        research.observe(&read, &ToolOutput::err("missing file"), false);
        research.round();

        for seconds in [30, 29] {
            research.note_reply(&[], Duration::from_secs(seconds));
            research.observe(&read, &evidence, false);
            research.round();
            assert!(research.cue(capped).is_none());
        }
        research.note_reply(&[], Duration::from_secs(1));
        research.observe(&read, &evidence, false);
        research.round();
        let cue = research.cue(capped).expect("slow observation advisory");
        assert!(!research.exhausted(capped));
        research.note_reply(&[cue], Duration::from_secs(90));
        research.observe(&read, &evidence, false);
        research.round();
        assert!(research.cue(capped).is_none());

        research.note_reply(&[], Duration::from_secs(300));
        research.observe(&call(1, "edit"), &evidence, true);
        research.observe(&read, &evidence, false);
        research.round();
        observations(&mut research, 2, 1);
        assert!(research.cue(capped).is_none());
    }
}

#[test]
fn one_slow_round_and_superseded_reply_timing_do_not_trigger_the_cue() {
    let mut research = Research::default();
    research.note_reply(&[], Duration::from_secs(120));
    observations(&mut research, 1, 1);
    assert!(research.cue(false).is_none());

    let mut research = Research::default();
    research.note_reply(&[], Duration::from_secs(120));
    research.note_reply(&[], Duration::from_secs(1));
    observations(&mut research, 2, 1);
    assert!(research.cue(false).is_none());
}

#[test]
fn bookkeeping_failures_and_no_op_edits_do_not_reset_observations() {
    let mut research = Research::default();
    observations(&mut research, LEAN_CUE_ROUNDS, 1);
    for name in ["todo", "working_state", "edit", "tool_load", "bg"] {
        research.observe(&call(100, name), &ToolOutput::ok("ok".into()), false);
        research.observe(&call(100, "read"), &ToolOutput::err("missing file"), false);
        research.round();
    }
    assert_eq!(research.rounds, LEAN_CUE_ROUNDS);
    // A real milestone resets the window; other reads in the same batch do not count a round.
    research.observe(
        &call(101, "edit"),
        &ToolOutput::ok("committed".into()),
        true,
    );
    research.observe(
        &call(102, "read"),
        &ToolOutput::ok("verification input".into()),
        false,
    );
    research.round();
    assert_eq!(research.rounds, 0);
    observations(&mut research, LEAN_CUE_ROUNDS - 1, 1);
    assert!(research.cue(true).is_none());
}

fn lookup(id: usize, name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        id: format!("lookup-{id}"),
        name: name.into(),
        arguments,
        malformed_arguments: false,
    }
}

#[test]
fn capped_routes_keep_three_productive_rounds_after_the_cue() {
    let mut research = Research::default();
    observations(&mut research, LEAN_CUE_ROUNDS - 1, 25);
    assert!(research.cue(true).is_none());
    observations(&mut research, 1, 25);
    let cue = research.cue(true).expect("cue at the old checkpoint");
    research.confirm_cue(&[]);
    assert!(
        research.cue(true).is_some(),
        "an unsent cue must remain due"
    );
    research.confirm_cue(&[cue]);
    assert!(research.cue(true).is_none());
    observations(&mut research, 2, 25);
    assert!(!research.exhausted(true));
    observations(&mut research, 1, 25);
    assert!(research.exhausted(true));
    assert!(!research.exhausted(false));
}

#[test]
fn successful_lookup_rounds_count_toward_the_cue() {
    let lookups = [
        ("skill", json!({"name":"rust-best-practices"})),
        (
            "memory",
            json!({"action":"recall","query":"research checkpoint"}),
        ),
        ("tool_search", json!({"query":"web"})),
        (
            "codebase_memory",
            json!({"action":"recall","query":"research workflow"}),
        ),
        ("codebase_memory", json!({"action":"architecture"})),
        ("peers", json!({"action":"list"})),
    ];
    let mut research = Research::default();
    for (index, (name, arguments)) in lookups.into_iter().enumerate() {
        research.observe(
            &lookup(index, name, arguments),
            &ToolOutput::ok(format!("lookup evidence {index}")),
            false,
        );
        research.round();
        assert_eq!(research.rounds, index as u32 + 1);
    }
    // Lookups fill the window exactly like reads.
    observations(&mut research, LEAN_CUE_ROUNDS - 6, 1);
    assert!(research.cue(true).is_some());
}

#[test]
fn each_counted_lookup_variant_advances_one_round() {
    let variants = [
        ("skill", json!({"name":"test-runner"})),
        ("memory", json!({"action":"recall","query":"loop guard"})),
        ("tool_search", json!({"query":"github"})),
        ("codebase_memory", json!({"action":"recall"})),
        ("codebase_memory", json!({"action":"architecture"})),
        ("codebase_memory", json!({"action":"impact"})),
        ("codebase_memory", json!({"action":"refresh"})),
        ("peers", json!({})),
        ("peers", json!({"action":"list"})),
    ];
    for (name, arguments) in variants {
        let mut research = Research::default();
        research.observe(
            &lookup(0, name, arguments.clone()),
            &ToolOutput::ok("lookup evidence".into()),
            false,
        );
        research.round();
        assert_eq!(research.rounds, 1, "{name} {arguments}");
    }
}

#[test]
fn lookup_mutations_and_bookkeeping_neither_advance_nor_reset_the_window() {
    let mut research = Research::default();
    observations(&mut research, 2, 1);
    let mutations = [
        ("codebase_memory", json!({"action":"remember"})),
        ("codebase_memory", json!({"action":"forget"})),
        ("codebase_memory", json!({"action":"invalidate"})),
        ("codebase_memory", json!({})),
        ("peers", json!({"action":"claim"})),
        ("peers", json!({"action":"send"})),
        ("peers", json!({"action":"clear"})),
    ];
    for (index, (name, arguments)) in mutations.into_iter().enumerate() {
        research.observe(
            &lookup(index, name, arguments),
            &ToolOutput::ok("ok".into()),
            false,
        );
        research.round();
    }
    assert_eq!(research.rounds, 2);
    observations(&mut research, 1, 1);
    assert_eq!(research.rounds, 3);
}

#[test]
fn failed_lookup_rounds_never_trigger_the_cue() {
    let mut research = Research::default();
    for index in 0..LEAN_CUE_ROUNDS as usize {
        research.observe(
            &lookup(index, "skill", json!({"name":"missing"})),
            &ToolOutput::err("unknown skill"),
            false,
        );
        research.observe(
            &lookup(index, "codebase_memory", json!({"action":"recall"})),
            &ToolOutput::err("memory unavailable"),
            false,
        );
        research.round();
    }
    assert_eq!(research.rounds, 0);
    assert!(research.cue(true).is_none());
}

#[test]
fn advisory_routes_get_one_late_cue_without_exhausting_the_window() {
    let mut research = Research::default();
    observations(&mut research, ADVISORY_ROUNDS - 1, 1);
    assert!(research.cue(false).is_none());
    observations(&mut research, 1, 1);
    let cue = research.cue(false).expect("late advisory cue");
    research.confirm_cue(&[cue]);
    observations(&mut research, ADVISORY_ROUNDS, 1);
    assert!(research.cue(false).is_none());
    assert!(!research.exhausted(false));
}
