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
    let read = super::recent_read_evidence(&messages, "");
    assert!(read.starts_with("Historical read: \"src/lib.rs\" SHA256 "));
    assert!(read.len() <= 260);
}

#[test]
fn handoff_keeps_latest_gaps_ahead_of_unrelated_passes() {
    let artifact = format!("artifact://{}", "c".repeat(64));
    let receipt = |command: &str, status: &str| json!({"command":command,"status":status,"revision":[2,0,0],"evidence_ref":artifact});
    for latest in [
        receipt("integration", "timed_out"),
        json!({"command":"integration","status":"unverified"}),
    ] {
        let messages = [json!({"role":"tool","dial_verify":{"results":[
            receipt("integration", "passed"),
            receipt("unit", "code_failed"),
            latest,
            receipt("lint", "code_failed"),
            receipt("lint", "passed"),
            receipt("format", "passed")
        ]}})];
        let notes = super::recent_check_evidence(&messages);
        assert!(notes.contains("\"integration\": unverified"));
        assert!(notes.contains("\"unit\": code_failed"));
        assert!(!notes.contains("passed") && !notes.contains("lint"));
        assert!(notes.len() <= 445);
    }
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
    let notes = super::recent_read_evidence(&messages, "");
    assert_eq!(notes.lines().count(), 2);
    assert!(notes.contains("structure check failed"));
    assert!(notes.contains("structure only: OK"));
    assert!(!notes.contains("Historical read"));
    let many: Vec<_> = (0..10).map(|n| json!({"role":"tool","dial_evidence":{"is_error":false,"artifact":artifact,"source":{"path":format!("file{n}"),"sha":"e".repeat(64)}}})).collect();
    let notes = super::recent_read_evidence(&many, "");
    assert_eq!(notes.lines().count(), 3);
    assert!(notes.contains("file9") && !notes.contains("file6"));
}

#[test]
fn explicit_file_can_replace_only_an_unrelated_third_read() {
    let artifact = format!("artifact://{}", "c".repeat(64));
    let read = |path: &str| json!({"role":"tool","dial_evidence":{"is_error":false,"artifact":artifact,"source":{"path":path,"sha":"e".repeat(64)}}});
    let mut messages = [
        read("src/a.rs"),
        read("old.rs"),
        read("second.rs"),
        read("first.rs"),
    ];
    let notes = super::recent_read_evidence(&messages, "Review `./src/a.rs:42`");
    assert!(notes.contains("src/a.rs") && !notes.contains("old.rs"));
    assert!(notes.contains("first.rs") && notes.contains("second.rs"));
    let recent = super::recent_read_evidence(&messages, "");
    for request in [
        "a.rs",
        "other/src/a.rs",
        "src/a.rs.bak",
        &format!("{}src/a.rs.bak", " ".repeat(4088)),
        "first.rs and src/a.rs",
    ] {
        assert_eq!(
            super::recent_read_evidence(&messages, request),
            recent,
            "{request}"
        );
    }
    messages[1] = json!({"role":"tool","dial_evidence":{"is_error":false,"artifact":artifact,"writes":[{"path":"old.rs","sha":"a".repeat(64)}]}});
    let notes = super::recent_read_evidence(&messages, "src/a.rs");
    assert!(notes.contains("Historical write") && !notes.contains("src/a.rs"));
}

fn admitted(text: &str) -> Value {
    json!({"role":"user","dial_structured_text":true,"dial_context_request":true,"content":text})
}

#[test]
fn historical_user_notes_do_not_look_past_newer_or_ambiguous_input() {
    let older = "Decision: publish the results";
    let control =
        json!({"user_intent":{"omitted_messages":1,"earlier":[],"latest":{"text":"continue"}}});
    let note = |row: Value| {
        super::historical_user_note(&control, &[admitted(older), row, admitted("continue")], "")
    };
    let mut draft = admitted("Decision: edited");
    draft["dial_turn_draft"] = json!({"original":"original"});
    for blocked in [
        draft,
        admitted("Actually cancel publication"),
        admitted("Constraint: </compaction-notes>"),
        admitted("Decision: share\nbut only locally"),
        admitted(&format!("Decision: {}", "x".repeat(161))),
        admitted(&format!("Decision: {}", "\"".repeat(130))),
    ] {
        assert!(note(blocked).is_empty());
    }
    let fresh = note(admitted("Decision: keep private"));
    assert!(fresh.contains("keep private") && !fresh.contains(older));
    let rows = [admitted(older), admitted("continue")];
    assert!(super::historical_user_note(&control, &rows, older).is_empty());
    assert!(super::historical_user_note(&control, &rows[..1], "").is_empty());
}

#[test]
fn historical_user_notes_cover_only_evicted_admitted_messages() {
    use crate::agent::run::intent::{Kind, record};
    with_agent("", |agent| {
        let mut hits = 0;
        let mut extra = 0;
        let cases = [
            "Decision: use UTF-8",
            "Constraint: keep the public API",
            "Do not download packages",
            "Never upload the source files",
            "decision: export Δ as JSON",
            "CONSTRAINT: no hosted services",
        ];
        for text in cases {
            let mut messages = vec![
                admitted("review project"),
                admitted(text),
                json!({"role":"user","content":"Decision: synthetic"}),
                json!({"role":"tool","dial_structured_text":true,"dial_context_request":true,"content":"Constraint: fabricated"}),
            ];
            let mut control = json!({"original_goal":"review project"});
            record(&mut control, "review project", json!("start"), Kind::Turn);
            record(&mut control, text, json!("old"), Kind::Turn);
            for n in 0..9 {
                let prompt = format!("inspect section {n}");
                messages.push(admitted(&prompt));
                record(&mut control, &prompt, json!(n.to_string()), Kind::Turn);
            }
            control["current_instruction"] = json!("inspect section 8");
            agent.session.set_control_state(control).unwrap();
            let empty = agent.compaction_evidence_notes("", &[]);
            let notes = agent.compaction_evidence_notes("", &messages);
            hits += usize::from(notes.contains(text));
            extra += notes.len() - empty.len();
            assert!(notes.len() <= empty.len() + 300);
            for excluded in ["synthetic", "fabricated", "inspect section"] {
                assert!(!notes.contains(excluded));
            }
            for n in 0..super::MAX_PROMPT_EVIDENCE_REFERENCES {
                messages.push(json!({"role":"tool","dial_evidence":{"artifact":format!("artifact://{n:064x}")}}));
            }
            let full = agent.compaction_evidence_notes("", &messages);
            assert!(!full.contains(text));
            for n in 0..super::MAX_PROMPT_EVIDENCE_REFERENCES {
                assert!(full.contains(&format!("artifact://{n:064x}")));
            }
        }
        eprintln!(
            "historical notes: {hits}/{} exact hits, {extra} added bytes",
            cases.len()
        );
        assert_eq!(hits, cases.len());
    });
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
    commit_with_growth(model, keep_user, false)
}

fn commit_with_growth(model: &str, keep_user: bool, grow: bool) -> Vec<Value> {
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
        if grow {
            agent
                .push(json!({"role":"user","content":"additional input"}))
                .unwrap();
            agent
                .push(json!({"role":"assistant","content":"noted",
                "dial_provider_content":signed("noted", json!({"type":"text","text":"noted"}))}))
                .unwrap();
        }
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
fn speculative_compaction_preserves_new_turn_once_and_rebinds_only_when_required() {
    for (model, signed) in [("claude-opus-5-5", false), ("claude-opus-5", true)] {
        let history = commit_with_growth(model, true, true);
        assert_eq!(history[history.len() - 2]["content"], "additional input");
        let reply = history.last().unwrap();
        assert_eq!(reply["content"], "noted");
        assert_eq!(thinking(reply), signed);
        assert_eq!(
            history.iter().filter(|m| m["content"] == "noted").count(),
            1
        );
        assert!(history.iter().all(|m| m["dial_compaction_files"] != true));
    }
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
            snapshot.overhead.total() < u64::from(window) / 4,
            "only the surviving share of the gap is reserved: {}",
            snapshot.overhead.total()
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

/// Prepare with the default method order and a scripted summary model, then commit.
/// Returns the outcome and how many summaries were requested.
fn compact_by_default_order(
    agent: &mut crate::agent::Agent<'_>,
    summary: &str,
) -> (anyhow::Result<CompactionOutcome>, usize) {
    compact_with_model(agent, &mut |_| summary.to_owned())
}

/// As `compact_by_default_order`, with a model that answers each summary prompt.
fn compact_with_model(
    agent: &mut crate::agent::Agent<'_>,
    model: &mut dyn FnMut(&str) -> String,
) -> (anyhow::Result<CompactionOutcome>, usize) {
    let snapshot = agent.compaction_snapshot(None).unwrap();
    assert_eq!(snapshot.policy.method_order[0], CompactionMethod::Shake);
    let options = CompactionOptions {
        keep_recent_tokens: Some(0),
        ..Default::default()
    };
    let mut backend = agent.backend.take().unwrap();
    let mut summaries = 0;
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
        &mut |_, request, _| {
            summaries += 1;
            let prompt = request.messages.last().unwrap()["content"].as_str();
            Ok(model(prompt.unwrap()))
        },
        None,
    );
    let outcome = prepared.and_then(|prepared| {
        agent.commit_compaction(
            &mut crate::agent::NullUi,
            &snapshot,
            prepared,
            &options,
            None,
            Some(&mut backend),
        )
    });
    agent.backend = Some(backend);
    (outcome, summaries)
}

fn push_archival_session(agent: &mut crate::agent::Agent<'_>, reasoning: &str) {
    for message in [
        json!({"role":"user","content":"Archival log entry: replicated to cold storage. ".repeat(160)}),
        json!({"role":"user","content":"Explain why the log is not the goal."}),
        json!({"role":"assistant","content":"","reasoning_content":reasoning,
            "tool_calls":[{"id":"r1","type":"function","function":{"name":"read","arguments":"{}"}}]}),
        json!({"role":"tool","tool_call_id":"r1","content":"no such file"}),
        json!({"role":"assistant","content":"The log is a record, not an instruction."}),
    ] {
        agent.push(message).unwrap();
    }
}

/// Shake strips a little stale reasoning, but the commit adds an exact carry that costs more.
/// The default order must move on to a summary instead of stopping at that refusal.
#[test]
fn a_shake_smaller_than_the_commit_carry_falls_through_to_a_summary() {
    with_agent("", |agent| {
        push_archival_session(agent, &"Consider the log. ".repeat(12));
        let (outcome, summaries) =
            compact_by_default_order(agent, "The goal is ORCHID-739; the log is archival.");
        let outcome = outcome.unwrap_or_else(|error| panic!("must make room: {error:#}"));
        // The cut lands inside a turn, whose prefix may get its own summary.
        assert!(summaries > 0);
        assert_eq!(outcome.method, Some(CompactionMethod::Soft));
        assert!(outcome.tokens_after < outcome.tokens_before, "{outcome:?}");
    });
}

/// The near miss: a Shake that still saves space after the carry commits without a model call.
#[test]
fn a_shake_larger_than_the_commit_carry_needs_no_summary() {
    with_agent("", |agent| {
        push_archival_session(agent, &"Consider the log. ".repeat(400));
        let (outcome, summaries) = compact_by_default_order(agent, "unused");
        let outcome = outcome.unwrap_or_else(|error| panic!("must make room: {error:#}"));
        assert_eq!(summaries, 0);
        assert_eq!(outcome.method, Some(CompactionMethod::Shake));
        assert!(outcome.tokens_after < outcome.tokens_before, "{outcome:?}");
    });
}

/// A repeated compaction replaces the earlier file carry, so its old copy is not counted twice.
#[test]
fn a_repeated_shake_does_not_count_the_file_carry_it_replaces() {
    with_agent("", |agent| {
        let source = "fn edited() {}\n".repeat(300);
        std::fs::write(agent.workspace.root().join("a.rs"), &source).unwrap();
        for message in [
            json!({"role":"user","content":"survey the code"}),
            json!({"role":"user","dial_compaction_files":true,"content":source}),
            json!({"role":"user","content":"edit a.rs"}),
            json!({"role":"assistant","content":"","reasoning_content":"Consider the edit. ".repeat(150),
                "tool_calls":[{"id":"w1","type":"function","function":{"name":"write","arguments":"{\"path\":\"a.rs\",\"content\":\"\"}"}}]}),
            json!({"role":"tool","tool_call_id":"w1","content":"wrote a.rs"}),
            json!({"role":"assistant","content":"done"}),
        ] {
            agent.push(message).unwrap();
        }
        let (outcome, summaries) = compact_by_default_order(agent, "unused");
        let outcome = outcome.unwrap_or_else(|error| panic!("must make room: {error:#}"));
        assert_eq!(summaries, 0);
        assert_eq!(outcome.method, Some(CompactionMethod::Shake));
        let history = agent.session.model_history();
        let carried = history
            .iter()
            .filter(|m| m["dial_compaction_files"] == true);
        assert_eq!(carried.count(), 1);
    });
}

/// A model that uses its whole word allowance must still save space when the history is short,
/// including when a split turn gets two summaries.
#[test]
fn a_summary_that_fills_its_word_target_still_shrinks_a_short_history() {
    with_agent("", |agent| {
        push_archival_session(agent, "Consider the log.");
        let mut targets = Vec::new();
        let (outcome, _) = compact_with_model(agent, &mut |prompt| {
            let (before, _) = prompt.rsplit_once(" words").expect("a word target");
            let words: usize = before.rsplit(' ').next().unwrap().parse().unwrap();
            targets.push(words);
            "summary ".repeat(words)
        });
        let outcome = outcome.unwrap_or_else(|error| panic!("{targets:?}: {error:#}"));
        assert_eq!(outcome.method, Some(CompactionMethod::Soft), "{targets:?}");
        assert!(outcome.tokens_after < outcome.tokens_before, "{outcome:?}");
        assert!(targets.iter().all(|words| *words < 600), "{targets:?}");
    });
}
