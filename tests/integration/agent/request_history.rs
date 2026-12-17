//! Request prefix stability for prompt caching.
use super::*;

#[test]
fn every_request_extends_the_previous_one_so_prompt_caches_stay_valid() {
    // Recalled notes, working state and superseded reads used to be rewritten in front of the whole conversation
    // whenever a new user turn arrived, forcing the provider (or LM Studio) to prefill the history again.
    // (A deliberate one-time supersession of a repeated read is covered by the `evidence` unit tests.)
    let server = serve(vec![
        Reply::Call("read", json!({"path":"facts.txt"})),
        Reply::Text("first answer"),
        Reply::Text("second answer"),
        Reply::Text("third answer"),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.memory.backend = dial::config::memory_backend::MemoryBackendId::Provenance;
    std::fs::write(e.project.path().join("facts.txt"), "SQLite evidence").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    a.turn("Remember and read the SQLite facts", &mut ui)
        .unwrap();
    // A previously visible retain result is intentionally deduplicated by ambient recall.
    // Seed an unseen record instead, so this test exercises recall admission and caching.
    dial::tools::provenance::ProvenanceMemory::open(&e.layout)
        .unwrap()
        .retain(
            dial::tools::provenance::Scope::Project,
            "SQLite uses transactions for atomic updates.",
            "test fixture",
            "other-session",
            None,
        )
        .unwrap();
    a.turn("SQLite transactions", &mut ui).unwrap();
    a.turn("Anything else about SQLite?", &mut ui).unwrap();
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 4);
    for (n, pair) in requests.windows(2).enumerate() {
        let (before, after) = (
            conversation_messages(&pair[0]),
            conversation_messages(&pair[1]),
        );
        assert!(after.len() > before.len());
        assert_eq!(
            &after[..before.len()],
            &before[..],
            "request {} rewrote what request {n} had already sent",
            n + 1
        );
    }
    let latest = conversation_messages(requests.last().unwrap());
    assert!(
        latest.iter().any(|m| m["role"] == "user"
            && m["content"]
                .as_str()
                .is_some_and(|text| text.contains("Relevant persistent notes")
                    && text.contains("SQLite uses transactions"))),
        "recalled facts still reach the model in user context, not just the retain tool result: {latest:?}"
    );
}
