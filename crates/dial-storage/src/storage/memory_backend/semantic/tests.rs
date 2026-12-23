use super::*;
use crate::storage::memory_backend::test_support::{FakeRunner, authority, scope};
use rusqlite::Connection;
use std::collections::HashMap;
use std::sync::atomic::AtomicUsize;
use std::time::Instant;

/// Deterministic embedder: vectors come from a table; `fail` simulates an outage.
struct Fake {
    model: String,
    table: HashMap<String, Vec<f32>>,
    fail: bool,
}

impl Embedder for Fake {
    fn model(&self) -> &str {
        &self.model
    }

    fn embed(&mut self, inputs: &[String]) -> Result<Vec<Vec<f32>>> {
        ensure!(!self.fail, "endpoint down");
        inputs
            .iter()
            .map(|text| {
                self.table
                    .get(text)
                    .cloned()
                    .with_context(|| format!("no fake vector for {text:?}"))
            })
            .collect()
    }
}

fn store() -> Store {
    Store::new(Connection::open_in_memory().unwrap()).unwrap()
}

fn fake(table: &[(&str, [f32; 2])], fail: bool) -> Fake {
    Fake {
        model: "test-embed".into(),
        table: table
            .iter()
            .map(|(text, vector)| ((*text).to_owned(), vector.to_vec()))
            .collect(),
        fail,
    }
}

fn no_check() -> Result<()> {
    Ok(())
}

/// Answers only after `delay`; a shorter budget times out, as the HTTP embedder reports.
struct Slow {
    delay: Duration,
}

impl Embedder for Slow {
    fn model(&self) -> &str {
        "slow-embed"
    }

    fn embed(&mut self, inputs: &[String]) -> Result<Vec<Vec<f32>>> {
        std::thread::sleep(self.delay);
        Ok(inputs.iter().map(|_| vec![1.0, 0.0]).collect())
    }

    fn embed_within(&mut self, inputs: &[String], budget: Duration) -> Result<Vec<Vec<f32>>> {
        if budget < self.delay {
            std::thread::sleep(budget);
            anyhow::bail!("timed out after {} ms", budget.as_millis());
        }
        self.embed(inputs)
    }
}

fn semantic_with(embedder: Option<Box<dyn Embedder>>) -> Semantic {
    Semantic {
        store: store(),
        user: store(),
        embedder: embedder.map(IndexedEmbedder::new),
        embedding_mode: EmbeddingMode::Auto,
        embedding_note: None,
        token_budget: 1500,
        auto_retain: true,
        retain_paused: false,
        retain_role: MEMORY_ROLE,
        consolidate_interval_secs: 0,
        turn_failures: HashMap::new(),
        retain_note: None,
        embed_error: None,
        recall_note: None,
        project_cache: RecallCache::default(),
        user_cache: RecallCache::default(),
        query_vectors: QueryVectorCache::default(),
        last_recall: None,
    }
}

#[test]
fn late_query_embedding_returns_keyword_results_within_the_recall_deadline() {
    let mut semantic = semantic_with(Some(Box::new(Slow {
        delay: Duration::from_secs(30),
    })));
    semantic
        .store
        .retain("the deploy vault token rotates monthly", "test", 1)
        .unwrap();
    let started = Instant::now();
    let deadline = started + Duration::from_millis(1500);
    let op = Operation::for_test(authority("s"), scope(), Some(deadline));
    let found = semantic
        .search(&op, "deploy vault", 8, &mut FakeRunner::new("{}"))
        .unwrap();
    assert!(started.elapsed() < Duration::from_millis(1500));
    assert_eq!(found["mode"], "lexical");
    assert_eq!(found["items"].as_array().unwrap().len(), 1);
    let error = found["embedding_error"].as_str().unwrap();
    assert!(error.contains("timed out"), "{error}");
    let notes = semantic.status(&op).unwrap()["notes"].to_string();
    assert!(notes.contains("keyword results only"), "{notes}");
    // Without a deadline (the model's own recall tool path) the embedder's timeout applies.
    let mut quick = semantic_with(Some(Box::new(Slow {
        delay: Duration::from_millis(1),
    })));
    quick.store.retain("deploy vault", "test", 1).unwrap();
    let op = Operation::for_test(authority("s"), scope(), None);
    let found = quick
        .search(&op, "deploy", 8, &mut FakeRunner::new("{}"))
        .unwrap();
    assert_eq!(found["mode"], "lexical");
    assert_eq!(found["items"].as_array().unwrap().len(), 1);
    assert!(found["embedding_error"].is_null());
}

#[test]
fn http_query_embedding_stops_at_the_recall_budget() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/embeddings", listener.local_addr().unwrap());
    // Accepts the request and never answers, like a cold model server.
    std::thread::spawn(move || {
        let held = listener.accept();
        std::thread::sleep(Duration::from_secs(10));
        drop(held);
    });
    let mut embedder = http_embedder(&url, EmbeddingWire::OpenAi, None, Vec::new());
    embedder.timeout_secs = 20;
    let started = Instant::now();
    let error = embedder
        .embed_within(&["query".to_owned()], Duration::from_millis(400))
        .unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    assert!(
        format!("{error:#}").contains("ms left for recall"),
        "{error:#}"
    );
}

#[test]
fn failing_extraction_backs_off_and_consolidation_still_runs() {
    struct Failing(usize);
    impl MemoryModelRunner for Failing {
        fn limits(
            &mut self,
            _: &str,
            _: Option<&str>,
            _: &str,
            _: u32,
            _: &Operation,
        ) -> Result<super::super::MemoryModelLimits> {
            Ok(super::super::MemoryModelLimits {
                context_window: 32768,
                max_output_tokens: 1024,
                max_input_bytes: 1 << 20,
            })
        }
        fn complete(&mut self, _: super::super::MemoryModelRequest) -> Result<String> {
            self.0 += 1;
            anyhow::bail!("memory model unavailable")
        }
        fn authorize_external(&mut self, _: &Operation, _: &str) -> Result<u64> {
            Ok(0)
        }
        fn external_started(&mut self, _: &Operation, _: u64) -> Result<()> {
            Ok(())
        }
        fn account_external(&mut self, _: &Operation, _: u64, _: &Value, _: bool) -> Result<()> {
            Ok(())
        }
        fn abandon_external(&mut self, _: &Operation, _: u64) -> Result<()> {
            Ok(())
        }
        fn authorize_managed_write(
            &mut self,
            _: &Operation,
            _: &[std::path::PathBuf],
        ) -> Result<()> {
            Ok(())
        }
    }
    let mut semantic = semantic_with(None);
    semantic.consolidate_interval_secs = 60;
    semantic
        .store
        .retain("Use the staging database for billing tests", "test", 1)
        .unwrap();
    semantic
        .store
        .retain("use the Staging database  for billing tests", "test", 2)
        .unwrap();
    semantic
        .store
        .enqueue_turn("s", "a long enough prompt about billing tests", "ok", 1)
        .unwrap();
    let op = Operation::for_test(authority("s"), scope(), None);
    let mut runner = Failing(0);
    assert!(semantic.maintain(&op, &mut runner).is_ok());
    assert_eq!(runner.0, 1);
    assert_eq!(
        semantic.store.recent(10).unwrap().len(),
        1,
        "the duplicate merge ran despite the failed turn"
    );
    // The failed turn waits for its backoff instead of being retried on every pass.
    semantic.maintain(&op, &mut runner).unwrap();
    assert_eq!(runner.0, 1);
    let notes = semantic.status(&op).unwrap()["notes"].to_string();
    assert!(notes.contains("retries in 60 s"), "{notes}");
    // After the last allowed attempt the turn is dropped, not retried forever.
    for _ in 1..MAX_TURN_ATTEMPTS {
        semantic
            .turn_failures
            .values_mut()
            .for_each(|entry| entry.1 = 0);
        semantic.maintain(&op, &mut runner).unwrap();
    }
    assert_eq!(runner.0, MAX_TURN_ATTEMPTS as usize);
    assert!(semantic.store.next_turns(10).unwrap().is_empty());
    assert!(
        semantic
            .retain_note
            .as_deref()
            .unwrap()
            .contains("skipped a turn")
    );
}

#[test]
fn lexical_recall_works_without_any_embedder() {
    let mut store = store();
    store
        .retain("the deploy vault token rotates monthly", "test", 1)
        .unwrap();
    store
        .retain("pizza dough needs two hours", "test", 2)
        .unwrap();
    let found = recall(&store, None, "deploy vault", 8, 1500).unwrap();
    assert_eq!(found.mode, "lexical");
    assert!(found.embedding_error.is_none());
    assert_eq!(found.facts.len(), 1);
    assert!(found.facts[0].content.contains("deploy vault"));
}

/// Run with `cargo test -p dial-storage synthetic_retrieval -- --ignored --nocapture`.
/// Set DIAL_BENCH_EMBED_PORT and DIAL_BENCH_EMBED_MODEL together to compare a running
/// OpenAI-compatible server on IPv4 loopback. No user configuration or saved memories.
#[test]
#[ignore = "manual retrieval comparison"]
fn synthetic_retrieval() -> Result<()> {
    // Each query has one relevant fact. Paraphrases mix shared vocabulary and synonyms.
    let cases = [
        (
            "Database backups run nightly at midnight",
            "database backups",
            "when do we copy the database",
        ),
        (
            "Backup archives expire after thirty days",
            "backup archives",
            "how long are snapshots kept",
        ),
        (
            "Deploy production builds on Tuesdays",
            "production builds",
            "which weekday do releases go live",
        ),
        (
            "Staging builds use synthetic customer data",
            "staging builds",
            "are staging records real",
        ),
        (
            "Customer invoices are payable within fourteen days",
            "customer invoices",
            "payment deadline for bills",
        ),
        (
            "Billing disputes go to the finance team",
            "billing disputes",
            "who handles contested charges",
        ),
        (
            "Rotate database passwords quarterly",
            "database passwords",
            "password change frequency",
        ),
        (
            "Password resets require email confirmation",
            "password resets",
            "how to verify a forgotten password",
        ),
        (
            "Support tickets escalate after four hours",
            "support tickets",
            "when does support notify a supervisor",
        ),
        (
            "Production outages page the on-call engineer",
            "production outages",
            "who gets alerted during downtime",
        ),
        (
            "Archive logs in cold storage after one week",
            "archive logs",
            "where do old logs move",
        ),
        (
            "Scrub email addresses from diagnostic logs",
            "diagnostic logs",
            "what personal information must be redacted",
        ),
    ];
    let mut store = store();
    for (fact, _, _) in cases {
        store.retain(fact, "benchmark", 1)?;
    }
    let measure = |store: &Store, mut embedder: Option<&mut IndexedEmbedder>| -> Result<()> {
        let mode = if embedder.is_some() {
            "hybrid"
        } else {
            "lexical"
        };
        for kind in ["exact", "paraphrase"] {
            let started = Instant::now();
            let mut hits = 0;
            let mut reciprocal = 0.0;
            for (fact, exact, paraphrase) in cases {
                let query = if kind == "exact" { exact } else { paraphrase };
                // Retrieve the full ranking for MRR; only the first five count for recall.
                let found = recall(store, embedder.as_deref_mut(), query, cases.len(), 1500)?;
                assert_eq!(found.mode, mode, "{query}: {:?}", found.embedding_error);
                if let Some(index) = found.facts.iter().position(|f| f.content == fact) {
                    hits += usize::from(index < 5);
                    reciprocal += 1.0 / (index + 1) as f64;
                }
            }
            let count = cases.len();
            println!(
                "{mode} {kind}: recall@5={hits}/{count} MRR={:.4} elapsed={:?}",
                reciprocal / count as f64,
                started.elapsed()
            );
            if kind == "exact" && mode == "lexical" {
                assert_eq!(hits, count);
            }
        }
        Ok(())
    };
    measure(&store, None)?;
    let (port, model) = (
        std::env::var("DIAL_BENCH_EMBED_PORT"),
        std::env::var("DIAL_BENCH_EMBED_MODEL"),
    );
    if matches!(
        (&port, &model),
        (
            Err(std::env::VarError::NotPresent),
            Err(std::env::VarError::NotPresent)
        )
    ) {
        println!("hybrid skipped: no local endpoint requested");
        return Ok(());
    }
    let port: u16 = port.context("set DIAL_BENCH_EMBED_PORT")?.parse()?;
    let url = format!("http://127.0.0.1:{port}/v1/embeddings");
    let mut http = http_embedder(&url, EmbeddingWire::OpenAi, None, Vec::new());
    http.model = model.context("set DIAL_BENCH_EMBED_MODEL")?;
    http.timeout_secs = 60;
    let mut embedder = IndexedEmbedder::new(Box::new(http));
    let started = Instant::now();
    let report = embed_pending(&mut store, Some(&mut embedder), cases.len(), &no_check)?;
    assert_eq!(report.embedded, cases.len(), "{report:?}");
    println!("hybrid indexing elapsed={:?}", started.elapsed());
    measure(&store, Some(&mut embedder))
}

#[test]
fn hybrid_recall_surfaces_vector_neighbour_and_fuses_in_rank_order() {
    let mut store = store();
    let a = match store.retain("alpha note about billing", "test", 1).unwrap() {
        Saved::Created(fact) => fact.id,
        Saved::Existing(_) => unreachable!(),
    };
    let b = match store
        .retain("unrelated wording entirely", "test", 2)
        .unwrap()
    {
        Saved::Created(fact) => fact.id,
        Saved::Existing(_) => unreachable!(),
    };
    let embedder = fake(
        &[
            ("alpha note about billing", [1.0, 0.0]),
            ("unrelated wording entirely", [0.0, 1.0]),
            ("alpha", [0.0, 1.0]),
        ],
        false,
    );
    let mut embedder = IndexedEmbedder::new(Box::new(embedder));
    embed_pending(&mut store, Some(&mut embedder), 16, &no_check).unwrap();
    // Lexical hits only A; the vector ranking puts B first. Fusion keeps A ahead because it is
    // ranked by both lists, and B is recalled through the vector index alone.
    let found = recall(&store, Some(&mut embedder), "alpha", 8, 1500).unwrap();
    assert_eq!(found.mode, "hybrid");
    let ids: Vec<i64> = found.facts.iter().map(|fact| fact.id).collect();
    assert_eq!(ids, vec![a, b]);
}

#[test]
fn embedding_outage_degrades_to_lexical_and_reports_error() {
    let mut store = store();
    store.retain("deploy vault token", "test", 1).unwrap();
    let mut embedder = IndexedEmbedder::new(Box::new(fake(&[], true)));
    let found = recall(&store, Some(&mut embedder), "deploy", 8, 1500).unwrap();
    assert_eq!(found.mode, "lexical");
    assert_eq!(found.facts.len(), 1);
    assert!(found.embedding_error.unwrap().contains("endpoint down"));
    let report = embed_pending(&mut store, Some(&mut embedder), 16, &no_check).unwrap();
    assert_eq!(report.embedded, 0);
    assert!(report.error.is_some());
}

#[test]
fn token_budget_cuts_lower_ranked_facts_without_skipping_ahead() {
    let mut store = store();
    let long = format!(
        "vault {}",
        "cache eviction policy and retry notes ".repeat(2)
    );
    store.retain(&long, "test", 1).unwrap();
    store.retain("vault short note", "test", 2).unwrap();
    let all = recall(&store, None, "vault", 8, 10_000).unwrap();
    assert_eq!(all.facts.len(), 2);
    // The long fact costs 29 tokens and the short one 12: 41 together, so a 40-token budget
    // keeps only the top-ranked fact and reports the cut.
    let found = recall(&store, None, "vault", 8, 40).unwrap();
    assert_eq!(found.facts.len(), 1);
    assert!(found.truncated);
    assert_eq!(found.facts[0].id, all.facts[0].id);
}

#[test]
fn embedding_urls_follow_each_wire_format() {
    let openai = |base| embedding_url(EmbeddingWire::OpenAi, base, false, "m");
    assert_eq!(
        openai("https://api.example.com/v1/").unwrap(),
        "https://api.example.com/v1/embeddings"
    );
    assert_eq!(
        openai("http://127.0.0.1:8080/v1").unwrap(),
        "http://127.0.0.1:8080/v1/embeddings"
    );
    assert_eq!(
        openai("http://localhost:1234").unwrap(),
        "http://localhost:1234/v1/embeddings"
    );
    assert!(openai("http://api.example.com/v1").is_err());
    assert!(openai("https://user:pw@api.example.com").is_err());
    assert!(openai("https://api.example.com/v1?key=1").is_err());
    for wire in [
        EmbeddingWire::OpenAi,
        EmbeddingWire::Ollama,
        EmbeddingWire::Gemini,
    ] {
        assert!(embedding_url(wire, "https://api.example.com/v1#secret", false, "m").is_err());
    }
    assert!(openai("not a url").is_err());
    assert_eq!(
        embedding_url(
            EmbeddingWire::OpenAi,
            "http://api.example.com/v1",
            true,
            "m"
        )
        .unwrap(),
        "http://api.example.com/v1/embeddings"
    );
    let ollama = |base| embedding_url(EmbeddingWire::Ollama, base, false, "m");
    assert_eq!(
        ollama("http://localhost:11434").unwrap(),
        "http://localhost:11434/api/embed"
    );
    assert_eq!(
        ollama("http://localhost:11434/v1/").unwrap(),
        "http://localhost:11434/api/embed"
    );
    let gemini = |model| {
        embedding_url(
            EmbeddingWire::Gemini,
            "https://generativelanguage.googleapis.com",
            false,
            model,
        )
    };
    assert_eq!(
        gemini("text-embedding-004").unwrap(),
        "https://generativelanguage.googleapis.com/v1beta/models/text-embedding-004:batchEmbedContents"
    );
    assert_eq!(
        gemini("models/gemini-embedding-001").unwrap(),
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-embedding-001:batchEmbedContents"
    );
    for model in ["", "../x", "a/b", "a?b", ".."] {
        assert!(gemini(model).is_err(), "{model:?} must not reach the path");
    }
}

#[test]
fn openai_responses_reorder_by_index_and_tolerate_missing_index() {
    let ordered = br#"{"data":[{"index":1,"embedding":[0,1]},{"index":0,"embedding":[1,0]}]}"#;
    assert_eq!(
        parse_embeddings(EmbeddingWire::OpenAi, ordered, 2).unwrap(),
        vec![vec![1.0, 0.0], vec![0.0, 1.0]]
    );
    let unindexed = br#"{"data":[{"embedding":[1,0]},{"embedding":[0,1]}]}"#;
    assert_eq!(
        parse_embeddings(EmbeddingWire::OpenAi, unindexed, 2).unwrap(),
        vec![vec![1.0, 0.0], vec![0.0, 1.0]]
    );
    let short = br#"{"data":[{"index":0,"embedding":[1,0]}]}"#;
    assert!(parse_embeddings(EmbeddingWire::OpenAi, short, 2).is_err());
    let mixed = br#"{"data":[{"index":0,"embedding":[1,0]},{"index":1,"embedding":[1]}]}"#;
    assert!(parse_embeddings(EmbeddingWire::OpenAi, mixed, 2).is_err());
    let duplicate = br#"{"data":[{"index":0,"embedding":[1]},{"index":0,"embedding":[1]}]}"#;
    assert!(parse_embeddings(EmbeddingWire::OpenAi, duplicate, 2).is_err());
    assert!(parse_embeddings(EmbeddingWire::OpenAi, b"not json", 1).is_err());
}

#[test]
fn index_and_number_boundaries_are_checked_before_use() {
    for body in [
        r#"{"data":[{"index":1,"embedding":[1]}]}"#,
        r#"{"data":[{"index":-1,"embedding":[1]}]}"#,
        r#"{"data":[{"index":0.5,"embedding":[1]}]}"#,
        r#"{"data":[{"index":"0","embedding":[1]}]}"#,
        r#"{"data":[{"index":null,"embedding":[1]}]}"#,
        r#"{"data":[{"index":0,"embedding":[1e39]}]}"#,
        r#"{"data":[{"index":0,"embedding":["1"]}]}"#,
        r#"{"data":[{"index":0,"embedding":[]}]}"#,
    ] {
        assert!(
            parse_embeddings(EmbeddingWire::OpenAi, body.as_bytes(), 1).is_err(),
            "{body}"
        );
    }
    let edge = br#"{"data":[{"index":0,"embedding":[3.4028234e38,-1]}]}"#;
    assert_eq!(
        parse_embeddings(EmbeddingWire::OpenAi, edge, 1).unwrap(),
        vec![vec![f32::MAX, -1.0]]
    );
}

#[test]
fn native_wires_parse_their_own_shapes_in_input_order() {
    let ollama = br#"{"model":"m","embeddings":[[1,0],[0,1]]}"#;
    assert_eq!(
        parse_embeddings(EmbeddingWire::Ollama, ollama, 2).unwrap(),
        vec![vec![1.0, 0.0], vec![0.0, 1.0]]
    );
    assert!(parse_embeddings(EmbeddingWire::Ollama, ollama, 3).is_err());
    let gemini = br#"{"embeddings":[{"values":[1,0]},{"values":[0,1]}]}"#;
    assert_eq!(
        parse_embeddings(EmbeddingWire::Gemini, gemini, 2).unwrap(),
        vec![vec![1.0, 0.0], vec![0.0, 1.0]]
    );
    assert!(parse_embeddings(EmbeddingWire::Gemini, ollama, 2).is_err());
}

fn serve_once(status: u16, body: &str) -> (String, crate::llm::fake::Fake) {
    let server = crate::llm::fake::serve(vec![crate::llm::fake::json(
        status,
        &serde_json::from_str(body).unwrap(),
    )]);
    (server.url.clone(), server)
}

fn recorded_request(server: crate::llm::fake::Fake) -> String {
    String::from_utf8(server.requests().remove(0))
        .unwrap()
        .to_ascii_lowercase()
}

fn http_embedder(
    url: &str,
    wire: EmbeddingWire,
    token: Option<&str>,
    headers: Vec<RequestHeader>,
) -> HttpEmbedder {
    HttpEmbedder {
        url: url.into(),
        wire,
        model: "m".into(),
        token: token.map(str::to_owned),
        headers,
        timeout_secs: 5,
        revision_scope: None,
        autostart: None,
    }
}

#[test]
fn openai_wire_sends_bearer_and_custom_headers_and_reads_vectors() {
    let (base, server) = serve_once(200, r#"{"data":[{"index":0,"embedding":[1,0]}]}"#);
    let headers = vec![RequestHeader {
        name: "X-Route-Pool".into(),
        value: HeaderValue::Literal("eval".into()),
    }];
    let url = format!("{base}/v1/embeddings");
    let mut embedder = http_embedder(&url, EmbeddingWire::OpenAi, Some("sk-test"), headers);
    assert_eq!(
        embedder.embed(&["hello".to_owned()]).unwrap(),
        vec![vec![1.0, 0.0]]
    );
    let request = recorded_request(server);
    assert!(request.starts_with("post /v1/embeddings "));
    assert!(request.contains("authorization: bearer sk-test\r\n"));
    assert!(request.contains("x-route-pool: eval\r\n"));
    assert!(request.contains(r#""input":["hello"]"#));
}

#[test]
fn gemini_wire_posts_batch_request_with_key_header_and_no_bearer() {
    let (base, server) = serve_once(200, r#"{"embeddings":[{"values":[0,1]}]}"#);
    let url = embedding_url(EmbeddingWire::Gemini, &base, false, "gemini-embedding-001").unwrap();
    let mut embedder = http_embedder(&url, EmbeddingWire::Gemini, Some("sk-g"), Vec::new());
    embedder.model = "gemini-embedding-001".into();
    assert_eq!(
        embedder.embed(&["hello".to_owned()]).unwrap(),
        vec![vec![0.0, 1.0]]
    );
    let request = recorded_request(server);
    assert!(request.starts_with("post /v1beta/models/gemini-embedding-001:batchembedcontents "));
    assert!(request.contains("x-goog-api-key: sk-g\r\n"));
    assert!(!request.contains("authorization:"));
    assert!(request.contains(r#""model":"models/gemini-embedding-001""#));
    assert!(request.contains(r#""parts":[{"text":"hello"}]"#));
}

#[test]
fn ollama_wire_posts_native_request_without_truncation() {
    let (base, server) = serve_once(200, r#"{"embeddings":[[1,0]]}"#);
    let url = embedding_url(EmbeddingWire::Ollama, &base, false, "m").unwrap();
    let mut embedder = http_embedder(&url, EmbeddingWire::Ollama, None, Vec::new());
    assert_eq!(
        embedder.embed(&["hello".to_owned()]).unwrap(),
        vec![vec![1.0, 0.0]]
    );
    let request = recorded_request(server);
    assert!(request.starts_with("post /api/embed "));
    assert!(request.contains(r#""truncate":false"#));
    assert!(!request.contains("authorization:"));
}

#[test]
fn provider_error_keeps_status_and_message_but_never_the_key() {
    let (base, server) = serve_once(
        429,
        r#"{"error":{"message":"rate limited for key sk-secret-token"}}"#,
    );
    let url = format!("{base}/v1/embeddings");
    let mut embedder = http_embedder(
        &url,
        EmbeddingWire::OpenAi,
        Some("sk-secret-token"),
        Vec::new(),
    );
    let error = format!("{:#}", embedder.embed(&["hi".to_owned()]).unwrap_err());
    server.requests();
    assert!(error.contains("HTTP 429"), "{error}");
    assert!(error.contains("rate limited"), "{error}");
    assert!(!error.contains("sk-secret-token"), "{error}");
}

#[test]
fn provider_error_redacts_credentials_before_bounding_the_excerpt() {
    let secret = "private-credential".repeat(30);
    let bytes =
        serde_json::to_vec(&json!({"error":{"message":format!("denied {secret}")}})).unwrap();
    let detail = provider_detail(&bytes, &[secret]).unwrap();
    assert_eq!(detail, "denied [redacted]");
}

#[test]
fn a_second_session_opens_the_store_while_the_first_is_still_using_it() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let layout = Layout::with_user_dir(&project, dir.path().join("home")).unwrap();
    let config = SemanticConfig::default();
    let mut first = open(&layout, &config, Ok(None), None).unwrap();
    let mut second = open(&layout, &config, Ok(None), None)
        .expect("reopening must not switch the journal mode under the live connection");
    let op = Operation::for_test(authority("session"), scope(), None);
    assert_eq!(first.status(&op).unwrap()["backend"], "semantic");
    assert_eq!(second.status(&op).unwrap()["backend"], "semantic");
}

#[test]
fn off_ignores_unusable_role_and_partial_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let config = SemanticConfig {
        embedding: EmbeddingMode::Off,
        embedding_base_url: "https://override.example/v1".into(),
        ..Default::default()
    };
    assert!(
        build_embedder(&config, Err("role unusable".into()), dir.path())
            .unwrap()
            .is_none()
    );
}

#[test]
fn complete_override_is_used_when_the_role_is_unusable() {
    let dir = tempfile::tempdir().unwrap();
    let config = SemanticConfig {
        embedding_base_url: "https://override.example/v1".into(),
        embedding_model: "override-model".into(),
        ..Default::default()
    };
    let embedder = build_embedder(&config, Err("role unusable".into()), dir.path())
        .unwrap()
        .unwrap();
    assert_eq!(embedder.model(), "override-model");
}

#[test]
fn explicit_override_needs_both_halves_and_unusable_role_degrades_only_under_auto() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = SemanticConfig::default();
    assert!(
        build_embedder(&config, Ok(None), dir.path())
            .unwrap()
            .is_none()
    );
    // Construction preserves the diagnostic; open() handles Auto's lexical fallback.
    assert!(build_embedder(&config, Err("no endpoint".into()), dir.path()).is_err());
    config.embedding = EmbeddingMode::On;
    assert!(build_embedder(&config, Ok(None), dir.path()).is_err());
    assert!(build_embedder(&config, Err("no endpoint".into()), dir.path()).is_err());
    config.embedding = EmbeddingMode::Auto;
    config.embedding_base_url = "https://override.example/v1".into();
    assert!(build_embedder(&config, Err("no endpoint".into()), dir.path()).is_err());
}

#[test]
fn role_headers_are_validated_before_any_request() {
    let dir = tempfile::tempdir().unwrap();
    let route = EmbeddingRoute {
        catalog_selection: None,
        base_url: "https://api.example.com/v1".into(),
        model: "m".into(),
        api_key_env: None,
        explicit: false,
        wire: EmbeddingWire::OpenAi,
        allow_insecure: false,
        headers: vec![RequestHeader {
            name: "Authorization".into(),
            value: HeaderValue::Literal("Bearer x".into()),
        }],
    };
    assert!(
        build_embedder(
            &SemanticConfig::default(),
            Ok(Some(EmbeddingSource::Http(route))),
            dir.path()
        )
        .is_err()
    );
}

#[test]
fn role_wire_follows_the_endpoint_protocol() {
    use crate::llm::model_config::{ApiProtocol, ModelSelection};
    let mut config = crate::config::types::Config::default();
    let mut selection = ModelSelection::new("custom-embed", "embed-model");
    selection.base_url = Some("http://127.0.0.1:1234/v1".into());
    config
        .model_roles
        .insert("embedding".into(), selection.clone());
    let Some(EmbeddingSource::Http(route)) = role_from_config(&config).unwrap() else {
        panic!("expected HTTP embedding route");
    };
    assert_eq!(route.wire, EmbeddingWire::OpenAi);
    assert_eq!(route.model, "embed-model");
    selection.protocol = Some(ApiProtocol::Ollama);
    config
        .model_roles
        .insert("embedding".into(), selection.clone());
    let Some(EmbeddingSource::Http(route)) = role_from_config(&config).unwrap() else {
        panic!("expected HTTP embedding route");
    };
    assert_eq!(route.wire, EmbeddingWire::Ollama);
    selection.protocol = Some(ApiProtocol::Anthropic);
    config.model_roles.insert("embedding".into(), selection);
    let reason = role_from_config(&config).unwrap_err();
    assert!(reason.contains("anthropic"), "{reason}");
}

#[test]
fn source_label_is_bounded_on_a_character_boundary() {
    let context = "é".repeat(2000);
    let label = source_label(Some("tool"), Some(&context));
    assert!(label.len() <= MAX_SOURCE_BYTES);
    assert!(label.starts_with("tool ("));
}

fn id_of(saved: Saved) -> i64 {
    match saved {
        Saved::Created(fact) | Saved::Existing(fact) => fact.id,
    }
}

#[test]
fn merge_keeps_the_older_fact_and_forgets_the_newer_near_copy() {
    let mut store = store();
    let older = id_of(
        store
            .retain("Use the staging database for billing tests", "test", 1)
            .unwrap(),
    );
    let newer = id_of(
        store
            .retain("use  the Staging database for billing tests", "test", 2)
            .unwrap(),
    );
    let other = id_of(
        store
            .retain("Deploys happen on Tuesdays", "test", 3)
            .unwrap(),
    );
    assert_eq!(merge_duplicates(&mut store, 4).unwrap(), 1);
    let live = store.recent(10).unwrap();
    assert!(live.contains(&older));
    assert!(live.contains(&other));
    assert!(!live.contains(&newer));
    assert_eq!(
        merge_duplicates(&mut store, 5).unwrap(),
        0,
        "a second pass finds nothing"
    );
}

#[test]
fn consolidation_is_due_only_after_a_positive_interval() {
    assert!(consolidation_due(0, 3600, 3600));
    assert!(!consolidation_due(100, 3599, 3600));
    assert!(!consolidation_due(0, 1, 0), "zero disables merging");
    assert!(
        !consolidation_due(i64::MAX, 5, 60),
        "a future marker never fires early"
    );
}

#[test]
fn extraction_keeps_only_well_formed_facts_with_scopes() {
    let reply = r#"{"facts":[{"content":" Use pnpm ","scope":"user"},{"content":"  ","scope":"project"},{"content":"Ship on Tuesdays"}]}"#;
    assert_eq!(
        parse_extracted(reply),
        vec![
            ("Use pnpm".to_owned(), true),
            ("Ship on Tuesdays".to_owned(), false)
        ]
    );
}

#[test]
fn extraction_accepts_one_markdown_fence_around_strict_json() {
    let fenced = "```json\n{\"facts\":[{\"content\":\"Use pnpm\"}]}\n```";
    assert_eq!(
        parse_extracted(fenced),
        vec![("Use pnpm".to_owned(), false)]
    );
    let bare = "```\n{\"facts\":[{\"content\":\"Use pnpm\"}]}\n```";
    assert_eq!(parse_extracted(bare).len(), 1);
    assert!(parse_extracted("```json\nnot json\n```").is_empty());
}

#[test]
fn malformed_extraction_yields_nothing_and_fact_count_is_capped() {
    assert!(parse_extracted("Sure! Here are the facts: pnpm").is_empty());
    assert!(parse_extracted(r#"{"facts":"pnpm"}"#).is_empty());
    let many: Vec<String> = (0..MAX_FACTS_PER_TURN + 4)
        .map(|index| format!(r#"{{"content":"fact {index}"}}"#))
        .collect();
    let reply = format!(r#"{{"facts":[{}]}}"#, many.join(","));
    assert_eq!(parse_extracted(&reply).len(), MAX_FACTS_PER_TURN);
}

#[test]
fn identical_turns_are_queued_once_and_finished_turns_leave_the_queue() {
    let mut store = store();
    store
        .enqueue_turn("session", "remember the vault path", "it is /srv/vault", 1)
        .unwrap();
    store
        .enqueue_turn("session", "remember the vault path", "it is /srv/vault", 2)
        .unwrap();
    let queued = store.next_turns(10).unwrap();
    assert_eq!(queued.len(), 1);
    store.finish_turn(queued[0].0).unwrap();
    assert!(store.next_turns(10).unwrap().is_empty());
}

#[test]
fn meta_values_round_trip_and_overwrite() {
    let mut store = store();
    assert_eq!(store.meta("last_consolidated").unwrap(), None);
    store.set_meta("last_consolidated", "10").unwrap();
    store.set_meta("last_consolidated", "20").unwrap();
    assert_eq!(
        store.meta("last_consolidated").unwrap().as_deref(),
        Some("20")
    );
}

fn request(query: &str) -> Request<'_> {
    Request {
        query,
        vector: None,
        generation: 0,
        embedding_error: None,
        limit: 8,
        token_budget: 1500,
    }
}

#[test]
fn repeated_recall_is_served_from_cache_until_the_store_changes() {
    let mut store = store();
    store
        .retain("the deploy vault token rotates monthly", "test", 1)
        .unwrap();
    let mut cache = RecallCache::default();
    let (_, first) = cached_ranked(&mut cache, &store, request("deploy vault"), 10).unwrap();
    let (second, again) = cached_ranked(&mut cache, &store, request("deploy vault"), 10).unwrap();
    assert_eq!(first, CacheOutcome::Miss);
    assert_eq!(again, CacheOutcome::Hit);
    assert_eq!(second.facts.len(), 1);
}

#[test]
fn a_write_to_the_store_invalidates_cached_recall() {
    let mut store = store();
    store
        .retain("the deploy vault token rotates monthly", "test", 1)
        .unwrap();
    let mut cache = RecallCache::default();
    cached_ranked(&mut cache, &store, request("deploy vault"), 10).unwrap();
    store
        .retain("the deploy vault key rotates weekly", "test", 2)
        .unwrap();
    let (recall, outcome) = cached_ranked(&mut cache, &store, request("deploy vault"), 10).unwrap();
    assert_eq!(outcome, CacheOutcome::Miss);
    assert_eq!(recall.facts.len(), 2);
}

#[test]
fn a_write_through_another_connection_invalidates_cached_recall() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("memory.sqlite3");
    let mut store = Store::new(Connection::open(&path).unwrap()).unwrap();
    store
        .retain("the deploy vault token rotates monthly", "test", 1)
        .unwrap();
    let mut cache = RecallCache::default();
    cached_ranked(&mut cache, &store, request("deploy vault"), 10).unwrap();
    let mut other = Store::new(Connection::open(&path).unwrap()).unwrap();
    other
        .retain("the deploy vault key rotates weekly", "test", 2)
        .unwrap();
    let (recall, outcome) = cached_ranked(&mut cache, &store, request("deploy vault"), 10).unwrap();
    assert_eq!(outcome, CacheOutcome::Miss);
    assert_eq!(recall.facts.len(), 2);
}

#[test]
fn temporal_and_degraded_recall_bypass_the_cache() {
    let mut store = store();
    store
        .retain("the deploy vault token rotates monthly", "test", 1)
        .unwrap();
    let mut cache = RecallCache::default();
    let (_, temporal) =
        cached_ranked(&mut cache, &store, request("deploy vault yesterday"), 10).unwrap();
    let degraded = Request {
        embedding_error: Some("endpoint down".into()),
        ..request("deploy vault")
    };
    let (_, outcome) = cached_ranked(&mut cache, &store, degraded, 10).unwrap();
    assert_eq!(temporal, CacheOutcome::Bypass);
    assert_eq!(outcome, CacheOutcome::Bypass);
    assert_eq!(cache.stats().entries, 0);
}

#[test]
fn only_whole_word_temporal_phrases_count_as_temporal() {
    for query in [
        "deploy plan yesterday",
        "recent deploys",
        "what changed in the last week",
        "latest revision",
        "updated recently",
        "this week's plan",
        "two days ago",
        "before the migration",
        "this month",
    ] {
        assert!(looks_temporal(query), "{query} names a time");
    }
    for query in [
        "negative blast radius",
        "diagonal matrix",
        "cargo test",
        "Chicago office",
        "lastname",
        "",
    ] {
        assert!(!looks_temporal(query), "{query} names no time");
    }
}

#[test]
fn substring_matches_do_not_bypass_the_recall_cache() {
    let mut store = store();
    store
        .retain(
            "the negative blast radius of the diagonal matrix",
            "test",
            1,
        )
        .unwrap();
    for (query, temporal) in [
        ("negative blast radius", false),
        ("diagonal matrix", false),
        ("cargo test", false),
        ("deploy vault yesterday", true),
        ("this week's blast radius", true),
    ] {
        let mut cache = RecallCache::default();
        let first = cached_ranked(&mut cache, &store, request(query), 10)
            .unwrap()
            .1;
        let second = cached_ranked(&mut cache, &store, request(query), 10)
            .unwrap()
            .1;
        if temporal {
            assert_eq!(
                (first, second),
                (CacheOutcome::Bypass, CacheOutcome::Bypass),
                "{query}"
            );
        } else {
            assert_eq!(
                (first, second),
                (CacheOutcome::Miss, CacheOutcome::Hit),
                "{query}"
            );
        }
    }
}

#[test]
fn a_temporal_query_ranks_the_newest_facts_first() {
    let mut store = store();
    let now = 1_000_000;
    store
        .retain("deploy plan deploy plan from the old quarter", "test", 1)
        .unwrap();
    store
        .retain("deploy plan revised this morning", "test", now - 3600)
        .unwrap();
    let plain = ranked(&store, request("deploy plan"), now).unwrap();
    assert_eq!(plain.voices, ["lexical"]);
    assert!(plain.facts[0].content.contains("old quarter"));
    let temporal = ranked(&store, request("deploy plan yesterday"), now).unwrap();
    assert_eq!(temporal.voices, ["lexical", "recency"]);
    assert!(temporal.facts[0].content.contains("revised this morning"));
}

#[test]
fn status_reports_cache_use_and_the_last_recall() {
    let mut semantic = semantic_with(None);
    semantic
        .store
        .retain("the deploy vault token rotates monthly", "test", 1)
        .unwrap();
    let op = Operation::for_test(authority("s"), scope(), None);
    for _ in 0..2 {
        semantic
            .search(&op, "deploy vault", 8, &mut FakeRunner::new("{}"))
            .unwrap();
    }
    let status = semantic.status(&op).unwrap();
    assert_eq!(status["recall"]["cache"]["project"]["hits"], 1);
    assert_eq!(status["recall"]["cache"]["project"]["misses"], 1);
    assert_eq!(status["recall"]["last"]["projectCache"], "hit");
    assert_eq!(status["recall"]["last"]["items"], 1);
    assert_eq!(status["recall"]["last"]["voices"], json!(["lexical"]));
}

fn ollama_role(base_url: &str) -> EmbeddingRoute {
    EmbeddingRoute {
        catalog_selection: None,
        base_url: base_url.into(),
        model: "embeddinggemma".into(),
        api_key_env: None,
        explicit: false,
        wire: EmbeddingWire::Ollama,
        allow_insecure: false,
        headers: Vec::new(),
    }
}

#[test]
fn only_a_local_ollama_embedding_role_is_started_automatically() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = SemanticConfig::default();
    let local = ollama_role("http://127.0.0.1:11434");
    assert!(autostart_for(&config, &local, dir.path()).is_some());
    let remote = ollama_role("http://gpu-box.example:11434");
    assert!(autostart_for(&config, &remote, dir.path()).is_none());
    let override_route = EmbeddingRoute {
        explicit: true,
        ..local.clone()
    };
    assert!(autostart_for(&config, &override_route, dir.path()).is_none());
    let openai = EmbeddingRoute {
        wire: EmbeddingWire::OpenAi,
        ..local.clone()
    };
    assert!(autostart_for(&config, &openai, dir.path()).is_none());
    config.embedding_autostart = false;
    assert!(autostart_for(&config, &local, dir.path()).is_none());
}

/// A loopback port with nothing listening.
fn closed_port_url() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    format!("http://127.0.0.1:{port}")
}

#[test]
fn a_refused_request_without_autostart_keeps_its_error_and_starts_nothing() {
    let base = closed_port_url();
    let url = embedding_url(EmbeddingWire::Ollama, &base, false, "m").unwrap();
    let mut embedder = http_embedder(&url, EmbeddingWire::Ollama, None, Vec::new());
    let error = embedder.embed(&["hello".to_owned()]).unwrap_err();
    assert!(error.downcast_ref::<Refused>().is_some(), "{error:#}");
    assert!(error.to_string().contains("embedding role"), "{error:#}");
}

#[test]
fn a_paused_autostart_does_not_retry_starting_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let base = closed_port_url();
    let url = embedding_url(EmbeddingWire::Ollama, &base, false, "m").unwrap();
    let mut embedder = http_embedder(&url, EmbeddingWire::Ollama, None, Vec::new());
    embedder.autostart = Some(Autostart {
        user_dir: dir.path().to_path_buf(),
        base_url: base,
        retry_at: Some(Instant::now() + Duration::from_secs(60)),
    });
    let error = embedder.embed(&["hello".to_owned()]).unwrap_err();
    assert!(error.downcast_ref::<Refused>().is_some(), "{error:#}");
    assert!(
        !dir.path().join("state").exists(),
        "no server state is touched while paused"
    );
}

#[test]
fn merge_keeps_facts_unless_they_are_exactly_equal_after_case_and_whitespace() {
    // (older, newer, whether the newer one is merged into the older)
    let cases = [
        (
            "Use the staging database for billing tests",
            "use  the   Staging database for billing tests",
            true,
        ),
        // Near duplicates are kept: a word added, dropped or moved can change the meaning.
        (
            "Use the staging database for billing tests",
            "Use the staging database for billing tests now",
            false,
        ),
        (
            "Use the staging database for billing tests",
            "Use the production database for billing tests",
            false,
        ),
        (
            "Production deployments require approval from the project owner",
            "Production deployments rarely require approval from the project owner",
            false,
        ),
        (
            "Production deployments require approval from the project owner",
            "Production deployments only require approval from the project owner",
            false,
        ),
        (
            "The API limit is enforced for admins",
            "The API limit is not enforced for admins",
            false,
        ),
        (
            "The API limit is enforced for admins",
            "The API limit isn't enforced for admins",
            false,
        ),
        (
            "Alice reports to Bob for the billing service",
            "Bob reports to Alice for the billing service",
            false,
        ),
        (
            "The rate limit is 1 rps for the public API",
            "The rate limit is 2 rps for the public API",
            false,
        ),
        ("Use pnpm for installs", "Use pnpm for installs.", false),
    ];
    for (older, newer, duplicate) in cases {
        let mut store = store();
        store.retain(older, "test", 1).unwrap();
        store.retain(newer, "test", 2).unwrap();
        let merged = merge_duplicates(&mut store, 3).unwrap();
        assert_eq!(merged, usize::from(duplicate), "{older:?} vs {newer:?}");
        assert_eq!(store.recent(10).unwrap().len(), 2 - merged);
    }
}

/// Counts embedding calls; `fail` simulates an outage while set.
struct Counting {
    model: String,
    calls: Arc<AtomicUsize>,
    fail: Arc<AtomicBool>,
}

impl Embedder for Counting {
    fn model(&self) -> &str {
        &self.model
    }

    fn embed(&mut self, inputs: &[String]) -> Result<Vec<Vec<f32>>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        ensure!(!self.fail.load(Ordering::SeqCst), "endpoint down");
        Ok(inputs.iter().map(|_| vec![1.0, 0.0]).collect())
    }
}

#[test]
fn route_identity_changes_with_credentials_and_headers() {
    let headers = |value: &str| {
        vec![RequestHeader {
            name: "X-Route-Pool".into(),
            value: HeaderValue::Literal(value.into()),
        }]
    };
    let url = "http://127.0.0.1:1/v1/embeddings";
    let base = http_embedder(url, EmbeddingWire::OpenAi, Some("sk-a"), headers("eval"));
    let same = http_embedder(url, EmbeddingWire::OpenAi, Some("sk-a"), headers("eval"));
    let new_key = http_embedder(url, EmbeddingWire::OpenAi, Some("sk-b"), headers("eval"));
    let new_header = http_embedder(url, EmbeddingWire::OpenAi, Some("sk-a"), headers("prod"));
    assert_eq!(base.route(), same.route());
    assert_ne!(
        base.route(),
        new_key.route(),
        "a rotated key is another route"
    );
    assert_ne!(
        base.route(),
        new_header.route(),
        "a changed header is another route"
    );
    assert!(
        !base.route().contains("sk-a"),
        "the route never holds the credential itself"
    );
}

#[test]
fn repeated_queries_reuse_their_vector_until_the_route_changes() {
    let calls = Arc::new(AtomicUsize::new(0));
    let fail = Arc::new(AtomicBool::new(false));
    let counting = |model: &str| -> Box<dyn Embedder> {
        Box::new(Counting {
            model: model.into(),
            calls: calls.clone(),
            fail: fail.clone(),
        })
    };
    let mut semantic = semantic_with(Some(counting("route-a")));
    semantic
        .store
        .retain("the deploy vault token rotates monthly", "test", 1)
        .unwrap();
    semantic
        .store
        .retain("unrelated cached fact", "test", 2)
        .unwrap();
    embed_pending(
        &mut semantic.store,
        semantic.embedder.as_mut(),
        16,
        &no_check,
    )
    .unwrap();
    calls.store(0, Ordering::SeqCst);
    let op = Operation::for_test(authority("s"), scope(), None);
    let search = |semantic: &mut Semantic, query: &str| {
        semantic
            .search(&op, query, 8, &mut FakeRunner::new("{}"))
            .unwrap()
    };
    for query in [
        "deploy vault",
        "deploy vault",
        "deploy vault",
        "vault token",
    ] {
        assert_eq!(search(&mut semantic, query)["mode"], "hybrid");
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "one request per distinct query"
    );

    // A failed embedding is not cached: the next identical query asks again.
    fail.store(true, Ordering::SeqCst);
    assert_eq!(search(&mut semantic, "rotation")["mode"], "lexical");
    assert_eq!(search(&mut semantic, "rotation")["mode"], "lexical");
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    fail.store(false, Ordering::SeqCst);
    assert_eq!(search(&mut semantic, "rotation")["mode"], "hybrid");
    assert_eq!(calls.load(Ordering::SeqCst), 5);

    // Another model or endpoint is another route: nothing cached for route-a is reused.
    semantic.embedder = Some(IndexedEmbedder::new(counting("route-b")));
    assert_eq!(search(&mut semantic, "deploy vault")["mode"], "lexical");
    assert_eq!(calls.load(Ordering::SeqCst), 6);
    assert_eq!(search(&mut semantic, "deploy vault")["mode"], "lexical");
    assert_eq!(calls.load(Ordering::SeqCst), 6);
}

#[test]
fn query_vector_cache_is_bounded_and_expires() {
    let mut cache = QueryVectorCache::default();
    let start = Instant::now();
    let mut embedder = IndexedEmbedder::new(Box::new(fake(&[("q", [1.0, 0.0])], false)));
    let basis = embedder.basis();
    let vector = embed_query(Some(&mut embedder), &basis, "q", None)
        .0
        .unwrap();
    for index in 0..=query_vectors::MAX_QUERY_VECTORS {
        cache.put("route", &format!("q{index}"), vector.clone(), start);
    }
    assert!(
        cache.get("route", "q0", start).is_none(),
        "oldest entry evicted"
    );
    assert!(cache.get("route", "q1", start).is_some());
    assert!(
        cache.get("other-route", "q1", start).is_none(),
        "route change drops entries"
    );
    cache.put("route", "q1", vector.clone(), start);
    let later = start + query_vectors::TTL;
    assert!(
        cache.get("route", "q1", later).is_none(),
        "expired entries are not served"
    );
}

#[test]
fn reopening_legacy_embeddings_keeps_facts_and_backfills_a_distinct_space() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("semantic.sqlite3");
    let mut original = Store::new(Connection::open(&db).unwrap()).unwrap();
    original.retain("lexical billing fact", "test", 1).unwrap();
    original.retain("semantic neighbour", "test", 2).unwrap();
    original
        .store_vectors(
            "test-embed",
            &[("semantic neighbour".into(), vec![1.0, 0.0])],
        )
        .unwrap();
    drop(original);

    let mut reopened = Store::new(Connection::open(&db).unwrap()).unwrap();
    let mut embedder = IndexedEmbedder::new(Box::new(fake(
        &[
            ("billing", [1.0, 0.0]),
            ("lexical billing fact", [0.0, 1.0]),
            ("semantic neighbour", [1.0, 0.0]),
        ],
        false,
    )));
    let found = recall(&reopened, Some(&mut embedder), "billing", 8, 1500).unwrap();
    assert_eq!(found.mode, "lexical");
    assert_eq!(found.facts[0].content, "lexical billing fact");
    assert_eq!(found.facts.len(), 1);
    assert_eq!(reopened.counts(None).unwrap().0, 2);
    assert_eq!(
        embed_pending(&mut reopened, Some(&mut embedder), 16, &no_check)
            .unwrap()
            .embedded,
        2
    );
    let found = recall(&reopened, Some(&mut embedder), "billing", 8, 1500).unwrap();
    assert_eq!(found.mode, "hybrid");
    assert_eq!(found.facts.len(), 2);
}

struct SpaceFixture {
    route: &'static str,
    revision: Option<&'static str>,
    settings: &'static str,
    dimension: Arc<AtomicUsize>,
    next_dimension: Option<usize>,
    value: f32,
}

impl Embedder for SpaceFixture {
    fn model(&self) -> &str {
        "same-model"
    }
    fn route(&self) -> String {
        self.route.into()
    }
    fn revision(&self) -> Option<String> {
        self.revision.map(str::to_owned)
    }
    fn embedding_settings(&self) -> &'static str {
        self.settings
    }
    fn embed(&mut self, inputs: &[String]) -> Result<Vec<Vec<f32>>> {
        let current = self.dimension.load(Ordering::Relaxed);
        if let Some(next) = self.next_dimension.take() {
            self.dimension.store(next, Ordering::Relaxed);
        }
        Ok(inputs.iter().map(|_| vec![self.value; current]).collect())
    }
}

fn space_fixture() -> SpaceFixture {
    SpaceFixture {
        route: "route-a",
        revision: Some("rev-a"),
        settings: "mean;normalize=false",
        dimension: Arc::new(AtomicUsize::new(2)),
        next_dimension: None,
        value: 1.0,
    }
}

#[test]
fn equal_dimensions_do_not_reuse_another_route_revision_setting_or_generation() {
    let mut store = store();
    store.retain("vector-only neighbour", "test", 1).unwrap();
    let mut original = IndexedEmbedder::new(Box::new(space_fixture()));
    embed_pending(&mut store, Some(&mut original), 16, &no_check).unwrap();
    assert_eq!(
        recall(&store, Some(&mut original), "separate", 8, 1500)
            .unwrap()
            .facts
            .len(),
        1
    );

    for other in [
        SpaceFixture {
            route: "route-b",
            ..space_fixture()
        },
        SpaceFixture {
            revision: Some("rev-b"),
            ..space_fixture()
        },
        SpaceFixture {
            settings: "cls;normalize=true",
            ..space_fixture()
        },
    ] {
        let mut other = IndexedEmbedder::new(Box::new(other));
        assert!(
            recall(&store, Some(&mut other), "separate", 8, 1500)
                .unwrap()
                .facts
                .is_empty()
        );
        assert_eq!(
            embed_pending(&mut store, Some(&mut other), 16, &no_check)
                .unwrap()
                .embedded,
            1
        );
        assert_eq!(
            recall(&store, Some(&mut other), "separate", 8, 1500)
                .unwrap()
                .facts
                .len(),
            1
        );
    }
    rotate_generation(&mut store, &original.basis()).unwrap();
    assert!(
        recall(&store, Some(&mut original), "separate", 8, 1500)
            .unwrap()
            .facts
            .is_empty()
    );
    assert_eq!(
        embed_pending(&mut store, Some(&mut original), 16, &no_check)
            .unwrap()
            .embedded,
        1
    );
}

#[test]
fn probe_validates_finite_nonempty_vectors_and_dimensions_across_calls() {
    for (initial, subsequent, value, expected) in [
        (2, None, 1.0, Some(2)),
        (2, Some(3), 1.0, None),
        (0, None, 1.0, None),
        (2, None, f32::NAN, None),
    ] {
        let mut fixture = SpaceFixture {
            dimension: Arc::new(AtomicUsize::new(initial)),
            next_dimension: subsequent,
            value,
            ..space_fixture()
        };
        let result = verify::probe_dimension(
            &mut fixture,
            Instant::now() + Duration::from_secs(1),
            Arc::new(AtomicBool::new(false)),
        );
        assert_eq!(result.ok(), expected);
    }
}

#[test]
fn observed_dimension_drift_bypasses_old_query_cache_and_index() {
    let fixture = space_fixture();
    let dimension = fixture.dimension.clone();
    let mut semantic = semantic_with(Some(Box::new(fixture)));
    semantic.store.retain("billing project", "test", 1).unwrap();
    embed_pending(
        &mut semantic.store,
        semantic.embedder.as_mut(),
        16,
        &no_check,
    )
    .unwrap();
    let op = Operation::for_test(authority("s"), scope(), None);
    let search = |semantic: &mut Semantic, query: &str| {
        semantic
            .search(&op, query, 8, &mut FakeRunner::new("{}"))
            .unwrap()
    };
    assert_eq!(search(&mut semantic, "billing")["mode"], "hybrid");
    dimension.store(3, Ordering::Relaxed);
    assert!(
        search(&mut semantic, "project")["embedding_error"]
            .as_str()
            .unwrap()
            .contains("changed dimension")
    );
    assert_eq!(search(&mut semantic, "billing")["mode"], "lexical");
    assert_eq!(
        embed_pending(
            &mut semantic.store,
            semantic.embedder.as_mut(),
            16,
            &no_check
        )
        .unwrap()
        .embedded,
        1
    );
    assert_eq!(search(&mut semantic, "billing")["mode"], "hybrid");
}

#[test]
fn registered_verifier_checks_the_selected_embedding_operation() {
    use crate::llm::catalog::{
        ModelEntry,
        readiness::{Evidence, ReadinessState, Role, RoleVerifiers, VerifyContext},
    };
    use crate::llm::fake;
    use crate::llm::model_config::ModelSelection;

    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(dir.path(), dir.path().join("user")).unwrap();
    let mut registry = RoleVerifiers::default();
    register_embedding_verifier(&mut registry);
    let verify = registry.get(Role::Embedding).unwrap();
    let mut config = crate::config::types::Config::default();
    config
        .model_roles
        .insert("embedding".into(), ModelSelection::new("wrong", "wrong"));
    let response = json!({"data": [{"embedding": [1, 0]}, {"embedding": [0, 1]}]});
    for (scripts, state, dimension) in [
        (
            vec![fake::json(200, &response), fake::json(200, &response)],
            ReadinessState::Ready,
            Some(2),
        ),
        (
            vec![fake::json(
                404,
                &json!({"error": "untrusted provider text"}),
            )],
            ReadinessState::NeedsSetup,
            None,
        ),
    ] {
        let server = fake::serve(scripts);
        let mut selection = ModelSelection::new("test-openai-compatible", "selected-embedding");
        selection.base_url = Some(server.url.clone());
        let entry = ModelEntry {
            selection,
            label: "Test".into(),
            source: "Fixture".into(),
            available: true,
            metadata: Default::default(),
        };
        let readiness = verify(&VerifyContext {
            role: Role::Embedding,
            entry: &entry,
            config: &config,
            layout: &layout,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert_eq!(readiness.state, state, "{readiness:?}");
        assert_eq!(readiness.evidence, Some(Evidence::Probe));
        assert_eq!(
            readiness
                .capabilities
                .and_then(|capabilities| capabilities.dimension),
            dimension
        );
        assert!(
            !readiness
                .detail
                .unwrap_or_default()
                .contains("untrusted provider text")
        );
        for request in server.requests() {
            let request = String::from_utf8(request).unwrap();
            assert!(request.starts_with("POST /v1/embeddings "));
            assert!(request.contains(r#""model":"selected-embedding""#));
        }
    }
}
