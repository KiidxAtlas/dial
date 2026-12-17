use crate::agent::compact::compaction::{
    CompactionOutcome, CompactionOutcomeKind, PreparedCompaction,
};
use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
use crate::config::compaction::{CompactionMethod, CompactionOptions};
use crate::storage::session::Session;
use serde_json::{Value, json};

#[test]
fn historical_evidence_uses_latest_supported_receipts_and_stays_bounded() {
    let artifact = format!("artifact://{}", "b".repeat(64));
    let messages = [
        json!({"role":"tool","dial_verify":{"results":[{"command":"cargo test","status":"passed","revision":[1,0,0],"evidence_ref":artifact}]}}),
        json!({"role":"tool","dial_verify":{"results":[{"command":"cargo test","status":"code_failed","revision":[2,0,0],"evidence_ref":artifact}]}}),
        json!({"role":"tool","dial_evidence":{"is_error":false,"artifact":artifact,"source":{"path":"src/lib.rs","sha":"a".repeat(64)}}}),
        json!({"role":"tool","dial_evidence":{"is_error":true,"artifact":artifact,"source":{"path":"other.rs","sha":"a".repeat(64)}}}),
    ];
    let checks = super::recent_check_evidence(&messages);
    assert!(checks.contains("freshness not asserted"));
    assert!(checks.contains("code_failed at revision 2.0.0"));
    assert!(!checks.contains("revision 1"));
    assert!(checks.len() <= 445);
    let read = super::recent_read_evidence(&messages);
    assert!(read.starts_with("Historical read: \"src/lib.rs\" SHA256 "));
    assert!(read.len() <= 260);
}

#[test]
fn file_memory_prefers_newer_writes_and_limits_distinct_paths() {
    let artifact = format!("artifact://{}", "b".repeat(64));
    let messages = [
        json!({"role":"tool","dial_evidence":{"is_error":false,"artifact":artifact,"source":{"path":"report.csv","sha":"a".repeat(64)}}}),
        json!({"role":"tool","dial_evidence":{"is_error":false,"artifact":artifact,"writes":[
            {"path":"report.csv","sha":"c".repeat(64),"structure_valid":false},
            {"path":"other.json","sha":"d".repeat(64),"structure_valid":true}
        ]}}),
        json!({"role":"tool","dial_evidence":{"is_error":false,"artifact":artifact,"source":{"path":"bad","sha":"not a hash"}}}),
    ];
    let notes = super::recent_read_evidence(&messages);
    assert_eq!(notes.lines().count(), 2);
    assert!(notes.contains("structure check failed"));
    assert!(notes.contains("structure only: OK"));
    assert!(!notes.contains("Historical read"));
    let many: Vec<_> = (0..10).map(|n| json!({"role":"tool","dial_evidence":{"is_error":false,"artifact":artifact,"source":{"path":format!("file{n}"),"sha":"e".repeat(64)}}})).collect();
    let notes = super::recent_read_evidence(&many);
    assert_eq!(notes.lines().count(), 3);
    assert!(notes.contains("file9") && !notes.contains("file6"));
}

fn thinking(message: &Value) -> bool {
    message["dial_provider_content"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|block| block["type"] == "thinking")
}

/// A client-side summary on a preserved-thinking model: retained turns lose only their signed
/// thinking (which the replaced history invalidated), and the files this turn edited are
/// re-attached from the workspace.
fn commit_soft_summary(model: &str, keep_user: bool) -> Vec<Value> {
    with_agent("", |agent| {
        agent.auth_config.provider = Some("anthropic".into());
        agent.auth_config.model = model.into();
        std::fs::write(agent.workspace.root().join("a.rs"), "fn edited() {}\n").unwrap();
        let signed = |text: &str, rest: Value| json!([{"type":"thinking","thinking":"","signature":format!("sig-{text}")}, rest]);
        for message in [
            json!({"role":"user","content":"survey the old code"}),
            json!({"role":"assistant","content":"old findings ".repeat(4_000)}),
            json!({"role":"user","content":"edit a.rs"}),
            json!({"role":"assistant","content":"","tool_calls":[{"id":"w1","type":"function","function":{"name":"write","arguments":"{\"path\":\"a.rs\",\"content\":\"fn edited() {}\\n\"}"}}],
                "dial_provider_content":signed("w1", json!({"type":"tool_use","id":"w1","name":"write","input":{"path":"a.rs"}}))}),
            json!({"role":"tool","tool_call_id":"w1","content":"wrote a.rs"}),
            json!({"role":"assistant","content":"done",
                "dial_provider_content":signed("done", json!({"type":"text","text":"done"}))}),
        ] {
            let is_current = message["content"] == "edit a.rs";
            let id = agent.push(message).unwrap();
            if is_current {
                use crate::agent::run::intent::{Kind, record};
                let mut control =
                    json!({"current_instruction":"edit a.rs","current_instruction_entry_id":id});
                record(&mut control, "edit a.rs", json!(id), Kind::Steering);
                agent.session.set_control_state(control).unwrap();
            }
        }
        let snapshot = agent.compaction_snapshot(None).unwrap();
        let first_kept = snapshot
            .source
            .messages
            .iter()
            .position(|m| m["content"] == "edit a.rs")
            .unwrap()
            + usize::from(!keep_user);
        let prepared = PreparedCompaction {
            summary: "surveyed".into(),
            prefix: vec![Session::compaction_message("surveyed")],
            first_kept,
            method: CompactionMethod::Soft,
            outcome: CompactionOutcome {
                kind: CompactionOutcomeKind::Compaction,
                method: Some(CompactionMethod::Soft),
                tokens_before: 0,
                tokens_after: 0,
                retained_messages: 4,
                summarized_messages: 2,
                continue_allowed: false,
                native_usage: None,
                handoff_path: None,
                handoff_error: None,
                reset_entry_id: None,
                reset_digest: None,
                journal_warning: None,
            },
        };
        let mut backend = agent.backend.take().unwrap();
        agent
            .commit_compaction(
                &mut crate::agent::NullUi,
                &snapshot,
                prepared,
                &CompactionOptions::default(),
                None,
                Some(&mut backend),
            )
            .unwrap();
        agent.backend = Some(backend);
        let history = agent.session.model_history();
        assert!(
            agent
                .projected_request(&history, None)
                .unwrap()
                .messages
                .iter()
                .all(|message| {
                    message["dial_task_context"] != true
                        || !message["content"]
                            .as_str()
                            .unwrap_or_default()
                            .contains("latest_user_request")
                })
        );
        history
    })
}

#[test]
fn soft_compaction_unbinds_retained_thinking_only_on_preserved_thinking_models() {
    let preserved = commit_soft_summary("claude-opus-5-5", true);
    assert!(!preserved.iter().any(thinking), "{preserved:#?}");
    let write = preserved
        .iter()
        .find(|m| m["tool_calls"][0]["id"] == "w1")
        .unwrap();
    assert_eq!(
        write["dial_provider_content"],
        json!([{"type":"tool_use","id":"w1","name":"write","input":{"path":"a.rs"}}])
    );
    let other = commit_soft_summary("claude-opus-5", true);
    assert_eq!(other.iter().filter(|m| thinking(m)).count(), 2);
}

#[test]
fn compaction_reattaches_the_current_text_of_files_edited_this_turn() {
    let messages = commit_soft_summary("claude-opus-5", true);
    let files: Vec<_> = messages
        .iter()
        .filter(|m| m["dial_compaction_files"] == true)
        .collect();
    assert_eq!(files.len(), 1, "{messages:#?}");
    let text = files[0]["content"].as_str().unwrap();
    assert!(
        text.contains("<file path=\"a.rs\">\nfn edited() {}\n"),
        "{text}"
    );
    // The carry sits in the replacement prefix, before the retained turn it describes.
    let carry = messages
        .iter()
        .position(|m| m["dial_compaction_files"] == true)
        .unwrap();
    let retained = messages
        .iter()
        .position(|m| m["content"] == "edit a.rs")
        .unwrap();
    assert!(carry < retained);
}

#[test]
fn portable_compaction_leads_with_the_request_when_its_message_is_folded() {
    let messages = commit_soft_summary("claude-opus-5", false);
    let content = messages[0]["content"].as_str().unwrap();
    assert!(content.contains("edit a.rs"));
    assert!(
        messages
            .iter()
            .all(|message| message["content"] != "edit a.rs")
    );
    assert!(Session::compaction_summary_text(&messages[1]).is_some());
}

/// Mid-turn compaction must never split a tool loop: if the model's newest tool call has no
/// result yet, committing would separate the signed thinking + tool_use from its tool_result.
#[test]
fn compaction_refuses_to_commit_inside_an_open_tool_call_group() {
    with_agent("", |agent| {
        agent.auth_config.provider = Some("anthropic".into());
        agent.auth_config.model = "claude-opus-5-5".into();
        for message in [
            json!({"role":"user","content":"survey the old code"}),
            json!({"role":"assistant","content":"old findings ".repeat(4_000)}),
            json!({"role":"user","content":"read a.rs"}),
        ] {
            agent.push(message).unwrap();
        }
        let snapshot = agent.compaction_snapshot(None).unwrap();
        let first_kept = snapshot
            .source
            .messages
            .iter()
            .position(|m| m["content"] == "read a.rs")
            .unwrap();
        // The loop advanced after the snapshot: a signed thinking + tool call, result pending.
        agent.push(json!({"role":"assistant","content":"","tool_calls":[{"id":"r1","type":"function","function":{"name":"read","arguments":"{\"path\":\"a.rs\"}"}}],
            "dial_provider_content":[{"type":"thinking","thinking":"","signature":"sig-r1"},{"type":"tool_use","id":"r1","name":"read","input":{"path":"a.rs"}}]})).unwrap();
        let before = agent.session.messages();
        let prepared = || PreparedCompaction {
            summary: "surveyed".into(),
            prefix: vec![Session::compaction_message("surveyed")],
            first_kept,
            method: CompactionMethod::Soft,
            outcome: CompactionOutcome {
                kind: CompactionOutcomeKind::Compaction,
                method: Some(CompactionMethod::Soft),
                tokens_before: 0,
                tokens_after: 0,
                retained_messages: 1,
                summarized_messages: 2,
                continue_allowed: false,
                native_usage: None,
                handoff_path: None,
                handoff_error: None,
                reset_entry_id: None,
                reset_digest: None,
                journal_warning: None,
            },
        };
        let mut backend = agent.backend.take().unwrap();
        let error = agent
            .commit_compaction(
                &mut crate::agent::NullUi,
                &snapshot,
                prepared(),
                &CompactionOptions::default(),
                None,
                Some(&mut backend),
            )
            .unwrap_err();
        agent.backend = Some(backend);
        assert!(
            error.to_string().contains("tool-call group is incomplete"),
            "{error:#}"
        );
        assert_eq!(
            agent.session.messages(),
            before,
            "history must be unchanged"
        );
        // Once the call settles, the same snapshot must carry both its result and new input.
        agent
            .push(json!({"role":"tool","tool_call_id":"r1","content":"read result"}))
            .unwrap();
        agent
            .push(json!({"role":"user","content":"also check b.rs"}))
            .unwrap();
        let mut backend = agent.backend.take().unwrap();
        agent
            .commit_compaction(
                &mut crate::agent::NullUi,
                &snapshot,
                prepared(),
                &CompactionOptions::default(),
                None,
                Some(&mut backend),
            )
            .unwrap();
        agent.backend = Some(backend);
        let history = agent.session.model_history();
        let tail = &history[history.len() - 3..];
        assert_eq!(tail[0]["tool_calls"][0]["id"], "r1");
        assert_eq!(tail[1]["tool_call_id"], "r1");
        assert_eq!(tail[1]["content"], "read result");
        assert_eq!(tail[2]["content"], "also check b.rs");
        assert_eq!(
            history.iter().filter(|m| m["tool_call_id"] == "r1").count(),
            1
        );
    });
}

#[test]
fn rejected_opaque_responses_compaction_recovers_after_reopen() {
    use crate::agent::{Agent, Backend, NullUi, ProviderKind, TurnOutcome, llm};
    use crate::config::compaction::NativeCompactionCapability;
    use std::sync::{Arc, atomic::AtomicBool};

    let server = llm::fake::serve(vec![
        llm::fake::json(
            200,
            &json!({"output":[{"type":"compaction","encrypted_content":"fixture-opaque"}]}),
        ),
        llm::fake::json(
            400,
            &json!({"error":{"code":"invalid_encrypted_content","message":"The encrypted content could not be verified"}}),
        ),
        llm::fake::Script::Sse(format!(
            "data: {}\n\ndata: {}\n\n",
            json!({"type":"response.output_text.delta","delta":"The result was violet-731."}),
            json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"The result was violet-731."}]}]}})
        )),
    ]);
    let backend = || {
        Backend::new(
            ProviderKind::Endpoint {
                base_url: format!("{}/v1", server.url),
                model: "test".into(),
                api_key: None,
            },
            Default::default(),
            5,
        )
        .with_protocol(Some(llm::model_config::ApiProtocol::Responses))
    };
    crate::agent::run::tool_exposure::default_offer_tests::with_review_disabled("", |agent| {
        let path = agent.session.path().unwrap().to_owned();
        let mut native_backend = backend();
        native_backend
            .bind_session(agent.config, &mut agent.session)
            .unwrap();
        let original = [
            json!({"role":"user","content":"Collect the value."}),
            json!({"role":"assistant","content":"","tool_calls":[{"id":"call_read","type":"function","function":{"name":"read","arguments":"{\"path\":\"value.txt\"}"}}]}),
            json!({"role":"tool","tool_call_id":"call_read","content":"violet-731"}),
            json!({"role":"assistant","content":"Recorded. ".repeat(2_000)}),
        ];
        for row in &original {
            agent.push(row.clone()).unwrap();
        }
        let snapshot = agent.compaction_snapshot(None).unwrap();
        let native = native_backend
            .compact_native(
                llm::provider::NativeCompactionRequest {
                    request: &snapshot.native_request,
                    capability: Some(NativeCompactionCapability::ResponsesV1),
                    streaming_v2: false,
                    retained_user_budget: 128,
                    first_kept: 0,
                    instructions: "compact",
                },
                5,
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        agent
            .commit_compaction(
                &mut NullUi,
                &snapshot,
                PreparedCompaction {
                    summary: native.summary,
                    prefix: native.prefix,
                    first_kept: snapshot.source.messages.len(),
                    method: CompactionMethod::Remote,
                    outcome: CompactionOutcome {
                        kind: CompactionOutcomeKind::Compaction,
                        method: Some(CompactionMethod::Remote),
                        tokens_before: 0,
                        tokens_after: 0,
                        retained_messages: 0,
                        summarized_messages: 4,
                        continue_allowed: false,
                        native_usage: Some(json!({})),
                        handoff_path: None,
                        handoff_error: None,
                        reset_entry_id: None,
                        reset_digest: None,
                        journal_warning: None,
                    },
                },
                &CompactionOptions::default(),
                None,
                Some(&mut native_backend),
            )
            .unwrap();
        let layout = agent.layout.clone().unwrap();
        let config = agent.config;
        drop(std::mem::replace(&mut agent.session, Session::ephemeral()));
        let session = Session::open(&path).unwrap();
        assert!(
            session
                .messages()
                .iter()
                .any(|m| m["dial_compaction_model"] == "test")
        );
        assert_eq!(session.archived_messages(), original);
        let mut reopened = Agent::interactive(
            config,
            backend(),
            layout,
            session,
            None,
            None,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        let report = reopened.turn("What was the value?", &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        assert_eq!(report.text, "The result was violet-731.");
        let requests: Vec<_> = server
            .requests()
            .iter()
            .filter(|raw| raw.starts_with(b"POST "))
            .map(|raw| llm::fake::body(raw))
            .collect();
        assert_eq!(requests.len(), 3);
        assert!(requests[1]["input"].to_string().contains("fixture-opaque"));
        assert!(!requests[2]["input"].to_string().contains("fixture-opaque"));
        assert!(
            requests[2]["input"]
                .as_array()
                .unwrap()
                .iter()
                .any(
                    |item| item["type"] == "function_call_output" && item["output"] == "violet-731"
                )
        );
        drop(reopened);
        let durable = Session::open(&path).unwrap();
        assert!(
            !durable
                .messages()
                .iter()
                .any(|m| !m["dial_compaction_model"].is_null())
        );
        assert_eq!(
            durable
                .archived_messages()
                .iter()
                .filter(|m| m["role"] == "tool")
                .count(),
            1
        );
    });
}

/// An overflow calibrates the meter ~1.3x on a large history. Only the share of that gap on what
/// survives compaction is reserved, so the fixed-context check and the commit both pass.
#[test]
fn a_large_calibration_gap_on_history_does_not_block_compaction() {
    with_agent("", |agent| {
        let window = 65_536_u32;
        agent.context_cap = Some(window);
        agent
            .push(json!({"role":"user","content":"inspect every module"}))
            .unwrap();
        for i in 0..60 {
            agent.push(json!({"role":"assistant","content":"","tool_calls":[{"id":format!("c{i}"),"type":"function","function":{"name":"read","arguments":"{}"}}]})).unwrap();
            agent
                .push(json!({"role":"tool","tool_call_id":format!("c{i}"),"content":format!("{i} {}", "x".repeat(16_000))}))
                .unwrap();
        }
        let raw = agent.projected_tokens(&agent.compaction_snapshot(None).unwrap().native_request);
        assert!(
            raw * 3 / 10 > u64::from(window),
            "fixture: charging the whole gap as immutable would exceed the window"
        );
        let anchor = agent.session.message_count();
        agent
            .context_meter
            .complete(raw, raw, Some(raw * 13 / 10), anchor);
        let snapshot = agent.compaction_snapshot(None).unwrap();
        assert!(
            snapshot.retained_overhead_tokens < u64::from(window) / 4,
            "only the surviving share of the gap is reserved: {}",
            snapshot.retained_overhead_tokens
        );
        let options = CompactionOptions {
            method: Some(CompactionMethod::Soft),
            require_method: true,
            reason: crate::config::compaction::CompactionReason::Overflow,
            ..Default::default()
        };
        let mut backend = agent.backend.take().unwrap();
        let prepared = crate::agent::compact::compaction::compact_history(
            &mut backend,
            crate::agent::compact::compaction::HistoryCompaction {
                request: &snapshot.source,
                policy: &snapshot.policy,
                context: snapshot.context(),
                options: &options,
            },
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            &mut crate::agent::NullUi,
            &mut |_, _, _| Ok("Summary: inspected the older modules; continue.".into()),
            None,
        )
        .unwrap_or_else(|error| panic!("compaction must make room: {error:#}"));
        let outcome = agent.commit_compaction(
            &mut crate::agent::NullUi,
            &snapshot,
            prepared,
            &options,
            None,
            Some(&mut backend),
        );
        agent.backend = Some(backend);
        outcome.unwrap_or_else(|error| panic!("the commit check must pass: {error:#}"));
        assert!(agent.session.model_history().len() < 121);
    });
}
