//! Discovery, loading, unloading and schema budgets across requests.
use super::*;

#[test]
fn capability_search_enables_real_history_retrieval_in_the_next_round() {
    let server = serve(vec![
        Reply::Call(
            "tools",
            json!({"action":"discover","query":"memory.session","load":true}),
        ),
        Reply::Call(
            "memory",
            json!({"action":"session","query":"DISCOVERY-KEY","limit":3}),
        ),
        Reply::Text("Retrieved the current session."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.assistance.compact_tools = false;
    e.config.assistance.lean_local = dial::config::types::LeanLocal::On;
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = a
        .turn("Retrieve DISCOVERY-KEY from session history", &mut ui)
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(ui.calls, ["tool_search", "session_search"]);
    let (_, text, error) = ui
        .results
        .iter()
        .find(|(name, _, _)| name == "session_search")
        .unwrap();
    assert!(!error, "{text}");
    assert!(
        text.contains("DISCOVERY-KEY"),
        "retrieval must return actual persisted history"
    );
    let requests = server.requests.lock();
    assert!(!offers_action(&requests[0], "memory", "session"));
    assert!(offers_action(&requests[1], "memory", "session"));
}

// The default harness admits eligible deferred calls directly against the catalog.
// Pin a restricted offer to test that loading cannot authorize a sibling call.
fn restricted_offer(url: &str, approval: &str) -> Env {
    let mut e = env(url, approval);
    e.config.harness.tools = vec!["read".into()];
    e
}

#[test]
fn discovery_does_not_authorize_a_grouped_call_in_the_same_batch() {
    let history = json!({"action":"session","query":"DISCOVERY-KEY","limit":3});
    let server = serve(vec![
        Reply::Calls(vec![
            ("tools", json!({"action":"load","names":["memory.session"]})),
            ("memory", history.clone()),
        ]),
        Reply::Call("memory", history),
        Reply::Text("Retrieved after the updated offer."),
    ]);
    let mut e = restricted_offer(&server.url, "auto");
    e.config.assistance.lean_local = dial::config::types::LeanLocal::On;
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    a.turn("Retrieve DISCOVERY-KEY from session history", &mut ui)
        .unwrap();
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 3);
    assert!(!offers_action(&requests[0], "memory", "session"));
    assert!(offers_action(&requests[1], "memory", "session"));
    let refused = requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|message| {
            message["role"] == "tool"
                && message["content"]
                    .as_str()
                    .is_some_and(|text| text.contains("not offered in this request"))
        });
    assert!(refused, "the older request's offer remains authoritative");
    let history: Vec<_> = ui
        .results
        .iter()
        .filter(|(name, _, failed)| name == "session_search" && !failed)
        .collect();
    assert_eq!(history.len(), 1, "only the retried call should execute");
    assert!(history[0].1.contains("DISCOVERY-KEY"));
}

#[test]
fn compact_local_tool_economy_preserves_core_and_requires_loading_specialists() {
    let server = serve(vec![
        Reply::Call("tools", json!({"action":"load","names":["web_search"]})),
        Reply::Text("loaded"),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.integrations = vec!["web_search".into()];
    e.config.sandbox.allow_network = false;
    e.config.assistance.compact_tools = true;
    // The lean local profile (default On for a local endpoint) offers its own fixed set.
    // This fixture exercises the non-lean compact offer, so turn that profile off.
    e.config.assistance.lean_local = dial::config::types::LeanLocal::Off;
    e.config.assistance.initial_tool_limit = 13;
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("Inspect a file", &mut Recorder::default()).unwrap();
    let requests = server.requests.lock();
    let names = |index: usize| {
        requests[index]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["function"]["name"].as_str().unwrap())
            .collect::<Vec<_>>()
    };
    let initial = names(0);
    // Even the larger hashline edit schema leaves room for routine workspace search.
    assert!(initial.len() <= 13, "{initial:?}");
    assert!(initial.contains(&"write"));
    for (family, action) in [
        ("read", "file"),
        ("edit", "modify"),
        ("search", "paths"),
        ("search", "text"),
        ("search", "ranked"),
        ("shell", "run"),
        ("plan", "finish"),
        ("tools", "discover"),
    ] {
        assert!(
            offers_action(&requests[0], family, action),
            "{family}.{action}"
        );
    }
    assert!(!offers_action(&requests[0], "agent", "peer_list"));
    for deferred in ["git", "code_intel", "web_search"] {
        assert!(!initial.contains(&deferred), "{deferred}");
    }
    assert!(names(1).contains(&"web_search"));
    assert_eq!(requests.len(), 2);
    let report = a.efficiency_report();
    assert_eq!(
        report["usage"]["by_model"]["openai-compatible/scripted"]["main"]["requests"],
        2
    );
    assert!(report["usage"]["main"]["input"].as_u64().unwrap() > 0);
    assert_eq!(report["projection_bytes"]["requests"], 2);
    assert_eq!(report["projection_bytes"]["lightweight_requests"], 2);
    assert_eq!(report["completed"], true);
    assert!(
        report["projection_bytes"]["tool_schema_bytes"]
            .as_u64()
            .unwrap()
            > 0
    );
}

#[test]
fn lightweight_contract_escalates_after_a_tool_error_and_resets_next_turn() {
    let server = serve(vec![
        Reply::Call("read", json!({"path":"missing"})),
        Reply::Text("blocked"),
        Reply::Text("next"),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("Read one file", &mut Recorder::default()).unwrap();
    let first = a.efficiency_report();
    assert_eq!(first["projection_bytes"]["lightweight_requests"], 1);
    a.turn("Answer briefly", &mut Recorder::default()).unwrap();
    assert_eq!(a.efficiency_report()["usage"]["main"]["requests"], 1);
    assert_eq!(
        a.efficiency_report()["projection_bytes"]["lightweight_requests"],
        1
    );
}

#[test]
fn shared_economy_reduces_projected_schema_and_guidance_without_changing_the_answer() {
    let mut measured = Vec::new();
    let mut offered = Vec::new();
    for enabled in [false, true] {
        let server = serve(vec![Reply::Text("ok")]);
        let mut e = env(&server.url, "auto");
        e.config.efficiency.enabled = enabled;
        e.config.assistance.compact_tools = true;
        let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
        let answer = a
            .turn("Reply with exactly ok", &mut Recorder::default())
            .unwrap();
        assert_eq!(answer.text, "ok");
        let metrics = a.efficiency_report();
        let bytes = &metrics["projection_bytes"];
        measured.push((
            bytes["tool_schema_bytes"].as_u64().unwrap(),
            bytes["request_tail_bytes"].as_u64().unwrap(),
        ));
        assert_eq!(metrics["usage"]["main"]["requests"], 1);
        let requests = server.requests.lock();
        assert_eq!(requests.len(), 1);
        // Per-tool schema bytes as sent, so the comparison is like for like even when the
        // smaller efficient schemas let one more tool join the same core budget.
        let tools: std::collections::BTreeMap<String, usize> = requests[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| {
                let name = tool["function"]["name"].as_str().unwrap().to_owned();
                (name, serde_json::to_vec(tool).unwrap().len())
            })
            .collect();
        offered.push(tools);
    }
    let (legacy, efficient) = (&offered[0], &offered[1]);
    assert!(
        legacy.keys().all(|name| efficient.contains_key(name)),
        "efficient offer dropped a legacy tool: {legacy:?} vs {efficient:?}"
    );
    let shared = |tools: &std::collections::BTreeMap<String, usize>| -> usize {
        legacy.keys().map(|name| tools[name]).sum()
    };
    assert!(
        shared(efficient) < shared(legacy),
        "{legacy:?} vs {efficient:?}"
    );
    assert!(measured[1].1 <= measured[0].1);
    eprintln!(
        "fixture projected schema/tail bytes: legacy {:?}, efficient {:?}; not billed tokens",
        measured[0], measured[1]
    );
}

#[test]
fn skill_toggles_refresh_the_catalog_between_turns() {
    use dial::storage::skills::{Scope, management};
    let server = serve(vec![
        Reply::Text("First."),
        Reply::Text("Second."),
        Reply::Text("Third."),
    ]);
    let e = env(&server.url, "auto");
    let dir = e.layout.skills_dirs()[0].join("review");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: review\ndescription: UNIQUE_SKILL_CATALOG_MARKER\n---\nReview.",
    )
    .unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("hello", &mut dial::agent::NullUi).unwrap();
    management::set_enabled(&e.layout, "review", false, Scope::Project).unwrap();
    a.turn("hello again", &mut dial::agent::NullUi).unwrap();
    management::set_enabled(&e.layout, "review", true, Scope::Project).unwrap();
    a.turn("hello once more", &mut dial::agent::NullUi).unwrap();
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 3);
    for (request, enabled) in requests.iter().zip([true, false, true]) {
        assert_eq!(
            system_text(request).contains("UNIQUE_SKILL_CATALOG_MARKER"),
            enabled
        );
    }
}

#[test]
fn explicit_browser_and_process_tools_load_without_starting_a_service() {
    if skip_without_sandbox() {
        return;
    }
    let server = serve(vec![
        Reply::Call("tools", json!({"action":"load","names":["browser","bg"]})),
        Reply::Call("jobs", json!({"action":"list"})),
        Reply::Call(
            "jobs",
            json!({"action":"start","name":"preview","command":"echo READY; sleep 30"}),
        ),
        Reply::Call(
            "jobs",
            // The wait returns as soon as READY appears; the budget covers macOS's one-time
            // first-exec check of a freshly built embedded-shell host (seconds for a debug build).
            json!({"action":"wait","name":"preview","until":"^READY$","timeout":30}),
        ),
        Reply::Call("jobs", json!({"action":"kill","name":"preview"})),
        Reply::Text("Temporary preview process stopped."),
        Reply::Text("Temporary preview process stopped; opaque command effects reviewed."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.assistance.compact_tools = true;
    e.config.integrations = vec!["bg".into()];
    // Exercise the local-compute schema budget without starting or contacting a local model.
    e.config.model_roles.insert(
        "small".into(),
        dial::llm::model_config::ModelSelection {
            model: "unused-local-model".into(),
            ..Default::default()
        },
    );
    e.config.assistance.enabled = true;
    e.config.assistance.compact_tools = true;
    e.config.assistance.initial_tool_limit = 1;
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = a
        .turn("Check a temporary preview process and stop it.", &mut ui)
        .unwrap();
    assert_eq!(
        report.outcome,
        TurnOutcome::Completed,
        "results={:?}; notices={:?}; text={}",
        ui.results,
        ui.notices,
        ui.text
    );
    let requests = server.requests.lock();
    assert!(
        !tool_names(&requests[0]).contains(&"jobs".into()),
        "process controls enter the offer only after an explicit owner load"
    );
    for action in ["start", "list", "wait", "kill"] {
        assert!(offers_action(&requests[1], "jobs", action), "jobs.{action}");
    }
    let results: Vec<_> = ui
        .results
        .iter()
        .filter(|(name, _, _)| name == "bg")
        .collect();
    assert_eq!(results.len(), 4);
    assert!(results.iter().all(|(_, _, error)| !error));
    assert!(
        results[0].1.contains("no background processes"),
        "loading browser starts no server"
    );
    assert!(
        results[2].1.starts_with("ready: preview "),
        "wait did not establish readiness: {results:?}"
    );
    assert!(
        results[3].1.contains("preview:")
            && results[3]
                .1
                .contains("terminal history and output retained"),
        "{}",
        results[3].1
    );
}

#[test]
fn compatible_read_aliases_execute_with_canonical_arguments() {
    let server = serve(vec![
        Reply::Call(
            "functions.read_file",
            json!({"file_path":"f.txt","max_lines":"1"}),
        ),
        Reply::Text("Read successfully."),
    ]);
    let e = env(&server.url, "auto");
    std::fs::write(e.project.path().join("f.txt"), "hello").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    a.turn("read f.txt", &mut ui).unwrap();
    assert_eq!(ui.calls, ["read"]);
    assert_eq!(a.metrics().tool_contract_errors, 0);
    assert!(
        ui.results
            .iter()
            .any(|(_, text, failed)| !failed && text.contains("hello"))
    );
}

#[test]
fn standalone_legacy_alias_and_canonical_retry_respect_the_deferred_policy() {
    for restricted in [false, true] {
        let server = serve(vec![
            Reply::Call("search_web", json!({"search_query":"Rust release notes"})),
            Reply::Call("web_search", json!({"query":"Rust release notes"})),
            Reply::Text("Network access is disabled."),
        ]);
        let mut e = if restricted {
            restricted_offer(&server.url, "ask")
        } else {
            env(&server.url, "ask")
        };
        e.config.integrations = vec!["web_search".into()];
        e.config.sandbox.allow_network = false;
        e.config.assistance.compact_tools = false;
        e.config.assistance.lean_local = dial::config::types::LeanLocal::On;
        let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
        let mut ui = Recorder::default();
        a.turn("Inspect a deferred integration", &mut ui).unwrap();
        let requests = server.requests.lock();
        assert_eq!(requests.len(), 3, "restricted={restricted}");
        for (index, request) in requests.iter().enumerate() {
            assert!(
                !tool_names(request).iter().any(|name| name == "web_search"),
                "unexpected load at request {index}, restricted={restricted}"
            );
        }
        let expected = if restricted {
            assert!(ui.approvals.is_empty());
            assert_eq!(a.metrics().tool_contract_errors, 2);
            [
                "search_web is not offered in this request",
                "web_search is not offered in this request",
            ]
        } else {
            // Normalization makes the canonical retry an identical failed call.
            assert_eq!(ui.approvals, ["web_search"]);
            assert_eq!(a.metrics().tool_contract_errors, 1);
            [
                "web_search is unavailable: network access is disabled",
                "Failed-operation retry barrier",
            ]
        };
        assert_eq!(ui.results.len(), 2, "restricted={restricted}");
        for ((name, result, failed), reason) in ui.results.iter().zip(expected) {
            assert!(
                *failed && result.contains(reason),
                "{name}, restricted={restricted}: expected {reason}, got {result}"
            );
        }
    }
}

#[test]
fn a_known_legacy_alias_loads_only_for_the_next_request_and_still_needs_approval() {
    let server = serve(vec![
        Reply::Calls(vec![
            ("tools", json!({"action":"load","names":["web_search"]})),
            ("search_web", json!({"search_query":"Rust release notes"})),
        ]),
        Reply::Call("search_web", json!({"search_query":"Rust release notes"})),
        Reply::Text("Network access is disabled."),
    ]);
    let mut e = restricted_offer(&server.url, "ask");
    e.config.integrations = vec!["web_search".into()];
    e.config.sandbox.allow_network = false;
    e.config.assistance.compact_tools = false;
    e.config.assistance.lean_local = dial::config::types::LeanLocal::On;
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    // A research prompt now routes web tools eagerly; keep this test on the deferred path.
    a.turn("Inspect a deferred integration", &mut ui).unwrap();
    // The first call was unoffered; retrying after the load still asks, and the sandbox refuses.
    assert_eq!(ui.approvals, ["web_search"]);
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 3);
    assert!(!tool_names(&requests[0]).contains(&"web_search".to_owned()));
    assert!(tool_names(&requests[1]).contains(&"web_search".to_owned()));
    assert!(
        requests[1]["messages"]
            .to_string()
            .contains("search_web is not offered in this request")
    );
    assert!(
        requests[2]["messages"]
            .to_string()
            .contains("network access is disabled")
    );
}

#[test]
fn web_search_is_discoverable_loadable_and_respects_network_restrictions() {
    let server = serve(vec![
        Reply::Call("tools", json!({"action":"discover","query":"web_search"})),
        Reply::Call(
            "tools",
            json!({"action":"load","names":["web_search","read"]}),
        ),
        Reply::Call("web_search", json!({"query":"Rust release notes"})),
        Reply::Text("Network access is disabled; no search results were retrieved."),
    ]);
    let mut e = env(&server.url, "ask");
    e.config.assistance.compact_tools = true;
    e.config.integrations = vec!["web_search".into(), "web_fetch".into()];
    e.config.sandbox.allow_network = false;
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    // Exercise discovery rather than the research prompt's eager web-tool routing.
    a.turn("Inspect a deferred integration", &mut ui).unwrap();
    assert_eq!(ui.approvals, ["web_search"]);
    let requests = server.requests.lock();
    assert!(!tool_names(&requests[0]).contains(&"web_search".to_owned()));
    assert!(
        !requests[0]["tools"]
            .to_string()
            .contains("\"name\":\"web_search\"")
    );
    assert!(
        requests[1]["messages"]
            .to_string()
            .contains("Search the web and return numbered results")
    );
    for name in ["web_search", "read"] {
        assert!(
            requests[2]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool["function"]["name"] == name)
        );
    }
    assert!(
        requests[3]["messages"]
            .to_string()
            .contains("web_search is unavailable: network access is disabled")
    );
    assert_eq!(a.metrics().tool_contract_errors, 0);
}

#[test]
fn explicit_loading_affects_the_next_request_and_invalid_names_are_rejected_atomically() {
    let server = serve(vec![
        Reply::Calls(vec![
            ("tools", json!({"action":"load","names":["web_search"]})),
            ("web_search", json!({"query":"fixture"})),
        ]),
        Reply::Call(
            "tools",
            json!({"action":"load","names":["code_intel.language_server","not_a_tool"]}),
        ),
        Reply::Call(
            "tools",
            json!({"action":"load","names":["code_intel.language_server"]}),
        ),
        Reply::Text("finished"),
    ]);
    let mut e = restricted_offer(&server.url, "ask");
    e.config.integrations = vec!["web_fetch".into(), "web_search".into(), "lsp".into()];
    e.config.sandbox.allow_network = false;
    e.config.assistance.compact_tools = true;
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    a.turn("discover specialist tools", &mut ui).unwrap();
    // Loading takes effect on the next request; the unoffered same-batch call is refused.
    assert_eq!(a.metrics().tool_contract_errors, 1);
    assert!(a.tool_names().iter().any(|n| n == "web_search"));
    assert!(
        ui.approvals.is_empty(),
        "the unoffered web call must not reach approval"
    );
    let requests = server.requests.lock();
    assert!(!tool_names(&requests[0]).contains(&"web_search".to_owned()));
    assert!(!offers_action(
        &requests[1],
        "code_intel",
        "language_server"
    ));
    assert!(tool_names(&requests[1]).contains(&"web_search".to_owned()));
    assert!(!offers_action(
        &requests[2],
        "code_intel",
        "language_server"
    ));
    assert!(
        requests[2]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| {
                message["role"] == "tool"
                    && message["content"]
                        .as_str()
                        .is_some_and(|text| text.contains("not_a_tool"))
            })
    );
    // The otherwise valid operation is callable only after a separate successful load.
    assert!(offers_action(&requests[3], "code_intel", "language_server"));
}

#[test]
fn specialist_schema_can_be_released_and_loaded_again() {
    let server = serve(vec![
        Reply::Call("tools", json!({"action":"load","names":["web_search"]})),
        Reply::Call("tools", json!({"action":"unload","names":["web_search"]})),
        Reply::Call("tools", json!({"action":"load","names":["web_search"]})),
        Reply::Text("finished"),
    ]);
    let mut e = env(&server.url, "ask");
    e.config.integrations = vec!["web_search".into()];
    e.config.sandbox.allow_network = false;
    e.config.assistance.compact_tools = true;
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("Manage specialist tools", &mut Recorder::default())
        .unwrap();
    let requests = server.requests.lock();
    let has = |i: usize| {
        requests[i]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["function"]["name"] == "web_search")
    };
    assert!(!has(0) && has(1) && !has(2) && has(3));
    assert!(a.tool_names().iter().any(|n| n == "web_search"));
    // Loading/unloading changes the active contract, not unrelated schema definitions.
    let base_tools = requests[0]["tools"].as_array().unwrap();
    for request in requests.iter().skip(1) {
        for base in base_tools {
            let current = request["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["function"]["name"] == base["function"]["name"])
                .unwrap();
            assert_eq!(
                current, base,
                "loading a specialist rewrote an existing schema"
            );
        }
    }
}
