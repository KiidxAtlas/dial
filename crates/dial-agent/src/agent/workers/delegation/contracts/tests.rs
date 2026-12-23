use super::*;
use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
use crate::agent::{
    NullUi,
    workers::contracts::{Contract, Ledger},
};

#[test]
fn malformed_or_unchecked_contract_starts_launch_nothing() {
    with_contract_agent("", |agent| {
        for args in [
            json!({"contract":{"id":"n1"},"action":"start","task":"inspect"}),
            json!({"contract":{"id":"n1"},"action":"start","task":"inspect","acceptance_checks":[]}),
            json!({"contract":{"id":"n1"},"action":"start","task":"inspect","acceptance_checks":["unconfigured"]}),
            json!({"contract":{"id":"bad id"},"action":"start","task":"inspect","acceptance_checks":["behavior"]}),
        ] {
            assert!(agent.contract_task(&args, &mut NullUi).is_err(), "{args}");
        }
        assert!(agent.workflow_contracts.snapshot().is_null());
        assert!(agent.live_tasks.running_ids().is_empty());
    });
}

#[test]
fn plan_mode_contract_start_is_refused_without_a_journal_entry() {
    with_contract_agent("", |agent| {
        agent.set_plan_mode(true);
        let args = json!({"contract":{"id":"n1"},"action":"start","task":"inspect","acceptance_checks":["behavior"]});
        assert!(agent.contract_task(&args, &mut NullUi).is_err());
        assert!(agent.workflow_contracts.snapshot().is_null());
    });
}

#[test]
fn restored_running_node_blocks_completion_while_ordinary_tasks_stay_unblocked() {
    with_contract_agent("", |agent| {
        assert!(
            agent.workflow_contracts.blocker().is_none(),
            "ordinary sessions are unchanged"
        );
        let mut ledger = Ledger::default();
        let node = Contract {
            id: "n1".into(),
            depends_on: vec![],
        };
        ledger
            .begin(
                &node,
                json!({"task":"inspect","acceptance_checks":["behavior"]}),
            )
            .unwrap();
        ledger.attach("n1", "task-1").unwrap();
        agent.workflow_contracts = Ledger::restore(&ledger.snapshot());
        let blocker = agent
            .workflow_contracts
            .blocker()
            .expect("interrupted node must block");
        assert!(blocker.contains("interrupted"));
        assert!(agent.workflow_contracts.running().is_empty());
    });
}

#[test]
fn unsettled_contracts_block_plain_final_and_explicit_finish() {
    use crate::agent::{Backend, ProviderKind, TurnOutcome};
    for explicit in [false, true] {
        let mut delta = json!({"content":"The delivery is ready."});
        let reason = if explicit {
            delta["tool_calls"] = json!([{"index":0,"id":"finish","type":"function","function":{"name":"finish","arguments":json!({"outcome":"completed","summary":"The delivery is ready."}).to_string()}}]);
            "tool_calls"
        } else {
            "stop"
        };
        let response = crate::llm::fake::Script::Sse(format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":delta,"finish_reason":reason}]})
        ));
        let server = crate::llm::fake::serve(vec![
            response,
            crate::llm::fake::json(200, &json!({"total_slots":1})),
        ]);
        with_contract_agent(
            "[compaction]\nenabled=false\n[harness]\nmax_steps=2",
            |agent| {
                agent.backend = Some(Backend::new(
                    ProviderKind::Endpoint {
                        base_url: format!("{}/v1", server.url),
                        model: "test".into(),
                        api_key: None,
                    },
                    Default::default(),
                    5,
                ));
                agent
                    .workflow_contracts
                    .begin(
                        &Contract {
                            id: "pending".into(),
                            depends_on: vec![],
                        },
                        json!({"task":"deliver"}),
                    )
                    .unwrap();
                let report = agent.turn("Prepare the delivery", &mut NullUi).unwrap();
                assert_eq!(
                    report.outcome,
                    TurnOutcome::Incomplete,
                    "explicit={explicit}: {}",
                    report.text
                );
                assert!(report.text.contains("pending"), "{}", report.text);
                assert!(agent.session.custom_records("training_turn").is_empty());
            },
        );
    }
}

#[test]
fn nested_and_batch_contracts_cannot_fall_back_to_ordinary_execution() {
    with_contract_agent("", |agent| {
        for args in [
            json!({"contract":{"id":"nested"},"task":"t","solution_space":"s"}),
            json!({"tasks":[{"contract":{"id":"batch"},"task":"t","solution_space":"s"}]}),
        ] {
            assert!(subagents::parse(&args, &agent.auth_config).is_err());
        }
    });
}

#[test]
fn contracts_live_worker_checks_persist_and_reverify_without_relaunch() {
    let server = crate::llm::fake::serve_chat_with_optional_probes(vec![crate::llm::fake::Script::Sse(
        "data: {\"choices\":[{\"delta\":{\"content\":\"Inspected the candidate.\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into(),
    )]);
    let overlay = format!(
        r#"
endpoint = {{base_url = "{}/v1"}}
[task]
persist = true
[compaction]
enabled = false
[codebase]
enabled = false
[verification]
automatic_checks = false
[[verification.commands]]
name = "behavior"
command = "test -f source.txt && printf '1 test passed\\n'"
timeout_secs = 5
[verification.inputs.behavior]
paths = ["source.txt"]
"#,
        server.url
    );
    with_contract_agent(&overlay, |agent| {
        agent.set_approval(crate::config::types::Approval::Auto);
        std::fs::write(agent.workspace.root().join("source.txt"), "candidate").unwrap();
        let reply = agent.start_subagents(&json!({
            "action":"start", "agent":"worker", "task":"Inspect the candidate; do not edit it",
            "solution_space":"Return findings only", "max_steps":4,
            "acceptance_checks":["behavior"], "contract":{"id":"live"}
        }), &mut NullUi).unwrap();
        let worker = reply["workers"][0]["id"].as_str().unwrap().to_owned();
        let mut backend = agent.backend.take().unwrap();
        let waited = agent.run_task(
            &mut backend,
            &json!({"action":"wait","id":worker,"timeout":30}),
            &mut NullUi,
        );
        agent.backend = Some(backend);
        assert!(!waited.is_error, "{}", waited.text);
        agent.sync_contracts().unwrap();
        let accepted = agent.workflow_contracts.node("live").unwrap();
        assert_eq!(accepted["state"], "accepted", "{accepted}");
        assert!(agent.workflow_contracts.blocker().is_none());
        agent.restore_control().unwrap();
        assert!(agent.workflow_contracts.blocker().is_some());
        let verified = agent
            .contract_task(
                &json!({"action":"verify","contract":{"id":"live"}}),
                &mut NullUi,
            )
            .unwrap();
        assert_eq!(verified["state"], "accepted", "{verified}");
        assert_eq!(verified["output"], accepted["output"]);
        assert_eq!(
            verified["attempts"], 1,
            "verification cannot launch another worker"
        );
        std::fs::write(agent.workspace.root().join("source.txt"), "concurrent edit").unwrap();
        agent.sync_contracts().unwrap();
        assert!(agent.workflow_contracts.blocker().is_some());
    });
}

#[test]
fn strict_read_only_contract_is_rejected_before_durable_intent() {
    with_contract_agent(
        r#"
[task]
persist = true
[[verification.commands]]
name = "behavior"
command = "printf '1 test passed\\n'"
timeout_secs = 5
[verification.inputs.behavior]
paths = ["source.txt"]
"#,
        |agent| {
            std::fs::write(agent.workspace.root().join("source.txt"), "input").unwrap();
            for kind in ["scout", "reviewer"] {
                let args = json!({"action":"start", "agent":kind, "task":"inspect", "solution_space":"findings", "acceptance_checks":["behavior"], "contract":{"id":kind}});
                let error = agent.start_subagents(&args, &mut NullUi).unwrap_err();
                assert!(
                    error
                        .to_string()
                        .contains("strict contracts require an isolated worker"),
                    "{error:#}"
                );
                assert!(agent.workflow_contracts.snapshot().is_null());
                assert!(agent.session.control_state()["workflow_jobs"].is_null());
                assert!(agent.live_tasks.running_ids().is_empty());
            }
        },
    );
}

/// A launch refused by a `before_subagent_spawn` hook is a definite non-start: the node stays
/// retryable, the workflow is not poisoned, an unrelated contract still runs, and the explicit
/// retry of the same assignment is accepted.
#[test]
fn hook_refused_contract_launch_is_retryable_without_poisoning_other_contracts() {
    const REPLY: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"Inspected the candidate.\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let server = crate::llm::fake::serve_chat_with_optional_probes(vec![
        crate::llm::fake::Script::Sse(REPLY.into()),
        crate::llm::fake::Script::Sse(REPLY.into()),
    ]);
    let overlay = format!(
        r#"
endpoint = {{base_url = "{}/v1"}}
[task]
persist = true
[compaction]
enabled = false
[codebase]
enabled = false
[verification]
automatic_checks = false
[[verification.commands]]
name = "behavior"
command = "test -f source.txt && printf '1 test passed\\n'"
timeout_secs = 5
[verification.inputs.behavior]
paths = ["source.txt"]
[[hooks]]
event = "before_subagent_spawn"
command = ["sh", "-c", "cat >/dev/null; if [ -f refuse-next-spawn ]; then rm -f refuse-next-spawn; echo 'refused by the test gate' >&2; exit 2; fi"]
timeout_secs = 5
"#,
        server.url
    );
    with_contract_agent(&overlay, |agent| {
        agent.set_approval(crate::config::types::Approval::Auto);
        let root = agent.workspace.root().to_path_buf();
        std::fs::write(root.join("source.txt"), "candidate").unwrap();
        let launch = |id: &str| {
            json!({
                "action":"start", "agent":"worker", "task":"Inspect the candidate; do not edit it",
                "solution_space":"Return findings only", "max_steps":4,
                "acceptance_checks":["behavior"], "contract":{"id":id}
            })
        };
        std::fs::write(root.join("refuse-next-spawn"), "").unwrap();
        let refused = agent
            .start_subagents(&launch("first"), &mut NullUi)
            .unwrap_err();
        assert!(
            format!("{refused:#}").contains("refused by the test gate"),
            "{refused:#}"
        );
        assert!(
            agent.workflow_contracts.snapshot()["fault"].is_null(),
            "a pre-start refusal must not poison the workflow"
        );
        assert_eq!(
            agent.workflow_contracts.node("first").unwrap()["state"],
            "retryable"
        );

        let unrelated = agent
            .start_subagents(&launch("unrelated"), &mut NullUi)
            .unwrap();
        assert_eq!(unrelated["workflow"]["state"], "running");
        let retried = agent
            .start_subagents(&launch("first"), &mut NullUi)
            .unwrap();
        assert_eq!(retried["workflow"]["attempts"], 2);
        assert_eq!(retried["workflow"]["state"], "running");

        // One wait for every worker: a targeted wait yields early when another worker's result
        // is ready, so waiting by id in turn would race whichever worker finishes first.
        let mut backend = agent.backend.take().unwrap();
        let waited = agent.run_task(
            &mut backend,
            &json!({"action":"wait","timeout":30}),
            &mut NullUi,
        );
        assert!(!waited.is_error, "{}", waited.text);
        agent.backend = Some(backend);
        agent.sync_contracts().unwrap();
        let unrelated_node = agent.workflow_contracts.node("unrelated").unwrap();
        assert_eq!(unrelated_node["state"], "accepted", "{unrelated_node}");
        assert_eq!(
            agent.workflow_contracts.node("first").unwrap()["state"],
            "accepted"
        );
        assert!(agent.workflow_contracts.blocker().is_none());
    });
}

/// Contract fixtures run isolated workers whose declared-input captures can execute on background
/// threads. Their workspace root gets a test-only allowance for this fixture alone; the production
/// bound and every other workspace are unchanged.
fn with_contract_agent<T>(overlay: &str, f: impl FnOnce(&mut Agent<'_>) -> T) -> T {
    with_agent(overlay, |agent| {
        let _budget = crate::agent::verify::inputs::scope_workspace_budget(
            agent.workspace.root(),
            std::time::Duration::from_secs(600),
        );
        f(agent)
    })
}
