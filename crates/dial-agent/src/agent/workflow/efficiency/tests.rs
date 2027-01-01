use super::*;
use PreviewRoute::{Hosted, Local};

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
fn preview_accounting_charges_fetches_once_and_keeps_negative_net_savings() {
    use serde_json::json;
    let mut metrics = Metrics::default();
    let mut call = crate::llm::ToolCall {
        id: "id".into(),
        name: "read".into(),
        arguments: json!({"path":"source.rs"}),
        malformed_arguments: false,
    };
    metrics.result(&call, Some("artifact://private"), "0123456789", "012");
    call.arguments = json!({"path":"artifact://private2"});
    metrics.result(&call, None, "other", "other");
    assert_eq!(metrics.preview_net_bytes, 7);
    call.arguments = json!({"paths":["artifact://private:1-2", "artifact://private"]});
    metrics.result(&call, Some("artifact://more"), "0123456789", "012345678");
    let report = serde_json::to_value(metrics).unwrap();
    assert_eq!(report["preview_saved_bytes"], 7);
    assert_eq!(report["preview_recovery_calls"], 1);
    assert_eq!(report["preview_recovery_bytes"], 9);
    assert_eq!(report["preview_net_bytes"], -2);
    assert!(!report.to_string().contains("private"));
}

#[test]
fn preview_followup_sensitivity_separates_ambiguous_costs_and_chained_fetches() {
    use serde_json::json;
    let mut metrics = Metrics::default();
    let mut call = crate::llm::ToolCall {
        id: "read".into(),
        name: "read".into(),
        arguments: json!({"path":"private.rs"}),
        malformed_arguments: false,
    };
    let text = "x".repeat(100);
    metrics.result(&call, Some("artifact://a"), &text, &text[..20]);
    call.arguments = json!({"path":"private.rs:55-80"});
    metrics.result(&call, None, "x", "x"); // sibling, not a follow-up
    assert_eq!(metrics.preview_possible_recovery_calls, 0);
    metrics.tool_rounds += 1;
    metrics.result(&call, Some("artifact://other"), &text[..50], &text[..10]);
    assert_eq!(metrics.preview_possible_recovery_calls, 1);
    assert_eq!(metrics.preview_possible_recovery_bytes, 10);
    assert_eq!(metrics.preview_possible_recovery_argument_bytes, 27);
    assert_eq!(metrics.preview_net_bytes, 120);
    assert_eq!(metrics.preview_sensitivity_net_bytes, 43);
    call.arguments = json!({"paths":["artifact://a","private.rs"]});
    metrics.result(&call, Some("artifact://b"), &text[..30], &text[..15]);
    assert_eq!(metrics.preview_possible_recovery_calls, 1);
    assert_eq!(metrics.preview_net_bytes, 105);
    call.arguments = json!({"path":"artifact://b:1-2"});
    metrics.result(&call, None, &text[..25], &text[..25]);
    assert_eq!(metrics.preview_recovery_calls, 2);
    assert_eq!(metrics.preview_recovery_bytes, 40);
    assert_eq!(metrics.preview_recovery_argument_bytes, 66);
    assert_eq!(metrics.preview_net_bytes, 80);
    metrics.tool_result(&call, true, std::time::Duration::ZERO);
    call.arguments = json!({"path":"private.rs"});
    metrics.result(&call, Some("artifact://c"), "x", "xxxx");
    assert_eq!(metrics.preview_possible_recovery_calls, 1);
    assert_eq!(metrics.preview_sensitivity_net_bytes, -66);
    assert!(!serde_json::to_string(&metrics).unwrap().contains("private"));
}

#[test]
fn shadow_candidates_track_later_explicit_fetches_without_changing_publication_costs() {
    let mut metrics = Metrics::default();
    let call = crate::llm::ToolCall {
        id: "read".into(),
        name: "read".into(),
        arguments: serde_json::json!({"paths":["artifact://private0:1-3","artifact://private1"]}),
        malformed_arguments: false,
    };
    metrics.result(&call, None, "x", "x");
    for n in 0..Inspections::LIMIT {
        metrics.shadow_candidate(&format!("artifact://private{n}"));
    }
    metrics.shadow_candidate("artifact://private0");
    assert!(!metrics.preview_shadow_tracking_truncated);
    metrics.shadow_candidate("artifact://overflow");
    assert!(metrics.preview_shadow_tracking_truncated);
    assert_eq!(
        metrics.preview_shadow_candidates,
        Inspections::LIMIT as u64 + 2
    );
    assert_eq!(metrics.preview_shadow_recoveries, 0);
    metrics.result(&call, None, "x", "x");
    assert_eq!(metrics.preview_shadow_recoveries, 1);
    assert_eq!(metrics.preview_recovery_calls, 0);
    assert_eq!(metrics.preview_sensitivity_net_bytes, 0);
    assert!(!serde_json::to_string(&metrics).unwrap().contains("private"));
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
fn request_detail_is_bounded_without_losing_totals() {
    use crate::config::adaptive::Phase;
    let mut metrics = Metrics::default();
    let mut overhead = RequestOverhead {
        economy_system_bytes: 7,
        ..Default::default()
    };
    overhead
        .system_by_band
        .insert(crate::llm::prompt::Band::Frozen, 7);
    overhead.tool_schema_bytes = 11;
    overhead.request_tail_bytes = 13;
    overhead.guidance_priority = Some("failure");
    overhead.draft_projection.superseded_draft_projections = 1;
    overhead.draft_projection.superseded_draft_saved_bytes = 900;
    overhead.estimates = TokenEstimates {
        estimated_fixed_tokens: 10,
        estimated_system_tokens: 2,
        estimated_tool_schema_tokens: 3,
        estimated_request_tail_tokens: 5,
        estimated_history_tokens: 4,
    };
    for i in 0..=REQUEST_DETAIL_LIMIT {
        overhead.history_bytes = i;
        metrics.request(&overhead, false, Phase::Verification);
        if i == 0 || i == REQUEST_DETAIL_LIMIT {
            metrics.generation(&crate::llm::Reply {
                wire: Some(crate::llm::wire::Observation {
                    boundary: "final_provider_wire",
                    transport: "http",
                    route: None,
                    chained: false,
                    payload_bytes: 123 + i,
                    sections: crate::llm::wire::PromptBytes {
                        system_bytes: 23,
                        tool_schema_bytes: 22,
                        history_bytes: 15,
                    },
                    payload_sha256: "not exposed".into(),
                    common_prompt_bytes: 0,
                    prompt_bytes: 60,
                    invalidation: "initial",
                    changed_part: None,
                }),
                ..Default::default()
            });
        }
    }
    let report = serde_json::to_value(metrics).unwrap();
    let rows = report["prepared_requests"].as_array().unwrap();
    assert_eq!(rows.len(), REQUEST_DETAIL_LIMIT);
    assert_eq!(report["omitted_prepared_requests"], 1);
    assert_eq!(report["provider_observations"], 2);
    assert_eq!(report["provider_payload_bytes"], 246 + REQUEST_DETAIL_LIMIT);
    assert_eq!(
        rows[0]["provider_bytes"],
        serde_json::json!({
            "payload_bytes":123, "chained":false, "system_bytes":23,
            "tool_schema_bytes":22, "history_bytes":15
        })
    );
    assert!(rows.last().unwrap().get("provider_bytes").is_none());
    assert_eq!(
        report["superseded_draft_projections"],
        REQUEST_DETAIL_LIMIT + 1
    );
    assert_eq!(
        report["superseded_draft_saved_bytes"],
        900 * (REQUEST_DETAIL_LIMIT + 1)
    );
    assert_eq!(
        report["system_bytes_by_band"]["frozen"],
        7 * (REQUEST_DETAIL_LIMIT + 1)
    );
    assert_eq!(
        report["history_bytes"],
        REQUEST_DETAIL_LIMIT * (REQUEST_DETAIL_LIMIT + 1) / 2
    );
    assert_eq!(
        rows[1],
        serde_json::json!({"phase":Phase::Verification.label(), "system_bytes":7,
            "tool_schema_bytes":11, "history_bytes":1, "request_tail_bytes":13,
            "estimated_fixed_tokens":10, "estimated_system_tokens":2, "estimated_tool_schema_tokens":3,
            "estimated_request_tail_tokens":5, "estimated_history_tokens":4, "guidance_priority":"failure",
            "superseded_draft_projections":1, "superseded_draft_saved_bytes":900})
    );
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
    metrics.result(&call, None, "private output", "short");
    let detail = serde_json::to_value(&metrics).unwrap();
    assert_eq!(detail["prepared_requests"][1]["visible_result_bytes"], 5);
    assert!(!detail.to_string().contains("private"));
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
    assert!(metrics.displaced_messages.is_empty());
    request.messages.pop();
    metrics.prefix(&tracker.observe("model", &request));
    assert_eq!(metrics.displaced_messages["assistant"], 1);
    assert_eq!(metrics.prefix_invalidations["history_changed"], 1);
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
        local_preview_limit(&config, 128_000, "read", false, true, Hosted(None)),
        preview_limit(&config, 128_000, "read", false, true)
    );
    // Local route caps retained read and bash outputs to 16 KiB.
    assert_eq!(
        local_preview_limit(&config, 128_000, "read", false, true, Local),
        LOCAL_TOOL_PREVIEW_BYTES
    );
    assert!(
        local_preview_limit(&config, 128_000, "bash", false, true, Local)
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
            local_preview_limit(&config, 128_000, tool, failed, retained, Local),
            preview_limit(&config, 128_000, tool, failed, retained)
        );
    }
}

#[test]
fn compact_shell_preview_preserves_explicit_selections_and_other_routes() {
    use serde_json::json;
    let mut config = EfficiencyConfig {
        compact_requests: true,
        ..Default::default()
    };
    let limit = |config: &EfficiencyConfig, route| {
        local_preview_limit(config, 200_000, "bash", false, true, route)
    };
    let selected = json!({"pattern":"failed", "context":2});
    assert_eq!(
        limit(&config, Hosted(Some(&selected))),
        preview_limit(&config, 200_000, "bash", false, true)
    );
    assert_eq!(
        limit(&config, Hosted(Some(&Value::Null))),
        COMPACT_SHELL_PREVIEW_BYTES
    );
    assert_eq!(limit(&config, Local), LOCAL_TOOL_PREVIEW_BYTES);
    assert_eq!(
        limit(&config, PreviewRoute::Hermetic),
        HOSTED_SHELL_PREVIEW_BYTES
    );
    config.tool_preview_bytes = 1024;
    assert_eq!(limit(&config, Hosted(Some(&selected))), 1024);
    config.enabled = false;
    assert_eq!(
        limit(&config, Hosted(None)),
        preview_limit(&config, 200_000, "bash", false, true)
    );
}

#[test]
fn hosted_shell_preview_cap_replays_outlier_dump_without_losing_recovery_link() {
    let config = EfficiencyConfig::default();
    let non_compact = EfficiencyConfig {
        compact_requests: false,
        ..EfficiencyConfig::default()
    };
    let disabled = EfficiencyConfig {
        enabled: false,
        ..EfficiencyConfig::default()
    };
    assert_eq!(
        local_preview_limit(&config, 200_000, "bash", false, true, Hosted(None)),
        COMPACT_SHELL_PREVIEW_BYTES
    );
    assert_eq!(
        local_preview_limit(&non_compact, 200_000, "bash", false, true, Hosted(None)),
        HOSTED_SHELL_PREVIEW_BYTES
    );
    for tool_preview_bytes in [1024, 12 * 1024] {
        let configured = EfficiencyConfig {
            compact_requests: true,
            tool_preview_bytes,
            ..EfficiencyConfig::default()
        };
        assert_eq!(
            local_preview_limit(&configured, 200_000, "bash", false, true, Hosted(None)),
            tool_preview_bytes
        );
    }
    // Disabled efficiency, errors, unretained output, and non-bash tools stay uncapped.
    assert_eq!(
        local_preview_limit(&disabled, 200_000, "bash", false, true, Hosted(None)),
        preview_limit(&disabled, 200_000, "bash", false, true)
    );
    for (tool, failed, retained) in [
        ("bash", true, true),
        ("bash", false, false),
        ("read", false, true),
        ("grep", false, true),
    ] {
        assert_eq!(
            local_preview_limit(&config, 200_000, tool, failed, retained, Hosted(None)),
            preview_limit(&config, 200_000, tool, failed, retained)
        );
    }
    // Replay a 16,492 B successful shell dump (matching exposure-trim/1 constraints-scheduling).
    let mut dump = String::from("HEADER_START\n");
    dump.push_str(&"x".repeat(16_461));
    dump.push_str("\nTAIL_SUMMARY: OK\n");
    assert_eq!(dump.len(), 16_492);
    for (compact_requests, expected) in [(false, 8192), (true, 4096)] {
        let config = EfficiencyConfig {
            compact_requests,
            ..Default::default()
        };
        let limit = local_preview_limit(&config, 200_000, "bash", false, true, Hosted(None));
        assert_eq!(limit, expected);
        let (mut body, dropped) = visible_result(&dump, limit, None);
        assert!(dropped);
        evidence_link(&mut body, "artifact://deadbeef", dropped);
        assert!(body.contains("HEADER_START"));
        assert!(body.contains("TAIL_SUMMARY: OK"));
        assert!(body.contains("[Complete tool evidence: artifact://deadbeef; retrieve with read]"));
        eprintln!(
            "compact={compact_requests}: {} -> {} bytes",
            dump.len(),
            body.len()
        );
        assert!(body.len() < expected + 256, "len={}", body.len());
    }

    // Normal 5,042 B read result is untouched.
    let read_body = "r".repeat(5_042);
    let read_limit = local_preview_limit(&config, 200_000, "read", false, true, Hosted(None));
    let (shown, read_dropped) = visible_result(&read_body, read_limit, None);
    assert!(!read_dropped);
    assert_eq!(shown.len(), 5_042);
}

#[test]
fn printed_diffs_and_files_get_the_larger_shell_preview() {
    for command in [
        "git diff",
        "git -C repo --no-pager show abc:src/a.py",
        "git status && git diff HEAD~1 | head -200",
        "cat src/a.py src/b.py",
        "sed -n 1,200p src/a.py",
    ] {
        assert!(prints_source(command), "{command}");
    }
    for command in [
        "cat > a.py <<'EOF'\nx\nEOF",
        "cat log | python3 count.py",
        "git diff > change.patch",
        "git log --stat",
        "cargo build",
        "echo git diff",
    ] {
        assert!(!prints_source(command), "{command}");
    }
    for compact_requests in [false, true] {
        let config = EfficiencyConfig {
            compact_requests,
            ..Default::default()
        };
        let selection = serde_json::json!({"head": 120});
        let limit =
            |failed, route| local_preview_limit(&config, 200_000, "bash", failed, true, route);
        let source = PreviewRoute::HostedSource(None);
        let source_limit = limit(false, source);
        if compact_requests {
            assert_eq!(source_limit, 16 * 1024);
            let base = preview_limit(&config, 200_000, "bash", false, true);
            assert!(base > source_limit);
            assert_eq!(
                limit(false, PreviewRoute::HostedSource(Some(&selection))),
                base
            );
            let explicit = EfficiencyConfig {
                tool_preview_bytes: 20 * 1024,
                ..config.clone()
            };
            assert_eq!(
                local_preview_limit(
                    &explicit,
                    200_000,
                    "bash",
                    false,
                    true,
                    PreviewRoute::HostedSource(None)
                ),
                20 * 1024
            );
        } else {
            assert!(source_limit > 24 * 1024 && source_limit <= 32 * 1024);
        }
        for (window, explicit, expected) in [(16_384, 0, 8192), (200_000, 6000, 6000)] {
            let configured = EfficiencyConfig {
                tool_preview_bytes: explicit,
                ..config.clone()
            };
            assert_eq!(
                local_preview_limit(
                    &configured,
                    window,
                    "bash",
                    false,
                    true,
                    PreviewRoute::HostedSource(None)
                ),
                expected
            );
        }
        assert!(limit(false, Hosted(None)) <= HOSTED_SHELL_PREVIEW_BYTES);
        assert_eq!(
            limit(true, PreviewRoute::HostedSource(None)),
            limit(true, Hosted(None))
        );
    }
}
