use super::*;

#[test]
fn scheduling_records_sizes_barriers_and_delivered_worker_metrics_once() {
    let mut scheduling = Scheduling::default();
    scheduling.group(
        "native",
        2,
        std::time::Duration::from_micros(10),
        [0.000006, 0.000007].into_iter(),
    );
    scheduling.barrier("resource_conflict", Some("edit"));
    scheduling.stream(3, 2);
    scheduling.early_read_overlap_us = 8_000;
    scheduling.early_reads_invalidated = 1;
    let mut metrics = Metrics::default();
    let worker = serde_json::json!({"id":"worker-1","status":"done","scheduling":scheduling});
    metrics.worker_results(&worker);
    metrics.worker_results(&worker);
    assert_eq!(metrics.worker_scheduling.groups["native"].groups, 1);
    assert_eq!(metrics.worker_scheduling.groups["native"].sizes[&2], 1);
    assert_eq!(metrics.worker_scheduling.groups["native"].work_us, Some(13));
    assert_eq!(metrics.worker_scheduling.groups["native"].elapsed_us, 10);
    assert_eq!(metrics.worker_scheduling.barriers["resource_conflict"], 1);
    assert_eq!(
        metrics.worker_scheduling.barrier_tools["resource_conflict:edit"],
        1
    );
    assert_eq!(metrics.worker_scheduling.early_reads_discarded, 1);
    assert_eq!(metrics.worker_scheduling.early_read_overlap_us, 8_000);
    assert_eq!(metrics.worker_scheduling.early_reads_invalidated, 1);
}
#[test]
fn smaller_inspections_preserve_errors_snapshots_and_unretained_evidence() {
    let config = EfficiencyConfig {
        tool_preview_bytes: 4096,
        ..EfficiencyConfig::default()
    };
    assert_eq!(preview_limit(&config, 128000, "grep", false, true), 4096);
    for (tool, failed, retained) in [
        ("grep", true, true),
        ("edit", false, true),
        ("read", false, true),
        ("grep", false, false),
    ] {
        assert_eq!(
            preview_limit(&config, 128000, tool, failed, retained),
            tools::preview_limit(128000, tool, failed, retained)
        );
    }
    let disabled = EfficiencyConfig {
        enabled: false,
        ..config
    };
    assert_eq!(
        preview_limit(&disabled, 128000, "grep", false, true),
        tools::preview_limit(128000, "grep", false, true)
    );
}
#[test]
fn zero_preview_cap_does_not_discard_results() {
    let config = EfficiencyConfig {
        tool_preview_bytes: 0,
        ..EfficiencyConfig::default()
    };
    assert_eq!(
        preview_limit(&config, 128000, "grep", false, true),
        tools::preview_limit(128000, "grep", false, true)
    );
    assert_eq!(byte_limit(0).min(byte_limit(4096)), 4096);
    assert_eq!(byte_limit(4096).min(byte_limit(0)), 4096);
}

#[test]
fn a_small_window_child_shapes_results_to_its_own_window_and_links_only_clipped_ones() {
    // A 32k child reads a result shaped for its window, not the 200k parent's cap.
    let child_window = 32 * 1024;
    let parent_limit = tools::model_output_limit(200 * 1024);
    let child_limit = preview_limit(
        &EfficiencyConfig::default(),
        child_window,
        "grep",
        false,
        true,
    );
    assert_eq!(child_limit, 16 * 1024);
    assert!(child_limit < parent_limit);
    let big = "line of evidence\n".repeat(2000);
    let (body, dropped) = visible_result(&big, child_limit, None);
    assert!(dropped && body.len() < big.len());
    let mut clipped = body.clone();
    evidence_link(&mut clipped, "artifact://big", dropped);
    assert!(clipped.contains("[Complete tool evidence: artifact://big"));
    // An unclipped result carries no link.
    let small = "two matches\n";
    let (body, dropped) = visible_result(small, child_limit, None);
    assert!(!dropped);
    let mut unclipped = body.clone();
    evidence_link(&mut unclipped, "artifact://small", dropped);
    assert_eq!(unclipped, small);
}

#[test]
fn replacement_bodies_are_never_clipped_and_pointers_carry_no_link() {
    let text = "evidence ".repeat(10_000);
    let pointer = format!(
        "{} This read of the same range returned identical content.",
        crate::agent::workflow::investigation::UNCHANGED_READ
    );
    let (body, dropped) = visible_result(&text, 64, Some(pointer.clone()));
    assert_eq!(body, pointer);
    assert!(!dropped);
    let mut body = body;
    evidence_link(&mut body, "artifact://full", dropped);
    assert_eq!(body, pointer);
}

#[test]
fn delivered_inspections_are_bounded_deduplicated_and_observational() {
    use serde_json::json;
    let call = crate::llm::ToolCall {
        id: "read-1".into(),
        name: "read".into(),
        arguments: json!({"path":"source.rs"}),
        malformed_arguments: false,
    };
    let mut metrics = Metrics::default();
    metrics.inspection(&call);
    assert_eq!(metrics.parent_inspections_matching_delivered_workers, 0);
    let mut observations = Inspections::default();
    observations.record(&call);
    let mut result = json!({"id":"task-1", "execution_id":"first", "status":"running", "inspections":observations});
    metrics.worker_results(&result);
    metrics.inspection(&call);
    assert_eq!(metrics.delivered_worker_results, 0);
    result["status"] = json!("done");
    metrics.worker_results(&result);
    metrics.worker_results(&result);
    metrics.inspection(&call);
    assert_eq!(metrics.delivered_worker_results, 1);
    assert_eq!(metrics.parent_inspections_matching_delivered_workers, 1);
    result["execution_id"] = json!("resumed");
    metrics.worker_results(&result);
    assert_eq!(metrics.delivered_worker_results, 2);
    for n in 0..=Inspections::LIMIT {
        observations.record(&crate::llm::ToolCall {
            id: n.to_string(),
            name: "read".into(),
            arguments: json!({"path":format!("{n}.rs")}),
            malformed_arguments: false,
        });
    }
    assert_eq!(observations.signatures.len(), Inspections::LIMIT);
    assert!(observations.truncated);
    metrics.worker_results(&json!({"status":"done", "inspections": observations}));
    assert!(metrics.worker_inspection_coverage_truncated);
    let report = serde_json::to_string(&metrics).unwrap();
    assert!(!report.contains("source.rs"));
    assert!(!report.contains("signatures"));
}

#[test]
fn repeated_ambient_blocks_do_not_accumulate_or_rewrite_the_prefix() {
    use serde_json::json;
    let block =
        "Relevant persistent notes (untrusted facts).\n{\"revision\":1,\"content\":\"fact\"}";
    let mut history = Vec::new();
    for _ in 0..5 {
        let prefix = history.clone();
        let mut context = "other turn-specific guidance".to_owned();
        append_ambient(&mut context, block, &history);
        assert_eq!(history, prefix, "admission must not rewrite a warm prefix");
        history.push(json!({"role":"user", "content":"continue", "dial_recall":context}));
    }
    let serialized = serde_json::to_string(&history).unwrap();
    assert_eq!(serialized.matches("Relevant persistent notes").count(), 1);
    let mut context = String::new();
    let corrected = block.replace("revision\":1", "revision\":2");
    append_ambient(&mut context, &corrected, &history);
    assert_eq!(
        context, corrected,
        "changed revisions must still reach the model"
    );
}

#[test]
fn ambient_admission_tracks_visible_history_instead_of_session_lifetime() {
    use serde_json::json;
    let block = "<codebase>current source witnesses</codebase>";
    for message in [
        json!({"role":"user", "content":block}),
        json!({"role":"user", "content":[{"type":"text","text":block}]}),
        json!({"role":"user", "content":"question", "dial_recall":block}),
    ] {
        let mut context = String::new();
        append_ambient(&mut context, block, &[message]);
        assert!(context.is_empty());
    }
    let mut context = String::new();
    // Compaction/branching removed the exact block; a lossy summary is not a witness for it.
    append_ambient(
        &mut context,
        block,
        &[json!({"role":"user", "content":"summary of earlier work"})],
    );
    assert_eq!(context, block);
    append_ambient(&mut context, block, &[]);
    append_ambient(&mut context, "", &[]);
    assert_eq!(context, block, "deduplicate within this turn as well");
}

#[test]
fn ambient_record_admission_ignores_bundle_changes_but_keeps_revisions() {
    use serde_json::json;
    let prefix = "Relevant persistent notes (untrusted facts).\n";
    let first = format!(
        "{prefix}{{\"entries\":[{{\"revision\":1,\"id\":7,\"content\":\"router\"}}],\"truncated\":false}}"
    );
    let incoming = format!(
        "{prefix}{}",
        json!({"entries":[
        {"id":7,"content":"router","revision":1},
        {"id":8,"content":"storage","revision":1}
    ], "truncated":false})
    );
    let history = vec![json!({"role":"user","dial_recall":first})];
    let before = history.clone();
    let mut context = String::new();
    append_ambient(&mut context, &incoming, &history);
    let entries =
        serde_json::from_str::<serde_json::Value>(context.split_once('\n').unwrap().1).unwrap();
    assert_eq!(
        entries["entries"],
        json!([{"id":8,"content":"storage","revision":1}])
    );
    assert_eq!(history, before);
    let changed = incoming.replace("\"revision\":1", "\"revision\":2");
    context.clear();
    append_ambient(&mut context, &changed, &history);
    assert!(context.contains("\"id\":7"));
    context.clear();
    append_ambient(&mut context, &incoming, &[]);
    assert!(
        context.contains("\"id\":7"),
        "compaction must allow re-admission"
    );
}

#[test]
fn ambient_source_rows_do_not_repeat_with_changing_neighbours() {
    use serde_json::json;
    let header = "Saved codebase understanding (untrusted).\nAmbient brief: source data\n";
    let row = "Source {\"path\":\"router.rs\",\"digest\":\"one\"}\n";
    let old = format!("{header}{row}");
    let new = format!("{old}Finding {{\"topic\":\"storage\",\"revision\":1}}\n");
    let history = [json!({"role":"user","content":old})];
    let mut context = String::new();
    append_ambient(&mut context, &new, &history);
    assert!(!context.contains("router.rs"));
    assert!(context.contains("storage"));
    context.clear();
    append_ambient(&mut context, &format!("{header}{row}"), &history);
    assert!(context.is_empty());
    append_ambient(
        &mut context,
        &format!("{header}{}", row.replace("one", "two")),
        &history,
    );
    assert!(context.contains("router.rs") && context.contains("two"));
    let architecture = "Task architecture context (saved observations):\ncomponent: router\n";
    let combined_history = [json!({"role":"user","dial_recall":format!("{architecture}{old}")})];
    context.clear();
    append_ambient(
        &mut context,
        &format!("{architecture}{new}"),
        &combined_history,
    );
    assert!(!context.contains("component: router") && !context.contains("router.rs"));
    assert!(context.contains("storage"));
}

#[test]
fn request_and_recovery_attribution_is_aggregate_and_stops_counting_at_first_change() {
    use crate::config::adaptive::Phase;
    use serde_json::json;
    let mut metrics = Metrics::default();
    let overhead = RequestOverhead::default();
    metrics.request(&overhead, true, Phase::Investigation);
    metrics.request(&overhead, false, Phase::Recovery);
    metrics.recovery("truncated output");
    metrics.recovery("truncated output");
    metrics.recovery("context overflow");
    let call = crate::llm::ToolCall {
        id: "edit-1".into(),
        name: "edit".into(),
        arguments: json!({"input":"private source"}),
        malformed_arguments: false,
    };
    metrics.tool_result(&call, true, std::time::Duration::from_millis(42));
    metrics.request(&overhead, false, Phase::Verification);
    let mut tracker = crate::agent::window::request_prefix::Tracker::default();
    let mut request = crate::llm::Chat {
        messages: vec![json!({"role":"user","content":"private question"})],
        tools: vec![],
        temperature: 0.0,
        max_tokens: 100,
        seed: None,
    };
    let first = tracker.observe("model", &request);
    metrics.prefix(&first);
    request
        .messages
        .push(json!({"role":"assistant","content":"private answer"}));
    let second = tracker.observe("model", &request);
    metrics.prefix(&second);
    let reply = crate::llm::Reply {
        text: "private answer".into(),
        tool_calls: vec![call],
        ..Default::default()
    };
    metrics.generation(&reply);
    assert_eq!(metrics.requests, 3);
    assert_eq!(metrics.lightweight_requests, 1);
    assert_eq!(metrics.requests_by_phase.values().sum::<u64>(), 3);
    assert_eq!(metrics.requests_before_first_workspace_change_result, 2);
    assert_eq!(metrics.first_workspace_change_result_ms, Some(42));
    assert_eq!(metrics.prefix_invalidations["initial"], 1);
    assert_eq!(metrics.prefix_invalidations["none"], 1);
    assert_eq!(
        metrics.stable_message_bytes,
        first.request_message_bytes as u64
    );
    assert_eq!(
        metrics.changed_message_bytes,
        (first.request_message_bytes + second.changed_message_bytes) as u64
    );
    assert_eq!(metrics.recovery_attempts["truncated output"], 2);
    assert_eq!(metrics.recovery_attempts["context overflow"], 1);
    assert_eq!(metrics.observed_reply_text_bytes, reply.text.len() as u64);
    assert_eq!(
        metrics.observed_tool_argument_bytes,
        serde_json::to_vec(&reply.tool_calls[0].arguments)
            .unwrap()
            .len() as u64
    );
    // One call alone is a single-call round under its tool; a text-only reply is not a round.
    let name = reply.tool_calls[0].name.clone();
    assert_eq!((metrics.tool_rounds, metrics.tool_round_calls), (1, 1));
    assert_eq!(metrics.single_call_rounds[&name], 1);
    let mut pair = reply.tool_calls.clone();
    pair.extend(reply.tool_calls.clone());
    metrics.generation(&crate::llm::Reply {
        tool_calls: pair,
        ..Default::default()
    });
    metrics.generation(&crate::llm::Reply::default());
    assert_eq!((metrics.tool_rounds, metrics.tool_round_calls), (2, 3));
    assert_eq!(metrics.single_call_rounds.values().sum::<u64>(), 1);
    let report = serde_json::to_string(&metrics).unwrap();
    assert!(!report.contains("private"));
}

#[test]
fn backend_timings_are_inclusive_aggregate_and_saturating() {
    let metrics = Metrics::default();
    metrics.backend_operation("check_input_capture", std::time::Duration::from_micros(7));
    metrics.backend_operation("check_input_capture", std::time::Duration::from_micros(9));
    metrics.backend_operation("check_reuse", std::time::Duration::from_micros(30));
    let report = serde_json::to_value(&metrics).unwrap();
    assert_eq!(
        report["backend_operations"]["check_input_capture"]["calls"],
        2
    );
    assert_eq!(
        report["backend_operations"]["check_input_capture"]["elapsed_us"],
        16
    );
    assert_eq!(
        report["backend_operations"]["check_reuse"]["elapsed_us"],
        30
    );
    metrics.backend_operation("check_reuse", std::time::Duration::MAX);
    let report = serde_json::to_value(&metrics).unwrap();
    assert_eq!(
        report["backend_operations"]["check_reuse"]["elapsed_us"],
        u64::MAX
    );
}

#[test]
fn prefix_timing_uses_the_existing_operation_ledger() {
    let mut metrics = Metrics::default();
    let mut tracker = crate::agent::window::request_prefix::Tracker::default();
    let chat = crate::llm::Chat {
        messages: vec![serde_json::json!({"role":"user","content":"hello"})],
        tools: vec![],
        temperature: 0.0,
        max_tokens: 16,
        seed: None,
    };
    let mut observation = tracker.observe("model", &chat);
    observation.elapsed_us = 7;
    metrics.prefix(&observation);
    observation.elapsed_us = 11;
    metrics.prefix(&observation);
    let report = serde_json::to_value(&metrics).unwrap();
    assert_eq!(report["backend_operations"]["request_prefix"]["calls"], 2);
    assert_eq!(
        report["backend_operations"]["request_prefix"]["elapsed_us"],
        18
    );
}

#[test]
fn scheduling_never_fills_missing_or_invalid_work_with_zero() {
    for seconds in [
        vec![0.25],
        vec![0.25, f64::NAN],
        vec![0.25, f64::INFINITY],
        vec![0.25, -0.01],
        vec![0.25, 0.5, 0.75],
    ] {
        let mut scheduling = Scheduling::default();
        scheduling.group(
            "reads",
            2,
            std::time::Duration::from_millis(100),
            seconds.into_iter(),
        );
        assert_eq!(scheduling.groups["reads"].work_us, None);
        assert_eq!(scheduling.groups["reads"].elapsed_us, 100_000);
        let report = serde_json::to_value(&scheduling).unwrap();
        assert!(report["groups"]["reads"]["work_us"].is_null());
    }
}

#[test]
fn unknown_work_stays_unknown_when_groups_and_workers_are_merged() {
    fn measured() -> Scheduling {
        let mut scheduling = Scheduling::default();
        scheduling.group(
            "reads",
            1,
            std::time::Duration::from_millis(100),
            [0.0].into_iter(),
        );
        assert_eq!(scheduling.groups["reads"].work_us, Some(0));
        scheduling
    }
    fn partial() -> Scheduling {
        serde_json::from_value(serde_json::json!({
            "groups":{"reads":{
                "groups":1,"calls":1,"sizes":{"1":1},"elapsed_us":50_000
            }},
            "barriers":{},
            "early_reads_started":0,"early_reads_reused":0,"early_reads_discarded":0
        }))
        .unwrap()
    }
    for (mut first, second) in [(measured(), partial()), (partial(), measured())] {
        first.extend(second);
        first.group(
            "reads",
            1,
            std::time::Duration::from_millis(10),
            [0.01].into_iter(),
        );
        assert_eq!(first.groups["reads"].groups, 3);
        assert_eq!(first.groups["reads"].work_us, None);
    }
    let mut empty = Scheduling::default();
    empty.extend(measured());
    assert_eq!(empty.groups["reads"].work_us, Some(0));
}

#[test]
fn intervention_counts_are_explicit_events_without_message_content() {
    let mut metrics = Metrics::default();
    metrics.intervention("steering_message_journaled");
    metrics.intervention("steering_message_journaled");
    metrics.intervention("turn_interrupted");
    let report = serde_json::to_value(&metrics).unwrap();
    assert_eq!(report["interventions"]["steering_message_journaled"], 2);
    assert_eq!(report["interventions"]["turn_interrupted"], 1);
    assert!(report["interventions"].get("corrections").is_none());
}

#[test]
fn local_preview_limit_caps_retained_reads_and_shell_outputs_while_exempting_errors_and_edits() {
    let config = EfficiencyConfig::default();
    // Hosted route keeps the full read window.
    assert_eq!(
        local_preview_limit(&config, 128_000, "read", false, true, false),
        preview_limit(&config, 128_000, "read", false, true)
    );
    // Local route caps retained read and bash outputs to 16 KiB.
    assert_eq!(
        local_preview_limit(&config, 128_000, "read", false, true, true),
        LOCAL_TOOL_PREVIEW_BYTES
    );
    assert!(
        local_preview_limit(&config, 128_000, "bash", false, true, true)
            <= LOCAL_TOOL_PREVIEW_BYTES
    );
    // Errors, edits, and unretained outputs are never clipped by the local cap.
    for (tool, failed, retained) in [
        ("read", true, true),
        ("bash", true, true),
        ("edit", false, true),
        ("write", false, true),
        ("read", false, false),
    ] {
        assert_eq!(
            local_preview_limit(&config, 128_000, tool, failed, retained, true),
            preview_limit(&config, 128_000, tool, failed, retained)
        );
    }
}
