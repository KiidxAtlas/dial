//! Semantic ranking, exact search and delegated request budgets.
use super::*;

/// A ranking request carries no tools; the wire format omits an empty `tools` list entirely.
fn is_rerank(request: &Value) -> bool {
    request
        .get("tools")
        .and_then(Value::as_array)
        .is_none_or(|tools| tools.is_empty())
}

fn semantic_fixture_provider(request: &Value) -> Reply {
    assert!(
        is_rerank(request),
        "reranking cannot call tools or spawn agents"
    );
    let payload: Value =
        serde_json::from_str(request["messages"][1]["content"].as_str().unwrap()).unwrap();
    let candidates = payload["candidates"].as_array().unwrap();
    let hit = candidates
        .iter()
        .find(|c| {
            c["source_evidence"]
                .as_str()
                .unwrap()
                .contains("memo.get(key)")
        })
        .expect("semantic candidates include a zero-overlap declaration");
    assert_eq!(hit["path"], "cache.rs");
    // Any token overlap awards at least 10 points; a bare declaration only gets its small structural baseline.
    assert!(
        hit["lexical_points"].as_u64().unwrap() < 10,
        "this synonym case must not be solved by lexical overlap: {hit}"
    );
    Reply::Say(json!({"indices":[hit["index"]]}).to_string())
}

fn write_semantic_fixtures(e: &Env) {
    std::fs::write(e.project.path().join("cache.rs"), "fn cached_lookup(key: &str) {\n    if let Some(hit) = memo.get(key) { return hit; }\n    calculate(key)\n}\n").unwrap();
    std::fs::write(
        e.project.path().join("render.py"),
        "def paint():\n    canvas.flush()\n",
    )
    .unwrap();
}

#[test]
fn semantic_find_uses_current_model_and_preserves_native_tool_pairs() {
    let server = serve_fn(
        Arc::new(|request| {
            if is_rerank(request) {
                return semantic_fixture_provider(request);
            }
            if has_tool_result(request) {
                Reply::Text("cache implementation located")
            } else {
                Reply::Call(
                    "search",
                    json!({"action":"ranked","query":"reuse an existing value without doing the expensive work again","ranking":"semantic"}),
                )
            }
        }),
        None,
        None,
    );
    let mut e = env(&server.url, "auto");
    // File handles are off on the local-model profile; this asserts the hosted contract.
    e.config.assistance.local.enabled = false;
    e.config.harness.tools.push("find".into());
    write_semantic_fixtures(&e);
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = a.turn("locate reusable value behavior", &mut ui).unwrap();
    assert_eq!(report.text, "cache implementation located");
    assert_eq!(ui.calls, ["find"]);
    let usage = a.usage().0;
    assert_eq!(
        usage.by_purpose[&dial::llm::usage::Purpose::Retrieval].requests,
        1
    );
    assert_eq!(
        usage.by_purpose[&dial::llm::usage::Purpose::Agent].requests,
        2
    );
    assert_eq!(usage.workers.requests, 1);
    let requests = server.requests.lock();
    assert_eq!(
        requests.len(),
        3,
        "the serving backend handles the one isolated rank request"
    );
    assert!(requests.iter().all(|r| r["model"] == "scripted"));
    assert!(
        !requests[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m.get("tool_calls").is_some()),
        "rerank context is isolated from pending native calls"
    );
    let results: Vec<&Value> = requests[2]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .collect();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["tool_call_id"], "call_1");
    let evidence = results[0]["content"].as_str().unwrap();
    assert!(
        evidence.contains("@f1(cache.rs):1-4 semantic_rank=1"),
        "{evidence}"
    );
    assert!(!evidence.contains("render.py:"));
}

#[test]
fn semantic_find_rejects_fabricated_ranking_and_exact_mode_bypasses_inference() {
    let server = serve(vec![
        Reply::Call(
            "search",
            json!({"action":"ranked","query":"reuse an existing value without doing the expensive work again","ranking":"semantic"}),
        ),
        Reply::Text("{\"indices\":[999]}"),
        Reply::Text("ranking rejected"),
    ]);
    let mut e = env(&server.url, "auto");
    // File handles are off on the local-model profile; this asserts the hosted contract.
    e.config.assistance.local.enabled = false;
    e.config.harness.tools.push("find".into());
    write_semantic_fixtures(&e);
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("semantic query", &mut Recorder::default()).unwrap();
    let requests = server.requests.lock();
    let error = requests[2]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool")
        .unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(error.contains("outside captured evidence") && !error.contains("cache.rs:"));
    drop(requests);
    let usage = a.usage().0;
    assert_eq!(
        usage.by_purpose[&dial::llm::usage::Purpose::Retrieval].requests,
        1
    );
    assert_eq!(
        usage.by_purpose[&dial::llm::usage::Purpose::Agent].requests,
        2
    );
    let exact = serve(vec![
        Reply::Call(
            "search",
            json!({"action":"ranked","query":"memo.get","mode":"exact"}),
        ),
        Reply::Text("exact located"),
    ]);
    let mut e = env(&exact.url, "auto");
    e.config.assistance.local.enabled = false;
    e.config.harness.tools.push("find".into());
    write_semantic_fixtures(&e);
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("literal query", &mut Recorder::default()).unwrap();
    let requests = exact.requests.lock();
    assert_eq!(requests.len(), 2, "exact retrieval has no ranking request");
    assert!(
        requests[1]["messages"]
            .to_string()
            .contains("@f1(cache.rs):2-2")
    );
    assert!(
        !a.usage()
            .0
            .by_purpose
            .contains_key(&dial::llm::usage::Purpose::Retrieval)
    );
}

#[test]
fn delegated_semantic_find_reuses_the_child_backend_and_request_budget() {
    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","task":"locate reuse behavior","solution_space":"s","max_steps":3}),
        ),
        Reply::Text("delegated evidence received"),
    ]);
    let side = serve_fn(
        Arc::new(|request| {
            if is_rerank(request) {
                return semantic_fixture_provider(request);
            }
            if has_tool_result(request) {
                Reply::Text("cache.rs contains cached_lookup")
            } else {
                Reply::Call(
                    "search",
                    json!({"action":"ranked","query":"reuse an existing value without doing the expensive work again","ranking":"semantic"}),
                )
            }
        }),
        None,
        None,
    );
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    e.config.harness.tools.push("find".into());
    write_semantic_fixtures(&e);
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    assert_eq!(
        a.turn("delegate this behavioral query", &mut ui)
            .unwrap()
            .text,
        "delegated evidence received"
    );
    let usage = a.usage().0;
    assert_eq!(
        usage.by_purpose[&dial::llm::usage::Purpose::Retrieval].requests,
        1
    );
    assert_eq!(
        usage.by_purpose[&dial::llm::usage::Purpose::Agent].requests,
        4
    );
    assert_eq!(usage.workers.requests, 3);
    let requests = side.requests.lock();
    assert_eq!(requests.len(), 3);
    assert!(requests.iter().all(|r| r["model"] == "side-model"));
    assert!(
        requests[2]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "tool")
            .any(|m| m["content"]
                .as_str()
                .unwrap()
                .contains("@f1(cache.rs):1-4 semantic_rank=1"))
    );
}
