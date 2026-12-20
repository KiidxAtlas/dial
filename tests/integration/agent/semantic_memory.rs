//! Project memory extraction and recall across turns.
use super::*;

/// Extraction requests carry the memory role's fixed system prompt and no tool list.
fn is_semantic_extraction(request: &Value) -> bool {
    request["messages"]
        .to_string()
        .contains("Extract durable facts")
}

/// Reports whether any semantic project database under `root` holds a live fact containing `needle`.
/// Unreadable or still-initializing databases count as "not yet".
fn semantic_fact_stored(root: &std::path::Path, needle: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(root) else {
        return false;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        if path.is_dir() {
            if semantic_fact_stored(&path, needle) {
                return true;
            }
        } else if path
            .file_name()
            .is_some_and(|name| name == "memory.sqlite3")
            && path.components().any(|part| part.as_os_str() == "semantic")
        {
            let Ok(conn) = rusqlite::Connection::open_with_flags(
                &path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            ) else {
                continue;
            };
            let count: rusqlite::Result<i64> = conn.query_row(
                "SELECT count(*) FROM facts WHERE forgotten = 0 AND content LIKE ?1",
                [format!("%{needle}%")],
                |row| row.get(0),
            );
            if count.is_ok_and(|count| count > 0) {
                return true;
            }
        }
    }
    false
}

#[test]
fn semantic_memory_retains_a_turn_and_recalls_it_in_a_later_request() {
    const FACT: &str = "The billing sandbox database is named ledger-staging.";
    let server = serve_fn(
        Arc::new(|request| {
            if is_semantic_extraction(request) {
                return Reply::Say(
                    json!({"facts":[{"content":FACT,"scope":"project"}]}).to_string(),
                );
            }
            Reply::Text("Noted.")
        }),
        None,
        None,
    );
    let mut e = env(&server.url, "auto");
    e.config.memory.backend = dial::config::memory_backend::MemoryBackendId::Semantic;
    e.config.memory.backend_explicit = true;
    e.config.memory.semantic.auto_retain = true;
    e.config.model_roles.insert(
        "memory".into(),
        dial::llm::model_config::ModelSelection {
            provider: "reviewer".into(),
            model: "scripted".into(),
            base_url: Some(server.url.clone()),
            ..Default::default()
        },
    );
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    a.turn(
        "Remember this for later: the billing sandbox database is named ledger-staging for this project.",
        &mut ui,
    )
    .unwrap();
    // Retention runs on the memory maintenance worker; drive it until the database shows the fact.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !semantic_fact_stored(e._home.path(), "ledger-staging")
        && !semantic_fact_stored(e.project.path(), "ledger-staging")
    {
        assert!(
            std::time::Instant::now() < deadline,
            "turn 1 never retained the fact; {} requests were served; notices: {:?}",
            server.requests.lock().len(),
            ui.notices
        );
        a.maintenance_tick(&mut ui, false).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    a.turn("Which database does the billing sandbox use?", &mut ui)
        .unwrap();
    let requests = server.requests.lock();
    assert!(
        requests.iter().any(is_semantic_extraction),
        "the memory role must have performed the extraction"
    );
    let answering = requests
        .iter()
        .rev()
        .find(|request| !is_semantic_extraction(request))
        .unwrap();
    assert!(
        answering["messages"].to_string().contains("ledger-staging"),
        "the later turn must receive the recalled fact: {answering}"
    );
}
